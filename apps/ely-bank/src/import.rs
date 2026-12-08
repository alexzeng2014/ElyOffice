//! Turning files into papers: grouping, pages and thumbnails.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use ely_lok::Worker as LokWorker;
use ely_pdf_engine::Worker as PdfWorker;
use image::{ImageBuffer, Rgba};
use sha2::{Digest, Sha256};

use crate::store::{
    db::{Library, check_segments},
    model::{NewDocument, NewPaper, NewSegment},
};

/// A file's part in a paper.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Paper,
    Answer,
    Listening,
    Other,
}

impl Role {
    fn kind(self) -> &'static str {
        match self {
            Role::Paper => "paper",
            Role::Answer => "answer",
            Role::Listening => "listening",
            Role::Other => "other",
        }
    }
}

/// Longest suffixes first.
const SUFFIXES: [(&str, Role); 14] = [
    ("答案与解析", Role::Answer),
    ("参考答案", Role::Answer),
    ("评分标准", Role::Answer),
    ("听力材料", Role::Listening),
    ("听力原文", Role::Listening),
    ("答题纸", Role::Other),
    ("答题卡", Role::Other),
    ("录音稿", Role::Listening),
    ("听力", Role::Listening),
    ("解析", Role::Answer),
    ("答案", Role::Answer),
    ("附件", Role::Other),
    ("试卷", Role::Paper),
    ("试题", Role::Paper),
];

/// Imports `paths`; each failure is reported, the rest go on.
pub fn files(library: &mut Library, paths: &[PathBuf], profile: &Path) -> Vec<String> {
    let groups = group(paths);
    let mut errors = Vec::new();
    let mut lok = None;
    let mut pdf = None;
    for (base, entries) in groups {
        let paper = match library.create_paper(&NewPaper {
            title: base.clone(),
            ..NewPaper::default()
        }) {
            Ok(paper) => paper,
            Err(error) => {
                errors.push(format!("{base}: {error}"));
                continue;
            }
        };
        let mut added = 0;
        for (path, role) in entries {
            match import_one(library, &paper.id, &path, role, profile, &mut lok, &mut pdf) {
                Ok(()) => added += 1,
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
        let has_paper = library
            .segments(&paper.id)
            .map(|segments| segments.iter().any(|segment| segment.kind == "paper"))
            .unwrap_or(false);
        if added == 0 || !has_paper {
            if let Err(error) = library.delete_paper(&paper.id) {
                errors.push(format!("{base}: {error}"));
            } else if added > 0 {
                errors.push(format!("{base}: no paper file to cut"));
            }
        }
    }
    errors
}

fn import_one(
    library: &mut Library,
    paper_id: &str,
    path: &Path,
    role: Role,
    profile: &Path,
    lok: &mut Option<LokWorker>,
    pdf: &mut Option<PdfWorker>,
) -> io::Result<()> {
    match extension(path).as_deref() {
        Some("pdf") => import_pdf(library, paper_id, path, role, pdf),
        Some("docx") | Some("doc") => import_lok(library, paper_id, path, role, profile, lok),
        _ => import_attachment(library, paper_id, path),
    }
}

/// A listening file or another attachment.
fn import_attachment(library: &mut Library, paper_id: &str, path: &Path) -> io::Result<()> {
    let kind = match extension(path).as_deref() {
        Some("mp3" | "wav" | "m4a" | "ogg" | "flac" | "aac") => "listening",
        _ => "attachment",
    };
    library.add_attachment(paper_id, path, kind, &name_of(path), attachment_mime(path))?;
    Ok(())
}

fn import_lok(
    library: &mut Library,
    paper_id: &str,
    path: &Path,
    role: Role,
    profile: &Path,
    worker: &mut Option<LokWorker>,
) -> io::Result<()> {
    if worker.is_none() {
        let install = ely_lok::install_dir()?;
        *worker = Some(LokWorker::spawn(&install, profile)?);
    }
    let worker = worker.as_mut().expect("started above");
    let doc = worker.load(&ely_lok::file_url(path))?;
    let rects = doc.pages(worker)?;
    if rects.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no pages"));
    }
    let sizes: Vec<(f64, f64)> = rects
        .iter()
        .map(|rect| (f64::from(rect.2) / 20.0, f64::from(rect.3) / 20.0))
        .collect();
    let document = library.add_document(
        &NewDocument {
            paper_id: paper_id.to_string(),
            original_name: name_of(path),
            mime: mime_of(path).into(),
            engine: "lok".into(),
            page_sizes: sizes_json(&sizes)?,
            page_count: sizes.len() as i64,
            fingerprint: Some(fingerprint(&sizes)),
        },
        path,
    )?;
    for (at, rect) in rects.iter().enumerate() {
        let number = at as i64 + 1;
        let (width, height) = sizes[at];
        let (tw, th) = thumb_size(width, height);
        let (absolute, relative) = thumb_path(library.root(), &document.id, number)?;
        let tile = doc.paint_tile(worker, *rect, (tw, th))?;
        write_thumb(&absolute, tw, th, tile.pixels)?;
        library.add_page(&document.id, number, width, height, None, Some(&relative))?;
    }
    segments(library, paper_id, &document.id, role, sizes.len())
}

fn import_pdf(
    library: &mut Library,
    paper_id: &str,
    path: &Path,
    role: Role,
    worker: &mut Option<PdfWorker>,
) -> io::Result<()> {
    if worker.is_none() {
        *worker = Some(PdfWorker::spawn()?);
    }
    let worker = worker.as_mut().expect("started above");
    let opened = worker.open(path)?;
    if opened.locked {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pdf needs its password",
        ));
    }
    let count = worker.pages(opened.doc)?;
    let bounds = worker.bounds(opened.doc, 0, count)?;
    if bounds.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no pages"));
    }
    let sizes: Vec<(f64, f64)> = bounds
        .iter()
        .map(|b| (f64::from(b[2] - b[0]), f64::from(b[3] - b[1])))
        .collect();
    let document = library.add_document(
        &NewDocument {
            paper_id: paper_id.to_string(),
            original_name: name_of(path),
            mime: "application/pdf".into(),
            engine: "mupdf".into(),
            page_sizes: sizes_json(&sizes)?,
            page_count: sizes.len() as i64,
            fingerprint: Some(fingerprint(&sizes)),
        },
        path,
    )?;
    for (at, (width, height)) in sizes.iter().copied().enumerate() {
        let number = at as i64 + 1;
        let (tw, th) = thumb_size(width, height);
        let (absolute, relative) = thumb_path(library.root(), &document.id, number)?;
        let scale = tw as f32 / width.max(1.0) as f32;
        let tile = worker.render(opened.doc, at, (scale, 0), [0, 0, tw as i32, th as i32])?;
        write_thumb(&absolute, tw, th, tile.bgra)?;
        let text = worker.text(opened.doc, at).ok().map(|chars| {
            let mut text = String::new();
            for (index, c) in chars.iter().enumerate() {
                if index > 0 && chars[index - 1].line != c.line {
                    text.push('\n');
                }
                text.push(c.c);
            }
            text
        });
        library.add_page(
            &document.id,
            number,
            width,
            height,
            text.as_deref().filter(|text| !text.is_empty()),
            Some(&relative),
        )?;
    }
    worker.close(opened.doc)?;
    segments(library, paper_id, &document.id, role, sizes.len())
}

