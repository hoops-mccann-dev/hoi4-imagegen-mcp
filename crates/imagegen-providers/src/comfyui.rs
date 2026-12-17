//! ComfyUI adapter: one provider, `comfyui`, on two routes.
//!
//! Decision D3 allows agents to call a ComfyUI endpoint the maintainer set up for any asset. The local route talks
//! to a server's URL (a local GPU or any address the user gave). The remote route runs the same filled template as a
//! RunPod serverless job through the worker-comfyui image (see [`crate::runpod`]). The adapter itself never creates
//! endpoints: `hoi4-imagegen comfy setup` does that, with no worker kept running. On the remote route every job it
//! starts is recorded and is cancelled on a cancel, an error or a timeout, so no paid job stays queued.
//!
//! A workflow is a project file in ComfyUI's API format plus a small slot map saying which node input receives
//! the prompt, size, seed and uploaded images. The adapter checks the server has the nodes the workflow needs
//! (`GET /object_info/<node>`) before it uploads anything, because ComfyUI workflows are brittle across node
//! versions.
//!
//! Routes used: `POST /upload/image`, `POST /prompt`, `GET /history/{id}`, `GET /view`, `GET /object_info/{node}`,
//! `POST /interrupt`, `POST /queue`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use imagegen_core::config::ProviderConfig;
use imagegen_core::error::RetryClass;
use imagegen_core::hashing::sha256_hex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::comfy_route::{JobLog, ProgressWriter};
use crate::common::{b64, b64_decode, sniff_mime, status_error, ApiKey};
use crate::runpod::{image_models, image_variant, RunPodClient};
use crate::sizing::choose_size;
use crate::transport::{is_loopback_host, parse_url, send, HostPolicy, HttpRequest, HttpTransport, Method};
use crate::types::{
    AlphaSupport, CallContext, CostEstimate, CostModel, ErrorKind, Funding, ImageProvider, ImageRequest, JobRef, ModelInfo, ModelStatus,
    ProviderDescriptor, ProviderError, ProviderOutput, Reconciled, SizeRule, TABLES_RETRIEVED,
};

/// Where an input value goes in the workflow graph.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Slot {
    /// Node id in the graph.
    pub node: String,
    /// Input name on that node.
    pub input: String,
}

/// What the workflow can do.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Capabilities {
    /// The workflow produces real alpha (for example a matte node).
    pub alpha: bool,
    /// The workflow has an `edit_image` slot.
    pub edit: bool,
    /// Number of `ref_N` slots.
    pub max_refs: u8,
}

/// A model file a workflow loads, and the loader input that names it.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ModelNeed {
    /// Loader node class, for example `CheckpointLoaderSimple`.
    pub loader: String,
    /// The loader input that takes the file name, for example `ckpt_name`.
    pub input: String,
    /// Folder under ComfyUI's `models/`, for example `checkpoints`.
    pub folder: String,
    /// File name.
    pub file: String,
    /// Where the start script downloads the file on a RunPod volume, when the worker image does not carry it. https only.
    #[serde(default)]
    pub url: Option<String>,
    /// The file's SHA-256 (lowercase hex), which the start script checks before it moves the file into place.
    #[serde(default)]
    pub sha256: Option<String>,
    /// The file's size in bytes, for the volume size, the spend cap and `comfy models`.
    #[serde(default)]
    pub bytes: Option<u64>,
}

/// A workflow template file.
#[derive(Debug, Clone, Deserialize)]
pub struct ComfyTemplate {
    /// Workflow name; the model id is `workflow:<name>`.
    pub name: String,
    /// Template format version.
    #[serde(default = "one")]
    pub version: u32,
    /// What the template makes.
    #[serde(default)]
    pub description: String,
    /// The worker-comfyui image variant that carries its models (`sdxl`, `flux1-schnell`...), for the RunPod route.
    #[serde(default)]
    pub runpod_image: Option<String>,
    /// Least GPU memory the template needs, in GB, used to choose RunPod GPU pools.
    #[serde(default)]
    pub min_vram_gb: Option<u64>,
    /// Model files the workflow loads. Checked against the local server and against the RunPod image.
    #[serde(default)]
    pub models: Vec<ModelNeed>,
    /// Node classes the server must have.
    #[serde(default)]
    pub required_nodes: Vec<String>,
    /// Slots: `prompt`, `negative`, `width`, `height`, `seed`, `ref_0`.., `edit_image`.
    pub slots: BTreeMap<String, Slot>,
    /// Node whose output images are the result.
    pub output_node: String,
    /// Capabilities.
    #[serde(default)]
    pub capabilities: Capabilities,
    /// The graph in ComfyUI API format.
    pub graph: Value,
}

fn one() -> u32 {
    1
}

impl ComfyTemplate {
    /// Parse and check a template.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let t: ComfyTemplate = serde_json::from_str(text).map_err(|e| format!("workflow template is not valid: {e}"))?;
        t.check()?;
        Ok(t)
    }

    fn check(&self) -> Result<(), String> {
        if self.name.is_empty() || !self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err("workflow name must be letters, digits, '_' or '-'".into());
        }
        let graph = self.graph.as_object().ok_or("graph must be an object in ComfyUI API format")?;
        if !graph.contains_key(&self.output_node) {
            return Err(format!("output_node '{}' is not in the graph", self.output_node));
        }
        for required in ["prompt"] {
            if !self.slots.contains_key(required) {
                return Err(format!("the template needs a '{required}' slot"));
            }
        }
        for (name, slot) in &self.slots {
            let node = graph.get(&slot.node).ok_or_else(|| format!("slot '{name}' points at node '{}', which is not in the graph", slot.node))?;
            if node.pointer(&format!("/inputs/{}", slot.input)).is_none() {
                return Err(format!("slot '{name}': node '{}' has no input '{}'", slot.node, slot.input));
            }
        }
        for i in 0..self.capabilities.max_refs {
            if !self.slots.contains_key(&format!("ref_{i}")) {
                return Err(format!("capabilities.max_refs is {} but slot 'ref_{i}' is missing", self.capabilities.max_refs));
            }
        }
        if self.capabilities.edit && !self.slots.contains_key("edit_image") {
            return Err("capabilities.edit is set but slot 'edit_image' is missing".into());
        }
        for m in &self.models {
            let loaded = graph.values().any(|n| {
                n.get("class_type").and_then(Value::as_str) == Some(m.loader.as_str())
                    && n.pointer(&format!("/inputs/{}", m.input)).and_then(Value::as_str) == Some(m.file.as_str())
            });
            if !loaded {
                return Err(format!("models lists {} for {}.{}, but no such node in the graph loads it", m.file, m.loader, m.input));
            }
        }
        Ok(())
    }

    /// Model id.
    pub fn model_id(&self) -> String {
        format!("workflow:{}", self.name)
    }
}

/// The RunPod side of the adapter: where jobs go and what was set up.
#[derive(Clone)]
pub struct RemoteTarget {
    /// The client, when a key is present.
    pub client: Option<RunPodClient>,
    /// The endpoint id, when `comfy setup` made or found one.
    pub endpoint_id: Option<String>,
    /// The endpoint's worker image.
    pub image: Option<String>,
    /// RunPod's catalogue price per GPU hour of the dearest pool the endpoint may use, as setup read it.
    pub price_per_hour_usd: Option<f64>,
    /// Where started and ended jobs are recorded.
    pub jobs: Option<JobLog>,
    /// Total USD this tool may spend on RunPod jobs, worst cases counted until a job's actual cost is known.
    pub cap_usd: f64,
    /// Longest wait for a worker to take the job (cold start included) before it is cancelled.
    pub queue_timeout: Duration,
    /// Longest wait for a running job before it is cancelled.
    pub run_timeout: Duration,
    /// Model files (folder, file) that `comfy install` put on the network volume, besides those the image carries.
    pub volume_files: Vec<(String, String)>,
}

impl RemoteTarget {
    /// A target with the default waits: 10 minutes in the queue (a worker's first start downloads nothing, but loads
    /// the model image), 10 minutes running (the endpoint's own execution timeout).
    pub fn new(client: Option<RunPodClient>, endpoint_id: Option<String>, image: Option<String>) -> Self {
        RemoteTarget {
            client,
            endpoint_id,
            image,
            price_per_hour_usd: None,
            jobs: None,
            cap_usd: crate::comfy_route::DEFAULT_CAP_USD,
            queue_timeout: Duration::from_secs(600),
            run_timeout: Duration::from_millis(crate::runpod::EXECUTION_TIMEOUT_MS),
            volume_files: Vec::new(),
        }
    }

    fn ready(&self) -> Result<(&RunPodClient, &str), ProviderError> {
        let client = self.client.as_ref().ok_or_else(|| {
            ProviderError::not_configured("no RunPod API key: set RUNPOD_API_KEY or save it in HOI4 Agentic Setup").with_code("missing_key")
        })?;
        let ep = self
            .endpoint_id
            .as_deref()
            .ok_or_else(|| ProviderError::not_configured("no RunPod endpoint yet: run `hoi4-imagegen comfy setup`").with_code("no_endpoint"))?;
        Ok((client, ep))
    }

    fn started(&self, ep: &str, id: &str) {
        if let Some(log) = &self.jobs {
            log.started(ep, id);
        }
    }

    fn ended(&self, id: &str, outcome: &str) {
        if let Some(log) = &self.jobs {
            log.ended(id, outcome);
        }
    }

