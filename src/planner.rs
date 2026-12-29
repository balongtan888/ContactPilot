//! Natural-language → structured task planning.
//!
//! Deterministic rule planner first (works fully offline, covers the seven
//! example instructions from the project brief plus common variants). When the
//! rules cannot classify an instruction and an OpenAI-compatible LLM is
//! configured, [`crate::llm::LlmClient`] is consulted as a fallback.

use regex::Regex;
use serde_json::{json, Value};

use crate::llm::LlmClient;
use crate::models::{utcnow, PermissionKind, RemarkRule, TaskIntent, TaskPlan};
use crate::tagging::TagCatalog;

#[derive(Clone)]
pub struct TaskPlanner {
    pub catalog: TagCatalog,
    pub llm: Option<LlmClient>,
    pub remark_rule: RemarkRule,
}

impl Default for TaskPlanner {
    fn default() -> Self {
        Self::new()
    }
}

pub fn default_title(intent: TaskIntent) -> String {
    match intent {
        TaskIntent::FindNoRemark => "查找没有备注的联系人".to_string(),
        TaskIntent::FindByCompany => "按公司查找联系人".to_string(),
        TaskIntent::FindStale => "查找长期未联系的联系人".to_string(),
        TaskIntent::BatchTag => "批量添加标签".to_string(),
        TaskIntent::BatchRemark => "按统一规则批量修改备注".to_string(),
        TaskIntent::SetPermission => "批量设置好友权限".to_string(),
        TaskIntent::Unknown => "无法识别的指令".to_string(),
    }
}

impl TaskPlanner {
    pub fn new() -> Self {
        Self {
            catalog: TagCatalog::standard(),
            llm: None,
            remark_rule: RemarkRule::default(),
        }
    }

    pub fn with_llm(mut self, llm: LlmClient) -> Self {
        self.llm = Some(llm);
        self
    }

    /// Interpret one natural-language instruction.
    pub fn plan(&self, instruction: &str) -> TaskPlan {
        let text = instruction.trim();
        let mut plan = match self.rule_plan(text) {
            Some(plan) => plan,
            None => TaskPlan::new(
                text,
                TaskIntent::Unknown,
                &default_title(TaskIntent::Unknown),
                "rule",
            ),
        };
        if plan.intent == TaskIntent::Unknown {
            match &self.llm {
                Some(llm) => match llm.interpret_task(text) {
                    Ok(draft) if draft.intent != TaskIntent::Unknown => {
                        plan.intent = draft.intent;
                        plan.title = if draft.title.trim().is_empty() {
                            default_title(draft.intent)
                        } else {
                            draft.title
                        };
                        plan.params = draft.params;
                        plan.filters = draft.filters;
                        plan.summary = draft.summary;
                        plan.planner = "llm".to_string();
                        self.post_process(&mut plan);
                    }
                    Ok(_) => {
                        plan.summary =
                            "规则规划器无法识别该指令，LLM 也未能给出有效意图；请换一种说法或使用结构化 CLI 子命令。"
                                .to_string();
                    }
                    Err(e) => {
                        plan.summary = format!("规则规划器无法识别该指令，LLM 回退失败：{e}");
                    }
                },
                None => {
                    plan.summary = "规则规划器无法识别该指令，且未配置 LLM（CONTACTPILOT_LLM_BASE_URL / CONTACTPILOT_LLM_MODEL）。支持：查找没有备注的好友、按公司查找联系人、查找长期未联系/未整理的联系人、批量添加标签、按统一规则修改备注、开启/关闭消息免打扰等权限。".to_string();
                }
            }
        }
        plan.updated_at = utcnow();
        plan
    }

    fn finish(
        &self,
        text: &str,
        intent: TaskIntent,
        title: String,
        params: Value,
        filters: Value,
        summary: String,
    ) -> TaskPlan {
        let mut plan = TaskPlan::new(text, intent, &title, "rule");
        plan.params = params;
        plan.filters = filters;
        plan.summary = summary;
        self.post_process(&mut plan);
        plan
    }

