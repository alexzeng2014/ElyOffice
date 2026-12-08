//! The paragraphs, styles and automatic numbers of a DOCX.

use std::{
    collections::HashMap,
    io::{self, Read},
    path::Path,
};

use quick_xml::{
    Reader,
    events::{Event, attributes::Attributes},
};

use super::styles::{self, Hit};

/// One paragraph of the document.
#[derive(Clone, Debug, Default)]
pub struct Paragraph {
    pub text: String,
    pub style: Option<String>,
    pub outline: Option<u8>,
    pub num_id: Option<String>,
    pub ilvl: Option<u8>,
    /// Left indent in twips.
    pub indent: i32,
    pub size_pt: Option<f32>,
    pub bold: bool,
    pub centered: bool,
    /// The number Word would draw.
    pub number: Option<String>,
    /// The question number the line starts with.
    pub hit: Option<Hit>,
}

impl Paragraph {
    /// The body after the number.
    pub fn body(&self) -> &str {
        match &self.hit {
            Some(hit) => &self.text[hit.rest.min(self.text.len())..],
            None => &self.text,
        }
    }
}

/// What the parser read.
#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub paragraphs: Vec<Paragraph>,
    pub style_names: HashMap<String, String>,
}

/// Reads `path`'s document XML, styles and numbering.
pub fn read(path: &Path) -> io::Result<Parsed> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(zip_error)?;
    let document = entry(&mut zip, "word/document.xml")?;
    let styles = entry(&mut zip, "word/styles.xml").unwrap_or_default();
    let numbering = entry(&mut zip, "word/numbering.xml").unwrap_or_default();
    let style_map = parse_styles(&styles)?;
    let numbers = parse_numbering(&numbering)?;
    let mut paragraphs = parse_document(&document)?;
    let mut counters = HashMap::new();
    for paragraph in &mut paragraphs {
        apply_style(paragraph, &style_map);
        if let (Some(num_id), Some(ilvl)) = (&paragraph.num_id, paragraph.ilvl)
            && let Some(number) = numbers.number(num_id, ilvl, &mut counters)
        {
            paragraph.number = Some(number.clone());
            paragraph.hit = Some(styles::automatic("word", ilvl as usize, &number));
        }
        if paragraph.hit.is_none() {
            paragraph.hit = styles::detect(&paragraph.text);
        }
    }
    Ok(Parsed {
        paragraphs,
        style_names: style_map
            .iter()
            .map(|(id, style)| (id.clone(), style.name.clone()))
            .collect(),
    })
}

fn zip_error(error: zip::result::ZipError) -> io::Error {
    io::Error::other(format!("docx: {error}"))
}

fn entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> io::Result<String> {
    let mut file = zip.by_name(name).map_err(zip_error)?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

#[derive(Clone, Debug, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    outline: Option<u8>,
    size_pt: Option<f32>,
    bold: Option<bool>,
}