    /// A job ended after RunPod's status gave its times: record the actual cost in place of the worst case.
    fn ended_costed(&self, id: &str, outcome: &str, st: &crate::runpod::JobStatus) {
        let actual = match (self.price_per_hour_usd, st.execution_ms) {
            (Some(p), Some(run)) => Some(p * (run + st.delay_ms.unwrap_or(0)) as f64 / 1000.0 / 3600.0),
            _ => None,
        };
        if let Some(log) = &self.jobs {
            log.ended_with(id, outcome, actual);
        }
    }

    /// Check the spend cap and reserve this job's worst-case cost. Sends nothing. Returns the reservation key.
    fn reserve(&self) -> Result<Option<String>, ProviderError> {
        let worst = self.worst_case_usd().ok_or_else(|| {
            ProviderError::unsupported("RunPod's price for this endpoint is not known, so the job's worst-case cost cannot be checked against the spend cap. Run `hoi4-imagegen comfy setup` to read it")
                .with_code("spend_cap_reached")
        })?;
        self.check_cap(worst)?;
        Ok(self.jobs.as_ref().map(|log| {
            let key =
                format!("r{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
            log.reserve(&key, worst);
            key
        }))
    }

    /// Refuse when `worst` USD more would pass the spend cap. Sends nothing.
    pub fn check_cap(&self, worst: f64) -> Result<(), ProviderError> {
        let spent = self.jobs.as_ref().map_or(0.0, JobLog::spent_usd);
        if spent + worst > self.cap_usd + 1e-9 {
            return Err(ProviderError::unsupported(format!(
                "the RunPod spend cap would be passed: USD {spent:.2} already spent or reserved, up to USD {worst:.2} more for this job, cap USD {:.2}. Raise the cap with `hoi4-imagegen comfy cap <usd>` or the variable {}",
                self.cap_usd,
                crate::comfy_route::MAX_USD_ENV
            ))
            .with_code("spend_cap_reached"));
        }
        Ok(())
    }

    /// The upper bound of one job's cost from RunPod's published price: the longest queue wait plus the longest run,
    /// on one worker. `None` without a price.
    pub fn worst_case_usd(&self) -> Option<f64> {
        self.price_per_hour_usd.map(|p| p * (self.queue_timeout.as_secs_f64() + self.run_timeout.as_secs_f64()) / 3600.0)
    }
}

/// Adapter state.
pub struct ComfyProvider {
    desc: ProviderDescriptor,
    template: ComfyTemplate,
    endpoint: String,
    key: Option<ApiKey>,
    transport: Arc<dyn HttpTransport>,
    policy: HostPolicy,
    poll_interval: Duration,
    max_polls: u32,
    remote: Option<RemoteTarget>,
    progress: Option<ProgressWriter>,
}

impl ComfyProvider {
    /// Build the adapter. `endpoint` is the server's base URL, for example `http://127.0.0.1:8188`.
    pub fn new(cfg: &ProviderConfig, template: ComfyTemplate, key: Option<String>, transport: Arc<dyn HttpTransport>) -> Result<Self, String> {
        let endpoint = cfg.endpoint.clone().ok_or("providers.comfyui.endpoint is not set")?;
        let parsed = parse_url(&endpoint)?;
        let endpoint = format!("{}://{}{}", parsed.scheme, authority(&parsed), parsed.path_and_query.trim_end_matches('/'));
        let desc = Self::descriptor_for(&template, false);
        Ok(ComfyProvider {
            desc,
            template,
            endpoint,
            key: key.map(ApiKey::new),
            transport,
            policy: HostPolicy::user_endpoint(),
            poll_interval: Duration::from_secs(2),
            max_polls: 600,
            remote: None,
            progress: None,
        })
    }

    /// Build the adapter for RunPod serverless. The same template runs as on a local server.
    pub fn remote(template: ComfyTemplate, target: RemoteTarget, transport: Arc<dyn HttpTransport>) -> Self {
        let desc = Self::descriptor_for(&template, true);
        ComfyProvider {
            desc,
            template,
            endpoint: format!("https://{}/v2/{}", crate::runpod::JOB_HOST, target.endpoint_id.as_deref().unwrap_or("-")),
            key: None,
            transport,
            policy: HostPolicy::api(&[crate::runpod::JOB_HOST, crate::runpod::API_HOST]),
            poll_interval: Duration::from_secs(3),
            max_polls: u32::MAX,
            remote: Some(target),
            progress: None,
        }
    }

    /// True on the RunPod route.
    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// The template.
    pub fn template(&self) -> &ComfyTemplate {
        &self.template
    }

    /// The local server address (empty meaning on the remote route).
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn descriptor_for(template: &ComfyTemplate, remote: bool) -> ProviderDescriptor {
        let (cost, notes) = if remote {
            (
                CostModel::UnpublishedProxy { proxy_usd_by_quality: vec![], proxy_of: "RunPod bills GPU seconds at its published price".into() },
                "RunPod serverless: billed per second of worker time at RunPod's published price for the endpoint's GPU pool. Built from RunPod's documentation, not verified on real RunPod.".to_string(),
            )
        } else {
            (CostModel::Free, "Cost is the user's own compute.".to_string())
        };
        let model = ModelInfo {
            id: template.model_id(),
            status: ModelStatus::Current,
            recommended: true,
            max_refs: template.capabilities.max_refs.saturating_add(u8::from(template.capabilities.edit)),
            mask: false,
            alpha: if template.capabilities.alpha { AlphaSupport::Ga } else { AlphaSupport::None },
            sizes: SizeRule::Arbitrary { multiple: 8, min_pixels: 589_824, max_pixels: 2_359_296, max_edge: 2048, max_ratio: 4.0 },
            cost,
            async_job: true,
            supports_edit: template.capabilities.edit || template.capabilities.max_refs > 0,
            edit_model: None,
            notes,
        };
        if remote {
            return ProviderDescriptor {
                id: "comfyui".into(),
                display_name: "ComfyUI on RunPod serverless".into(),
                doc_url: "https://docs.runpod.io/serverless/endpoints/operation-reference".into(),
                retrieved: TABLES_RETRIEVED.into(),
                env_vars: vec![crate::comfy_route::RUNPOD_KEY_ENV.into()],
                hosts: vec![crate::runpod::JOB_HOST.into(), crate::runpod::API_HOST.into()],
                models: vec![model],
                terms_note: "Output rights follow the models in the workflow (FLUX.1 dev weights are non-commercial). The endpoint keeps no worker warm and stops idle workers after a few seconds. Not verified on real RunPod.".into(),
                live_verified: false,
            };
        }
        ProviderDescriptor {
            id: "comfyui".into(),
            display_name: "ComfyUI endpoint".into(),
            doc_url: "https://docs.comfy.org/development/comfyui-server/comms_routes".into(),
            retrieved: TABLES_RETRIEVED.into(),
            env_vars: vec!["COMFYUI_API_KEY".into()],
            hosts: vec![],
            models: vec![model],
            terms_note: "Output rights follow the models in the workflow (FLUX.2 Klein 9B weights are non-commercial). This adapter never starts or stops pods.".into(),
            live_verified: false,
        }
    }

    /// Override polling (tests use a tiny budget).
    pub fn with_polling(mut self, interval: Duration, max_polls: u32) -> Self {
        self.poll_interval = interval;
        self.max_polls = max_polls;
        self
    }

    /// Lower the per-request timeout of the local server (status checks must not hang on an address that drops packets).
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.policy.timeout = timeout;
        self
    }

    /// Override the RunPod waits (tests).
    pub fn with_remote_waits(mut self, queue: Duration, run: Duration) -> Self {
        if let Some(t) = self.remote.as_mut() {
            t.queue_timeout = queue;
            t.run_timeout = run;
        }
        self
    }

    /// The RunPod target, on the remote route.
    pub fn remote_target(&self) -> Option<&RemoteTarget> {
        self.remote.as_ref()
    }

    /// Write the stage of every generation to a progress file, for `hoi4-imagegen comfy progress`.
    pub fn with_progress(mut self, progress: ProgressWriter) -> Self {
        self.progress = Some(progress);
        self
    }

    fn stage(&self, stage: &str) {
        if let Some(p) = &self.progress {
            p.stage(stage);
        }
    }

    fn progress_job(&self, endpoint: Option<&str>, id: &str) {
        if let Some(p) = &self.progress {
            p.job(endpoint, id);
        }
    }

