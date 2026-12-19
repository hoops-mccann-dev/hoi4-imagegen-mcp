//! `comfy variant`: saved, named differences from the shipped portrait workflow.
//!
//! The shipped workflow is pinned (`pod::WORKFLOW_ID`) and is never edited. A variant is a small JSON file under
//! `.hoi4-imagegen/variants/<name>.json` in the project, so it travels with the mod in Git. It lists changes of single inputs
//! of single nodes. A run applies them to its own copy of the workflow the Pod serves, so the defaults stay as they are, and
//! `reset` empties a variant, which makes it the defaults again. Every portrait the run makes records the variant it used.
//!
//! Users edit by control name (`steps`, `style_prompt`, ...), a short name for the node and input behind it. A raw edit
//! (`raw:<node>:<class>:<input>=<value>`) is allowed for any node, and it is checked against the pinned workflow when a run
//! applies it: a node, class or input that is missing makes the item fail with `variant_stale`, never a silent skip.
//! Nothing here touches a network.

use std::path::{Path, PathBuf};

use clap::Subcommand;
use imagegen_providers::pod;

use super::*;

/// The version of a variant file.
pub const VARIANT_SCHEMA: u64 = 1;
/// The folder, inside the project, that holds the variants.
pub const VARIANT_DIR: &str = ".hoi4-imagegen/variants";
/// The most history lines a variant file keeps.
const MAX_HISTORY: usize = 200;
/// The longest text value.
const MAX_TEXT: usize = 1000;

/// The modes a variant can be for.
pub const MODES: [&str; 2] = ["source", "text_to_image"];

/// One input of one node of the pinned workflow.
pub struct Target {
    pub node: &'static str,
    pub class: &'static str,
    pub input: &'static str,
}

/// What a control's value is.
#[derive(Clone, Copy)]
pub enum Kind {
    Text,
    Int(i64, i64),
    Float(f64, f64),
    Seed,
    Bool,
}

/// A control: a short name for one or more inputs of the pinned workflow of a mode.
pub struct Control {
    pub name: &'static str,
    pub mode: &'static str,
    pub kind: Kind,
    pub targets: &'static [Target],
    pub help: &'static str,
}

const fn t(node: &'static str, class: &'static str, input: &'static str) -> Target {
    Target { node, class, input }
}

const SRC_SAMPLERS: &[Target] = &[t("43", "KSampler", "steps"), t("45", "KSampler", "steps"), t("47", "KSampler", "steps")];
const SRC_CFG: &[Target] = &[t("43", "KSampler", "cfg"), t("45", "KSampler", "cfg"), t("47", "KSampler", "cfg")];
const SRC_DENOISE: &[Target] = &[t("43", "KSampler", "denoise"), t("45", "KSampler", "denoise"), t("47", "KSampler", "denoise")];

