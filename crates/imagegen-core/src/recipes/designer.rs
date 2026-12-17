//! Equipment designer art: the blueprint drawing of a tank chassis or plane airframe, the steel-blue module icon and
//! the ship hull top view with its drop shadow.
//!
//! **What vanilla shows** (HOI4 1.20.1.0, `gfx/interface/equipmentdesigner/`, measured by the tests below):
//!
//! * **Blueprints** (`GFX_TC_*`, 371 files, all 508x248, uncompressed BGRA). Every visible pixel is pure white
//!   (255, 255, 255): the lines are pale through alpha, median 160 for tanks and 138 for planes. The lines are thicker
//!   than a special project icon's: the shorter run through a pixel of alpha 128 and up is 3.5 px (tanks) and 2.8 px
//!   (planes) in the median. Tanks are denser (summed alpha 8.0 percent of the canvas, 13.4 percent visible) than planes
//!   (4.5 and 8.2 percent). A tank stands on one ground line: the lowest visible row is 210 in the median and in 36 of
//!   41 sampled files 209 or 210, its box 68 by 60 percent of the canvas. A plane is centred (centre 254, 123) in a
//!   box of 80 by 55 percent.
//! * **Module icons** (`GFX_EMI_*`, `GFX_SMI_*`, 331 files; 56x42 for tanks and planes, 76x42 for ships). One cold
//!   steel-blue metal render of the part: an opaque pixel's colour is a fixed function of its luminance, blue minus
//!   red about 44 through the middle tones (luminance 96 to 111 is RGB 83, 110, 128), and the luminance runs from 5
//!   (5th percentile) through 94 (median) to 210 (95th percentile). The part fills the canvas: median margins 7, 3, 0, 0
//!   px (left, top, right, bottom).
//! * **Hull top views** (`GFX_SD_tv_*`, 6 files, 508x248). The hull seen from straight above, bow to the right, about
//!   90 percent of the width and 30 percent of the height, centred near y 121, with a pure black drop shadow (alpha
//!   about 135 on its plateau) that reaches about 10 px below the hull and a few pixels to the right.
//!
//! Everything is a pure function of the pixels and the parameters, deterministic on every platform.

use crate::error::{Error, Result};
use crate::pixels::Rgba;
use crate::recipes::line_art::{line_art_with, LineStyle};
use crate::recipes::unit_art::{gaussian, Plane};

/// Version of the designer recipes (bump when an output could change).
pub const RECIPE_VERSION: u32 = 1;

/// Vanilla's blueprint canvas.
pub const BLUEPRINT_CANVAS: [u32; 2] = [508, 248];

/// The lowest visible row of a vanilla tank blueprint: the ground line the tracks stand on.
pub const GROUND_ROW: u32 = 210;

/// A tank chassis: the drawing stands on vanilla's ground line. Fitted to vanilla's 81 tank blueprints.
pub const TANK_STYLE: LineStyle = LineStyle {
    fit_box: [0.74, 0.62],
    supersample: 2,
    edge_sigma: 2.2,
    inner_gain: 2.5,
    edge_ramp: [0.10, 0.42, 225.0],
    line_ramp: [0.08, 0.80, 250.0],
    rgb: [255, 255, 255],
    ink: [0.065, 0.080, 0.115],
    line_like_share: 0.12,
    thin_px: 2.5,
};

/// A plane airframe: the drawing is centred. Fitted to vanilla's 290 plane blueprints.
pub const PLANE_STYLE: LineStyle = LineStyle {
    fit_box: [0.84, 0.58],
    supersample: 2,
    edge_sigma: 1.8,
    inner_gain: 2.5,
    edge_ramp: [0.12, 0.48, 215.0],
    line_ramp: [0.08, 0.80, 245.0],
    rgb: [255, 255, 255],
    ink: [0.029, 0.045, 0.065],
    line_like_share: 0.12,
    thin_px: 2.0,
};

/// Whether an equipment type key names a tank chassis (its drawing stands on the ground line) rather than an airframe
/// (centred). Vanilla's tank types are all `*_chassis` (`light_tank_chassis`, `modern_tank_destroyer_chassis`).
pub fn is_ground_vehicle(asset: &str) -> bool {
    let a = asset.to_ascii_lowercase();
    a.contains("chassis") || a.contains("tank")
}

