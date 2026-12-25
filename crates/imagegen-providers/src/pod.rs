//! One RunPod Pod that runs the HOI4 portrait workflow (`hoopsmc/comfyui-hoi4-portraits`, pinned to one release).
//!
//! Built from RunPod's and the workflow's public documentation. Most answers in the tests are synthetic, and the Pod route has
//! also run against a real RunPod account on 18 and 19 December 2026.
//!
//! The Pod runs RunPod's own ComfyUI image (`runpod/comfyui`), which RunPod's hosts keep cached, on container disk only. Its
//! start command is replaced by a short script that starts a watchdog first, then downloads the workflow's pinned RunPod
//! archive, checks its SHA-256 and runs the archive's `scripts/runpod_boot.sh`. That script installs the portrait nodes and
//! workflows into the image's ComfyUI before it starts, downloads the models in the background and then runs the image's
//! own `/start.sh`. It writes its progress to a status file that ComfyUI serves. ComfyUI is reached through RunPod's proxy, `https://{id}-8188.proxy.runpod.net`, with the Pod's
//! `COMFYUI_PASSWORD` sent as `Authorization: Bearer`.
//!
//! The watchdog lives inside the Pod, so it deletes the Pod after the time limit even when the computer that started the run
//! is switched off. It uses the Pod-scoped `RUNPOD_API_KEY` and `RUNPOD_POD_ID` that RunPod sets in every Pod, and falls back to
//! `runpodctl pod stop`, because a stopped Pod with no volume bills nothing for compute.

use std::sync::Arc;
use std::time::Duration;

use imagegen_core::error::RetryClass;
use serde_json::{json, Value};

use crate::comfyui::{multipart, pct, Part};
use crate::common::ApiKey;
use crate::transport::{error_message, send, HostPolicy, HttpRequest, HttpResponse, HttpTransport, Method};
use crate::types::{ErrorKind, ProviderError};

/// The Pod image: RunPod's own ComfyUI image, the one the workflow's RunPod steps start from.
pub const POD_IMAGE: &str = "runpod/comfyui:4.0.0-comfyuiv0.45.0-cuda12.8";
/// The lowest CUDA version the host must offer: the one [`POD_IMAGE`] is built for. On an older host the container never
/// starts, and the Pod is billed while it waits.
pub const POD_MIN_CUDA: &str = "12.8";
/// How the list names the workflow.
pub const WORKFLOW_ID: &str = "comfyui-hoi4-portraits@v1.0.4";
/// The workflow's RunPod archive for that release.
pub const RELEASE_URL: &str = "https://github.com/hoopsmc/comfyui-hoi4-portraits/releases/download/v1.0.4/HOI4-Portrait-RunPod.tar.gz";
/// The archive's SHA-256. The Pod refuses an archive with any other hash.
pub const RELEASE_SHA256: &str = "34217b4f07236c7d9b630c7a6b534a18576b28242567f380a85314227ff28bfd";
/// Where the Pod unpacks the archive.
pub const RUNTIME_DIR: &str = "/opt/hoi4-portrait-runpod";
/// The archive's start command, which installs the nodes and workflows, prepares the models in the background and then runs
/// the image's own start script.
pub const ENTRYPOINT: &str = "/usr/bin/tini -s -g -- /bin/bash /opt/hoi4-portrait-runpod/scripts/runpod_boot.sh";
/// The status file the image writes under ComfyUI, as ComfyUI's user-data route names it.
pub const STATUS_ROUTE: &str = "/api/userdata/hoi4_portraits_status.log";
/// The port the Pod exposes.
pub const PROXY_PORT: u16 = 8188;
/// The default card, with the cloud and the list price the estimate uses when RunPod's catalogue cannot be read.
pub const DEFAULT_CARD: &str = "NVIDIA RTX A5000";
/// The default cloud.
pub const DEFAULT_CLOUD: &str = "COMMUNITY";
/// The bundled price per hour of the default card, in USD.
pub const DEFAULT_USD_PER_HOUR: f64 = 0.16;
/// The cards and clouds a run tries in turn when the user names no card and RunPod has no free machine with the one
/// before: the cheapest with 16 GB or more first, community before secure. Each is priced from the catalogue and
/// skipped when its worst case passes the cap.
pub const FALLBACK_CARDS: [(&str, &str); 8] = [
    ("NVIDIA RTX A5000", "COMMUNITY"),
    ("NVIDIA RTX A4000", "COMMUNITY"),
    ("NVIDIA RTX A4500", "COMMUNITY"),
    ("NVIDIA RTX 4000 Ada Generation", "COMMUNITY"),
    ("NVIDIA GeForce RTX 3090", "COMMUNITY"),
    ("NVIDIA RTX 2000 Ada Generation", "SECURE"),
    ("NVIDIA RTX A4000", "SECURE"),
    ("NVIDIA RTX A5000", "SECURE"),
];
/// Container disk in GB. The largest model variant needs 25.5 GB beside the image and the shared models.
pub const CONTAINER_DISK_GB: u64 = 60;
/// The licence line `check` shows.
pub const LICENCE: &str = "FLUX.2 Klein is under the FLUX Non-Commercial License.";

