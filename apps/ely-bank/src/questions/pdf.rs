//! Questions read from a PDF's text lines.

use std::{io, path::Path};

use ely_pdf_engine::Worker;

use super::{
    Analysis,
    blocks::{Candidate, Page},
    docx::{Paragraph, Parsed},
    hierarchy,
    styles::Hit,
};

/// Reads `path`'s lines and finds its question starts.
pub fn analyze(path: &Path) -> io::Result<(Analysis, Vec<Page>)> {
    let mut worker = Worker::spawn()?;
    let opened = worker.open(path)?;
    if opened.locked {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pdf needs its password",
        ));
    }
    let count = worker.pages(opened.doc)?;
    let bounds = worker.bounds(opened.doc, 0, count)?;
    let pages: Vec<Page> = bounds
        .iter()
        .enumerate()
        .map(|(at, b)| Page {
            number: at as i64 + 1,
            x: 0.0,
            w: f64::from(b[2] - b[0]) as f32,
            h: f64::from(b[3] - b[1]) as f32,
        })
        .collect();
    let mut lines = Vec::new();
    for page in 0..count {
        let chars = worker.text(opened.doc, page)?;
        let mut current: Option<(i32, String, [f32; 4])> = None;
        for c in chars {
            let rect = c.rect;
            match current.as_mut() {
                Some((at, text, bbox)) if *at == c.line => {
                    text.push(c.c);
                    bbox[0] = bbox[0].min(rect[0]);
                    bbox[1] = bbox[1].min(rect[1]);
                    bbox[2] = bbox[2].max(rect[2]);
                    bbox[3] = bbox[3].max(rect[3]);
                }
                _ => {
                    if let Some((_, text, bbox)) = current.take() {
                        lines.push((page, text, bbox));
                    }
                    current = Some((c.line, c.c.to_string(), rect));
                }
            }
        }
        if let Some((_, text, bbox)) = current.take() {
            lines.push((page, text, bbox));
        }
    }
    worker.close(opened.doc)?;
    let mut paragraphs = Vec::new();
    for (_, text, bbox) in &lines {
        paragraphs.push(Paragraph {
            text: text.clone(),
            indent: bbox[0].round() as i32,
            size_pt: Some(12.0),
            hit: super::styles::detect(text),
            ..Paragraph::default()
        });
    }
    let parsed = Parsed {
        paragraphs,
        ..Parsed::default()
    };
    let stats = hierarchy::stats(&parsed);
    let mapping = hierarchy::infer(&stats);
    let signature = hierarchy::signature(&stats);
    let mut candidates = Vec::new();
    for (at, (page, text, bbox)) in lines.iter().enumerate() {
        let Some(Hit { key, number, rest }) = &parsed.paragraphs[at].hit else {
            continue;
        };
        let Some(level) = mapping.level(key) else {
            continue;
        };
        candidates.push(Candidate {
            level,
            style_key: key.clone(),
            number: number.clone(),
            title: text
                .get(*rest..)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(60)
                .collect(),
            anchor: Some(super::locate::Anchor {
                page: *page + 1,
                x: bbox[0],
                y: bbox[1],
                confidence: 0.8,
            }),
        });
    }
    Ok((
        Analysis {
            stats,
            mapping,
            signature,
            candidates,
        },
        pages,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pdf_without_numbers_has_no_candidates() {
        if std::env::var_os("ELY_PDF_WORKER").is_none() {
            eprintln!("SKIP: set ELY_PDF_WORKER");
            return;
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf/sizes.pdf");
        let (analysis, pages) = analyze(&path).expect("the pdf reads");
        assert_eq!(pages.len(), 2);
        assert!(analysis.candidates.is_empty());
    }
}
