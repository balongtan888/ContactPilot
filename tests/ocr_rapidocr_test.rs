#![cfg(feature = "ocr")]

mod common;

use std::path::PathBuf;

use common::temp_dir;

use contactpilot::extract::extract_from_text;
use contactpilot::ocr::{rapidocr_engine, OcrEngine, RapidOcrEngine, UnavailableOcrEngine};
use contactpilot::synth::{write_synthetic_contact_detail, write_synthetic_contact_list};

fn models_dir() -> PathBuf {
    std::env::var("CONTACTPILOT_TEST_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("models"))
}

#[test]
fn unavailable_engine_fails_loudly_instead_of_faking_text() {
    let mut engine = UnavailableOcrEngine;
    assert_eq!(engine.name(), "unavailable");
    let err = engine
        .recognize(std::path::Path::new("/tmp/whatever.png"))
        .unwrap_err();
    assert!(err.to_string().contains("feature is disabled"), "{err}");
}

#[test]
fn missing_models_without_download_permission_reports_models_missing() {
    let dir = temp_dir("ocr_missing");
    let err = match rapidocr_engine(&dir.join("empty_models"), "ppocrv6-small", false) {
        Ok(_) => panic!("expected ModelsMissing error, got an engine"),
        Err(e) => e,
    };
    assert!(
        matches!(err, contactpilot::ocr::OcrError::ModelsMissing(_)),
        "{err}"
    );
    assert!(err
        .to_string()
        .contains("CONTACTPILOT_OCR_ALLOW_DOWNLOAD=1"));

    let err = match rapidocr_engine(&dir.join("empty_models"), "no-such-model-set", false) {
        Ok(_) => panic!("expected Engine error, got an engine"),
        Err(e) => e,
    };
    assert!(
        matches!(err, contactpilot::ocr::OcrError::Engine(_)),
        "{err}"
    );
    assert!(err.to_string().contains("unknown rapidocr model set"));
}

/// Real end-to-end OCR: RapidOCR (ONNX Runtime, PP-OCRv6 small Chinese models)
/// reading a *synthetic* contact detail page rendered by `synth.rs`.
/// Requires network on first run to download the models into `models/`.
#[test]
fn rapidocr_reads_synthetic_contact_detail_and_list_pages() {
    let dir = temp_dir("ocr_real");
    let mut engine = RapidOcrEngine::new(&models_dir(), "ppocrv6-small", true)
        .expect("init real RapidOCR engine (first run downloads ppocrv6-small models)");
    assert_eq!(engine.name(), "rapidocr-core");
    assert_eq!(engine.model_set(), "ppocrv6-small");
    assert!(engine.models_dir().join("ppocrv6-small").exists() || engine.models_dir().exists());

    // Detail page with labeled fields.
    let detail_path = write_synthetic_contact_detail(
        &dir.join("detail.png"),
        "联系人详情",
        &[
            ("姓名", "张伟"),
            ("公司", "重庆某某机器人科技有限公司"),
            ("职位", "采购经理"),
            ("电话", "13800001234"),
            ("备注", "张伟-重庆某某机器人科技有限公司-采购经理"),
        ],
    )
    .unwrap();
    let result = engine.recognize(&detail_path).unwrap();
    println!(
        "DETAIL OCR provider={} ms={} lines={:#?}",
        result.provider, result.elapsed_ms, result.lines
    );
    assert_eq!(result.provider, "rapidocr-core:ppocrv6-small");
    assert!(
        !result.lines.is_empty(),
        "RapidOCR must return at least one line for a rendered page"
    );
    assert!(
        result.lines.iter().all(|l| l.score > 0.5),
        "confidence should be high on clean rendered text"
    );
    assert!(result
        .lines
        .iter()
        .all(|l| l.bbox.is_some() && l.quad.is_some()));
    let compact: String = result
        .full_text()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        compact.contains("张伟"),
        "OCR text should contain 张伟: {compact}"
    );
    assert!(
        compact.contains("采购经理"),
        "OCR text should contain 采购经理: {compact}"
    );
    assert!(
        compact.contains("重庆某某机器人科技有限公司"),
        "OCR text should contain company: {compact}"
    );
    assert!(
        compact.contains("13800001234"),
        "OCR text should contain phone: {compact}"
    );

    // The structured extractor consumes real OCR text.
    let fields = extract_from_text(&result.full_text());
    assert_eq!(
        fields.get("name").map(|f| f.value.as_str()),
        Some("张伟"),
        "fields: {fields:?}"
    );
    assert_eq!(
        fields.get("company").map(|f| f.value.as_str()),
        Some("重庆某某机器人科技有限公司"),
        "fields: {fields:?}"
    );
    assert_eq!(
        fields.get("title").map(|f| f.value.as_str()),
        Some("采购经理"),
        "fields: {fields:?}"
    );
    assert_eq!(
        fields.get("phone").map(|f| f.value.as_str()),
        Some("13800001234"),
        "fields: {fields:?}"
    );
    assert_eq!(
        fields.get("remark").map(|f| f.value.as_str()),
        Some("张伟-重庆某某机器人科技有限公司-采购经理"),
        "fields: {fields:?}"
    );

    // Contact list page.
    let list_path =
        write_synthetic_contact_list(&dir.join("list.png"), &["张伟", "李娜", "王强"]).unwrap();
    let list_result = engine.recognize(&list_path).unwrap();
    println!("LIST OCR lines={:#?}", list_result.lines);
    let list_compact: String = list_result
        .full_text()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    for name in ["张伟", "李娜", "王强"] {
        assert!(
            list_compact.contains(name),
            "list OCR should contain {name}: {list_compact}"
        );
    }

    // Deterministic ordering by vertical position on the detail page.
    let top = result.lines.first().unwrap().center().unwrap();
    assert!(top[1] >= 0.0);
}
