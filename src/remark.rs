//! Deterministic remark (备注) generation following the unified rule
//! `姓名-公司名称-职位`, with personal-relation, fallback and conflict rules.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use regex::Regex;

use crate::models::{
    ContactField, ContactProfile, RemarkProposal, RemarkRule, RemarkStatus, SourceType,
};

fn build_vars(contact: &ContactProfile) -> BTreeMap<String, String> {
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let text = |v: Option<&str>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(v) = text(contact.field_value("name")) {
        vars.insert("name".into(), v);
    }
    if let Some(v) = text(contact.field_value("company")) {
        vars.insert("company".into(), v);
    }
    if let Some(v) = text(contact.field_value("title")) {
        vars.insert("title".into(), v);
    }
    if let Some(v) = text(contact.field_value("industry")) {
        vars.insert("industry".into(), v);
    }
    if let Some(v) = text(contact.field_value("phone")) {
        vars.insert("phone".into(), v);
    }
    if let Some(v) = text(contact.field_value("email")) {
        vars.insert("email".into(), v);
    }
    if let Some(v) =
        text(contact.field_value("relationship")).or_else(|| relation_text(&contact.relation))
    {
        vars.insert("relationship".into(), v);
    }
    if let Some(v) = text(contact.nickname.value.as_deref()) {
        vars.insert("nickname".into(), v);
    }
    vars
}

fn relation_text(relation: &str) -> Option<String> {
    match relation.trim().to_lowercase().as_str() {
        "personal" | "friend" | "朋友" => Some("朋友".to_string()),
        "colleague" | "同事" => Some("同事".to_string()),
        "classmate" | "同学" => Some("同学".to_string()),
        "family" | "家人" | "亲戚" => Some("家人".to_string()),
        "teacher" | "老师" => Some("老师".to_string()),
        _ => None,
    }
}

fn is_personal(contact: &ContactProfile) -> bool {
    // Only the explicit relation flag selects the personal template; a
    // `relationship` field value (e.g. "朋友") is just data that the normal
    // template / fallback chain can use.
    let rel = contact.relation.trim().to_lowercase();
    matches!(
        rel.as_str(),
        "personal" | "friend" | "colleague" | "classmate" | "family" | "teacher"
    )
}

const MISSING: &str = "\u{0}";

fn placeholder_re() -> &'static Regex {
    static PLACEHOLDER: OnceLock<Regex> = OnceLock::new();
    PLACEHOLDER.get_or_init(|| Regex::new(r"\{([a-z_]+)\}").expect("valid placeholder regex"))
}

enum TemplatePart {
    Lit(String),
    Val(String),
    Missing,
}

fn strip_trailing_separator(s: &mut String, separator: &str) -> bool {
    if separator.is_empty() {
        return false;
    }
    let end = s.trim_end_matches(char::is_whitespace).len();
    if !s[..end].ends_with(separator) {
        return false;
    }
    s.truncate(end - separator.len());
    while s.ends_with(char::is_whitespace) {
        s.pop();
    }
    true
}

fn strip_leading_separator(s: &mut String, separator: &str) -> bool {
    if separator.is_empty() {
        return false;
    }
    let trimmed = s.trim_start_matches(char::is_whitespace);
    if !trimmed.starts_with(separator) {
        return false;
    }
    *s = trimmed[separator.len()..]
        .trim_start_matches(char::is_whitespace)
        .to_string();
    true
}

fn collapse_literal_separators(s: &mut String, separator: &str) {
    if separator.is_empty() {
        return;
    }
    let doubled = format!("{separator}{separator}");
    while s.contains(&doubled) {
        *s = s.replace(&doubled, separator);
    }
}

