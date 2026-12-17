//! Tests of ownership on a shared RunPod account, install, models, progress, cancel and remove.
//!
//! Every RunPod answer here is SYNTHETIC, written from RunPod's documentation, except the read-only answers marked
//! "recorded, 17 Dec" in `the_recorded_answers_of_17_dec_are_read`. Nothing reaches a network.

use super::*;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The four list answers RunPod gives for the account: endpoints and volumes as given, templates and pods empty.
pub(super) fn lists(rig: &Rig, endpoints: &[Value], volumes: &[Value]) {
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", endpoints));
    other_lists(rig, volumes);
}

fn other_lists(rig: &Rig, volumes: &[Value]) {
    rig.fixture.respond(Method::Get, "$/v2/network-volumes", 200, &[], page("networkVolumes", volumes));
    rig.fixture.respond(Method::Get, "$/v2/templates", 200, &[], page("templates", &[]));
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], page("pods", &[]));
}

fn page(name: &str, items: &[Value]) -> String {
    json!({name: items, "pagination": {"nextCursor": null, "hasNextPage": false}}).to_string()
}

/// An endpoint of somebody else that carries our name prefix and image.
fn foreign_endpoint() -> Value {
    json!({"id": "foreign-ep", "name": "hoi4-imagegen-comfyui-sdxl", "image": runpod::worker_image("sdxl"), "workers": {"min": 1, "max": 3, "idleTimeout": 60}})
}