/// The style of a blueprint.
pub fn blueprint_style(ground: bool) -> &'static LineStyle {
    if ground {
        &TANK_STYLE
    } else {
        &PLANE_STYLE
    }
}

/// Move every pixel by `dy` rows (positive is down), clearing what moves in.
fn shift_rows(img: &Rgba, dy: i64) -> Rgba {
    let mut out = Rgba::new(img.width, img.height);
    out.paste(img, 0, dy);
    out
}

/// The blueprint drawing of `img` on a transparent `width` x `height` canvas in vanilla's look: pure white lines
/// whose alpha makes them pale. With `ground` (a tank chassis) the drawing stands on vanilla's ground line, scaled
/// with the canvas height; otherwise it is centred.
pub fn blueprint(img: &Rgba, width: u32, height: u32, ground: bool) -> Result<Rgba> {
    let drawn = line_art_with(img, width, height, blueprint_style(ground))?;
    if !ground {
        return Ok(drawn);
    }
    let b = drawn.alpha_bbox(16).ok_or_else(|| Error::Image("the blueprint has no visible line".into()))?;
    let ground_row = (f64::from(GROUND_ROW) * f64::from(height) / f64::from(BLUEPRINT_CANVAS[1])).round() as i64;
    let dy = ground_row + 1 - i64::from(b[3]);
    // never push the top of the drawing off the canvas
    let dy = dy.max(-i64::from(b[1]));
    Ok(shift_rows(&drawn, dy))
}

/// The enlargement [`blueprint`] applies.
pub fn blueprint_fit_scale(img: &Rgba, width: u32, height: u32, ground: bool) -> Option<f64> {
    let style = blueprint_style(ground);
    let b = img.alpha_bbox(16).filter(|_| img.has_transparency()).unwrap_or([0, 0, img.width, img.height]);
    let (sw, sh) = (f64::from((b[2] - b[0]).max(1)), f64::from((b[3] - b[1]).max(1)));
    Some((f64::from(width) * style.fit_box[0] / sw).min(f64::from(height) * style.fit_box[1] / sh))
}

/// Vanilla's module icon colour by luminance: the mean RGB of opaque, not orange pixels in 16-step luminance bins
/// (bin centre, then R, G, B), over all 331 module icons.
pub const STEEL_RAMP: [[f64; 4]; 16] = [
    [7.5, 0.9, 5.1, 15.6],
    [23.5, 7.3, 28.8, 46.1],
    [39.5, 19.3, 46.2, 63.3],
    [55.5, 35.7, 62.2, 78.8],
    [71.5, 51.9, 77.9, 94.5],
    [87.5, 67.7, 94.1, 111.3],
    [103.5, 83.1, 110.2, 127.8],
    [119.5, 98.3, 126.1, 144.4],
    [135.5, 114.0, 141.9, 160.0],
    [151.5, 130.3, 157.9, 175.5],
    [167.5, 147.0, 173.8, 190.6],
    [183.5, 163.9, 189.4, 205.4],
    [199.5, 181.1, 205.2, 219.8],
    [215.5, 198.2, 220.6, 234.1],
    [231.5, 215.5, 236.2, 247.6],
    [247.5, 247.2, 253.1, 254.2],
];

/// Vanilla module icon luminance at the 5th, 50th and 95th percentile of opaque pixels.
pub const STEEL_LUMA: [f64; 3] = [5.0, 94.0, 210.0];

fn luma(p: [u8; 4]) -> f64 {
    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
}