/// Every control. The nodes are those of `comfyui-hoi4-portraits@v1.0.4`.
pub const CONTROLS: &[Control] = &[
    Control {
        name: "style_prompt",
        mode: "source",
        kind: Kind::Text,
        targets: &[t("37", "CLIPTextEncode", "text")],
        help: "the style words the portrait is made from (an item's own prompt is added after them)",
    },
    Control {
        name: "negative_prompt",
        mode: "source",
        kind: Kind::Text,
        targets: &[t("38", "CLIPTextEncode", "text")],
        help: "what the style pass is told to avoid",
    },
    Control {
        name: "style_strength",
        mode: "source",
        kind: Kind::Float(0.0, 2.0),
        targets: &[t("14", "LoraLoaderModelOnly", "strength_model")],
        help: "strength of the HOI4 portrait style",
    },
    Control {
        name: "guidance",
        mode: "source",
        kind: Kind::Float(0.0, 30.0),
        targets: &[t("39", "FluxGuidance", "guidance")],
        help: "prompt guidance",
    },
    Control { name: "steps", mode: "source", kind: Kind::Int(1, 100), targets: SRC_SAMPLERS, help: "sampler steps of the three style candidates" },
    Control { name: "cfg", mode: "source", kind: Kind::Float(0.0, 30.0), targets: SRC_CFG, help: "sampler cfg of the three style candidates" },
    Control {
        name: "denoise",
        mode: "source",
        kind: Kind::Float(0.0, 1.0),
        targets: SRC_DENOISE,
        help: "how far the style may change the picture, 1 is fully",
    },
    Control {
        name: "seed",
        mode: "source",
        kind: Kind::Seed,
        targets: &[t("43", "KSampler", "seed")],
        help: "seed of the first style candidate (an item's own seed wins)",
    },
    Control {
        name: "background",
        mode: "source",
        kind: Kind::Bool,
        targets: &[t("52", "Hoi4BackgroundReplace", "use_background")],
        help: "put the portrait on the background picture",
    },
    Control {
        name: "background_image",
        mode: "source",
        kind: Kind::Text,
        targets: &[t("51", "LoadImage", "image")],
        help: "the background picture, a file name in ComfyUI's input folder",
    },
    Control {
        name: "candidates",
        mode: "source",
        kind: Kind::Int(1, 3),
        targets: &[],
        help: "how many style candidates are rendered (1, 2 or 3), and shown on the contact sheet. Each extra one costs about a third of the item's render time. Default 1 on RunPod",
    },
    Control {
        name: "negative_prompt",
        mode: "text_to_image",
        kind: Kind::Text,
        targets: &[t("8", "CLIPTextEncode", "text")],
        help: "what the picture is told to avoid",
    },
    Control {
        name: "style_strength",
        mode: "text_to_image",
        kind: Kind::Float(0.0, 2.0),
        targets: &[t("5", "LoraLoaderModelOnly", "strength_model")],
        help: "strength of the HOI4 portrait style",
    },
    Control {
        name: "guidance",
        mode: "text_to_image",
        kind: Kind::Float(0.0, 30.0),
        targets: &[t("9", "FluxGuidance", "guidance")],
        help: "prompt guidance",
    },
    Control { name: "steps", mode: "text_to_image", kind: Kind::Int(1, 100), targets: &[t("11", "KSampler", "steps")], help: "sampler steps" },
    Control { name: "cfg", mode: "text_to_image", kind: Kind::Float(0.0, 30.0), targets: &[t("11", "KSampler", "cfg")], help: "sampler cfg" },
    Control {
        name: "denoise",
        mode: "text_to_image",
        kind: Kind::Float(0.0, 1.0),
        targets: &[t("11", "KSampler", "denoise")],
        help: "denoise, 1 is a fresh picture",
    },
    Control {
        name: "seed",
        mode: "text_to_image",
        kind: Kind::Seed,
        targets: &[t("11", "KSampler", "seed")],
        help: "seed (an item's own seed wins)",
    },
    Control {
        name: "background",
        mode: "text_to_image",
        kind: Kind::Bool,
        targets: &[t("14", "Hoi4BackgroundReplace", "use_background")],
        help: "put the portrait on the background picture",
    },
    Control {
        name: "background_image",
        mode: "text_to_image",
        kind: Kind::Text,
        targets: &[t("17", "LoadImage", "image")],
        help: "the background picture, a file name in ComfyUI's input folder",
    },
];

/// The control of a name for a mode.
pub fn control(name: &str, mode: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|c| c.name == name && c.mode == mode)
}

/// A variant name: 1 to 40 of `a-z`, `0-9`, `_` and `-`.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 40 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// One change: the input of a node, set to a value.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The control that made it, `None` for a raw edit.
    pub control: Option<String>,
    pub node: String,
    pub class: String,
    pub input: String,
    pub value: Value,
}

impl Change {
    fn to_json(&self) -> Value {
        let mut v = json!({"node": self.node, "class": self.class, "input": self.input, "value": self.value});
        if let Some(c) = &self.control {
            v["control"] = json!(c);
        }
        v
    }

    fn from_json(v: &Value) -> Option<Change> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let value = v.get("value")?.clone();
        if !is_scalar(&value) {
            return None;
        }
        Some(Change { control: s("control"), node: s("node")?, class: s("class")?, input: s("input")?, value })
    }
}