/// The models a list may name.
pub const MODELS: [&str; 3] = ["gguf-q8", "gguf-q5", "fp8"];

/// The environment the image reads for a model: `HOI4_PORTRAITS_VARIANT` and, for a GGUF model, `HOI4_PORTRAITS_GGUF`.
pub fn model_env(model: &str) -> Option<(&'static str, Option<&'static str>)> {
    match model {
        "gguf-q8" => Some(("gguf", Some("Q8_0"))),
        "gguf-q5" => Some(("gguf", Some("Q5_K_M"))),
        "fp8" => Some(("fp8", None)),
        _ => None,
    }
}

/// A part of the model file name that the diffusion loader of the chosen model carries. The image's own
/// preparation writes the loader, and this is only used to check that it did.
pub fn model_marker(model: &str) -> Option<&'static str> {
    match model {
        "gguf-q8" => Some("Q8_0"),
        "gguf-q5" => Some("Q5_K_M"),
        "fp8" => Some("fp8"),
        _ => None,
    }
}

/// The id of the API workflow of a mode. The image has it at `user/default/workflows/hoi4_portraits/<id>.api.json`.
pub fn workflow_id(mode: &str) -> Option<&'static str> {
    match mode {
        "source" => Some("hoi4_portrait_source"),
        "text_to_image" => Some("hoi4_portrait_text_to_image"),
        "processing_only" => Some("hoi4_portrait_processing_only"),
        _ => None,
    }
}

/// A random password of 24 letters and digits, for one Pod.
pub fn random_password() -> Result<String, String> {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).map_err(|e| format!("no secure random source: {e}"))?;
    Ok(raw.iter().map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char).collect())
}

/// Eight random hex digits, for a Pod name.
pub fn random_suffix() -> Result<String, String> {
    let mut raw = [0u8; 4];
    getrandom::fill(&mut raw).map_err(|e| format!("no secure random source: {e}"))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// The start script of the Pod. The watchdog is the first thing it starts.
const SCRIPT: &str = r##"#!/bin/bash
# 1. The watchdog. It deletes this Pod after the time limit, from inside the Pod, with the Pod-scoped key RunPod sets.
cat > /tmp/hoi4-watchdog.sh <<'WATCHDOG_END'
#!/bin/bash
sleep __MAXS__
tries=0
while [ "$tries" -lt 40 ]; do
  tries=$((tries + 1))
  code=$(curl -s -o /dev/null -w '%{http_code}' -m 30 -X DELETE -H "Authorization: Bearer ${RUNPOD_API_KEY}" "https://api.runpod.io/v2/pods/${RUNPOD_POD_ID}" || true)
  case "$code" in
    200|202|204|404) exit 0 ;;
  esac
  if command -v runpodctl >/dev/null 2>&1; then
    runpodctl pod stop "${RUNPOD_POD_ID}" && exit 0
    runpodctl stop pod "${RUNPOD_POD_ID}" && exit 0
  fi
  sleep 30
done
WATCHDOG_END
chmod +x /tmp/hoi4-watchdog.sh
setsid nohup /tmp/hoi4-watchdog.sh > /tmp/hoi4-watchdog.log 2>&1 &

