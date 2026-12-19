//! The contact sheet of one `comfy batch run`: one row per item, so a run can be judged at a glance.
//!
//! A photo item (mode `source` or `processing_only`) shows the input the workflow prepared, the restored stage and then one
//! final portrait per style candidate, each captioned `final, seed <seed>` (one candidate unless the run asked for more). A
//! text item shows only its final picture. No portrait appears twice and there is no game-size copy. A picture that is
//! missing is an outlined empty box that says why.
//!
//! Layout in pixels: a 16 px padding between and around the columns, a 336 px label column, then the picture panels of
//! 315 x 420 (a 1024 x 1365 portrait fits them at the same scale), each under a 26 px caption line. The sheet has room for
//! three panels at least, so it is `336 + 3 * 315 + 5 * 16 = 1361` px wide, and it grows by `315 + 16` px for each final
//! column past the first.
//!
//! Text is Noto Sans (SIL Open Font License 1.1, see `assets/README.md`), embedded in the program and drawn anti-aliased with
//! `ab_glyph`: the title at 26 px, everything else at 17 px, on a line pitch of 23 px. Text is wrapped by its measured width.
//! A header or label line is a list of segments (`seed 757254001619850`, `boot 41 s`), and wrapping only breaks between
//! segments, never inside one. A long prompt wraps at spaces. A single word wider than its column is cut with an ellipsis.

use std::path::Path;
use std::sync::OnceLock;

use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};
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
pub const CAPTION_H: u32 = 26;
/// The sheet's background colour.
pub const BACKGROUND: [u8; 4] = [28, 28, 30, 255];
/// The size of the title, in pixels (the em).
const TITLE_PX: f32 = 26.0;
/// The size of every other text, in pixels (the em).
const TEXT_PX: f32 = 17.0;
/// The pitch of the text lines: 1.35 times the text size.
const LINE_H: u32 = 23;
/// The room the title takes, from the top of the sheet.
const TITLE_H: u32 = 36;
/// The space between two segments on one line.
const GAP: f32 = 26.0;
/// The most panels a sheet shows without growing: processed, restored and one final.
const MIN_PANELS: u32 = 3;
const BRIGHT: [u8; 4] = [240, 240, 240, 255];
const LABEL: [u8; 4] = [190, 190, 190, 255];
const DIM: [u8; 4] = [150, 150, 150, 255];
const OUTLINE: [u8; 4] = [80, 80, 80, 255];
const ERROR: [u8; 4] = [230, 150, 150, 255];

static FONT_BYTES: &[u8] = include_bytes!("../../../assets/NotoSans-Regular.ttf");

/// The embedded font. `None` only if the bytes were damaged, and then no sheet is made.
fn font() -> Option<&'static FontRef<'static>> {
    static FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    FONT.get_or_init(|| FontRef::try_from_slice(FONT_BYTES).ok()).as_ref()
}

/// The sheet's width for `panels` picture panels.
pub const fn sheet_width_for(panels: u32) -> u32 {
    LABEL_W + panels * PANEL_W + (panels + 2) * PAD
}

/// The sheet's width with the least panels.
#[cfg(test)]
pub const fn sheet_width() -> u32 {
    sheet_width_for(MIN_PANELS)
}

/// The top of the first row for a header of `lines` text lines.
fn head_height(lines: usize) -> u32 {
    12 + TITLE_H + lines as u32 * LINE_H + PAD
}

/// How many picture panels the widest row of a run needs: the processed input, the restored stage and each candidate's final.
fn panels_in(run: &Value) -> u32 {
    let most =
        run["items"].as_array().into_iter().flatten().filter_map(|r| r["files"]["candidates"].as_array().map(|c| c.len() as u32)).max().unwrap_or(1);
    MIN_PANELS.max(2 + most)
}

/// The y of the first row, for the header this run's sheet has.
#[cfg(test)]
pub fn first_row_y(run: &Value) -> u32 {
    let font = font().expect("the embedded font reads");
    head_height(header_lines(font, run, sheet_width_for(panels_in(run))).len())
}

/// The distance from one row's top to the next.
pub const ROW_STEP: u32 = PANEL_H + CAPTION_H + PAD;

