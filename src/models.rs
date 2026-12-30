//! Core data models shared by every ContactPilot layer.
//!
//! Design invariants
//! -----------------
//! 1. Every contact field carries provenance (source type, detail, confidence).
//! 2. Only directly observed sources (OCR / UIA / USER / PLATFORM) may set
//!    `verified = true`. LLM and rule outputs are stored as *candidates* until
//!    a human confirms them, so AI guesses never become contact facts.
//! 3. Every mutating task requires an [`OperationPreview`] and explicit
//!    approval before [`crate::engine::TaskEngine`] executes it.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

pub fn utcnow() -> DateTime<Utc> {
    Utc::now()
}

pub fn new_id(prefix: &str) -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("{}{}", prefix, &raw[..12])
}

fn default_json_object() -> Value {
    Value::Object(serde_json::Map::new())
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Error)]
pub enum ModelError {
    #[error("source type {0:?} cannot produce a verified observation")]
    UnverifiedSource(SourceType),
    #[error("inferred() only accepts non-verified source types, got {0:?}")]
    InvalidInferredSource(SourceType),
    #[error("confidence must be a finite number in [0, 1], got {0}")]
    InvalidConfidence(f32),
}

// ---------------------------------------------------------------------------
// Provenance
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    Ocr,
    Uia,
    User,
    Platform,
    Rule,
    Llm,
    Import,
}

