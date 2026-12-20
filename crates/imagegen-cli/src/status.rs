//! `hoi4-imagegen status --json` and `hoi4-imagegen fallback end`: the machine-readable state of the ChatGPT-login
//! route for other programs (schema 1, see `docs/reference.md`, "Status for other programs").
//!
//! Both commands read the recorded state only: no network call, no prompt, exit 0 even when signed out. The
//! object holds no token, account name, email or file path.

use imagegen_core::config::{Config, EnvSource};
use imagegen_core::hashing::{rfc3339_utc, Clock};
use provider_chatgpt_login::route::{self, concurrency_setting, Route, RouteState};
use provider_chatgpt_login::store::CredentialStore;
use serde_json::{json, Value};

/// The version of the object's shape. Fields may be added under one schema, never removed or changed.
pub const SCHEMA: u32 = 1;

/// The plan-limit hold that is in force at `now`: its reset (or next try) time. `None` when no plan limit holds.
fn plan_hold(state: &RouteState, now: i64) -> Option<i64> {
    let limit = state.plan_limit.as_ref()?;
    let ends = limit.reset_epoch.or_else(|| state.rate_limit.as_ref().map(|r| r.retry_after_epoch))?;
    (ends > now).then_some(ends)
}

fn stamp(epoch: i64) -> Value {
    if epoch > 0 {
        json!(rfc3339_utc(epoch))
    } else {
        Value::Null
    }
}

fn sign_in(state: &RouteState, stored: &Result<Option<provider_chatgpt_login::store::Credentials>, String>, now: i64) -> Value {
    let (name, method, waiting_until) = match (&state.sign_in, &state.revoked, stored) {
        (Some(s), _, _) if s.outcome.is_none() && now < s.expires_epoch => ("waiting", None, Some(s.expires_epoch)),
        (_, Some(_), _) => ("revoked", None, None),
        (_, None, Ok(Some(c))) => {
            let expired = c.expires_ms.is_some_and(|ms| i64::try_from(ms / 1000).unwrap_or(i64::MAX) <= now);
            (if expired { "expired" } else { "signed_in" }, Some("chatgpt_login"), None)
        }
        _ => ("none", None, None),
    };
    json!({
        "state": name,
        "method": method,
        "checked_at": rfc3339_utc(now),
        "waiting_until": waiting_until.map(rfc3339_utc),
    })
}

fn fallback(state: &RouteState, now: i64) -> Value {
    if let (Some(limit), Some(ends)) = (state.plan_limit.as_ref(), plan_hold(state, now)) {
        return json!({
            "active": true,
            "kind": "plan_limit",
            "since": stamp(limit.at_epoch),
            "ends_at": rfc3339_utc(ends),
            "reason": format!("{}. It cannot be ended early", limit.message(now)),
        });
    }
    let waiting = state.rate_limit.as_ref().map(|r| r.retry_after_epoch).filter(|t| *t > now);
    if let Some(until) = waiting {
        let budget = state.budget(now);
        return json!({
            "active": true,
            "kind": "rate_limit",
            "since": state.backoff.as_ref().map_or(Value::Null, |b| json!(rfc3339_utc(b.last_epoch))),
            "ends_at": rfc3339_utc(until),
            "reason": format!(
                "ChatGPT rate limit (http_429). Requests wait until {}, then go on at {} at once and {} per 10 minutes, widening after each clean 10 minutes. It can be ended early",
                rfc3339_utc(until),
                budget.at_once,
                budget.per_window
            ),
        });
    }
    json!({"active": false, "kind": null, "since": null, "ends_at": null, "reason": null})
}

