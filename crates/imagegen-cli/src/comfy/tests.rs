//! `comfy` commands against SYNTHETIC answers written from RunPod's and ComfyUI's documented shapes, not recorded from
//! RunPod. The serverless answers have not been replaced by recorded real answers. Nothing here
//! reaches a network: the fixture transport refuses every route it was not given.

use super::*;
use base64::Engine as _;
use imagegen_core::config::MapEnv;
use imagegen_core::pixels::{encode_png, Rgba};
use imagegen_providers::transport::{FixtureTransport, Method, TransportError};

mod more;
mod pod_batch;

const KEY: &str = "rp-synthetic-key-0123456789";
const EP: &str = "ep-synthetic-1";

struct NoSleep;
impl Sleeper for NoSleep {
    fn sleep(&self, _d: Duration) {}
    fn simulated(&self) -> bool {
        true
    }
}

struct Rig {
    dir: tempfile::TempDir,
    fixture: Arc<FixtureTransport>,
    env: MapEnv,
}

impl Rig {
    fn new(with_key: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        let mut pairs = vec![(comfy_route::DIR_ENV, d.as_str())];
        if with_key {
            pairs.push((comfy_route::RUNPOD_KEY_ENV, KEY));
        }
        let env = MapEnv::from_pairs(&pairs);
        Rig { dir, fixture: Arc::new(FixtureTransport::new()), env }
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.env, transport: self.fixture.clone(), sleeper: Arc::new(NoSleep), project_root: self.dir.path() }
    }

    fn route(&self, f: impl FnOnce(&mut RouteFile)) {
        let mut r = comfy_route::load(self.dir.path()).unwrap();
        f(&mut r);
        comfy_route::save(self.dir.path(), &r).unwrap();
    }

    fn remote_ready(&self) {
        self.route(|r| {
            r.route = Some("remote".into());
            r.remote.endpoint_id = Some(EP.into());
            r.remote.image = Some(runpod::worker_image("sdxl"));
            r.remote.price_per_hour_usd = Some(0.72);
        });
    }

    fn urls(&self) -> Vec<String> {
        self.fixture.requests().iter().map(|r| r.url.clone()).collect()
    }

    fn log(&self) -> JobLog {
        JobLog::in_dir(self.dir.path())
    }
}

fn png() -> Vec<u8> {
    encode_png(&Rgba::filled(8, 8, [90, 90, 90, 255])).unwrap()
}

fn completed() -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(png());
    json!({"id": "job-1", "status": "COMPLETED", "delayTime": 42_000, "executionTime": 9_000,
        "output": {"images": [{"filename": "hoi4_00001_.png", "type": "base64", "data": data}]}})
    .to_string()
}

fn object_info(loader: &str, input: &str, files: &[&str], new_form: bool) -> String {
    let spec = if new_form { json!(["COMBO", {"options": files}]) } else { json!([files, {}]) };
    json!({loader: {"input": {"required": {input: spec}}}}).to_string()
}

#[test]
fn status_with_no_key_and_no_route_says_none_and_spends_nothing() {
    let rig = Rig::new(false);
    let v = status(&rig.ctx());
    assert_eq!(v["schema"], 1);
    assert_eq!(v["route"], "none");
    assert_eq!(v["remote"]["provider"], "runpod");
    assert_eq!(v["remote"]["key_present"], false);
    assert_eq!(v["remote"]["endpoint_id"], Value::Null);
    assert_eq!(v["remote"]["state"], "none");
    assert_eq!(v["remote"]["workers_running"], 0);
    assert_eq!(v["remote"]["verified_on_real_runpod"], false);
    assert_eq!(v["local"]["endpoint"], comfy_route::DEFAULT_LOCAL_ENDPOINT);
    assert_eq!(v["local"]["reachable"], Value::Null, "the local route is not chosen, so no local server is looked at");
    assert!(v["local"]["message"].as_str().unwrap().contains("`comfy use local`"), "the message tells the user how to choose the local route");
    assert!(rig.urls().is_empty(), "a fresh status makes no request at all: {:?}", rig.urls());
    assert!(rig.urls().iter().all(|u| !u.contains("runpod")), "no key: no RunPod call at all");
}

