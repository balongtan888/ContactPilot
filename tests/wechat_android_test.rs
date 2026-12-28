#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{mem_storage, temp_dir, StubOcr};

use contactpilot::engine::TaskEngine;
use contactpilot::models::{CapabilityStatus, PermissionKind, TaskStatus};
use contactpilot::ocr::UnavailableOcrEngine;
use contactpilot::platform::adb::{parse_bounds, parse_ui_xml, AdbClient};
use contactpilot::platform::wechat_android::{WeChatAndroid, PLATFORM};
use contactpilot::platform::{PlatformAdapter, PlatformError};

const TINY_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, b'I', b'D', b'A', b'T', 0x78, 0xda, 0x63, 0x60, 0x60, 0x60, 0x00,
    0x00, 0x00, 0x05, 0x00, 0x01, 0xa5, 0xf6, 0x45, 0x40, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N',
    b'D', 0xae, 0x42, 0x60, 0x82,
];

const LIST_XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node text="通讯录" resource-id="com.tencent.mm:id/page_title" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,0][300,80]" clickable="false" scrollable="false"/>
  <node text="搜索" resource-id="com.tencent.mm:id/search" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,80][300,140]" clickable="true" scrollable="false"/>
  <node text="张伟" resource-id="com.tencent.mm:id/contact_name" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,150][500,220]" clickable="true" scrollable="false"/>
  <node text="李娜" resource-id="com.tencent.mm:id/contact_name" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,220][500,290]" clickable="true" scrollable="false"/>
  <node text="王五" resource-id="com.tencent.mm:id/contact_name" class="android.widget.TextView" content-desc="" package="com.other.app" bounds="[0,290][500,360]" clickable="true" scrollable="false"/>
</hierarchy>"#;

const DETAIL_XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node text="张伟" resource-id="com.tencent.mm:id/name" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,0][300,80]" clickable="false" scrollable="false"/>
  <node text="备注：张伟-重庆某某机器人科技有限公司-采购经理" resource-id="" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,80][700,140]" clickable="false" scrollable="false"/>
  <node text="朋友权限" resource-id="" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,140][300,200]" clickable="true" scrollable="false"/>
  <node text="电话：13800001234" resource-id="" class="android.widget.TextView" content-desc="" package="com.tencent.mm" bounds="[0,200][500,260]" clickable="false" scrollable="false"/>
</hierarchy>"#;

/// Create a fake `adb` executable (a POSIX shell script) serving canned
/// devices / screencap / uiautomator XML from `dir`.
fn fake_adb(dir: &Path, ui_xml: &str) -> PathBuf {
    std::fs::write(dir.join("screen.png"), TINY_PNG).unwrap();
    std::fs::write(dir.join("ui.xml"), ui_xml).unwrap();
    let script = dir.join("fake_adb.sh");
    let body = format!(
        r#"#!/bin/sh
if [ "$1" = "-s" ]; then shift 2; fi
DIR="{}"
case "$1" in
  devices)
    printf 'List of devices attached\nemulator-5554\tdevice product:sdk_gphone model:Pixel_6 device:generic\n'
    ;;
  exec-out)
    case "$2" in
      screencap) cat "$DIR/screen.png" ;;
      cat) cat "$DIR/ui.xml" ;;
      *) echo "unexpected exec-out $2" >&2; exit 2 ;;
    esac
    ;;
  shell)
    case "$2" in
      uiautomator) echo "UI hierchary dumped to: /sdcard/contactpilot_ui.xml" ;;
      pm) echo "package:com.tencent.mm" ;;
      input) shift; echo "$@" >> "$DIR/adb_calls.log" ;;
      *) echo "unexpected shell $2" >&2; exit 2 ;;
    esac
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 2
    ;;
esac
"#,
        dir.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();
    script
}

