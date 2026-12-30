//! Task engine: the orchestrator that enforces ContactPilot's safety
//! invariants.
//!
//! Flow for every mutating instruction:
//! `plan → OperationPreview → human approve → execute → read-back verification → audit`
//!
//! * Query intents are read-only and finish immediately.
//! * Permission tasks are gated by [`PermissionManager`] (only verified
//!   `SUPPORTED` capabilities may execute).
//! * Every executed remark is written to `remark_history` so it can be audited
//!   or rolled back manually.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use thiserror::Error;

use crate::llm::LlmClient;
use crate::models::{
    new_id, utcnow, AuditEntry, CapabilityStatus, ContactProfile, ExecutionReport, FieldSource,
    ItemExecutionResult, OperationPreview, PermissionCapability, PermissionKind, PreviewItem,
    RemarkRule, RemarkStatus, SourceType, TagSuggestion, TaskIntent, TaskPlan, TaskStatus,
};
use crate::ocr::OcrEngine;
use crate::permissions::PermissionManager;
use crate::planner::TaskPlanner;
use crate::platform::{merge_observed, PlatformAdapter, PlatformError};
use crate::remark::{apply_remark, propose_batch};
use crate::storage::{Storage, StorageError};
use crate::tagging::{apply_tags, TagCatalog};

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("platform error: {0}")]
    Platform(#[from] PlatformError),
    #[error("ocr error: {0}")]
    Ocr(#[from] crate::ocr::OcrError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
    #[error("{0}")]
    Other(String),
}

fn non_empty_string_filter(key: &str, value: &Value) -> Result<Option<String>, EngineError> {
    let s = value.as_str().ok_or_else(|| {
        EngineError::InvalidState(format!("filters.{key} 必须是字符串"))
    })?;
    let trimmed = s.trim();
    Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
}

pub struct TaskEngine<'a> {
    pub storage: &'a Storage,
    pub adapter: Box<dyn PlatformAdapter>,
    pub ocr: Box<dyn OcrEngine>,
    pub tag_catalog: TagCatalog,
    pub remark_rule: RemarkRule,
    pub max_retries: u32,
    pub llm: Option<LlmClient>,
    capabilities_probed: bool,
}

impl<'a> TaskEngine<'a> {
    pub fn new(
        storage: &'a Storage,
        adapter: Box<dyn PlatformAdapter>,
        ocr: Box<dyn OcrEngine>,
    ) -> Self {
        Self {
            storage,
            adapter,
            ocr,
            tag_catalog: TagCatalog::standard(),
            remark_rule: RemarkRule::default(),
            max_retries: 2,
            llm: None,
            capabilities_probed: false,
        }
    }

    pub fn with_llm(mut self, llm: Option<LlmClient>) -> Self {
        self.llm = llm;
        self
    }

    pub fn with_max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    pub fn platform(&self) -> &str {
        self.adapter.platform()
    }

    pub fn app_version(&self) -> &str {
        self.adapter.app_version()
    }

    fn planner(&self) -> TaskPlanner {
        TaskPlanner {
            catalog: self.tag_catalog.clone(),
            llm: self.llm.clone(),
            remark_rule: self.remark_rule.clone(),
        }
    }

    fn audit(&self, actor: &str, action: &str, entity: &str, entity_id: &str, detail: Value) {
        let _ = self
            .storage
            .add_audit(actor, action, entity, entity_id, detail);
    }

    // ------------------------------------------------------------------ planning

    /// Plan a natural-language instruction. Query intents execute immediately
    /// (read-only); mutating intents create an [`OperationPreview`] and stop at
    /// `Previewed` until a human approves it.
    pub fn submit(&mut self, instruction: &str) -> Result<TaskPlan, EngineError> {
        let mut plan = self.planner().plan(instruction);
        self.storage.save_task(&plan)?;
        self.audit(
            "user",
            "task.planned",
            "task",
            &plan.id,
            json!({"intent": plan.intent, "title": plan.title, "planner": plan.planner}),
        );
        if plan.intent == TaskIntent::Unknown {
            plan.status = TaskStatus::Failed;
            plan.updated_at = utcnow();
            self.storage.save_task(&plan)?;
            return Ok(plan);
        }
        if plan.intent.is_query() {
            self.execute_query(&mut plan)?;
            return Ok(plan);
        }
        let preview = self.preview_plan(&plan)?;
        plan.preview_id = Some(preview.id.clone());
        plan.status = TaskStatus::Previewed;
        plan.updated_at = utcnow();
        self.storage.save_task(&plan)?;
        self.audit(
            "system",
            "preview.created",
            "task",
            &plan.id,
            json!({"preview_id": preview.id, "counts": preview.counts, "items": preview.items.len()}),
        );
        Ok(plan)
    }

    /// Submit, approve (by `approver`) and execute in one call for CLI/demo
    /// convenience. The preview step still happens and is audited.
    pub fn confirm_and_execute(
        &mut self,
        instruction: &str,
        approver: &str,
    ) -> Result<(TaskPlan, Option<ExecutionReport>), EngineError> {
        let plan = self.submit(instruction)?;
        if plan.intent.is_query() || plan.status != TaskStatus::Previewed {
            return Ok((plan, None));
        }
        let approved = self.approve(&plan.id, approver)?;
        let report = self.execute(&approved.id, approver)?;
        let final_plan = self.storage.get_task(&approved.id)?.unwrap_or(approved);
        Ok((final_plan, Some(report)))
    }

