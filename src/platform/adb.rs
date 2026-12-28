//! ADB (Android Debug Bridge) client for WeChat Android automation.
//!
//! Talks to the standard Google `adb` binary via `std::process::Command`
//! (`exec-out screencap -p`, `shell uiautomator dump` + `exec-out cat`,
//! `shell input tap|swipe|text|keyevent`). UI hierarchy XML is parsed with
//! `roxmltree`.

use std::path::{Path, PathBuf};
use std::process::Command;

use roxmltree::Document;
use serde::{Deserialize, Serialize};

use crate::platform::PlatformError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    #[serde(default)]
    pub model: String,
}

/// One node from a UIAutomator XML dump.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct UiNode {
    pub text: String,
    pub resource_id: String,
    pub class: String,
    pub content_desc: String,
    pub package: String,
    /// `[x0, y0, x1, y1]`
    pub bounds: [i32; 4],
    pub clickable: bool,
    pub scrollable: bool,
}

impl UiNode {
    pub fn display_text(&self) -> Option<&str> {
        let t = self.text.trim();
        if !t.is_empty() {
            return Some(t);
        }
        let d = self.content_desc.trim();
        if !d.is_empty() {
            return Some(d);
        }
        None
    }

    pub fn center(&self) -> [i32; 2] {
        [
            (self.bounds[0] + self.bounds[2]) / 2,
            (self.bounds[1] + self.bounds[3]) / 2,
        ]
    }
}

pub struct AdbClient {
    adb_path: String,
    serial: Option<String>,
}

impl AdbClient {
    pub fn new(adb_path: impl Into<String>, serial: Option<String>) -> Self {
        Self {
            adb_path: adb_path.into(),
            serial,
        }
    }

    /// `CONTACTPILOT_ADB_PATH` (default `adb`) and `CONTACTPILOT_ADB_SERIAL`.
    pub fn from_env() -> Self {
        let path = std::env::var("CONTACTPILOT_ADB_PATH").unwrap_or_else(|_| "adb".to_string());
        let serial = std::env::var("CONTACTPILOT_ADB_SERIAL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Self::new(path, serial)
    }

    fn run_raw(&self, args: &[&str]) -> Result<Vec<u8>, PlatformError> {
        let mut cmd = Command::new(&self.adb_path);
        if let Some(serial) = &self.serial {
            cmd.arg("-s").arg(serial);
        }
        cmd.args(args);
        let output = cmd.output().map_err(|e| {
            PlatformError::Message(format!(
                "failed to run `{}` (is adb installed and on PATH?): {e}",
                self.adb_path
            ))
        })?;
        if !output.status.success() {
            return Err(PlatformError::Message(format!(
                "adb {:?} failed ({}): {}",
                args,
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    }

    fn run_text(&self, args: &[&str]) -> Result<String, PlatformError> {
        let out = self.run_raw(args)?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    pub fn devices(&self) -> Result<Vec<AdbDevice>, PlatformError> {
        let text = self.run_text(&["devices", "-l"])?;
        let mut devices = Vec::new();
        for line in text.lines().skip(1) {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(serial) = parts.next() else { continue };
            let Some(state) = parts.next() else { continue };
            let model = parts
                .find_map(|p| p.strip_prefix("model:").map(|m| m.to_string()))
                .unwrap_or_default();
            devices.push(AdbDevice {
                serial: serial.to_string(),
                state: state.to_string(),
                model,
            });
        }
        Ok(devices)
    }

    /// `adb exec-out screencap -p` written to `out_path`.
    pub fn screencap(&self, out_path: &Path) -> Result<PathBuf, PlatformError> {
        let bytes = self.run_raw(&["exec-out", "screencap", "-p"])?;
        if bytes.is_empty() {
            return Err(PlatformError::Message(
                "adb screencap returned no data".into(),
            ));
        }
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(out_path, &bytes)?;
        Ok(out_path.to_path_buf())
    }

    /// Dump the current UI hierarchy XML (`uiautomator dump` + `cat`).
    pub fn dump_ui(&self) -> Result<String, PlatformError> {
        let remote = "/sdcard/contactpilot_ui.xml";
        let dump_out = self.run_text(&["shell", "uiautomator", "dump", remote])?;
        if dump_out.contains("ERROR") || dump_out.contains("Exception") {
            return Err(PlatformError::Message(format!(
                "uiautomator dump failed: {}",
                dump_out.trim()
            )));
        }
        let xml = self.run_text(&["exec-out", "cat", remote])?;
        if !xml.trim_start().starts_with("<?xml") && !xml.trim_start().starts_with("<hierarchy") {
            return Err(PlatformError::Message(format!(
                "unexpected uiautomator dump output: {}",
                xml.chars().take(120).collect::<String>()
            )));
        }
        Ok(xml)
    }

    pub fn tap(&self, x: i32, y: i32) -> Result<(), PlatformError> {
        self.run_raw(&["shell", "input", "tap", &x.to_string(), &y.to_string()])?;
        Ok(())
    }

    pub fn swipe(
        &self,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u32,
    ) -> Result<(), PlatformError> {
        self.run_raw(&[
            "shell",
            "input",
            "swipe",
            &x1.to_string(),
            &y1.to_string(),
            &x2.to_string(),
            &y2.to_string(),
            &duration_ms.to_string(),
        ])?;
        Ok(())
    }

    pub fn input_text(&self, text: &str) -> Result<(), PlatformError> {
        // `input text` interprets %s as a space and does not accept raw spaces.
        let escaped = text.replace(' ', "%s");
        self.run_raw(&["shell", "input", "text", &escaped])?;
        Ok(())
    }

    pub fn keyevent(&self, keycode: &str) -> Result<(), PlatformError> {
        self.run_raw(&["shell", "input", "keyevent", keycode])?;
        Ok(())
    }

    /// Best-effort: check whether WeChat (`com.tencent.mm`) is installed.
    pub fn is_wechat_installed(&self) -> Result<bool, PlatformError> {
        let text = self.run_text(&["shell", "pm", "list", "packages", "com.tencent.mm"])?;
        Ok(text.contains("package:com.tencent.mm"))
    }
}

/// Parse a UIAutomator XML dump into a flat list of nodes.
pub fn parse_ui_xml(xml: &str) -> Result<Vec<UiNode>, PlatformError> {
    let doc = Document::parse(xml)
        .map_err(|e| PlatformError::Message(format!("invalid uiautomator xml: {e}")))?;
    let mut nodes = Vec::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("node")) {
        let attr = |name: &str| node.attribute(name).unwrap_or("").to_string();
        let bounds = parse_bounds(&attr("bounds")).unwrap_or([0, 0, 0, 0]);
        nodes.push(UiNode {
            text: attr("text"),
            resource_id: attr("resource-id"),
            class: attr("class"),
            content_desc: attr("content-desc"),
            package: attr("package"),
            bounds,
            clickable: attr("clickable") == "true",
            scrollable: attr("scrollable") == "true",
        });
    }
    Ok(nodes)
}

/// Parse `[x1,y1][x2,y2]` into `[x1, y1, x2, y2]`.
pub fn parse_bounds(raw: &str) -> Option<[i32; 4]> {
    let cleaned = raw.trim().replace("][", ",");
    let inner = cleaned.trim_start_matches('[').trim_end_matches(']');
    let nums: Vec<i32> = inner
        .split(',')
        .filter_map(|s| s.trim().parse::<i32>().ok())
        .collect();
    if nums.len() == 4 {
        Some([nums[0], nums[1], nums[2], nums[3]])
    } else {
        None
    }
}
