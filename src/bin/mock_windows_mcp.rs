//! `mock_windows_mcp` — a local MCP stdio server that mimics the tool surface
//! of `CursorTouch/Windows-MCP` (Screenshot / Snapshot / Click / Type / Scroll /
//! Move / Shortcut / Wait / WaitFor / App) backed by a JSON state file.
//!
//! It exists so ContactPilot's MCP client and Windows backends can be tested
//! end-to-end over the real MCP stdio protocol on any OS without a Windows
//! desktop. It is NOT a Windows automation implementation and never touches a
//! real 微信 client.
//!
//! State file layout (created on first write):
//! ```json
//! {
//!   "windows": [{"app": "微信", "title": "微信", "elements": [{"id": "e1", "role": "Button", "label": "通讯录", "bounds": [10, 10, 110, 40]}]}],
//!   "actions": [{"tool": "Click", "arguments": {...}}],
//!   "fail_next_type": false
//! }
//! ```

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ServerHandler, ServiceExt};
use serde_json::{json, Map, Value};

const TINY_PNG_BASE64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn schema(value: Value) -> Arc<Map<String, Value>> {
    Arc::new(value.as_object().expect("schema must be an object").clone())
}

fn tool_defs() -> Vec<Tool> {
    vec![
        Tool::new(
            "Screenshot",
            "Take a screenshot of the current desktop. Returns an image content block.",
            schema(json!({
                "type": "object",
                "properties": {
                    "use_annotation": {"type": "boolean"},
                    "display": {"type": "array", "items": {"type": "integer"}},
                    "region": {"type": "array", "items": {"type": "integer"}},
                    "save_path": {"type": "string"}
                }
            })),
        ),
        Tool::new(
            "Snapshot",
            "Return the accessibility tree / UI elements of the current screen.",
            schema(json!({
                "type": "object",
                "properties": {
                    "use_vision": {"type": "boolean"},
                    "use_dom": {"type": "boolean"},
                    "use_annotation": {"type": "boolean"},
                    "use_ui_tree": {"type": "boolean"},
                    "display": {"type": "array", "items": {"type": "integer"}},
                    "region": {"type": "array", "items": {"type": "integer"}},
                    "save_path": {"type": "string"},
                    "max_tree_elements": {"type": "integer"},
                    "ocr": {"type": "boolean"},
                    "ocr_language": {"type": "string"},
                    "ocr_boxes": {"type": "boolean"}
                }
            })),
        ),
        Tool::new(
            "Click",
            "Click on a UI element by loc or label.",
            schema(json!({
                "type": "object",
                "properties": {
                    "loc": {"type": "array", "items": {"type": "number"}},
                    "label": {"type": "string"},
                    "button": {"type": "string", "enum": ["left", "right", "middle"]},
                    "clicks": {"type": "integer"}
                }
            })),
        ),
        Tool::new(
            "Type",
            "Type text into an input element.",
            schema(json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "loc": {"type": "array", "items": {"type": "number"}},
                    "label": {"type": "string"},
                    "clear": {"type": "boolean"},
                    "caret_position": {"type": "string", "enum": ["idle", "start", "end"]},
                    "press_enter": {"type": "boolean"}
                },
                "required": ["text"]
            })),
        ),
        Tool::new(
            "Scroll",
            "Scroll vertically or horizontally.",
            schema(json!({
                "type": "object",
                "properties": {
                    "loc": {"type": "array", "items": {"type": "number"}},
                    "label": {"type": "string"},
                    "type": {"type": "string", "enum": ["vertical", "horizontal"]},
                    "direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                    "wheel_times": {"type": "integer"}
                }
            })),
        ),
        Tool::new(
            "Move",
            "Move the mouse, optionally dragging.",
            schema(json!({
                "type": "object",
                "properties": {
                    "loc": {"type": "array", "items": {"type": "number"}},
                    "label": {"type": "string"},
                    "drag": {"type": "boolean"},
                    "from_loc": {"type": "array", "items": {"type": "number"}},
                    "duration": {"type": "number"}
                }
            })),
        ),
        Tool::new(
            "Shortcut",
            "Press a keyboard shortcut such as ctrl+f.",
            schema(json!({
                "type": "object",
                "properties": {"shortcut": {"type": "string"}},
                "required": ["shortcut"]
            })),
        ),
        Tool::new(
            "Wait",
            "Wait for a number of seconds.",
            schema(json!({
                "type": "object",
                "properties": {"duration": {"type": "number"}},
                "required": ["duration"]
            })),
        ),
        Tool::new(
            "WaitFor",
            "Wait until a UI condition is met.",
            schema(json!({
                "type": "object",
                "properties": {
                    "condition": {"type": "string"},
                    "label": {"type": "string"},
                    "text": {"type": "string"},
                    "timeout": {"type": "number"}
                }
            })),
        ),
        Tool::new(
            "App",
            "Launch, resize or switch applications.",
            schema(json!({
                "type": "object",
                "properties": {
                    "mode": {"type": "string", "enum": ["launch", "launch_executable", "resize", "switch"]},
                    "name": {"type": "string"}
                },
                "required": ["mode"]
            })),
        ),
    ]
}

