//! Where ComfyUI runs for this user: a local server or RunPod serverless (the "route").
//!
//! The route is a per-user setting, kept outside every mod in `<data dir>/hoi4-imagegen/comfy/route.json` (the data
//! dir is `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `$XDG_DATA_HOME` or `~/.local/share`
//! elsewhere, and `HOI4_IMAGEGEN_COMFY_DIR` names another folder). `hoi4-imagegen comfy use` writes it, and the MCP
//! server reads it when the project names no ComfyUI endpoint of its own. The file holds no key: the RunPod key comes
//! from `RUNPOD_API_KEY` or HOI4 Agentic Setup's credential store.
//!
//! Beside it, `runpod-jobs.jsonl` records every RunPod job this tool starts and ends, one line per event, so
//! `hoi4-imagegen comfy stop` can cancel every job still open.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use imagegen_core::config::EnvSource;
use imagegen_core::hashing::rfc3339_utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::comfyui::ComfyTemplate;
use crate::types::{ErrorKind, ProviderError};

/// Variable that names the route folder.
pub const DIR_ENV: &str = "HOI4_IMAGEGEN_COMFY_DIR";
/// The address of a local ComfyUI server when none is given.
pub const DEFAULT_LOCAL_ENDPOINT: &str = "http://127.0.0.1:8188";
/// The bundled template used when none is chosen.
pub const DEFAULT_TEMPLATE: &str = "sdxl";
/// The key variable of the remote route.
pub const RUNPOD_KEY_ENV: &str = "RUNPOD_API_KEY";
/// Variable that sets the RunPod spend cap in USD. It wins over the route file.
pub const MAX_USD_ENV: &str = "HOI4_IMAGEGEN_RUNPOD_MAX_USD";
/// The RunPod spend cap in USD when neither the variable nor the route file sets one.
pub const DEFAULT_CAP_USD: f64 = 1.0;

/// The bundled templates, one per model a worker-comfyui image carries.
pub const BUNDLED: &[(&str, &str)] = &[
    ("sdxl", include_str!("../templates/comfy/sdxl.json")),
    ("sd3", include_str!("../templates/comfy/sd3.json")),
    ("flux1-schnell", include_str!("../templates/comfy/flux1-schnell.json")),
    ("flux1-dev", include_str!("../templates/comfy/flux1-dev.json")),
];

/// A bundled template by name.
pub fn bundled(name: &str) -> Option<ComfyTemplate> {
    BUNDLED.iter().find(|(n, _)| *n == name).map(|(_, text)| ComfyTemplate::from_json(text).expect("bundled template is valid"))
}

/// The names of the bundled templates.
pub fn bundled_names() -> Vec<&'static str> {
    BUNDLED.iter().map(|(n, _)| *n).collect()
}

/// The local part of the route.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LocalRoute {
    /// The server's address.
    pub endpoint: Option<String>,
}

/// The remote part of the route. Written by `comfy setup`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RemoteRoute {
    /// RunPod endpoint id.
    pub endpoint_id: Option<String>,
    /// The worker image of that endpoint.
    pub image: Option<String>,
    /// GPU pools the endpoint may use.
    pub pools: Vec<String>,
    /// RunPod's catalogue price per GPU hour of the dearest chosen pool, when setup read it.
    pub price_per_hour_usd: Option<f64>,
    /// When setup read that price.
    pub price_checked_at: Option<String>,
    /// `creating`, `ready` or `error`, as setup left it.
    pub state: Option<String>,
    /// The last setup error, redacted.
    pub last_error: Option<String>,
    /// The RunPod spend cap in USD, set by `comfy cap`. `HOI4_IMAGEGEN_RUNPOD_MAX_USD` wins over it.
    pub max_usd: Option<f64>,
    /// Every endpoint id this tool created and that is not yet confirmed gone. Only these are ever stopped or deleted.
    pub owned_endpoints: Vec<String>,
    /// Every pod id this tool created and that is not yet confirmed gone. Only these are ever stopped or deleted. An id is
    /// an id: the same checks apply to an endpoint and to a pod.
    pub owned_pods: Vec<String>,
    /// Set while a removal is unfinished: the next `comfy` command finishes it.
    pub removal: Option<Removal>,
}