/// A volume of somebody else that carries our name.
fn foreign_volume() -> Value {
    json!({"id": "foreign-vol", "name": "hoi4-imagegen-models", "size": 50, "dataCenter": "EU-RO-1"})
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

/// Counts the seconds it was asked to sleep.
struct CountSleep(std::sync::atomic::AtomicU64);
impl Sleeper for CountSleep {
    fn sleep(&self, d: Duration) {
        self.0.fetch_add(d.as_secs(), std::sync::atomic::Ordering::SeqCst);
    }
}

/// Reads the progress file each time the code under test sleeps.
struct ProbeSleep {
    dir: PathBuf,
    seen: std::sync::Mutex<Vec<(String, String, Option<String>)>>,
}
impl Sleeper for ProbeSleep {
    fn sleep(&self, _d: Duration) {
        if let Some(p) = comfy_route::read_progress(&self.dir) {
            if p.active {
                self.seen.lock().unwrap().push((p.task, p.stage, p.job_id));
            }
        }
    }
}

/// An account baseline that holds the foreign ids.
fn save_foreign_baseline(rig: &Rig) {
    let b = comfy_route::Baseline {
        saved_at: "2026-12-17T10:00:00Z".into(),
        endpoints: vec!["foreign-ep".into()],
        volumes: vec!["foreign-vol".into()],
        ..Default::default()
    };
    comfy_route::save_baseline(rig.dir.path(), &b).unwrap();
}

/// A route that owns the endpoint and, when asked, a volume, with the foreign ids in the baseline.
fn owned_route(rig: &Rig, volume: bool) {
    rig.remote_ready();
    rig.route(|r| {
        r.own_endpoint(EP);
        if volume {
            r.own_volume("vol-ours");
            r.remote.volume_id = Some("vol-ours".into());
            r.remote.volume_gb = Some(10);
            r.remote.data_center = Some("EU-RO-1".into());
        }
    });
    save_foreign_baseline(rig);
}

/// A workflow whose checkpoint the worker image does not carry, so an install has a download to do.
fn custom_workflow(rig: &Rig, with_source: bool) {
    let text = comfy_route::BUNDLED.iter().find(|(n, _)| *n == "sdxl").unwrap().1;
    let mut t: Value = serde_json::from_str(text).unwrap();
    t["name"] = json!("iron_pact");
    t["models"][0]["file"] = json!("iron_pact_xl.safetensors");
    t["graph"]["4"]["inputs"]["ckpt_name"] = json!("iron_pact_xl.safetensors");
    if with_source {
        t["models"][0]["url"] = json!("https://models.example.test/iron_pact_xl.safetensors");
        t["models"][0]["sha256"] = json!(SHA);
        t["models"][0]["bytes"] = json!(6_000_000_000u64);
    }
    std::fs::write(rig.dir.path().join("iron_pact.json"), t.to_string()).unwrap();
    std::fs::create_dir_all(rig.dir.path().join(".hoi4-imagegen")).unwrap();
    std::fs::write(rig.dir.path().join(".hoi4-imagegen/config.toml"), "[providers.comfyui]\nworkflow = \"iron_pact.json\"\n").unwrap();
}

/// What an install needs besides the lists: the catalogue, the data centers, and a route that owns its endpoint.
fn install_ready(rig: &Rig) {
    owned_route(rig, false);
    rig.route(|r| r.remote.pools = vec!["POOL_24".into()]);
    catalog(rig);
    rig.fixture.respond(
        Method::Get,
        "/v2/catalog/datacenters",
        200,
        &[],
        json!({"dataCenters": [
            {"id": "EU-RO-1", "name": "Europe", "networkVolumeTypes": ["NETWORK_VOLUME"], "gpuAvailability": [{"id": "GPU B", "name": "B", "availability": "HIGH"}]},
            {"id": "US-NO-1", "name": "North", "networkVolumeTypes": [], "gpuAvailability": [{"id": "GPU B", "name": "B", "availability": "HIGH"}]},
        ]})
        .to_string(),
    );
}

/// The answers of a volume that is created, an endpoint that is changed, and one warm-up job that ends with `error`.
fn install_answers(rig: &Rig, job_error: &str) {
    rig.fixture.respond(
        Method::Post,
        "$/v2/network-volumes",
        201,
        &[],
        json!({"id": "vol-1", "name": "hoi4-imagegen-models", "size": 10, "dataCenter": "EU-RO-1"}).to_string(),
    );
    rig.fixture.respond(Method::Patch, "/v2/serverless/ep-synthetic-1", 200, &[], json!({"id": EP}).to_string());
    rig.fixture.respond(Method::Post, "/run", 200, &[], r#"{"id":"job-9","status":"IN_QUEUE"}"#);
    rig.fixture.respond(
        Method::Get,
        "/status/job-9",
        200,
        &[],
        json!({"id": "job-9", "status": "FAILED", "error": job_error, "delayTime": 90_000, "executionTime": 1_000}).to_string(),
    );
}

fn body_of(rig: &Rig, method: Method, url_end: &str) -> Value {
    let r = rig.fixture.requests().into_iter().find(|r| r.method == method && r.url.ends_with(url_end)).expect("the request was sent");
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
fn the_recorded_answers_of_17_dec_are_read() {
    // recorded, 17 Dec: read-only answers of RunPod's v2 API, reduced to the fields this tool reads. The second GPU entry is
    // a stand-in with the recorded pool and price of the next cheapest pool.
    let rig = Rig::new(true);
    rig.fixture.respond(
        Method::Get,
        "/v2/catalog/gpus",
        200,
        &[],
        r#"{"gpus":[{"id":"NVIDIA RTX A4000","memory":16,"pool":"AMPERE_16","price":{"community":0.17,"secure":0.25,"serverless":0.58}},{"id":"STAND-IN 24","memory":24,"pool":"AMPERE_24","price":{"serverless":0.75}}]}"#,
    );
    for (route, array) in
        [("$/v2/serverless", "endpoints"), ("$/v2/network-volumes", "networkVolumes"), ("$/v2/templates", "templates"), ("$/v2/pods", "pods")]
    {
        rig.fixture.respond(Method::Get, route, 200, &[], format!(r#"{{"{array}":[],"pagination":{{"hasNextPage":false,"nextCursor":null}}}}"#));
    }
    let client = runpod_client(&rig.ctx()).unwrap().unwrap();
    let gpus = client.gpu_catalog().unwrap();
    assert_eq!((gpus[0].pool.as_str(), gpus[0].memory_gb, gpus[0].serverless_usd_per_hour), ("AMPERE_16", 16, Some(0.58)));
    assert_eq!(runpod::choose_pools(&gpus, 16).0.first().map(String::as_str), Some("AMPERE_16"), "the cheapest pool for 16 GB");
    assert!(client.list_endpoints().unwrap().is_empty());
    assert!(client.list_volumes().unwrap().is_empty());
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
    // choosing RunPod does not look at a local server either
    rig.route(|r| r.route = Some("remote".into()));
    let v = status(&rig.ctx());
    assert_eq!((v["route"].as_str(), v["local"]["reachable"].clone()), (Some("remote"), Value::Null));
    assert!(rig.urls().iter().all(|u| !u.contains("127.0.0.1")), "{:?}", rig.urls());
}

#[test]
fn a_runpod_failure_never_falls_back_to_a_local_server() {
    let rig = Rig::new(true);
    rig.remote_ready();
    // a local server would answer everything
    for (m, p) in [(Method::Get, "127.0.0.1:8188/object_info/"), (Method::Post, "127.0.0.1:8188/prompt"), (Method::Get, "127.0.0.1:8188/history/")] {
        rig.fixture.respond(m, p, 200, &[], "{}");
    }
    rig.fixture.respond(Method::Post, "/run", 503, &[], r#"{"error":"down"}"#);
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], false);
    assert_eq!(v["route"], "remote");
    assert_eq!(v["error"]["code"], "runpod_unavailable", "RunPod's reason is returned: {v}");
    assert!(rig.urls().iter().all(|u| !u.contains("127.0.0.1")), "no request went to a local server: {:?}", rig.urls());
}

#[test]
fn setup_never_reuses_a_foreign_endpoint_even_one_named_with_our_prefix() {
    let rig = Rig::new(true);
    // the route file names the foreign endpoint, but it never created it
    rig.route(|r| {
        r.route = Some("remote".into());
        r.remote.endpoint_id = Some("foreign-ep".into());
    });
    catalog(&rig);
    lists(&rig, &[foreign_endpoint()], &[foreign_volume()]);
    let created =
        json!({"id": EP, "image": runpod::worker_image("sdxl"), "gpu": {"pools": ["POOL_16"]}, "workers": {"min": 0, "max": 1, "idleTimeout": 5}});
    rig.fixture.respond(Method::Post, "$/v2/serverless", 201, &[], created.to_string());
    let v = setup(&rig.ctx());
    assert_eq!((v["ok"].as_bool(), v["created"].as_bool(), v["endpoint_id"].as_str()), (Some(true), Some(true), Some(EP)), "{v}");
    assert!(!rig.fixture.requests().iter().any(|r| r.method == Method::Patch || r.method == Method::Delete), "nothing of the account was changed");
    untouched(&rig);
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(saved.remote.owned_endpoints, vec![EP.to_string()]);
    assert!(!saved.owns_endpoint("foreign-ep"));
    let b = comfy_route::load_baseline(rig.dir.path()).unwrap();
    assert_eq!((b.endpoints, b.volumes), (vec!["foreign-ep".to_string()], vec!["foreign-vol".to_string()]));
}

#[test]
fn the_baseline_follows_the_pages_of_each_list_and_is_never_replaced() {
    let rig = Rig::new(true);
    rig.route(|r| r.route = Some("remote".into()));
    catalog(&rig);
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
    other_lists(&rig, &[]);
    let created =
        json!({"id": EP, "image": runpod::worker_image("sdxl"), "gpu": {"pools": ["POOL_16"]}, "workers": {"min": 0, "max": 1, "idleTimeout": 5}});
    rig.fixture.respond(Method::Post, "$/v2/serverless", 201, &[], created.to_string());
    assert_eq!(setup(&rig.ctx())["ok"], true);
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
    catalog(&rig);
    rig.fixture.respond(Method::Get, "$/v2/serverless", 403, &[], "{}");
    let v = setup(&rig.ctx());
    assert_eq!(v["error"]["code"], "key_scope_missing", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("serverless:read"), "{v}");
    // the list of volumes
    let rig = Rig::new(true);
    catalog(&rig);
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[]));
    rig.fixture.respond(Method::Get, "$/v2/network-volumes", 401, &[], "{}");
    let v = setup(&rig.ctx());
    assert_eq!(v["error"]["code"], "key_scope_missing", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("volumes:read"), "{v}");
    // the create of the endpoint
    let rig = Rig::new(true);
    catalog(&rig);
    lists(&rig, &[], &[]);
    rig.fixture.respond(Method::Post, "$/v2/serverless", 403, &[], "{}");
    let v = setup(&rig.ctx());
    assert_eq!(v["error"]["code"], "key_scope_missing", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("serverless:write"), "{v}");
    assert_eq!(v["error"]["next_step"], comfy_route::next_step("key_scope_missing"));
    assert!(!v.to_string().contains(KEY));
}

#[test]
fn stop_cancels_only_jobs_of_our_own_log_and_leaves_foreign_things_alone() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    rig.log().started(EP, "job-a");
    rig.fixture.respond(Method::Post, "/cancel/job-a", 200, &[], "{}");
    rig.fixture.respond(Method::Get, "/health", 200, &[], r#"{"jobs":{"inQueue":0},"workers":{"idle":0,"running":0}}"#);
    let v = stop(&rig.ctx());
    assert_eq!(v["cancelled"], json!(["job-a"]), "{v}");
    untouched(&rig);
    assert!(rig.fixture.requests().iter().all(|r| r.method != Method::Delete), "stop deletes nothing");
    assert!(!rig.urls().iter().any(|u| u.contains("/v2/serverless") && !u.contains("/health")), "stop lists nothing of the account");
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
    assert!(t.contains("stops nothing") || t.contains("Nothing was stopped"), "{t}");
}

#[test]
fn remove_deletes_the_endpoint_then_the_volume_and_leaves_foreign_things_alone() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    rig.log().started(EP, "job-a");
    rig.fixture.respond(Method::Post, "/cancel/job-a", 200, &[], "{}");
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    rig.fixture.respond(Method::Delete, "$/v2/network-volumes/vol-ours", 204, &[], "");
    lists(&rig, &[foreign_endpoint()], &[foreign_volume()]);
    let v = remove(&rig.ctx(), false);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["removed"], json!({"endpoint": EP, "volume": "vol-ours"}));
    assert_eq!((v["left_running"].clone(), v["billable_left"].clone()), (json!(0), json!([])));
    assert_eq!((v["removal"].clone(), v["billed_until_removed"].clone()), (Value::Null, json!(false)));
    let reqs = rig.fixture.requests();
    let at = |m: Method, end: &str| reqs.iter().position(|r| r.method == m && r.url.ends_with(end)).unwrap_or_else(|| panic!("no {m:?} {end}"));
    assert!(at(Method::Post, "/cancel/job-a") < at(Method::Delete, "/v2/serverless/ep-synthetic-1"), "stop comes first");
    assert!(
        at(Method::Delete, "/v2/serverless/ep-synthetic-1") < at(Method::Delete, "/v2/network-volumes/vol-ours"),
        "the endpoint goes before the volume"
    );
    for d in reqs.iter().filter(|r| r.method == Method::Delete) {
        assert!(d.url.ends_with("/ep-synthetic-1") || d.url.ends_with("/vol-ours"), "only our ids are deleted: {}", d.url);
    }
    untouched(&rig);
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert!(saved.remote.owned_endpoints.is_empty() && saved.remote.owned_volumes.is_empty());
    assert_eq!((saved.remote.endpoint_id, saved.remote.volume_id, saved.remote.removal), (None, None, None));
    assert!(rig.log().open().is_empty());
}

