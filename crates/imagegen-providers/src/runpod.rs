//! RunPod serverless client for the remote ComfyUI route.
//!
//! Built from RunPod's public documentation only. The answers in its tests are synthetic, written from the documented
//! shapes, and are replaced by recorded real answers after the first real run. It has **not** been run against a real
//! RunPod account, and every public text says so.
//!
//! Two hosts are used, both https only and nothing else:
//!
//! * `api.runpod.ai` runs jobs on one serverless endpoint: `POST /v2/{endpoint}/run`, `GET /v2/{endpoint}/status/{job}`,
//!   `POST /v2/{endpoint}/cancel/{job}` and `GET /v2/{endpoint}/health`. The documentation sends the key as
//!   `Authorization: Bearer <key>`.
//! * `api.runpod.io` manages the account: endpoints (`GET` and `POST /v2/serverless`, `PATCH` and `DELETE /v2/serverless/{id}`),
//!   the lists of templates and pods (read for the account baseline only) and the GPU catalogue (`GET /v2/catalog/gpus`). Every
//!   list follows `pagination.nextCursor`. The documentation sends the key as `Authorization: Bearer <key>`.
//!
//! The job input and output follow `runpod-workers/worker-comfyui`: `{"input": {"workflow": {...}, "images": [{"name",
//! "image"}]}}` in, `{"output": {"images": [{"filename", "type", "data"}]}}` out.

use std::time::Duration;

use imagegen_core::error::RetryClass;
use serde_json::{json, Value};

use crate::common::ApiKey;
use crate::transport::{error_message, send, HostPolicy, HttpRequest, HttpResponse, HttpTransport, Method};
use crate::types::{ErrorKind, ProviderError};

/// Host that runs jobs.
pub const JOB_HOST: &str = "api.runpod.ai";
/// Host that manages endpoints and the catalogue.
pub const API_HOST: &str = "api.runpod.io";
/// The worker image repository.
pub const WORKER_REPO: &str = "runpod/worker-comfyui";
/// The worker release the bundled templates were written for (its Dockerfile lists the model files per image).
pub const WORKER_VERSION: &str = "5.11.0";
/// Name prefix of endpoints this tool creates, so `setup` can find and reuse them.
pub const ENDPOINT_PREFIX: &str = "hoi4-imagegen-comfyui-";
/// Seconds an idle worker stays up before RunPod stops it. Short, so nothing paid keeps running.
pub const IDLE_TIMEOUT_SECS: u64 = 5;
/// Most workers the endpoint may start. One is enough for this tool and bounds the cost.
pub const MAX_WORKERS: u64 = 1;
/// Per-job execution timeout set on the endpoint, in milliseconds.
pub const EXECUTION_TIMEOUT_MS: u64 = 600_000;
/// Largest job input this tool sends. RunPod documents about 10 MB for `/run`.
pub const MAX_RUN_BYTES: usize = 9_500_000;

/// The full image name of a worker variant, for example `runpod/worker-comfyui:5.11.0-sdxl`.
pub fn worker_image(variant: &str) -> String {
    format!("{WORKER_REPO}:{WORKER_VERSION}-{variant}")
}

/// The variant of a worker image name, when it is one of ours.
pub fn image_variant(image: &str) -> Option<String> {
    let tag = image.strip_prefix(WORKER_REPO)?.strip_prefix(':')?;
    let (_, variant) = tag.split_once('-')?;
    Some(variant.to_string())
}

/// The model files each worker image carries (folder under `models/`, file), from the worker's Dockerfile.
pub fn image_models(variant: &str) -> Option<&'static [(&'static str, &'static str)]> {
    const SDXL: &[(&str, &str)] =
        &[("checkpoints", "sd_xl_base_1.0.safetensors"), ("vae", "sdxl_vae.safetensors"), ("vae", "sdxl-vae-fp16-fix.safetensors")];
    const SD3: &[(&str, &str)] = &[("checkpoints", "sd3_medium_incl_clips_t5xxlfp8.safetensors")];
    const SCHNELL: &[(&str, &str)] =
        &[("unet", "flux1-schnell.safetensors"), ("clip", "clip_l.safetensors"), ("clip", "t5xxl_fp8_e4m3fn.safetensors"), ("vae", "ae.safetensors")];
    const DEV: &[(&str, &str)] =
        &[("unet", "flux1-dev.safetensors"), ("clip", "clip_l.safetensors"), ("clip", "t5xxl_fp8_e4m3fn.safetensors"), ("vae", "ae.safetensors")];
    match variant {
        "sdxl" => Some(SDXL),
        "sd3" => Some(SD3),
        "flux1-schnell" => Some(SCHNELL),
        "flux1-dev" => Some(DEV),
        _ => None,
    }
}

