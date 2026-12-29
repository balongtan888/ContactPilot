//! Read-only duplicate contact detection and merge preview.
//!
//! Detects candidate duplicate contacts by normalized phone / email, identical
//! display name, or same name with an equal or similar company. It never
//! modifies the database; the merge preview only shows what a future confirmed
//! merge could look like.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::models::{ContactProfile, PROFILE_FIELD_KEYS};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateContact {
    pub id: String,
    pub platform: String,
    pub platform_key: String,
    pub display_name: String,
    pub name: Option<String>,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergePreview {
    pub fields: BTreeMap<String, String>,
    pub tags: Vec<String>,
    pub source_contact_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub group_id: String,
    /// Detection reasons: `phone`, `email`, `same_name`,
    /// `same_name_and_company`, `same_name_similar_company`.
    pub reasons: Vec<String>,
    pub confidence: f32,
    pub contacts: Vec<DuplicateContact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_preview: Option<MergePreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub total_contacts: usize,
    pub total_groups: usize,
    pub groups: Vec<DuplicateGroup>,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.parent[r] != r {
            r = self.parent[r];
        }
        let mut c = x;
        while self.parent[c] != c {
            let next = self.parent[c];
            self.parent[c] = r;
            c = next;
        }
        r
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

fn norm_text(s: &str) -> String {
    s.trim().to_lowercase()
}

/// Digits-only phone normalisation; strips a leading `86` country code from
/// 13-digit mainland numbers and separators such as spaces / dashes / `+`.
pub fn normalize_phone(s: &str) -> String {
    let mut digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 13 && digits.starts_with("86") {
        // Drop the country code in place instead of allocating a new String.
        digits.drain(..2);
    }
    if digits.len() < 7 {
        String::new()
    } else {
        digits
    }
}

fn normalize_company(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

fn bigram_set(s: &str) -> BTreeSet<(char, char)> {
    let chars: Vec<char> = s.chars().collect();
    let mut set = BTreeSet::new();
    for w in chars.windows(2) {
        set.insert((w[0], w[1]));
    }
    set
}

fn companies_similar_precomputed(
    a: &str,
    b: &str,
    a_chars: usize,
    b_chars: usize,
    sa: Option<&BTreeSet<(char, char)>>,
    sb: Option<&BTreeSet<(char, char)>>,
) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    if (a_chars >= 2 && b.contains(a)) || (b_chars >= 2 && a.contains(b)) {
        return true;
    }
    let (Some(sa), Some(sb)) = (sa, sb) else {
        return false;
    };
    if sa.is_empty() || sb.is_empty() {
        return false;
    }
    let inter = sa.intersection(sb).count() as f32;
    let min_len = sa.len().min(sb.len()) as f32;
    inter / min_len >= 0.6
}

fn summary(p: &ContactProfile) -> DuplicateContact {
    DuplicateContact {
        id: p.id.clone(),
        platform: p.platform.clone(),
        platform_key: p.platform_key.clone(),
        display_name: p.display_name(),
        name: p.field_value("name").map(str::to_string),
        company: p.field_value("company").map(str::to_string),
        phone: p.field_value("phone").map(str::to_string),
        email: p.field_value("email").map(str::to_string),
        tags: p.tags.clone(),
    }
}

fn build_merge_preview(members: &[&ContactProfile]) -> MergePreview {
    let mut fields = BTreeMap::new();
    for key in PROFILE_FIELD_KEYS {
        if let Some(v) = members
            .iter()
            .filter_map(|p| p.field_value(key))
            .map(str::trim)
            .find(|v| !v.is_empty())
        {
            fields.insert(key.to_string(), v.to_string());
        }
    }
    let mut tags = BTreeSet::new();
    for p in members {
        for t in &p.tags {
            tags.insert(t.clone());
        }
    }
    let mut source_contact_ids: Vec<String> = members.iter().map(|p| p.id.clone()).collect();
    source_contact_ids.sort();
    MergePreview {
        fields,
        tags: tags.into_iter().collect(),
        source_contact_ids,
    }
}

/// Finds candidate duplicate contacts. `include_merge_preview` adds a
/// read-only merge proposal per group (fills missing fields from the group).
pub fn find_duplicates(
    contacts: &[ContactProfile],
    include_merge_preview: bool,
) -> DuplicateReport {
    let n = contacts.len();
    let mut uf = UnionFind::new(n);
    // (i, j, reason, confidence)
    let mut edges: Vec<(usize, usize, &'static str, f32)> = Vec::new();

    let mut by_phone: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut by_email: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    // Normalize each company once (and build its bigram set once). The old
    // same-name comparison normalized both companies and rebuilt two BTreeSets
    // for every pair, which was O(k^2) work for a group of k namesakes.
    let mut company_norm: Vec<String> = Vec::with_capacity(n);
    let mut company_chars: Vec<usize> = Vec::with_capacity(n);
    let mut company_bigrams: Vec<Option<BTreeSet<(char, char)>>> = Vec::with_capacity(n);

    for p in contacts {
        let norm = p
            .field_value("company")
            .map(normalize_company)
            .unwrap_or_default();
        company_chars.push(norm.chars().count());
        company_bigrams.push(if norm.is_empty() {
            None
        } else {
            Some(bigram_set(&norm))
        });
        company_norm.push(norm);
    }

    for (i, p) in contacts.iter().enumerate() {
        if let Some(phone) = p.field_value("phone") {
            let norm = normalize_phone(phone);
            if !norm.is_empty() {
                by_phone.entry(norm).or_default().push(i);
            }
        }
        if let Some(email) = p.field_value("email") {
            let norm = norm_text(email);
            if norm.contains('@') {
                by_email.entry(norm).or_default().push(i);
            }
        }
        if let Some(name) = p.field_value("name") {
            let norm = norm_text(name);
            if !norm.is_empty() {
                by_name.entry(norm).or_default().push(i);
            }
        }
    }

    for members in by_phone.values() {
        for w in members.windows(2) {
            uf.union(w[0], w[1]);
            edges.push((w[0], w[1], "phone", 0.95));
        }
    }
    for members in by_email.values() {
        for w in members.windows(2) {
            uf.union(w[0], w[1]);
            edges.push((w[0], w[1], "email", 0.95));
        }
    }
    for members in by_name.values() {
        for a in 0..members.len() {
            for b in (a + 1)..members.len() {
                let (i, j) = (members[a], members[b]);
                uf.union(i, j);
                let ca = company_norm[i].as_str();
                let cb = company_norm[j].as_str();
                if ca.is_empty() || cb.is_empty() {
                    edges.push((i, j, "same_name", 0.6));
                } else if ca == cb {
                    edges.push((i, j, "same_name_and_company", 0.9));
                } else if companies_similar_precomputed(
                    ca,
                    cb,
                    company_chars[i],
                    company_chars[j],
                    company_bigrams[i].as_ref(),
                    company_bigrams[j].as_ref(),
                ) {
                    edges.push((i, j, "same_name_similar_company", 0.75));
                } else {
                    edges.push((i, j, "same_name", 0.6));
                }
            }
        }
    }

    let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut root_of: Vec<usize> = Vec::with_capacity(n);
    for i in 0..n {
        let root = uf.find(i);
        root_of.push(root);
        components.entry(root).or_default().push(i);
    }
    // Bucket edges by final component root once: O(edges) instead of scanning
    // every edge once per duplicate group (quadratic when many groups exist).
    let mut edges_by_root: HashMap<usize, Vec<usize>> = HashMap::new();
    for (idx, (i, _j, _reason, _conf)) in edges.iter().enumerate() {
        edges_by_root.entry(root_of[*i]).or_default().push(idx);
    }
    let mut groups: Vec<DuplicateGroup> = Vec::new();
    for (root, mut members) in components {
        if members.len() < 2 {
            continue;
        }
        let mut reasons: BTreeSet<&'static str> = BTreeSet::new();
        let mut confidence: f32 = 0.0;
        if let Some(indices) = edges_by_root.get(&root) {
            for &edge_idx in indices {
                let (_i, _j, reason, conf) = &edges[edge_idx];
                reasons.insert(*reason);
                if *conf > confidence {
                    confidence = *conf;
                }
            }
        }
        let mut contacts_out: Vec<DuplicateContact> =
            members.iter().map(|&i| summary(&contacts[i])).collect();
        contacts_out.sort_by(|a, b| a.id.cmp(&b.id));
        members.sort_by(|&a, &b| contacts[a].id.cmp(&contacts[b].id));
        let merge_preview = if include_merge_preview {
            Some(build_merge_preview(
                &members.iter().map(|&i| &contacts[i]).collect::<Vec<_>>(),
            ))
        } else {
            None
        };
        groups.push(DuplicateGroup {
            group_id: String::new(),
            reasons: reasons.into_iter().map(str::to_string).collect(),
            confidence,
            contacts: contacts_out,
            merge_preview,
        });
    }
    // Strongest groups first.
    groups.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.contacts.len().cmp(&a.contacts.len()))
            .then_with(|| a.contacts[0].id.cmp(&b.contacts[0].id))
    });
    for (idx, g) in groups.iter_mut().enumerate() {
        g.group_id = format!("dup_{:03}", idx + 1);
    }
    DuplicateReport {
        total_contacts: n,
        total_groups: groups.len(),
        groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SourceType;

    fn contact(id: &str, name: &str, company: &str, phone: &str) -> ContactProfile {
        let mut p = ContactProfile::new("wechat", id);
        p.id = id.to_string();
        if !name.is_empty() {
            p.set_observed("name", name, SourceType::Platform, "test", None, 0.9)
                .unwrap();
        }
        if !company.is_empty() {
            p.set_observed("company", company, SourceType::Platform, "test", None, 0.9)
                .unwrap();
        }
        if !phone.is_empty() {
            p.set_observed("phone", phone, SourceType::Platform, "test", None, 0.9)
                .unwrap();
        }
        p
    }

    #[test]
    fn detects_phone_and_name_company_duplicates() {
        let contacts = vec![
            contact("ct_a", "张三", "重庆佳星哲科技有限公司", "138-0000-0000"),
            contact("ct_b", "张三", "重庆佳星哲科技有限公司", "+86 13800000000"),
            contact("ct_c", "李四", "别的公司", "13900000000"),
        ];
        let r = find_duplicates(&contacts, false);
        assert_eq!(r.total_groups, 1);
        let g = &r.groups[0];
        assert_eq!(g.contacts.len(), 2);
        assert!(g.reasons.contains(&"phone".to_string()));
        assert!(g.reasons.contains(&"same_name_and_company".to_string()));
        assert!(g.confidence >= 0.95);
        assert!(g.merge_preview.is_none());
    }

    #[test]
    fn similar_company_with_same_name_is_flagged() {
        let contacts = vec![
            contact("ct_a", "王五", "佳星哲科技", "13800000001"),
            contact("ct_b", "王五", "重庆佳星哲科技", "13800000002"),
        ];
        let r = find_duplicates(&contacts, true);
        assert_eq!(r.total_groups, 1);
        let g = &r.groups[0];
        assert!(g.reasons.contains(&"same_name_similar_company".to_string()));
        let merged = g.merge_preview.as_ref().expect("merge preview");
        assert_eq!(merged.fields.get("name").map(String::as_str), Some("王五"));
        assert_eq!(merged.source_contact_ids.len(), 2);
    }

    #[test]
    fn merge_preview_fills_missing_fields_and_unions_tags() {
        let mut a = contact("ct_a", "赵六", "", "13800000003");
        a.tags = vec!["客户".into()];
        let mut b = contact("ct_b", "赵六", "甲单位", "13800000004");
        b.tags = vec!["重庆".into()];
        let r = find_duplicates(&[a, b], true);
        let merged = r.groups[0].merge_preview.as_ref().unwrap();
        assert_eq!(
            merged.fields.get("company").map(String::as_str),
            Some("甲单位")
        );
        assert_eq!(merged.tags, vec!["客户".to_string(), "重庆".to_string()]);
    }

    #[test]
    fn no_duplicates_for_distinct_contacts() {
        let contacts = vec![
            contact("ct_a", "甲", "甲单位", "13800000005"),
            contact("ct_b", "乙", "乙单位", "13800000006"),
        ];
        let r = find_duplicates(&contacts, false);
        assert_eq!(r.total_groups, 0);
    }

    #[test]
    fn phone_normalization_handles_country_code_and_separators() {
        assert_eq!(normalize_phone("+86 138-0000-0000"), "13800000000");
        assert_eq!(normalize_phone("13800000000"), "13800000000");
        assert_eq!(normalize_phone("123"), "");
    }

    #[test]
    fn many_namesakes_with_distinct_companies_form_one_group() {
        let contacts: Vec<ContactProfile> = (0..80)
            .map(|i| {
                let company = format!("不同公司{i}号");
                contact(
                    &format!("ct_{i:03}"),
                    "同名用户",
                    &company,
                    &format!("1380000{i:04}"),
                )
            })
            .collect();
        let r = find_duplicates(&contacts, false);
        assert_eq!(r.total_groups, 1);
        assert_eq!(r.groups[0].contacts.len(), 80);
    }
}
