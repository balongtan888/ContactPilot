mod common;

use std::collections::BTreeSet;
use std::path::Path;

use common::{read_sim_state, temp_dir, write_sim_state_file};
use serde_json::json;

use contactpilot::demo;
use contactpilot::engine::{EngineError, TaskEngine};
use contactpilot::models::{CapabilityStatus, SourceType, TaskIntent, TaskStatus};
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::permissions::PermissionManager;
use contactpilot::platform::simulated::{SimState, SimulatedPlatform};
use contactpilot::storage::Storage;

fn sim_engine<'a>(
    storage: &'a Storage,
    state_path: &Path,
    contacts: Vec<contactpilot::platform::simulated::SimContact>,
) -> TaskEngine<'a> {
    let path = write_sim_state_file(state_path, contacts);
    let adapter = SimulatedPlatform::new(SimState::default()).with_state_file(&path);
    TaskEngine::new(storage, Box::new(adapter), Box::new(UnavailableOcrEngine))
}

fn fresh_state_file(dir: &Path) -> std::path::PathBuf {
    dir.join("sim_state.json")
}

fn contact_id_by_name(storage: &Storage, name: &str) -> String {
    storage
        .list_contacts(Some("wechat_sim"))
        .unwrap()
        .into_iter()
        .find(|c| c.display_name() == name)
        .unwrap_or_else(|| panic!("contact {name} not found"))
        .id
}

#[test]
fn end_to_end_batch_remark_preview_approve_execute_verify() {
    let dir = temp_dir("e2e_remark");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());

    let synced = engine.sync_contacts().unwrap();
    assert_eq!(synced, 8);
    assert_eq!(storage.count_contacts().unwrap(), 8);

    // 1. submit: mutating intent must stop at Previewed with an OperationPreview.
    let plan = engine.submit("按统一规则修改备注").unwrap();
    assert_eq!(plan.intent, TaskIntent::BatchRemark);
    assert_eq!(plan.status, TaskStatus::Previewed);
    assert!(plan.preview_id.is_some());

    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert_eq!(preview.counts.get("pending"), Some(&4));
    assert_eq!(preview.counts.get("skip"), Some(&4));
    assert_eq!(preview.counts.get("blocked"), None);
    assert!(preview.requires_confirmation);
    let item_zhang = preview
        .items
        .iter()
        .find(|i| i.contact_label == "张伟")
        .unwrap();
    assert_eq!(item_zhang.status, "pending");
    assert_eq!(item_zhang.before, None);
    assert_eq!(
        item_zhang.after.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    let item_chen = preview
        .items
        .iter()
        .find(|i| i.contact_label == "陈静")
        .unwrap();
    assert_eq!(item_chen.after.as_deref(), Some("陈静-个人朋友"));
    let item_lina = preview
        .items
        .iter()
        .find(|i| i.contact_label == "李娜")
        .unwrap();
    assert_eq!(item_lina.status, "skip");

    // 2. execute before approval must be refused.
    let err = engine.execute(&plan.id, "tester").unwrap_err();
    assert!(
        matches!(err, EngineError::InvalidState(_)),
        "unexpected error: {err}"
    );

    // 3. approve → execute.
    let approved = engine.approve(&plan.id, "tester").unwrap();
    assert_eq!(approved.status, TaskStatus::Approved);
    assert_eq!(approved.approved_by.as_deref(), Some("tester"));
    let report = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report.total, 8);
    assert_eq!(report.succeeded, 4);
    assert_eq!(report.failed, 0);
    assert_eq!(report.skipped, 4);
    assert_eq!(report.verified, 4);
    assert_eq!(report.results.iter().filter(|r| r.verified).count(), 4);
    assert!(report.results.iter().all(|r| r.attempts <= 3));
    let final_plan = storage.get_task(&plan.id).unwrap().unwrap();
    assert_eq!(final_plan.status, TaskStatus::Completed);

    // 4. local database reflects the verified remark + history + audit.
    let contacts = storage.list_contacts(Some("wechat_sim")).unwrap();
    let zhang = contacts
        .iter()
        .find(|c| c.display_name() == "张伟")
        .unwrap();
    assert_eq!(
        zhang.remark.value.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert!(zhang.remark.verified);
    assert_eq!(
        zhang.remark.source.as_ref().unwrap().source_type,
        SourceType::User
    );
    let history = storage.list_remark_history(Some(&zhang.id)).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, "applied");
    assert_eq!(
        history[0].new_remark.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert_eq!(history[0].task_id.as_deref(), Some(plan.id.as_str()));
    let chen = contacts
        .iter()
        .find(|c| c.display_name() == "陈静")
        .unwrap();
    assert_eq!(chen.remark.value.as_deref(), Some("陈静-个人朋友"));

    let audit = storage.list_audit(100, None).unwrap();
    let actions: Vec<&str> = audit.iter().map(|a| a.action.as_str()).collect();
    assert!(actions.contains(&"preview.created"));
    assert!(actions.contains(&"task.approved"));
    assert!(actions.contains(&"task.executed"));
    assert_eq!(
        actions.iter().filter(|a| **a == "remark.applied").count(),
        4
    );

    // 5. platform side (simulated state file) actually changed + action log.
    let state = read_sim_state(&state_path);
    let zhang_sim = state
        .contacts
        .iter()
        .find(|c| c.id == "wx_zhangwei")
        .unwrap();
    assert_eq!(
        zhang_sim.remark.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    let set_remark_calls = state
        .actions
        .iter()
        .filter(|a| a["action"] == "set_remark")
        .count();
    assert_eq!(set_remark_calls, 4);

    // 6. a second run is a no-op (all Unchanged → skip).
    let plan2 = engine.submit("按统一规则修改备注").unwrap();
    let preview2 = storage.get_preview(&plan2.id).unwrap().unwrap();
    assert_eq!(preview2.counts.get("pending"), None);
    assert_eq!(preview2.counts.get("skip"), Some(&8));
}

#[test]
fn rejected_preview_never_touches_the_platform() {
    let dir = temp_dir("reject");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());
    engine.sync_contacts().unwrap();

    let plan = engine.submit("按统一规则修改备注").unwrap();
    let rejected = engine.reject(&plan.id, "tester").unwrap();
    assert_eq!(rejected.status, TaskStatus::Rejected);
    let err = engine.execute(&plan.id, "tester").unwrap_err();
    assert!(matches!(err, EngineError::InvalidState(_)));

    let state = read_sim_state(&state_path);
    assert!(!state
        .actions
        .iter()
        .any(|a| a["action"].as_str().unwrap_or("").starts_with("set_")));
    assert_eq!(
        state
            .contacts
            .iter()
            .find(|c| c.id == "wx_zhangwei")
            .unwrap()
            .remark,
        None
    );
    // reject cannot be approved afterwards
    assert!(engine.approve(&plan.id, "tester").is_err());
}

