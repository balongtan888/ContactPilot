//! OpenAI-compatible LLM client (pure Rust `reqwest` blocking + serde_json).
//!
//! The LLM is optional: it is only consulted for intent interpretation when
//! the rule planner cannot decide, for tag *suggestions* and for field
//! *candidate* extraction. LLM output never becomes a verified contact fact.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::{json, Value};
use thiserror::Error;

use crate::config::Settings;
use crate::extract::ExtractedField;
use crate::models::{ContactProfile, TagSuggestion, TaskIntent};

#[derive(Debug, Error)]
pub enum LlmError {
    #[error("llm is not configured (set CONTACTPILOT_LLM_BASE_URL and CONTACTPILOT_LLM_MODEL)")]
    NotConfigured,
    #[error("invalid llm configuration: {0}")]
    InvalidConfig(String),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("llm api error: {0}")]
    Api(String),
    #[error("invalid llm json: {0}")]
    InvalidJson(String),
    #[error("unknown intent returned by llm: {0}")]
    UnknownIntent(String),
}

#[derive(Debug, Clone)]
pub struct LlmPlanDraft {
    pub intent: TaskIntent,
    pub title: String,
    pub params: Value,
    pub filters: Value,
    pub summary: String,
    pub confidence: f32,
}

#[derive(Clone)]
pub struct LlmClient {
    base_url: String,
    api_key: String,
    model: String,
    http: Client,
}

fn strip_code_fence(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.split_once('\n').map(|(_, r)| r).unwrap_or(rest);
        return rest.trim_end().trim_end_matches("```").trim().to_string();
    }
    trimmed.to_string()
}

/// LLM-provided confidence must stay a finite probability; a huge finite JSON
/// number cast to f32 would otherwise become infinity and poison ranking.
fn normalize_confidence(value: Option<&Value>, default: f32) -> f32 {
    match value.and_then(Value::as_f64) {
        Some(c) if c.is_finite() => c.clamp(0.0, 1.0) as f32,
        _ => default,
    }
}

fn object_field(value: &Value, key: &str) -> Result<Value, LlmError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(json!({})),
        Some(Value::Object(obj)) => Ok(Value::Object(obj.clone())),
        Some(other) => Err(LlmError::InvalidJson(format!(
            "field '{key}' must be a JSON object, got {other}"
        ))),
    }
}

impl LlmClient {
    pub fn new(
        base_url: &str,
        api_key: &str,
        model: &str,
        timeout_secs: f64,
    ) -> Result<Self, LlmError> {
        if !timeout_secs.is_finite() {
            return Err(LlmError::InvalidConfig(format!(
                "llm timeout must be a finite number, got {timeout_secs}"
            )));
        }
        // Keep unusually large finite values from panicking inside
        // Duration::from_secs_f64 while still honoring values below one second
        // as the previous one-second floor did.
        let timeout_secs = timeout_secs.clamp(1.0, 86_400.0);
        let http = Client::builder()
            .timeout(Duration::from_secs_f64(timeout_secs))
            .build()?;
        Ok(Self {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            api_key: api_key.trim().to_string(),
            model: model.trim().to_string(),
            http,
        })
    }

    pub fn from_settings(settings: &Settings) -> Result<Option<Self>, LlmError> {
        if !settings.llm_enabled() {
            return Ok(None);
        }
        Ok(Some(Self::new(
            &settings.llm_base_url,
            &settings.llm_api_key,
            &settings.llm_model,
            settings.llm_timeout_secs,
        )?))
    }

