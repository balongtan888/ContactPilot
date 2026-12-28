mod common;

use common::temp_dir;

use contactpilot::synth::{
    find_cjk_font, render_page, write_synthetic_contact_detail, write_synthetic_contact_list,
    SynthError,
};

#[test]
fn finds_a_cjk_capable_font_on_this_machine() {
    let (bytes, collection_index) =
        find_cjk_font().expect("a CJK font must be available for synthetic pages");
    assert!(
        bytes.len() > 10_000,
        "font bytes look too small: {}",
        bytes.len()
    );
    assert!(collection_index < 64);
}

#[test]
fn renders_synthetic_contact_list_and_detail_pngs() {
    let dir = temp_dir("synth");
    let list_path = dir.join("list.png");
    let list = write_synthetic_contact_list(&list_path, &["张伟", "李娜", "王强"]).unwrap();
    assert_eq!(list, list_path);
    let img = image::open(&list).unwrap();
    assert!(
        img.width() >= 300 && img.height() >= 200,
        "{}x{}",
        img.width(),
        img.height()
    );
    let raw = std::fs::read(&list).unwrap();
    assert!(raw.starts_with(&[0x89, b'P', b'N', b'G']));

    let detail_path = dir.join("detail.png");
    let detail = write_synthetic_contact_detail(
        &detail_path,
        "张伟 - 备注",
        &[
            ("备注", "张伟-重庆某某机器人科技有限公司-采购经理"),
            ("电话", "13800001234"),
            ("公司", "重庆某某机器人科技有限公司"),
            ("职位", "采购经理"),
        ],
    )
    .unwrap();
    assert_eq!(detail, detail_path);
    let img2 = image::open(&detail).unwrap();
    assert!(
        img2.height() > img.height(),
        "detail page with 4 fields is taller than list page"
    );
    assert_ne!(
        std::fs::read(&detail).unwrap(),
        raw,
        "different content renders different pixels"
    );
}

#[test]
fn render_page_rejects_zero_sized_pages() {
    let dir = temp_dir("synth_bad");
    let err = render_page(
        &dir.join("bad.png"),
        "标题",
        &["内容".to_string()],
        60,
        100,
        24.0,
    )
    .unwrap_err();
    assert!(matches!(err, SynthError::InvalidSize(60, 100)), "{err}");
    let err = render_page(
        &dir.join("bad2.png"),
        "标题",
        &["内容".to_string()],
        100,
        0,
        24.0,
    )
    .unwrap_err();
    assert!(matches!(err, SynthError::InvalidSize(100, 0)), "{err}");
}
