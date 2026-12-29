//! Windows Computer Use backend over MCP (designed for
//! `CursorTouch/Windows-MCP`, tool names and argument shapes verified against
//! its source on 2026-12-27).
//!
//! Every call goes through [`crate::mcp::McpStdioClient`]; tool arguments use
//! Windows-MCP's exact parameter names (`loc`, `label`, `button`, `clicks`,
//! `text`, `clear`, `caret_position`, `press_enter`, `type`, `direction`,
//! `wheel_times`, `shortcut`, `duration`, `mode`, `name`).

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::config::Settings;
use crate::mcp::{jobj, loc, McpError, McpResult, McpStdioClient, ToolCallOutput, ToolDescriptor};
use crate::models::SourceType;
use crate::ocr::{OcrEngine, OcrResult};
use crate::platform::{PlatformError, ScreenContext, UiElement};

#[derive(Debug, Clone, Default)]
pub struct TypeOptions {
    pub loc: Option<[f64; 2]>,
    pub label: Option<String>,
    pub clear: bool,
    pub caret_position: Option<String>,
    pub press_enter: bool,
}

impl TypeOptions {
    pub fn at_label(label: &str, clear: bool) -> Self {
        Self {
            label: Some(label.to_string()),
            clear,
            ..Default::default()
        }
    }
}

pub struct WindowsMcpBackend {
    client: McpStdioClient,
    screenshot_dir: PathBuf,
    screenshot_seq: u64,
}

impl WindowsMcpBackend {
    pub fn connect(command: &str, args: &[String], timeout: Duration) -> McpResult<Self> {
        let client = McpStdioClient::connect(command, args, timeout)?;
        // Each backend gets a private directory. A shared predictable folder
        // plus a per-instance sequence reset to 1 lets concurrent backends
        // overwrite each other's shot_00001.png and read half-written files.
        let screenshot_dir = std::env::temp_dir()
            .join("contactpilot_screenshots")
            .join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(&screenshot_dir).map_err(|e| {
            McpError::Protocol(format!("failed to create screenshot directory: {e}"))
        })?;
        Ok(Self {
            client,
            screenshot_dir,
            screenshot_seq: 0,
        })
    }

    /// Build a backend from `CONTACTPILOT_WINDOWS_MCP_CMD` / `_ARGS`
    /// (for example `uvx windows-mcp` on Windows).
    pub fn from_settings(settings: &Settings) -> McpResult<Self> {
        if settings.windows_mcp_command.is_empty() {
            return Err(McpError::Protocol(
                "CONTACTPILOT_WINDOWS_MCP_CMD is not set; configure the Windows-MCP launch command first".into(),
            ));
        }
        Self::connect(
            &settings.windows_mcp_command,
            &settings.windows_mcp_args,
            Duration::from_secs(60),
        )
    }

    pub fn list_tools(&self) -> McpResult<Vec<ToolDescriptor>> {
        self.client.list_tools()
    }

    pub fn close(&mut self) {
        self.client.close();
    }

