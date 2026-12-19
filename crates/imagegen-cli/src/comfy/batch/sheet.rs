//! The contact sheet of one `comfy batch run`: one row per item, so a run can be judged at a glance.
//!
//! A photo item (mode `source` or `processing_only`) shows three pictures at the same framing: the input the workflow
//! prepared, the restored stage and the final portrait. A text item shows only its final picture. No portrait appears twice
//! and there is no game-size copy. A picture that is missing is an outlined empty box that says why.
//!
//! Layout in pixels: a 16 px padding between and around the columns, a 336 px label column (21 characters at the font size), then up to three picture panels
//! of 315 x 420 (a 1024 x 1365 portrait fits them at the same scale), each under a 22 px caption line. The sheet is
//! `336 + 3 * 315 + 5 * 16 = 1361` px wide. Text is drawn from a built in 8x8 bitmap font at scale 2, so no font file or
//! image crate is needed.

use std::path::Path;

use imagegen_core::pixels::{self, DecodeLimits, Rgba};
use imagegen_core::resize;
use serde_json::Value;

use super::list::Item;
use super::{write_file, PNG_DIR};

/// The padding around and between the columns.
pub const PAD: u32 = 16;
/// The width of the label column.
pub const LABEL_W: u32 = 336;
/// The width of a picture panel.
pub const PANEL_W: u32 = 315;
/// The height of a picture panel.
pub const PANEL_H: u32 = 420;
/// The height of the caption line above a panel.
pub const CAPTION_H: u32 = 22;
/// The sheet's background colour.
pub const BACKGROUND: [u8; 4] = [28, 28, 30, 255];
const SCALE: u32 = 2;
const LINE_H: u32 = 18;
const BRIGHT: [u8; 4] = [240, 240, 240, 255];
const LABEL: [u8; 4] = [190, 190, 190, 255];
const DIM: [u8; 4] = [150, 150, 150, 255];
const OUTLINE: [u8; 4] = [80, 80, 80, 255];

/// The sheet's width: the label column, three panels and five paddings.
pub const fn sheet_width() -> u32 {
    LABEL_W + 3 * PANEL_W + 5 * PAD
}

/// The top of the first row for a header of `lines` text lines.
fn head_height(lines: usize) -> u32 {
    44 + lines as u32 * LINE_H + PAD
}

/// The y of the first row, for the header this run's sheet has.
#[cfg(test)]
pub fn first_row_y(run: &Value) -> u32 {
    head_height(header_lines(run).len())
}

/// The distance from one row's top to the next.
pub const ROW_STEP: u32 = PANEL_H + CAPTION_H + PAD;

/// The rows' x offsets: the three panels start here.
pub fn panel_x(i: u32) -> u32 {
    PAD + LABEL_W + PAD + i * (PANEL_W + PAD)
}

/// The header's text lines under the title.
fn header_lines(run: &Value) -> Vec<String> {
    let pod = &run["pod"];
    let t = &run["timings"];
    let show = |v: &Value| match v {
        Value::Null => "n/a".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let one =
        format!("workflow {}  card {} ({}, USD {}/h)", show(&run["workflow"]), show(&pod["card"]), show(&pod["cloud"]), show(&pod["usd_per_hour"]));
    let two = format!("boot {} s  prepare {} s  spent USD {}", show(&t["boot_s"]), show(&t["prepare_s"]), show(&run["usd_spent"]));
    let width = ((sheet_width() - 2 * PAD) / (8 * SCALE)) as usize;
    let mut out = wrap(&one, width);
    out.extend(wrap(&two, width));
    out
}

/// The row of the run for one item, with the item for its name, mode and prompt.
struct Row<'a> {
    result: &'a Value,
    item: Option<&'a Item>,
}

impl Row<'_> {
    fn photo(&self) -> bool {
        self.item.map(|i| i.mode != "text_to_image").unwrap_or(false)
    }
}