impl SourceType {
    pub fn is_verified_source(self) -> bool {
        matches!(
            self,
            SourceType::Ocr | SourceType::Uia | SourceType::User | SourceType::Platform
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSource {
    pub source_type: SourceType,
    #[serde(default)]
    pub detail: String,
    #[serde(default = "utcnow")]
    pub captured_at: DateTime<Utc>,
    #[serde(default)]
    pub raw_text: Option<String>,
    #[serde(default = "default_confidence")]
    pub confidence: f32,
}

fn default_confidence() -> f32 {
    0.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ContactField {
    pub value: Option<String>,
    pub verified: bool,
    pub source: Option<FieldSource>,
    pub candidates: Vec<String>,
    pub locked: bool,
}

impl ContactField {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build a field from a directly observed source (verified = true).
    pub fn observed(
        value: &str,
        source_type: SourceType,
        detail: &str,
        raw_text: Option<&str>,
        confidence: f32,
    ) -> Result<Self, ModelError> {
        if !source_type.is_verified_source() {
            return Err(ModelError::UnverifiedSource(source_type));
        }
        if !confidence.is_finite() {
            return Err(ModelError::InvalidConfidence(confidence));
        }
        Ok(Self {
            value: Some(value.to_string()),
            verified: true,
            source: Some(FieldSource {
                source_type,
                detail: detail.to_string(),
                captured_at: utcnow(),
                raw_text: raw_text.map(|s| s.to_string()),
                confidence: confidence.clamp(0.0, 1.0),
            }),
            candidates: Vec::new(),
            locked: false,
        })
    }

    /// Build a field from an AI / rule inference. The guess stays a candidate.
    pub fn inferred(
        value: &str,
        source_type: SourceType,
        detail: &str,
        raw_text: Option<&str>,
        confidence: f32,
    ) -> Result<Self, ModelError> {
        if source_type.is_verified_source() {
            return Err(ModelError::InvalidInferredSource(source_type));
        }
        if !confidence.is_finite() {
            return Err(ModelError::InvalidConfidence(confidence));
        }
        Ok(Self {
            value: None,
            verified: false,
            source: Some(FieldSource {
                source_type,
                detail: detail.to_string(),
                captured_at: utcnow(),
                raw_text: raw_text.map(|s| s.to_string()),
                confidence: confidence.clamp(0.0, 1.0),
            }),
            candidates: vec![value.to_string()],
            locked: false,
        })
    }

    /// Promote a candidate to a verified value after human confirmation.
    pub fn accept_candidate(&mut self, value: &str, confirmed_by: &str) {
        self.value = Some(value.to_string());
        self.verified = true;
        self.source = Some(FieldSource {
            source_type: SourceType::User,
            detail: format!("confirmed by {confirmed_by}"),
            captured_at: utcnow(),
            raw_text: None,
            confidence: 1.0,
        });
        self.candidates.retain(|c| c != value);
    }

    pub fn is_empty(&self) -> bool {
        self.value
            .as_deref()
            .map(|v| v.trim().is_empty())
            .unwrap_or(true)
    }
}

// ---------------------------------------------------------------------------
// Contact profile
// ---------------------------------------------------------------------------

pub const PROFILE_FIELD_KEYS: [&str; 7] = [
    "name",
    "company",
    "title",
    "phone",
    "email",
    "industry",
    "relationship",
];

pub const CORE_FIELD_KEYS: [&str; 5] = ["name", "company", "title", "phone", "email"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactProfile {
    #[serde(default = "default_contact_id")]
    pub id: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    pub platform_key: String,
    #[serde(default)]
    pub nickname: ContactField,
    #[serde(default)]
    pub remark: ContactField,
    #[serde(default)]
    pub fields: BTreeMap<String, ContactField>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_relation")]
    pub relation: String,
    #[serde(default = "default_origin")]
    pub origin: String,
    #[serde(default = "utcnow")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "utcnow")]
    pub updated_at: DateTime<Utc>,
}

fn default_contact_id() -> String {
    new_id("ct_")
}
fn default_platform() -> String {
    "wechat".to_string()
}
fn default_relation() -> String {
    "unknown".to_string()
}
fn default_origin() -> String {
    "observed".to_string()
}

impl ContactProfile {
    pub fn new(platform: &str, platform_key: &str) -> Self {
        let now = utcnow();
        Self {
            id: new_id("ct_"),
            platform: platform.to_string(),
            platform_key: platform_key.to_string(),
            nickname: ContactField::empty(),
            remark: ContactField::empty(),
            fields: BTreeMap::new(),
            tags: Vec::new(),
            relation: "unknown".to_string(),
            origin: "observed".to_string(),
            created_at: now,
            updated_at: now,
        }
    }

    pub fn get_field(&self, key: &str) -> ContactField {
        self.fields.get(key).cloned().unwrap_or_default()
    }

    pub fn field_value(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(|f| f.value.as_deref())
    }

    /// Record an observed value; locked fields are never overwritten.
    pub fn set_observed(
        &mut self,
        key: &str,
        value: &str,
        source_type: SourceType,
        detail: &str,
        raw_text: Option<&str>,
        confidence: f32,
    ) -> Result<(), ModelError> {
        if let Some(current) = self.fields.get(key) {
            if current.locked {
                return Ok(());
            }
        }
        let field = ContactField::observed(value, source_type, detail, raw_text, confidence)?;
        self.fields.insert(key.to_string(), field);
        self.updated_at = utcnow();
        Ok(())
    }

    pub fn accept_field_candidate(&mut self, key: &str, value: &str, confirmed_by: &str) {
        let mut field = self.fields.get(key).cloned().unwrap_or_default();
        field.accept_candidate(value, confirmed_by);
        self.fields.insert(key.to_string(), field);
        self.updated_at = utcnow();
    }

    pub fn display_name(&self) -> String {
        let candidates = [
            self.field_value("name"),
            self.remark.value.as_deref(),
            self.nickname.value.as_deref(),
            Some(self.platform_key.as_str()),
        ];
        for candidate in candidates.into_iter().flatten() {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        self.platform_key.clone()
    }

    pub fn completeness(&self) -> f32 {
        let filled = CORE_FIELD_KEYS
            .iter()
            .filter(|key| {
                self.field_value(key)
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false)
            })
            .count();
        (filled as f32 / CORE_FIELD_KEYS.len() as f32 * 1000.0).round() / 1000.0
    }

    pub fn searchable_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = &self.nickname.value {
            parts.push(v.clone());
        }
        if let Some(v) = &self.remark.value {
            parts.push(v.clone());
        }
        for field in self.fields.values() {
            if let Some(v) = &field.value {
                parts.push(v.clone());
            }
            if let Some(first) = field.candidates.first() {
                parts.push(first.clone());
            }
        }
        parts.extend(self.tags.iter().cloned());
        parts.join(" ")
    }
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagDefinition {
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagSuggestion {
    pub tag: String,
    pub category: String,
    pub confidence: f32,
    #[serde(default)]
    pub reason: String,
}

// ---------------------------------------------------------------------------
// Remark rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RemarkRule {
    pub name: String,
    pub template: String,
    pub personal_template: String,
    pub separator: String,
    pub max_length: usize,
    pub fallbacks: Vec<String>,
}

impl Default for RemarkRule {
    fn default() -> Self {
        Self {
            name: "default".to_string(),
            template: "{name}-{company}-{title}".to_string(),
            personal_template: "{name}-个人朋友".to_string(),
            separator: "-".to_string(),
            max_length: 32,
            fallbacks: vec![
                "{name}-{company}".to_string(),
                "{name}-{relationship}".to_string(),
                "{name}".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemarkStatus {
    Ok,
    Unchanged,
    MissingName,
    TooLong,
    InvalidChars,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemarkProposal {
    pub contact_id: String,
    pub display_name: String,
    pub current_remark: Option<String>,
    pub proposed_remark: Option<String>,
    pub status: RemarkStatus,
    #[serde(default)]
    pub reasons: Vec<String>,
}

// ---------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionKind {
    #[serde(rename = "消息免打扰")]
    Mute,
    #[serde(rename = "不看他（她）的朋友圈")]
    MomentsHideTheirs,
    #[serde(rename = "不让他（她）看我的朋友圈")]
    MomentsHideMine,
    #[serde(rename = "仅聊天")]
    ChatOnly,
    #[serde(rename = "置顶聊天")]
    Pinned,
    #[serde(rename = "星标好友")]
    Star,
}

impl PermissionKind {
    pub fn all() -> [PermissionKind; 6] {
        [
            PermissionKind::Mute,
            PermissionKind::MomentsHideTheirs,
            PermissionKind::MomentsHideMine,
            PermissionKind::ChatOnly,
            PermissionKind::Pinned,
            PermissionKind::Star,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            PermissionKind::Mute => "消息免打扰",
            PermissionKind::MomentsHideTheirs => "不看他（她）的朋友圈",
            PermissionKind::MomentsHideMine => "不让他（她）看我的朋友圈",
            PermissionKind::ChatOnly => "仅聊天",
            PermissionKind::Pinned => "置顶聊天",
            PermissionKind::Star => "星标好友",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityStatus {
    Supported,
    Unsupported,
    Unknown,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionCapability {
    pub platform: String,
    #[serde(default = "default_app_version")]
    pub app_version: String,
    pub kind: PermissionKind,
    pub status: CapabilityStatus,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub verified_at: Option<DateTime<Utc>>,
}

fn default_app_version() -> String {
    "unknown".to_string()
}

// ---------------------------------------------------------------------------
// Tasks / preview / execution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Planned,
    Previewed,
    Approved,
    Rejected,
    Cancelled,
    Executing,
    Completed,
    PartiallyCompleted,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskIntent {
    FindNoRemark,
    FindByCompany,
    FindStale,
    BatchTag,
    BatchRemark,
    SetPermission,
    Unknown,
}

impl TaskIntent {
    pub fn is_query(self) -> bool {
        matches!(
            self,
            TaskIntent::FindNoRemark | TaskIntent::FindByCompany | TaskIntent::FindStale
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskPlan {
    #[serde(default = "default_task_id")]
    pub id: String,
    pub instruction: String,
    pub intent: TaskIntent,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_json_object")]
    pub params: Value,
    #[serde(default = "default_json_object")]
    pub filters: Value,
    pub status: TaskStatus,
    #[serde(default = "default_planner")]
    pub planner: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub preview_id: Option<String>,
    #[serde(default)]
    pub approved_by: Option<String>,
    #[serde(default)]
    pub approved_at: Option<DateTime<Utc>>,
    #[serde(default = "utcnow")]
    pub created_at: DateTime<Utc>,
    #[serde(default = "utcnow")]
    pub updated_at: DateTime<Utc>,
}

fn default_task_id() -> String {
    new_id("task_")
}
fn default_planner() -> String {
    "rule".to_string()
}

impl TaskPlan {
    pub fn new(instruction: &str, intent: TaskIntent, title: &str, planner: &str) -> Self {
        let now = utcnow();
        Self {
            id: new_id("task_"),
            instruction: instruction.to_string(),
            intent,
            title: title.to_string(),
            params: default_json_object(),
            filters: default_json_object(),
            status: TaskStatus::Planned,
            planner: planner.to_string(),
            summary: String::new(),
            preview_id: None,
            approved_by: None,
            approved_at: None,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewItem {
    pub contact_id: String,
    #[serde(default)]
    pub contact_label: String,
    pub action: String,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default = "default_item_status")]
    pub status: String,
    #[serde(default)]
    pub reason: String,
    /// Machine-readable action payload: e.g. {"tags": [...]}, {"kind": "...", "enabled": true}
    #[serde(default)]
    pub payload: Value,
}

fn default_item_status() -> String {
    "ok".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationPreview {
    #[serde(default = "default_preview_id")]
    pub id: String,
    pub plan_id: String,
    #[serde(default)]
    pub items: Vec<PreviewItem>,
    #[serde(default)]
    pub counts: BTreeMap<String, usize>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default = "default_true")]
    pub requires_confirmation: bool,
    #[serde(default = "utcnow")]
    pub created_at: DateTime<Utc>,
}

fn default_preview_id() -> String {
    new_id("prev_")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemExecutionResult {
    pub contact_id: String,
    #[serde(default)]
    pub contact_label: String,
    pub action: String,
    #[serde(default)]
    pub target: Option<String>,
    pub success: bool,
    #[serde(default = "default_attempts")]
    pub attempts: u32,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub detail: String,
}

fn default_attempts() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub plan_id: String,
    #[serde(default = "utcnow")]
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub succeeded: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub verified: usize,
    #[serde(default)]
    pub skipped: usize,
    #[serde(default)]
    pub results: Vec<ItemExecutionResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default = "utcnow")]
    pub ts: DateTime<Utc>,
    #[serde(default = "default_actor")]
    pub actor: String,
    pub action: String,
    #[serde(default)]
    pub entity: String,
    #[serde(default)]
    pub entity_id: String,
    #[serde(default = "default_json_object")]
    pub detail: Value,
}

fn default_actor() -> String {
    "system".to_string()
}
