//! `comfy batch` against SYNTHETIC answers written from RunPod's and ComfyUI's documented shapes, not recorded from RunPod. No
//! test here makes a RunPod call: the fixture transport refuses every route it was not given, and the samples in
//! `docs/samples/comfy/batch-*.json` are made by these tests.

use super::*;
use batch::{CheckArgs, RunArgs};
use imagegen_core::{dds, pixels};
use imagegen_providers::pod;

const POD: &str = "pod1";
const PROMPT_ID: &str = "pr-1";
const STATUS: &str = "/api/userdata/hoi4_portraits_status.log";
const READY_TEXT: &str = "09:41:02 +1s starting\n09:41:37 +35s downloading the models\n09:43:10 +128s READY";

fn t2i_workflow() -> Value {
    json!({
        "2": {"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": "flux-2-klein-9b-Q8_0.gguf"}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "x"}},
        "8": {"class_type": "CLIPTextEncode", "inputs": {"text": ""}},
        "11": {"class_type": "KSampler", "inputs": {"seed": 42, "steps": 4, "cfg": 1.0, "denoise": 1.0}},
        "13": {"class_type": "Hoi4OutputFilename", "inputs": {"source_filename": "text_to_image.png", "suffix": ""}},
    })
}

fn source_workflow() -> Value {
    batch::variant_tests::full_source()
}

fn master() -> Vec<u8> {
    encode_png(&Rgba::filled(1024, 1365, [120, 110, 100, 255])).unwrap()
}

fn game_dds() -> Vec<u8> {
    dds::write_a8r8g8b8(&Rgba::filled(156, 210, [1, 2, 3, 255]))
}

/// The routes of the account calls: baseline lists, create, terminate and the read-back.
fn account_routes(rig: &Rig, cost: f64) {
    let f = &rig.fixture;
    f.respond(Method::Get, "/v2/serverless", 200, &[], r#"{"endpoints":[]}"#);
    f.respond(Method::Get, "/v2/templates", 200, &[], r#"{"templates":[]}"#);
    f.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    f.respond(Method::Post, "/v2/pods", 201, &[], json!({"id": POD, "status": "PROVISIONING", "cost": cost}).to_string());
    f.respond(Method::Delete, "/v2/pods/pod1", 204, &[], "");
}

/// The history entry of a finished prompt that saved the files of `name`, as the workflow's savers list them.
fn history_entry(name: &str) -> String {
    format!(
        r#"{{"{PROMPT_ID}":{{"status":{{"status_str":"success","completed":true}},"outputs":{{
            "18":{{"images":[{{"filename":"{name}_00001.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}}]}},
            "19":{{"images":[{{"filename":"{name}_00001.png","subfolder":"hoi4_portraits/156x210","type":"output"}}]}},
            "20":{{"hoi4_dds":[{{"filename":"{name}_00001.dds","subfolder":"hoi4_portraits/156x210/dds","type":"output"}}]}}}}}}}}"#
    )
}

/// The routes of ComfyUI behind the proxy, for the item names given. The workflows are the ones the image has on the Pod.
fn proxy_routes(rig: &Rig, names: &[&str]) {
    let f = &rig.fixture;
    f.respond(Method::Get, "/system_stats", 200, &[], "{}");
    // the image's status file: two lines, then READY
    f.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s starting\n");
    f.respond(Method::Get, STATUS, 200, &[], READY_TEXT);
    f.respond(Method::Get, "hoi4_portraits%2Fhoi4_portrait_text_to_image.api.json", 200, &[], t2i_workflow().to_string());
    f.respond(Method::Get, "hoi4_portraits%2Fhoi4_portrait_source.api.json", 200, &[], source_workflow().to_string());
    f.respond(Method::Post, "/upload/image", 200, &[], r#"{"name":"uploaded.png","subfolder":"","type":"input"}"#);
    f.respond(Method::Post, "/free", 200, &[], "{}");
    f.respond(Method::Post, "/prompt", 200, &[], format!(r#"{{"prompt_id":"{PROMPT_ID}","number":1,"node_errors":{{}}}}"#));
    for n in names {
        text_routes(rig, n);
    }
}

/// The history answer and the files of a text item's prompt, queued behind the ones before it.
fn text_routes(rig: &Rig, n: &str) {
    let f = &rig.fixture;
    f.respond(Method::Get, "/history/pr-1", 200, &[], history_entry(n));
    f.respond(Method::Get, &format!("{n}_00001.png&subfolder=hoi4_portraits%2F1024x1365"), 200, &[], master());
    f.respond(Method::Get, &format!("{n}_00001.png&subfolder=hoi4_portraits%2F156x210&"), 200, &[], png());
    f.respond(Method::Get, &format!("{n}_00001.dds&subfolder=hoi4_portraits%2F156x210%2Fdds"), 200, &[], game_dds());
}

fn write_list(rig: &Rig, items: Value) -> PathBuf {
    let p = rig.dir.path().join("portraits.json");
    std::fs::write(&p, json!({"schema": 1, "workflow": pod::WORKFLOW_ID, "model": "gguf-q8", "items": items}).to_string()).unwrap();
    p
}

fn item(id: &str, role: &str) -> Value {
    json!({"id": id, "mode": "text_to_image", "prompt": "hoi4_portrait style, a marshal", "seed": 41, "name": id,
        "out": "gfx/leaders/AAA", "character": format!("AAA_{id}"), "role": role})
}

fn run_args(list: Option<PathBuf>) -> RunArgs {
    RunArgs { list, example: false, overwrite: false, card: None, max_usd: None, max_minutes: 60, variant: None, candidates: None }
}

fn sent(rig: &Rig, method: Method) -> Vec<String> {
    rig.fixture.requests().iter().filter(|r| r.method == method).map(|r| r.url.clone()).collect()
}

/// Compare with `docs/samples/comfy/<name>`. `UPDATE_SAMPLES=1` writes it. A difference prints the whole object.
fn assert_sample(name: &str, v: &Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/samples/comfy").join(name);
    let pretty = format!("{}\n", serde_json::to_string_pretty(v).unwrap());
    if std::env::var("UPDATE_SAMPLES").is_ok() {
        std::fs::write(&path, &pretty).unwrap();
        return;
    }
    let on_disk: Option<Value> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    assert!(
        on_disk.as_ref() == Some(v),
        "sample {name} differs from the object this test makes. The object is:\n=====BEGIN {name}=====\n{pretty}=====END {name}====="
    );
}

#[test]
fn the_example_check_spends_nothing_and_makes_no_request_without_a_key() {
    let rig = Rig::new(false);
    let v = batch::check(&rig.ctx(), &CheckArgs { list: None, example: true, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["items"][0]["id"], "example_bear");
    assert_eq!(v["card"]["price_source"], "bundled");
    assert_eq!(v["workflow"], pod::WORKFLOW_ID);
    assert!(v["licence"].as_str().unwrap().contains("Non-Commercial"));
    assert!(rig.fixture.requests().is_empty(), "no key, no RunPod call");
}

#[test]
fn a_check_reports_each_item_and_names_the_ones_that_fail() {
    let rig = Rig::new(false);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader"), {"id": "gen_bad", "mode": "source", "name": "gen_bad", "out": "x"}]));
    let v = batch::check(&rig.ctx(), &CheckArgs { list: Some(list), example: false, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["items"][0]["ok"], json!(true));
    assert_eq!(v["items"][1]["error"]["code"], "source_missing");
    assert!(!v["items"][1]["error"]["next_step"].as_str().unwrap().is_empty());
    assert_eq!(v["error"]["code"], "list_invalid");
}

#[test]
fn the_check_reads_the_price_from_the_catalogue_when_a_key_is_saved() {
    let rig = Rig::new(true);
    rig.fixture.respond(
        Method::Get,
        "/v2/catalog/gpus",
        200,
        &[],
        r#"{"gpus":[{"id":"NVIDIA RTX A5000","memory":24,"secure":true,"community":true,"price":{"secure":0.27,"community":0.19}}]}"#,
    );
    let v = batch::check(&rig.ctx(), &CheckArgs { list: None, example: true, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["card"]["usd_per_hour"], 0.19);
    assert_eq!(v["card"]["price_source"], "catalog");
    assert_eq!(sent(&rig, Method::Get).len(), 1, "only the price list");
}

#[test]
fn fp8_needs_a_token_and_the_check_says_so() {
    let rig = Rig::new(false);
    let p = rig.dir.path().join("fp8.json");
    std::fs::write(&p, json!({"schema": 1, "model": "fp8", "items": [item("a", "country_leader")]}).to_string()).unwrap();
    let v = batch::check(&rig.ctx(), &CheckArgs { list: Some(p), example: false, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["error"]["code"], "hf_token_missing");
}

#[test]
fn a_run_refuses_a_list_that_fails_the_check_and_creates_nothing() {
    let rig = Rig::new(true);
    let list = write_list(&rig, json!([{"id": "gen_bad", "mode": "source", "name": "gen_bad", "out": "x"}]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["error"]["code"], "list_invalid");
    assert!(rig.fixture.requests().is_empty(), "nothing was sent");
}

#[test]
fn the_dollar_cap_is_checked_before_the_pod_is_created() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut a = run_args(Some(list));
    a.max_usd = Some(0.05);
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "{v}");
    assert!(sent(&rig, Method::Post).is_empty(), "no Pod was created");
    assert!(comfy_route::load_baseline(rig.dir.path()).is_none(), "nothing was saved either");
}

#[test]
fn spend_already_made_counts_against_the_cap() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    let log = rig.log();
    log.reserve("old", 0.95);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["error"]["code"], "spend_cap_reached", "0.95 spent and 0.16 worst case pass the 1.00 cap: {v}");
    assert!(sent(&rig, Method::Post).is_empty());
}

/// Records, each time the run sleeps, whether the Pod is already in the route file and the baseline already saved.
struct RouteProbe {
    dir: PathBuf,
    seen: std::sync::Mutex<Vec<(bool, bool)>>,
}
impl Sleeper for RouteProbe {
    fn simulated(&self) -> bool {
        true
    }
    fn sleep(&self, _d: Duration) {
        let owned = comfy_route::load(&self.dir).map(|r| r.owns_pod(POD)).unwrap_or(false);
        let baseline = comfy_route::load_baseline(&self.dir).is_some();
        self.seen.lock().unwrap().push((owned, baseline));
    }
}

#[test]
fn the_pod_is_recorded_after_the_baseline_and_before_anything_waits() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    // the first answer of ComfyUI is "not yet", so the run sleeps once before it can go on
    rig.fixture.clear_route(Method::Get, "/system_stats");
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    rig.fixture.respond(Method::Get, "/system_stats", 200, &[], "{}");
    let probe = Arc::new(RouteProbe { dir: rig.dir.path().to_path_buf(), seen: Default::default() });
    let ctx = Ctx { env: &rig.env, transport: rig.fixture.clone(), sleeper: probe.clone(), project_root: rig.dir.path() };
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&ctx, &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let seen = probe.seen.lock().unwrap().clone();
    assert!(!seen.is_empty() && seen.iter().all(|s| *s == (true, true)), "recorded and baselined at every wait: {seen:?}");
    let reqs = rig.fixture.requests();
    let pos = |m: Method, suffix: &str| reqs.iter().position(|r| r.method == m && r.url.ends_with(suffix)).unwrap();
    assert!(pos(Method::Get, "/v2/serverless") < pos(Method::Post, "/v2/pods"), "the baseline is read before the create");
}

#[test]
fn a_run_fetches_each_file_writes_the_dds_and_terminates_the_pod() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal", "gen_advisor"]);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader"), item("gen_advisor", "advisor")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["terminated"], json!(true));
    assert_eq!(v["billable_left"], json!([]));
    assert_eq!(v["failed"], json!([]));
    assert_eq!(v["pod"]["id"], POD);
    let root = rig.dir.path();
    // a leader gets the large portrait only, an advisor both
    assert!(root.join("gfx/leaders/AAA/gen_marshal.dds").is_file());
    assert!(!root.join("gfx/leaders/AAA/gen_marshal_small.dds").exists());
    assert!(root.join("gfx/leaders/AAA/gen_advisor.dds").is_file());
    let small = std::fs::read(root.join("gfx/leaders/AAA/gen_advisor_small.dds")).unwrap();
    let h = dds::parse_header(&small).unwrap();
    assert_eq!((h.width, h.height), (65, 67), "the small cut is 65x67");
    assert_eq!(v["items"][1]["sprite"], json!({"large": "GFX_gen_advisor", "small": "GFX_gen_advisor_small"}));
    assert_eq!(v["items"][0]["sprite"], json!({"large": "GFX_gen_marshal", "small": null}));
    assert_eq!(v["items"][0]["character"], "AAA_gen_marshal");
    assert!(root.join(".hoi4-imagegen/batch/gen_marshal_master.png").is_file());
    // the Pod is gone from the route file, and its cost is in the job log
    assert!(comfy_route::load(root).unwrap().remote.owned_pods.is_empty());
    // the order of the account calls: create, then terminate, then the list read back
    let calls: Vec<(Method, String)> =
        rig.fixture.requests().iter().filter(|r| r.url.contains("api.runpod.io")).map(|r| (r.method, r.url.clone())).collect();
    let create = calls.iter().position(|c| c.0 == Method::Post).unwrap();
    let delete = calls.iter().position(|c| c.0 == Method::Delete).unwrap();
    assert!(create < delete && calls[delete].1.ends_with("/v2/pods/pod1"));
    assert!(calls[delete + 1..].iter().any(|c| c.0 == Method::Get && c.1.ends_with("/v2/pods")), "the list is read back after the delete");
}

#[test]
fn the_workflow_that_is_posted_carries_the_model_the_prompt_the_seed_and_the_name() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let req = rig.fixture.requests().into_iter().find(|r| r.url.ends_with("/prompt")).unwrap();
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    let g = &body["prompt"];
    assert_eq!(g["2"], t2i_workflow()["2"], "the loader is the one the image wrote, untouched");
    assert_eq!(g["7"]["inputs"]["text"], "hoi4_portrait style, a marshal");
    assert_eq!(g["11"]["inputs"]["seed"], 41);
    assert_eq!(g["13"]["inputs"]["source_filename"], "gen_marshal.png");
    assert!(req.headers.iter().any(|(k, v)| k == "Authorization" && v.starts_with("Bearer ")));
    let create = rig.fixture.requests().into_iter().find(|r| r.method == Method::Post && r.url.ends_with("/v2/pods")).unwrap();
    let cb: Value = serde_json::from_slice(&create.body).unwrap();
    let password = cb["env"]["COMFYUI_PASSWORD"].as_str().unwrap();
    assert!(password.len() >= 12);
    assert!(req.headers.iter().any(|(k, v)| k == "Authorization" && v == &format!("Bearer {password}")), "the proxy gets the Pod's own password");
    assert!(!cb["cmd"][0].as_str().unwrap().contains(password), "the password is not in the start script");
    assert_eq!(cb["image"], pod::POD_IMAGE);
    assert_eq!((cb["env"]["HOI4_PORTRAITS_VARIANT"].as_str(), cb["env"]["HOI4_PORTRAITS_GGUF"].as_str()), (Some("gguf"), Some("Q8_0")));
    let cmd = cb["cmd"][0].as_str().unwrap();
    assert!(
        cmd.find("hoi4-watchdog.sh").unwrap()
            < cmd.find("exec /usr/bin/tini -s -g -- /bin/bash /opt/hoi4-portrait-runpod/scripts/runpod_boot.sh").unwrap()
    );
    assert!(!v.to_string().contains(password), "the password is not in the answer");
}

