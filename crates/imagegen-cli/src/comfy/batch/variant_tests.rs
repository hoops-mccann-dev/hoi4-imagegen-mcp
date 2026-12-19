//! Variants over the shipped workflow: how they are edited, applied and recorded. No network, no Pod.

use super::variant::Change;
use super::*;

fn t2i() -> Value {
    json!({
        "5": {"class_type": "LoraLoaderModelOnly", "inputs": {"lora_name": "x.safetensors", "strength_model": 1.0}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "x"}},
        "8": {"class_type": "CLIPTextEncode", "inputs": {"text": ""}},
        "11": {"class_type": "KSampler", "inputs": {"seed": 42, "steps": 4, "cfg": 1.0, "denoise": 1.0, "model": ["5", 0]}},
        "13": {"class_type": "Hoi4OutputFilename", "inputs": {"source_filename": "text_to_image.png", "suffix": ""}},
    })
}

fn source() -> Value {
    json!({
        "2": {"class_type": "Hoi4LoadImage", "inputs": {"image": "source_portrait.jpg"}},
        "37": {"class_type": "CLIPTextEncode", "inputs": {"text": "make this portrait hoi4_portrait style"}},
        "43": {"class_type": "KSampler", "inputs": {"seed": 1, "steps": 4, "cfg": 1.0, "denoise": 1.0}},
        "45": {"class_type": "KSampler", "inputs": {"seed": 2, "steps": 4, "cfg": 1.0, "denoise": 1.0}},
        "47": {"class_type": "KSampler", "inputs": {"seed": 3, "steps": 4, "cfg": 1.0, "denoise": 1.0}},
    })
}

fn item(mode: &str, seed: Option<u64>) -> Item {
    Item {
        id: "a".into(),
        mode: mode.into(),
        source: None,
        prompt: Some("a marshal".into()),
        seed,
        name: "a".into(),
        out: "x".into(),
        character: None,
        role: "country_leader".into(),
        sizes: vec!["large".into()],
        attribution: None,
        variant: None,
        candidates: None,
    }
}

fn text(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

#[test]
fn the_defaults_survive_ten_edits_and_a_reset() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let base = t2i();
    let before = text(&base);
    let plain = build_workflow(&item("text_to_image", Some(7)), &base, None, None).unwrap();

    // ten edits, each one saved and read back as the commands do
    let mut v = Variant::new("grim", "text_to_image");
    let edits: [(&str, bool); 10] = [
        ("steps=8", true),
        ("cfg=2.5", true),
        ("denoise=0.9", true),
        ("negative_prompt=blurry, smiling", true),
        ("style_strength=0.8", true),
        ("steps", false),
        ("seed=5", true),
        ("raw:11:KSampler:cfg=3", true),
        ("cfg", false),
        ("steps=6", true),
    ];
    for (spec, is_set) in edits {
        v = variant::load(root, "grim").unwrap_or(v);
        if is_set {
            variant::set(&mut v, spec).unwrap();
        } else {
            variant::unset(&mut v, spec).unwrap();
        }
        variant::save(root, &v).unwrap();
    }
    let v = variant::load(root, "grim").unwrap();
    assert_eq!(v.history.len(), 10, "every edit is recorded");
    assert_eq!(v.history[0]["action"], "set");
    assert_eq!(v.history[5]["action"], "unset");
    assert_eq!(v.history[1]["what"], json!({"control": "cfg", "value": 2.5}));
    assert!(v.history.iter().all(|h| h["at"].as_str().is_some_and(|a| a.ends_with('Z'))));
    let get = |c: &str| v.changes.iter().find(|x| x.control.as_deref() == Some(c)).map(|x| x.value.clone());
    assert_eq!(get("steps"), Some(json!(6)));
    assert_eq!(get("cfg"), None, "unset took cfg out");
    assert_eq!(get("seed"), Some(json!(5)));
    assert!(v.changes.iter().any(|c| c.control.is_none() && c.input == "cfg" && c.value == json!(3)), "the raw edit stays");

    // while the variant has changes, its copy differs and the shipped workflow does not
    let changed = build_workflow(&item("text_to_image", None), &base, None, Some(&v)).unwrap();
    assert_eq!(changed["11"]["inputs"]["steps"], 6);
    assert_eq!(changed["11"]["inputs"]["seed"], 5, "the variant's seed is used when the item has none");
    assert_eq!(changed["8"]["inputs"]["text"], "blurry, smiling");
    assert_eq!(changed["11"]["inputs"]["model"], json!(["5", 0]), "a link is kept");
    assert_eq!(text(&base), before, "the shipped workflow is never edited");

    // the item's own seed wins over the variant's
    let own = build_workflow(&item("text_to_image", Some(7)), &base, None, Some(&v)).unwrap();
    assert_eq!(own["11"]["inputs"]["seed"], 7);
    assert_eq!(own["11"]["inputs"]["steps"], 6);

    // reset: no changes left, so the workflow is the one with no variant at all
    let mut v = v;
    variant::reset(&mut v);
    variant::save(root, &v).unwrap();
    let v = variant::load(root, "grim").unwrap();
    assert!(v.changes.is_empty());
    assert_eq!(v.history.last().unwrap()["action"], "reset");
    let after = build_workflow(&item("text_to_image", Some(7)), &base, None, Some(&v)).unwrap();
    assert_eq!(text(&after), text(&plain));
    assert_eq!(text(&base), before, "the defaults survived ten edits and a reset, byte for byte");
    assert_eq!(v.record(), json!({"name": "grim", "changes": []}));
}

