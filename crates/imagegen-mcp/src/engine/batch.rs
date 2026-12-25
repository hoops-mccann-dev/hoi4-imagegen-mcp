//! Batches: named groups of assets, kept as a manifest a review page can read.
//!
//! The ledger stays the source of truth. A batch is made of `batch_item` entries (an asset joined a batch), and its
//! manifest `.hoi4-imagegen/batches/<batch>.json` is rebuilt from the ledger after every event of an asset in the
//! batch, under the ledger lock and replaced atomically. So the manifest can never say what the ledger does not, and
//! deleting it loses nothing: the next event or `hoi4.image_batch` writes it again.
//!
//! A pick (`hoi4.image_pick`) and a regeneration (`hoi4.image_regenerate`) are ledger events too. A pick is not an
//! approval: the install gate still needs a validation and an approving review of the exact file.

use std::collections::HashMap;

use imagegen_core::error::RetryClass;
use imagegen_core::family::Family;
use imagegen_core::ledger::Entry;
use imagegen_core::naming::ArtifactId;
use imagegen_core::plan::Plan;
use imagegen_core::records::{kind, CandidateRecord, ValidatedRecord, Verdict};
use imagegen_core::validate::Status;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{BatchParams, GenerateParams, PickParams, RegenerateParams};

use super::{Artifact, EResult, Engine, EngineError};

/// Project-relative folder of the manifests and picks files.
pub const BATCH_DIR: &str = ".hoi4-imagegen/batches";
/// Version of the manifest format.
pub const MANIFEST_SCHEMA: u32 = 1;

/// Where a candidate stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    /// Made, nothing done with it yet.
    Generated,
    /// Processed to the family's canvas and format.
    Processed,
    /// Validation passed.
    Validated,
    /// Validation found an error.
    FailedValidation,
    /// A review approved this exact file.
    Approved,
    /// A review rejected it or asked for changes.
    Rejected,
    /// The final files are written.
    Installed,
}

/// One candidate of an asset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestCandidate {
    /// `feature.asset-vN`
    pub candidate_id: String,
    /// The processed artifact, once there is one.
    pub processed_id: Option<String>,
    /// Project-relative path of the processed PNG if any, else of the raw one.
    pub png: String,
    /// Status of the processed artifact if any, else of the raw one.
    pub status: CandidateStatus,
    /// Codes of the findings of the latest validation.
    pub findings: Vec<String>,
    /// When the candidate was made.
    pub made_at: String,
}

/// One regeneration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestRegeneration {
    /// The candidate that was replaced.
    pub replaced: String,
    /// Why.
    pub reason: String,
    /// When.
    pub at: String,
}

/// One asset of a batch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestItem {
    /// `feature.asset`
    pub asset_id: String,
    /// Family.
    pub family: Family,
    /// Canvas of one frame.
    pub canvas: [u32; 2],
    /// What was asked for.
    pub brief: String,
    /// Candidates in the order they were made.
    pub candidates: Vec<ManifestCandidate>,
    /// Vanilla references the plan used, then the preview's vanilla sheet when there is one.
    pub vanilla_references: Vec<String>,
    /// The picked candidate.
    pub picked: Option<String>,
    /// Regenerations, oldest first.
    pub regenerations: Vec<ManifestRegeneration>,
}

/// `.hoi4-imagegen/batches/<batch>.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    /// Always [`MANIFEST_SCHEMA`].
    pub schema: u32,
    /// Batch name.
    pub batch: String,
    /// When the file was written.
    pub updated: String,
    /// The assets.
    pub items: Vec<ManifestItem>,
}

/// What a review page asks for in `<batch>.picks.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickAction {
    /// Pick the candidate.
    Pick,
    /// Make the asset again.
    Regenerate,
}

/// One entry of the picks file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickEntry {
    /// `feature.asset`
    pub asset_id: String,
    /// The candidate. `null` is allowed for a regeneration: it then replaces the asset's newest candidate.
    #[serde(default)]
    pub candidate_id: Option<String>,
    /// `pick` or `regenerate`.
    pub action: PickAction,
    /// Required for `regenerate`.
    #[serde(default)]
    pub reason: Option<String>,
    /// Who decided.
    pub picker: String,
}

