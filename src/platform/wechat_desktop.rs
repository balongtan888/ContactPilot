//! WeChat Desktop (Windows) adapter.
//!
//! Perception = [`ScreenSource`] (screenshot + UI tree + OCR) → [`ScreenContext`]
//! → contact profiles with verified observed fields. Write operations are
//! intentionally guarded: on a real WeChat desktop client the remark/permission
//! UI paths have NOT been verified in this environment, so `set_remark` and
//! `set_permission` return [`PlatformError::UnverifiedCapability`].

use std::collections::BTreeMap;

use crate::extract::{extract_from_text, extract_name_candidate, is_likely_person_name};
use crate::models::{CapabilityStatus, ContactField, ContactProfile, PermissionKind, SourceType};
use crate::ocr::OcrEngine;
use crate::platform::{
    profile_from_observed_text, ObservationChannel, PlatformAdapter, PlatformError, ScreenContext,
    UiElement,
};

pub const PLATFORM: &str = "wechat_desktop";

const LIST_CHROME: [&str; 10] = [
    "通讯录",
    "新的朋友",
    "仅聊天的朋友",
    "群聊",
    "标签",
    "公众号",
    "搜索",
    "联系人",
    "微信",
    "服务号",
];

/// Where a [`ScreenContext`] comes from. Real Windows uses
/// [`crate::platform::windows::WindowsMcpScreen`]; tests can plug a stub.
pub trait ScreenSource: Send {
    fn capture(&mut self, ocr: &mut dyn OcrEngine) -> Result<ScreenContext, PlatformError>;
    fn app_version(&self) -> String {
        "unknown".to_string()
    }
    fn app_name(&self) -> String {
        "微信".to_string()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListEntry {
    pub key: String,
    pub label: String,
    pub channel: ObservationChannel,
}

/// Guess which WeChat scene the context shows if the screen source did not say.
pub fn detect_scene(context: &ScreenContext) -> &'static str {
    if !context.scene.is_empty() && context.scene != "unknown" {
        return match context.scene.as_str() {
            "contact_list" => "contact_list",
            "contact_detail" => "contact_detail",
            _ => "unknown",
        };
    }
    if let Some(title) = &context.title {
        if title.contains(" - ") || title.contains("备注") {
            return "contact_detail";
        }
    }
    let has_remark = context
        .text_lines
        .iter()
        .any(|l| l.contains("备注") || l.contains("朋友权限") || l.contains("微信号"));
    if has_remark {
        return "contact_detail";
    }
    if context.elements.iter().any(is_contact_row) {
        return "contact_list";
    }
    if context.text_lines.iter().any(|l| l.contains("通讯录")) {
        return "contact_list";
    }
    "unknown"
}

fn is_contact_row(element: &UiElement) -> bool {
    let role = element.role.to_lowercase();
    let id = element.id.to_lowercase();
    let row_role = matches!(
        role.as_str(),
        "listitem" | "list_item" | "cell" | "treeitem"
    );
    let row_id = id.contains("contact") || id.contains("session_item") || id.contains("friend");
    (row_role || row_id) && !element.label.trim().is_empty() && element.clickable
}

/// Extract contact rows from a contact-list context (UIA elements first, OCR
/// lines as fallback).
pub fn parse_list_entries(context: &ScreenContext) -> Vec<ListEntry> {
    let mut entries: Vec<ListEntry> = Vec::new();
    for element in &context.elements {
        if is_contact_row(element) {
            let label = element.label.trim().to_string();
            if !entries.iter().any(|e| e.key == label) {
                entries.push(ListEntry {
                    key: label.clone(),
                    label,
                    channel: ObservationChannel::Uia,
                });
            }
        }
    }
    if entries.is_empty() {
        for line in &context.text_lines {
            let label = line.trim();
            if label.is_empty() || label.chars().count() > 24 {
                continue;
            }
            if LIST_CHROME.contains(&label)
                || label.contains("搜索")
                || label.contains('：')
                || label.contains(':')
            {
                continue;
            }
            if is_likely_person_name(label) && !entries.iter().any(|e| e.key == label) {
                entries.push(ListEntry {
                    key: label.to_string(),
                    label: label.to_string(),
                    channel: ObservationChannel::Ocr,
                });
            }
        }
    }
    entries
}

/// Parse a contact-detail screen into an observed profile.
pub fn parse_detail(context: &ScreenContext) -> Option<ContactProfile> {
    let mut lines: Vec<String> = Vec::new();
    if let Some(title) = &context.title {
        if !title.trim().is_empty() {
            lines.push(title.clone());
        }
    }
    for line in &context.text_lines {
        let l = line.trim();
        if !l.is_empty() && !lines.iter().any(|x| x == l) {
            lines.push(l.to_string());
        }
    }
    if lines.is_empty() {
        return None;
    }
    let name = context
        .title
        .as_ref()
        .and_then(|t| {
            let head = t
                .split(['-', '—', '|', '｜', '（', '('])
                .next()
                .unwrap_or("")
                .trim();
            if is_likely_person_name(head) {
                Some(head.to_string())
            } else {
                None
            }
        })
        .or_else(|| extract_name_candidate(&lines))
        .or_else(|| {
            extract_from_text(&lines.join("\n"))
                .get("name")
                .map(|f| f.value.clone())
        })?;
    let mut profile = profile_from_observed_text(
        PLATFORM,
        &name,
        &name,
        &lines,
        ObservationChannel::Ocr,
        "wechat_desktop contact detail (OCR lines)",
    );
    // Make sure the name from the detail title wins over heuristic extraction.
    let _ = profile.set_observed(
        "name",
        &name,
        SourceType::Ocr,
        "wechat_desktop detail title",
        Some(&name),
        0.85,
    );
    Some(profile)
}

pub struct WeChatDesktop {
    screen: Box<dyn ScreenSource>,
    platform: String,
    app_version: String,
    last_context: Option<ScreenContext>,
}

impl WeChatDesktop {
    pub fn new(screen: Box<dyn ScreenSource>) -> Self {
        let app_version = screen.app_version();
        Self {
            screen,
            platform: PLATFORM.to_string(),
            app_version,
            last_context: None,
        }
    }