fn is_scalar(v: &Value) -> bool {
    matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

/// A variant, as the file holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: String,
    pub workflow: String,
    pub mode: String,
    pub changes: Vec<Change>,
    pub note: Option<String>,
    /// One line per edit: `at`, `action` and what it was about.
    pub history: Vec<Value>,
}

impl Variant {
    pub fn new(name: &str, mode: &str) -> Variant {
        Variant { name: name.into(), workflow: pod::WORKFLOW_ID.into(), mode: mode.into(), changes: Vec::new(), note: None, history: Vec::new() }
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "schema": VARIANT_SCHEMA, "name": self.name, "workflow": self.workflow, "mode": self.mode,
            "changes": self.changes.iter().map(Change::to_json).collect::<Vec<_>>(),
            "history": self.history,
        });
        if let Some(n) = &self.note {
            v["note"] = json!(n);
        }
        v
    }

    pub fn from_json(v: &Value) -> Result<Variant, String> {
        if v["schema"] != json!(VARIANT_SCHEMA) {
            return Err("the variant must have \"schema\": 1".into());
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let name = s("name").filter(|n| valid_name(n)).ok_or("the variant has no valid name")?;
        let mode = s("mode").filter(|m| MODES.contains(&m.as_str())).ok_or("the variant's mode must be source or text_to_image")?;
        let workflow = s("workflow").ok_or("the variant names no workflow")?;
        let mut changes = Vec::new();
        for c in v.get("changes").and_then(Value::as_array).ok_or("the variant has no \"changes\" array")? {
            changes.push(Change::from_json(c).ok_or("a change needs node, class, input and a text, number or true/false value")?);
        }
        let history = v.get("history").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(Variant { name, workflow, mode, changes, note: s("note"), history })
    }

    /// What a portrait's record says about this variant: its name and every change.
    pub fn record(&self) -> Value {
        json!({"name": self.name, "changes": self.changes.iter().map(Change::to_json).collect::<Vec<_>>()})
    }

    fn log(&mut self, action: &str, what: Value) {
        self.history.push(json!({"at": imagegen_core::hashing::rfc3339_utc(now_secs()), "action": action, "what": what}));
        let over = self.history.len().saturating_sub(MAX_HISTORY);
        self.history.drain(..over);
    }
}

pub fn path(root: &Path, name: &str) -> PathBuf {
    root.join(VARIANT_DIR).join(format!("{name}.json"))
}

type Fault = (&'static str, String);

/// Read a variant of the project. `variant_missing`, `variant_invalid` or, for another workflow pin, `variant_stale`.
pub fn load(root: &Path, name: &str) -> Result<Variant, Fault> {
    if !valid_name(name) {
        return Err(("bad_variant_name", format!("the variant name '{name}' must be 1 to 40 of a-z, 0-9, _ and -")));
    }
    let p = path(root, name);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(("variant_missing", format!("there is no variant '{name}' in this project")));
        }
        Err(e) => return Err(("variant_invalid", format!("cannot read the variant '{name}': {e}"))),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| ("variant_invalid", format!("the variant '{name}' is not valid JSON: {e}")))?;
    let var = Variant::from_json(&v).map_err(|m| ("variant_invalid", format!("the variant '{name}': {m}")))?;
    if var.name != name {
        return Err(("variant_invalid", format!("the file of '{name}' holds the variant '{}'", var.name)));
    }
    if var.workflow != pod::WORKFLOW_ID {
        return Err((
            "variant_stale",
            format!("the variant '{name}' was made for the workflow '{}', and this tool runs '{}'", var.workflow, pod::WORKFLOW_ID),
        ));
    }
    Ok(var)
}

pub fn save(root: &Path, v: &Variant) -> Result<(), String> {
    let p = path(root, &v.name);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot make the variants folder: {e}"))?;
    }
    let text = format!("{}\n", serde_json::to_string_pretty(&v.to_json()).map_err(|e| e.to_string())?);
    std::fs::write(&p, text).map_err(|e| format!("cannot write the variant '{}': {e}", v.name))
}