struct MockWindowsMcp {
    state_path: PathBuf,
}

impl MockWindowsMcp {
    fn load_state(&self) -> Value {
        match std::fs::read_to_string(&self.state_path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| default_state()),
            Err(_) => default_state(),
        }
    }

    fn save_state(&self, state: &Value) {
        if let Some(parent) = self.state_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        if let Ok(raw) = serde_json::to_string_pretty(state) {
            let _ = std::fs::write(&self.state_path, raw);
        }
    }

    fn handle_call(&self, request: &CallToolRequestParams) -> CallToolResult {
        let tool = request.name.to_string();
        let args: Map<String, Value> = request.arguments.clone().unwrap_or_default();
        let mut state = self.load_state();

        if tool == "Snapshot" {
            let snapshot = json!({
                "ok": true,
                "windows": state.get("windows").cloned().unwrap_or(json!([])),
            });
            record_action(&mut state, &tool, &args);
            self.save_state(&state);
            return CallToolResult::success(vec![ContentBlock::text(snapshot.to_string())]);
        }

        if tool == "Screenshot" {
            let png_bytes: Vec<u8> = state
                .get("screenshot_path")
                .and_then(|v| v.as_str())
                .and_then(|p| std::fs::read(p).ok())
                .unwrap_or_else(|| {
                    base64::engine::general_purpose::STANDARD
                        .decode(TINY_PNG_BASE64)
                        .unwrap_or_default()
                });
            if let Some(save_path) = args.get("save_path").and_then(|v| v.as_str()) {
                let _ = std::fs::write(save_path, &png_bytes);
            }
            record_action(&mut state, &tool, &args);
            self.save_state(&state);
            let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
            let mut result = CallToolResult::success(vec![
                ContentBlock::text(
                    json!({"ok": true, "format": "png", "bytes": png_bytes.len()}).to_string(),
                ),
                ContentBlock::image(b64, "image/png"),
            ]);
            result.structured_content = Some(json!({"ok": true, "bytes": png_bytes.len()}));
            return result;
        }

        if tool == "Type"
            && state
                .get("fail_next_type")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        {
            state["fail_next_type"] = json!(false);
            record_action(&mut state, "Type:failed", &args);
            self.save_state(&state);
            return CallToolResult::error(vec![ContentBlock::text(
                "mock injected failure for Type (fail_next_type was true)",
            )]);
        }

        if let Some(err) = validate(&tool, &args) {
            return CallToolResult::error(vec![ContentBlock::text(err)]);
        }

        record_action(&mut state, &tool, &args);
        self.save_state(&state);
        CallToolResult::success(vec![ContentBlock::text(
            json!({"ok": true, "tool": tool}).to_string(),
        )])
    }
}

fn record_action(state: &mut Value, tool: &str, args: &Map<String, Value>) {
    if !state.get("actions").map(|a| a.is_array()).unwrap_or(false) {
        state["actions"] = json!([]);
    }
    if let Some(actions) = state["actions"].as_array_mut() {
        actions.push(json!({"tool": tool, "arguments": Value::Object(args.clone())}));
    }
}

