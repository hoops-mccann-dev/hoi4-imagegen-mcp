//! `hoi4-imagegen comfy`: portraits on one RunPod Pod per batch, and a ComfyUI server the user chose.
//!
//! RunPod runs on one Pod per batch (`comfy batch check` and `comfy batch run`), created for the batch and terminated when it
//! ends. A ComfyUI server is used only when the user picks it with `comfy use local`: it is never looked for, and a RunPod
//! failure never falls back to it. `comfy test` makes one small picture on that server, `comfy progress` and `comfy cancel`
//! follow and end what runs, `comfy status` describes both, `comfy stop` terminates every Pod this tool recorded, `comfy
//! remove` deletes what this tool made on RunPod, and `comfy cap` sets the most USD RunPod may cost in total. The JSON shapes
//! are schema 1 (see `docs/reference.md`, "ComfyUI for other programs"). Fields may be added under one schema.
//!
//! The RunPod account may be shared with other programs. This tool acts only on ids it created and recorded in its own
//! route file at the moment of creation: never on a name, a prefix or "all". An id is an id: the same checks apply to a Pod
//! and to the one serverless endpoint that release 1.0.0 may have recorded, which `comfy remove` still deletes.
//!
//! What may cost money: `comfy batch run` creates a Pod, and it is refused with `spend_cap_reached` when its worst-case cost
//! would pass the cap. `comfy batch check`, `comfy status`, `comfy progress` and `comfy variant` make no paid call. The Pod
//! route has run on real RunPod and says `verified_on_real_runpod: true`.

// ProviderError is large, as in imagegen-providers, which allows the same lint
#![allow(clippy::result_large_err)]

mod batch;
mod manage;
pub mod variant;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Subcommand;
use imagegen_core::config::{Config, EnvSource, ProviderConfig};
use imagegen_core::fsio::ProjectFs;
use imagegen_providers::comfy_route::{self, JobLog, ProgressWriter, RouteFile};
use imagegen_providers::comfyui::{ComfyProvider, ComfyTemplate};
use imagegen_providers::registry::comfy_for_route;
use imagegen_providers::runpod::RunPodClient;
use imagegen_providers::transport::{parse_url, HttpTransport};
use imagegen_providers::types::{CallContext, ImageProvider, ImageRequest, ProviderError, Sleeper};
use serde_json::{json, Value};

/// The version of the objects' shape.
pub const SCHEMA: u32 = 1;

/// The prompt of the test picture.
const TEST_PROMPT: &str = "a steel helmet on a plain grey background, simple game icon";

/// `comfy` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum ComfyCommand {
    /// The ComfyUI server you chose and RunPod (key, spend, recorded Pods, removal) as one object. Spends nothing.
    Status,
    /// Choose a ComfyUI server of your own, for every project of this user.
    #[command(subcommand)]
    Use(UseCommand),
    /// Make one small picture on the ComfyUI server you chose with `comfy use local`. Free.
    Test,
    /// What runs now (a batch, a test or a generation): stage and elapsed time. Reads a file, makes no network call, exits 0.
    Progress,
    /// Cancel what `progress` shows: the Pod of a batch or the local ComfyUI prompt.
    Cancel,
    /// Terminate every Pod this tool recorded and did not end. On the local route it stops nothing.
    Stop,
    /// Delete what this tool made on RunPod: the Pods it created, and a serverless endpoint that release 1.0.0 recorded. Only recorded ids.
    Remove,
    /// Portraits for a list, on one RunPod Pod that is terminated when the list is done. `check` is free and `run` is paid.
    #[command(subcommand)]
    Batch(batch::BatchCommand),
    /// Saved differences from the shipped portrait workflow, per project: `list`, `controls`, `show`, `set`, `unset`, `reset` and `remove`. Free.
    /// The shipped workflow is never changed, and `reset` returns a variant to the defaults.
    #[command(subcommand)]
    Variant(variant::VariantCommand),
    /// Set the most USD this tool may spend on RunPod in total (default 1.00). Saved in the route file.
    /// HOI4_IMAGEGEN_RUNPOD_MAX_USD wins over it.
    Cap {
        /// The cap in USD.
        usd: f64,
    },
}

