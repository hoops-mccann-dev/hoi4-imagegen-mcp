//! `comfy batch`: portraits for a list, on one RunPod Pod that runs for the length of the list and is then terminated.
//!
//! `batch check` reads the list and prices the run, and spends nothing. `batch run` does the following:
//!
//! 1. checks the list, the cap and the key, and saves the account baseline (ids that were there before this tool made anything)
//! 2. creates one Pod, and records its id in the route file before anything else, so no crash can leave a Pod unrecorded
//! 3. waits for ComfyUI behind RunPod's proxy, then for the image's status file to end in `READY` (the image prepares the models)
//! 4. runs each item's API workflow, fetches its files the moment it is done, and makes the small cut locally
//! 5. terminates the Pod, and reads the Pod list back to see that it is gone
//!
//! Inside the Pod a watchdog deletes the Pod after `--max-minutes`, so a run that nobody supervises cannot bill without end,
//! even with this computer switched off (see `imagegen_providers::pod`). A Pod this tool recorded and did not terminate is
//! terminated by the next `comfy` command. Only recorded ids are ever touched, never a name, a prefix or "all".
//!
//! Built from RunPod's and the workflow's public documentation. This Pod route has run on real RunPod (see the changelog and
//! `docs/testing.md`), and every result says `verified_on_real_runpod: true`.

mod list;
pub mod sheet;

use std::path::PathBuf;

use super::variant::{self, Variant};
use clap::Args;
use imagegen_core::pixels::{self, DecodeLimits};
use imagegen_core::{dds, resize};
use imagegen_providers::pod::{self, PodProxy, PodSpec};
use list::{Item, List};
use std::collections::BTreeMap;

use super::*;

/// Seconds before a Pod that does not answer is given up on. The slowest good start measured took 522 s.
const MAX_BOOT_SECS: f64 = 900.0;
/// How many status polls, 5 seconds apart, before the preparation is given up on.
const MAX_PREPARE_POLLS: u32 = 480;
/// How many render polls, 5 seconds apart, before one item is given up on.
const MAX_RENDER_POLLS: u32 = 400;
/// The file, in the run's state folder, that keeps the whole status text of the Pod.
const STATUS_FILE: &str = "pod-status.log";
/// The folder, inside the project, that holds the PNGs of a run.
const PNG_DIR: &str = ".hoi4-imagegen/batch";

/// `comfy batch` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum BatchCommand {
    /// Check a list and price the run. Spends nothing: the only call to RunPod is the price list, and only when a key is saved.
    Check(CheckArgs),
    /// Run a list on one RunPod Pod. Paid: the Pod bills by the second until it is terminated.
    Run(RunArgs),
}

/// Arguments of `comfy batch check`.
#[derive(Args, Debug, Clone)]
pub struct CheckArgs {
    /// The list file, relative to the project.
    pub list: Option<PathBuf>,
    /// Use the workflow's own example prompt instead of a list file.
    #[arg(long)]
    pub example: bool,
    /// Allow a name whose file already exists.
    #[arg(long)]
    pub overwrite: bool,
    /// The GPU card (default NVIDIA RTX A5000).
    #[arg(long)]
    pub card: Option<String>,
    /// A saved variant (see `comfy variant`) for the items that name none.
    #[arg(long)]
    pub variant: Option<String>,
    /// How many style candidates each photo (source) item renders and shows on the sheet: 1 (default), 2 or 3. Every extra
    /// candidate costs about a third of the item's render time. An item's or variant's own `candidates` wins.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    pub candidates: Option<u8>,
}

/// Arguments of `comfy batch run`.
#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    /// The list file, relative to the project.
    pub list: Option<PathBuf>,
    /// Use the workflow's own example prompt, and write to a temporary folder (default cap 0.25 USD).
    #[arg(long)]
    pub example: bool,
    /// Allow a name whose file already exists.
    #[arg(long)]
    pub overwrite: bool,
    /// The GPU card (default NVIDIA RTX A5000).
    #[arg(long)]
    pub card: Option<String>,
    /// The most USD this run may cost. The saved spend cap (`comfy cap`, 1.00) also applies, to all RunPod spending together.
    #[arg(long)]
    pub max_usd: Option<f64>,
    /// The watchdog inside the Pod deletes it after this many minutes, even with this computer off.
    #[arg(long, default_value_t = 60)]
    pub max_minutes: u64,
    /// A saved variant (see `comfy variant`) for the items that name none. It changes the workflow only for this run.
    #[arg(long)]
    pub variant: Option<String>,
    /// How many style candidates each photo (source) item renders and shows on the sheet: 1 (default), 2 or 3. Every extra
    /// candidate costs about a third of the item's render time. An item's or variant's own `candidates` wins.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    pub candidates: Option<u8>,
}

struct Loaded {
    list: List,
    root: PathBuf,
    example: bool,
    /// Where the variants are: the project, also for an example run whose pictures go to a temporary folder.
    variant_root: PathBuf,
    /// The variants the items name, and the default one, as far as they could be read.
    variants: BTreeMap<String, Variant>,
    default_variant: Option<String>,
    /// The run's `--candidates`, when given.
    candidates: Option<u8>,
}

/// The candidates a source item renders when nothing else says: one, because the other two are thrown away unseen.
const DEFAULT_CANDIDATES: u8 = 1;