/// The status object at `now`, from the recorded state alone.
pub fn status(env: &dyn EnvSource, config: &Config, now: i64) -> Value {
    let store = CredentialStore::for_environment(env).ok();
    let state = store.as_ref().map(|s| Route::new(s.state_dir()).state()).unwrap_or_default();
    let stored = store.as_ref().map_or(Ok(None), CredentialStore::load);
    let login = config.provider("chatgpt_login");
    let setting = concurrency_setting(env, login.concurrency);
    let report = route::report(&state, &setting, now);
    json!({
        "schema": SCHEMA,
        "version": env!("CARGO_PKG_VERSION"),
        "sign_in": sign_in(&state, &stored, now),
        "pacing": {
            "limit": state.effective_concurrency(setting.in_use, now),
            "configured": setting.in_use,
            "learned_limit": state.learned_limit(),
            "reason": report["concurrency"]["reason"],
            "refused": report["concurrency"]["refused"],
            "budget": report["budget"],
            "next_slot_at": report["next_slot_at"],
            "eta_secs": report["eta_secs"],
        },
        "fallback": fallback(&state, now),
    })
}

/// End an active rate-limit hold and its climb back, then return the status. A plan-limit hold is left as it is, and
/// nothing to end is not an error.
pub fn end_fallback(env: &dyn EnvSource, config: &Config, now: i64) -> Result<Value, String> {
    if let Ok(store) = CredentialStore::for_environment(env) {
        let route = Route::new(store.state_dir());
        if plan_hold(&route.state(), now).is_none() {
            route.end_rate_limit()?;
        }
    }
    Ok(status(env, config, now))
}

/// The short readable summary of a status object.
pub fn text(v: &Value) -> String {
    let s = &v["sign_in"];
    let sign_in = match s["state"].as_str().unwrap_or("none") {
        "signed_in" => "signed in with ChatGPT".to_string(),
        "expired" => "the ChatGPT sign-in has expired (run `hoi4-imagegen login`)".to_string(),
        "revoked" => "the server signed you out (run `hoi4-imagegen login`)".to_string(),
        "waiting" => format!("waiting for you to finish the sign-in page, until {}", s["waiting_until"].as_str().unwrap_or("?")),
        _ => "not signed in (run `hoi4-imagegen login`)".to_string(),
    };
    let p = &v["pacing"];
    let mut t = format!("sign-in: {sign_in}\npacing: {} request(s) at once (configured {})", p["limit"], p["configured"]);
    if let Some(r) = p["reason"].as_str() {
        t.push_str(&format!("\n  {r}"));
    }
    if p["budget"].is_object() {
        t.push_str(&format!(
            "\n  budget: {} at once and {} per 10 minutes ({} started in the last 10 minutes); next request at {}",
            p["budget"]["at_once"],
            p["budget"]["per_10_min"],
            p["budget"]["started_last_10_min"],
            p["next_slot_at"].as_str().unwrap_or("?")
        ));
    }
    let f = &v["fallback"];
    match f["kind"].as_str() {
        Some(kind) => {
            t.push_str(&format!("\nfallback: {kind}"));
            if let Some(r) = f["reason"].as_str() {
                t.push_str(&format!("\n  {r}"));
            }
        }
        None => t.push_str("\nfallback: none"),
    }
    t
}

