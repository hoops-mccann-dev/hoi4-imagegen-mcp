//! The list of a Pod batch: parsing and checking. Free: nothing here touches a network.
//!
//! The list is JSON, `schema` 1, naming the workflow release it was written for, the model and the items. Parsing returns a
//! fatal error (`list_invalid`) for a list that cannot be read at all, and checking returns one answer per item, so one bad
//! item never hides the others.

use std::path::{Component, Path, PathBuf};

use imagegen_core::pixels::{self, DecodeLimits};
use imagegen_providers::pod;
use serde_json::{json, Value};

/// The roles an item may have.
pub const ROLES: [&str; 6] = ["country_leader", "army", "navy", "advisor", "operative", "scientist"];
/// The modes an item may have.
pub const MODES: [&str; 3] = ["source", "text_to_image", "processing_only"];
/// The most items one list may hold.
pub const MAX_ITEMS: usize = 100;
/// The smallest side of a source picture, in pixels.
pub const MIN_SOURCE_SIDE: u32 = 256;
/// The largest source file, in bytes.
pub const MAX_SOURCE_BYTES: usize = 24 * 1024 * 1024;
/// The size of the small portrait, as HOI4's general and advisor icons.
pub const SMALL_SIZE: [u32; 2] = [65, 67];

/// One item of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Unique in the list.
    pub id: String,
    /// `source`, `text_to_image` or `processing_only`.
    pub mode: String,
    /// The picture of a `source` or `processing_only` item, relative to the project.
    pub source: Option<String>,
    /// The prompt of a `text_to_image` item, or extra words for a `source` item.
    pub prompt: Option<String>,
    /// A seed.
    pub seed: Option<u64>,
    /// The file name without its extension, and the sprite name's stem.
    pub name: String,
    /// The folder of the DDS, relative to the project.
    pub out: String,
    /// The character this portrait is for, passed through to the result.
    pub character: Option<String>,
    /// The role.
    pub role: String,
    /// `large` and `small`.
    pub sizes: Vec<String>,
    /// Where a source picture comes from, passed through unchanged.
    pub attribution: Option<Value>,
    /// The saved variant (see `comfy variant`) this portrait is made with, or `None` for the run's default or the shipped defaults.
    pub variant: Option<String>,
    /// How many style candidates a `source` item renders (1, 2 or 3). `Some(0)` stands for a value that is not a whole number.
    /// `None` leaves it to the variant, the run and the default.
    pub candidates: Option<u64>,
}

/// A parsed list.
#[derive(Debug, Clone, PartialEq)]
pub struct List {
    /// The model.
    pub model: String,
    /// The items.
    pub items: Vec<Item>,
}

/// The list's one example: the workflow's own example prompt, a name and a folder.
pub fn example_list_text() -> String {
    serde_json::to_string_pretty(&json!({
        "schema": 1,
        "workflow": pod::WORKFLOW_ID,
        "model": "gguf-q8",
        "items": [{
            "id": "example_bear",
            "mode": "text_to_image",
            "prompt": "hoi4_portrait style, a soviet soldier with the head of a brown bear wearing a soviet hat, ears still visible. No military uniform decorations.",
            "seed": 42,
            "name": "example_bear",
            "out": "gfx/leaders/EXA",
            "character": "EXA_example_bear",
            "role": "country_leader"
        }]
    }))
    .unwrap_or_default()
}

