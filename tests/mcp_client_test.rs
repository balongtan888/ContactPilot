mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{read_json, temp_dir};
use serde_json::json;

use contactpilot::mcp::{jobj, McpError, McpStdioClient};
use contactpilot::ocr::OcrEngine;
use contactpilot::platform::wechat_desktop::{
    detect_scene, parse_detail, parse_list_entries, ScreenSource,
};
use contactpilot::platform::windows::{
    elements_from_snapshot, WindowsMcpBackend, WindowsMcpScreen,
};

const MOCK_BIN: &str = env!("CARGO_BIN_EXE_mock_windows_mcp");

fn mock_args(state: &std::path::Path) -> Vec<String> {
    vec!["--state".to_string(), state.display().to_string()]
}

#[test]
fn stdio_client_lists_tools_against_mock_windows_mcp() {
    let dir = temp_dir("mcp_list");
    let state = dir.join("mcp_state.json");
    let client =
        McpStdioClient::connect(MOCK_BIN, &mock_args(&state), Duration::from_secs(30)).unwrap();
    assert!(client.is_connected());

    let tools = client.list_tools().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    for expected in [
        "Screenshot",
        "Snapshot",
        "Click",
        "Type",
        "Scroll",
        "Move",
        "Shortcut",
        "Wait",
        "WaitFor",
        "App",
    ] {
        assert!(
            names.contains(&expected),
            "missing tool {expected} in {names:?}"
        );
    }
    assert_eq!(names.len(), 10);
    let click = tools.iter().find(|t| t.name == "Click").unwrap();
    assert!(click.description.contains("loc or label"));
    assert_eq!(click.input_schema["type"], "object");
    assert!(click.input_schema["properties"]["loc"].is_object());
    let type_tool = tools.iter().find(|t| t.name == "Type").unwrap();
    assert_eq!(type_tool.input_schema["required"], json!(["text"]));
}

#[test]
fn snapshot_click_type_and_error_semantics_roundtrip() {
    let dir = temp_dir("mcp_calls");
    let state = dir.join("mcp_state.json");
    std::fs::write(
        &state,
        serde_json::to_string_pretty(&json!({
            "windows": [{
                "app": "微信",
                "title": "微信",
                "elements": [
                    {"id": "e1", "role": "Button", "label": "通讯录", "bounds": [10, 10, 110, 40], "clickable": true},
                    {"id": "e2", "role": "Edit", "label": "备注", "bounds": [300, 200, 520, 240], "clickable": true, "text": "张伟"}
                ]
            }],
            "actions": [],
            "fail_next_type": false
        }))
        .unwrap(),
    )
    .unwrap();

    let client =
        McpStdioClient::connect(MOCK_BIN, &mock_args(&state), Duration::from_secs(30)).unwrap();
    let snapshot = client
        .call_tool("Snapshot", jobj(vec![("use_ui_tree", json!(true))]))
        .unwrap();
    assert!(!snapshot.is_error);
    let snap_json = snapshot.json().unwrap();
    assert_eq!(snap_json["ok"], true);
    let elements = elements_from_snapshot(&snap_json);
    assert_eq!(elements.len(), 2);
    assert_eq!(elements[0].id, "e1");
    assert_eq!(elements[0].label, "通讯录");
    assert_eq!(elements[0].bounds, Some([10.0, 10.0, 110.0, 40.0]));
    assert!(elements[0].clickable);
    assert_eq!(elements[1].text.as_deref(), Some("张伟"));

    let clicked = client
        .call_tool("Click", jobj(vec![("label", json!("通讯录"))]))
        .unwrap();
    assert!(!clicked.is_error);
    assert_eq!(clicked.json().unwrap()["tool"], "Click");

    let typed = client
        .call_tool(
            "Type",
            jobj(vec![
                ("text", json!("张伟-重庆某某机器人科技有限公司-采购经理")),
                ("label", json!("备注")),
                ("clear", json!(true)),
            ]),
        )
        .unwrap();
    assert!(!typed.is_error);

    // Invalid arguments come back as a tool error result (error content block).
    let bad = client.call_tool("Click", json!({})).unwrap();
    assert!(bad.is_error);
    assert!(
        bad.text.contains("requires `loc: [x, y]` or `label`"),
        "{}",
        bad.text
    );
    let err = bad.into_ok().unwrap_err();
    assert!(
        matches!(err, McpError::ToolError { .. }),
        "unexpected error: {err}"
    );

    // Injected failure for Type: error result, consumed once.
    let mut st = read_json(&state);
    st["fail_next_type"] = json!(true);
    std::fs::write(&state, serde_json::to_string_pretty(&st).unwrap()).unwrap();
    let failed = client
        .call_tool("Type", jobj(vec![("text", json!("x"))]))
        .unwrap();
    assert!(failed.is_error);
    assert!(failed.text.contains("mock injected failure"));
    let ok_again = client
        .call_tool("Type", jobj(vec![("text", json!("x"))]))
        .unwrap();
    assert!(!ok_again.is_error);

    // Non-object arguments are rejected client-side before hitting the server.
    let non_object = client.call_tool("Wait", json!([1, 2])).unwrap_err();
    assert!(matches!(non_object, McpError::Protocol(_)));

    let final_state = read_json(&state);
    let actions = final_state["actions"].as_array().unwrap();
    let tools: Vec<&str> = actions
        .iter()
        .map(|a| a["tool"].as_str().unwrap())
        .collect();
    assert_eq!(
        tools,
        vec!["Snapshot", "Click", "Type", "Type:failed", "Type"],
        "server recorded every call in order"
    );
    assert_eq!(actions[0]["arguments"]["use_ui_tree"], json!(true));
    assert_eq!(actions[1]["arguments"]["label"], "通讯录");
    assert_eq!(actions[2]["arguments"]["clear"], json!(true));
}