/// `comfy use` subcommands.
#[derive(Subcommand, Debug, Clone)]
pub enum UseCommand {
    /// A ComfyUI server on this computer or the local network. Used only because you chose it here.
    Local {
        /// Its address (default http://127.0.0.1:8188).
        #[arg(long)]
        endpoint: Option<String>,
        /// Bundled template: sdxl, sd3, flux1-schnell or flux1-dev.
        #[arg(long)]
        template: Option<String>,
    },
}

/// What the commands need from outside.
pub struct Ctx<'a> {
    /// Environment, with Setup's credential store behind it.
    pub env: &'a dyn EnvSource,
    /// HTTP client.
    pub transport: Arc<dyn HttpTransport>,
    /// Sleeper for polling.
    pub sleeper: Arc<dyn Sleeper>,
    /// Project folder, for a project's own workflow.
    pub project_root: &'a Path,
}

fn err(code: &str, message: impl Into<String>) -> Value {
    json!({"code": code, "message": message.into(), "next_step": comfy_route::next_step(code)})
}

fn err_of(e: &ProviderError, remote: bool) -> Value {
    let code = comfy_route::error_code(e, remote);
    err(code, e.message.clone())
}

fn dir(ctx: &Ctx<'_>) -> Result<PathBuf, Value> {
    comfy_route::route_dir(ctx.env).ok_or_else(|| err("no_route", "there is no per-user folder (APPDATA or HOME) to keep the ComfyUI route in"))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn call_ctx(ctx: &Ctx<'_>) -> CallContext {
    CallContext { cancel: Default::default(), sleeper: ctx.sleeper.clone(), jobs: None }
}

/// The template in force: the project's own workflow when its config names one, else the route's bundled template.
fn template(ctx: &Ctx<'_>, route: &RouteFile) -> Result<(ComfyTemplate, ProviderConfig), Value> {
    let config = Config::load(ctx.project_root).unwrap_or_default();
    let cfg = config.provider("comfyui");
    if let Some(rel) = cfg.workflow.as_deref() {
        let t = match rel.strip_prefix("builtin:") {
            Some(name) => comfy_route::bundled(name).ok_or_else(|| err("bad_template", format!("there is no bundled workflow '{name}'")))?,
            None => {
                let fs = ProjectFs::new(ctx.project_root).map_err(|e| err("bad_template", e.to_string()))?;
                let bytes =
                    fs.read(rel, 4 * 1024 * 1024).map_err(|e| err("bad_template", format!("cannot read the workflow template {rel}: {e}")))?;
                ComfyTemplate::from_json(&String::from_utf8_lossy(&bytes)).map_err(|e| err("bad_template", e))?
            }
        };
        return Ok((t, cfg));
    }
    let t = comfy_route::bundled(route.template_name())
        .ok_or_else(|| err("bad_template", format!("the route names template '{}', which is not bundled", route.template_name())))?;
    Ok((t, cfg))
}

fn provider_for(ctx: &Ctx<'_>, dir: &Path, route: &RouteFile, which: &str) -> Result<ComfyProvider, Value> {
    let (t, cfg) = template(ctx, route)?;
    let mut r = route.clone();
    r.route = Some(which.to_string());
    match comfy_for_route(dir, &r, t, &cfg, ctx.env, ctx.transport.clone()) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => Err(err("no_route", "no route chosen")),
        Err(e) => Err(err("bad_route", e)),
    }
}

fn runpod_client(ctx: &Ctx<'_>) -> Result<Option<RunPodClient>, Value> {
    match ctx.env.get(comfy_route::RUNPOD_KEY_ENV) {
        Some(k) => RunPodClient::from_env(k, ctx.transport.clone(), ctx.env).map(Some).map_err(|e| err("bad_route", e)),
        None => Ok(None),
    }
}

