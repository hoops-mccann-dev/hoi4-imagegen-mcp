//! The equipment designer families from plan to install: tank_blueprint with its slot highlights,
//! airframe_blueprint, equipment_module_icon with its tier numeral, ship_hull_topview and ship_module_piece with its
//! highlight, and the 131x52 tank designer picture made by the technology family.
//!
//! SYNTHETIC: provider replies come from the fixture transport and are drawn by these tests (a shaded tank render, a
//! shaded aircraft, a warm-coloured gun part and a hull seen from above), not Paradox files.

mod common;

use common::*;
use imagegen_core::dds;
use imagegen_core::family::Family;
use imagegen_core::pixels::{decode, encode_png, DecodeLimits, Rgba};
use imagegen_core::plan::PlanRequest;
use imagegen_mcp::api::GroupFollowUp;
use serde_json::{json, Value};

/// A shaded grey tank seen from the side on transparency: hull, turret, gun and six road wheels.
fn tank_png() -> Vec<u8> {
    let (w, h) = (1200u32, 520u32);
    let mut img = Rgba::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (f64::from(x), f64::from(y));
            let hull = (150.0..1000.0).contains(&u) && (260.0..400.0).contains(&v);
            let turret = (420.0..760.0).contains(&u) && (170.0..260.0).contains(&v);
            let gun = (760.0..1150.0).contains(&u) && (200.0..222.0).contains(&v);
            let d = |k: u32| ((u - (260.0 + 130.0 * f64::from(k))).powi(2) + (v - 430.0).powi(2)).sqrt();
            let wheel = (0..6).any(|k| d(k) < 55.0);
            if hull || turret || gun || wheel {
                let rim = wheel && (0..6).any(|k| d(k) > 40.0 && d(k) < 55.0);
                let l = if rim { 60.0 } else { 185.0 - 80.0 * v / f64::from(h) };
                img.set_px(x, y, [l as u8, l as u8, l as u8, 255]);
            }
        }
    }
    encode_png(&img).unwrap()
}

/// A shaded aircraft side view on a flat light background (opaque, as a model often returns it).
fn plane_png() -> Vec<u8> {
    let (w, h) = (1400u32, 600u32);
    let mut img = Rgba::filled(w, h, [235, 235, 235, 255]);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (f64::from(x), f64::from(y));
            let fuselage = ((u - 700.0) / 560.0).powi(2) + ((v - 300.0) / 60.0).powi(2) < 1.0;
            let wing = (560.0..860.0).contains(&u) && (310.0..340.0).contains(&v);
            let tail = (150.0..260.0).contains(&u) && (150.0..300.0).contains(&v) && v > 300.0 - (u - 150.0) * 1.4;
            let canopy = ((u - 820.0) / 90.0).powi(2) + ((v - 245.0) / 35.0).powi(2) < 1.0;
            if fuselage || wing || tail || canopy {
                let l = if canopy { 90.0 } else { 150.0 - 40.0 * (v - 240.0) / 120.0 };
                img.set_px(x, y, [l as u8, l as u8, (l + 6.0) as u8, 255]);
            }
        }
    }
    encode_png(&img).unwrap()
}

/// A warm brown gun part with light and shade, on transparency: the recipe must make it vanilla's steel blue.
fn gun_part_png() -> Vec<u8> {
    let (w, h) = (900u32, 680u32);
    let mut img = Rgba::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (f64::from(x), f64::from(y));
            let barrel = (300.0..860.0).contains(&u) && (250.0..300.0).contains(&v);
            let mantlet = (120.0..340.0).contains(&u) && (180.0..420.0).contains(&v);
            let base = (80.0..420.0).contains(&u) && (420.0..560.0).contains(&v);
            if barrel || mantlet || base {
                let l = 60.0 + 160.0 * (1.0 - v / f64::from(h)) + if barrel { 30.0 } else { 0.0 };
                img.set_px(x, y, [(l * 1.0) as u8, (l * 0.7) as u8, (l * 0.4) as u8, 255]);
            }
        }
    }
    encode_png(&img).unwrap()
}

