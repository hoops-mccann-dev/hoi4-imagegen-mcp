//! `hoi4-imagegen comfy`: one ComfyUI experience for RunPod serverless, and for a ComfyUI server the user chose.
//!
//! RunPod is the route this tool sets up and manages. A local ComfyUI server is used only when the user picks it with
//! `comfy use local`: it is never looked for, and a RunPod failure never falls back to it. `comfy setup` makes the RunPod
//! endpoint, `comfy models` and `comfy install` put extra model files and pinned custom nodes on a network volume,
//! `comfy test` makes one small picture, `comfy progress` and `comfy cancel` follow and end what runs, `comfy status`
//! describes both routes, `comfy stop` cancels every RunPod job this tool started, `comfy remove` deletes what this tool
//! made on RunPod, and `comfy cap` sets the most USD RunPod jobs may cost in total. The JSON shapes are schema 1 (see
//! `docs/reference.md`, "ComfyUI for other programs"). Fields may be added under one schema, never removed or changed.
//!
//! The RunPod account may be shared with other programs. This tool acts only on ids it created and recorded in its own
//! route file at the moment of creation: never on a name, a prefix or "all".
//!
//! What may cost money: `comfy test`, `comfy install` and generations on the remote route run a paid job, and each is
//! refused with `spend_cap_reached` when its worst-case cost would pass the cap. A network volume costs money every
//! month, so `comfy install` creates one only with `--yes-volume`. `comfy setup` creates an endpoint that keeps no worker
//! running, and `comfy status`, `comfy models`, `comfy progress` and `comfy stop` make no paid call. The RunPod route is
//! built from RunPod's documentation and has been read from real RunPod only in part, so every object says
//! `verified_on_real_runpod: false`.

// ProviderError is large, as in imagegen-providers, which allows the same lint
#![allow(clippy::result_large_err)]