fn default_state() -> Value {
    json!({
        "windows": [],
        "actions": [],
        "fail_next_type": false
    })
}

fn validate(tool: &str, args: &Map<String, Value>) -> Option<String> {
    let is_loc = |v: &Value| {
        v.as_array()
            .map(|a| a.len() == 2 && a.iter().all(|x| x.is_number()))
            .unwrap_or(false)
    };
    let has_target = |args: &Map<String, Value>| {
        args.get("loc").map(is_loc).unwrap_or(false)
            || args.get("label").and_then(|v| v.as_str()).is_some()
    };
    match tool {
        "Click" => {
            if !has_target(args) {
                return Some("Click requires `loc: [x, y]` or `label`".into());
            }
            if let Some(btn) = args.get("button").and_then(|v| v.as_str()) {
                if !["left", "right", "middle"].contains(&btn) {
                    return Some(format!("invalid Click button `{btn}`"));
                }
            }
            None
        }
        "Type" => {
            if args.get("text").and_then(|v| v.as_str()).is_none() {
                return Some("Type requires `text`".into());
            }
            if let Some(loc) = args.get("loc") {
                if !is_loc(loc) {
                    return Some("Type `loc` must be [x, y]".into());
                }
            }
            if let Some(cp) = args.get("caret_position").and_then(|v| v.as_str()) {
                if !["idle", "start", "end"].contains(&cp) {
                    return Some(format!("invalid caret_position `{cp}`"));
                }
            }
            None
        }
        "Scroll" => {
            if !has_target(args) {
                return Some("Scroll requires `loc` or `label`".into());
            }
            match args.get("direction").and_then(|v| v.as_str()) {
                Some("up") | Some("down") | Some("left") | Some("right") | None => {}
                Some(other) => return Some(format!("invalid Scroll direction `{other}`")),
            }
            None
        }
        "Move" => {
            if !has_target(args) {
                return Some("Move requires `loc` or `label`".into());
            }
            None
        }
        "Shortcut" => {
            if args.get("shortcut").and_then(|v| v.as_str()).is_none() {
                return Some("Shortcut requires `shortcut`".into());
            }
            None
        }
        "Wait" => {
            if args.get("duration").and_then(|v| v.as_f64()).is_none() {
                return Some("Wait requires numeric `duration`".into());
            }
            None
        }
        "WaitFor" | "Screenshot" | "Snapshot" => None,
        "App" => match args.get("mode").and_then(|v| v.as_str()) {
            Some(m) if ["launch", "launch_executable", "resize", "switch"].contains(&m) => None,
            _ => Some("App requires `mode` in launch|launch_executable|resize|switch".into()),
        },
        other => Some(format!("unknown tool `{other}`")),
    }
}

impl ServerHandler for MockWindowsMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("mock-windows-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Local MCP test double for CursorTouch/Windows-MCP. Tool names and argument shapes mirror the real server; calls are recorded into a JSON state file instead of touching a desktop.",
            )
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        std::future::ready(Ok(ListToolsResult::with_all_items(tool_defs())))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + Send + '_ {
        let result = self.handle_call(&request);
        std::future::ready(Ok(CallToolResponse::Complete(result)))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let mut state_path: Option<PathBuf> = None;
    let mut i = 1;
    while i < argv.len() {
        if argv[i] == "--state" && i + 1 < argv.len() {
            state_path = Some(PathBuf::from(&argv[i + 1]));
            i += 2;
            continue;
        }
        i += 1;
    }
    let state_path = state_path
        .or_else(|| std::env::var_os("MOCK_WINDOWS_MCP_STATE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("mock_windows_mcp_state.json"));

    let server = MockWindowsMcp { state_path };
    match server.serve(rmcp::transport::stdio()).await {
        Ok(running) => {
            if let Err(e) = running.waiting().await {
                eprintln!("mock_windows_mcp: server loop ended with error: {e}");
            }
        }
        Err(e) => {
            eprintln!("mock_windows_mcp: failed to serve stdio: {e}");
            std::process::exit(1);
        }
    }
}