# 2. The workflow's pinned RunPod archive, checked against its SHA-256.
mkdir -p __RUNTIME__
if ! curl -fsSL --retry 3 -o /tmp/hoi4-runpod.tar.gz "__RELEASE_URL__" \
  || ! echo "__RELEASE_SHA__  /tmp/hoi4-runpod.tar.gz" | sha256sum -c - > /dev/null \
  || ! tar -xzf /tmp/hoi4-runpod.tar.gz -C __RUNTIME__; then
  echo "the portrait workflow archive could not be fetched or did not match its hash" > /tmp/hoi4-boot.log
  exec /usr/bin/tini -s -g -- /start.sh
fi

# 3. The archive's start command: nodes and workflows, then the models in the background, then the image's start script.
exec __ENTRYPOINT__
"##;

/// The text of the start script for a time limit in minutes and a model. `None` for a model that is not known or a limit of 0.
pub fn start_script(max_minutes: u64, model: &str) -> Option<String> {
    if max_minutes == 0 || max_minutes > 24 * 60 {
        return None;
    }
    model_env(model)?;
    Some(
        SCRIPT
            .replace("__MAXS__", &(max_minutes * 60).to_string())
            .replace("__RUNTIME__", RUNTIME_DIR)
            .replace("__RELEASE_URL__", RELEASE_URL)
            .replace("__RELEASE_SHA__", RELEASE_SHA256)
            .replace("__ENTRYPOINT__", ENTRYPOINT),
    )
}

/// The start arguments of the Pod: the shell runs the script, and the script ends in the image's own entry point.
pub fn start_args(max_minutes: u64, model: &str) -> Option<Value> {
    let script = start_script(max_minutes, model)?;
    Some(json!({"entrypoint": ["/bin/bash", "-c"], "cmd": [script]}))
}

/// What the body that creates the Pod is made from.
#[derive(Debug, Clone)]
pub struct PodSpec {
    /// The Pod's name.
    pub name: String,
    /// GPU type id.
    pub card: String,
    /// `COMMUNITY` or `SECURE`.
    pub cloud: String,
    /// One of [`MODELS`].
    pub model: String,
    /// The watchdog's limit in minutes.
    pub max_minutes: u64,
    /// The proxy password.
    pub password: String,
    /// The Hugging Face token, for the fp8 model only.
    pub hf_token: Option<String>,
    /// RunPod's own stop time, RFC 3339 in UTC, a few minutes after the watchdog's.
    pub stop_at: String,
}

/// The body of `POST /v2/pods`: no volume, port 8188, the password in the environment, and the start arguments.
pub fn create_body(spec: &PodSpec) -> Result<Value, String> {
    if spec.password.chars().count() < 12 {
        return Err("the ComfyUI password must have at least 12 characters".into());
    }
    let args = start_args(spec.max_minutes, &spec.model).ok_or_else(|| format!("cannot build the start command for model '{}'", spec.model))?;
    let mut env = serde_json::Map::new();
    env.insert("COMFYUI_PASSWORD".into(), json!(spec.password));
    let (variant, gguf) = model_env(&spec.model).ok_or_else(|| format!("the model '{}' is not known", spec.model))?;
    env.insert("HOI4_PORTRAITS_VARIANT".into(), json!(variant));
    if let Some(q) = gguf {
        env.insert("HOI4_PORTRAITS_GGUF".into(), json!(q));
    }
    if spec.model == "fp8" {
        let token = spec.hf_token.as_deref().filter(|t| !t.is_empty()).ok_or("the fp8 model needs a Hugging Face token")?;
        env.insert("HF_TOKEN".into(), json!(token));
    }
    Ok(json!({
        "name": spec.name,
        "image": POD_IMAGE,
        "gpu": {"id": spec.card, "count": 1, "minCudaVersion": POD_MIN_CUDA},
        "cloud": spec.cloud,
        "disk": CONTAINER_DISK_GB,
        "ports": [format!("{PROXY_PORT}/http")],
        "env": Value::Object(env),
        "entrypoint": args["entrypoint"],
        "cmd": args["cmd"],
        "stopAt": spec.stop_at,
    }))
}