mod manage;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Subcommand;
use imagegen_core::config::{Config, EnvSource, ProviderConfig};
use imagegen_core::fsio::ProjectFs;
use imagegen_providers::comfy_route::{self, JobLog, ProgressWriter, RouteFile};
use imagegen_providers::comfyui::{ComfyProvider, ComfyTemplate};
use imagegen_providers::registry::comfy_for_route;
use imagegen_providers::runpod::{self, RunPodClient};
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
    /// Both routes as one object: the chosen route, the local server (only when chosen) and RunPod (key, endpoint,
    /// workers, volume, removal). Spends nothing.
    Status,
    /// Choose where ComfyUI runs, for every project of this user.
    #[command(subcommand)]
    Use(UseCommand),
    /// Create the RunPod serverless endpoint for the template: no worker kept running, idle workers stop after a few
    /// seconds. Reuses only an endpoint recorded in this tool's own route file. Starts no paid work.
    Setup,
    /// Make one small picture on the chosen route. On RunPod this is a paid job, and the answer shows its cost.
    Test,
    /// What the template needs and what is there. RunPod route only. Downloads nothing and spends nothing.
    Models {
        /// Bundled template: sdxl, sd3, flux1-schnell or flux1-dev.
        #[arg(long)]
        template: Option<String>,
    },
    /// Put the models the worker image lacks, and pinned custom nodes, on a RunPod network volume. RunPod route only.
    /// Creates the volume only with --yes-volume, because storage is billed every month until `comfy remove`.
    Install {
        /// Bundled template: sdxl, sd3, flux1-schnell or flux1-dev.
        #[arg(long)]
        template: Option<String>,
        /// A custom node as `<https repository>@<40-hex commit>`. Never a branch. It runs foreign code.
        #[arg(long = "node")]
        node: Vec<String>,
        /// Create the network volume (billed monthly) when there is none.
        #[arg(long)]
        yes_volume: bool,
    },
    /// What runs now (install, test or generate): stage and elapsed time. Reads a file, makes no network call, exits 0.
    Progress,
    /// Cancel what `progress` shows: the RunPod job or the local ComfyUI prompt.
    Cancel,
    /// Cancel every RunPod job this tool started that has not ended, and show the workers still up. On the local route
    /// it stops nothing.
    Stop,
    /// Delete what this tool made on RunPod: stop, then its endpoint, then its network volume. Only recorded ids.
    Remove {
        /// Keep the network volume and the models on it.
        #[arg(long)]
        keep_volume: bool,
    },
    /// Set the most USD this tool may spend on RunPod jobs in total (default 1.00). Saved in the route file.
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
    /// RunPod serverless, with the key from RUNPOD_API_KEY or HOI4 Agentic Setup.
    Remote {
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
        volumes: ids_of(&client.list_volumes()?),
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

fn remote_status(ctx: &Ctx<'_>, route: &RouteFile) -> Value {
    let key_present = ctx.env.get(comfy_route::RUNPOD_KEY_ENV).is_some();
    let r = &route.remote;
    let not_verified = "The RunPod route is built from RunPod's documentation and is not verified on real RunPod.";
    let (state, running, message): (&str, u64, String) = match (&r.endpoint_id, key_present) {
        (None, _) => match r.state.as_deref() {
            Some("creating") => ("creating", 0, "comfy setup is creating the endpoint".to_string()),
            Some("error") => ("error", 0, format!("the last comfy setup failed: {}", r.last_error.as_deref().unwrap_or("no reason recorded"))),
            _ if !key_present => ("none", 0, "no RunPod API key yet and no endpoint. Paste the key, then run comfy setup".to_string()),
            _ => ("none", 0, "no endpoint yet. Run comfy setup".to_string()),
        },
        (Some(_), false) => ("error", 0, "an endpoint is recorded but there is no RunPod API key".to_string()),
        (Some(ep), true) => match runpod_client(ctx) {
            Ok(Some(c)) => match c.with_timeout(Duration::from_secs(10)).health(ep) {
                Ok(h) if h.running + h.idle > 0 => {
                    ("ready", h.running, format!("{} worker(s) up, {} job(s) waiting", h.running + h.idle, h.in_queue))
                }
                Ok(h) => (
                    "idle",
                    0,
                    format!("no worker is up, so nothing is billed. The next job starts one (a cold start). {} job(s) waiting", h.in_queue),
                ),
                Err(e) => ("error", 0, format!("{} ({})", e.message, comfy_route::error_code(&e, true))),
            },
            Ok(None) => ("error", 0, "no RunPod API key".to_string()),
            Err(e) => ("error", 0, e["message"].as_str().unwrap_or("").to_string()),
        },
    };
    let spent = dir(ctx).map(|d| (JobLog::in_dir(&d).spent_usd() * 1_000_000.0).round() / 1_000_000.0).unwrap_or(0.0);
    let pending = r.removal.is_some();
    let volume_note = match (&r.volume_id, pending) {
        (_, true) => " A removal is unfinished and the network volume is billed until it is gone: the next comfy command finishes it.".to_string(),
        (Some(_), false) => " The network volume is billed every month until `comfy remove`.".to_string(),
        _ => String::new(),
    };
    json!({
        "provider": "runpod",
        "key_present": key_present,
        "endpoint_id": r.endpoint_id,
        "image": r.image,
        "state": state,
        "workers_running": running,
        "price_per_hour_usd": r.price_per_hour_usd,
        "spent_usd": spent,
        "cap_usd": comfy_route::spend_cap(route, ctx.env),
        "volume_id": r.volume_id,
        "volume_gb": r.volume_gb,
        "volume_usd_per_month": r.volume_gb.map(runpod::volume_usd_per_month),
        "data_center": r.data_center,
        "removal": if pending { json!("pending") } else { Value::Null },
        "billed_until_removed": !r.owned_volumes.is_empty(),
        "verified_on_real_runpod": false,
        "message": format!("{message}.{volume_note} {not_verified}"),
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
        "remote": remote_status(ctx, &r),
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

/// `comfy use local` and `comfy use remote`. Returns the status after the change.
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
        UseCommand::Remote { template } => {
            check_template_name(template.as_deref())?;
            r.route = Some("remote".into());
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

/// The install fields of the route's volume, when it has one: the endpoint made later must mount it too.
fn install_of(r: &RouteFile) -> Option<runpod::EndpointInstall> {
    let volume_id = r.remote.volume_id.clone()?;
    let models_env = imagegen_providers::startscript::models_env(&r.remote.volume_models).ok()?;
    let nodes_env = imagegen_providers::startscript::nodes_env(&r.remote.nodes).ok()?;
    Some(runpod::EndpointInstall { volume_id, data_center: r.remote.data_center.clone()?, models_env, nodes_env })
}

/// `comfy setup`: create the endpoint, or reuse the one recorded in the route file. Starts no paid work.
///
/// Ownership: the endpoint is reused only when its id is in this tool's own route file as created by this tool. Nothing on
/// the account is found or reused by its name. Every id created is written to the route file before anything else.
pub fn setup(ctx: &Ctx<'_>) -> Value {
    let fail = |e: Value| json!({"schema": SCHEMA, "ok": false, "verified_on_real_runpod": false, "error": e});
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let mut r = comfy_route::load(&d).unwrap_or_default();
    let (t, _) = match template(ctx, &r) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let client = match runpod_client(ctx) {
        Ok(Some(c)) => c,
        Ok(None) => return fail(err("missing_key", "no RunPod API key")),
        Err(e) => return fail(e),
    };
    let Some(variant) = t.runpod_image.clone() else {
        return fail(err("endpoint_image_mismatch", format!("template '{}' names no worker-comfyui image, so it cannot run on RunPod", t.name)));
    };
    let image = runpod::worker_image(&variant);
    r.remote.state = Some("creating".into());
    let _ = comfy_route::save(&d, &r);
    let result = setup_inner(&client, &d, &mut r, &t, &variant, &image);
    match result {
        Ok(v) => {
            let missing = match provider_for(ctx, &d, &r, "remote").map(|p| p.remote_missing_models()) {
                Ok(Ok(m)) => m,
                _ => vec![],
            };
            // models that need `comfy install` are not an error of the endpoint: they are listed
            let needs_install = missing.iter().any(|m| t.models.iter().any(|n| format!("{}/{}", n.folder, n.file) == *m && n.url.is_some()));
            json!({
                "schema": SCHEMA,
                "ok": missing.is_empty() || needs_install,
                "endpoint_id": v["endpoint_id"],
                "created": v["created"],
                "image": image,
                "template": t.name,
                "pools": v["pools"],
                "workers": v["workers"],
                "price_per_hour_usd": v["price"],
                "missing_models": missing,
                "verified_on_real_runpod": false,
                "message": "The endpoint keeps no worker running. A job starts one worker, and RunPod stops it a few seconds after the job ends. Setup starts no paid work.",
                "error": if missing.is_empty() || needs_install { Value::Null } else { err("endpoint_image_mismatch", "the endpoint's image lacks model files the template loads") },
            })
        }
        Err(e) => {
            let mut r2 = comfy_route::load(&d).unwrap_or(r);
            r2.remote.state = Some("error".into());
            r2.remote.last_error = Some(e.message.clone());
            let _ = comfy_route::save(&d, &r2);
            fail(err_of(&e, true))
        }
    }
}

fn setup_inner(client: &RunPodClient, d: &Path, r: &mut RouteFile, t: &ComfyTemplate, variant: &str, image: &str) -> Result<Value, ProviderError> {
    // each call below names the API key scope it needs when RunPod refuses it
    let catalog = client.gpu_catalog()?;
    let list = client.list_endpoints()?;
    // the ids on the account before this tool creates anything
    ensure_baseline(client, d)?;
    // reuse: only an id of our own route file, still on the account, with the image this template needs
    let mine = r.remote.endpoint_id.clone().filter(|id| r.owns_endpoint(id));
    let present: Vec<String> = ids_of(&list);
    // an owned id RunPod no longer lists is gone: forget it
    r.remote.owned_endpoints.retain(|id| present.contains(id));
    let existing = mine.and_then(|id| list.iter().find(|e| e["id"].as_str() == Some(id.as_str()) && e["image"].as_str() == Some(image)).cloned());
    let (endpoint, created) = match existing {
        Some(e) => {
            let id = e["id"].as_str().unwrap_or_default().to_string();
            let min = e.pointer("/workers/min").and_then(Value::as_u64).unwrap_or(0);
            let idle = e.pointer("/workers/idleTimeout").and_then(Value::as_u64).unwrap_or(0);
            let max = e.pointer("/workers/max").and_then(Value::as_u64).unwrap_or(0);
            if min != 0 || idle > runpod::IDLE_TIMEOUT_SECS || max == 0 || max > runpod::MAX_WORKERS {
                // nothing paid may keep running, and the endpoint must be able to start one worker
                let body = json!({"workers": {"min": 0, "max": runpod::MAX_WORKERS, "idleTimeout": runpod::IDLE_TIMEOUT_SECS}});
                (client.update_endpoint(&id, &body)?, false)
            } else {
                (e, false)
            }
        }
        None => {
            let (pools, _) = runpod::choose_pools(&catalog, t.min_vram_gb.unwrap_or(24));
            if pools.is_empty() {
                return Err(ProviderError::unsupported(format!(
                    "RunPod's catalogue lists no serverless GPU pool with {} GB or more and a price",
                    t.min_vram_gb.unwrap_or(24)
                ))
                .with_code("runpod_rejected"));
            }
            let install = install_of(r);
            let created = client.create_endpoint(&runpod::endpoint_body(variant, &pools, install.as_ref()))?;
            // the id is written down before anything else happens, so a later failure cannot leave it unrecorded
            let id = created["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                ProviderError::new(
                    imagegen_providers::ErrorKind::MalformedResponse,
                    imagegen_core::error::RetryClass::Terminal,
                    format!("RunPod's endpoint answer has no id, so an endpoint named {}{variant} may exist. Look for it in the RunPod console and delete it there", runpod::ENDPOINT_PREFIX),
                )
                .with_code("bad_output")
            })?;
            r.own_endpoint(id);
            r.remote.endpoint_id = Some(id.to_string());
            r.remote.image = Some(image.to_string());
            comfy_route::save(d, r).map_err(|e| ProviderError::unsupported(e).with_code("bad_route"))?;
            (created, true)
        }
    };
    let id = endpoint["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
        ProviderError::new(
            imagegen_providers::ErrorKind::MalformedResponse,
            imagegen_core::error::RetryClass::Terminal,
            "RunPod's endpoint answer has no id",
        )
        .with_code("bad_output")
    })?;
    let pools: Vec<String> =
        endpoint.pointer("/gpu/pools").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    // the dearest pool the endpoint may use bounds the price, from RunPod's own catalogue
    let price = catalog
        .iter()
        .filter(|g| pools.contains(&g.pool))
        .filter_map(|g| g.serverless_usd_per_hour)
        .fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p))));
    r.remote.endpoint_id = Some(id.to_string());
    r.remote.image = Some(image.to_string());
    r.remote.pools.clone_from(&pools);
    r.remote.price_per_hour_usd = price;
    r.remote.price_checked_at = Some(imagegen_core::hashing::rfc3339_utc(now_secs()));
    r.remote.state = Some("ready".into());
    r.remote.last_error = None;
    comfy_route::save(d, r).map_err(|e| ProviderError::unsupported(e).with_code("bad_route"))?;
    Ok(json!({
        "endpoint_id": id,
        "created": created,
        "pools": pools,
        "price": price,
        "workers": {
            "min": endpoint.pointer("/workers/min").cloned().unwrap_or(json!(0)),
            "max": endpoint.pointer("/workers/max").cloned().unwrap_or(json!(runpod::MAX_WORKERS)),
            "idle_timeout_secs": endpoint.pointer("/workers/idleTimeout").cloned().unwrap_or(json!(runpod::IDLE_TIMEOUT_SECS)),
        },
    }))
}