/// The rows' x offsets: the panels start here.
pub fn panel_x(i: u32) -> u32 {
    PAD + LABEL_W + PAD + i * (PANEL_W + PAD)
}

/// One line of text: segments that are kept whole, drawn side by side.
type Line = Vec<String>;

/// The header's text lines under the title. The values are separate segments, so a line breaks between them only.
fn header_lines(font: &FontRef<'_>, run: &Value, width: u32) -> Vec<Line> {
    let pod = &run["pod"];
    let t = &run["timings"];
    let show = |v: &Value| match v {
        Value::Null => "n/a".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let segments = [
        format!("workflow {}", show(&run["workflow"])),
        format!("card {} ({}, USD {}/h)", show(&pod["card"]), show(&pod["cloud"]), show(&pod["usd_per_hour"])),
        format!("boot {} s", show(&t["boot_s"])),
        format!("prepare {} s", show(&t["prepare_s"])),
        format!("spent USD {}", show(&run["usd_spent"])),
    ];
    wrap_segments(font, TEXT_PX, &segments, (width - 2 * PAD) as f32)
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
    let font = font().ok_or("the sheet font is damaged")?;
    let results = run["items"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Row<'_>> = results.iter().map(|r| Row { result: r, item: items.iter().find(|i| r["id"] == serde_json::json!(i.id)) }).collect();
    let width = sheet_width_for(panels_in(run));
    let head = header_lines(font, run, width);
    let top = head_height(head.len());
    let height = top + rows.len() as u32 * ROW_STEP + PAD;
    let mut img = Rgba::filled(width, height, BACKGROUND);
    draw_text(&mut img, font, TITLE_PX, PAD as f32, 12.0, "hoi4-imagegen run", BRIGHT);
    for (n, line) in head.iter().enumerate() {
        draw_line(&mut img, font, PAD as f32, (12 + TITLE_H + n as u32 * LINE_H) as f32, line, LABEL);
    }
    for (n, row) in rows.iter().enumerate() {
        let y = top + n as u32 * ROW_STEP;
        draw_row(&mut img, font, root, run, row, y);
    }
    let bytes = pixels::encode_png(&img).map_err(|e| e.to_string())?;
    let rel = format!("{PNG_DIR}/contact-sheet.png");
    write_file(root, &rel, &bytes)?;
    Ok(rel)
}

/// One picture panel of a row: its caption, and the file it shows.
struct Panel {
    caption: String,
    file: Option<String>,
}

/// The panels of a row: for a photo the processed input, the restored stage and a final per candidate, else the final.
fn panels_of(row: &Row<'_>) -> Vec<Panel> {
    let r = row.result;
    let file = |key: &str| r["files"][key].as_str().map(str::to_string);
    let mut out = Vec::new();
    if row.photo() {
        out.push(Panel { caption: "processed input".into(), file: file("processed_png") });
        out.push(Panel { caption: "restored".into(), file: file("restored_png") });
    }
    let caption = |seed: Option<u64>| match seed {
        Some(s) if row.photo() => format!("final, seed {s}"),
        _ => "final".to_string(),
    };
    let candidates = r["files"]["candidates"].as_array().filter(|c| !c.is_empty());
    match candidates {
        Some(list) => {
            for c in list {
                out.push(Panel { caption: caption(c["seed"].as_u64()), file: c["master_png"].as_str().map(str::to_string) });
            }
        }
        None => out.push(Panel { caption: caption(r["seed"].as_u64()), file: file("master_png") }),
    }
    out
}

fn draw_row(img: &mut Rgba, font: &FontRef<'_>, root: &Path, run: &Value, row: &Row<'_>, y: u32) {
    let r = row.result;
    let ok = r["ok"] == serde_json::json!(true);
    let name = row.item.map(|i| i.name.clone()).unwrap_or_else(|| r["id"].as_str().unwrap_or("?").to_string());
    let width = LABEL_W as f32;
    // each label is one segment, wide ones are cut with an ellipsis, and only a prompt or an error message wraps
    let mut lines: Vec<(Line, [u8; 4])> = Vec::new();
    let mut add = |segments: &[String], c: [u8; 4]| lines.extend(wrap_segments(font, TEXT_PX, segments, width).into_iter().map(|l| (l, c)));
    add(&[name, (if ok { "(ok)" } else { "(FAILED)" }).to_string()], BRIGHT);
    add(&[format!("variant {}", r["variant"]["name"].as_str().unwrap_or("default"))], LABEL);
    add(&[format!("model {}", r["model"].as_str().or(run["model"].as_str()).unwrap_or("n/a"))], LABEL);
    match r["seed"].as_u64() {
        Some(s) => add(&[format!("seed {s}")], LABEL),
        None => add(&["seed workflow default".to_string()], LABEL),
    }
    add(&[format!("mode {}", row.item.map(|i| i.mode.as_str()).unwrap_or("n/a"))], LABEL);
    if let Some(n) = r["candidates"].as_u64() {
        add(&[format!("candidates {n}")], LABEL);
    }
    add(&[format!("role {}", row.item.map(|i| i.role.as_str()).unwrap_or("n/a"))], LABEL);
    add(&[format!("render {} s", r["seconds"].as_f64().map(|s| s.to_string()).unwrap_or_else(|| "n/a".into()))], LABEL);
    let mut lines_of_text = |text: &str, c: [u8; 4], most: usize| {
        let mut w = wrap_words(font, TEXT_PX, text, width);
        w.truncate(most);
        lines.extend(w.into_iter().map(|l| (vec![l], c)));
    };
    if let Some(p) = row.item.and_then(|i| i.prompt.as_deref()).filter(|p| !p.is_empty()) {
        lines_of_text(&format!("prompt: {p}"), LABEL, usize::MAX);
    }
    if !ok {
        let msg = r["error"]["message"].as_str().unwrap_or("");
        lines_of_text(&format!("error: {msg}"), ERROR, 10);
    }
    let room = ((PANEL_H + CAPTION_H) / LINE_H) as usize;
    if lines.len() > room {
        lines.truncate(room);
        if let Some(last) = lines.last_mut() {
            last.0 = vec!["...".to_string()];
        }
    }
    for (n, (line, color)) in lines.iter().enumerate() {
        draw_line(img, font, PAD as f32, (y + n as u32 * LINE_H) as f32, line, *color);
    }
    let mut panels = panels_of(row);
    // a failed photo item shows its three boxes
    while !ok && row.photo() && panels.len() < 3 {
        panels.push(Panel { caption: "final".into(), file: None });
    }
    for (i, p) in panels.iter().enumerate() {
        let x = panel_x(i as u32);
        draw_text(img, font, TEXT_PX, x as f32, y as f32, &p.caption, DIM);
        match p.file.as_deref().and_then(|f| load_fit(&root.join(f))) {
            Some(pic) => img.paste(&pic, i64::from(x), i64::from(y + CAPTION_H)),
            None => empty_box(img, font, x, y + CAPTION_H, if ok { "not kept by this run" } else { "failed" }),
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

fn empty_box(img: &mut Rgba, font: &FontRef<'_>, x: u32, y: u32, reason: &str) {
    for dx in 0..PANEL_W {
        img.set_px(x + dx, y, OUTLINE);
        img.set_px(x + dx, y + PANEL_H - 1, OUTLINE);
    }
    for dy in 0..PANEL_H {
        img.set_px(x, y + dy, OUTLINE);
        img.set_px(x + PANEL_W - 1, y + dy, OUTLINE);
    }
    for (n, line) in wrap_words(font, TEXT_PX, reason, (PANEL_W - 20) as f32).iter().enumerate() {
        draw_text(img, font, TEXT_PX, (x + 10) as f32, (y + 10 + n as u32 * LINE_H) as f32, line, DIM);
    }
}

/// The scale at which one em is `px` pixels tall. (`ab_glyph`'s `PxScale` is the height of ascent plus descent, and its
/// `pt_to_px_scale` assumes 96 dpi, so neither is the em.)
fn scale_of(font: &FontRef<'_>, px: f32) -> PxScale {
    PxScale::from(px * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0))
}

/// The width of `s` in pixels at `px`, with the font's kerning.
fn measure(font: &FontRef<'_>, px: f32, s: &str) -> f32 {
    let sc = font.as_scaled(scale_of(font, px));
    let mut w = 0.0;
    let mut prev = None;
    for c in s.chars() {
        let id = sc.glyph_id(c);
        if let Some(p) = prev {
            w += sc.kern(p, id);
        }
        w += sc.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Whitespace and control characters become one space, and a character the font has no glyph for becomes `?`.
fn clean(font: &FontRef<'_>, s: &str) -> String {
    let spaced: String = s.chars().map(|c| if c.is_whitespace() || c.is_control() { ' ' } else { c }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(|c| if c == ' ' || font.glyph_id(c).0 != 0 { c } else { '?' }).collect()
}

/// `s` as it is when it fits `max` pixels, else its start with an ellipsis, so it is cut and never broken onto another line.
fn fit(font: &FontRef<'_>, px: f32, s: &str, max: f32) -> String {
    let s = clean(font, s);
    if measure(font, px, &s) <= max {
        return s;
    }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let cut: String = chars.iter().collect::<String>().trim_end().to_string() + "\u{2026}";
        if measure(font, px, &cut) <= max {
            return cut;
        }
    }
    "\u{2026}".to_string()
}

/// Lay segments out in lines of at most `max` pixels, breaking only between segments. A segment wider than a line is cut
/// with an ellipsis.
fn wrap_segments(font: &FontRef<'_>, px: f32, segments: &[String], max: f32) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut cur: Line = Vec::new();
    let mut used = 0.0;
    for seg in segments {
        let seg = fit(font, px, seg, max);
        if seg.is_empty() {
            continue;
        }
        let w = measure(font, px, &seg);
        if cur.is_empty() {
            cur.push(seg);
            used = w;
        } else if used + GAP + w <= max {
            used += GAP + w;
            cur.push(seg);
        } else {
            out.push(std::mem::replace(&mut cur, vec![seg]));
            used = w;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Break text at spaces into lines of at most `max` pixels. A word wider than a line is cut with an ellipsis.
fn wrap_words(font: &FontRef<'_>, px: f32, s: &str, max: f32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in clean(font, s).split(' ').filter(|w| !w.is_empty()) {
        let word = fit(font, px, word, max);
        if cur.is_empty() {
            cur = word;
            continue;
        }
        let joined = format!("{cur} {word}");
        if measure(font, px, &joined) <= max {
            cur = joined;
        } else {
            out.push(std::mem::replace(&mut cur, word));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Draw a line's segments from `x`, `GAP` apart.
fn draw_line(img: &mut Rgba, font: &FontRef<'_>, x: f32, y: f32, line: &Line, color: [u8; 4]) {
    let mut cx = x;
    for seg in line {
        draw_text(img, font, TEXT_PX, cx, y, seg, color);
        cx += measure(font, TEXT_PX, seg) + GAP;
    }
}

/// Draw `s` with its top at `y`, anti-aliased: each glyph's coverage is blended over what is there. Pixels outside the image
/// are skipped.
fn draw_text(img: &mut Rgba, font: &FontRef<'_>, px: f32, x: f32, y: f32, s: &str, color: [u8; 4]) {
    let sc = font.as_scaled(scale_of(font, px));
    let baseline = y + sc.ascent();
    let mut cx = x;
    let mut prev = None;
    for c in clean(font, s).chars() {
        let id = sc.glyph_id(c);
        if let Some(p) = prev {
            cx += sc.kern(p, id);
        }
        let glyph = id.with_scale_and_position(sc.scale(), point(cx, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            let b = outline.px_bounds();
            outline.draw(|gx, gy, coverage| {
                let (ix, iy) = (b.min.x as i64 + i64::from(gx), b.min.y as i64 + i64::from(gy));
                if ix < 0 || iy < 0 || ix >= i64::from(img.width) || iy >= i64::from(img.height) {
                    return;
                }
                let a = coverage.clamp(0.0, 1.0) * f32::from(color[3]) / 255.0;
                let under = img.px(ix as u32, iy as u32);
                let mix = |f: u8, u: u8| (f32::from(f) * a + f32::from(u) * (1.0 - a)).round() as u8;
                img.set_px(ix as u32, iy as u32, [mix(color[0], under[0]), mix(color[1], under[1]), mix(color[2], under[2]), 255]);
            });
        }
        cx += sc.h_advance(id);
        prev = Some(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f() -> &'static FontRef<'static> {
        font().expect("the embedded font reads")
    }

    fn segs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_embedded_font_reads_and_the_widths_are_what_the_docs_say() {
        assert!(measure(f(), TEXT_PX, "workflow") > 40.0 && measure(f(), TEXT_PX, "workflow") < 100.0);
        assert!(measure(f(), TEXT_PX, "iiii") < measure(f(), TEXT_PX, "MMMM"), "a proportional font");
        assert_eq!(sheet_width(), 1361);
        assert_eq!(sheet_width_for(4), 1361 + 315 + 16);
    }

    #[test]
    fn a_header_line_breaks_between_segments_and_never_inside_one() {
        let segments =
            segs(&["workflow comfyui-hoi4-portraits@v1.0.4", "card NVIDIA RTX A5000 (COMMUNITY, USD 0.17/h)", "boot 41 s", "spent USD 0.0123"]);
        // a width that holds the first segment alone, the second alone, and the two short ones together
        let w = measure(f(), TEXT_PX, &segments[1]) + 4.0;
        let lines = wrap_segments(f(), TEXT_PX, &segments, w);
        assert!(lines.len() >= 3, "{lines:?}");
        let flat: Vec<&String> = lines.iter().flatten().collect();
        assert_eq!(flat, segments.iter().collect::<Vec<_>>(), "every segment appears whole and in order");
        for line in &lines {
            let used: f32 = line.iter().map(|s| measure(f(), TEXT_PX, s)).sum::<f32>() + GAP * (line.len() - 1) as f32;
            assert!(used <= w + 0.01, "{line:?} is {used} px in {w}");
        }
        assert!(lines.iter().all(|l| !l.iter().any(|s| s.ends_with("USD") || s == "0.17/h)")), "no value is split from its label: {lines:?}");
    }

    #[test]
    fn a_label_stays_on_one_line_and_a_word_wider_than_the_column_is_cut_with_an_ellipsis() {
        let col = LABEL_W as f32;
        let one = wrap_segments(f(), TEXT_PX, &segs(&["seed 757254001619850"]), col);
        assert_eq!(one, vec![segs(&["seed 757254001619850"])]);
        let long = "x".repeat(80);
        let cut = wrap_words(f(), TEXT_PX, &format!("prompt: {long} end"), col);
        assert_eq!(cut.len(), 3, "the label, the cut word on its own line, the last word: {cut:?}");
        assert_eq!((cut[0].as_str(), cut[2].as_str()), ("prompt:", "end"));
        let joined = cut.join(" ");
        assert!(joined.contains('\u{2026}') && !joined.contains(&"x".repeat(80)), "{cut:?}");
        assert!(cut.iter().all(|l| measure(f(), TEXT_PX, l) <= col));
        assert_eq!(fit(f(), TEXT_PX, "short", col), "short");
    }

    #[test]
    fn words_wrap_at_spaces_by_measured_width_and_odd_characters_become_a_question_mark() {
        let text = "a hoi4_portrait style marshal in a grey greatcoat with a fur hat and medals";
        let lines = wrap_words(f(), TEXT_PX, text, 200.0);
        assert!(lines.len() >= 3, "{lines:?}");
        assert_eq!(lines.join(" "), text);
        assert!(lines.iter().all(|l| measure(f(), TEXT_PX, l) <= 200.0));
        assert_eq!(clean(f(), "a\tb\u{1F600}"), "a b?");
    }

    #[test]
    fn text_is_drawn_anti_aliased() {
        let mut img = Rgba::filled(120, 40, BACKGROUND);
        draw_text(&mut img, f(), TEXT_PX, 4.0, 4.0, "Hog", BRIGHT);
        let mut inks = std::collections::BTreeSet::new();
        for y in 0..40 {
            for x in 0..120 {
                inks.insert(img.px(x, y)[0]);
            }
        }
        assert!(inks.len() > 6, "partial coverage gives in-between greys, got {} values", inks.len());
        assert!(inks.contains(&BACKGROUND[0]) && inks.iter().any(|v| *v > 200));
    }
}
