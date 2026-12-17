//! `hoi4.image_install`: the only operation that writes game files.
//!
//! It refuses unless validation passed, a review approved, and every recorded hash still matches (the exact
//! file, its raw candidate and its plan). It never overwrites a file it did not install, writes all of an
//! asset's files or none, and leaves a provenance record next to the ledger.

use std::collections::HashMap;

use imagegen_core::error::RetryClass;
use imagegen_core::export::{self, FinalFile};
use imagegen_core::fsio::PendingWrite;
use imagegen_core::gate::{self, HashCheck};
use imagegen_core::hashing::sha256_hex;
use imagegen_core::pixels::{decode, DecodeLimits, Rgba};
use imagegen_core::plan::Plan;
use imagegen_core::profile::Profile;
use imagegen_core::records::{kind, CandidateRecord, InstalledFile, InstalledRecord, ReplacedFile, StripFrameRecord, StripRecord, ValidatedRecord};
use imagegen_core::sprite::{self, SpriteEntry};
use serde_json::{json, Value};

use crate::api::{InstallMode, InstallParams, OnExists, StripParams};

use super::{Artifact, EResult, Engine, EngineError};

impl Engine {
    /// One install at a time per project. An install reads and rewrites shared files (the feature's handoff note, a
    /// `.gfx` file, the division symbol numbers), so two installs that interleave lose one of the edits. The lock is
    /// an OS file lock on `.hoi4-imagegen/install.lock`, held until the install returns and released by the OS if the
    /// process dies, so it covers parallel MCP calls and separate processes alike.
    fn install_lock(&self) -> EResult<std::fs::File> {
        let failed = |e: std::io::Error| {
            EngineError::new("install_lock_failed", format!("cannot take the project's install lock: {e}"), RetryClass::SafeSameInputs)
        };
        let dir = self.fs.root().join(".hoi4-imagegen");
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("install.lock")).map_err(failed)?;
        file.lock().map_err(failed)?;
        Ok(file)
    }

    /// Install an approved artifact.
    pub fn install(&self, p: InstallParams) -> EResult<Value> {
        let _install_lock = self.install_lock()?;
        if let Some(strip) = &p.strip {
            return self.install_strip(&p, strip);
        }
        let entries = self.ledger.entries()?;
        let Gated { artifact, profile, sha, img, companion_imgs } = self.gate_artifact(&p.target, &p.approval_id, &entries)?;

        // ---- what will be written
        let mut files = export::final_files(&profile, artifact.canvas, &artifact.feature_slug, &artifact.asset)?;
        // an optional stage (a side's bad pair) is installed only when the processed record made it
        files.retain(|f| !export::is_optional_companion(artifact.family, f) || f.variant.as_ref().is_some_and(|k| companion_imgs.contains_key(k)));
        let mut encoded: Vec<(FinalFile, Vec<u8>)> = Vec::new();
        let mut written: Vec<InstalledFile> = Vec::new();
        for f in &files {
            let source = match f.variant.as_deref() {
                None | Some("normal") => &img,
                Some(key) => companion_imgs.get(key).ok_or_else(|| {
                    EngineError::refused(
                        "companion_missing",
                        format!(
                            "{} needs the {key} image of {}, and the processed record has none. Process the source candidate again",
                            f.rel, artifact.id
                        ),
                        RetryClass::RefreshPreconditions,
                    )
                })?,
            };
            let data = export::export_bytes(source, f, [source.width, source.height])?;
            let back = export::decode_exported(&data, f.container)?;
            if back.pixels_sha256() != source.pixels_sha256() {
                return Err(EngineError::new(
                    "export_round_trip_failed",
                    format!("{} did not decode to the same pixels it was made from; nothing was written", f.rel),
                    RetryClass::Terminal,
                ));
            }
            written.push(InstalledFile {
                path: f.rel.clone(),
                sha256: sha256_hex(&data),
                pixels_sha256: back.pixels_sha256(),
                container: f.container.ext().to_string(),
            });
            encoded.push((f.clone(), data));
        }

        // ---- existing files: only ones this tool installed, and only on request
        let rels: Vec<String> = encoded.iter().map(|(f, _)| f.rel.clone()).collect();
        let mut replaced = self.existing_files(&rels, &entries, p.on_exists)?;

        // ---- sprites
        // a division emblem is offered by number: the next one after vanilla's and every number already in use
        let template_number = if artifact.family == imagegen_core::family::Family::DivisionEmblem {
            Some(self.division_template_number(&artifact.asset_id, &entries)?)
        } else {
            None
        };
        let sprites = export::sprite_entries(&profile, &artifact.feature_slug, &artifact.asset, &files, template_number)?;
        let script = export::script_usage(&profile, artifact.canvas, &artifact.feature_slug, &artifact.asset, template_number)?;
        // the mod's own trace: a sprite name or texture the mod already uses for another family is refused (GFX-FAMILY-REUSE)
        let allowlist = self.audit_allowlist(None)?;
        let new_names: Vec<String> = sprites.as_ref().map(|(_, e)| e.iter().map(|x| x.name.clone()).collect()).unwrap_or_default();
        let new_textures: Vec<String> = files.iter().map(|f| f.rel.clone()).collect();
        let trace_guard =
            imagegen_core::audit::ensure_no_trace_reuse(self.fs.root(), allowlist.as_deref(), artifact.family, &new_names, &new_textures)?;
        // every file of the install goes into one batch: the images, and the `.gfx` text or the handoff note
        let mut batch: Vec<PendingWrite> = encoded
            .iter()
            .map(|(f, data)| PendingWrite { rel: f.rel.clone(), bytes: data.clone(), replace: replaced.iter().any(|r| r.path == f.rel) })
            .collect();
        let mut sprite_names = Vec::new();
        let mut gfx_file_out = None;
        if let Some((gfx_file, entries_)) = &sprites {
            sprite_names = entries_.iter().map(|e| e.name.clone()).collect();
            gfx_file_out = Some(gfx_file.clone());
            let mut notes = vec![format!("approved under {} (sha256 {})", p.approval_id, &sha[..12]), format!("In script: {script}")];
            if profile.differs_from_vanilla() {
                notes.push("the canvas differs from the vanilla-measured default; see hoi4.image_families".into());
            }
            let paths: Vec<String> = written.iter().map(|w| w.path.clone()).collect();
            self.add_sprite_writes(
                p.mode,
                gfx_file,
                entries_,
                &artifact.feature_slug,
                &artifact.asset_id,
                &paths,
                &notes,
                &mut batch,
                &mut replaced,
            )?;
        }
        // a family without a sprite (achievements, flags) is loaded by the game from its file name, so both modes
        // install the files alone

        // ---- write everything or nothing: temp files first, then all renames, undone together if anything fails
        let committed = self.fs.write_batch(&batch).map_err(|e| {
            EngineError::new("install_write_failed", format!("{e}. Nothing was left written by this call"), RetryClass::SafeSameInputs)
        })?;

        let record = InstalledRecord {
            target: artifact.id.clone(),
            family: artifact.family,
            mode: match p.mode {
                InstallMode::Handoff => "handoff".into(),
                InstallMode::Register => "register".into(),
            },
            files: written.clone(),
            sprites: sprite_names.clone(),
            gfx_file: gfx_file_out.clone(),
            replaced: replaced.clone(),
            approval_id: p.approval_id.clone(),
            division_template_number: template_number,
            script: Some(script.clone()),
            strip: None,
        };
        if let Err(e) = self.ledger.append(kind::INSTALLED, Some(&artifact.asset_id), Some(&artifact.id), &record) {
            committed.rollback();
            return Err(EngineError::from(e));
        }
        committed.finish();
        let record_path = self.write_asset_record(&artifact.asset_id, &artifact.family.to_string(), &record)?;

        let snippet = sprites.as_ref().map(|(_, e)| sprite::new_file(e));
        Ok(json!({
            "target": artifact.id,
            "final_files": written,
            "pixels_sha256": img.pixels_sha256(),
            "sprite": {"names": sprite_names, "gfx_file": gfx_file_out, "snippet": snippet, "mode": record.mode,
                       "caveats": sprites.as_ref().map(|(_, e)| e.iter().map(|x| x.caveat.clone()).filter(|c| !c.is_empty()).collect::<Vec<_>>()).unwrap_or_default()},
            "replaced": replaced,
            "script": script,
            "division_template_number": template_number,
            "reuse_trace": match &trace_guard {
                imagegen_core::audit::TraceGuard::Checked => json!("checked"),
                imagegen_core::audit::TraceGuard::Skipped(why) => json!(format!("skipped: {why}")),
            },
            "record_path": record_path,
            // an interface skin piece is written over vanilla's texture: these vanilla sprites now draw it
            "overrides": imagegen_core::reskin::piece(&artifact.asset)
                .filter(|_| artifact.family == imagegen_core::Family::InterfaceSkin)
                .map(|pc| json!({"texture": pc.texture, "sprites": pc.sprites, "frames": pc.frames, "border": pc.border})),
            "next": "Wire the art where the game uses it as the script field says (the handoff note has it and the snippet), then verify in game. In-game behaviour is user-operated evidence this tool cannot produce."
        }))
    }

    /// The division template symbol number for an emblem: the number an earlier install of the same asset recorded,
    /// otherwise one past the highest of vanilla's numbers (read from the installed game, or 1.19.5.0's 121 when the
    /// game is absent), every number the mod's `interface/` `.gfx` files register and every number recorded by
    /// earlier installs.
    fn division_template_number(&self, asset_id: &str, entries: &[imagegen_core::ledger::Entry]) -> EResult<u32> {
        use imagegen_core::lookup::{div_template_numbers, next_div_template_number, VANILLA_DIV_TEMPLATE_MAX};
        let mut taken: Vec<u32> = Vec::new();
        for e in entries.iter().filter(|e| e.kind == kind::INSTALLED) {
            if let Ok(rec) = serde_json::from_value::<InstalledRecord>(e.data.clone()) {
                if let Some(n) = rec.division_template_number {
                    if e.asset_id.as_deref() == Some(asset_id) {
                        return Ok(n);
                    }
                    taken.push(n);
                }
            }
        }
        // the mod's own registrations
        if let Ok(interface) = self.fs.resolve("interface") {
            let mut stack = vec![(interface, 0u32)];
            let mut budget = 4000u32;
            while let Some((dir, depth)) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for ent in rd.flatten() {
                    if budget == 0 {
                        break;
                    }
                    budget -= 1;
                    let path = ent.path();
                    let Ok(ft) = ent.file_type() else { continue };
                    if ft.is_dir() && depth < 6 {
                        stack.push((path, depth + 1));
                    } else if ft.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("gfx")) {
                        if let Ok(bytes) = std::fs::read(&path) {
                            taken.extend(div_template_numbers(&String::from_utf8_lossy(&bytes)));
                        }
                    }
                }
            }
        }
        let vanilla = self
            .game_dir()
            .and_then(|g| std::fs::read(g.join("interface/subuniticons.gfx")).ok())
            .map(|b| div_template_numbers(&String::from_utf8_lossy(&b)))
            .and_then(|v| v.into_iter().max())
            .unwrap_or(VANILLA_DIV_TEMPLATE_MAX);
        Ok(next_div_template_number(vanilla, taken))
    }

    /// The per-asset provenance record, a readable view of the ledger entries for the asset.
    fn write_asset_record(&self, asset_id: &str, family: &str, installed: &InstalledRecord) -> EResult<String> {
        let rel = format!(".hoi4-imagegen/records/{asset_id}.json");
        let entries = self.ledger.for_asset(asset_id)?;
        let body = json!({
            "schema": 1,
            "asset_id": asset_id,
            "family": family,
            "generated_at": self.now(),
            "last_install": installed,
            "ledger_entries": entries,
            "note": "A view of .hoi4-imagegen/ledger.jsonl for this asset; the ledger is the source of truth and carries the hash chain."
        });
        let mut bytes = serde_json::to_vec_pretty(&body).map_err(|e| EngineError::new("internal", e.to_string(), RetryClass::Terminal))?;
        bytes.push(b'\n');
        self.fs.replace(&rel, &bytes)?;
        Ok(rel)
    }
}

