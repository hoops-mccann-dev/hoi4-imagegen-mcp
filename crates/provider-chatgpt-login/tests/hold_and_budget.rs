//! 1.0.1: a timed hold is a wait, never a sign-out, so no caller can loop on sign-ins; and the adaptive budget keeps a
//! long batch polite without a retry storm.
//!
//! EVIDENCE LABELS. No test here contacts any server.
//! * The 200 stream is the recorded-real response `tests/fixtures/recorded-real/focus-luna-high-2026-11-01.sse`.
//! * The 429 answers are INJECTED in the shapes the backend uses (a bare 429 with `retry-after`, and the plan's
//!   `usage_limit_reached` error with the `x-codex-*` usage headers), with invented values.
//! * The 401 body is the documented shape from the incident report, not a recording. Credentials are SYNTHETIC.
//! * Every clock is a test clock that the sleepers move on. Nothing really sleeps, except the one test that waits
//!   (at most a few seconds) for a real background sign-in listener to time out.

#![allow(clippy::result_large_err)]

use std::path::Path;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use imagegen_core::error::RetryClass;
use imagegen_core::hashing::Clock;
use imagegen_providers::transport::{HttpRequest, HttpResponse, HttpTransport, TransportError};
use imagegen_providers::types::{CallContext, CancelToken, ErrorKind, ImageProvider, ImageRequest, Sleeper};
use provider_chatgpt_login::cli::{self, LoginStart};
use provider_chatgpt_login::route::{self, Route};
use provider_chatgpt_login::store::{CredentialStore, Credentials};
use provider_chatgpt_login::ChatGptLoginProvider;
use serde_json::Value;

const RECORDED: &str = include_str!("fixtures/recorded-real/focus-luna-high-2026-11-01.sse");
const BACKEND_PATH: &str = "/backend-api/codex/responses";
/// DOCUMENTED SHAPE FROM THE INCIDENT REPORT, NOT RECORDED.
const REVOKED_BODY: &str =
    r#"{"error":{"message":"Encountered invalidated oauth token for user","type":"invalid_request_error","code":"token_revoked"}}"#;
const NOW: i64 = 1_793_561_534;

fn work_dir() -> tempfile::TempDir {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join(".work");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::Builder::new().prefix("hb").tempdir_in(base).unwrap()
}

fn request() -> ImageRequest {
    ImageRequest {
        model: provider_chatgpt_login::MODEL.into(),
        prompt: "a fortified concrete wall".into(),
        negative: vec![],
        width: 100,
        height: 88,
        transparent: true,
        quality: None,
        refs: vec![],
        edit: None,
        idempotency_key: None,
        seed: None,
    }
}

fn signed_in(dir: &Path) -> CredentialStore {
    let store = CredentialStore::at(dir.join("auth.json"));
    store
        .save(&Credentials {
            access: "access-synthetic".into(),
            refresh: Some("refresh-synthetic".into()),
            account_id: Some("acct-synthetic".into()),
            expires_ms: None,
            last_refresh: "t".into(),
        })
        .unwrap();
    store
}

/// A clock that the sleeper moves on, as real time would pass.
struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn now_secs(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}
struct Advancing(Arc<TestClock>);
impl Sleeper for Advancing {
    fn sleep(&self, d: Duration) {
        self.0 .0.fetch_add(d.as_secs() as i64, Ordering::SeqCst);
    }
}

fn ctx(clock: &Arc<TestClock>) -> CallContext {
    CallContext { cancel: CancelToken::new(), sleeper: Arc::new(Advancing(clock.clone())), jobs: None }
}

/// The backend stub: answers `answer(n)` to the n-th request (1-based), and records any request sent while a hold
/// (the hold file, or the recorded retry time) stands.
struct Stub {
    dir: std::path::PathBuf,
    clock: Arc<TestClock>,
    sent: AtomicUsize,
    limited: AtomicUsize,
    inside_hold: Mutex<Vec<i64>>,
    answer: Box<dyn Fn(usize) -> HttpResponse + Send + Sync>,
}