/// The client, or the `missing_key` error.
fn client_required(ctx: &Ctx<'_>) -> Result<RunPodClient, Value> {
    runpod_client(ctx)?.ok_or_else(|| err("missing_key", "no RunPod API key"))
}

fn ids_of(list: &[Value]) -> Vec<String> {
    list.iter().filter_map(|e| e["id"].as_str()).map(str::to_string).collect()
}

/// Save the ids that are on the RunPod account before this tool creates anything. Ids only, never replaced.
fn ensure_baseline(client: &RunPodClient, dir: &Path) -> Result<(), ProviderError> {
    if comfy_route::load_baseline(dir).is_some() {
        return Ok(());
    }
    let b = comfy_route::Baseline {
        saved_at: imagegen_core::hashing::rfc3339_utc(now_secs()),
        endpoints: ids_of(&client.list_endpoints()?),
        templates: ids_of(&client.list_templates()?),
        pods: ids_of(&client.list_pods()?),
    };
    comfy_route::save_baseline(dir, &b).map_err(|e| {
        ProviderError::new(
            imagegen_providers::ErrorKind::Transport,
            imagegen_core::error::RetryClass::Terminal,
            format!("cannot save the account baseline: {e}"),
        )
        .with_code("bad_route")
    })
}

fn local_status(ctx: &Ctx<'_>, dir: &Path, route: &RouteFile) -> Value {
    let endpoint = route.local_endpoint().to_string();
    // a local server is looked at only when the user chose it: it is never detected and chosen on its own
    if route.route.as_deref() != Some("local") {
        return json!({
            "endpoint": endpoint, "reachable": null, "models": [], "missing": [],
            "message": "not checked, because the local route is not chosen. `comfy use local` chooses a ComfyUI server on this computer",
        });
    }
    let p = match provider_for(ctx, dir, route, "local") {
        Ok(p) => p.with_request_timeout(Duration::from_secs(5)),
        Err(e) => return json!({"endpoint": endpoint, "reachable": false, "models": [], "missing": [], "message": e["message"]}),
    };
    match p.local_models() {
        Ok((models, missing)) => {
            let message = if missing.is_empty() {
                format!("ComfyUI answers at {endpoint} and has the models of template '{}'", p.template().name)
            } else {
                format!("ComfyUI answers at {endpoint} but lacks model file(s) of template '{}'", p.template().name)
            };
            json!({"endpoint": endpoint, "reachable": true, "models": models, "missing": missing, "message": message})
        }
        Err(e) => {
            let reachable = e.status.is_some();
            let message = if reachable {
                format!("ComfyUI at {endpoint} answered HTTP {}", e.status.unwrap_or(0))
            } else {
                format!("no ComfyUI server answers at {endpoint}")
            };
            json!({"endpoint": endpoint, "reachable": reachable, "models": [], "missing": [], "message": message})
        }
    }
}

fn runpod_status(ctx: &Ctx<'_>, route: &RouteFile) -> Value {
    let key_present = ctx.env.get(comfy_route::RUNPOD_KEY_ENV).is_some();
    let r = &route.remote;
    let spent = dir(ctx).map(|d| (JobLog::in_dir(&d).spent_usd() * 1_000_000.0).round() / 1_000_000.0).unwrap_or(0.0);
    let pending = r.removal.is_some();
    let mut message = if key_present {
        "RunPod runs on one Pod per batch: `comfy batch check <list>` is free, `comfy batch run <list>` is paid.".to_string()
    } else {
        "no RunPod API key yet. Paste the key in HOI4 Agentic Setup or set RUNPOD_API_KEY, then run `comfy batch check <list>`".to_string()
    };
    if !r.owned_pods.is_empty() {
        message.push_str(" A Pod of this tool is recorded and may still be billed: the next comfy command ends it.");
    }
    if !r.owned_endpoints.is_empty() {
        message.push_str(" Release 1.0.0 recorded a serverless endpoint. `comfy remove` deletes it.");
    }
    if pending {
        message.push_str(" A removal is unfinished and what is left of it may still be billed: the next comfy command finishes it.");
    }
    json!({
        "provider": "runpod",
        "key_present": key_present,
        "pods_recorded": r.owned_pods,
        "legacy_serverless_endpoints": r.owned_endpoints,
        "spent_usd": spent,
        "cap_usd": comfy_route::spend_cap(route, ctx.env),
        "removal": if pending { json!("pending") } else { Value::Null },
        "billed_until_removed": !r.owned_pods.is_empty(),
        "verified_on_real_runpod": true,
        "message": message,
    })
}

