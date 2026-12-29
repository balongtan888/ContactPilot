//! Standard tag taxonomy and rule-based tag suggestions.
//!
//! The six categories follow the project brief: 商务关系 / 个人关系 / 行业类别 /
//! 业务价值 / 联系状态 / 管理等级. Suggestions are *candidates*; a human must confirm
//! them before tags are written to a contact.

use std::collections::HashMap;

use chrono::{NaiveDate, Utc};
use serde_json::{json, Value};

use crate::models::{ContactProfile, TagDefinition, TagSuggestion};

#[derive(Clone)]
pub struct TagCatalog {
    tags: Vec<TagDefinition>,
    index: HashMap<String, usize>,
}

impl TagCatalog {
    pub fn standard() -> Self {
        let mut catalog = Self {
            tags: Vec::new(),
            index: HashMap::new(),
        };
        for (category, name, aliases) in standard_entries() {
            catalog.add(TagDefinition {
                name: name.to_string(),
                category: category.to_string(),
                aliases: aliases.iter().map(|s| s.to_string()).collect(),
                description: String::new(),
            });
        }
        catalog
    }

    pub fn from_json(value: &Value) -> Result<Self, String> {
        let list = value
            .as_array()
            .or_else(|| value.get("tags").and_then(|v| v.as_array()))
            .ok_or_else(|| {
                "tag catalog json must be an array or contain a `tags` array".to_string()
            })?;
        let mut catalog = Self {
            tags: Vec::new(),
            index: HashMap::new(),
        };
        for item in list {
            let def: TagDefinition =
                serde_json::from_value(item.clone()).map_err(|e| e.to_string())?;
            catalog.add(def);
        }
        Ok(catalog)
    }

    fn add(&mut self, def: TagDefinition) {
        let idx = self.tags.len();
        self.index.insert(def.name.clone(), idx);
        for alias in &def.aliases {
            self.index.entry(alias.clone()).or_insert(idx);
        }
        self.tags.push(def);
    }

    pub fn tags(&self) -> &[TagDefinition] {
        &self.tags
    }

    pub fn to_json(&self) -> Value {
        json!(self.tags)
    }

    /// Resolve a name, alias or category name to its canonical definition.
    pub fn resolve(&self, input: &str) -> Option<&TagDefinition> {
        let key = input.trim();
        if let Some(idx) = self.index.get(key) {
            return self.tags.get(*idx);
        }
        self.tags.iter().find(|t| {
            t.name.eq_ignore_ascii_case(key)
                || t.category == key
                || t.aliases.iter().any(|a| a.eq_ignore_ascii_case(key))
        })
    }

    pub fn validate(&self, tag: &str) -> bool {
        self.resolve(tag).is_some()
    }