type Checked = Vec<(String, Option<(&'static str, String)>)>;

fn load(
    ctx: &Ctx<'_>,
    path: &Option<PathBuf>,
    example: bool,
    for_run: bool,
    default_variant: &Option<String>,
    candidates: Option<u8>,
) -> Result<Loaded, Value> {
    if candidates.is_some_and(|c| !(1..=3).contains(&c)) {
        return Err(err("bad_candidates", "--candidates must be 1, 2 or 3"));
    }
    let mut l = load_list(ctx, path, example, for_run)?;
    l.candidates = candidates;
    l.variant_root = ctx.project_root.to_path_buf();
    if let Some(d) = default_variant {
        variant::load(&l.variant_root, d).map_err(|(c, m)| err(c, m))?;
    }
    l.default_variant = default_variant.clone();
    // a variant an item names that cannot be read is that item's fault, found by `check_items`
    let names: Vec<String> = l.list.items.iter().filter_map(|i| i.variant.clone()).chain(default_variant.clone()).collect();
    for n in names {
        if let Ok(v) = variant::load(&l.variant_root, &n) {
            l.variants.insert(n, v);
        }
    }
    Ok(l)
}

fn load_list(ctx: &Ctx<'_>, path: &Option<PathBuf>, example: bool, for_run: bool) -> Result<Loaded, Value> {
    let blank = |list: List, root: PathBuf, example: bool| Loaded {
        list,
        root,
        example,
        variant_root: PathBuf::new(),
        variants: BTreeMap::new(),
        default_variant: None,
        candidates: None,
    };
    if example {
        let list = list::parse(&list::example_list_text()).map_err(|m| err("list_invalid", m))?;
        let root = if for_run {
            let suffix = pod::random_suffix().map_err(|m| err("bad_route", m))?;
            let dir = std::env::temp_dir().join(format!("hoi4-imagegen-example-{suffix}"));
            std::fs::create_dir_all(&dir).map_err(|e| err("bad_route", format!("cannot make the example folder: {e}")))?;
            dir
        } else {
            ctx.project_root.to_path_buf()
        };
        return Ok(blank(list, root, true));
    }
    let Some(p) = path else { return Err(err("list_invalid", "give a list file, or --example")) };
    let full = if p.is_absolute() { p.clone() } else { ctx.project_root.join(p) };
    let text = std::fs::read_to_string(&full).map_err(|e| err("list_invalid", format!("cannot read the list {}: {e}", p.display())))?;
    let list = list::parse(&text).map_err(|m| err("list_invalid", m))?;
    Ok(blank(list, ctx.project_root.to_path_buf(), false))
}

fn check_items(l: &Loaded, overwrite: bool) -> Checked {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for it in &l.list.items {
        let r = list::check_item(it, &l.root, &seen, overwrite).or_else(|| variant_problem(l, it));
        seen.push(it.id.clone());
        out.push((it.id.clone(), r));
    }
    out
}

/// What is wrong with the variant an item names: a bad name, a variant that cannot be read, or one of the other mode.
fn variant_problem(l: &Loaded, it: &Item) -> Option<(&'static str, String)> {
    let name = it.variant.as_deref()?;
    match l.variants.get(name) {
        None => variant::load(&l.variant_root, name).err(),
        Some(v) if v.mode != it.mode => {
            Some(("variant_mode", format!("the variant '{name}' is for mode {}, and the item '{}' is mode {}", v.mode, it.id, it.mode)))
        }
        Some(_) => None,
    }
}

fn items_json(checked: &Checked) -> Vec<Value> {
    checked
        .iter()
        .map(|(id, r)| {
            let error = match r {
                Some((code, msg)) => err(code, msg.clone()),
                None => Value::Null,
            };
            json!({"id": id, "ok": r.is_none(), "error": error})
        })
        .collect()
}

struct Card {
    id: String,
    cloud: String,
    usd: Option<f64>,
    source: &'static str,
}

/// The card and its price per hour: RunPod's catalogue when a key is saved and answers, else the bundled price of the
/// default card.
fn card_for(ctx: &Ctx<'_>, card: &Option<String>) -> Card {
    let id = card.clone().unwrap_or_else(|| pod::DEFAULT_CARD.to_string());
    card_in(ctx, id, pod::DEFAULT_CLOUD.to_string())
}

/// The cards a run tries: the one the user named, or the fallback list.
fn cards_to_try<'c, 'e>(ctx: &'c Ctx<'e>, card: &Option<String>) -> Box<dyn Iterator<Item = Card> + 'c> {
    if card.is_some() {
        return Box::new(std::iter::once(card_for(ctx, card)));
    }
    // priced one at a time, only when the card before it was not free
    Box::new(pod::FALLBACK_CARDS.iter().map(move |(id, cloud)| card_in(ctx, id.to_string(), cloud.to_string())))
}

fn card_in(ctx: &Ctx<'_>, id: String, cloud: String) -> Card {
    if let Ok(Some(client)) = runpod_client(ctx) {
        if let Ok(Some(p)) = client.with_timeout(Duration::from_secs(15)).pod_price(&id, &cloud) {
            return Card { id, cloud, usd: Some(p), source: "catalog" };
        }
    }
    let bundled = (id == pod::DEFAULT_CARD && cloud == pod::DEFAULT_CLOUD).then_some(pod::DEFAULT_USD_PER_HOUR);
    Card { source: if bundled.is_some() { "bundled" } else { "unknown" }, usd: bundled, id, cloud }
}

fn card_json(c: &Card) -> Value {
    json!({"id": c.id, "cloud": c.cloud, "usd_per_hour": c.usd, "price_source": c.source})
}

fn hf_token(ctx: &Ctx<'_>) -> Option<String> {
    ctx.env.get("HF_TOKEN").filter(|t| !t.trim().is_empty())
}

/// `comfy batch check`.
pub fn check(ctx: &Ctx<'_>, a: &CheckArgs) -> Value {
    let l = match load(ctx, &a.list, a.example, false, &a.variant, a.candidates) {
        Ok(l) => l,
        Err(e) => return json!({"schema": SCHEMA, "ok": false, "items": [], "error": e}),
    };
    let checked = check_items(&l, a.overwrite);
    let card = card_for(ctx, &a.card);
    let failed = checked.iter().filter(|c| c.1.is_some()).count();
    let error = if l.list.model == "fp8" && hf_token(ctx).is_none() {
        err("hf_token_missing", "the fp8 model needs a Hugging Face token and the accepted FLUX.2 Klein licence")
    } else if failed > 0 {
        err("list_invalid", format!("{failed} item(s) do not pass the check"))
    } else {
        Value::Null
    };
    json!({
        "schema": SCHEMA, "ok": error.is_null(),
        "workflow": pod::WORKFLOW_ID, "model": l.list.model, "variant": l.default_variant,
        "candidates": l.candidates.unwrap_or(DEFAULT_CANDIDATES),
        "items": items_json(&checked),
        "card": card_json(&card),
        "estimate": list::estimate(l.list.items.len(), card.usd),
        "licence": pod::LICENCE,
        "error": error,
    })
}

struct Timer {
    start: Instant,
    sim: f64,
    simulated: bool,
}

impl Timer {
    /// Real time, or the time the polling has slept when that is more (a test sleeps nothing, so it counts the naps).
    fn elapsed(&self) -> f64 {
        if self.simulated {
            return self.sim;
        }
        self.start.elapsed().as_secs_f64().max(self.sim)
    }
}

fn round(x: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (x * f).round() / f
}

/// The state of one run on one Pod.
struct Run<'c, 'e> {
    ctx: &'c Ctx<'e>,
    d: PathBuf,
    client: RunPodClient,
    progress: ProgressWriter,
    timer: Timer,
    pod_id: String,
    price: f64,
    allowance: f64,
    max_secs: f64,
    proxy: PodProxy,
    /// The last status text read from the Pod.
    status: String,
}

/// The last line of a status text that has any text.
fn last_line(text: &str) -> &str {
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// The last `n` lines of a status text.
fn tail(text: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.to_string()).collect()
}

impl Run<'_, '_> {
    fn nap(&mut self, secs: u64) {
        self.ctx.sleeper.sleep(Duration::from_secs(secs));
        self.timer.sim += secs as f64;
    }

    /// Every poll: refresh the dollars, and stop for the time limit, the dollar cap or a cancel.
    fn tick(&mut self) -> Result<(), Value> {
        // a cancel is read before this task writes its own progress again, or its write would hide the cancel
        let cancelled = comfy_route::read_progress(&self.d).is_some_and(|p| !p.active);
        let el = self.timer.elapsed();
        let usd = el * self.price / 3600.0;
        self.progress.usd(round(usd, 4));
        if cancelled {
            return Err(err("cancelled", "the batch was cancelled"));
        }
        if el > self.max_secs {
            return Err(err("max_minutes_reached", format!("the run reached its time limit after {} s", el.round())));
        }
        if usd >= self.allowance {
            return Err(err("spend_cap_reached", format!("the run reached its dollar cap after {} s", el.round())));
        }
        Ok(())
    }

    fn wait_boot(&mut self) -> Result<f64, Value> {
        self.progress.stage("boot");
        let from = self.timer.elapsed();
        while self.timer.elapsed() - from < MAX_BOOT_SECS {
            self.tick()?;
            match self.proxy.up() {
                Ok(true) => return Ok(self.timer.elapsed() - from),
                Ok(false) => {}
                Err(e) => return Err(err_of(&e, true)),
            }
            self.nap(10);
        }
        Err(err("pod_boot_timeout", "ComfyUI did not answer on the Pod in time"))
    }

    /// Add the last status line to the message of a fault that stopped the wait.
    fn with_status(&self, mut e: Value) -> Value {
        let line = last_line(&self.status);
        if !line.is_empty() {
            let m = e["message"].as_str().unwrap_or("").to_string();
            e["message"] = json!(format!("{m}. The Pod's last status line was: {line}"));
        }
        e
    }

    /// Wait for the image to prepare the models: poll its status file every 5 seconds until it ends in `READY`.
    fn wait_prepare(&mut self) -> Result<f64, Value> {
        self.progress.stage("install");
        let from = self.timer.elapsed();
        for _ in 0..MAX_PREPARE_POLLS {
            if let Err(e) = self.tick() {
                return Err(self.with_status(e));
            }
            match self.proxy.status_log() {
                Ok(Some(text)) => {
                    if text != self.status {
                        let _ = std::fs::write(self.d.join(STATUS_FILE), text.as_bytes());
                        self.status = text;
                    }
                    if self.status.trim_end().ends_with("READY") {
                        return Ok(self.timer.elapsed() - from);
                    }
                    if let Some(l) = self.status.lines().find(|l| l.contains("FAILED:")) {
                        return Err(err("install_failed", format!("the Pod could not prepare the portrait workflow: {}", l.trim())));
                    }
                }
                Ok(None) => {}
                Err(e) => return Err(err_of(&e, true)),
            }
            self.nap(5);
        }
        Err(self.with_status(err("install_failed", "the Pod did not finish preparing the portrait workflow in time")))
    }
}

#[cfg(test)]
pub fn execution_error_for_test(entry: &Value) -> String {
    execution_error(entry)
}

/// What ComfyUI's history says about a failed prompt: the node, its class and the exception, never the inputs it was given.
fn execution_error(entry: &Value) -> String {
    let error = entry
        .pointer("/status/messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|m| m.get(0).and_then(Value::as_str) == Some("execution_error"))
        .and_then(|m| m.get(1));
    let Some(e) = error else {
        return "ComfyUI gave no error details".to_string();
    };
    let field = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let node = match (field("node_id"), field("node_type")) {
        (id, ty) if !id.is_empty() && !ty.is_empty() => format!("node {id} ({ty})"),
        (id, _) if !id.is_empty() => format!("node {id}"),
        _ => "a node".to_string(),
    };
    let kind = field("exception_type");
    let message: String = field("exception_message").chars().take(400).collect();
    match (kind.is_empty(), message.is_empty()) {
        (false, false) => format!("{node}: {kind}: {message}"),
        (true, false) => format!("{node}: {message}"),
        (false, true) => format!("{node}: {kind}"),
        (true, true) => format!("{node} failed"),
    }
}

fn item_error(item: &Item, seconds: f64, code: &str, message: impl Into<String>) -> Value {
    json!({"id": item.id, "ok": false, "seconds": round(seconds, 1), "error": err(code, message)})
}

fn set_input(g: &mut Value, node: &str, class: &str, key: &str, val: Value) -> Result<(), (&'static str, String)> {
    let n = g.get_mut(node).ok_or(("workflow_pin_mismatch", format!("the workflow has no node {node}")))?;
    if n.get("class_type").and_then(Value::as_str) != Some(class) {
        return Err(("workflow_pin_mismatch", format!("node {node} is not a {class}")));
    }
    let inputs = n.get_mut("inputs").and_then(Value::as_object_mut).ok_or(("workflow_pin_mismatch", format!("node {node} has no inputs")))?;
    inputs.insert(key.to_string(), val);
    Ok(())
}

fn text_of(g: &Value, node: &str) -> String {
    g.pointer(&format!("/{node}/inputs/text")).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Check that the workflow the image prepared has a diffusion loader of the chosen model. The graph is not changed: the
/// image has already written the loader.
fn check_loader(g: &Value, model: &str) -> Result<(), (&'static str, String)> {
    let marker = pod::model_marker(model).ok_or(("list_invalid", format!("the model '{model}' is not known")))?;
    let mut found = 0;
    for n in g.as_object().into_iter().flat_map(|o| o.values()) {
        if !matches!(n.get("class_type").and_then(Value::as_str), Some("UNETLoader") | Some("UnetLoaderGGUF")) {
            continue;
        }
        let file = n.pointer("/inputs/unet_name").and_then(Value::as_str).unwrap_or_default();
        if !file.contains(marker) {
            return Err(("workflow_pin_mismatch", format!("the workflow on the Pod loads '{file}', not the model '{model}'")));
        }
        found += 1;
    }
    if found == 0 {
        return Err(("workflow_pin_mismatch", "the workflow has no diffusion loader".to_string()));
    }
    Ok(())
}

/// The variant an item runs with: the one it names (already checked against its mode), else the run's default when that is for
/// the item's mode. A default of another mode is skipped, and the result says so.
enum Chosen<'a> {
    Defaults,
    Use(&'a Variant),
    Skipped(&'a str),
}

fn chosen<'a>(l: &'a Loaded, item: &Item) -> Chosen<'a> {
    if let Some(v) = item.variant.as_deref().and_then(|n| l.variants.get(n)) {
        return Chosen::Use(v);
    }
    match l.default_variant.as_deref().and_then(|n| l.variants.get(n)) {
        Some(v) if v.mode == item.mode => Chosen::Use(v),
        Some(v) => Chosen::Skipped(&v.name),
        None => Chosen::Defaults,
    }
}

/// How many style candidates a source item renders: the item's own count, else its variant's, else the run's `--candidates`,
/// else one. `None` for a mode that has no style candidates.
fn candidates_for(l: &Loaded, item: &Item, variant: Option<&Variant>) -> Option<u8> {
    if item.mode != "source" {
        return None;
    }
    let own = item.candidates.filter(|c| (1..=3).contains(c)).map(|c| c as u8);
    Some(own.or(variant.and_then(variant::candidates_of)).or(l.candidates).unwrap_or(DEFAULT_CANDIDATES))
}

/// Make the workflow of one item from the pinned API workflow of its mode. The shipped `base` is only read: the item gets a
/// copy, the variant changes the copy first, and the item's own prompt and seed come after, so the item always wins.
fn build_workflow(item: &Item, base: &Value, uploaded: Option<&str>, variant: Option<&Variant>) -> Result<Value, (&'static str, String)> {
    let mut g = base.clone();
    if let Some(v) = variant {
        variant::apply(&mut g, v)?;
    }
    match item.mode.as_str() {
        "source" | "processing_only" => {
            let img = uploaded.ok_or(("source_missing", "the picture was not uploaded".to_string()))?;
            set_input(&mut g, "2", "Hoi4LoadImage", "image", json!(img))?;
            if item.mode == "source" {
                if let Some(extra) = item.prompt.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    let text = format!("{}, {extra}", text_of(&g, "37"));
                    set_input(&mut g, "37", "CLIPTextEncode", "text", json!(text))?;
                }
                if let Some(seed) = item.seed {
                    set_input(&mut g, "43", "KSampler", "seed", json!(seed))?;
                }
            }
        }
        _ => {
            let p = item.prompt.as_deref().unwrap_or_default().trim().to_string();
            let prompt = if p.contains("hoi4_portrait style") { p } else { format!("hoi4_portrait style, {p}") };
            set_input(&mut g, "7", "CLIPTextEncode", "text", json!(prompt))?;
            if let Some(seed) = item.seed {
                set_input(&mut g, "11", "KSampler", "seed", json!(seed))?;
            }
            set_input(&mut g, "13", "Hoi4OutputFilename", "source_filename", json!(format!("{}.png", item.name)))?;
        }
    }
    Ok(g)
}

/// The seed the kept portrait was made with: the sampler of the first style candidate (node 43 of a source workflow, node 11
/// of a text workflow), as it stands after the item's own seed was applied. `None` for a mode without a style sampler.
fn seed_of(item: &Item, graph: &Value) -> Option<u64> {
    let node = match item.mode.as_str() {
        "source" => "43",
        "processing_only" => return None,
        _ => "11",
    };
    graph.pointer(&format!("/{node}/inputs/seed")).and_then(Value::as_u64)
}

/// The small portrait, cut from the master: the top of the picture at the small size's shape, then scaled.
fn small_cut(master_png: &[u8]) -> Result<Vec<u8>, String> {
    let (img, _) = pixels::decode(master_png, Some("master.png"), DecodeLimits::default()).map_err(|e| e.to_string())?;
    let [sw, sh] = list::SMALL_SIZE;
    let cut_h = (u64::from(img.width) * u64::from(sh) / u64::from(sw)).min(u64::from(img.height)) as u32;
    let cut_w = (u64::from(cut_h) * u64::from(sw) / u64::from(sh)).min(u64::from(img.width)) as u32;
    let x = (img.width - cut_w) / 2;
    let crop = img.crop(x, 0, cut_w, cut_h).map_err(|e| e.to_string())?;
    let small = resize::resize_lanczos3(&crop, sw, sh).map_err(|e| e.to_string())?;
    Ok(dds::write_a8r8g8b8(&small))
}

fn write_file(root: &std::path::Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot make the folder for {rel}: {e}"))?;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {rel}: {e}"))
}

