//! Batches, picks, regenerations and the in-flight guard, with synthetic provider replies.
//!
//! SYNTHETIC: provider replies are written for these tests. They prove this tool's bookkeeping (manifest, ledger,
//! refusals), not what any provider returns.

mod common;

use common::*;
use imagegen_core::records::kind;
use serde_json::{json, Value};

const BATCH: &str = "gate_set";

fn gen(h: &Harness, plan: &Value, key: &str, batch: Option<&str>) -> Result<Value, imagegen_mcp::EngineError> {
    h.engine.generate(serde_json::from_value(json!({"plan_id": plan["plan_id"], "idempotency_key": key, "batch": batch})).unwrap())
}

fn manifest(h: &Harness, batch: &str) -> Value {
    serde_json::from_slice(&h.read(&format!(".hoi4-imagegen/batches/{batch}.json"))).unwrap()
}

fn item<'a>(m: &'a Value, asset: &str) -> &'a Value {
    m["items"].as_array().unwrap().iter().find(|i| i["asset_id"] == asset).unwrap_or_else(|| panic!("no item {asset}: {m:#}"))
}

fn cand<'a>(it: &'a Value, id: &str) -> &'a Value {
    it["candidates"].as_array().unwrap().iter().find(|c| c["candidate_id"] == id).unwrap_or_else(|| panic!("no candidate {id}: {it:#}"))
}

/// Two assets with two candidates each, in one batch.
fn two_by_two(h: &Harness) {
    h.queue_generation(&synthetic_icon_png());
    for asset in ["steel_gate", "red_banner"] {
        let plan = h.plan_focus(asset);
        for n in 1..=2 {
            gen(h, &plan, &format!("k-{asset}-{n}"), Some(BATCH)).unwrap();
        }
    }
}