    pub fn chat_json(&self, system: &str, user: &str) -> Result<Value, LlmError> {
        let url = format!("{}/chat/completions", self.base_url);
        let payload = json!({
            "model": self.model,
            "temperature": 0.0,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "response_format": {"type": "json_object"},
        });
        let mut request = self.http.post(&url).json(&payload);
        if !self.api_key.is_empty() {
            request = request.bearer_auth(&self.api_key);
        }
        let response = request.send()?;
        let status = response.status();
        let body: Value = response
            .json()
            .map_err(|e| LlmError::Api(format!("non-json response (HTTP {status}): {e}")))?;
        if !status.is_success() {
            return Err(LlmError::Api(format!("HTTP {status}: {body}")));
        }
        let content = body
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                LlmError::Api(format!(
                    "missing choices[0].message.content in response: {body}"
                ))
            })?;
        let cleaned = strip_code_fence(content);
        serde_json::from_str(&cleaned).map_err(|e| LlmError::InvalidJson(format!("{e}: {cleaned}")))
    }

    /// Interpret a natural-language instruction into a structured task draft.
    pub fn interpret_task(&self, instruction: &str) -> Result<LlmPlanDraft, LlmError> {
        let system = "你是 ContactPilot 的任务规划助手。只输出一个 JSON 对象，字段: intent(字符串，取值 find_no_remark|find_by_company|find_stale|batch_tag|batch_remark|set_permission|unknown), title(简短中文标题), params(对象), filters(对象), summary(一句话说明), confidence(0~1)。\
params 约定: batch_tag -> {\"tags\":[\"标签\"]}, filters 可含 {\"company\":\"公司名\",\"category\":\"标签或分类\"}; \
batch_remark -> {\"rule\":{\"template\":\"{name}-{company}-{title}\"}} 可选; \
set_permission -> {\"kind\":\"消息免打扰|不看他（她）的朋友圈|不让他（她）看我的朋友圈|仅聊天|置顶聊天|星标好友\",\"enabled\":true}; \
find_stale -> {\"days\":90}; find_no_remark / find_by_company -> filters 可含 {\"company\":\"公司名\"}。";
        let value = self.chat_json(system, instruction)?;
        let intent_raw = value
            .get("intent")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let intent: TaskIntent = serde_json::from_value(json!(intent_raw))
            .map_err(|_| LlmError::UnknownIntent(intent_raw.to_string()))?;
        // Params and filters drive contact selection. A scalar or array here
        // would silently lose every filter in select_contacts and widen the
        // batch to all contacts, so reject malformed shapes explicitly.
        let params = object_field(&value, "params")?;
        let filters = object_field(&value, "filters")?;
        Ok(LlmPlanDraft {
            intent,
            title: value
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            params,
            filters,
            summary: value
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            confidence: normalize_confidence(value.get("confidence"), 0.5),
        })
    }

    /// Ask the LLM for tag suggestions; unknown tags are dropped by the caller.
    pub fn suggest_tags(
        &self,
        contact: &ContactProfile,
        catalog_names: &[String],
    ) -> Result<Vec<TagSuggestion>, LlmError> {
        let system = format!(
            "你是联系人标签助手。标签分为六类: 商务关系、个人关系、行业类别、业务价值、联系状态、管理等级。只能从以下标签中选择: {}。只输出 JSON: {{\"tags\":[{{\"tag\":\"标签\",\"confidence\":0.0,\"reason\":\"理由\"}}]}}，最多 5 个，不确定就少给。",
            catalog_names.join("、")
        );
        let profile = json!({
            "name": contact.field_value("name"),
            "company": contact.field_value("company"),
            "title": contact.field_value("title"),
            "remarks": contact.remark.value,
            "nickname": contact.nickname.value,
            "tags": contact.tags,
            "text": contact.searchable_text(),
        });
        let value = self.chat_json(&system, &profile.to_string())?;
        let mut out = Vec::new();
        if let Some(tags) = value.get("tags").and_then(|v| v.as_array()) {
            for t in tags {
                let Some(name) = t.get("tag").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !catalog_names.iter().any(|n| n == name) {
                    continue;
                }
                out.push(TagSuggestion {
                    tag: name.to_string(),
                    category: String::new(),
                    confidence: normalize_confidence(t.get("confidence"), 0.5),
                    reason: t
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("llm")
                        .to_string(),
                });
            }
        }
        Ok(out)
    }

    /// Ask the LLM to extract field *candidates* from raw text.
    pub fn extract_fields(&self, text: &str) -> Result<BTreeMap<String, ExtractedField>, LlmError> {
        let system = "你从微信联系人资料文本中抽取字段候选。只输出 JSON: {\"fields\":{\"name\":\"\",\"company\":\"\",\"title\":\"\",\"phone\":\"\",\"email\":\"\",\"industry\":\"\",\"relationship\":\"\"}}，没有的字段不要输出，不要编造。";
        let value = self.chat_json(system, text)?;
        let mut out = BTreeMap::new();
        let allowed = [
            "name",
            "company",
            "title",
            "phone",
            "email",
            "industry",
            "relationship",
        ];
        if let Some(fields) = value.get("fields").and_then(|v| v.as_object()) {
            for (key, raw) in fields {
                if !allowed.contains(&key.as_str()) {
                    continue;
                }
                let Some(val) = raw.as_str().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                    continue;
                };
                out.insert(
                    key.clone(),
                    ExtractedField {
                        value: val.to_string(),
                        confidence: 0.5,
                        rule: "llm".to_string(),
                    },
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_timeout_is_rejected_without_panicking() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let result = LlmClient::new("http://127.0.0.1:1", "", "test-model", bad);
            assert!(
                matches!(result, Err(LlmError::InvalidConfig(_))),
                "expected InvalidConfig for {bad}, got {:?}",
                result.map(|_| "ok")
            );
        }
        assert!(LlmClient::new("http://127.0.0.1:1", "", "test-model", 1e300).is_ok());
        assert!(LlmClient::new("http://127.0.0.1:1", "", "test-model", -5.0).is_ok());
    }
}