/// Longest brief the planner accepts.
const BRIEF_MAX: usize = 4000;
/// Length limits of a regeneration reason.
const REASON_MIN: usize = 3;
const REASON_MAX: usize = 1000;

/// A batch name: letters, digits, `_`, `-` and `.`, at most 64, not starting with a dot.
pub fn valid_batch_name(name: &str) -> EResult<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if ok {
        Ok(())
    } else {
        Err(EngineError::invalid("a batch name is 1 to 64 characters of letters, digits, _ - and ., and does not start with a dot"))
    }
}

fn manifest_path(batch: &str) -> String {
    format!("{BATCH_DIR}/{batch}.json")
}

fn picks_path(batch: &str) -> String {
    format!("{BATCH_DIR}/{batch}.picks.json")
}

/// Per-asset state while one pass reads the ledger.
#[derive(Default)]
struct AssetState {
    candidates: Vec<(CandidateRecord, String)>,
    processed: HashMap<String, (String, String)>,
    events: HashMap<String, Vec<Event>>,
    vanilla_sheet: Option<String>,
}

enum Event {
    Processed,
    Validated { pass: bool, codes: Vec<String> },
    Reviewed(Verdict),
    Installed,
}

fn status_and_findings(events: &[Event]) -> (CandidateStatus, Vec<String>) {
    let mut status = CandidateStatus::Generated;
    let mut findings = Vec::new();
    for e in events {
        match e {
            Event::Processed => status = CandidateStatus::Processed,
            Event::Validated { pass, codes } => {
                findings = codes.clone();
                status = match (*pass, status) {
                    (_, CandidateStatus::Installed) => CandidateStatus::Installed,
                    (true, CandidateStatus::Approved) => CandidateStatus::Approved,
                    (true, _) => CandidateStatus::Validated,
                    (false, _) => CandidateStatus::FailedValidation,
                };
            }
            Event::Reviewed(v) => {
                if status != CandidateStatus::Installed {
                    status = if *v == Verdict::Approved { CandidateStatus::Approved } else { CandidateStatus::Rejected };
                }
            }
            Event::Installed => status = CandidateStatus::Installed,
        }
    }
    (status, findings)
}