#[test]
fn a_batch_of_two_assets_follows_every_step_to_install() {
    let h = openai_harness();
    two_by_two(&h);

    let m = manifest(&h, BATCH);
    assert_eq!(m["schema"], 1);
    assert_eq!(m["batch"], BATCH);
    assert!(m["updated"].as_str().unwrap().ends_with('Z'));
    assert_eq!(m["items"].as_array().unwrap().len(), 2);
    let gate = item(&m, "iron_pact.steel_gate");
    assert_eq!(gate["family"], "focus");
    assert_eq!(gate["canvas"], json!([100, 88]));
    assert_eq!(gate["brief"], "a riveted steel gate under a red banner");
    assert_eq!(gate["picked"], Value::Null);
    assert_eq!(gate["regenerations"], json!([]));
    assert_eq!(gate["candidates"].as_array().unwrap().len(), 2);
    let c1 = cand(gate, "iron_pact.steel_gate-v1");
    assert_eq!(c1["status"], "generated");
    assert_eq!(c1["processed_id"], Value::Null);
    assert_eq!(c1["png"], "docs/assets/iron_pact/source_png/steel_gate-v1.png");
    assert!(c1["made_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(c1["findings"], json!([]));

    // process, validate, approve and install steel_gate-v1
    let proc = h.engine.process(serde_json::from_value(json!({"candidate_id": "iron_pact.steel_gate-v1"})).unwrap()).unwrap();
    let pid = proc["artifact_id"].as_str().unwrap().to_string();
    let m = manifest(&h, BATCH);
    let c1 = cand(item(&m, "iron_pact.steel_gate"), "iron_pact.steel_gate-v1");
    assert_eq!(c1["status"], "processed");
    assert_eq!(c1["processed_id"], pid.as_str());
    assert_eq!(c1["png"], "docs/assets/iron_pact/processed_png/steel_gate-v1-p1.png");

    assert_eq!(h.validate(&pid)["status"], "pass");
    let m = manifest(&h, BATCH);
    assert_eq!(cand(item(&m, "iron_pact.steel_gate"), "iron_pact.steel_gate-v1")["status"], "validated");

    h.preview(&pid);
    h.approve(&pid, "icon_v3");
    let m = manifest(&h, BATCH);
    assert_eq!(cand(item(&m, "iron_pact.steel_gate"), "iron_pact.steel_gate-v1")["status"], "approved");

    // a rejection of the other asset's candidate shows as rejected, and a failed validation as failed_validation
    let proc2 = h.engine.process(serde_json::from_value(json!({"candidate_id": "iron_pact.red_banner-v2"})).unwrap()).unwrap();
    let pid2 = proc2["artifact_id"].as_str().unwrap().to_string();
    h.validate(&pid2);
    h.preview(&pid2);
    h.engine
        .review(serde_json::from_value(json!({"target": pid2, "verdict": "rejected", "reviewer": "test reviewer", "answers": {}})).unwrap())
        .unwrap();
    let m = manifest(&h, BATCH);
    assert_eq!(cand(item(&m, "iron_pact.red_banner"), "iron_pact.red_banner-v2")["status"], "rejected");
    // a raw candidate fails the size check: validating it records the failure with its finding codes
    assert_eq!(h.validate("iron_pact.red_banner-v1")["status"], "fail");
    let m = manifest(&h, BATCH);
    let raw = cand(item(&m, "iron_pact.red_banner"), "iron_pact.red_banner-v1");
    assert_eq!(raw["status"], "failed_validation");
    assert!(!raw["findings"].as_array().unwrap().is_empty());

    let approval = {
        let entries = h.engine.ledger.entries().unwrap();
        let rev = entries
            .iter()
            .rfind(|e| e.kind == kind::REVIEWED && e.artifact_id.as_deref() == Some(pid.as_str()) && e.data["verdict"] == "approved")
            .unwrap();
        rev.data["approval_id"].as_str().unwrap().to_string()
    };
    h.install(&pid, &approval, json!({})).unwrap();
    let m = manifest(&h, BATCH);
    let gate = item(&m, "iron_pact.steel_gate");
    assert_eq!(cand(gate, "iron_pact.steel_gate-v1")["status"], "installed");
    assert_eq!(cand(gate, "iron_pact.steel_gate-v2")["status"], "generated", "the other candidate is untouched");

    // the same manifest comes back through the tool, with the paths a page needs
    let read = h.engine.batch(serde_json::from_value(json!({"batch": BATCH})).unwrap()).unwrap();
    assert_eq!(read["manifest_path"], ".hoi4-imagegen/batches/gate_set.json");
    assert_eq!(read["picks_path"], ".hoi4-imagegen/batches/gate_set.picks.json");
    assert_eq!(read["manifest"]["items"].as_array().unwrap().len(), 2);
    let list = h.engine.batch(serde_json::from_value(json!({})).unwrap()).unwrap();
    assert_eq!(list["batches"][0]["batch"], BATCH);
    assert_eq!(list["batches"][0]["assets"], 2);
    assert_eq!(list["batches"][0]["installed"], 1);
    let e = h.engine.batch(serde_json::from_value(json!({"batch": "nope"})).unwrap()).unwrap_err();
    assert_eq!(e.code, "not_found");
    let e = h.engine.batch(serde_json::from_value(json!({"batch": "../x"})).unwrap()).unwrap_err();
    assert_eq!(e.code, "invalid_argument");
}

#[test]
fn a_pick_and_a_regeneration_with_a_reason_reach_the_manifest_and_the_ledger() {
    let h = openai_harness();
    two_by_two(&h);

    // a pick names its picker, marks the others as not picked and approves nothing
    let out = h
        .engine
        .pick(
            serde_json::from_value(json!({"batch": BATCH, "asset_id": "iron_pact.steel_gate", "candidate_id": "iron_pact.steel_gate-v2", "picker": "test reviewer", "note": "cleaner rivets"}))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(out["picked"], "iron_pact.steel_gate-v2");
    assert_eq!(out["not_picked"], json!(["iron_pact.steel_gate-v1"]));
    assert_eq!(out["approved"], false);
    assert_eq!(out["next_steps"][0]["tool"], "hoi4.image_process");
    assert_eq!(item(&manifest(&h, BATCH), "iron_pact.steel_gate")["picked"], "iron_pact.steel_gate-v2");
    let entries = h.engine.ledger.entries().unwrap();
    let pick = entries.iter().find(|e| e.kind == kind::PICKED).unwrap();
    assert_eq!(pick.data["picker"], "test reviewer");
    assert_eq!(pick.data["not_picked"], json!(["iron_pact.steel_gate-v1"]));
    assert!(!entries.iter().any(|e| e.kind == kind::REVIEWED), "a pick is not a review");

    // a candidate that is not in the batch is a stale pick
    let e = h
        .engine
        .pick(
            serde_json::from_value(
                json!({"batch": BATCH, "asset_id": "iron_pact.steel_gate", "candidate_id": "iron_pact.steel_gate-v9", "picker": "p"}),
            )
            .unwrap(),
        )
        .unwrap_err();
    assert_eq!(e.code, "stale_pick");
    let e = h
        .engine
        .pick(
            serde_json::from_value(json!({"batch": BATCH, "asset_id": "iron_pact.nothing", "candidate_id": "iron_pact.nothing-v1", "picker": "p"}))
                .unwrap(),
        )
        .unwrap_err();
    assert_eq!(e.code, "not_found");

    // a regeneration without a reason is refused, and nothing was spent
    let before = h.engine.ledger.entries().unwrap().len();
    for reason in ["", "   ", "x"] {
        let e = h
            .engine
            .regenerate(
                serde_json::from_value(json!({"candidate_id": "iron_pact.steel_gate-v2", "reason": reason, "idempotency_key": "k-regen-0"})).unwrap(),
            )
            .unwrap_err();
        assert_eq!(e.code, "regenerate_needs_reason");
    }
    assert_eq!(h.engine.ledger.entries().unwrap().len(), before);

    // with a reason it plans again with the correction in the brief, generates, and replaces the pick
    h.queue_generation(&synthetic_icon_png());
    let out = h
        .engine
        .regenerate(
            serde_json::from_value(json!({"candidate_id": "iron_pact.steel_gate-v2", "reason": "the banner is too pale, make it deep red", "idempotency_key": "k-regen-1", "made_by": "test maker"}))
                .unwrap(),
        )
        .unwrap();
    assert_eq!(out["status"], "regenerated");
    assert_eq!(out["replaced"], "iron_pact.steel_gate-v2");
    assert_eq!(out["replacement"], "iron_pact.steel_gate-v3");
    assert_eq!(out["batches"], json!([BATCH]));
    let prompt = String::from_utf8(h.read("docs/assets/iron_pact/prompts/steel_gate-v3.md")).unwrap();
    assert!(prompt.contains("the banner is too pale, make it deep red"), "{prompt}");
    assert!(prompt.contains("riveted steel gate"), "the original brief stays");

    let m = manifest(&h, BATCH);
    let gate = item(&m, "iron_pact.steel_gate");
    assert_eq!(gate["candidates"].as_array().unwrap().len(), 3);
    assert_eq!(gate["picked"], Value::Null, "the replaced candidate is no longer the pick");
    assert_eq!(gate["regenerations"].as_array().unwrap().len(), 1);
    assert_eq!(gate["regenerations"][0]["replaced"], "iron_pact.steel_gate-v2");
    assert_eq!(gate["regenerations"][0]["reason"], "the banner is too pale, make it deep red");
    assert!(gate["regenerations"][0]["at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(gate["brief"], "a riveted steel gate under a red banner", "the manifest keeps the asked-for brief");
    let entries = h.engine.ledger.entries().unwrap();
    let re = entries.iter().find(|e| e.kind == kind::REGENERATED).unwrap();
    assert_eq!(re.data["replaces"], "iron_pact.steel_gate-v2");
    assert_eq!(re.data["reason"], "the banner is too pale, make it deep red");
    assert_eq!(re.data["made_by"], "test maker");
    assert_eq!(re.artifact_id.as_deref(), Some("iron_pact.steel_gate-v3"));

    // the same key returns the first result and records nothing more
    let again = h
        .engine
        .regenerate(serde_json::from_value(json!({"candidate_id": "iron_pact.steel_gate-v2", "reason": "the banner is too pale, make it deep red", "idempotency_key": "k-regen-1"})).unwrap())
        .unwrap();
    assert_eq!(again["status"], "already_regenerated");
    assert_eq!(h.engine.ledger.entries().unwrap().iter().filter(|e| e.kind == kind::REGENERATED).count(), 1);
}

#[test]
fn a_picks_file_is_applied_once_and_a_stale_entry_refuses_it() {
    let h = openai_harness();
    two_by_two(&h);
    let picks = ".hoi4-imagegen/batches/gate_set.picks.json";
    let write = |body: Value| std::fs::write(h.root().join(picks), serde_json::to_vec_pretty(&body).unwrap()).unwrap();

    // a stale entry (a candidate that is not in the manifest) refuses the whole file and applies nothing
    write(json!([
        {"asset_id": "iron_pact.steel_gate", "candidate_id": "iron_pact.steel_gate-v1", "action": "pick", "picker": "page user"},
        {"asset_id": "iron_pact.red_banner", "candidate_id": "iron_pact.red_banner-v7", "action": "pick", "picker": "page user"}
    ]));
    let e = h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true})).unwrap()).unwrap_err();
    assert_eq!(e.code, "stale_pick");
    assert_eq!(e.details.as_ref().unwrap()["problems"][0]["entry"], 1);
    assert!(h.exists(picks), "a refused file stays where it is");
    assert!(!h.engine.ledger.entries().unwrap().iter().any(|e| e.kind == kind::PICKED), "nothing was applied");
    // a regeneration needs a reason, a pick needs a candidate
    write(json!([{"asset_id": "iron_pact.red_banner", "candidate_id": "iron_pact.red_banner-v1", "action": "regenerate", "picker": "page user"}]));
    assert_eq!(h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true})).unwrap()).unwrap_err().code, "stale_pick");
    write(json!([{"asset_id": "iron_pact.red_banner", "candidate_id": null, "action": "pick", "picker": "page user"}]));
    assert_eq!(h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true})).unwrap()).unwrap_err().code, "stale_pick");

    // a good file: one pick, one regeneration of the asset's newest candidate (candidate_id null)
    write(json!([
        {"asset_id": "iron_pact.steel_gate", "candidate_id": "iron_pact.steel_gate-v1", "action": "pick", "reason": "best light", "picker": "page user"},
        {"asset_id": "iron_pact.red_banner", "candidate_id": null, "action": "regenerate", "reason": "fold the cloth, add a pole", "picker": "page user"}
    ]));
    h.queue_generation(&synthetic_icon_png());
    let out = h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true, "made_by": "test maker"})).unwrap()).unwrap();
    assert_eq!(out["failed"], json!([]), "{out:#}");
    assert_eq!(out["applied"].as_array().unwrap().len(), 2);
    let applied = out["applied_file"].as_str().unwrap();
    assert!(applied.starts_with(".hoi4-imagegen/batches/gate_set.picks.applied-") && applied.ends_with(".json"), "{applied}");
    assert!(h.exists(applied));
    assert!(!h.exists(picks), "the picks file is renamed");

    let m = manifest(&h, BATCH);
    assert_eq!(item(&m, "iron_pact.steel_gate")["picked"], "iron_pact.steel_gate-v1");
    let banner = item(&m, "iron_pact.red_banner");
    assert_eq!(banner["regenerations"][0]["replaced"], "iron_pact.red_banner-v2");
    assert_eq!(banner["regenerations"][0]["reason"], "fold the cloth, add a pole");
    assert_eq!(banner["candidates"].as_array().unwrap().len(), 3);

    // applying again finds nothing to apply
    let e = h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true})).unwrap()).unwrap_err();
    assert_eq!(e.code, "no_picks_file");
    let e = h.engine.batch(serde_json::from_value(json!({"apply_picks": true})).unwrap()).unwrap_err();
    assert_eq!(e.code, "invalid_argument");
}