/// The cost figures of a finished RunPod job, from its two times and the endpoint's price.
fn remote_cost(price: Option<f64>, wait: f64, run: f64) -> Value {
    let usd = |secs: f64| price.map(|p| (p * secs / 3600.0 * 1_000_000.0).round() / 1_000_000.0);
    json!({
        "usd_low": usd(run),
        "usd_high": usd(run + wait),
        "seconds_waiting": wait,
        "seconds_running": run,
        "price_per_hour_usd": price,
        "basis": "RunPod bills worker seconds at its published price for the endpoint's GPU pool (read from RunPod's catalogue by comfy setup). The low figure counts the run only, the high one adds the wait, which holds a cold start. The bill on RunPod is the real cost",
    })
}

/// The line `comfy test` prints in text mode before it starts, so a minute of silence is not mistaken for a hang.
pub fn test_start_line(ctx: &Ctx<'_>) -> String {
    let route = dir(ctx).ok().and_then(|d| comfy_route::load(&d).ok()).and_then(|r| r.route);
    match route.as_deref() {
        Some("remote") => "Making a test picture on RunPod. A first start can take a minute or two and costs a few cents. `hoi4-imagegen comfy progress` shows where it is.".to_string(),
        Some("local") => "Making a test picture on your local ComfyUI server. `hoi4-imagegen comfy progress` shows where it is.".to_string(),
        _ => "Making a test picture.".to_string(),
    }
}

