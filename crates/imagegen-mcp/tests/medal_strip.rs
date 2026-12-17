//! Medal frame strips: `hoi4.image_install` with `strip` assembles approved medals into the two strips the game uses.
//!
//! SYNTHETIC: the medals are drawn here for the tests. Nothing in this file is evidence of what a real provider returns.

mod common;

use common::{openai_harness, Harness};
use imagegen_core::dds;
use imagegen_core::pixels::{encode_png, Rgba};
use serde_json::{json, Value};

/// A 56x84 medal: a coloured block of `width` x 56 pixels centred in the frame, with a different colour per `tone`.
fn medal(tone: u8, width: u32) -> Rgba {
    let mut img = Rgba::new(56, 84);
    let x0 = (56 - width) / 2;
    for y in 14..70 {
        for x in x0..x0 + width {
            img.set_px(x, y, [tone, 255 - tone, (x * 3 + y) as u8, 255]);
        }
    }
    img
}

/// Import a medal, validate, preview and approve it. Returns (artifact id, approval id).
fn approved_medal(h: &Harness, asset: &str, art: &Rgba) -> (String, String) {
    let rel = format!("incoming/{asset}.png");
    std::fs::create_dir_all(h.root().join("incoming")).unwrap();
    std::fs::write(h.root().join(&rel), encode_png(art).unwrap()).unwrap();
    let p = h
        .engine
        .process(serde_json::from_value(json!({"import": {"path": rel, "family": "medal", "feature_slug": "iron_pact", "asset": asset}})).unwrap())
        .unwrap();
    let id = p["artifact_id"].as_str().unwrap().to_string();
    let v = h.validate(&id);
    assert_eq!(v["status"], "pass", "{v:#}");
    h.preview(&id);
    let rubric = imagegen_core::builtin::rubric_of(imagegen_core::Family::Medal);
    let approval = h.approve(&id, &rubric)["approval_id"].as_str().unwrap().to_string();
    (id, approval)
}

fn strip_install(h: &Harness, name: &str, medals: &[(String, String)], extra: Value) -> Result<Value, imagegen_mcp::EngineError> {
    let members: Vec<Value> = medals[1..].iter().map(|(t, a)| json!({"target": t, "approval_id": a})).collect();
    let mut v = json!({"strip": {"name": name, "members": members}});
    v.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
    h.install(&medals[0].0, &medals[0].1, v)
}

fn frame(strip: &Rgba, k: u32, w: u32) -> Rgba {
    strip.split_frames(strip.width / w).unwrap().remove(k as usize)
}