    /// Take a screenshot, persist the PNG locally and return its path.
    pub fn screenshot(&mut self) -> McpResult<PathBuf> {
        self.screenshot_seq += 1;
        let path = self
            .screenshot_dir
            .join(format!("shot_{:05}.png", self.screenshot_seq));
        let args = jobj(vec![("save_path", json!(path.display().to_string()))]);
        let output = self.client.call_tool("Screenshot", args)?.into_ok()?;
        if let Some(b64) = output.images.first() {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| {
                    McpError::Protocol(format!("invalid base64 image from Screenshot: {e}"))
                })?;
            std::fs::create_dir_all(&self.screenshot_dir)?;
            std::fs::write(&path, &bytes)?;
            return Ok(path);
        }
        if path.exists() {
            return Ok(path);
        }
        Err(McpError::Protocol(
            "Screenshot returned neither image content nor a saved file".into(),
        ))
    }

    /// Structured UI snapshot (accessibility tree). `with_ocr` lets the
    /// Windows-MCP server attach OCR text when it supports it.
    pub fn snapshot(&self, with_ocr: bool) -> McpResult<Value> {
        let args = jobj(vec![
            ("use_vision", json!(false)),
            ("use_ui_tree", json!(true)),
            ("ocr", json!(with_ocr)),
        ]);
        let output = self.client.call_tool("Snapshot", args)?.into_ok()?;
        Ok(output.json().unwrap_or_else(|| json!({"raw": output.text})))
    }

    pub fn click_loc(&self, x: f64, y: f64) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![
            ("loc", loc(x, y)),
            ("button", json!("left")),
            ("clicks", json!(1)),
        ]);
        self.client.call_tool("Click", args)?.into_ok()
    }

    pub fn click_label(&self, label: &str) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("label", json!(label))]);
        self.client.call_tool("Click", args)?.into_ok()
    }

    pub fn click_with(
        &self,
        x: f64,
        y: f64,
        button: &str,
        clicks: u32,
    ) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![
            ("loc", loc(x, y)),
            ("button", json!(button)),
            ("clicks", json!(clicks)),
        ]);
        self.client.call_tool("Click", args)?.into_ok()
    }

    pub fn type_text(&self, text: &str, options: &TypeOptions) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![
            ("text", json!(text)),
            (
                "loc",
                options.loc.map(|l| loc(l[0], l[1])).unwrap_or(Value::Null),
            ),
            (
                "label",
                options
                    .label
                    .as_ref()
                    .map(|l| json!(l))
                    .unwrap_or(Value::Null),
            ),
            ("clear", json!(options.clear)),
            (
                "caret_position",
                options
                    .caret_position
                    .as_ref()
                    .map(|c| json!(c))
                    .unwrap_or(Value::Null),
            ),
            ("press_enter", json!(options.press_enter)),
        ]);
        self.client.call_tool("Type", args)?.into_ok()
    }

    pub fn scroll(
        &self,
        target: Option<(Option<[f64; 2]>, Option<&str>)>,
        scroll_type: &str,
        direction: &str,
        wheel_times: u32,
    ) -> McpResult<ToolCallOutput> {
        let (loc_value, label_value) = match target {
            Some((Some(l), _)) => (loc(l[0], l[1]), Value::Null),
            Some((_, Some(lb))) => (Value::Null, json!(lb)),
            _ => (Value::Null, Value::Null),
        };
        let args = jobj(vec![
            ("loc", loc_value),
            ("label", label_value),
            ("type", json!(scroll_type)),
            ("direction", json!(direction)),
            ("wheel_times", json!(wheel_times)),
        ]);
        self.client.call_tool("Scroll", args)?.into_ok()
    }

    pub fn move_mouse(&self, x: f64, y: f64) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("loc", loc(x, y))]);
        self.client.call_tool("Move", args)?.into_ok()
    }

    pub fn drag(
        &self,
        from: (f64, f64),
        to: (f64, f64),
        duration: f64,
    ) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![
            ("from_loc", loc(from.0, from.1)),
            ("loc", loc(to.0, to.1)),
            ("drag", json!(true)),
            ("duration", json!(duration)),
        ]);
        self.client.call_tool("Move", args)?.into_ok()
    }

    pub fn shortcut(&self, shortcut: &str) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("shortcut", json!(shortcut))]);
        self.client.call_tool("Shortcut", args)?.into_ok()
    }

    pub fn wait(&self, duration_secs: f64) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("duration", json!(duration_secs))]);
        self.client.call_tool("Wait", args)?.into_ok()
    }

    pub fn wait_for(&self, condition: &str, timeout: Option<f64>) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![
            ("condition", json!(condition)),
            ("timeout", timeout.map(|t| json!(t)).unwrap_or(Value::Null)),
        ]);
        self.client.call_tool("WaitFor", args)?.into_ok()
    }

    pub fn switch_app(&self, name: &str) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("mode", json!("switch")), ("name", json!(name))]);
        self.client.call_tool("App", args)?.into_ok()
    }

    pub fn launch_app(&self, name: &str) -> McpResult<ToolCallOutput> {
        let args = jobj(vec![("mode", json!("launch")), ("name", json!(name))]);
        self.client.call_tool("App", args)?.into_ok()
    }
}