#[test]
fn remove_retries_a_young_volume_until_it_is_gone() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    let young = r#"{"title":"Conflict","status":409,"detail":"the volume was created less than five minutes ago, try again in 120 seconds"}"#;
    rig.fixture.respond(Method::Delete, "$/v2/network-volumes/vol-ours", 409, &[], young);
    rig.fixture.respond(Method::Delete, "$/v2/network-volumes/vol-ours", 409, &[], young);
    rig.fixture.respond(Method::Delete, "$/v2/network-volumes/vol-ours", 204, &[], "");
    lists(&rig, &[], &[]);
    let sleeper = Arc::new(CountSleep(std::sync::atomic::AtomicU64::new(0)));
    let v = remove(&ctx_with(&rig, sleeper.clone()), false);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["removed"]["volume"], "vol-ours");
    let tries = rig.fixture.requests().iter().filter(|r| r.method == Method::Delete && r.url.ends_with("/vol-ours")).count();
    assert_eq!(tries, 3, "two 409 answers and then the delete");
    assert!(sleeper.0.load(std::sync::atomic::Ordering::SeqCst) >= 30, "it waited between tries");
}

#[test]
fn an_unfinished_removal_shows_pending_until_the_next_command_finishes_it() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    // the volume stays too young for every try of the first removal, then RunPod deletes it
    for _ in 0..32 {
        rig.fixture.respond(
            Method::Delete,
            "$/v2/network-volumes/vol-ours",
            409,
            &[],
            r#"{"status":409,"detail":"created less than five minutes ago"}"#,
        );
    }
    rig.fixture.respond(Method::Delete, "$/v2/network-volumes/vol-ours", 204, &[], "");
    rig.fixture.respond(Method::Get, "$/v2/serverless", 200, &[], page("endpoints", &[]));
    rig.fixture.respond(Method::Get, "$/v2/network-volumes", 200, &[], page("networkVolumes", &[json!({"id": "vol-ours"})]));
    rig.fixture.respond(Method::Get, "$/v2/network-volumes", 200, &[], page("networkVolumes", &[]));
    let v = remove(&rig.ctx(), false);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "removal_pending", "{v}");
    assert_eq!((v["removal"].clone(), v["billed_until_removed"].clone()), (json!("pending"), json!(true)));
    assert_eq!(v["billable_left"], json!(["vol-ours"]));
    assert_eq!(v["removed"]["endpoint"], EP, "the endpoint is gone already");
    let tries = rig.fixture.requests().iter().filter(|r| r.method == Method::Delete && r.url.ends_with("/vol-ours")).count();
    assert_eq!(tries, 32, "the retries are bounded");
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.removal.is_some(), "the marker is in the route file");
    let s = status(&rig.ctx());
    assert_eq!(s["remote"]["removal"], "pending", "{s}");
    assert_eq!(s["remote"]["billed_until_removed"], true);
    assert_eq!(s["remote"]["volume_id"], "vol-ours");
    // any later command that is not a plain read finishes it
    let (t, code) = run(&ComfyCommand::Cap { usd: 2.0 }, true, &rig.ctx());
    assert_eq!(code, 0);
    let out: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(out["finished_removal"]["ok"], true, "{out}");
    assert_eq!(out["finished_removal"]["removed"]["volume"], "vol-ours");
    let s = status(&rig.ctx());
    assert_eq!(
        (s["remote"]["removal"].clone(), s["remote"]["billed_until_removed"].clone(), s["remote"]["volume_id"].clone()),
        (Value::Null, json!(false), Value::Null)
    );
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.removal.is_none());
}