fn safe_word(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// A path that stays inside the project: relative, forward slashes, no `..`, no drive.
pub fn safe_relative(p: &str) -> bool {
    if p.is_empty() || p.len() > 240 || p.contains('\\') || p.contains(':') || p.starts_with('/') {
        return false;
    }
    Path::new(p).components().all(|c| matches!(c, Component::Normal(_)))
}

/// Default sizes of a role: a leader needs the large portrait, any other role both.
pub fn default_sizes(role: &str) -> Vec<String> {
    if role == "country_leader" {
        vec!["large".to_string()]
    } else {
        vec!["large".to_string(), "small".to_string()]
    }
}

/// Parse a list. The error is the message of `list_invalid`.
pub fn parse(text: &str) -> Result<List, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the list is not valid JSON: {e}"))?;
    if v["schema"] != json!(1) {
        return Err("the list must have \"schema\": 1".into());
    }
    if let Some(w) = v.get("workflow").and_then(Value::as_str) {
        if w != pod::WORKFLOW_ID {
            return Err(format!("the list names the workflow '{w}', and this tool runs '{}'", pod::WORKFLOW_ID));
        }
    }
    let model = v.get("model").and_then(Value::as_str).unwrap_or("gguf-q8").to_string();
    if !pod::MODELS.contains(&model.as_str()) {
        return Err(format!("the model '{model}' is not one of {}", pod::MODELS.join(", ")));
    }
    let raw = v.get("items").and_then(Value::as_array).ok_or("the list has no \"items\" array")?;
    if raw.is_empty() {
        return Err("the list has no items".into());
    }
    if raw.len() > MAX_ITEMS {
        return Err(format!("the list has {} items, and one run takes at most {MAX_ITEMS}", raw.len()));
    }
    let mut items = Vec::new();
    for (i, it) in raw.iter().enumerate() {
        let s = |k: &str| it.get(k).and_then(Value::as_str).map(str::to_string);
        let role = s("role").unwrap_or_else(|| "country_leader".to_string());
        let sizes = match it.get("sizes") {
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            _ => default_sizes(&role),
        };
        items.push(Item {
            id: s("id").unwrap_or_else(|| format!("item_{}", i + 1)),
            mode: s("mode").unwrap_or_default(),
            source: s("source"),
            prompt: s("prompt"),
            seed: it.get("seed").and_then(Value::as_u64),
            name: s("name").unwrap_or_default(),
            out: s("out").unwrap_or_default(),
            character: s("character"),
            role,
            sizes,
            attribution: it.get("attribution").cloned().filter(Value::is_object),
            variant: s("variant"),
            candidates: it.get("candidates").map(|c| c.as_u64().unwrap_or(0)),
        });
    }
    Ok(List { model, items })
}

/// The files an item writes, relative to the project: the large DDS and, when the item asks for it, the small one.
pub fn dds_paths(item: &Item) -> Vec<String> {
    let mut v = Vec::new();
    if item.sizes.iter().any(|s| s == "large") {
        v.push(format!("{}/{}.dds", item.out, item.name));
    }
    if item.sizes.iter().any(|s| s == "small") {
        v.push(format!("{}/{}_small.dds", item.out, item.name));
    }
    v
}

/// What is wrong with one item: a stable code and a message. `None` when it is fine. `seen` holds the ids before it.
pub fn check_item(item: &Item, root: &Path, seen: &[String], overwrite: bool) -> Option<(&'static str, String)> {
    if !safe_word(&item.id, 64) {
        return Some(("bad_name", format!("the id '{}' must be 1 to 64 letters, digits or underscores", item.id)));
    }
    if seen.iter().any(|s| s == &item.id) {
        return Some(("duplicate_id", format!("the id '{}' is used twice", item.id)));
    }
    if !MODES.contains(&item.mode.as_str()) {
        return Some(("bad_mode", format!("the mode '{}' is not one of {}", item.mode, MODES.join(", "))));
    }
    if !safe_word(&item.name, 80) {
        return Some(("bad_name", format!("the name '{}' must be 1 to 80 letters, digits or underscores", item.name)));
    }
    if !safe_relative(&item.out) {
        return Some(("bad_out", format!("the out folder '{}' must be a folder inside the project, with forward slashes", item.out)));
    }
    if !ROLES.contains(&item.role.as_str()) {
        return Some(("bad_role", format!("the role '{}' is not one of {}", item.role, ROLES.join(", "))));
    }
    if item.sizes.is_empty() || item.sizes.iter().any(|s| s != "large" && s != "small") {
        return Some(("bad_sizes", "sizes must be [\"large\"], [\"small\"] or both".to_string()));
    }
    if let Some(c) = item.candidates {
        if !(1..=3).contains(&c) {
            return Some(("bad_candidates", "candidates must be 1, 2 or 3".to_string()));
        }
        if item.mode != "source" {
            return Some(("bad_candidates", format!("candidates only applies to a source item, and '{}' is mode {}", item.id, item.mode)));
        }
    }
    if item.mode == "text_to_image" {
        match item.prompt.as_deref().map(str::trim) {
            None | Some("") => return Some(("prompt_missing", "a text_to_image item needs a prompt".to_string())),
            Some(p) if p.chars().count() > 1000 => return Some(("prompt_missing", "the prompt is longer than 1000 characters".to_string())),
            _ => {}
        }
    } else if let Some(p) = item.prompt.as_deref() {
        if p.chars().count() > 400 {
            return Some(("prompt_missing", "the extra prompt words are longer than 400 characters".to_string()));
        }
    }
    if item.mode != "text_to_image" {
        let Some(src) = item.source.as_deref() else {
            return Some(("source_missing", format!("a {} item needs a source picture", item.mode)));
        };
        if let Some(problem) = check_source(src, root) {
            return Some(problem);
        }
    }
    if !overwrite {
        for p in dds_paths(item) {
            if root.join(&p).exists() {
                return Some(("file_exists", format!("{p} already exists. Choose another name, or pass --overwrite")));
            }
        }
    }
    None
}