/// The steel colour of a luminance, interpolated on [`STEEL_RAMP`].
pub fn steel_colour(l: f64) -> [u8; 3] {
    let l = l.clamp(0.0, 255.0);
    let r = &STEEL_RAMP;
    let (lo, hi) = if l <= r[0][0] {
        (r[0], r[0])
    } else if l >= r[15][0] {
        (r[15], r[15])
    } else {
        let i = r.iter().position(|b| b[0] > l).unwrap_or(15);
        (r[i - 1], r[i])
    };
    let t = if hi[0] > lo[0] { (l - lo[0]) / (hi[0] - lo[0]) } else { 0.0 };
    let c = |k: usize| (lo[k] + (hi[k] - lo[k]) * t).round().clamp(0.0, 255.0) as u8;
    [c(1), c(2), c(3)]
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

/// Module icons: every visible pixel recoloured on vanilla's steel-blue ramp, after its luminance is stretched so the
/// subject's 5th, 50th and 95th percentile land on vanilla's (a piecewise linear map). Alpha is kept.
pub fn steel_tint(img: &Rgba) -> Result<Rgba> {
    let mut ls: Vec<f64> = img.data.chunks_exact(4).filter(|p| p[3] >= 128).map(|p| luma([p[0], p[1], p[2], p[3]])).collect();
    if ls.is_empty() {
        return Err(Error::Image("the module icon has no solid subject to recolour".into()));
    }
    ls.sort_by(f64::total_cmp);
    let src = [percentile(&ls, 0.05), percentile(&ls, 0.5), percentile(&ls, 0.95)];
    let map = |l: f64| -> f64 {
        let (a, b, c) = (src[0], src[1].max(src[0] + 1.0), src[2].max(src[1].max(src[0] + 1.0) + 1.0));
        if l <= b {
            STEEL_LUMA[0] + (l - a) * (STEEL_LUMA[1] - STEEL_LUMA[0]) / (b - a)
        } else {
            STEEL_LUMA[1] + (l - b) * (STEEL_LUMA[2] - STEEL_LUMA[1]) / (c - b)
        }
    };
    let mut out = img.clone();
    for p in out.data.chunks_exact_mut(4) {
        if p[3] == 0 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
            continue;
        }
        let c = steel_colour(map(luma([p[0], p[1], p[2], p[3]])));
        p[..3].copy_from_slice(&c);
    }
    Ok(out)
}

/// The box a hull is fitted into on vanilla's 508x248 top view canvas, as shares of the canvas: about 90 percent of
/// the width and 30 percent of the height (the opaque hull of the six vanilla top views spans 0.79 to 0.96 of the
/// width and 0.20 to 0.30 of the height).
pub const HULL_BOX: [f64; 2] = [0.90, 0.30];

/// Vanilla's hull shadow: offset right and down in pixels, blur, and alpha on its plateau.
pub const HULL_SHADOW: HullShadow = HullShadow { offset: [3, 7], sigma: 2.0, alpha: 135.0 };

/// The drop shadow under a hull top view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HullShadow {
    /// Offset right and down, in pixels.
    pub offset: [i64; 2],
    /// Blur of the shadow's edge.
    pub sigma: f64,
    /// Alpha of the shadow where the hull is fully over it.
    pub alpha: f64,
}

/// The hull's box in pixels on a canvas.
pub fn hull_box(canvas: [u32; 2]) -> [u32; 2] {
    [(f64::from(canvas[0]) * HULL_BOX[0]).round() as u32, (f64::from(canvas[1]) * HULL_BOX[1]).round() as u32]
}

