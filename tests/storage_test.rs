mod common;

use std::fs;

use common::{mem_storage, temp_dir};
use serde_json::json;

use contactpilot::models::{
    new_id, utcnow, AuditEntry, CapabilityStatus, ContactField, ContactProfile, ExecutionReport,
    ItemExecutionResult, OperationPreview, PermissionCapability, PermissionKind, PreviewItem,
    SourceType, TaskIntent, TaskPlan, TaskStatus,
};
use contactpilot::storage::Storage;

fn sample_profile(key: &str) -> ContactProfile {
    let mut p = ContactProfile::new("wechat_sim", key);
    p.nickname = ContactField::observed(key, SourceType::Platform, "test", None, 1.0).unwrap();
    p.set_observed("name", key, SourceType::Platform, "test", None, 1.0)
        .unwrap();
    p.set_observed(
        "company",
        "重庆某某机器人科技有限公司",
        SourceType::Platform,
        "test",
        None,
        0.9,
    )
    .unwrap();
    p
}

#[test]
fn upsert_contact_roundtrip_and_unique_platform_key() {
    let storage = mem_storage();
    let mut p = sample_profile("wx_zhangwei");
    storage.upsert_contact(&mut p).unwrap();
    assert_eq!(storage.count_contacts().unwrap(), 1);

    let loaded = storage.get_contact(&p.id).unwrap().unwrap();
    assert_eq!(loaded.platform_key, "wx_zhangwei");
    assert_eq!(
        loaded.field_value("company"),
        Some("重庆某某机器人科技有限公司")
    );
    assert!(loaded.fields["name"].verified);

    // Upserting a *new* profile object with the same platform key reuses the row/id.
    let mut duplicate = sample_profile("wx_zhangwei");
    duplicate
        .set_observed("title", "采购经理", SourceType::Platform, "test", None, 0.9)
        .unwrap();
    storage.upsert_contact(&mut duplicate).unwrap();
    assert_eq!(
        duplicate.id, p.id,
        "id must be reused for the same platform key"
    );
    assert_eq!(storage.count_contacts().unwrap(), 1);
    let by_key = storage
        .get_contact_by_key("wechat_sim", "wx_zhangwei")
        .unwrap()
        .unwrap();
    assert_eq!(by_key.field_value("title"), Some("采购经理"));
    assert_eq!(
        by_key.created_at, loaded.created_at,
        "created_at preserved on update"
    );
}

#[test]
fn import_json_validates_and_replaces_atomically() {
    let storage = mem_storage();
    let mut original = sample_profile("wx_original");
    storage.upsert_contact(&mut original).unwrap();

    let mut incoming = sample_profile("wx_incoming");
    let incoming_value = serde_json::to_value(&incoming).unwrap();
    let err = storage
        .import_json(
            &json!({"contacts": [incoming_value.clone(), {"id": "broken"}]}),
            true,
        )
        .unwrap_err();
    assert!(matches!(err, contactpilot::storage::StorageError::Json(_)));
    assert_eq!(storage.count_contacts().unwrap(), 1);
    assert!(storage
        .get_contact_by_key("wechat_sim", "wx_original")
        .unwrap()
        .is_some());
    assert!(storage
        .get_contact_by_key("wechat_sim", "wx_incoming")
        .unwrap()
        .is_none());

    let err = storage.import_json(&json!({}), true).unwrap_err();
    assert!(err.to_string().contains("contacts array"), "{err}");
    assert_eq!(storage.count_contacts().unwrap(), 1);

    let imported = storage
        .import_json(&json!({"contacts": [incoming_value]}), true)
        .unwrap();
    assert_eq!(imported, 1);
    assert!(storage
        .get_contact_by_key("wechat_sim", "wx_original")
        .unwrap()
        .is_none());
    incoming = storage
        .get_contact_by_key("wechat_sim", "wx_incoming")
        .unwrap()
        .unwrap();
    assert_eq!(incoming.field_value("name"), Some("wx_incoming"));
}