impl Run<'_, '_> {
    /// Run one item. `Ok` holds the item's result (a failed item too), `Err` a fault that stops the run.
    fn render_item(&mut self, l: &Loaded, item: &Item, base: &Value) -> Result<Value, Value> {
        let t0 = self.timer.elapsed();
        let secs = |s: &Run<'_, '_>| s.timer.elapsed() - t0;
        // an auth fault stops the run, any other fault of the Pod's answers fails only this item
        let stop_or_item = |s: &Run<'_, '_>, e: &ProviderError| -> Result<Value, Value> {
            if e.code == Some("pod_auth_failed") {
                Err(err_of(e, true))
            } else {
                Ok(item_error(item, secs(s), comfy_route::error_code(e, true), e.message.clone()))
            }
        };
        self.progress.item(Some(&item.id));
        self.progress.stage("render");
        let uploaded = if item.mode == "text_to_image" {
            None
        } else {
            let rel = item.source.as_deref().unwrap_or_default();
            let bytes = match std::fs::read(l.root.join(rel)) {
                Ok(b) => b,
                Err(e) => return Ok(item_error(item, secs(self), "source_missing", format!("cannot read {rel}: {e}"))),
            };
            let ext = rel.rsplit('.').next().map(str::to_ascii_lowercase).filter(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.as_str()));
            match self.proxy.upload_input(&format!("{}.{}", item.name, ext.unwrap_or_else(|| "png".into())), &bytes) {
                Ok(name) => Some(name),
                Err(e) => return stop_or_item(self, &e),
            }
        };
        let choice = chosen(l, item);
        let picked = if let Chosen::Use(v) = choice { Some(v) } else { None };
        let candidates = candidates_for(l, item, picked);
        let graph = match build_workflow(item, base, uploaded.as_deref(), picked).and_then(|mut g| {
            if let Some(n) = candidates {
                variant::rewire_candidates(&mut g, n)?;
            }
            Ok(g)
        }) {
            Ok(g) => g,
            Err((code, msg)) => return Ok(item_error(item, secs(self), code, msg)),
        };
        let client_id = format!("hoi4-imagegen-{}", item.id);
        let prompt_id = match self.proxy.queue(&graph, &client_id) {
            Ok(id) => id,
            Err(e) => return stop_or_item(self, &e),
        };
        let mut entry = None;
        for _ in 0..MAX_RENDER_POLLS {
            self.tick()?;
            match self.proxy.history(&prompt_id) {
                Ok(Some(v)) => {
                    entry = Some(v);
                    break;
                }
                Ok(None) => {}
                Err(e) => return stop_or_item(self, &e),
            }
            self.nap(5);
        }
        let Some(entry) = entry else {
            return Ok(item_error(item, secs(self), "render_timeout", "ComfyUI did not finish the item in time"));
        };
        if entry.pointer("/status/status_str").and_then(Value::as_str) == Some("error") {
            return Ok(item_error(item, secs(self), "render_failed", format!("the workflow failed on the Pod: {}", execution_error(&entry))));
        }
        let rendered = secs(self);
        self.progress.stage("fetch");
        match self.fetch_files(l, item, &entry, &graph, candidates) {
            Ok(files) => {
                let mut v = json!({
                    "id": item.id, "ok": true, "seconds": round(rendered, 1),
                    "character": item.character, "role": item.role,
                    "files": files["files"], "sprite": files["sprite"], "error": Value::Null,
                    "seed": seed_of(item, &graph), "model": l.list.model,
                    "variant": picked.map(Variant::record),
                });
                if let Some(n) = candidates {
                    v["candidates"] = json!(n);
                }
                if let Chosen::Skipped(n) = choice {
                    v["variant_skipped"] = json!(n);
                }
                if let Some(a) = &item.attribution {
                    v["attribution"] = a.clone();
                }
                Ok(v)
            }
            Err(FetchError::Stop(e)) => Err(e),
            Err(FetchError::Item(code, msg)) => Ok(item_error(item, secs(self), code, msg)),
        }
    }

    fn fetch_files(&self, l: &Loaded, item: &Item, entry: &Value, graph: &Value, candidates: Option<u8>) -> Result<Value, FetchError> {
        let missing = |what: &str| FetchError::Item("output_missing", format!("ComfyUI listed no {what} for the item"));
        let view = |s: &Run<'_, '_>, f: &Listed| -> Result<Vec<u8>, FetchError> {
            s.proxy.view(&f.filename, &f.subfolder, "output").map_err(|e| {
                if e.code == Some("pod_auth_failed") {
                    FetchError::Stop(err_of(&e, true))
                } else {
                    FetchError::Item("output_missing", format!("cannot fetch {}: {}", f.filename, e.message))
                }
            })
        };
        let pngs = listed(entry, "images");
        let ddss = listed(entry, "hoi4_dds");
        let by = |v: &[Listed], tail: &str| v.iter().find(|f| f.subfolder == tail || f.subfolder.ends_with(&format!("/{tail}"))).cloned();
        // the masters of the style candidates, in the order of the nodes that save them (63, 67, 71)
        let masters: Vec<Listed> = pngs.iter().filter(|f| f.subfolder == "1024x1365" || f.subfolder.ends_with("/1024x1365")).cloned().collect();
        let master = view(self, masters.first().ok_or_else(|| missing("master PNG"))?)?;
        let game = view(self, &by(&pngs, "156x210").ok_or_else(|| missing("game PNG"))?)?;
        let large_dds = view(self, &by(&ddss, "156x210/dds").ok_or_else(|| missing("DDS"))?)?;
        match dds::parse_header(&large_dds) {
            Ok(h) if h.width == 156 && h.height == 210 => {}
            Ok(h) => return Err(FetchError::Item("output_invalid", format!("the DDS is {}x{}, not 156x210", h.width, h.height))),
            Err(e) => return Err(FetchError::Item("output_invalid", format!("the DDS is not readable: {e}"))),
        }
        let io = |r: Result<(), String>| r.map_err(|m| FetchError::Item("write_failed", m));
        let master_rel = format!("{PNG_DIR}/{}_master.png", item.name);
        let game_rel = format!("{PNG_DIR}/{}_game.png", item.name);
        io(write_file(&l.root, &master_rel, &master))?;
        io(write_file(&l.root, &game_rel, &game))?;
        // the stages before the style: the prepared input and the restored picture, at the master's framing. A source item
        // has both. A text item has neither, so they are optional.
        let mut stages = serde_json::Map::new();
        for stage in ["processed", "restored"] {
            let mut rel = Value::Null;
            if let Some(f) = by(&pngs, &format!("1024x1365/{stage}")) {
                let bytes = view(self, &f)?;
                let path = format!("{PNG_DIR}/{}_{stage}.png", item.name);
                io(write_file(&l.root, &path, &bytes))?;
                rel = json!(path);
            }
            stages.insert(format!("{stage}_png"), rel);
        }
        // every candidate's master, for the sheet: candidate 1 is also the item's master, game PNG and DDS
        let mut candidate_files: Vec<Value> = Vec::new();
        for n in 0..usize::from(candidates.unwrap_or(0)) {
            let f = masters.get(n).ok_or_else(|| missing(&format!("master PNG of candidate {}", n + 1)))?;
            let bytes = if n == 0 { master.clone() } else { view(self, f)? };
            let path = format!("{PNG_DIR}/{}_candidate{}.png", item.name, n + 1);
            io(write_file(&l.root, &path, &bytes))?;
            let seed = graph.pointer(&format!("/{}/inputs/seed", ["43", "45", "47"][n])).and_then(Value::as_u64);
            candidate_files.push(json!({"index": n + 1, "seed": seed, "master_png": path}));
        }
        let wants = |s: &str| item.sizes.iter().any(|x| x == s);
        let mut large_path = Value::Null;
        let mut small_path = Value::Null;
        if wants("large") {
            let rel = format!("{}/{}.dds", item.out, item.name);
            io(write_file(&l.root, &rel, &large_dds))?;
            large_path = json!(rel);
        }
        if wants("small") {
            let bytes = small_cut(&master).map_err(|m| FetchError::Item("output_invalid", format!("the small cut failed: {m}")))?;
            let rel = format!("{}/{}_small.dds", item.out, item.name);
            io(write_file(&l.root, &rel, &bytes))?;
            small_path = json!(rel);
        }
        Ok(json!({
            "files": {
                "dds": {"large": large_path, "small": small_path}, "game_png": game_rel, "master_png": master_rel,
                "processed_png": stages["processed_png"], "restored_png": stages["restored_png"],
                "candidates": if candidates.is_some() { json!(candidate_files) } else { Value::Null },
            },
            "sprite": {
                "large": if wants("large") { json!(format!("GFX_{}", item.name)) } else { Value::Null },
                "small": if wants("small") { json!(format!("GFX_{}_small", item.name)) } else { Value::Null },
            },
        }))
    }
}