/// What `/status` said about a job.
#[derive(Debug, Clone, PartialEq)]
pub struct JobStatus {
    /// `IN_QUEUE`, `IN_PROGRESS`, `COMPLETED`, `FAILED`, `CANCELLED`, `TIMED_OUT`, or `NOT_FOUND` when RunPod no longer
    /// knows the job (its time to live ran out).
    pub state: String,
    /// The worker's output on success.
    pub output: Option<Value>,
    /// The error text on failure.
    pub error: Option<String>,
    /// Milliseconds the job waited for a worker, cold start included.
    pub delay_ms: Option<u64>,
    /// Milliseconds the job ran.
    pub execution_ms: Option<u64>,
}

/// What `/health` said about an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Health {
    /// Workers running a job.
    pub running: u64,
    /// Workers up and waiting.
    pub idle: u64,
    /// Jobs waiting.
    pub in_queue: u64,
    /// Jobs running.
    pub in_progress: u64,
}

/// One GPU type from the catalogue.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuType {
    /// GPU type id, for example `NVIDIA RTX A4000`. Empty when the catalogue gave none.
    pub id: String,
    /// Serverless pool id, for example `ADA_24`.
    pub pool: String,
    /// VRAM in GB.
    pub memory_gb: u64,
    /// RunPod's serverless list price per GPU per hour, in USD, as the catalogue publishes it.
    pub serverless_usd_per_hour: Option<f64>,
}

/// Variable that sends every RunPod call to a loopback server instead (tests and recorded-answer runs). Only a loopback
/// address is accepted, so the key can never be sent anywhere but RunPod or this machine.
pub const BASE_ENV: &str = "HOI4_IMAGEGEN_RUNPOD_BASE_URL";

/// The client.
#[derive(Clone)]
pub struct RunPodClient {
    key: ApiKey,
    job_base: String,
    api_base: String,
    transport: std::sync::Arc<dyn HttpTransport>,
    policy: HostPolicy,
}

impl RunPodClient {
    /// A client with the user's key.
    pub fn new(key: String, transport: std::sync::Arc<dyn HttpTransport>) -> Self {
        RunPodClient {
            key: ApiKey::new(key),
            job_base: format!("https://{JOB_HOST}"),
            api_base: format!("https://{API_HOST}"),
            transport,
            policy: HostPolicy::api(&[JOB_HOST, API_HOST]),
        }
    }

    /// A client that honours [`BASE_ENV`] when it names a loopback server.
    pub fn from_env(key: String, transport: std::sync::Arc<dyn HttpTransport>, env: &dyn imagegen_core::config::EnvSource) -> Result<Self, String> {
        let mut c = Self::new(key, transport);
        if let Some(base) = env.get(BASE_ENV) {
            let u = crate::transport::parse_url(&base)?;
            if !crate::transport::is_loopback_host(&u.host) {
                return Err(format!("{BASE_ENV} may name only a loopback server, not '{}'", u.host));
            }
            let base = base.trim_end_matches('/').to_string();
            c.job_base = base.clone();
            c.api_base = base;
            c.policy.allowed_hosts.push(u.host);
            c.policy.allow_loopback_http = true;
        }
        Ok(c)
    }