#[test]
fn a_source_item_uploads_its_picture_and_keeps_its_attribution() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal_1"]);
    std::fs::create_dir_all(rig.dir.path().join("sources")).unwrap();
    std::fs::write(rig.dir.path().join("sources/marshal.png"), encode_png(&Rgba::filled(300, 400, [9, 9, 9, 255])).unwrap()).unwrap();
    let attribution = json!({"url": "https://example.com/p", "licence": "CC0", "author": "A. Author"});
    let list = write_list(
        &rig,
        json!([{"id": "gen_marshal", "mode": "source", "source": "sources/marshal.png", "name": "gen_marshal", "out": "gfx/leaders/AAA",
                "role": "country_leader", "attribution": attribution}]),
    );
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["items"][0]["attribution"], attribution);
    let up = rig.fixture.requests().into_iter().find(|r| r.url.ends_with("/upload/image")).unwrap();
    assert!(String::from_utf8_lossy(&up.body).contains("filename=\"gen_marshal.png\""));
    let req = rig.fixture.requests().into_iter().find(|r| r.url.ends_with("/prompt")).unwrap();
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["prompt"]["2"]["inputs"]["image"], "uploaded.png");
}

#[test]
fn a_failed_item_does_not_stop_the_others() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_second"]);
    // ComfyUI rejects the first workflow, then accepts the second
    rig.fixture.clear_route(Method::Post, "/prompt");
    rig.fixture.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"pr-0","node_errors":{"7":{"errors":["bad"]}}}"#);
    rig.fixture.respond(Method::Post, "/prompt", 200, &[], format!(r#"{{"prompt_id":"{PROMPT_ID}","node_errors":{{}}}}"#));
    let list = write_list(&rig, json!([item("gen_first", "country_leader"), item("gen_second", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["failed"], json!(["gen_first"]));
    assert_eq!(v["items"][0]["error"]["code"], "workflow_rejected");
    assert_eq!(v["items"][1]["ok"], json!(true));
    assert_eq!(v["terminated"], json!(true), "the Pod is terminated whatever the items did");
}

#[test]
fn a_pod_that_never_boots_is_terminated_and_reported() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["error"]["code"], "pod_boot_timeout", "{v}");
    assert_eq!(v["terminated"], json!(true));
    assert_eq!(sent(&rig, Method::Delete).len(), 1);
    assert_eq!(v["items"][0]["error"]["code"], "pod_boot_timeout", "an item that never ran says why");
}

#[test]
fn the_time_limit_stops_the_run_and_terminates_the_pod() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut a = run_args(Some(list));
    a.max_minutes = 5;
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "max_minutes_reached", "{v}");
    assert_eq!(v["terminated"], json!(true));
}

#[test]
fn the_dollar_cap_stops_a_run_whose_pod_costs_more_than_the_catalogue_said() {
    let rig = Rig::new(true);
    // the catalogue (bundled) says 0.16 an hour, so the worst case of 15 minutes fits the 0.05 cap. The created Pod costs 3.60
    account_routes(&rig, 3.6);
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut a = run_args(Some(list));
    a.max_usd = Some(0.05);
    a.max_minutes = 15;
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "{v}");
    assert_eq!(v["terminated"], json!(true));
}

#[test]
fn a_pod_that_stays_listed_after_the_delete_is_not_reported_gone() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    // the baseline read sees no Pod, every read after the create sees ours
    rig.fixture.clear_route(Method::Get, "$/v2/pods");
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[{"id":"pod1","name":"x"}]}"#);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["terminated"], json!(false), "{v}");
    assert_eq!(v["billable_left"], json!(["pod1"]));
    assert_eq!(v["ok"], json!(false));
    assert!(comfy_route::load(rig.dir.path()).unwrap().owns_pod(POD), "the id stays recorded until RunPod stops listing it");
}

