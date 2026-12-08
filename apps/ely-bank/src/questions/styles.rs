//! Question-number styles at the start of a line.

/// One line's number: its style, the number itself and where the body starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub key: String,
    pub number: String,
    /// The byte after the number and its separator.
    pub rest: usize,
}

/// The style key of `text`, if it starts with a question number.
pub fn detect(text: &str) -> Option<Hit> {
    let start = text.len() - text.trim_start().len();
    let text = &text[start..];
    if text.is_empty() {
        return None;
    }
    if let Some(hit) = cn_num(text) {
        return Some(hit);
    }
    if let Some(hit) = cn_part(text) {
        return Some(hit);
    }
    if let Some(hit) = di_ti(text) {
        return Some(hit);
    }
    if let Some(hit) = paren_arabic(text) {
        return Some(hit);
    }
    if let Some(hit) = arabic(text) {
        return Some(hit);
    }
    if let Some(hit) = circled(text) {
        return Some(hit);
    }
    if let Some(hit) = roman(text) {
        return Some(hit);
    }
    None
}

/// The number for a Word automatic list.
pub fn automatic(format: &str, level: usize, number: &str) -> Hit {
    Hit {
        key: format!("auto:{format}:{level}"),
        number: number.to_string(),
        rest: 0,
    }
}