    /// Normalise params/filters after either rule or LLM planning.
    fn post_process(&self, plan: &mut TaskPlan) {
        match plan.intent {
            TaskIntent::BatchTag => {
                let mut tags: Vec<String> = Vec::new();
                if let Some(arr) = plan.params.get("tags").and_then(|v| v.as_array()) {
                    for item in arr {
                        if let Some(name) = item.as_str() {
                            let resolved = self
                                .catalog
                                .resolve(name)
                                .map(|d| d.name.clone())
                                .unwrap_or_else(|| name.trim().to_string());
                            if !resolved.is_empty() && !tags.contains(&resolved) {
                                tags.push(resolved);
                            }
                        }
                    }
                }
                plan.params = json!({ "tags": tags });
                if plan.filters.is_null() {
                    plan.filters = json!({});
                }
            }
            TaskIntent::BatchRemark => {
                let mut rule = self.remark_rule.clone();
                if let Some(custom) = plan.params.get("rule") {
                    if let Some(t) = custom.get("template").and_then(|v| v.as_str()) {
                        if !t.trim().is_empty() {
                            rule.template = t.trim().to_string();
                        }
                    }
                    if let Some(t) = custom.get("personal_template").and_then(|v| v.as_str()) {
                        if !t.trim().is_empty() {
                            rule.personal_template = t.trim().to_string();
                        }
                    }
                    if let Some(m) = custom.get("max_length").and_then(|v| v.as_u64()) {
                        rule.max_length = (m as usize).clamp(1, 256);
                    }
                }
                plan.params =
                    json!({ "rule": serde_json::to_value(&rule).unwrap_or_else(|_| json!({})) });
            }
            TaskIntent::SetPermission => {
                let kind_raw = plan
                    .params
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let kind = PermissionKind::all()
                    .into_iter()
                    .find(|k| k.label() == kind_raw)
                    .map(|k| k.label().to_string());
                let enabled_value = match plan.params.get("enabled") {
                    None | Some(Value::Null) => json!(true),
                    Some(Value::Bool(value)) => json!(value),
                    // Preserve malformed values so preview rejects them instead
                    // of silently defaulting to `true` and changing permissions.
                    Some(other) => other.clone(),
                };
                plan.params = json!({ "kind": kind, "enabled": enabled_value });
            }
            TaskIntent::FindStale => {
                let days = plan
                    .params
                    .get("days")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(90)
                    .max(1);
                plan.params = json!({ "days": days });
            }
            _ => {}
        }
    }