#[test]
fn a_pod_left_behind_is_terminated_by_the_next_command() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod("pod-left"));
    comfy_route::save_baseline(rig.dir.path(), &comfy_route::Baseline { saved_at: "x".into(), ..Default::default() }).unwrap();
    rig.fixture.respond(Method::Delete, "/v2/pods/pod-left", 204, &[], "");
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    let (text, code) = run(&ComfyCommand::Cap { usd: 2.0 }, true, &rig.ctx());
    assert_eq!(code, 0, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["recovered_pods"]["terminated"], json!(["pod-left"]));
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.owned_pods.is_empty());
}

#[test]
fn a_pod_that_was_on_the_account_before_is_never_terminated() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod("pod-foreign"));
    comfy_route::save_baseline(
        rig.dir.path(),
        &comfy_route::Baseline { saved_at: "x".into(), pods: vec!["pod-foreign".into()], ..Default::default() },
    )
    .unwrap();
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[{"id":"pod-foreign"}]}"#);
    let v = batch::terminate_owned(&rig.ctx(), false).unwrap();
    assert_eq!(v["failed"][0]["code"], "ownership_conflict");
    assert!(sent(&rig, Method::Delete).is_empty(), "no delete was sent for a foreign id");
}

#[test]
fn nothing_is_terminated_while_a_batch_is_running() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod(POD));
    let p = ProgressWriter::new(rig.dir.path(), "batch", "remote");
    p.stage("render");
    assert!(batch::recover_pods(&rig.ctx()).is_none());
    assert!(rig.fixture.requests().is_empty());
    // a stop is the user's word, so it ends the Pod of a running batch too
    rig.fixture.respond(Method::Delete, "/v2/pods/pod1", 204, &[], "");
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    let v = batch::terminate_owned(&rig.ctx(), true).unwrap();
    assert_eq!(v["terminated"], json!(["pod1"]));
}

#[test]
fn cancel_terminates_the_pod_of_the_running_batch_and_only_that_one() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod(POD));
    let p = ProgressWriter::new(rig.dir.path(), "batch", "remote");
    p.stage("render");
    p.job(None, POD);
    rig.fixture.respond(Method::Delete, "/v2/pods/pod1", 204, &[], "");
    let v = manage::cancel(&rig.ctx());
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["cancelled"], "batch");
    assert_eq!(sent(&rig, Method::Delete), vec!["https://api.runpod.io/v2/pods/pod1".to_string()]);
    assert_eq!(comfy_route::progress_json(comfy_route::read_progress(rig.dir.path()).as_ref())["active"], json!(false));
}

#[test]
fn cancel_refuses_a_pod_this_tool_did_not_create() {
    let rig = Rig::new(true);
    let p = ProgressWriter::new(rig.dir.path(), "batch", "remote");
    p.stage("render");
    p.job(None, "pod-not-ours");
    let v = manage::cancel(&rig.ctx());
    assert_eq!(v["error"]["code"], "not_cancellable");
    assert!(rig.fixture.requests().is_empty());
}

#[test]
fn remove_ends_the_recorded_pods_too() {
    let rig = Rig::new(true);
    rig.route(|r| r.own_pod(POD));
    comfy_route::save_baseline(rig.dir.path(), &comfy_route::Baseline { saved_at: "x".into(), ..Default::default() }).unwrap();
    rig.fixture.respond(Method::Delete, "/v2/pods/pod1", 204, &[], "");
    rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
    rig.fixture.respond(Method::Get, "/v2/serverless", 200, &[], r#"{"endpoints":[]}"#);
    let v = manage::remove(&rig.ctx());
    assert!(comfy_route::load(rig.dir.path()).unwrap().remote.owned_pods.is_empty(), "{v}");
    assert_eq!(sent(&rig, Method::Delete), vec!["https://api.runpod.io/v2/pods/pod1".to_string()]);
}

#[test]
fn the_workflows_are_read_from_the_pods_user_data_route_and_nothing_else_is_fetched() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let urls: Vec<String> = rig.fixture.requests().iter().map(|r| r.url.clone()).collect();
    let wf = urls.iter().find(|u| u.contains("/api/userdata/workflows")).expect("the workflow was read from the Pod");
    assert_eq!(wf, "https://pod1-8188.proxy.runpod.net/api/userdata/workflows%2Fhoi4_portraits%2Fhoi4_portrait_text_to_image.api.json");
    assert!(urls.iter().all(|u| !u.contains("raw.githubusercontent.com")), "no workflow file comes from GitHub: {urls:?}");
}

#[test]
fn the_files_are_the_ones_the_history_lists_with_their_subfolders() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    // the savers named the files differently from any counter this tool could guess
    rig.fixture.clear_route(Method::Get, "/history/pr-1");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], history_entry("odd_name").replace("_00001", "_00007"));
    for (tail, body) in [("1024x1365", master()), ("156x210&", png())] {
        rig.fixture.respond(Method::Get, &format!("odd_name_00007.png&subfolder=hoi4_portraits%2F{tail}"), 200, &[], body);
    }
    rig.fixture.respond(Method::Get, "odd_name_00007.dds&subfolder=hoi4_portraits%2F156x210%2Fdds", 200, &[], game_dds());
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let views: Vec<String> = rig.fixture.requests().iter().filter(|r| r.url.contains("/view?")).map(|r| r.url.clone()).collect();
    assert_eq!(views.len(), 3, "{views:?}");
    assert!(views.iter().all(|u| u.contains("odd_name_00007")), "{views:?}");
    assert!(rig.dir.path().join("gfx/leaders/AAA/gen_marshal.dds").is_file());
}

#[test]
fn a_finished_prompt_with_no_listed_dds_is_an_output_missing_item() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    rig.fixture.clear_route(Method::Get, "/history/pr-1");
    let no_dds = history_entry("gen_marshal").replace("hoi4_dds", "other");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], no_dds);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(false), "{v}");
    assert_eq!(v["items"][0]["error"]["code"], "output_missing");
    assert_eq!(v["terminated"], json!(true));
    assert!(!rig.dir.path().join("gfx/leaders/AAA/gen_marshal.dds").exists());
}

#[test]
fn a_workflow_whose_loader_is_not_the_chosen_model_stops_the_run_and_the_pod_is_terminated() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    // the Pod's workflow loads the Q5 model while the list chose Q8
    rig.fixture.clear_route(Method::Get, "hoi4_portraits%2Fhoi4_portrait_text_to_image.api.json");
    let other = t2i_workflow().to_string().replace("Q8_0", "Q5_K_M");
    rig.fixture.respond(Method::Get, "hoi4_portraits%2Fhoi4_portrait_text_to_image.api.json", 200, &[], other);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["error"]["code"], "workflow_pin_mismatch", "{v}");
    assert_eq!(v["terminated"], json!(true));
    assert!(sent(&rig, Method::Post).iter().all(|u| !u.ends_with("/prompt")), "nothing was queued");
}

#[test]
fn the_fp8_create_body_has_the_variant_and_no_quantization() {
    let rig = Rig::new(true);
    let mut env = MapEnv(rig.env.0.clone());
    env.0.insert("HF_TOKEN".into(), "hf_synthetic".into());
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    let p = rig.dir.path().join("fp8.json");
    std::fs::write(&p, json!({"schema": 1, "model": "fp8", "items": [item("gen_marshal", "country_leader")]}).to_string()).unwrap();
    rig.fixture.clear_route(Method::Get, "hoi4_portraits%2Fhoi4_portrait_text_to_image.api.json");
    rig.fixture.respond(
        Method::Get,
        "hoi4_portraits%2Fhoi4_portrait_text_to_image.api.json",
        200,
        &[],
        t2i_workflow().to_string().replace("flux-2-klein-9b-Q8_0.gguf", "flux-2-klein-9b-fp8.safetensors"),
    );
    let ctx = Ctx { env: &env, transport: rig.fixture.clone(), sleeper: Arc::new(NoSleep), project_root: rig.dir.path() };
    let v = batch::run_batch(&ctx, &run_args(Some(p)));
    let create = rig.fixture.requests().into_iter().find(|r| r.method == Method::Post && r.url.ends_with("/v2/pods")).unwrap();
    let cb: Value = serde_json::from_slice(&create.body).unwrap();
    assert_eq!(cb["env"]["HOI4_PORTRAITS_VARIANT"], "fp8", "{v}");
    assert!(cb["env"].get("HOI4_PORTRAITS_GGUF").is_none());
    assert_eq!(cb["env"]["HF_TOKEN"], "hf_synthetic");
}

#[test]
fn a_failed_status_ends_the_run_with_install_failed_carrying_the_reason_and_the_pod_is_terminated() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    rig.fixture.clear_route(Method::Get, STATUS);
    rig.fixture.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s starting\n09:41:40 +38s FAILED: no space left on the container disk\n");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["error"]["code"], "install_failed", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("FAILED: no space left on the container disk"));
    assert_eq!(v["items"][0]["error"]["code"], "install_failed");
    assert_eq!(v["terminated"], json!(true));
    assert_eq!(sent(&rig, Method::Delete), vec!["https://api.runpod.io/v2/pods/pod1".to_string()]);
    assert!(v["install_log_tail"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("FAILED")));
    assert!(sent(&rig, Method::Post).iter().all(|u| !u.ends_with("/prompt")), "nothing was queued");
    assert!(std::fs::read_to_string(rig.dir.path().join("pod-status.log")).unwrap().contains("FAILED"));
}

#[test]
fn the_time_limit_during_prepare_reports_the_last_status_line() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    rig.fixture.clear_route(Method::Get, STATUS);
    rig.fixture.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s starting\n09:41:37 +35s downloading the models\n");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut a = run_args(Some(list));
    a.max_minutes = 5;
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "max_minutes_reached", "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("09:41:37 +35s downloading the models"), "{v}");
    assert_eq!(v["terminated"], json!(true));
    assert_eq!(v["install_log_tail"].as_array().unwrap().len(), 2);
}