#[test]
fn tags_and_remark_history_roundtrip() {
    let storage = mem_storage();
    let mut p = sample_profile("wx_lina");
    storage.upsert_contact(&mut p).unwrap();
    let updated = storage
        .set_contact_tags(&p.id, &["机器人".into(), "客户".into(), "机器人".into()])
        .unwrap()
        .unwrap();
    assert_eq!(updated.tags, vec!["客户".to_string(), "机器人".to_string()]);
    assert_eq!(storage.find_contacts_by_tag("机器人").unwrap().len(), 1);
    let all = storage.list_all_tags().unwrap();
    assert!(all.iter().any(|(t, n)| t == "客户" && *n == 1));

    storage
        .add_remark_history(
            &p.id,
            None,
            Some("张伟-某公司-经理"),
            Some("task_x"),
            "tester",
            "applied",
        )
        .unwrap();
    let history = storage.list_remark_history(Some(&p.id)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].new_remark.as_deref(), Some("张伟-某公司-经理"));
    assert_eq!(history[0].status, "applied");
    assert_eq!(history[0].changed_by, "tester");
}

#[test]
fn task_preview_report_capability_roundtrip() {
    let storage = mem_storage();
    let mut plan = TaskPlan::new(
        "按统一规则修改备注",
        TaskIntent::BatchRemark,
        "批量备注",
        "rule",
    );
    plan.status = TaskStatus::Previewed;
    storage.save_task(&plan).unwrap();
    let loaded = storage.get_task(&plan.id).unwrap().unwrap();
    assert_eq!(loaded.intent, TaskIntent::BatchRemark);
    assert_eq!(
        storage
            .list_tasks_by_status(TaskStatus::Previewed)
            .unwrap()
            .len(),
        1
    );

    let preview = OperationPreview {
        id: new_id("prev_"),
        plan_id: plan.id.clone(),
        items: vec![PreviewItem {
            contact_id: "ct_1".into(),
            contact_label: "张伟".into(),
            action: "remark".into(),
            before: None,
            after: Some("张伟-某公司-采购经理".into()),
            status: "pending".into(),
            reason: "test".into(),
            payload: json!({}),
        }],
        counts: [("pending".to_string(), 1usize)].into_iter().collect(),
        warnings: vec![],
        requires_confirmation: true,
        created_at: utcnow(),
    };
    storage.save_preview(&preview).unwrap();
    let loaded_preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert_eq!(loaded_preview.items.len(), 1);
    assert_eq!(loaded_preview.counts["pending"], 1);

    let report = ExecutionReport {
        plan_id: plan.id.clone(),
        started_at: utcnow(),
        finished_at: Some(utcnow()),
        total: 1,
        succeeded: 1,
        failed: 0,
        verified: 1,
        skipped: 0,
        results: vec![ItemExecutionResult {
            contact_id: "ct_1".into(),
            contact_label: "张伟".into(),
            action: "remark".into(),
            target: Some("张伟-某公司-采购经理".into()),
            success: true,
            attempts: 1,
            verified: true,
            error: None,
            detail: "applied".into(),
        }],
    };
    storage.save_report(&report).unwrap();
    let loaded_report = storage.get_report(&plan.id).unwrap().unwrap();
    assert_eq!(loaded_report.succeeded, 1);

    let cap = PermissionCapability {
        platform: "wechat_sim".into(),
        app_version: "sim-1.0".into(),
        kind: PermissionKind::Mute,
        status: CapabilityStatus::Supported,
        evidence: "unit test".into(),
        verified_at: Some(utcnow()),
    };
    storage.save_capability(&cap).unwrap();
    let loaded_cap = storage
        .get_capability("wechat_sim", PermissionKind::Mute, "sim-1.0")
        .unwrap()
        .unwrap();
    assert_eq!(loaded_cap.status, CapabilityStatus::Supported);
    assert_eq!(
        storage.list_capabilities(Some("wechat_sim")).unwrap().len(),
        1
    );

    storage
        .set_meta("schema_note", &json!({"hello": "world"}))
        .unwrap();
    assert_eq!(
        storage.get_meta("schema_note").unwrap().unwrap()["hello"],
        "world"
    );
}