/// A gun mount seen from above, turret round and barrels to the right, on transparency (a light battery).
fn mount_png() -> Vec<u8> {
    let (w, h) = (300u32, 600u32);
    let mut img = Rgba::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (f64::from(x), f64::from(y));
            let turret = ((u - 150.0).powi(2) + (v - 300.0).powi(2)).sqrt() < 110.0;
            let barrel = (150.0..290.0).contains(&u) && ((v - 270.0).abs() < 12.0 || (v - 330.0).abs() < 12.0);
            if turret || barrel {
                let l = if barrel { 70.0 } else { 150.0 - 0.3 * (v - 300.0).abs() };
                img.set_px(x, y, [l as u8, l as u8, (l + 4.0) as u8, 255]);
            }
        }
    }
    encode_png(&img).unwrap()
}

/// A painted hull seen from above, bow to the right, on transparency.
fn hull_png() -> Vec<u8> {
    let (w, h) = (1500u32, 400u32);
    let mut img = Rgba::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (f64::from(x), f64::from(y));
            let half = if u < 1150.0 { 70.0 } else { 70.0 * (1400.0 - u).max(0.0) / 250.0 };
            if (60.0..1400.0).contains(&u) && (v - 200.0).abs() < half {
                let deck = (v - 200.0).abs() < half - 8.0;
                let mount = [(400.0, 200.0), (900.0, 200.0)].iter().any(|(cx, cy)| ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() < 30.0);
                let c = if mount {
                    [60, 62, 64]
                } else if deck {
                    [120, 112, 96]
                } else {
                    [95, 100, 104]
                };
                img.set_px(x, y, [c[0], c[1], c[2], 255]);
            }
        }
    }
    encode_png(&img).unwrap()
}

fn generate(h: &Harness, family: &str, asset: &str, png: &[u8], key: &str, canvas: Option<[u32; 2]>) -> String {
    h.queue_generation(png);
    let fam: Family = family.parse().unwrap();
    let mut req = json!({
        "family": family, "feature_slug": "iron_pact", "asset": asset, "brief": "a test subject", "provider": "openai", "quality": "low", "made_by": "test maker"
    });
    if let Some(c) = canvas {
        req["canvas"] = json!(c);
    }
    let req: PlanRequest = serde_json::from_value(req).unwrap();
    let follow = GroupFollowUp { approve: true, idempotency_key: Some(key.into()), approve_cost: false, batch: None };
    let out = h.engine.group_request(fam.group(), req, follow).unwrap();
    out["generation"]["candidates"][0]["candidate_id"].as_str().unwrap().to_string()
}

fn steps(p: &Value) -> Vec<String> {
    p["steps"].as_array().unwrap().iter().map(|s| s["op"]["op"].as_str().unwrap().to_string()).collect()
}

/// Plan, generate, process, validate, preview, review and install one asset; returns the processed record and the
/// installed DDS decoded.
fn make(h: &Harness, family: &str, asset: &str, png: &[u8], canvas: Option<[u32; 2]>) -> (Value, Rgba, String) {
    let (p, img, rel, _) = make_with(h, family, asset, png, canvas, json!({}));
    (p, img, rel)
}