#[allow(dead_code)]
fn _value(_: Value) {}

/// An artifact that passed the install gate, with its decoded images.
struct Gated {
    artifact: Artifact,
    profile: Profile,
    sha: String,
    /// The processed art.
    img: Rgba,
    /// The processed record's companion images by key (achievement states, flag sizes, the medal's half size).
    companion_imgs: HashMap<String, Rgba>,
}

impl Engine {
    /// The install gate for one artifact: validation, an approving review of this exact file, every hash along the
    /// lineage, and the cross-family reuse guard. A single install and every frame of a strip use it unchanged.
    fn gate_artifact(&self, target: &str, approval_id: &str, entries: &[imagegen_core::ledger::Entry]) -> EResult<Gated> {
        let artifact = self.artifact(target)?;
        if artifact.family == imagegen_core::Family::ModelReference {
            return Err(EngineError::refused(
                "install_not_game_art",
                format!(
                    "{} is a model reference, the input picture of a 3D tool, not game art: nothing is installed into the mod. Use the PNG at {}",
                    artifact.id, artifact.path
                ),
                RetryClass::Terminal,
            ));
        }
        let profile = self.profile_of(&artifact)?;
        let (bytes, sha) = self.read_artifact(&artifact)?;

        // ---- the gate: validation, review, and every hash along the lineage
        let mut checks: Vec<HashCheck> = Vec::new();
        let current_profile_hash = self.profile_ref(&profile).hash;
        if let Some(v) = entries
            .iter()
            .filter(|e| e.kind == kind::VALIDATED && e.artifact_id.as_deref() == Some(artifact.id.as_str()))
            .filter_map(|e| serde_json::from_value::<ValidatedRecord>(e.data.clone()).ok())
            .next_back()
        {
            checks.push(HashCheck {
                what: "profile the validation used".into(),
                code: "install_gate_validation_stale".into(),
                recorded: v.profile.hash,
                found: Some(current_profile_hash),
            });
        }
        let root: Option<CandidateRecord> = entries
            .iter()
            .filter(|e| matches!(e.kind.as_str(), kind::GENERATED | kind::EDITED | kind::IMPORTED))
            .find(|e| e.artifact_id.as_deref() == Some(artifact.root_id.as_str()))
            .and_then(|e| serde_json::from_value(e.data.clone()).ok());
        if let Some(root) = &root {
            checks.push(HashCheck {
                what: format!("raw candidate {}", root.candidate_id),
                code: "install_gate_hash_changed".into(),
                recorded: root.sha256.clone(),
                found: self.fs.read(&root.path, 64 * 1024 * 1024).ok().map(|b| sha256_hex(&b)),
            });
            if let (Some(plan_id), Some(plan_hash)) = (&root.plan_id, &root.plan_hash) {
                let found = self
                    .fs
                    .read(&imagegen_core::plan::plan_path(plan_id), 4 * 1024 * 1024)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Plan>(&b).ok())
                    .map(|pl| pl.compute_hash());
                checks.push(HashCheck {
                    what: format!("plan {plan_id}"),
                    code: "install_gate_plan_changed".into(),
                    recorded: plan_hash.clone(),
                    found,
                });
            }
        }
        let report = gate::evaluate(entries, &artifact.id, &sha, approval_id, &checks, &self.gate_expect(&profile));
        if !report.passed {
            let details = json!({"failures": report.failures});
            let first = report.failures[0].code.clone();
            let all: Vec<String> = report.failures.iter().map(|f| format!("{}: {}", f.code, f.message)).collect();
            let mut err = EngineError::refused(&first, format!("install is refused. {}", all.join(" | ")), RetryClass::RefreshPreconditions);
            err.details = Some(details);
            return Err(err);
        }