/// `comfy test`: one small picture on the chosen route.
pub fn test(ctx: &Ctx<'_>) -> Value {
    let started = Instant::now();
    let out = |route: &str, ok: bool, cost: Value, error: Value, extra: Value| {
        let mut v = json!({
            "schema": SCHEMA,
            "ok": ok,
            "route": route,
            "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            "cost_estimate": cost,
            "verified_on_real_runpod": false,
            "error": error,
        });
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        v
    };
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return out("none", false, Value::Null, e, json!({})),
    };
    let mut r = match comfy_route::load(&d) {
        Ok(r) => r,
        Err(e) => return out("none", false, Value::Null, err("bad_route", e), json!({})),
    };
    let route = match r.route.clone() {
        Some(x) => x,
        None => return out("none", false, Value::Null, err("no_route", "no ComfyUI route is chosen"), json!({})),
    };
    let remote = route == "remote";
    let mut extra = json!({});
    if remote {
        if ctx.env.get(comfy_route::RUNPOD_KEY_ENV).is_none() {
            return out(&route, false, Value::Null, err("missing_key", "no RunPod API key"), extra);
        }
        if r.remote.endpoint_id.is_none() {
            // the test may set the endpoint up first: that starts no paid work
            let s = setup(ctx);
            if s["endpoint_id"].is_null() {
                return out(&route, false, Value::Null, s["error"].clone(), json!({"setup": s}));
            }
            extra["setup"] = s;
            r = comfy_route::load(&d).unwrap_or(r);
        }
    }
    let p = match provider_for(ctx, &d, &r, &route) {
        Ok(p) => p.with_progress(ProgressWriter::new(&d, "test", &route)),
        Err(e) => return out(&route, false, Value::Null, e, extra),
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
    let price = p.remote_target().and_then(|t| t.price_per_hour_usd);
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
            let cost = if remote {
                let wait = o.usage.as_ref().and_then(|u| u["delay_ms"].as_u64()).unwrap_or(0) as f64 / 1000.0;
                let run = o.usage.as_ref().and_then(|u| u["execution_ms"].as_u64()).unwrap_or(0) as f64 / 1000.0;
                remote_cost(price, wait, run)
            } else {
                json!({"usd_low": 0.0, "usd_high": 0.0, "basis": "local compute: no provider fee"})
            };
            out(&route, true, cost, Value::Null, extra)
        }
        Err(e) => {
            let cost = if remote {
                json!({"usd_low": null, "usd_high": null, "price_per_hour_usd": price, "basis": "the test did not finish. RunPod bills any worker time a started job used at its published price. A started job is cancelled, so nothing more runs"})
            } else {
                Value::Null
            };
            out(&route, false, cost, err_of(&e, remote), extra)
        }
    }
}

