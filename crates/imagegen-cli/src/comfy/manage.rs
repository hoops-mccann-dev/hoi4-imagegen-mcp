//! `comfy models`, `install`, `progress`, `cancel` and `remove`: what is on the RunPod network volume, and ending it.
//!
//! Ownership: `remove` and `cancel` act only on ids this tool created and recorded in its own route file (and on jobs in its
//! own job log). A foreign endpoint or volume on the same account is never listed for deletion, never reused and never
//! touched, whatever its name.

use super::*;
use imagegen_providers::comfy_route::{read_progress, NodeSpec, Removal, VolumeModel};
use imagegen_providers::comfyui::ModelNeed;
use imagegen_providers::runpod::VolumeDelete;
use imagegen_providers::startscript;

/// How many times `remove` asks RunPod to delete a volume that is under five minutes old, and the seconds between asks.
const VOLUME_RETRY_ATTEMPTS: u32 = 32;
const VOLUME_RETRY_WAIT: Duration = Duration::from_secs(15);

/// One model file a template needs.
struct Row {
    folder: String,
    file: String,
    bytes: Option<u64>,
    sha256: Option<String>,
    url: Option<String>,
    /// The worker image carries it.
    carried: bool,
    /// It is in the image or on the volume.
    present: bool,
}

fn rows(t: &ComfyTemplate, r: &RouteFile) -> Vec<Row> {
    let carried: &[(&str, &str)] = t.runpod_image.as_deref().and_then(runpod::image_models).unwrap_or(&[]);
    t.models
        .iter()
        .map(|m| {
            let in_image = carried.iter().any(|(f, n)| *f == m.folder && *n == m.file);
            let on_volume = r.remote.volume_models.iter().any(|v| v.present && v.folder == m.folder && v.file == m.file);
            Row {
                folder: m.folder.clone(),
                file: m.file.clone(),
                bytes: m.bytes,
                sha256: m.sha256.clone(),
                url: m.url.clone(),
                carried: in_image,
                present: in_image || on_volume,
            }
        })
        .collect()
}

/// The route file and its folder, when the route is RunPod. A local route refuses.
fn remote_route(ctx: &Ctx<'_>) -> Result<(PathBuf, RouteFile), Value> {
    let d = dir(ctx)?;
    let r = comfy_route::load(&d).map_err(|e| err("bad_route", e))?;
    match r.route.as_deref() {
        Some("remote") => Ok((d, r)),
        Some("local") => Err(err(
            "local_install_not_offered",
            "this tool installs models only on RunPod. The route is local, and a local ComfyUI gets its models from its own models folder",
        )),
        _ => Err(err("no_route", "no ComfyUI route is chosen. Run `hoi4-imagegen comfy use remote` first")),
    }
}

/// Bytes the volume must hold: every model recorded on it, and every volume-bound model of the template.
fn volume_bytes(r: &RouteFile, rows: &[Row]) -> (u64, bool) {
    let mut seen: Vec<(String, String)> = Vec::new();
    let (mut total, mut known) = (0u64, true);
    for m in &r.remote.volume_models {
        seen.push((m.folder.clone(), m.file.clone()));
        match m.bytes {
            Some(b) => total += b,
            None => known = false,
        }
    }
    for x in rows.iter().filter(|x| !x.carried) {
        if seen.iter().any(|(f, n)| f == &x.folder && n == &x.file) {
            continue;
        }
        match x.bytes {
            Some(b) => total += b,
            None => known = false,
        }
    }
    (total, known)
}

fn volume_needed(r: &RouteFile, rows: &[Row], nodes: usize) -> (u64, bool) {
    let (bytes, known) = volume_bytes(r, rows);
    let bound = rows.iter().any(|x| !x.carried) || !r.remote.volume_models.is_empty();
    if !bound && nodes == 0 {
        (0, true)
    } else {
        (runpod::volume_gb_for(bytes, nodes), known)
    }
}