/// Process and validate a candidate, then try to approve it as `reviewer`.
fn approve_as(h: &Harness, candidate: &str, reviewer: &str) -> Result<Value, imagegen_mcp::EngineError> {
    let id = h.engine.process(serde_json::from_value(json!({"candidate_id": candidate})).unwrap()).unwrap()["artifact_id"].clone();
    h.validate(id.as_str().unwrap());
    h.preview(id.as_str().unwrap());
    let answers: serde_json::Map<String, Value> =
        imagegen_core::rubric::questions("icon_v3").iter().map(|(k, _)| (k.to_string(), json!(true))).collect();
    h.engine.review(
        serde_json::from_value(json!({
            "target": id, "verdict": "approved", "reviewer": reviewer, "answers": answers,
            "override_vanilla_check": true, "override_reason": "synthetic test art, no installed game"
        }))
        .unwrap(),
    )
}

#[test]
fn a_regeneration_without_made_by_is_refused_before_paying() {
    let h = openai_harness();
    two_by_two(&h);
    let (sent, recorded) = (h.fixture.requests().len(), h.engine.ledger.entries().unwrap().len());
    let call = json!({"candidate_id": "iron_pact.steel_gate-v2", "reason": "make the banner red", "idempotency_key": "k-nameless"});
    let e = h.engine.regenerate(serde_json::from_value(call).unwrap()).unwrap_err();
    assert_eq!(e.code, "made_by_required", "{}", e.message);
    assert_eq!(h.fixture.requests().len(), sent);
    assert_eq!(h.engine.ledger.entries().unwrap().len(), recorded);
}

