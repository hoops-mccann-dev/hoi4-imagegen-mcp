//! `hoi4.image_reskin` and the `interface_skin` family: a set plans every piece, each piece installs over vanilla's
//! texture at vanilla's size and frames, a 9-slice piece whose frame band passes vanilla's border is refused, and the
//! set check flags a piece far from the set's palette.
//!
//! SYNTHETIC: provider replies come from the fixture transport and the images are drawn here. Nothing here is
//! evidence of what a real provider returns.

mod common;

use common::{openai_harness, Harness};
use imagegen_core::dds;
use imagegen_core::pixels::{encode_png, Rgba};
use imagegen_core::reskin;
use imagegen_mcp::api::ReskinParams;
use serde_json::{json, Value};

/// A window tile: an opaque square with a light frame band `band` / `size` of each side around an even dark middle.
fn tile(size: u32, band: u32, middle: [u8; 4], frame: [u8; 4]) -> Rgba {
    let mut img = Rgba::filled(size, size, middle);
    for y in 0..size {
        for x in 0..size {
            if x < band || y < band || x >= size - band || y >= size - band {
                img.set_px(x, y, frame);
            }
        }
    }
    img
}

fn reskin(h: &Harness, v: Value) -> Value {
    h.engine.reskin(serde_json::from_value::<ReskinParams>(v).unwrap()).unwrap()
}

/// Plan and generate one piece through the set tool with `art` as the provider's image, then process it.
fn make_piece(h: &Harness, piece: &str, art: &Rgba, key: &str) -> String {
    h.queue_generation(&encode_png(art).unwrap());
    let out = reskin(
        h,
        json!({"style_brief": "dark walnut plates with a thin brass line", "pieces": [piece], "provider": "openai", "quality": "low", "generate": true, "idempotency_key": key, "made_by": "test maker"}),
    );
    assert_eq!(out["generated"], 1, "{out:#}");
    let cand = out["pieces"][0]["generated"][0]["candidate_id"].as_str().unwrap().to_string();
    let proc = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap();
    proc["artifact_id"].as_str().unwrap().to_string()
}

fn import(h: &Harness, img: &Rgba, piece: &str) -> String {
    import_with_path(h, img, piece).0
}

fn import_with_path(h: &Harness, img: &Rgba, piece: &str) -> (String, String) {
    std::fs::create_dir_all(h.root().join("incoming")).unwrap();
    let rel = format!("incoming/{piece}.png");
    std::fs::write(h.root().join(&rel), encode_png(img).unwrap()).unwrap();
    let out = h
        .engine
        .process(
            serde_json::from_value(json!({"import": {"path": rel, "family": "interface_skin", "feature_slug": "reskin", "asset": piece}})).unwrap(),
        )
        .unwrap();
    (out["artifact_id"].as_str().unwrap().to_string(), out["path"].as_str().unwrap().to_string())
}

#[test]
fn a_set_plans_every_piece_at_vanillas_path() {
    let h = openai_harness();
    let listed = reskin(&h, json!({}));
    assert_eq!(listed["pieces"].as_array().unwrap().len(), reskin::PIECES.len());
    assert!(listed["not_covered"].as_array().unwrap().iter().any(|n| n["texture"] == "gfx/interface/topbar/background.dds"));

    let out = reskin(&h, json!({"style_brief": "dark walnut plates with a thin brass line", "provider": "openai", "quality": "low"}));
    assert_eq!(out["planned"], reskin::PIECES.len(), "{out:#}");
    assert_eq!(out["failed"], 0);
    for (row, piece) in out["pieces"].as_array().unwrap().iter().zip(reskin::PIECES) {
        assert_eq!(row["piece"], piece.id);
        assert_eq!(row["installs_at"], piece.texture, "a piece installs over vanilla's own texture");
        assert_eq!(row["strip"], json!(piece.strip()));
        assert!(row["plan_id"].is_string());
        // every piece's prompt carries the shared style and its own form at vanilla's size
        let plan: Value = serde_json::from_slice(&h.read(&imagegen_core::plan::plan_path(row["plan_id"].as_str().unwrap()))).unwrap();
        let text = plan["prompt"].to_string();
        assert!(text.contains("dark walnut plates with a thin brass line"), "{}", piece.id);
        assert!(text.contains(&format!("{}x{}", piece.frame[0], piece.frame[1])), "{}: {text}", piece.id);
    }
    let some = reskin(&h, json!({"style_brief": "walnut", "pieces": ["tab_large", "closebutton"], "provider": "openai"}));
    assert_eq!(some["planned"], 2);
    let err = h.engine.reskin(serde_json::from_value(json!({"style_brief": "walnut", "pieces": ["topbar"]})).unwrap()).unwrap_err();
    assert!(err.message.contains("not a reskin piece"), "{}", err.message);
}

