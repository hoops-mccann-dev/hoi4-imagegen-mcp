//! `comfy` commands against SYNTHETIC answers written from RunPod's and ComfyUI's documented shapes, not recorded from
//! RunPod. Nothing here reaches a network: the fixture transport refuses every route it was not given.

use super::*;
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

    /// The route file that release 1.0.0 wrote after `comfy setup`, with the endpoint it made recorded as ours.
    fn legacy_route(&self) {
        self.route(|r| {
            r.route = Some("remote".into());
            r.remote.owned_endpoints = vec![EP.into()];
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
    assert_eq!(v["runpod"]["provider"], "runpod");
    assert_eq!(v["runpod"]["key_present"], false);
    assert_eq!(v["runpod"]["pods_recorded"], json!([]));
    assert_eq!(v["runpod"]["legacy_serverless_endpoints"], json!([]));
    assert_eq!(v["runpod"]["billed_until_removed"], false);
    assert_eq!(v["runpod"]["verified_on_real_runpod"], true);
    assert!(v.get("remote").is_none(), "the serverless object is gone");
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
    let e = use_route(&rig.ctx(), &UseCommand::Local { endpoint: None, template: Some("nope".into()) }).unwrap_err();
    assert_eq!(e["code"], "bad_template");
    let v = use_route(&rig.ctx(), &UseCommand::Local { endpoint: None, template: Some("flux1-dev".into()) }).unwrap();
    assert_eq!((v["route"].as_str(), v["template"].as_str()), (Some("local"), Some("flux1-dev")));
    let saved = comfy_route::load(rig.dir.path()).unwrap();
    assert_eq!(saved.local.endpoint.as_deref(), Some("http://127.0.0.1:8190"), "the local address is kept for later");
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
fn test_needs_a_chosen_comfyui_server_and_a_saved_remote_route_counts_as_none() {
    let rig = Rig::new(false);
    assert_eq!(test(&rig.ctx())["error"]["code"], "no_route");
    // release 1.0.0 saved `remote` for the removed serverless route: it is no route now
    rig.legacy_route();
    let v = test(&rig.ctx());
    assert_eq!(v["error"]["code"], "no_route", "{v}");
    assert!(rig.fixture.requests().is_empty(), "nothing is called");
    assert!(provider_for(&rig.ctx(), rig.dir.path(), &comfy_route::load(rig.dir.path()).unwrap(), "remote").is_err());
}

#[test]
fn a_route_file_of_release_1_0_0_still_works_and_names_its_endpoint() {
    let rig = Rig::new(true);
    rig.legacy_route();
    let v = status(&rig.ctx());
    assert_eq!(v["route"], "remote");
    assert_eq!(v["runpod"]["legacy_serverless_endpoints"], json!([EP]));
    assert!(v["runpod"]["message"].as_str().unwrap().contains("comfy remove"), "{v}");
    assert_eq!(v["local"]["reachable"], Value::Null, "no local server is looked at");
    assert!(rig.urls().is_empty(), "status makes no call");
}

#[test]
fn stop_terminates_the_recorded_pods_and_nothing_else() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod("pod-a"));
    comfy_route::save_baseline(rig.dir.path(), &comfy_route::Baseline { saved_at: "x".into(), ..Default::default() }).unwrap();
    rig.fixture.respond(Method::Delete, "/v2/pods/pod-a", 204, &[], "");
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    let v = stop(&rig.ctx());
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["terminated"], json!(["pod-a"]));
    assert_eq!(v["billable_left"], json!([]));
    assert!(rig.fixture.requests().iter().all(|r| r.url.contains("/v2/pods")), "only Pods are touched: {:?}", rig.urls());

    // a recorded Pod and no key: the answer says why nothing was done
    let rig = Rig::new(false);
    rig.route(|r| r.own_pod("pod-a"));
    let v = stop(&rig.ctx());
    assert_eq!((v["ok"].clone(), v["error"]["code"].clone()), (json!(false), json!("missing_key")), "{v}");
    assert!(rig.fixture.requests().is_empty());

    // nothing recorded: nothing to do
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
fn cap_is_saved_and_the_variable_wins_over_the_file_and_the_default_is_one_dollar() {
    let rig = Rig::new(true);
    assert_eq!(status(&rig.ctx())["runpod"]["cap_usd"], 1.0);
    assert_eq!(cap(&rig.ctx(), 5.0).unwrap()["runpod"]["cap_usd"], 5.0);
    assert!(cap(&rig.ctx(), -1.0).is_err());
    let d = rig.dir.path().display().to_string();
    let env = MapEnv::from_pairs(&[(comfy_route::DIR_ENV, d.as_str()), (comfy_route::RUNPOD_KEY_ENV, KEY), (comfy_route::MAX_USD_ENV, "0.1")]);
    let ctx = Ctx { env: &env, transport: rig.fixture.clone(), sleeper: Arc::new(NoSleep), project_root: rig.dir.path() };
    assert_eq!(status(&ctx)["runpod"]["cap_usd"], 0.1);
}

#[test]
fn the_actual_cost_replaces_the_worst_case_when_a_pod_ends() {
    let rig = Rig::new(true);
    // a reservation that was never closed counts at its worst case
    rig.log().reserve("old", 0.3);
    assert_eq!(status(&rig.ctx())["runpod"]["spent_usd"], 0.3);
    rig.log().reserve("k", 0.5);
    rig.log().pod_started("pod-1", "k");
    rig.log().ended_with("pod-1", "terminated", Some(0.0123));
    assert_eq!(status(&rig.ctx())["runpod"]["spent_usd"], 0.3123);
}