fn parse_styles(xml: &str) -> io::Result<HashMap<String, Style>> {
    let mut styles: HashMap<String, Style> = HashMap::new();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut current: Option<(String, Style)> = None;
    let mut in_p_pr = false;
    let mut in_r_pr = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_slice() {
                b"style" => {
                    let id = attr(&e, "styleId").unwrap_or_default();
                    let kind = attr(&e, "type").unwrap_or_default();
                    if kind == "paragraph" {
                        current = Some((id, Style::default()));
                    }
                }
                b"name" => {
                    if let Some((_, style)) = current.as_mut()
                        && let Some(name) = attr(&e, "val")
                    {
                        style.name = name;
                    }
                }
                b"basedOn" => {
                    if let Some((_, style)) = current.as_mut() {
                        style.based_on = attr(&e, "val");
                    }
                }
                b"pPr" => in_p_pr = true,
                b"rPr" => in_r_pr = true,
                b"outlineLvl" if in_p_pr => {
                    if let Some((_, style)) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        style.outline = Some(value);
                    }
                }
                b"sz" if in_r_pr => {
                    if let Some((_, style)) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse::<f32>().ok())
                    {
                        style.size_pt = Some(value / 2.0);
                    }
                }
                b"b" if in_r_pr => {
                    if let Some((_, style)) = current.as_mut() {
                        style.bold = Some(attr(&e, "val").as_deref() != Some("0"));
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local(&e).as_slice() {
                b"outlineLvl" if in_p_pr => {
                    if let Some((_, style)) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        style.outline = Some(value);
                    }
                }
                b"sz" if in_r_pr => {
                    if let Some((_, style)) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse::<f32>().ok())
                    {
                        style.size_pt = Some(value / 2.0);
                    }
                }
                b"b" if in_r_pr => {
                    if let Some((_, style)) = current.as_mut() {
                        style.bold = Some(attr(&e, "val").as_deref() != Some("0"));
                    }
                }
                _ => {}
            },
            Ok(Event::End(e)) => match local_bytes(e.name().as_ref()) {
                b"style" => {
                    if let Some((id, style)) = current.take() {
                        styles.insert(id, style);
                    }
                }
                b"rPr" => in_r_pr = false,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(error) => return Err(io::Error::other(format!("styles.xml: {error}"))),
            _ => {}
        }
    }
    Ok(styles)
}

fn apply_style(paragraph: &mut Paragraph, styles: &HashMap<String, Style>) {
    let Some(id) = paragraph.style.clone() else {
        return;
    };
    let mut seen = Vec::new();
    let mut at = Some(id);
    while let Some(style_id) = at {
        if seen.contains(&style_id) {
            break;
        }
        seen.push(style_id.clone());
        let Some(style) = styles.get(&style_id) else {
            break;
        };
        if paragraph.outline.is_none() {
            paragraph.outline = style.outline;
        }
        if paragraph.size_pt.is_none() {
            paragraph.size_pt = style.size_pt;
        }
        if !paragraph.bold {
            paragraph.bold = style.bold.unwrap_or(false);
        }
        at = style.based_on.clone();
    }
}