/// An unfinished removal.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Removal {
    /// When the removal started.
    pub since: String,
}

/// The route file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RouteFile {
    /// Shape version.
    pub schema: u32,
    /// `local` or `remote`; `None` when the user has not chosen.
    pub route: Option<String>,
    /// Bundled template name (`sdxl`...). The project's `providers.comfyui.workflow` wins when set.
    pub template: Option<String>,
    /// Local server.
    pub local: LocalRoute,
    /// RunPod.
    pub remote: RemoteRoute,
}

impl RouteFile {
    /// The template name in force.
    pub fn template_name(&self) -> &str {
        self.template.as_deref().unwrap_or(DEFAULT_TEMPLATE)
    }

    /// The local address in force.
    pub fn local_endpoint(&self) -> &str {
        self.local.endpoint.as_deref().unwrap_or(DEFAULT_LOCAL_ENDPOINT)
    }

    /// True when this tool created the endpoint (its id is recorded).
    pub fn owns_endpoint(&self, id: &str) -> bool {
        !id.is_empty() && self.remote.owned_endpoints.iter().any(|o| o == id)
    }

    /// True when this tool created the pod (its id is recorded).
    pub fn owns_pod(&self, id: &str) -> bool {
        !id.is_empty() && self.remote.owned_pods.iter().any(|o| o == id)
    }

    /// Record a created endpoint at the moment of creation.
    pub fn own_endpoint(&mut self, id: &str) {
        if !self.owns_endpoint(id) {
            self.remote.owned_endpoints.push(id.to_string());
        }
    }

    /// Record a created pod at the moment of creation.
    pub fn own_pod(&mut self, id: &str) {
        if !self.owns_pod(id) {
            self.remote.owned_pods.push(id.to_string());
        }
    }
}

/// The ids on the RunPod account before this tool created anything. Ids only, no names or settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Baseline {
    /// When it was saved.
    pub saved_at: String,
    /// Endpoint ids.
    pub endpoints: Vec<String>,
    /// Template ids.
    pub templates: Vec<String>,
    /// Pod ids.
    pub pods: Vec<String>,
}

impl Baseline {
    /// True when the id was on the account before this tool created anything.
    pub fn has(&self, id: &str) -> bool {
        [&self.endpoints, &self.templates, &self.pods].iter().any(|l| l.iter().any(|x| x == id))
    }
}

/// Read the baseline in `dir`, if it was saved.
pub fn load_baseline(dir: &Path) -> Option<Baseline> {
    serde_json::from_slice(&std::fs::read(dir.join("baseline.json")).ok()?).ok()
}

/// Save the baseline once. An existing one is never replaced, because later ids may be ours.
pub fn save_baseline(dir: &Path, b: &Baseline) -> Result<(), String> {
    if dir.join("baseline.json").exists() {
        return Ok(());
    }
    write_atomic(&dir.join("baseline.json"), &serde_json::to_vec_pretty(b).map_err(|e| e.to_string())?)
}

/// Write a file through a temporary file in the same folder, so a reader never sees half of it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!("{}.{}.{n}.tmp", path.file_name().and_then(|f| f.to_str()).unwrap_or("file"), std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot write {}: {e}", path.display())
    })
}

/// The version of the settings file's shape.
const SETTINGS_SCHEMA: u32 = 1;

/// Variable that wins over the `setup-keychain` setting.
pub const SETUP_KEYCHAIN_ENV: &str = "HOI4_IMAGEGEN_SETUP_KEYCHAIN";

/// The `setup-keychain` setting: where its effective value comes from and what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingValue {
    /// `on` or `off`.
    pub value: &'static str,
    /// `env`, `settings` or `default`.
    pub source: &'static str,
}