#[test]
fn each_piece_installs_over_vanilla_at_its_size_and_frames() {
    let h = openai_harness();
    // a window tile whose frame band sits well inside the 64 px border once fitted to 192x192
    let window = tile(1024, 80, [24, 22, 20, 255], [140, 110, 70, 255]);
    let plate = tile(1024, 60, [70, 52, 36, 255], [150, 120, 70, 255]);
    for (piece, art, key, w, hgt) in
        [("tiled_window", &window, "rk-window", 192, 192), ("tab_large", &plate, "rk-tab", 516, 42), ("button_123x34", &plate, "rk-button", 123, 36)]
    {
        let id = make_piece(&h, piece, art, key);
        assert_eq!(h.validate(&id)["status"], "pass", "{piece}: {:#}", h.validate(&id));
        h.preview(&id);
        let approval = h.approve(&id, "interface_v3")["approval_id"].as_str().unwrap().to_string();
        let out = h.install(&id, &approval, json!({})).unwrap();
        let p = reskin::piece(piece).unwrap();
        assert_eq!(out["final_files"][0]["path"], p.texture, "{out:#}");
        assert_eq!(out["overrides"]["sprites"], json!(p.sprites), "{out:#}");
        assert_eq!(out["overrides"]["frames"], p.frames);
        assert!(out["sprite"]["names"].as_array().unwrap().is_empty(), "no .gfx is written: vanilla's sprite draws the file");
        let bytes = h.read(p.texture);
        let info = dds::parse_header(&bytes).unwrap();
        assert_eq!((info.width, info.height), (w, hgt), "{piece}");
        assert!(dds::canonical_problems(&bytes).is_empty(), "{piece}: {:?}", dds::canonical_problems(&bytes));
        if p.frames == 2 {
            // frame 2 is the derived inactive state: the same tab, darker
            let img = dds::decode(&bytes).unwrap();
            let f = img.split_frames(2).unwrap();
            let lum = |r: &Rgba| r.data.chunks_exact(4).map(|c| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])).sum::<u32>();
            assert!(lum(&f[1]) * 10 < lum(&f[0]) * 6, "the inactive tab is about half as bright");
        }
    }
}

#[test]
fn a_nine_slice_piece_whose_frame_passes_the_border_is_refused() {
    let h = openai_harness();
    // finished art at vanilla's 192x192 whose frame band is 80 px deep, past the 64 px border
    let deep = import(&h, &tile(192, 80, [24, 22, 20, 255], [140, 110, 70, 255]), "tiled_window");
    let v = h.validate(&deep);
    assert_eq!(v["status"], "fail", "{v:#}");
    assert!(v.to_string().contains(reskin::BORDER_CODE), "{v:#}");
    let review = h.engine.review(
        serde_json::from_value(json!({"target": deep, "verdict": "approved", "reviewer": "test reviewer",
            "answers": imagegen_core::rubric::questions("interface_v3").iter().map(|(k, _)| (k.to_string(), json!(true))).collect::<serde_json::Map<_, _>>(),
            "override_vanilla_check": true, "override_reason": "synthetic"}))
        .unwrap(),
    );
    if let Ok(r) = review {
        let approval = r["approval_id"].as_str().unwrap_or("none").to_string();
        assert!(h.install(&deep, &approval, json!({})).is_err(), "a failed 9-slice check blocks install");
    }
    assert!(!h.exists("gfx/interface/tiles/tiled_window.dds"));

    // the same frame 12 px deep passes
    let good = import(&h, &tile(192, 12, [24, 22, 20, 255], [140, 110, 70, 255]), "tiled_window");
    assert_eq!(h.validate(&good)["status"], "pass");
    // and the set check says the same
    let out = reskin(&h, json!({"check": [deep, good]}));
    assert_eq!(out["not_ready"], json!(["tiled_window"]), "{out:#}");
    assert_eq!(out["pieces"][0]["nine_slice"]["band"][0], 80);
}

#[test]
fn the_set_check_flags_a_piece_far_from_the_palette() {
    let h = openai_harness();
    let (window, anchor) = import_with_path(&h, &tile(192, 12, [26, 23, 20, 255], [120, 96, 64, 255]), "tiled_window");
    let small = import(&h, &tile(95, 6, [26, 23, 20, 255], [120, 96, 64, 255]), "tiled_window_small");
    let tooltip = import(&h, &tile(96, 4, [30, 26, 22, 255], [120, 96, 64, 255]), "tiles_dialog");
    // a bright blue button in a dark walnut set
    let button = import(&h, &Rgba::filled(123, 36, [40, 90, 200, 255]), "button_123x34");
    let out = reskin(&h, json!({"check": [window, small, tooltip, button]}));
    assert_eq!(out["far_from_palette"], json!(["button_123x34"]), "{out:#}");
    assert_eq!(out["verdict"], "fix_listed_pieces");
    assert_eq!(out["palette_from"], "median of the pieces");
    assert_eq!(out["pieces"][0]["palette"], "in the set");

    // with the window as the anchor the same button is still far, and the rest are in the set
    let out = reskin(&h, json!({"check": [small, tooltip, button], "references": [{"path": anchor, "role": "style_anchor"}]}));
    assert_eq!(out["far_from_palette"], json!(["button_123x34"]), "{out:#}");
    assert_eq!(out["palette_from"]["anchor"], anchor);
}