/// [`make`] with more process parameters; also returns the install result.
fn make_with(h: &Harness, family: &str, asset: &str, png: &[u8], canvas: Option<[u32; 2]>, extra: Value) -> (Value, Rgba, String, Value) {
    let cand = generate(h, family, asset, png, &format!("k-{family}-{asset}"), canvas);
    let mut params = json!({"candidate_id": cand});
    for (k, v) in extra.as_object().unwrap() {
        params[k] = v.clone();
    }
    let p = h.engine.process(serde_json::from_value(params).unwrap()).unwrap_or_else(|e| panic!("{family}: {e}"));
    assert_eq!(p["chain"]["complete"], true, "{family}: {:#}", p["chain"]);
    let id = p["artifact_id"].as_str().unwrap().to_string();
    let v = h.validate(&id);
    assert_eq!(v["status"], "pass", "{family}: {v:#}");
    h.preview(&id);
    let rubric = imagegen_core::builtin::rubric_of(family.parse().unwrap());
    let approval = h.approve(&id, &rubric)["approval_id"].as_str().unwrap().to_string();
    let out = h.install(&id, &approval, json!({"mode": "register"})).unwrap_or_else(|e| panic!("{family}: {e}"));
    let rel = out["final_files"][0]["path"].as_str().map(str::to_string).unwrap_or_else(|| panic!("{family}: {out:#}"));
    let dds_bytes = h.read(&rel);
    let img = dds::decode(&dds_bytes).unwrap();
    // the installed DDS is the format vanilla uses for these files: uncompressed BGRA, one frame
    let info = dds::parse_header(&dds_bytes).unwrap();
    assert_eq!((info.width, info.height), (img.width, img.height));
    (p, img, rel, out)
}

/// The installed file whose path ends with `suffix`, decoded.
fn installed(h: &Harness, out: &Value, suffix: &str) -> Rgba {
    let files = out["final_files"].as_array().unwrap();
    let rel = files.iter().filter_map(|f| f["path"].as_str()).find(|p| p.ends_with(suffix)).unwrap_or_else(|| panic!("no {suffix} in {out:#}"));
    dds::decode(&h.read(rel)).unwrap()
}

/// Middle row of the pixels with alpha at least `a`, doubled so a half row stays exact.
fn mid_row2(img: &Rgba, a: u8) -> i64 {
    let b = img.alpha_bbox(a).unwrap();
    i64::from(b[1]) + i64::from(b[3]) - 1
}

fn gfx(h: &Harness) -> String {
    String::from_utf8(h.read("interface/iron_pact_equipment_designer.gfx")).unwrap()
}

#[test]
fn a_tank_blueprint_is_white_lines_on_the_ground_line_and_registers_like_vanilla() {
    let h = openai_harness();
    let (p, img, rel) = make(&h, "tank_blueprint", "iron_pact_tank_chassis", &tank_png(), None);
    assert_eq!(p["recipe"], json!({"id": "blueprint", "version": 1}));
    assert_eq!(steps(&p), vec!["blueprint"]);
    assert_eq!(p["steps"][0]["op"]["ground"], true, "a chassis stands on the ground line");
    assert_eq!(p["size"], json!([508, 248]));
    assert_eq!(rel, "gfx/interface/equipmentdesigner/iron_pact/blueprints/blueprint_iron_pact_tank_chassis.dds");
    assert_eq!((img.width, img.height), (508, 248));
    let b = img.alpha_bbox(16).unwrap();
    assert_eq!(b[3] - 1, 210, "the lowest line is vanilla's ground row: {b:?}");
    assert!(img.data.chunks_exact(4).filter(|q| q[3] >= 16).all(|q| q[..3] == [255, 255, 255]), "pure white lines");
    let g = gfx(&h);
    for line in [
        "name = \"GFX_TC_iron_pact_tank_chassis\"",
        "texturefile = \"gfx/interface/equipmentdesigner/iron_pact/blueprints/blueprint_iron_pact_tank_chassis.dds\"",
        "legacy_lazy_load = no",
    ] {
        assert!(g.contains(line), "{line} missing:\n{g}");
    }
    assert!(!g.contains("noOfFrames"), "one frame:\n{g}");
}