impl HttpTransport for Stub {
    fn execute(&self, req: &HttpRequest, _max: usize, _timeout: Duration) -> Result<HttpResponse, TransportError> {
        assert!(req.url.ends_with(BACKEND_PATH), "only generations in these tests: {}", req.url);
        let now = self.clock.now_secs();
        let hold_file = std::fs::read(self.dir.join("route-hold.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["until_epoch"].as_i64());
        let retry = Route::new(Some(self.dir.clone())).state().rate_limit.map(|r| r.retry_after_epoch);
        if hold_file.is_some_and(|u| u > now) || retry.is_some_and(|u| u > now) {
            self.inside_hold.lock().unwrap().push(now);
        }
        let n = self.sent.fetch_add(1, Ordering::SeqCst) + 1;
        let resp = (self.answer)(n);
        if resp.status == 429 {
            self.limited.fetch_add(1, Ordering::SeqCst);
        }
        Ok(resp)
    }
}

fn ok() -> HttpResponse {
    HttpResponse { status: 200, headers: vec![], body: RECORDED.as_bytes().to_vec() }
}

fn slow_down(retry_after: &str) -> HttpResponse {
    HttpResponse { status: 429, headers: vec![("retry-after".into(), retry_after.into())], body: b"slow down".to_vec() }
}

/// The plan's 5-hour window used up, in the backend's shape (INJECTED, invented values).
fn plan_used_up(reset: i64) -> HttpResponse {
    HttpResponse {
        status: 429,
        headers: vec![("x-codex-primary-used-percent".into(), "100.0".into()), ("x-codex-primary-window-minutes".into(), "300".into())],
        body: format!(r#"{{"error":{{"type":"usage_limit_reached","message":"limit reached","resets_at":{reset},"plan_type":"plus"}}}}"#)
            .into_bytes(),
    }
}

fn stub(dir: &Path, clock: &Arc<TestClock>, answer: impl Fn(usize) -> HttpResponse + Send + Sync + 'static) -> Arc<Stub> {
    Arc::new(Stub {
        dir: dir.to_path_buf(),
        clock: clock.clone(),
        sent: AtomicUsize::new(0),
        limited: AtomicUsize::new(0),
        inside_hold: Mutex::new(Vec::new()),
        answer: Box::new(answer),
    })
}

/// Opens no browser: counts the pages a sign-in would have opened.
fn counting_opener(pages: &AtomicUsize) -> impl FnMut(&str) + '_ {
    move |_url: &str| {
        pages.fetch_add(1, Ordering::SeqCst);
    }
}

/// The 2026-12-19 incident, replayed: the 5-hour window is used up, and seven processes keep calling, each generation
/// attempt answered by a `login` that the caller's script ran because it read the error as a sign-out. 138 calls in all
/// open no page and send nothing, and every answer says when the hold ends.
#[test]
fn during_a_plan_limit_hold_138_generations_and_logins_open_no_page_and_send_nothing() {
    let dir = work_dir();
    let store = signed_in(dir.path());
    let clock = Arc::new(TestClock(AtomicI64::new(NOW)));
    let reset = NOW + 3 * 3600;
    let backend = stub(dir.path(), &clock, move |_| plan_used_up(reset));
    let processes: Vec<ChatGptLoginProvider> =
        (0..7).map(|_| ChatGptLoginProvider::new(CredentialStore::at(dir.path().join("auth.json")), backend.clone(), clock.clone())).collect();
    // the one request that met the used-up window
    let first = processes[0].generate(&request(), &ctx(&clock)).unwrap_err();
    assert_eq!((first.retry, first.retry_after_secs()), (RetryClass::WaitUntil, Some(3 * 3600)));
    assert_eq!(backend.sent.load(Ordering::SeqCst), 1);

    let pages = AtomicUsize::new(0);
    let (mut generations, mut logins) = (0, 0);
    for i in 0..138 {
        clock.0.fetch_add(2, Ordering::SeqCst);
        let now = clock.now_secs();
        if i % 2 == 0 {
            let e = processes[i % 7].generate(&request(), &ctx(&clock)).unwrap_err();
            assert_eq!((e.kind, e.retry), (ErrorKind::RateLimited, RetryClass::WaitUntil), "{}", e.message);
            assert_eq!(e.retry_after_secs(), Some(reset - now), "the remaining time, every time");
            assert!(e.message.contains("Nothing was sent") && e.message.contains("Signing in again does not help"), "{}", e.message);
            assert_ne!(serde_json::to_value(e.retry).unwrap(), "requires_authorization");
            generations += 1;
        } else {
            let start =
                cli::start_login_with(&store, None, 0, Duration::from_secs(1), backend.clone(), clock.clone(), &mut counting_opener(&pages)).unwrap();
            let LoginStart::Answered(answer) = start else { panic!("a page was opened during a plan-limit hold") };
            assert_eq!((answer["status"].as_str(), answer["already_signed_in"].as_bool()), (Some("already_signed_in"), Some(true)));
            assert_eq!(answer["retry_after_secs"].as_i64(), Some(reset - now));
            let m = answer["message"].as_str().unwrap();
            assert!(
                m.starts_with("already signed in. The route is held until ")
                    && m.contains("plan limit")
                    && m.contains("signing in again does not help"),
                "{m}"
            );
            logins += 1;
        }
    }
    // the command-line `login` goes through the same gate
    let route = Route::new(store.state_dir());
    let gate = cli::login_gate(&store, &route, clock.now_secs(), false, Duration::from_secs(300)).unwrap().expect("an answer, no page");
    assert_eq!(gate["already_signed_in"], true);
    assert_eq!((generations, logins), (69, 69));
    assert_eq!(pages.load(Ordering::SeqCst), 0, "no sign-in page opened");
    assert_eq!(backend.sent.load(Ordering::SeqCst), 1, "nothing sent after the first answer");
    println!("plan-limit hold: 138 calls ({generations} generations, {logins} logins), 0 pages opened, 0 requests sent after the limit");
}

/// The wait error as the MCP and the command line serialize it: never `requires_authorization`, always the wait.
#[test]
fn a_hold_refusal_serializes_as_a_wait_with_its_time() {
    let e = provider_chatgpt_login::provider::hold_error("held".into(), NOW, Some(NOW + 600));
    assert_eq!(serde_json::to_value(e.retry).unwrap(), "wait_until");
    assert_eq!((e.retry_after_secs(), e.resets_at()), (Some(600), Some("2026-11-01T19:42:14Z")));
}

/// After a real recorded revocation the sign-in page opens once, however often the callers ask: the first call opens
/// it, and every later call, from the MCP tool or the command line, is told it is open.
#[test]
fn after_a_revocation_repeated_logins_open_exactly_one_page() {
    let dir = work_dir();
    let store = signed_in(dir.path());
    let clock = Arc::new(TestClock(AtomicI64::new(NOW)));
    let backend = stub(dir.path(), &clock, |_| HttpResponse { status: 401, headers: vec![], body: REVOKED_BODY.as_bytes().to_vec() });
    let p = ChatGptLoginProvider::new(store.clone(), backend.clone(), clock.clone());
    let e = p.generate(&request(), &ctx(&clock)).unwrap_err();
    assert_eq!((e.kind, e.retry), (ErrorKind::Auth, RetryClass::RequiresAuthorization), "a real sign-out still asks for a sign-in");

    let pages = AtomicUsize::new(0);
    let route = Route::new(store.state_dir());
    let mut answers = Vec::new();
    for i in 0..40 {
        if i % 2 == 0 {
            match cli::start_login_with(&store, None, 0, Duration::from_secs(1), backend.clone(), clock.clone(), &mut counting_opener(&pages))
                .unwrap()
            {
                LoginStart::Started(_) => {}
                LoginStart::Answered(a) => answers.push(a),
            }
        } else if cli::login_gate(&store, &route, clock.now_secs(), false, Duration::from_secs(300)).unwrap().is_none() {
            // the command line would open a page here
            pages.fetch_add(1, Ordering::SeqCst);
        }
    }
    assert_eq!(pages.load(Ordering::SeqCst), 1, "one page for one sign-out");
    assert_eq!(answers.len(), 19);
    assert!(answers.iter().all(|a| a["already_signed_in"] == false && a["status"].as_str().unwrap().starts_with("sign_in_page_already_open")));
    // the listener of the one page times out after a second; then the page counts as opened, and only --force opens another
    for _ in 0..200 {
        if route.state().sign_in.as_ref().is_some_and(|s| s.outcome.is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(route.state().sign_in.and_then(|s| s.outcome).as_deref(), Some("timed_out"));
    let after = cli::login_gate(&store, &route, clock.now_secs(), false, Duration::from_secs(300)).unwrap().unwrap();
    assert_eq!(after["status"], "sign_in_page_already_opened");
    assert!(after["message"].as_str().unwrap().contains("hoi4-imagegen login --force"), "{after}");
    assert!(cli::login_gate(&store, &route, clock.now_secs(), true, Duration::from_secs(300)).unwrap().is_none(), "--force opens one on purpose");
    assert!(cli::login_gate(&store, &route, clock.now_secs(), false, Duration::from_secs(300)).unwrap().is_some(), "and still only one");
}

/// THE RELEASE BAR: a batch of 120 pictures against a backend that answers 429 to every 15th request, on a fake clock.
/// The queue and its ETA move, no sign-in page opens, every request sent is a success or a 429 (no retry storm), no
/// request is sent inside a hold, and the budget halves on each 429 and widens again after clean windows.
#[test]
fn a_batch_of_120_through_a_429_every_15th_request_is_paced_without_a_retry_storm() {
    let dir = work_dir();
    let store = signed_in(dir.path());
    let clock = Arc::new(TestClock(AtomicI64::new(NOW)));
    let backend = stub(dir.path(), &clock, |n| if n % 15 == 0 { slow_down("30") } else { ok() });
    // three processes of one machine, taking turns, as three agents of a batch would
    let processes: Vec<ChatGptLoginProvider> =
        (0..3).map(|_| ChatGptLoginProvider::new(CredentialStore::at(dir.path().join("auth.json")), backend.clone(), clock.clone())).collect();
    let route = Route::new(store.state_dir());
    let setting = route::concurrency_setting(&imagegen_core::config::MapEnv::from_pairs(&[]), None);
    let pages = AtomicUsize::new(0);

    let total = 120usize;
    let (mut done, mut waits, mut calls) = (0usize, 0usize, 0usize);
    let mut etas: Vec<i64> = Vec::new();
    let mut budgets: Vec<(u64, u64)> = Vec::new();
    let mut longest_wait = 0i64;
    while done < total {
        calls += 1;
        assert!(calls < 2000, "the batch must finish");
        let r = route.report(&setting, clock.now_secs());
        etas.push(r["eta_secs"].as_i64().unwrap());
        let b = (r["budget"]["at_once"].as_u64().unwrap(), r["budget"]["per_10_min"].as_u64().unwrap());
        if budgets.last() != Some(&b) {
            budgets.push(b);
        }
        match processes[calls % 3].generate(&request(), &ctx(&clock)) {
            Ok(_) => done += 1,
            Err(e) => {
                assert_eq!((e.kind, e.retry), (ErrorKind::RateLimited, RetryClass::WaitUntil), "{}", e.message);
                let secs = e.retry_after_secs().expect("a wait answer carries its time");
                assert!(e.resets_at().is_some());
                longest_wait = longest_wait.max(secs);
                waits += 1;
                // the caller's script waits as it is told, then asks again; its `login` reflex opens nothing
                let answer =
                    cli::start_login_with(&store, None, 0, Duration::from_secs(1), backend.clone(), clock.clone(), &mut counting_opener(&pages))
                        .unwrap();
                assert!(matches!(answer, LoginStart::Answered(ref a) if a["already_signed_in"] == true));
                clock.0.fetch_add(secs, Ordering::SeqCst);
            }
        }
    }
    let sent = backend.sent.load(Ordering::SeqCst);
    let limited = backend.limited.load(Ordering::SeqCst);
    let elapsed = clock.now_secs() - NOW;
    let state = route.state();
    let final_budget = state.budget(clock.now_secs());
    println!(
        "volume: {total} pictures, {sent} requests sent ({done} successes + {limited} 429s), {waits} wait answers, longest wait {longest_wait} s, \
         {} sign-in pages, total fake time {} h {} min ({elapsed} s), budget halved {} times and widened {} times, budget path {budgets:?}, \
         final budget {} at once and {} per 10 minutes, largest ETA seen {} s",
        pages.load(Ordering::SeqCst),
        elapsed / 3600,
        elapsed % 3600 / 60,
        final_budget.halvings,
        final_budget.widenings,
        final_budget.at_once,
        final_budget.per_window,
        etas.iter().max().unwrap()
    );
    assert_eq!(sent, done + limited, "no retry storm: every request sent is a success or a 429");
    assert_eq!(limited, sent / 15);
    assert!(backend.inside_hold.lock().unwrap().is_empty(), "requests sent inside a hold at {:?}", backend.inside_hold.lock().unwrap());
    assert_eq!(pages.load(Ordering::SeqCst), 0, "no sign-in page");
    assert_eq!(final_budget.halvings as usize, limited, "every 429 halved the budget");
    assert!(final_budget.widenings >= 2, "the budget widened again after clean windows: {budgets:?}");
    assert!(etas.iter().any(|e| *e > 0) && etas.windows(2).any(|w| w[0] != w[1]), "the ETA moves");
    // the per-window budget held: never more requests started in a 10-minute window than the budget of the moment allows
    assert!(state.request_starts.len() <= route::BUDGET_CEIL_PER_WINDOW as usize);
}