/// Build the manifest of one batch from the ledger. `None` when no asset joined it.
pub fn build_manifest(batch: &str, entries: &[Entry], now: &str) -> Option<Manifest> {
    let in_batch = |e: &Entry| e.data.get("batch").and_then(Value::as_str) == Some(batch);
    let mut order: Vec<String> = Vec::new();
    let mut heads: HashMap<String, (Family, [u32; 2], String)> = HashMap::new();
    for e in entries.iter().filter(|e| e.kind == kind::BATCH_ITEM && in_batch(e)) {
        let (Some(asset), Some(family), Some(canvas)) = (
            e.asset_id.clone(),
            e.data.get("family").and_then(|v| serde_json::from_value::<Family>(v.clone()).ok()),
            e.data.get("canvas").and_then(|v| serde_json::from_value::<[u32; 2]>(v.clone()).ok()),
        ) else {
            continue;
        };
        if !order.contains(&asset) {
            order.push(asset.clone());
        }
        let brief = e.data.get("brief").and_then(Value::as_str).unwrap_or_default().to_string();
        heads.insert(asset, (family, canvas, brief));
    }
    if order.is_empty() {
        return None;
    }
    let mut states: HashMap<String, AssetState> = order.iter().map(|a| (a.clone(), AssetState::default())).collect();
    let mut picked: HashMap<String, Option<String>> = HashMap::new();
    let mut regens: HashMap<String, Vec<ManifestRegeneration>> = HashMap::new();
    for e in entries {
        let Some(asset) = e.asset_id.as_deref() else { continue };
        let Some(st) = states.get_mut(asset) else { continue };
        let artifact = e.artifact_id.clone().unwrap_or_default();
        match e.kind.as_str() {
            kind::GENERATED | kind::EDITED | kind::IMPORTED => {
                if let Ok(rec) = serde_json::from_value::<CandidateRecord>(e.data.clone()) {
                    if !st.candidates.iter().any(|(c, _)| c.candidate_id == rec.candidate_id) {
                        st.candidates.push((rec, e.ts.clone()));
                    }
                }
            }
            kind::PROCESSED => {
                if let (Some(source), Some(path)) = (e.data.get("source_id").and_then(Value::as_str), e.data.get("path").and_then(Value::as_str)) {
                    st.processed.insert(source.to_string(), (artifact.clone(), path.to_string()));
                    st.events.entry(artifact).or_default().push(Event::Processed);
                }
            }
            kind::VALIDATED => {
                if let Ok(v) = serde_json::from_value::<ValidatedRecord>(e.data.clone()) {
                    let mut codes: Vec<String> = Vec::new();
                    for f in &v.findings {
                        if !codes.contains(&f.code) {
                            codes.push(f.code.clone());
                        }
                    }
                    st.events.entry(artifact).or_default().push(Event::Validated { pass: v.status == Status::Pass, codes });
                }
            }
            kind::REVIEWED => {
                if let Some(v) = e.data.get("verdict").and_then(|v| serde_json::from_value::<Verdict>(v.clone()).ok()) {
                    st.events.entry(artifact).or_default().push(Event::Reviewed(v));
                }
            }
            kind::INSTALLED => st.events.entry(artifact).or_default().push(Event::Installed),
            kind::PREVIEWED => {
                if let Some(p) = e.data.pointer("/vanilla_sheet/path").and_then(Value::as_str) {
                    st.vanilla_sheet = Some(p.to_string());
                }
            }
            kind::PICKED if in_batch(e) => {
                picked.insert(asset.to_string(), e.data.get("candidate_id").and_then(Value::as_str).map(str::to_string));
            }
            kind::REGENERATED if in_batch(e) => {
                let replaced = e.data.get("replaces").and_then(Value::as_str).unwrap_or_default().to_string();
                if picked.get(asset).and_then(|p| p.as_deref()) == Some(replaced.as_str()) {
                    picked.insert(asset.to_string(), None);
                }
                regens.entry(asset.to_string()).or_default().push(ManifestRegeneration {
                    replaced,
                    reason: e.data.get("reason").and_then(Value::as_str).unwrap_or_default().to_string(),
                    at: e.ts.clone(),
                });
            }
            _ => {}
        }
    }
    let mut items = Vec::new();
    for asset in order {
        let st = states.remove(&asset).unwrap_or_default();
        let (family, canvas, brief) = heads.remove(&asset).expect("every asset in the order has a head");
        let mut candidates = Vec::new();
        let mut vanilla: Vec<String> = Vec::new();
        for (rec, made_at) in &st.candidates {
            let (processed_id, png, events_of) = match st.processed.get(&rec.candidate_id) {
                Some((aid, path)) => (Some(aid.clone()), path.clone(), aid.clone()),
                None => (None, rec.path.clone(), rec.candidate_id.clone()),
            };
            let (status, findings) = status_and_findings(st.events.get(&events_of).map(Vec::as_slice).unwrap_or_default());
            candidates.push(ManifestCandidate {
                candidate_id: rec.candidate_id.clone(),
                processed_id,
                png,
                status,
                findings,
                made_at: made_at.clone(),
            });
            for r in rec.references.iter().filter(|r| r.origin.is_vanilla()) {
                if !vanilla.contains(&r.path) {
                    vanilla.push(r.path.clone());
                }
            }
        }
        if let Some(sheet) = st.vanilla_sheet {
            if !vanilla.contains(&sheet) {
                vanilla.push(sheet);
            }
        }
        let picked = picked.remove(&asset).flatten().filter(|p| candidates.iter().any(|c| &c.candidate_id == p));
        items.push(ManifestItem {
            asset_id: asset.clone(),
            family,
            canvas,
            brief,
            candidates,
            vanilla_references: vanilla,
            picked,
            regenerations: regens.remove(&asset).unwrap_or_default(),
        });
    }
    Some(Manifest { schema: MANIFEST_SCHEMA, batch: batch.to_string(), updated: now.to_string(), items })
}

impl Engine {
    /// Append a ledger event and bring the manifests of the batches its asset belongs to up to date. A manifest
    /// that cannot be written never fails the event: the ledger has it and the next event writes the file again.
    pub(crate) fn record(
        &self,
        kind: &str,
        asset_id: Option<&str>,
        artifact_id: Option<&str>,
        data: impl Serialize,
    ) -> imagegen_core::error::Result<Entry> {
        let entry = self.ledger.append(kind, asset_id, artifact_id, data)?;
        if let Some(asset) = asset_id {
            let _ = self.sync_batches_of(asset);
        }
        Ok(entry)
    }