/// One file ComfyUI saved, as the history entry lists it.
#[derive(Clone)]
struct Listed {
    filename: String,
    subfolder: String,
}

/// The files of one output kind (`images` or `hoi4_dds`) that a finished prompt saved, node by node in numeric order.
fn listed(entry: &Value, key: &str) -> Vec<Listed> {
    let Some(outputs) = entry.get("outputs").and_then(Value::as_object) else { return Vec::new() };
    let mut nodes: Vec<(&String, &Value)> = outputs.iter().collect();
    nodes.sort_by_key(|(k, _)| (k.parse::<u64>().unwrap_or(u64::MAX), (*k).clone()));
    let mut out = Vec::new();
    for (_, o) in nodes {
        for f in o.get(key).and_then(Value::as_array).into_iter().flatten() {
            let kind = f.get("type").and_then(Value::as_str).unwrap_or("output");
            if let (Some(filename), "output") = (f.get("filename").and_then(Value::as_str), kind) {
                let subfolder = f.get("subfolder").and_then(Value::as_str).unwrap_or_default().trim_matches('/').to_string();
                out.push(Listed { filename: filename.to_string(), subfolder });
            }
        }
    }
    out
}

enum FetchError {
    Stop(Value),
    Item(&'static str, String),
}

impl Run<'_, '_> {
    /// The API workflows of the modes the list uses, read once from the Pod, where the image has put them with the model's
    /// loader already written. Each is checked against the chosen model and not changed.
    fn workflows_for(&mut self, l: &List) -> Result<Vec<(String, Value)>, Value> {
        let mut out: Vec<(String, Value)> = Vec::new();
        for it in &l.items {
            if out.iter().any(|(m, _)| m == &it.mode) {
                continue;
            }
            self.tick()?;
            let id =
                pod::workflow_id(&it.mode).ok_or_else(|| err("workflow_pin_mismatch", format!("there is no workflow for mode '{}'", it.mode)))?;
            let g = self.proxy.workflow(id).map_err(|e| err_of(&e, true))?;
            check_loader(&g, &l.model).map_err(|(c, m)| err(c, m))?;
            out.push((it.mode.clone(), g));
        }
        Ok(out)
    }
}

fn failure(error: Value) -> Value {
    json!({
        "schema": SCHEMA, "ok": false, "workflow": pod::WORKFLOW_ID, "pod": Value::Null, "timings": Value::Null, "items": [], "failed": [],
        "usd_spent": 0.0, "terminated": true, "billable_left": [], "verified_on_real_runpod": true, "error": error,
    })
}

/// `comfy batch run`.
pub fn run_batch(ctx: &Ctx<'_>, a: &RunArgs) -> Value {
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return failure(e),
    };
    let l = match load(ctx, &a.list, a.example, true, &a.variant, a.candidates) {
        Ok(l) => l,
        Err(e) => return failure(e),
    };
    let checked = check_items(&l, a.overwrite);
    if checked.iter().any(|c| c.1.is_some()) {
        let mut v = failure(err("list_invalid", "the list does not pass `comfy batch check`, so nothing was started"));
        v["items"] = json!(items_json(&checked));
        return v;
    }
    if a.max_minutes == 0 || a.max_minutes > 24 * 60 {
        return failure(err("list_invalid", "--max-minutes must be between 1 and 1440"));
    }
    let token = hf_token(ctx);
    if l.list.model == "fp8" && token.is_none() {
        return failure(err("hf_token_missing", "the fp8 model needs a Hugging Face token and the accepted FLUX.2 Klein licence"));
    }
    let client = match client_required(ctx) {
        Ok(c) => c,
        Err(e) => return failure(e),
    };
    let mut route = match comfy_route::load(&d) {
        Ok(r) => r,
        Err(e) => return failure(err("bad_route", e)),
    };
    // a Pod left over from an earlier run is ended first, so it can neither bill nor be mistaken for this one
    if let Some(left) = recover_pods(ctx) {
        if left["billable_left"].as_array().is_some_and(|b| !b.is_empty()) {
            return failure(err("removal_pending", "a Pod of an earlier run is not confirmed gone yet. Run `comfy remove` first"));
        }
        route = comfy_route::load(&d).unwrap_or(route);
    }
    // the cap is checked before anything is created
    let mut cards = cards_to_try(ctx, &a.card);
    let mut card = cards.next().expect("at least one card");
    let Some(mut price) = card.usd else {
        return failure(err("card_unknown", format!("RunPod's catalogue gives no price for the card '{}'", card.id)));
    };
    // two separate limits: the cap of this run, and the saved cap on everything spent through this tool
    let saved_cap = comfy_route::spend_cap(&route, ctx.env);
    let run_cap = a.max_usd.filter(|c| c.is_finite() && *c >= 0.0).or(l.example.then_some(0.25));
    let log = JobLog::in_dir(&d);
    let spent_before = log.spent_usd();
    let mut worst = price * a.max_minutes as f64 / 60.0;
    let this_run = format!("the worst case of this run is USD {worst:.2} ({} minutes at USD {price:.2} an hour)", a.max_minutes);
    if let Some(cap) = run_cap.filter(|cap| worst > cap + 1e-9) {
        return failure(err(
            "spend_cap_reached",
            format!("{this_run} and the cap of this run is USD {cap:.2}. Lower --max-minutes, or raise --max-usd"),
        ));
    }
    if spent_before + worst > saved_cap + 1e-9 {
        return failure(err(
            "spend_cap_reached",
            format!(
                "{this_run}, USD {spent_before:.2} is already spent and the saved spend cap (`comfy cap`) is USD {saved_cap:.2}. Lower --max-minutes, or raise the saved cap"
            ),
        ));
    }
    // what this run may spend: its own cap, and never past what is left of the saved one
    let allowance = (saved_cap - spent_before).min(run_cap.unwrap_or(f64::INFINITY)).max(0.0);
    if let Err(e) = ensure_baseline(&client, &d) {
        return failure(err_of(&e, true));
    }
    let (Ok(password), Ok(suffix)) = (pod::random_password(), pod::random_suffix()) else {
        return failure(err("bad_route", "no secure random source for the Pod's password"));
    };
    let key = format!("pod-{suffix}");
    log.reserve(&key, worst);
    let progress = ProgressWriter::new(&d, "batch", "remote");
    progress.counts(Some(0), Some(l.list.items.len() as u64));
    progress.stage("create");
    let t_create = Instant::now();
    let mut spec = PodSpec {
        name: format!("hoi4-imagegen-batch-{suffix}"),
        card: card.id.clone(),
        cloud: card.cloud.clone(),
        model: l.list.model.clone(),
        max_minutes: a.max_minutes,
        password: password.clone(),
        hf_token: token,
        stop_at: imagegen_core::hashing::rfc3339_utc(now_secs() + (a.max_minutes as i64 + 5) * 60),
    };
    let mut tried: Vec<Value> = Vec::new();
    let mut over_cap: Vec<String> = Vec::new();
    let mut unpriced: Vec<String> = Vec::new();
    let created = loop {
        let body = match pod::create_body(&spec) {
            Ok(b) => b,
            Err(m) => {
                log.release(&key);
                progress.finish();
                return failure(err("pod_create_failed", m));
            }
        };
        let e = match client.create_pod(&body) {
            Ok(p) => break p,
            Err(e) => e,
        };
        // RunPod made nothing: try the next card whose price is known and whose worst case stays within the cap
        if e.code == Some("card_unavailable") {
            tried.push(json!({"id": card.id, "cloud": card.cloud}));
            let mut next = None;
            for c in cards.by_ref() {
                match c.usd {
                    Some(p) if p * a.max_minutes as f64 / 60.0 <= allowance + 1e-9 => {
                        next = Some(c);
                        break;
                    }
                    Some(_) => over_cap.push(format!("{} ({})", c.id, c.cloud)),
                    None => unpriced.push(format!("{} ({})", c.id, c.cloud)),
                }
            }
            if let Some(c) = next {
                card = c;
                price = card.usd.unwrap_or(price);
                let new_worst = price * a.max_minutes as f64 / 60.0;
                log.release(&key);
                log.reserve(&key, new_worst);
                worst = new_worst;
                spec.card = card.id.clone();
                spec.cloud = card.cloud.clone();
                continue;
            }
            log.release(&key);
            progress.finish();
            let names: Vec<String> =
                tried.iter().map(|t| format!("{} ({})", t["id"].as_str().unwrap_or(""), t["cloud"].as_str().unwrap_or(""))).collect();
            let mut message =
                format!("RunPod has no free machine with CUDA {} or newer among the cards tried: {}.", pod::POD_MIN_CUDA, names.join(", "));
            if !over_cap.is_empty() {
                message.push_str(&format!(
                    " Not tried, because their worst case would pass the cap of USD {allowance:.2} for this run: {}. Raise --max-usd or the saved cap, or lower --max-minutes to allow them.",
                    over_cap.join(", ")
                ));
            }
            if !unpriced.is_empty() {
                message.push_str(&format!(" Not tried, because RunPod's catalogue gave no price: {}.", unpriced.join(", ")));
            }
            return failure(err("card_unavailable", message));
        }
        {
            // a request that may have reached RunPod may have made a Pod, so its reservation stays until the user has looked
            let unsure = e.retry == imagegen_core::error::RetryClass::ReconcileFirst;
            if !unsure {
                log.release(&key);
            }
            progress.finish();
            let code = e.code.unwrap_or("pod_create_failed");
            let note = if unsure { format!(" Check the RunPod console for a Pod named {}", spec.name) } else { String::new() };
            return failure(err(code, format!("{}{note}", e.message)));
        }
    };
    let _ = worst;
    let Some(pod_id) = created.get("id").and_then(Value::as_str).filter(|i| pod::valid_pod_id(i)).map(str::to_string) else {
        log.release(&key);
        progress.finish();
        return failure(err(
            "pod_create_failed",
            "RunPod's answer has no usable Pod id. Check the RunPod console for a Pod named hoi4-imagegen-batch",
        ));
    };
    // recorded at once: from here on a crash leaves an id that the next command terminates
    route.own_pod(&pod_id);
    let _ = comfy_route::save(&d, &route);
    log.pod_started(&pod_id, &key);
    progress.job(None, &pod_id);
    let price = pod::pod_cost_per_hour(&created).unwrap_or(price);
    let proxy = match PodProxy::new(&pod_id, &password, ctx.transport.clone()) {
        Ok(p) => p,
        Err(m) => {
            let mut run = bare_run(ctx, &d, &client, &progress, &pod_id, price, allowance, a.max_minutes);
            return finish(&mut run, &l, &log, &key, &card, price, Vec::new(), Vec::new(), Err(err("pod_create_failed", m)), json!({}));
        }
    };
    let mut run = Run {
        ctx,
        d: d.clone(),
        client: client.clone(),
        progress: progress.clone(),
        timer: Timer { start: t_create, sim: 0.0, simulated: ctx.sleeper.simulated() },
        pod_id: pod_id.clone(),
        price,
        allowance,
        max_secs: (a.max_minutes * 60).saturating_sub(90).max(30) as f64,
        proxy,
        status: String::new(),
    };
    let create_s = run.timer.elapsed();
    let mut results: Vec<Value> = Vec::new();
    let mut render_s: Vec<f64> = Vec::new();
    let mut timings = json!({"create_s": round(create_s, 1)});
    let outcome = drive(&mut run, &l, &mut results, &mut render_s, &mut timings);
    finish(&mut run, &l, &log, &key, &card, price, results, render_s, outcome, timings)
}

