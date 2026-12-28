mod common;

use std::collections::VecDeque;

use common::mem_storage;

use contactpilot::engine::TaskEngine;
use contactpilot::models::{
    CapabilityStatus, PermissionKind, RemarkRule, RemarkStatus, TaskStatus,
};
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::platform::wechat_desktop::{
    detect_scene, parse_detail, parse_list_entries, ScreenSource, WeChatDesktop, PLATFORM,
};
use contactpilot::platform::{
    ObservationChannel, PlatformAdapter, PlatformError, ScreenContext, UiElement,
};
use contactpilot::remark::propose_remark;

const APP_VERSION: &str = "3.9.12.51";

fn el(role: &str, label: &str, clickable: bool) -> UiElement {
    UiElement {
        id: format!("id_{label}"),
        label: label.to_string(),
        role: role.to_string(),
        bounds: Some([0.0, 0.0, 100.0, 30.0]),
        clickable,
        text: None,
    }
}

fn ctx(
    scene: &str,
    title: Option<&str>,
    lines: &[&str],
    elements: Vec<UiElement>,
) -> ScreenContext {
    ScreenContext {
        platform: String::new(),
        scene: scene.to_string(),
        title: title.map(|s| s.to_string()),
        text_lines: lines.iter().map(|s| s.to_string()).collect(),
        image_path: None,
        elements,
    }
}

struct ScriptedScreen {
    pending: VecDeque<ScreenContext>,
    version: String,
}

impl ScriptedScreen {
    fn new(contexts: Vec<ScreenContext>) -> Self {
        Self {
            pending: contexts.into(),
            version: APP_VERSION.to_string(),
        }
    }
}

impl ScreenSource for ScriptedScreen {
    fn capture(
        &mut self,
        _ocr: &mut dyn contactpilot::ocr::OcrEngine,
    ) -> Result<ScreenContext, PlatformError> {
        self.pending
            .pop_front()
            .ok_or_else(|| PlatformError::Message("scripted screen ran out of contexts".into()))
    }

    fn app_version(&self) -> String {
        self.version.clone()
    }
}

#[test]
fn detect_scene_classifies_list_detail_and_unknown() {
    // UI tree rows → list
    let list = ctx(
        "",
        None,
        &["微信"],
        vec![el("ListItem", "张伟", true), el("Button", "通讯录", true)],
    );
    assert_eq!(detect_scene(&list), "contact_list");
    // title with separator → detail
    let detail_title = ctx("", Some("张伟 - 备注"), &["张伟"], vec![]);
    assert_eq!(detect_scene(&detail_title), "contact_detail");
    // detail keywords in OCR lines
    let detail_lines = ctx("", None, &["张伟", "朋友权限", "备注：张伟-某公司"], vec![]);
    assert_eq!(detect_scene(&detail_lines), "contact_detail");
    // explicit scene wins
    let explicit = ctx("contact_list", Some("张伟 - 备注"), &["备注"], vec![]);
    assert_eq!(detect_scene(&explicit), "contact_list");
    // nothing recognizable
    let unknown = ctx("", None, &["加载中"], vec![el("Button", "确定", true)]);
    assert_eq!(detect_scene(&unknown), "unknown");
}

#[test]
fn list_entries_prefer_uia_rows_and_fall_back_to_ocr_lines() {
    let list = ctx(
        "contact_list",
        None,
        &["通讯录", "张伟"],
        vec![
            el("ListItem", "张伟", true),
            el("ListItem", "李娜", true),
            el("ListItem", "", true),     // empty label skipped
            el("Button", "通讯录", true), // chrome button skipped
        ],
    );
    let entries = parse_list_entries(&list);
    let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, vec!["张伟", "李娜"]);
    assert_eq!(entries[0].key, "张伟");
    assert!(entries.iter().all(|e| e.channel == ObservationChannel::Uia));

    // No UIA rows: OCR lines are filtered by chrome and label shape.
    let ocr_only = ctx(
        "contact_list",
        None,
        &[
            "通讯录",
            "新的朋友",
            "搜索",
            "张伟",
            "李娜",
            "备注：张伟-某公司",
            "重庆某某机器人科技有限公司",
        ],
        vec![],
    );
    let entries = parse_list_entries(&ocr_only);
    let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, vec!["张伟", "李娜"]);
    assert!(entries.iter().all(|e| e.channel == ObservationChannel::Ocr));
}