    /// Start one worker so that the start script on the endpoint runs and fills the volume, with a job that cannot make a
    /// picture. The job's graph holds one loader node for each model in `checks` and nothing that saves an image. The
    /// worker's own pre-flight (handler.py of worker-comfyui) answers `Node N (Class.field): 'file' not found in ...` for each
    /// file that is not on the volume, so a model that failed to install is named in the job's error. When every file is
    /// there, ComfyUI refuses the graph because it has no output, and the job fails, which is the expected end.
    /// The job is billed like any job (the worker's start and its downloads count), and the spend cap is checked first.
    /// `stage` is the stage shown by `comfy progress` while it runs.
    pub fn warm_up(&self, ctx: &CallContext, stage: &str, checks: &[ModelNeed]) -> Result<WarmUp, ProviderError> {
        let _progress = ProgressGuard(self.progress.clone());
        let t = self.remote.as_ref().ok_or_else(|| ProviderError::unsupported("not the RunPod route"))?;
        let (client, ep) = t.ready()?;
        self.stage(stage);
        let mut graph = serde_json::Map::new();
        for (i, m) in checks.iter().enumerate() {
            let (loader, input_name) = (m.loader.clone(), m.input.clone());
            graph.insert(format!("m{i}"), json!({"class_type": loader, "inputs": {input_name: m.file}}));
        }
        if graph.is_empty() {
            graph.insert("1".into(), json!({"class_type": "HOI4ImagegenWarmUp", "inputs": {}}));
        }
        let input = json!({"workflow": Value::Object(graph)});
        let (job, st, _) = self.drive_remote(t, client, ep, &input, ctx, true)?;
        self.stage("verify");
        let mut text = st.error.clone().unwrap_or_default();
        if let Some(o) = &st.output {
            text.push('\n');
            text.push_str(&o.to_string());
        }
        // the error may be JSON text, where the quotes of the worker's message are escaped
        let flat = text.replace("\\n", "\n").replace("\\'", "'");
        let failures = crate::startscript::parse_failures(&flat);
        let mut missing_files = Vec::new();
        for m in checks {
            let needle = format!("'{}' not found in", m.file);
            if let Some(line) = flat.lines().find(|l| l.contains(&needle)) {
                missing_files.push((m.file.clone(), line.trim().chars().take(300).collect::<String>()));
            }
        }
        Ok(WarmUp { job_id: job.id, state: st.state, delay_ms: st.delay_ms, execution_ms: st.execution_ms, failures, missing_files })
    }

    /// Cancel one local prompt: take it out of the queue, and interrupt ComfyUI only when that prompt is the one running,
    /// so a picture somebody else is making on the same server is never stopped.
    pub fn cancel_local_prompt(&self, id: &str) -> Result<(), ProviderError> {
        if self.remote.is_some() {
            return Err(ProviderError::unsupported("not the local route"));
        }
        let queue = self.get_json("/queue")?;
        let running = queue.get("queue_running").and_then(Value::as_array).is_some_and(|rows| rows.iter().any(|r| r.to_string().contains(id)));
        if running {
            let interrupt = self.with_key(HttpRequest { method: Method::Post, url: self.url("/interrupt"), headers: vec![], body: vec![] });
            send(&*self.transport, &self.policy, &interrupt)?;
        }
        let delete = self.with_key(HttpRequest::post_json(self.url("/queue"), &json!({"delete": [id]})));
        send(&*self.transport, &self.policy, &delete)?;
        Ok(())
    }