    /// Rewrite the manifest of every batch the asset is in.
    fn sync_batches_of(&self, asset_id: &str) -> EResult<()> {
        if !self.fs.exists(BATCH_DIR) {
            return Ok(());
        }
        self.ledger.with_lock(|| -> EResult<()> {
            let entries = self.ledger.entries()?;
            let mut batches: Vec<String> = Vec::new();
            for e in entries.iter().filter(|e| e.kind == kind::BATCH_ITEM && e.asset_id.as_deref() == Some(asset_id)) {
                if let Some(b) = e.data.get("batch").and_then(Value::as_str) {
                    if !batches.iter().any(|x| x == b) {
                        batches.push(b.to_string());
                    }
                }
            }
            for b in batches {
                self.write_manifest(&b, &entries)?;
            }
            Ok(())
        })?
    }

    fn write_manifest(&self, batch: &str, entries: &[Entry]) -> EResult<Option<Manifest>> {
        let Some(m) = build_manifest(batch, entries, &self.now()) else { return Ok(None) };
        let mut body = serde_json::to_vec_pretty(&m).map_err(|e| EngineError::new("internal", e.to_string(), RetryClass::Terminal))?;
        body.push(b'\n');
        self.fs.replace(&manifest_path(batch), &body)?;
        Ok(Some(m))
    }

    /// Put the asset of a plan in a batch (once per plan) and write the manifest.
    pub(crate) fn batch_join(&self, batch: &str, plan: &Plan) -> EResult<()> {
        let brief: String = plan.request.brief.trim().chars().take(BRIEF_MAX).collect();
        self.join_item(batch, &plan.asset_id, plan.request.family, plan.canvas, &brief, Some(&plan.plan_id))
    }

    /// Put the asset of an existing artifact in a batch (an edit with `batch`).
    pub(crate) fn batch_join_artifact(&self, batch: &str, a: &Artifact, plan_id: Option<&str>) -> EResult<()> {
        let brief = plan_id.and_then(|id| self.load_plan(id).ok()).map(|p| p.request.brief.trim().to_string()).unwrap_or_default();
        self.join_item(batch, &a.asset_id, a.family, a.canvas, &brief, plan_id)
    }

    fn join_item(&self, batch: &str, asset_id: &str, family: Family, canvas: [u32; 2], brief: &str, plan_id: Option<&str>) -> EResult<()> {
        valid_batch_name(batch)?;
        self.fs.create_dir_all(BATCH_DIR)?;
        let entries = self.ledger.entries()?;
        let already = entries.iter().rev().find(|e| {
            e.kind == kind::BATCH_ITEM && e.asset_id.as_deref() == Some(asset_id) && e.data.get("batch").and_then(Value::as_str) == Some(batch)
        });
        if already.is_some_and(|e| e.data.get("plan_id").and_then(Value::as_str) == plan_id) {
            return Ok(());
        }
        self.record(
            kind::BATCH_ITEM,
            Some(asset_id),
            None,
            json!({"batch": batch, "asset_id": asset_id, "family": family, "canvas": canvas, "brief": brief, "plan_id": plan_id}),
        )?;
        Ok(())
    }

    /// The manifest of a batch from the ledger, or `not_found`.
    fn manifest_of(&self, batch: &str) -> EResult<Manifest> {
        valid_batch_name(batch)?;
        let entries = self.ledger.entries()?;
        build_manifest(batch, &entries, &self.now())
            .ok_or_else(|| EngineError::new("not_found", format!("no batch '{batch}': no asset was filed under it"), RetryClass::Terminal))
    }