#[derive(Clone, Debug)]
struct Level {
    start: i32,
    format: String,
    text: String,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            start: 1,
            format: "decimal".into(),
            text: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Abstract {
    levels: HashMap<u8, Level>,
}

#[derive(Clone, Debug, Default)]
struct Numbering {
    abstracts: HashMap<String, Abstract>,
    nums: HashMap<String, String>,
}

impl Numbering {
    fn number(&self, num_id: &str, ilvl: u8, counters: &mut HashMap<u8, i32>) -> Option<String> {
        let abstract_id = self.nums.get(num_id)?;
        let abstract_num = self.abstracts.get(abstract_id)?;
        let level = abstract_num.levels.get(&ilvl)?;
        counters.retain(|at, _| *at <= ilvl);
        counters
            .entry(ilvl)
            .and_modify(|value| *value += 1)
            .or_insert(level.start);
        let mut text = level.text.clone();
        for (at, level) in &abstract_num.levels {
            let value = counters.get(at).copied().unwrap_or(level.start);
            text = text.replace(
                &format!("%{}", at + 1),
                &format_number(value, &level.format),
            );
        }
        Some(text)
    }
}

fn parse_numbering(xml: &str) -> io::Result<Numbering> {
    let mut numbering = Numbering::default();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut abstract_id = None;
    let mut level: Option<(u8, Level)> = None;
    let mut num: Option<(String, String)> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_slice() {
                b"abstractNum" => abstract_id = attr(&e, "abstractNumId"),
                b"lvl" => {
                    let ilvl = attr(&e, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                    level = Some((ilvl, Level::default()));
                }
                b"start" => {
                    if let Some((_, level)) = level.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        level.start = value;
                    }
                }
                b"numFmt" => {
                    if let Some((_, level)) = level.as_mut()
                        && let Some(value) = attr(&e, "val")
                    {
                        level.format = value;
                    }
                }
                b"lvlText" => {
                    if let Some((_, level)) = level.as_mut()
                        && let Some(value) = attr(&e, "val")
                    {
                        level.text = value;
                    }
                }
                b"num" => num = Some((attr(&e, "numId").unwrap_or_default(), String::new())),
                b"abstractNumId" => {
                    if let Some((_, abstract_id)) = num.as_mut()
                        && let Some(value) = attr(&e, "val")
                    {
                        *abstract_id = value;
                    }
                }
                _ => {}
            },
            Ok(Event::End(e)) => match local_bytes(e.name().as_ref()) {
                b"lvl" => {
                    if let (Some(id), Some((ilvl, level))) = (&abstract_id, level.take()) {
                        numbering
                            .abstracts
                            .entry(id.clone())
                            .or_default()
                            .levels
                            .insert(ilvl, level);
                    }
                }
                b"abstractNum" => abstract_id = None,
                b"num" => {
                    if let Some((id, abstract_id)) = num.take() {
                        numbering.nums.insert(id, abstract_id);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(error) => return Err(io::Error::other(format!("numbering.xml: {error}"))),
            _ => {}
        }
    }
    Ok(numbering)
}

fn parse_document(xml: &str) -> io::Result<Vec<Paragraph>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut paragraphs = Vec::new();
    let mut current: Option<Paragraph> = None;
    let mut in_t = false;
    let mut in_r_pr = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match local(&e).as_slice() {
                b"p" => current = Some(Paragraph::default()),
                b"rPr" => in_r_pr = true,
                b"pStyle" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.style = attr(&e, "val");
                    }
                }
                b"outlineLvl" => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        paragraph.outline = Some(value);
                    }
                }
                b"ilvl" => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        paragraph.ilvl = Some(value);
                    }
                }
                b"numId" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.num_id = attr(&e, "val");
                    }
                }
                b"ind" => {
                    if let Some(paragraph) = current.as_mut() {
                        let value = attr(&e, "left")
                            .or_else(|| attr(&e, "start"))
                            .or_else(|| attr(&e, "firstLine"))
                            .and_then(|v| v.parse().ok());
                        if let Some(value) = value {
                            paragraph.indent = value;
                        }
                    }
                }
                b"sz" if in_r_pr => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse::<f32>().ok())
                    {
                        paragraph.size_pt = Some(value / 2.0);
                    }
                }
                b"b" if in_r_pr => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.bold = attr(&e, "val").as_deref() != Some("0");
                    }
                }
                b"jc" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.centered = attr(&e, "val").as_deref() == Some("center");
                    }
                }
                b"t" => in_t = true,
                b"tab" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.text.push('\t');
                    }
                }
                b"br" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.text.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local(&e).as_slice() {
                b"pStyle" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.style = attr(&e, "val");
                    }
                }
                b"outlineLvl" => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        paragraph.outline = Some(value);
                    }
                }
                b"ilvl" => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse().ok())
                    {
                        paragraph.ilvl = Some(value);
                    }
                }
                b"numId" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.num_id = attr(&e, "val");
                    }
                }
                b"ind" => {
                    if let Some(paragraph) = current.as_mut() {
                        let value = attr(&e, "left")
                            .or_else(|| attr(&e, "start"))
                            .or_else(|| attr(&e, "firstLine"))
                            .and_then(|v| v.parse().ok());
                        if let Some(value) = value {
                            paragraph.indent = value;
                        }
                    }
                }
                b"sz" if in_r_pr => {
                    if let Some(paragraph) = current.as_mut()
                        && let Some(value) = attr(&e, "val").and_then(|v| v.parse::<f32>().ok())
                    {
                        paragraph.size_pt = Some(value / 2.0);
                    }
                }
                b"b" if in_r_pr => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.bold = attr(&e, "val").as_deref() != Some("0");
                    }
                }
                b"jc" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.centered = attr(&e, "val").as_deref() == Some("center");
                    }
                }
                b"tab" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.text.push('\t');
                    }
                }
                b"br" => {
                    if let Some(paragraph) = current.as_mut() {
                        paragraph.text.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Text(e)) if in_t => {
                if let Some(paragraph) = current.as_mut() {
                    let decoded = e.decode().unwrap_or_default().into_owned();
                    let text = quick_xml::escape::unescape(&decoded)
                        .map(|text| text.into_owned())
                        .unwrap_or(decoded);
                    paragraph.text.push_str(&text);
                }
            }
            Ok(Event::End(e)) => match local_bytes(e.name().as_ref()) {
                b"p" => {
                    if let Some(paragraph) = current.take()
                        && (!paragraph.text.trim().is_empty() || paragraph.number.is_some())
                    {
                        paragraphs.push(paragraph);
                    }
                }
                b"rPr" => in_r_pr = false,
                b"t" => in_t = false,
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(error) => return Err(io::Error::other(format!("document.xml: {error}"))),
            _ => {}
        }
    }
    Ok(paragraphs)
}