    fn rule_plan(&self, text: &str) -> Option<TaskPlan> {
        if text.is_empty() {
            return None;
        }
        let lower = text.to_lowercase();
        let query_verb = [
            "找出",
            "查找",
            "筛选",
            "列出",
            "查询",
            "查看",
            "有哪些",
            "哪些",
        ]
        .iter()
        .any(|v| lower.contains(v));

        // ---------------- permission tasks ----------------
        if let Some(kind) = detect_permission_kind(&lower) {
            let enabled = !["取消", "关闭", "解除", "恢复", "去掉"]
                .iter()
                .any(|k| lower.contains(k));
            let mentioned = self.mentioned_catalog_tags(text);
            let filters = self.extract_filters(text, &mentioned);
            let title = format!(
                "批量{}「{}」",
                if enabled { "开启" } else { "关闭" },
                kind.label()
            );
            let summary = format!(
                "{}{}「{}」（需先生成预览并由用户确认，且能力必须在目标平台上验证为 SUPPORTED）",
                if enabled { "开启" } else { "关闭" },
                "好友权限",
                kind.label()
            );
            return Some(self.finish(
                text,
                TaskIntent::SetPermission,
                title,
                json!({"kind": kind.label(), "enabled": enabled}),
                filters,
                summary,
            ));
        }

        // ---------------- query tasks ----------------
        if query_verb {
            if lower.contains("备注")
                && ["没有", "未", "无", "缺"].iter().any(|k| lower.contains(k))
            {
                let filters = self.extract_filters(text, &[]);
                return Some(self.finish(
                    text,
                    TaskIntent::FindNoRemark,
                    default_title(TaskIntent::FindNoRemark),
                    json!({}),
                    filters,
                    "只读查询：列出当前没有备注或备注为空白的联系人".to_string(),
                ));
            }
            if lower.contains("公司") {
                let company = extract_company(text);
                let filters = match &company {
                    Some(c) => json!({"company": c}),
                    None => json!({"same_company": true}),
                };
                let title = match &company {
                    Some(c) => format!("查找「{c}」的联系人"),
                    None => "按公司归类联系人".to_string(),
                };
                return Some(self.finish(
                    text,
                    TaskIntent::FindByCompany,
                    title,
                    json!({}),
                    filters,
                    "只读查询：按公司字段筛选/归类联系人".to_string(),
                ));
            }
            if [
                "长期",
                "很久",
                "没联系",
                "没有联系",
                "未联系",
                "沉睡",
                "没整理",
                "没有整理",
                "未整理",
                "很久没",
            ]
            .iter()
            .any(|k| lower.contains(k))
            {
                let days = extract_days(text).unwrap_or(90);
                let filters = self.extract_filters(text, &[]);
                return Some(self.finish(
                    text,
                    TaskIntent::FindStale,
                    format!("查找超过 {days} 天未联系的联系人"),
                    json!({"days": days}),
                    filters,
                    format!("只读查询：列出最近联系时间超过 {days} 天或长期未整理的联系人"),
                ));
            }
        }

        // ---------------- tag tasks ----------------
        let tag_words = [
            "打标签",
            "添加标签",
            "加标签",
            "加个标签",
            "标签",
            "分类",
            "归类",
            "标记",
        ];
        if tag_words.iter().any(|k| lower.contains(k)) {
            let quoted: Vec<String> = extract_quoted(text)
                .into_iter()
                .map(|q| {
                    self.catalog
                        .resolve(&q)
                        .map(|d| d.name.clone())
                        .unwrap_or(q)
                })
                .filter(|q| !q.trim().is_empty())
                .collect();
            let mentioned = self.mentioned_catalog_tags(text);
            let (tags, filter_tags) = if !quoted.is_empty() {
                let filters: Vec<String> = mentioned
                    .into_iter()
                    .filter(|t| !quoted.contains(t))
                    .collect();
                (quoted, filters)
            } else if !mentioned.is_empty() {
                (mentioned.clone(), mentioned)
            } else {
                (Vec::new(), Vec::new())
            };
            if !tags.is_empty() {
                let filters = self.extract_filters(text, &filter_tags);
                let title = format!("批量添加标签：{}", tags.join("、"));
                return Some(
                    self.finish(
                        text,
                        TaskIntent::BatchTag,
                        title,
                        json!({"tags": tags}),
                        filters,
                        "为筛选出的联系人批量添加标准标签（仅写入本地 ContactPilot 标签库）"
                            .to_string(),
                    ),
                );
            }
        }

        // ---------------- remark tasks ----------------
        if lower.contains("备注") {
            let mut rule = self.remark_rule.clone();
            for q in extract_quoted(text) {
                if q.contains("{") && q.contains("}") {
                    rule.template = q;
                    break;
                }
            }
            let filters = self.extract_filters(text, &[]);
            return Some(self.finish(
                text,
                TaskIntent::BatchRemark,
                default_title(TaskIntent::BatchRemark),
                json!({"rule": rule}),
                filters,
                format!(
                    "按统一规则「{}」生成备注预览；个人关系使用「{}」；需用户确认后执行",
                    rule.template, rule.personal_template
                ),
            ));
        }

        None
    }