/// A `Run` with a proxy that is never used, for the one path that fails before the proxy exists.
#[allow(clippy::too_many_arguments)]
fn bare_run<'c, 'e>(
    ctx: &'c Ctx<'e>,
    d: &std::path::Path,
    client: &RunPodClient,
    progress: &ProgressWriter,
    pod_id: &str,
    price: f64,
    allowance: f64,
    max_minutes: u64,
) -> Run<'c, 'e> {
    Run {
        ctx,
        d: d.to_path_buf(),
        client: client.clone(),
        progress: progress.clone(),
        timer: Timer { start: Instant::now(), sim: 0.0, simulated: ctx.sleeper.simulated() },
        pod_id: pod_id.to_string(),
        price,
        allowance,
        max_secs: (max_minutes * 60) as f64,
        proxy: PodProxy::new("unused", "unused-password", ctx.transport.clone()).expect("a fixed id is valid"),
        status: String::new(),
    }
}

fn drive(run: &mut Run<'_, '_>, l: &Loaded, results: &mut Vec<Value>, render_s: &mut Vec<f64>, timings: &mut Value) -> Result<(), Value> {
    timings["boot_s"] = json!(round(run.wait_boot()?, 1));
    timings["prepare_s"] = json!(round(run.wait_prepare()?, 1));
    // the image's status lines do not give the download time on its own
    timings["download_s"] = Value::Null;
    let workflows = run.workflows_for(&l.list)?;
    let total = l.list.items.len() as u64;
    for (i, item) in l.list.items.iter().enumerate() {
        run.progress.counts(Some(i as u64), Some(total));
        let base = workflows
            .iter()
            .find(|(m, _)| m == &item.mode)
            .map(|(_, g)| g)
            .ok_or_else(|| err("workflow_pin_mismatch", "no workflow for the mode"))?;
        // every item starts with the GPU's memory free: the models an earlier item left loaded ran a 20 GB card out of
        // memory in the background removal of a later source item. A failed request only costs the reload it would save.
        if i > 0 {
            let _ = run.proxy.free_memory();
        }
        let v = run.render_item(l, item, base)?;
        if v["ok"] == json!(true) {
            render_s.push(v["seconds"].as_f64().unwrap_or(0.0));
        }
        results.push(v);
    }
    run.progress.counts(Some(total), Some(total));
    Ok(())
}