#[test]
fn whoever_runs_a_regeneration_is_its_maker() {
    let h = openai_harness();
    two_by_two(&h);
    h.queue_generation(&synthetic_icon_png());
    // the first candidates were made by "test maker"
    let call =
        json!({"candidate_id": "iron_pact.steel_gate-v2", "reason": "make the banner red", "idempotency_key": "k-mine", "made_by": "second agent"});
    let out = h.engine.regenerate(serde_json::from_value(call).unwrap()).unwrap();
    let e = approve_as(&h, out["replacement"].as_str().unwrap(), "second agent").unwrap_err();
    assert_eq!(e.code, "review_not_independent", "{}", e.message);
}

#[test]
fn a_picks_file_records_the_agent_that_applies_it_never_the_picker() {
    let h = openai_harness();
    two_by_two(&h);
    let picks = ".hoi4-imagegen/batches/gate_set.picks.json";
    let entry =
        json!([{"asset_id": "iron_pact.red_banner", "candidate_id": null, "action": "regenerate", "reason": "add a pole", "picker": "page user"}]);
    std::fs::write(h.root().join(picks), serde_json::to_vec(&entry).unwrap()).unwrap();
    let sent = h.fixture.requests().len();
    let e = h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true})).unwrap()).unwrap_err();
    assert_eq!(e.code, "made_by_required", "{}", e.message);
    assert_eq!(h.fixture.requests().len(), sent);
    assert!(h.exists(picks), "nothing was applied, so the file stays");

    h.queue_generation(&synthetic_icon_png());
    h.engine.batch(serde_json::from_value(json!({"batch": BATCH, "apply_picks": true, "made_by": "applying agent"})).unwrap()).unwrap();
    let re = h.engine.ledger.entries().unwrap().into_iter().rev().find(|e| e.kind == kind::REGENERATED).unwrap();
    assert_eq!(re.data["made_by"], "applying agent");
    // the person who picked on the page did not make it, so may approve it
    approve_as(&h, re.data["replacement"].as_str().unwrap(), "page user").unwrap();
}

