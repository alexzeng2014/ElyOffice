//! Which number style is which level.

use std::collections::BTreeMap;

use super::docx::{Paragraph, Parsed};

/// One style's features.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleStat {
    pub key: String,
    pub count: usize,
    pub indent: i32,
    pub size_pt: f32,
    pub bold: f32,
    pub centered: f32,
    pub first: usize,
    /// From Word's automatic list level, 1-based.
    pub auto: Option<u8>,
    /// From a heading style, 1-based.
    pub heading: Option<u8>,
    pub names: Vec<String>,
}

/// The style levels and where cutting stops.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Mapping {
    pub levels: BTreeMap<String, u8>,
    pub target_depth: u8,
    pub confidence: f32,
}

impl Mapping {
    pub fn level(&self, key: &str) -> Option<u8> {
        self.levels.get(key).copied()
    }
}

/// Each style's features, in first-appearance order.
type Seen = (
    Vec<i32>,
    Vec<f32>,
    usize,
    usize,
    usize,
    Option<u8>,
    Option<u8>,
    Vec<String>,
);

pub fn stats(parsed: &Parsed) -> Vec<StyleStat> {
    let mut order: Vec<String> = Vec::new();
    let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
    for (index, paragraph) in parsed.paragraphs.iter().enumerate() {
        let Some(hit) = &paragraph.hit else {
            continue;
        };
        let entry = seen.entry(hit.key.clone()).or_insert_with(|| {
            order.push(hit.key.clone());
            (Vec::new(), Vec::new(), 0, 0, index, None, None, Vec::new())
        });
        entry.0.push(paragraph.indent);
        entry.1.push(paragraph.size_pt.unwrap_or(12.0));
        if paragraph.bold {
            entry.2 += 1;
        }
        if paragraph.centered {
            entry.3 += 1;
        }
        entry.4 = entry.4.min(index);
        if let Some(level) = auto_level(&hit.key) {
            entry.5 = Some(level);
        }
        if let Some(level) = heading_level(paragraph, parsed) {
            entry.6 = Some(level);
        }
        if let Some(name) = paragraph
            .style
            .as_ref()
            .and_then(|id| parsed.style_names.get(id))
            && !entry.7.contains(name)
        {
            entry.7.push(name.clone());
        }
    }
    order
        .into_iter()
        .filter_map(|key| {
            let (indents, sizes, bold, centered, first, auto, heading, names) =
                seen.remove(&key)?;
            let count = indents.len();
            Some(StyleStat {
                key,
                count,
                indent: median_i32(indents),
                size_pt: median_f32(sizes),
                bold: bold as f32 / count as f32,
                centered: centered as f32 / count as f32,
                first,
                auto,
                heading,
                names,
            })
        })
        .collect()
}

/// Levels from the features, and the depth to cut to.
pub fn infer(stats: &[StyleStat]) -> Mapping {
    if stats.is_empty() {
        return Mapping {
            levels: BTreeMap::new(),
            target_depth: 1,
            confidence: 0.0,
        };
    }
    let mut levels: BTreeMap<String, u8> = BTreeMap::new();
    let mut known = 0usize;
    for stat in stats {
        if let Some(level) = stat.auto.or(stat.heading) {
            levels.insert(stat.key.clone(), level.clamp(1, 3));
            known += 1;
        }
    }
    let mut rest: Vec<&StyleStat> = stats
        .iter()
        .filter(|stat| !levels.contains_key(&stat.key))
        .collect();
    rest.sort_by(|a, b| {
        a.indent
            .cmp(&b.indent)
            .then_with(|| b.size_pt.total_cmp(&a.size_pt))
            .then_with(|| b.bold.total_cmp(&a.bold))
            .then_with(|| a.count.cmp(&b.count))
    });
    let mut next = 1u8;
    for stat in rest {
        while levels.values().any(|level| *level == next) && next < 3 {
            next += 1;
        }
        levels.insert(stat.key.clone(), next.min(3));
        next = (next + 1).min(3);
    }
    // A deeper style before a shallower one swaps them.
    let mut ordered: Vec<&StyleStat> = stats.iter().collect();
    ordered.sort_by_key(|stat| stat.first);
    for pair in ordered.windows(2) {
        let (a, b) = (pair[0].key.clone(), pair[1].key.clone());
        if let (Some(one), Some(two)) = (levels.get(&a).copied(), levels.get(&b).copied())
            && one > two
        {
            levels.insert(a, two);
            levels.insert(b, one);
        }
    }
    let depths: Vec<u8> = levels.values().copied().collect();
    let target_depth = match depths.contains(&2) {
        true => 2,
        false => 1,
    };
    let confidence = match stats.is_empty() {
        true => 0.0,
        false => 0.5 + 0.5 * known as f32 / stats.len() as f32,
    };
    Mapping {
        levels,
        target_depth,
        confidence,
    }
}