/// The maintainer's rule: a run removes only what it created. Foreign things that appear on the account after the baseline was
/// saved (the user started other work during the run) are never deleted, in a normal, a failed and a killed run.
#[test]
fn only_the_recorded_pod_is_deleted_whatever_else_appears_on_the_account() {
    for case in ["normal", "failed", "killed"] {
        let rig = Rig::new(true);
        account_routes(&rig, 0.16);
        proxy_routes(&rig, &["gen_marshal"]);
        // the baseline read sees an empty account, every later read also lists a foreign Pod, a foreign volume and a foreign endpoint
        rig.fixture.clear_route(Method::Get, "$/v2/pods");
        rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[]}"#);
        rig.fixture.respond(Method::Get, "$/v2/pods", 200, &[], r#"{"pods":[{"id":"pod-foreign","name":"someone-else"}]}"#);
        rig.fixture.respond(Method::Get, "/v2/networkvolumes", 200, &[], r#"[{"id":"vol-foreign","name":"mine"}]"#);
        for (m, u) in [
            (Method::Delete, "/v2/pods/pod-foreign"),
            (Method::Delete, "/v2/networkvolumes/vol-foreign"),
            (Method::Delete, "/v2/serverless/ep-foreign"),
        ] {
            rig.fixture.respond(m, u, 204, &[], "");
        }
        let mut max_minutes = 60;
        match case {
            "failed" => {
                rig.fixture.clear_route(Method::Get, STATUS);
                rig.fixture.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s FAILED: synthetic fault\n");
            }
            "killed" => {
                rig.fixture.clear_route(Method::Get, STATUS);
                rig.fixture.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s downloading the models\n");
                max_minutes = 5;
            }
            _ => {}
        }
        let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
        let mut a = run_args(Some(list));
        a.max_minutes = max_minutes;
        let v = batch::run_batch(&rig.ctx(), &a);
        assert_eq!(v["ok"], json!(case == "normal"), "{case}: {v}");
        let writes: Vec<String> = rig
            .fixture
            .requests()
            .iter()
            .filter(|r| r.url.contains("api.runpod.io") && r.method != Method::Get)
            .map(|r| format!("{:?} {}", r.method, r.url))
            .collect();
        assert!(writes.iter().all(|w| !w.contains("foreign")), "{case}: a foreign id was written to: {writes:?}");
        assert_eq!(sent(&rig, Method::Delete), vec!["https://api.runpod.io/v2/pods/pod1".to_string()], "{case}: only our Pod is deleted");
        assert_eq!(writes.len(), 2, "{case}: one create and one delete, nothing else: {writes:?}");
        assert!(rig.fixture.requests().iter().all(|r| !r.url.contains("networkvolumes")), "{case}: volumes are never read or touched");
        // the foreign Pod is on the list read back, so our Pod counts as gone and theirs is left alone
        assert_eq!(v["terminated"], json!(true), "{case}: {v}");
    }
}

// ---- the samples in docs/samples/comfy

#[test]
fn sample_batch_check() {
    let rig = Rig::new(false);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader"), item("gen_advisor", "advisor")]));
    let v = batch::check(&rig.ctx(), &CheckArgs { list: Some(list), example: false, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_sample("batch-check.json", &v);
}

#[test]
fn sample_batch_check_failed() {
    let rig = Rig::new(false);
    let list = write_list(
        &rig,
        json!([item("gen_marshal", "country_leader"), {"id": "gen_photo", "mode": "source", "source": "sources/missing.jpg", "name": "gen_photo", "out": "gfx/leaders/AAA"}]),
    );
    let v = batch::check(&rig.ctx(), &CheckArgs { list: Some(list), example: false, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(v["ok"], json!(false));
    assert_sample("batch-check-failed.json", &v);
}

#[test]
fn sample_batch_run() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal", "gen_advisor"]);
    // one "not yet" from ComfyUI, one from the status file and one from the first item make the timings deterministic
    rig.fixture.clear_route(Method::Get, "/system_stats");
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    rig.fixture.respond(Method::Get, "/system_stats", 200, &[], "{}");
    rig.fixture.clear_route(Method::Get, STATUS);
    rig.fixture.respond(Method::Get, STATUS, 404, &[], "not found");
    rig.fixture.respond(Method::Get, STATUS, 200, &[], "09:41:02 +1s starting\n");
    rig.fixture.respond(Method::Get, STATUS, 200, &[], READY_TEXT);
    rig.fixture.clear_route(Method::Get, "/history/pr-1");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], "{}");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], history_entry("gen_marshal"));
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], history_entry("gen_advisor"));
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader"), item("gen_advisor", "advisor")]));
    let mut v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    // the create call and each fetch take microseconds here, and a real run measures them
    v["timings"]["create_s"] = json!(20.0);
    for t in v["timings"]["render_s_per_item"].as_array_mut().unwrap() {
        *t = json!(48.0);
    }
    for it in v["items"].as_array_mut().unwrap() {
        it["seconds"] = json!(48.0);
    }
    assert_sample("batch-run.json", &v);
}

#[test]
fn sample_batch_run_failed() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    rig.fixture.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["error"]["code"], "pod_boot_timeout");
    v["timings"]["create_s"] = json!(20.0);
    assert_sample("batch-run-failed.json", &v);
}

#[test]
fn sample_batch_progress() {
    let rig = Rig::new(true);
    let p = ProgressWriter::new(rig.dir.path(), "batch", "remote");
    p.counts(Some(0), Some(3));
    p.job(None, POD);
    p.usd(0.004);
    p.stage("install");
    let mut v = manage::progress(&rig.ctx());
    assert_eq!(v["active"], json!(true));
    v["elapsed_seconds"] = json!(95.0);
    assert_sample("batch-progress.json", &v);
}

const NO_MACHINE: &str =
    r#"{"error":"There are no longer any instances available with the requested specifications. Please refresh and try again."}"#;

fn catalogue(rig: &Rig) {
    rig.fixture.respond(
        Method::Get,
        "/v2/catalog/gpus",
        200,
        &[],
        r#"{"gpus":[{"id":"NVIDIA RTX A5000","memory":24,"secure":true,"community":true,"price":{"secure":0.27,"community":0.16}},
                    {"id":"NVIDIA RTX A4000","memory":16,"secure":true,"community":true,"price":{"secure":0.25,"community":0.17}}]}"#,
    );
}

/// A card the cap rules out is not tried, and the message says so instead of calling every card busy.
#[test]
fn cards_the_cap_rules_out_are_named_as_such() {
    let rig = Rig::new(true);
    catalogue(&rig);
    account_routes(&rig, 0.16);
    rig.fixture.clear_route(Method::Post, "/v2/pods");
    rig.fixture.respond(Method::Post, "/v2/pods", 400, &[], NO_MACHINE);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let mut args = run_args(Some(list));
    args.max_usd = Some(0.165);
    let v = batch::run_batch(&rig.ctx(), &args);
    assert_eq!(v["error"]["code"], "card_unavailable", "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("cards tried: NVIDIA RTX A5000 (COMMUNITY)."), "{msg}");
    assert!(msg.contains("would pass the cap of USD 0.17") && msg.contains("NVIDIA RTX A4000 (COMMUNITY)"), "{msg}");
    assert!(msg.contains("Raise --max-usd"), "{msg}");
    assert_eq!(sent(&rig, Method::Post).iter().filter(|u| u.ends_with("/v2/pods")).count(), 1, "only the card within the cap was tried");
}

/// RunPod's answer of 18 Dec when no machine had the default card: the run takes the next card of the list, and says so.
#[test]
fn a_card_with_no_free_machine_gives_way_to_the_next_card() {
    let rig = Rig::new(true);
    catalogue(&rig);
    account_routes(&rig, 0.17);
    rig.fixture.clear_route(Method::Post, "/v2/pods");
    rig.fixture.respond(Method::Post, "/v2/pods", 400, &[], NO_MACHINE);
    rig.fixture.respond(Method::Post, "/v2/pods", 201, &[], json!({"id": POD, "status": "PROVISIONING", "cost": 0.17}).to_string());
    proxy_routes(&rig, &["gen_marshal"]);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let creates: Vec<_> = rig.fixture.requests().into_iter().filter(|r| r.method == Method::Post && r.url.ends_with("/v2/pods")).collect();
    assert_eq!(creates.len(), 2);
    let second: Value = serde_json::from_slice(&creates[1].body).unwrap();
    assert!(second.to_string().contains("NVIDIA RTX A4000"), "{second}");
    assert_eq!(v["terminated"], json!(true));
}

/// When no card of the list has a free machine the run creates nothing, reserves nothing and names the cards it tried.
#[test]
fn no_free_machine_on_any_card_creates_nothing() {
    let rig = Rig::new(true);
    catalogue(&rig);
    account_routes(&rig, 0.16);
    rig.fixture.clear_route(Method::Post, "/v2/pods");
    rig.fixture.respond(Method::Post, "/v2/pods", 400, &[], NO_MACHINE);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["error"]["code"], "card_unavailable", "{v}");
    let msg = v["error"]["message"].as_str().unwrap();
    assert!(msg.contains("NVIDIA RTX A5000 (COMMUNITY)") && msg.contains("NVIDIA RTX A4000 (SECURE)"), "{msg}");
    assert!(!v["error"]["next_step"].as_str().unwrap().contains("comfy setup"));
    assert!(sent(&rig, Method::Delete).is_empty(), "nothing was made, so nothing is terminated");
    assert_eq!(rig.log().spent_usd(), 0.0, "the reservation is released");
}