    /// Catalog tags explicitly mentioned as tag names or aliases in the text.
    fn mentioned_catalog_tags(&self, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for def in self.catalog.tags() {
            // "好友" is the generic word for a WeChat contact in instructions
            // ("为指定类别好友…"), so it must not be treated as the tag alias.
            let hit = text.contains(&def.name)
                || def
                    .aliases
                    .iter()
                    .any(|a| a.chars().count() >= 2 && a != "好友" && text.contains(a.as_str()));
            if hit && !out.contains(&def.name) {
                out.push(def.name.clone());
            }
        }
        out
    }

    /// Filters: company (if any) and optionally a single tag/category filter.
    fn extract_filters(&self, text: &str, tag_filters: &[String]) -> Value {
        let mut filters = serde_json::Map::new();
        if let Some(company) = extract_company(text) {
            filters.insert("company".to_string(), json!(company));
        }
        if let Some(tag) = tag_filters.first() {
            filters.insert("tag".to_string(), json!(tag));
        }
        Value::Object(filters)
    }
}

pub fn detect_permission_kind(lower: &str) -> Option<PermissionKind> {
    if lower.contains("免打扰") {
        return Some(PermissionKind::Mute);
    }
    if (lower.contains("不让他") || lower.contains("不让她") || lower.contains("不让ta"))
        && lower.contains("看我的朋友圈")
    {
        return Some(PermissionKind::MomentsHideMine);
    }
    if lower.contains("不看他") || lower.contains("不看她") || lower.contains("不看ta") {
        return Some(PermissionKind::MomentsHideTheirs);
    }
    if lower.contains("仅聊天") {
        return Some(PermissionKind::ChatOnly);
    }
    if lower.contains("置顶") {
        return Some(PermissionKind::Pinned);
    }
    if lower.contains("星标") {
        return Some(PermissionKind::Star);
    }
    None
}

/// Extract quoted strings in common Chinese/ASCII quote styles.
pub fn extract_quoted(text: &str) -> Vec<String> {
    let re = Regex::new(r#"[「『“"'‘]([^」』”"'’]+)[」』”"'’]"#).expect("valid quote regex");
    re.captures_iter(text)
        .map(|c| c[1].trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn extract_days(text: &str) -> Option<i64> {
    let re = Regex::new(r"(\d+)\s*天").expect("valid days regex");
    re.captures(text).and_then(|c| c[1].parse::<i64>().ok())
}

const COMPANY_PREFIXES: [&str; 26] = [
    "找出",
    "查找",
    "筛选",
    "列出",
    "查询",
    "查看",
    "所有",
    "全部",
    "同一",
    "同",
    "在",
    "属于",
    "来自",
    "跟",
    "和",
    "与",
    "把",
    "将",
    "给",
    "为",
    "是",
    "的",
    "联系",
    "好友",
    "联系人",
    "一下",
];

/// Extract a company name such as "重庆某某科技有限公司" from an instruction.
pub fn extract_company(text: &str) -> Option<String> {
    for q in extract_quoted(text) {
        if [
            "公司",
            "集团",
            "科技",
            "医院",
            "大学",
            "银行",
            "工作室",
            "事务所",
        ]
        .iter()
        .any(|k| q.contains(k))
        {
            return Some(q);
        }
    }
    let re = Regex::new(
        r"[\p{Han}A-Za-z0-9]{2,24}(?:股份有限公司|有限责任公司|有限公司|集团|科技|公司)",
    )
    .expect("valid company regex");
    for m in re.find_iter(text) {
        let mut candidate = m.as_str().to_string();
        loop {
            let before = candidate.clone();
            for prefix in COMPANY_PREFIXES {
                if let Some(rest) = candidate.strip_prefix(prefix) {
                    if !rest.is_empty() {
                        candidate = rest.to_string();
                    }
                }
            }
            if let Some(pos) = candidate.rfind('的') {
                candidate = candidate[pos + '的'.len_utf8()..].to_string();
            }
            if candidate == before {
                break;
            }
        }
        if matches!(
            candidate.as_str(),
            "公司" | "有限公司" | "集团" | "科技" | "股份有限公司" | "有限责任公司"
        ) {
            continue;
        }
        if candidate.chars().count() >= 2 {
            return Some(candidate);
        }
    }
    None
}
