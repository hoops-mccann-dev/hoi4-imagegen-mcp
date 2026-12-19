//! Tests of ownership on a shared RunPod account, the account baseline, the key scopes, progress, cancel and remove.
//!
//! Every RunPod answer here is SYNTHETIC, written from RunPod's documentation, except the read-only answers marked
//! "recorded, 17 Dec" in `the_recorded_answers_of_17_dec_are_read`. Nothing reaches a network.

use super::*;

/// The three list answers RunPod gives for the account: endpoints as given, templates and pods empty.
fn lists(rig: &Rig, endpoints: &[Value]) {
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", endpoints));
    other_lists(rig);
}

fn other_lists(rig: &Rig) {
    rig.fixture.respond(Method::Get, "$/v2/templates", 200, &[], page("templates", &[]));
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], page("pods", &[]));
}

fn page(name: &str, items: &[Value]) -> String {
    json!({name: items, "pagination": {"nextCursor": null, "hasNextPage": false}}).to_string()
}

/// An endpoint of somebody else that carries our name prefix and image.
fn foreign_endpoint() -> Value {
    json!({"id": "foreign-ep", "name": "hoi4-imagegen-comfyui-sdxl", "image": "runpod/worker-comfyui:5.11.0-sdxl", "workers": {"min": 1, "max": 3, "idleTimeout": 60}})
}

/// No request names a foreign id, and nothing written carries one.
fn untouched(rig: &Rig) {
    for r in rig.fixture.requests() {
        assert!(!r.url.contains("foreign-"), "a foreign id was used: {:?} {}", r.method, r.url);
        if r.method != Method::Get {
            assert!(!String::from_utf8_lossy(&r.body).contains("foreign-"), "a foreign id was written: {:?} {}", r.method, r.url);
        }
    }
}

fn ctx_with<'a>(rig: &'a Rig, sleeper: Arc<dyn Sleeper>) -> Ctx<'a> {
    Ctx { env: &rig.env, transport: rig.fixture.clone(), sleeper, project_root: rig.dir.path() }
}

/// Reads the progress file each time the code under test sleeps.
struct ProbeSleep {
    dir: PathBuf,
    seen: std::sync::Mutex<Vec<(String, String, Option<String>)>>,
}
impl Sleeper for ProbeSleep {
    fn simulated(&self) -> bool {
        true
    }
    fn sleep(&self, _d: Duration) {
        if let Some(p) = comfy_route::read_progress(&self.dir) {
            if p.active {
                self.seen.lock().unwrap().push((p.task, p.stage, p.job_id));
            }
        }
    }
}

/// An account baseline that holds the foreign endpoint, a template and a pod.
fn save_foreign_baseline(rig: &Rig) {
    let b = comfy_route::Baseline {
        saved_at: "2026-12-17T10:00:00Z".into(),
        endpoints: vec!["foreign-ep".into()],
        pods: vec!["foreign-pod".into()],
        ..Default::default()
    };
    comfy_route::save_baseline(rig.dir.path(), &b).unwrap();
}

/// A route file of release 1.0.0 that owns the endpoint, with the foreign ids in the baseline.
fn owned_route(rig: &Rig) {
    rig.legacy_route();
    save_foreign_baseline(rig);
}