/// Terminate the Pod, read the list back, record the cost and build the answer.
#[allow(clippy::too_many_arguments)]
fn finish(
    run: &mut Run<'_, '_>,
    l: &Loaded,
    log: &JobLog,
    _key: &str,
    card: &Card,
    price: f64,
    mut results: Vec<Value>,
    render_s: Vec<f64>,
    outcome: Result<(), Value>,
    mut timings: Value,
) -> Value {
    run.progress.stage("terminate");
    let (terminated, billable_left) = terminate(run);
    let elapsed = run.timer.elapsed();
    let usd = round(elapsed * price / 3600.0, 4);
    log.ended_with(&run.pod_id, if terminated { "terminated" } else { "unconfirmed" }, Some(usd));
    run.progress.finish();
    let fatal = match &outcome {
        Err(e) => e.clone(),
        Ok(_) => Value::Null,
    };
    let any_ran = !results.is_empty();
    // an item the run never reached gets the fault that stopped the run
    for it in &l.list.items {
        if !results.iter().any(|r| r["id"] == json!(it.id)) {
            let (code, msg) = if fatal.is_null() {
                ("not_run".to_string(), "the run ended before this item".to_string())
            } else {
                (fatal["code"].as_str().unwrap_or("not_run").to_string(), fatal["message"].as_str().unwrap_or("").to_string())
            };
            results.push(item_error(it, 0.0, &code, msg));
        }
    }
    let failed: Vec<Value> = results.iter().filter(|r| r["ok"] != json!(true)).map(|r| r["id"].clone()).collect();
    timings["render_s_per_item"] = json!(render_s);
    let mut v = json!({
        "schema": SCHEMA,
        "ok": fatal.is_null() && failed.is_empty() && terminated,
        "workflow": pod::WORKFLOW_ID, "model": l.list.model, "variant": l.default_variant,
        "candidates": l.candidates.unwrap_or(DEFAULT_CANDIDATES),
        "pod": {"id": run.pod_id, "card": card.id, "cloud": card.cloud, "usd_per_hour": price},
        "timings": timings,
        "install_log_tail": tail(&run.status, 5),
        "items": results,
        "failed": failed,
        "usd_spent": usd,
        "terminated": terminated,
        "billable_left": billable_left,
        "verified_on_real_runpod": true,
        "error": fatal,
    });
    // the contact sheet is a convenience: a failure to make it never fails the run
    v["sheet"] = Value::Null;
    if any_ran {
        match sheet::write(&l.root, &v, &l.list.items) {
            Ok(rel) => v["sheet"] = json!(rel),
            Err(m) => v["sheet_error"] = json!(m),
        }
    }
    if l.example {
        if let Some(p) = v["items"][0]["files"]["master_png"].as_str() {
            v["picture"] = json!(l.root.join(p).display().to_string());
        }
    }
    v
}