/// The source picture: inside the project, there, a readable picture, large enough.
fn check_source(src: &str, root: &Path) -> Option<(&'static str, String)> {
    if !safe_relative(src) {
        return Some(("source_missing", format!("the source '{src}' must be a file inside the project, with forward slashes")));
    }
    let path: PathBuf = root.join(src);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(_) => return Some(("source_missing", format!("the source picture '{src}' does not exist"))),
    };
    if bytes.len() > MAX_SOURCE_BYTES {
        return Some(("source_unreadable", format!("the source picture '{src}' is larger than {} MB", MAX_SOURCE_BYTES / 1024 / 1024)));
    }
    match pixels::decode(&bytes, Some(src), DecodeLimits::default()) {
        Err(e) => Some(("source_unreadable", format!("the source picture '{src}' cannot be read: {e}"))),
        Ok((img, _)) if img.width.min(img.height) < MIN_SOURCE_SIDE => Some((
            "source_too_small",
            format!("the source picture '{src}' is {}x{}, and each side needs at least {MIN_SOURCE_SIDE} pixels", img.width, img.height),
        )),
        Ok(_) => None,
    }
}

/// The estimate of one run: minutes and USD, low and high, for a price per hour.
pub fn estimate(items: usize, usd_per_hour: Option<f64>) -> Value {
    let n = items as u64;
    // measured seconds of the first real run replace these: boot, install and download take about 8 minutes, an item about a minute
    let low = 9 + n;
    let high = 16 + 3 * n;
    let usd = |minutes: u64| usd_per_hour.map(|p| ((minutes as f64 / 60.0 * p * 1.25) * 100.0 - 1e-6).ceil() / 100.0);
    json!({"minutes_low": low, "minutes_high": high, "usd_low": usd(low), "usd_high": usd(high)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use imagegen_core::pixels::{encode_png, Rgba};

    fn item(mode: &str) -> Item {
        Item {
            id: "gen_marshal".into(),
            mode: mode.into(),
            source: None,
            prompt: Some("hoi4_portrait style, a marshal".into()),
            seed: Some(41),
            name: "gen_marshal".into(),
            out: "gfx/leaders/AAA".into(),
            character: None,
            role: "country_leader".into(),
            sizes: vec!["large".into()],
            attribution: None,
            variant: None,
            candidates: None,
        }
    }

    #[test]
    fn the_example_list_parses_and_checks() {
        let l = parse(&example_list_text()).unwrap();
        assert_eq!(l.model, "gguf-q8");
        assert_eq!(l.items.len(), 1);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check_item(&l.items[0], dir.path(), &[], false), None);
    }

    #[test]
    fn roles_choose_the_default_sizes() {
        let l = parse(
            r#"{"schema":1,"items":[
              {"id":"a","mode":"text_to_image","prompt":"p","name":"a","out":"x","role":"country_leader"},
              {"id":"b","mode":"text_to_image","prompt":"p","name":"b","out":"x","role":"advisor"},
              {"id":"c","mode":"text_to_image","prompt":"p","name":"c","out":"x","role":"army","sizes":["small"]}]}"#,
        )
        .unwrap();
        assert_eq!(l.items[0].sizes, vec!["large"]);
        assert_eq!(l.items[1].sizes, vec!["large", "small"]);
        assert_eq!(l.items[2].sizes, vec!["small"]);
        assert_eq!(dds_paths(&l.items[1]), vec!["x/b.dds", "x/b_small.dds"]);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_one_fatal_error() {
        assert!(parse("{broken").unwrap_err().contains("JSON"));
        assert!(parse(r#"{"schema":2,"items":[{}]}"#).unwrap_err().contains("schema"));
        assert!(parse(r#"{"schema":1,"items":[]}"#).unwrap_err().contains("no items"));
        assert!(parse(r#"{"schema":1,"model":"big","items":[{}]}"#).unwrap_err().contains("model"));
        assert!(parse(r#"{"schema":1,"workflow":"other@v9","items":[{}]}"#).unwrap_err().contains("workflow"));
        let many: Vec<Value> = (0..=MAX_ITEMS).map(|i| json!({"id": format!("i{i}")})).collect();
        assert!(parse(&json!({"schema": 1, "items": many}).to_string()).unwrap_err().contains("at most"));
    }

    #[test]
    fn each_item_is_checked_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut bad_mode = item("text_to_image");
        bad_mode.mode = "photo".into();
        assert_eq!(check_item(&bad_mode, root, &[], false).unwrap().0, "bad_mode");
        let mut no_prompt = item("text_to_image");
        no_prompt.prompt = None;
        assert_eq!(check_item(&no_prompt, root, &[], false).unwrap().0, "prompt_missing");
        let mut bad_out = item("text_to_image");
        bad_out.out = "../elsewhere".into();
        assert_eq!(check_item(&bad_out, root, &[], false).unwrap().0, "bad_out");
        bad_out.out = "/abs".into();
        assert_eq!(check_item(&bad_out, root, &[], false).unwrap().0, "bad_out");
        let mut bad_name = item("text_to_image");
        bad_name.name = "a b".into();
        assert_eq!(check_item(&bad_name, root, &[], false).unwrap().0, "bad_name");
        let mut bad_role = item("text_to_image");
        bad_role.role = "king".into();
        assert_eq!(check_item(&bad_role, root, &[], false).unwrap().0, "bad_role");
        let mut bad_sizes = item("text_to_image");
        bad_sizes.sizes = vec!["huge".into()];
        assert_eq!(check_item(&bad_sizes, root, &[], false).unwrap().0, "bad_sizes");
        assert_eq!(check_item(&item("text_to_image"), root, &["gen_marshal".to_string()], false).unwrap().0, "duplicate_id");
        assert_eq!(check_item(&item("text_to_image"), root, &[], false), None);
    }

    #[test]
    fn a_source_must_exist_be_a_picture_and_be_large_enough() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("sources")).unwrap();
        let mut it = item("source");
        it.source = Some("sources/marshal.png".into());
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "source_missing");
        std::fs::write(root.join("sources/marshal.png"), b"not a picture").unwrap();
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "source_unreadable");
        std::fs::write(root.join("sources/marshal.png"), encode_png(&Rgba::filled(100, 120, [9, 9, 9, 255])).unwrap()).unwrap();
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "source_too_small");
        std::fs::write(root.join("sources/marshal.png"), encode_png(&Rgba::filled(300, 400, [9, 9, 9, 255])).unwrap()).unwrap();
        assert_eq!(check_item(&it, root, &[], false), None);
        it.source = Some("../outside.png".into());
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "source_missing", "a source outside the project is not read");
        it.source = None;
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "source_missing");
    }

    #[test]
    fn a_file_that_exists_is_refused_unless_overwrite_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("gfx/leaders/AAA")).unwrap();
        std::fs::write(root.join("gfx/leaders/AAA/gen_marshal.dds"), b"x").unwrap();
        let it = item("text_to_image");
        assert_eq!(check_item(&it, root, &[], false).unwrap().0, "file_exists");
        assert_eq!(check_item(&it, root, &[], true), None);
        let mut small = item("text_to_image");
        small.sizes = vec!["small".into()];
        assert_eq!(check_item(&small, root, &[], false), None, "only the files the item writes are looked at");
    }

    #[test]
    fn the_estimate_grows_with_the_items_and_needs_a_price_for_dollars() {
        let e = estimate(3, Some(0.16));
        assert_eq!(e["minutes_low"], 12);
        assert_eq!(e["minutes_high"], 25);
        assert_eq!(e["usd_low"], 0.04);
        assert_eq!(e["usd_high"], 0.09);
        let none = estimate(3, None);
        assert!(none["usd_low"].is_null() && none["usd_high"].is_null());
    }
}
