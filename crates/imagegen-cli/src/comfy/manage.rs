//! `comfy progress`, `cancel` and `remove`: what runs now, and ending it.
//!
//! Ownership: `remove` and `cancel` act only on ids this tool created and recorded in its own route file (and on jobs in its
//! own job log). A foreign endpoint, pod or volume on the same account is never listed for deletion, never reused and never
//! touched, whatever its name. The removal works on bare ids, so an endpoint id and a pod id are treated the same way.

use super::*;
use imagegen_providers::comfy_route::{read_progress, Removal};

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
    if p.task == "batch" {
        return batch::cancel_pod(ctx, &d, &job);
    }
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
        "message": "The job was cancelled",
    })
}

/// `comfy remove`: stop, then delete what this tool created. Only ids recorded in the route file.
pub fn remove(ctx: &Ctx<'_>) -> Value {
    remove_with(ctx)
}

/// Finish a removal that an earlier command left unfinished.
pub fn finish_pending_removal(ctx: &Ctx<'_>) -> Option<Value> {
    let d = dir(ctx).ok()?;
    let r = comfy_route::load(&d).ok()?;
    r.remote.removal.as_ref()?;
    ctx.env.get(comfy_route::RUNPOD_KEY_ENV)?;
    Some(remove_with(ctx))
}

/// Delete each id of `ids` with `delete`, never an id the baseline lists, and report what is gone and what failed. The ids
/// are bare ids: the same code deletes an endpoint, and later a pod, because only the call differs.
fn delete_owned(
    ids: Vec<String>,
    foreign: &dyn Fn(&str) -> bool,
    delete: &dyn Fn(&str) -> Result<(), ProviderError>,
) -> (Vec<String>, Vec<Value>, Vec<Value>) {
    let (mut gone, mut skipped, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    for id in ids {
        if foreign(&id) {
            skipped.push(json!({"id": id, "code": "ownership_conflict"}));
            continue;
        }
        match delete(&id) {
            Ok(()) => gone.push(id),
            Err(e) => errors.push(err_of(&e, true)),
        }
    }
    (gone, skipped, errors)
}

fn remove_with(ctx: &Ctx<'_>) -> Value {
    let base = |ok: bool, removed_ep: Option<String>, left_running: u64, left: Vec<String>, error: Value| -> Value {
        json!({
            "schema": SCHEMA, "ok": ok, "removed": {"endpoint": removed_ep},
            "left_running": left_running, "billable_left": left, "error": error, "verified_on_real_runpod": false,
        })
    };
    let fail = |e: Value| base(false, None, 0, vec![], e);
    let d = match dir(ctx) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    let mut r = match comfy_route::load(&d) {
        Ok(r) => r,
        Err(e) => return fail(err("bad_route", e)),
    };
    let log = JobLog::in_dir(&d);
    if r.remote.owned_endpoints.is_empty() && r.remote.owned_pods.is_empty() && log.open().is_empty() {
        r.remote.removal = None;
        let _ = comfy_route::save(&d, &r);
        let mut v = base(true, None, 0, vec![], Value::Null);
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
    r.remote.removal = Some(Removal { since: imagegen_core::hashing::rfc3339_utc(now_secs()) });
    if let Err(e) = comfy_route::save(&d, &r) {
        return fail(err("bad_route", e));
    }
    let mut errors: Vec<Value> = Vec::new();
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
    // 2. the endpoints this tool created
    let (gone, skipped, errs) = delete_owned(r.remote.owned_endpoints.clone(), &foreign, &|id| client.delete_endpoint(id));
    errors.extend(errs);
    for s in &skipped {
        if let Some(id) = s["id"].as_str() {
            r.remote.owned_endpoints.retain(|x| x != id);
        }
    }
    // the Pods this tool created, with the same check
    let (_, pod_skipped, pod_errors) = delete_owned(r.remote.owned_pods.clone(), &foreign, &|id| client.delete_pod(id));
    errors.extend(pod_errors);
    for s in &pod_skipped {
        if let Some(id) = s["id"].as_str() {
            r.remote.owned_pods.retain(|x| x != id);
        }
    }
    if !r.remote.owned_pods.is_empty() {
        match client.list_pods() {
            Ok(list) => {
                let on_account = ids_of(&list);
                r.remote.owned_pods.retain(|id| on_account.contains(id));
            }
            Err(e) => errors.push(err_of(&e, true)),
        }
    }
    let _ = comfy_route::save(&d, &r);
    // 3. read the list back: what of ours is still there. Only an id that RunPod no longer lists counts as gone
    let mut removed_ep = None;
    let (left_running, billable_left) = match client.list_endpoints() {
        Ok(list) => {
            let on_account = ids_of(&list);
            r.remote.owned_endpoints.retain(|id| on_account.contains(id));
            for id in gone.iter().filter(|id| !on_account.contains(*id)) {
                if r.remote.endpoint_id.as_deref() == Some(id.as_str()) {
                    r.remote.endpoint_id = None;
                    r.remote.image = None;
                    r.remote.pools.clear();
                    r.remote.price_per_hour_usd = None;
                    r.remote.state = None;
                }
                removed_ep = Some(id.clone());
            }
            let mut running = 0;
            for id in &r.remote.owned_endpoints {
                if let Ok(h) = client.health(id) {
                    running += h.running;
                }
            }
            (running, r.remote.owned_endpoints.iter().chain(r.remote.owned_pods.iter()).cloned().collect::<Vec<_>>())
        }
        Err(e) => {
            errors.push(err_of(&e, true));
            (0, r.remote.owned_endpoints.iter().chain(r.remote.owned_pods.iter()).cloned().collect())
        }
    };
    let done = billable_left.is_empty() && errors.is_empty();
    if done {
        r.remote.removal = None;
    }
    let _ = comfy_route::save(&d, &r);
    let error = if let Some(e) = errors.first() {
        e.clone()
    } else if !done {
        err("removal_pending", "RunPod still lists something this tool made. The next `hoi4-imagegen comfy` command finishes the removal")
    } else {
        Value::Null
    };
    let mut v = base(done, removed_ep, left_running, billable_left, error);
    v["removal"] = if r.remote.removal.is_some() { json!("pending") } else { Value::Null };
    v["billed_until_removed"] = json!(!r.remote.owned_pods.is_empty());
    v["skipped"] = json!(skipped);
    v
}

/// A short readable summary of the commands of this module.
pub fn text(cmd: &ComfyCommand, v: &Value) -> String {
    match cmd {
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
        ComfyCommand::Remove => match v["message"].as_str() {
            Some(m) => m.to_string(),
            None => format!(
                "removed endpoint {}. Still on RunPod from this tool: {}",
                v["removed"]["endpoint"].as_str().unwrap_or("none"),
                v["billable_left"]
            ),
        },
        _ => String::new(),
    }
}