#[test]
fn five_approved_medals_install_as_two_strips_in_the_given_order() {
    let h = openai_harness();
    let arts: Vec<Rgba> = (0..5u8).map(|i| medal(40 + i * 40, 33)).collect();
    let medals: Vec<(String, String)> = arts.iter().enumerate().map(|(i, a)| approved_medal(&h, &format!("valour_{i}"), a)).collect();
    let out = strip_install(&h, "iron_pact", &medals, json!({})).unwrap();

    let large = dds::decode(&h.read("gfx/interface/medals/iron_pact/medal_icon_iron_pact_strip_large.dds")).unwrap();
    let small = dds::decode(&h.read("gfx/interface/medals/iron_pact/medal_icon_iron_pact_strip.dds")).unwrap();
    assert_eq!((large.width, large.height), (280, 84));
    assert_eq!((small.width, small.height), (140, 42));
    for (k, art) in arts.iter().enumerate() {
        assert_eq!(&frame(&large, k as u32, 56), art, "large frame {}", k + 1);
        // the small frame is the same medal at half size: its colour and place follow the order too
        let f = frame(&small, k as u32, 28);
        assert_eq!(f.px(14, 21)[0], art.px(28, 42)[0], "small frame {}", k + 1);
    }
    // the sprites sit in the handoff note with the frame count
    let note = String::from_utf8(h.read("docs/assets/iron_pact/gfx_handoff.md")).unwrap();
    assert_eq!(note.matches("noOfFrames = 5").count(), 2, "{note}");
    assert!(note.contains("name = \"GFX_medal_icon_iron_pact_large\"") && note.contains("name = \"GFX_medal_icon_iron_pact\""));
    assert!(note.contains("frame = 5 is"), "{note}");
    assert!(out["script"].as_str().unwrap().contains("icon = GFX_medal_icon_iron_pact with frame = k"));
    // the ledger names every member and its frame
    let rec = h.engine.ledger.entries().unwrap().into_iter().rfind(|e| e.kind == "installed").unwrap();
    let frames = rec.data["strip"]["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 5);
    for (k, f) in frames.iter().enumerate() {
        assert_eq!(f["frame"], k as u64 + 1);
        assert_eq!(f["target"], medals[k].0.as_str());
    }
}

#[test]
fn register_mode_writes_both_sprites_into_the_gfx_file() {
    let h = openai_harness();
    let medals: Vec<(String, String)> = (0..2u8).map(|i| approved_medal(&h, &format!("m_{i}"), &medal(60 + i * 90, 30))).collect();
    strip_install(&h, "valour", &medals, json!({"mode": "register"})).unwrap();
    let gfx = String::from_utf8(h.read("interface/iron_pact_medals.gfx")).unwrap();
    assert_eq!(gfx.matches("noOfFrames = 2").count(), 2, "{gfx}");
    assert!(gfx.contains("medal_icon_valour_strip_large.dds") && gfx.contains("medal_icon_valour_strip.dds"));
}

#[test]
fn a_medal_that_crosses_its_frame_edge_is_refused_and_nothing_is_written() {
    let h = openai_harness();
    let mut medals: Vec<(String, String)> = (0..3u8).map(|i| approved_medal(&h, &format!("ok_{i}"), &medal(50 + i * 60, 33))).collect();
    // faint art (alpha 10, under the margin check's 16) runs to the frame's left edge
    let mut faint = medal(10, 33);
    for y in 30..40 {
        faint.set_px(0, y, [10, 245, 0, 10]);
    }
    medals.insert(2, approved_medal(&h, "wide", &faint));
    let e = strip_install(&h, "iron_pact", &medals, json!({})).unwrap_err();
    assert_eq!(e.code, "GFX-STRIP-BLEED", "{e:?}");
    assert!(e.message.contains(&medals[2].0) && e.message.contains("frame 3"), "{}", e.message);
    assert!(!h.exists("gfx/interface/medals/iron_pact/medal_icon_iron_pact_strip.dds"));
    assert!(!h.exists("gfx/interface/medals/iron_pact/medal_icon_iron_pact_strip_large.dds"));
    assert!(!h.exists("docs/assets/iron_pact/gfx_handoff.md"));
    assert!(!h.engine.ledger.entries().unwrap().iter().any(|e| e.kind == "installed"));
}

#[test]
fn twelve_frames_assemble_and_thirteen_are_refused() {
    let h = openai_harness();
    let medals: Vec<(String, String)> = (0..13u8).map(|i| approved_medal(&h, &format!("m_{i}"), &medal(10 + i * 18, 33))).collect();
    let e = strip_install(&h, "big", &medals, json!({})).unwrap_err();
    assert_eq!(e.code, "strip_frame_count");
    assert!(e.message.contains("2 to 12"), "{}", e.message);
    assert!(!h.exists("gfx/interface/medals/iron_pact/medal_icon_big_strip.dds"));
    strip_install(&h, "big", &medals[..12], json!({})).unwrap();
    let large = dds::decode(&h.read("gfx/interface/medals/iron_pact/medal_icon_big_strip_large.dds")).unwrap();
    assert_eq!((large.width, large.height), (672, 84));
    let small = dds::decode(&h.read("gfx/interface/medals/iron_pact/medal_icon_big_strip.dds")).unwrap();
    assert_eq!((small.width, small.height), (336, 42));
    assert_eq!(frame(&large, 11, 56).px(28, 42)[0], medal(10 + 11 * 18, 33).px(28, 42)[0]);
    // a single frame is not a strip
    let e = strip_install(&h, "one", &medals[..1], json!({})).unwrap_err();
    assert_eq!(e.code, "strip_frame_count");
}

#[test]
fn a_member_without_approval_is_refused_and_nothing_is_written() {
    let h = openai_harness();
    let mut medals: Vec<(String, String)> = (0..3u8).map(|i| approved_medal(&h, &format!("m_{i}"), &medal(50 + i * 60, 33))).collect();
    medals[2].1 = "apr-not-real".into();
    let e = strip_install(&h, "iron_pact", &medals, json!({})).unwrap_err();
    assert!(e.message.contains("frame 3"), "{}", e.message);
    assert!(!h.exists("gfx/interface/medals/iron_pact/medal_icon_iron_pact_strip.dds"));
    assert!(!h.engine.ledger.entries().unwrap().iter().any(|e| e.kind == "installed"));
}

#[test]
fn only_the_medal_family_takes_a_strip() {
    let h = openai_harness();
    let (_p, _c, focus) = h.make_processed("steel_gate", "k-strip-1");
    let approval = h.approve_all(&focus);
    let (m, ma) = approved_medal(&h, "m_0", &medal(80, 33));
    let e = h.install(&focus, &approval, json!({"strip": {"name": "x", "members": [{"target": m, "approval_id": ma}]}})).unwrap_err();
    assert_eq!(e.code, "strip_family_not_medal", "{e:?}");
    // a non-medal member is refused too
    let (m0, ma0) = approved_medal(&h, "m_1", &medal(90, 33));
    let e = h.install(&m0, &ma0, json!({"strip": {"name": "x", "members": [{"target": focus, "approval_id": approval}]}})).unwrap_err();
    assert_eq!(e.code, "strip_family_not_medal", "{e:?}");
    assert!(!h.exists("docs/assets/iron_pact/gfx_handoff.md"));
}

#[test]
fn an_installed_strip_is_not_overwritten_without_replace() {
    let h = openai_harness();
    let medals: Vec<(String, String)> = (0..3u8).map(|i| approved_medal(&h, &format!("m_{i}"), &medal(50 + i * 60, 33))).collect();
    strip_install(&h, "iron_pact", &medals, json!({})).unwrap();
    let e = strip_install(&h, "iron_pact", &medals, json!({})).unwrap_err();
    assert_eq!(e.code, "final_path_exists");
    strip_install(&h, "iron_pact", &medals, json!({"on_exists": "replace"})).unwrap();
}