/// Terminate the Pod and read the list back. Only an id RunPod no longer lists counts as gone.
fn terminate(run: &mut Run<'_, '_>) -> (bool, Vec<String>) {
    for _ in 0..3 {
        match run.client.delete_pod(&run.pod_id) {
            Ok(()) => break,
            Err(_) => run.ctx.sleeper.sleep(Duration::from_secs(2)),
        }
    }
    for attempt in 0..3 {
        if let Ok(list) = run.client.list_pods() {
            if !ids_of(&list).contains(&run.pod_id) {
                if let Ok(mut r) = comfy_route::load(&run.d) {
                    r.remote.owned_pods.retain(|x| x != &run.pod_id);
                    let _ = comfy_route::save(&run.d, &r);
                }
                return (true, Vec::new());
            }
        }
        if attempt < 2 {
            let _ = run.client.delete_pod(&run.pod_id);
            run.ctx.sleeper.sleep(Duration::from_secs(2));
        }
    }
    (false, vec![run.pod_id.clone()])
}

/// The command: `comfy batch check` or `comfy batch run`.
pub fn command(ctx: &Ctx<'_>, cmd: &BatchCommand) -> Value {
    match cmd {
        BatchCommand::Check(a) => check(ctx, a),
        BatchCommand::Run(a) => run_batch(ctx, a),
    }
}