#[test]
fn transient_failures_are_retried_then_recovered_by_retry_failed() {
    let dir = temp_dir("retry");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let state = SimState {
        contacts: demo::demo_contacts(),
        fail_next: [("remark:wx_zhangwei".to_string(), 5u32)]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    std::fs::write(&state_path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    let adapter = SimulatedPlatform::new(SimState::default()).with_state_file(&state_path);
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    engine.max_retries = 2;
    engine.sync_contacts().unwrap();

    let plan = engine.submit("按统一规则修改备注").unwrap();
    engine.approve(&plan.id, "tester").unwrap();
    let report1 = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report1.succeeded, 3);
    assert_eq!(report1.failed, 1);
    assert_eq!(report1.verified, 3);
    let failed_item = report1.results.iter().find(|r| !r.success).unwrap();
    assert_eq!(failed_item.contact_label, "张伟");
    assert!(failed_item
        .error
        .as_deref()
        .unwrap_or("")
        .contains("simulated transient failure"));
    assert_eq!(
        failed_item.attempts, 3,
        "1 initial attempt + max_retries(2)"
    );
    assert_eq!(
        storage.get_task(&plan.id).unwrap().unwrap().status,
        TaskStatus::PartiallyCompleted
    );

    // retry only the failed item; remaining injected failures = 2 → succeeds on 3rd attempt.
    let report2 = engine.retry_failed(&plan.id, "tester").unwrap();
    assert_eq!(report2.succeeded, 4);
    assert_eq!(report2.failed, 0);
    assert_eq!(report2.verified, 4);
    assert_eq!(
        storage.get_task(&plan.id).unwrap().unwrap().status,
        TaskStatus::Completed
    );
    let state_after = read_sim_state(&state_path);
    assert_eq!(
        state_after
            .contacts
            .iter()
            .find(|c| c.id == "wx_zhangwei")
            .unwrap()
            .remark
            .as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    let failed_history: Vec<_> = storage
        .list_remark_history(Some(&contact_id_by_name(&storage, "张伟")))
        .unwrap();
    let statuses: Vec<&str> = failed_history.iter().map(|h| h.status.as_str()).collect();
    assert_eq!(statuses, vec!["failed", "applied"]);
}

#[test]
fn permission_task_gated_and_verified_on_simulated_platform() {
    let dir = temp_dir("permission");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());
    engine.sync_contacts().unwrap();

    let plan = engine.submit("为指定类别好友开启消息免打扰").unwrap();
    assert_eq!(plan.intent, TaskIntent::SetPermission);
    assert_eq!(plan.status, TaskStatus::Previewed);
    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert_eq!(preview.counts.get("pending"), Some(&8));
    assert_eq!(preview.items[0].payload["kind"], "消息免打扰");
    assert_eq!(preview.items[0].payload["enabled"], json!(true));

    // capability probe recorded as SUPPORTED only because this is the sim double.
    let caps = PermissionManager::new(&storage).all_for("wechat_sim", "sim-1.0");
    assert_eq!(caps.len(), 6);
    assert!(caps.iter().all(|c| c.status == CapabilityStatus::Supported));
    assert!(caps[0].evidence.contains("simulated"));

    engine.approve(&plan.id, "tester").unwrap();
    let report = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report.total, 8);
    assert_eq!(report.succeeded, 8);
    assert_eq!(report.verified, 8);
    assert_eq!(report.failed, 0);

    let state = read_sim_state(&state_path);
    for contact in &state.contacts {
        assert_eq!(
            contact.permissions.get("消息免打扰"),
            Some(&true),
            "contact {} should have mute enabled",
            contact.id
        );
    }

    // Second run: state already target value → all skip.
    let plan2 = engine.submit("为指定类别好友开启消息免打扰").unwrap();
    let preview2 = storage.get_preview(&plan2.id).unwrap().unwrap();
    assert_eq!(preview2.counts.get("skip"), Some(&8));
    assert_eq!(preview2.counts.get("pending"), None);

    // Cancellation flow uses enabled=false and reads back false.
    let plan3 = engine.submit("取消所有客户的消息免打扰").unwrap();
    let preview3 = storage.get_preview(&plan3.id).unwrap().unwrap();
    // tag filter 客户 selects 李娜 and 孙丽 (tagged 客户 in the demo fixture)
    assert_eq!(preview3.items.len(), 2);
    assert_eq!(preview3.items[0].payload["enabled"], json!(false));
    engine.approve(&plan3.id, "tester").unwrap();
    let report3 = engine.execute(&plan3.id, "tester").unwrap();
    assert_eq!(report3.succeeded, 2);
    assert_eq!(report3.verified, 2);
    let state = read_sim_state(&state_path);
    assert_eq!(
        state
            .contacts
            .iter()
            .find(|c| c.id == "wx_lina")
            .unwrap()
            .permissions
            .get("消息免打扰"),
        Some(&false)
    );
    assert_eq!(
        state
            .contacts
            .iter()
            .find(|c| c.id == "wx_zhangwei")
            .unwrap()
            .permissions
            .get("消息免打扰"),
        Some(&true)
    );
}