#[test]
fn audit_log_records_and_filters() {
    let storage = mem_storage();
    let entry = storage
        .add_audit(
            "tester",
            "task.approved",
            "task",
            "task_1",
            json!({"ok": true}),
        )
        .unwrap();
    assert!(entry.id.is_some());
    storage
        .add_audit("tester", "remark.applied", "contact", "ct_1", json!({}))
        .unwrap();
    assert_eq!(storage.list_audit(10, None).unwrap().len(), 2);
    let approved: Vec<AuditEntry> = storage.list_audit(10, Some("task.approved")).unwrap();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].detail["ok"], true);
}

#[test]
fn locked_field_is_not_overwritten_by_observation() {
    let mut profile = sample_profile("wx_zhangwei");
    profile.fields.get_mut("name").unwrap().locked = true;
    profile
        .set_observed("name", "别的名字", SourceType::Uia, "test", None, 0.99)
        .unwrap();
    assert_eq!(profile.field_value("name"), Some("wx_zhangwei"));
    profile
        .set_observed("title", "采购经理", SourceType::Uia, "test", None, 0.9)
        .unwrap();
    assert_eq!(profile.field_value("title"), Some("采购经理"));
}

#[test]
fn backup_rejects_live_database_and_replaces_existing_snapshot() {
    let dir = temp_dir("backup_safe");
    let db_path = dir.join("cp.db");
    let db_url = format!("sqlite://{}", db_path.display());
    let mut storage = Storage::open(&db_url).unwrap();
    let mut p = sample_profile("wx_safe");
    storage.upsert_contact(&mut p).unwrap();

    let err = storage
        .backup(storage.file_path().expect("file-backed storage"))
        .unwrap_err();
    assert!(err.to_string().contains("live database"), "{err}");
    assert_eq!(storage.count_contacts().unwrap(), 1);

    let backup_path = dir.join("snapshot.db");
    fs::write(&backup_path, b"stale snapshot").unwrap();
    storage.backup(&backup_path).unwrap();
    assert!(fs::metadata(&backup_path).unwrap().len() > 16);
    let temp_leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(temp_leftovers.is_empty(), "{temp_leftovers:?}");

    storage.delete_contact(&p.id).unwrap();
    storage.restore(&backup_path).unwrap();
    assert_eq!(storage.count_contacts().unwrap(), 1);
}

#[test]
fn backup_restore_and_export_import() {
    let dir = temp_dir("backup");
    let db_path = dir.join("cp.db");
    let db_url = format!("sqlite://{}", db_path.display());
    let mut storage = Storage::open(&db_url).unwrap();
    let mut p = sample_profile("wx_zhangwei");
    storage.upsert_contact(&mut p).unwrap();
    storage.set_contact_tags(&p.id, &["客户".into()]).unwrap();

    let backup_path = dir.join("backup.db");
    storage.backup(&backup_path).unwrap();
    assert!(backup_path.exists());

    // Mutate after backup: delete contact.
    assert!(storage.delete_contact(&p.id).unwrap());
    assert_eq!(storage.count_contacts().unwrap(), 0);

    // Restore from backup: contact comes back.
    storage.restore(&backup_path).unwrap();
    assert_eq!(storage.count_contacts().unwrap(), 1);
    let restored = storage
        .get_contact_by_key("wechat_sim", "wx_zhangwei")
        .unwrap()
        .unwrap();
    assert_eq!(restored.tags, vec!["客户".to_string()]);
    let temp_leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(temp_leftovers.is_empty(), "{temp_leftovers:?}");
    let raw = rusqlite::Connection::open(&db_path).unwrap();
    let journal: String = raw
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal.to_lowercase(), "wal");
    drop(raw);

    // Export → import into a fresh in-memory database.
    let exported = storage.export_json().unwrap();
    let json_path = dir.join("export.json");
    fs::write(&json_path, serde_json::to_string_pretty(&exported).unwrap()).unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json_path).unwrap()).unwrap();
    let target = mem_storage();
    let n = target.import_json(&parsed, true).unwrap();
    assert_eq!(n, 1);
    assert_eq!(target.count_contacts().unwrap(), 1);
    let imported = target
        .get_contact_by_key("wechat_sim", "wx_zhangwei")
        .unwrap()
        .unwrap();
    assert_eq!(
        imported.field_value("company"),
        Some("重庆某某机器人科技有限公司")
    );
}