/// Convert a Windows-MCP Snapshot JSON payload into [`UiElement`]s.
/// Recognises the `{"windows":[{"app","title","elements":[...]}]}` shape used by
/// the bundled mock server and by ContactPilot's documented snapshot contract.
pub fn elements_from_snapshot(snapshot: &Value) -> Vec<UiElement> {
    let mut out = Vec::new();
    let Some(windows) = snapshot.get("windows").and_then(|w| w.as_array()) else {
        return out;
    };
    for window in windows {
        let app = window.get("app").and_then(|v| v.as_str()).unwrap_or("");
        let title = window.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let Some(elements) = window.get("elements").and_then(|e| e.as_array()) else {
            continue;
        };
        for element in elements {
            let bounds = element
                .get("bounds")
                .and_then(|b| b.as_array())
                .and_then(|arr| {
                    if arr.len() == 4 {
                        Some([
                            arr[0].as_f64().unwrap_or(0.0) as f32,
                            arr[1].as_f64().unwrap_or(0.0) as f32,
                            arr[2].as_f64().unwrap_or(0.0) as f32,
                            arr[3].as_f64().unwrap_or(0.0) as f32,
                        ])
                    } else {
                        None
                    }
                });
            let text = element
                .get("text")
                .and_then(|v| v.as_str())
                .or_else(|| element.get("value").and_then(|v| v.as_str()))
                .map(|s| s.to_string());
            out.push(UiElement {
                id: element
                    .get("id")
                    .or_else(|| element.get("runtime_id"))
                    .and_then(|v| {
                        v.as_str()
                            .map(|s| s.to_string())
                            .or_else(|| v.as_i64().map(|n| n.to_string()))
                    })
                    .unwrap_or_default(),
                label: element
                    .get("label")
                    .or_else(|| element.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                role: element
                    .get("role")
                    .or_else(|| element.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                bounds,
                clickable: element
                    .get("clickable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                text,
            });
        }
        let _ = (app, title);
    }
    out
}

/// [`crate::platform::wechat_desktop::ScreenSource`] backed by Windows-MCP:
/// Screenshot → OCR, Snapshot → UI elements.
pub struct WindowsMcpScreen {
    pub backend: WindowsMcpBackend,
    pub app_name: String,
    pub app_version: String,
    last_snapshot: Value,
}

impl WindowsMcpScreen {
    pub fn new(backend: WindowsMcpBackend, app_name: &str, app_version: &str) -> Self {
        Self {
            backend,
            app_name: app_name.to_string(),
            app_version: app_version.to_string(),
            last_snapshot: Value::Null,
        }
    }

    pub fn last_snapshot(&self) -> &Value {
        &self.last_snapshot
    }
}

impl crate::platform::wechat_desktop::ScreenSource for WindowsMcpScreen {
    fn capture(&mut self, ocr: &mut dyn OcrEngine) -> Result<ScreenContext, PlatformError> {
        let path = self.backend.screenshot()?;
        let snapshot = self.backend.snapshot(false)?;
        let elements = elements_from_snapshot(&snapshot);
        let ocr_result: OcrResult = ocr.recognize(&path)?;
        let mut lines: Vec<String> = ocr_result.texts();
        for element in &elements {
            let label = element
                .text
                .clone()
                .unwrap_or_else(|| element.label.clone());
            if !label.trim().is_empty() && !lines.iter().any(|l| l == &label) {
                lines.push(label);
            }
        }
        self.last_snapshot = snapshot;
        Ok(ScreenContext {
            platform: "wechat_desktop".to_string(),
            scene: "unknown".to_string(),
            title: None,
            text_lines: lines,
            image_path: Some(path.display().to_string()),
            elements,
        })
    }

    fn app_version(&self) -> String {
        self.app_version.clone()
    }

    fn app_name(&self) -> String {
        self.app_name.clone()
    }
}

/// Helper to build an `SourceType` for platform-observed values.
pub fn observed_source() -> SourceType {
    SourceType::Platform
}