#[test]
fn adb_client_runs_devices_screencap_dump_and_input_commands() {
    let dir = temp_dir("adb_client");
    let script = fake_adb(&dir, LIST_XML);
    let adb = AdbClient::new(
        script.to_string_lossy().to_string(),
        Some("emulator-5554".to_string()),
    );

    let devices = adb.devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].serial, "emulator-5554");
    assert_eq!(devices[0].state, "device");
    assert_eq!(devices[0].model, "Pixel_6");

    let shot = adb.screencap(&dir.join("shots/android.png")).unwrap();
    assert_eq!(std::fs::read(&shot).unwrap(), TINY_PNG);

    let xml = adb.dump_ui().unwrap();
    assert!(xml.starts_with("<?xml"));
    assert!(xml.contains("张伟"));

    adb.tap(120, 340).unwrap();
    adb.swipe(10, 20, 30, 40, 300).unwrap();
    adb.input_text("张伟 你好").unwrap();
    adb.keyevent("KEYCODE_BACK").unwrap();
    assert!(adb.is_wechat_installed().unwrap());

    let calls = std::fs::read_to_string(dir.join("adb_calls.log")).unwrap();
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        lines,
        vec![
            "input tap 120 340",
            "input swipe 10 20 30 40 300",
            "input text 张伟%s你好",
            "input keyevent KEYCODE_BACK",
        ]
    );

    // Missing adb binary yields a helpful error instead of a panic.
    let missing = AdbClient::new("/nonexistent/definitely-not-adb-xyz", None);
    let err = missing.devices().unwrap_err();
    assert!(matches!(err, PlatformError::Message(_)), "{err}");
    assert!(err.to_string().contains("failed to run"));
}

#[test]
fn ui_xml_and_bounds_parsing() {
    let nodes = parse_ui_xml(LIST_XML).unwrap();
    assert_eq!(nodes.len(), 5);
    let zhang = nodes.iter().find(|n| n.text == "张伟").unwrap();
    assert_eq!(zhang.resource_id, "com.tencent.mm:id/contact_name");
    assert_eq!(zhang.package, "com.tencent.mm");
    assert_eq!(zhang.bounds, [0, 150, 500, 220]);
    assert!(zhang.clickable && !zhang.scrollable);
    assert_eq!(zhang.center(), [250, 185]);
    assert_eq!(parse_bounds("[10,20][30,40]"), Some([10, 20, 30, 40]));
    assert_eq!(parse_bounds("garbage"), None);
    assert!(parse_ui_xml("<hierarchy><node").is_err());
    assert!(parse_ui_xml("not xml at all").is_err());
}

#[test]
fn wechat_android_scans_uia_list_uses_ocr_fallback_and_guards_writes() {
    let dir = temp_dir("android_adapter");
    let script = fake_adb(&dir, LIST_XML);
    let work = dir.join("shots");
    let mut adapter = WeChatAndroid::new(
        AdbClient::new(
            script.to_string_lossy().to_string(),
            Some("emulator-5554".to_string()),
        ),
        "8.0.49",
        &work,
    );
    assert_eq!(adapter.platform(), "wechat_android");
    assert_eq!(adapter.app_version(), "8.0.49");

    let mut ocr = StubOcr::new(&["备注：其他识别内容"]);
    let profiles = adapter.scan_contacts(&mut ocr).unwrap();
    assert_eq!(ocr.calls, 1, "screencap must be fed to OCR");
    let keys: Vec<&str> = profiles.iter().map(|p| p.platform_key.as_str()).collect();
    assert_eq!(
        keys,
        vec!["张伟", "李娜"],
        "other-package and chrome nodes are filtered out"
    );
    assert!(profiles.iter().all(|p| p.platform == PLATFORM));
    assert_eq!(profiles[0].field_value("name"), Some("张伟"));
    assert!(profiles[0].fields["name"].verified);
    assert_eq!(
        profiles[0].fields["name"]
            .source
            .as_ref()
            .unwrap()
            .source_type,
        contactpilot::models::SourceType::Uia
    );
    assert!(profiles[0].remark.value.is_none());

    // Screenshot was saved into work dir with the PNG bytes from the device.
    let saved = work.join("android_0001.png");
    assert_eq!(std::fs::read(&saved).unwrap(), TINY_PNG);

    // OCR fallback when the accessibility tree has no candidate nodes.
    let ocr_profiles = adapter.scan_from_nodes(
        &[],
        &[
            "通讯录".to_string(),
            "搜索".to_string(),
            "张伟".to_string(),
            "李娜".to_string(),
        ],
    );
    let keys: Vec<&str> = ocr_profiles
        .iter()
        .map(|p| p.platform_key.as_str())
        .collect();
    assert_eq!(keys, vec!["张伟", "李娜"]);
    assert_eq!(
        ocr_profiles[0].fields["name"]
            .source
            .as_ref()
            .unwrap()
            .source_type,
        contactpilot::models::SourceType::Ocr
    );

    // Detail page: 备注 + 朋友权限 markers route to the detail parser.
    let nodes = parse_ui_xml(DETAIL_XML).unwrap();
    let detail = adapter.scan_from_nodes(&nodes, &[]);
    assert_eq!(detail.len(), 1);
    assert_eq!(detail[0].platform_key, "张伟");
    assert_eq!(
        detail[0].remark.value.as_deref(),
        Some("张伟-重庆某某机器人科技有限公司-采购经理")
    );
    assert_eq!(detail[0].field_value("phone"), Some("13800001234"));
    assert_eq!(
        detail[0].remark.source.as_ref().unwrap().source_type,
        contactpilot::models::SourceType::Uia
    );

    // refresh_contact reads the (list) dump again.
    let refreshed = adapter
        .refresh_contact("张伟")
        .unwrap()
        .expect("张伟 on screen");
    assert_eq!(refreshed.platform_key, "张伟");
    assert!(adapter.refresh_contact("不存在").unwrap().is_none());

    // Every write path is guarded on Android too.
    let err = adapter.set_remark("张伟", "张伟-某公司").unwrap_err();
    assert!(
        matches!(err, PlatformError::UnverifiedCapability(_, _)),
        "{err}"
    );
    assert!(err.to_string().contains("尚未在真机上验证"));
    let err = adapter
        .set_permission("张伟", PermissionKind::Mute, true)
        .unwrap_err();
    assert!(
        matches!(err, PlatformError::UnverifiedCapability(_, _)),
        "{err}"
    );
    assert!(matches!(
        adapter.read_remark("张伟").unwrap_err(),
        PlatformError::NotImplemented(_)
    ));
    assert!(matches!(
        adapter
            .read_permission("张伟", PermissionKind::Mute)
            .unwrap_err(),
        PlatformError::NotImplemented(_)
    ));
    for kind in PermissionKind::all() {
        assert_eq!(adapter.probe_permission(kind), CapabilityStatus::Unknown);
    }
}