#[test]
fn status_reads_local_models_in_both_combo_forms_and_names_the_missing_ones() {
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    rig.fixture.respond(
        Method::Get,
        "/object_info/CheckpointLoaderSimple",
        200,
        &[],
        object_info("CheckpointLoaderSimple", "ckpt_name", &["sd_xl_base_1.0.safetensors", "other.safetensors"], false),
    );
    let v = status(&rig.ctx());
    assert_eq!(v["route"], "local");
    assert_eq!(v["local"]["reachable"], true);
    assert_eq!(v["local"]["missing"], json!([]));
    assert_eq!(v["local"]["models"], json!(["other.safetensors", "sd_xl_base_1.0.safetensors"]));

    let rig = Rig::new(false);
    rig.route(|r| {
        r.route = Some("local".into());
        r.template = Some("flux1-schnell".into());
    });
    rig.fixture.respond(
        Method::Get,
        "/object_info/UNETLoader",
        200,
        &[],
        object_info("UNETLoader", "unet_name", &["flux1-schnell.safetensors"], true),
    );
    rig.fixture.respond(Method::Get, "/object_info/DualCLIPLoader", 200, &[], json!({"DualCLIPLoader": {"input": {"required": {"clip_name1": [["t5xxl_fp8_e4m3fn.safetensors"]], "clip_name2": [["t5xxl_fp8_e4m3fn.safetensors"]]}}}}).to_string());
    rig.fixture.respond(Method::Get, "/object_info/VAELoader", 200, &[], object_info("VAELoader", "vae_name", &[], true));
    let v = status(&rig.ctx());
    assert_eq!(v["template"], "flux1-schnell");
    assert_eq!(v["local"]["missing"], json!(["clip/clip_l.safetensors", "vae/ae.safetensors"]));
}

#[test]
fn use_writes_the_user_route_and_refuses_bad_input() {
    let rig = Rig::new(false);
    let v = use_route(&rig.ctx(), &UseCommand::Local { endpoint: Some("http://127.0.0.1:8190/".into()), template: None }).unwrap();
    assert_eq!(v["route"], "local");
    assert_eq!(v["local"]["endpoint"], "http://127.0.0.1:8190");
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(saved.local.endpoint.as_deref(), Some("http://127.0.0.1:8190"));
    let e = use_route(&rig.ctx(), &UseCommand::Local { endpoint: Some("ftp://x".into()), template: None }).unwrap_err();
    assert_eq!(e["code"], "bad_endpoint");
    let e = use_route(&rig.ctx(), &UseCommand::Remote { template: Some("nope".into()) }).unwrap_err();
    assert_eq!(e["code"], "bad_template");
    let v = use_route(&rig.ctx(), &UseCommand::Remote { template: Some("flux1-dev".into()) }).unwrap();
    assert_eq!((v["route"].as_str(), v["template"].as_str()), (Some("remote"), Some("flux1-dev")));
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(saved.local.endpoint.as_deref(), Some("http://127.0.0.1:8190"), "the local address is kept for later");
}

fn catalog(rig: &Rig) {
    rig.fixture.respond(
        Method::Get,
        "/v2/catalog/gpus",
        200,
        &[],
        r#"{"gpus":[{"id":"GPU A","pool":"POOL_16","memory":16,"price":{"serverless":0.58}},{"id":"GPU B","pool":"POOL_24","memory":24,"price":{"serverless":0.72}},{"id":"GPU C","pool":"POOL_48","memory":48,"price":{"serverless":1.22}}]}"#,
    );
}