    /// Rule-based suggestions from a contact's fields and current tags.
    /// Already-present tags are never suggested again.
    pub fn suggest(&self, contact: &ContactProfile) -> Vec<TagSuggestion> {
        let haystack = contact.searchable_text().to_lowercase();
        let mut out: Vec<TagSuggestion> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut push = |tag: &str, confidence: f32, reason: &str| {
            if seen.iter().any(|t| t == tag) || contact.tags.iter().any(|t| t == tag) {
                return;
            }
            if let Some(def) = self.resolve(tag) {
                seen.push(def.name.clone());
                out.push(TagSuggestion {
                    tag: def.name.clone(),
                    category: def.category.clone(),
                    confidence: (confidence.min(1.0) * 100.0).round() / 100.0,
                    reason: reason.to_string(),
                });
            }
        };

        // Industry categories from keywords.
        for (tag, keywords) in [
            (
                "机器人",
                &[
                    "机器人",
                    "robot",
                    "robotics",
                    "具身智能",
                    "无人机",
                    "机械臂",
                    "自动化",
                    "智能制造",
                ][..],
            ),
            (
                "人工智能",
                &["人工智能", "大模型", "llm", "机器学习", "深度学习", "算法"][..],
            ),
            (
                "制造业",
                &["制造", "工厂", "生产", "机械", "五金", "模具", "加工"][..],
            ),
            ("教育", &["大学", "学院", "学校", "教育", "培训"][..]),
            (
                "医疗",
                &["医院", "医疗", "医生", "制药", "生物", "健康"][..],
            ),
            ("金融", &["银行", "金融", "证券", "基金", "保险"][..]),
            (
                "政府",
                &["政府", "管委会", "街道", "委员会", "事业单位"][..],
            ),
            (
                "互联网",
                &["互联网", "软件", "信息科技", "网络科技", "电子商务"][..],
            ),
        ] {
            if let Some(kw) = keywords.iter().find(|k| text_matches(&haystack, k)) {
                let conf = if contact
                    .field_value("industry")
                    .map(|v| text_matches(&v.to_lowercase(), kw))
                    .unwrap_or(false)
                {
                    0.9
                } else {
                    0.75
                };
                push(tag, conf, &format!("关键词「{kw}」命中"));
            }
        }
        if text_matches(&haystack, "ai") || text_matches(&haystack, "人工智能") {
            push("人工智能", 0.7, "关键词「AI」命中");
        }

        // Business relation.
        if ["供应商", "供应", "供货", "原材料", "配件", "物流"]
            .iter()
            .any(|k| text_matches(&haystack, k))
        {
            push("供应商", 0.75, "文本包含供应关系关键词");
        }
        if ["客户", "采购", "订单", "甲方"]
            .iter()
            .any(|k| text_matches(&haystack, k))
        {
            push("客户", 0.7, "文本包含客户关系关键词");
        }
        if ["合作", "伙伴", "代理", "经销"]
            .iter()
            .any(|k| text_matches(&haystack, k))
        {
            push("合作伙伴", 0.7, "文本包含合作关键词");
        }
        if ["同行", "同行企业", "竞争对手"]
            .iter()
            .any(|k| text_matches(&haystack, k))
        {
            push("同行", 0.65, "文本包含同行关键词");
        }

        // Personal relation from the `relation` attribute.
        let relation = contact.relation.to_lowercase();
        let personal = match relation.as_str() {
            "personal" | "friend" | "朋友" => Some("朋友"),
            "colleague" | "同事" => Some("同事"),
            "classmate" | "同学" => Some("同学"),
            "family" | "家人" | "亲戚" => Some("家人"),
            "teacher" | "老师" => Some("老师"),
            _ => None,
        };
        if let Some(tag) = personal {
            push(tag, 0.9, "联系人关系为个人关系");
        }
        let rel_field = contact
            .field_value("relationship")
            .unwrap_or("")
            .to_lowercase();
        for (tag, kws) in [
            ("朋友", &["朋友", "好友", "friend"][..]),
            ("同事", &["同事", "colleague"][..]),
            ("同学", &["同学", "classmate"][..]),
            ("家人", &["家人", "家人朋友", "family", "亲戚"][..]),
            ("老师", &["老师", "teacher", "教授"][..]),
        ] {
            if kws.iter().any(|k| rel_field.contains(k)) {
                push(tag, 0.85, "relationship 字段命中");
            }
        }

        // Business value.
        if ["vip", "核心客户", "高价值", "重点客户", "重要客户"]
            .iter()
            .any(|k| text_matches(&haystack, k))
        {
            push("高价值", 0.75, "文本包含高价值关键词");
        }
        if text_matches(&haystack, "潜在")
            || text_matches(&haystack, "潜客")
            || text_matches(&haystack, "意向")
        {
            push("潜在客户", 0.7, "文本包含潜在客户关键词");
        }
        if text_matches(&haystack, "长期合作")
            || text_matches(&haystack, "长期客户")
            || text_matches(&haystack, "老客户")
        {
            push("长期客户", 0.7, "文本包含长期客户关键词");
        }

        // Contact status from the optional `last_contact` date.
        let today = Utc::now().date_naive();
        match contact.field_value("last_contact").and_then(parse_date) {
            Some(date) if date <= today => {
                let days = (today - date).num_days();
                if days > 90 {
                    push("沉睡", 0.75, &format!("最近联系距今 {days} 天"));
                } else if days <= 30 {
                    push("活跃", 0.75, &format!("最近联系距今 {days} 天"));
                }
            }
            Some(_) => {
                // Future dates are bad data (clock skew or typo): do not mark
                // the contact as "活跃" with a negative day count.
            }
            None => {
                if contact.tags.is_empty() {
                    push("新联系", 0.5, "尚无任何历史标签");
                }
            }
        }

        // Management grade heuristics (computed from a snapshot because `push`
        // holds a mutable borrow of `seen`).
        drop(push);
        let snapshot: Vec<String> = seen.clone();
        let grade: Option<(&str, f32, &str)> = if snapshot.iter().any(|t| t == "高价值") {
            Some(("A级", 0.7, "高价值联系人默认建议 A 级"))
        } else if snapshot.iter().any(|t| t == "客户" || t == "供应商") {
            Some(("B级", 0.6, "商务联系人默认建议 B 级"))
        } else if snapshot.iter().any(|t| t == "合作伙伴" || t == "同行") {
            Some(("C级", 0.55, "合作伙伴/同行默认建议 C 级"))
        } else if personal.is_some() {
            Some(("D级", 0.6, "个人关系联系人默认建议 D 级"))
        } else {
            None
        };
        if let Some((tag, confidence, reason)) = grade {
            if !seen.iter().any(|t| t == tag) && !contact.tags.iter().any(|t| t == tag) {
                if let Some(def) = self.resolve(tag) {
                    seen.push(def.name.clone());
                    out.push(TagSuggestion {
                        tag: def.name.clone(),
                        category: def.category.clone(),
                        confidence,
                        reason: reason.to_string(),
                    });
                }
            }
        }

        out.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.tag.cmp(&b.tag))
        });
        out
    }
}