#[test]
fn restore_rejects_live_database_and_hardlink_without_losing_data() {
    let dir = temp_dir("restore_live_guard");
    let db_path = dir.join("cp.db");
    let db_url = format!("sqlite://{}", db_path.display());
    let mut storage = Storage::open(&db_url).unwrap();
    let mut p = sample_profile("wx_live");
    storage.upsert_contact(&mut p).unwrap();

    let err = storage.restore(&db_path).unwrap_err();
    assert!(err.to_string().contains("live database"), "{err}");
    assert_eq!(storage.count_contacts().unwrap(), 1);

    let hardlink = dir.join("hardlink.db");
    fs::hard_link(&db_path, &hardlink).unwrap();
    let err = storage.restore(&hardlink).unwrap_err();
    assert!(err.to_string().contains("live database"), "{err}");
    assert_eq!(storage.count_contacts().unwrap(), 1);
    assert!(storage.get_contact(&p.id).unwrap().is_some());
}

#[cfg(unix)]
#[test]
fn failed_restore_staging_keeps_live_connection_and_data() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_dir("restore_failed_staging");
    let live_dir = root.join("live");
    let backup_dir = root.join("backups");
    fs::create_dir_all(&live_dir).unwrap();
    fs::create_dir_all(&backup_dir).unwrap();
    let db_path = live_dir.join("cp.db");
    let db_url = format!("sqlite://{}", db_path.display());
    let mut storage = Storage::open(&db_url).unwrap();
    let mut p = sample_profile("wx_live_after_backup");
    storage.upsert_contact(&mut p).unwrap();

    let backup_path = backup_dir.join("snapshot.db");
    storage.backup(&backup_path).unwrap();
    let mut after = sample_profile("wx_written_later");
    storage.upsert_contact(&mut after).unwrap();

    // A read-only live directory lets the backup probe succeed but makes
    // creating the restore staging file in the live directory fail.
    let original_perms = fs::metadata(&live_dir).unwrap().permissions();
    let mut readonly = original_perms.clone();
    readonly.set_mode(0o555);
    fs::set_permissions(&live_dir, readonly).unwrap();
    let result = storage.restore(&backup_path);
    fs::set_permissions(&live_dir, original_perms).unwrap();

    let err = result.unwrap_err();
    assert!(
        matches!(err, contactpilot::storage::StorageError::Io(_)),
        "{err}"
    );
    // The original connection must still work and retain post-backup data.
    assert_eq!(storage.count_contacts().unwrap(), 2);
    assert!(storage.get_contact(&p.id).unwrap().is_some());
    let mut extra = sample_profile("wx_still_writable");
    storage.upsert_contact(&mut extra).unwrap();
    assert_eq!(storage.count_contacts().unwrap(), 3);
    let temp_leftovers: Vec<_> = fs::read_dir(&live_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(temp_leftovers.is_empty(), "{temp_leftovers:?}");
}

#[test]
fn oversized_list_limits_are_rejected_instead_of_disabling_the_limit() {
    let storage = mem_storage();
    for err in [
        storage.list_tasks(usize::MAX).unwrap_err(),
        storage.list_audit(usize::MAX, None).unwrap_err(),
        storage.list_audit(usize::MAX, Some("task.created")).unwrap_err(),
    ] {
        let msg = err.to_string();
        assert!(msg.contains("exceeds SQLite max"), "{msg}");
    }
    assert!(storage.list_tasks(0).unwrap().is_empty());
    assert!(storage.list_audit(0, None).unwrap().is_empty());
}