#[test]
fn windows_backend_helpers_drive_the_mock_server() {
    let dir = temp_dir("mcp_backend");
    let state = dir.join("mcp_state.json");
    std::fs::write(
        &state,
        serde_json::to_string_pretty(&json!({
            "windows": [{
                "app": "微信",
                "title": "微信",
                "elements": [
                    {"id": "e1", "role": "Button", "label": "设置", "bounds": [1, 2, 3, 4], "clickable": true},
                    {"id": "e2", "role": "Button", "label": "消息免打扰", "bounds": [5, 6, 7, 8], "clickable": true},
                    {"id": "e3", "role": "ListItem", "label": "张伟", "bounds": [9, 10, 11, 12], "clickable": true},
                    {"id": "e4", "role": "Static", "label": "备注：张伟-某公司-经理", "bounds": [13, 14, 15, 16], "clickable": false}
                ]
            }],
            "actions": []
        }))
        .unwrap(),
    )
    .unwrap();

    let mut backend =
        WindowsMcpBackend::connect(MOCK_BIN, &mock_args(&state), Duration::from_secs(30)).unwrap();
    assert_eq!(backend.list_tools().unwrap().len(), 10);

    let shot = backend.screenshot().unwrap();
    assert!(shot.exists());
    let bytes = std::fs::read(&shot).unwrap();
    assert!(
        bytes.starts_with(&[0x89, b'P', b'N', b'G']),
        "screenshot must be a real PNG file"
    );

    let snap = backend.snapshot(true).unwrap();
    assert_eq!(snap["windows"][0]["title"], "微信");

    backend.click_label("通讯录").unwrap();
    backend.click_loc(120.5, 240.0).unwrap();
    let out = backend.click_with(10.0, 20.0, "right", 2).unwrap();
    assert!(!out.is_error);
    backend
        .type_text(
            "张伟-某公司-经理",
            &contactpilot::platform::windows::TypeOptions::at_label("备注", true),
        )
        .unwrap();
    backend
        .type_text(
            "hello",
            &contactpilot::platform::windows::TypeOptions::default(),
        )
        .unwrap();
    backend
        .scroll(Some((Some([100.0, 200.0]), None)), "vertical", "down", 3)
        .unwrap();
    backend.move_mouse(1.0, 2.0).unwrap();
    backend.drag((1.0, 2.0), (30.0, 40.0), 0.2).unwrap();
    backend.shortcut("ctrl+f").unwrap();
    backend.wait(0.01).unwrap();
    backend.wait_for("label=发送", Some(1.0)).unwrap();
    backend.switch_app("微信").unwrap();
    backend.launch_app("notepad").unwrap();
    backend.close();

    let st = read_json(&state);
    let actions = st["actions"].as_array().unwrap();
    let tools: Vec<&str> = actions
        .iter()
        .map(|a| a["tool"].as_str().unwrap())
        .collect();
    assert_eq!(tools[0], "Screenshot");
    assert_eq!(tools[1], "Snapshot");
    let click_label = actions
        .iter()
        .find(|a| a["tool"] == "Click" && a["arguments"]["label"] == "通讯录")
        .unwrap();
    assert_eq!(click_label["arguments"]["label"], "通讯录");
    let click_loc = actions
        .iter()
        .find(|a| a["tool"] == "Click" && a["arguments"]["loc"].is_array())
        .unwrap();
    assert_eq!(click_loc["arguments"]["loc"], json!([120.5, 240.0]));
    let right_click = actions
        .iter()
        .find(|a| a["arguments"]["button"] == "right")
        .unwrap();
    assert_eq!(right_click["arguments"]["clicks"], json!(2));
    let typed = actions
        .iter()
        .find(|a| a["tool"] == "Type" && a["arguments"]["label"] == "备注")
        .unwrap();
    assert_eq!(typed["arguments"]["text"], "张伟-某公司-经理");
    assert_eq!(typed["arguments"]["clear"], json!(true));
    let plain_type = actions
        .iter()
        .find(|a| a["tool"] == "Type" && a["arguments"].get("label").is_none())
        .unwrap();
    assert_eq!(plain_type["arguments"]["text"], "hello");
    let scroll = actions.iter().find(|a| a["tool"] == "Scroll").unwrap();
    assert_eq!(scroll["arguments"]["loc"], json!([100.0, 200.0]));
    assert_eq!(scroll["arguments"]["direction"], "down");
    assert_eq!(scroll["arguments"]["wheel_times"], json!(3));
    let drag = actions
        .iter()
        .find(|a| a["tool"] == "Move" && a["arguments"]["drag"] == true)
        .unwrap();
    assert_eq!(drag["arguments"]["from_loc"], json!([1.0, 2.0]));
    assert_eq!(drag["arguments"]["loc"], json!([30.0, 40.0]));
    let shortcut = actions.iter().find(|a| a["tool"] == "Shortcut").unwrap();
    assert_eq!(shortcut["arguments"]["shortcut"], "ctrl+f");
    let app_switch = actions
        .iter()
        .find(|a| a["tool"] == "App" && a["arguments"]["mode"] == "switch")
        .unwrap();
    assert_eq!(app_switch["arguments"]["name"], "微信");
    let app_launch = actions
        .iter()
        .find(|a| a["tool"] == "App" && a["arguments"]["mode"] == "launch")
        .unwrap();
    assert_eq!(app_launch["arguments"]["name"], "notepad");
    let _ = PathBuf::from(&shot);
}