#[test]
fn setup_creates_an_endpoint_that_keeps_nothing_running() {
    let rig = Rig::new(true);
    rig.route(|r| r.route = Some("remote".into()));
    catalog(&rig);
    more::lists(&rig, &[]);
    let created = json!({"id": EP, "name": "hoi4-imagegen-comfyui-sdxl", "image": runpod::worker_image("sdxl"),
        "gpu": {"pools": ["POOL_16", "POOL_24", "POOL_48"], "count": 1}, "workers": {"min": 0, "max": 1, "idleTimeout": 5}});
    rig.fixture.respond(Method::Post, "$/v2/serverless", 201, &[], created.to_string());
    let v = setup(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["created"], true);
    assert_eq!(v["endpoint_id"], EP);
    assert_eq!(v["price_per_hour_usd"], 1.22, "the dearest pool bounds the price");
    assert_eq!(v["missing_models"], json!([]));
    let reqs = rig.fixture.requests();
    let post = reqs.iter().find(|r| r.method == Method::Post).unwrap();
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body["workers"], json!({"min": 0, "max": 1, "idleTimeout": 5}));
    assert_eq!(body["gpu"]["pools"], json!(["POOL_16", "POOL_24", "POOL_48"]));
    assert!(reqs.iter().all(|r| !r.url.contains("/run")), "setup starts no job");
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(saved.remote.endpoint_id.as_deref(), Some(EP));
    assert_eq!(saved.remote.state.as_deref(), Some("ready"));
    assert_eq!(saved.remote.owned_endpoints, vec![EP.to_string()], "the id is recorded as ours at creation");
    assert!(comfy_route::load_baseline(rig.dir.path()).is_some(), "the account's ids were saved before the first create");
    let first_post = reqs.iter().position(|r| r.method == Method::Post).unwrap();
    let last_list = reqs.iter().rposition(|r| r.method == Method::Get && r.url.contains("/v2/") && !r.url.contains("catalog")).unwrap();
    assert!(last_list < first_post, "the four account lists were read before anything was created");
}

#[test]
fn setup_reuses_its_endpoint_and_turns_a_warm_worker_off() {
    let rig = Rig::new(true);
    catalog(&rig);
    rig.route(|r| {
        r.route = Some("remote".into());
        r.remote.endpoint_id = Some(EP.into());
        r.own_endpoint(EP);
    });
    let mine = json!({"id": EP, "name": "hoi4-imagegen-comfyui-sdxl", "image": runpod::worker_image("sdxl"),
        "gpu": {"pools": ["POOL_24"]}, "workers": {"min": 1, "max": 3, "idleTimeout": 60}});
    more::lists(&rig, &[json!({"id": "other", "name": "theirs"}), mine]);
    let patched =
        json!({"id": EP, "image": runpod::worker_image("sdxl"), "gpu": {"pools": ["POOL_24"]}, "workers": {"min": 0, "max": 1, "idleTimeout": 5}});
    rig.fixture.respond(Method::Patch, "/v2/serverless/ep-synthetic-1", 200, &[], patched.to_string());
    let v = setup(&rig.ctx());
    assert_eq!((v["ok"].as_bool(), v["created"].as_bool()), (Some(true), Some(false)), "{v}");
    assert_eq!(v["workers"]["min"], 0);
    assert_eq!(v["price_per_hour_usd"], 0.72);
    let patch = rig.fixture.requests().into_iter().find(|r| r.method == Method::Patch).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&patch.body).unwrap(), json!({"workers": {"min": 0, "max": 1, "idleTimeout": 5}}));
    assert!(!rig.fixture.requests().iter().any(|r| r.method == Method::Post), "nothing new is created");
    assert!(!rig.urls().iter().any(|u| u.contains("other")), "a foreign endpoint is never read or changed beyond the list");
}

#[test]
fn setup_without_a_key_or_with_a_refused_key() {
    let rig = Rig::new(false);
    let v = setup(&rig.ctx());
    assert_eq!(v["error"]["code"], "missing_key");
    assert!(v["error"]["next_step"].as_str().unwrap().contains("runpod_api_key"));
    let rig = Rig::new(true);
    rig.fixture.respond(Method::Get, "/v2/catalog/gpus", 401, &[], r#"{"title":"Unauthorized","status":401,"detail":"invalid api key"}"#);
    let v = setup(&rig.ctx());
    assert_eq!(v["error"]["code"], "key_scope_missing");
    assert!(v["error"]["message"].as_str().unwrap().contains("catalog:read"), "{v}");
    assert!(!v.to_string().contains(KEY));
    assert_eq!(comfy_route::load(rig.dir.path()).unwrap().remote.state.as_deref(), Some("error"));
    assert_eq!(status(&rig.ctx())["remote"]["state"], "error");
}

#[test]
fn status_remote_reads_the_workers_from_health() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Get, "/health", 200, &[], r#"{"jobs":{"inQueue":0,"inProgress":1},"workers":{"idle":0,"running":1}}"#);
    let v = status(&rig.ctx());
    assert_eq!(v["remote"]["state"], "ready");
    assert_eq!(v["remote"]["workers_running"], 1);
    assert_eq!(v["remote"]["endpoint_id"], EP);
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Get, "/health", 200, &[], r#"{"jobs":{"inQueue":0,"inProgress":0},"workers":{"idle":0,"running":0}}"#);
    assert_eq!(status(&rig.ctx())["remote"]["state"], "idle");
    let reqs = rig.fixture.requests();
    assert!(reqs.iter().all(|r| r.method == Method::Get), "status only reads");
}