/// A failed prompt is reported by its node and exception, not by the start of ComfyUI's raw event list.
#[test]
fn a_render_failure_names_the_node_and_the_exception() {
    let entry = json!({"status": {"status_str": "error", "completed": false, "messages": [
        ["execution_start", {"prompt_id": "p1"}],
        ["execution_cached", {"nodes": ["1", "2"], "prompt_id": "p1"}],
        ["execution_error", {"prompt_id": "p1", "node_id": "51", "node_type": "SyntheticRemoveBackground",
            "exception_type": "torch.OutOfMemoryError", "exception_message": "CUDA out of memory. Tried to allocate 2.00 GiB",
            "current_inputs": {"bg_removal_model": ["synthetic"]}, "traceback": ["line 1", "line 2"]}]
    ]}});
    let m = batch::execution_error_for_test(&entry);
    assert_eq!(m, "node 51 (SyntheticRemoveBackground): torch.OutOfMemoryError: CUDA out of memory. Tried to allocate 2.00 GiB");
    assert_eq!(batch::execution_error_for_test(&json!({"status": {"messages": []}})), "ComfyUI gave no error details");
}

/// The prepared input and the restored picture are kept beside the master when the history lists them, and the record names
/// the seed and the model that made the portrait.
#[test]
fn the_processed_and_restored_stages_are_kept_and_the_seed_is_recorded() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    rig.fixture.clear_route(Method::Get, "/history/pr-1");
    let stages = r#""18":{"images":[{"filename":"gen_marshal_00001.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}]},
            "21":{"images":[{"filename":"gen_marshal_00001.png","subfolder":"hoi4_portraits/1024x1365/processed","type":"output"}]},
            "22":{"images":[{"filename":"gen_marshal_00001.png","subfolder":"hoi4_portraits/1024x1365/restored","type":"output"}]},"#;
    let entry = history_entry("gen_marshal")
        .replace(r#""18":{"images":[{"filename":"gen_marshal_00001.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}]},"#, stages);
    assert!(entry.contains("restored"), "the fixture was rewritten");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], entry);
    rig.fixture.respond(Method::Get, "gen_marshal_00001.png&subfolder=hoi4_portraits%2F1024x1365%2Fprocessed", 200, &[], png());
    rig.fixture.respond(Method::Get, "gen_marshal_00001.png&subfolder=hoi4_portraits%2F1024x1365%2Frestored", 200, &[], png());
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let files = &v["items"][0]["files"];
    for stage in ["processed_png", "restored_png"] {
        let rel = files[stage].as_str().unwrap_or_else(|| panic!("{stage} missing: {files}"));
        assert!(rig.dir.path().join(rel).is_file(), "{rel}");
    }
    assert_eq!(v["items"][0]["seed"], json!(41), "the item's own seed");
    assert_eq!(v["items"][0]["model"], json!("gguf-q8"));
}

/// A text item has no stages before the style, so both are null.
#[test]
fn a_text_item_has_no_processed_or_restored_stage() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["items"][0]["files"]["processed_png"], Value::Null);
    assert_eq!(v["items"][0]["files"]["restored_png"], Value::Null);
}

/// Before every item after the first the run asks ComfyUI to unload its models, so a later item starts with the GPU's
/// memory free.
#[test]
fn every_item_after_the_first_starts_with_the_memory_freed() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_a", "gen_b", "gen_c"]);
    let list = write_list(&rig, json!([item("gen_a", "country_leader"), item("gen_b", "army"), item("gen_c", "advisor")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let calls: Vec<String> = rig
        .fixture
        .requests()
        .iter()
        .filter(|r| r.method == Method::Post && (r.url.ends_with("/free") || r.url.ends_with("/prompt")))
        .map(|r| if r.url.ends_with("/free") { "free".to_string() } else { "prompt".to_string() })
        .collect();
    assert_eq!(calls, ["prompt", "free", "prompt", "free", "prompt"], "{calls:?}");
    let body = rig.fixture.requests().into_iter().find(|r| r.url.ends_with("/free")).unwrap().body;
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, json!({"unload_models": true, "free_memory": true}));
}

fn solid(c: [u8; 3]) -> Vec<u8> {
    encode_png(&Rgba::filled(1024, 1365, [c[0], c[1], c[2], 255])).unwrap()
}

fn sheet_of(rig: &Rig, v: &Value) -> Rgba {
    let rel = v["sheet"].as_str().unwrap_or_else(|| panic!("no sheet: {v}"));
    assert!(rel.ends_with("contact-sheet.png"));
    let bytes = std::fs::read(rig.dir.path().join(rel)).unwrap();
    pixels::decode(&bytes, Some("sheet.png"), pixels::DecodeLimits::default()).unwrap().0
}

/// The colour at the middle of panel `col` of row `row`.
fn centre(sheet: &Rgba, v: &Value, row: u32, col: u32) -> [u8; 3] {
    use batch::sheet::{first_row_y, panel_x, CAPTION_H, PANEL_H, PANEL_W, ROW_STEP};
    let p = sheet.px(panel_x(col) + PANEL_W / 2, first_row_y(v) + row * ROW_STEP + CAPTION_H + PANEL_H / 2);
    [p[0], p[1], p[2]]
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2)
}

fn write_photo(rig: &Rig) {
    std::fs::create_dir_all(rig.dir.path().join("sources")).unwrap();
    std::fs::write(rig.dir.path().join("sources/p.png"), encode_png(&Rgba::filled(300, 400, [9, 9, 9, 255])).unwrap()).unwrap();
}

fn photo_item() -> Value {
    json!({"id": "gen_photo", "mode": "source", "source": "sources/p.png", "name": "gen_photo", "out": "gfx/leaders/AAA",
        "role": "country_leader", "prompt": "a stern general, naïve wording"})
}

/// A photo row shows the processed input, the restored stage and the final one, in that order. A text row shows only its final
/// picture, and the places of the other two stay background.
#[test]
fn the_contact_sheet_has_three_panels_for_a_photo_and_one_for_a_text_item() {
    use batch::sheet::{sheet_width, BACKGROUND};
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_photo", "gen_text"]);
    write_photo(&rig);
    let stages = |n: &str| {
        history_entry(n).replace(
            &format!(r#""18":{{"images":[{{"filename":"{n}_00001.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}}]}},"#),
            &format!(
                r#""18":{{"images":[{{"filename":"{n}_00001.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}}]}},
                "21":{{"images":[{{"filename":"{n}_00001.png","subfolder":"hoi4_portraits/1024x1365/processed","type":"output"}}]}},
                "22":{{"images":[{{"filename":"{n}_00001.png","subfolder":"hoi4_portraits/1024x1365/restored","type":"output"}}]}},"#
            ),
        )
    };
    rig.fixture.clear_route(Method::Get, "/history/pr-1");
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], stages("gen_photo"));
    rig.fixture.respond(Method::Get, "/history/pr-1", 200, &[], history_entry("gen_text"));
    for n in ["gen_photo", "gen_text"] {
        rig.fixture.clear_route(Method::Get, &format!("{n}_00001.png&subfolder=hoi4_portraits%2F1024x1365"));
    }
    let master = |n: &str, c: [u8; 3]| {
        rig.fixture.respond(Method::Get, &format!("{n}_00001.png&subfolder=hoi4_portraits%2F1024x1365&type=output"), 200, &[], solid(c))
    };
    master("gen_photo", [0, 0, 255]);
    master("gen_text", [255, 255, 0]);
    rig.fixture.respond(Method::Get, "gen_photo_00001.png&subfolder=hoi4_portraits%2F1024x1365%2Fprocessed", 200, &[], solid([255, 0, 0]));
    rig.fixture.respond(Method::Get, "gen_photo_00001.png&subfolder=hoi4_portraits%2F1024x1365%2Frestored", 200, &[], solid([0, 255, 0]));
    let list = write_list(&rig, json!([photo_item(), item("gen_text", "advisor")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert!(v.get("sheet_error").is_none(), "{v}");
    let sheet = sheet_of(&rig, &v);
    assert_eq!(sheet.width, 336 + 3 * 315 + 5 * 16);
    assert_eq!(sheet.width, sheet_width());
    assert!(near(centre(&sheet, &v, 0, 0), [255, 0, 0]), "processed input first: {:?}", centre(&sheet, &v, 0, 0));
    assert!(near(centre(&sheet, &v, 0, 1), [0, 255, 0]), "restored second: {:?}", centre(&sheet, &v, 0, 1));
    assert!(near(centre(&sheet, &v, 0, 2), [0, 0, 255]), "final third: {:?}", centre(&sheet, &v, 0, 2));
    assert!(near(centre(&sheet, &v, 1, 0), [255, 255, 0]), "the text item's final is its first panel: {:?}", centre(&sheet, &v, 1, 0));
    for col in [1, 2] {
        assert!(near(centre(&sheet, &v, 1, col), [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]]), "no empty box for a text item, column {col}");
    }
    // the sheet is a picture a person can look at: keep one for the review
    if let Ok(out) = std::env::var("SHEET_TEST_COPY") {
        std::fs::copy(rig.dir.path().join(v["sheet"].as_str().unwrap()), out).unwrap();
    }
}

/// A failed photo item has three outlined empty boxes, and the run still names its sheet.
#[test]
fn a_failed_photo_item_shows_outlined_boxes_and_the_run_still_has_a_sheet() {
    use batch::sheet::{first_row_y, panel_x, CAPTION_H, ROW_STEP};
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &[]);
    write_photo(&rig);
    rig.fixture.clear_route(Method::Post, "/prompt");
    rig.fixture.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"pr-0","node_errors":{"7":{"errors":["bad"]}}}"#);
    let list = write_list(&rig, json!([photo_item()]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["items"][0]["error"]["code"], "workflow_rejected");
    let sheet = sheet_of(&rig, &v);
    for col in 0..3 {
        let p = sheet.px(panel_x(col), first_row_y(&v) + CAPTION_H);
        assert_eq!([p[0], p[1], p[2]], [80, 80, 80], "the outline of box {col}");
        let c = centre(&sheet, &v, 0, col);
        assert_eq!(c, [28, 28, 30], "box {col} is empty");
    }
    assert_eq!(sheet.height, first_row_y(&v) + ROW_STEP + 16);
}