/// Run `status` or `fallback end` for a command line: the text to print (the object with `json`, else the summary).
pub fn render(end: bool, json: bool, project_root: &std::path::Path, env: &dyn EnvSource, clock: &dyn Clock) -> String {
    // a config that cannot be read must not stop a status: the defaults describe the route as it runs without it
    let config = Config::load(project_root).unwrap_or_default();
    let now = clock.now_secs();
    let v = if end { end_fallback(env, &config, now).unwrap_or_else(|_| status(env, &config, now)) } else { status(env, &config, now) };
    if json {
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".to_string())
    } else {
        text(&v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imagegen_core::config::MapEnv;
    use provider_chatgpt_login::route::{PendingSignIn, PlanLimit, Revoked};
    use provider_chatgpt_login::store::{Credentials, PATH_ENV};

    const NOW: i64 = 1_800_000_000;
    const TOKEN: &str = "eyJsecret-access-token-0123456789";

    struct Rig {
        _dir: tempfile::TempDir,
        env: MapEnv,
        auth: String,
        route: Route,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let auth = dir.path().join("auth.json").display().to_string();
        let env = MapEnv::from_pairs(&[(PATH_ENV, auth.as_str())]);
        let route = Route::new(CredentialStore::at(&auth).state_dir());
        Rig { _dir: dir, env, auth, route }
    }

    fn sign_in_with(r: &Rig, expires_ms: Option<u64>) {
        let creds = Credentials {
            access: TOKEN.into(),
            refresh: Some("refresh-token-abcdef".into()),
            account_id: Some("acct-person@example.com".into()),
            expires_ms,
            last_refresh: "2026-12-01T00:00:00Z".into(),
        };
        CredentialStore::at(&r.auth).save(&creds).unwrap();
    }

    fn get(r: &Rig) -> Value {
        status(&r.env, &Config::default(), NOW)
    }

    #[test]
    fn signed_out_says_none_and_the_pacing_is_the_default() {
        let r = rig();
        let v = get(&r);
        assert_eq!(v["schema"], 1);
        assert_eq!(v["sign_in"]["state"], "none");
        assert_eq!(v["sign_in"]["method"], Value::Null);
        assert_eq!(v["sign_in"]["waiting_until"], Value::Null);
        assert_eq!((v["pacing"]["limit"].as_u64(), v["pacing"]["configured"].as_u64()), (Some(3), Some(8)), "the budget starts at three");
        assert_eq!(v["pacing"]["learned_limit"], Value::Null);
        assert_eq!(v["fallback"]["active"], false);
        assert_eq!(v["fallback"]["kind"], Value::Null);
    }

    #[test]
    fn a_stored_sign_in_is_signed_in_until_its_recorded_expiry_passes() {
        let r = rig();
        sign_in_with(&r, Some((NOW as u64 + 3600) * 1000));
        let v = get(&r);
        assert_eq!(v["sign_in"]["state"], "signed_in");
        assert_eq!(v["sign_in"]["method"], "chatgpt_login");
        sign_in_with(&r, Some((NOW as u64 - 1) * 1000));
        assert_eq!(get(&r)["sign_in"]["state"], "expired");
        sign_in_with(&r, None);
        assert_eq!(get(&r)["sign_in"]["state"], "signed_in");
    }

    #[test]
    fn a_server_sign_out_is_revoked_and_the_tool_waiting_for_the_page_is_waiting() {
        let r = rig();
        sign_in_with(&r, Some((NOW as u64 + 3600) * 1000));
        r.route
            .update(|s| {
                s.revoked = Some(Revoked {
                    at: rfc3339_utc(NOW - 5),
                    at_epoch: NOW - 5,
                    code: "token_revoked".into(),
                    status: 401,
                    during: "generation".into(),
                });
                s.record_sign_out(NOW - 5, 4);
            })
            .unwrap();
        let v = get(&r);
        assert_eq!(v["sign_in"]["state"], "revoked");
        assert_eq!(v["sign_in"]["method"], Value::Null);
        assert_eq!(v["pacing"]["learned_limit"], 3);
        assert_eq!(v["pacing"]["limit"], 3);
        assert!(v["pacing"]["reason"].as_str().unwrap().contains("learned limit"), "{v}");
        r.route
            .update(|s| {
                s.sign_in = Some(PendingSignIn {
                    revoked_epoch: NOW - 5,
                    revoked_at: rfc3339_utc(NOW - 5),
                    started_epoch: NOW - 4,
                    started_at: rfc3339_utc(NOW - 4),
                    expires_epoch: NOW + 3596,
                    owner_pid: 1,
                    outcome: None,
                })
            })
            .unwrap();
        let v = get(&r);
        assert_eq!(v["sign_in"]["state"], "waiting");
        assert_eq!(v["sign_in"]["waiting_until"], rfc3339_utc(NOW + 3596));
        // after the hour it is revoked again, with no page to wait for
        let later = status(&r.env, &Config::default(), NOW + 3600);
        assert_eq!(later["sign_in"]["state"], "revoked");
    }

    #[test]
    fn a_rate_limit_hold_shows_its_end_and_ends_with_fallback_end() {
        let r = rig();
        sign_in_with(&r, None);
        r.route
            .update(|s| {
                s.record_limit(NOW - 10, 120, "http_429");
            })
            .unwrap();
        let v = get(&r);
        assert_eq!(v["fallback"]["active"], true);
        assert_eq!(v["fallback"]["kind"], "rate_limit");
        assert_eq!(v["fallback"]["ends_at"], rfc3339_utc(NOW + 110));
        assert_eq!(v["fallback"]["since"], rfc3339_utc(NOW - 10));
        assert_eq!(v["pacing"]["limit"], 1, "three halved");
        assert_eq!((v["pacing"]["eta_secs"].as_i64(), v["pacing"]["next_slot_at"].as_str()), (Some(110), Some(rfc3339_utc(NOW + 110).as_str())));
        assert_eq!(v["pacing"]["budget"]["per_10_min"], 12);
        // after the wait the hold is over; the halved budget widens again by itself
        let after = status(&r.env, &Config::default(), NOW + 200);
        assert_eq!((after["fallback"]["active"].as_bool(), after["pacing"]["limit"].as_u64()), (Some(false), Some(1)));
        let ended = end_fallback(&r.env, &Config::default(), NOW).unwrap();
        assert_eq!(ended["fallback"]["active"], false);
        assert_eq!(ended["pacing"]["limit"], 3, "the budget starts over at three");
        assert!(r.route.state().rate_limit.is_none() && r.route.state().ramp.is_none() && r.route.state().backoff.is_none());
        // nothing to end is not an error and changes nothing
        assert_eq!(end_fallback(&r.env, &Config::default(), NOW).unwrap()["fallback"]["active"], false);
    }

    #[test]
    fn a_plan_limit_cannot_be_ended_and_shows_its_reset() {
        let r = rig();
        sign_in_with(&r, None);
        let reset = NOW + 7200;
        r.route
            .update(|s| {
                s.record_plan_limit(&PlanLimit { window: "5-hour window".into(), reset_epoch: Some(reset), at_epoch: NOW - 60 });
            })
            .unwrap();
        let v = get(&r);
        assert_eq!(v["fallback"]["kind"], "plan_limit");
        assert_eq!(v["fallback"]["ends_at"], rfc3339_utc(reset));
        assert_eq!(v["fallback"]["since"], rfc3339_utc(NOW - 60));
        let after = end_fallback(&r.env, &Config::default(), NOW).unwrap();
        assert_eq!(after["fallback"], v["fallback"]);
        assert!(r.route.state().plan_limit.is_some() && r.route.state().rate_limit.is_some());
        // once the reset has passed the hold is over
        assert_eq!(status(&r.env, &Config::default(), reset + 1)["fallback"]["active"], false);
    }

    #[test]
    fn the_object_holds_no_token_account_or_path_and_the_text_is_short() {
        let r = rig();
        sign_in_with(&r, Some((NOW as u64 + 3600) * 1000));
        r.route
            .update(|s| {
                s.record_limit(NOW, 60, "http_429");
            })
            .unwrap();
        let v = get(&r);
        let all = serde_json::to_string(&v).unwrap();
        for secret in [TOKEN, "refresh-token", "person@example.com", "acct-", r.auth.as_str(), "auth.json"] {
            assert!(!all.contains(secret), "{secret} leaked in {all}");
        }
        let dir = std::path::Path::new(&r.auth).parent().unwrap().display().to_string();
        assert!(!all.contains(&dir));
        let t = text(&v);
        assert!(t.contains("sign-in: signed in") && t.contains("fallback: rate_limit"), "{t}");
        assert!(!t.contains(TOKEN) && !t.contains(&dir));
    }

    #[test]
    fn the_project_config_sets_the_configured_pacing_and_above_the_ceiling_is_refused() {
        let r = rig();
        let cfg = Config::parse("[providers.chatgpt_login]\nconcurrency = 4\n").unwrap();
        let v = status(&r.env, &cfg, NOW);
        assert_eq!(v["pacing"]["configured"], 4);
        assert_eq!(v["pacing"]["limit"], 3, "the budget starts at three");
        assert!(v["pacing"]["refused"].is_null());
        let cfg = Config::parse("[providers.chatgpt_login]\nconcurrency = 12\n").unwrap();
        assert!(status(&r.env, &cfg, NOW)["pacing"]["refused"].as_str().unwrap().contains("ceiling of 8"));
    }
}