#[test]
fn a_source_control_reaches_all_three_style_candidates_and_the_prompt_keeps_the_items_words() {
    let base = source();
    let mut v = Variant::new("soft", "source");
    variant::set(&mut v, "steps=9").unwrap();
    variant::set(&mut v, "style_prompt=make this portrait hoi4_portrait style, muted colours").unwrap();
    let mut it = item("source", Some(11));
    it.source = Some("s.png".into());
    let g = build_workflow(&it, &base, Some("up.png"), Some(&v)).unwrap();
    for n in ["43", "45", "47"] {
        assert_eq!(g[n]["inputs"]["steps"], 9, "node {n}");
    }
    assert_eq!(g["37"]["inputs"]["text"], "make this portrait hoi4_portrait style, muted colours, a marshal");
    assert_eq!(g["43"]["inputs"]["seed"], 11);
    assert_eq!(g["45"]["inputs"]["seed"], 2, "only the first candidate's seed is the item's");
}

#[test]
fn a_variant_whose_node_class_or_input_is_gone_is_stale_and_nothing_is_half_applied() {
    let base = t2i();
    let stale = |c: Change| {
        let mut v = Variant::new("old", "text_to_image");
        v.changes.push(Change { control: None, node: "8".into(), class: "CLIPTextEncode".into(), input: "text".into(), value: json!("ok") });
        v.changes.push(c);
        let e = build_workflow(&item("text_to_image", None), &base, None, Some(&v)).unwrap_err();
        assert_eq!(e.0, "variant_stale", "{}", e.1);
        e.1
    };
    let ch =
        |node: &str, class: &str, input: &str| Change { control: None, node: node.into(), class: class.into(), input: input.into(), value: json!(1) };
    assert!(stale(ch("99", "KSampler", "steps")).contains("no node 99"));
    assert!(stale(ch("11", "SamplerCustom", "steps")).contains("not a SamplerCustom"));
    assert!(stale(ch("11", "KSampler", "sigmas")).contains("no input 'sigmas'"));
    assert!(stale(ch("11", "KSampler", "model")).contains("linked"));
    let mut g = base.clone();
    let mut v = Variant::new("old", "text_to_image");
    v.changes.push(Change { control: None, node: "8".into(), class: "CLIPTextEncode".into(), input: "text".into(), value: json!("ok") });
    v.changes.push(ch("99", "KSampler", "steps"));
    assert!(variant::apply(&mut g, &v).is_err());
    assert_eq!(text(&g), text(&base), "the first change was not left behind");
}

#[test]
fn names_controls_and_values_are_checked_with_clear_errors() {
    for bad in ["", "Grim", "a b", "../x", "a.json", &"a".repeat(41)] {
        assert!(!variant::valid_name(bad), "{bad:?}");
    }
    assert!(variant::valid_name("grim-2_x") && variant::valid_name(&"a".repeat(40)));
    let mut v = Variant::new("v", "text_to_image");
    let code = |r: Result<(), (&'static str, String)>| r.unwrap_err();
    let e = code(variant::set(&mut v, "style_prompt=x"));
    assert_eq!(e.0, "unknown_control");
    assert!(e.1.contains("text_to_image") && e.1.contains("steps"), "it lists the controls: {}", e.1);
    assert_eq!(code(variant::set(&mut v, "steps=0")).0, "bad_value");
    assert_eq!(code(variant::set(&mut v, "steps=many")).0, "bad_value");
    assert_eq!(code(variant::set(&mut v, "steps")).0, "bad_value");
    assert_eq!(code(variant::set(&mut v, "denoise=1.5")).0, "bad_value");
    assert_eq!(code(variant::set(&mut v, "background=yes")).0, "bad_value");
    assert_eq!(code(variant::set(&mut v, "raw:11:KSampler=3")).0, "unknown_control");
    assert_eq!(code(variant::unset(&mut v, "steps")).0, "unknown_control", "nothing to unset");
    assert!(v.changes.is_empty() && v.history.is_empty(), "a refused edit leaves no trace");
    variant::set(&mut v, "raw:11:KSampler:steps=[1,2]").unwrap();
    assert_eq!(v.changes[0].value, json!("[1,2]"), "a list is never stored: it would be a link");
}

#[test]
fn a_variant_file_is_read_back_and_a_damaged_or_old_one_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(variant::load(root, "none").unwrap_err().0, "variant_missing");
    assert_eq!(variant::load(root, "No").unwrap_err().0, "bad_variant_name");
    std::fs::create_dir_all(root.join(variant::VARIANT_DIR)).unwrap();
    std::fs::write(variant::path(root, "bad"), "{broken").unwrap();
    assert_eq!(variant::load(root, "bad").unwrap_err().0, "variant_invalid");
    let mut v = Variant::new("old", "source");
    v.workflow = "comfyui-hoi4-portraits@v0.9".into();
    variant::save(root, &v).unwrap();
    assert_eq!(variant::load(root, "old").unwrap_err().0, "variant_stale");
}