fn parse_value(kind: Kind, text: &str) -> Result<Value, String> {
    match kind {
        Kind::Text => {
            if text.chars().count() > MAX_TEXT {
                return Err(format!("the text is longer than {MAX_TEXT} characters"));
            }
            Ok(json!(text))
        }
        Kind::Int(lo, hi) => {
            let n: i64 = text.trim().parse().map_err(|_| format!("'{text}' is not a whole number"))?;
            if n < lo || n > hi {
                return Err(format!("{n} is outside {lo} to {hi}"));
            }
            Ok(json!(n))
        }
        Kind::Float(lo, hi) => {
            let n: f64 = text.trim().parse().map_err(|_| format!("'{text}' is not a number"))?;
            if !n.is_finite() || n < lo || n > hi {
                return Err(format!("{text} is outside {lo} to {hi}"));
            }
            Ok(json!(n))
        }
        Kind::Seed => Ok(json!(text.trim().parse::<u64>().map_err(|_| format!("'{text}' is not a seed (a whole number from 0)"))?)),
        Kind::Bool => match text.trim() {
            "true" => Ok(json!(true)),
            "false" => Ok(json!(false)),
            _ => Err(format!("'{text}' is not true or false")),
        },
    }
}

/// A raw value: a JSON text, number or true/false when it parses as one, else the text itself. Never a list or an object,
/// because a list in a workflow is a link to another node.
fn parse_raw_value(text: &str) -> Result<Value, String> {
    let v = serde_json::from_str::<Value>(text).ok().filter(is_scalar).unwrap_or_else(|| json!(text));
    if let Value::String(s) = &v {
        if s.chars().count() > MAX_TEXT {
            return Err(format!("the text is longer than {MAX_TEXT} characters"));
        }
    }
    Ok(v)
}

fn controls_of(mode: &str) -> String {
    CONTROLS.iter().filter(|c| c.mode == mode).map(|c| c.name).collect::<Vec<_>>().join(", ")
}

/// Set one change, `control=value` or `raw:<node>:<class>:<input>=<value>`. This is the code `comfy variant set` runs.
pub fn set(v: &mut Variant, spec: &str) -> Result<(), Fault> {
    let (key, value) = spec.split_once('=').ok_or(("bad_value", format!("'{spec}' needs the form <control>=<value>")))?;
    let key = key.trim();
    if let Some(raw) = key.strip_prefix("raw:") {
        let parts: Vec<&str> = raw.split(':').collect();
        let [node, class, input] = parts[..] else {
            return Err(("unknown_control", format!("'{key}' needs the form raw:<node>:<class>:<input>")));
        };
        let word = |s: &str| !s.is_empty() && s.len() <= 80 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !(word(node) && word(class) && word(input)) {
            return Err(("unknown_control", format!("'{key}' has a node, class or input that is not a plain word")));
        }
        let value = parse_raw_value(value).map_err(|m| ("bad_value", m))?;
        v.changes.retain(|c| !(c.control.is_none() && c.node == node && c.input == input));
        v.changes.push(Change { control: None, node: node.into(), class: class.into(), input: input.into(), value: value.clone() });
        v.log("set", json!({"raw": raw, "value": value}));
        return Ok(());
    }
    let c = control(key, &v.mode).ok_or_else(|| {
        ("unknown_control", format!("'{key}' is not a control of a {} variant. The controls are: {}", v.mode, controls_of(&v.mode)))
    })?;
    let value = parse_value(c.kind, value).map_err(|m| ("bad_value", format!("{key}: {m}")))?;
    v.changes.retain(|x| x.control.as_deref() != Some(c.name));
    if c.name == CANDIDATES {
        // not an input of one node but a rewiring of the graph, so it is kept as a marker that `apply` skips
        v.changes.push(Change {
            control: Some(CANDIDATES.into()),
            node: "run".into(),
            class: "candidates".into(),
            input: "count".into(),
            value: value.clone(),
        });
        v.log("set", json!({"control": c.name, "value": value}));
        return Ok(());
    }
    for tg in c.targets {
        v.changes.push(Change {
            control: Some(c.name.into()),
            node: tg.node.into(),
            class: tg.class.into(),
            input: tg.input.into(),
            value: value.clone(),
        });
    }
    v.log("set", json!({"control": c.name, "value": value}));
    Ok(())
}