    /// Build the preview for a mutating plan and persist it.
    pub fn preview_plan(&mut self, plan: &TaskPlan) -> Result<OperationPreview, EngineError> {
        let mut preview = OperationPreview {
            id: new_id("prev_"),
            plan_id: plan.id.clone(),
            items: Vec::new(),
            counts: BTreeMap::new(),
            warnings: Vec::new(),
            requires_confirmation: true,
            created_at: utcnow(),
        };
        let contacts = self.storage.list_contacts(Some(self.adapter.platform()))?;
        let selected = self.select_contacts(&contacts, &plan.filters)?;
        if selected.is_empty() && !contacts.is_empty() {
            preview
                .warnings
                .push("筛选条件下没有匹配的联系人（当前联系人库为空则请先执行 sync）".to_string());
        }

        match plan.intent {
            TaskIntent::BatchRemark => {
                let rule: RemarkRule = match plan.params.get("rule") {
                    None | Some(Value::Null) => self.remark_rule.clone(),
                    Some(raw) => serde_json::from_value::<RemarkRule>(raw.clone()).map_err(|e| {
                        EngineError::InvalidState(format!("备注规则格式无效: {e}"))
                    })?,
                };
                let proposals = propose_batch(&selected, &rule);
                for p in proposals {
                    let (status, reason) = match p.status {
                        RemarkStatus::Ok => ("pending".to_string(), p.reasons.join("；")),
                        RemarkStatus::Unchanged => {
                            ("skip".to_string(), "备注已是目标值，无需修改".to_string())
                        }
                        RemarkStatus::MissingName => ("skip".to_string(), p.reasons.join("；")),
                        RemarkStatus::TooLong
                        | RemarkStatus::Conflict
                        | RemarkStatus::InvalidChars => {
                            ("blocked".to_string(), p.reasons.join("；"))
                        }
                    };
                    preview.items.push(PreviewItem {
                        contact_id: p.contact_id,
                        contact_label: p.display_name,
                        action: "remark".to_string(),
                        before: p.current_remark,
                        after: p.proposed_remark,
                        status,
                        reason,
                        payload: json!({}),
                    });
                }
            }
            TaskIntent::BatchTag => {
                let tags: Vec<String> = plan
                    .params
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                if tags.is_empty() {
                    preview.warnings.push("未识别到要添加的标签".to_string());
                }
                for t in &tags {
                    if !self.tag_catalog.validate(t) {
                        preview.warnings.push(format!(
                            "标签「{t}」不在标准标签体系中，将按原样写入（建议先加入标签库）"
                        ));
                    }
                }
                for c in &selected {
                    let mut to_add: Vec<String> = Vec::new();
                    for t in &tags {
                        let canonical = self
                            .tag_catalog
                            .resolve(t)
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| t.clone());
                        if !c.tags.contains(&canonical) && !to_add.contains(&canonical) {
                            to_add.push(canonical);
                        }
                    }
                    if to_add.is_empty() {
                        preview.items.push(PreviewItem {
                            contact_id: c.id.clone(),
                            contact_label: c.display_name(),
                            action: "tag".to_string(),
                            before: Some(c.tags.join("、")),
                            after: Some(c.tags.join("、")),
                            status: "skip".to_string(),
                            reason: "目标标签已存在".to_string(),
                            payload: json!({"tags": []}),
                        });
                        continue;
                    }
                    let mut after = c.tags.clone();
                    after.extend(to_add.iter().cloned());
                    after.sort();
                    preview.items.push(PreviewItem {
                        contact_id: c.id.clone(),
                        contact_label: c.display_name(),
                        action: "tag".to_string(),
                        before: Some(c.tags.join("、")),
                        after: Some(after.join("、")),
                        status: "pending".to_string(),
                        reason: format!("新增标签：{}", to_add.join("、")),
                        payload: json!({"tags": to_add}),
                    });
                }
            }
            TaskIntent::SetPermission => {
                let kind = plan
                    .params
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .and_then(|k| PermissionKind::all().into_iter().find(|x| x.label() == k))
                    .ok_or_else(|| {
                        EngineError::InvalidState("权限任务缺少有效的权限类型".to_string())
                    })?;
                let enabled = plan
                    .params
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| {
                        EngineError::InvalidState("权限任务的 enabled 必须是布尔值".to_string())
                    })?;
                self.probe_capabilities();
                let platform = self.adapter.platform().to_string();
                let app_version = self.adapter.app_version().to_string();
                let gate = PermissionManager::new(self.storage).ensure_allowed(
                    &platform,
                    &app_version,
                    kind,
                );
                for c in &selected {
                    let before = self
                        .adapter
                        .read_permission(&c.platform_key, kind)
                        .ok()
                        .flatten();
                    let (status, reason) = match &gate {
                        Err(e) => ("blocked".to_string(), e.clone()),
                        Ok(()) => {
                            if before == Some(enabled) {
                                ("skip".to_string(), "权限状态已是目标值".to_string())
                            } else {
                                (
                                    "pending".to_string(),
                                    format!(
                                        "将「{}」设为{}",
                                        kind.label(),
                                        if enabled { "开启" } else { "关闭" }
                                    ),
                                )
                            }
                        }
                    };
                    preview.items.push(PreviewItem {
                        contact_id: c.id.clone(),
                        contact_label: c.display_name(),
                        action: "permission".to_string(),
                        before: before.map(|b| b.to_string()),
                        after: Some(enabled.to_string()),
                        status,
                        reason,
                        payload: json!({"kind": kind.label(), "enabled": enabled}),
                    });
                }
            }
            other => {
                return Err(EngineError::InvalidState(format!(
                    "intent {other:?} 不需要生成操作预览"
                )))
            }
        }

        for item in &preview.items {
            *preview.counts.entry(item.status.clone()).or_insert(0) += 1;
        }
        self.storage.save_preview(&preview)?;
        Ok(preview)
    }

    /// Probe permission capabilities once per engine instance and persist the
    /// result. A plain UNKNOWN never overwrites an existing verified record.
    pub fn probe_capabilities(&mut self) {
        if self.capabilities_probed {
            return;
        }
        self.capabilities_probed = true;
        let platform = self.adapter.platform().to_string();
        let app_version = self.adapter.app_version().to_string();
        for kind in PermissionKind::all() {
            if self
                .storage
                .get_capability(&platform, kind, &app_version)
                .ok()
                .flatten()
                .is_some()
            {
                continue;
            }
            let status = self.adapter.probe_permission(kind);
            let evidence = if platform == "wechat_sim" {
                "simulated test double（测试替身，不代表真实微信能力）".to_string()
            } else {
                "自动探测未在真实客户端上确认".to_string()
            };
            let cap = PermissionCapability {
                platform: platform.clone(),
                app_version: app_version.clone(),
                kind,
                status,
                evidence,
                verified_at: if status == CapabilityStatus::Unknown {
                    None
                } else {
                    Some(utcnow())
                },
            };
            let _ = PermissionManager::new(self.storage).record(&cap);
        }
    }

    pub fn approve(&mut self, plan_id: &str, approver: &str) -> Result<TaskPlan, EngineError> {
        let mut plan = self
            .storage
            .get_task(plan_id)?
            .ok_or_else(|| EngineError::NotFound(format!("task {plan_id}")))?;
        if plan.status != TaskStatus::Previewed {
            return Err(EngineError::InvalidState(format!(
                "任务 {plan_id} 状态为 {:?}，只有 Previewed 状态可以批准",
                plan.status
            )));
        }
        if plan.preview_id.is_none() {
            return Err(EngineError::InvalidState(format!(
                "任务 {plan_id} 缺少操作预览"
            )));
        }
        plan.status = TaskStatus::Approved;
        plan.approved_by = Some(approver.to_string());
        plan.approved_at = Some(utcnow());
        plan.updated_at = utcnow();
        self.storage.save_task(&plan)?;
        self.audit(
            approver,
            "task.approved",
            "task",
            &plan.id,
            json!({"preview_id": plan.preview_id}),
        );
        Ok(plan)
    }

    pub fn reject(&mut self, plan_id: &str, actor: &str) -> Result<TaskPlan, EngineError> {
        let mut plan = self
            .storage
            .get_task(plan_id)?
            .ok_or_else(|| EngineError::NotFound(format!("task {plan_id}")))?;
        if plan.status != TaskStatus::Previewed {
            return Err(EngineError::InvalidState(format!(
                "任务 {plan_id} 状态为 {:?}，只有 Previewed 状态可以拒绝",
                plan.status
            )));
        }
        plan.status = TaskStatus::Rejected;
        plan.updated_at = utcnow();
        self.storage.save_task(&plan)?;
        self.audit(actor, "task.rejected", "task", &plan.id, json!({}));
        Ok(plan)
    }

    // ----------------------------------------------------------------- execution

    /// Execute an approved plan. Items that are `skip`/`blocked` in the preview
    /// are recorded as skipped without touching the platform.
    pub fn execute(&mut self, plan_id: &str, actor: &str) -> Result<ExecutionReport, EngineError> {
        let mut plan = self
            .storage
            .get_task(plan_id)?
            .ok_or_else(|| EngineError::NotFound(format!("task {plan_id}")))?;
        if plan.status != TaskStatus::Approved {
            return Err(EngineError::InvalidState(format!(
                "任务 {plan_id} 状态为 {:?}，必须先预览并经用户 approve 后才能执行",
                plan.status
            )));
        }
        let preview = self
            .storage
            .get_preview(plan_id)?
            .ok_or_else(|| EngineError::InvalidState(format!("找不到任务 {plan_id} 的操作预览")))?;
        plan.status = TaskStatus::Executing;
        plan.updated_at = utcnow();
        self.storage.save_task(&plan)?;

        let started = utcnow();
        let mut results: Vec<ItemExecutionResult> = Vec::new();
        for item in &preview.items {
            if item.status != "pending" {
                results.push(ItemExecutionResult {
                    contact_id: item.contact_id.clone(),
                    contact_label: item.contact_label.clone(),
                    action: item.action.clone(),
                    target: item.after.clone(),
                    success: false,
                    attempts: 0,
                    verified: false,
                    error: Some(format!("{}: {}", item.status, item.reason)),
                    detail: match item.status.as_str() {
                        "skip" => "skipped".to_string(),
                        other => other.to_string(),
                    },
                });
                continue;
            }
            let result = match self.execute_item(item, plan_id, actor) {
                Ok(r) => r,
                Err(e) => ItemExecutionResult {
                    contact_id: item.contact_id.clone(),
                    contact_label: item.contact_label.clone(),
                    action: item.action.clone(),
                    target: item.after.clone(),
                    success: false,
                    attempts: 1,
                    verified: false,
                    error: Some(e.to_string()),
                    detail: "failed".to_string(),
                },
            };
            results.push(result);
        }
        self.finish_report(plan_id, started, results, actor, "task.executed")
    }

    /// Re-run only the failed items of a `PartiallyCompleted` / `Failed` plan.
    pub fn retry_failed(
        &mut self,
        plan_id: &str,
        actor: &str,
    ) -> Result<ExecutionReport, EngineError> {
        let plan = self
            .storage
            .get_task(plan_id)?
            .ok_or_else(|| EngineError::NotFound(format!("task {plan_id}")))?;
        if !matches!(
            plan.status,
            TaskStatus::PartiallyCompleted | TaskStatus::Failed
        ) {
            return Err(EngineError::InvalidState(format!(
                "任务 {plan_id} 状态为 {:?}，只有 PartiallyCompleted / Failed 可以重试失败项",
                plan.status
            )));
        }
        let report = self
            .storage
            .get_report(plan_id)?
            .ok_or_else(|| EngineError::InvalidState(format!("找不到任务 {plan_id} 的执行报告")))?;
        let preview = self
            .storage
            .get_preview(plan_id)?
            .ok_or_else(|| EngineError::InvalidState(format!("找不到任务 {plan_id} 的操作预览")))?;
        let mut results: Vec<ItemExecutionResult> = Vec::new();
        for old in &report.results {
            let is_failed = !old.success && old.detail != "skipped" && old.detail != "blocked";
            if !is_failed {
                results.push(old.clone());
                continue;
            }
            match preview
                .items
                .iter()
                .find(|i| i.contact_id == old.contact_id)
            {
                Some(item) => {
                    let result = match self.execute_item(item, plan_id, actor) {
                        Ok(r) => r,
                        Err(e) => ItemExecutionResult {
                            contact_id: item.contact_id.clone(),
                            contact_label: item.contact_label.clone(),
                            action: item.action.clone(),
                            target: item.after.clone(),
                            success: false,
                            attempts: 1,
                            verified: false,
                            error: Some(e.to_string()),
                            detail: "failed".to_string(),
                        },
                    };
                    results.push(result);
                }
                None => results.push(old.clone()),
            }
        }
        self.finish_report(plan_id, utcnow(), results, actor, "task.retried")
    }

    fn finish_report(
        &mut self,
        plan_id: &str,
        started: DateTime<Utc>,
        results: Vec<ItemExecutionResult>,
        actor: &str,
        audit_action: &str,
    ) -> Result<ExecutionReport, EngineError> {
        let total = results.len();
        let succeeded = results.iter().filter(|r| r.success).count();
        let failed = results
            .iter()
            .filter(|r| !r.success && r.detail != "skipped" && r.detail != "blocked")
            .count();
        let skipped = results
            .iter()
            .filter(|r| r.detail == "skipped" || r.detail == "blocked")
            .count();
        let blocked = results.iter().filter(|r| r.detail == "blocked").count();
        let verified = results.iter().filter(|r| r.success && r.verified).count();
        let report = ExecutionReport {
            plan_id: plan_id.to_string(),
            started_at: started,
            finished_at: Some(utcnow()),
            total,
            succeeded,
            failed,
            verified,
            skipped,
            results,
        };
        self.storage.save_report(&report)?;

        let status = if failed > 0 {
            if succeeded > 0 {
                TaskStatus::PartiallyCompleted
            } else {
                TaskStatus::Failed
            }
        } else if succeeded == 0 && blocked > 0 {
            // Nothing was executed because every pending item was blocked by a
            // safety gate (e.g. unverified permission capability).
            TaskStatus::Failed
        } else {
            TaskStatus::Completed
        };
        if let Some(mut plan) = self.storage.get_task(plan_id)? {
            plan.status = status;
            plan.updated_at = utcnow();
            self.storage.save_task(&plan)?;
        }
        self.audit(
            actor,
            audit_action,
            "task",
            plan_id,
            json!({"total": total, "succeeded": succeeded, "failed": failed, "skipped": skipped, "verified": verified}),
        );
        Ok(report)
    }

    fn failed_result(
        &self,
        item: &PreviewItem,
        contact_label: &str,
        attempts: u32,
        error: String,
        detail: &str,
    ) -> ItemExecutionResult {
        ItemExecutionResult {
            contact_id: item.contact_id.clone(),
            contact_label: contact_label.to_string(),
            action: item.action.clone(),
            target: item.after.clone(),
            success: false,
            attempts,
            verified: false,
            error: Some(error),
            detail: detail.to_string(),
        }
    }

    fn execute_item(
        &mut self,
        item: &PreviewItem,
        plan_id: &str,
        actor: &str,
    ) -> Result<ItemExecutionResult, EngineError> {
        match item.action.as_str() {
            "remark" => self.execute_remark_item(item, plan_id, actor),
            "tag" => self.execute_tag_item(item, actor),
            "permission" => self.execute_permission_item(item, actor),
            other => Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                format!("未知动作 `{other}`"),
                "failed",
            )),
        }
    }

    fn execute_remark_item(
        &mut self,
        item: &PreviewItem,
        plan_id: &str,
        actor: &str,
    ) -> Result<ItemExecutionResult, EngineError> {
        let Some(target) = item.after.clone().filter(|s| !s.trim().is_empty()) else {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "缺少目标备注".to_string(),
                "failed",
            ));
        };
        let Some(contact) = self.storage.get_contact(&item.contact_id)? else {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "联系人不存在".to_string(),
                "failed",
            ));
        };
        let label = contact.display_name();
        let platform_key = contact.platform_key.clone();
        let before = contact.remark.value.clone();
        let mut attempts = 0u32;
        let mut applied = false;
        let mut verified = false;
        let mut last_err: Option<String> = None;

        for _ in 0..=self.max_retries {
            attempts += 1;
            match self.adapter.set_remark(&platform_key, &target) {
                Ok(()) => {
                    applied = true;
                    match self.adapter.read_remark(&platform_key) {
                        Ok(Some(readback)) if readback == target => {
                            verified = true;
                            last_err = None;
                            break;
                        }
                        Ok(other) => {
                            last_err =
                                Some(format!("回读校验失败：期望「{target}」，实际 {other:?}"));
                        }
                        Err(e) => {
                            last_err = Some(format!("回读失败：{e}"));
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                }
            }
        }

        if verified {
            if let Some(mut fresh) = self.storage.get_contact(&item.contact_id)? {
                apply_remark(&mut fresh, &target, actor);
                fresh.updated_at = utcnow();
                self.storage.upsert_contact(&mut fresh)?;
            }
            self.storage.add_remark_history(
                &item.contact_id,
                before.as_deref(),
                Some(&target),
                Some(plan_id),
                actor,
                "applied",
            )?;
            self.audit(
                actor,
                "remark.applied",
                "contact",
                &item.contact_id,
                json!({"old": before, "new": target, "verified": true, "attempts": attempts}),
            );
            Ok(ItemExecutionResult {
                contact_id: item.contact_id.clone(),
                contact_label: label,
                action: item.action.clone(),
                target: Some(target),
                success: true,
                attempts,
                verified: true,
                error: None,
                detail: "applied".to_string(),
            })
        } else if applied {
            self.storage.add_remark_history(
                &item.contact_id,
                before.as_deref(),
                Some(&target),
                Some(plan_id),
                actor,
                "unverified",
            )?;
            self.audit(
                actor,
                "remark.unverified",
                "contact",
                &item.contact_id,
                json!({"old": before, "new": target, "attempts": attempts, "error": last_err}),
            );
            Ok(ItemExecutionResult {
                contact_id: item.contact_id.clone(),
                contact_label: label,
                action: item.action.clone(),
                target: Some(target),
                success: true,
                attempts,
                verified: false,
                error: last_err,
                detail: "applied_unverified".to_string(),
            })
        } else {
            self.storage.add_remark_history(
                &item.contact_id,
                before.as_deref(),
                None,
                Some(plan_id),
                actor,
                "failed",
            )?;
            self.audit(
                actor,
                "remark.failed",
                "contact",
                &item.contact_id,
                json!({"new": target, "attempts": attempts, "error": last_err}),
            );
            Ok(self.failed_result(
                item,
                &label,
                attempts,
                last_err.unwrap_or_else(|| "未知错误".to_string()),
                "failed",
            ))
        }
    }

    fn execute_tag_item(
        &mut self,
        item: &PreviewItem,
        actor: &str,
    ) -> Result<ItemExecutionResult, EngineError> {
        let tags: Vec<String> = item
            .payload
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if tags.is_empty() {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "缺少要添加的标签".to_string(),
                "failed",
            ));
        }
        let Some(mut contact) = self.storage.get_contact(&item.contact_id)? else {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "联系人不存在".to_string(),
                "failed",
            ));
        };
        let label = contact.display_name();
        let applied = apply_tags(&mut contact, &tags, &self.tag_catalog);
        contact.updated_at = utcnow();
        self.storage.upsert_contact(&mut contact)?;
        let verified = match self.storage.get_contact(&item.contact_id)? {
            Some(fresh) => applied.iter().all(|t| fresh.tags.contains(t)),
            None => false,
        };
        self.audit(
            actor,
            "tags.applied",
            "contact",
            &item.contact_id,
            json!({"tags": applied, "verified": verified, "scope": "local"}),
        );
        Ok(ItemExecutionResult {
            contact_id: item.contact_id.clone(),
            contact_label: label,
            action: item.action.clone(),
            target: Some(applied.join("、")),
            success: true,
            attempts: 1,
            verified,
            error: None,
            detail: "applied_local".to_string(),
        })
    }

    fn execute_permission_item(
        &mut self,
        item: &PreviewItem,
        actor: &str,
    ) -> Result<ItemExecutionResult, EngineError> {
        let Some(kind) = item
            .payload
            .get("kind")
            .and_then(|v| v.as_str())
            .and_then(|k| PermissionKind::all().into_iter().find(|x| x.label() == k))
        else {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "缺少有效的权限类型".to_string(),
                "failed",
            ));
        };
        let enabled = item
            .payload
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let platform = self.adapter.platform().to_string();
        let app_version = self.adapter.app_version().to_string();
        if let Err(reason) =
            PermissionManager::new(self.storage).ensure_allowed(&platform, &app_version, kind)
        {
            return Ok(self.failed_result(item, &item.contact_label, 0, reason, "blocked"));
        }
        let Some(contact) = self.storage.get_contact(&item.contact_id)? else {
            return Ok(self.failed_result(
                item,
                &item.contact_label,
                0,
                "联系人不存在".to_string(),
                "failed",
            ));
        };
        let label = contact.display_name();
        let platform_key = contact.platform_key.clone();
        let mut attempts = 0u32;
        let mut applied = false;
        let mut verified = false;
        let mut last_err: Option<String> = None;

        for _ in 0..=self.max_retries {
            attempts += 1;
            match self.adapter.set_permission(&platform_key, kind, enabled) {
                Ok(()) => {
                    applied = true;
                    match self.adapter.read_permission(&platform_key, kind) {
                        Ok(Some(readback)) if readback == enabled => {
                            verified = true;
                            last_err = None;
                            break;
                        }
                        Ok(other) => {
                            last_err =
                                Some(format!("权限回读校验失败：期望 {enabled}，实际 {other:?}"));
                        }
                        Err(e) => {
                            last_err = Some(format!("权限回读失败：{e}"));
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                }
            }
        }

        let success = applied;
        self.audit(
            actor,
            if verified { "permission.applied" } else if applied { "permission.unverified" } else { "permission.failed" },
            "contact",
            &item.contact_id,
            json!({"kind": kind.label(), "enabled": enabled, "verified": verified, "attempts": attempts, "error": last_err}),
        );
        Ok(ItemExecutionResult {
            contact_id: item.contact_id.clone(),
            contact_label: label,
            action: item.action.clone(),
            target: Some(format!("{}={enabled}", kind.label())),
            success,
            attempts,
            verified,
            error: if verified { None } else { last_err },
            detail: if verified {
                "applied".to_string()
            } else if applied {
                "applied_unverified".to_string()
            } else {
                "failed".to_string()
            },
        })
    }

    // ------------------------------------------------------------------- queries

    fn execute_query(&mut self, plan: &mut TaskPlan) -> Result<(), EngineError> {
        let contacts = self.storage.list_contacts(Some(self.adapter.platform()))?;
        let selected = self.select_contacts(&contacts, &plan.filters)?;
        let (count, result) = match plan.intent {
            TaskIntent::FindNoRemark => {
                let rows: Vec<Value> = selected
                    .iter()
                    .filter(|c| {
                        c.remark
                            .value
                            .as_deref()
                            .map(|v| v.trim().is_empty())
                            .unwrap_or(true)
                    })
                    .map(contact_summary)
                    .collect();
                let count = rows.len();
                (
                    count,
                    json!({"intent": "find_no_remark", "count": count, "contacts": rows}),
                )
            }
            TaskIntent::FindByCompany => {
                let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
                for c in &selected {
                    let key = c
                        .field_value("company")
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "（未填写公司）".to_string());
                    groups.entry(key).or_default().push(contact_summary(c));
                }
                let count = selected.len();
                (
                    count,
                    json!({
                        "intent": "find_by_company",
                        "count": count,
                        "groups": groups,
                        "contacts": selected.iter().map(contact_summary).collect::<Vec<_>>()
                    }),
                )
            }
            TaskIntent::FindStale => {
                let days = plan
                    .params
                    .get("days")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(90);
                let today = Utc::now().date_naive();
                let mut rows: Vec<Value> = Vec::new();
                for c in &selected {
                    let last = c.field_value("last_contact").and_then(parse_date);
                    let (age, basis) = match last {
                        Some(date) => ((today - date).num_days(), "last_contact"),
                        None => ((today - c.updated_at.date_naive()).num_days(), "updated_at"),
                    };
                    if age >= days {
                        rows.push(json!({
                            "id": c.id,
                            "name": c.display_name(),
                            "remark": c.remark.value,
                            "company": c.field_value("company"),
                            "tags": c.tags,
                            "last_contact": c.field_value("last_contact"),
                            "days_since": age,
                            "basis": basis,
                        }));
                    }
                }
                let count = rows.len();
                (
                    count,
                    json!({"intent": "find_stale", "days": days, "count": count, "contacts": rows}),
                )
            }
            _ => (0, json!({})),
        };
        plan.params = json!({"result": result});
        plan.summary = format!("查询完成：命中 {count} 个联系人（只读，无任何写入）");
        plan.status = TaskStatus::Completed;
        plan.updated_at = utcnow();
        self.storage.save_task(plan)?;
        self.audit(
            "system",
            "query.executed",
            "task",
            &plan.id,
            json!({"intent": plan.intent, "count": count}),
        );
        Ok(())
    }

    /// Apply filter JSON to contacts. Supported filters: `company` (substring),
    /// `same_company` (must have a company), `tag` (by tag or textual match),
    /// `category` (any tag in that catalog category). Empty filters = all.
    ///
    /// The filter object is validated strictly: an unknown key or a value of
    /// the wrong type is an error instead of being silently ignored, because a
    /// dropped filter would widen a mutating batch to unintended contacts.
    pub fn select_contacts(
        &self,
        contacts: &[ContactProfile],
        filters: &Value,
    ) -> Result<Vec<ContactProfile>, EngineError> {
        let obj = filters.as_object().ok_or_else(|| {
            EngineError::InvalidState("filters 必须是 JSON 对象".to_string())
        })?;
        let mut company: Option<String> = None;
        let mut tag: Option<String> = None;
        let mut category: Option<String> = None;
        let mut same_company = false;
        for (key, value) in obj {
            match key.as_str() {
                "company" => {
                    company = non_empty_string_filter(key, value)?;
                }
                "tag" => {
                    tag = non_empty_string_filter(key, value)?;
                }
                "category" => {
                    category = non_empty_string_filter(key, value)?;
                }
                "same_company" => {
                    same_company = value.as_bool().ok_or_else(|| {
                        EngineError::InvalidState(
                            "filters.same_company 必须是布尔值".to_string(),
                        )
                    })?;
                }
                other => {
                    return Err(EngineError::InvalidState(format!(
                        "filters 含未知字段: {other}"
                    )));
                }
            }
        }
        let company_lower = company.as_deref().map(str::to_lowercase);
        let category_tags: Vec<String> = category
            .as_deref()
            .map(|category| {
                self.tag_catalog
                    .tags()
                    .iter()
                    .filter(|d| d.category == category)
                    .map(|d| d.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        Ok(contacts
            .iter()
            .filter(|c| {
                if same_company
                    && !c
                        .field_value("company")
                        .map(|v| !v.trim().is_empty())
                        .unwrap_or(false)
                {
                    return false;
                }
                if let Some(needle) = company_lower.as_deref() {
                    let hit = c
                        .field_value("company")
                        .map(|v| v.to_lowercase().contains(needle))
                        .unwrap_or(false)
                        || c.searchable_text().to_lowercase().contains(needle);
                    if !hit {
                        return false;
                    }
                }
                if let Some(tag) = tag.as_deref() {
                    if !self.matches_tag_filter(c, tag) {
                        return false;
                    }
                }
                category.is_none()
                    || category_tags
                        .iter()
                        .any(|t| self.matches_tag_filter(c, t))
            })
            .cloned()
            .collect())
    }

    fn matches_tag_filter(&self, contact: &ContactProfile, tag: &str) -> bool {
        let canonical = self.tag_catalog.resolve(tag).map(|d| d.name.clone());
        if let Some(name) = &canonical {
            if contact.tags.iter().any(|t| t == name) {
                return true;
            }
        }
        if contact.tags.iter().any(|t| t == tag) {
            return true;
        }
        let needle = canonical.unwrap_or_else(|| tag.to_string()).to_lowercase();
        if needle.is_empty() {
            return false;
        }
        if contact
            .field_value("industry")
            .map(|v| v.to_lowercase().contains(&needle))
            .unwrap_or(false)
        {
            return true;
        }
        contact.searchable_text().to_lowercase().contains(&needle)
    }

    // -------------------------------------------------------------- syncing etc.

    /// Pull the current contact list from the platform adapter and merge the
    /// observed fields into local storage.
    pub fn sync_contacts(&mut self) -> Result<usize, EngineError> {
        let scanned = self.adapter.scan_contacts(self.ocr.as_mut())?;
        let mut count = 0usize;
        for observed in &scanned {
            let existing = self
                .storage
                .get_contact_by_key(&observed.platform, &observed.platform_key)?;
            let mut merged = merge_observed(existing, observed);
            self.storage.upsert_contact(&mut merged)?;
            count += 1;
        }
        self.audit(
            "system",
            "contacts.synced",
            "contact",
            "",
            json!({"platform": self.adapter.platform(), "count": count}),
        );
        Ok(count)
    }

    /// Re-read a single contact from the platform and merge the observation.
    pub fn refresh_contact(
        &mut self,
        contact_id: &str,
    ) -> Result<Option<ContactProfile>, EngineError> {
        let contact = self
            .storage
            .get_contact(contact_id)?
            .ok_or_else(|| EngineError::NotFound(format!("contact {contact_id}")))?;
        match self.adapter.refresh_contact(&contact.platform_key)? {
            Some(observed) => {
                let mut merged = merge_observed(Some(contact), &observed);
                self.storage.upsert_contact(&mut merged)?;
                Ok(Some(merged))
            }
            None => Ok(None),
        }
    }

    /// Rule-based (+ optional LLM) tag suggestions; nothing is written.
    pub fn suggest_tags(&self, contact_id: &str) -> Result<Vec<TagSuggestion>, EngineError> {
        let contact = self
            .storage
            .get_contact(contact_id)?
            .ok_or_else(|| EngineError::NotFound(format!("contact {contact_id}")))?;
        let mut out = self.tag_catalog.suggest(&contact);
        if let Some(llm) = &self.llm {
            let names: Vec<String> = self
                .tag_catalog
                .tags()
                .iter()
                .map(|t| t.name.clone())
                .collect();
            if let Ok(suggestions) = llm.suggest_tags(&contact, &names) {
                for mut s in suggestions {
                    if let Some(def) = self.tag_catalog.resolve(&s.tag) {
                        s.tag = def.name.clone();
                        s.category = def.category.clone();
                        if !out.iter().any(|e| e.tag == s.tag) {
                            out.push(s);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Human accepts a suggested tag (candidate → confirmed local tag).
    pub fn accept_tag(
        &mut self,
        contact_id: &str,
        tag: &str,
        actor: &str,
    ) -> Result<ContactProfile, EngineError> {
        let Some(mut contact) = self.storage.get_contact(contact_id)? else {
            return Err(EngineError::NotFound(format!("contact {contact_id}")));
        };
        let canonical = self
            .tag_catalog
            .resolve(tag)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| tag.trim().to_string());
        if canonical.is_empty() {
            return Err(EngineError::Other("标签不能为空".to_string()));
        }
        if !contact.tags.contains(&canonical) {
            contact.tags.push(canonical.clone());
            contact.tags.sort();
        }
        contact.updated_at = utcnow();
        self.storage.upsert_contact(&mut contact)?;
        self.audit(
            actor,
            "contact.tag.accepted",
            "contact",
            contact_id,
            json!({"tag": canonical}),
        );
        Ok(contact)
    }

    /// Human accepts an AI-extracted field candidate → becomes verified USER value.
    pub fn accept_field_candidate(
        &mut self,
        contact_id: &str,
        key: &str,
        value: &str,
        actor: &str,
    ) -> Result<ContactProfile, EngineError> {
        let Some(mut contact) = self.storage.get_contact(contact_id)? else {
            return Err(EngineError::NotFound(format!("contact {contact_id}")));
        };
        contact.accept_field_candidate(key, value, actor);
        contact.updated_at = utcnow();
        self.storage.upsert_contact(&mut contact)?;
        self.audit(
            actor,
            "contact.field.confirmed",
            "contact",
            contact_id,
            json!({"key": key, "value": value}),
        );
        Ok(contact)
    }

    /// Optional LLM-based candidate extraction. Results are stored only as
    /// candidates on unverified fields (never as facts).
    pub fn extract_candidates_with_llm(
        &mut self,
        contact_id: &str,
    ) -> Result<BTreeMap<String, crate::extract::ExtractedField>, EngineError> {
        let Some(llm) = self.llm.clone() else {
            return Err(EngineError::Other("LLM 未配置".to_string()));
        };
        let Some(mut contact) = self.storage.get_contact(contact_id)? else {
            return Err(EngineError::NotFound(format!("contact {contact_id}")));
        };
        let text = contact.searchable_text();
        let fields = llm
            .extract_fields(&text)
            .map_err(|e| EngineError::Other(e.to_string()))?;
        for (key, ef) in &fields {
            if !crate::models::PROFILE_FIELD_KEYS.contains(&key.as_str()) {
                continue;
            }
            let mut field = contact.fields.get(key).cloned().unwrap_or_default();
            if field.verified {
                continue;
            }
            if !field.candidates.contains(&ef.value) {
                field.candidates.push(ef.value.clone());
            }
            field.source = Some(FieldSource {
                source_type: SourceType::Llm,
                detail: "llm candidate extraction".to_string(),
                captured_at: utcnow(),
                raw_text: Some(ef.value.clone()),
                confidence: ef.confidence,
            });
            contact.fields.insert(key.clone(), field);
        }
        contact.updated_at = utcnow();
        self.storage.upsert_contact(&mut contact)?;
        self.audit(
            "llm",
            "contact.candidates.extracted",
            "contact",
            contact_id,
            json!({"fields": fields.keys().collect::<Vec<_>>()}),
        );
        Ok(fields)
    }

    /// View recent audit entries.
    pub fn audit_log(&self, limit: usize) -> Result<Vec<AuditEntry>, EngineError> {
        Ok(self.storage.list_audit(limit, None)?)
    }
}

pub fn parse_date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(raw.trim(), "%Y/%m/%d"))
        .ok()
}

pub fn contact_summary(c: &ContactProfile) -> Value {
    json!({
        "id": c.id,
        "platform_key": c.platform_key,
        "name": c.display_name(),
        "remark": c.remark.value,
        "company": c.field_value("company"),
        "title": c.field_value("title"),
        "phone": c.field_value("phone"),
        "email": c.field_value("email"),
        "industry": c.field_value("industry"),
        "last_contact": c.field_value("last_contact"),
        "tags": c.tags,
        "completeness": c.completeness(),
    })
}