#[test]
fn the_recorded_answers_of_17_dec_are_read() {
    // recorded, 17 Dec: read-only answers of RunPod's v2 API, reduced to the fields this tool reads
    let rig = Rig::new(true);
    for (route, array) in [("$/v2/serverless", "endpoints"), ("$/v2/templates", "templates"), ("$/v2/pods", "pods")] {
        rig.fixture.respond(Method::Get, route, 200, &[], format!(r#"{{"{array}":[],"pagination":{{"hasNextPage":false,"nextCursor":null}}}}"#));
    }
    let client = runpod_client(&rig.ctx()).unwrap().unwrap();
    assert!(client.list_endpoints().unwrap().is_empty());
    assert!(client.list_templates().unwrap().is_empty());
    assert!(client.list_pods().unwrap().is_empty());
}

#[test]
fn a_fresh_status_never_reports_local_while_a_server_answers() {
    let rig = Rig::new(false);
    // a ComfyUI server answers on the default address
    rig.fixture.respond(Method::Get, "/object_info/", 200, &[], "{}");
    rig.fixture.respond(Method::Get, "/system_stats", 200, &[], "{}");
    let v = status(&rig.ctx());
    assert_eq!(v["route"], "none");
    assert_eq!(v["local"]["reachable"], Value::Null);
    assert_eq!(v["local"]["models"], json!([]));
    assert!(v["local"]["message"].as_str().unwrap().contains("not checked"), "{v}");
    assert!(rig.urls().is_empty(), "no request at all: {:?}", rig.urls());
    // a route file of release 1.0.0 does not look at a local server either
    rig.legacy_route();
    let v = status(&rig.ctx());
    assert_eq!((v["route"].as_str(), v["local"]["reachable"].clone()), (Some("remote"), Value::Null));
    assert!(rig.urls().iter().all(|u| !u.contains("127.0.0.1")), "{:?}", rig.urls());
}

#[test]
fn the_baseline_follows_the_pages_of_each_list_and_is_never_replaced() {
    let rig = Rig::new(true);
    rig.fixture.respond(
        Method::Get,
        "$/v2/serverless",
        200,
        &[],
        r#"{"endpoints":[{"id":"a1"}],"pagination":{"nextCursor":"c1","hasNextPage":true}}"#,
    );
    rig.fixture.respond(
        Method::Get,
        "/v2/serverless?cursor=c1",
        200,
        &[],
        r#"{"endpoints":[{"id":"foreign-ep"}],"pagination":{"nextCursor":null,"hasNextPage":false}}"#,
    );
    other_lists(&rig);
    let client = runpod_client(&rig.ctx()).unwrap().unwrap();
    ensure_baseline(&client, rig.dir.path()).unwrap();
    let b = comfy_route::load_baseline(rig.dir.path()).unwrap();
    assert_eq!(b.endpoints, vec!["a1".to_string(), "foreign-ep".to_string()], "the second page is in the baseline");
    // a later save does not replace it: ids that appear later may be ours
    let later = comfy_route::Baseline { endpoints: vec![EP.into()], ..Default::default() };
    comfy_route::save_baseline(rig.dir.path(), &later).unwrap();
    assert_eq!(comfy_route::load_baseline(rig.dir.path()).unwrap().endpoints, b.endpoints);
}

#[test]
fn a_refused_call_names_the_key_scope_it_needs() {
    // the list of endpoints
    let rig = Rig::new(true);
    rig.fixture.respond(Method::Get, "$/v2/serverless", 403, &[], "{}");
    let client = runpod_client(&rig.ctx()).unwrap().unwrap();
    let e = ensure_baseline(&client, rig.dir.path()).unwrap_err();
    assert_eq!(e.code, Some("key_scope_missing"), "{e:?}");
    assert!(e.message.contains("serverless:read"), "{e:?}");
    // the list of pods
    let rig = Rig::new(true);
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[]));
    rig.fixture.respond(Method::Get, "$/v2/templates", 200, &[], page("templates", &[]));
    rig.fixture.respond(Method::Get, "$/v2/pods", 401, &[], "{}");
    let client = runpod_client(&rig.ctx()).unwrap().unwrap();
    let e = ensure_baseline(&client, rig.dir.path()).unwrap_err();
    assert_eq!(e.code, Some("key_scope_missing"), "{e:?}");
    assert!(e.message.contains("pods:read"), "{e:?}");
    assert_eq!(comfy_route::error_code(&e, true), "key_scope_missing");
    assert!(!e.message.contains(KEY));
    assert!(comfy_route::next_step("key_scope_missing").contains("pods"));
}

#[test]
fn stop_on_the_local_route_says_it_stops_nothing() {
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    let v = stop(&rig.ctx());
    assert_eq!(v["ok"], true);
    assert!(v["message"].as_str().unwrap().contains("Nothing was stopped on the local route"), "{v}");
    assert!(rig.urls().is_empty());
    let (t, code) = run(&ComfyCommand::Stop, false, &rig.ctx());
    assert_eq!(code, 0);
    assert!(t.contains("Nothing was stopped"), "{t}");
}