/// A stable signature for a template.
pub fn signature(stats: &[StyleStat]) -> String {
    let mut keys: Vec<String> = stats.iter().map(|stat| stat.key.clone()).collect();
    keys.sort();
    let mut text = keys.join("|");
    for stat in stats {
        text.push_str(&format!(
            ";{}:{}:{}",
            stat.key,
            bucket(stat.indent, 240),
            bucket(stat.size_pt as i32, 2)
        ));
    }
    text
}

fn bucket(value: i32, size: i32) -> i32 {
    (value as f32 / size as f32).round() as i32
}

fn auto_level(key: &str) -> Option<u8> {
    let level = key
        .strip_prefix("auto:")?
        .rsplit(':')
        .next()?
        .parse::<u8>()
        .ok()?;
    Some(level + 1)
}

fn heading_level(paragraph: &Paragraph, parsed: &Parsed) -> Option<u8> {
    if let Some(outline) = paragraph.outline {
        return Some(outline + 1);
    }
    let name = paragraph
        .style
        .as_ref()
        .and_then(|id| parsed.style_names.get(id))?;
    let digits = name
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>();
    let level = digits.parse::<u8>().ok()?;
    let lower = name.to_ascii_lowercase();
    (lower.contains("heading") || name.contains("标题")).then_some(level)
}

fn median_i32(mut values: Vec<i32>) -> i32 {
    values.sort_unstable();
    values[values.len() / 2]
}

fn median_f32(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::questions::docx::{Paragraph, Parsed};
    use crate::questions::styles;

    fn paragraph(text: &str, indent: i32, size: f32, bold: bool) -> Paragraph {
        Paragraph {
            text: text.into(),
            indent,
            size_pt: Some(size),
            bold,
            hit: styles::detect(text),
            ..Paragraph::default()
        }
    }

    #[test]
    fn fewer_indents_and_bigger_text_are_the_outer_level() {
        let parsed = Parsed {
            paragraphs: vec![
                paragraph("一、选择题", 0, 14.0, true),
                paragraph("1. 第一题", 240, 12.0, false),
                paragraph("2. 第二题", 240, 12.0, false),
            ],
            ..Parsed::default()
        };
        let stats = stats(&parsed);
        assert_eq!(stats.len(), 2);
        let mapping = infer(&stats);
        assert_eq!(mapping.level("cn_num"), Some(1));
        assert_eq!(mapping.level("arabic_dot"), Some(2));
        assert_eq!(mapping.target_depth, 2);
    }

    #[test]
    fn an_automatic_list_level_wins() {
        let parsed = Parsed {
            paragraphs: vec![
                Paragraph {
                    text: "Heading".into(),
                    hit: Some(styles::automatic("word", 0, "一、")),
                    ..Paragraph::default()
                },
                Paragraph {
                    text: "Question".into(),
                    hit: Some(styles::automatic("word", 1, "1.")),
                    ..Paragraph::default()
                },
            ],
            ..Parsed::default()
        };
        let mapping = infer(&stats(&parsed));
        assert_eq!(mapping.level("auto:word:0"), Some(1));
        assert_eq!(mapping.level("auto:word:1"), Some(2));
    }

    #[test]
    fn a_signature_ignores_order() {
        let one = vec![StyleStat {
            key: "a".into(),
            count: 1,
            indent: 240,
            size_pt: 12.0,
            bold: 0.0,
            centered: 0.0,
            first: 0,
            auto: None,
            heading: None,
            names: Vec::new(),
        }];
        let two = vec![
            one[0].clone(),
            StyleStat {
                key: "b".into(),
                ..one[0].clone()
            },
        ];
        assert_ne!(signature(&one), signature(&two));
        assert_eq!(signature(&one), signature(&one));
    }
}