/// `comfy status`.
pub fn status(ctx: &Ctx<'_>) -> Value {
    let (route, problem) = match dir(ctx).and_then(|d| comfy_route::load(&d).map(|r| (d, r)).map_err(|e| err("bad_route", e))) {
        Ok((d, r)) => ((d, r), None),
        Err(e) => ((PathBuf::new(), RouteFile::default()), Some(e)),
    };
    let (d, r) = route;
    let mut v = json!({
        "schema": SCHEMA,
        "route": r.route.clone().unwrap_or_else(|| "none".into()),
        "template": r.template_name(),
        "local": local_status(ctx, &d, &r),
        "runpod": runpod_status(ctx, &r),
    });
    if let Some(p) = problem {
        v["problem"] = p;
    }
    v
}

fn check_template_name(name: Option<&str>) -> Result<(), Value> {
    match name {
        Some(n) if comfy_route::bundled(n).is_none() => {
            Err(err("bad_template", format!("there is no bundled template '{n}'. The bundled ones are {}", comfy_route::bundled_names().join(", "))))
        }
        _ => Ok(()),
    }
}

/// `comfy use local`. Returns the status after the change.
pub fn use_route(ctx: &Ctx<'_>, cmd: &UseCommand) -> Result<Value, Value> {
    let d = dir(ctx)?;
    let mut r = comfy_route::load(&d).unwrap_or_default();
    match cmd {
        UseCommand::Local { endpoint, template } => {
            check_template_name(template.as_deref())?;
            if let Some(e) = endpoint {
                parse_url(e).map_err(|why| err("bad_endpoint", format!("'{e}' is not an http or https address: {why}")))?;
                r.local.endpoint = Some(e.trim_end_matches('/').to_string());
            }
            r.route = Some("local".into());
            if template.is_some() {
                r.template.clone_from(template);
            }
        }
    }
    comfy_route::save(&d, &r).map_err(|e| err("bad_route", e))?;
    Ok(status(ctx))
}

/// `comfy cap <usd>`: save the RunPod spend cap in the route file. Returns the status after the change.
pub fn cap(ctx: &Ctx<'_>, usd: f64) -> Result<Value, Value> {
    if !usd.is_finite() || usd < 0.0 {
        return Err(err("bad_cap", "the spend cap must be a number of USD, zero or more"));
    }
    let d = dir(ctx)?;
    let mut r = comfy_route::load(&d).unwrap_or_default();
    r.remote.max_usd = Some(usd);
    comfy_route::save(&d, &r).map_err(|e| err("bad_route", e))?;
    Ok(status(ctx))
}

/// The line `comfy test` prints in text mode before it starts, so a minute of silence is not mistaken for a hang.
pub fn test_start_line(_ctx: &Ctx<'_>) -> String {
    "Making a test picture on your ComfyUI server. `hoi4-imagegen comfy progress` shows where it is.".to_string()
}

