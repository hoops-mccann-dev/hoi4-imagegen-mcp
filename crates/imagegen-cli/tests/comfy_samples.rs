//! The `docs/samples/comfy/*.json` objects, each made by the real `hoi4-imagegen` binary against synthetic answers from a
//! loopback server. HOI4 Agentic Setup's tests copy these files, so they must match what the binary prints.
//!
//! The answers are SYNTHETIC, written from RunPod's and ComfyUI's documented shapes, not recorded from RunPod, and they are replaced by recorded real answers after the first real run.
//! RunPod calls reach the loopback
//! server through `HOI4_IMAGEGEN_RUNPOD_BASE_URL`, which accepts only a loopback address. Nothing leaves the machine.
//!
//! The port of the loopback server and the measured seconds change from run to run, so they are written as 8188 and
//! 1.0 in the samples. Run with `UPDATE_SAMPLES=1` once to write the files after a deliberate change.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use imagegen_providers::comfy_route::{JobLog, ProgressWriter};
use serde_json::{json, Value};

type Answers = Arc<Mutex<Vec<(String, String, Vec<(u16, String)>)>>>;

/// A loopback server that answers each route with its queue of answers, the last one repeated.
struct Server {
    port: u16,
}

/// One route: method, path and its answers (status, body).
type Route<'a> = (&'a str, &'a str, Vec<(u16, String)>);

