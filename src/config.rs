//! Runtime configuration loaded from environment variables (no secrets in repo).

use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Settings {
    /// SQLAlchemy-style URL kept for familiarity: `sqlite://path`, `sqlite::memory:` or a plain path.
    pub db_url: String,
    pub llm_base_url: String,
    pub llm_api_key: String,
    pub llm_model: String,
    pub llm_timeout_secs: f64,
    pub max_retries: u32,
    pub windows_mcp_command: String,
    pub windows_mcp_args: Vec<String>,
    pub models_dir: PathBuf,
    pub sim_state_path: PathBuf,
}

impl Settings {
    pub fn from_env() -> Self {
        let db_path =
            env::var("CONTACTPILOT_DB_PATH").unwrap_or_else(|_| "./contactpilot.db".to_string());
        let db_url = env::var("CONTACTPILOT_DB_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| format!("sqlite://{db_path}"));
        let args_raw = env::var("CONTACTPILOT_WINDOWS_MCP_ARGS").unwrap_or_default();
        let windows_mcp_args = args_raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let max_retries = env::var("CONTACTPILOT_MAX_RETRIES")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(2);
        let models_dir = env::var("CONTACTPILOT_MODELS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./models"));
        let sim_state_path = env::var("CONTACTPILOT_SIM_STATE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("./contactpilot.sim.json"));
        Self {
            db_url,
            llm_base_url: env::var("CONTACTPILOT_LLM_BASE_URL")
                .unwrap_or_default()
                .trim()
                .to_string(),
            llm_api_key: env::var("CONTACTPILOT_LLM_API_KEY")
                .unwrap_or_default()
                .trim()
                .to_string(),
            llm_model: env::var("CONTACTPILOT_LLM_MODEL")
                .unwrap_or_default()
                .trim()
                .to_string(),
            llm_timeout_secs: env::var("CONTACTPILOT_LLM_TIMEOUT")
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(60.0),
            max_retries,
            windows_mcp_command: env::var("CONTACTPILOT_WINDOWS_MCP_CMD")
                .unwrap_or_default()
                .trim()
                .to_string(),
            windows_mcp_args,
            models_dir,
            sim_state_path,
        }
    }

    pub fn llm_enabled(&self) -> bool {
        !self.llm_base_url.is_empty() && !self.llm_model.is_empty()
    }
}

/// Resolve a DB URL into `Some(path)` for a file database or `None` for in-memory.
pub fn sqlite_path(db_url: &str) -> Option<PathBuf> {
    let trimmed = db_url.trim();
    if trimmed == ":memory:" || trimmed == "sqlite::memory:" || trimmed == "sqlite://:memory:" {
        return None;
    }
    let raw = trimmed.strip_prefix("sqlite://").unwrap_or(trimmed);
    if raw.is_empty() || raw == ":memory:" {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}