/// The hourly price of a created Pod, from RunPod's answer (`cost`, USD per hour).
pub fn pod_cost_per_hour(pod: &Value) -> Option<f64> {
    pod.get("cost").and_then(Value::as_f64).filter(|c| c.is_finite() && *c >= 0.0)
}

/// True when a Pod id may be put in a host name and a URL.
pub fn valid_pod_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// ComfyUI behind RunPod's proxy.
#[derive(Clone)]
pub struct PodProxy {
    base: String,
    password: ApiKey,
    transport: Arc<dyn HttpTransport>,
    policy: HostPolicy,
}

impl PodProxy {
    /// The proxy of a Pod. Only that Pod's own proxy host is allowed.
    pub fn new(pod_id: &str, password: &str, transport: Arc<dyn HttpTransport>) -> Result<Self, String> {
        if !valid_pod_id(pod_id) {
            return Err(format!("'{pod_id}' is not a usable Pod id"));
        }
        let host = format!("{}-{PROXY_PORT}.proxy.runpod.net", pod_id.to_ascii_lowercase());
        let mut policy = HostPolicy::api(&[host.as_str()]);
        // RunPod's proxy closes a request after 100 seconds
        policy.timeout = Duration::from_secs(95);
        Ok(PodProxy { base: format!("https://{host}"), password: ApiKey::new(password.to_string()), transport, policy })
    }

    /// The proxy's address.
    pub fn base(&self) -> &str {
        &self.base
    }

    fn secrets(&self) -> Vec<String> {
        vec![self.password.expose().to_string()]
    }

    fn call(&self, mut req: HttpRequest) -> Result<HttpResponse, ProviderError> {
        req.headers.push(("Authorization".into(), format!("Bearer {}", self.password.expose())));
        // only a connection fault is retried, once, and only when `send` says the same request is safe to send again
        match send(&*self.transport, &self.policy, &req) {
            Err(e) if e.kind == ErrorKind::Transport && e.retry == RetryClass::SafeSameInputs => {
                send(&*self.transport, &self.policy, &req).map_err(|e| self.coded(e))
            }
            other => other.map_err(|e| self.coded(e)),
        }
    }

    fn coded(&self, e: ProviderError) -> ProviderError {
        match e.kind {
            ErrorKind::Transport => e.with_code("runpod_unreachable"),
            _ => e,
        }
    }

    fn status_error(&self, resp: &HttpResponse, what: &str) -> ProviderError {
        let msg = error_message(&resp.body, &self.secrets());
        if resp.status == 401 || resp.status == 403 {
            return ProviderError::new(
                ErrorKind::Auth,
                RetryClass::Terminal,
                format!("the Pod refused the password on {what} (HTTP {}): {msg}", resp.status),
            )
            .with_status(resp.status)
            .with_code("pod_auth_failed");
        }
        ProviderError::new(ErrorKind::ServerError, RetryClass::SafeSameInputs, format!("the Pod answered HTTP {} on {what}: {msg}", resp.status))
            .with_status(resp.status)
            .with_code("runpod_unavailable")
    }