#[test]
fn batch_tag_from_industry_classification() {
    let dir = temp_dir("tags");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());
    engine.sync_contacts().unwrap();

    let plan = engine.submit("把机器人行业联系人统一分类").unwrap();
    assert_eq!(plan.intent, TaskIntent::BatchTag);
    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    // matched: 张伟 (company contains 机器人, not yet tagged), 李娜 (tagged), 王强 (tagged)
    assert_eq!(preview.items.len(), 3);
    assert_eq!(preview.counts.get("pending"), Some(&1));
    assert_eq!(preview.counts.get("skip"), Some(&2));
    let pending = preview
        .items
        .iter()
        .find(|i| i.status == "pending")
        .unwrap();
    assert_eq!(pending.contact_label, "张伟");
    assert_eq!(pending.after.as_deref(), Some("机器人"));

    engine.approve(&plan.id, "tester").unwrap();
    let report = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report.succeeded, 1);
    assert_eq!(report.verified, 1);
    assert_eq!(report.skipped, 2);
    let zhang = storage
        .get_contact(&contact_id_by_name(&storage, "张伟"))
        .unwrap()
        .unwrap();
    assert!(zhang.tags.contains(&"机器人".to_string()));

    // quoted new tag + tag filter selects only the supplier 王强
    let plan2 = engine
        .submit("将供应商联系人批量添加标签「待激活」")
        .unwrap();
    let preview2 = storage.get_preview(&plan2.id).unwrap().unwrap();
    assert_eq!(preview2.items.len(), 1);
    assert_eq!(preview2.items[0].contact_label, "王强");
    assert_eq!(preview2.items[0].payload["tags"], json!(["待激活"]));
    engine.approve(&plan2.id, "tester").unwrap();
    let report2 = engine.execute(&plan2.id, "tester").unwrap();
    assert_eq!(report2.succeeded, 1);
    let wang = storage
        .get_contact(&preview2.items[0].contact_id)
        .unwrap()
        .unwrap();
    assert!(wang.tags.contains(&"待激活".to_string()) && wang.tags.contains(&"供应商".to_string()));
    // tag writes are local-only: no platform write actions were logged.
    let state = read_sim_state(&state_path);
    assert!(!state
        .actions
        .iter()
        .any(|a| a["action"].as_str().unwrap_or("").starts_with("set_")));
}