/// Render a template in a single pass, omitting placeholders without values
/// and collapsing the separators they would leave behind.
///
/// Missing values are removed as template tokens before the final string is
/// assembled, so separator cleanup never rewrites punctuation or doubled
/// characters that belong to an actual value (for example a company name
/// ending in `.` when the rule separator is `.`).
pub fn render_optional(template: &str, vars: &BTreeMap<String, String>, separator: &str) -> String {
    let mut parts: Vec<TemplatePart> = Vec::new();
    let mut last = 0;
    for caps in placeholder_re().captures_iter(template) {
        let Some(m) = caps.get(0) else { continue };
        if m.start() > last {
            parts.push(TemplatePart::Lit(template[last..m.start()].to_string()));
        }
        match vars.get(&caps[1]) {
            Some(value) => parts.push(TemplatePart::Val(value.clone())),
            None => parts.push(TemplatePart::Missing),
        }
        last = m.end();
    }
    if last < template.len() {
        parts.push(TemplatePart::Lit(template[last..].to_string()));
    }

    let had_missing = parts.iter().any(|p| matches!(p, TemplatePart::Missing));
    if had_missing {
        let mut i = 0;
        while i < parts.len() {
            if matches!(parts[i], TemplatePart::Missing) {
                let mut removed_separator = false;
                if i > 0 {
                    if let TemplatePart::Lit(lit) = &mut parts[i - 1] {
                        removed_separator = strip_trailing_separator(lit, separator);
                    }
                }
                if !removed_separator && i + 1 < parts.len() {
                    if let TemplatePart::Lit(lit) = &mut parts[i + 1] {
                        strip_leading_separator(lit, separator);
                    }
                }
                parts.remove(i);
            } else {
                i += 1;
            }
        }
    }

    let mut segments: Vec<TemplatePart> = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Lit(text) => {
                if let Some(TemplatePart::Lit(prev)) = segments.last_mut() {
                    prev.push_str(&text);
                } else {
                    segments.push(TemplatePart::Lit(text));
                }
            }
            TemplatePart::Val(value) => segments.push(TemplatePart::Val(value)),
            TemplatePart::Missing => {}
        }
    }
    for part in &mut segments {
        if let TemplatePart::Lit(lit) = part {
            collapse_literal_separators(lit, separator);
        }
    }
    if had_missing {
        if let Some(TemplatePart::Lit(lit)) = segments.first_mut() {
            *lit = lit
                .trim_matches(|c: char| separator.contains(c) || c.is_whitespace())
                .to_string();
        }
        if let Some(TemplatePart::Lit(lit)) = segments.last_mut() {
            *lit = lit
                .trim_matches(|c: char| separator.contains(c) || c.is_whitespace())
                .to_string();
        }
    }
    let mut rendered = String::with_capacity(template.len() + 32);
    for part in segments {
        match part {
            TemplatePart::Lit(lit) => rendered.push_str(&lit),
            TemplatePart::Val(value) => rendered.push_str(&value),
            TemplatePart::Missing => {}
        }
    }
    rendered.trim().to_string()
}

/// Render a fallback template only when every placeholder has a value.
pub fn render_strict(template: &str, vars: &BTreeMap<String, String>) -> Option<String> {
    let mut out = String::with_capacity(template.len() + 32);
    let mut last = 0;
    let mut used_any = false;
    for caps in placeholder_re().captures_iter(template) {
        let Some(m) = caps.get(0) else { continue };
        out.push_str(&template[last..m.start()]);
        let value = vars.get(&caps[1])?;
        out.push_str(value);
        last = m.end();
        used_any = true;
    }
    out.push_str(&template[last..]);
    if used_any && !out.contains(MISSING) {
        Some(out.trim().to_string())
    } else {
        None
    }
}

fn sanitize(raw: &str) -> (String, bool) {
    let mut cleaned = String::with_capacity(raw.len());
    let mut invalid = false;
    let mut last_space = false;
    for c in raw.chars() {
        if c == '\n' || c == '\r' || c == '\t' {
            invalid = true;
            continue;
        }
        if c.is_control() {
            invalid = true;
            continue;
        }
        if c == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        cleaned.push(c);
    }
    (cleaned.trim().to_string(), invalid)
}