#[test]
fn windows_mcp_screen_capture_feeds_wechat_desktop_parsers() {
    let dir = temp_dir("mcp_screen");
    let state = dir.join("mcp_state.json");
    std::fs::write(
        &state,
        serde_json::to_string_pretty(&json!({
            "windows": [{
                "app": "微信",
                "title": "微信",
                "elements": [
                    {"id": "e1", "role": "ListItem", "label": "张伟", "bounds": [10, 100, 300, 160], "clickable": true},
                    {"id": "e2", "role": "ListItem", "label": "李娜", "bounds": [10, 160, 300, 220], "clickable": true},
                    {"id": "e3", "role": "Button", "label": "通讯录", "bounds": [10, 10, 100, 40], "clickable": true},
                    {"id": "e4", "role": "Button", "label": "新的朋友", "bounds": [10, 40, 100, 70], "clickable": true}
                ]
            }],
            "actions": []
        }))
        .unwrap(),
    )
    .unwrap();
    let backend =
        WindowsMcpBackend::connect(MOCK_BIN, &mock_args(&state), Duration::from_secs(30)).unwrap();
    let mut screen = WindowsMcpScreen::new(backend, "微信", "mock-1.0");
    assert_eq!(screen.app_name(), "微信");
    assert_eq!(screen.app_version(), "mock-1.0");

    // Stub OCR adds a detail-style line that is not in the UI tree.
    struct StubOcr;
    impl OcrEngine for StubOcr {
        fn name(&self) -> &str {
            "stub"
        }
        fn recognize(
            &mut self,
            _image_path: &std::path::Path,
        ) -> Result<contactpilot::ocr::OcrResult, contactpilot::ocr::OcrError> {
            Ok(contactpilot::ocr::OcrResult {
                lines: vec![contactpilot::ocr::OcrLine {
                    text: "备注：张伟-某公司-经理".to_string(),
                    score: 0.98,
                    bbox: None,
                    quad: None,
                }],
                provider: "stub".to_string(),
                elapsed_ms: 0,
            })
        }
    }
    let mut ocr = StubOcr;
    let ctx = screen.capture(&mut ocr).unwrap();
    assert_eq!(ctx.platform, "wechat_desktop");
    assert!(ctx.image_path.as_ref().unwrap().ends_with(".png"));
    assert_eq!(ctx.elements.len(), 4);
    assert!(
        ctx.text_lines
            .contains(&"备注：张伟-某公司-经理".to_string()),
        "OCR lines kept"
    );
    assert!(
        ctx.text_lines.contains(&"张伟".to_string()),
        "UI element labels merged"
    );
    assert!(ctx.text_lines.contains(&"通讯录".to_string()));
    assert_eq!(screen.last_snapshot()["windows"][0]["app"], "微信");

    // WeChat desktop parsers consume the captured context.
    assert_eq!(
        detect_scene(&ctx),
        "contact_detail",
        "a 备注 detail line means we are on the detail screen"
    );
    let entries = parse_list_entries(&ctx);
    let labels: Vec<&str> = entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(
        labels,
        vec!["张伟", "李娜"],
        "list rows come from UIA snapshot elements"
    );
    assert_eq!(
        entries[0].channel,
        contactpilot::platform::ObservationChannel::Uia
    );
    let detail = parse_detail(&ctx).expect("detail profile");
    assert_eq!(detail.remark.value.as_deref(), Some("张伟-某公司-经理"));
    assert_eq!(detail.field_value("name"), Some("张伟"));
}

