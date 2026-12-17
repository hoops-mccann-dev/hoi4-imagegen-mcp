//! The equipment designer families from plan to install: tank_blueprint, equipment_module_icon and
//! ship_hull_topview.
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
                let c = if mount { [60, 62, 64] } else if deck { [120, 112, 96] } else { [95, 100, 104] };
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
        "family": family, "feature_slug": "iron_pact", "asset": asset, "brief": "a test subject", "provider": "openai", "quality": "low"
    });
    if let Some(c) = canvas {
        req["canvas"] = json!(c);
    }
    let req: PlanRequest = serde_json::from_value(req).unwrap();
    let follow = GroupFollowUp { approve: true, idempotency_key: Some(key.into()), approve_cost: false };
    let out = h.engine.group_request(fam.group(), req, follow).unwrap();
    out["generation"]["candidates"][0]["candidate_id"].as_str().unwrap().to_string()
}

fn steps(p: &Value) -> Vec<String> {
    p["steps"].as_array().unwrap().iter().map(|s| s["op"]["op"].as_str().unwrap().to_string()).collect()
}

/// Plan, generate, process, validate, preview, review and install one asset; returns the processed record and the
/// installed DDS decoded.
fn make(h: &Harness, family: &str, asset: &str, png: &[u8], canvas: Option<[u32; 2]>) -> (Value, Rgba, String) {
    let cand = generate(h, family, asset, png, &format!("k-{family}-{asset}"), canvas);
    let p = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap_or_else(|e| panic!("{family}: {e}"));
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
    (p, img, rel)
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
fn an_airframe_blueprint_from_an_opaque_picture_is_centred() {
    let h = openai_harness();
    let (p, img, _) = make(&h, "tank_blueprint", "iron_pact_medium_plane_airframe", &plane_png(), None);
    assert_eq!(p["steps"][0]["op"]["ground"], false);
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
    assert_eq!(ran[ran.len() - 2..], ["fit_in_box".to_string(), "hull_shadow".to_string()], "{ran:?}");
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

/// Writes the processed PNGs of the three families into `HOI4_DESIGNER_DUMP` to look at beside vanilla. Not a check.
#[test]
fn dump_designer_art_when_asked() {
    let Ok(out) = std::env::var("HOI4_DESIGNER_DUMP") else { return };
    let h = openai_harness();
    for (family, asset, png, canvas) in [
        ("tank_blueprint", "dump_tank_chassis", tank_png(), None),
        ("tank_blueprint", "dump_plane_airframe", plane_png(), None),
        ("equipment_module_icon", "dump_cannon", gun_part_png(), None),
        ("ship_hull_topview", "dump_hull", hull_png(), None),
    ] {
        let (_, img, _) = make(&h, family, asset, &png, canvas);
        std::fs::write(std::path::Path::new(&out).join(format!("{asset}.png")), encode_png(&img).unwrap()).unwrap();
    }
    let _ = decode(&tank_png(), None, DecodeLimits::default());
}
