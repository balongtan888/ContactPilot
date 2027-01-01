//! OCR abstraction for screenshot understanding.
//!
//! The default engine is `rapidocr-core` (pure Rust bindings to ONNX Runtime
//! via `ort`, Apache-2.0) running PP-OCRv6 Chinese models downloaded into a
//! local `models/` cache. The trait keeps the rest of the system independent
//! from the engine so tests and future adapters can plug other providers.

use std::path::{Path, PathBuf};
#[cfg(feature = "ocr")]
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub score: f32,
    /// Axis-aligned bounding box `[x_min, y_min, x_max, y_max]` in image pixels.
    #[serde(default)]
    pub bbox: Option<[f32; 4]>,
    #[serde(default)]
    pub quad: Option<[[f32; 2]; 4]>,
}

impl OcrLine {
    pub fn center(&self) -> Option<[f32; 2]> {
        if let Some(q) = self.quad {
            let cx = q.iter().map(|p| p[0]).sum::<f32>() / 4.0;
            let cy = q.iter().map(|p| p[1]).sum::<f32>() / 4.0;
            return Some([cx, cy]);
        }
        self.bbox
            .map(|b| [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0])
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OcrResult {
    pub lines: Vec<OcrLine>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub elapsed_ms: u64,
}

impl OcrResult {
    pub fn texts(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.text.clone()).collect()
    }

    pub fn full_text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn mean_confidence(&self) -> f32 {
        if self.lines.is_empty() {
            return 0.0;
        }
        // A single NaN/Inf score must not poison the whole page average (and
        // then all extracted field confidences). Treat non-finite scores as 0.
        let sum: f32 = self
            .lines
            .iter()
            .map(|l| if l.score.is_finite() { l.score } else { 0.0 })
            .sum();
        (sum / self.lines.len() as f32 * 1000.0).round() / 1000.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ocr engine error: {0}")]
    Engine(String),
    #[error("ocr feature is disabled at compile time (enable the `ocr` feature)")]
    FeatureDisabled,
    #[error("ocr model files are not available: {0}")]
    ModelsMissing(String),
}

pub trait OcrEngine: Send {
    fn name(&self) -> &str;
    fn recognize(&mut self, image_path: &Path) -> Result<OcrResult, OcrError>;
}

/// Create the configured OCR engine.
///
/// * `CONTACTPILOT_OCR_ENGINE`: `rapidocr` (default) or `none`
/// * `CONTACTPILOT_OCR_MODEL_SET`: default `ppocrv6-small`
/// * `CONTACTPILOT_MODELS_DIR`: model cache directory (default `./models`)
/// * `CONTACTPILOT_OCR_ALLOW_DOWNLOAD`: `1`/`true` allows downloading missing models
pub fn engine_from_env() -> Result<Box<dyn OcrEngine>, OcrError> {
    let choice =
        std::env::var("CONTACTPILOT_OCR_ENGINE").unwrap_or_else(|_| "rapidocr".to_string());
    if choice.eq_ignore_ascii_case("none") || choice.is_empty() {
        return Ok(Box::new(UnavailableOcrEngine));
    }
    let models_dir = std::env::var("CONTACTPILOT_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("./models"));
    let model_set = std::env::var("CONTACTPILOT_OCR_MODEL_SET").unwrap_or_default();
    let allow_download = std::env::var("CONTACTPILOT_OCR_ALLOW_DOWNLOAD")
        .map(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);
    rapidocr_engine(&models_dir, &model_set, allow_download)
}

#[cfg(feature = "ocr")]
pub fn rapidocr_engine(
    models_dir: &Path,
    model_set_name: &str,
    allow_download: bool,
) -> Result<Box<dyn OcrEngine>, OcrError> {
    Ok(Box::new(RapidOcrEngine::new(
        models_dir,
        model_set_name,
        allow_download,
    )?))
}

#[cfg(not(feature = "ocr"))]
pub fn rapidocr_engine(
    _models_dir: &Path,
    _model_set_name: &str,
    _allow_download: bool,
) -> Result<Box<dyn OcrEngine>, OcrError> {
    Err(OcrError::FeatureDisabled)
}

/// Placeholder engine used when OCR is disabled; always fails loudly instead
/// of silently returning fake text.
pub struct UnavailableOcrEngine;

impl OcrEngine for UnavailableOcrEngine {
    fn name(&self) -> &str {
        "unavailable"
    }

    fn recognize(&mut self, _image_path: &Path) -> Result<OcrResult, OcrError> {
        Err(OcrError::FeatureDisabled)
    }
}

#[cfg(feature = "ocr")]
pub struct RapidOcrEngine {
    engine: rapidocr_core::RapidOcr,
    model_set: String,
    models_dir: PathBuf,
}

#[cfg(feature = "ocr")]
impl RapidOcrEngine {
    pub fn new(
        models_dir: &Path,
        model_set_name: &str,
        allow_download: bool,
    ) -> Result<Self, OcrError> {
        use rapidocr_core::config::PipelineConfig;
        use rapidocr_core::model::{
            model_set_by_name, ModelCache, ModelDownloadMode, DEFAULT_MODEL_SET_NAME,
        };
        use rapidocr_core::RapidOcr;

        let name = if model_set_name.trim().is_empty() {
            DEFAULT_MODEL_SET_NAME
        } else {
            model_set_name.trim()
        };
        let model_set = model_set_by_name(name)
            .ok_or_else(|| OcrError::Engine(format!("unknown rapidocr model set `{name}`")))?;
        let pipeline = PipelineConfig::without_cls();
        let cache = ModelCache::new(models_dir);
        let missing = cache.missing_assets_for_pipeline(model_set, pipeline);
        if !missing.is_empty() && !allow_download {
            let names: Vec<String> = missing
                .iter()
                .map(|a| cache.asset_path(*a).display().to_string())
                .collect();
            return Err(OcrError::ModelsMissing(format!(
                "缺少 {} 个模型文件（{}）。设置 CONTACTPILOT_OCR_ALLOW_DOWNLOAD=1 可自动下载，或先运行 `contactpilot models fetch`。",
                missing.len(),
                names.join(", ")
            )));
        }
        let mode = if allow_download {
            ModelDownloadMode::Missing
        } else {
            ModelDownloadMode::Never
        };
        cache
            .ensure_model_set_for_pipeline(model_set, pipeline, mode)
            .map_err(|e| OcrError::Engine(format!("ensure rapidocr models: {e}")))?;
        let cfg = cache.config_for(model_set).with_pipeline(pipeline);
        let engine = RapidOcr::from_config(cfg)
            .map_err(|e| OcrError::Engine(format!("init rapidocr: {e}")))?;
        Ok(Self {
            engine,
            model_set: name.to_string(),
            models_dir: models_dir.to_path_buf(),
        })
    }

    pub fn model_set(&self) -> &str {
        &self.model_set
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }
}

#[cfg(feature = "ocr")]
impl OcrEngine for RapidOcrEngine {
    fn name(&self) -> &str {
        "rapidocr-core"
    }

    fn recognize(&mut self, image_path: &Path) -> Result<OcrResult, OcrError> {
        let started = Instant::now();
        let output = self.engine.run_path(image_path).map_err(|e| {
            OcrError::Engine(format!("rapidocr failed on {}: {e}", image_path.display()))
        })?;
        let lines = output
            .lines
            .into_iter()
            .filter(|line| !line.text.trim().is_empty())
            .map(|line| {
                let points = line.bbox.points;
                let xs: Vec<f32> = points.iter().map(|p| p[0]).collect();
                let ys: Vec<f32> = points.iter().map(|p| p[1]).collect();
                let bbox = [
                    xs.iter().cloned().fold(f32::INFINITY, f32::min),
                    ys.iter().cloned().fold(f32::INFINITY, f32::min),
                    xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
                    ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
                ];
                OcrLine {
                    text: line.text,
                    score: line.score,
                    bbox: Some(bbox),
                    quad: Some(points),
                }
            })
            .collect();
        Ok(OcrResult {
            lines,
            provider: format!("rapidocr-core:{}", self.model_set),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_confidence_treats_non_finite_scores_as_zero() {
        let result = OcrResult {
            lines: vec![
                OcrLine { text: "a".into(), score: 1.0, bbox: None, quad: None },
                OcrLine { text: "b".into(), score: f32::NAN, bbox: None, quad: None },
            ],
            provider: "test".into(),
            elapsed_ms: 0,
        };
        assert_eq!(result.mean_confidence(), 0.5);
        let all_bad = OcrResult {
            lines: vec![OcrLine { text: "x".into(), score: f32::INFINITY, bbox: None, quad: None }],
            ..Default::default()
        };
        assert_eq!(all_bad.mean_confidence(), 0.0);
    }
}