/// The part of the pinned source workflow that makes, joins, saves and previews the three style candidates, with the classes
/// and the links of `comfyui-hoi4-portraits@v1.0.4`. The seeds are the ones the shipped file has.
pub(crate) fn full_source() -> Value {
    let mut g = serde_json::Map::new();
    let mut node = |id: &str, class: &str, inputs: Value| {
        g.insert(id.to_string(), json!({"class_type": class, "inputs": inputs}));
    };
    node("2", "Hoi4LoadImage", json!({"image": "source_portrait.jpg"}));
    node("10", "ImageScale", json!({"width": 1024, "height": 1365}));
    node("11", "UnetLoaderGGUF", json!({"unet_name": "flux-2-klein-9b-Q8_0.gguf"}));
    node("14", "LoraLoaderModelOnly", json!({"lora_name": "hoi4_portrait.safetensors", "strength_model": 1.0, "model": ["11", 0]}));
    node("37", "CLIPTextEncode", json!({"text": "make this portrait hoi4_portrait style"}));
    for (sampler, decode, seed) in [("43", "44", 757254001619850u64), ("45", "46", 629907966167866), ("47", "48", 42)] {
        node(sampler, "KSampler", json!({"seed": seed, "steps": 4, "cfg": 1.0, "denoise": 1.0}));
        node(decode, "VAEDecode", json!({"samples": [sampler, 0]}));
    }
    node("49", "ImageBatch", json!({"image1": ["44", 0], "image2": ["46", 0]}));
    node("50", "ImageBatch", json!({"image1": ["49", 0], "image2": ["48", 0]}));
    node("51", "LoadImage", json!({"image": "background.png"}));
    node("52", "Hoi4BackgroundReplace", json!({"image": ["50", 0], "background": ["51", 0], "use_background": true}));
    for (n, (pick, big, small, names, png, small_png, dds)) in
        [("53", "54", "55", "62", "63", "64", "65"), ("56", "57", "58", "66", "67", "68", "69"), ("59", "60", "61", "70", "71", "72", "73")]
            .into_iter()
            .enumerate()
    {
        node(pick, "ImageFromBatch", json!({"batch_index": n, "length": 1, "image": ["52", 0]}));
        node(big, "ImageScale", json!({"width": 1024, "height": 1365, "image": [pick, 0]}));
        node(small, "ImageScale", json!({"width": 156, "height": 210, "image": [big, 0]}));
        node(names, "Hoi4OutputFilename", json!({"source_filename": ["2", 2], "suffix": format!("_{}", n + 1)}));
        node(png, "Hoi4SavePNG", json!({"filename_prefix": [names, 0], "images": [big, 0]}));
        node(small_png, "Hoi4SavePNG", json!({"filename_prefix": [names, 1], "images": [small, 0]}));
        node(dds, "Hoi4SaveDDS", json!({"filename_prefix": [names, 2], "images": [small, 0]}));
    }
    node("80", "PreviewImage", json!({"images": ["54", 0]}));
    node("81", "PreviewImage", json!({"images": ["57", 0]}));
    node("82", "PreviewImage", json!({"images": ["60", 0]}));
    Value::Object(g)
}

fn ids(g: &Value) -> Vec<String> {
    let mut v: Vec<String> = g.as_object().unwrap().keys().cloned().collect();
    v.sort_by_key(|k| k.parse::<u32>().unwrap());
    v
}