/// Remove the changes of one control, or of one raw edit (`raw:<node>:<class>:<input>`).
pub fn unset(v: &mut Variant, key: &str) -> Result<(), Fault> {
    let before = v.changes.len();
    if let Some(raw) = key.strip_prefix("raw:") {
        let parts: Vec<&str> = raw.split(':').collect();
        let [node, class, input] = parts[..] else {
            return Err(("unknown_control", format!("'{key}' needs the form raw:<node>:<class>:<input>")));
        };
        v.changes.retain(|c| !(c.control.is_none() && c.node == node && c.class == class && c.input == input));
    } else {
        v.changes.retain(|c| c.control.as_deref() != Some(key));
    }
    if v.changes.len() == before {
        return Err(("unknown_control", format!("the variant '{}' has no change for '{key}'", v.name)));
    }
    v.log("unset", json!({"control": key}));
    Ok(())
}

/// Empty a variant: it is the defaults again. The history keeps the line.
pub fn reset(v: &mut Variant) {
    let n = v.changes.len();
    v.changes.clear();
    v.log("reset", json!({"removed": n}));
}

/// Apply a variant to a workflow of its own (a clone, never the shipped one). Every change must find its node, the node's
/// class and the input as plain values, or the answer is `variant_stale` and nothing is half applied.
pub fn apply(g: &mut Value, v: &Variant) -> Result<(), Fault> {
    let mut staged = g.clone();
    for c in &v.changes {
        if c.control.as_deref() == Some(CANDIDATES) {
            // rewired by `rewire_candidates`, which the run calls with the count this marker (or the item) gives
            if candidates_of(v).is_none() {
                return Err(("variant_stale", format!("the variant '{}' has a candidates value that is not 1, 2 or 3", v.name)));
            }
            continue;
        }
        let stale = |why: String| ("variant_stale", format!("the variant '{}' no longer fits the workflow: {why}", v.name));
        let n = staged.get_mut(&c.node).ok_or_else(|| stale(format!("there is no node {}", c.node)))?;
        if n.get("class_type").and_then(Value::as_str) != Some(c.class.as_str()) {
            return Err(stale(format!("node {} is not a {}", c.node, c.class)));
        }
        let inputs = n.get_mut("inputs").and_then(Value::as_object_mut).ok_or_else(|| stale(format!("node {} has no inputs", c.node)))?;
        match inputs.get(&c.input) {
            None => return Err(stale(format!("node {} ({}) has no input '{}'", c.node, c.class, c.input))),
            Some(Value::Array(_)) => return Err(stale(format!("input '{}' of node {} is linked to another node", c.input, c.node))),
            Some(_) => {}
        }
        inputs.insert(c.input.clone(), c.value.clone());
    }
    *g = staged;
    Ok(())
}

/// The name of the control that rewires the style candidates.
pub const CANDIDATES: &str = "candidates";

/// The number of style candidates a variant asks for, when it has the control and its value is 1, 2 or 3.
pub fn candidates_of(v: &Variant) -> Option<u8> {
    let c = v.changes.iter().find(|c| c.control.as_deref() == Some(CANDIDATES))?;
    c.value.as_u64().filter(|n| (1..=3).contains(n)).map(|n| n as u8)
}