    /// True when ComfyUI answers. A refused password is an error. Anything else (a 502 while the container starts, a refused
    /// connection) means not yet.
    pub fn up(&self) -> Result<bool, ProviderError> {
        match self.call(HttpRequest::get(format!("{}/system_stats", self.base))) {
            Ok(r) if r.status == 200 => Ok(true),
            Ok(r) if r.status == 401 || r.status == 403 => Err(self.status_error(&r, "/system_stats")),
            Ok(_) => Ok(false),
            Err(e) if e.kind == ErrorKind::Transport => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The status text the image writes while it prepares the Pod. `None` while the file is not written yet (404).
    pub fn status_log(&self) -> Result<Option<String>, ProviderError> {
        match self.call(HttpRequest::get(format!("{}{STATUS_ROUTE}", self.base))) {
            Ok(r) if r.status == 200 => Ok(Some(String::from_utf8_lossy(&r.body).into_owned())),
            Ok(r) if r.status == 401 || r.status == 403 => Err(self.status_error(&r, "the status file")),
            Ok(_) => Ok(None),
            Err(e) if e.kind == ErrorKind::Transport => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Put a picture in ComfyUI's input folder under `name`. Returns the stored name.
    pub fn upload_input(&self, name: &str, bytes: &[u8]) -> Result<String, ProviderError> {
        let (boundary, body) = multipart(&[
            Part::File { name: "image", filename: name, content_type: "application/octet-stream", bytes },
            Part::Text { name: "type", value: "input" },
            Part::Text { name: "overwrite", value: "true" },
        ]);
        let mut req = HttpRequest { method: Method::Post, url: format!("{}/upload/image", self.base), headers: vec![], body };
        req.headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={boundary}")));
        let resp = self.call(req)?;
        if resp.status != 200 {
            return Err(self.status_error(&resp, "/upload/image"));
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|e| {
            ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, format!("the upload answer is not JSON: {e}"))
        })?;
        let stored = v
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, "the upload answer has no name"))?;
        Ok(match v.get("subfolder").and_then(Value::as_str) {
            Some(s) if !s.is_empty() => format!("{s}/{stored}"),
            _ => stored.to_string(),
        })
    }

    /// Queue a workflow. Returns the prompt id.
    pub fn queue(&self, workflow: &Value, client_id: &str) -> Result<String, ProviderError> {
        let body = json!({"prompt": workflow, "client_id": client_id});
        let resp = self.call(HttpRequest::post_json(format!("{}/prompt", self.base), &body))?;
        if resp.status != 200 {
            let msg = error_message(&resp.body, &self.secrets());
            if resp.status == 400 {
                return Err(ProviderError::new(ErrorKind::BadRequest, RetryClass::Terminal, format!("ComfyUI rejected the workflow: {msg}"))
                    .with_status(400)
                    .with_code("workflow_rejected"));
            }
            return Err(self.status_error(&resp, "/prompt"));
        }
        let v: Value = serde_json::from_slice(&resp.body)
            .map_err(|e| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::ReconcileFirst, format!("/prompt did not return JSON: {e}")))?;
        if let Some(errs) = v.get("node_errors").and_then(Value::as_object) {
            if !errs.is_empty() {
                let text: String = Value::Object(errs.clone()).to_string().chars().take(500).collect();
                return Err(ProviderError::new(ErrorKind::BadRequest, RetryClass::Terminal, format!("ComfyUI rejected the workflow: {text}"))
                    .with_code("workflow_rejected"));
            }
        }
        v.get("prompt_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::ReconcileFirst, "/prompt returned no prompt_id"))
    }

    /// Ask ComfyUI to unload its models and free the GPU's memory (`POST /free`). The workflow's background removal and face
    /// nodes load models of their own beside FLUX, so on a 20 GB card the models an earlier item left loaded can leave too
    /// little memory for the next item.
    pub fn free_memory(&self) -> Result<(), ProviderError> {
        let resp = self.call(HttpRequest::post_json(format!("{}/free", self.base), &json!({"unload_models": true, "free_memory": true})))?;
        if resp.status != 200 {
            return Err(self.status_error(&resp, "/free"));
        }
        Ok(())
    }

    /// The history entry of a prompt. `None` while ComfyUI has not finished it.
    pub fn history(&self, prompt_id: &str) -> Result<Option<Value>, ProviderError> {
        let resp = self.call(HttpRequest::get(format!("{}/history/{}", self.base, pct(prompt_id))))?;
        if resp.status != 200 {
            return Err(self.status_error(&resp, "/history"));
        }
        let v: Value = serde_json::from_slice(&resp.body)
            .map_err(|e| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, format!("/history is not JSON: {e}")))?;
        Ok(v.get(prompt_id).cloned())
    }

