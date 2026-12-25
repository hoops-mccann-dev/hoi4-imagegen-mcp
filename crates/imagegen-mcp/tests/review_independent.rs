//! The review is never answered by the maker, and a style drift blocks an approval unless overridden with a reason.
//!
//! SYNTHETIC: provider replies come from the fixture transport, and there is no installed game, so every approval here
//! carries the vanilla-check override the other tests use for synthetic art.

mod common;

use common::{openai_harness, synthetic_icon_png, Harness};
use imagegen_core::records::{kind, ValidatedRecord};
use imagegen_core::validate::{Finding, Level};
use imagegen_core::Group;
use imagegen_mcp::api::IconRequest;
use serde_json::{json, Value};

const REASON: &str = "synthetic test art, no installed game";

fn answers() -> Value {
    imagegen_core::rubric::questions("icon_v3").iter().map(|(k, _)| (k.to_string(), json!(true))).collect::<serde_json::Map<_, _>>().into()
}

/// plan (optionally naming the maker) -> generate -> process -> validate -> preview; returns the processed id.
fn made(h: &Harness, made_by: Option<&str>, key: &str) -> String {
    h.queue_generation(&synthetic_icon_png());
    let mut req = json!({
        "family": "focus", "feature_slug": "iron_pact", "asset": "steel_gate",
        "brief": "a riveted steel gate under a red banner", "provider": "openai", "quality": "low"
    });
    if let Some(m) = made_by {
        req["made_by"] = json!(m);
    }
    let plan = serde_json::to_value(h.engine.plan(serde_json::from_value(req).unwrap()).unwrap()).unwrap();
    let gen = h.engine.generate(serde_json::from_value(json!({"plan_id": plan["plan_id"], "idempotency_key": key})).unwrap()).unwrap();
    let cand = gen["candidates"][0]["candidate_id"].as_str().unwrap().to_string();
    let id = h.engine.process(serde_json::from_value(json!({"candidate_id": cand})).unwrap()).unwrap()["artifact_id"].as_str().unwrap().to_string();
    assert_eq!(h.validate(&id)["status"], "pass");
    h.preview(&id);
    id
}

fn review(h: &Harness, id: &str, reviewer: &str) -> Result<Value, imagegen_mcp::EngineError> {
    h.engine.review(
        serde_json::from_value(json!({
            "target": id, "verdict": "approved", "reviewer": reviewer, "answers": answers(),
            "override_vanilla_check": true, "override_reason": REASON
        }))
        .unwrap(),
    )
}

#[test]
fn the_maker_cannot_approve_its_own_picture_and_another_reviewer_can() {
    let h = openai_harness();
    let id = made(&h, Some("art worker 3"), "k-maker");
    // the same name, in another case and with spaces, is the same reviewer
    let err = review(&h, &id, "  Art Worker 3 ").unwrap_err();
    assert_eq!(err.code, "review_not_independent", "{}", err.message);
    let ok = review(&h, &id, "fresh reviewer").unwrap();
    assert!(ok["approval_id"].as_str().unwrap().starts_with("apr-"));
    assert_eq!(ok["made_by"], "art worker 3");
    assert_eq!(ok["independent"], true);
    // the ledger records it
    let rec = h.engine.ledger.entries().unwrap().into_iter().rev().find(|e| e.kind == kind::REVIEWED).unwrap();
    assert_eq!(rec.data["independent"], true);
}

#[test]
fn an_unknown_maker_is_recorded_as_unknown_and_the_record_keeps_its_old_shape() {
    let h = openai_harness();
    let id = made(&h, None, "k-unknown");
    let ok = review(&h, &id, "fresh reviewer").unwrap();
    assert!(ok["approval_id"].is_string());
    assert!(ok["independent"].is_null());
    let rec = h.engine.ledger.entries().unwrap().into_iter().rev().find(|e| e.kind == kind::REVIEWED).unwrap();
    assert!(rec.data.get("independent").is_none(), "{:#}", rec.data);
    // a plan without made_by serialises without the key, so plans made before it keep their hash
    let plan = h.engine.ledger.entries().unwrap().into_iter().find(|e| e.kind == "plan_created").unwrap();
    assert!(!plan.data.to_string().contains("made_by"));
}