/// The class of every node `rewire_candidates` removes or reads, in `comfyui-hoi4-portraits@v1.0.4`.
const CANDIDATE_NODES: &[(&str, &str)] = &[
    ("44", "VAEDecode"),
    ("45", "KSampler"),
    ("46", "VAEDecode"),
    ("47", "KSampler"),
    ("48", "VAEDecode"),
    ("49", "ImageBatch"),
    ("50", "ImageBatch"),
    ("52", "Hoi4BackgroundReplace"),
    ("56", "ImageFromBatch"),
    ("57", "ImageScale"),
    ("58", "ImageScale"),
    ("59", "ImageFromBatch"),
    ("60", "ImageScale"),
    ("61", "ImageScale"),
    ("66", "Hoi4OutputFilename"),
    ("67", "Hoi4SavePNG"),
    ("68", "Hoi4SavePNG"),
    ("69", "Hoi4SaveDDS"),
    ("70", "Hoi4OutputFilename"),
    ("71", "Hoi4SavePNG"),
    ("72", "Hoi4SavePNG"),
    ("73", "Hoi4SaveDDS"),
    ("81", "PreviewImage"),
    ("82", "PreviewImage"),
];

/// Make a source workflow render only its first `count` style candidates (1, 2 or 3): the background replacement takes the
/// batch of the kept candidates, and the nodes of the others are removed from this copy. Every node it removes or reads must
/// be there with its class, no other node may still link to a removed one, and the answer is `variant_stale` otherwise, with
/// the graph unchanged. `count` 3 is the workflow as it is.
pub fn rewire_candidates(g: &mut Value, count: u8) -> Result<(), Fault> {
    let (batch, remove): (&str, &[&str]) = match count {
        1 => (
            "44",
            &["45", "46", "47", "48", "49", "50", "56", "57", "58", "59", "60", "61", "66", "67", "68", "69", "70", "71", "72", "73", "81", "82"],
        ),
        2 => ("49", &["47", "48", "50", "59", "60", "61", "70", "71", "72", "73", "82"]),
        _ => return Ok(()),
    };
    let stale = |why: String| ("variant_stale", format!("the candidates setting no longer fits the workflow: {why}"));
    let class_of = |id: &str| CANDIDATE_NODES.iter().find(|(n, _)| *n == id).map(|(_, c)| *c);
    for id in remove.iter().chain([&batch, &"52"]) {
        let want = class_of(id).unwrap_or_default();
        match g.get(*id).and_then(|n| n.get("class_type")).and_then(Value::as_str) {
            None => return Err(stale(format!("there is no node {id}"))),
            Some(c) if c != want => return Err(stale(format!("node {id} is not a {want}"))),
            Some(_) => {}
        }
    }
    let mut staged = g.clone();
    let Some(inputs) = staged.pointer_mut("/52/inputs").and_then(Value::as_object_mut) else {
        return Err(stale("node 52 has no inputs".to_string()));
    };
    inputs.insert("image".to_string(), json!([batch, 0]));
    let nodes = staged.as_object_mut().ok_or_else(|| stale("the workflow is not a graph".to_string()))?;
    for id in remove {
        nodes.remove(*id);
    }
    // nothing that stays may still read a node that went
    for (id, n) in nodes.iter() {
        for (input, val) in n.get("inputs").and_then(Value::as_object).into_iter().flatten() {
            if let Some(from) = val.get(0).and_then(Value::as_str).filter(|_| val.is_array()) {
                if remove.contains(&from) {
                    return Err(stale(format!("node {id} ({input}) still reads the removed node {from}")));
                }
            }
        }
    }
    *g = staged;
    Ok(())
}

/// `comfy variant` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum VariantCommand {
    /// The variants of this project.
    List,
    /// The controls a variant can change, per mode.
    Controls,
    /// One variant: each change, beside the default when `--workflow` names the pinned workflow file.
    Show {
        /// The variant's name.
        name: String,
        /// The pinned workflow's API file (hoi4_portrait_source.api.json or hoi4_portrait_text_to_image.api.json), to show the defaults.
        #[arg(long)]
        workflow: Option<PathBuf>,
    },
    /// Make a variant or change one: `<control>=<value>` (see `controls`), or `raw:<node>:<class>:<input>=<value>`.
    /// Never changes the shipped workflow.
    Set {
        /// The variant's name (a-z, 0-9, _ and -).
        name: String,
        /// The changes.
        #[arg(required = true)]
        changes: Vec<String>,
        /// A new variant's mode: source (default) or text_to_image.
        #[arg(long)]
        mode: Option<String>,
        /// A note kept in the file.
        #[arg(long)]
        note: Option<String>,
    },
    /// Take one control (or raw edit) out of a variant, so it is the default again.
    Unset {
        /// The variant's name.
        name: String,
        /// The controls.
        #[arg(required = true)]
        controls: Vec<String>,
    },
    /// Take every change out of a variant. It is then the defaults.
    Reset {
        /// The variant's name.
        name: String,
    },
    /// Delete a variant's file.
    Remove {
        /// The variant's name.
        name: String,
    },
}