    fn secrets(&self) -> Vec<String> {
        self.key.iter().map(|k| k.expose().to_string()).collect()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.endpoint)
    }

    /// The key travels only over https or to a loopback host, never in cleartext over a network.
    fn with_key(&self, req: HttpRequest) -> HttpRequest {
        let safe = parse_url(&req.url).map(|u| u.scheme == "https" || is_loopback_host(&u.host)).unwrap_or(false);
        match (&self.key, safe) {
            (Some(k), true) => req.header("X-API-Key", k.expose()),
            _ => req,
        }
    }

    fn get_json(&self, path: &str) -> Result<Value, ProviderError> {
        let resp = send(&*self.transport, &self.policy, &self.with_key(HttpRequest::get(self.url(path))))?;
        if resp.status != 200 {
            return Err(status_error(resp.status, &resp.body, &self.secrets()));
        }
        serde_json::from_slice(&resp.body)
            .map_err(|e| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, format!("{path} did not return JSON: {e}")))
    }

    fn check_nodes(&self) -> Result<(), ProviderError> {
        let mut missing = Vec::new();
        for node in &self.template.required_nodes {
            let v = self.get_json(&format!("/object_info/{}", pct(node)))?;
            if v.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                missing.push(node.clone());
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(ProviderError::unsupported(format!(
                "the ComfyUI server at {} lacks node(s) {} that workflow '{}' requires. Install the custom nodes or choose another workflow",
                self.endpoint,
                missing.join(", "),
                self.template.name
            ))
            .with_code("missing_nodes"))
        }
    }

    fn upload(&self, png: &[u8]) -> Result<String, ProviderError> {
        let name = format!("hoi4_{}.png", &sha256_hex(png)[..16]);
        let (boundary, body) = multipart(&[
            Part::File { name: "image", filename: &name, content_type: "image/png", bytes: png },
            Part::Text { name: "type", value: "input" },
            Part::Text { name: "overwrite", value: "true" },
        ]);
        let mut req = self.with_key(HttpRequest { method: Method::Post, url: self.url("/upload/image"), headers: vec![], body });
        req.headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={boundary}")));
        let resp = send(&*self.transport, &self.policy, &req)?;
        if resp.status != 200 {
            return Err(status_error(resp.status, &resp.body, &self.secrets()));
        }
        let v: Value = serde_json::from_slice(&resp.body)
            .map_err(|e| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, format!("upload response is not JSON: {e}")))?;
        let stored = v
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, "upload response has no name"))?;
        Ok(match v.get("subfolder").and_then(Value::as_str) {
            Some(s) if !s.is_empty() => format!("{s}/{stored}"),
            _ => stored.to_string(),
        })
    }

    fn set_slot(&self, graph: &mut Value, slot: &str, value: Value) -> Result<(), ProviderError> {
        let s = self
            .template
            .slots
            .get(slot)
            .ok_or_else(|| ProviderError::unsupported(format!("workflow '{}' has no '{slot}' slot", self.template.name)))?;
        graph[&s.node]["inputs"][&s.input] = value;
        Ok(())
    }

    /// The graph with every slot filled, public for tests.
    pub fn fill_graph(&self, req: &ImageRequest, uploads: &[String], edit_upload: Option<&str>, size: (u32, u32)) -> Result<Value, ProviderError> {
        let mut graph = self.template.graph.clone();
        self.set_slot(&mut graph, "prompt", json!(req.prompt))?;
        if self.template.slots.contains_key("negative") {
            self.set_slot(&mut graph, "negative", json!(req.negative.join(", ")))?;
        }
        for (slot, v) in [("width", size.0), ("height", size.1)] {
            if self.template.slots.contains_key(slot) {
                self.set_slot(&mut graph, slot, json!(v))?;
            }
        }
        if self.template.slots.contains_key("seed") {
            let seed = req.seed.unwrap_or_else(|| {
                let h = sha256_hex(req.idempotency_key.as_deref().unwrap_or(&req.prompt).as_bytes());
                u64::from_str_radix(&h[..12], 16).unwrap_or(0)
            });
            self.set_slot(&mut graph, "seed", json!(seed))?;
        }
        for (i, name) in uploads.iter().enumerate() {
            self.set_slot(&mut graph, &format!("ref_{i}"), json!(name))?;
        }
        if let Some(name) = edit_upload {
            self.set_slot(&mut graph, "edit_image", json!(name))?;
        }
        Ok(graph)
    }

    fn validate(&self, req: &ImageRequest) -> Result<(), ProviderError> {
        if req.model != self.template.model_id() {
            return Err(ProviderError::unsupported(format!("this endpoint serves '{}', not '{}'", self.template.model_id(), req.model)));
        }
        if req.refs.len() > usize::from(self.template.capabilities.max_refs) {
            return Err(ProviderError::unsupported(format!(
                "workflow '{}' takes {} reference image(s), this request has {}. Extra references are never dropped silently",
                self.template.name,
                self.template.capabilities.max_refs,
                req.refs.len()
            )));
        }
        if req.edit.is_some() && !self.template.capabilities.edit {
            return Err(ProviderError::unsupported(format!("workflow '{}' has no edit_image slot", self.template.name)));
        }
        if req.edit.as_ref().map(|e| e.mask_png.is_some()).unwrap_or(false) {
            return Err(ProviderError::unsupported("masks are not supported by the ComfyUI adapter"));
        }
        Ok(())
    }

    fn job_for(&self, id: String) -> JobRef {
        JobRef {
            provider: "comfyui".into(),
            id: id.clone(),
            status_url: Some(self.url(&format!("/history/{}", pct(&id)))),
            response_url: Some(self.url(&format!("/history/{}", pct(&id)))),
            cancel_url: Some(self.url("/interrupt")),
            model: self.template.model_id(),
        }
    }

    /// Look in `/history/{id}`. `None` while the job is still pending.
    fn history(&self, id: &str) -> Result<Option<Value>, ProviderError> {
        let v = self.get_json(&format!("/history/{}", pct(id)))?;
        Ok(v.get(id).cloned())
    }

    fn collect(&self, job: &JobRef, entry: &Value) -> Result<ProviderOutput, ProviderError> {
        if entry.pointer("/status/status_str").and_then(Value::as_str) == Some("error") {
            let detail = entry.pointer("/status/messages").map(|m| m.to_string()).unwrap_or_default();
            return Err(ProviderError::new(
                ErrorKind::ServerError,
                RetryClass::Terminal,
                format!("the workflow failed: {}", crate::transport::redact(&detail.chars().take(400).collect::<String>(), &self.secrets())),
            )
            .with_job(job.clone()));
        }
        let image = entry.pointer(&format!("/outputs/{}/images/0", self.template.output_node)).ok_or_else(|| {
            ProviderError::new(
                ErrorKind::MalformedResponse,
                RetryClass::SafeSameInputs,
                format!("the job finished but node '{}' produced no image", self.template.output_node),
            )
            .with_job(job.clone())
        })?;
        let filename = image.get("filename").and_then(Value::as_str).unwrap_or("");
        let subfolder = image.get("subfolder").and_then(Value::as_str).unwrap_or("");
        let kind = image.get("type").and_then(Value::as_str).unwrap_or("output");
        if filename.is_empty() {
            return Err(ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, "the output image has no filename")
                .with_job(job.clone()));
        }
        let path = format!("/view?filename={}&subfolder={}&type={}", pct(filename), pct(subfolder), pct(kind));
        let resp = send(&*self.transport, &self.policy, &self.with_key(HttpRequest::get(self.url(&path)))).map_err(|e| e.with_job(job.clone()))?;
        if resp.status != 200 {
            return Err(status_error(resp.status, &resp.body, &self.secrets()).with_job(job.clone()));
        }
        Ok(ProviderOutput {
            mime: sniff_mime(&resp.body).to_string(),
            image: resp.body,
            provider_request_id: Some(job.id.clone()),
            usage: None,
            actual_usd: Some(0.0),
            usage_unknown: false,
            model_echo: Some(self.template.model_id()),
            notes: vec![],
            job: Some(job.clone()),
        })
    }

    /// The model files a local server offers for the loaders the template uses, and the template's files it lacks.
    /// One `GET /object_info/<loader>` per loader class.
    pub fn local_models(&self) -> Result<(Vec<String>, Vec<String>), ProviderError> {
        let mut offered: Vec<String> = Vec::new();
        let mut missing = Vec::new();
        let mut asked: BTreeMap<String, Value> = BTreeMap::new();
        for need in &self.template.models {
            if !asked.contains_key(&need.loader) {
                let v = self.get_json(&format!("/object_info/{}", pct(&need.loader)))?;
                asked.insert(need.loader.clone(), v);
            }
            let info = &asked[&need.loader];
            let spec = info
                .pointer(&format!("/{}/input/required/{}", need.loader, need.input))
                .or_else(|| info.pointer(&format!("/{}/input/optional/{}", need.loader, need.input)));
            let files = spec.map(combo_options).unwrap_or_default();
            for f in &files {
                if !offered.contains(f) {
                    offered.push(f.clone());
                }
            }
            if !files.iter().any(|f| f == &need.file) {
                missing.push(format!("{}/{}", need.folder, need.file));
            }
        }
        offered.sort();
        Ok((offered, missing))
    }

    /// The template's model files the RunPod endpoint's image does not carry. Unknown images and templates that list no
    /// models are refused, because a job would fail only after a paid cold start.
    pub fn remote_missing_models(&self) -> Result<Vec<String>, ProviderError> {
        let t = self.remote.as_ref().ok_or_else(|| ProviderError::unsupported("not the RunPod route"))?;
        let image = t.image.as_deref().unwrap_or("");
        let variant = image_variant(image).ok_or_else(|| {
            ProviderError::unsupported(format!(
                "the endpoint runs '{image}', not a worker-comfyui image this tool knows. Run `hoi4-imagegen comfy setup`"
            ))
            .with_code("endpoint_image_mismatch")
        })?;
        let carried = image_models(&variant).ok_or_else(|| {
            ProviderError::unsupported(format!("this tool does not know which models the worker-comfyui '{variant}' image carries"))
                .with_code("endpoint_image_mismatch")
        })?;
        if self.template.models.is_empty() {
            return Err(ProviderError::unsupported(format!(
                "workflow '{}' lists no models, so it cannot be checked against the RunPod image. Add a models list to the template",
                self.template.name
            ))
            .with_code("missing_models"));
        }
        Ok(self
            .template
            .models
            .iter()
            .filter(|m| !carried.contains(&(m.folder.as_str(), m.file.as_str())))
            .filter(|m| !t.volume_files.iter().any(|(d, f)| d == &m.folder && f == &m.file))
            .map(|m| format!("{}/{}", m.folder, m.file))
            .collect())
    }

    fn remote_job(&self, client: &RunPodClient, ep: &str, id: &str) -> JobRef {
        JobRef {
            provider: "comfyui".into(),
            id: id.to_string(),
            status_url: Some(client.job_url(ep, &format!("/status/{}", pct(id)))),
            response_url: Some(client.job_url(ep, &format!("/status/{}", pct(id)))),
            cancel_url: Some(client.job_url(ep, &format!("/cancel/{}", pct(id)))),
            model: self.template.model_id(),
        }
    }

    fn collect_remote(&self, job: &JobRef, st: &crate::runpod::JobStatus, notes: Vec<String>) -> Result<ProviderOutput, ProviderError> {
        let bad = |m: String| ProviderError::new(ErrorKind::MalformedResponse, RetryClass::Terminal, m).with_code("bad_output").with_job(job.clone());
        let image = st.output.as_ref().and_then(|o| o.pointer("/images/0")).ok_or_else(|| {
            let errors = st.output.as_ref().and_then(|o| o.get("errors")).map(|e| format!(": {e}")).unwrap_or_default();
            bad(format!("the job finished but the worker returned no image{}", errors.chars().take(400).collect::<String>()))
        })?;
        let kind = image.get("type").and_then(Value::as_str).unwrap_or("base64");
        if kind != "base64" {
            return Err(bad(format!("the worker returned the image as '{kind}'. Only base64 output is read, so leave the worker's S3 upload off")));
        }
        let data = image.get("data").and_then(Value::as_str).ok_or_else(|| bad("the worker's image has no data".into()))?;
        let data = data.split_once(";base64,").map_or(data, |(_, d)| d);
        let bytes = b64_decode(data).map_err(|e| e.with_code("bad_output").with_job(job.clone()))?;
        let mime = sniff_mime(&bytes);
        if mime == "application/octet-stream" {
            return Err(bad("the worker's image is not a PNG, JPEG or WebP".into()));
        }
        let usage = json!({"delay_ms": st.delay_ms, "execution_ms": st.execution_ms});
        Ok(ProviderOutput {
            mime: mime.to_string(),
            image: bytes,
            provider_request_id: Some(job.id.clone()),
            usage: Some(usage),
            actual_usd: None,
            usage_unknown: true,
            model_echo: Some(self.template.model_id()),
            notes,
            job: Some(job.clone()),
        })
    }

    /// Cancel a remote job, best effort, and record it as ended.
    fn stop_remote(&self, t: &RemoteTarget, client: &RunPodClient, ep: &str, id: &str, outcome: &str) {
        let _ = client.cancel(ep, id);
        t.ended(id, outcome);
    }

    fn run_remote(&self, t: &RemoteTarget, req: &ImageRequest, ctx: &CallContext, size: (u32, u32)) -> Result<ProviderOutput, ProviderError> {
        let (client, ep) = t.ready()?;
        let missing = self.remote_missing_models()?;
        if !missing.is_empty() {
            return Err(ProviderError::unsupported(format!(
                "the RunPod endpoint's image {} lacks {} that workflow '{}' loads",
                t.image.as_deref().unwrap_or("?"),
                missing.join(", "),
                self.template.name
            ))
            .with_code("endpoint_image_mismatch"));
        }
        let mut images = Vec::new();
        let mut names = Vec::new();
        for r in &req.refs {
            let name = format!("hoi4_{}.png", &sha256_hex(&r.png)[..16]);
            images.push(json!({"name": name, "image": b64(&r.png)}));
            names.push(name);
        }
        let edit_name = match &req.edit {
            Some(e) => {
                let name = format!("hoi4_{}.png", &sha256_hex(&e.base_png)[..16]);
                images.push(json!({"name": name, "image": b64(&e.base_png)}));
                Some(name)
            }
            None => None,
        };
        let graph = self.fill_graph(req, &names, edit_name.as_deref(), size)?;
        let mut input = json!({"workflow": graph});
        if !images.is_empty() {
            input["images"] = Value::Array(images);
        }
        let (job, st, notes) = self.drive_remote(t, client, ep, &input, ctx, false)?;
        self.stage("fetching");
        self.collect_remote(&job, &st, notes)
    }

    /// Reserve the worst-case cost, submit one job and follow it to the end. A failed job is an error, except that a
    /// warm-up job (`warmup`) is meant to fail after the worker has started, so its end is returned as it is.
    fn drive_remote(
        &self,
        t: &RemoteTarget,
        client: &RunPodClient,
        ep: &str,
        input: &Value,
        ctx: &CallContext,
        warmup: bool,
    ) -> Result<(JobRef, crate::runpod::JobStatus, Vec<String>), ProviderError> {
        let key = t.reserve()?;
        let id = match client.submit(ep, input) {
            Ok(id) => id,
            Err(e) => {
                // a job that may exist keeps its reservation. One that was refused costs nothing
                if let (Some(k), Some(log)) = (&key, &t.jobs) {
                    if e.retry != RetryClass::ReconcileFirst {
                        log.release(k);
                    }
                }
                return Err(e);
            }
        };
        match (&key, &t.jobs) {
            (Some(k), Some(log)) => log.started_for(ep, &id, k),
            _ => t.started(ep, &id),
        }
        let job = self.remote_job(client, ep, &id);
        ctx.notify(&job);
        self.progress_job(Some(ep), &id);
        let (mut queued, mut running) = (Duration::ZERO, Duration::ZERO);
        let mut failures = 0u32;
        let mut notes = Vec::new();
        let mut polls = 0u32;
        loop {
            if ctx.cancel.is_cancelled() {
                self.stop_remote(t, client, ep, &id, "cancelled");
                return Err(ProviderError::new(ErrorKind::Cancelled, RetryClass::Terminal, "cancelled; the RunPod job was cancelled too")
                    .with_code("cancelled")
                    .with_job(job));
            }
            if polls >= self.max_polls {
                self.stop_remote(t, client, ep, &id, "poll_budget");
                return Err(ProviderError::new(
                    ErrorKind::Transport,
                    RetryClass::Terminal,
                    "the polling budget ran out; the RunPod job was cancelled",
                )
                .with_code("run_timeout")
                .with_job(job));
            }
            polls += 1;
            let st = match client.status(ep, &id) {
                Ok(st) => {
                    failures = 0;
                    st
                }
                Err(e) if failures < 3 && matches!(e.kind, ErrorKind::Transport | ErrorKind::ServerError | ErrorKind::RateLimited) => {
                    failures += 1;
                    ctx.sleeper.sleep(self.poll_interval);
                    queued += self.poll_interval;
                    continue;
                }
                Err(e) => {
                    // the status cannot be read: cancel, so no paid job is left behind
                    self.stop_remote(t, client, ep, &id, "status_error");
                    return Err(ProviderError { message: format!("{}. The RunPod job was cancelled", e.message), ..e }.with_job(job));
                }
            };
            match st.state.as_str() {
                "COMPLETED" => {
                    t.ended_costed(&id, "completed", &st);
                    if let Some(d) = st.delay_ms.filter(|d| *d >= 10_000) {
                        notes.push(format!("waited {} s for a RunPod worker (a cold start when no worker was up)", d / 1000));
                    }
                    return Ok((job, st, notes));
                }
                "FAILED" => {
                    t.ended_costed(&id, if warmup { "warmup" } else { "failed" }, &st);
                    if warmup {
                        return Ok((job, st, notes));
                    }
                    return Err(ProviderError::new(
                        ErrorKind::ServerError,
                        RetryClass::Terminal,
                        format!("the workflow failed on the RunPod worker: {}", st.error.as_deref().unwrap_or("no reason given")),
                    )
                    .with_code("job_failed")
                    .with_job(job));
                }
                "CANCELLED" => {
                    t.ended(&id, "cancelled");
                    return Err(ProviderError::new(ErrorKind::Cancelled, RetryClass::Terminal, "RunPod cancelled the job")
                        .with_code("cancelled")
                        .with_job(job));
                }
                "TIMED_OUT" => {
                    t.ended_costed(&id, "timed_out", &st);
                    return Err(ProviderError::new(
                        ErrorKind::ServerError,
                        RetryClass::Terminal,
                        "RunPod stopped the job at the endpoint's execution timeout",
                    )
                    .with_code("job_timed_out")
                    .with_job(job));
                }
                "NOT_FOUND" => {
                    t.ended(&id, "gone");
                    return Err(ProviderError::new(
                        ErrorKind::ServerError,
                        RetryClass::Terminal,
                        "RunPod no longer knows the job (its time to live ran out)",
                    )
                    .with_code("job_expired")
                    .with_job(job));
                }
                "IN_PROGRESS" => {
                    if !warmup {
                        self.stage("sampling");
                    }
                    running += self.poll_interval;
                    if running > t.run_timeout {
                        self.stop_remote(t, client, ep, &id, "run_timeout");
                        return Err(ProviderError::new(
                            ErrorKind::ServerError,
                            RetryClass::Terminal,
                            format!("the job ran longer than {} s and was cancelled", t.run_timeout.as_secs()),
                        )
                        .with_code("run_timeout")
                        .with_job(job));
                    }
                }
                _ => {
                    // IN_QUEUE: no worker has taken the job yet, which includes a worker's cold start
                    if !warmup {
                        self.stage("queued");
                    }
                    queued += self.poll_interval;
                    if queued > t.queue_timeout {
                        self.stop_remote(t, client, ep, &id, "queue_timeout");
                        return Err(ProviderError::new(
                            ErrorKind::ServerError,
                            RetryClass::SafeSameInputs,
                            format!("no RunPod worker took the job within {} s, so it was cancelled", t.queue_timeout.as_secs()),
                        )
                        .with_code("queue_timeout")
                        .with_job(job));
                    }
                }
            }
            ctx.sleeper.sleep(self.poll_interval);
        }
    }

    fn run(&self, req: &ImageRequest, ctx: &CallContext) -> Result<ProviderOutput, ProviderError> {
        let _progress = ProgressGuard(self.progress.clone());
        self.stage("queued");
        self.validate(req)?;
        let size = self.prepare(req)?;
        if let Some(t) = &self.remote {
            return self.run_remote(t, req, ctx, size);
        }
        self.check_nodes()?;
        if !self.template.models.is_empty() {
            let (_, missing) = self.local_models()?;
            if !missing.is_empty() {
                return Err(ProviderError::unsupported(format!(
                    "the ComfyUI server at {} lacks model file(s) {} that workflow '{}' loads",
                    self.endpoint,
                    missing.join(", "),
                    self.template.name
                ))
                .with_code("missing_models"));
            }
        }
        let mut uploads = Vec::new();
        for r in &req.refs {
            uploads.push(self.upload(&r.png)?);
        }
        let edit_upload = match &req.edit {
            Some(e) => Some(self.upload(&e.base_png)?),
            None => None,
        };
        let graph = self.fill_graph(req, &uploads, edit_upload.as_deref(), size)?;
        let client_id = format!("hoi4-imagegen-{}", &sha256_hex(req.idempotency_key.as_deref().unwrap_or(&req.prompt).as_bytes())[..16]);
        let body = json!({"prompt": graph, "client_id": client_id});
        let resp = send(&*self.transport, &self.policy, &self.with_key(HttpRequest::post_json(self.url("/prompt"), &body)))?;
        if resp.status != 200 {
            return Err(status_error(resp.status, &resp.body, &self.secrets()));
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|e| {
            ProviderError::new(ErrorKind::MalformedResponse, RetryClass::ReconcileFirst, format!("/prompt did not return JSON: {e}; a job may exist"))
        })?;
        if let Some(errs) = v.get("node_errors").and_then(Value::as_object) {
            if !errs.is_empty() {
                return Err(ProviderError::new(
                    ErrorKind::BadRequest,
                    RetryClass::Terminal,
                    format!("ComfyUI rejected the workflow: {}", Value::Object(errs.clone()).to_string().chars().take(500).collect::<String>()),
                ));
            }
        }
        let id = v
            .get("prompt_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ProviderError::new(ErrorKind::MalformedResponse, RetryClass::ReconcileFirst, "/prompt returned no prompt_id; a job may exist")
            })?
            .to_string();
        let job = self.job_for(id.clone());
        ctx.notify(&job);
        self.progress_job(None, &id);
        self.stage("sampling");
        for _ in 0..self.max_polls {
            if ctx.cancel.is_cancelled() {
                let _ = self.cancel(&job, ctx);
                return Err(ProviderError::new(ErrorKind::Cancelled, RetryClass::Terminal, "cancelled").with_job(job));
            }
            // /history only lists a prompt once it has finished (or failed), so presence means done
            if let Some(entry) = self.history(&id).map_err(|e| e.with_job(job.clone()))? {
                self.stage("fetching");
                return self.collect(&job, &entry);
            }
            ctx.sleeper.sleep(self.poll_interval);
        }
        Err(ProviderError::new(
            ErrorKind::Transport,
            RetryClass::ReconcileFirst,
            "the workflow is still running after the polling budget; reconcile it by id",
        )
        .with_job(job))
    }
}