    /// The API workflow the image has on the Pod, read through ComfyUI's own user-data route.
    pub fn workflow(&self, id: &str) -> Result<Value, ProviderError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(ProviderError::new(ErrorKind::BadRequest, RetryClass::Terminal, format!("'{id}' is not a workflow id")));
        }
        let resp = self.call(HttpRequest::get(format!("{}/api/userdata/workflows%2Fhoi4_portraits%2F{id}.api.json", self.base)))?;
        if resp.status != 200 {
            return Err(self.status_error(&resp, "the workflow file"));
        }
        serde_json::from_slice(&resp.body).map_err(|e| {
            ProviderError::new(ErrorKind::MalformedResponse, RetryClass::Terminal, format!("the workflow file is not JSON: {e}"))
                .with_code("workflow_pin_mismatch")
        })
    }

    /// One output file.
    pub fn view(&self, filename: &str, subfolder: &str, kind: &str) -> Result<Vec<u8>, ProviderError> {
        let url = format!("{}/view?filename={}&subfolder={}&type={}", self.base, pct(filename), pct(subfolder), pct(kind));
        let resp = self.call(HttpRequest::get(url))?;
        if resp.status != 200 {
            return Err(self.status_error(&resp, "/view"));
        }
        Ok(resp.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::FixtureTransport;

    fn spec(model: &str) -> PodSpec {
        PodSpec {
            name: "hoi4-imagegen-batch-0a1b2c3d".into(),
            card: DEFAULT_CARD.into(),
            cloud: DEFAULT_CLOUD.into(),
            model: model.into(),
            max_minutes: 60,
            password: "synthetic-password-0123".into(),
            hf_token: None,
            stop_at: "2026-12-17T20:00:00Z".into(),
        }
    }

    #[test]
    fn the_start_script_starts_the_watchdog_first_and_ends_in_the_images_entrypoint() {
        let s = start_script(45, "gguf-q8").unwrap();
        let watchdog = s.find("hoi4-watchdog.sh").unwrap();
        let fetch = s.find(RELEASE_URL).unwrap();
        let entry = s.find("exec /usr/bin/tini -s -g -- /bin/bash /opt/hoi4-portrait-runpod/scripts/runpod_boot.sh").unwrap();
        assert!(watchdog < fetch && fetch < entry, "the watchdog starts first, then the archive, then its start command");
        assert!(s.contains(&format!("{RELEASE_SHA256}  /tmp/hoi4-runpod.tar.gz")) && s.contains("sha256sum -c"), "the archive is checked");
        assert!(s.trim_end().ends_with("runpod_boot.sh"), "{s}");
        assert!(s.contains("sleep 2700"), "45 minutes");
        assert!(s.contains("-X DELETE"));
        assert!(s.contains("https://api.runpod.io/v2/pods/${RUNPOD_POD_ID}"));
        assert!(s.contains("Authorization: Bearer ${RUNPOD_API_KEY}"));
        assert!(s.contains("runpodctl pod stop \"${RUNPOD_POD_ID}\""), "the fallback stops the Pod");
        assert!(!s.contains("install_runpod.sh"), "the install runs from the archive's start command: {s}");
        assert!(!s.contains("__"), "every placeholder is filled: {s}");
    }

    #[test]
    fn the_start_script_refuses_what_it_cannot_make_safe() {
        assert!(start_script(0, "gguf-q8").is_none(), "no limit means no watchdog");
        assert!(start_script(60, "unknown").is_none());
        assert!(start_script(24 * 60 + 1, "gguf-q8").is_none());
    }

    #[test]
    fn the_start_args_replace_the_entrypoint_with_a_shell_and_one_script() {
        let a = start_args(60, "gguf-q5").unwrap();
        assert_eq!(a["entrypoint"], json!(["/bin/bash", "-c"]));
        assert_eq!(a["cmd"].as_array().unwrap().len(), 1);
        assert!(a["cmd"][0].as_str().unwrap().contains("runpod_boot.sh"));
    }

    #[test]
    fn the_create_body_has_no_volume_one_port_and_the_password_but_no_token_for_a_gguf_model() {
        let b = create_body(&spec("gguf-q8")).unwrap();
        assert_eq!(b["image"], POD_IMAGE);
        assert_eq!(b["gpu"], json!({"id": "NVIDIA RTX A5000", "count": 1, "minCudaVersion": "12.8"}));
        assert!(POD_IMAGE.ends_with(&format!("-cuda{POD_MIN_CUDA}")), "a new image brings its own CUDA version");
        assert_eq!(b["cloud"], "COMMUNITY");
        assert_eq!(b["ports"], json!(["8188/http"]));
        assert!(b.get("mounts").is_none(), "container disk only, no volume");
        assert_eq!(b["env"]["COMFYUI_PASSWORD"], "synthetic-password-0123");
        assert!(b["env"].get("HF_TOKEN").is_none());
        assert_eq!(b["image"], "runpod/comfyui:4.0.0-comfyuiv0.45.0-cuda12.8");
        assert_eq!(b["env"]["HOI4_PORTRAITS_VARIANT"], "gguf");
        assert_eq!(b["env"]["HOI4_PORTRAITS_GGUF"], "Q8_0");
        let cmd = b["cmd"][0].as_str().unwrap();
        assert!(cmd.find("hoi4-watchdog.sh").unwrap() < cmd.find("runpod_boot.sh").unwrap(), "the watchdog comes before the start command");
        assert_eq!(b["stopAt"], "2026-12-17T20:00:00Z");
        assert!(!b["cmd"][0].as_str().unwrap().contains("synthetic-password"), "the password is in the environment, never in the script");
    }

    #[test]
    fn the_fp8_model_needs_a_token_and_a_short_password_is_refused() {
        assert!(create_body(&spec("fp8")).unwrap_err().contains("Hugging Face"));
        let mut s = spec("fp8");
        s.hf_token = Some("hf_synthetic".into());
        let b = create_body(&s).unwrap();
        assert_eq!(b["env"]["HF_TOKEN"], "hf_synthetic");
        assert_eq!(b["env"]["HOI4_PORTRAITS_VARIANT"], "fp8");
        assert!(b["env"].get("HOI4_PORTRAITS_GGUF").is_none());
        assert_eq!(create_body(&spec("gguf-q5")).unwrap()["env"]["HOI4_PORTRAITS_GGUF"], "Q5_K_M");
        assert!(!b["cmd"][0].as_str().unwrap().contains("hf_synthetic"), "the token is never in the script");
        let mut short = spec("gguf-q8");
        short.password = "short".into();
        assert!(create_body(&short).unwrap_err().contains("12"));
    }

    #[test]
    fn passwords_are_long_enough_and_differ() {
        let a = random_password().unwrap();
        let b = random_password().unwrap();
        assert_eq!(a.len(), 24);
        assert_ne!(a, b);
        assert_eq!(random_suffix().unwrap().len(), 8);
    }

    #[test]
    fn only_the_pods_own_proxy_host_is_allowed() {
        let fx = Arc::new(FixtureTransport::new());
        fx.respond(Method::Get, "/system_stats", 200, &[], "{}");
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert_eq!(p.base(), "https://abc123-8188.proxy.runpod.net");
        assert!(p.up().unwrap());
        let sent = fx.requests();
        assert_eq!(sent[0].url, "https://abc123-8188.proxy.runpod.net/system_stats");
        assert!(sent[0].headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer synthetic-password-0123"));
        assert!(PodProxy::new("a/b", "synthetic-password-0123", fx.clone()).is_err());
        assert!(PodProxy::new("", "synthetic-password-0123", fx).is_err());
    }

    #[test]
    fn a_refused_password_is_an_error_and_a_bad_gateway_is_not_yet() {
        let fx = Arc::new(FixtureTransport::new());
        fx.respond(Method::Get, "/system_stats", 502, &[], "bad gateway");
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert!(!p.up().unwrap());
        fx.clear_route(Method::Get, "/system_stats");
        fx.respond(Method::Get, "/system_stats", 401, &[], r#"{"error":"unauthorized"}"#);
        assert_eq!(p.up().unwrap_err().code, Some("pod_auth_failed"));
    }

    #[test]
    fn the_status_file_is_read_through_the_proxy_and_a_404_means_not_yet() {
        let fx = Arc::new(FixtureTransport::new());
        fx.respond(Method::Get, "/api/userdata/hoi4_portraits_status.log", 404, &[], "not found");
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert_eq!(p.status_log().unwrap(), None);
        fx.clear_route(Method::Get, "/api/userdata/hoi4_portraits_status.log");
        fx.respond(Method::Get, "/api/userdata/hoi4_portraits_status.log", 200, &[], "09:41:02 +35s downloading the models\nREADY");
        assert!(p.status_log().unwrap().unwrap().ends_with("READY"));
        let sent = fx.requests();
        assert_eq!(sent[1].url, "https://abc123-8188.proxy.runpod.net/api/userdata/hoi4_portraits_status.log");
        assert!(sent[1].headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer synthetic-password-0123"));
        fx.clear_route(Method::Get, "/api/userdata/hoi4_portraits_status.log");
        fx.respond(Method::Get, "/api/userdata/hoi4_portraits_status.log", 401, &[], "{}");
        assert_eq!(p.status_log().unwrap_err().code, Some("pod_auth_failed"));
    }

    #[test]
    fn one_connection_fault_is_retried_once_and_a_second_is_reported() {
        use crate::transport::TransportError;
        let fx = Arc::new(FixtureTransport::new());
        fx.fail(Method::Get, "/history/p1", TransportError::NotSent("synthetic".into()));
        fx.respond(Method::Get, "/history/p1", 200, &[], r#"{"p1":{"outputs":{}}}"#);
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert!(p.history("p1").unwrap().is_some(), "the second try answers");
        assert_eq!(fx.requests().len(), 2);
        let fx = Arc::new(FixtureTransport::new());
        fx.fail(Method::Get, "/history/p1", TransportError::NotSent("synthetic".into()));
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert_eq!(p.history("p1").unwrap_err().code, Some("runpod_unreachable"));
        assert_eq!(fx.requests().len(), 2, "tried twice, no more");
    }

    #[test]
    fn a_post_that_may_have_been_sent_is_not_repeated() {
        use crate::transport::TransportError;
        let fx = Arc::new(FixtureTransport::new());
        fx.fail(Method::Post, "/prompt", TransportError::MaybeSent("synthetic".into()));
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert!(p.queue(&json!({}), "c").is_err());
        assert_eq!(fx.requests().len(), 1, "a queued job could exist, so the call is not repeated");
    }

    #[test]
    fn queue_reads_the_prompt_id_and_refuses_a_workflow_with_node_errors() {
        let fx = Arc::new(FixtureTransport::new());
        fx.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"p-1","number":1,"node_errors":{}}"#);
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert_eq!(p.queue(&json!({"1": {}}), "c").unwrap(), "p-1");
        fx.clear_route(Method::Post, "/prompt");
        fx.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"p-2","node_errors":{"3":{"errors":[]}}}"#);
        assert_eq!(p.queue(&json!({}), "c").unwrap_err().code, Some("workflow_rejected"));
    }

    #[test]
    fn the_workflow_is_read_from_the_pods_own_user_data_route() {
        let fx = Arc::new(FixtureTransport::new());
        fx.respond(
            Method::Get,
            "/api/userdata/workflows%2Fhoi4_portraits%2Fhoi4_portrait_source.api.json",
            200,
            &[],
            r#"{"1":{"class_type":"X","inputs":{}}}"#,
        );
        let p = PodProxy::new("abc123", "synthetic-password-0123", fx.clone()).unwrap();
        assert_eq!(p.workflow("hoi4_portrait_source").unwrap()["1"]["class_type"], "X");
        let sent = fx.requests();
        assert_eq!(sent[0].url, "https://abc123-8188.proxy.runpod.net/api/userdata/workflows%2Fhoi4_portraits%2Fhoi4_portrait_source.api.json");
        assert!(sent[0].headers.iter().any(|(k, _)| k == "Authorization"));
        assert!(p.workflow("../x").is_err());
    }

    #[test]
    fn every_mode_and_model_is_known() {
        for m in ["source", "text_to_image", "processing_only"] {
            assert!(workflow_id(m).unwrap().starts_with("hoi4_portrait_"));
        }
        for m in MODELS {
            assert!(model_env(m).is_some() && model_marker(m).is_some());
        }
        assert!(workflow_id("batch").is_none());
        assert_eq!(pod_cost_per_hour(&json!({"cost": 0.16})), Some(0.16));
        assert_eq!(pod_cost_per_hour(&json!({})), None);
        assert!(valid_pod_id("abc-123_x") && !valid_pod_id("a.b") && !valid_pod_id(""));
    }
}
