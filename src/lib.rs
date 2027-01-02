//! ContactPilot — open-source AI contact management & Computer Use automation.
//!
//! The whole project is implemented in **Rust** (library + CLI):
//!
//! * [`models`] / [`storage`] — contact profile with provenance, SQLite storage
//! * [`dedupe`] — read-only duplicate contact detection and merge preview
//! * [`extract`] / [`tagging`] / [`remark`] — deterministic contact intelligence
//! * [`llm`] — optional OpenAI-compatible LLM client (candidates only)
//! * [`ocr`] — OCR abstraction with `rapidocr-core` (pure Rust + ONNX Runtime)
//! * [`mcp`] — MCP stdio client over `rmcp` (Windows-MCP compatible)
//! * [`platform`] — Windows-MCP / ADB / WeChat adapters / simulated platform
//! * [`permissions`] — capability registry with UNKNOWN-by-default safety gate
//! * [`planner`] / [`engine`] — natural-language task planner and two-step
//!   (preview → approve → execute → verify → audit) task engine
//! * [`synth`] — synthetic UI page generator (test fixtures)

pub mod config;
pub mod dedupe;
pub mod demo;
pub mod engine;
pub mod extract;
pub mod llm;
pub mod mcp;
pub mod models;
pub mod ocr;
pub mod permissions;
pub mod planner;
pub mod platform;
pub mod remark;
pub mod storage;
pub mod synth;
pub mod tagging;
pub mod vcard;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
