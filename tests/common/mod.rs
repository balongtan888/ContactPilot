#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use contactpilot::ocr::{OcrEngine, OcrError, OcrLine, OcrResult};
use contactpilot::platform::simulated::{SimContact, SimState};
use contactpilot::storage::Storage;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Fresh unique directory for one test (kept under the OS temp dir).
pub fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "contactpilot_test_{}_{}_{}",
        std::process::id(),
        n,
        name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Stub OCR engine returning fixed lines — used where OCR accuracy is not
/// under test.
pub struct StubOcr {
    pub lines: Vec<(String, f32)>,
    pub calls: usize,
}

impl StubOcr {
    pub fn new(lines: &[&str]) -> Self {
        Self {
            lines: lines.iter().map(|l| (l.to_string(), 0.95)).collect(),
            calls: 0,
        }
    }

    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            calls: 0,
        }
    }
}

impl OcrEngine for StubOcr {
    fn name(&self) -> &str {
        "stub-ocr"
    }

    fn recognize(&mut self, _image_path: &Path) -> Result<OcrResult, OcrError> {
        self.calls += 1;
        Ok(OcrResult {
            lines: self
                .lines
                .iter()
                .map(|(text, score)| OcrLine {
                    text: text.clone(),
                    score: *score,
                    bbox: None,
                    quad: None,
                })
                .collect(),
            provider: "stub-ocr".to_string(),
            elapsed_ms: 0,
        })
    }
}

pub fn write_sim_state_file(dir: &Path, contacts: Vec<SimContact>) -> PathBuf {
    // Accept either a directory or the target JSON file path.
    let path = if dir.extension().map(|e| e == "json").unwrap_or(false) {
        dir.to_path_buf()
    } else {
        dir.join("sim_state.json")
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let state = SimState {
        contacts,
        ..Default::default()
    };
    std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    path
}

pub fn read_sim_state(path: &Path) -> SimState {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn mem_storage() -> Storage {
    Storage::open(":memory:").unwrap()
}
