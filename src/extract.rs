//! Rule-based extraction of contact fields from OCR lines / profile text.
//!
//! Extraction is deterministic and local. Values produced here are only
//! candidates (`verified = false`) until a human accepts them.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedField {
    pub value: String,
    pub confidence: f32,
    pub rule: String,
}

const LABEL_ALIASES: [(&str, &str); 15] = [
    ("姓名", "name"),
    ("名字", "name"),
    ("昵称", "name"),
    ("备注", "remark"),
    ("公司", "company"),
    ("单位", "company"),
    ("企业", "company"),
    ("职位", "title"),
    ("职务", "title"),
    ("岗位", "title"),
    ("手机", "phone"),
    ("手机号", "phone"),
    ("电话", "phone"),
    ("邮箱", "email"),
    ("邮件", "email"),
];

const COMPANY_KEYWORDS: [&str; 15] = [
    "有限公司",
    "股份有限公司",
    "有限责任公司",
    "集团",
    "科技",
    "工作室",
    "事务所",
    "研究院",
    "大学",
    "医院",
    "银行",
    "公司",
    "工厂",
    "制造",
    "机器人",
];

const TITLE_KEYWORDS: [&str; 26] = [
    "总经理",
    "副总经理",
    "经理",
    "总监",
    "主管",
    "工程师",
    "创始人",
    "联合创始人",
    "CEO",
    "CTO",
    "COO",
    "CFO",
    "董事长",
    "总裁",
    "主任",
    "教授",
    "老师",
    "医生",
    "律师",
    "合伙人",
    "负责人",
    "专员",
    "助理",
    "设计师",
    "架构师",
    "销售",
];

pub fn normalize_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_value(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| matches!(c, '-' | '—' | '|' | ',' | '，' | ';' | '；' | '。'))
        .trim()
        .to_string()
}

pub fn normalize_phone(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let trimmed = digits
        .strip_prefix("86")
        .filter(|d| d.len() == 11)
        .unwrap_or(&digits);
    if trimmed.len() == 11 && trimmed.starts_with('1') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub fn is_likely_person_name(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    let cjk_count = s
        .chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
        .count();
    let cjk_only = cjk_count == s.chars().count();
    if cjk_only && (2..=4).contains(&cjk_count) {
        return !COMPANY_KEYWORDS.iter().any(|k| s.contains(k))
            && !TITLE_KEYWORDS.iter().any(|k| s.contains(k));
    }
    // English-looking names such as "Alice Wang" / "John".
    s.split_whitespace()
        .all(|w| w.chars().all(|c| c.is_ascii_alphabetic() || c == '.'))
        && (1..=3).contains(&s.split_whitespace().count())
        && s.chars()
            .next()
            .map(|c| c.is_ascii_uppercase())
            .unwrap_or(false)
        && s.chars().count() >= 2
}

fn label_map(label: &str) -> Option<&'static str> {
    let lower = label.trim().trim_end_matches(['：', ':']).trim();
    if lower.eq_ignore_ascii_case("e-mail")
        || lower.eq_ignore_ascii_case("email")
        || lower == "电子邮箱"
    {
        return Some("email");
    }
    if let Some((_, value)) = LABEL_ALIASES.iter().find(|(k, _)| lower == *k) {
        return Some(*value);
    }
    // Prefer the trailing noun (e.g. "公司邮箱" -> email) over the leading
    // qualifier ("公司"), then fall back to prefix matches such as "手机号码".
    if let Some((_, value)) = LABEL_ALIASES
        .iter()
        .filter(|(k, _)| lower.ends_with(k))
        .max_by_key(|(k, _)| k.chars().count())
    {
        return Some(*value);
    }
    LABEL_ALIASES
        .iter()
        .filter(|(k, _)| lower.starts_with(k))
        .max_by_key(|(k, _)| k.chars().count())
        .map(|(_, value)| *value)
}

fn put(
    out: &mut BTreeMap<String, ExtractedField>,
    key: &str,
    value: &str,
    confidence: f32,
    rule: &str,
) {
    let cleaned = clean_value(value);
    if cleaned.is_empty() {
        return;
    }
    let replace = match out.get(key) {
        Some(existing) => existing.confidence < confidence,
        None => true,
    };
    if replace {
        out.insert(
            key.to_string(),
            ExtractedField {
                value: cleaned,
                confidence,
                rule: rule.to_string(),
            },
        );
    }
}

struct ExtractRegexes {
    phone: Regex,
    email: Regex,
    labeled: Regex,
}

fn regexes() -> &'static ExtractRegexes {
    static REGEXES: OnceLock<ExtractRegexes> = OnceLock::new();
    REGEXES.get_or_init(|| ExtractRegexes {
        phone: Regex::new(r"(?:\+?86[-\s]?)?(1[3-9]\d(?:[-\s]?\d){8})").expect("valid phone regex"),
        email: Regex::new(r"([A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,})")
            .expect("valid email regex"),
        labeled: Regex::new(r"^([A-Za-z\u{4e00}-\u{9fff}\-]{1,10})\s*[:：]\s*(.+)$")
            .expect("valid label regex"),
    })
}