/// How a warm-up job ended.
#[derive(Debug, Clone, PartialEq)]
pub struct WarmUp {
    /// The RunPod job id.
    pub job_id: String,
    /// RunPod's final state of the job (`FAILED` is the expected one).
    pub state: String,
    /// Milliseconds the job waited for a worker, the start script included.
    pub delay_ms: Option<u64>,
    /// Milliseconds it ran.
    pub execution_ms: Option<u64>,
    /// Failures of the start script that the job's output or error carried (usually none: see the module notes).
    pub failures: Vec<crate::startscript::Failure>,
    /// Model files the worker's own pre-flight said were not on the volume: file name and the worker's line.
    pub missing_files: Vec<(String, String)>,
}

/// Marks the progress file idle when a generation ends, however it ends.
struct ProgressGuard(Option<ProgressWriter>);

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            p.finish();
        }
    }
}

/// The choices of a ComfyUI combo input, in the old (`[[a, b], {...}]`) or the new (`["COMBO", {"options": [a, b]}]`) form.
fn combo_options(spec: &Value) -> Vec<String> {
    let list = match spec.get(0) {
        Some(Value::Array(a)) => Some(a),
        Some(Value::String(s)) if s == "COMBO" => spec.pointer("/1/options").and_then(Value::as_array),
        _ => None,
    };
    list.into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

fn authority(u: &crate::transport::ParsedUrl) -> String {
    let host = if u.host.contains(':') { format!("[{}]", u.host) } else { u.host.clone() };
    match u.port {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// Percent-encode everything except unreserved characters.
pub fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A multipart part.
pub enum Part<'a> {
    /// A text field.
    Text {
        /// Field name.
        name: &'a str,
        /// Value.
        value: &'a str,
    },
    /// A file field.
    File {
        /// Field name.
        name: &'a str,
        /// File name.
        filename: &'a str,
        /// Content type.
        content_type: &'a str,
        /// Bytes.
        bytes: &'a [u8],
    },
}

/// Build a multipart/form-data body. The boundary derives from the content hash so it cannot appear in it.
pub fn multipart(parts: &[Part<'_>]) -> (String, Vec<u8>) {
    let mut material = Vec::new();
    for p in parts {
        match p {
            Part::Text { name, value } => material.extend_from_slice(format!("{name}={value};").as_bytes()),
            Part::File { bytes, .. } => material.extend_from_slice(bytes),
        }
    }
    let boundary = format!("hoi4imagegen{}", &sha256_hex(&material)[..24]);
    let mut body = Vec::new();
    for p in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match p {
            Part::Text { name, value } => {
                body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
            }
            Part::File { name, filename, content_type, bytes } => {
                body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n")
                        .as_bytes(),
                );
                body.extend_from_slice(bytes);
                body.extend_from_slice(b"\r\n");
            }
        }
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (boundary, body)
}

impl ImageProvider for ComfyProvider {
    fn id(&self) -> &str {
        "comfyui"
    }

    fn descriptor(&self) -> &ProviderDescriptor {
        &self.desc
    }

    fn is_configured(&self) -> bool {
        self.remote.as_ref().is_none_or(|t| t.client.is_some() && t.endpoint_id.is_some())
    }

    fn default_model(&self, _editing: bool) -> String {
        self.template.model_id()
    }

    fn prepare(&self, req: &ImageRequest) -> Result<(u32, u32), ProviderError> {
        self.validate(req)?;
        choose_size(&self.desc.models[0].sizes, [req.width, req.height])
    }

    fn estimate(&self, req: &ImageRequest) -> Result<CostEstimate, ProviderError> {
        self.validate(req)?;
        if let Some(t) = &self.remote {
            let (usd, basis) = match (t.worst_case_usd(), t.price_per_hour_usd) {
                (Some(usd), Some(p)) => (usd, format!(
                    "upper bound from RunPod's catalogue price of USD {p} per GPU hour (read by `comfy setup`), for one worker over the longest queue wait ({} s) and run ({} s). RunPod bills the seconds the worker runs, usually far less",
                    t.queue_timeout.as_secs(), t.run_timeout.as_secs())),
                _ => (0.0, "RunPod bills worker seconds at its published price for the endpoint's GPU pool. Run `hoi4-imagegen comfy setup` to read that price".to_string()),
            };
            return Ok(CostEstimate { usd, basis, usage_unknown: true, funding: Funding::UserKey });
        }
        Ok(CostEstimate {
            usd: 0.0,
            basis: "no provider fee: local or self-hosted compute. RunPod GPU time is billed by RunPod and is not estimated here".into(),
            usage_unknown: false,
            funding: Funding::Local,
        })
    }

    fn generate(&self, req: &ImageRequest, ctx: &CallContext) -> Result<ProviderOutput, ProviderError> {
        if req.edit.is_some() {
            return Err(ProviderError::unsupported("generate was called with an edit request"));
        }
        self.run(req, ctx)
    }

    fn edit(&self, req: &ImageRequest, ctx: &CallContext) -> Result<ProviderOutput, ProviderError> {
        if req.edit.is_none() {
            return Err(ProviderError::unsupported("edit was called without a base image"));
        }
        self.run(req, ctx)
    }

    fn reconcile(&self, job: &JobRef, _ctx: &CallContext) -> Result<Reconciled, ProviderError> {
        if let Some(t) = &self.remote {
            let (client, ep) = t.ready()?;
            let st = client.status(ep, &job.id)?;
            return Ok(match st.state.as_str() {
                "COMPLETED" => {
                    t.ended(&job.id, "completed");
                    Reconciled::Completed(Box::new(self.collect_remote(job, &st, vec![])?))
                }
                "IN_QUEUE" | "IN_PROGRESS" => Reconciled::Pending,
                other => {
                    t.ended(&job.id, &other.to_ascii_lowercase());
                    Reconciled::Failed(match &st.error {
                        Some(e) => format!("RunPod says {other}: {e}"),
                        None => format!("RunPod says {other}"),
                    })
                }
            });
        }
        match self.history(&job.id)? {
            None => Ok(Reconciled::Pending),
            Some(entry) => {
                if entry.pointer("/status/status_str").and_then(Value::as_str) == Some("error") {
                    return Ok(Reconciled::Failed("the workflow reported an error".into()));
                }
                Ok(Reconciled::Completed(Box::new(self.collect(job, &entry)?)))
            }
        }
    }

    fn cancel(&self, job: &JobRef, _ctx: &CallContext) -> Result<(), ProviderError> {
        if let Some(t) = &self.remote {
            let (client, ep) = t.ready()?;
            client.cancel(ep, &job.id)?;
            t.ended(&job.id, "cancelled");
            return Ok(());
        }
        let interrupt = self.with_key(HttpRequest { method: Method::Post, url: self.url("/interrupt"), headers: vec![], body: vec![] });
        send(&*self.transport, &self.policy, &interrupt)?;
        let delete = self.with_key(HttpRequest::post_json(self.url("/queue"), &json!({"delete": [job.id]})));
        send(&*self.transport, &self.policy, &delete)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::FixtureTransport;
    use crate::types::{CancelToken, EditSpec, ProviderRef, Sleeper};
    use imagegen_core::pixels::{encode_png, Rgba};
    use imagegen_core::refs::RefRole;

    // SYNTHETIC fixtures: the ComfyUI replies are written from the documented routes, not recorded from a server.

    fn png() -> Vec<u8> {
        encode_png(&Rgba::filled(4, 4, [9, 9, 9, 255])).unwrap()
    }

    fn template_json(extra_slots: &str, caps: &str) -> String {
        format!(
            r#"{{
              "name": "t2i", "version": 1,
              "required_nodes": ["KSampler", "SaveImage"],
              "slots": {{
                "prompt": {{"node": "6", "input": "text"}},
                "negative": {{"node": "7", "input": "text"}},
                "width": {{"node": "5", "input": "width"}},
                "height": {{"node": "5", "input": "height"}},
                "seed": {{"node": "3", "input": "seed"}}{extra_slots}
              }},
              "output_node": "9",
              "capabilities": {caps},
              "graph": {{
                "3": {{"class_type": "KSampler", "inputs": {{"seed": 0, "steps": 24}}}},
                "5": {{"class_type": "EmptyLatentImage", "inputs": {{"width": 512, "height": 512}}}},
                "6": {{"class_type": "CLIPTextEncode", "inputs": {{"text": ""}}}},
                "7": {{"class_type": "CLIPTextEncode", "inputs": {{"text": ""}}}},
                "9": {{"class_type": "SaveImage", "inputs": {{"filename_prefix": "hoi4"}}}},
                "10": {{"class_type": "LoadImage", "inputs": {{"image": "x.png"}}}},
                "11": {{"class_type": "LoadImage", "inputs": {{"image": "y.png"}}}}
              }}
            }}"#
        )
    }

    fn plain_template() -> ComfyTemplate {
        ComfyTemplate::from_json(&template_json("", "{}")).unwrap()
    }

    fn ref_template() -> ComfyTemplate {
        ComfyTemplate::from_json(&template_json(
            r#", "ref_0": {"node": "10", "input": "image"}, "edit_image": {"node": "11", "input": "image"}"#,
            r#"{"max_refs": 1, "edit": true}"#,
        ))
        .unwrap()
    }

    fn provider(t: ComfyTemplate, fixture: Arc<FixtureTransport>) -> ComfyProvider {
        let cfg = ProviderConfig { endpoint: Some("http://127.0.0.1:8188".into()), ..Default::default() };
        ComfyProvider::new(&cfg, t, None, fixture).unwrap().with_polling(Duration::from_millis(1), 4)
    }

    fn request() -> ImageRequest {
        ImageRequest {
            model: "workflow:t2i".into(),
            prompt: "an iron wall".into(),
            negative: vec!["text".into(), "watermark".into()],
            width: 156,
            height: 210,
            transparent: false,
            quality: None,
            refs: vec![],
            edit: None,
            idempotency_key: Some("k-1".into()),
            seed: Some(42),
        }
    }

    fn server(fixture: &FixtureTransport) {
        fixture.respond(Method::Get, "/object_info/KSampler", 200, &[], r#"{"KSampler":{"input":{}}}"#);
        fixture.respond(Method::Get, "/object_info/SaveImage", 200, &[], r#"{"SaveImage":{"input":{}}}"#);
        fixture.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"pid-synthetic-1","number":1,"node_errors":{}}"#);
        fixture.respond(Method::Get, "$/history/pid-synthetic-1", 200, &[], "{}");
        let done = json!({"pid-synthetic-1": {"status": {"status_str": "success", "completed": true},
            "outputs": {"9": {"images": [{"filename": "hoi4_00001_.png", "subfolder": "", "type": "output"}]}}}});
        fixture.respond(Method::Get, "$/history/pid-synthetic-1", 200, &[], serde_json::to_vec(&done).unwrap());
        fixture.respond(Method::Get, "/view?filename=hoi4_00001_.png", 200, &[("content-type", "image/png")], png());
        fixture.respond(Method::Post, "/upload/image", 200, &[], r#"{"name":"uploaded.png","subfolder":"","type":"input"}"#);
    }

    #[test]
    fn template_validation_catches_broken_files() {
        assert!(ComfyTemplate::from_json("not json").is_err());
        let bad_node = template_json("", "{}").replace(r#""output_node": "9""#, r#""output_node": "99""#);
        assert!(ComfyTemplate::from_json(&bad_node).unwrap_err().contains("output_node"));
        let bad_input = template_json("", "{}").replace(r#""input": "text"}"#, r#""input": "nonsense"}"#);
        assert!(ComfyTemplate::from_json(&bad_input).unwrap_err().contains("no input"));
        let missing_ref = template_json("", r#"{"max_refs": 1}"#);
        assert!(ComfyTemplate::from_json(&missing_ref).unwrap_err().contains("ref_0"));
        assert_eq!(plain_template().model_id(), "workflow:t2i");
    }

    #[test]
    fn graph_slots_are_filled_without_touching_other_inputs() {
        let p = provider(ref_template(), Arc::new(FixtureTransport::new()));
        let g = p.fill_graph(&request(), &["ref.png".into()], Some("base.png"), (640, 896)).unwrap();
        assert_eq!(g["6"]["inputs"]["text"], "an iron wall");
        assert_eq!(g["7"]["inputs"]["text"], "text, watermark");
        assert_eq!(g["5"]["inputs"]["width"], 640);
        assert_eq!(g["5"]["inputs"]["height"], 896);
        assert_eq!(g["3"]["inputs"]["seed"], 42);
        assert_eq!(g["3"]["inputs"]["steps"], 24, "inputs outside the slots stay as the template had them");
        assert_eq!(g["10"]["inputs"]["image"], "ref.png");
        assert_eq!(g["11"]["inputs"]["image"], "base.png");
    }

    #[test]
    fn full_flow_checks_nodes_submits_polls_and_downloads() {
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let p = provider(plain_template(), fixture.clone());
        let out = p.generate(&request(), &CallContext::new()).unwrap();
        assert_eq!(out.image, png());
        assert_eq!(out.mime, "image/png");
        assert_eq!(out.job.as_ref().unwrap().id, "pid-synthetic-1");
        assert_eq!(out.actual_usd, Some(0.0));
        let reqs = fixture.requests();
        let order: Vec<&str> = reqs.iter().map(|r| r.url.as_str()).collect();
        let first_prompt = order.iter().position(|u| u.ends_with("/prompt")).unwrap();
        assert!(order[..first_prompt].iter().all(|u| u.contains("/object_info/")), "nodes are checked before anything is submitted: {order:?}");
        let sent: Value = serde_json::from_slice(&reqs[first_prompt].body).unwrap();
        assert_eq!(sent["prompt"]["6"]["inputs"]["text"], "an iron wall");
        assert!(sent["client_id"].as_str().unwrap().starts_with("hoi4-imagegen-"));
        assert!(reqs.iter().all(|r| r.url.starts_with("http://127.0.0.1:8188/")));
    }

    #[test]
    fn references_are_uploaded_by_hash_name_and_extra_ones_are_refused() {
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let p = provider(ref_template(), fixture.clone());
        let mut r = request();
        r.refs = vec![ProviderRef { role: RefRole::StyleAnchor, png: png(), sha256: "x".into() }];
        p.generate(&r, &CallContext::new()).unwrap();
        let reqs = fixture.requests();
        let upload = reqs.iter().find(|q| q.url.ends_with("/upload/image")).unwrap();
        let body = String::from_utf8_lossy(&upload.body);
        assert!(body.contains(&format!("filename=\"hoi4_{}.png\"", &sha256_hex(&png())[..16])));
        assert!(body.contains("name=\"overwrite\"\r\n\r\ntrue"));
        let ct = upload.headers.iter().find(|(k, _)| k == "Content-Type").unwrap();
        assert!(ct.1.starts_with("multipart/form-data; boundary=hoi4imagegen"));
        let prompt_req = reqs.iter().find(|q| q.url.ends_with("/prompt")).unwrap();
        let sent: Value = serde_json::from_slice(&prompt_req.body).unwrap();
        assert_eq!(sent["prompt"]["10"]["inputs"]["image"], "uploaded.png");

        // a workflow with no reference slots refuses references instead of dropping them
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let p = provider(plain_template(), fixture.clone());
        let err = p.generate(&r, &CallContext::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert!(err.message.contains("never dropped silently"));
        assert!(fixture.requests().is_empty());
    }

    #[test]
    fn edits_upload_the_base_image() {
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let p = provider(ref_template(), fixture.clone());
        let mut r = request();
        r.edit = Some(EditSpec { base_png: png(), mask_png: None });
        p.edit(&r, &CallContext::new()).unwrap();
        let prompt_req = fixture.requests().into_iter().find(|q| q.url.ends_with("/prompt")).unwrap();
        let sent: Value = serde_json::from_slice(&prompt_req.body).unwrap();
        assert_eq!(sent["prompt"]["11"]["inputs"]["image"], "uploaded.png");
        // masks are refused
        r.edit = Some(EditSpec { base_png: png(), mask_png: Some(png()) });
        assert!(p.edit(&r, &CallContext::new()).unwrap_err().message.contains("masks"));
    }

    #[test]
    fn a_missing_custom_node_is_reported_before_uploading_anything() {
        let fixture = Arc::new(FixtureTransport::new());
        fixture.respond(Method::Get, "/object_info/KSampler", 200, &[], r#"{"KSampler":{}}"#);
        fixture.respond(Method::Get, "/object_info/SaveImage", 200, &[], "{}");
        let p = provider(plain_template(), fixture.clone());
        let err = p.generate(&request(), &CallContext::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported);
        assert!(err.message.contains("SaveImage") && !err.message.contains("KSampler,"), "{}", err.message);
        assert!(!fixture.requests().iter().any(|r| r.url.ends_with("/prompt") || r.url.ends_with("/upload/image")));
    }

    #[test]
    fn server_side_validation_errors_and_workflow_failures_are_reported() {
        let fixture2 = Arc::new(FixtureTransport::new());
        fixture2.respond(Method::Get, "/object_info/KSampler", 200, &[], r#"{"KSampler":{}}"#);
        fixture2.respond(Method::Get, "/object_info/SaveImage", 200, &[], r#"{"SaveImage":{}}"#);
        fixture2.respond(
            Method::Post,
            "/prompt",
            200,
            &[],
            r#"{"prompt_id":"pid-synthetic-1","number":1,"node_errors":{"3":{"errors":[{"message":"bad seed"}]}}}"#,
        );
        let p = provider(plain_template(), fixture2);
        let err = p.generate(&request(), &CallContext::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::BadRequest);
        assert!(err.message.contains("bad seed"));

        let fixture3 = Arc::new(FixtureTransport::new());
        server(&fixture3);
        fixture3.clear_route(Method::Get, "$/history/pid-synthetic-1");
        fixture3.respond(Method::Get, "$/history/pid-synthetic-1", 200, &[], r#"{"pid-synthetic-1":{"status":{"status_str":"error","completed":false,"messages":[["execution_error",{"exception_message":"CUDA out of memory"}]]}}}"#);
        let p = provider(plain_template(), fixture3);
        let err = p.generate(&request(), &CallContext::new()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::ServerError);
        assert!(err.message.contains("CUDA") || err.message.contains("workflow failed"));
    }

    #[test]
    fn cancel_interrupts_and_removes_the_queued_job() {
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        fixture.respond(Method::Post, "/interrupt", 200, &[], "");
        fixture.respond(Method::Post, "/queue", 200, &[], "");
        let p = provider(plain_template(), fixture.clone());
        let ctx = CallContext::new();
        ctx.cancel.cancel();
        let err = p.generate(&request(), &ctx).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Cancelled);
        let reqs = fixture.requests();
        assert!(reqs.iter().any(|r| r.url.ends_with("/interrupt")));
        let q = reqs.iter().find(|r| r.url.ends_with("/queue")).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&q.body).unwrap(), json!({"delete": ["pid-synthetic-1"]}));
    }

    #[test]
    fn polling_budget_and_reconcile() {
        #[derive(Default)]
        struct NoSleep;
        impl Sleeper for NoSleep {
            fn sleep(&self, _d: Duration) {}
        }
        let fixture = Arc::new(FixtureTransport::new());
        fixture.respond(Method::Get, "/object_info/KSampler", 200, &[], r#"{"KSampler":{}}"#);
        fixture.respond(Method::Get, "/object_info/SaveImage", 200, &[], r#"{"SaveImage":{}}"#);
        fixture.respond(Method::Post, "/prompt", 200, &[], r#"{"prompt_id":"pid-synthetic-1","node_errors":{}}"#);
        fixture.respond(Method::Get, "$/history/pid-synthetic-1", 200, &[], "{}");
        let p = provider(plain_template(), fixture.clone());
        let ctx = CallContext { cancel: CancelToken::new(), sleeper: Arc::new(NoSleep), jobs: None };
        let err = p.generate(&request(), &ctx).unwrap_err();
        assert_eq!(err.retry, RetryClass::ReconcileFirst);
        let job = err.job.unwrap();
        assert!(matches!(p.reconcile(&job, &ctx).unwrap(), Reconciled::Pending));
        // the server finishes later
        fixture.clear_route(Method::Get, "$/history/pid-synthetic-1");
        let done = json!({"pid-synthetic-1": {"status": {"status_str": "success", "completed": true},
            "outputs": {"9": {"images": [{"filename": "hoi4_00001_.png", "subfolder": "", "type": "output"}]}}}});
        fixture.respond(Method::Get, "$/history/pid-synthetic-1", 200, &[], serde_json::to_vec(&done).unwrap());
        fixture.respond(Method::Get, "/view?filename=hoi4_00001_.png", 200, &[], png());
        match p.reconcile(&job, &ctx).unwrap() {
            Reconciled::Completed(out) => assert_eq!(out.image, png()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn api_keys_are_sent_only_over_https_or_loopback() {
        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let cfg = ProviderConfig { endpoint: Some("http://192.168.1.20:8188".into()), ..Default::default() };
        let p = ComfyProvider::new(&cfg, plain_template(), Some("comfy-secret-key".into()), fixture.clone())
            .unwrap()
            .with_polling(Duration::from_millis(1), 3);
        p.generate(&request(), &CallContext::new()).unwrap();
        assert!(
            fixture.requests().iter().all(|r| !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-api-key"))),
            "no key over cleartext LAN http"
        );

        let fixture = Arc::new(FixtureTransport::new());
        server(&fixture);
        let cfg = ProviderConfig { endpoint: Some("https://pod-8188.proxy.example".into()), ..Default::default() };
        let p = ComfyProvider::new(&cfg, plain_template(), Some("comfy-secret-key".into()), fixture.clone())
            .unwrap()
            .with_polling(Duration::from_millis(1), 3);
        p.generate(&request(), &CallContext::new()).unwrap();
        assert!(fixture.requests().iter().all(|r| r.headers.iter().any(|(k, v)| k == "X-API-Key" && v == "comfy-secret-key")));
    }

    #[test]
    fn estimate_is_free_and_local() {
        let p = provider(plain_template(), Arc::new(FixtureTransport::new()));
        let e = p.estimate(&request()).unwrap();
        assert_eq!((e.usd, e.funding), (0.0, Funding::Local));
        assert!(p.estimate(&ImageRequest { model: "workflow:other".into(), ..request() }).is_err());
        let (w, h) = p.prepare(&request()).unwrap();
        assert!(w % 8 == 0 && h % 8 == 0 && h > w);
    }

    #[test]
    fn helpers() {
        assert_eq!(pct("a b/c.png"), "a%20b%2Fc.png");
        let (b, body) = multipart(&[Part::Text { name: "a", value: "b" }]);
        assert!(String::from_utf8(body).unwrap().contains(&format!("--{b}--")));
        let cfg = ProviderConfig::default();
        assert!(ComfyProvider::new(&cfg, plain_template(), None, Arc::new(FixtureTransport::new())).is_err());
        let cfg = ProviderConfig { endpoint: Some("ftp://x".into()), ..Default::default() };
        assert!(ComfyProvider::new(&cfg, plain_template(), None, Arc::new(FixtureTransport::new())).is_err());
    }

    // SYNTHETIC RunPod answers, written from RunPod's documented shapes.

    fn remote(t: ComfyTemplate, fixture: Arc<FixtureTransport>, image: &str, dir: Option<&std::path::Path>) -> ComfyProvider {
        let client = RunPodClient::new("rp-synthetic-key-0123456789".into(), fixture.clone());
        let mut target = RemoteTarget::new(Some(client), Some("ep1".into()), Some(image.into()));
        target.jobs = dir.map(JobLog::in_dir);
        target.price_per_hour_usd = Some(0.5);
        ComfyProvider::remote(t, target, fixture).with_polling(Duration::from_millis(1), 50)
    }

    fn sdxl_ref_template() -> ComfyTemplate {
        let mut t = crate::comfy_route::bundled("sdxl").unwrap();
        t.graph["10"] = json!({"class_type": "LoadImage", "inputs": {"image": "x.png"}});
        t.slots.insert("ref_0".into(), Slot { node: "10".into(), input: "image".into() });
        t.capabilities.max_refs = 1;
        t
    }

    #[test]
    fn remote_jobs_carry_references_as_named_base64_images() {
        let fixture = Arc::new(FixtureTransport::new());
        fixture.respond(Method::Post, "/v2/ep1/run", 200, &[], r#"{"id":"j1","status":"IN_QUEUE"}"#);
        let data = crate::common::b64(&png());
        fixture.respond(
            Method::Get,
            "/status/j1",
            200,
            &[],
            json!({"status": "COMPLETED", "executionTime": 2000, "output": {"images": [{"type": "base64", "data": data}]}}).to_string(),
        );
        let dir = tempfile::tempdir().unwrap();
        let p = remote(sdxl_ref_template(), fixture.clone(), "runpod/worker-comfyui:5.11.0-sdxl", Some(dir.path()));
        let mut r = request();
        r.model = "workflow:sdxl".into();
        r.width = 768;
        r.height = 768;
        r.refs = vec![ProviderRef { role: RefRole::StyleAnchor, png: png(), sha256: "x".into() }];
        let out = p.generate(&r, &CallContext::new()).unwrap();
        assert_eq!(out.image, png());
        assert!(out.usage_unknown && out.actual_usd.is_none(), "RunPod's bill is the real cost");
        let run = fixture.requests().into_iter().find(|q| q.url.ends_with("/run")).unwrap();
        let body: Value = serde_json::from_slice(&run.body).unwrap();
        let name = format!("hoi4_{}.png", &sha256_hex(&png())[..16]);
        assert_eq!(body["input"]["images"][0]["name"], name.as_str());
        assert_eq!(body["input"]["images"][0]["image"], data.as_str());
        assert_eq!(body["input"]["workflow"]["10"]["inputs"]["image"], name.as_str());
        assert!(JobLog::in_dir(dir.path()).open().is_empty());
        assert!(fixture.requests().iter().all(|q| q.url.starts_with("https://api.runpod.ai/")));
    }

    #[test]
    fn a_template_that_does_not_fit_the_image_is_refused_before_any_job() {
        let fixture = Arc::new(FixtureTransport::new());
        let p = remote(crate::comfy_route::bundled("flux1-dev").unwrap(), fixture.clone(), "runpod/worker-comfyui:5.11.0-sdxl", None);
        let r = ImageRequest { model: "workflow:flux1-dev".into(), width: 768, height: 768, ..request() };
        let e = p.generate(&r, &CallContext::new()).unwrap_err();
        assert_eq!(e.code, Some("endpoint_image_mismatch"));
        assert!(e.message.contains("unet/flux1-dev.safetensors"), "{}", e.message);
        assert!(fixture.requests().is_empty());
        let p = remote(plain_template(), fixture.clone(), "runpod/worker-comfyui:5.11.0-sdxl", None);
        assert_eq!(
            p.generate(&request(), &CallContext::new()).unwrap_err().code,
            Some("missing_models"),
            "a template without a models list cannot be checked"
        );
        let p = remote(crate::comfy_route::bundled("sdxl").unwrap(), fixture.clone(), "someone/comfy:latest", None);
        let r = ImageRequest { model: "workflow:sdxl".into(), width: 768, height: 768, ..request() };
        assert_eq!(p.generate(&r, &CallContext::new()).unwrap_err().code, Some("endpoint_image_mismatch"));
        assert!(fixture.requests().is_empty());
    }

    #[test]
    fn remote_reconcile_cancel_and_estimate() {
        let fixture = Arc::new(FixtureTransport::new());
        let dir = tempfile::tempdir().unwrap();
        let p = remote(crate::comfy_route::bundled("sdxl").unwrap(), fixture.clone(), "runpod/worker-comfyui:5.11.0-sdxl", Some(dir.path()));
        let job = p.remote_job(p.remote.as_ref().unwrap().client.as_ref().unwrap(), "ep1", "j9");
        assert_eq!(job.status_url.as_deref(), Some("https://api.runpod.ai/v2/ep1/status/j9"));
        fixture.respond(Method::Get, "/status/j9", 200, &[], r#"{"status":"IN_PROGRESS"}"#);
        fixture.respond(Method::Get, "/status/j9", 200, &[], r#"{"status":"FAILED","error":"boom"}"#);
        assert!(matches!(p.reconcile(&job, &CallContext::new()).unwrap(), Reconciled::Pending));
        match p.reconcile(&job, &CallContext::new()).unwrap() {
            Reconciled::Failed(m) => assert!(m.contains("boom")),
            other => panic!("{other:?}"),
        }
        fixture.respond(Method::Post, "/cancel/j9", 200, &[], "{}");
        JobLog::in_dir(dir.path()).started("ep1", "j9");
        p.cancel(&job, &CallContext::new()).unwrap();
        assert!(JobLog::in_dir(dir.path()).open().is_empty());
        let r = ImageRequest { model: "workflow:sdxl".into(), width: 768, height: 768, ..request() };
        let e = p.estimate(&r).unwrap();
        assert_eq!(e.funding, Funding::UserKey);
        assert!(e.usage_unknown);
        // 0.5 USD per hour over 600 s of queue and 600 s of run
        assert!((e.usd - 0.5 * 1200.0 / 3600.0).abs() < 1e-9, "{}", e.usd);
        assert!(p.is_configured());
        let none = ComfyProvider::remote(crate::comfy_route::bundled("sdxl").unwrap(), RemoteTarget::new(None, None, None), fixture);
        assert!(!none.is_configured());
        assert_eq!(none.descriptor().env_vars, vec!["RUNPOD_API_KEY"]);
    }

    #[test]
    fn templates_must_load_the_models_they_list() {
        let mut v: Value = serde_json::from_str(crate::comfy_route::BUNDLED[0].1).unwrap();
        v["models"][0]["file"] = json!("other.safetensors");
        assert!(ComfyTemplate::from_json(&v.to_string()).unwrap_err().contains("other.safetensors"));
        assert_eq!(combo_options(&json!([["a", "b"], {}])), vec!["a", "b"]);
        assert_eq!(combo_options(&json!(["COMBO", {"options": ["c"]}])), vec!["c"]);
        assert!(combo_options(&json!(["INT", {}])).is_empty());
    }
}