#[test]
fn remove_with_keep_volume_keeps_the_volume() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    rig.fixture.respond(Method::Delete, "$/v2/serverless/ep-synthetic-1", 204, &[], "");
    lists(&rig, &[], &[json!({"id": "vol-ours"})]);
    let v = remove(&rig.ctx(), true);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!((v["removed"]["endpoint"].clone(), v["removed"]["volume"].clone()), (json!(EP), Value::Null));
    assert_eq!(v["billable_left"], json!(["vol-ours"]));
    assert_eq!(v["billed_until_removed"], true);
    assert!(!rig.urls().iter().any(|u| u.contains("/network-volumes/vol-ours")), "the volume is not asked to be deleted");
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(
        (saved.remote.owned_volumes, saved.remote.volume_id.as_deref(), saved.remote.removal),
        (vec!["vol-ours".to_string()], Some("vol-ours"), None)
    );
}

#[test]
fn an_owned_id_that_is_in_the_baseline_is_never_deleted() {
    let rig = Rig::new(true);
    owned_route(&rig, true);
    // a damaged route file claims the foreign ids as ours
    rig.route(|r| {
        r.remote.owned_endpoints = vec!["foreign-ep".into()];
        r.remote.owned_volumes = vec!["foreign-vol".into()];
        r.remote.endpoint_id = Some("foreign-ep".into());
    });
    lists(&rig, &[foreign_endpoint()], &[foreign_volume()]);
    let v = remove(&rig.ctx(), false);
    assert_eq!(v["skipped"].as_array().unwrap().len(), 2, "{v}");
    assert!(v["skipped"].as_array().unwrap().iter().all(|s| s["code"] == "ownership_conflict"));
    assert!(rig.fixture.requests().iter().all(|r| r.method == Method::Get), "nothing was deleted or changed");
    untouched(&rig);
}