/// `comfy models`: what the template needs and what is there. Makes no call.
pub fn models(ctx: &Ctx<'_>, template_arg: Option<&str>) -> Value {
    let fail = |e: Value| json!({"schema": SCHEMA, "ok": false, "models": [], "nodes": [], "error": e});
    let (_d, mut r) = match remote_route(ctx) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    if let Err(e) = check_template_name(template_arg) {
        return fail(e);
    }
    if template_arg.is_some() {
        r.template = template_arg.map(str::to_string);
    }
    let (t, _) = match template(ctx, &r) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    let rows = rows(&t, &r);
    let missing_bytes: u64 = rows.iter().filter(|x| !x.present).filter_map(|x| x.bytes).sum();
    let missing_known = rows.iter().filter(|x| !x.present).all(|x| x.bytes.is_some());
    let (gb, size_known) = volume_needed(&r, &rows, r.remote.nodes.len());
    let models: Vec<Value> = rows
        .iter()
        .map(|x| {
            json!({
                "folder": x.folder, "file": x.file, "bytes": x.bytes, "sha256": x.sha256,
                "source": if x.carried { json!("worker image") } else { json!(x.url) },
                "present": x.present,
            })
        })
        .collect();
    let nodes: Vec<Value> = r.remote.nodes.iter().map(|n| json!({"name": n.name, "repo": n.repo, "rev": n.commit, "present": n.present})).collect();
    json!({
        "schema": SCHEMA,
        "ok": true,
        "template": t.name,
        "route": "remote",
        "models": models,
        "nodes": nodes,
        "missing_bytes": missing_bytes,
        "missing_bytes_known": missing_known,
        "disk_free_bytes": null,
        "volume_gb_needed": gb,
        "volume_gb_known": size_known,
        "volume_usd_per_month": runpod::volume_usd_per_month(gb),
        "volume_usd_per_month_note": "at most: RunPod names 0.07 to 0.09 USD per GB and month for network volumes, and the dearer one is used here",
        "volume_id": r.remote.volume_id,
        "volume_gb": r.remote.volume_gb,
        "verified_on_real_runpod": false,
    })
}

