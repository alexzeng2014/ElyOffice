//! Finding questions in a paper.

pub mod blocks;
pub mod docx;
pub mod hierarchy;
pub mod locate;
pub mod pdf;
pub mod styles;

use std::{io, path::Path};

use crate::store::model::NewBlock;
use blocks::{Candidate, Page};
use hierarchy::{Mapping, StyleStat};

/// What a document's numbering says.
#[derive(Clone, Debug)]
pub struct Analysis {
    pub stats: Vec<StyleStat>,
    pub mapping: Mapping,
    pub signature: String,
    pub candidates: Vec<Candidate>,
}

/// Reads `docx` and infers its styles and question starts.
pub fn analyze(docx: &Path) -> io::Result<Analysis> {
    let parsed = docx::read(docx)?;
    let stats = hierarchy::stats(&parsed);
    let mapping = hierarchy::infer(&stats);
    let signature = hierarchy::signature(&stats);
    let candidates = parsed
        .paragraphs
        .iter()
        .filter_map(|line| {
            let hit = line.hit.as_ref()?;
            let level = mapping.level(&hit.key)?;
            let number = line.number.clone().unwrap_or_else(|| hit.number.clone());
            let title = line.body().trim().chars().take(60).collect::<String>();
            Some(Candidate {
                level,
                style_key: hit.key.clone(),
                number,
                title,
                anchor: None,
            })
        })
        .collect();
    Ok(Analysis {
        stats,
        mapping,
        signature,
        candidates,
    })
}

/// Finds each candidate's place, and lowers the unsure ones.
pub fn locate_all(
    analysis: &mut Analysis,
    docx: &Path,
    profile: &Path,
) -> io::Result<Vec<ely_lok::Rect>> {
    let texts: Vec<String> = analysis
        .candidates
        .iter()
        .map(|candidate| match candidate.title.is_empty() {
            true => candidate.number.clone(),
            false => candidate.title.clone(),
        })
        .collect();
    let (anchors, pages) = locate::locate(docx, &texts, profile)?;
    for (candidate, anchor) in analysis.candidates.iter_mut().zip(anchors) {
        candidate.anchor = anchor;
    }
    Ok(pages)
}

/// The blocks the analysis makes, ready to store.
pub fn make_blocks(analysis: &Analysis, pages: &[Page], start: i64, end: i64) -> Vec<NewBlock> {
    let depth = analysis.mapping.target_depth;
    let candidates: Vec<Candidate> = analysis
        .candidates
        .iter()
        .filter(|candidate| {
            candidate
                .anchor
                .is_some_and(|anchor| anchor.page as i64 >= start && anchor.page as i64 <= end)
        })
        .cloned()
        .collect();
    blocks::build(&candidates, pages, start, end, depth)
        .into_iter()
        .map(|block| NewBlock {
            parent: block.parent,
            level: block.level,
            style_key: block.style_key,
            number: block.number,
            title: block.title,
            start_page: block.start_page,
            end_page: block.end_page,
            bbox_json: block.bbox_json,
            confidence: block.confidence,
        })
        .collect()
}