fn fail(code: &str, message: impl Into<String>) -> Value {
    json!({"schema": SCHEMA, "ok": false, "error": err(code, message)})
}

fn fault(f: Fault) -> Value {
    fail(f.0, f.1)
}

fn listing(root: &Path) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(root.join(VARIANT_DIR)) else { return Vec::new() };
    let mut names: Vec<String> =
        rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string)).collect();
    names.sort();
    names
        .into_iter()
        .map(|n| match load(root, &n) {
            Ok(v) => json!({"name": n, "mode": v.mode, "changes": v.changes.len(), "note": v.note, "error": Value::Null}),
            Err((c, m)) => json!({"name": n, "mode": Value::Null, "changes": Value::Null, "note": Value::Null, "error": err(c, m)}),
        })
        .collect()
}

/// A change beside the default value, as the pinned workflow file gives it.
fn shown(v: &Variant, workflow: Option<&Value>) -> Vec<Value> {
    v.changes
        .iter()
        .map(|c| {
            let mut j = c.to_json();
            if let Some(g) = workflow {
                j["default"] = g.pointer(&format!("/{}/inputs/{}", c.node, c.input)).cloned().unwrap_or(Value::Null);
            }
            j
        })
        .collect()
}

/// Run one command. Free, local, and never touches the shipped workflow.
pub fn command(ctx: &Ctx<'_>, cmd: &VariantCommand) -> Value {
    let root = ctx.project_root;
    let ok = |v: &Variant, extra: Value| {
        let mut o = json!({"schema": SCHEMA, "ok": true, "variant": v.to_json(), "workflow": pod::WORKFLOW_ID, "error": Value::Null});
        if let (Some(x), Some(m)) = (extra.as_object(), o.as_object_mut()) {
            m.extend(x.clone());
        }
        o
    };
    match cmd {
        VariantCommand::List => json!({"schema": SCHEMA, "ok": true, "workflow": pod::WORKFLOW_ID, "variants": listing(root), "error": Value::Null}),
        VariantCommand::Controls => {
            let rows: Vec<Value> = CONTROLS
                .iter()
                .map(|c| {
                    json!({"name": c.name, "mode": c.mode, "help": c.help,
                        "targets": c.targets.iter().map(|t| json!({"node": t.node, "class": t.class, "input": t.input})).collect::<Vec<_>>()})
                })
                .collect();
            json!({"schema": SCHEMA, "ok": true, "workflow": pod::WORKFLOW_ID, "controls": rows, "error": Value::Null})
        }
        VariantCommand::Show { name, workflow } => {
            let v = match load(root, name) {
                Ok(v) => v,
                Err(f) => return fault(f),
            };
            let g = match workflow {
                None => None,
                Some(p) => match std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                    Some(g) => Some(g),
                    None => return fail("variant_invalid", format!("cannot read the workflow file {}", p.display())),
                },
            };
            let note = if g.is_some() {
                "defaults read from the workflow file"
            } else {
                "defaults are read from the Pod at run time. Give --workflow <file> to see them here"
            };
            ok(&v, json!({"shown": shown(&v, g.as_ref()), "defaults_note": note}))
        }
        VariantCommand::Set { name, changes, mode, note } => {
            let mut v = match load(root, name) {
                Ok(v) => {
                    if mode.as_deref().is_some_and(|m| m != v.mode) {
                        return fail("variant_mode", format!("the variant '{name}' is a {} variant, and its mode cannot change", v.mode));
                    }
                    v
                }
                Err(("variant_missing", _)) => {
                    let m = mode.as_deref().unwrap_or("source");
                    if !MODES.contains(&m) {
                        return fail("variant_mode", format!("the mode '{m}' must be source or text_to_image"));
                    }
                    Variant::new(name, m)
                }
                Err(f) => return fault(f),
            };
            let mut staged = v.clone();
            for spec in changes {
                if let Err(f) = set(&mut staged, spec) {
                    return fault(f);
                }
            }
            if let Some(n) = note {
                staged.note = Some(n.chars().take(MAX_TEXT).collect());
            }
            v = staged;
            if let Err(m) = save(root, &v) {
                return fail("variant_invalid", m);
            }
            ok(&v, json!({}))
        }
        VariantCommand::Unset { name, controls } => {
            let mut v = match load(root, name) {
                Ok(v) => v,
                Err(f) => return fault(f),
            };
            for c in controls {
                if let Err(f) = unset(&mut v, c) {
                    return fault(f);
                }
            }
            if let Err(m) = save(root, &v) {
                return fail("variant_invalid", m);
            }
            ok(&v, json!({}))
        }
        VariantCommand::Reset { name } => {
            let mut v = match load(root, name) {
                Ok(v) => v,
                Err(f) => return fault(f),
            };
            reset(&mut v);
            if let Err(m) = save(root, &v) {
                return fail("variant_invalid", m);
            }
            ok(&v, json!({}))
        }
        VariantCommand::Remove { name } => {
            if !valid_name(name) {
                return fail("bad_variant_name", format!("the variant name '{name}' must be 1 to 40 of a-z, 0-9, _ and -"));
            }
            match std::fs::remove_file(path(root, name)) {
                Ok(()) => json!({"schema": SCHEMA, "ok": true, "removed": name, "error": Value::Null}),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fail("variant_missing", format!("there is no variant '{name}' in this project"))
                }
                Err(e) => fail("variant_invalid", format!("cannot remove the variant '{name}': {e}")),
            }
        }
    }
}