#[test]
fn remove_deletes_the_endpoint_of_release_1_0_0_once_and_says_so() {
    let rig = Rig::new(true);
    owned_route(&rig);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    lists(&rig, &[foreign_endpoint()]);
    let v = remove(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["removed"], json!({"endpoint": EP}));
    assert_eq!(v["billable_left"], json!([]));
    assert_eq!((v["removal"].clone(), v["billed_until_removed"].clone()), (Value::Null, json!(false)));
    let reqs = rig.fixture.requests();
    for d in reqs.iter().filter(|r| r.method == Method::Delete) {
        assert!(d.url.ends_with("/ep-synthetic-1"), "only our id is deleted: {}", d.url);
    }
    assert!(!reqs.iter().any(|r| r.url.contains("/cancel/") || r.url.contains("/health")), "no serverless job call is made");
    untouched(&rig);
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert!(saved.remote.owned_endpoints.is_empty());
    assert_eq!(saved.remote.removal, None);
    let (t, _) = run(&ComfyCommand::Remove, false, &rig.ctx());
    assert!(t.contains("nothing of this tool is recorded"), "a second remove deletes nothing: {t}");
    let again = rig.fixture.requests().into_iter().filter(|r| r.method == Method::Delete).count();
    assert_eq!(again, 1, "the endpoint is deleted once");
}

#[test]
fn an_unfinished_removal_shows_pending_until_the_next_command_finishes_it() {
    let rig = Rig::new(true);
    owned_route(&rig);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    // RunPod still lists the endpoint after the first delete, then no longer
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[json!({"id": EP})]));
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[]));
    let v = remove(&rig.ctx());
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "removal_pending", "{v}");
    assert_eq!(v["removal"], "pending");
    assert_eq!(v["billable_left"], json!([EP]));
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.removal.is_some(), "the marker is in the route file");
    let s = status(&rig.ctx());
    assert_eq!(s["runpod"]["removal"], "pending", "{s}");
    assert_eq!(s["runpod"]["legacy_serverless_endpoints"], json!([EP]), "the endpoint is not forgotten until RunPod stops listing it");
    // any later command that is not a plain read finishes it
    let (t, code) = run(&ComfyCommand::Cap { usd: 2.0 }, true, &rig.ctx());
    assert_eq!(code, 0);
    let out: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(out["finished_removal"]["ok"], true, "{out}");
    assert_eq!(out["finished_removal"]["removed"]["endpoint"], EP);
    let s = status(&rig.ctx());
    assert_eq!((s["runpod"]["removal"].clone(), s["runpod"]["legacy_serverless_endpoints"].clone()), (Value::Null, json!([])));
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.removal.is_none());
}

#[test]
fn a_failed_delete_leaves_the_id_owned_and_the_marker_set() {
    let rig = Rig::new(true);
    owned_route(&rig);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 500, &[], "{}");
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[json!({"id": EP})]));
    let v = remove(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["error"]["code"].clone()), (json!(false), json!("runpod_unavailable")), "{v}");
    assert_eq!(v["billable_left"], json!([EP]));
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!((saved.remote.owned_endpoints, saved.remote.removal.is_some()), (vec![EP.to_string()], true));
}