        let (img, _) = decode(&bytes, Some(&artifact.path), DecodeLimits::default())?;
        imagegen_core::reuse::ensure_no_cross_family_reuse(
            &self.fs,
            &self.profiles,
            artifact.family,
            &imagegen_core::reuse::pixel_hash(&img),
            &artifact.id,
        )?;
        // the images each final file is made from: the main art, and the companions (achievement states, flag sizes)
        let mut companion_imgs: HashMap<String, Rgba> = HashMap::new();
        for (c, data) in self.read_companions(&artifact)? {
            let (ci, _) = decode(&data, Some(&c.path), DecodeLimits::default())?;
            companion_imgs.insert(c.key.clone(), ci);
        }
        Ok(Gated { artifact, profile, sha, img, companion_imgs })
    }

    /// Existing files: only ones this tool installed, and only on request. Returns the files that will be replaced.
    fn existing_files(&self, rels: &[String], entries: &[imagegen_core::ledger::Entry], on_exists: OnExists) -> EResult<Vec<ReplacedFile>> {
        let mut owned: HashMap<String, String> = HashMap::new();
        for e in entries.iter().filter(|e| e.kind == kind::INSTALLED) {
            if let Ok(rec) = serde_json::from_value::<InstalledRecord>(e.data.clone()) {
                for f in rec.files {
                    owned.insert(f.path, f.sha256);
                }
            }
        }
        let mut replaced: Vec<ReplacedFile> = Vec::new();
        let mut conflicts = Vec::new();
        for rel in rels {
            if !self.fs.exists(rel) {
                continue;
            }
            let current = sha256_hex(&self.fs.read(rel, 64 * 1024 * 1024)?);
            match on_exists {
                OnExists::Fail => conflicts.push(rel.clone()),
                OnExists::Replace => {
                    if owned.get(rel) == Some(&current) {
                        replaced.push(ReplacedFile { path: rel.clone(), previous_sha256: current });
                    } else {
                        return Err(EngineError::refused(
                            "final_path_not_owned",
                            format!("{rel} exists and was not installed by this tool (or was edited since). It is never replaced; choose another asset name or move the file yourself"),
                            RetryClass::Terminal,
                        ));
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            return Err(EngineError::new(
                "final_path_exists",
                format!(
                    "these files already exist: {}. Choose another asset name, or pass on_exists = replace for files this tool installed earlier",
                    conflicts.join(", ")
                ),
                RetryClass::RefreshPreconditions,
            ));
        }
        Ok(replaced)
    }

    /// Add the sprite writes to the install batch: the entries inserted into the `.gfx` file (register), or the
    /// block appended to the feature's handoff note.
    #[allow(clippy::too_many_arguments)]
    fn add_sprite_writes(
        &self,
        mode: InstallMode,
        gfx_file: &str,
        sprite_entries: &[SpriteEntry],
        feature_slug: &str,
        handoff_label: &str,
        installed_paths: &[String],
        notes: &[String],
        batch: &mut Vec<PendingWrite>,
        replaced: &mut Vec<ReplacedFile>,
    ) -> EResult<()> {
        if mode == InstallMode::Register {
            // the file is edited as bytes with the lossless parser: UTF-8, UTF-8 with a BOM and Windows-1252 all keep their encoding
            let existing = if self.fs.exists(gfx_file) { Some(self.fs.read(gfx_file, 8 * 1024 * 1024)?) } else { None };
            let new_bytes = sprite::register_bytes(existing.as_deref(), sprite_entries)?;
            if let Some(prev) = &existing {
                replaced.push(ReplacedFile { path: gfx_file.to_string(), previous_sha256: sha256_hex(prev) });
            }
            batch.push(PendingWrite { rel: gfx_file.to_string(), bytes: new_bytes, replace: existing.is_some() });
        } else {
            let handoff = format!("docs/assets/{feature_slug}/gfx_handoff.md");
            let block = sprite::handoff_block(handoff_label, installed_paths, gfx_file, sprite_entries, notes);
            let handoff_exists = self.fs.exists(&handoff);
            let existing = if handoff_exists {
                String::from_utf8_lossy(&self.fs.read(&handoff, 4 * 1024 * 1024)?).to_string()
            } else {
                String::from("# GFX handoff\n\nSprite definitions for the main agent to add. Asset workers do not edit .gfx files.\n\n")
            };
            batch.push(PendingWrite { rel: handoff, bytes: format!("{existing}{block}").into_bytes(), replace: handoff_exists });
        }
        Ok(())
    }
}

impl Engine {
    /// Install a medal frame strip: the target is frame 1, the members follow. Every frame passes the gate of a
    /// single install, none may touch its frame's side edges, and the two strips and their sprites are written
    /// all or nothing.
    fn install_strip(&self, p: &InstallParams, strip: &StripParams) -> EResult<Value> {
        let frames_total = 1 + strip.members.len() as u32;
        if !export::MEDAL_STRIP_FRAMES.contains(&frames_total) {
            return Err(EngineError::refused(
                "strip_frame_count",
                format!(
                    "a medal strip has {} to {} frames, the range of vanilla's strips, and this one has {frames_total} (the target is frame 1 and members are the rest)",
                    export::MEDAL_STRIP_FRAMES.start(),
                    export::MEDAL_STRIP_FRAMES.end()
                ),
                RetryClass::Terminal,
            ));
        }
        // the frames in order: (target, approval)
        let mut order: Vec<(&str, &str)> = vec![(p.target.as_str(), p.approval_id.as_str())];
        order.extend(strip.members.iter().map(|m| (m.target.as_str(), m.approval_id.as_str())));
        // cheap refusals before any gate: the family, the shared feature and a target used twice
        let mut slug: Option<String> = None;
        for (i, (target, _)) in order.iter().enumerate() {
            let a = self.artifact(target)?;
            if a.family != imagegen_core::Family::Medal {
                return Err(EngineError::refused(
                    "strip_family_not_medal",
                    format!("frame strips are made for the medal family only, and {target} (frame {}) is {}", i + 1, a.family),
                    RetryClass::Terminal,
                ));
            }
            match &slug {
                None => slug = Some(a.feature_slug.clone()),
                Some(s) if *s != a.feature_slug => {
                    return Err(EngineError::refused(
                        "strip_mixed_features",
                        format!(
                            "every frame of a strip belongs to one feature: frame 1 is in {s} and {target} (frame {}) is in {}",
                            i + 1,
                            a.feature_slug
                        ),
                        RetryClass::Terminal,
                    ))
                }
                _ => {}
            }
            if order[..i].iter().any(|(t, _)| t == target) {
                return Err(EngineError::refused(
                    "strip_duplicate_frame",
                    format!("{target} is named twice in the strip (frame {}). Every frame is a different approved medal", i + 1),
                    RetryClass::Terminal,
                ));
            }
        }
        let feature_slug = slug.unwrap_or_default();
        let entries = self.ledger.entries()?;
        let name = strip.name.as_str();

        // ---- every frame passes the gate of a single install, then its own edges are checked
        let mut gated: Vec<Gated> = Vec::new();
        for (i, (target, approval)) in order.iter().enumerate() {
            let g = self.gate_artifact(target, approval, &entries).map_err(|mut e| {
                e.message = format!("frame {} ({target}): {}", i + 1, e.message);
                e
            })?;
            let small = g.companion_imgs.get("small");
            let [lw, lh] = g.artifact.canvas;
            let small_ok = small.is_some_and(|s| (s.width, s.height) == (lw / 2, lh / 2));
            if (g.img.width, g.img.height) != (lw, lh) || !small_ok {
                return Err(EngineError::refused(
                    "companion_missing",
                    format!(
                        "frame {} ({target}) needs its {lw}x{lh} art and its half-size {}x{} companion. Process the source candidate again",
                        i + 1,
                        lw / 2,
                        lh / 2
                    ),
                    RetryClass::RefreshPreconditions,
                ));
            }
            let crossing = [("large", Some(&g.img)), ("small", small)]
                .into_iter()
                .find_map(|(which, img)| img.filter(|im| imagegen_core::recipes::strip::touches_side_edges(im)).map(|_| which));
            if let Some(which) = crossing {
                return Err(EngineError::refused(
                    "GFX-STRIP-BLEED",
                    format!(
                        "frame {} ({target}): the {which} art touches the left or right edge of its frame, so in a strip it would spill into the next frame. Fit the medal inside its frame and process it again",
                        i + 1
                    ),
                    RetryClass::Terminal,
                ));
            }
            gated.push(g);
        }
        let profile = gated[0].profile.clone();
        let main_artifact = gated[0].artifact.clone();

        // ---- the two strips, frames left to right in the order given
        let files = export::medal_strip_files(&profile, &feature_slug, name, frames_total)?;
        let large_frames: Vec<Rgba> = gated.iter().map(|g| g.img.clone()).collect();
        let small_frames: Vec<Rgba> = gated.iter().filter_map(|g| g.companion_imgs.get("small").cloned()).collect();
        let large_strip = imagegen_core::recipes::strip::build_strip(&large_frames, (main_artifact.canvas[0], main_artifact.canvas[1]))?;
        let small_strip = imagegen_core::recipes::strip::build_strip(&small_frames, (main_artifact.canvas[0] / 2, main_artifact.canvas[1] / 2))?;
        let mut encoded: Vec<(FinalFile, Vec<u8>)> = Vec::new();
        let mut written: Vec<InstalledFile> = Vec::new();
        for f in &files {
            let source = if f.variant.is_none() { &large_strip } else { &small_strip };
            let data = export::export_bytes(source, f, [source.width, source.height])?;
            let back = export::decode_exported(&data, f.container)?;
            if back.pixels_sha256() != source.pixels_sha256() {
                return Err(EngineError::new(
                    "export_round_trip_failed",
                    format!("{} did not decode to the same pixels it was made from; nothing was written", f.rel),
                    RetryClass::Terminal,
                ));
            }
            written.push(InstalledFile {
                path: f.rel.clone(),
                sha256: sha256_hex(&data),
                pixels_sha256: back.pixels_sha256(),
                container: f.container.ext().to_string(),
            });
            encoded.push((f.clone(), data));
        }
        let rels: Vec<String> = encoded.iter().map(|(f, _)| f.rel.clone()).collect();
        let mut replaced = self.existing_files(&rels, &entries, p.on_exists)?;

        // ---- sprites
        let (gfx_file, sprites) = export::medal_strip_sprites(&profile, &feature_slug, name, &files, frames_total)?;
        for e in entries.iter().filter(|e| e.kind == kind::INSTALLED) {
            if let Ok(rec) = serde_json::from_value::<InstalledRecord>(e.data.clone()) {
                let same_strip = rec.strip.as_ref().is_some_and(|s| s.name == name);
                if !same_strip && sprites.iter().any(|s| rec.sprites.contains(&s.name)) {
                    return Err(EngineError::refused(
                        "strip_sprite_name_taken",
                        format!("an earlier install already registered {}. Choose another strip name", rec.sprites.join(", ")),
                        RetryClass::Terminal,
                    ));
                }
            }
        }
        let script = format!("unit medal: icon = GFX_medal_icon_{name} with frame = k, where k is the frame number of the medal (1 to {frames_total}); the game also loads GFX_medal_icon_{name}_large");
        let allowlist = self.audit_allowlist(None)?;
        let new_names: Vec<String> = sprites.iter().map(|s| s.name.clone()).collect();
        let trace_guard = imagegen_core::audit::ensure_no_trace_reuse(self.fs.root(), allowlist.as_deref(), main_artifact.family, &new_names, &rels)?;
        let mut batch: Vec<PendingWrite> = encoded
            .iter()
            .map(|(f, data)| PendingWrite { rel: f.rel.clone(), bytes: data.clone(), replace: replaced.iter().any(|r| r.path == f.rel) })
            .collect();
        let frame_notes: Vec<String> = order.iter().enumerate().map(|(i, (t, a))| format!("frame = {} is {t} (approved under {a})", i + 1)).collect();
        let mut notes = vec![format!("In script: {script}")];
        notes.extend(frame_notes);
        let paths: Vec<String> = written.iter().map(|w| w.path.clone()).collect();
        let label = format!("{feature_slug}.{name} (medal strip, {frames_total} frames)");
        self.add_sprite_writes(p.mode, &gfx_file, &sprites, &feature_slug, &label, &paths, &notes, &mut batch, &mut replaced)?;
        let committed = self.fs.write_batch(&batch).map_err(|e| {
            EngineError::new("install_write_failed", format!("{e}. Nothing was left written by this call"), RetryClass::SafeSameInputs)
        })?;

        let frames: Vec<StripFrameRecord> = order
            .iter()
            .enumerate()
            .map(|(i, (t, a))| StripFrameRecord { frame: i as u32 + 1, target: t.to_string(), approval_id: a.to_string() })
            .collect();
        let record = InstalledRecord {
            target: main_artifact.id.clone(),
            family: main_artifact.family,
            mode: match p.mode {
                InstallMode::Handoff => "handoff".into(),
                InstallMode::Register => "register".into(),
            },
            files: written.clone(),
            sprites: new_names.clone(),
            gfx_file: Some(gfx_file.clone()),
            replaced: replaced.clone(),
            approval_id: p.approval_id.clone(),
            division_template_number: None,
            script: Some(script.clone()),
            strip: Some(StripRecord { name: name.to_string(), frames: frames.clone() }),
        };
        if let Err(e) = self.ledger.append(kind::INSTALLED, Some(&main_artifact.asset_id), Some(&main_artifact.id), &record) {
            committed.rollback();
            return Err(EngineError::from(e));
        }
        committed.finish();
        let record_path = self.write_asset_record(&main_artifact.asset_id, &main_artifact.family.to_string(), &record)?;
        Ok(json!({
            "target": main_artifact.id,
            "strip": {"name": name, "frames": frames},
            "final_files": written,
            "sprite": {"names": new_names, "gfx_file": gfx_file, "snippet": sprite::new_file(&sprites), "mode": record.mode, "caveats": Vec::<String>::new()},
            "replaced": replaced,
            "script": script,
            "reuse_trace": match &trace_guard {
                imagegen_core::audit::TraceGuard::Checked => json!("checked"),
                imagegen_core::audit::TraceGuard::Skipped(why) => json!(format!("skipped: {why}")),
            },
            "record_path": record_path,
            "next": format!("In common/unit_medals set icon = GFX_medal_icon_{name} and frame = k for the medal in frame k (1 to {frames_total}, in the order given). The two sprites are registered with noOfFrames = {frames_total}. In-game behaviour is user-operated evidence this tool cannot produce.")
        }))
    }
}