#[test]
fn a_tank_blueprint_brings_its_turret_gun_and_suspension_highlights_lined_up_with_it() {
    let h = openai_harness();
    let (_, bp, _, out) = make_with(&h, "tank_blueprint", "iron_pact_tank_chassis", &tank_png(), None, json!({}));
    let g = gfx(&h);
    let mut parts = Vec::new();
    for (file, sprite) in [("_turret", "turret_type_slot"), ("_gun", "main_armament_slot"), ("_suspension", "suspension_type_slot")] {
        let img = installed(&h, &out, &format!("blueprint_iron_pact_tank_chassis{file}.dds"));
        assert_eq!((img.width, img.height), (508, 248), "{file}");
        // vanilla's flat blue-violet at alpha 128, nothing else
        let on: Vec<&[u8]> = img.data.chunks_exact(4).filter(|q| q[3] > 0).collect();
        assert!(!on.is_empty(), "{file} is empty");
        assert!(on.iter().all(|q| *q == [149, 157, 240, 128]), "{file}");
        let name = format!("name = \"GFX_TM_iron_pact_tank_chassis_{sprite}\"");
        assert!(g.contains(&name), "{name} missing:\n{g}");
        // every highlighted pixel lies on the drawing or inside its outline: the highlight lines up by construction
        let b = bp.alpha_bbox(24).unwrap();
        let hb = img.alpha_bbox(1).unwrap();
        assert!(hb[0] >= b[0] && hb[1] >= b[1] && hb[2] <= b[2] && hb[3] <= b[3], "{file} {hb:?} outside {b:?}");
        parts.push(hb);
    }
    // the turret is above the running gear and the gun is ahead of the turret, as on vanilla's chassis
    let [turret, gun, suspension] = [parts[0], parts[1], parts[2]];
    assert!(turret[3] <= suspension[1] + 2, "turret {turret:?} suspension {suspension:?}");
    assert!(gun[0] + 4 >= turret[2] - 30 && gun[2] > turret[2], "gun {gun:?} turret {turret:?}");
    assert!(suspension[3] >= 205, "the running gear reaches the ground line: {suspension:?}");
    for line in g.lines().filter(|l| l.contains("texturefile")) {
        assert!(!line.contains("@"), "{line}");
    }
    assert_eq!(g.matches("legacy_lazy_load = no").count(), 4, "vanilla's 404 GFX_TM_ sprites all have the line:\n{g}");
}

#[test]
fn an_airframe_blueprint_from_an_opaque_picture_is_centred() {
    let h = openai_harness();
    let (p, img, rel) = make(&h, "airframe_blueprint", "iron_pact_medium_plane_airframe", &plane_png(), None);
    assert_eq!(p["recipe"], json!({"id": "blueprint", "version": 1}));
    assert_eq!(p["steps"][0]["op"]["ground"], false, "an airframe is centred, whatever its name");
    assert_eq!(rel, "gfx/interface/equipmentdesigner/iron_pact/airframes/blueprint_iron_pact_medium_plane_airframe.dds");
    assert!(p["companions"].as_array().is_none_or(|c| c.is_empty()), "vanilla's plane windows have no slot highlights");
    let b = img.alpha_bbox(16).unwrap();
    let cy = f64::from(b[1] + b[3]) / 2.0;
    assert!((cy - 124.0).abs() <= 3.0, "centred: {b:?}");
    let span = f64::from(b[2] - b[0]) / 508.0;
    assert!((0.78..=0.86).contains(&span), "vanilla's airframe width: {span}");
    assert!(gfx(&h).contains("GFX_TC_iron_pact_medium_plane_airframe"));
}

#[test]
fn a_module_icon_is_fitted_and_tinted_steel_blue() {
    let h = openai_harness();
    let (p, img, rel) = make(&h, "equipment_module_icon", "iron_pact_heavy_cannon", &gun_part_png(), None);
    assert_eq!(p["recipe"], json!({"id": "module_icon", "version": 1}));
    let ran = steps(&p);
    assert_eq!(ran[ran.len() - 2..], ["fit_subject".to_string(), "steel_tint".to_string()], "{ran:?}");
    assert_eq!(rel, "gfx/interface/equipmentdesigner/iron_pact/modules/module_iron_pact_heavy_cannon.dds");
    assert_eq!((img.width, img.height), (56, 42));
    let solid: Vec<&[u8]> = img.data.chunks_exact(4).filter(|q| q[3] == 255).collect();
    assert!(!solid.is_empty());
    let blue = solid.iter().filter(|q| q[2] > q[0]).count() as f64 / solid.len() as f64;
    assert!(blue > 0.95, "the warm part became steel blue: {blue}");
    let g = gfx(&h);
    assert!(g.contains("name = \"GFX_EMI_iron_pact_heavy_cannon\"") && g.contains("legacy_lazy_load = no"), "{g}");
}