#[test]
fn test_remote_success_reports_progress_cost_and_closes_the_job() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/v2/ep-synthetic-1/run", 200, &[], r#"{"id":"job-1","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], r#"{"id":"job-1","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], r#"{"id":"job-1","status":"IN_PROGRESS","delayTime":42000}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], completed());
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["route"], "remote");
    assert_eq!(v["error"], Value::Null);
    assert_eq!(v["cost_estimate"]["seconds_running"], 9.0);
    assert_eq!(v["cost_estimate"]["seconds_waiting"], 42.0);
    assert_eq!(v["cost_estimate"]["usd_low"], 0.0018);
    assert_eq!(v["cost_estimate"]["usd_high"], 0.0102);
    assert!(v["notes"][0].as_str().unwrap().contains("cold start"), "{v}");
    assert_eq!(std::fs::read(rig.dir.path().join("last-test.png")).unwrap(), png());
    let run = rig.fixture.requests().into_iter().find(|r| r.url.ends_with("/run")).unwrap();
    let body: Value = serde_json::from_slice(&run.body).unwrap();
    assert_eq!(body["input"]["workflow"]["6"]["inputs"]["text"], TEST_PROMPT, "the same graph template as local");
    assert_eq!(body["input"]["workflow"]["4"]["inputs"]["ckpt_name"], "sd_xl_base_1.0.safetensors");
    assert!(run.headers.iter().any(|(k, v)| k == "Authorization" && v == &format!("Bearer {KEY}")));
    assert!(rig.log().open().is_empty(), "the job is recorded as ended");
    assert!(!rig.urls().iter().any(|u| u.contains("/cancel/")), "a finished job needs no cancel");
}

#[test]
fn a_queue_that_never_moves_is_cancelled_with_a_clear_code() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/run", 200, &[], r#"{"id":"job-2","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-2", 200, &[], r#"{"id":"job-2","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Post, "/cancel/job-2", 200, &[], r#"{"id":"job-2","status":"CANCELLED"}"#);
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "queue_timeout");
    assert!(v["error"]["next_step"].as_str().unwrap().contains("cancelled"));
    assert!(rig.urls().iter().any(|u| u.ends_with("/v2/ep-synthetic-1/cancel/job-2")));
    assert!(rig.log().open().is_empty());
}

#[test]
fn a_failed_job_and_an_expired_job_are_reported() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/run", 200, &[], r#"{"id":"job-3","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-3", 200, &[], r#"{"id":"job-3","status":"FAILED","error":"Value not in list: ckpt_name"}"#);
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "job_failed");
    assert!(v["error"]["message"].as_str().unwrap().contains("ckpt_name"));
    assert!(rig.log().open().is_empty());

    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/run", 200, &[], r#"{"id":"job-4","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-4", 404, &[], "{}");
    assert_eq!(test(&rig.ctx())["error"]["code"], "job_expired");
}

#[test]
fn auth_and_rate_limit_answers_on_run_have_codes_and_next_steps() {
    for (status_code, code) in [(401u16, "auth_failed"), (429, "rate_limited"), (503, "runpod_unavailable")] {
        let rig = Rig::new(true);
        rig.remote_ready();
        rig.fixture.respond(Method::Post, "/run", status_code, &[("retry-after", "30")], r#"{"error":"nope"}"#);
        let v = test(&rig.ctx());
        assert_eq!(v["error"]["code"], code, "{v}");
        assert_eq!(v["error"]["next_step"], comfy_route::next_step(code));
        assert!(rig.log().open().is_empty(), "no job was created");
    }
}

#[test]
fn test_without_a_key_or_a_route() {
    let rig = Rig::new(false);
    assert_eq!(test(&rig.ctx())["error"]["code"], "no_route");
    rig.route(|r| r.route = Some("remote".into()));
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "missing_key");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn test_with_no_endpoint_sets_one_up_first() {
    let rig = Rig::new(true);
    rig.route(|r| r.route = Some("remote".into()));
    catalog(&rig);
    more::lists(&rig, &[]);
    rig.fixture.respond(
        Method::Post,
        "$/v2/serverless",
        201,
        &[],
        json!({"id": EP, "image": runpod::worker_image("sdxl"), "gpu": {"pools": ["POOL_16"]}, "workers": {"min": 0, "max": 1, "idleTimeout": 5}})
            .to_string(),
    );
    rig.fixture.respond(Method::Post, "/v2/ep-synthetic-1/run", 200, &[], r#"{"id":"job-1"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], completed());
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["setup"]["created"], true);
    assert_eq!(v["cost_estimate"]["price_per_hour_usd"], 0.58);

    // with no endpoint and a setup that fails, nothing runs
    let rig = Rig::new(true);
    rig.route(|r| r.route = Some("remote".into()));
    rig.fixture.respond(Method::Get, "/v2/catalog/gpus", 500, &[], "oops");
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "runpod_unavailable");
    assert!(!rig.urls().iter().any(|u| u.contains("/run")));
}