/// `comfy stop`: cancel every open RunPod job this tool started. Only jobs in this tool's own job log are touched.
pub fn stop(ctx: &Ctx<'_>) -> Value {
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return json!({"schema": SCHEMA, "ok": false, "cancelled": [], "failed": [], "workers_running": 0, "error": e}),
    };
    let r = comfy_route::load(&d).unwrap_or_default();
    let local = r.route.as_deref() == Some("local");
    let log = JobLog::in_dir(&d);
    let open = log.open();
    let client = match runpod_client(ctx) {
        Ok(c) => c,
        Err(e) => return json!({"schema": SCHEMA, "ok": false, "cancelled": [], "failed": [], "workers_running": 0, "error": e}),
    };
    let local_note = "Nothing was stopped on the local route: ComfyUI runs on your computer and this tool never starts or stops it. `comfy cancel` cancels the picture that is being made.";
    let Some(client) = client else {
        let ok = open.is_empty();
        let message = match (ok, local) {
            (true, true) => local_note,
            (true, false) => "no RunPod job of this tool is open",
            _ => "jobs are open but there is no RunPod API key to cancel them",
        };
        return json!({
            "schema": SCHEMA, "ok": ok, "cancelled": [], "failed": open.iter().map(|j| json!({"id": j.id, "code": "missing_key"})).collect::<Vec<_>>(),
            "workers_running": 0, "verified_on_real_runpod": false,
            "message": message,
            "error": if ok { Value::Null } else { err("missing_key", "no RunPod API key") },
        });
    };
    let mut cancelled = Vec::new();
    let mut failed = Vec::new();
    let mut endpoints: Vec<String> = r.remote.endpoint_id.iter().filter(|id| r.owns_endpoint(id)).cloned().collect();
    for j in &open {
        if !endpoints.contains(&j.endpoint) {
            endpoints.push(j.endpoint.clone());
        }
        match client.cancel(&j.endpoint, &j.id) {
            Ok(()) => {
                log.ended(&j.id, "stopped");
                cancelled.push(json!(j.id));
            }
            Err(e) => failed.push(json!({"id": j.id, "code": comfy_route::error_code(&e, true), "message": e.message})),
        }
    }
    let mut running = 0;
    let mut waiting = 0;
    for ep in &endpoints {
        if let Ok(h) = client.health(ep) {
            running += h.running;
            waiting += h.in_queue;
        }
    }
    let message = if local && cancelled.is_empty() && failed.is_empty() {
        local_note.to_string()
    } else {
        format!(
            "{} job(s) cancelled. The endpoint keeps no worker running, and RunPod stops a worker {} s after its last job. Jobs waiting on the endpoint that this tool did not start are left alone",
            cancelled.len(),
            runpod::IDLE_TIMEOUT_SECS
        )
    };
    json!({
        "schema": SCHEMA,
        "ok": failed.is_empty(),
        "cancelled": cancelled,
        "failed": failed,
        "workers_running": running,
        "jobs_waiting": waiting,
        "verified_on_real_runpod": false,
        "message": message,
        "error": failed.first().map(|f| err(f["code"].as_str().unwrap_or("error"), f["message"].as_str().unwrap_or(""))).unwrap_or(Value::Null),
    })
}