fn cn_num(text: &str) -> Option<Hit> {
    let mut chars = text.char_indices();
    let mut end = 0;
    let mut digits = String::new();
    for (at, c) in chars.by_ref() {
        if is_cn_digit(c) {
            digits.push(c);
            end = at + c.len_utf8();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    let rest = &text[end..];
    let after = rest.chars().next()?;
    if !matches!(after, '、' | '．' | '.' | '，' | ',') {
        return None;
    }
    let rest = end + after.len_utf8();
    Some(Hit {
        key: "cn_num".into(),
        number: digits,
        rest,
    })
}

fn cn_part(text: &str) -> Option<Hit> {
    let rest = text.strip_prefix('第')?;
    let mut end = 1;
    let mut digits = String::new();
    for (at, c) in rest.char_indices() {
        if is_cn_digit(c) || c.is_ascii_digit() {
            digits.push(c);
            end = 3 + at + c.len_utf8();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    let tail = &text[end..];
    if !tail.starts_with("部分") {
        return None;
    }
    Some(Hit {
        key: "cn_part".into(),
        number: format!("第{digits}部分"),
        rest: end + "部分".len(),
    })
}

fn di_ti(text: &str) -> Option<Hit> {
    let rest = text.strip_prefix('第')?;
    let mut end = 1;
    let mut digits = String::new();
    for (at, c) in rest.char_indices() {
        if c.is_ascii_digit() {
            digits.push(c);
            end = 3 + at + c.len_utf8();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    let tail = &text[end..];
    let suffix = if tail.starts_with("小题") {
        "小题"
    } else if tail.starts_with('题') {
        "题"
    } else {
        return None;
    };
    Some(Hit {
        key: "di_ti".into(),
        number: format!("第{digits}{suffix}"),
        rest: end + suffix.len(),
    })
}

fn paren_arabic(text: &str) -> Option<Hit> {
    let open = text.chars().next()?;
    if !matches!(open, '（' | '(') {
        return None;
    }
    let mut end = open.len_utf8();
    let mut digits = String::new();
    let mut offset = 0;
    for (at, c) in text[end..].char_indices() {
        if c.is_ascii_digit() {
            digits.push(c);
            offset = at + c.len_utf8();
        } else {
            break;
        }
    }
    end += offset;
    if digits.is_empty() {
        return None;
    }
    let tail = &text[end..];
    let close = tail.chars().next()?;
    if !matches!(close, '）' | ')') {
        return None;
    }
    Some(Hit {
        key: "paren_arabic".into(),
        number: format!("{open}{digits}{close}"),
        rest: end + close.len_utf8(),
    })
}

fn arabic(text: &str) -> Option<Hit> {
    let mut end = 0;
    let mut digits = String::new();
    for (at, c) in text.char_indices() {
        if c.is_ascii_digit() {
            digits.push(c);
            end = at + c.len_utf8();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    let tail = &text[end..];
    let separator = tail.chars().next()?;
    let key = match separator {
        '、' => "arabic_ideo",
        '.' | '．' => "arabic_dot",
        ')' | '）' => "arabic_paren",
        _ => return None,
    };
    let after = &tail[separator.len_utf8()..];
    if key == "arabic_dot" {
        if after.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return None;
        }
        if digits.len() == 4
            && let Ok(year) = digits.parse::<i32>()
            && (1900..=2100).contains(&year)
        {
            return None;
        }
    }
    Some(Hit {
        key: key.into(),
        number: format!("{digits}{separator}"),
        rest: end + separator.len_utf8(),
    })
}

fn circled(text: &str) -> Option<Hit> {
    let c = text.chars().next()?;
    if !('①'..='⑳').contains(&c) {
        return None;
    }
    Some(Hit {
        key: "circled".into(),
        number: c.to_string(),
        rest: c.len_utf8(),
    })
}

fn roman(text: &str) -> Option<Hit> {
    let mut end = 0;
    let mut letters = String::new();
    for (at, c) in text.char_indices() {
        if matches!(c, 'Ⅰ' | 'Ⅱ' | 'Ⅲ' | 'Ⅳ' | 'Ⅴ' | 'Ⅵ' | 'Ⅶ' | 'Ⅷ' | 'Ⅸ' | 'Ⅹ')
        {
            letters.push(c);
            end = at + c.len_utf8();
        } else {
            break;
        }
    }
    if letters.is_empty() {
        for (at, c) in text.char_indices() {
            if matches!(c, 'I' | 'V' | 'X' | 'L' | 'C') {
                letters.push(c);
                end = at + c.len_utf8();
            } else {
                break;
            }
        }
        if letters.chars().count() < 2 {
            return None;
        }
    }
    let tail = &text[end..];
    let separator = tail.chars().next()?;
    if !matches!(separator, '.' | '．' | '、') {
        return None;
    }
    Some(Hit {
        key: "roman".into(),
        number: format!("{letters}{separator}"),
        rest: end + separator.len_utf8(),
    })
}

fn is_cn_digit(c: char) -> bool {
    matches!(
        c,
        '一' | '二'
            | '三'
            | '四'
            | '五'
            | '六'
            | '七'
            | '八'
            | '九'
            | '十'
            | '百'
            | '零'
            | '〇'
            | '两'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Option<String> {
        detect(text).map(|hit| hit.key)
    }

    #[test]
    fn the_eight_styles_are_told_apart() {
        assert_eq!(key("一、选择题").as_deref(), Some("cn_num"));
        assert_eq!(key("第一部分 听力").as_deref(), Some("cn_part"));
        assert_eq!(key("1. 单项选择").as_deref(), Some("arabic_dot"));
        assert_eq!(key("2、填空").as_deref(), Some("arabic_ideo"));
        assert_eq!(key("3）判断").as_deref(), Some("arabic_paren"));
        assert_eq!(key("（4）计算").as_deref(), Some("paren_arabic"));
        assert_eq!(key("① 阅读").as_deref(), Some("circled"));
        assert_eq!(key("Ⅱ. 阅读").as_deref(), Some("roman"));
        assert_eq!(key("第5题").as_deref(), Some("di_ti"));
    }

    #[test]
    fn years_decimals_options_and_scores_are_not_numbers() {
        assert_eq!(key("2024. 年高考").as_deref(), None);
        assert_eq!(key("3.14 是圆周率").as_deref(), None);
        assert_eq!(key("A. 选项一").as_deref(), None);
        assert_eq!(key("B．选项二").as_deref(), None);
        assert_eq!(key("（5分）").as_deref(), None);
        assert_eq!(key("第 3 页").as_deref(), None);
        assert_eq!(key("如（1）所示").as_deref(), None);
    }

    #[test]
    fn the_body_starts_after_the_number() {
        let hit = detect("1. 单项选择").expect("a number");
        assert_eq!(hit.number, "1.");
        assert_eq!(&"1. 单项选择"[hit.rest..], " 单项选择");
    }
}