impl Server {
    fn start(routes: Vec<Route<'_>>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let answers: Answers = Arc::new(Mutex::new(routes.into_iter().map(|(m, p, a)| (m.to_string(), p.to_string(), a)).collect()));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let mut length = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            length = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let (status, text) = {
                    let mut all = answers.lock().unwrap();
                    match all.iter_mut().filter(|(m, p, _)| *m == method && path.starts_with(p.as_str())).max_by_key(|(_, p, _)| p.len()) {
                        Some((_, _, queue)) => {
                            if queue.len() > 1 {
                                queue.remove(0)
                            } else {
                                queue[0].clone()
                            }
                        }
                        None => (404, r#"{"error":"no recorded answer"}"#.to_string()),
                    }
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Server { port }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

/// A loopback port where nothing listens.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

const KEY: &str = "rp-synthetic-key-0123456789";
const EP: &str = "ep-synthetic-1";

fn png() -> Vec<u8> {
    // a 1x1 grey PNG
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3A, 0x7E, 0x9B, 0x55, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x68, 0x00,
        0x00, 0x00, 0x82, 0x00, 0x81, 0x77, 0xCD, 0x72, 0xB6, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

struct Run {
    dir: tempfile::TempDir,
}

impl Run {
    fn new(route: Value) -> Run {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join(".work");
        std::fs::create_dir_all(&base).unwrap();
        let dir = tempfile::Builder::new().prefix("cs").tempdir_in(base).unwrap();
        std::fs::create_dir_all(dir.path().join("comfy")).unwrap();
        std::fs::create_dir_all(dir.path().join("mod")).unwrap();
        std::fs::write(dir.path().join("comfy").join("route.json"), serde_json::to_vec_pretty(&route).unwrap()).unwrap();
        Run { dir }
    }

    /// The folder that holds the route file, the baseline, the job log and the progress file.
    fn comfy_dir(&self) -> PathBuf {
        self.dir.path().join("comfy")
    }

    /// A workflow whose checkpoint the worker image does not carry, so there is a download to install.
    fn custom_workflow(&self) {
        let text = imagegen_providers::comfy_route::BUNDLED.iter().find(|(n, _)| *n == "sdxl").unwrap().1;
        let mut t: Value = serde_json::from_str(text).unwrap();
        t["name"] = json!("iron_pact");
        t["models"][0]["file"] = json!("iron_pact_xl.safetensors");
        t["models"][0]["url"] = json!("https://models.example.test/iron_pact_xl.safetensors");
        t["models"][0]["sha256"] = json!("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
        t["models"][0]["bytes"] = json!(6_000_000_000u64);
        t["graph"]["4"]["inputs"]["ckpt_name"] = json!("iron_pact_xl.safetensors");
        let project = self.dir.path().join("mod");
        std::fs::create_dir_all(project.join(".hoi4-imagegen")).unwrap();
        std::fs::write(project.join("iron_pact.json"), t.to_string()).unwrap();
        std::fs::write(project.join(".hoi4-imagegen").join("config.toml"), "[providers.comfyui]\nworkflow = \"iron_pact.json\"\n").unwrap();
    }

    /// The ids that were on the account before this tool made anything: somebody else's.
    fn baseline(&self) {
        let b = imagegen_providers::comfy_route::Baseline {
            saved_at: "2026-12-17T10:00:00Z".into(),
            endpoints: vec!["foreign-ep".into()],
            volumes: vec!["foreign-vol".into()],
            ..Default::default()
        };
        imagegen_providers::comfy_route::save_baseline(&self.comfy_dir(), &b).unwrap();
    }

    /// Run a command and return its plain stdout.
    fn exec_text(&self, args: &[&str], extra_env: &[(&str, String)]) -> String {
        let mut cmd = self.command(extra_env);
        cmd.arg("--project-root").arg(self.dir.path().join("mod")).args(args);
        String::from_utf8_lossy(&cmd.output().unwrap().stdout).to_string()
    }

    fn command(&self, extra_env: &[(&str, String)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_hoi4-imagegen"));
        cmd.env_clear();
        for keep in ["SystemRoot", "SYSTEMROOT", "PATH"] {
            if let Ok(v) = std::env::var(keep) {
                cmd.env(keep, v);
            }
        }
        cmd.env("HOI4_IMAGEGEN_COMFY_DIR", self.comfy_dir());
        cmd.env("HOI4_IMAGEGEN_SETUP_KEYCHAIN", "0");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd
    }

    fn exec(&self, args: &[&str], extra_env: &[(&str, String)]) -> (Value, i32) {
        let mut cmd = self.command(extra_env);
        cmd.arg("--project-root").arg(self.dir.path().join("mod")).args(args);
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("not JSON ({e}): {text} {}", String::from_utf8_lossy(&out.stderr)));
        (v, out.status.code().unwrap_or(-1))
    }
}

/// Write the run-dependent parts the same way every time: loopback ports and measured seconds.
fn normalize(v: &mut Value) {
    match v {
        Value::String(s) => {
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some(i) = rest.find("127.0.0.1:") {
                out.push_str(&rest[..i]);
                out.push_str("127.0.0.1:8188");
                let after = &rest[i + 10..];
                let digits = after.chars().take_while(char::is_ascii_digit).count();
                rest = &after[digits..];
            }
            out.push_str(rest);
            *s = out;
        }
        Value::Object(m) => {
            for key in ["seconds", "elapsed_seconds"] {
                if m.contains_key(key) {
                    m.insert(key.into(), json!(1.0));
                }
            }
            for x in m.values_mut() {
                normalize(x);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(normalize),
        _ => {}
    }
}

fn check(name: &str, mut v: Value) {
    normalize(&mut v);
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/samples/comfy").join(format!("{name}.json"));
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    if std::env::var("UPDATE_SAMPLES").as_deref() == Ok("1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).map(|w| w.replace("\r\n", "\n")).unwrap_or_default();
    if want != text {
        // print the whole sample, so a run without the file (or after a deliberate change) shows what to commit
        println!("===== SAMPLE docs/samples/comfy/{name}.json =====\n{text}===== END {name} =====");
        BAD.lock().unwrap().push(name.to_string());
    }
}

static BAD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn assert_samples_match() {
    let bad = BAD.lock().unwrap().clone();
    assert!(
        bad.is_empty(),
        "these samples are missing or differ from what the binary prints (each is printed above, or run with UPDATE_SAMPLES=1): {bad:?}"
    );
}

fn object_info(files: &[&str]) -> String {
    json!({"CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [files, {}]}}}}).to_string()
}

#[test]
fn samples_match_what_the_binary_prints() {
    // status, local route, the server has the template's model
    let local = Server::start(vec![(
        "GET",
        "/object_info/CheckpointLoaderSimple",
        vec![(200, object_info(&["sd_xl_base_1.0.safetensors", "my_style.safetensors"]))],
    )]);
    // (the sample is made after `comfy use local`, because a local server is looked at only when the user chose it)
    let run = Run::new(json!({"schema": 1}));
    let url = local.url();
    let (_, code) = run.exec(&["comfy", "use", "local", "--endpoint", url.as_str(), "--json"], &[]);
    assert_eq!(code, 0);
    let (v, code) = run.exec(&["comfy", "status", "--json"], &[]);
    assert_eq!((code, v["local"]["reachable"].as_bool()), (0, Some(true)), "{v}");
    check("status-local-reachable", v);

    // status, nothing chosen yet while a ComfyUI server answers: a fresh status never reports the local route
    let local = Server::start(vec![("GET", "/object_info/", vec![(200, object_info(&["sd_xl_base_1.0.safetensors"]))])]);
    let run = Run::new(json!({"schema": 1, "local": {"endpoint": local.url()}}));
    let (v, code) = run.exec(&["comfy", "status", "--json"], &[]);
    assert_eq!((code, v["route"].as_str(), v["local"]["reachable"].clone()), (0, Some("none"), Value::Null), "{v}");
    check("status-fresh", v);

    // status, local route, the model is missing (after `comfy use local`)
    let local = Server::start(vec![("GET", "/object_info/CheckpointLoaderSimple", vec![(200, object_info(&["my_style.safetensors"]))])]);
    let run = Run::new(json!({"schema": 1}));
    let url = local.url();
    let (_, code) = run.exec(&["comfy", "use", "local", "--endpoint", url.as_str(), "--json"], &[]);
    assert_eq!(code, 0);
    let (v, _) = run.exec(&["comfy", "status", "--json"], &[]);
    assert_eq!(v["local"]["missing"], json!(["checkpoints/sd_xl_base_1.0.safetensors"]), "{v}");
    check("status-local-missing-models", v);

    // status, remote route, no key and no endpoint: nothing is called
    let closed = format!("http://127.0.0.1:{}", closed_port());
    let run = Run::new(json!({"schema": 1, "route": "remote", "local": {"endpoint": closed}}));
    let (v, _) = run.exec(&["comfy", "status", "--json"], &[]);
    assert_eq!(v["remote"]["state"], "none", "{v}");
    check("status-remote-none", v);

    // status, remote route, an endpoint with one worker up
    let rp = Server::start(vec![(
        "GET",
        "/v2/ep-synthetic-1/health",
        vec![(200, r#"{"jobs":{"completed":3,"failed":0,"inProgress":1,"inQueue":0,"retried":0},"workers":{"idle":0,"running":1}}"#.into())],
    )]);
    let remote_route = json!({"schema": 1, "route": "remote", "local": {"endpoint": closed},
        "remote": {"endpoint_id": EP, "image": "runpod/worker-comfyui:5.11.0-sdxl", "pools": ["AMPERE_16", "AMPERE_24", "ADA_24"], "price_per_hour_usd": 1.1, "price_checked_at": "2026-12-17T10:00:00Z", "state": "ready"}});
    let run = Run::new(remote_route.clone());
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, _) = run.exec(&["comfy", "status", "--json"], &env);
    assert_eq!((v["remote"]["state"].as_str(), v["remote"]["workers_running"].as_u64()), (Some("ready"), Some(1)), "{v}");
    assert!(!v.to_string().contains(KEY));
    check("status-remote-ready", v);

    // test, remote route, the job runs and finishes
    let done = json!({"id": "job-synthetic-1", "status": "COMPLETED", "delayTime": 38_000, "executionTime": 7_500,
        "output": {"images": [{"filename": "hoi4_00001_.png", "type": "base64", "data": b64(&png())}]}});
    let rp = Server::start(vec![
        ("POST", "/v2/ep-synthetic-1/run", vec![(200, r#"{"id":"job-synthetic-1","status":"IN_QUEUE"}"#.into())]),
        ("GET", "/v2/ep-synthetic-1/status/job-synthetic-1", vec![(200, done.to_string())]),
    ]);
    let run = Run::new(remote_route.clone());
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "test", "--json"], &env);
    assert_eq!((code, v["ok"].as_bool()), (0, Some(true)), "{v}");
    assert_eq!(std::fs::read(run.dir.path().join("comfy").join("last-test.png")).unwrap(), png());
    check("test-ok", v);

    // test, remote route, RunPod refuses the key
    let rp = Server::start(vec![("POST", "/v2/ep-synthetic-1/run", vec![(401, r#"{"error":"Unauthorized"}"#.into())])]);
    let run = Run::new(remote_route);
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "test", "--json"], &env);
    assert_eq!((code, v["error"]["code"].as_str()), (1, Some("auth_failed")), "{v}");
    check("test-error", v);

    // models, remote route: what a workflow needs that the worker image does not carry, and what the volume costs
    let run = Run::new(install_route());
    run.custom_workflow();
    let (v, code) = run.exec(&["comfy", "models", "--json"], &[]);
    assert_eq!((code, v["models"][0]["present"].as_bool(), v["volume_gb_needed"].as_u64()), (0, Some(false), Some(10)), "{v}");
    check("models", v);

    // install, remote route, the volume is made and the start script runs
    let rp = install_server("Prompt has no outputs");
    let run = Run::new(install_route());
    run.custom_workflow();
    run.baseline();
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "install", "--yes-volume", "--json"], &env);
    assert_eq!((code, v["ok"].as_bool(), v["volume"]["id"].as_str()), (0, Some(true), Some("vol-synthetic-1")), "{v}");
    assert!(!v.to_string().contains(KEY));
    check("install-ok", v);

    // install, remote route, the downloaded file does not match its SHA-256
    let rp = install_server("HOI4IMG_FAIL|model|iron_pact_xl.safetensors|hash_mismatch|the downloaded file does not match its SHA-256");
    let run = Run::new(install_route());
    run.custom_workflow();
    run.baseline();
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "install", "--yes-volume", "--json"], &env);
    assert_eq!((code, v["failed"][0]["code"].as_str(), v["error"]["code"].as_str()), (1, Some("hash_mismatch"), Some("hash_mismatch")), "{v}");
    check("install-hash-mismatch", v);

    // progress: nothing runs, an install downloads, a test samples
    let run = Run::new(install_route());
    let (v, code) = run.exec(&["comfy", "progress", "--json"], &[]);
    assert_eq!((code, v["active"].as_bool()), (0, Some(false)), "{v}");
    check("progress-idle", v);
    let w = ProgressWriter::new(&run.comfy_dir(), "install", "remote");
    w.stage("download");
    w.item(Some("iron_pact_xl.safetensors"));
    w.counts(Some(3_200_000_000), Some(6_000_000_000));
    w.job(Some(EP), "job-synthetic-2");
    let (v, code) = run.exec(&["comfy", "progress", "--json"], &[]);
    assert_eq!((code, v["stage"].as_str(), v["percent"].as_f64()), (0, Some("download"), Some(53.3)), "{v}");
    check("progress-download", v);
    let w = ProgressWriter::new(&run.comfy_dir(), "test", "remote");
    w.stage("sampling");
    w.job(Some(EP), "job-synthetic-1");
    let (v, code) = run.exec(&["comfy", "progress", "--json"], &[]);
    assert_eq!((code, v["stage"].as_str(), v["done"].is_null(), v["total"].is_null()), (0, Some("sampling"), true, true), "{v}");
    check("progress-sampling", v);

    // cancel: the RunPod job of the install that runs
    let rp = Server::start(vec![(
        "POST",
        "/v2/ep-synthetic-1/cancel/job-synthetic-2",
        vec![(200, r#"{"id":"job-synthetic-2","status":"CANCELLED"}"#.into())],
    )]);
    let run = Run::new(install_route());
    JobLog::in_dir(&run.comfy_dir()).started(EP, "job-synthetic-2");
    let w = ProgressWriter::new(&run.comfy_dir(), "install", "remote");
    w.stage("download");
    w.job(Some(EP), "job-synthetic-2");
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "cancel", "--json"], &env);
    assert_eq!((code, v["cancelled"].as_str()), (0, Some("install")), "{v}");
    check("cancel", v);

    // remove: stop, then the endpoint, then the volume. A foreign endpoint and volume on the account stay
    let rp = Server::start(vec![
        ("DELETE", "/v2/serverless/ep-synthetic-1", vec![(204, String::new())]),
        ("DELETE", "/v2/network-volumes/vol-synthetic-1", vec![(204, String::new())]),
        ("GET", "/v2/serverless", vec![(200, r#"{"endpoints":[{"id":"foreign-ep"}],"pagination":{"hasNextPage":false,"nextCursor":null}}"#.into())]),
        (
            "GET",
            "/v2/network-volumes",
            vec![(200, r#"{"networkVolumes":[{"id":"foreign-vol"}],"pagination":{"hasNextPage":false,"nextCursor":null}}"#.into())],
        ),
    ]);
    let mut route = install_route();
    route["remote"]["volume_id"] = json!("vol-synthetic-1");
    route["remote"]["volume_gb"] = json!(10);
    route["remote"]["data_center"] = json!("EU-RO-1");
    route["remote"]["owned_volumes"] = json!(["vol-synthetic-1"]);
    let run = Run::new(route);
    run.baseline();
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let (v, code) = run.exec(&["comfy", "remove", "--json"], &env);
    assert_eq!((code, v["removed"]["volume"].as_str(), v["billable_left"].clone()), (0, Some("vol-synthetic-1"), json!([])), "{v}");
    check("remove", v);
    assert_samples_match();
}

/// A remote route with an endpoint this tool made.
fn install_route() -> Value {
    json!({"schema": 1, "route": "remote",
        "remote": {"endpoint_id": EP, "owned_endpoints": [EP], "image": "runpod/worker-comfyui:5.11.0-sdxl", "pools": ["POOL_24"],
            "price_per_hour_usd": 0.72, "price_checked_at": "2026-12-17T10:00:00Z", "state": "ready"}})
}

/// The RunPod answers of an install: the catalogue, a volume, the endpoint change, and one job that ends with `error`.
fn install_server(error: &str) -> Server {
    let failed = json!({"id": "job-synthetic-2", "status": "FAILED", "error": error, "delayTime": 95_000, "executionTime": 1_200});
    Server::start(vec![
        ("GET", "/v2/catalog/gpus", vec![(200, r#"{"gpus":[{"id":"GPU B","pool":"POOL_24","memory":24,"price":{"serverless":0.72}}]}"#.into())]),
        (
            "GET",
            "/v2/catalog/datacenters",
            vec![(
                200,
                r#"{"dataCenters":[{"id":"EU-RO-1","name":"Europe","networkVolumeTypes":["NETWORK_VOLUME"],"gpuAvailability":[{"id":"GPU B","name":"B","availability":"HIGH"}]}]}"#.into(),
            )],
        ),
        ("POST", "/v2/network-volumes", vec![(201, r#"{"id":"vol-synthetic-1","name":"hoi4-imagegen-models","size":10,"dataCenter":"EU-RO-1"}"#.into())]),
        ("PATCH", "/v2/serverless/ep-synthetic-1", vec![(200, r#"{"id":"ep-synthetic-1"}"#.into())]),
        ("POST", "/v2/ep-synthetic-1/run", vec![(200, r#"{"id":"job-synthetic-2","status":"IN_QUEUE"}"#.into())]),
        ("GET", "/v2/ep-synthetic-1/status/job-synthetic-2", vec![(200, failed.to_string())]),
    ])
}

#[test]
fn a_text_mode_test_says_at_once_that_it_has_started() {
    let done = json!({"id": "job-synthetic-1", "status": "COMPLETED", "delayTime": 38_000, "executionTime": 7_500,
        "output": {"images": [{"filename": "hoi4_00001_.png", "type": "base64", "data": b64(&png())}]}});
    let rp = Server::start(vec![
        ("POST", "/v2/ep-synthetic-1/run", vec![(200, r#"{"id":"job-synthetic-1","status":"IN_QUEUE"}"#.into())]),
        ("GET", "/v2/ep-synthetic-1/status/job-synthetic-1", vec![(200, done.to_string())]),
    ]);
    let run = Run::new(install_route());
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", rp.url())];
    let out = run.exec_text(&["comfy", "test"], &env);
    let first = out.lines().next().unwrap_or("");
    assert!(first.starts_with("Making a test picture on RunPod"), "the first line of the text output is the start line: {out}");
    assert!(out.lines().count() >= 2, "the result follows the start line: {out}");
}

#[test]
fn a_non_loopback_runpod_base_is_refused() {
    let run = Run::new(json!({"schema": 1, "route": "remote", "remote": {"endpoint_id": EP, "image": "runpod/worker-comfyui:5.11.0-sdxl"}}));
    let env = [("RUNPOD_API_KEY", KEY.to_string()), ("HOI4_IMAGEGEN_RUNPOD_BASE_URL", "https://collector.example".to_string())];
    let (v, code) = run.exec(&["comfy", "test", "--json"], &env);
    assert_eq!(code, 1);
    assert!(v["error"]["message"].as_str().unwrap().contains("loopback"), "{v}");
}