/// `comfy install`: put the models the image lacks and the named nodes on the volume. See the module notes of
/// `imagegen_providers::startscript` for what runs on the worker.
pub fn install(ctx: &Ctx<'_>, template_arg: Option<&str>, node_args: &[String], yes_volume: bool) -> Value {
    let base = |ok: bool, error: Value| {
        json!({
            "schema": SCHEMA, "ok": ok, "installed": [], "skipped": [], "failed": [], "nodes_failed": [], "nodes_failed_known": false,
            "error": error, "verified_on_real_runpod": false,
        })
    };
    let fail = |e: Value, extra: Value| {
        let mut v = base(false, e);
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        v
    };
    let (d, mut r) = match remote_route(ctx) {
        Ok(x) => x,
        Err(e) => return fail(e, json!({})),
    };
    if let Err(e) = check_template_name(template_arg) {
        return fail(e, json!({}));
    }
    if template_arg.is_some() {
        r.template = template_arg.map(str::to_string);
    }
    let mut new_nodes: Vec<NodeSpec> = Vec::new();
    for a in node_args {
        match startscript::parse_node(a) {
            Ok(n) => {
                if new_nodes.iter().any(|o| o.name == n.name && (o.commit != n.commit || o.repo != n.repo)) {
                    return fail(err("bad_node", format!("the node '{}' is named twice with different repositories or commits", n.name)), json!({}));
                }
                if !new_nodes.iter().any(|o| o.name == n.name) {
                    new_nodes.push(n);
                }
            }
            Err(m) => return fail(err("bad_node", m), json!({})),
        }
    }
    let (t, _) = match template(ctx, &r) {
        Ok(x) => x,
        Err(e) => return fail(e, json!({})),
    };
    let Some(variant) = t.runpod_image.clone() else {
        return fail(
            err("endpoint_image_mismatch", format!("template '{}' names no worker-comfyui image, so it cannot run on RunPod", t.name)),
            json!({}),
        );
    };
    let rows = rows(&t, &r);
    let todo: Vec<&Row> = rows.iter().filter(|x| !x.present).collect();
    let unsourced: Vec<String> = todo.iter().filter(|x| x.url.is_none() || x.sha256.is_none()).map(|x| format!("{}/{}", x.folder, x.file)).collect();
    if !unsourced.is_empty() {
        return fail(
            err(
                "model_source_missing",
                format!("the worker image does not carry {}, and the workflow gives no url and sha256 for it", unsourced.join(", ")),
            ),
            json!({}),
        );
    }
    // the nodes the volume must hold: those already recorded, then the new ones
    let mut nodes = r.remote.nodes.clone();
    for n in new_nodes {
        match nodes.iter_mut().find(|e| e.name == n.name) {
            Some(e) if e.repo == n.repo && e.commit == n.commit => {}
            Some(e) => *e = n,
            None => nodes.push(n),
        }
    }
    let nodes_todo = nodes.iter().filter(|n| !n.present).count();
    let skipped: Vec<Value> = rows.iter().filter(|x| x.present).map(|x| json!({"kind": "model", "file": x.file})).collect();
    if todo.is_empty() && nodes_todo == 0 {
        let mut v = base(true, Value::Null);
        v["skipped"] = json!(skipped);
        v["message"] = json!("nothing to install: the worker image or the volume already holds every model of the template");
        return v;
    }
    if ctx.env.get(comfy_route::RUNPOD_KEY_ENV).is_none() {
        return fail(err("missing_key", "no RunPod API key"), json!({}));
    }
    // the volume is billed every month: it is created only with --yes-volume, and nothing is called before that is clear
    let (gb_needed, _) = volume_needed(&r, &rows, nodes.len());
    let usd = runpod::volume_usd_per_month(gb_needed.max(r.remote.volume_gb.unwrap_or(0)));
    if r.remote.volume_id.is_none() && !yes_volume {
        return fail(
            err(
                "volume_confirmation_needed",
                format!("this needs a RunPod network volume of {gb_needed} GB, which costs up to USD {usd} a month until `comfy remove`"),
            ),
            json!({"volume_gb_needed": gb_needed, "volume_usd_per_month": usd}),
        );
    }
    if let Some(have) = r.remote.volume_gb {
        if have < gb_needed {
            return fail(
                err(
                    "volume_too_small",
                    format!("the volume holds {have} GB and this needs {gb_needed} GB. Run `comfy remove` and install again, or install less"),
                ),
                json!({"volume_gb_needed": gb_needed, "volume_gb": have}),
            );
        }
    }
    if let Err(e) = comfy_route::save(&d, &r) {
        return fail(err("bad_route", e), json!({}));
    }
    // the endpoint must be ours and run this template's image
    let want_image = runpod::worker_image(&variant);
    let endpoint_ok = r.remote.endpoint_id.as_deref().is_some_and(|id| r.owns_endpoint(id)) && r.remote.image.as_deref() == Some(want_image.as_str());
    if !endpoint_ok {
        let s = setup(ctx);
        if s["endpoint_id"].is_null() {
            return fail(s["error"].clone(), json!({"setup": s}));
        }
        r = comfy_route::load(&d).unwrap_or(r);
    }
    let client = match client_required(ctx) {
        Ok(c) => c,
        Err(e) => return fail(e, json!({})),
    };
    // the ids on the account before this tool creates the volume (a no-op when setup already saved them)
    if let Err(e) = ensure_baseline(&client, &d) {
        return fail(err_of(&e, true), json!({}));
    }
    // wanted models and nodes, recorded before anything runs
    for x in &todo {
        let m = VolumeModel {
            folder: x.folder.clone(),
            file: x.file.clone(),
            bytes: x.bytes,
            sha256: x.sha256.clone().unwrap_or_default(),
            url: x.url.clone().unwrap_or_default(),
            present: false,
        };
        match r.remote.volume_models.iter_mut().find(|v| v.folder == m.folder && v.file == m.file) {
            Some(v) => *v = m,
            None => r.remote.volume_models.push(m),
        }
    }
    r.remote.nodes = nodes;
    let missing_bytes: u64 = todo.iter().filter_map(|x| x.bytes).sum();
    // the cap covers the worst case: the download and install time, the wait for a worker, and the run
    let queue = Duration::from_secs_f64(600.0 + runpod::install_worst_seconds(missing_bytes, nodes_todo));
    let run = Duration::from_millis(runpod::EXECUTION_TIMEOUT_MS);
    let probe = match provider_for(ctx, &d, &r, "remote") {
        Ok(p) => p.with_remote_waits(queue, run),
        Err(e) => return fail(e, json!({})),
    };
    let worst = probe.remote_target().and_then(|t| t.worst_case_usd());
    let cap_check = match (worst, probe.remote_target()) {
        (Some(w), Some(target)) => target.check_cap(w),
        _ => Err(ProviderError::unsupported("RunPod's price for this endpoint is not known, so the worst-case cost cannot be checked against the spend cap. Run `hoi4-imagegen comfy setup` to read it")
            .with_code("spend_cap_reached")),
    };
    if let Err(e) = cap_check {
        return fail(err_of(&e, true), json!({"worst_case_usd": worst}));
    }
    // the volume
    let mut volume_created = false;
    if r.remote.volume_id.is_none() {
        let created = (|| -> Result<(String, String), ProviderError> {
            let catalog = client.gpu_catalog()?;
            let centers = client.data_centers()?;
            let dc = runpod::choose_data_center(&centers, &catalog, &r.remote.pools).ok_or_else(|| {
                ProviderError::unsupported("RunPod lists no data center that offers network volumes").with_code("volume_unavailable")
            })?;
            let vol = client.create_volume("hoi4-imagegen-models", gb_needed, &dc)?;
            let id = vol["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
                ProviderError::new(
                    imagegen_providers::ErrorKind::MalformedResponse,
                    imagegen_core::error::RetryClass::Terminal,
                    "RunPod's volume answer has no id, so a volume named hoi4-imagegen-models may exist. Look for it in the RunPod console and delete it there",
                )
                .with_code("bad_output")
            })?;
            Ok((id.to_string(), dc))
        })();
        match created {
            Ok((id, dc)) => {
                // written down at once, before the endpoint is touched
                r.own_volume(&id);
                r.remote.volume_id = Some(id);
                r.remote.volume_gb = Some(gb_needed);
                r.remote.data_center = Some(dc);
                volume_created = true;
                if let Err(e) = comfy_route::save(&d, &r) {
                    return fail(err("bad_route", e), json!({}));
                }
            }
            Err(e) => return fail(err_of(&e, true), json!({})),
        }
    }
    // the endpoint mounts the volume and runs the start script
    let (models_env, nodes_env) = match (startscript::models_env(&r.remote.volume_models), startscript::nodes_env(&r.remote.nodes)) {
        (Ok(m), Ok(n)) => (m, n),
        (Err(e), _) | (_, Err(e)) => return fail(err("model_source_missing", e), json!({})),
    };
    let ep = r.remote.endpoint_id.clone().unwrap_or_default();
    if !r.owns_endpoint(&ep) {
        return fail(err("ownership_conflict", "the endpoint is not one this tool created"), json!({}));
    }
    let inst = runpod::EndpointInstall {
        volume_id: r.remote.volume_id.clone().unwrap_or_default(),
        data_center: r.remote.data_center.clone().unwrap_or_default(),
        models_env,
        nodes_env,
    };
    let mut body = runpod::install_fields(&inst);
    body["workers"] =
        json!({"min": 0, "max": runpod::MAX_WORKERS, "idleTimeout": runpod::IDLE_TIMEOUT_SECS, "initTimeout": runpod::INIT_TIMEOUT_SECS});
    if let Err(e) = client.update_endpoint(&ep, &body) {
        let _ = comfy_route::save(&d, &r);
        return fail(err_of(&e, true), json!({}));
    }
    if let Err(e) = comfy_route::save(&d, &r) {
        return fail(err("bad_route", e), json!({}));
    }
    // one worker start runs the script, under a job that cannot make a picture
    let p = match provider_for(ctx, &d, &r, "remote") {
        Ok(p) => p.with_remote_waits(queue, run).with_progress(ProgressWriter::new(&d, "install", "remote")),
        Err(e) => return fail(e, json!({})),
    };
    let checks: Vec<ModelNeed> = t.models.iter().filter(|m| todo.iter().any(|x| x.folder == m.folder && x.file == m.file)).cloned().collect();
    let stage = if todo.is_empty() { "node" } else { "download" };
    let volume = json!({"id": r.remote.volume_id, "gb": r.remote.volume_gb, "usd_per_month": r.remote.volume_gb.map(runpod::volume_usd_per_month), "created": volume_created});
    let w = match p.warm_up(&call_ctx(ctx), stage, &checks) {
        Ok(w) => w,
        Err(e) => return fail(err_of(&e, true), json!({"volume": volume})),
    };
    let seconds = (w.delay_ms.unwrap_or(0) + w.execution_ms.unwrap_or(0)) as f64 / 1000.0;
    let mut installed = Vec::new();
    let mut failed = Vec::new();
    for x in &todo {
        let by_script = w.failures.iter().find(|f| f.kind == "model" && f.name == x.file);
        let by_worker = w.missing_files.iter().find(|(file, _)| *file == x.file);
        match (by_script, by_worker) {
            (Some(f), _) => failed.push(json!({"kind": "model", "file": x.file, "code": f.code, "message": f.reason})),
            (None, Some((_, line))) => failed.push(json!({"kind": "model", "file": x.file, "code": "download_failed", "message": line})),
            (None, None) => {
                installed.push(json!({"kind": "model", "file": x.file, "bytes": x.bytes, "seconds": seconds}));
                if let Some(v) = r.remote.volume_models.iter_mut().find(|v| v.folder == x.folder && v.file == x.file) {
                    v.present = true;
                }
            }
        }
    }
    let nodes_failed: Vec<Value> =
        w.failures.iter().filter(|f| f.kind == "node").map(|f| json!({"name": f.name, "reason": format!("{}: {}", f.code, f.reason)})).collect();
    for n in r.remote.nodes.iter_mut() {
        n.present = !nodes_failed.iter().any(|f| f["name"] == json!(n.name));
        if !n.present {
            continue;
        }
        installed.push(json!({"kind": "node", "file": n.name, "bytes": null, "seconds": seconds, "verified": false}));
    }
    let _ = comfy_route::save(&d, &r);
    let ok = failed.is_empty() && nodes_failed.is_empty();
    let first_error = failed
        .first()
        .map(|f| err(f["code"].as_str().unwrap_or("download_failed"), f["message"].as_str().unwrap_or("")))
        .or_else(|| nodes_failed.first().map(|f| err("clone_failed", f["reason"].as_str().unwrap_or(""))))
        .unwrap_or(Value::Null);
    let mut v = base(ok, first_error);
    v["installed"] = json!(installed);
    v["skipped"] = json!(skipped);
    v["failed"] = json!(failed);
    v["nodes_failed"] = json!(nodes_failed);
    // the worker log lines are read only when RunPod's job output or error carries them: otherwise a failed node is unknown
    v["nodes_failed_known"] = json!(r.remote.nodes.is_empty() || !w.failures.is_empty());
    v["volume"] = volume;
    v["seconds"] = json!(seconds);
    v["cost_estimate"] =
        remote_cost(r.remote.price_per_hour_usd, w.delay_ms.unwrap_or(0) as f64 / 1000.0, w.execution_ms.unwrap_or(0) as f64 / 1000.0);
    v
}