#[test]
fn an_owned_id_that_is_in_the_baseline_is_never_deleted() {
    let rig = Rig::new(true);
    owned_route(&rig);
    // a damaged route file claims the foreign endpoint as ours
    rig.route(|r| r.remote.owned_endpoints = vec!["foreign-ep".into()]);
    lists(&rig, &[foreign_endpoint()]);
    let v = remove(&rig.ctx());
    assert_eq!(v["skipped"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["skipped"].as_array().unwrap().iter().all(|s| s["code"] == "ownership_conflict"));
    assert!(rig.fixture.requests().iter().all(|r| r.method == Method::Get), "nothing was deleted or changed");
    untouched(&rig);
}

#[test]
fn remove_with_nothing_recorded_calls_nothing_and_remove_needs_the_key() {
    let rig = Rig::new(true);
    let v = remove(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["billable_left"].clone()), (json!(true), json!([])));
    assert!(rig.fixture.requests().is_empty());
    let rig = Rig::new(false);
    owned_route(&rig);
    let v = remove(&rig.ctx());
    assert_eq!(v["error"]["code"], "missing_key");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn a_pod_id_is_owned_and_guarded_like_an_endpoint_id() {
    let mut r = comfy_route::RouteFile::default();
    assert!(!r.owns_pod("pod-1") && !r.owns_pod(""));
    r.own_pod("pod-1");
    r.own_pod("pod-1");
    assert_eq!(r.remote.owned_pods, vec!["pod-1".to_string()], "recorded once");
    assert!(r.owns_pod("pod-1") && !r.owns_pod("pod-2") && !r.owns_endpoint("pod-1"));
    r.remote.owned_endpoints.push("ep-1".into());
    assert!(r.owns_endpoint("ep-1") && !r.owns_pod("ep-1"));
    let b = comfy_route::Baseline { pods: vec!["pod-2".into()], ..Default::default() };
    assert!(b.has("pod-2") && !b.has("pod-1"), "a pod of the account is foreign like any other id");
}

#[test]
fn progress_is_idle_by_default_always_exits_zero_and_has_null_steps_when_unknown() {
    let rig = Rig::new(false);
    let (t, code) = run(&ComfyCommand::Progress, true, &rig.ctx());
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(&t).unwrap(), json!({"schema": 1, "active": false}));
    let w = ProgressWriter::new(rig.dir.path(), "install", "local");
    w.stage("download");
    w.item(Some("iron_pact_xl.safetensors"));
    let (t, code) = run(&ComfyCommand::Progress, true, &rig.ctx());
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(
        (v["active"].clone(), v["task"].clone(), v["stage"].clone(), v["item"].clone()),
        (json!(true), json!("install"), json!("download"), json!("iron_pact_xl.safetensors"))
    );
    for key in ["done", "total", "percent"] {
        assert!(v.get(key).is_some() && v[key].is_null(), "{key} is null, never absent: {v}");
    }
    assert!(v["elapsed_seconds"].as_f64().is_some());
    w.counts(Some(3_200_000_000), Some(6_938_078_334));
    assert_eq!(progress(&rig.ctx())["percent"], 46.1);
    w.finish();
    assert_eq!(progress(&rig.ctx()), json!({"schema": 1, "active": false}));
    assert!(rig.fixture.requests().is_empty(), "progress makes no network call");
    // a record nobody has refreshed for minutes belongs to a dead process
    let mut p = comfy_route::read_progress(rig.dir.path()).unwrap();
    p.active = true;
    p.updated_secs -= comfy_route::PROGRESS_STALE_SECS + 5;
    std::fs::write(rig.dir.path().join("progress.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    assert_eq!(progress(&rig.ctx())["active"], false);
}

#[test]
fn progress_can_be_read_while_it_is_written() {
    let rig = Rig::new(false);
    let dir = rig.dir.path().to_path_buf();
    ProgressWriter::new(&dir, "install", "local").stage("download");
    let writer_dir = dir.clone();
    let writer = std::thread::spawn(move || {
        let w = ProgressWriter::new(&writer_dir, "install", "local");
        w.stage("download");
        for i in 0..300u64 {
            let name = format!("file-{i}");
            w.item(Some(name.as_str()));
            w.counts(Some(i), Some(1000));
        }
    });
    for _ in 0..300 {
        // a read that succeeds always holds a whole file
        if let Ok(bytes) = std::fs::read(dir.join("progress.json")) {
            assert!(serde_json::from_slice::<Value>(&bytes).is_ok(), "half a progress file was read");
        }
    }
    writer.join().unwrap();
    assert!(comfy_route::read_progress(&dir).is_some());
}

#[test]
fn a_test_shows_its_stages_and_ends_idle() {
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    for node in ["CLIPTextEncode", "EmptyLatentImage", "KSampler", "VAEDecode", "SaveImage"] {
        rig.fixture.respond(Method::Get, &format!("/object_info/{node}"), 200, &[], json!({node: {"input": {}}}).to_string());
    }
    rig.fixture.respond(
        Method::Get,
        "/object_info/CheckpointLoaderSimple",
        200,
        &[],
        object_info("CheckpointLoaderSimple", "ckpt_name", &["sd_xl_base_1.0.safetensors"], false),
    );
    rig.fixture.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"pid-1","node_errors":{}}"#);
    rig.fixture.respond(Method::Get, "$/history/pid-1", 200, &[], "{}");
    let done = json!({"pid-1": {"status": {"status_str": "success"}, "outputs": {"9": {"images": [{"filename": "a.png", "subfolder": "", "type": "output"}]}}}});
    rig.fixture.respond(Method::Get, "$/history/pid-1", 200, &[], done.to_string());
    rig.fixture.respond(Method::Get, "/view?filename=a.png", 200, &[], png());
    let probe = Arc::new(ProbeSleep { dir: rig.dir.path().to_path_buf(), seen: Default::default() });
    let v = test(&ctx_with(&rig, probe.clone()));
    assert_eq!(v["ok"], true, "{v}");
    let seen = probe.seen.lock().unwrap().clone();
    assert!(!seen.is_empty(), "the progress file was active while the job ran");
    for (task, stage, job) in &seen {
        assert_eq!(task, "test");
        assert!(["queued", "starting", "sampling", "decoding", "fetching"].contains(&stage.as_str()), "stage {stage}");
        assert_eq!(job.as_deref(), Some("pid-1"));
    }
    assert_eq!(progress(&rig.ctx())["active"], false, "the task is over");
    assert!(test_start_line(&rig.ctx()).contains("ComfyUI server") && test_start_line(&rig.ctx()).contains("comfy progress"));
}

#[test]
fn cancel_refuses_a_task_of_the_removed_serverless_route_and_a_job_nobody_started() {
    let rig = Rig::new(true);
    rig.legacy_route();
    let w = ProgressWriter::new(rig.dir.path(), "install", "remote");
    w.stage("download");
    w.job(Some(EP), "job-p");
    assert_eq!(progress(&rig.ctx())["cancellable"], true);
    let v = cancel(&rig.ctx());
    assert_eq!(v["error"]["code"], "not_cancellable", "{v}");
    assert!(rig.fixture.requests().is_empty(), "no serverless cancel is sent");
    // nothing runs
    ProgressWriter::new(rig.dir.path(), "install", "remote").finish();
    let v = cancel(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["cancelled"].clone()), (json!(true), Value::Null));
}