#[test]
fn read_only_queries_finish_immediately_and_never_write() {
    let dir = temp_dir("queries");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());
    engine.sync_contacts().unwrap();

    // 1. 找出所有没有备注的好友
    let plan = engine.submit("找出所有没有备注的好友").unwrap();
    assert_eq!(plan.intent, TaskIntent::FindNoRemark);
    assert_eq!(plan.status, TaskStatus::Completed);
    assert!(plan.preview_id.is_none());
    let result = &plan.params["result"];
    assert_eq!(result["count"], 4);
    let names: BTreeSet<String> = result["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    let expected: BTreeSet<String> = ["张伟", "陈静", "赵磊", "周明"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names, expected);
    assert!(storage.get_preview(&plan.id).unwrap().is_none());

    // 2. 找出同一公司的联系人
    let plan = engine.submit("找出同一公司的联系人").unwrap();
    assert_eq!(plan.intent, TaskIntent::FindByCompany);
    let result = &plan.params["result"];
    assert_eq!(
        result["count"], 7,
        "陈静 has no company and must be excluded"
    );
    assert_eq!(
        result["groups"]["重庆某某机器人科技有限公司"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(result["groups"].as_object().unwrap().len(), 6);

    // 3. 找出长期没有整理的联系人 (>= 90 days)
    let plan = engine.submit("找出长期没有整理的联系人").unwrap();
    assert_eq!(plan.intent, TaskIntent::FindStale);
    let result = &plan.params["result"];
    assert_eq!(result["days"], 90);
    assert_eq!(result["count"], 2);
    let names: BTreeSet<String> = result["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    let expected: BTreeSet<String> = ["王强", "赵磊"].iter().map(|s| s.to_string()).collect();
    assert_eq!(names, expected);
    let wang = result["contacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "王强")
        .unwrap();
    assert_eq!(wang["basis"], "last_contact");
    assert!(wang["days_since"].as_i64().unwrap() >= 199);

    // 4. 查找华为公司的联系人 → no match in demo data
    let plan = engine.submit("查找华为公司的联系人").unwrap();
    assert_eq!(plan.intent, TaskIntent::FindByCompany);
    assert_eq!(plan.params["result"]["count"], 0);

    // 5. unknown instruction → Failed, no preview, nothing written
    let plan = engine.submit("帮我随便看看").unwrap();
    assert_eq!(plan.intent, TaskIntent::Unknown);
    assert_eq!(plan.status, TaskStatus::Failed);

    let state = read_sim_state(&state_path);
    assert!(state.actions.iter().all(|a| a["action"] == "scan_contacts"));

    // 6. LLM fallback path can be tested via confirm_and_execute on a query too.
    let (qplan, report) = engine
        .confirm_and_execute("找出所有没有备注的好友", "tester")
        .unwrap();
    assert!(report.is_none());
    assert_eq!(qplan.status, TaskStatus::Completed);
}

#[test]
fn suggestions_accept_tag_and_sync_preserves_local_tags() {
    let dir = temp_dir("suggest");
    let state_path = fresh_state_file(&dir);
    let storage = Storage::open(":memory:").unwrap();
    let mut engine = sim_engine(&storage, &state_path, demo::demo_contacts());
    engine.sync_contacts().unwrap();

    let zhang_id = contact_id_by_name(&storage, "张伟");
    let suggestions = engine.suggest_tags(&zhang_id).unwrap();
    let tags: Vec<&str> = suggestions.iter().map(|s| s.tag.as_str()).collect();
    assert!(tags.contains(&"机器人"), "{tags:?}");
    assert!(tags.contains(&"客户"), "{tags:?}");

    let updated = engine
        .accept_tag(&zhang_id, "机器人行业", "tester")
        .unwrap();
    assert!(
        updated.tags.contains(&"机器人".to_string()),
        "alias should resolve to canonical tag"
    );

    // Re-sync from the platform: locally confirmed tags must survive.
    engine.sync_contacts().unwrap();
    let after = storage.get_contact(&zhang_id).unwrap().unwrap();
    assert!(after.tags.contains(&"机器人".to_string()));
    assert_eq!(after.remark.value, None, "no remark written during sync");

    // accepting a field candidate marks it verified with USER provenance.
    let updated = engine
        .accept_field_candidate(&zhang_id, "email", "zhangwei@example.com", "tester")
        .unwrap();
    assert!(updated.fields["email"].verified);
    assert_eq!(
        updated.fields["email"].source.as_ref().unwrap().source_type,
        SourceType::User
    );
}