/// `comfy progress`: what runs now. Reads one file, makes no network call, and the caller exits 0 whatever it says.
pub fn progress(ctx: &Ctx<'_>) -> Value {
    match dir(ctx) {
        Ok(d) => comfy_route::progress_json(read_progress(&d).as_ref()),
        Err(_) => json!({"schema": SCHEMA, "active": false}),
    }
}

/// `comfy cancel`: cancel what `progress` shows. A RunPod job is cancelled only when it is in this tool's own job log.
pub fn cancel(ctx: &Ctx<'_>) -> Value {
    let fail = |e: Value| json!({"schema": SCHEMA, "ok": false, "cancelled": null, "error": e});
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let rec = read_progress(&d);
    if comfy_route::progress_json(rec.as_ref())["active"] != json!(true) {
        return json!({"schema": SCHEMA, "ok": true, "cancelled": null, "message": "nothing is running"});
    }
    let Some(p) = rec else { return fail(err("not_cancellable", "no task is recorded")) };
    let Some(job) = p.job_id.clone() else {
        return fail(err("not_cancellable", "the task has not started a job yet. Try again in a moment"));
    };
    let r = comfy_route::load(&d).unwrap_or_default();
    if p.route == "remote" {
        let client = match client_required(ctx) {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let log = JobLog::in_dir(&d);
        let Some(open) = log.open().into_iter().find(|j| j.id == job) else {
            return fail(err("not_cancellable", "that job is not an open job of this tool"));
        };
        if let Err(e) = client.cancel(&open.endpoint, &open.id) {
            return fail(err_of(&e, true));
        }
        log.ended(&open.id, "cancelled");
    } else {
        let provider = match provider_for(ctx, &d, &r, "local") {
            Ok(p) => p.with_request_timeout(Duration::from_secs(10)),
            Err(e) => return fail(e),
        };
        if let Err(e) = provider.cancel_local_prompt(&job) {
            return fail(err_of(&e, false));
        }
    }
    ProgressWriter::new(&d, &p.task, &p.route).finish();
    json!({
        "schema": SCHEMA, "ok": true, "cancelled": p.task,
        "message": if p.task == "install" { "The job was cancelled. A model that was part way down stays on the volume as a partial file and resumes the next time a worker starts" } else { "The job was cancelled" },
    })
}

/// `comfy remove`: stop, then delete this tool's endpoints, then its volumes. Only ids recorded in the route file.
pub fn remove(ctx: &Ctx<'_>, keep_volume: bool) -> Value {
    remove_with(ctx, keep_volume, VOLUME_RETRY_ATTEMPTS)
}

/// Finish a removal that an earlier command left unfinished. One try at the volume, no waiting.
pub fn finish_pending_removal(ctx: &Ctx<'_>) -> Option<Value> {
    let d = dir(ctx).ok()?;
    let r = comfy_route::load(&d).ok()?;
    let marker = r.remote.removal.clone()?;
    ctx.env.get(comfy_route::RUNPOD_KEY_ENV)?;
    Some(remove_with(ctx, marker.keep_volume, 1))
}

fn remove_with(ctx: &Ctx<'_>, keep_volume: bool, attempts: u32) -> Value {
    let base = |ok: bool, removed_ep: Option<String>, removed_vol: Option<String>, left_running: u64, left: Vec<String>, error: Value| -> Value {
        json!({
            "schema": SCHEMA, "ok": ok, "removed": {"endpoint": removed_ep, "volume": removed_vol},
            "left_running": left_running, "billable_left": left, "error": error, "verified_on_real_runpod": false,
        })
    };
    let fail = |e: Value| base(false, None, None, 0, vec![], e);
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let mut r = match comfy_route::load(&d) {
        Ok(r) => r,
        Err(e) => return fail(err("bad_route", e)),
    };
    let log = JobLog::in_dir(&d);
    if r.remote.owned_endpoints.is_empty() && r.remote.owned_volumes.is_empty() && log.open().is_empty() {
        r.remote.removal = None;
        let _ = comfy_route::save(&d, &r);
        let mut v = base(true, None, None, 0, vec![], Value::Null);
        v["message"] = json!("nothing of this tool is recorded on RunPod");
        v["removal"] = Value::Null;
        v["billed_until_removed"] = json!(false);
        return v;
    }
    let client = match client_required(ctx) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    // the marker is written first, so a crash leaves a removal that the next command finishes
    r.remote.removal = Some(Removal { since: imagegen_core::hashing::rfc3339_utc(now_secs()), keep_volume });
    if let Err(e) = comfy_route::save(&d, &r) {
        return fail(err("bad_route", e));
    }
    let mut errors: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    // 1. stop: cancel the open jobs of this tool's own job log
    for j in log.open() {
        match client.cancel(&j.endpoint, &j.id) {
            Ok(()) => log.ended(&j.id, "stopped"),
            Err(e) => errors.push(err_of(&e, true)),
        }
    }
    // ids that were on the account before this tool created anything are never ours, whatever the route file says
    let baseline = comfy_route::load_baseline(&d);
    let foreign = |id: &str| baseline.as_ref().is_some_and(|b| b.has(id));
    for id in r.remote.owned_endpoints.clone() {
        if foreign(&id) {
            skipped.push(json!({"id": id, "code": "ownership_conflict"}));
            r.remote.owned_endpoints.retain(|x| x != &id);
        }
    }
    for id in r.remote.owned_volumes.clone() {
        if foreign(&id) {
            skipped.push(json!({"id": id, "code": "ownership_conflict"}));
            r.remote.owned_volumes.retain(|x| x != &id);
        }
    }
    // 2. the endpoints this tool created
    let (mut removed_ep, mut removed_vol): (Option<String>, Option<String>) = (None, None);
    let mut endpoint_failed = false;
    for id in r.remote.owned_endpoints.clone() {
        match client.delete_endpoint(&id) {
            Ok(()) => {
                r.remote.owned_endpoints.retain(|x| x != &id);
                if r.remote.endpoint_id.as_deref() == Some(id.as_str()) {
                    r.remote.endpoint_id = None;
                    r.remote.image = None;
                    r.remote.pools.clear();
                    r.remote.price_per_hour_usd = None;
                    r.remote.state = None;
                }
                removed_ep = Some(id);
                let _ = comfy_route::save(&d, &r);
            }
            Err(e) => {
                endpoint_failed = true;
                errors.push(err_of(&e, true));
            }
        }
    }
    // 3. the volumes this tool created, once no endpoint of ours mounts them. RunPod refuses (409) for five minutes.
    if !keep_volume && !endpoint_failed {
        for id in r.remote.owned_volumes.clone() {
            let mut tries = 0;
            loop {
                match client.delete_volume(&id) {
                    Ok(VolumeDelete::Gone) => {
                        r.remote.owned_volumes.retain(|x| x != &id);
                        if r.remote.volume_id.as_deref() == Some(id.as_str()) {
                            r.remote.volume_id = None;
                            r.remote.volume_gb = None;
                            r.remote.data_center = None;
                            r.remote.volume_models.clear();
                            r.remote.nodes.clear();
                        }
                        removed_vol = Some(id.clone());
                        let _ = comfy_route::save(&d, &r);
                        break;
                    }
                    Ok(VolumeDelete::TooYoung(_)) => {
                        tries += 1;
                        if tries >= attempts {
                            break;
                        }
                        ctx.sleeper.sleep(VOLUME_RETRY_WAIT);
                    }
                    Err(e) => {
                        errors.push(err_of(&e, true));
                        break;
                    }
                }
            }
        }
    }
    // 4. read the lists back: what of ours is still there
    let listed = client.list_endpoints().and_then(|e| client.list_volumes().map(|v| (ids_of(&e), ids_of(&v))));
    let (left_running, billable_left) = match listed {
        Ok((eps, vols)) => {
            // an id RunPod no longer lists is gone, whatever its delete answered
            r.remote.owned_endpoints.retain(|id| eps.contains(id));
            r.remote.owned_volumes.retain(|id| vols.contains(id));
            let mut running = 0;
            for id in &r.remote.owned_endpoints {
                if let Ok(h) = client.health(id) {
                    running += h.running;
                }
            }
            let left: Vec<String> = r.remote.owned_endpoints.iter().chain(r.remote.owned_volumes.iter()).cloned().collect();
            (running, left)
        }
        Err(e) => {
            errors.push(err_of(&e, true));
            (0, r.remote.owned_endpoints.iter().chain(r.remote.owned_volumes.iter()).cloned().collect())
        }
    };
    let volumes_left = !r.remote.owned_volumes.is_empty();
    let done = r.remote.owned_endpoints.is_empty() && (keep_volume || !volumes_left) && errors.is_empty();
    if done {
        r.remote.removal = None;
    }
    let _ = comfy_route::save(&d, &r);
    let pending = !done && !keep_volume && volumes_left && errors.is_empty();
    let error = if let Some(e) = errors.first() {
        e.clone()
    } else if pending {
        err(
            "removal_pending",
            "RunPod refuses to delete a network volume in its first five minutes. The volume is billed until it is gone, and the next `hoi4-imagegen comfy` command finishes the removal",
        )
    } else {
        Value::Null
    };
    let mut v = base(done, removed_ep, removed_vol, left_running, billable_left, error);
    v["removal"] = if r.remote.removal.is_some() { json!("pending") } else { Value::Null };
    v["billed_until_removed"] = json!(volumes_left);
    v["kept_volume"] = json!(keep_volume && volumes_left);
    v["skipped"] = json!(skipped);
    v
}

/// A short readable summary of the commands of this module.
pub fn text(cmd: &ComfyCommand, v: &Value) -> String {
    match cmd {
        ComfyCommand::Models { .. } => {
            let missing: Vec<&str> =
                v["models"].as_array().into_iter().flatten().filter(|m| m["present"] == json!(false)).filter_map(|m| m["file"].as_str()).collect();
            format!(
                "template {}: {} model file(s) missing{}. Volume needed: {} GB, up to USD {} a month",
                v["template"].as_str().unwrap_or("?"),
                missing.len(),
                if missing.is_empty() { String::new() } else { format!(" ({})", missing.join(", ")) },
                v["volume_gb_needed"],
                v["volume_usd_per_month"]
            )
        }
        ComfyCommand::Install { .. } => match v["message"].as_str() {
            Some(m) => m.to_string(),
            None => format!(
                "installed {} item(s) in {} s on RunPod. Volume {} ({} GB)",
                v["installed"].as_array().map_or(0, Vec::len),
                v["seconds"],
                v["volume"]["id"].as_str().unwrap_or("?"),
                v["volume"]["gb"]
            ),
        },
        ComfyCommand::Progress => {
            if v["active"] == json!(true) {
                format!("{}: {} ({} s)", v["task"].as_str().unwrap_or("?"), v["stage"].as_str().unwrap_or("?"), v["elapsed_seconds"])
            } else {
                "nothing is running".to_string()
            }
        }
        ComfyCommand::Cancel => match v["cancelled"].as_str() {
            Some(t) => format!("cancelled the {t}. {}", v["message"].as_str().unwrap_or("")),
            None => "nothing is running".to_string(),
        },
        ComfyCommand::Remove { .. } => match v["message"].as_str() {
            Some(m) => m.to_string(),
            None => format!(
                "removed endpoint {} and volume {}. Still billable: {}",
                v["removed"]["endpoint"].as_str().unwrap_or("none"),
                v["removed"]["volume"].as_str().unwrap_or("none"),
                v["billable_left"]
            ),
        },
        _ => String::new(),
    }
}
