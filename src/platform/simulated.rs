//! Simulated WeChat platform — a deterministic, file-backed test double with
//! the same adapter contract as real platforms. Used for end-to-end tests and
//! offline demos. It is explicitly labelled `wechat_sim` everywhere so its
//! results can never be mistaken for real WeChat data.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::extract::{extract_from_text, is_likely_person_name};
use crate::models::{CapabilityStatus, ContactField, ContactProfile, PermissionKind, SourceType};
use crate::ocr::OcrEngine;
use crate::platform::{PlatformAdapter, PlatformError};

fn default_relation() -> String {
    "business".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SimContact {
    /// Platform key / stable id inside the simulated platform.
    pub id: String,
    pub nickname: String,
    pub remark: Option<String>,
    /// Detail pane lines such as `姓名：张伟`, `公司：重庆某某科技有限公司`, `职位：采购经理`.
    pub detail_lines: Vec<String>,
    pub tags: Vec<String>,
    pub relation: String,
    /// `YYYY-MM-DD` of last interaction (optional).
    pub last_contact: Option<String>,
    /// Permission label -> enabled.
    pub permissions: BTreeMap<String, bool>,
}

impl Default for SimContact {
    fn default() -> Self {
        Self {
            id: String::new(),
            nickname: String::new(),
            remark: None,
            detail_lines: Vec::new(),
            tags: Vec::new(),
            relation: default_relation(),
            last_contact: None,
            permissions: BTreeMap::new(),
        }
    }
}

impl SimContact {
    pub fn new(id: &str, nickname: &str) -> Self {
        Self {
            id: id.to_string(),
            nickname: nickname.to_string(),
            ..Default::default()
        }
    }

    pub fn with_detail(id: &str, nickname: &str, lines: &[&str]) -> Self {
        Self {
            id: id.to_string(),
            nickname: nickname.to_string(),
            detail_lines: lines.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    pub fn with_remark(mut self, remark: &str) -> Self {
        self.remark = Some(remark.to_string());
        self
    }

    pub fn with_tags(mut self, tags: &[&str]) -> Self {
        self.tags = tags.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_relation(mut self, relation: &str) -> Self {
        self.relation = relation.to_string();
        self
    }

    pub fn with_last_contact(mut self, date: &str) -> Self {
        self.last_contact = Some(date.to_string());
        self
    }
}

fn default_app_version() -> String {
    "sim-1.0".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SimState {
    pub app_version: String,
    pub contacts: Vec<SimContact>,
    /// Ordered log of operations performed on the simulated platform.
    pub actions: Vec<Value>,
    /// Injected failures: key -> remaining failures before success.
    /// Keys: `remark:<contact_id>`, `permission:<contact_id>:<权限名>`.
    pub fail_next: BTreeMap<String, u32>,
}

impl Default for SimState {
    fn default() -> Self {
        Self {
            app_version: default_app_version(),
            contacts: Vec::new(),
            actions: Vec::new(),
            fail_next: BTreeMap::new(),
        }
    }
}

pub struct SimulatedPlatform {
    platform: String,
    state: SimState,
    state_path: Option<PathBuf>,
}

impl SimulatedPlatform {
    pub fn new(state: SimState) -> Self {
        Self {
            platform: "wechat_sim".to_string(),
            state,
            state_path: None,
        }
    }

    pub fn from_contacts(contacts: Vec<SimContact>) -> Self {
        Self::new(SimState {
            contacts,
            ..Default::default()
        })
    }

    /// Attach a JSON state file: loaded if it exists (and is valid), otherwise
    /// the current state is used and written on the next mutation.
    pub fn with_state_file(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(loaded) = serde_json::from_str::<SimState>(&raw) {
                self.state = loaded;
            }
        }
        self.state_path = Some(path);
        self
    }

    pub fn state(&self) -> &SimState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut SimState {
        &mut self.state
    }

    pub fn state_path(&self) -> Option<&Path> {
        self.state_path.as_deref()
    }

    /// Inject `times` transient failures for an action key, e.g.
    /// `remark:wx_zhangwei` or `permission:wx_zhangwei:消息免打扰`.
    pub fn seed_failure(&mut self, key: &str, times: u32) {
        self.state.fail_next.insert(key.to_string(), times);
    }

    pub fn save(&self) -> Result<(), PlatformError> {
        if let Some(path) = &self.state_path {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            std::fs::write(path, serde_json::to_string_pretty(&self.state)?)?;
        }
        Ok(())
    }

    fn record(&mut self, action: &str, detail: Value) {
        self.state
            .actions
            .push(json!({"action": action, "detail": detail}));
    }

    fn fail_injected(&mut self, key: &str) -> bool {
        if let Some(remaining) = self.state.fail_next.get_mut(key) {
            if *remaining > 0 {
                *remaining -= 1;
                return true;
            }
        }
        false
    }

    fn sim_contact(&self, platform_key: &str) -> Option<&SimContact> {
        self.state.contacts.iter().find(|c| c.id == platform_key)
    }

    fn profile_from(&self, contact: &SimContact) -> ContactProfile {
        let mut profile = ContactProfile::new(&self.platform, &contact.id);
        if !contact.nickname.trim().is_empty() {
            if let Ok(field) = ContactField::observed(
                contact.nickname.trim(),
                SourceType::Platform,
                "simulated platform contact list",
                Some(&contact.nickname),
                1.0,
            ) {
                profile.nickname = field;
            }
        }
        if let Some(remark) = &contact.remark {
            if let Ok(field) = ContactField::observed(
                remark,
                SourceType::Platform,
                "simulated platform remark",
                Some(remark),
                1.0,
            ) {
                profile.remark = field;
            }
        }
        if !contact.detail_lines.is_empty() {
            let text = contact.detail_lines.join("\n");
            for (key, value) in extract_from_text(&text) {
                if key == "remark" {
                    if let Ok(field) = ContactField::observed(
                        &value.value,
                        SourceType::Platform,
                        "simulated detail pane",
                        Some(&value.value),
                        value.confidence,
                    ) {
                        profile.remark = field;
                    }
                    continue;
                }
                let _ = profile.set_observed(
                    &key,
                    &value.value,
                    SourceType::Platform,
                    &format!("simulated detail pane [{}]", value.rule),
                    Some(&value.value),
                    value.confidence,
                );
            }
        }
        if profile.field_value("name").is_none() && is_likely_person_name(&contact.nickname) {
            let _ = profile.set_observed(
                "name",
                contact.nickname.trim(),
                SourceType::Platform,
                "simulated nickname used as name",
                Some(&contact.nickname),
                0.8,
            );
        }
        if let Some(date) = &contact.last_contact {
            let _ = profile.set_observed(
                "last_contact",
                date,
                SourceType::Platform,
                "simulated last_contact",
                Some(date),
                1.0,
            );
        }
        profile.tags = contact.tags.clone();
        profile.relation = contact.relation.clone();
        profile
    }
}

impl PlatformAdapter for SimulatedPlatform {
    fn platform(&self) -> &str {
        &self.platform
    }

    fn app_version(&self) -> &str {
        &self.state.app_version
    }

    fn scan_contacts(
        &mut self,
        _ocr: &mut dyn OcrEngine,
    ) -> Result<Vec<ContactProfile>, PlatformError> {
        self.record(
            "scan_contacts",
            json!({"count": self.state.contacts.len(), "source": "simulated platform state"}),
        );
        let profiles: Vec<ContactProfile> = self
            .state
            .contacts
            .iter()
            .map(|c| self.profile_from(c))
            .collect();
        self.save()?;
        Ok(profiles)
    }

    fn refresh_contact(
        &mut self,
        platform_key: &str,
    ) -> Result<Option<ContactProfile>, PlatformError> {
        Ok(self.sim_contact(platform_key).map(|c| self.profile_from(c)))
    }

    fn set_remark(&mut self, platform_key: &str, new_remark: &str) -> Result<(), PlatformError> {
        if self.sim_contact(platform_key).is_none() {
            return Err(PlatformError::Message(format!(
                "simulated contact `{platform_key}` not found"
            )));
        }
        let fail_key = format!("remark:{platform_key}");
        if self.fail_injected(&fail_key) {
            self.record(
                "set_remark:failed",
                json!({"id": platform_key, "remark": new_remark, "key": fail_key}),
            );
            self.save()?;
            return Err(PlatformError::Message(format!(
                "simulated transient failure injected for {fail_key}"
            )));
        }
        for contact in &mut self.state.contacts {
            if contact.id == platform_key {
                contact.remark = Some(new_remark.to_string());
            }
        }
        self.record(
            "set_remark",
            json!({"id": platform_key, "remark": new_remark}),
        );
        self.save()?;
        Ok(())
    }

    fn read_remark(&mut self, platform_key: &str) -> Result<Option<String>, PlatformError> {
        Ok(self
            .sim_contact(platform_key)
            .and_then(|c| c.remark.clone()))
    }

    fn set_permission(
        &mut self,
        platform_key: &str,
        kind: PermissionKind,
        enabled: bool,
    ) -> Result<(), PlatformError> {
        if self.sim_contact(platform_key).is_none() {
            return Err(PlatformError::Message(format!(
                "simulated contact `{platform_key}` not found"
            )));
        }
        let fail_key = format!("permission:{platform_key}:{}", kind.label());
        if self.fail_injected(&fail_key) {
            self.record(
                "set_permission:failed",
                json!({"id": platform_key, "kind": kind.label(), "enabled": enabled, "key": fail_key}),
            );
            self.save()?;
            return Err(PlatformError::Message(format!(
                "simulated transient failure injected for {fail_key}"
            )));
        }
        for contact in &mut self.state.contacts {
            if contact.id == platform_key {
                contact
                    .permissions
                    .insert(kind.label().to_string(), enabled);
            }
        }
        self.record(
            "set_permission",
            json!({"id": platform_key, "kind": kind.label(), "enabled": enabled}),
        );
        self.save()?;
        Ok(())
    }

    fn read_permission(
        &mut self,
        platform_key: &str,
        kind: PermissionKind,
    ) -> Result<Option<bool>, PlatformError> {
        Ok(self
            .sim_contact(platform_key)
            .map(|c| c.permissions.get(kind.label()).copied().unwrap_or(false)))
    }

    fn probe_permission(&mut self, _kind: PermissionKind) -> CapabilityStatus {
        // The simulated platform implements every permission natively; this is
        // a test double only and is never reported as real WeChat support.
        CapabilityStatus::Supported
    }
}