/// The stored value of `setup-keychain` in `settings.json`: `Some(true)` for on, `Some(false)` for off.
pub fn stored_setup_keychain(dir: &Path) -> Option<bool> {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join("settings.json")).ok()?).ok()?;
    match v.get("setup-keychain").and_then(Value::as_str)? {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

/// The effective `setup-keychain` value. The environment wins, then `settings.json`, then the platform default
/// (off on macOS, on elsewhere).
pub fn setup_keychain(env: &dyn EnvSource, macos: bool) -> SettingValue {
    let on = |b: bool| if b { "on" } else { "off" };
    match env.get(SETUP_KEYCHAIN_ENV).as_deref().map(str::trim) {
        Some("1") => return SettingValue { value: "on", source: "env" },
        Some("0") => return SettingValue { value: "off", source: "env" },
        _ => {}
    }
    if let Some(b) = route_dir(env).and_then(|d| stored_setup_keychain(&d)) {
        return SettingValue { value: on(b), source: "settings" };
    }
    SettingValue { value: on(!macos), source: "default" }
}

/// Store `setup-keychain` in `settings.json` next to the route file. Atomic. Other settings are kept.
pub fn set_setup_keychain(dir: &Path, on: bool) -> Result<(), String> {
    let mut v: Value = std::fs::read(dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
    if !v.is_object() {
        v = json!({});
    }
    v["schema"] = json!(SETTINGS_SCHEMA);
    v["setup-keychain"] = json!(if on { "on" } else { "off" });
    write_atomic(&dir.join("settings.json"), &serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?)
}

/// What `comfy progress` reads: the one task that is running, written whole to a temporary file and renamed, so a
/// read during a write sees the old or the new file and never half of one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Progress {
    /// Nothing is running when false.
    pub active: bool,
    /// `install`, `test` or `generate`.
    pub task: String,
    /// `local` or `remote`.
    pub route: String,
    /// The stage: `download`, `verify` or `node` for install, `queued`, `starting`, `sampling`, `decoding` or `fetching` otherwise.
    pub stage: String,
    /// The file being handled, when known.
    pub item: Option<String>,
    /// Steps or bytes done. Null when the worker sends none.
    pub done: Option<u64>,
    /// Steps or bytes in all. Null when unknown.
    pub total: Option<u64>,
    /// When the task started, in Unix seconds.
    pub started_secs: i64,
    /// When this file was written, in Unix seconds.
    pub updated_secs: i64,
    /// The RunPod job or local prompt that `comfy cancel` cancels.
    pub job_id: Option<String>,
    /// The RunPod endpoint of that job.
    pub endpoint_id: Option<String>,
    /// USD a Pod batch has cost so far, counted from the Pod's own seconds and its price. `None` for other tasks.
    pub usd_so_far: Option<f64>,
}

/// A progress file nobody has refreshed for this many seconds belongs to a process that died.
pub const PROGRESS_STALE_SECS: i64 = 120;

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Read the progress file. `None` when nothing is recorded.
pub fn read_progress(dir: &Path) -> Option<Progress> {
    serde_json::from_slice(&std::fs::read(dir.join("progress.json")).ok()?).ok()
}

/// Writes the progress file for one task.
#[derive(Debug, Clone)]
pub struct ProgressWriter {
    dir: PathBuf,
    state: std::sync::Arc<std::sync::Mutex<Progress>>,
}

impl ProgressWriter {
    /// A writer for a task that has not started.
    pub fn new(dir: &Path, task: &str, route: &str) -> Self {
        let now = unix_now();
        let p = Progress { task: task.into(), route: route.into(), started_secs: now, updated_secs: now, ..Default::default() };
        ProgressWriter { dir: dir.to_path_buf(), state: std::sync::Arc::new(std::sync::Mutex::new(p)) }
    }

    /// The same writer under another task name (`comfy test` runs a generation).
    pub fn with_task(&self, task: &str) -> Self {
        let mut p = self.state.lock().map(|s| s.clone()).unwrap_or_default();
        p.task = task.into();
        ProgressWriter { dir: self.dir.clone(), state: std::sync::Arc::new(std::sync::Mutex::new(p)) }
    }

    fn write(&self, f: impl FnOnce(&mut Progress)) {
        if let Ok(mut p) = self.state.lock() {
            f(&mut p);
            p.updated_secs = unix_now();
            if let Ok(bytes) = serde_json::to_vec(&*p) {
                // best effort: a progress file that cannot be written must not stop a job
                let _ = write_atomic(&self.dir.join("progress.json"), &bytes);
            }
        }
    }

    /// The task starts or moves to a stage.
    pub fn stage(&self, stage: &str) {
        self.write(|p| {
            p.active = true;
            p.stage = stage.into();
        });
    }

    /// Name the file being handled.
    pub fn item(&self, item: Option<&str>) {
        self.write(|p| p.item = item.map(str::to_string));
    }

    /// Steps or bytes done and in all, when the worker says.
    pub fn counts(&self, done: Option<u64>, total: Option<u64>) {
        self.write(|p| {
            p.done = done;
            p.total = total;
        });
    }

    /// The job that `comfy cancel` would cancel.
    pub fn job(&self, endpoint: Option<&str>, id: &str) {
        self.write(|p| {
            p.endpoint_id = endpoint.map(str::to_string);
            p.job_id = Some(id.to_string());
        });
    }

    /// What a Pod batch has cost so far in USD.
    pub fn usd(&self, usd: f64) {
        self.write(|p| p.usd_so_far = Some(usd));
    }

    /// The task is over.
    pub fn finish(&self) {
        self.write(|p| p.active = false);
    }
}

/// The answer of `comfy progress` for a recorded file: the idle object, or the running task with its elapsed time.
pub fn progress_json(p: Option<&Progress>) -> Value {
    let now = unix_now();
    match p {
        Some(p) if p.active && now - p.updated_secs <= PROGRESS_STALE_SECS => {
            let percent = match (p.done, p.total) {
                (Some(d), Some(t)) if t > 0 => json!((d as f64 / t as f64 * 1000.0).round() / 10.0),
                _ => Value::Null,
            };
            let mut v = json!({
                "schema": 1, "active": true, "task": p.task, "route": p.route, "stage": p.stage, "item": p.item,
                "done": p.done, "total": p.total, "percent": percent,
                "elapsed_seconds": (now - p.started_secs).max(0) as f64,
                "cancellable": p.job_id.is_some(),
            });
            if let Some(usd) = p.usd_so_far {
                v["usd_so_far"] = json!(usd);
            }
            v
        }
        _ => json!({"schema": 1, "active": false}),
    }
}

/// The RunPod spend cap in USD: the variable when it holds a valid amount, else the route file, else the default.
pub fn spend_cap(route: &RouteFile, env: &dyn EnvSource) -> f64 {
    let valid = |x: f64| x.is_finite() && x >= 0.0;
    if let Some(v) = env.get(MAX_USD_ENV).and_then(|t| t.trim().parse::<f64>().ok()).filter(|x| valid(*x)) {
        return v;
    }
    route.remote.max_usd.filter(|x| valid(*x)).unwrap_or(DEFAULT_CAP_USD)
}

/// The route folder for this user, or `None` when the environment names no home.
pub fn route_dir(env: &dyn EnvSource) -> Option<PathBuf> {
    if let Some(d) = env.get(DIR_ENV) {
        return Some(PathBuf::from(d));
    }
    let base = if cfg!(windows) {
        env.get("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env.get("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        env.get("XDG_DATA_HOME").map(PathBuf::from).or_else(|| env.get("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.map(|b| b.join("hoi4-imagegen").join("comfy"))
}

/// Read the route file in `dir`. A missing file is the empty default. A broken file is an error.
pub fn load(dir: &Path) -> Result<RouteFile, String> {
    let path = dir.join("route.json");
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
            format!("the ComfyUI route file is not valid ({e}). Run `hoi4-imagegen comfy use local` or `comfy use remote` to write it again")
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RouteFile::default()),
        Err(e) => Err(format!("cannot read the ComfyUI route file: {e}")),
    }
}

/// Write the route file in `dir`, through a temporary file so a reader never sees half of it.
pub fn save(dir: &Path, file: &RouteFile) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create the ComfyUI route folder: {e}"))?;
    let mut f = file.clone();
    f.schema = 1;
    let text = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("route.json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &text).map_err(|e| format!("cannot write the ComfyUI route file: {e}"))?;
    std::fs::rename(&tmp, dir.join("route.json")).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot write the ComfyUI route file: {e}")
    })
}

fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    rfc3339_utc(secs)
}