/// `comfy test`: one small picture on the ComfyUI server the user chose with `comfy use local`.
pub fn test(ctx: &Ctx<'_>) -> Value {
    let started = Instant::now();
    let out = |ok: bool, error: Value, extra: Value| {
        let mut v = json!({
            "schema": SCHEMA,
            "ok": ok,
            "route": "local",
            "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            "cost_estimate": {"usd_low": 0.0, "usd_high": 0.0, "basis": "local compute: no provider fee"},
            "error": error,
        });
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        v
    };
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return out(false, e, json!({})),
    };
    let r = match comfy_route::load(&d) {
        Ok(r) => r,
        Err(e) => return out(false, err("bad_route", e), json!({})),
    };
    if r.route.as_deref() != Some("local") {
        return out(false, err("no_route", "no ComfyUI server is chosen"), json!({}));
    }
    let mut extra = json!({});
    let p = match provider_for(ctx, &d, &r, "local") {
        Ok(p) => p.with_progress(ProgressWriter::new(&d, "test", "local")),
        Err(e) => return out(false, e, extra),
    };
    let req = ImageRequest {
        model: p.template().model_id(),
        prompt: TEST_PROMPT.into(),
        negative: vec!["text".into(), "watermark".into()],
        width: 768,
        height: 768,
        transparent: false,
        quality: None,
        refs: vec![],
        edit: None,
        idempotency_key: Some(format!("comfy-test-{}", now_secs())),
        seed: Some(1),
    };
    let call = call_ctx(ctx);
    match p.generate(&req, &call) {
        Ok(o) => {
            let ext = match o.mime.as_str() {
                "image/jpeg" => "jpg",
                "image/webp" => "webp",
                _ => "png",
            };
            let name = format!("last-test.{ext}");
            let _ = std::fs::write(d.join(&name), &o.image);
            extra["picture"] = json!(name);
            extra["picture_bytes"] = json!(o.image.len());
            extra["notes"] = json!(o.notes);
            out(true, Value::Null, extra)
        }
        Err(e) => out(false, err_of(&e, false), extra),
    }
}

/// `comfy stop`: terminate every Pod this tool recorded and did not end. Only ids in this tool's own route file are touched.
pub fn stop(ctx: &Ctx<'_>) -> Value {
    let fail = |e: Value| json!({"schema": SCHEMA, "ok": false, "terminated": [], "failed": [], "billable_left": [], "error": e});
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let r = comfy_route::load(&d).unwrap_or_default();
    let local = r.route.as_deref() == Some("local");
    if r.remote.owned_pods.is_empty() {
        let message = if local {
            "no Pod of this tool is recorded. Nothing was stopped on the local route: ComfyUI runs on your computer and this tool never starts or stops it. `comfy cancel` cancels the picture that is being made."
        } else {
            "no Pod of this tool is recorded"
        };
        return json!({
            "schema": SCHEMA, "ok": true, "terminated": [], "failed": [], "billable_left": [],
            "verified_on_real_runpod": true, "message": message, "error": Value::Null,
        });
    }
    if let Err(e) = client_required(ctx) {
        return fail(e);
    }
    let pods = batch::terminate_owned(ctx, true).unwrap_or_else(|| json!({"terminated": [], "failed": [], "billable_left": r.remote.owned_pods}));
    let failed = pods["failed"].as_array().cloned().unwrap_or_default();
    let left = pods["billable_left"].as_array().cloned().unwrap_or_default();
    let message = format!("{} Pod(s) terminated. Pods still recorded as billable: {}", pods["terminated"].as_array().map_or(0, Vec::len), left.len());
    json!({
        "schema": SCHEMA,
        "ok": failed.is_empty(),
        "terminated": pods["terminated"],
        "failed": failed,
        "billable_left": left,
        "verified_on_real_runpod": true,
        "message": message,
        "error": failed.first().map(|f| err(f["code"].as_str().unwrap_or("error"), f["message"].as_str().unwrap_or(""))).unwrap_or(Value::Null),
    })
}

pub use manage::{cancel, progress, remove};

fn code_of(v: &Value) -> i32 {
    i32::from(v["ok"] != json!(true))
}

