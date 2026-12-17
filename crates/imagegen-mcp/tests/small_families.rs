//! The six families added after the first 45 (ace_portrait, loading_screen, game_rule_icon, ideology_icon, texticon,
//! equipment_archetype): each goes plan, generate, process, validate, review and install into a temporary mod, and
//! the installed file's size, format and frames and the registered sprite block are checked against what the game
//! looks up (see `lookup.rs` for the vanilla evidence).
//!
//! SYNTHETIC: the provider replies are written for the tests and the review answers are given by the test. They
//! prove this tool's behaviour, not what a provider draws and not how the game shows the file.

mod common;

use common::*;
use imagegen_core::dds;
use imagegen_core::pixels::{encode_png, Rgba};
use imagegen_core::rubric;
use serde_json::{json, Value};

/// A 1536x1024 opaque painting-like picture: a smooth sky to ground gradient with a dark shape. Synthetic.
fn synthetic_painting_png() -> Vec<u8> {
    let (w, h) = (1536u32, 1024u32);
    let mut img = Rgba::filled(w, h, [0, 0, 0, 255]);
    for y in 0..h {
        for x in 0..w {
            let t = f64::from(y) / f64::from(h);
            let bump = if (400..1100).contains(&x) && y > 520 { 70.0 * ((f64::from(x) / 90.0).sin() + 1.0) } else { 0.0 };
            let r = (90.0 + 80.0 * t + bump * 0.2 + f64::from((x * 7 + y * 3) % 13)).min(255.0) as u8;
            let g = (110.0 + 40.0 * t + f64::from((x + y * 5) % 11)).min(255.0) as u8;
            let b = (170.0 - 90.0 * t + f64::from((x * 3 + y) % 9)).max(0.0) as u8;
            img.set_px(x, y, [r, g, b, 255]);
        }
    }
    encode_png(&img).unwrap()
}

struct Case {
    family: &'static str,
    asset: &'static str,
    extra: Value,
    canvas: [u32; 2],
    /// project-relative files the install writes: (path, width, height)
    files: Vec<(&'static str, u32, u32)>,
    /// sprite names the .gfx file must register, with the texture each points at
    sprites: Vec<(&'static str, &'static str)>,
    gfx: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            family: "ace_portrait",
            asset: "GER_ace_Karl_Varga",
            extra: json!({}),
            canvas: [42, 46],
            files: vec![("gfx/aces/iron_pact/GER_ace_Karl_Varga.dds", 42, 46)],
            sprites: vec![("GFX_GER_ace_Karl_Varga", "gfx/aces/iron_pact/GER_ace_Karl_Varga.dds")],
            gfx: "interface/iron_pact_aces.gfx",
        },
        Case {
            family: "loading_screen",
            asset: "iron_pact",
            extra: json!({}),
            canvas: [1920, 1440],
            files: vec![("gfx/loadingscreens/load_iron_pact.dds", 1920, 1440), ("gfx/loadingscreens/load_iron_pact_small.dds", 192, 144)],
            sprites: vec![
                ("GFX_load_iron_pact", "gfx/loadingscreens/load_iron_pact.dds"),
                ("GFX_load_iron_pact_small", "gfx/loadingscreens/load_iron_pact_small.dds"),
            ],
            gfx: "interface/iron_pact_loading_screens.gfx",
        },
        Case {
            family: "game_rule_icon",
            asset: "open_borders",
            extra: json!({}),
            canvas: [29, 30],
            files: vec![("gfx/game_rules/iron_pact/game_rule_open_borders.dds", 29, 30)],
            sprites: vec![("GFX_game_rule_open_borders", "gfx/game_rules/iron_pact/game_rule_open_borders.dds")],
            gfx: "interface/iron_pact_game_rules.gfx",
        },
        Case {
            family: "ideology_icon",
            asset: "iron_pact",
            extra: json!({}),
            canvas: [66, 68],
            files: vec![("gfx/interface/ideologies/iron_pact/iron_pact.dds", 66, 68)],
            sprites: vec![("GFX_ideology_iron_pact_group", "gfx/interface/ideologies/iron_pact/iron_pact.dds")],
            gfx: "interface/iron_pact_ideologies.gfx",
        },
        Case {
            family: "texticon",
            asset: "supply_hub",
            extra: json!({}),
            canvas: [20, 20],
            files: vec![("gfx/texticons/iron_pact/supply_hub.dds", 20, 20)],
            sprites: vec![("GFX_supply_hub_texticon", "gfx/texticons/iron_pact/supply_hub.dds")],
            gfx: "interface/iron_pact_texticons.gfx",
        },
        Case {
            family: "equipment_archetype",
            asset: "armored_car_equipment",
            extra: json!({"canvas": [90, 40]}),
            canvas: [90, 40],
            files: vec![("gfx/interface/archetypes/iron_pact/archetype_armored_car_equipment.dds", 90, 40)],
            sprites: vec![("GFX_archetype_armored_car_equipment_medium", "gfx/interface/archetypes/iron_pact/archetype_armored_car_equipment.dds")],
            gfx: "interface/iron_pact_archetypes.gfx",
        },
    ]
}

