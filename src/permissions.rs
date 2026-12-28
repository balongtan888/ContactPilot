//! Permission capability registry and safety gate.
//!
//! WeChat client capabilities (message mute, moments visibility, chat-only,
//! etc.) differ across platform, client version and UI layout. ContactPilot
//! therefore treats every capability as `UNKNOWN` until it has been verified
//! on the real client (`SUPPORTED` with evidence). Batch permission tasks are
//! refused for anything that is not verified `SUPPORTED`.

use chrono::Utc;

use crate::models::{CapabilityStatus, PermissionCapability, PermissionKind};
use crate::storage::{Result as StorageResult, Storage};

pub struct PermissionManager<'a> {
    storage: &'a Storage,
}

impl<'a> PermissionManager<'a> {
    pub fn new(storage: &'a Storage) -> Self {
        Self { storage }
    }

    /// Status of one capability; missing records are `UNKNOWN` by definition.
    pub fn status(
        &self,
        platform: &str,
        app_version: &str,
        kind: PermissionKind,
    ) -> CapabilityStatus {
        self.storage
            .get_capability(platform, kind, app_version)
            .ok()
            .flatten()
            .map(|c| c.status)
            .unwrap_or(CapabilityStatus::Unknown)
    }

    /// List every permission kind with its effective status.
    pub fn all_for(&self, platform: &str, app_version: &str) -> Vec<PermissionCapability> {
        PermissionKind::all()
            .into_iter()
            .map(|kind| {
                self.storage
                    .get_capability(platform, kind, app_version)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| PermissionCapability {
                        platform: platform.to_string(),
                        app_version: app_version.to_string(),
                        kind,
                        status: CapabilityStatus::Unknown,
                        evidence: String::new(),
                        verified_at: None,
                    })
            })
            .collect()
    }

    /// Gate: only a verified `SUPPORTED` capability is allowed to execute.
    pub fn ensure_allowed(
        &self,
        platform: &str,
        app_version: &str,
        kind: PermissionKind,
    ) -> Result<(), String> {
        let cap = self
            .storage
            .get_capability(platform, kind, app_version)
            .ok()
            .flatten();
        match cap {
            Some(c) if c.status == CapabilityStatus::Supported && c.verified_at.is_some() => Ok(()),
            Some(c) => Err(format!(
                "权限能力「{}」在 {}@{} 上的状态为 {:?}{}，未验证为 SUPPORTED，拒绝执行",
                kind.label(),
                platform,
                app_version,
                c.status,
                if c.evidence.is_empty() {
                    String::new()
                } else {
                    format!("（{}）", c.evidence)
                }
            )),
            None => Err(format!(
                "权限能力「{}」在 {}@{} 上尚无探测记录（UNKNOWN），拒绝执行",
                kind.label(),
                platform,
                app_version
            )),
        }
    }

    /// Record a probe result. A plain `UNKNOWN` never overwrites an existing
    /// verified record for the same platform/version/kind.
    pub fn record(&self, cap: &PermissionCapability) -> StorageResult<()> {
        if cap.status == CapabilityStatus::Unknown {
            if let Some(existing) =
                self.storage
                    .get_capability(&cap.platform, cap.kind, &cap.app_version)?
            {
                if existing.status != CapabilityStatus::Unknown {
                    return Ok(());
                }
            }
        }
        self.storage.save_capability(cap)
    }

    /// Manually mark a capability as verified SUPPORTED (after a human has
    /// actually verified the UI path on the real client) or another status.
    pub fn set_verified(
        &self,
        platform: &str,
        app_version: &str,
        kind: PermissionKind,
        status: CapabilityStatus,
        evidence: &str,
    ) -> StorageResult<PermissionCapability> {
        // An UNKNOWN registration must never downgrade an existing verified
        // (non-UNKNOWN) record for the same platform/version/kind.
        if status == CapabilityStatus::Unknown {
            if let Some(existing) = self.storage.get_capability(platform, kind, app_version)? {
                if existing.status != CapabilityStatus::Unknown {
                    return Ok(existing);
                }
            }
        }
        let cap = PermissionCapability {
            platform: platform.to_string(),
            app_version: app_version.to_string(),
            kind,
            status,
            evidence: evidence.to_string(),
            verified_at: if status == CapabilityStatus::Unknown {
                None
            } else {
                Some(Utc::now())
            },
        };
        self.storage.save_capability(&cap)?;
        Ok(cap)
    }
}