/// Build the sheet and write it under the project. Returns its path relative to the project root.
pub fn write(root: &Path, run: &Value, items: &[Item]) -> Result<String, String> {
    let results = run["items"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Row<'_>> = results.iter().map(|r| Row { result: r, item: items.iter().find(|i| r["id"] == serde_json::json!(i.id)) }).collect();
    let head = header_lines(run);
    let top = head_height(head.len());
    let width = sheet_width();
    let height = top + rows.len() as u32 * ROW_STEP + PAD;
    let mut img = Rgba::filled(width, height, BACKGROUND);
    text(&mut img, PAD, 12, "hoi4-imagegen run", 3, BRIGHT);
    for (n, line) in head.iter().enumerate() {
        text(&mut img, PAD, 44 + n as u32 * LINE_H, line, SCALE, LABEL);
    }
    for (n, row) in rows.iter().enumerate() {
        let y = top + n as u32 * ROW_STEP;
        draw_row(&mut img, root, run, row, y);
    }
    let bytes = pixels::encode_png(&img).map_err(|e| e.to_string())?;
    let rel = format!("{PNG_DIR}/contact-sheet.png");
    write_file(root, &rel, &bytes)?;
    Ok(rel)
}

fn draw_row(img: &mut Rgba, root: &Path, run: &Value, row: &Row<'_>, y: u32) {
    let r = row.result;
    let ok = r["ok"] == serde_json::json!(true);
    let name = row.item.map(|i| i.name.clone()).unwrap_or_else(|| r["id"].as_str().unwrap_or("?").to_string());
    let width = (LABEL_W / (8 * SCALE)) as usize;
    let mut lines: Vec<(String, [u8; 4])> = Vec::new();
    let mut add = |s: String, c: [u8; 4]| lines.extend(wrap(&s, width).into_iter().map(|l| (l, c)));
    add(format!("{name} ({})", if ok { "ok" } else { "FAILED" }), BRIGHT);
    add(format!("variant {}", r["variant"]["name"].as_str().unwrap_or("default")), LABEL);
    add(format!("model {}", r["model"].as_str().or(run["model"].as_str()).unwrap_or("n/a")), LABEL);
    match r["seed"].as_u64() {
        Some(s) => add(format!("seed {s}"), LABEL),
        None => add("seed workflow default".to_string(), LABEL),
    }
    add(format!("mode {}", row.item.map(|i| i.mode.as_str()).unwrap_or("n/a")), LABEL);
    add(format!("role {}", row.item.map(|i| i.role.as_str()).unwrap_or("n/a")), LABEL);
    add(format!("render {} s", r["seconds"].as_f64().map(|s| s.to_string()).unwrap_or_else(|| "n/a".into())), LABEL);
    if let Some(p) = row.item.and_then(|i| i.prompt.as_deref()).filter(|p| !p.is_empty()) {
        add(format!("prompt: {p}"), LABEL);
    }
    if !ok {
        let msg = r["error"]["message"].as_str().unwrap_or("");
        let mut e = wrap(&format!("error: {msg}"), width);
        e.truncate(10);
        lines.extend(e.into_iter().map(|l| (l, [230, 150, 150, 255])));
    }
    let room = ((PANEL_H + CAPTION_H) / LINE_H) as usize;
    if lines.len() > room {
        lines.truncate(room);
        if let Some(last) = lines.last_mut() {
            last.0 = "...".to_string();
        }
    }
    for (n, (line, color)) in lines.iter().enumerate() {
        text(img, PAD, y + n as u32 * LINE_H, line, SCALE, *color);
    }
    let stages: &[(&str, &str, &str)] = if row.photo() {
        &[("processed input", "processed_png", "processed"), ("restored", "restored_png", "restored"), ("final", "master_png", "final")]
    } else {
        &[("final", "master_png", "final")]
    };
    for (i, (caption, key, _)) in stages.iter().enumerate() {
        let x = panel_x(i as u32);
        text(img, x, y, caption, SCALE, DIM);
        let rel = r["files"][*key].as_str();
        match rel.and_then(|p| load_fit(&root.join(p))) {
            Some(pic) => img.paste(&pic, i64::from(x), i64::from(y + CAPTION_H)),
            None => empty_box(img, x, y + CAPTION_H, if ok { "not kept by this run" } else { "failed" }),
        }
    }
}

/// Read a picture and fit it into a panel at its own aspect, top left.
fn load_fit(path: &Path) -> Option<Rgba> {
    let bytes = std::fs::read(path).ok()?;
    let (pic, _) = pixels::decode(&bytes, Some("panel.png"), DecodeLimits::default()).ok()?;
    let scale = (f64::from(PANEL_W) / f64::from(pic.width)).min(f64::from(PANEL_H) / f64::from(pic.height));
    let w = ((f64::from(pic.width) * scale) as u32).clamp(1, PANEL_W);
    let h = ((f64::from(pic.height) * scale) as u32).clamp(1, PANEL_H);
    resize::resize_lanczos3(&pic, w, h).ok()
}

fn empty_box(img: &mut Rgba, x: u32, y: u32, reason: &str) {
    for dx in 0..PANEL_W {
        img.set_px(x + dx, y, OUTLINE);
        img.set_px(x + dx, y + PANEL_H - 1, OUTLINE);
    }
    for dy in 0..PANEL_H {
        img.set_px(x, y + dy, OUTLINE);
        img.set_px(x + PANEL_W - 1, y + dy, OUTLINE);
    }
    for (n, line) in wrap(reason, ((PANEL_W - 20) / (8 * SCALE)) as usize).iter().enumerate() {
        text(img, x + 10, y + 10 + n as u32 * LINE_H, line, SCALE, DIM);
    }
}

/// Break text into lines of at most `width` characters, at spaces where it can and inside a word where it must.
/// Anything outside printable ASCII becomes `?`.
fn wrap(s: &str, width: usize) -> Vec<String> {
    let clean: String = s
        .chars()
        .map(|c| {
            if (' '..='~').contains(&c) {
                c
            } else if c.is_whitespace() {
                ' '
            } else {
                '?'
            }
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in clean.split_whitespace() {
        let mut word = word.to_string();
        while word.chars().count() > width {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(word.chars().take(width).collect());
            word = word.chars().skip(width).collect();
        }
        if cur.is_empty() {
            cur = word;
        } else if cur.chars().count() + 1 + word.chars().count() <= width {
            cur.push(' ');
            cur.push_str(&word);
        } else {
            out.push(std::mem::replace(&mut cur, word));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Draw `s` with the built in font. Pixels outside the image are skipped.
fn text(img: &mut Rgba, x: u32, y: u32, s: &str, scale: u32, color: [u8; 4]) {
    let mut cx = x;
    for c in s.chars() {
        let code = if (' '..='~').contains(&c) { c as usize - 32 } else { '?' as usize - 32 };
        for (row, bits) in FONT[code].iter().enumerate() {
            for col in 0..8u32 {
                if bits >> col & 1 == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let (px, py) = (cx + col * scale + sx, y + row as u32 * scale + sy);
                        if px < img.width && py < img.height {
                            img.set_px(px, py, color);
                        }
                    }
                }
            }
        }
        cx += 8 * scale;
    }
}

/// The 8x8 bitmap font for ASCII 32 to 126, one byte per row, the least significant bit is the leftmost pixel. It is the
/// widely used `font8x8_basic` table by Daniel Hepper, built on the IBM PC BIOS font, which is in the public domain.
#[rustfmt::skip]
const FONT: [[u8; 8]; 95] = [
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00], [0x18,0x3C,0x3C,0x18,0x18,0x00,0x18,0x00], [0x36,0x36,0x00,0x00,0x00,0x00,0x00,0x00],
    [0x36,0x36,0x7F,0x36,0x7F,0x36,0x36,0x00], [0x0C,0x3E,0x03,0x1E,0x30,0x1F,0x0C,0x00], [0x00,0x63,0x33,0x18,0x0C,0x66,0x63,0x00],
    [0x1C,0x36,0x1C,0x6E,0x3B,0x33,0x6E,0x00], [0x06,0x06,0x03,0x00,0x00,0x00,0x00,0x00], [0x18,0x0C,0x06,0x06,0x06,0x0C,0x18,0x00],
    [0x06,0x0C,0x18,0x18,0x18,0x0C,0x06,0x00], [0x00,0x66,0x3C,0xFF,0x3C,0x66,0x00,0x00], [0x00,0x0C,0x0C,0x3F,0x0C,0x0C,0x00,0x00],
    [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x06], [0x00,0x00,0x00,0x3F,0x00,0x00,0x00,0x00], [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x00],
    [0x60,0x30,0x18,0x0C,0x06,0x03,0x01,0x00], [0x3E,0x63,0x73,0x7B,0x6F,0x67,0x3E,0x00], [0x0C,0x0E,0x0C,0x0C,0x0C,0x0C,0x3F,0x00],
    [0x1E,0x33,0x30,0x1C,0x06,0x33,0x3F,0x00], [0x1E,0x33,0x30,0x1C,0x30,0x33,0x1E,0x00], [0x38,0x3C,0x36,0x33,0x7F,0x30,0x78,0x00],
    [0x3F,0x03,0x1F,0x30,0x30,0x33,0x1E,0x00], [0x1C,0x06,0x03,0x1F,0x33,0x33,0x1E,0x00], [0x3F,0x33,0x30,0x18,0x0C,0x0C,0x0C,0x00],
    [0x1E,0x33,0x33,0x1E,0x33,0x33,0x1E,0x00], [0x1E,0x33,0x33,0x3E,0x30,0x18,0x0E,0x00], [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x00],
    [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x06], [0x18,0x0C,0x06,0x03,0x06,0x0C,0x18,0x00], [0x00,0x00,0x3F,0x00,0x00,0x3F,0x00,0x00],
    [0x06,0x0C,0x18,0x30,0x18,0x0C,0x06,0x00], [0x1E,0x33,0x30,0x18,0x0C,0x00,0x0C,0x00], [0x3E,0x63,0x7B,0x7B,0x7B,0x03,0x1E,0x00],
    [0x0C,0x1E,0x33,0x33,0x3F,0x33,0x33,0x00], [0x3F,0x66,0x66,0x3E,0x66,0x66,0x3F,0x00], [0x3C,0x66,0x03,0x03,0x03,0x66,0x3C,0x00],
    [0x1F,0x36,0x66,0x66,0x66,0x36,0x1F,0x00], [0x7F,0x46,0x16,0x1E,0x16,0x46,0x7F,0x00], [0x7F,0x46,0x16,0x1E,0x16,0x06,0x0F,0x00],
    [0x3C,0x66,0x03,0x03,0x73,0x66,0x7C,0x00], [0x33,0x33,0x33,0x3F,0x33,0x33,0x33,0x00], [0x1E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00],
    [0x78,0x30,0x30,0x30,0x33,0x33,0x1E,0x00], [0x67,0x66,0x36,0x1E,0x36,0x66,0x67,0x00], [0x0F,0x06,0x06,0x06,0x46,0x66,0x7F,0x00],
    [0x63,0x77,0x7F,0x7F,0x6B,0x63,0x63,0x00], [0x63,0x67,0x6F,0x7B,0x73,0x63,0x63,0x00], [0x1C,0x36,0x63,0x63,0x63,0x36,0x1C,0x00],
    [0x3F,0x66,0x66,0x3E,0x06,0x06,0x0F,0x00], [0x1E,0x33,0x33,0x33,0x3B,0x1E,0x38,0x00], [0x3F,0x66,0x66,0x3E,0x36,0x66,0x67,0x00],
    [0x1E,0x33,0x07,0x0E,0x38,0x33,0x1E,0x00], [0x3F,0x2D,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], [0x33,0x33,0x33,0x33,0x33,0x33,0x3F,0x00],
    [0x33,0x33,0x33,0x33,0x33,0x1E,0x0C,0x00], [0x63,0x63,0x63,0x6B,0x7F,0x77,0x63,0x00], [0x63,0x63,0x36,0x1C,0x1C,0x36,0x63,0x00],
    [0x33,0x33,0x33,0x1E,0x0C,0x0C,0x1E,0x00], [0x7F,0x63,0x31,0x18,0x4C,0x66,0x7F,0x00], [0x1E,0x06,0x06,0x06,0x06,0x06,0x1E,0x00],
    [0x03,0x06,0x0C,0x18,0x30,0x60,0x40,0x00], [0x1E,0x18,0x18,0x18,0x18,0x18,0x1E,0x00], [0x08,0x1C,0x36,0x63,0x00,0x00,0x00,0x00],
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0xFF], [0x0C,0x0C,0x18,0x00,0x00,0x00,0x00,0x00], [0x00,0x00,0x1E,0x30,0x3E,0x33,0x6E,0x00],
    [0x07,0x06,0x06,0x3E,0x66,0x66,0x3B,0x00], [0x00,0x00,0x1E,0x33,0x03,0x33,0x1E,0x00], [0x38,0x30,0x30,0x3E,0x33,0x33,0x6E,0x00],
    [0x00,0x00,0x1E,0x33,0x3F,0x03,0x1E,0x00], [0x1C,0x36,0x06,0x0F,0x06,0x06,0x0F,0x00], [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x1F],
    [0x07,0x06,0x36,0x6E,0x66,0x66,0x67,0x00], [0x0C,0x00,0x0E,0x0C,0x0C,0x0C,0x1E,0x00], [0x30,0x00,0x30,0x30,0x30,0x33,0x33,0x1E],
    [0x07,0x06,0x66,0x36,0x1E,0x36,0x67,0x00], [0x0E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], [0x00,0x00,0x33,0x7F,0x7F,0x6B,0x63,0x00],
    [0x00,0x00,0x1F,0x33,0x33,0x33,0x33,0x00], [0x00,0x00,0x1E,0x33,0x33,0x33,0x1E,0x00], [0x00,0x00,0x3B,0x66,0x66,0x3E,0x06,0x0F],
    [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x78], [0x00,0x00,0x3B,0x6E,0x66,0x06,0x0F,0x00], [0x00,0x00,0x3E,0x03,0x1E,0x30,0x1F,0x00],
    [0x08,0x0C,0x3E,0x0C,0x0C,0x2C,0x18,0x00], [0x00,0x00,0x33,0x33,0x33,0x33,0x6E,0x00], [0x00,0x00,0x33,0x33,0x33,0x1E,0x0C,0x00],
    [0x00,0x00,0x63,0x6B,0x7F,0x7F,0x36,0x00], [0x00,0x00,0x63,0x36,0x1C,0x36,0x63,0x00], [0x00,0x00,0x33,0x33,0x33,0x3E,0x30,0x1F],
    [0x00,0x00,0x3F,0x19,0x0C,0x26,0x3F,0x00], [0x38,0x0C,0x0C,0x07,0x0C,0x0C,0x38,0x00], [0x18,0x18,0x18,0x00,0x18,0x18,0x18,0x00],
    [0x07,0x0C,0x0C,0x38,0x0C,0x0C,0x07,0x00], [0x6E,0x3B,0x00,0x00,0x00,0x00,0x00,0x00],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_has_a_glyph_for_every_printable_character_and_text_wraps() {
        assert_eq!(FONT.len(), 126 - 32 + 1);
        assert_eq!(FONT[b'A' as usize - 32][4], 0x3F);
        assert_eq!(wrap("aaaa bbbb cccc", 9), vec!["aaaa bbbb", "cccc"]);
        assert_eq!(wrap("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("caf\u{e9}", 10), vec!["caf?"]);
        assert_eq!(sheet_width(), 1361);
    }
}