    /// Lower the per-request timeout (status checks).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.policy.timeout = timeout;
        self
    }

    fn secrets(&self) -> Vec<String> {
        vec![self.key.expose().to_string()]
    }

    /// URL of a job route on an endpoint.
    pub fn job_url(&self, endpoint: &str, path: &str) -> String {
        format!("{}/v2/{}{path}", self.job_base, crate::comfyui::pct(endpoint))
    }

    fn api_url(&self, path: &str) -> String {
        format!("{}/v2{path}", self.api_base)
    }

    fn job_call(&self, mut req: HttpRequest) -> Result<HttpResponse, ProviderError> {
        req.headers.push(("Authorization".into(), format!("Bearer {}", self.key.expose())));
        send(&*self.transport, &self.policy, &req).map_err(|e| self.transport_code(e))
    }

    fn api_call(&self, mut req: HttpRequest) -> Result<HttpResponse, ProviderError> {
        req.headers.push(("Authorization".into(), format!("Bearer {}", self.key.expose())));
        send(&*self.transport, &self.policy, &req).map_err(|e| self.transport_code(e))
    }

    fn transport_code(&self, e: ProviderError) -> ProviderError {
        match e.kind {
            ErrorKind::Transport => e.with_code("runpod_unreachable"),
            _ => e,
        }
    }

    /// Map an HTTP error answer to an error with a stable code.
    pub fn error_for(&self, resp: &HttpResponse) -> ProviderError {
        let msg = error_message(&resp.body, &self.secrets());
        let status = resp.status;
        let (kind, retry, code, text) = match status {
            401 | 403 => {
                (ErrorKind::Auth, RetryClass::RequiresAuthorization, "auth_failed", format!("RunPod refused the API key (HTTP {status}): {msg}"))
            }
            429 => {
                let wait = resp.header("retry-after").map(|w| format!(", retry after {w} s")).unwrap_or_default();
                (ErrorKind::RateLimited, RetryClass::SafeSameInputs, "rate_limited", format!("RunPod rate limit (HTTP 429{wait}): {msg}"))
            }
            500..=599 => (
                ErrorKind::ServerError,
                RetryClass::ReconcileFirst,
                "runpod_unavailable",
                format!("RunPod had a server error (HTTP {status}): {msg}"),
            ),
            400 if msg.contains("no longer any instances available") => (
                ErrorKind::BadRequest,
                RetryClass::Terminal,
                "card_unavailable",
                format!("RunPod has no free machine with this card right now (HTTP {status}): {msg}"),
            ),
            _ => (ErrorKind::BadRequest, RetryClass::Terminal, "runpod_rejected", format!("RunPod rejected the request (HTTP {status}): {msg}")),
        };
        ProviderError::new(kind, retry, text).with_status(status).with_code(code)
    }

    fn json_of(&self, resp: &HttpResponse, what: &str) -> Result<Value, ProviderError> {
        serde_json::from_slice(&resp.body).map_err(|e| {
            ProviderError::new(ErrorKind::MalformedResponse, RetryClass::SafeSameInputs, format!("RunPod's {what} answer is not JSON: {e}"))
                .with_code("bad_output")
        })
    }

    /// Submit a job. Returns the job id.
    pub fn submit(&self, endpoint: &str, input: &Value) -> Result<String, ProviderError> {
        let body = json!({ "input": input });
        let req = HttpRequest::post_json(self.job_url(endpoint, "/run"), &body);
        if req.body.len() > MAX_RUN_BYTES {
            return Err(ProviderError::unsupported(format!(
                "the job is {} bytes with its images, above the {MAX_RUN_BYTES} bytes RunPod accepts on /run. Use fewer or smaller reference images",
                req.body.len()
            ))
            .with_code("input_too_large"));
        }
        let resp = self.job_call(req)?;
        if resp.status != 200 && resp.status != 201 {
            return Err(self.error_for(&resp));
        }
        let v = self.json_of(&resp, "/run").map_err(|e| ProviderError { retry: RetryClass::ReconcileFirst, ..e })?;
        v.get("id").and_then(Value::as_str).map(str::to_string).ok_or_else(|| {
            ProviderError::new(ErrorKind::MalformedResponse, RetryClass::ReconcileFirst, "RunPod's /run answer has no job id; a job may exist")
                .with_code("bad_output")
        })
    }

    /// Ask about a job.
    pub fn status(&self, endpoint: &str, job: &str) -> Result<JobStatus, ProviderError> {
        let resp = self.job_call(HttpRequest::get(self.job_url(endpoint, &format!("/status/{}", crate::comfyui::pct(job)))))?;
        if resp.status == 404 {
            return Ok(JobStatus { state: "NOT_FOUND".into(), output: None, error: None, delay_ms: None, execution_ms: None });
        }
        if resp.status != 200 {
            return Err(self.error_for(&resp));
        }
        let v = self.json_of(&resp, "/status")?;
        let error = v.get("error").filter(|e| !e.is_null()).map(|e| match e.as_str() {
            Some(s) => s.to_string(),
            None => e.to_string(),
        });
        Ok(JobStatus {
            state: v.get("status").and_then(Value::as_str).unwrap_or("UNKNOWN").to_string(),
            output: v.get("output").filter(|o| !o.is_null()).cloned(),
            error: error.map(|e| crate::transport::redact(&e.chars().take(500).collect::<String>(), &self.secrets())),
            delay_ms: v.get("delayTime").and_then(Value::as_u64),
            execution_ms: v.get("executionTime").and_then(Value::as_u64),
        })
    }

    /// Cancel a job. A job RunPod no longer knows counts as cancelled.
    pub fn cancel(&self, endpoint: &str, job: &str) -> Result<(), ProviderError> {
        let req = HttpRequest {
            method: Method::Post,
            url: self.job_url(endpoint, &format!("/cancel/{}", crate::comfyui::pct(job))),
            headers: vec![],
            body: vec![],
        };
        let resp = self.job_call(req)?;
        match resp.status {
            200 | 201 | 202 | 404 => Ok(()),
            _ => Err(self.error_for(&resp)),
        }
    }

    /// Workers and jobs of an endpoint.
    pub fn health(&self, endpoint: &str) -> Result<Health, ProviderError> {
        let resp = self.job_call(HttpRequest::get(self.job_url(endpoint, "/health")))?;
        if resp.status == 404 {
            return Err(ProviderError::new(
                ErrorKind::NotConfigured,
                RetryClass::RequiresAuthorization,
                format!("RunPod has no endpoint '{endpoint}'"),
            )
            .with_status(404)
            .with_code("no_endpoint"));
        }
        if resp.status != 200 {
            return Err(self.error_for(&resp));
        }
        let v = self.json_of(&resp, "/health")?;
        let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
        Ok(Health { running: n("/workers/running"), idle: n("/workers/idle"), in_queue: n("/jobs/inQueue"), in_progress: n("/jobs/inProgress") })
    }

    /// Map an HTTP error answer of a management call. A 401 or 403 names the API key scope the call needs, because a
    /// key made with too few permissions is the usual cause, and a bare 403 tells the user nothing.
    fn scoped_error(&self, resp: &HttpResponse, scope: &str) -> ProviderError {
        if resp.status == 401 || resp.status == 403 {
            let msg = error_message(&resp.body, &self.secrets());
            return ProviderError::new(
                ErrorKind::Auth,
                RetryClass::RequiresAuthorization,
                format!(
                    "RunPod refused this call (HTTP {}). The API key needs the scope {scope}, or the key is wrong or expired: {msg}",
                    resp.status
                ),
            )
            .with_status(resp.status)
            .with_code("key_scope_missing");
        }
        self.error_for(resp)
    }

    /// One page-following list call. `what` names the call in messages, `array` is the field that holds the items.
    fn list_paged(&self, path: &str, array: &str, scope: &str, what: &str) -> Result<Vec<Value>, ProviderError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..200 {
            let url = match &cursor {
                Some(c) => self.api_url(&format!("{path}?cursor={}", crate::comfyui::pct(c))),
                None => self.api_url(path),
            };
            let resp = self.api_call(HttpRequest::get(url))?;
            if resp.status != 200 {
                return Err(self.scoped_error(&resp, scope));
            }
            let v = self.json_of(&resp, what)?;
            out.extend(v.get(array).and_then(Value::as_array).cloned().unwrap_or_default());
            match v.pointer("/pagination/nextCursor").and_then(Value::as_str) {
                Some(next) if v.pointer("/pagination/hasNextPage") == Some(&json!(true)) => cursor = Some(next.to_string()),
                _ => return Ok(out),
            }
        }
        // a list that never ends is not read as complete: callers decide what is safe from it
        Err(ProviderError::new(ErrorKind::MalformedResponse, RetryClass::Terminal, format!("RunPod's {what} has more than 200 pages"))
            .with_code("bad_output"))
    }

    /// The serverless GPU catalogue.
    // https://docs.runpod.io/api-reference-v2/catalog/list-gpu-types.md (scope catalog:read). Fields `id`, `pool`, `memory`
    // (GB) and `price.serverless` (USD per GPU hour) were read from a real answer on 17 Dec.
    pub fn gpu_catalog(&self) -> Result<Vec<GpuType>, ProviderError> {
        let resp = self.api_call(HttpRequest::get(self.api_url("/catalog/gpus")))?;
        if resp.status != 200 {
            return Err(self.scoped_error(&resp, "catalog:read"));
        }
        let v = self.json_of(&resp, "catalog")?;
        Ok(v.get("gpus")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|g| {
                Some(GpuType {
                    id: g.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                    pool: g.get("pool")?.as_str()?.to_string(),
                    memory_gb: g.get("memory")?.as_u64()?,
                    serverless_usd_per_hour: g.pointer("/price/serverless").and_then(Value::as_f64),
                })
            })
            .collect())
    }

    /// Every serverless endpoint of the account (follows the pages).
    // https://docs.runpod.io/api-reference-v2/serverless/list-serverless-endpoints.md (scope serverless:read)
    pub fn list_endpoints(&self) -> Result<Vec<Value>, ProviderError> {
        self.list_paged("/serverless", "endpoints", "serverless:read", "endpoint list")
    }

    /// Every template of the account (follows the pages). Used only for the baseline.
    // https://docs.runpod.io/api-reference-v2/templates/list-templates.md (scope templates:read)
    pub fn list_templates(&self) -> Result<Vec<Value>, ProviderError> {
        self.list_paged("/templates", "templates", "templates:read", "template list")
    }

    /// Every pod of the account (follows the pages). Used only for the baseline.
    // https://docs.runpod.io/api-reference-v2/pods/list-pods.md (scope pods:read)
    pub fn list_pods(&self) -> Result<Vec<Value>, ProviderError> {
        self.list_paged("/pods", "pods", "pods:read", "pod list")
    }

    /// Create an endpoint. Returns RunPod's endpoint object.
    // https://docs.runpod.io/api-reference-v2/serverless/create-a-serverless-endpoint.md (scope serverless:write, 201)
    pub fn create_endpoint(&self, body: &Value) -> Result<Value, ProviderError> {
        let resp = self.api_call(HttpRequest::post_json(self.api_url("/serverless"), body))?;
        if resp.status != 200 && resp.status != 201 {
            return Err(self.scoped_error(&resp, "serverless:write"));
        }
        self.json_of(&resp, "create endpoint")
    }

    /// Change some settings of an endpoint. Returns RunPod's endpoint object.
    // https://docs.runpod.io/api-reference-v2/serverless/update-a-serverless-endpoint.md (PATCH, scope serverless:write)
    pub fn update_endpoint(&self, id: &str, body: &Value) -> Result<Value, ProviderError> {
        let mut req = HttpRequest::post_json(self.api_url(&format!("/serverless/{}", crate::comfyui::pct(id))), body);
        req.method = Method::Patch;
        let resp = self.api_call(req)?;
        if resp.status != 200 {
            return Err(self.scoped_error(&resp, "serverless:write"));
        }
        self.json_of(&resp, "update endpoint")
    }

    /// Delete an endpoint. RunPod ends its workers and cancels its jobs. An endpoint RunPod no longer knows counts as deleted.
    // https://docs.runpod.io/api-reference-v2/serverless/delete-a-serverless-endpoint.md (DELETE, 204, scope serverless:write)
    pub fn delete_endpoint(&self, id: &str) -> Result<(), ProviderError> {
        let req = HttpRequest {
            method: Method::Delete,
            url: self.api_url(&format!("/serverless/{}", crate::comfyui::pct(id))),
            headers: vec![],
            body: vec![],
        };
        let resp = self.api_call(req)?;
        match resp.status {
            200 | 202 | 204 | 404 => Ok(()),
            _ => Err(self.scoped_error(&resp, "serverless:write")),
        }
    }

    /// Create a Pod. Returns RunPod's pod object. The caller records its id at once.
    // https://docs.runpod.io/api-reference-v2/pods/create-a-pod.md (POST /v2/pods, scope pods:write, 201)
    pub fn create_pod(&self, body: &Value) -> Result<Value, ProviderError> {
        let resp = self.api_call(HttpRequest::post_json(self.api_url("/pods"), body))?;
        if resp.status != 200 && resp.status != 201 {
            return Err(self.scoped_error(&resp, "pods:write"));
        }
        self.json_of(&resp, "create pod")
    }

    /// One Pod by id. `None` when RunPod no longer knows it.
    // https://docs.runpod.io/api-reference-v2/pods/get-a-pod.md (GET /v2/pods/{id}, scope pods:read)
    pub fn get_pod(&self, id: &str) -> Result<Option<Value>, ProviderError> {
        let resp = self.api_call(HttpRequest::get(self.api_url(&format!("/pods/{}", crate::comfyui::pct(id)))))?;
        match resp.status {
            200 => self.json_of(&resp, "pod").map(Some),
            404 => Ok(None),
            _ => Err(self.scoped_error(&resp, "pods:read")),
        }
    }

    /// Terminate a Pod. A Pod RunPod no longer knows counts as terminated.
    // https://docs.runpod.io/api-reference-v2/pods/terminate-a-pod.md (DELETE /v2/pods/{id}, scope pods:write)
    pub fn delete_pod(&self, id: &str) -> Result<(), ProviderError> {
        let req =
            HttpRequest { method: Method::Delete, url: self.api_url(&format!("/pods/{}", crate::comfyui::pct(id))), headers: vec![], body: vec![] };
        let resp = self.api_call(req)?;
        match resp.status {
            200 | 202 | 204 | 404 => Ok(()),
            _ => Err(self.scoped_error(&resp, "pods:write")),
        }
    }

    /// RunPod's list price per hour of one GPU type in one cloud (`COMMUNITY` or `SECURE`), from the catalogue. `None` when the
    /// catalogue does not list the type or the price.
    // https://docs.runpod.io/api-reference-v2/catalog/list-gpu-types.md (scope catalog:read). Fields `id`, `price.community` and
    // `price.secure` are USD per hour for one GPU.
    pub fn pod_price(&self, gpu_id: &str, cloud: &str) -> Result<Option<f64>, ProviderError> {
        let resp = self.api_call(HttpRequest::get(self.api_url("/catalog/gpus")))?;
        if resp.status != 200 {
            return Err(self.scoped_error(&resp, "catalog:read"));
        }
        let v = self.json_of(&resp, "catalog")?;
        let key = if cloud.eq_ignore_ascii_case("SECURE") { "secure" } else { "community" };
        Ok(v.get("gpus")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|g| g.get("id").and_then(Value::as_str) == Some(gpu_id))
            .and_then(|g| g.pointer(&format!("/price/{key}")).and_then(Value::as_f64)))
    }
}

