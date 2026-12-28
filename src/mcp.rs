//! Synchronous MCP (Model Context Protocol) stdio client built on the official
//! Rust SDK `rmcp` (Apache-2.0).
//!
//! A single background Tokio runtime drives a child-process MCP server such as
//! `CursorTouch/Windows-MCP` (or the bundled `mock_windows_mcp` test server).
//! The rest of ContactPilot stays synchronous.

use std::time::Duration;

use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rmcp::ServiceExt;
use serde_json::{json, Value};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("mcp io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("mcp protocol error: {0}")]
    Protocol(String),
    #[error("mcp tool `{tool}` reported an error: {message}")]
    ToolError { tool: String, message: String },
    #[error("mcp client is not connected")]
    NotConnected,
    #[error("mcp call timed out after {0:?}")]
    Timeout(Duration),
}

pub type McpResult<T> = Result<T, McpError>;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone)]
pub struct ToolCallOutput {
    pub tool: String,
    pub text: String,
    pub images: Vec<String>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl ToolCallOutput {
    pub fn from_result(tool: &str, result: CallToolResult) -> Self {
        let mut texts = Vec::new();
        let mut images = Vec::new();
        for block in &result.content {
            match block {
                ContentBlock::Text(t) => texts.push(t.text.clone()),
                ContentBlock::Image(img) => images.push(img.data.clone()),
                _ => {}
            }
        }
        Self {
            tool: tool.to_string(),
            text: texts.join("\n"),
            images,
            structured: result.structured_content.clone(),
            is_error: result.is_error.unwrap_or(false),
        }
    }

    /// Parse the textual payload as JSON (falling back to structured content).
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str::<Value>(&self.text)
            .ok()
            .or_else(|| self.structured.clone())
    }

    /// Convert an MCP tool-level error into `Err`.
    pub fn into_ok(self) -> McpResult<Self> {
        if self.is_error {
            Err(McpError::ToolError {
                tool: self.tool.clone(),
                message: self.text.clone(),
            })
        } else {
            Ok(self)
        }
    }
}

pub struct McpStdioClient {
    runtime: tokio::runtime::Runtime,
    client: Option<RunningService<RoleClient, ()>>,
    timeout: Duration,
    label: String,
}

impl McpStdioClient {
    /// Spawn `command args...` as an MCP server over stdio and run the
    /// initialize handshake.
    pub fn connect(command: &str, args: &[String], timeout: Duration) -> McpResult<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| McpError::Protocol(format!("failed to start tokio runtime: {e}")))?;
        let command_owned = command.to_string();
        let args_owned: Vec<String> = args.to_vec();
        let client = runtime.block_on(async move {
            let transport = TokioChildProcess::new(
                tokio::process::Command::new(&command_owned).configure(|cmd| {
                    for arg in &args_owned {
                        cmd.arg(arg);
                    }
                }),
            )?;
            match tokio::time::timeout(timeout, ().serve(transport)).await {
                Ok(Ok(client)) => Ok(client),
                Ok(Err(e)) => Err(McpError::Protocol(format!("mcp initialize failed: {e}"))),
                Err(_) => Err(McpError::Timeout(timeout)),
            }
        })?;
        Ok(Self {
            runtime,
            client: Some(client),
            timeout,
            label: format!("{} {}", command, args.join(" ")).trim().to_string(),
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn list_tools(&self) -> McpResult<Vec<ToolDescriptor>> {
        let client = self.client.as_ref().ok_or(McpError::NotConnected)?;
        let tools = self
            .runtime
            .block_on(async { tokio::time::timeout(self.timeout, client.list_all_tools()).await })
            .map_err(|_| McpError::Timeout(self.timeout))?
            .map_err(|e| McpError::Protocol(format!("list_tools failed: {e}")))?;
        Ok(tools
            .into_iter()
            .map(|t| ToolDescriptor {
                name: t.name.to_string(),
                description: t.description.map(|d| d.to_string()).unwrap_or_default(),
                input_schema: Value::Object((*t.input_schema).clone()),
            })
            .collect())
    }

    pub fn call_tool(&self, tool: &str, arguments: Value) -> McpResult<ToolCallOutput> {
        let client = self.client.as_ref().ok_or(McpError::NotConnected)?;
        let args = match arguments {
            Value::Object(map) => map,
            Value::Null => serde_json::Map::new(),
            other => {
                return Err(McpError::Protocol(format!(
                    "tool arguments must be a JSON object, got {other}"
                )))
            }
        };
        let params = CallToolRequestParams::new(tool.to_string()).with_arguments(args);
        let result = self
            .runtime
            .block_on(async { tokio::time::timeout(self.timeout, client.call_tool(params)).await })
            .map_err(|_| McpError::Timeout(self.timeout))?
            .map_err(|e| McpError::Protocol(format!("call_tool `{tool}` failed: {e}")))?;
        Ok(ToolCallOutput::from_result(tool, result))
    }

    pub fn close(&mut self) {
        if let Some(client) = self.client.take() {
            let _ = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(3), client.cancel()).await
            });
        }
    }
}

impl Drop for McpStdioClient {
    fn drop(&mut self) {
        self.close();
    }
}

/// JSON helpers for building tool arguments in Windows-MCP's exact shape.
pub fn jobj(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = serde_json::Map::new();
    for (k, v) in pairs {
        if !v.is_null() {
            map.insert(k.to_string(), v);
        }
    }
    Value::Object(map)
}

/// Convenience: `[x, y]` location argument.
pub fn loc(x: f64, y: f64) -> Value {
    json!([x, y])
}