/// The local record of RunPod jobs this tool started.
#[derive(Debug, Clone)]
pub struct JobLog {
    path: PathBuf,
}

/// A job that was started and has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenJob {
    /// RunPod endpoint id.
    pub endpoint: String,
    /// Job id.
    pub id: String,
    /// When it started.
    pub started_at: String,
}

impl JobLog {
    /// The log in a route folder.
    pub fn in_dir(dir: &Path) -> Self {
        JobLog { path: dir.join("runpod-jobs.jsonl") }
    }

    fn append(&self, v: &Value) {
        // best effort: a log that cannot be written must not stop a job, and `stop` also reads the endpoint's queue
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let mut line = v.to_string();
            line.push('\n');
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// A job started.
    pub fn started(&self, endpoint: &str, id: &str) {
        self.append(&json!({"event": "start", "endpoint": endpoint, "id": id, "at": now()}));
    }

    /// A job started, and it is the one the reservation `key` was made for.
    pub fn started_for(&self, endpoint: &str, id: &str, key: &str) {
        self.append(&json!({"event": "start", "endpoint": endpoint, "id": id, "key": key, "at": now()}));
    }

    /// A Pod started for the reservation `key`. It is not an open job: `stop` and `remove` end Pods through the route file's
    /// recorded Pod ids, never through the serverless cancel call. The line only ties the Pod's actual cost to its reservation.
    pub fn pod_started(&self, pod: &str, key: &str) {
        self.append(&json!({"event": "pod_start", "id": pod, "key": key, "at": now()}));
    }

    /// A job ended (finished, failed, cancelled or gone).
    pub fn ended(&self, id: &str, outcome: &str) {
        self.ended_with(id, outcome, None);
    }

    /// A job ended, with its actual cost in USD when RunPod's status gave the times.
    pub fn ended_with(&self, id: &str, outcome: &str, actual_usd: Option<f64>) {
        let mut v = json!({"event": "end", "id": id, "outcome": outcome, "at": now()});
        if let Some(a) = actual_usd {
            v["actual_usd"] = json!(a);
        }
        self.append(&v);
    }

    /// Reserve the worst-case cost of a job before it is sent.
    pub fn reserve(&self, key: &str, worst_usd: f64) {
        self.append(&json!({"event": "reserve", "key": key, "worst_usd": worst_usd, "at": now()}));
    }

    /// Give a reservation back because the job was never accepted.
    pub fn release(&self, key: &str) {
        self.append(&json!({"event": "release", "key": key, "at": now()}));
    }

    /// Total USD spent or reserved: for each job its actual cost when known, else its worst case.
    pub fn spent_usd(&self) -> f64 {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        // key -> (worst, actual)
        let mut jobs: Vec<(String, f64, Option<f64>)> = Vec::new();
        let mut by_id: Vec<(String, String)> = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let key = v["key"].as_str().unwrap_or_default().to_string();
            match v["event"].as_str() {
                Some("reserve") => jobs.push((key, v["worst_usd"].as_f64().unwrap_or(0.0), None)),
                Some("release") => jobs.retain(|j| j.0 != key),
                Some("start") | Some("pod_start") if !key.is_empty() => by_id.push((v["id"].as_str().unwrap_or_default().to_string(), key)),
                Some("end") => {
                    let id = v["id"].as_str().unwrap_or_default();
                    if let (Some(a), Some((_, k))) = (v["actual_usd"].as_f64(), by_id.iter().find(|(i, _)| i == id)) {
                        if let Some(j) = jobs.iter_mut().find(|j| &j.0 == k) {
                            j.2 = Some(a);
                        }
                    }
                }
                _ => {}
            }
        }
        jobs.iter().map(|j| j.2.unwrap_or(j.1)).sum::<f64>() + 0.0
    }