/// Hull top views: vanilla's black drop shadow laid under the fitted hull. The hull itself is not changed; the
/// shadow is its alpha moved by [`HULL_SHADOW`]'s offset, blurred, at its alpha.
pub fn hull_shadow(img: &Rgba) -> Result<Rgba> {
    let (w, h) = (img.width as usize, img.height as usize);
    if img.alpha_bbox(16).is_none() {
        return Err(Error::Image("the top view has no visible hull to cast a shadow".into()));
    }
    let s = HULL_SHADOW;
    let mut mask = Plane::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (x as i64 - s.offset[0], y as i64 - s.offset[1]);
            if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h {
                mask.v[y * w + x] = f32::from(img.alpha(sx as u32, sy as u32)) / 255.0;
            }
        }
    }
    let blurred = gaussian(&mask, s.sigma);
    let mut out = Rgba::new(img.width, img.height);
    for (i, v) in blurred.v.iter().enumerate() {
        let a = (f64::from(*v) * s.alpha).round().clamp(0.0, 255.0) as u8;
        if a > 0 {
            out.data[i * 4 + 3] = a;
        }
    }
    out.paste_over(img, 0, 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipes::line_art::line_stats;
    use crate::resize::resize_lanczos3;

    fn game() -> std::path::PathBuf {
        std::env::var("HOI4_GAME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| "C:/Program Files (x86)/Steam/steamapps/common/Hearts of Iron IV".into())
    }

    /// Vanilla files of a folder (recursive) whose name passes `keep`, decoded, every `step`th.
    fn vanilla(rel: &str, keep: fn(&str) -> bool, step: usize) -> Vec<(String, Rgba)> {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(d) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dds")) {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(&game().join(rel), &mut files);
        files.sort();
        files
            .iter()
            .filter(|p| keep(&p.file_name().unwrap().to_string_lossy()))
            .step_by(step.max(1))
            .filter_map(|p| Some((p.file_name()?.to_string_lossy().to_string(), crate::dds::decode(&std::fs::read(p).ok()?).ok()?)))
            .collect()
    }

    /// What a model returns when it ignores "line art": vanilla's drawing closed into a body, filled with a shaded
    /// grey and its own lines as darker detail, four times larger, on transparency.
    fn as_render(f: &Rgba) -> Rgba {
        let (w, h) = (f.width as usize, f.height as usize);
        let ink: Vec<bool> = f.data.chunks_exact(4).map(|p| p[3] >= 40).collect();
        let mut grown = ink.clone();
        for _ in 0..3 {
            let prev = grown.clone();
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    grown[i] = prev[i] || (x > 0 && prev[i - 1]) || (x + 1 < w && prev[i + 1]) || (y > 0 && prev[i - w]) || (y + 1 < h && prev[i + w]);
                }
            }
        }
        let mut outside = vec![false; w * h];
        let mut stack: Vec<usize> = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1])).collect();
        while let Some(i) = stack.pop() {
            if outside[i] || grown[i] {
                continue;
            }
            outside[i] = true;
            let (x, y) = (i % w, i / w);
            if x > 0 {
                stack.push(i - 1);
            }
            if x + 1 < w {
                stack.push(i + 1);
            }
            if y > 0 {
                stack.push(i - w);
            }
            if y + 1 < h {
                stack.push(i + w);
            }
        }
        let mut r = Rgba::new(f.width, f.height);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if !outside[i] {
                    let l = if ink[i] { 70.0 } else { 175.0 - 60.0 * y as f64 / h as f64 };
                    r.set_px(x as u32, y as u32, [l as u8, l as u8, l as u8, 255]);
                }
            }
        }
        resize_lanczos3(&r, f.width * 4, f.height * 4).unwrap()
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    }

    /// A synthetic tank: hull, turret, gun and road wheels as a shaded grey render on transparency.
    pub(crate) fn synthetic_tank() -> Rgba {
        let (w, h) = (1200u32, 520u32);
        let mut img = Rgba::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (f64::from(x), f64::from(y));
                let hull = (150.0..1000.0).contains(&u) && (260.0..400.0).contains(&v);
                let turret = (420.0..760.0).contains(&u) && (170.0..260.0).contains(&v);
                let gun = (760.0..1150.0).contains(&u) && (200.0..222.0).contains(&v);
                let wheel = (0..6).any(|k| ((u - (260.0 + 130.0 * f64::from(k))).powi(2) + (v - 430.0).powi(2)).sqrt() < 55.0);
                if hull || turret || gun || wheel {
                    let rim = wheel && (0..6).any(|k| ((u - (260.0 + 130.0 * f64::from(k))).powi(2) + (v - 430.0).powi(2)).sqrt() > 40.0);
                    let l = if rim { 60.0 } else { 185.0 - 80.0 * v / f64::from(h) };
                    img.set_px(x, y, [l as u8, l as u8, l as u8, 255]);
                }
            }
        }
        img
    }

    #[test]
    fn a_tank_render_becomes_white_lines_standing_on_the_ground_line() {
        let out = blueprint(&synthetic_tank(), 508, 248, true).unwrap();
        assert_eq!((out.width, out.height), (508, 248));
        let b = out.alpha_bbox(16).unwrap();
        assert_eq!(b[3] - 1, GROUND_ROW, "the tracks stand on vanilla's ground line: {b:?}");
        let s = line_stats(&out);
        assert_eq!(s.off_white, 0.0);
        assert!(s.line_width >= 1.5 && s.line_width <= 5.0, "{s:?}");
        let filled = out.data.chunks_exact(4).filter(|p| p[3] >= 250).count() as f64 / (508.0 * 248.0);
        assert!(filled < 0.06, "lines, not filled bodies: {filled}");
        assert_eq!(out, blueprint(&synthetic_tank(), 508, 248, true).unwrap(), "deterministic");
        // an airframe is centred instead
        let plane = blueprint(&synthetic_tank(), 508, 248, false).unwrap();
        let p = plane.alpha_bbox(16).unwrap();
        assert!(((p[1] + p[3]) as i64 - 248).abs() <= 3, "centred: {p:?}");
        assert!(is_ground_vehicle("iron_pact_heavy_tank_chassis") && !is_ground_vehicle("iron_pact_medium_plane_airframe"));
    }

    #[test]
    fn steel_tint_puts_every_pixel_on_vanillas_ramp() {
        let mut img = Rgba::new(56, 42);
        for y in 4..40 {
            for x in 3..54 {
                let l = (40 + x * 3) as u8;
                img.set_px(x, y, [l, l.saturating_sub(30), 20, 255]);
            }
        }
        let out = steel_tint(&img).unwrap();
        let mut ls = Vec::new();
        for p in out.data.chunks_exact(4).filter(|p| p[3] == 255) {
            let l = luma([p[0], p[1], p[2], 255]);
            ls.push(l);
            let want = steel_colour(l);
            for k in 0..3 {
                assert!((i32::from(p[k]) - i32::from(want[k])).abs() <= 3, "{p:?} vs {want:?}");
            }
            assert!(i32::from(p[2]) >= i32::from(p[0]), "steel blue, never warm: {p:?}");
        }
        ls.sort_by(f64::total_cmp);
        assert!((percentile(&ls, 0.5) - STEEL_LUMA[1]).abs() < 12.0, "{}", percentile(&ls, 0.5));
        assert_eq!(out.alpha(0, 0), 0);
        assert!(steel_tint(&Rgba::new(8, 8)).is_err());
    }

    #[test]
    fn a_hull_gets_vanillas_black_shadow_below_and_right() {
        let mut img = Rgba::new(508, 248);
        for y in 100..150 {
            for x in 30..480 {
                img.set_px(x, y, [120, 125, 118, 255]);
            }
        }
        let out = hull_shadow(&img).unwrap();
        assert_eq!(out.px(200, 120), [120, 125, 118, 255], "the hull is unchanged");
        let below: Vec<u8> = (150..162).map(|y| out.alpha(200, y)).collect();
        assert!(below[2] >= 110 && below[2] <= 140, "plateau near vanilla's 135: {below:?}");
        assert!(below[11] < 20, "the shadow ends about 10 px below: {below:?}");
        assert_eq!(out.px(200, 153)[..3], [0, 0, 0]);
        assert_eq!(out.alpha(200, 95), 0, "no shadow above the hull");
    }

    // ------------------------------------------------------------ against the installed game

    /// The recipe's blueprints, made from shaded renders of vanilla's own tank and plane blueprints, are as dense, as
    /// pale, as thick and placed like vanilla's, and pure white.
    #[test]
    fn blueprints_are_close_to_vanilla_on_vanillas_own_subjects() {
        let tanks = vanilla("gfx/interface/equipmentdesigner/tanks", |n| n.ends_with("_blueprint.dds"), 4);
        let planes = vanilla("gfx/interface/equipmentdesigner/planes", |n| n.chars().rev().nth(4).is_some_and(|c| c.is_ascii_digit()), 12);
        if tanks.len() < 10 || planes.len() < 10 {
            eprintln!("SKIPPED blueprints vs vanilla: Hearts of Iron IV not found (set HOI4_GAME_DIR)");
            return;
        }
        let mut report = String::new();
        let mut off = Vec::new();
        for (kind, files, ground) in [("tank", &tanks, true), ("plane", &planes, false)] {
            let files: Vec<&(String, Rgba)> = files.iter().filter(|(_, f)| (f.width, f.height) == (508, 248) && f.alpha_bbox(16).is_some()).collect();
            let van: Vec<_> = files.iter().map(|(_, f)| line_stats(f)).collect();
            let ours: Vec<_> = files.iter().map(|(_, f)| line_stats(&blueprint(&as_render(f), 508, 248, ground).unwrap())).collect();
            type Row = (&'static str, fn(&crate::recipes::line_art::LineStats) -> f64, f64);
            let rows: [Row; 6] = [
                ("ink", |s| s.ink, 0.02),
                ("visible", |s| s.visible, 0.04),
                ("alpha median", |s| s.alpha_median, 30.0),
                ("line width", |s| s.line_width, 1.0),
                ("span width", |s| s.span[0], 0.08),
                ("span height", |s| s.span[1], 0.08),
            ];
            report.push_str(&format!("{kind} ({} files):\n", files.len()));
            for (name, g, tol) in rows {
                let (v, o) = (median(van.iter().map(g).collect()), median(ours.iter().map(g).collect()));
                report.push_str(&format!("  {name}: vanilla {v:.3}, ours {o:.3} (tolerance {tol})\n"));
                if (v - o).abs() > tol {
                    off.push(format!("{kind}: {name}"));
                }
            }
            assert!(ours.iter().all(|s| s.off_white == 0.0));
            if ground {
                let bottoms: Vec<f64> = files.iter().map(|(_, f)| f64::from(blueprint(&as_render(f), 508, 248, true).unwrap().alpha_bbox(16).unwrap()[3] - 1)).collect();
                assert!(bottoms.iter().all(|b| *b == f64::from(GROUND_ROW)), "{bottoms:?}");
            }
        }
        eprintln!("blueprints vs vanilla, medians\n{report}");
        assert!(off.is_empty(), "outside the tolerance: {off:?}\n{report}");
    }

    /// Vanilla's module icons, turned grey and tinted again, come back on vanilla's ramp: the colour of a luminance
    /// is within a few steps of vanilla's own.
    #[test]
    fn steel_tint_matches_vanillas_module_icons() {
        let files = vanilla("gfx/interface/equipmentdesigner/tanks/modules", |_| true, 3);
        if files.len() < 10 {
            eprintln!("SKIPPED steel tint vs vanilla: Hearts of Iron IV not found (set HOI4_GAME_DIR)");
            return;
        }
        let mut errs = Vec::new();
        for (_, f) in &files {
            let grey = crate::process::apply(f, &crate::process::Op::Grayscale).unwrap();
            let out = steel_tint(&grey).unwrap();
            for (a, b) in f.data.chunks_exact(4).zip(out.data.chunks_exact(4)) {
                // skip the orange tier numerals and badges, which are not steel
                if a[3] == 255 && i32::from(a[0]) - i32::from(a[2]) <= 40 {
                    errs.push((0..3).map(|k| (f64::from(a[k]) - f64::from(b[k])).abs()).sum::<f64>() / 3.0);
                }
            }
        }
        let m = median(errs);
        eprintln!("steel tint vs vanilla module icons: median channel difference {m:.1} over {} files", files.len());
        assert!(m < 28.0, "{m}");
    }

    /// The hull fit and shadow give a top view placed like vanilla's.
    #[test]
    fn hull_shadow_is_like_vanillas() {
        let files = vanilla("gfx/interface/equipmentdesigner/naval/topviews", |n| n.starts_with("topview_"), 1);
        if files.len() < 6 {
            eprintln!("SKIPPED hull shadow vs vanilla: Hearts of Iron IV not found (set HOI4_GAME_DIR)");
            return;
        }
        for (name, f) in &files {
            // the hull alone: vanilla's opaque pixels
            let mut hull = f.clone();
            for p in hull.data.chunks_exact_mut(4) {
                if p[3] < 250 {
                    p.copy_from_slice(&[0, 0, 0, 0]);
                }
            }
            let ours = hull_shadow(&hull).unwrap();
            let semi = |img: &Rgba| img.data.chunks_exact(4).filter(|p| p[3] > 8 && p[3] < 250).count() as f64;
            let ratio = semi(&ours) / semi(f);
            eprintln!("{name}: shadow pixels ours / vanilla {ratio:.2}");
            assert!((0.6..=1.6).contains(&ratio), "{name}: {ratio}");
        }
    }
}