/// The body that creates an endpoint for a worker variant: no worker kept warm, a short idle timeout, one worker at
/// most, the given GPU pools.
pub fn endpoint_body(variant: &str, pools: &[String]) -> Value {
    json!({
        "name": format!("{ENDPOINT_PREFIX}{variant}"),
        "type": "QUEUE",
        "image": worker_image(variant),
        "gpu": {"pools": pools, "count": 1},
        "workers": {"min": 0, "max": MAX_WORKERS, "idleTimeout": IDLE_TIMEOUT_SECS},
        "scaling": {"type": "QUEUE_DELAY", "queueDelay": 4},
        "timeout": EXECUTION_TIMEOUT_MS,
        "flashboot": "OFF",
    })
}

/// The cheapest pools with at least `min_vram_gb`, cheapest first, at most three, with the price of the first.
pub fn choose_pools(catalog: &[GpuType], min_vram_gb: u64) -> (Vec<String>, Option<f64>) {
    let mut fit: Vec<&GpuType> = catalog.iter().filter(|g| g.memory_gb >= min_vram_gb && g.serverless_usd_per_hour.is_some()).collect();
    fit.sort_by(|a, b| {
        a.serverless_usd_per_hour.partial_cmp(&b.serverless_usd_per_hour).unwrap_or(std::cmp::Ordering::Equal).then(a.pool.cmp(&b.pool))
    });
    let mut pools: Vec<String> = Vec::new();
    let mut highest = None;
    for g in fit {
        if !pools.contains(&g.pool) {
            if pools.len() == 3 {
                break;
            }
            pools.push(g.pool.clone());
            highest = g.serverless_usd_per_hour;
        }
    }
    // the dearest chosen pool bounds the price, since RunPod may run the job in any of them
    (pools, highest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::FixtureTransport;
    use std::sync::Arc;

    // SYNTHETIC answers written from RunPod's documented shapes, not recorded from RunPod. They are replaced by recorded
    // real answers after the first real run.

    const KEY: &str = "rp-synthetic-key-0123456789";

    fn client(f: &Arc<FixtureTransport>) -> RunPodClient {
        RunPodClient::new(KEY.into(), f.clone())
    }

    #[test]
    fn images_and_models() {
        assert_eq!(worker_image("sdxl"), "runpod/worker-comfyui:5.11.0-sdxl");
        assert_eq!(image_variant("runpod/worker-comfyui:5.11.0-flux1-dev").as_deref(), Some("flux1-dev"));
        assert_eq!(image_variant("someone/else:1-sdxl"), None);
        assert!(image_models("sdxl").unwrap().contains(&("checkpoints", "sd_xl_base_1.0.safetensors")));
        assert!(image_models("base").is_none());
    }

    #[test]
    fn the_key_goes_only_to_runpod_hosts_with_the_documented_headers() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(Method::Get, "/v2/ep1/health", 200, &[], r#"{"jobs":{"inQueue":1,"inProgress":0},"workers":{"idle":0,"running":1}}"#);
        f.respond(Method::Get, "/v2/catalog/gpus", 200, &[], r#"{"gpus":[]}"#);
        let c = client(&f);
        assert_eq!(c.health("ep1").unwrap(), Health { running: 1, idle: 0, in_queue: 1, in_progress: 0 });
        c.gpu_catalog().unwrap();
        let reqs = f.requests();
        assert_eq!(reqs[0].url, "https://api.runpod.ai/v2/ep1/health");
        assert!(reqs[0].headers.iter().any(|(k, v)| k == "Authorization" && v == &format!("Bearer {KEY}")));
        assert_eq!(reqs[1].url, "https://api.runpod.io/v2/catalog/gpus");
        assert!(reqs[1].headers.iter().any(|(k, v)| k == "Authorization" && v == &format!("Bearer {KEY}")));
        // the policy refuses any other host before a byte leaves
        let blocked = send(&*f, &c.policy, &HttpRequest::get("https://evil.example/v2/x")).unwrap_err();
        assert_eq!(blocked.kind, ErrorKind::Blocked);
        assert!(c.policy.check("http://api.runpod.ai/v2/x").is_err(), "https only");
    }

    #[test]
    fn errors_get_stable_codes_and_never_echo_the_key() {
        let f = Arc::new(FixtureTransport::new());
        let c = client(&f);
        let r = |status, body: &str, headers: Vec<(String, String)>| HttpResponse { status, headers, body: body.as_bytes().to_vec() };
        let e = c.error_for(&r(401, &format!(r#"{{"detail":"bad key {KEY}"}}"#), vec![]));
        assert_eq!((e.kind, e.code), (ErrorKind::Auth, Some("auth_failed")));
        assert!(!e.message.contains(KEY), "{}", e.message);
        let e = c.error_for(&r(429, r#"{"detail":"rate limit exceeded for the minute window"}"#, vec![("retry-after".into(), "12".into())]));
        assert_eq!(e.code, Some("rate_limited"));
        assert!(e.message.contains("retry after 12 s"));
        assert_eq!(c.error_for(&r(503, "", vec![])).code, Some("runpod_unavailable"));
        assert_eq!(c.error_for(&r(422, "{}", vec![])).code, Some("runpod_rejected"));
        let gone = r#"{"error":"There are no longer any instances available with the requested specifications. Please refresh and try again."}"#;
        assert_eq!(c.error_for(&r(400, gone, vec![])).code, Some("card_unavailable"), "the real answer of 18 Dec");
        f.fail(Method::Get, "/health", crate::transport::TransportError::NotSent("dns".into()));
        assert_eq!(c.health("ep").unwrap_err().code, Some("runpod_unreachable"));
    }

    #[test]
    fn status_reads_the_documented_fields_and_a_gone_job_is_not_found() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(
            Method::Get,
            "/status/j1",
            200,
            &[],
            r#"{"id":"j1","status":"FAILED","delayTime":1200,"executionTime":300,"error":"CUDA out of memory"}"#,
        );
        f.respond(Method::Get, "/status/j2", 404, &[], r#"{"error":"request does not exist"}"#);
        let c = client(&f);
        let s = c.status("ep", "j1").unwrap();
        assert_eq!((s.state.as_str(), s.delay_ms, s.execution_ms), ("FAILED", Some(1200), Some(300)));
        assert_eq!(s.error.as_deref(), Some("CUDA out of memory"));
        assert_eq!(c.status("ep", "j2").unwrap().state, "NOT_FOUND");
    }

    #[test]
    fn endpoints_are_listed_across_pages_and_created_with_nothing_kept_warm() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(Method::Get, "$/v2/serverless", 200, &[], r#"{"endpoints":[{"id":"a"}],"pagination":{"nextCursor":"c2","hasNextPage":true}}"#);
        f.respond(
            Method::Get,
            "/v2/serverless?cursor=c2",
            200,
            &[],
            r#"{"endpoints":[{"id":"b"}],"pagination":{"nextCursor":null,"hasNextPage":false}}"#,
        );
        let c = client(&f);
        let all = c.list_endpoints().unwrap();
        assert_eq!(all.iter().map(|e| e["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["a", "b"]);
        let body = endpoint_body("sdxl", &["AMPERE_16".into()]);
        assert_eq!(body["workers"]["min"], 0);
        assert_eq!(body["workers"]["idleTimeout"], IDLE_TIMEOUT_SECS);
        assert_eq!(body["workers"]["max"], 1);
        assert_eq!(body["image"], "runpod/worker-comfyui:5.11.0-sdxl");
        assert_eq!(body["name"], "hoi4-imagegen-comfyui-sdxl");
    }

    #[test]
    fn pools_are_the_cheapest_that_fit() {
        let g = |pool: &str, mem, usd| GpuType { id: format!("GPU {pool}"), pool: pool.into(), memory_gb: mem, serverless_usd_per_hour: usd };
        let cat = vec![
            g("BIG_80", 80, Some(9.0)),
            g("SMALL_16", 16, Some(1.0)),
            g("MID_24", 24, Some(2.0)),
            g("MID_24", 24, Some(2.0)),
            g("X_48", 48, Some(3.0)),
            g("NOPRICE_24", 24, None),
        ];
        let (pools, price) = choose_pools(&cat, 24);
        assert_eq!(pools, vec!["MID_24", "X_48", "BIG_80"]);
        assert_eq!(price, Some(9.0));
        let (pools, price) = choose_pools(&cat, 16);
        assert_eq!(pools, vec!["SMALL_16", "MID_24", "X_48"]);
        assert_eq!(price, Some(3.0));
        assert!(choose_pools(&cat, 200).0.is_empty());
    }

    #[test]
    fn a_refused_management_call_names_the_scope_it_needs() {
        for (status, call, scope) in [
            (401u16, "list_endpoints", "serverless:read"),
            (403, "list_templates", "templates:read"),
            (401, "list_pods", "pods:read"),
            (403, "gpu_catalog", "catalog:read"),
        ] {
            let f = Arc::new(FixtureTransport::new());
            f.respond(Method::Get, "/v2/", status, &[], r#"{"detail":"forbidden"}"#);
            let c = client(&f);
            let e = match call {
                "list_endpoints" => c.list_endpoints().unwrap_err(),
                "list_templates" => c.list_templates().unwrap_err(),
                "list_pods" => c.list_pods().unwrap_err(),
                _ => c.gpu_catalog().unwrap_err(),
            };
            assert_eq!(e.code, Some("key_scope_missing"), "{call}");
            assert!(e.message.contains(scope), "{call}: {}", e.message);
            assert!(!e.message.contains(KEY));
        }
    }

    #[test]
    fn a_list_follows_its_pages_and_a_list_that_never_ends_is_an_error() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(
            Method::Get,
            "$/v2/serverless",
            200,
            &[],
            r#"{"endpoints":[{"id":"a"}],"pagination":{"nextCursor":"next page","hasNextPage":true}}"#,
        );
        f.respond(Method::Get, "?cursor=next%20page", 200, &[], r#"{"endpoints":[{"id":"b"}],"pagination":{"nextCursor":null,"hasNextPage":false}}"#);
        let all = client(&f).list_endpoints().unwrap();
        assert_eq!(all.iter().filter_map(|e| e["id"].as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        // every page says there is another
        let f = Arc::new(FixtureTransport::new());
        f.respond(Method::Get, "/v2/serverless", 200, &[], r#"{"endpoints":[],"pagination":{"nextCursor":"x","hasNextPage":true}}"#);
        assert_eq!(client(&f).list_endpoints().unwrap_err().code, Some("bad_output"));
    }

    #[test]
    fn an_endpoint_delete_accepts_the_documented_answers_and_nothing_else_is_deleted() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(Method::Delete, "/v2/serverless/ep1", 204, &[], "");
        f.respond(Method::Delete, "/v2/serverless/ep2", 404, &[], "{}");
        f.respond(Method::Delete, "/v2/serverless/ep3", 500, &[], "{}");
        let c = client(&f);
        c.delete_endpoint("ep1").unwrap();
        c.delete_endpoint("ep2").unwrap();
        assert!(c.delete_endpoint("ep3").is_err());
    }
}