    pub fn app_version_str(&self) -> &str {
        &self.app_version
    }

    pub fn last_context(&self) -> Option<&ScreenContext> {
        self.last_context.as_ref()
    }

    /// Capture the screen and classify the scene.
    pub fn observe(&mut self, ocr: &mut dyn OcrEngine) -> Result<ScreenContext, PlatformError> {
        let mut context = self.screen.capture(ocr)?;
        let scene = detect_scene(&context).to_string();
        context.scene = scene;
        context.platform = self.platform.clone();
        self.last_context = Some(context.clone());
        Ok(context)
    }

    /// Turn a captured context into observed contact profiles (read-only).
    pub fn profiles_from_context(context: &ScreenContext) -> Vec<ContactProfile> {
        match detect_scene(context) {
            "contact_list" => parse_list_entries(context)
                .into_iter()
                .map(|entry| {
                    profile_from_observed_text(
                        PLATFORM,
                        &entry.key,
                        &entry.label,
                        std::slice::from_ref(&entry.label),
                        entry.channel,
                        "wechat_desktop contact list observation",
                    )
                })
                .collect(),
            "contact_detail" => parse_detail(context).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Group OCR text lines of the current context into a field map (helper used
    /// by tests and diagnostics; never verified by itself).
    pub fn extracted_fields(
        context: &ScreenContext,
    ) -> BTreeMap<String, crate::extract::ExtractedField> {
        extract_from_text(&context.text_lines.join("\n"))
    }

    fn guard(&self, action: &str) -> PlatformError {
        PlatformError::UnverifiedCapability(
            format!("{action}（WeChatDesktop 写入路径尚未在真实 Windows 微信上验证）"),
            format!("{}@{}", self.platform, self.app_version),
        )
    }
}

impl PlatformAdapter for WeChatDesktop {
    fn platform(&self) -> &str {
        &self.platform
    }

    fn app_version(&self) -> &str {
        &self.app_version
    }

    fn scan_contacts(
        &mut self,
        ocr: &mut dyn OcrEngine,
    ) -> Result<Vec<ContactProfile>, PlatformError> {
        let context = self.observe(ocr)?;
        Ok(Self::profiles_from_context(&context))
    }

    fn refresh_contact(
        &mut self,
        platform_key: &str,
    ) -> Result<Option<ContactProfile>, PlatformError> {
        let context = self.observe(&mut crate::ocr::UnavailableOcrEngine)?;
        Ok(Self::profiles_from_context(&context)
            .into_iter()
            .find(|p| p.platform_key == platform_key))
    }

    fn set_remark(&mut self, _platform_key: &str, _new_remark: &str) -> Result<(), PlatformError> {
        Err(self.guard("修改备注"))
    }

    fn read_remark(&mut self, platform_key: &str) -> Result<Option<String>, PlatformError> {
        let context = self.observe(&mut crate::ocr::UnavailableOcrEngine)?;
        match parse_detail(&context) {
            Some(profile) if profile.platform_key == platform_key => {
                Ok(profile.remark.value.clone())
            }
            _ => Ok(None),
        }
    }

    fn set_permission(
        &mut self,
        _platform_key: &str,
        _kind: PermissionKind,
        _enabled: bool,
    ) -> Result<(), PlatformError> {
        Err(self.guard("设置好友权限"))
    }

    fn read_permission(
        &mut self,
        _platform_key: &str,
        _kind: PermissionKind,
    ) -> Result<Option<bool>, PlatformError> {
        Err(PlatformError::NotImplemented(
            "WeChatDesktop 未实现权限状态读取（需要真实客户端上的 UI 验证）".into(),
        ))
    }

    fn probe_permission(&mut self, _kind: PermissionKind) -> CapabilityStatus {
        CapabilityStatus::Unknown
    }
}

/// Field observed in a detail pane is verified OCR text.
pub fn observed_field(
    value: &str,
    detail: &str,
) -> Result<ContactField, crate::models::ModelError> {
    ContactField::observed(value, SourceType::Ocr, detail, Some(value), 0.85)
}