fn format_number(value: i32, format: &str) -> String {
    match format {
        "decimal" | "decimalHalfWidth" => value.to_string(),
        "chineseCounting" | "chineseCountingThousand" | "chineseLegalSimplified" => chinese(value),
        "lowerLetter" => letter(value, false),
        "upperLetter" => letter(value, true),
        "lowerRoman" => roman(value, false),
        "upperRoman" => roman(value, true),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => {
            char::from_u32(0x2460 + (value - 1).clamp(0, 19) as u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| value.to_string())
        }
        _ => value.to_string(),
    }
}

fn chinese(value: i32) -> String {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    if !(1..=99).contains(&value) {
        return value.to_string();
    }
    let tens = value / 10;
    let ones = value % 10;
    let mut out = String::new();
    if tens > 0 {
        if tens > 1 {
            out.push_str(DIGITS[tens as usize]);
        }
        out.push('十');
    }
    if ones > 0 {
        out.push_str(DIGITS[ones as usize]);
    }
    out
}

fn letter(value: i32, upper: bool) -> String {
    let value = value.clamp(1, 26) as u8;
    let c = (b'a' + value - 1) as char;
    match upper {
        true => c.to_ascii_uppercase().to_string(),
        false => c.to_string(),
    }
}

fn roman(value: i32, upper: bool) -> String {
    const STEPS: [(i32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut value = value.max(1);
    let mut out = String::new();
    for (step, text) in STEPS {
        while value >= step {
            out.push_str(text);
            value -= step;
        }
    }
    match upper {
        true => out.to_ascii_uppercase(),
        false => out,
    }
}

fn local(e: &quick_xml::events::BytesStart<'_>) -> Vec<u8> {
    e.local_name().as_ref().to_vec()
}

fn local_bytes(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|byte| *byte == b':') {
        Some(at) => &name[at + 1..],
        None => name,
    }
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    attr_of(&e.attributes(), name)
}

fn attr_of(attributes: &Attributes<'_>, name: &str) -> Option<String> {
    attributes.clone().flatten().find_map(|attribute| {
        (attribute.key.local_name().as_ref() == name.as_bytes())
            .then(|| String::from_utf8_lossy(&attribute.value).into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/office")
            .join(name)
    }

    #[test]
    fn a_real_docx_yields_its_paragraphs() {
        let parsed = read(&fixture("t.docx")).expect("the docx reads");
        assert!(!parsed.paragraphs.is_empty());
        let text = parsed
            .paragraphs
            .iter()
            .map(Paragraph::body)
            .collect::<String>();
        assert!(text.contains("BUNDLE"), "{text:?}");
    }

    #[test]
    fn chinese_and_roman_numbers_are_written() {
        assert_eq!(chinese(1), "一");
        assert_eq!(chinese(10), "十");
        assert_eq!(chinese(21), "二十一");
        assert_eq!(roman(4, false), "iv");
        assert_eq!(letter(2, true), "B");
    }
}