/// A short readable summary.
pub fn text(v: &Value) -> String {
    if let Some(e) = v["error"].as_object() {
        return format!(
            "failed\nerror [{}]: {}\nnext: {}",
            e["code"].as_str().unwrap_or("?"),
            e["message"].as_str().unwrap_or(""),
            e["next_step"].as_str().unwrap_or("")
        );
    }
    if let Some(list) = v["variants"].as_array() {
        if list.is_empty() {
            return "no variants in this project. Every portrait uses the shipped defaults".to_string();
        }
        return list
            .iter()
            .map(|x| match x["error"].is_null() {
                true => format!("{} ({}, {} change(s))", x["name"].as_str().unwrap_or("?"), x["mode"].as_str().unwrap_or("?"), x["changes"]),
                false => format!("{} (unusable: {})", x["name"].as_str().unwrap_or("?"), x["error"]["message"].as_str().unwrap_or("")),
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(c) = v["controls"].as_array() {
        return c
            .iter()
            .map(|x| format!("{} [{}]: {}", x["name"].as_str().unwrap_or("?"), x["mode"].as_str().unwrap_or("?"), x["help"].as_str().unwrap_or("")))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if let Some(n) = v["removed"].as_str() {
        return format!("variant {n} removed");
    }
    let var = &v["variant"];
    let rows = v["shown"].as_array().cloned().unwrap_or_else(|| var["changes"].as_array().cloned().unwrap_or_default());
    let mut out = format!("variant {} ({}, {} change(s))", var["name"].as_str().unwrap_or("?"), var["mode"].as_str().unwrap_or("?"), rows.len());
    for c in &rows {
        let what = c["control"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("raw {}.{}", c["node"].as_str().unwrap_or("?"), c["input"].as_str().unwrap_or("?")));
        out.push_str(&format!("\n  {what} = {}", c["value"]));
        if c.get("default").is_some() {
            out.push_str(&format!(" (default {})", c["default"]));
        }
    }
    if let Some(n) = v["defaults_note"].as_str() {
        out.push_str(&format!("\n{n}"));
    }
    out
}