#[test]
fn test_local_unreachable_and_local_success() {
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    rig.fixture.fail(Method::Get, "/object_info/", TransportError::NotSent("connection refused".into()));
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "local_unreachable");
    assert_eq!(v["error"]["next_step"], comfy_route::next_step("local_unreachable"));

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
    rig.fixture.respond(Method::Get, "/history/pid-1", 200, &[], json!({"pid-1": {"status": {"status_str": "success"}, "outputs": {"9": {"images": [{"filename": "a.png", "subfolder": "", "type": "output"}]}}}}).to_string());
    rig.fixture.respond(Method::Get, "/view?filename=a.png", 200, &[], png());
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["cost_estimate"]["usd_high"], 0.0);
    assert!(rig.urls().iter().all(|u| u.starts_with("http://127.0.0.1:8188/")));

    // the local server lacks the template's model: refused before anything is queued
    let rig = Rig::new(false);
    rig.route(|r| r.route = Some("local".into()));
    for node in ["CheckpointLoaderSimple", "CLIPTextEncode", "EmptyLatentImage", "KSampler", "VAEDecode", "SaveImage"] {
        rig.fixture.respond(Method::Get, &format!("$/object_info/{node}"), 200, &[], json!({node: {"input": {}}}).to_string());
    }
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "missing_models", "{v}");
    assert!(!rig.urls().iter().any(|u| u.ends_with("/prompt")));
}

#[test]
fn cancel_during_a_run_cancels_the_runpod_job() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/run", 200, &[], r#"{"id":"job-5"}"#);
    rig.fixture.respond(Method::Get, "/status/job-5", 200, &[], r#"{"id":"job-5","status":"IN_PROGRESS"}"#);
    rig.fixture.respond(Method::Post, "/cancel/job-5", 200, &[], "{}");
    let d = rig.dir.path().to_path_buf();
    let p = provider_for(&rig.ctx(), &d, &comfy_route::load(&d).unwrap(), "remote").unwrap();
    struct CancelOnSleep(imagegen_providers::CancelToken);
    impl Sleeper for CancelOnSleep {
        fn simulated(&self) -> bool {
            true
        }
        fn sleep(&self, _d: Duration) {
            self.0.cancel();
        }
    }
    let token = imagegen_providers::CancelToken::new();
    let call = CallContext { cancel: token.clone(), sleeper: Arc::new(CancelOnSleep(token)), jobs: None };
    let req = ImageRequest {
        model: "workflow:sdxl".into(),
        prompt: "x".into(),
        negative: vec![],
        width: 768,
        height: 768,
        transparent: false,
        quality: None,
        refs: vec![],
        edit: None,
        idempotency_key: None,
        seed: None,
    };
    let e = p.generate(&req, &call).unwrap_err();
    assert_eq!(e.code, Some("cancelled"));
    assert!(rig.urls().iter().any(|u| u.ends_with("/cancel/job-5")));
    assert!(rig.log().open().is_empty());
}

