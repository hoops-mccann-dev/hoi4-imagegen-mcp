//! The `status` and `fallback end` commands as another program runs them: the real binary, a scratch sign-in folder,
//! no network.

use std::process::{Command, Output};

use imagegen_core::hashing::{Clock, SystemClock};
use provider_chatgpt_login::route::Route;
use provider_chatgpt_login::store::{CredentialStore, Credentials};
use serde_json::Value;

fn run(auth: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hoi4-imagegen"))
        .args(args)
        .env("HOI4_IMAGEGEN_CHATGPT_AUTH", auth)
        .env_remove("HOI4_IMAGEGEN_CHATGPT_CONCURRENCY")
        .current_dir(std::path::Path::new(auth).parent().unwrap())
        .output()
        .unwrap()
}

fn json(o: &Output) -> Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("not one JSON object ({e}): {}", String::from_utf8_lossy(&o.stdout)))
}

#[test]
fn signed_out_exits_zero_with_one_json_object() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json").display().to_string();
    let v = json(&run(&auth, &["status", "--json"]));
    assert_eq!(v["schema"], 1);
    assert_eq!(v["sign_in"]["state"], "none");
    assert_eq!(v["fallback"]["active"], false);
    let text = run(&auth, &["status"]);
    assert!(text.status.success());
    assert!(String::from_utf8_lossy(&text.stdout).contains("sign-in: not signed in"));
}

#[test]
fn a_rate_limit_is_shown_and_fallback_end_and_its_alias_end_it_without_leaking() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json").display().to_string();
    let token = "eyJsecret-access-token-0123456789";
    CredentialStore::at(&auth)
        .save(&Credentials { access: token.into(), refresh: None, account_id: None, expires_ms: None, last_refresh: "2026-12-01T00:00:00Z".into() })
        .unwrap();
    let route = Route::new(CredentialStore::at(&auth).state_dir());
    let now = SystemClock.now_secs();
    route
        .update(|s| {
            s.record_limit(now, 600, "http_429");
        })
        .unwrap();
    let shown = run(&auth, &["status", "--json"]);
    let v = json(&shown);
    assert_eq!(v["sign_in"]["state"], "signed_in");
    assert_eq!(v["fallback"]["kind"], "rate_limit");
    let raw = String::from_utf8_lossy(&shown.stdout);
    assert!(!raw.contains(token) && !raw.contains("auth.json"), "{raw}");
    let ended = json(&run(&auth, &["fallback", "end", "--json"]));
    assert_eq!(ended["fallback"]["active"], false);
    route
        .update(|s| {
            s.record_limit(now, 600, "http_429");
        })
        .unwrap();
    assert_eq!(json(&run(&auth, &["status", "--json"]))["fallback"]["active"], true);
    assert!(run(&auth, &["end-rate-limit"]).status.success());
    assert_eq!(json(&run(&auth, &["status", "--json"]))["fallback"]["active"], false);
}