#[test]
fn an_identical_request_is_refused_while_the_same_one_is_in_flight() {
    let h = openai_harness();
    h.queue_generation(&synthetic_icon_png());
    let plan = h.plan_focus("steel_gate");
    gen(&h, &plan, "k-first", None).unwrap();

    // simulate a second job of the same plan that has started and not ended: a job_intent with no job_ended
    let entries = h.engine.ledger.entries().unwrap();
    let mut intent = entries.iter().find(|e| e.kind == kind::JOB_INTENT).unwrap().data.clone();
    intent["job_id"] = json!("job-simulated0001");
    intent["idempotency_key"] = json!("k-running");
    intent["request_hash"] = json!("0".repeat(64));
    h.engine.ledger.append(kind::JOB_INTENT, Some("iron_pact.steel_gate"), None, intent).unwrap();

    let e = gen(&h, &plan, "k-second", None).unwrap_err();
    assert_eq!(e.code, "duplicate_in_flight", "{e}");
    assert!(e.message.contains("job-simulated0001") && e.message.contains("Wait for it"), "{e}");
    assert_eq!(e.details.as_ref().unwrap()["running_job_id"], "job-simulated0001");
    let entries = h.engine.ledger.entries().unwrap();
    let refused = entries.iter().find(|e| e.kind == kind::REQUEST_REFUSED).unwrap();
    assert_eq!(refused.data["code"], "duplicate_in_flight");
    assert_eq!(entries.iter().filter(|e| e.kind == kind::GENERATED).count(), 1, "nothing was spent");
    assert_eq!(entries.iter().filter(|e| e.kind == kind::JOB_INTENT).count(), 2, "no new intent was written");

    // a different request (another asset, so another plan and prompt) is not held back
    let other = h.plan_focus("red_banner");
    gen(&h, &other, "k-other", None).unwrap();

    // once the running job ends, the same request goes through again
    h.engine
        .ledger
        .append(kind::JOB_ENDED, Some("iron_pact.steel_gate"), None, json!({"job_id": "job-simulated0001", "outcome": "completed"}))
        .unwrap();
    gen(&h, &plan, "k-second", None).unwrap();
}