#[test]
fn a_style_drift_blocks_an_approval_unless_overridden() {
    let h = openai_harness();
    let id = made(&h, Some("art worker 3"), "k-drift");
    // the last validation of this exact file found drift (a passing validation with the drift warning)
    let last = h.engine.ledger.entries().unwrap().into_iter().rev().find(|e| e.kind == kind::VALIDATED).unwrap();
    let mut v: ValidatedRecord = serde_json::from_value(last.data.clone()).unwrap();
    v.findings.push(Finding {
        code: "GFX-STYLE-DRIFT".into(),
        level: Level::Warning,
        message: "the image is far from the family's style: RMS z-score 3.10 against a threshold of 1.75.".into(),
        frame: None,
        evidence: json!({"z_rms": 3.1, "threshold": 1.75}),
    });
    v.warnings += 1;
    h.engine.ledger.append(kind::VALIDATED, last.asset_id.as_deref(), last.artifact_id.as_deref(), &v).unwrap();
    let plain = h
        .engine
        .review(serde_json::from_value(json!({"target": id, "verdict": "approved", "reviewer": "fresh reviewer", "answers": answers()})).unwrap())
        .unwrap_err();
    assert_eq!(plain.code, "review_style_drift", "{}", plain.message);
    // with the override and a reason the approval goes through, and the override is recorded
    let ok = review(&h, &id, "fresh reviewer").unwrap();
    assert!(ok["approval_id"].is_string());
    assert_eq!(ok["vanilla_override"]["reason"], REASON);
}

#[test]
fn a_group_call_that_generates_needs_made_by() {
    let h = openai_harness();
    h.queue_generation(&synthetic_icon_png());
    for made_by in [None, Some("   ")] {
        let mut params = json!({
            "family": "focus", "feature_slug": "iron_pact", "asset": "steel_gate", "brief": "a riveted steel gate",
            "provider": "openai", "quality": "low", "approve": true, "idempotency_key": "k-nameless"
        });
        if let Some(m) = made_by {
            params["made_by"] = json!(m);
        }
        let (req, follow) = serde_json::from_value::<IconRequest>(params).unwrap().into_parts();
        let err = h.engine.group_request(Group::Icon, req, follow).unwrap_err();
        assert_eq!(err.code, "made_by_required", "{}", err.message);
        assert!(err.message.contains("made_by"), "{}", err.message);
    }
    assert!(h.fixture.requests().is_empty(), "nothing was spent");
}

#[test]
fn an_unknown_maker_cannot_be_approved_without_an_override_reason() {
    let h = openai_harness();
    let id = made(&h, None, "k-nameless-review");
    let err = h
        .engine
        .review(serde_json::from_value(json!({"target": id, "verdict": "approved", "reviewer": "fresh reviewer", "answers": answers()})).unwrap())
        .unwrap_err();
    assert_eq!(err.code, "review_maker_unknown", "{}", err.message);
    assert!(err.message.contains("made_by") && err.message.contains("override_reason"), "{}", err.message);
}

#[test]
fn a_stored_plan_without_made_by_and_a_set_without_it_generate_nothing() {
    let h = openai_harness();
    h.queue_generation(&synthetic_icon_png());
    let plan = serde_json::to_value(
        h.engine
            .plan(
                serde_json::from_value(json!({
                    "family": "focus", "feature_slug": "iron_pact", "asset": "steel_gate", "brief": "a gate",
                    "provider": "openai", "quality": "low"
                }))
                .unwrap(),
            )
            .unwrap(),
    )
    .unwrap();
    let call = serde_json::from_value(json!({"plan_id": plan["plan_id"], "idempotency_key": "k-stored"})).unwrap();
    assert_eq!(h.engine.generate_planned(call).unwrap_err().code, "made_by_required");
    let skin = serde_json::from_value(json!({"style_brief": "dark walnut plates", "generate": true, "idempotency_key": "k-skin"})).unwrap();
    assert_eq!(h.engine.reskin(skin).unwrap_err().code, "made_by_required");
    assert!(h.fixture.requests().is_empty(), "nothing was spent");
}