#[test]
fn a_module_icon_takes_vanillas_orange_tier_numeral_where_vanilla_draws_it() {
    let h = openai_harness();
    let (p, img, _, _) = make_with(&h, "equipment_module_icon", "iron_pact_heavy_cannon_2", &gun_part_png(), None, json!({"overlay": {"tier": 2}}));
    let ran = steps(&p);
    assert_eq!(ran.last().map(String::as_str), Some("module_numeral"), "the numeral goes on after the steel tint: {ran:?}");
    // the numeral II: orange pixels (red well above blue) in vanilla's box, left at x 37 and top at y 26
    let orange: Vec<(u32, u32)> = (0..img.height)
        .flat_map(|y| (0..img.width).map(move |x| (x, y)))
        .filter(|(x, y)| {
            let q = img.px(*x, *y);
            q[3] == 255 && i32::from(q[0]) - i32::from(q[2]) > 80
        })
        .collect();
    assert!(!orange.is_empty());
    let (x0, y0) = (orange.iter().map(|p| p.0).min().unwrap(), orange.iter().map(|p| p.1).min().unwrap());
    assert_eq!((x0, y0), (37, 26), "vanilla's numeral corner on a 56x42 module icon");
}

#[test]
fn a_ship_module_icon_takes_vanillas_76x42_canvas() {
    let h = openai_harness();
    let (p, img, _) = make(&h, "equipment_module_icon", "iron_pact_twin_battery", &gun_part_png(), Some([76, 42]));
    assert_eq!(p["size"], json!([76, 42]));
    assert_eq!((img.width, img.height), (76, 42));
}

#[test]
fn a_hull_top_view_sits_in_vanillas_box_with_its_shadow() {
    let h = openai_harness();
    let (p, img, rel) = make(&h, "ship_hull_topview", "iron_pact_hull", &hull_png(), None);
    assert_eq!(p["recipe"], json!({"id": "hull_topview", "version": 1}));
    let ran = steps(&p);
    assert_eq!(ran[ran.len() - 3..], ["fit_in_box".to_string(), "centreline".to_string(), "hull_shadow".to_string()], "{ran:?}");
    assert_eq!(rel, "gfx/interface/equipmentdesigner/iron_pact/topviews/topview_iron_pact_hull.dds");
    assert_eq!((img.width, img.height), (508, 248));
    let hull = img.alpha_bbox(250).unwrap();
    let span = f64::from(hull[2] - hull[0]) / 508.0;
    assert!((0.86..=0.91).contains(&span), "vanilla's hull width: {span} {hull:?}");
    // the shadow: black, below the hull's bottom edge in the middle of the hull
    let x = (hull[0] + hull[2]) / 2;
    let below = img.px(x, hull[3] + 2);
    assert!(below[3] > 60 && below[..3] == [0, 0, 0], "{below:?}");
    let g = gfx(&h);
    assert!(g.contains("name = \"GFX_SD_tv_iron_pact_hull\""), "{g}");
    assert!(!g.contains("legacy_lazy_load"), "vanilla's top views have no legacy_lazy_load line:\n{g}");
}

