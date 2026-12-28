//! Platform adapters: WeChat Desktop (Windows + Windows-MCP), WeChat Android
//! (ADB + UIAutomator + OCR), and a simulated platform used for deterministic
//! end-to-end tests.
//!
//! All adapters expose *observed* contacts (verified snapshots) and the
//! mutation primitives required by the TaskEngine. Real WeChat adapters keep
//! write operations guarded until their permission/UI paths have been verified
//! on a real client.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::mcp::McpError;
use crate::models::{CapabilityStatus, ContactProfile, PermissionKind};
use crate::ocr::{OcrEngine, OcrError};

pub mod adb;
pub mod simulated;
pub mod wechat_android;
pub mod wechat_desktop;
pub mod windows;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("platform error: {0}")]
    Message(String),
    #[error("capability `{0}` is not verified as supported on {1}")]
    UnverifiedCapability(String, String),
    #[error("not implemented: {0}")]
    NotImplemented(String),
    #[error("mcp error: {0}")]
    Mcp(#[from] McpError),
    #[error("ocr error: {0}")]
    Ocr(#[from] OcrError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// A generic UI element observed via UIA / UIAutomator / snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiElement {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub role: String,
    /// `[x0, y0, x1, y1]`
    #[serde(default)]
    pub bounds: Option<[f32; 4]>,
    #[serde(default)]
    pub clickable: bool,
    #[serde(default)]
    pub text: Option<String>,
}

/// What the screen currently shows (scene + raw lines + elements + image).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ScreenContext {
    pub platform: String,
    pub scene: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub text_lines: Vec<String>,
    #[serde(default)]
    pub image_path: Option<String>,
    #[serde(default)]
    pub elements: Vec<UiElement>,
}

/// Where a text line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationChannel {
    Uia,
    Ocr,
    Platform,
}

impl From<ObservationChannel> for crate::models::SourceType {
    fn from(value: ObservationChannel) -> Self {
        match value {
            ObservationChannel::Uia => crate::models::SourceType::Uia,
            ObservationChannel::Ocr => crate::models::SourceType::Ocr,
            ObservationChannel::Platform => crate::models::SourceType::Platform,
        }
    }
}

/// Adapter contract used by [`crate::engine::TaskEngine`].
pub trait PlatformAdapter: Send {
    fn platform(&self) -> &str;
    fn app_version(&self) -> &str;

    /// Read-only: observe every contact currently listed by the platform.
    /// Returned profiles carry verified observations (UIA / OCR / platform).
    fn scan_contacts(
        &mut self,
        ocr: &mut dyn OcrEngine,
    ) -> Result<Vec<ContactProfile>, PlatformError>;

    /// Read-only: re-read one contact for verification after a mutation.
    fn refresh_contact(
        &mut self,
        platform_key: &str,
    ) -> Result<Option<ContactProfile>, PlatformError>;

    /// Mutating: write one remark (备注) and return once the platform accepted it.
    fn set_remark(&mut self, platform_key: &str, new_remark: &str) -> Result<(), PlatformError>;

    /// Read-only: current remark as observed on the platform.
    fn read_remark(&mut self, platform_key: &str) -> Result<Option<String>, PlatformError>;

    /// Mutating: toggle a permission (e.g. 消息免打扰).
    fn set_permission(
        &mut self,
        platform_key: &str,
        kind: PermissionKind,
        enabled: bool,
    ) -> Result<(), PlatformError>;

    /// Read-only: observed permission state.
    fn read_permission(
        &mut self,
        platform_key: &str,
        kind: PermissionKind,
    ) -> Result<Option<bool>, PlatformError>;

    /// Probe what this platform/version supports. Default: `UNKNOWN`.
    fn probe_permission(&mut self, _kind: PermissionKind) -> CapabilityStatus {
        CapabilityStatus::Unknown
    }
}

/// Merge a freshly observed contact profile into an existing stored one.
/// Observed fields overwrite unlocked stored fields; local tags/relation are
/// preserved; `locked` fields are never overwritten.
pub fn merge_observed(
    existing: Option<ContactProfile>,
    observed: &ContactProfile,
) -> ContactProfile {
    let mut target = match existing {
        Some(existing) => existing,
        None => observed.clone(),
    };
    for (key, new_field) in &observed.fields {
        let locked = target.fields.get(key).map(|f| f.locked).unwrap_or(false);
        if !locked {
            target.fields.insert(key.clone(), new_field.clone());
        }
    }
    if !target.nickname.locked && !observed.nickname.is_empty() {
        target.nickname = observed.nickname.clone();
    }
    if !target.remark.locked && !observed.remark.is_empty() {
        target.remark = observed.remark.clone();
    }
    if target.relation == "unknown" && observed.relation != "unknown" {
        target.relation = observed.relation.clone();
    }
    let mut tags: Vec<String> = target.tags.clone();
    for tag in &observed.tags {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
    tags.sort();
    target.tags = tags;
    target.platform = observed.platform.clone();
    target.platform_key = observed.platform_key.clone();
    target.updated_at = crate::models::utcnow();
    target
}

/// Shared helper: build a contact profile from plain text lines attributed to
/// a single observation channel.
pub fn profile_from_observed_text(
    platform: &str,
    platform_key: &str,
    display: &str,
    lines: &[String],
    channel: ObservationChannel,
    detail: &str,
) -> ContactProfile {
    use crate::extract::extract_from_text;
    use crate::models::ContactField;

    let mut profile = ContactProfile::new(platform, platform_key);
    let mut key = platform_key.trim().to_string();
    if key.is_empty() {
        key = display.trim().to_string();
        profile.platform_key = key.clone();
    }
    if !display.trim().is_empty() {
        if let Ok(field) =
            ContactField::observed(display.trim(), channel.into(), detail, Some(display), 0.9)
        {
            profile.nickname = field;
        }
    }
    let text = lines.join("\n");
    let extracted = extract_from_text(&text);
    for (field_key, value) in extracted {
        if field_key == "remark" {
            if let Ok(field) = ContactField::observed(
                &value.value,
                channel.into(),
                detail,
                Some(&value.value),
                value.confidence,
            ) {
                profile.remark = field;
            }
            continue;
        }
        let _ = profile.set_observed(
            &field_key,
            &value.value,
            channel.into(),
            &format!("{detail} [{}]", value.rule),
            Some(&value.value),
            value.confidence,
        );
    }
    if profile.field_value("name").is_none() && crate::extract::is_likely_person_name(display) {
        let _ = profile.set_observed(
            "name",
            display.trim(),
            channel.into(),
            detail,
            Some(display),
            0.7,
        );
    }
    profile
}

/// Filter helper shared by planner/engine tests: flatten contact fields for
/// debugging output.
pub fn contact_debug_map(profile: &ContactProfile) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for key in crate::models::PROFILE_FIELD_KEYS {
        if let Some(v) = profile.field_value(key) {
            map.insert(key.to_string(), v.to_string());
        }
    }
    map.insert("platform".to_string(), profile.platform.clone());
    map.insert("platform_key".to_string(), profile.platform_key.clone());
    map.insert(
        "remark".to_string(),
        profile.remark.value.clone().unwrap_or_default(),
    );
    map
}