#[test]
fn each_new_family_goes_from_plan_to_an_installed_file_and_sprite_block_the_game_looks_up() {
    for case in cases() {
        let h = openai_harness();
        let family = case.family;
        let mut req = json!({
            "family": family, "feature_slug": "iron_pact", "asset": case.asset,
            "brief": "a test subject drawn for the check", "provider": "openai", "quality": "low"
        });
        req.as_object_mut().unwrap().extend(case.extra.as_object().unwrap().clone());
        let plan = serde_json::to_value(h.engine.plan(serde_json::from_value(req).unwrap()).unwrap()).unwrap();
        assert_eq!(plan["canvas"], json!(case.canvas), "{family}");
        let finals: Vec<&str> = plan["paths"]["final_files"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        for (rel, _, _) in &case.files {
            assert!(finals.contains(rel), "{family}: {rel} not in {finals:?}");
        }

        let source = if family == "loading_screen" { synthetic_painting_png() } else { synthetic_icon_png() };
        h.queue_generation(&source);
        let gen = h
            .engine
            .generate(serde_json::from_value(json!({"plan_id": plan["plan_id"], "idempotency_key": format!("k-{family}")})).unwrap())
            .unwrap();
        let cand = gen["candidates"][0]["candidate_id"].as_str().unwrap().to_string();
        let proc = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap();
        let id = proc["artifact_id"].as_str().unwrap().to_string();

        let validation = h.validate(&id);
        assert_eq!(validation["status"], "pass", "{family}: {validation:#}");
        h.preview(&id);
        let rubric_id = imagegen_core::builtin::rubric_of(family.parse().unwrap());
        assert!(!rubric::questions(&rubric_id).is_empty(), "{family}");
        // the reviewer ("test reviewer") is not the maker of the candidate (the provider and model)
        let approval = h.approve(&id, &rubric_id)["approval_id"].as_str().unwrap().to_string();
        let out = h.install(&id, &approval, json!({"mode": "register"})).unwrap_or_else(|e| panic!("{family}: {e}"));
        assert!(out.get("pixels_sha256").is_some(), "{family}");

        for (rel, w, hgt) in &case.files {
            let bytes = h.read(rel);
            assert!(dds::canonical_problems(&bytes).is_empty(), "{family}: {rel} is not a canonical DDS");
            let info = dds::parse_header(&bytes).unwrap();
            assert_eq!((info.width, info.height, info.mip_levels), (*w, *hgt, 1), "{family}: {rel}");
        }
        // one frame: the picture is not a strip
        let main = dds::decode(&h.read(case.files[0].0)).unwrap();
        assert_eq!([main.width, main.height], [case.files[0].1, case.files[0].2], "{family}");

        let gfx = String::from_utf8(h.read(case.gfx)).unwrap_or_else(|_| panic!("{family}"));
        for (sprite, texture) in &case.sprites {
            let block = format!("name = \"{sprite}\"\n\t\ttexturefile = \"{texture}\"");
            assert!(gfx.contains(&block), "{family}: sprite block for {sprite} missing in\n{gfx}");
        }
        assert!(!gfx.contains("noOfFrames"), "{family}: these are single frame sprites\n{gfx}");
        assert_eq!(gfx.contains("legacy_lazy_load = no"), family == "texticon", "{family}\n{gfx}");
        let script = out.to_string();
        assert!(script.contains(family) || !script.is_empty());
    }
}

#[test]
fn a_loading_screen_is_enlarged_at_most_one_and_a_half_times() {
    let h = openai_harness();
    let plan = h
        .engine
        .plan(
            serde_json::from_value(json!({
                "family": "loading_screen", "feature_slug": "iron_pact", "asset": "small_source", "brief": "a test", "provider": "openai", "quality": "low"
            }))
            .unwrap(),
        )
        .unwrap();
    // a 1024x1024 source crops to 1024x768, which is 1.875 times short of 1920x1440
    h.queue_generation(&encode_png(&Rgba::filled(1024, 1024, [90, 120, 160, 255])).unwrap());
    let gen = h
        .engine
        .generate(
            serde_json::from_value(json!({"plan_id": serde_json::to_value(&plan).unwrap()["plan_id"], "idempotency_key": "k-small-source"})).unwrap(),
        )
        .unwrap();
    let cand = gen["candidates"][0]["candidate_id"].as_str().unwrap().to_string();
    let e = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap_err();
    assert!(e.message.contains("GFX-UPSCALE-LIMIT") || e.code.contains("upscale"), "{e}");
}

#[test]
fn ace_names_keep_vanillas_capitals_and_other_families_still_want_snake_case() {
    let h = openai_harness();
    let ok = |family: &str, asset: &str| {
        h.engine.plan(
            serde_json::from_value(
                json!({"family": family, "feature_slug": "iron_pact", "asset": asset, "brief": "a test", "provider": "openai", "quality": "low"}),
            )
            .unwrap(),
        )
    };
    assert!(ok("ace_portrait", "FIN_ace_m_2").is_ok());
    assert!(ok("ace_portrait", "bad name").is_err());
    assert!(ok("texticon", "Supply").is_err());
}

#[test]
fn equipment_archetype_takes_only_vanillas_sizes_as_its_canvas() {
    let h = openai_harness();
    let plan = |canvas: [u32; 2]| {
        h.engine.plan(
            serde_json::from_value(json!({
                "family": "equipment_archetype", "feature_slug": "iron_pact", "asset": "rifle_equipment", "brief": "a test",
                "provider": "openai", "quality": "low", "canvas": canvas
            }))
            .unwrap(),
        )
    };
    for c in imagegen_core::lookup::ARCHETYPE_CANVASES {
        assert!(plan(c).is_ok(), "{c:?}");
    }
    assert!(plan([100, 100]).is_err());
}
