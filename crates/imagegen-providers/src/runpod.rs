//! RunPod client for the Pod route (`hoi4-imagegen comfy batch`).
//!
//! One host is used, https only: `api.runpod.io` manages the account (Pods, the lists the account baseline reads, and the
//! GPU catalogue price of a card). Every list follows `pagination.nextCursor`. The key is sent as
//! `Authorization: Bearer <key>`. The calls were run on real RunPod on 18 and 19 December 2026.
//!
//! The serverless route of release 1.0.0 is removed. Only `list_endpoints` (read for the account baseline) and
//! `delete_endpoint` (to delete one endpoint that release 1.0.0 recorded) still touch serverless endpoints.

use std::time::Duration;

use imagegen_core::error::RetryClass;
use serde_json::{json, Value};

use crate::common::ApiKey;
use crate::transport::{error_message, send, HostPolicy, HttpRequest, HttpResponse, HttpTransport, Method};
use crate::types::{ErrorKind, ProviderError};

/// Host that manages Pods and the catalogue.
pub const API_HOST: &str = "api.runpod.io";
/// Variable that sends every RunPod call to a loopback server instead (tests and recorded-answer runs). Only a loopback
/// address is accepted, so the key can never be sent anywhere but RunPod or this machine.
pub const BASE_ENV: &str = "HOI4_IMAGEGEN_RUNPOD_BASE_URL";

/// The client.
#[derive(Clone)]
pub struct RunPodClient {
    key: ApiKey,
    api_base: String,
    transport: std::sync::Arc<dyn HttpTransport>,
    policy: HostPolicy,
}

impl RunPodClient {
    /// A client with the user's key.
    pub fn new(key: String, transport: std::sync::Arc<dyn HttpTransport>) -> Self {
        RunPodClient { key: ApiKey::new(key), api_base: format!("https://{API_HOST}"), transport, policy: HostPolicy::api(&[API_HOST]) }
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

    fn api_url(&self, path: &str) -> String {
        format!("{}/v2{path}", self.api_base)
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
                format!("RunPod has no free machine right now with this card and the CUDA version asked for (HTTP {status}): {msg}"),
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

    /// Every serverless endpoint of the account (follows the pages). Used only for the baseline.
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

    /// Delete one serverless endpoint that release 1.0.0 recorded. An endpoint RunPod no longer knows counts as deleted.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::FixtureTransport;
    use std::sync::Arc;

    const KEY: &str = "rp-synthetic-key-0123456789";

    fn client(f: &Arc<FixtureTransport>) -> RunPodClient {
        RunPodClient::new(KEY.into(), f.clone())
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
        let old_hosts = r#"{"detail":"There are no longer any instances available with the requested specifications. Please refresh and try again.","status":400,"title":"Bad Request"}"#;
        assert_eq!(c.error_for(&r(400, old_hosts, vec![])).code, Some("card_unavailable"), "the real answer of 25 Dec to a CUDA version no host has");
        f.fail(Method::Get, "/v2/pods", crate::transport::TransportError::NotSent("dns".into()));
        assert_eq!(c.list_pods().unwrap_err().code, Some("runpod_unreachable"));
    }

    #[test]
    fn the_key_goes_only_to_the_runpod_host_with_the_documented_headers() {
        let f = Arc::new(FixtureTransport::new());
        f.respond(Method::Get, "/v2/pods", 200, &[], r#"{"pods":[]}"#);
        let c = client(&f);
        c.list_pods().unwrap();
        let reqs = f.requests();
        assert_eq!(reqs[0].url, "https://api.runpod.io/v2/pods");
        assert!(reqs[0].headers.iter().any(|(k, v)| k == "Authorization" && v == &format!("Bearer {KEY}")));
        // the policy refuses any other host before a byte leaves
        let blocked = send(&*f, &c.policy, &HttpRequest::get("https://evil.example/v2/x")).unwrap_err();
        assert_eq!(blocked.kind, ErrorKind::Blocked);
        assert!(c.policy.check("http://api.runpod.io/v2/x").is_err(), "https only");
    }

    #[test]
    fn a_refused_management_call_names_the_scope_it_needs() {
        for (status, call, scope) in
            [(401u16, "list_endpoints", "serverless:read"), (403, "list_templates", "templates:read"), (401, "list_pods", "pods:read")]
        {
            let f = Arc::new(FixtureTransport::new());
            f.respond(Method::Get, "/v2/", status, &[], r#"{"detail":"forbidden"}"#);
            let c = client(&f);
            let e = match call {
                "list_endpoints" => c.list_endpoints().unwrap_err(),
                "list_templates" => c.list_templates().unwrap_err(),
                _ => c.list_pods().unwrap_err(),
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