    /// `hoi4.image_batch`: list the batches, read one, or apply the picks file of one.
    pub fn batch(&self, p: BatchParams) -> EResult<Value> {
        let Some(batch) = p.batch.as_deref() else {
            if p.apply_picks.unwrap_or(false) {
                return Err(EngineError::invalid("apply_picks needs a batch name"));
            }
            return self.list_batches();
        };
        valid_batch_name(batch)?;
        if p.apply_picks.unwrap_or(false) {
            return self.apply_picks(batch, p.approve_cost.unwrap_or(false), p.made_by.as_deref());
        }
        // read: write the manifest again so it matches the ledger exactly, then return it
        let m = self.ledger.with_lock(|| -> EResult<Manifest> {
            let entries = self.ledger.entries()?;
            self.fs.create_dir_all(BATCH_DIR)?;
            self.write_manifest(batch, &entries)?
                .ok_or_else(|| EngineError::new("not_found", format!("no batch '{batch}': no asset was filed under it"), RetryClass::Terminal))
        })??;
        Ok(json!({
            "manifest_path": manifest_path(batch),
            "picks_path": picks_path(batch),
            "picks_pending": self.fs.exists(&picks_path(batch)),
            "manifest": m,
        }))
    }

    fn list_batches(&self) -> EResult<Value> {
        let entries = self.ledger.entries()?;
        let mut names: Vec<String> = Vec::new();
        for e in entries.iter().filter(|e| e.kind == kind::BATCH_ITEM) {
            if let Some(b) = e.data.get("batch").and_then(Value::as_str) {
                if !names.iter().any(|n| n == b) {
                    names.push(b.to_string());
                }
            }
        }
        let now = self.now();
        let batches: Vec<Value> = names
            .iter()
            .filter_map(|n| build_manifest(n, &entries, &now))
            .map(|m| {
                let count = |s: CandidateStatus| m.items.iter().filter(|i| i.candidates.iter().any(|c| c.status == s)).count();
                json!({
                    "batch": m.batch,
                    "manifest_path": manifest_path(&m.batch),
                    "picks_pending": self.fs.exists(&picks_path(&m.batch)),
                    "assets": m.items.len(),
                    "picked": m.items.iter().filter(|i| i.picked.is_some()).count(),
                    "approved": count(CandidateStatus::Approved),
                    "installed": count(CandidateStatus::Installed),
                })
            })
            .collect();
        Ok(json!({"batches": batches}))
    }

    /// `hoi4.image_pick`
    pub fn pick(&self, p: PickParams) -> EResult<Value> {
        valid_batch_name(&p.batch)?;
        let picker = p.picker.trim().to_string();
        if picker.is_empty() || picker.chars().count() > 200 {
            return Err(EngineError::invalid("picker is the name of the person or agent who picked, 1 to 200 characters"));
        }
        let note = p.note.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
        if note.as_deref().is_some_and(|n| n.chars().count() > 1000) {
            return Err(EngineError::invalid("note is at most 1000 characters"));
        }
        let m = self.manifest_of(&p.batch)?;
        let item = m
            .items
            .iter()
            .find(|i| i.asset_id == p.asset_id)
            .ok_or_else(|| EngineError::new("not_found", format!("'{}' is not in batch '{}'", p.asset_id, p.batch), RetryClass::Terminal))?;
        let cid = ArtifactId::parse(&p.candidate_id)?.raw_id();
        let chosen = item.candidates.iter().find(|c| c.candidate_id == cid).ok_or_else(|| {
            EngineError::refused(
                "stale_pick",
                format!(
                    "{cid} is not a candidate of {} in batch '{}' (it has: {}). A regenerated candidate is a new id: read the batch again",
                    p.asset_id,
                    p.batch,
                    item.candidates.iter().map(|c| c.candidate_id.as_str()).collect::<Vec<_>>().join(", ")
                ),
                RetryClass::RefreshPreconditions,
            )
        })?;
        let not_picked: Vec<String> = item.candidates.iter().filter(|c| c.candidate_id != cid).map(|c| c.candidate_id.clone()).collect();
        self.record(
            kind::PICKED,
            Some(&p.asset_id),
            Some(&cid),
            json!({"batch": p.batch, "asset_id": p.asset_id, "candidate_id": cid, "picker": picker, "note": note, "not_picked": not_picked}),
        )?;
        let target = chosen.processed_id.clone().unwrap_or_else(|| cid.clone());
        let steps: Vec<(&str, String)> = match chosen.status {
            CandidateStatus::Generated => vec![
                ("hoi4.image_process", cid.clone()),
                ("hoi4.image_validate", "the processed artifact".into()),
                ("hoi4.image_preview", "the processed artifact".into()),
                ("hoi4.image_review", "the processed artifact, reviewer = picker or another named reviewer".into()),
            ],
            CandidateStatus::Processed => {
                vec![("hoi4.image_validate", target.clone()), ("hoi4.image_preview", target.clone()), ("hoi4.image_review", target.clone())]
            }
            CandidateStatus::Validated => vec![("hoi4.image_preview", target.clone()), ("hoi4.image_review", target.clone())],
            CandidateStatus::FailedValidation => {
                vec![("hoi4.image_regenerate", format!("{cid}, with the findings as the reason, or hoi4.image_edit to fix them"))]
            }
            CandidateStatus::Approved => vec![("hoi4.image_install", format!("{target} with the approval_id of its review"))],
            CandidateStatus::Rejected => vec![("hoi4.image_regenerate", format!("{cid}, with what the review found as the reason"))],
            CandidateStatus::Installed => vec![],
        };
        Ok(json!({
            "batch": p.batch,
            "asset_id": p.asset_id,
            "picked": cid,
            "not_picked": not_picked,
            "picker": picker,
            "status": chosen.status,
            "approved": false,
            "next_steps": steps.iter().map(|(t, w)| json!({"tool": t, "target": w})).collect::<Vec<_>>(),
            "next": "The pick is recorded and approves nothing. Run the steps in order. The review needs its own verdict, and the install gate still needs a passing validation and an approval of the exact file.",
        }))
    }