#[test]
fn stop_cancels_every_open_job_of_this_tool() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.log().started(EP, "job-a");
    rig.log().started(EP, "job-b");
    rig.log().started(EP, "job-c");
    rig.log().ended("job-b", "completed");
    rig.fixture.respond(Method::Post, "/cancel/job-a", 200, &[], "{}");
    rig.fixture.respond(Method::Post, "/cancel/job-c", 404, &[], "{}");
    rig.fixture.respond(Method::Get, "/health", 200, &[], r#"{"jobs":{"inQueue":0},"workers":{"idle":1,"running":0}}"#);
    let v = stop(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["cancelled"], json!(["job-a", "job-c"]));
    assert_eq!(v["workers_running"], 0);
    assert!(rig.log().open().is_empty());
    assert!(!rig.urls().iter().any(|u| u.contains("job-b")), "an ended job is left alone");
    assert!(!rig.urls().iter().any(|u| u.contains("purge")), "jobs this tool did not start are never purged");

    // a refused cancel keeps the job open and says so
    let rig = Rig::new(true);
    rig.log().started(EP, "job-d");
    rig.fixture.respond(Method::Post, "/cancel/job-d", 401, &[], "{}");
    let v = stop(&rig.ctx());
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "auth_failed");
    assert_eq!(rig.log().open().len(), 1);

    // nothing open and no key: nothing to do
    let rig = Rig::new(false);
    assert_eq!(stop(&rig.ctx())["ok"], true);
}

#[test]
fn readable_text_names_the_error_and_the_next_step() {
    let rig = Rig::new(false);
    let (t, code) = run(&ComfyCommand::Test, false, &rig.ctx());
    assert_eq!(code, 1);
    assert!(t.contains("error [no_route]") && t.contains("comfy use local"), "{t}");
    let (t, code) = run(&ComfyCommand::Status, true, &rig.ctx());
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(&t).unwrap()["schema"], 1);
}

#[test]
fn a_job_that_could_pass_the_cap_is_refused_before_any_request_is_sent() {
    let rig = Rig::new(true);
    rig.remote_ready();
    // 0.72 USD per hour over 20 minutes of worst case is 0.24 USD
    let v = cap(&rig.ctx(), 0.2).unwrap();
    assert_eq!(v["remote"]["cap_usd"], 0.2);
    assert_eq!(v["remote"]["spent_usd"], 0.0);
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("comfy cap"), "{v}");
    assert!(!rig.urls().iter().any(|u| u.ends_with("/run")), "no job request: {:?}", rig.urls());
    assert!(cap(&rig.ctx(), -1.0).is_err());
}

#[test]
fn the_variable_wins_over_the_file_and_the_default_is_one_dollar() {
    let rig = Rig::new(true);
    rig.remote_ready();
    assert_eq!(status(&rig.ctx())["remote"]["cap_usd"], 1.0);
    cap(&rig.ctx(), 5.0).unwrap();
    assert_eq!(status(&rig.ctx())["remote"]["cap_usd"], 5.0);
    let d = rig.dir.path().display().to_string();
    let env = MapEnv::from_pairs(&[(comfy_route::DIR_ENV, d.as_str()), (comfy_route::RUNPOD_KEY_ENV, KEY), (comfy_route::MAX_USD_ENV, "0.1")]);
    let ctx = Ctx { env: &env, transport: rig.fixture.clone(), sleeper: Arc::new(NoSleep), project_root: rig.dir.path() };
    assert_eq!(status(&ctx)["remote"]["cap_usd"], 0.1);
    let v = test(&ctx);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "the variable's 0.1 refuses a job the file's 5.0 would allow: {v}");
    assert!(!rig.urls().iter().any(|u| u.ends_with("/run")));
}

#[test]
fn the_actual_cost_replaces_the_worst_case_when_a_job_ends() {
    let rig = Rig::new(true);
    rig.remote_ready();
    rig.fixture.respond(Method::Post, "/v2/ep-synthetic-1/run", 200, &[], r#"{"id":"job-1","status":"IN_QUEUE"}"#);
    rig.fixture.respond(Method::Get, "/status/job-1", 200, &[], completed());
    // a reservation that was never closed counts at its worst case
    rig.log().reserve("old", 0.3);
    assert_eq!(status(&rig.ctx())["remote"]["spent_usd"], 0.3);
    let v = test(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    // 0.72 USD per hour over 42 s of wait and 9 s of run
    assert_eq!(status(&rig.ctx())["remote"]["spent_usd"], 0.3102);
    // a second job would now reserve 0.24 on top of 0.3102 and still fit under 1.00, but not under 0.5
    cap(&rig.ctx(), 0.5).unwrap();
    assert_eq!(test(&rig.ctx())["error"]["code"], "spend_cap_reached");
}
