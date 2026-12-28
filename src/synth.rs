//! Synthetic UI page renderer (pure Rust: `image` + `fontdue`).
//!
//! Generates WeChat-like contact list / contact detail screenshots with real
//! Chinese text so OCR can be exercised offline. These images are **synthetic
//! fixtures**, not screenshots of the real WeChat client, and must always be
//! labelled as such in reports.

use std::path::{Path, PathBuf};

use fontdue::{Font, FontSettings};
use image::{Rgba, RgbaImage};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SynthError {
    #[error("no CJK-capable font found ({0})")]
    NoFont(String),
    #[error("font error: {0}")]
    Font(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("invalid page size: {0}x{1}")]
    InvalidSize(u32, u32),
}

const FONT_CANDIDATES: [&str; 5] = [
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc",
    "/usr/share/fonts/truetype/arphic/uming.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];

fn collection_len(bytes: &[u8]) -> u32 {
    if bytes.len() >= 12 && &bytes[0..4] == b"ttcf" {
        u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]).clamp(1, 32)
    } else {
        1
    }
}

/// Find an installed font that can render common Chinese characters and the
/// collection index that works with `fontdue`.
pub fn find_cjk_font() -> Result<(Vec<u8>, u32), SynthError> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(custom) = std::env::var("CONTACTPILOT_SYNTH_FONT") {
        if !custom.trim().is_empty() {
            candidates.push(PathBuf::from(custom));
        }
    }
    candidates.extend(FONT_CANDIDATES.iter().map(PathBuf::from));

    let mut tried = Vec::new();
    for path in candidates {
        if !path.exists() {
            continue;
        }
        tried.push(path.display().to_string());
        let bytes = std::fs::read(&path)?;
        let count = collection_len(&bytes);
        for index in 0..count {
            let settings = FontSettings {
                collection_index: index,
                ..Default::default()
            };
            if let Ok(font) = Font::from_bytes(&bytes[..], settings) {
                if font.lookup_glyph_index('张') != 0
                    && font.lookup_glyph_index('备') != 0
                    && font.lookup_glyph_index('注') != 0
                {
                    return Ok((bytes, index));
                }
            }
        }
    }
    Err(SynthError::NoFont(format!(
        "tried: {}；可通过 CONTACTPILOT_SYNTH_FONT 指定含中文字形的字体文件",
        if tried.is_empty() {
            "none".to_string()
        } else {
            tried.join(", ")
        }
    )))
}

fn load_font() -> Result<(Font, f32), SynthError> {
    let (bytes, index) = find_cjk_font()?;
    let font = Font::from_bytes(
        &bytes[..],
        FontSettings {
            collection_index: index,
            ..Default::default()
        },
    )
    .map_err(|e| SynthError::Font(e.to_string()))?;
    Ok((font, 32.0))
}

fn fill_rect(img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, color: [u8; 3]) {
    let (w, h) = (img.width(), img.height());
    let x1 = x1.min(w);
    let y1 = y1.min(h);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, Rgba([color[0], color[1], color[2], 255]));
        }
    }
}

fn fill_circle(img: &mut RgbaImage, cx: i32, cy: i32, radius: i32, color: [u8; 3]) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for y in (cy - radius)..=(cy + radius) {
        if y < 0 || y >= h {
            continue;
        }
        for x in (cx - radius)..=(cx + radius) {
            if x < 0 || x >= w {
                continue;
            }
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= radius * radius {
                img.put_pixel(
                    x as u32,
                    y as u32,
                    Rgba([color[0], color[1], color[2], 255]),
                );
            }
        }
    }
}

/// Draw text with the glyph's baseline at `baseline_y`.
fn draw_text(
    img: &mut RgbaImage,
    font: &Font,
    text: &str,
    x: i32,
    baseline_y: i32,
    px: f32,
    color: [u8; 3],
) {
    let mut pen_x = x as f32;
    let (w, h) = (img.width() as i32, img.height() as i32);
    for ch in text.chars() {
        if ch == ' ' {
            pen_x += px * 0.35;
            continue;
        }
        let (metrics, bitmap) = font.rasterize(ch, px);
        let gx = pen_x as i32 + metrics.xmin;
        let gy = baseline_y - (metrics.ymin + metrics.height as i32);
        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let alpha = bitmap[row * metrics.width + col];
                if alpha == 0 {
                    continue;
                }
                let px_x = gx + col as i32;
                let px_y = gy + row as i32;
                if px_x < 0 || px_y < 0 || px_x >= w || px_y >= h {
                    continue;
                }
                let a = alpha as f32 / 255.0;
                let pixel = img.get_pixel_mut(px_x as u32, px_y as u32);
                for i in 0..3 {
                    pixel.0[i] =
                        (pixel.0[i] as f32 * (1.0 - a) + color[i] as f32 * a).round() as u8;
                }
                pixel.0[3] = 255;
            }
        }
        pen_x += metrics.advance_width;
    }
}

/// Render a WeChat-like page (title bar + white rows with avatar dots) to PNG.
/// `height == 0` lets the page grow to fit all rows.
pub fn render_page(
    path: &Path,
    title: &str,
    lines: &[String],
    width: u32,
    height: u32,
    font_px: f32,
) -> Result<PathBuf, SynthError> {
    let (font, _) = load_font()?;
    let width = if width == 0 { 720 } else { width };
    if width < 120 {
        return Err(SynthError::InvalidSize(width, height));
    }
    let row_h = 86u32;
    let top = 120u32;
    let computed_height = height.max(top + (lines.len() as u32) * row_h + 40);
    let mut img = RgbaImage::from_pixel(width, computed_height, Rgba([242, 242, 242, 255]));
    // Title bar
    fill_rect(&mut img, 0, 0, width, 92, [44, 44, 44]);
    draw_text(&mut img, &font, title, 32, 62, 34.0, [255, 255, 255]);
    // Rows
    for (idx, line) in lines.iter().enumerate() {
        let y = top + idx as u32 * row_h;
        fill_rect(&mut img, 20, y, width - 20, y + 72, [255, 255, 255]);
        fill_circle(&mut img, 70, (y + 36) as i32, 22, [7, 193, 96]);
        draw_text(
            &mut img,
            &font,
            line,
            112,
            (y + 48) as i32,
            font_px,
            [26, 26, 26],
        );
        fill_rect(&mut img, 112, y + 72, width - 20, y + 73, [232, 232, 232]);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    img.save(path)?;
    Ok(path.to_path_buf())
}

/// Synthetic contact list page: `通讯录` header with one row per name.
pub fn write_synthetic_contact_list(path: &Path, names: &[&str]) -> Result<PathBuf, SynthError> {
    let lines: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    render_page(path, "通讯录", &lines, 720, 0, 32.0)
}

/// Synthetic contact detail page with `键：值` rows.
pub fn write_synthetic_contact_detail(
    path: &Path,
    title: &str,
    fields: &[(&str, &str)],
) -> Result<PathBuf, SynthError> {
    let lines: Vec<String> = fields.iter().map(|(k, v)| format!("{k}：{v}")).collect();
    // Wider than the list page so long 备注 lines (name-company-title) are not
    // clipped at the right edge.
    render_page(path, title, &lines, 980, 0, 30.0)
}
