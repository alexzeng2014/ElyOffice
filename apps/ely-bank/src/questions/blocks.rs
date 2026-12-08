//! Turning located question starts into page rectangles.

use serde::{Deserialize, Serialize};

use super::locate::Anchor;

/// A question start, before blocks are made.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub level: u8,
    pub style_key: String,
    pub number: String,
    pub title: String,
    pub anchor: Option<Anchor>,
}

/// One block, before it is stored.
#[derive(Clone, Debug)]
pub struct Block {
    /// The parent block's index in the same list.
    pub parent: Option<usize>,
    pub level: u8,
    pub style_key: String,
    pub number: String,
    pub title: String,
    pub start_page: i64,
    pub end_page: i64,
    pub bbox_json: String,
    pub confidence: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Bbox {
    column: u8,
    pages: Vec<BboxPage>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct BboxPage {
    page: i64,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// A page's frame in pt, from 1.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub number: i64,
    pub x: f32,
    pub w: f32,
    pub h: f32,
}

/// Builds blocks for `target_depth`, inside `start..=end` pages.
pub fn build(
    candidates: &[Candidate],
    pages: &[Page],
    start: i64,
    end: i64,
    target_depth: u8,
) -> Vec<Block> {
    let _ = start;
    let mut starts: Vec<(usize, Anchor)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| candidate.level <= target_depth)
        .filter_map(|(at, candidate)| candidate.anchor.map(|anchor| (at, anchor)))
        .collect();
    starts.sort_by(|a, b| {
        (a.1.page, a.1.y)
            .partial_cmp(&(b.1.page, b.1.y))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut blocks: Vec<Block> = Vec::new();
    let mut last: [Option<usize>; 3] = [None; 3];
    for order in 0..starts.len() {
        let (index, anchor) = starts[order];
        let candidate = &candidates[index];
        let level = candidate.level.clamp(1, 3) as usize;
        let boundary = starts[order + 1..]
            .iter()
            .find(|(at, _)| candidates[*at].level <= candidate.level)
            .map(|(_, anchor)| (anchor.page as i64, anchor.y));
        let (end_page, end_y) = boundary.unwrap_or((end, page_height(pages, end)));
        let (end_page, end_y) = match end_page < anchor.page as i64 {
            true => (anchor.page as i64, anchor.y),
            false => (end_page, end_y),
        };
        let parent = if level >= 2 { last[level - 2] } else { None };
        let bbox = bbox(pages, anchor.page as i64, anchor.y, end_page, end_y);
        blocks.push(Block {
            parent,
            level: level as u8,
            style_key: candidate.style_key.clone(),
            number: candidate.number.clone(),
            title: candidate.title.clone(),
            start_page: anchor.page as i64,
            end_page,
            bbox_json: serde_json::to_string(&bbox).unwrap_or_default(),
            confidence: anchor.confidence,
        });
        last[level - 1] = Some(blocks.len() - 1);
        for slot in &mut last[level..] {
            *slot = None;
        }
    }
    blocks
}

fn page_height(pages: &[Page], number: i64) -> f32 {
    pages
        .iter()
        .find(|page| page.number == number)
        .map(|page| page.h)
        .unwrap_or(0.0)
}

fn bbox(pages: &[Page], start_page: i64, start_y: f32, end_page: i64, end_y: f32) -> Bbox {
    let mut out = Vec::new();
    for page in pages
        .iter()
        .filter(|page| page.number >= start_page && page.number <= end_page)
    {
        let y = if page.number == start_page {
            start_y.max(0.0)
        } else {
            0.0
        };
        let h = if page.number == end_page {
            (end_y.max(y) - y).min(page.h - y)
        } else {
            page.h - y
        };
        if h <= 0.0 {
            continue;
        }
        out.push(BboxPage {
            page: page.number,
            x: page.x,
            y,
            w: page.w,
            h,
        });
    }
    Bbox {
        column: 0,
        pages: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(page: usize, y: f32) -> Option<Anchor> {
        Some(Anchor {
            page,
            x: 56.0,
            y,
            confidence: 0.8,
        })
    }

    fn candidate(level: u8, page: usize, y: f32, number: &str) -> Candidate {
        Candidate {
            level,
            style_key: "k".into(),
            number: number.into(),
            title: number.into(),
            anchor: anchor(page, y),
        }
    }

    #[test]
    fn a_parent_holds_its_children_and_stops_at_the_next_parent() {
        let pages = [
            Page {
                number: 1,
                x: 0.0,
                w: 500.0,
                h: 700.0,
            },
            Page {
                number: 2,
                x: 0.0,
                w: 500.0,
                h: 700.0,
            },
        ];
        let candidates = vec![
            candidate(1, 1, 100.0, "一"),
            candidate(2, 1, 200.0, "1"),
            candidate(2, 2, 300.0, "2"),
            candidate(1, 2, 500.0, "二"),
        ];
        let blocks = build(&candidates, &pages, 1, 2, 2);
        assert_eq!(blocks.len(), 4);
        assert_eq!((blocks[0].start_page, blocks[0].end_page), (1, 2));
        assert_eq!((blocks[1].start_page, blocks[1].end_page), (1, 2));
        assert_eq!((blocks[2].start_page, blocks[2].end_page), (2, 2));
        assert_eq!((blocks[3].start_page, blocks[3].end_page), (2, 2));
        assert_eq!(blocks[1].parent, Some(0));
        assert_eq!(blocks[2].parent, Some(0));
        assert_eq!(blocks[3].parent, None);
        let bbox: Bbox = serde_json::from_str(&blocks[1].bbox_json).expect("bbox");
        assert_eq!(bbox.pages.len(), 2);
        assert_eq!(bbox.pages[0].y, 200.0);
    }

    #[test]
    fn cutting_at_the_first_level_leaves_only_it() {
        let pages = [Page {
            number: 1,
            x: 0.0,
            w: 500.0,
            h: 700.0,
        }];
        let candidates = vec![candidate(1, 1, 10.0, "一"), candidate(2, 1, 20.0, "1")];
        let blocks = build(&candidates, &pages, 1, 1, 1);
        assert_eq!(blocks.len(), 1);
    }
}
