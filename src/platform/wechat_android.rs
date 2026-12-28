//! WeChat Android adapter: ADB (`uiautomator dump` → UIAutomator XML) plus
//! `screencap` + OCR fallback. Read-only perception is implemented; write
//! operations stay guarded until verified on a real device.

use std::path::PathBuf;

use crate::extract::{extract_from_text, extract_name_candidate, is_likely_person_name};
use crate::models::{CapabilityStatus, ContactProfile, PermissionKind};
use crate::ocr::{OcrEngine, OcrResult};
use crate::platform::adb::{parse_ui_xml, AdbClient, UiNode};
use crate::platform::{
    profile_from_observed_text, ObservationChannel, PlatformAdapter, PlatformError,
};

pub const PLATFORM: &str = "wechat_android";
const WECHAT_PACKAGE: &str = "com.tencent.mm";
const LIST_CHROME: [&str; 12] = [
    "微信",
    "通讯录",
    "发现",
    "我",
    "搜索",
    "新的朋友",
    "群聊",
    "标签",
    "公众号",
    "朋友圈",
    "视频号",
    "扫一扫",
];

pub struct WeChatAndroid {
    adb: AdbClient,
    platform: String,
    app_version: String,
    work_dir: PathBuf,
    seq: u64,
}

impl WeChatAndroid {
    pub fn new(adb: AdbClient, app_version: &str, work_dir: impl Into<PathBuf>) -> Self {
        Self {
            adb,
            platform: PLATFORM.to_string(),
            app_version: if app_version.trim().is_empty() {
                "unknown".to_string()
            } else {
                app_version.to_string()
            },
            work_dir: work_dir.into(),
            seq: 0,
        }
    }

    pub fn adb(&self) -> &AdbClient {
        &self.adb
    }

    pub fn app_version_str(&self) -> &str {
        &self.app_version
    }

    /// Pure parser: turn a UIAutomator node dump (+ OCR lines) into observed
    /// contact profiles. Exposed for unit tests with fixture XML.
    pub fn scan_from_nodes(&self, nodes: &[UiNode], ocr_lines: &[String]) -> Vec<ContactProfile> {
        let wechat_nodes: Vec<&UiNode> = nodes
            .iter()
            .filter(|n| n.package.is_empty() || n.package.starts_with(WECHAT_PACKAGE))
            .collect();
        let mut node_texts: Vec<String> = Vec::new();
        for node in &wechat_nodes {
            if let Some(text) = node.display_text() {
                let text = text.trim();
                if !text.is_empty() && !node_texts.iter().any(|t| t == text) {
                    node_texts.push(text.to_string());
                }
            }
        }
        let mut texts = node_texts.clone();
        for line in ocr_lines {
            let line = line.trim();
            if !line.is_empty() && !texts.iter().any(|t| t == line) {
                texts.push(line.to_string());
            }
        }

        // Detail detection trusts the UI hierarchy only; stray OCR lines on a
        // list screen must never flip the scene.
        let detail_like = node_texts.iter().any(|t| {
            t.contains("朋友权限")
                || t.starts_with("备注：")
                || t.starts_with("备注:")
                || t == "备注"
        });
        if detail_like {
            let name = extract_name_candidate(&node_texts).or_else(|| {
                extract_from_text(&texts.join("\n"))
                    .get("name")
                    .map(|f| f.value.clone())
            });
            if let Some(name) = name {
                let profile = profile_from_observed_text(
                    PLATFORM,
                    &name,
                    &name,
                    &texts,
                    ObservationChannel::Uia,
                    "wechat_android contact detail (uiautomator + ocr)",
                );
                return vec![profile];
            }
        }

        let mut candidates: Vec<String> = Vec::new();
        for node in &wechat_nodes {
            let Some(raw) = node.display_text() else {
                continue;
            };
            let text = raw.trim();
            if !is_contact_candidate(text, node) {
                continue;
            }
            if !candidates.iter().any(|c| c == text) {
                candidates.push(text.to_string());
            }
        }
        let mut profiles: Vec<ContactProfile> = candidates
            .iter()
            .map(|name| {
                profile_from_observed_text(
                    PLATFORM,
                    name,
                    name,
                    std::slice::from_ref(name),
                    ObservationChannel::Uia,
                    "wechat_android contact list (uiautomator dump)",
                )
            })
            .collect();
        if profiles.is_empty() {
            // OCR fallback when the accessibility tree exposes nothing useful.
            for line in ocr_lines {
                let text = line.trim();
                if text.is_empty() || text.chars().count() > 24 || LIST_CHROME.contains(&text) {
                    continue;
                }
                if !is_likely_person_name(text) {
                    continue;
                }
                if profiles.iter().any(|p| p.platform_key == text) {
                    continue;
                }
                profiles.push(profile_from_observed_text(
                    PLATFORM,
                    text,
                    text,
                    &[text.to_string()],
                    ObservationChannel::Ocr,
                    "wechat_android contact list (screencap + ocr fallback)",
                ));
            }
        }
        profiles
    }

    fn next_shot_path(&mut self) -> PathBuf {
        self.seq += 1;
        self.work_dir.join(format!("android_{:04}.png", self.seq))
    }

    fn guard(&self, action: &str) -> PlatformError {
        PlatformError::UnverifiedCapability(
            format!("{action}（WeChatAndroid 写入路径尚未在真机上验证）"),
            format!("{}@{}", self.platform, self.app_version),
        )
    }
}

fn is_contact_candidate(text: &str, node: &UiNode) -> bool {
    if text.chars().count() < 2 || text.chars().count() > 24 {
        return false;
    }
    if LIST_CHROME.contains(&text)
        || text.contains('：')
        || text.contains(':')
        || text.starts_with("备注")
    {
        return false;
    }
    let rid = node.resource_id.to_lowercase();
    let hint = rid.contains("contact")
        || rid.contains("friend")
        || rid.contains("nickname")
        || rid.contains("tv_name");
    hint || (node.clickable && (is_likely_person_name(text) || text.chars().count() >= 2))
}

impl PlatformAdapter for WeChatAndroid {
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
        let xml = self.adb.dump_ui()?;
        let nodes = parse_ui_xml(&xml)?;
        let shot_path = self.next_shot_path();
        let png = self.adb.screencap(&shot_path)?;
        let ocr_result: OcrResult = ocr.recognize(&png).unwrap_or_default();
        Ok(self.scan_from_nodes(&nodes, &ocr_result.texts()))
    }

    fn refresh_contact(
        &mut self,
        platform_key: &str,
    ) -> Result<Option<ContactProfile>, PlatformError> {
        let xml = self.adb.dump_ui()?;
        let nodes = parse_ui_xml(&xml)?;
        Ok(self
            .scan_from_nodes(&nodes, &[])
            .into_iter()
            .find(|p| p.platform_key == platform_key))
    }

    fn set_remark(&mut self, _platform_key: &str, _new_remark: &str) -> Result<(), PlatformError> {
        Err(self.guard("修改备注"))
    }

    fn read_remark(&mut self, _platform_key: &str) -> Result<Option<String>, PlatformError> {
        Err(PlatformError::NotImplemented(
            "WeChatAndroid 未实现备注回读（需要真机 UI 验证）".into(),
        ))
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
            "WeChatAndroid 未实现权限状态读取（需要真机 UI 验证）".into(),
        ))
    }

    fn probe_permission(&mut self, _kind: PermissionKind) -> CapabilityStatus {
        CapabilityStatus::Unknown
    }
}