/// Extract candidate fields from arbitrary text (one or more lines).
pub fn extract_from_text(text: &str) -> BTreeMap<String, ExtractedField> {
    let mut out: BTreeMap<String, ExtractedField> = BTreeMap::new();
    let regexes = regexes();
    let phone_re = &regexes.phone;
    let email_re = &regexes.email;
    let labeled_re = &regexes.labeled;

    let normalized = text.replace('\r', "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(normalize_whitespace)
        .filter(|l| !l.is_empty())
        .collect();

    for line in &lines {
        if let Some(caps) = labeled_re.captures(line) {
            if let Some(key) = label_map(&caps[1]) {
                let value = caps[2].trim();
                if key == "phone" {
                    if let Some(p) = normalize_phone(value) {
                        put(&mut out, "phone", &p, 0.95, "label:phone");
                        continue;
                    }
                } else if key == "email" {
                    if let Some(m) = email_re.captures(value) {
                        put(&mut out, "email", &m[1], 0.95, "label:email");
                        continue;
                    }
                } else {
                    put(&mut out, key, value, 0.95, &format!("label:{key}"));
                    continue;
                }
            }
        }

        if !out.contains_key("phone") {
            if let Some(caps) = phone_re.captures(line) {
                if let Some(p) = normalize_phone(&caps[1]) {
                    put(&mut out, "phone", &p, 0.9, "regex:phone");
                }
            }
        }
        if !out.contains_key("email") {
            if let Some(caps) = email_re.captures(line) {
                put(&mut out, "email", &caps[1], 0.9, "regex:email");
            }
        }
        // Segmented identity lines: "张伟 | 某某科技有限公司 | 总经理"
        for sep in ['|', '｜', '·', '，', ','] {
            if line.contains(sep) {
                for seg in line.split(sep).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    classify_segment(seg, &mut out);
                }
                break;
            }
        }
        classify_segment(line, &mut out);
    }

    // If nothing labeled was found, a single short line is likely a name.
    if !out.contains_key("name") && lines.len() == 1 && is_likely_person_name(&lines[0]) {
        put(&mut out, "name", &lines[0], 0.6, "heuristic:name");
    }
    out
}

fn classify_segment(seg: &str, out: &mut BTreeMap<String, ExtractedField>) {
    let seg = seg.trim();
    if seg.is_empty() || seg.chars().count() > 60 {
        return;
    }
    if COMPANY_KEYWORDS.iter().any(|k| seg.contains(k)) {
        if !out.contains_key("company") {
            put(out, "company", seg, 0.7, "keyword:company");
        }
        return;
    }
    if TITLE_KEYWORDS.iter().any(|k| seg.contains(k)) && seg.chars().count() <= 20 {
        if !out.contains_key("title") {
            put(out, "title", seg, 0.7, "keyword:title");
        }
        return;
    }
    if !out.contains_key("name") && is_likely_person_name(seg) {
        put(out, "name", seg, 0.6, "heuristic:name");
    }
}

/// Extract from OCR lines using the average line confidence to scale results.
pub fn extract_from_lines(
    lines: &[String],
    mean_confidence: f32,
) -> BTreeMap<String, ExtractedField> {
    let text = lines.join("\n");
    let mut fields = extract_from_text(&text);
    // `f32::clamp` propagates NaN, which would turn every extracted field's
    // confidence into NaN. Fall back to the conservative floor instead.
    let scale = if mean_confidence.is_finite() {
        mean_confidence.clamp(0.3, 1.0)
    } else {
        0.3
    };
    for field in fields.values_mut() {
        field.confidence = ((field.confidence * scale) * 1000.0).round() / 1000.0;
    }
    fields
}

/// Derive a person name candidate from a page title line such as
/// "张伟 - 备注" or the list line "张伟".
pub fn extract_name_candidate(lines: &[String]) -> Option<String> {
    for line in lines {
        let head = line
            .split(['-', '—', '|', '｜', '（', '('])
            .next()
            .unwrap_or("")
            .trim();
        if is_likely_person_name(head) {
            return Some(head.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_from_lines_keeps_confidences_finite_for_non_finite_mean() {
        let fields = extract_from_lines(&["张伟".to_string()], f32::NAN);
        assert!(!fields.is_empty());
        assert!(fields.values().all(|f| f.confidence.is_finite()), "{fields:?}");
        let fields = extract_from_lines(&["张伟".to_string()], f32::INFINITY);
        assert!(fields.values().all(|f| f.confidence.is_finite()), "{fields:?}");
    }
}