fn current_remark(contact: &ContactProfile) -> Option<String> {
    contact
        .remark
        .value
        .as_deref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Generate a remark proposal for one contact according to `rule`.
pub fn propose_remark(contact: &ContactProfile, rule: &RemarkRule) -> RemarkProposal {
    let current = current_remark(contact);
    let display = contact.display_name();
    let vars = build_vars(contact);
    let Some(name) = vars.get("name") else {
        return RemarkProposal {
            contact_id: contact.id.clone(),
            display_name: display,
            current_remark: current,
            proposed_remark: None,
            status: RemarkStatus::MissingName,
            reasons: vec!["缺少姓名，无法生成备注".to_string()],
        };
    };
    let _ = name;
    let mut reasons: Vec<String> = Vec::new();

    let raw = if is_personal(contact) {
        reasons.push("个人关系联系人使用个人模板".to_string());
        render_optional(&rule.personal_template, &vars, &rule.separator)
    } else {
        render_optional(&rule.template, &vars, &rule.separator)
    };

    let mut candidate = raw.clone();
    let only_name = candidate.is_empty() || candidate == vars["name"];
    if only_name && !is_personal(contact) {
        for fallback in &rule.fallbacks {
            if let Some(rendered) = render_strict(fallback, &vars) {
                if rendered != vars["name"] {
                    candidate = rendered;
                    reasons.push(format!("主模板信息不足，使用回退模板 {fallback}"));
                    break;
                }
            }
        }
        if candidate.is_empty() {
            candidate = vars["name"].clone();
            reasons.push("仅保留姓名".to_string());
        }
    }
    if candidate.is_empty() {
        candidate = vars["name"].clone();
    }

    let (cleaned, had_invalid) = sanitize(&candidate);
    if had_invalid {
        reasons.push("包含换行/控制字符，已剔除".to_string());
    }
    if cleaned.is_empty() {
        return RemarkProposal {
            contact_id: contact.id.clone(),
            display_name: display,
            current_remark: current,
            proposed_remark: None,
            status: RemarkStatus::MissingName,
            reasons,
        };
    }
    if cleaned.chars().count() > rule.max_length {
        reasons.push(format!(
            "长度 {} 超过上限 {}",
            cleaned.chars().count(),
            rule.max_length
        ));
        return RemarkProposal {
            contact_id: contact.id.clone(),
            display_name: display,
            current_remark: current,
            proposed_remark: None,
            status: RemarkStatus::TooLong,
            reasons,
        };
    }
    if current.as_deref() == Some(cleaned.as_str()) {
        return RemarkProposal {
            contact_id: contact.id.clone(),
            display_name: display,
            current_remark: current,
            proposed_remark: Some(cleaned),
            status: RemarkStatus::Unchanged,
            reasons,
        };
    }
    RemarkProposal {
        contact_id: contact.id.clone(),
        display_name: display,
        current_remark: current,
        proposed_remark: Some(cleaned),
        status: RemarkStatus::Ok,
        reasons,
    }
}

/// Flag proposals that would collide with another contact's existing remark
/// or with each other.
pub fn apply_conflict_checks(profiles: &[ContactProfile], proposals: &mut [RemarkProposal]) {
    let mut existing: HashMap<String, String> = HashMap::new();
    for profile in profiles {
        if let Some(v) = current_remark(profile) {
            existing.insert(v, profile.id.clone());
        }
    }
    let mut proposed_counts: HashMap<String, usize> = HashMap::new();
    for p in proposals.iter() {
        if let (RemarkStatus::Ok, Some(value)) = (p.status, p.proposed_remark.as_ref()) {
            *proposed_counts.entry(value.clone()).or_insert(0) += 1;
        }
    }
    for p in proposals.iter_mut() {
        if p.status != RemarkStatus::Ok {
            continue;
        }
        let Some(value) = p.proposed_remark.clone() else {
            continue;
        };
        if let Some(owner) = existing.get(&value) {
            if *owner != p.contact_id {
                p.status = RemarkStatus::Conflict;
                p.reasons.push(format!("与已有联系人备注「{value}」冲突"));
                continue;
            }
        }
        if proposed_counts.get(&value).copied().unwrap_or(0) > 1 {
            p.status = RemarkStatus::Conflict;
            p.reasons.push(format!("多个联系人生成相同备注「{value}」"));
        }
    }
}

/// Propose remarks for a batch of contacts, then run conflict checks.
pub fn propose_batch(profiles: &[ContactProfile], rule: &RemarkRule) -> Vec<RemarkProposal> {
    let mut proposals: Vec<RemarkProposal> =
        profiles.iter().map(|c| propose_remark(c, rule)).collect();
    apply_conflict_checks(profiles, &mut proposals);
    proposals
}

/// Apply an approved remark to a contact (records USER provenance).
pub fn apply_remark(contact: &mut ContactProfile, new_remark: &str, confirmed_by: &str) {
    if let Ok(field) = ContactField::observed(
        new_remark,
        SourceType::User,
        &format!("remark rule confirmed by {confirmed_by}"),
        None,
        1.0,
    ) {
        contact.remark = field;
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;

    #[test]
    fn render_optional_does_not_expand_placeholders_from_values() {
        let mut vars = BTreeMap::new();
        vars.insert("name".to_string(), "张三".to_string());
        vars.insert("company".to_string(), "{title}".to_string());
        assert_eq!(
            render_optional("{name}-{company}-{title}", &vars, "-"),
            "张三-{title}"
        );
    }

    #[test]
    fn render_optional_treats_separator_as_literal_text() {
        let mut vars = BTreeMap::new();
        vars.insert("name".to_string(), "A".to_string());
        vars.insert("company".to_string(), "B".to_string());
        assert_eq!(
            render_optional("{name}.{title}.{company}", &vars, "."),
            "A.B"
        );
        let mut vars_plus = BTreeMap::new();
        vars_plus.insert("name".to_string(), "A".to_string());
        vars_plus.insert("company".to_string(), "B".to_string());
        assert_eq!(
            render_optional("{name}+{title}+{company}", &vars_plus, "+"),
            "A+B"
        );
    }

    #[test]
    fn render_optional_preserves_separator_punctuation_in_values() {
        let mut vars = BTreeMap::new();
        vars.insert("name".to_string(), "A".to_string());
        vars.insert("company".to_string(), "Acme..Ltd.".to_string());
        assert_eq!(
            render_optional("{name}.{title}.{company}", &vars, "."),
            "A.Acme..Ltd."
        );
        let mut vars = BTreeMap::new();
        vars.insert("name".to_string(), "A".to_string());
        vars.insert("company".to_string(), "B-".to_string());
        assert_eq!(
            render_optional("{name}-{title}-{company}", &vars, "-"),
            "A-B-"
        );
        assert_eq!(
            render_optional("{name} - {title} - {company}", &vars, "-"),
            "A - B-"
        );
    }

    #[test]
    fn render_strict_requires_every_placeholder() {
        let mut vars = BTreeMap::new();
        vars.insert("name".to_string(), "A".to_string());
        assert_eq!(render_strict("{name}-{title}", &vars), None);
        vars.insert("title".to_string(), "CTO".to_string());
        assert_eq!(
            render_strict("{name}-{title}", &vars).as_deref(),
            Some("A-CTO")
        );
    }
}