#[test]
fn parse_detail_extracts_observed_profile_from_title_and_lines() {
    let detail = ctx(
        "contact_detail",
        Some("张伟 - 备注"),
        &[
            "张伟",
            "备注：张伟-重庆某某机器人科技有限公司-采购经理",
            "电话：138 0000 1234",
            "公司：重庆某某机器人科技有限公司",
            "职位：采购经理",
        ],
        vec![],
    );
    let profile = parse_detail(&detail).expect("detail profile");
    assert_eq!(profile.platform, PLATFORM);
    assert_eq!(profile.platform_key, "张伟");
    assert_eq!(profile.field_value("name"), Some("张伟"));
    assert_eq!(
        profile.remark.value.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert_eq!(profile.field_value("phone"), Some("13800001234"));
    assert_eq!(
        profile.field_value("company"),
        Some("重庆某某机器人科技有限公司")
    );
    assert_eq!(profile.field_value("title"), Some("采购经理"));

    // Empty screen → None.
    assert!(parse_detail(&ctx("contact_detail", None, &[], vec![])).is_none());
}

#[test]
fn wechat_desktop_observes_list_and_guards_every_write() {
    let list = ctx(
        "contact_list",
        None,
        &["通讯录"],
        vec![el("ListItem", "张伟", true), el("ListItem", "李娜", true)],
    );
    let detail = ctx(
        "contact_detail",
        Some("张伟 - 备注"),
        &[
            "备注：张伟-重庆某某机器人科技有限公司-采购经理",
            "电话：13800001234",
        ],
        vec![],
    );
    let mut adapter = WeChatDesktop::new(Box::new(ScriptedScreen::new(vec![
        list.clone(),
        detail.clone(),
        detail.clone(),
    ])));
    assert_eq!(adapter.platform(), "wechat_desktop");
    assert_eq!(adapter.app_version(), APP_VERSION);

    // observe() classifies and stores the last context.
    let mut ocr = UnavailableOcrEngine;
    let observed = adapter.observe(&mut ocr).unwrap();
    assert_eq!(observed.scene, "contact_list");
    assert_eq!(observed.platform, "wechat_desktop");
    assert_eq!(adapter.last_context().unwrap().scene, "contact_list");

    // scan_contacts on the captured list context (observe again the same list? -> use refresh path)
    // Use the detail context for refresh_contact.
    let refreshed = adapter
        .refresh_contact("张伟")
        .unwrap()
        .expect("detail resolves key 张伟");
    assert_eq!(
        refreshed.remark.value.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert!(refreshed.remark.verified);
    assert!(adapter.refresh_contact("不存在").unwrap().is_none());

    // All writes are guarded: no fake success on a real client.
    let err = adapter.set_remark("张伟", "张伟-某公司").unwrap_err();
    assert!(
        matches!(err, PlatformError::UnverifiedCapability(_, _)),
        "got {err}"
    );
    assert!(err.to_string().contains("尚未在真实 Windows 微信上验证"));
    let err = adapter
        .set_permission("张伟", PermissionKind::Mute, true)
        .unwrap_err();
    assert!(
        matches!(err, PlatformError::UnverifiedCapability(_, _)),
        "got {err}"
    );
    let err = adapter
        .read_permission("张伟", PermissionKind::Mute)
        .unwrap_err();
    assert!(matches!(err, PlatformError::NotImplemented(_)), "got {err}");
    for kind in PermissionKind::all() {
        assert_eq!(adapter.probe_permission(kind), CapabilityStatus::Unknown);
    }

    // read_remark on a context that is not the requested detail → None
    let mut adapter2 = WeChatDesktop::new(Box::new(ScriptedScreen::new(vec![list.clone()])));
    let val = adapter2.read_remark("李娜").unwrap();
    assert_eq!(val, None, "a list screen never yields a remark");
}

#[test]
fn engine_on_wechat_desktop_never_claims_unverified_writes() {
    let list = ctx(
        "contact_list",
        None,
        &["通讯录"],
        vec![el("ListItem", "张伟", true), el("ListItem", "李娜", true)],
    );
    let storage = mem_storage();
    let adapter = WeChatDesktop::new(Box::new(ScriptedScreen::new(vec![
        list.clone(),
        list.clone(),
        list,
    ])));
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    engine.max_retries = 1;

    let synced = engine.sync_contacts().unwrap();
    assert_eq!(synced, 2);
    let contacts = storage.list_contacts(Some("wechat_desktop")).unwrap();
    assert_eq!(contacts.len(), 2);
    assert!(contacts.iter().all(|c| c.fields["name"].verified));
    assert_eq!(
        contacts
            .iter()
            .map(|c| c.display_name())
            .collect::<Vec<_>>(),
        vec!["张伟", "李娜"]
    );

    // Rule-based proposal for name-only profiles is the name itself.
    let rst = propose_remark(&contacts[0], &RemarkRule::default());
    assert_eq!(rst.status, RemarkStatus::Ok);
    assert_eq!(rst.proposed_remark.as_deref(), Some("张伟"));

    // Remark task: preview is pending, approval works, but execution must fail
    // with UnverifiedCapability and end as Failed (never Completed).
    let plan = engine.submit("按统一规则修改备注").unwrap();
    assert_eq!(plan.status, TaskStatus::Previewed);
    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert_eq!(preview.counts.get("pending"), Some(&2));
    engine.approve(&plan.id, "tester").unwrap();
    let report = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report.succeeded, 0);
    assert_eq!(report.verified, 0);
    assert_eq!(report.failed, 2);
    assert!(report.results.iter().all(|r| r
        .error
        .as_deref()
        .unwrap_or("")
        .contains("尚未在真实 Windows 微信上验证")));
    assert_eq!(
        storage.get_task(&plan.id).unwrap().unwrap().status,
        TaskStatus::Failed
    );
    // No remark history entry is `applied`; every attempt is recorded as failed.
    for c in &contacts {
        let hist = storage.list_remark_history(Some(&c.id)).unwrap();
        assert!(!hist.is_empty());
        assert!(hist.iter().all(|h| h.status == "failed"));
    }

    // Permission task: capability probe is Unknown → preview items are blocked.
    let perm_plan = engine.submit("为指定类别好友开启消息免打扰").unwrap();
    // (third scripted list context is consumed by the preview's probe/sync? no —
    // preview reads local DB only.)
    let preview = storage.get_preview(&perm_plan.id).unwrap().unwrap();
    assert_eq!(preview.counts.get("blocked"), Some(&2));
    assert_eq!(preview.counts.get("pending"), None);
    assert!(preview.items.iter().all(|i| i.reason.contains("未验证")));
    let cap = storage
        .get_capability("wechat_desktop", PermissionKind::Mute, APP_VERSION)
        .unwrap()
        .unwrap();
    assert_eq!(cap.status, CapabilityStatus::Unknown);
    engine.approve(&perm_plan.id, "tester").unwrap();
    let report = engine.execute(&perm_plan.id, "tester").unwrap();
    assert_eq!(report.succeeded, 0);
    assert_eq!(report.failed, 0);
    assert_eq!(report.skipped, 2, "blocked items are not executed");
    assert_eq!(
        storage.get_task(&perm_plan.id).unwrap().unwrap().status,
        TaskStatus::Failed
    );
}