/// LOK's page rectangles in pt, each page's own top at zero.
pub fn pages(rects: &[ely_lok::Rect]) -> Vec<Page> {
    rects
        .iter()
        .enumerate()
        .map(|(at, rect)| Page {
            number: at as i64 + 1,
            x: rect.0 as f32 / 20.0,
            w: rect.2 as f32 / 20.0,
            h: rect.3 as f32 / 20.0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn docx_with(paragraphs: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("paper.docx");
        let file = std::fs::File::create(&path).expect("the docx");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("the entry");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{paragraphs}</w:body></w:document>"#
        );
        zip.write_all(xml.as_bytes()).expect("the xml");
        zip.finish().expect("the zip");
        (dir, path)
    }

    #[test]
    fn a_numbered_docx_is_cut_into_candidates() {
        let (_dir, path) = docx_with(
            r#"<w:p><w:pPr><w:ind w:left="0"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>一、选择题</w:t></w:r></w:p>
<w:p><w:pPr><w:ind w:left="240"/></w:pPr><w:r><w:t>1. 第一题</w:t></w:r></w:p>
<w:p><w:pPr><w:ind w:left="240"/></w:pPr><w:r><w:t>2. 第二题</w:t></w:r></w:p>"#,
        );
        let analysis = analyze(&path).expect("the analysis");
        assert_eq!(analysis.mapping.level("cn_num"), Some(1));
        assert_eq!(analysis.mapping.level("arabic_dot"), Some(2));
        assert_eq!(analysis.candidates.len(), 3);
        assert_eq!(analysis.candidates[0].title, "选择题");
        assert_eq!(analysis.mapping.target_depth, 2);
    }

    fn write_docx(path: &Path, paragraphs: &str) {
        use std::io::Write;
        let file = std::fs::File::create(path).expect("the docx");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("[Content_Types].xml", options)
            .expect("types");
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
        )
        .expect("types");
        zip.start_file("_rels/.rels", options).expect("rels");
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
        )
        .expect("rels");
        zip.start_file("word/document.xml", options)
            .expect("document");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{paragraphs}</w:body></w:document>"#
        );
        zip.write_all(xml.as_bytes()).expect("document");
        zip.finish().expect("the zip");
    }

    #[test]
    fn a_real_docx_is_located_and_cut() {
        if std::env::var_os("ELY_LOK_DIR").is_none() {
            eprintln!("SKIP: set ELY_LOK_DIR");
            return;
        }
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("paper.docx");
        write_docx(
            &path,
            r#"<w:p><w:pPr><w:ind w:left="0"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:t>一、选择题</w:t></w:r></w:p>
<w:p><w:pPr><w:ind w:left="240"/></w:pPr><w:r><w:t>1. 第一题 这是一道题目</w:t></w:r></w:p>
<w:p><w:pPr><w:ind w:left="240"/></w:pPr><w:r><w:t>2. 第二题 这也是一道题目</w:t></w:r></w:p>"#,
        );
        let mut analysis = analyze(&path).expect("the analysis");
        assert_eq!(analysis.candidates.len(), 3);
        let rects =
            locate_all(&mut analysis, &path, &dir.path().join("profile")).expect("the search runs");
        assert!(
            analysis
                .candidates
                .iter()
                .all(|candidate| candidate.anchor.is_some())
        );
        let pages = pages(&rects);
        let blocks = make_blocks(&analysis, &pages, 1, pages.len() as i64);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].level, 1);
        assert_eq!(blocks[1].level, 2);
        assert_eq!(blocks[1].parent, Some(0));

        let library_dir = tempfile::tempdir().expect("a library dir");
        let mut library = crate::store::db::Library::open(library_dir.path()).expect("library");
        let paper = library
            .create_paper(&crate::store::model::NewPaper {
                title: "Math".into(),
                ..Default::default()
            })
            .expect("paper");
        let document = library
            .add_document(
                &crate::store::model::NewDocument {
                    paper_id: paper.id.clone(),
                    original_name: "paper.docx".into(),
                    mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                        .into(),
                    engine: "lok".into(),
                    page_sizes: "[]".into(),
                    page_count: pages.len() as i64,
                    fingerprint: None,
                },
                &path,
            )
            .expect("document");
        let segment = library
            .add_segments(
                &paper.id,
                &document.id,
                &[crate::store::model::NewSegment {
                    kind: "paper".into(),
                    label: String::new(),
                    start_page: 1,
                    end_page: pages.len() as i64,
                }],
            )
            .expect("segments")
            .remove(0);
        let stored = library
            .replace_blocks(&paper.id, &document.id, &segment.id, &blocks)
            .expect("blocks");
        assert_eq!(stored.len(), 3);
        assert_eq!(stored[0].status, "proposed");
        library.confirm_blocks(&paper.id).expect("confirm");
        let confirmed = library.blocks(&paper.id).expect("blocks");
        assert!(confirmed.iter().all(|block| block.status == "confirmed"));
    }
}