#[test]
fn remove_with_nothing_recorded_calls_nothing_and_remove_needs_the_key() {
    let rig = Rig::new(true);
    let v = remove(&rig.ctx(), false);
    assert_eq!((v["ok"].clone(), v["billable_left"].clone()), (json!(true), json!([])));
    assert!(rig.fixture.requests().is_empty());
    let rig = Rig::new(false);
    owned_route(&rig, true);
    let v = remove(&rig.ctx(), false);
    assert_eq!(v["error"]["code"], "missing_key");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn models_lists_what_is_missing_and_what_the_volume_costs() {
    let rig = Rig::new(true);
    rig.remote_ready();
    custom_workflow(&rig, true);
    let v = models(&rig.ctx(), None);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!((v["schema"].clone(), v["template"].clone(), v["route"].clone()), (json!(1), json!("iron_pact"), json!("remote")));
    let m = &v["models"][0];
    assert_eq!(
        (m["folder"].as_str(), m["file"].as_str(), m["present"].as_bool()),
        (Some("checkpoints"), Some("iron_pact_xl.safetensors"), Some(false))
    );
    assert_eq!(
        (m["bytes"].clone(), m["sha256"].as_str(), m["source"].as_str()),
        (json!(6_000_000_000u64), Some(SHA), Some("https://models.example.test/iron_pact_xl.safetensors"))
    );
    assert_eq!(v["missing_bytes"], 6_000_000_000u64);
    assert_eq!(v["volume_gb_needed"], 10);
    assert_eq!(v["volume_usd_per_month"], 0.9);
    assert_eq!(v["nodes"], json!([]));
    assert!(rig.fixture.requests().is_empty(), "models makes no call");

    // the bundled templates are carried by the worker image: nothing is missing and no volume is needed
    let rig = Rig::new(true);
    rig.remote_ready();
    let v = models(&rig.ctx(), None);
    assert_eq!((v["missing_bytes"].clone(), v["volume_gb_needed"].clone(), v["models"][0]["present"].clone()), (json!(0), json!(0), json!(true)));
    assert_eq!(v["models"][0]["source"], "worker image");

    // on the local route the install commands are not offered
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    assert_eq!(models(&rig.ctx(), None)["error"]["code"], "local_install_not_offered");
    assert_eq!(install(&rig.ctx(), None, &[], true)["error"]["code"], "local_install_not_offered");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn install_refuses_a_branch_a_short_hash_and_a_plain_http_node_before_any_call() {
    let rig = Rig::new(true);
    rig.remote_ready();
    for bad in [
        "https://github.com/acme/iron_pact_nodes@main".to_string(),
        "https://github.com/acme/iron_pact_nodes@0123abc".to_string(),
        format!("http://github.com/acme/iron_pact_nodes@{COMMIT}"),
        "https://github.com/acme/iron_pact_nodes".to_string(),
    ] {
        let v = install(&rig.ctx(), None, &[bad.clone()], true);
        assert_eq!(v["error"]["code"], "bad_node", "{bad}: {v}");
        assert_eq!(v["ok"], false);
    }
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn install_creates_no_volume_without_yes_volume_and_says_what_it_costs() {
    let rig = Rig::new(true);
    owned_route(&rig, false);
    custom_workflow(&rig, true);
    let v = install(&rig.ctx(), None, &[], false);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "volume_confirmation_needed", "{v}");
    assert_eq!((v["volume_gb_needed"].clone(), v["volume_usd_per_month"].clone()), (json!(10), json!(0.9)));
    assert!(rig.fixture.requests().is_empty(), "no RunPod call at all: {:?}", rig.urls());
    // a workflow with no source for a model the image lacks
    let rig = Rig::new(true);
    owned_route(&rig, false);
    custom_workflow(&rig, false);
    let v = install(&rig.ctx(), None, &[], true);
    assert_eq!(v["error"]["code"], "model_source_missing", "{v}");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn install_makes_the_volume_records_it_and_runs_the_start_script_once() {
    let rig = Rig::new(true);
    install_ready(&rig);
    custom_workflow(&rig, true);
    lists(&rig, &[foreign_endpoint()], &[foreign_volume()]);
    install_answers(&rig, "Prompt has no outputs");
    let v = install(&rig.ctx(), None, &[], true);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["installed"][0]["file"], "iron_pact_xl.safetensors");
    assert_eq!(v["installed"][0]["kind"], "model");
    assert_eq!((v["failed"].clone(), v["nodes_failed"].clone()), (json!([]), json!([])));
    assert_eq!((v["volume"]["id"].clone(), v["volume"]["gb"].clone(), v["volume"]["created"].clone()), (json!("vol-1"), json!(10), json!(true)));
    // the volume: exactly the fields RunPod takes, in a data center that offers volumes
    assert_eq!(body_of(&rig, Method::Post, "/v2/network-volumes"), json!({"name": "hoi4-imagegen-models", "size": 10, "dataCenter": "EU-RO-1"}));
    // the endpoint mounts it and runs the script, with the models and nodes in env
    let patch = body_of(&rig, Method::Patch, "/v2/serverless/ep-synthetic-1");
    assert_eq!(patch["mounts"]["network"][0]["volumeId"], "vol-1");
    assert_eq!(patch["dataCenterIds"], json!(["EU-RO-1"]));
    assert_eq!(patch["entrypoint"], json!(["/bin/sh", "-c"]));
    assert!(patch["cmd"][0].as_str().unwrap().contains("exec"), "the script ends in the stock start");
    let models_env = patch["env"]["HOI4_IMAGEGEN_MODELS"].as_str().unwrap();
    assert!(models_env.contains("iron_pact_xl.safetensors") && models_env.contains(SHA), "{models_env}");
    // the id is ours, recorded, and the order was volume, endpoint, job
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(
        (saved.remote.owned_volumes.clone(), saved.remote.volume_id.as_deref(), saved.remote.volume_gb),
        (vec!["vol-1".to_string()], Some("vol-1"), Some(10))
    );
    assert!(saved.remote.volume_models[0].present);
    let reqs = rig.fixture.requests();
    let at = |m: Method, end: &str| reqs.iter().position(|r| r.method == m && r.url.ends_with(end)).unwrap_or_else(|| panic!("no {m:?} {end}"));
    assert!(at(Method::Post, "/v2/network-volumes") < at(Method::Patch, "/v2/serverless/ep-synthetic-1"));
    assert!(at(Method::Patch, "/v2/serverless/ep-synthetic-1") < at(Method::Post, "/run"));
    assert_eq!(reqs.iter().filter(|r| r.url.ends_with("/run")).count(), 1, "one worker start");
    untouched(&rig);
    assert!(rig.log().open().is_empty(), "the warm-up job is recorded as ended");
}

#[test]
fn a_model_with_the_wrong_hash_is_reported_and_not_marked_present() {
    let rig = Rig::new(true);
    install_ready(&rig);
    custom_workflow(&rig, true);
    lists(&rig, &[], &[]);
    install_answers(&rig, "HOI4IMG_FAIL|model|iron_pact_xl.safetensors|hash_mismatch|the file does not match its sha256");
    let v = install(&rig.ctx(), None, &[], true);
    assert_eq!(v["ok"], false);
    assert_eq!(v["failed"][0]["code"], "hash_mismatch", "{v}");
    assert_eq!((v["failed"][0]["kind"].clone(), v["failed"][0]["file"].clone()), (json!("model"), json!("iron_pact_xl.safetensors")));
    assert_eq!(v["error"]["code"], "hash_mismatch");
    assert_eq!(v["installed"], json!([]));
    assert!(!comfy_route::load(rig.dir.path()).unwrap().remote.volume_models[0].present);
}

#[test]
fn a_node_is_named_by_commit_and_a_failing_node_is_reported_by_name() {
    let node = format!("https://github.com/acme/iron_pact_nodes@{COMMIT}");
    let rig = Rig::new(true);
    install_ready(&rig);
    lists(&rig, &[], &[]);
    install_answers(&rig, "HOI4IMG_FAIL|node|iron_pact_nodes|clone_failed|the commit is not in the repository");
    let v = install(&rig.ctx(), None, &[node.clone()], true);
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["nodes_failed"][0]["name"], "iron_pact_nodes");
    assert!(v["nodes_failed"][0]["reason"].as_str().unwrap().contains("clone_failed"));
    assert_eq!(v["nodes_failed_known"], true);
    let patch = body_of(&rig, Method::Patch, "/v2/serverless/ep-synthetic-1");
    assert_eq!(patch["env"]["HOI4_IMAGEGEN_NODES"], format!("iron_pact_nodes https://github.com/acme/iron_pact_nodes {COMMIT}"));
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!((saved.remote.nodes[0].commit.as_str(), saved.remote.nodes[0].present), (COMMIT, false));

    // with no failure line in what RunPod returns, the node is listed as installed but not verified, and the result says
    // that a failed node would not be known
    let rig = Rig::new(true);
    install_ready(&rig);
    lists(&rig, &[], &[]);
    install_answers(&rig, "Prompt has no outputs");
    let v = install(&rig.ctx(), None, &[node], true);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!((v["installed"][0]["kind"].clone(), v["installed"][0]["verified"].clone()), (json!("node"), json!(false)));
    assert_eq!(v["nodes_failed_known"], false);
}

#[test]
fn an_install_that_could_pass_the_cap_creates_nothing() {
    let rig = Rig::new(true);
    install_ready(&rig);
    custom_workflow(&rig, true);
    lists(&rig, &[], &[]);
    cap(&rig.ctx(), 0.05).unwrap();
    let v = install(&rig.ctx(), None, &[], true);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "{v}");
    assert!(rig.fixture.requests().iter().all(|r| r.method == Method::Get), "no volume, no change, no job: {:?}", rig.urls());
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.owned_volumes.is_empty());
}