    /// Jobs started and not ended, oldest first.
    pub fn open(&self) -> Vec<OpenJob> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let mut open: Vec<OpenJob> = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            let id = v["id"].as_str().unwrap_or_default().to_string();
            match v["event"].as_str() {
                Some("start") => open.push(OpenJob {
                    endpoint: v["endpoint"].as_str().unwrap_or_default().to_string(),
                    id,
                    started_at: v["at"].as_str().unwrap_or_default().to_string(),
                }),
                Some("end") => open.retain(|j| j.id != id),
                _ => {}
            }
        }
        open
    }
}

/// The next step for a stable error code, in one sentence a user can follow.
pub fn next_step(code: &str) -> &'static str {
    match code {
        "no_route" => "Choose where ComfyUI runs: `hoi4-imagegen comfy use local` or `hoi4-imagegen comfy use remote`.",
        "missing_key" => "Paste your RunPod API key in HOI4 Agentic Setup (it is kept as runpod_api_key) or set RUNPOD_API_KEY, then test again. Make the key on RunPod's key page, https://console.runpod.io/user/settings. No RunPod account yet? Open one through a referral link: https://runpod.io/?ref=9t44ghaf",
        "no_endpoint" => "Run `hoi4-imagegen comfy setup` to create the RunPod endpoint, then test again.",
        "local_unreachable" => "Start ComfyUI on this computer, or set its address with `hoi4-imagegen comfy use local --endpoint <url>`.",
        "missing_models" => "Install the listed model files in ComfyUI's models folder, or choose a template whose models you have.",
        "missing_nodes" => "Install the listed custom nodes in ComfyUI, or choose another template.",
        "auth_failed" => "Check the RunPod API key in HOI4 Agentic Setup or RUNPOD_API_KEY. It needs read and write access to serverless endpoints and read access to the catalogue.",
        "rate_limited" => "Wait the time RunPod named, then try again.",
        "runpod_unavailable" => "RunPod had a server error. Try again in a few minutes. Check status.runpod.io if it goes on.",
        "runpod_unreachable" => "Check the internet connection, then try again.",
        "runpod_rejected" => "RunPod refused the request. Read the message, fix the setting it names, then try again.",
        "card_unavailable" => "RunPod has no free machine with the cards this run may use. Try again in a few minutes, or name another card with --card.",
        "queue_timeout" => "No RunPod worker took the job in time, and it was cancelled so nothing is billed for it. Try again later, or run `hoi4-imagegen comfy setup` to widen the GPU pools.",
        "run_timeout" => "The job ran longer than this tool waits, and it was cancelled. Use a smaller picture or a faster template.",
        "job_failed" => "The workflow failed on the RunPod worker. Read the message. A missing model or node means the template does not fit the endpoint's image.",
        "job_timed_out" => "RunPod stopped the job at the endpoint's execution timeout. Use a smaller picture or a faster template.",
        "job_expired" => "RunPod no longer knows the job. Start it again.",
        "cancelled" => "The job was cancelled. Nothing more runs for it.",
        "endpoint_image_mismatch" => "The endpoint runs another model image than the template needs. Run `hoi4-imagegen comfy setup` to make an endpoint for this template.",
        "spend_cap_reached" => "The RunPod spend cap is used up. Raise it with `hoi4-imagegen comfy cap <usd>` or set HOI4_IMAGEGEN_RUNPOD_MAX_USD, then try again.",
        "input_too_large" => "Use fewer or smaller reference images.",
        "workflow_rejected" => "ComfyUI refused the workflow. Read the message and fix the template.",
        "bad_output" => "The answer could not be read. Try again, and report it if it repeats.",
        "key_scope_missing" => "Make a new RunPod API key whose permissions include the scope named in the message (serverless read and write, pods read and write, catalogue read, templates read), save it, then run `hoi4-imagegen comfy setup` again.",
        "bad_setting" => "The settings are `setup-keychain` with the values `on` or `off`.",
        "ownership_conflict" => "The id is on the RunPod account from before this tool created anything, so it is not ours and was left alone. Nothing was deleted.",
        "removal_pending" => "RunPod still lists something this tool made. The next `hoi4-imagegen comfy` command finishes the removal.",
        "list_invalid" => "Fix the list as the message says, then run `hoi4-imagegen comfy batch check <list>` again. `comfy batch check --example` shows a valid one.",
        "source_missing" | "source_unreadable" | "source_too_small" | "prompt_missing" | "bad_name" | "bad_out" | "bad_mode" | "bad_role" | "bad_sizes" | "bad_candidates" | "duplicate_id" => {
            "Fix this item in the list, then run `hoi4-imagegen comfy batch check <list>` again."
        }
        "bad_variant_name" | "unknown_control" | "bad_value" | "variant_mode" => {
            "Fix the variant as the message says. `hoi4-imagegen comfy variant controls` lists the controls, and `comfy variant show <name>` shows a variant."
        }
        "variant_missing" => "Make the variant with `hoi4-imagegen comfy variant set <name> <control>=<value>`, or name one that `comfy variant list` shows.",
        "variant_invalid" => "The variant file under .hoi4-imagegen/variants is damaged. Remove it with `comfy variant remove <name>` and make it again.",
        "variant_stale" => "The variant names a control that the pinned portrait workflow no longer has. Run `comfy variant reset <name>` or remove the stale change with `comfy variant unset <name> <control>`. The shipped workflow was not changed.",
        "hf_token_missing" => "The fp8 model needs a Hugging Face read token (the vault field hf_token in HOI4 Agentic Setup, or HF_TOKEN) and the accepted licence at https://huggingface.co/black-forest-labs/FLUX.2-klein-9b-fp8. The model gguf-q8 needs no token: `\"model\": \"gguf-q8\"` in the list.",
        "card_unknown" => "RunPod's catalogue lists no price for that card. Read the card ids on RunPod's console, or leave --card out.",
        "file_exists" => "A file with that name is already in the mod. Choose another name, or pass --overwrite to replace it.",
        "pod_create_failed" => "RunPod did not start the Pod. Read the message. Another GPU card (--card) or the SECURE cloud may have stock. Nothing is billed for a Pod that was not created.",
        "pod_boot_timeout" => "The Pod did not answer in time and was terminated. Try again, or choose another card with --card.",
        "pod_auth_failed" => "The Pod refused the password this tool sent. The Pod was terminated. Try again.",
        "install_failed" => "The Pod did not finish preparing the portrait workflow (the message holds its last status line), and the Pod was terminated. Try again, and report it if it repeats.",
        "max_minutes_reached" => "The run reached --max-minutes. The Pod was terminated and the items already fetched are kept. Raise --max-minutes for a longer list.",
        "workflow_pin_mismatch" => "The workflow file did not match the pinned release. Nothing was run. Update hoi4-imagegen.",
        "no_batch_running" => "No Pod batch of this tool is running.",
        "not_cancellable" => "Only a job that this tool started can be cancelled. Wait for the task to start its job, or use `hoi4-imagegen comfy stop`.",
        _ => "Read the message and try again.",
    }
}