/// End every Pod this tool recorded and did not terminate, unless a batch is running right now (`force` ends that one too).
/// Ids that were on the account before this tool made anything are never touched. Returns what it did, or `None` when no Pod is
/// recorded or the key is missing.
pub fn terminate_owned(ctx: &Ctx<'_>, force: bool) -> Option<Value> {
    let d = dir(ctx).ok()?;
    let mut r = comfy_route::load(&d).ok()?;
    if r.remote.owned_pods.is_empty() {
        return None;
    }
    if !force {
        let active = comfy_route::progress_json(comfy_route::read_progress(&d).as_ref());
        if active["active"] == json!(true) && active["task"] == json!("batch") {
            return None;
        }
    }
    let client = runpod_client(ctx).ok()??;
    let baseline = comfy_route::load_baseline(&d);
    let mut terminated: Vec<String> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for id in r.remote.owned_pods.clone() {
        if baseline.as_ref().is_some_and(|b| b.has(&id)) {
            r.remote.owned_pods.retain(|x| x != &id);
            failed.push(json!({"id": id, "code": "ownership_conflict"}));
            continue;
        }
        match client.delete_pod(&id) {
            Ok(()) => terminated.push(id),
            Err(e) => failed.push(json!({"id": id, "code": comfy_route::error_code(&e, true), "message": e.message})),
        }
    }
    match client.list_pods() {
        Ok(list) => {
            let on = ids_of(&list);
            r.remote.owned_pods.retain(|id| on.contains(id));
        }
        Err(e) => failed.push(json!({"id": "list", "code": comfy_route::error_code(&e, true), "message": e.message})),
    }
    let _ = comfy_route::save(&d, &r);
    Some(json!({"terminated": terminated, "failed": failed, "billable_left": r.remote.owned_pods}))
}

/// The recovery that every `comfy` command that is not a plain read starts with.
pub fn recover_pods(ctx: &Ctx<'_>) -> Option<Value> {
    terminate_owned(ctx, false)
}

/// `comfy cancel` of a batch: terminate its Pod. The running command sees the end of the task and stops.
pub fn cancel_pod(ctx: &Ctx<'_>, d: &std::path::Path, pod_id: &str) -> Value {
    let fail = |e: Value| json!({"schema": SCHEMA, "ok": false, "cancelled": null, "error": e});
    let r = match comfy_route::load(d) {
        Ok(r) => r,
        Err(e) => return fail(err("bad_route", e)),
    };
    if !r.owns_pod(pod_id) {
        return fail(err("not_cancellable", "that Pod is not one this tool created"));
    }
    if comfy_route::load_baseline(d).is_some_and(|b| b.has(pod_id)) {
        return fail(err("ownership_conflict", "that Pod was on the account before this tool made anything"));
    }
    let client = match client_required(ctx) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    if let Err(e) = client.delete_pod(pod_id) {
        return fail(err_of(&e, true));
    }
    // the id stays recorded until a list read-back no longer shows it: the next command or the run itself confirms
    ProgressWriter::new(d, "batch", "remote").finish();
    json!({
        "schema": SCHEMA, "ok": true, "cancelled": "batch",
        "message": "The Pod was terminated. The files fetched so far stay",
    })
}

/// A short readable summary.
pub fn text(v: &Value) -> String {
    let error = match v["error"].as_object() {
        Some(e) => format!(
            "\nerror [{}]: {}\nnext: {}",
            e["code"].as_str().unwrap_or("?"),
            e["message"].as_str().unwrap_or(""),
            e["next_step"].as_str().unwrap_or("")
        ),
        None => String::new(),
    };
    if v.get("usd_spent").is_some() {
        let done = v["items"].as_array().map(|a| a.iter().filter(|i| i["ok"] == json!(true)).count()).unwrap_or(0);
        let total = v["items"].as_array().map(Vec::len).unwrap_or(0);
        return format!(
            "{done} of {total} item(s) done. USD {} spent. Pod {}{}",
            v["usd_spent"],
            if v["terminated"] == json!(true) { "terminated" } else { "NOT confirmed gone, run `comfy remove`" },
            error
        );
    }
    let n = v["items"].as_array().map(Vec::len).unwrap_or(0);
    let bad = v["items"].as_array().map(|a| a.iter().filter(|i| i["ok"] != json!(true)).count()).unwrap_or(0);
    format!(
        "{n} item(s), {bad} with a problem. Estimate: {} to {} minutes, USD {} to {}{}",
        v["estimate"]["minutes_low"], v["estimate"]["minutes_high"], v["estimate"]["usd_low"], v["estimate"]["usd_high"], error
    )
}

#[cfg(test)]
pub(crate) mod variant_tests;