#[test]
fn a_refused_volume_create_names_the_scope() {
    let rig = Rig::new(true);
    install_ready(&rig);
    custom_workflow(&rig, true);
    lists(&rig, &[], &[]);
    rig.fixture.respond(Method::Post, "$/v2/network-volumes", 403, &[], "{}");
    let v = install(&rig.ctx(), None, &[], true);
    assert_eq!(v["error"]["code"], "key_scope_missing", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("volumes:write"));
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.owned_volumes.is_empty(), "no id is recorded for a volume that was not made");
}

#[test]
fn progress_is_idle_by_default_always_exits_zero_and_has_null_steps_when_unknown() {
    let rig = Rig::new(false);
    let (t, code) = run(&ComfyCommand::Progress, true, &rig.ctx());
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(&t).unwrap(), json!({"schema": 1, "active": false}));
    let w = ProgressWriter::new(rig.dir.path(), "install", "remote");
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
    ProgressWriter::new(&dir, "install", "remote").stage("download");
    let writer_dir = dir.clone();
    let writer = std::thread::spawn(move || {
        let w = ProgressWriter::new(&writer_dir, "install", "remote");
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
fn a_remote_test_shows_its_stages_and_ends_idle() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/v2/ep-synthetic-1/run", 200, &[], r#"{"id":"job-1","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], r#"{"id":"job-1","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], r#"{"id":"job-1","status":"IN_PROGRESS","delayTime":42000}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], completed());
    let probe = Arc::new(ProbeSleep { dir: rig.dir.path().to_path_buf(), seen: Default::default() });
    let v = test(&ctx_with(&rig, probe.clone()));
    assert_eq!(v["ok"], true, "{v}");
    let seen = probe.seen.lock().unwrap().clone();
    assert!(!seen.is_empty(), "the progress file was active while the job ran");
    for (task, stage, job) in &seen {
        assert_eq!(task, "test");
        assert!(["queued", "starting", "sampling", "decoding", "fetching"].contains(&stage.as_str()), "stage {stage}");
        assert_eq!(job.as_deref(), Some("job-1"));
    }
    assert_eq!(progress(&rig.ctx())["active"], false, "the task is over");
    assert!(test_start_line(&rig.ctx()).contains("RunPod") && test_start_line(&rig.ctx()).contains("comfy progress"));
}

#[test]
fn cancel_cancels_the_job_of_the_running_task_and_only_that_one() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.log().started(EP, "job-p");
    rig.log().started(EP, "job-other");
    let w = ProgressWriter::new(rig.dir.path(), "install", "remote");
    w.stage("download");
    w.job(Some(EP), "job-p");
    assert_eq!(progress(&rig.ctx())["cancellable"], true);
    rig.fixture.respond(Method::Post, "/cancel/job-p", 200, &[], "{}");
    let v = cancel(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["cancelled"].clone()), (json!(true), json!("install")), "{v}");
    assert!(rig.urls().iter().all(|u| !u.contains("job-other")));
    let open: Vec<String> = rig.log().open().into_iter().map(|j| j.id).collect();
    assert_eq!(open, vec!["job-other".to_string()]);
    assert_eq!(progress(&rig.ctx())["active"], false);
    // nothing runs now
    let v = cancel(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["cancelled"].clone()), (json!(true), Value::Null));

    // a job that is not in this tool's own log is never cancelled
    let rig = Rig::new(true);
    rig.remote_ready();
    let w = ProgressWriter::new(rig.dir.path(), "install", "remote");
    w.stage("download");
    w.job(Some(EP), "foreign-job");
    let v = cancel(&rig.ctx());
    assert_eq!(v["error"]["code"], "not_cancellable", "{v}");
    assert!(rig.fixture.requests().is_empty());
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