/// Run a `comfy` command. Returns the text to print and the exit code.
pub fn run(cmd: &ComfyCommand, json_out: bool, ctx: &Ctx<'_>) -> (String, i32) {
    // an unfinished removal is finished by the next command that is not a plain read
    let finished = match cmd {
        ComfyCommand::Variant(_) => None,
        ComfyCommand::Status | ComfyCommand::Progress | ComfyCommand::Remove => None,
        _ => manage::finish_pending_removal(ctx),
    };
    // a Pod this tool recorded and did not terminate is terminated first, unless a batch is running right now
    let recovered = match cmd {
        ComfyCommand::Status | ComfyCommand::Progress | ComfyCommand::Remove | ComfyCommand::Cancel | ComfyCommand::Stop => None,
        ComfyCommand::Variant(_) => None,
        ComfyCommand::Batch(batch::BatchCommand::Check(_)) => None,
        _ => batch::recover_pods(ctx),
    };
    // text mode says at once that a test has started, so a minute of silence is not mistaken for a hang
    if !json_out && matches!(cmd, ComfyCommand::Test) {
        println!("{}", test_start_line(ctx));
    }
    let (mut v, code) = match cmd {
        ComfyCommand::Status => (status(ctx), 0),
        ComfyCommand::Use(u) => match use_route(ctx, u) {
            Ok(v) => (v, 0),
            Err(e) => (json!({"schema": SCHEMA, "ok": false, "error": e}), 1),
        },
        ComfyCommand::Test => {
            let v = test(ctx);
            let c = code_of(&v);
            (v, c)
        }
        // always exit 0: idle is an answer, not a failure
        ComfyCommand::Progress => (progress(ctx), 0),
        ComfyCommand::Cancel => {
            let v = cancel(ctx);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Cap { usd } => match cap(ctx, *usd) {
            Ok(v) => (v, 0),
            Err(e) => (json!({"schema": SCHEMA, "ok": false, "error": e}), 1),
        },
        ComfyCommand::Stop => {
            let v = stop(ctx);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Remove => {
            let v = remove(ctx);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Batch(b) => {
            let v = batch::command(ctx, b);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Variant(c) => {
            let v = variant::command(ctx, c);
            let code = code_of(&v);
            (v, code)
        }
    };
    if let (Some(r), Some(obj)) = (recovered, v.as_object_mut()) {
        obj.insert("recovered_pods".into(), r);
    }
    if let (Some(f), Some(obj)) = (finished, v.as_object_mut()) {
        obj.insert("finished_removal".into(), f);
    }
    let text = if json_out { serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into()) } else { text(cmd, &v) };
    (text, code)
}

/// A short readable summary.
pub fn text(cmd: &ComfyCommand, v: &Value) -> String {
    let error = |v: &Value| match v["error"].as_object() {
        Some(e) => format!(
            "\nerror [{}]: {}\nnext: {}",
            e["code"].as_str().unwrap_or("?"),
            e["message"].as_str().unwrap_or(""),
            e["next_step"].as_str().unwrap_or("")
        ),
        None => String::new(),
    };
    match cmd {
        ComfyCommand::Batch(_) => batch::text(v),
        ComfyCommand::Variant(_) => variant::text(v),
        ComfyCommand::Status | ComfyCommand::Use(_) | ComfyCommand::Cap { .. } if v.get("local").is_some() => format!(
            "route: {} (template {})\nlocal: {}\nrunpod: {}",
            v["route"].as_str().unwrap_or("none"),
            v["template"].as_str().unwrap_or("?"),
            v["local"]["message"].as_str().unwrap_or(""),
            v["runpod"]["message"].as_str().unwrap_or("")
        ),
        ComfyCommand::Test if v["ok"] == json!(true) => {
            format!("test picture made in {} s ({}). It cost nothing: the compute is yours", v["seconds"], v["picture"].as_str().unwrap_or("?"))
        }
        ComfyCommand::Stop if v["ok"] == json!(true) => v["message"].as_str().unwrap_or("").to_string(),
        ComfyCommand::Progress | ComfyCommand::Cancel | ComfyCommand::Remove if v.get("error").is_none_or(Value::is_null) => manage::text(cmd, v),
        _ => format!("failed{}", error(v)),
    }
}

#[cfg(test)]
mod tests;