/// The stable code of an error from the ComfyUI routes: the code the adapter set, else one derived from its class.
pub fn error_code(e: &ProviderError, remote: bool) -> &'static str {
    if let Some(c) = e.code {
        return c;
    }
    match e.kind {
        ErrorKind::Transport if !remote => "local_unreachable",
        ErrorKind::Transport => "runpod_unreachable",
        ErrorKind::Auth => "auth_failed",
        ErrorKind::RateLimited => "rate_limited",
        ErrorKind::Cancelled => "cancelled",
        ErrorKind::BadRequest => "workflow_rejected",
        ErrorKind::MalformedResponse | ErrorKind::BadImage => "bad_output",
        ErrorKind::ServerError if remote => "runpod_unavailable",
        ErrorKind::ServerError => "job_failed",
        _ => "error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imagegen_core::config::MapEnv;

    #[test]
    fn bundled_templates_parse_and_name_their_image() {
        for name in bundled_names() {
            let t = bundled(name).unwrap();
            assert_eq!(t.name, name);
            let variant = t.runpod_image.clone().unwrap();
            let carried = crate::runpod::image_models(&variant).unwrap();
            for m in &t.models {
                assert!(carried.contains(&(m.folder.as_str(), m.file.as_str())), "{name}: {} is not in the {variant} image", m.file);
                assert!(t.required_nodes.contains(&m.loader), "{name}: loader {} is checked", m.loader);
            }
            assert!(!t.models.is_empty() && t.min_vram_gb.is_some());
        }
        assert!(bundled("nope").is_none());
    }

    #[test]
    fn the_route_file_round_trips_and_a_missing_one_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), RouteFile::default());
        let f = RouteFile {
            route: Some("remote".into()),
            remote: RemoteRoute { endpoint_id: Some("ep1".into()), ..Default::default() },
            ..Default::default()
        };
        save(dir.path(), &f).unwrap();
        let back = load(dir.path()).unwrap();
        assert_eq!(back.schema, 1);
        assert_eq!(back.remote.endpoint_id.as_deref(), Some("ep1"));
        assert_eq!(back.local_endpoint(), DEFAULT_LOCAL_ENDPOINT);
        assert_eq!(back.template_name(), DEFAULT_TEMPLATE);
        std::fs::write(dir.path().join("route.json"), "{broken").unwrap();
        assert!(load(dir.path()).unwrap_err().contains("comfy use"));
    }

    #[test]
    fn the_route_folder_follows_the_environment() {
        let env = MapEnv::from_pairs(&[(DIR_ENV, "/x/comfy")]);
        assert_eq!(route_dir(&env).unwrap(), PathBuf::from("/x/comfy"));
        let env = MapEnv::from_pairs(&[("APPDATA", "/a"), ("HOME", "/h"), ("XDG_DATA_HOME", "/d")]);
        assert!(route_dir(&env).unwrap().ends_with("hoi4-imagegen/comfy"));
        assert!(route_dir(&MapEnv::from_pairs(&[])).is_none());
    }

    #[test]
    fn the_cap_follows_the_variable_then_the_file_then_the_default() {
        let mut r = RouteFile::default();
        let none = MapEnv::from_pairs(&[]);
        assert_eq!(spend_cap(&r, &none), 1.0);
        r.remote.max_usd = Some(2.5);
        assert_eq!(spend_cap(&r, &none), 2.5);
        assert_eq!(spend_cap(&r, &MapEnv::from_pairs(&[(MAX_USD_ENV, "0.4")])), 0.4);
        assert_eq!(spend_cap(&r, &MapEnv::from_pairs(&[(MAX_USD_ENV, "lots")])), 2.5, "a bad value is ignored");
    }

    #[test]
    fn the_spend_total_counts_worst_cases_until_actual_costs_replace_them() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::in_dir(dir.path());
        assert_eq!(log.spent_usd(), 0.0);
        log.reserve("k1", 0.25);
        log.started_for("ep", "a", "k1");
        log.reserve("k2", 0.25);
        log.release("k2");
        assert_eq!(log.spent_usd(), 0.25);
        log.ended_with("a", "completed", Some(0.01));
        assert_eq!(log.spent_usd(), 0.01);
        log.reserve("k3", 0.25);
        log.started_for("ep", "b", "k3");
        log.ended("b", "cancelled");
        assert!((log.spent_usd() - 0.26).abs() < 1e-9, "no actual cost known: the worst case stays");
    }

    #[test]
    fn the_job_log_keeps_only_open_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::in_dir(dir.path());
        assert!(log.open().is_empty());
        log.started("ep1", "a");
        log.started("ep1", "b");
        log.started("ep2", "c");
        log.ended("b", "completed");
        let open: Vec<String> = log.open().into_iter().map(|j| j.id).collect();
        assert_eq!(open, vec!["a", "c"]);
        log.ended("a", "cancelled");
        log.ended("c", "failed");
        assert!(log.open().is_empty());
    }

    #[test]
    fn every_code_has_a_next_step() {
        for code in [
            "no_route",
            "missing_key",
            "no_endpoint",
            "local_unreachable",
            "auth_failed",
            "rate_limited",
            "queue_timeout",
            "job_failed",
            "cancelled",
            "key_scope_missing",
            "ownership_conflict",
            "removal_pending",
            "not_cancellable",
            "bad_setting",
            "bad_variant_name",
            "unknown_control",
            "bad_value",
            "variant_mode",
            "variant_missing",
            "variant_invalid",
            "variant_stale",
            "bad_candidates",
        ] {
            assert_ne!(next_step(code), next_step("something-else"), "{code}");
        }
        let e = ProviderError::new(ErrorKind::Transport, imagegen_core::error::RetryClass::SafeSameInputs, "x");
        assert_eq!(error_code(&e, false), "local_unreachable");
        assert_eq!(error_code(&e, true), "runpod_unreachable");
        assert_eq!(error_code(&e.with_code("queue_timeout"), true), "queue_timeout");
    }
}