/// A sheet that cannot be written is reported beside the run and never fails it.
#[test]
fn a_sheet_that_cannot_be_written_does_not_fail_the_run() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    // a folder where the sheet's file should be
    std::fs::create_dir_all(rig.dir.path().join(".hoi4-imagegen/batch/contact-sheet.png")).unwrap();
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["sheet"], Value::Null);
    assert!(v["sheet_error"].as_str().unwrap().contains("contact-sheet.png"), "{v}");
}

// ---- variants over the shipped workflow ----

use super::variant::{self, VariantCommand};

fn vcmd(rig: &Rig, c: VariantCommand) -> Value {
    variant::command(&rig.ctx(), &c)
}

fn vset(rig: &Rig, name: &str, changes: &[&str], mode: Option<&str>) -> Value {
    vcmd(
        rig,
        VariantCommand::Set {
            name: name.into(),
            changes: changes.iter().map(|s| s.to_string()).collect(),
            mode: mode.map(str::to_string),
            note: None,
        },
    )
}

fn posted(rig: &Rig) -> Vec<Value> {
    rig.fixture
        .requests()
        .into_iter()
        .filter(|r| r.url.ends_with("/prompt"))
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["prompt"].clone())
        .collect()
}

#[test]
fn the_variant_commands_make_edit_list_show_reset_and_remove_a_variant() {
    let rig = Rig::new(false);
    let v = vset(&rig, "grim", &["steps=8", "negative_prompt=smiling"], Some("text_to_image"));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["variant"]["mode"], "text_to_image");
    assert!(rig.dir.path().join(".hoi4-imagegen/variants/grim.json").is_file(), "it lives in the project");
    let l = vcmd(&rig, VariantCommand::List);
    assert_eq!(l["variants"][0]["name"], "grim");
    assert_eq!(l["variants"][0]["changes"], 2);
    // beside the defaults of a workflow file
    let wf = rig.dir.path().join("wf.json");
    std::fs::write(&wf, t2i_workflow().to_string()).unwrap();
    let s = vcmd(&rig, VariantCommand::Show { name: "grim".into(), workflow: Some(wf) });
    assert_eq!(s["shown"][0]["value"], 8);
    assert_eq!(s["shown"][0]["default"], 4);
    let s = vcmd(&rig, VariantCommand::Show { name: "grim".into(), workflow: None });
    assert!(s["defaults_note"].as_str().unwrap().contains("Pod at run time"));
    assert!(s["shown"][0].get("default").is_none());
    let t = variant::text(&s);
    assert!(t.contains("steps = 8"), "{t}");
    // the mode cannot change, a bad control changes nothing
    assert_eq!(vset(&rig, "grim", &["steps=9"], Some("source"))["error"]["code"], "variant_mode");
    let bad = vset(&rig, "grim", &["steps=9", "nonsense=1"], None);
    assert_eq!(bad["error"]["code"], "unknown_control");
    assert_eq!(vcmd(&rig, VariantCommand::Show { name: "grim".into(), workflow: None })["variant"]["changes"][0]["value"], 8, "refused as a whole");
    assert_eq!(vset(&rig, "Bad Name", &["steps=9"], None)["error"]["code"], "bad_variant_name");
    let u = vcmd(&rig, VariantCommand::Unset { name: "grim".into(), controls: vec!["negative_prompt".into()] });
    assert_eq!(u["variant"]["changes"].as_array().unwrap().len(), 1);
    let r = vcmd(&rig, VariantCommand::Reset { name: "grim".into() });
    assert_eq!(r["variant"]["changes"], json!([]));
    assert_eq!(vcmd(&rig, VariantCommand::Remove { name: "grim".into() })["ok"], json!(true));
    assert_eq!(vcmd(&rig, VariantCommand::Reset { name: "grim".into() })["error"]["code"], "variant_missing");
    assert!(rig.fixture.requests().is_empty(), "variants make no request");
    let c = vcmd(&rig, VariantCommand::Controls);
    assert!(c["controls"].as_array().unwrap().iter().any(|x| x["name"] == "style_prompt" && x["targets"][0]["node"] == "37"));
}

#[test]
fn a_run_with_one_variant_item_posts_the_change_and_records_the_variant_and_the_seed() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_plain", "gen_grim"]);
    assert_eq!(vset(&rig, "grim", &["steps=9", "negative_prompt=smiling", "seed=77"], Some("text_to_image"))["ok"], json!(true));
    let mut second = item("gen_grim", "advisor");
    second["variant"] = json!("grim");
    let list = write_list(&rig, json!([item("gen_plain", "country_leader"), second]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let g = posted(&rig);
    assert_eq!(g[0]["11"]["inputs"]["steps"], 4, "the item with no variant carries the default");
    assert_eq!(g[0]["8"]["inputs"]["text"], "");
    assert_eq!(g[1]["11"]["inputs"]["steps"], 9);
    assert_eq!(g[1]["8"]["inputs"]["text"], "smiling");
    assert_eq!(g[1]["11"]["inputs"]["seed"], 41, "the item's own seed wins over the variant's");
    assert_eq!(v["items"][0]["variant"], Value::Null);
    assert_eq!(v["items"][0]["seed"], 41);
    assert_eq!(v["items"][1]["variant"]["name"], "grim");
    assert_eq!(v["items"][1]["variant"]["changes"].as_array().unwrap().len(), 3, "the record holds every change");
    assert_eq!(v["items"][1]["variant"]["changes"][0], json!({"control": "steps", "node": "11", "class": "KSampler", "input": "steps", "value": 9}));
    assert_eq!(v["items"][1]["seed"], 41);
    assert_eq!(v["terminated"], json!(true));
    // the shipped workflow on the Pod was only read: both items start from the same defaults
    assert_eq!(g[0]["13"]["inputs"]["source_filename"], "gen_plain.png");
}

#[test]
fn the_default_variant_of_a_run_serves_the_items_of_its_mode_and_the_sheet_names_it() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_a", "gen_b"]);
    assert_eq!(vset(&rig, "grim", &["steps=9", "seed=77"], Some("text_to_image"))["ok"], json!(true));
    let mut b = item("gen_b", "advisor");
    b.as_object_mut().unwrap().remove("seed");
    let list = write_list(&rig, json!([item("gen_a", "country_leader"), b]));
    let mut a = run_args(Some(list));
    a.variant = Some("grim".into());
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["variant"], "grim");
    assert_eq!(v["items"][0]["variant"]["name"], "grim");
    assert_eq!(v["items"][1]["seed"], 77, "with no seed of its own the item takes the variant's, and the record says so");
    let g = posted(&rig);
    assert!(g.iter().all(|x| x["11"]["inputs"]["steps"] == 9));
    assert!(v["sheet"].is_string(), "{v}");
}

#[test]
fn a_default_variant_of_another_mode_is_skipped_and_the_result_says_so() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_a"]);
    assert_eq!(vset(&rig, "photo", &["steps=9"], Some("source"))["ok"], json!(true));
    let list = write_list(&rig, json!([item("gen_a", "country_leader")]));
    let mut a = run_args(Some(list));
    a.variant = Some("photo".into());
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(v["items"][0]["variant"], Value::Null);
    assert_eq!(v["items"][0]["variant_skipped"], "photo");
    assert_eq!(posted(&rig)[0]["11"]["inputs"]["steps"], 4);
}

#[test]
fn a_variant_whose_input_is_gone_from_the_pinned_workflow_fails_its_item_and_the_run_goes_on() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_ok"]);
    assert_eq!(vset(&rig, "old", &["steps=9"], Some("text_to_image"))["ok"], json!(true));
    // a pin change took the node away: the file now names node 12, which the workflow does not have
    let p = rig.dir.path().join(".hoi4-imagegen/variants/old.json");
    let mut f: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    f["changes"][0]["node"] = json!("12");
    std::fs::write(&p, serde_json::to_string(&f).unwrap()).unwrap();
    let mut stale = item("gen_stale", "advisor");
    stale["variant"] = json!("old");
    let list = write_list(&rig, json!([stale, item("gen_ok", "country_leader")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["items"][0]["ok"], json!(false));
    assert_eq!(v["items"][0]["error"]["code"], "variant_stale", "{v}");
    assert!(v["items"][0]["error"]["message"].as_str().unwrap().contains("no node 12"));
    assert_eq!(v["items"][1]["ok"], json!(true), "the run goes on");
    assert_eq!(posted(&rig).len(), 1, "the stale item was never sent");
    assert_eq!(v["terminated"], json!(true));
}

#[test]
fn a_list_that_names_a_missing_or_wrong_mode_variant_fails_the_check_and_creates_nothing() {
    let rig = Rig::new(true);
    assert_eq!(vset(&rig, "photo", &["steps=9"], Some("source"))["ok"], json!(true));
    let mut missing = item("gen_a", "country_leader");
    missing["variant"] = json!("nothing");
    let mut wrong = item("gen_b", "advisor");
    wrong["variant"] = json!("photo");
    let mut badname = item("gen_c", "advisor");
    badname["variant"] = json!("../x");
    let list = write_list(&rig, json!([missing, wrong, badname]));
    let c = batch::check(
        &rig.ctx(),
        &CheckArgs { list: Some(list.clone()), example: false, overwrite: false, card: None, variant: None, candidates: None },
    );
    assert_eq!(c["items"][0]["error"]["code"], "variant_missing");
    assert_eq!(c["items"][1]["error"]["code"], "variant_mode");
    assert_eq!(c["items"][2]["error"]["code"], "bad_variant_name");
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list.clone())));
    assert_eq!(v["error"]["code"], "list_invalid");
    assert!(sent(&rig, Method::Post).is_empty() && sent(&rig, Method::Delete).is_empty(), "no Pod was made");
    // a default variant that cannot be read stops the run before anything is created
    let mut a = run_args(Some(list));
    a.variant = Some("nothing".into());
    assert_eq!(batch::run_batch(&rig.ctx(), &a)["error"]["code"], "variant_missing");
    assert!(sent(&rig, Method::Post).is_empty());
}