pub use manage::{cancel, install, models, progress, remove};

fn code_of(v: &Value) -> i32 {
    i32::from(v["ok"] != json!(true))
}

/// Run a `comfy` command. Returns the text to print and the exit code.
pub fn run(cmd: &ComfyCommand, json_out: bool, ctx: &Ctx<'_>) -> (String, i32) {
    // an unfinished removal is finished by the next command that is not a plain read
    let finished = match cmd {
        ComfyCommand::Status | ComfyCommand::Progress | ComfyCommand::Remove { .. } | ComfyCommand::Models { .. } => None,
        _ => manage::finish_pending_removal(ctx),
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
        ComfyCommand::Setup => {
            let v = setup(ctx);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Test => {
            let v = test(ctx);
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Models { template } => {
            let v = models(ctx, template.as_deref());
            let c = code_of(&v);
            (v, c)
        }
        ComfyCommand::Install { template, node, yes_volume } => {
            let v = install(ctx, template.as_deref(), node, *yes_volume);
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
        ComfyCommand::Remove { keep_volume } => {
            let v = remove(ctx, *keep_volume);
            let c = code_of(&v);
            (v, c)
        }
    };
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
        ComfyCommand::Status | ComfyCommand::Use(_) | ComfyCommand::Cap { .. } if v.get("local").is_some() => format!(
            "route: {} (template {})\nlocal: {}\nremote: {}",
            v["route"].as_str().unwrap_or("none"),
            v["template"].as_str().unwrap_or("?"),
            v["local"]["message"].as_str().unwrap_or(""),
            v["remote"]["message"].as_str().unwrap_or("")
        ),
        ComfyCommand::Setup if v["ok"] == json!(true) => format!(
            "RunPod endpoint {} ({}), image {}, pools {}. {}",
            v["endpoint_id"].as_str().unwrap_or("?"),
            if v["created"] == json!(true) { "created" } else { "reused" },
            v["image"].as_str().unwrap_or("?"),
            v["pools"],
            v["message"].as_str().unwrap_or("")
        ),
        ComfyCommand::Test if v["ok"] == json!(true) => format!(
            "test picture made on the {} route in {} s ({}). Cost: {}",
            v["route"].as_str().unwrap_or("?"),
            v["seconds"],
            v["picture"].as_str().unwrap_or("?"),
            match v["cost_estimate"]["usd_high"].as_f64() {
                Some(h) => format!("USD {} to {}", v["cost_estimate"]["usd_low"], h),
                None => "unknown until comfy setup reads RunPod's price".into(),
            }
        ),
        ComfyCommand::Stop if v["ok"] == json!(true) => v["message"].as_str().unwrap_or("").to_string(),
        ComfyCommand::Models { .. } | ComfyCommand::Install { .. } | ComfyCommand::Progress | ComfyCommand::Cancel | ComfyCommand::Remove { .. }
            if v.get("error").is_none_or(Value::is_null) =>
        {
            manage::text(cmd, v)
        }
        _ => format!("failed{}", error(v)),
    }
}

#[cfg(test)]
mod tests;