fn segments(
    library: &mut Library,
    paper_id: &str,
    document_id: &str,
    role: Role,
    pages: usize,
) -> io::Result<()> {
    let segments = [NewSegment {
        kind: role.kind().into(),
        label: String::new(),
        start_page: 1,
        end_page: pages as i64,
    }];
    check_segments(&segments, pages as i64).map_err(io::Error::other)?;
    library.add_segments(paper_id, document_id, &segments)?;
    Ok(())
}

fn sizes_json(sizes: &[(f64, f64)]) -> io::Result<String> {
    serde_json::to_string(sizes).map_err(|error| io::Error::other(format!("page sizes: {error}")))
}

fn fingerprint(sizes: &[(f64, f64)]) -> String {
    let mut hasher = Sha256::new();
    for (width, height) in sizes {
        hasher.update(width.to_le_bytes());
        hasher.update(height.to_le_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn attachment_mime(path: &Path) -> &'static str {
    match extension(path).as_deref() {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("aac") => "audio/aac",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

fn mime_of(path: &Path) -> &'static str {
    match extension(path).as_deref() {
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("doc") => "application/msword",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// A thumbnail's absolute path and its path under the library.
fn thumb_path(root: &Path, document_id: &str, page: i64) -> io::Result<(PathBuf, String)> {
    let relative = format!("thumbs/{document_id}/{page}.png");
    let absolute = root.join(&relative);
    if let Some(folder) = absolute.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok((absolute, relative))
}

fn thumb_size(width: f64, height: f64) -> (u32, u32) {
    let width = width.max(1.0);
    let height = height.max(1.0);
    let target = 200.0;
    (
        target as u32,
        ((target * height / width).round() as u32).max(1),
    )
}

fn write_thumb(path: &Path, width: u32, height: u32, bgra: Vec<u8>) -> io::Result<()> {
    let image = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, bgra)
        .ok_or_else(|| io::Error::other("the thumbnail has the wrong size"))?;
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|error| io::Error::other(format!("the thumbnail: {error}")))
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

fn group(paths: &[PathBuf]) -> BTreeMap<String, Vec<(PathBuf, Role)>> {
    let mut groups: BTreeMap<String, Vec<(PathBuf, Role)>> = BTreeMap::new();
    for path in paths {
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (base, role) = split_name(&stem);
        groups.entry(base).or_default().push((path.clone(), role));
    }
    groups
}

/// The paper's name and this file's role.
fn split_name(stem: &str) -> (String, Role) {
    let stem = stem.trim_end_matches([')', '）', ']', '】']);
    for (suffix, role) in SUFFIXES {
        if let Some(base) = stem.strip_suffix(suffix) {
            let base = trim(base);
            if !base.is_empty() {
                return (base, role);
            }
        }
    }
    (trim(stem), Role::Paper)
}

fn trim(text: &str) -> String {
    text.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '-' | '_' | '—' | '–' | '(' | ')' | '（' | '）' | '[' | ']' | '【' | '】'
            )
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::model::Filter;

    fn at(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    #[test]
    fn the_role_suffix_leaves_the_paper_name() {
        assert_eq!(split_name("数学试卷"), ("数学".into(), Role::Paper));
        assert_eq!(split_name("数学-参考答案"), ("数学".into(), Role::Answer));
        assert_eq!(
            split_name("英语 听力材料"),
            ("英语".into(), Role::Listening)
        );
        assert_eq!(split_name("语文（解析）"), ("语文".into(), Role::Answer));
    }

    #[test]
    fn files_of_one_paper_group_together() {
        let groups = group(&[
            at("数学试卷.docx"),
            at("数学-参考答案.docx"),
            at("英语试卷.pdf"),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups["数学"].len(), 2);
        assert_eq!(groups["英语"].len(), 1);
    }

    #[test]
    fn a_thumbnail_keeps_the_page_shape() {
        assert_eq!(thumb_size(600.0, 800.0), (200, 267));
        assert_eq!(thumb_size(0.0, 0.0), (200, 200));
    }

    #[test]
    fn an_answer_file_alone_is_not_a_paper() {
        if std::env::var_os("ELY_LOK_DIR").is_none() {
            eprintln!("SKIP: set ELY_LOK_DIR");
            return;
        }
        let library_dir = tempfile::tempdir().expect("a temp dir");
        let mut library = Library::open(library_dir.path()).expect("the library");
        let answer = library_dir.path().join("数学-答案.docx");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/office/t.docx"),
            &answer,
        )
        .expect("the docx");
        let errors = files(&mut library, &[answer], &library_dir.path().join("profile"));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("no paper file"), "{errors:?}");
        assert!(
            library
                .papers(&Filter::default())
                .expect("papers")
                .is_empty()
        );
    }

    #[test]
    fn a_docx_and_a_pdf_become_one_paper() {
        if std::env::var_os("ELY_LOK_DIR").is_none() || std::env::var_os("ELY_PDF_WORKER").is_none()
        {
            eprintln!("SKIP: set ELY_LOK_DIR and ELY_PDF_WORKER");
            return;
        }
        let library_dir = tempfile::tempdir().expect("a temp dir");
        let mut library = Library::open(library_dir.path()).expect("the library");
        let sources = library_dir.path().join("sources");
        std::fs::create_dir_all(&sources).expect("the source folder");
        let docx = sources.join("数学试卷.docx");
        let pdf = sources.join("数学-参考答案.pdf");
        let audio = sources.join("数学听力.mp3");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/office/t.docx"),
            &docx,
        )
        .expect("the docx");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf/sizes.pdf"),
            &pdf,
        )
        .expect("the pdf");
        std::fs::write(&audio, b"ID3 fake audio").expect("the audio");
        let profile = library_dir.path().join("profile");
        let errors = files(&mut library, &[docx, pdf, audio], &profile);
        assert!(errors.is_empty(), "{errors:?}");
        let papers = library.papers(&Filter::default()).expect("papers");
        assert_eq!(papers.len(), 1);
        assert_eq!(papers[0].title, "数学");
        let documents = library.documents(&papers[0].id).expect("documents");
        assert_eq!(documents.len(), 2);
        let segments = library.segments(&papers[0].id).expect("segments");
        assert_eq!(segments.len(), 2);
        assert!(segments.iter().any(|segment| segment.kind == "answer"));
        let attachments = library.attachments(&papers[0].id).expect("attachments");
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].kind, "listening");
        for document in &documents {
            let thumb = library_dir
                .path()
                .join("thumbs")
                .join(&document.id)
                .join("1.png");
            assert!(thumb.is_file(), "{}", thumb.display());
            assert!(
                std::fs::metadata(&thumb).expect("the thumbnail").len() > 0,
                "{}",
                thumb.display()
            );
        }
    }
}