    /// `hoi4.image_regenerate`
    pub fn regenerate(&self, p: RegenerateParams) -> EResult<Value> {
        let reason = p.reason.trim().to_string();
        let len = reason.chars().count();
        if !(REASON_MIN..=REASON_MAX).contains(&len) {
            return Err(EngineError::refused(
                "regenerate_needs_reason",
                format!("a regeneration needs a reason of {REASON_MIN} to {REASON_MAX} characters: say what was wrong and what to do differently"),
                RetryClass::Terminal,
            ));
        }
        if let Some(by) = p.made_by.as_deref() {
            if by.trim().is_empty() || by.chars().count() > 200 {
                return Err(EngineError::invalid("made_by is a name of 1 to 200 characters"));
            }
        }
        let artifact = self.artifact(&p.candidate_id)?;
        let replaced = artifact.root_id.clone();
        // a repeated key returns what the first call made, without a second record
        let entries = self.ledger.entries()?;
        if let Some(done) = entries
            .iter()
            .find(|e| e.kind == kind::REGENERATED && e.data.get("idempotency_key").and_then(Value::as_str) == Some(p.idempotency_key.as_str()))
        {
            if done.data.get("replaces").and_then(Value::as_str) != Some(replaced.as_str()) {
                return Err(EngineError::refused(
                    "idempotency_key_reused",
                    "this key was used for the regeneration of another candidate. Use a new key",
                    RetryClass::Terminal,
                ));
            }
            return Ok(json!({"status": "already_regenerated", "replaced": replaced, "replacement": done.data.get("replacement"), "reason": reason}));
        }
        super::plan::require_maker(p.made_by.as_deref())?;
        let (plan_id, _) = self.root_plan(&replaced)?;
        let plan_id = plan_id.ok_or_else(|| {
            EngineError::refused(
                "no_plan_to_regenerate",
                format!("{replaced} has no plan (it was imported). Plan it with a group tool and generate it, or edit it with hoi4.image_edit"),
                RetryClass::Terminal,
            )
        })?;
        let old = self.load_plan(&plan_id)?;
        let mut req = old.request.clone();
        // whoever runs the regeneration makes the new candidate, whoever made the old one
        req.made_by = p.made_by.as_deref().map(|m| m.trim().to_string());
        let brief = format!("{}\n\nCorrection after {replaced}: {reason}", req.brief.trim());
        if brief.chars().count() > BRIEF_MAX {
            return Err(EngineError::invalid(format!(
                "the brief and the correction together are {} characters, above the {BRIEF_MAX} the planner takes. Shorten the reason",
                brief.chars().count()
            )));
        }
        req.brief = brief;
        req.variants = Some(1);
        let plan = self.plan(req)?;
        let generation = self.generate(GenerateParams {
            plan_id: plan.plan_id.clone(),
            idempotency_key: p.idempotency_key.clone(),
            approve_cost: p.approve_cost,
            batch: None,
        })?;
        let replacement = generation
            .pointer("/candidates/0/candidate_id")
            .and_then(Value::as_str)
            .ok_or_else(|| EngineError::new("internal", "the generation returned no candidate", RetryClass::Terminal))?
            .to_string();
        let batches: Vec<String> = {
            let mut v: Vec<String> = Vec::new();
            for e in self.ledger.entries()?.iter().filter(|e| e.kind == kind::BATCH_ITEM && e.asset_id.as_deref() == Some(artifact.asset_id.as_str()))
            {
                if let Some(b) = e.data.get("batch").and_then(Value::as_str) {
                    if !v.iter().any(|x| x == b) {
                        v.push(b.to_string());
                    }
                }
            }
            v
        };
        // one event per batch, so each manifest lists the regeneration; without a batch, one event
        let targets: Vec<Option<&str>> = if batches.is_empty() { vec![None] } else { batches.iter().map(|b| Some(b.as_str())).collect() };
        for b in targets {
            self.record(
                kind::REGENERATED,
                Some(&artifact.asset_id),
                Some(&replacement),
                json!({
                    "batch": b, "replaces": replaced, "replacement": replacement, "reason": reason,
                    "made_by": p.made_by, "idempotency_key": p.idempotency_key, "plan_id": plan.plan_id, "from_plan_id": plan_id,
                }),
            )?;
        }
        Ok(json!({
            "status": "regenerated",
            "replaced": replaced,
            "replacement": replacement,
            "reason": reason,
            "batches": batches,
            "plan_id": plan.plan_id,
            "generation": generation,
            "next": "Process the new candidate, then validate, preview, review and install. The replaced candidate stays in the ledger and on disk.",
        }))
    }