#[test]
fn windows_backend_from_settings_requires_command() {
    let mut settings = contactpilot::config::Settings::from_env();
    settings.windows_mcp_command = String::new();
    let err = match WindowsMcpBackend::from_settings(&settings) {
        Ok(_) => panic!("from_settings must fail without a configured command"),
        Err(e) => e,
    };
    assert!(matches!(err, McpError::Protocol(_)), "{err}");
    assert!(err.to_string().contains("CONTACTPILOT_WINDOWS_MCP_CMD"));
}


#[test]
fn concurrent_backend_screenshots_use_isolated_directories() {
    let dir = temp_dir("mcp_shots");
    let state_a = dir.join("state_a.json");
    let state_b = dir.join("state_b.json");
    let initial = serde_json::to_string_pretty(&json!({"windows": [], "actions": []})).unwrap();
    std::fs::write(&state_a, &initial).unwrap();
    std::fs::write(&state_b, &initial).unwrap();

    let mut backend_a =
        WindowsMcpBackend::connect(MOCK_BIN, &mock_args(&state_a), Duration::from_secs(30))
            .unwrap();
    let mut backend_b =
        WindowsMcpBackend::connect(MOCK_BIN, &mock_args(&state_b), Duration::from_secs(30))
            .unwrap();
    let shot_a = backend_a.screenshot().unwrap();
    let shot_b = backend_b.screenshot().unwrap();
    assert_ne!(shot_a, shot_b);
    for shot in [&shot_a, &shot_b] {
        let bytes = std::fs::read(shot).unwrap();
        assert!(
            bytes.starts_with(&[0x89, b'P', b'N', b'G']),
            "screenshot must be a real PNG file: {}",
            shot.display()
        );
    }
}