// ---- candidates: how many of the three style candidates a source item renders and shows

const SEEDS: [u64; 3] = [757254001619850, 629907966167866, 42];
const CANDIDATE_COLOURS: [[u8; 3]; 3] = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];

/// The history of a finished source prompt as the real workflow saves it: the masters of the three candidates (nodes 63, 67
/// and 71, each with its own file name), their game PNGs and DDS files.
fn source_history(name: &str) -> String {
    let mut outputs = Vec::new();
    for (node, stage) in [("21", "processed"), ("22", "restored")] {
        outputs.push(format!(
            r#""{node}":{{"images":[{{"filename":"{name}_{stage}_00001.png","subfolder":"hoi4_portraits/1024x1365/{stage}","type":"output"}}]}}"#
        ));
    }
    for (i, (png, small, dds)) in [("63", "64", "65"), ("67", "68", "69"), ("71", "72", "73")].into_iter().enumerate() {
        let f = format!("{name}_c{}_00001", i + 1);
        outputs.push(format!(r#""{png}":{{"images":[{{"filename":"{f}.png","subfolder":"hoi4_portraits/1024x1365","type":"output"}}]}}"#));
        outputs.push(format!(r#""{small}":{{"images":[{{"filename":"{f}.png","subfolder":"hoi4_portraits/156x210","type":"output"}}]}}"#));
        outputs.push(format!(r#""{dds}":{{"hoi4_dds":[{{"filename":"{f}.dds","subfolder":"hoi4_portraits/156x210/dds","type":"output"}}]}}"#));
    }
    format!(r#"{{"{PROMPT_ID}":{{"status":{{"status_str":"success","completed":true}},"outputs":{{{}}}}}}}"#, outputs.join(","))
}

/// The routes for the items of a source run, in the order they run: the Pod's history answer and the files of each one. The
/// candidates are plain colours.
fn source_routes(rig: &Rig, names: &[&str]) {
    proxy_routes(rig, &[]);
    for n in names {
        source_item_routes(rig, n, &|i| solid(CANDIDATE_COLOURS[i]), &solid([60, 60, 60]));
    }
}

/// One source item's history and files: candidate `i` is `pic(i)`, and the processed and restored stages are `stage`.
fn source_item_routes(rig: &Rig, n: &str, pic: &dyn Fn(usize) -> Vec<u8>, stage: &[u8]) {
    let f = &rig.fixture;
    f.respond(Method::Get, "/history/pr-1", 200, &[], source_history(n));
    for s in ["processed", "restored"] {
        f.respond(Method::Get, &format!("{n}_{s}_00001.png&subfolder=hoi4_portraits%2F1024x1365%2F{s}"), 200, &[], stage.to_vec());
    }
    for i in 0..3 {
        let file = format!("{n}_c{}_00001", i + 1);
        f.respond(Method::Get, &format!("{file}.png&subfolder=hoi4_portraits%2F1024x1365"), 200, &[], pic(i));
        f.respond(Method::Get, &format!("{file}.png&subfolder=hoi4_portraits%2F156x210&"), 200, &[], png());
        f.respond(Method::Get, &format!("{file}.dds&subfolder=hoi4_portraits%2F156x210%2Fdds"), 200, &[], game_dds());
    }
}

fn photo(id: &str) -> Value {
    json!({"id": id, "mode": "source", "source": "sources/p.png", "name": id, "out": "gfx/leaders/AAA", "role": "country_leader"})
}

fn node_ids(g: &Value) -> Vec<String> {
    let mut v: Vec<String> = g.as_object().unwrap().keys().cloned().collect();
    v.sort_by_key(|k| k.parse::<u32>().unwrap());
    v
}

/// The default is one candidate, because the other two were thrown away: the posted graph has none of their nodes, and the
/// background replacement takes the first decode.
#[test]
fn one_candidate_is_the_default_and_the_other_two_are_never_posted() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    source_routes(&rig, &["gen_photo"]);
    write_photo(&rig);
    let list = write_list(&rig, json!([photo("gen_photo")]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let g = &posted(&rig)[0];
    for n in ["45", "46", "47", "48", "49", "50", "56", "57", "58", "59", "60", "61", "66", "67", "68", "69", "70", "71", "72", "73", "81", "82"] {
        assert!(g.get(n).is_none(), "node {n} must not be posted");
    }
    assert_eq!(g["52"]["inputs"]["image"], json!(["44", 0]));
    assert_eq!(node_ids(g).len(), node_ids(&source_workflow()).len() - 22);
    let it = &v["items"][0];
    assert_eq!(it["candidates"], 1);
    assert_eq!(it["files"]["candidates"], json!([{"index": 1, "seed": SEEDS[0], "master_png": ".hoi4-imagegen/batch/gen_photo_candidate1.png"}]));
    assert_eq!(it["files"]["master_png"], ".hoi4-imagegen/batch/gen_photo_master.png");
    assert_eq!(v["candidates"], 1);
    assert!(rig.dir.path().join(".hoi4-imagegen/batch/gen_photo_candidate1.png").is_file());
    assert!(rig.dir.path().join("gfx/leaders/AAA/gen_photo.dds").is_file());
    assert_eq!(sheet_of(&rig, &v).width, batch::sheet::sheet_width());
}

/// Three candidates post the whole graph, the record and the sheet carry all three with their seeds, and candidate 1 is still
/// the item's master.
#[test]
fn three_candidates_post_the_full_graph_and_the_record_and_the_sheet_carry_all_three() {
    use batch::sheet::{sheet_width_for, BACKGROUND};
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    source_routes(&rig, &["gen_photo"]);
    write_photo(&rig);
    let mut it = photo("gen_photo");
    it["candidates"] = json!(3);
    let list = write_list(&rig, json!([it]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["ok"], json!(true), "{v}");
    let g = &posted(&rig)[0];
    assert_eq!(node_ids(g), node_ids(&source_workflow()), "the whole graph");
    assert_eq!(g["52"]["inputs"]["image"], json!(["50", 0]));
    let item = &v["items"][0];
    assert_eq!(item["candidates"], 3);
    let list = item["files"]["candidates"].as_array().unwrap();
    assert_eq!(list.len(), 3);
    for (i, c) in list.iter().enumerate() {
        assert_eq!(c["index"], i + 1);
        assert_eq!(c["seed"], SEEDS[i]);
        let rel = c["master_png"].as_str().unwrap();
        assert_eq!(rel, format!(".hoi4-imagegen/batch/gen_photo_candidate{}.png", i + 1));
        let bytes = std::fs::read(rig.dir.path().join(rel)).unwrap();
        let px = pixels::decode(&bytes, Some("c.png"), pixels::DecodeLimits::default()).unwrap().0.px(500, 500);
        assert!(near([px[0], px[1], px[2]], CANDIDATE_COLOURS[i]), "candidate {} holds its own picture", i + 1);
    }
    // candidate 1 is the item's master, and the game PNG and DDS are the first candidate's
    let master = std::fs::read(rig.dir.path().join(item["files"]["master_png"].as_str().unwrap())).unwrap();
    assert_eq!(master, std::fs::read(rig.dir.path().join(list[0]["master_png"].as_str().unwrap())).unwrap());
    assert_eq!(item["seed"], SEEDS[0]);
    // the sheet: processed input, restored, then three finals, so it is two panels wider
    let sheet = sheet_of(&rig, &v);
    assert_eq!(sheet.width, sheet_width_for(5));
    assert_eq!(sheet.width, 336 + 5 * 315 + 7 * 16);
    for (i, c) in CANDIDATE_COLOURS.iter().enumerate() {
        assert!(near(centre(&sheet, &v, 0, 2 + i as u32), *c), "final column {} shows candidate {}", i, i + 1);
    }
    assert!(!near(centre(&sheet, &v, 0, 2), [BACKGROUND[0], BACKGROUND[1], BACKGROUND[2]]));
}

/// `--candidates 2` joins the first two decodes, and removes only the third candidate's nodes.
#[test]
fn two_candidates_by_the_run_flag_post_the_graph_without_the_third() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    source_routes(&rig, &["gen_photo"]);
    write_photo(&rig);
    let list = write_list(&rig, json!([photo("gen_photo")]));
    let mut a = run_args(Some(list));
    a.candidates = Some(2);
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["ok"], json!(true), "{v}");
    let g = &posted(&rig)[0];
    for n in ["47", "48", "50", "59", "60", "61", "70", "71", "72", "73", "82"] {
        assert!(g.get(n).is_none(), "node {n} must not be posted");
    }
    for n in ["45", "46", "49", "56", "57", "58", "66", "67", "68", "69", "81"] {
        assert!(g.get(n).is_some(), "node {n} is posted");
    }
    assert_eq!(g["52"]["inputs"]["image"], json!(["49", 0]));
    let files = &v["items"][0]["files"]["candidates"];
    assert_eq!(files.as_array().unwrap().len(), 2);
    assert_eq!(files[1]["seed"], SEEDS[1]);
    assert_eq!(v["candidates"], 2, "the run's own default is recorded");
}

/// The item's count wins over its variant's, which wins over the run's flag, which wins over the default. Every item starts
/// from the shipped graph, whatever an earlier item removed from its own copy.
#[test]
fn an_items_own_count_beats_its_variant_which_beats_the_run_flag() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    source_routes(&rig, &["gen_a", "gen_b", "gen_c", "gen_d"]);
    write_photo(&rig);
    assert_eq!(vset(&rig, "two", &["candidates=2"], Some("source"))["ok"], json!(true));
    let (mut b, mut c, mut d) = (photo("gen_b"), photo("gen_c"), photo("gen_d"));
    b["candidates"] = json!(1);
    c["variant"] = json!("two");
    d["variant"] = json!("two");
    d["candidates"] = json!(3);
    let list = write_list(&rig, json!([photo("gen_a"), b, c, d]));
    let mut a = run_args(Some(list));
    a.candidates = Some(3);
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["ok"], json!(true), "{v}");
    let counts: Vec<u64> = v["items"].as_array().unwrap().iter().map(|i| i["candidates"].as_u64().unwrap()).collect();
    assert_eq!(counts, [3, 1, 2, 3], "run flag, item, variant, item over variant");
    let full = node_ids(&source_workflow()).len();
    let sizes: Vec<usize> = posted(&rig).iter().map(|g| node_ids(g).len()).collect();
    assert_eq!(sizes, [full, full - 22, full - 11, full], "the fourth item is whole again after two were cut");
    let lens: Vec<usize> = v["items"].as_array().unwrap().iter().map(|i| i["files"]["candidates"].as_array().unwrap().len()).collect();
    assert_eq!(lens, [3, 1, 2, 3]);
    assert_eq!(v["items"][2]["variant"]["name"], "two");
    assert_eq!(sheet_of(&rig, &v).width, batch::sheet::sheet_width_for(5));
}

/// A workflow that has lost a node the rewiring needs fails that item with `variant_stale`, sends nothing for it, and the run
/// goes on with the next.
#[test]
fn a_workflow_without_node_49_fails_a_two_candidate_item_as_variant_stale() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    source_routes(&rig, &["gen_ok"]);
    write_photo(&rig);
    let mut cut = source_workflow();
    cut.as_object_mut().unwrap().remove("49");
    rig.fixture.clear_route(Method::Get, "hoi4_portraits%2Fhoi4_portrait_source.api.json");
    rig.fixture.respond(Method::Get, "hoi4_portraits%2Fhoi4_portrait_source.api.json", 200, &[], cut.to_string());
    let mut two = photo("gen_two");
    two["candidates"] = json!(2);
    // three candidates leave the graph as it is, so that item does not read node 49 at all
    let mut three = photo("gen_ok");
    three["candidates"] = json!(3);
    let list = write_list(&rig, json!([two, three]));
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["items"][0]["ok"], json!(false));
    assert_eq!(v["items"][0]["error"]["code"], "variant_stale", "{v}");
    assert!(v["items"][0]["error"]["message"].as_str().unwrap().contains("node 49"), "{v}");
    assert_eq!(posted(&rig).len(), 1, "the stale item was never sent");
    assert_eq!(v["items"][1]["ok"], json!(true), "three candidates do not rewire anything");
    assert_eq!(v["terminated"], json!(true));
}

#[test]
fn the_check_takes_the_flag_and_names_an_item_with_a_bad_count() {
    let rig = Rig::new(false);
    write_photo(&rig);
    let mut text_item = item("gen_t", "advisor");
    text_item["candidates"] = json!(2);
    let (mut zero, mut four, mut word) = (photo("gen_z"), photo("gen_f"), photo("gen_w"));
    zero["candidates"] = json!(0);
    four["candidates"] = json!(4);
    word["candidates"] = json!("many");
    let mut fine = photo("gen_ok");
    fine["candidates"] = json!(2);
    let list = write_list(&rig, json!([text_item, zero, four, word, fine]));
    let c =
        batch::check(&rig.ctx(), &CheckArgs { list: Some(list), example: false, overwrite: false, card: None, variant: None, candidates: Some(2) });
    let codes: Vec<&str> = (0..5).map(|i| c["items"][i]["error"]["code"].as_str().unwrap_or("")).collect();
    assert_eq!(codes, ["bad_candidates", "bad_candidates", "bad_candidates", "bad_candidates", ""], "{c}");
    assert!(c["items"][0]["error"]["message"].as_str().unwrap().contains("only applies to a source item"));
    assert_eq!(c["candidates"], 2);
    assert!(!c["items"][0]["error"]["next_step"].as_str().unwrap().is_empty());
    let none = batch::check(&rig.ctx(), &CheckArgs { list: None, example: true, overwrite: false, card: None, variant: None, candidates: None });
    assert_eq!(none["candidates"], 1, "the default on RunPod");
    let bad = batch::check(&rig.ctx(), &CheckArgs { list: None, example: true, overwrite: false, card: None, variant: None, candidates: Some(5) });
    assert_eq!(bad["error"]["code"], "bad_candidates");
}

/// A head and shoulders on a vertical gradient, 1024 x 1365, tinted by `tint`: a stand-in with the proportions of a portrait.
fn fake_portrait(tint: [u8; 3]) -> Vec<u8> {
    let (w, h) = (1024u32, 1365u32);
    let mut img = Rgba::filled(w, h, [0, 0, 0, 255]);
    for y in 0..h {
        let t = y as f32 / h as f32;
        for x in 0..w {
            let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32| ((x as f32 - cx) / rx).powi(2) + ((y as f32 - cy) / ry).powi(2) <= 1.0;
            let c = if ellipse(512.0, 520.0, 190.0, 250.0) {
                [214, 170, 140]
            } else if ellipse(512.0, 1300.0, 470.0, 480.0) {
                [tint[0] / 2, tint[1] / 2, tint[2] / 2]
            } else {
                [(tint[0] as f32 * (1.0 - 0.5 * t)) as u8, (tint[1] as f32 * (1.0 - 0.5 * t)) as u8, (tint[2] as f32 * (1.0 - 0.5 * t)) as u8]
            };
            img.set_px(x, y, [c[0], c[1], c[2], 255]);
        }
    }
    encode_png(&img).unwrap()
}

/// A sheet that looks like a real run's: long values in the header and the labels, a long prompt, a text row and a failed row.
/// `SHEET_FONT_COPY=<file>` keeps the picture for the review.
#[test]
fn a_sheet_with_the_values_of_a_real_run_wraps_between_values_and_never_inside_one() {
    use batch::sheet::sheet_width_for;
    let rig = Rig::new(true);
    account_routes(&rig, 0.17);
    proxy_routes(&rig, &[]);
    write_photo(&rig);
    source_item_routes(
        &rig,
        "gen_zhukov_grim",
        &|i| fake_portrait([[90, 110, 70], [110, 90, 70], [70, 90, 110]][i]),
        &fake_portrait([120, 120, 110]),
    );
    text_routes(&rig, "gen_bear_marshal");
    assert_eq!(vset(&rig, "grim_muted_northern_front_palette", &["steps=6", "style_strength=0.8"], Some("source"))["ok"], json!(true));
    let mut a = photo("gen_zhukov_grim");
    a["candidates"] = json!(3);
    a["variant"] = json!("grim_muted_northern_front_palette");
    a["prompt"] =
        json!("a stern marshal in a grey greatcoat with a fur hat, three rows of medals, looking slightly to the left, winter light, no smile");
    let mut b = item("gen_bear_marshal", "advisor");
    b["prompt"] = json!("hoi4_portrait style, a soviet soldier with the head of a brown bear wearing a soviet hat, ears still visible. No military uniform decorations.");
    let mut c = photo("gen_unreadable_source_with_a_very_long_name_that_cannot_fit");
    c["role"] = json!("operative");
    let list = write_list(&rig, json!([a, b, c]));
    rig.fixture.clear_route(Method::Post, "/prompt");
    for answer in [
        format!(r#"{{"prompt_id":"{PROMPT_ID}","node_errors":{{}}}}"#),
        format!(r#"{{"prompt_id":"{PROMPT_ID}","node_errors":{{}}}}"#),
        r#"{"prompt_id":"pr-0","node_errors":{"37":{"errors":["the prompt could not be encoded: the text encoder refused an input that is far too long for one line"]}}}"#.to_string(),
    ] {
        rig.fixture.respond(Method::Post, "/prompt", 200, &[], answer);
    }
    let v = batch::run_batch(&rig.ctx(), &run_args(Some(list)));
    assert_eq!(v["items"][0]["ok"], json!(true), "{v}");
    assert_eq!(v["items"][2]["ok"], json!(false));
    let sheet = sheet_of(&rig, &v);
    assert_eq!(sheet.width, sheet_width_for(5));
    if let Ok(out) = std::env::var("SHEET_FONT_COPY") {
        std::fs::copy(rig.dir.path().join(v["sheet"].as_str().unwrap()), out).unwrap();
    }
}

#[test]
fn max_usd_caps_this_run_and_the_saved_cap_caps_all_spending() {
    let rig = Rig::new(true);
    account_routes(&rig, 0.16);
    proxy_routes(&rig, &["gen_marshal"]);
    rig.log().reserve("old", 1.11);
    let mut route = comfy_route::load(rig.dir.path()).unwrap();
    route.remote.max_usd = Some(2.0);
    comfy_route::save(rig.dir.path(), &route).unwrap();
    let list = write_list(&rig, json!([item("gen_marshal", "country_leader")]));
    // 48 minutes at 0.16 an hour is a worst case of 0.13
    let mut a = run_args(Some(list));
    a.max_minutes = 48;
    a.max_usd = Some(0.05);
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "0.13 passes the run's own 0.05: {v}");
    assert!(sent(&rig, Method::Post).is_empty(), "no Pod was created");

    // a saved cap that the earlier spending has used up refuses, and names what was spent and the cap
    route.remote.max_usd = Some(1.20);
    comfy_route::save(rig.dir.path(), &route).unwrap();
    a.max_usd = Some(0.30);
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["error"]["code"], "spend_cap_reached", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(message.contains("comfy cap") && message.contains("1.11") && message.contains("1.20"), "{message}");
    assert!(sent(&rig, Method::Post).is_empty());

    route.remote.max_usd = Some(2.0);
    comfy_route::save(rig.dir.path(), &route).unwrap();
    let v = batch::run_batch(&rig.ctx(), &a);
    assert_eq!(v["ok"], json!(true), "1.11 spent earlier does not count against this run's 0.30: {v}");
}