#[test]
fn a_ship_module_piece_lines_up_with_the_hull_within_a_pixel_and_brings_its_highlight() {
    let h = openai_harness();
    let (_, hull, _) = make(&h, "ship_hull_topview", "iron_pact_hull", &hull_png(), None);
    let (p, piece, rel, out) = make_with(&h, "ship_module_piece", "iron_pact_hull_light_battery", &mount_png(), Some([21, 248]), json!({}));
    assert_eq!(p["recipe"], json!({"id": "module_piece", "version": 1}));
    assert_eq!(rel, "gfx/interface/equipmentdesigner/iron_pact/pieces/iron_pact_hull_light_battery.dds");
    assert_eq!((piece.width, piece.height), (21, 248));
    // the .gui lays the piece over the hull at y 0, so their middles must meet: within 1 px (2 in doubled rows)
    let (h2, p2) = (mid_row2(&hull, 250), mid_row2(&piece, 128));
    assert!((h2 - p2).abs() <= 2, "hull middle {} and piece middle {}", h2 as f64 / 2.0, p2 as f64 / 2.0);
    assert!((h2 - 242).abs() <= 2, "both on vanilla's centreline row 121: {}", h2 as f64 / 2.0);
    // vanilla's 2 px sides
    let b = piece.alpha_bbox(16).unwrap();
    assert!(b[0] >= 2 && b[2] <= 19, "{b:?}");
    // the highlight: the same size, the piece grown by 2 px, in vanilla's cyan
    let hi = installed(&h, &out, "iron_pact_hull_light_battery@highlight.dds");
    assert_eq!((hi.width, hi.height), (21, 248));
    for y in 0..248 {
        for x in 0..21 {
            if piece.alpha(x, y) >= 16 {
                assert_eq!(hi.px(x, y), [66, 171, 177, 221], "({x}, {y})");
            }
        }
    }
    let hb = hi.alpha_bbox(1).unwrap();
    assert_eq!((b[1] - hb[1], hb[3] - b[3]), (2, 2), "grown by 2 px: {b:?} {hb:?}");
    let g = gfx(&h);
    for line in [
        "name = \"GFX_SM_iron_pact_hull_light_battery\"",
        "name = \"GFX_SM_iron_pact_hull_light_battery@highlight\"",
        "texturefile = \"gfx/interface/equipmentdesigner/iron_pact/pieces/iron_pact_hull_light_battery@highlight.dds\"",
    ] {
        assert!(g.contains(line), "{line} missing:\n{g}");
    }
}

#[test]
fn a_ship_module_piece_must_be_as_tall_as_the_hull() {
    let h = openai_harness();
    let req: PlanRequest = serde_json::from_value(json!({
        "family": "ship_module_piece", "feature_slug": "iron_pact", "asset": "short_piece", "brief": "a mount", "canvas": [21, 200]
    }))
    .unwrap();
    let e = h.engine.group_request(Family::ShipModulePiece.group(), req, GroupFollowUp::default()).unwrap_err();
    assert!(e.to_string().contains("248"), "{e}");
}

#[test]
fn a_tank_designer_picture_is_a_131x52_technology_picture() {
    let h = openai_harness();
    let cand = generate(&h, "technology", "iron_pact_light_tank", &tank_png(), "k-tech-131", Some([131, 52]));
    let p = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap();
    assert_eq!(p["size"], json!([131, 52]));
}

/// Writes the processed PNGs of the three families into `HOI4_DESIGNER_DUMP` to look at beside vanilla. Not a check.
#[test]
fn dump_designer_art_when_asked() {
    let Ok(out) = std::env::var("HOI4_DESIGNER_DUMP") else { return };
    let h = openai_harness();
    for (family, asset, png, canvas) in [
        ("tank_blueprint", "dump_tank_chassis", tank_png(), None),
        ("airframe_blueprint", "dump_plane_airframe", plane_png(), None),
        ("ship_module_piece", "dump_light_battery", mount_png(), Some([21, 248])),
        ("technology", "dump_tank_picture", tank_png(), Some([131, 52])),
        ("equipment_module_icon", "dump_cannon", gun_part_png(), None),
        ("ship_hull_topview", "dump_hull", hull_png(), None),
    ] {
        let (_, img, _) = make(&h, family, asset, &png, canvas);
        std::fs::write(std::path::Path::new(&out).join(format!("{asset}.png")), encode_png(&img).unwrap()).unwrap();
    }
    let _ = decode(&tank_png(), None, DecodeLimits::default());
}