fn parse_date(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(trimmed, "%Y/%m/%d"))
        .ok()
}

/// Substring match for non-ASCII keywords; boundary-aware for ASCII keywords
/// so that "ai" does not match "email".
pub fn text_matches(haystack_lower: &str, keyword: &str) -> bool {
    let kw = keyword.to_lowercase();
    if kw.is_empty() {
        return false;
    }
    if !kw.is_ascii() {
        return haystack_lower.contains(&kw);
    }
    let bytes = haystack_lower.as_bytes();
    let kw_bytes = kw.as_bytes();
    let mut start = 0usize;
    while let Some(pos) = haystack_lower[start..].find(&kw) {
        let abs = start + pos;
        let before_ok = abs == 0 || !is_word_byte(bytes[abs - 1]);
        let end = abs + kw_bytes.len();
        let after_ok = end >= bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + kw_bytes.len().max(1);
        if start > haystack_lower.len() {
            break;
        }
    }
    false
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Merge tags into a contact, resolving aliases to canonical names.
pub fn apply_tags(
    contact: &mut ContactProfile,
    tags: &[String],
    catalog: &TagCatalog,
) -> Vec<String> {
    let mut applied = Vec::new();
    for raw in tags {
        let name = catalog
            .resolve(raw)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| raw.trim().to_string());
        if name.is_empty() {
            continue;
        }
        if !contact.tags.contains(&name) {
            contact.tags.push(name.clone());
        }
        applied.push(name);
    }
    contact.tags.sort();
    applied
}

fn standard_entries() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    vec![
        ("商务关系", "客户", vec!["客户公司"]),
        ("商务关系", "供应商", vec!["供货商", "供应"]),
        ("商务关系", "合作伙伴", vec!["伙伴", "合作方"]),
        ("商务关系", "渠道", vec!["渠道商"]),
        ("商务关系", "投资方", vec!["投资人"]),
        ("商务关系", "同行", vec!["同行企业"]),
        ("个人关系", "家人", vec!["家人朋友", "亲戚"]),
        ("个人关系", "朋友", vec!["好友"]),
        ("个人关系", "同学", vec![]),
        ("个人关系", "同事", vec![]),
        ("个人关系", "老师", vec!["导师"]),
        (
            "行业类别",
            "机器人",
            vec!["机器人行业", "具身智能", "无人机"],
        ),
        ("行业类别", "人工智能", vec!["AI", "大模型"]),
        ("行业类别", "制造业", vec!["制造"]),
        ("行业类别", "教育", vec![]),
        ("行业类别", "医疗", vec![]),
        ("行业类别", "金融", vec![]),
        ("行业类别", "政府", vec![]),
        ("行业类别", "互联网", vec![]),
        ("行业类别", "外贸", vec!["跨境电商"]),
        ("业务价值", "高价值", vec!["VIP", "核心客户"]),
        ("业务价值", "潜在客户", vec!["潜客"]),
        ("业务价值", "长期客户", vec![]),
        ("业务价值", "待激活", vec![]),
        ("业务价值", "低价值", vec![]),
        ("联系状态", "活跃", vec![]),
        ("联系状态", "待跟进", vec![]),
        ("联系状态", "新联系", vec![]),
        ("联系状态", "沉睡", vec!["流失"]),
        ("管理等级", "A级", vec!["A类", "核心"]),
        ("管理等级", "B级", vec!["B类"]),
        ("管理等级", "C级", vec!["C类"]),
        ("管理等级", "D级", vec!["D类"]),
    ]
}