#[test]
fn one_candidate_keeps_the_first_and_removes_the_rest_of_the_copy_only() {
    let base = full_source();
    let before = text(&base);
    let mut g = build_workflow(
        &{
            let mut i = item("source", Some(11));
            i.source = Some("s.png".into());
            i
        },
        &base,
        Some("up.png"),
        None,
    )
    .unwrap();
    variant::rewire_candidates(&mut g, 1).unwrap();
    assert_eq!(g["52"]["inputs"]["image"], json!(["44", 0]));
    let gone = ["45", "46", "47", "48", "49", "50", "56", "57", "58", "59", "60", "61", "66", "67", "68", "69", "70", "71", "72", "73", "81", "82"];
    for n in gone {
        assert!(g.get(n).is_none(), "node {n} is removed");
    }
    for n in ["43", "44", "52", "53", "54", "55", "62", "63", "64", "65", "80"] {
        assert!(g.get(n).is_some(), "node {n} stays");
    }
    assert_eq!(g["43"]["inputs"]["seed"], 11);
    assert_eq!(ids(&g).len(), ids(&base).len() - gone.len());
    assert_eq!(text(&base), before, "the shipped workflow is never edited");
}

#[test]
fn two_candidates_join_the_first_two_and_three_leave_the_graph_as_it_is() {
    let base = full_source();
    let mut two = base.clone();
    variant::rewire_candidates(&mut two, 2).unwrap();
    assert_eq!(two["52"]["inputs"]["image"], json!(["49", 0]));
    for n in ["47", "48", "50", "59", "60", "61", "70", "71", "72", "73", "82"] {
        assert!(two.get(n).is_none(), "node {n} is removed");
    }
    for n in ["45", "46", "49", "56", "57", "58", "66", "67", "68", "69", "81"] {
        assert!(two.get(n).is_some(), "node {n} stays");
    }
    let mut three = base.clone();
    variant::rewire_candidates(&mut three, 3).unwrap();
    assert_eq!(text(&three), text(&base));
}

#[test]
fn a_workflow_that_lacks_a_node_the_rewiring_needs_is_stale_and_unchanged() {
    for (count, node, class) in [(2u8, "49", None), (1, "56", None), (1, "44", None), (2, "52", None), (1, "67", Some("KSampler"))] {
        let mut g = full_source();
        match class {
            None => {
                g.as_object_mut().unwrap().remove(node);
            }
            Some(c) => g[node]["class_type"] = json!(c),
        }
        let before = text(&g);
        let e = variant::rewire_candidates(&mut g, count).unwrap_err();
        assert_eq!(e.0, "variant_stale", "count {count}, node {node}: {e:?}");
        assert!(e.1.contains(node), "{}", e.1);
        assert_eq!(text(&g), before, "nothing is half applied");
    }
    // a node that stays but still reads a removed one
    let mut g = full_source();
    g["80"]["inputs"]["images"] = json!(["57", 0]);
    let before = text(&g);
    let e = variant::rewire_candidates(&mut g, 1).unwrap_err();
    assert_eq!(e.0, "variant_stale");
    assert!(e.1.contains("node 80") && e.1.contains("57"), "{}", e.1);
    assert_eq!(text(&g), before);
}

#[test]
fn candidates_is_a_variant_control_that_is_saved_read_back_and_never_edits_a_node() {
    let mut v = Variant::new("two", "source");
    variant::set(&mut v, "candidates=2").unwrap();
    assert_eq!(variant::candidates_of(&v), Some(2));
    variant::set(&mut v, "candidates=3").unwrap();
    assert_eq!(v.changes.len(), 1, "setting it again replaces it");
    assert_eq!(variant::candidates_of(&v), Some(3));
    assert_eq!(variant::set(&mut v, "candidates=4").unwrap_err().0, "bad_value");
    assert_eq!(variant::set(&mut v, "candidates=0").unwrap_err().0, "bad_value");
    assert_eq!(variant::set(&mut Variant::new("t", "text_to_image"), "candidates=2").unwrap_err().0, "unknown_control");
    // applying it changes no input
    let base = full_source();
    let mut g = base.clone();
    variant::apply(&mut g, &v).unwrap();
    assert_eq!(text(&g), text(&base));
    // a hand-edited file with a wrong count is stale
    v.changes[0].value = json!(9);
    assert_eq!(variant::candidates_of(&v), None);
    assert_eq!(variant::apply(&mut g, &v).unwrap_err().0, "variant_stale");
    variant::set(&mut v, "candidates=1").unwrap();
    variant::unset(&mut v, "candidates").unwrap();
    assert!(v.changes.is_empty());
    assert!(variant::CONTROLS.iter().any(|c| c.name == "candidates" && c.mode == "source"));
}