#[test]
fn cancel_on_the_local_route_interrupts_only_our_own_prompt() {
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    let w = ProgressWriter::new(rig.dir.path(), "test", "local");
    w.stage("sampling");
    w.job(None, "pid-1");
    rig.fixture.respond(Method::Get, "$/queue", 200, &[], r#"{"queue_running":[[0,"pid-1",{}]],"queue_pending":[]}"#);
    rig.fixture.respond(Method::Post, "$/interrupt", 200, &[], "{}");
    rig.fixture.respond(Method::Post, "$/queue", 200, &[], "{}");
    let v = cancel(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert!(rig.urls().iter().any(|u| u.ends_with("/interrupt")));

    // somebody else's prompt is running: ours is only taken out of the queue
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    let w = ProgressWriter::new(rig.dir.path(), "test", "local");
    w.stage("queued");
    w.job(None, "pid-1");
    rig.fixture.respond(Method::Get, "$/queue", 200, &[], r#"{"queue_running":[[0,"pid-9",{}]],"queue_pending":[[1,"pid-1",{}]]}"#);
    rig.fixture.respond(Method::Post, "$/queue", 200, &[], "{}");
    let v = cancel(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert!(!rig.urls().iter().any(|u| u.ends_with("/interrupt")), "a picture of someone else keeps running");
    assert!(rig.fixture.requests().iter().any(|r| r.method == Method::Post && r.url.ends_with("/queue")));
}