#[test]
fn engine_on_wechat_android_marks_unverified_actions_failed_and_blocks_permissions() {
    let dir = temp_dir("android_engine");
    let script = fake_adb(&dir, LIST_XML);
    let work = dir.join("shots");
    let storage = mem_storage();
    let adapter = WeChatAndroid::new(
        AdbClient::new(
            script.to_string_lossy().to_string(),
            Some("emulator-5554".to_string()),
        ),
        "8.0.49",
        &work,
    );
    let mut engine = TaskEngine::new(&storage, Box::new(adapter), Box::new(UnavailableOcrEngine));
    engine.max_retries = 0;

    let synced = engine.sync_contacts().unwrap();
    assert_eq!(synced, 2);
    let contacts = storage.list_contacts(Some("wechat_android")).unwrap();
    assert_eq!(contacts.len(), 2);

    let plan = engine.submit("按统一规则修改备注").unwrap();
    assert_eq!(plan.status, TaskStatus::Previewed);
    let preview = storage.get_preview(&plan.id).unwrap().unwrap();
    assert_eq!(preview.counts.get("pending"), Some(&2));
    engine.approve(&plan.id, "tester").unwrap();
    let report = engine.execute(&plan.id, "tester").unwrap();
    assert_eq!(report.succeeded, 0);
    assert_eq!(report.failed, 2);
    assert!(report.results.iter().all(|r| r.attempts == 1));
    assert!(report.results.iter().all(|r| r
        .error
        .as_deref()
        .unwrap_or("")
        .contains("尚未在真机上验证")));
    assert_eq!(
        storage.get_task(&plan.id).unwrap().unwrap().status,
        TaskStatus::Failed
    );

    // Permission task: every item is blocked by the UNKNOWN capability gate.
    let perm_plan = engine.submit("为指定类别好友开启消息免打扰").unwrap();
    assert_eq!(perm_plan.status, TaskStatus::Previewed);
    let perm_preview = storage.get_preview(&perm_plan.id).unwrap().unwrap();
    assert_eq!(perm_preview.counts.get("blocked"), Some(&2));
    assert_eq!(perm_preview.counts.get("pending"), None);
    engine.approve(&perm_plan.id, "tester").unwrap();
    let perm_report = engine.execute(&perm_plan.id, "tester").unwrap();
    assert_eq!(perm_report.succeeded, 0);
    assert_eq!(perm_report.failed, 0);
    assert_eq!(perm_report.skipped, 2);
    assert_eq!(
        storage.get_task(&perm_plan.id).unwrap().unwrap().status,
        TaskStatus::Failed
    );

    let cap = storage
        .get_capability("wechat_android", PermissionKind::Mute, "8.0.49")
        .unwrap()
        .unwrap();
    assert_eq!(cap.status, CapabilityStatus::Unknown);
}
