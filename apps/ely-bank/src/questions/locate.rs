//! Where each question's first line sits, found by LOK's search.

use std::{io, path::Path};

use ely_lok::{Doc, Rect, Worker};

/// A question's place: page from 1, point in pt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    /// How sure the search is, 0 to 1.
    pub confidence: f32,
}

/// Finds `texts` in `docx`, in document order.
pub fn locate(
    docx: &Path,
    texts: &[String],
    profile: &Path,
) -> io::Result<(Vec<Option<Anchor>>, Vec<Rect>)> {
    let install = ely_lok::install_dir()?;
    let mut worker = Worker::spawn(&install, profile)?;
    let doc = worker.load(&ely_lok::file_url(docx))?;
    let pages = doc.pages(&mut worker)?;
    let feed = worker.feed();
    let mut known = feed.wait(&doc, 0, 0)?.seq;
    let mut last = (0usize, f32::NEG_INFINITY);
    let mut anchors = Vec::with_capacity(texts.len());
    for text in texts {
        let mut anchor = None;
        for needle in needles(text) {
            if let Some(rect) = search(&mut worker, &doc, &feed, &mut known, &needle)? {
                let (page, x, y) = place(rect, &pages);
                if (page, y) >= last {
                    last = (page, y);
                    anchor = Some(Anchor {
                        page: page + 1,
                        x,
                        y,
                        confidence: 0.7,
                    });
                    break;
                }
            }
        }
        anchors.push(anchor);
    }
    worker.close_doc(doc)?;
    Ok((anchors, pages))
}

fn needles(text: &str) -> Vec<String> {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    for count in [24usize, 12, 8] {
        if chars.len() >= count {
            out.push(chars[..count].iter().collect());
        }
    }
    out.push(text.chars().take(8).collect());
    if let Some(word) = text
        .split_whitespace()
        .find(|word| word.chars().count() >= 4)
    {
        out.push(word.to_string());
    }
    out.dedup();
    out.retain(|needle| !needle.trim().is_empty());
    out
}

fn search(
    worker: &mut Worker,
    doc: &Doc,
    feed: &ely_lok::Feed,
    known: &mut u64,
    needle: &str,
) -> io::Result<Option<Rect>> {
    worker.run(doc, "find.run", &[needle, "false", "1", "0", "0", "1"])?;
    let events = feed.wait(doc, *known, 5_000)?;
    if events.seq <= *known {
        return Ok(None);
    }
    *known = events.seq;
    Ok(events.found.first().copied())
}

/// The page a rectangle's centre falls on, and its point there in pt.
fn place((x, y, w, h): Rect, pages: &[Rect]) -> (usize, f32, f32) {
    let center = (x + w / 2, y + h / 2);
    let (at, page) = pages
        .iter()
        .enumerate()
        .find(|(_, page)| {
            center.0 >= page.0
                && center.0 <= page.0 + page.2
                && center.1 >= page.1
                && center.1 <= page.1 + page.3
        })
        .map(|(at, page)| (at, *page))
        .unwrap_or((0, pages.first().copied().unwrap_or_default()));
    (at, (x - page.0) as f32 / 20.0, (y - page.1) as f32 / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_docx_line_is_found() {
        if std::env::var_os("ELY_LOK_DIR").is_none() {
            eprintln!("SKIP: set ELY_LOK_DIR");
            return;
        }
        let docx = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/office/t.docx");
        let profile = tempfile::tempdir().expect("a temp dir");
        let (anchors, pages) = locate(
            &docx,
            &["BUNDLE TEXT".to_string()],
            &profile.path().join("profile"),
        )
        .expect("the search runs");
        assert_eq!(anchors.len(), 1);
        assert!(!pages.is_empty());
        let anchor = anchors[0].expect("the line is found");
        assert!(anchor.page >= 1);
        assert!(anchor.y >= 0.0);
    }

    #[test]
    fn a_point_lands_on_its_page() {
        let pages = [(0, 0, 1000, 2000), (0, 2000, 1000, 2000)];
        assert_eq!(place((100, 100, 10, 10), &pages).0, 0);
        assert_eq!(place((100, 2500, 10, 10), &pages).0, 1);
        assert_eq!(place((100, 2500, 10, 10), &pages).2, 25.0);
    }

    #[test]
    fn needles_get_shorter() {
        let text = "第一题 这是一个很长的题目正文，用来测试搜索串的长度限制";
        let needles = needles(text);
        assert!(needles.iter().any(|needle| needle.chars().count() == 8));
        assert!(needles.len() >= 2);
    }
}