    /// Apply `<batch>.picks.json` once.
    fn apply_picks(&self, batch: &str, approve_cost: bool, made_by: Option<&str>) -> EResult<Value> {
        let rel = picks_path(batch);
        let bytes = self.fs.read(&rel, 4 * 1024 * 1024).map_err(|e| match e {
            imagegen_core::Error::NotFound(_) => EngineError::new(
                "no_picks_file",
                format!("there is no {rel}: the review page writes it, and it is renamed once it was applied"),
                RetryClass::Terminal,
            ),
            other => other.into(),
        })?;
        let entries: Vec<PickEntry> = serde_json::from_slice(&bytes)
            .map_err(|e| EngineError::invalid(format!("{rel} is not a list of picks ({{asset_id, candidate_id, action, reason?, picker}}): {e}")))?;
        let m = self.manifest_of(batch)?;
        // check every entry first: one stale entry refuses the file, and nothing is applied
        let mut problems: Vec<Value> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let mut why: Option<String> = None;
            match m.items.iter().find(|it| it.asset_id == e.asset_id) {
                None => why = Some(format!("{} is not in the batch", e.asset_id)),
                Some(item) => {
                    if let Some(c) = &e.candidate_id {
                        let raw = ArtifactId::parse(c).map(|a| a.raw_id()).unwrap_or_else(|_| c.clone());
                        if !item.candidates.iter().any(|x| x.candidate_id == raw) {
                            why = Some(format!(
                                "{c} is no longer a candidate of {} (the manifest has {})",
                                e.asset_id,
                                item.candidates.iter().map(|x| x.candidate_id.as_str()).collect::<Vec<_>>().join(", ")
                            ));
                        }
                    } else if e.action == PickAction::Pick {
                        why = Some("a pick names its candidate".into());
                    } else if item.candidates.is_empty() {
                        why = Some(format!("{} has no candidate to regenerate", e.asset_id));
                    }
                    if why.is_none() && e.action == PickAction::Regenerate && e.reason.as_deref().map(str::trim).is_none_or(str::is_empty) {
                        why = Some("a regeneration needs a reason".into());
                    }
                }
            }
            if e.picker.trim().is_empty() {
                why = Some("picker is empty".into());
            }
            if let Some(w) = why {
                problems.push(json!({"entry": i, "asset_id": e.asset_id, "candidate_id": e.candidate_id, "problem": w}));
            }
        }
        if !problems.is_empty() {
            return Err(EngineError::refused(
                "stale_pick",
                format!(
                    "{} of {} entries in {rel} do not match the batch any more, so none was applied. Read the batch again and make the picks again",
                    problems.len(),
                    entries.len()
                ),
                RetryClass::RefreshPreconditions,
            )
            .with_details(json!({"problems": problems})));
        }
        // before anything is applied or paid: whoever runs the regenerations is their maker
        if entries.iter().any(|e| e.action == PickAction::Regenerate) {
            super::plan::require_maker(made_by)?;
        }
        let seed = imagegen_core::hashing::sha256_hex(&bytes);
        let mut applied: Vec<Value> = Vec::new();
        let mut failed: Vec<Value> = Vec::new();
        let mut retry: Vec<&PickEntry> = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let result = match e.action {
                PickAction::Pick => self.pick(PickParams {
                    batch: batch.to_string(),
                    asset_id: e.asset_id.clone(),
                    candidate_id: e.candidate_id.clone().unwrap_or_default(),
                    picker: e.picker.clone(),
                    note: e.reason.clone(),
                }),
                PickAction::Regenerate => {
                    // a null candidate means the asset's newest one; the manifest is read again so earlier entries count
                    let target = match &e.candidate_id {
                        Some(c) => c.clone(),
                        None => self
                            .manifest_of(batch)?
                            .items
                            .iter()
                            .find(|it| it.asset_id == e.asset_id)
                            .and_then(|it| it.candidates.last().map(|c| c.candidate_id.clone()))
                            .unwrap_or_default(),
                    };
                    self.regenerate(RegenerateParams {
                        candidate_id: target,
                        reason: e.reason.clone().unwrap_or_default(),
                        idempotency_key: format!("picks-{}-{i}", &seed[..16]),
                        made_by: made_by.map(str::to_string),
                        approve_cost: Some(approve_cost),
                    })
                }
            };
            match result {
                Ok(v) => applied.push(json!({"entry": i, "action": e.action, "asset_id": e.asset_id, "result": v})),
                Err(err) => {
                    failed.push(json!({"entry": i, "action": e.action, "asset_id": e.asset_id, "error": err.to_json()["error"]}));
                    retry.push(e);
                }
            }
        }
        let stamp: String = self.now().chars().filter(char::is_ascii_digit).collect();
        let renamed = format!("{BATCH_DIR}/{batch}.picks.applied-{stamp}.json");
        std::fs::rename(self.fs.resolve(&rel)?, self.fs.resolve(&renamed)?).map_err(|e| imagegen_core::Error::io(&rel, e))?;
        Ok(json!({
            "batch": batch,
            "applied": applied,
            "failed": failed,
            "retry_entries": retry,
            "applied_file": renamed,
            "note": "The picks file is renamed, so it cannot be applied twice. An entry that failed (for example a provider error) is listed in retry_entries: write them to a new picks file to try again.",
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_names_are_plain_file_names() {
        for ok in ["gate_set", "round-2", "a.b", "X1"] {
            assert!(valid_batch_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".hidden", "a/b", "a\\b", "..", "a..b", "has space", &"x".repeat(65)] {
            assert!(valid_batch_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn status_follows_the_events_and_installed_is_final() {
        let v = |pass| Event::Validated { pass, codes: vec!["GFX-X".into()] };
        assert_eq!(status_and_findings(&[]).0, CandidateStatus::Generated);
        assert_eq!(status_and_findings(&[Event::Processed, v(true)]).0, CandidateStatus::Validated);
        assert_eq!(status_and_findings(&[Event::Processed, v(false)]).0, CandidateStatus::FailedValidation);
        assert_eq!(status_and_findings(&[Event::Processed, v(true), Event::Reviewed(Verdict::Approved)]).0, CandidateStatus::Approved);
        assert_eq!(
            status_and_findings(&[Event::Processed, v(true), Event::Reviewed(Verdict::Approved), v(false)]).0,
            CandidateStatus::FailedValidation
        );
        assert_eq!(status_and_findings(&[Event::Processed, v(true), Event::Reviewed(Verdict::ChangesRequested)]).0, CandidateStatus::Rejected);
        assert_eq!(
            status_and_findings(&[Event::Processed, v(true), Event::Reviewed(Verdict::Approved), Event::Installed, v(true)]).0,
            CandidateStatus::Installed
        );
    }
}
