//! `hoi4.image_reskin`: the game's window skin, planned (and optionally generated) as one coherent set.
//!
//! See `imagegen_core::reskin` for the pieces. Every piece is an `interface_skin` asset named by its piece id, so it
//! is made at vanilla's exact size and frame count and installs over vanilla's own texture path: every vanilla sprite
//! that draws the texture shows the mod's art. Every piece gets the same style brief, style anchors, style pack,
//! provider, model and quality. With `check`, the made pieces are checked as a set: each 9-slice piece against
//! vanilla's border, and every piece against the set's palette.

use imagegen_core::error::RetryClass;
use imagegen_core::export;
use imagegen_core::family::Family;
use imagegen_core::pixels::{decode, DecodeLimits};
use imagegen_core::reskin::{self, SkinPiece};
use serde_json::{json, Value};

use crate::api::{GenerateParams, ReskinParams};

use super::{EResult, Engine, EngineError};

/// The brief of one piece: the shared style first, then what the piece is.
fn piece_brief(style: &str, p: &SkinPiece) -> String {
    let mut b = format!(
        "{} This piece is `{}`, the {} the game draws as {}, {}x{} pixels.",
        style.trim(),
        p.id,
        match p.role {
            reskin::PieceRole::Window => "window frame tile",
            reskin::PieceRole::Tooltip => "tooltip background tile",
            reskin::PieceRole::Button => "button",
            reskin::PieceRole::Tab => "tab button",
            reskin::PieceRole::Scrollbar => "scrollbar part",
        },
        p.sprites.join(", "),
        p.frame[0],
        p.frame[1]
    );
    if p.id.starts_with("scroll_") && p.frame == [16, 16] && p.id != "scroll_drager" {
        b.push_str(" The four scroll arrows are one design turned four ways.");
    }
    b
}

impl Engine {
    /// List, plan, generate or check the reskin set.
    pub fn reskin(&self, p: ReskinParams) -> EResult<Value> {
        if let Some(b) = p.batch.as_deref() {
            super::batch::valid_batch_name(b)?;
        }
        if let Some(ids) = &p.check {
            return self.reskin_check(ids, &p);
        }
        let Some(style) = p.style_brief.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(json!({
                "pieces": reskin::PIECES,
                "not_covered": reskin::NOT_COVERED.iter().map(|(t, why)| json!({"texture": t, "why": why})).collect::<Vec<_>>(),
                "next": "Pass a style_brief (one or two sentences on materials, palette and line weight) to plan the set. Make one piece first (tiled_window is a good anchor), approve it, and pass it in references as a style_anchor when you plan the rest.",
            }));
        };
        let feature_slug = p.feature_slug.clone().unwrap_or_else(|| "reskin".to_string());
        imagegen_core::naming::validate_snake("feature slug", &feature_slug)?;
        let generate = p.generate.unwrap_or(false);
        let key = p.idempotency_key.clone().unwrap_or_default();
        if generate && key.is_empty() {
            return Err(EngineError::invalid("generate needs an idempotency_key; each piece uses <idempotency_key>-<piece>"));
        }
        if generate {
            super::plan::require_maker(p.made_by.as_deref())?;
        }
        let chosen: Vec<&'static SkinPiece> = match &p.pieces {
            None => reskin::PIECES.iter().collect(),
            Some(ids) if ids.is_empty() => return Err(EngineError::invalid("pieces is empty; omit it to plan every piece")),
            Some(ids) => ids
                .iter()
                .map(|id| {
                    reskin::piece(id)
                        .ok_or_else(|| EngineError::invalid(format!("'{id}' is not a reskin piece. Pieces: {}", reskin::piece_ids().join(", "))))
                })
                .collect::<EResult<_>>()?,
        };
        let anchors: Value = match &p.references {
            Some(r) if !r.is_empty() => json!(r),
            _ => json!([]),
        };
        let base = self.family_profile(Family::InterfaceSkin)?.clone();
        let mut rows = Vec::new();
        let (mut total_usd, mut made, mut failed) = (0f64, 0usize, 0usize);
        for piece in &chosen {
            let profile = reskin::piece_profile(base.clone(), piece.id)?;
            let files = export::final_files(&profile, profile.canvas, &feature_slug, piece.id)?;
            let mut row = json!({
                "piece": piece.id,
                "role": piece.role,
                "installs_at": files.first().map(|f| f.rel.clone()),
                "strip": piece.strip(),
                "frame": piece.frame,
                "frames": piece.frames,
                "states": piece.state_names,
                "border": piece.border,
                "overrides_sprites": piece.sprites,
            });
            let mut req = json!({
                "family": "interface_skin",
                "feature_slug": feature_slug,
                "asset": piece.id,
                "brief": piece_brief(style, piece),
                "references": anchors,
            });
            let made_by = p.made_by.as_ref().map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
            for (k, v) in
                [("provider", &p.provider), ("model", &p.model), ("quality", &p.quality), ("style_pack", &p.style_pack), ("made_by", &made_by)]
            {
                if let Some(v) = v {
                    req[k] = json!(v);
                }
            }
            let plan = match serde_json::from_value(req).map_err(|e| EngineError::invalid(e.to_string())).and_then(|r| self.plan(r)) {
                Ok(plan) => plan,
                Err(e) => {
                    failed += 1;
                    row["error"] = json!({"code": e.code, "message": e.message});
                    rows.push(row);
                    continue;
                }
            };
            total_usd += plan.estimate.usd;
            row["plan_id"] = json!(plan.plan_id);
            row["estimate_usd"] = json!(plan.estimate.usd);
            if generate {
                let g = GenerateParams {
                    plan_id: plan.plan_id.clone(),
                    idempotency_key: format!("{key}-{}", piece.id),
                    approve_cost: p.approve_cost,
                    batch: p.batch.clone(),
                };
                match self.generate(g) {
                    Ok(v) => {
                        made += 1;
                        row["generated"] = v.get("candidates").cloned().unwrap_or(v);
                    }
                    Err(e) => {
                        failed += 1;
                        row["error"] = json!({"code": e.code, "message": e.message});
                    }
                }
            }
            rows.push(row);
        }
        Ok(json!({
            "feature_slug": feature_slug,
            "style": {"style_brief": style, "references": anchors, "style_pack": p.style_pack, "provider": p.provider, "model": p.model, "quality": p.quality},
            "planned": rows.iter().filter(|r| r.get("plan_id").is_some()).count(),
            "generated": made,
            "failed": failed,
            "estimate_usd": (total_usd * 10000.0).round() / 10000.0,
            "pieces": rows,
            "not_covered": reskin::NOT_COVERED.iter().map(|(t, why)| json!({"texture": t, "why": why})).collect::<Vec<_>>(),
            "next": if generate {
                "Process each candidate (the piece's frame size and states are made for you), then run hoi4.image_reskin with check: [the processed ids] to see the 9-slice and palette verdicts of the set. Validate, preview, review and install each piece as usual: install writes it over vanilla's texture path, so no .gfx edit is needed."
            } else {
                "The plans are free. For one shared look, generate one piece first (tiled_window), approve it, and pass it in references as a style_anchor when you run the set with generate: true and an idempotency_key."
            },
        }))
    }

    /// Check made pieces as one set: each 9-slice piece against vanilla's border, and every piece's palette against
    /// the anchor's (or the set's median).
    fn reskin_check(&self, ids: &[String], p: &ReskinParams) -> EResult<Value> {
        if ids.is_empty() || ids.len() > 200 {
            return Err(EngineError::invalid("check takes 1 to 200 processed interface_skin artifact ids"));
        }
        let mut rows = Vec::new();
        let mut sigs: Vec<(usize, [f64; 3])> = Vec::new();
        for id in ids {
            let a = self.artifact(id)?;
            if a.family != Family::InterfaceSkin {
                return Err(EngineError::refused(
                    "GFX-FAMILY-MISMATCH",
                    format!("{id} is a {}, not an interface_skin piece", a.family),
                    RetryClass::Terminal,
                ));
            }
            let (bytes, _) = self.read_artifact(&a)?;
            let (img, _) = decode(&bytes, Some(&a.path), DecodeLimits::default())?;
            let piece = reskin::piece(&a.asset);
            let size_ok = piece.is_some_and(|pc| [img.width, img.height] == pc.strip());
            let findings = reskin::piece_findings(&a.asset, &img);
            let nine = piece.and_then(|pc| pc.border).map(|b| {
                let first = if a.processed && piece.is_some_and(|pc| pc.frames > 1) {
                    img.split_frames(piece.map_or(1, |pc| pc.frames)).ok().and_then(|f| f.into_iter().next()).unwrap_or_else(|| img.clone())
                } else {
                    img.clone()
                };
                reskin::nine_slice(&first, b)
            });
            if let Some(s) = reskin::palette_of(&img) {
                sigs.push((rows.len(), s));
            }
            rows.push(json!({
                "target": id,
                "piece": a.asset,
                "processed": a.processed,
                "size": [img.width, img.height],
                "vanilla_size": piece.map(|pc| pc.strip()),
                "size_ok": size_ok,
                "nine_slice": nine,
                "findings": findings,
            }));
        }
        // the anchor's palette when one is given and readable, else the median of the pieces
        let anchor = p
            .references
            .as_ref()
            .and_then(|r| r.iter().find(|x| x.role == imagegen_core::refs::RefRole::StyleAnchor).or_else(|| r.first()))
            .and_then(|r| self.fs.read(&r.path, 64 * 1024 * 1024).ok().map(|b| (r.path.clone(), b)))
            .and_then(|(path, b)| {
                decode(&b, Some(&path), DecodeLimits::default()).ok().and_then(|(img, _)| reskin::palette_of(&img)).map(|s| (path, s))
            });
        let (palette_from, reference) = match &anchor {
            Some((path, s)) => (json!({"anchor": path}), Some(*s)),
            None => (json!("median of the pieces"), reskin::median_palette(&sigs.iter().map(|(_, s)| *s).collect::<Vec<_>>())),
        };
        let mut far = Vec::new();
        if let Some(r) = reference {
            for (i, s) in &sigs {
                let d = reskin::palette_distance(*s, r);
                rows[*i]["palette_distance"] = json!((d * 10.0).round() / 10.0);
                if d > reskin::PALETTE_LIMIT {
                    rows[*i]["palette"] = json!("far from the set");
                    far.push(rows[*i]["piece"].clone());
                } else {
                    rows[*i]["palette"] = json!("in the set");
                }
            }
        }
        let refused: Vec<Value> = rows
            .iter()
            .filter(|r| r["findings"].as_array().is_some_and(|f| !f.is_empty()) || r["size_ok"] == json!(false))
            .map(|r| r["piece"].clone())
            .collect();
        Ok(json!({
            "pieces": rows,
            "palette_from": palette_from,
            "palette_limit": reskin::PALETTE_LIMIT,
            "far_from_palette": far,
            "not_ready": refused,
            "verdict": if far.is_empty() && refused.is_empty() { "coherent" } else { "fix_listed_pieces" },
            "next": "Make the pieces in not_ready again (their findings say why: a frame band past vanilla's border, or a seam), and pieces in far_from_palette again with the style anchor. Line weight and material are judged by eye in the review: put the set side by side with hoi4.image_preview.",
        }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_brief_starts_with_the_shared_style() {
        let b = super::piece_brief(" walnut and brass ", imagegen_core::reskin::piece("scroll_up").unwrap());
        assert!(b.starts_with("walnut and brass This piece is `scroll_up`"), "{b}");
        assert!(b.contains("turned four ways") && b.contains("GFX_scroll_up"));
    }
}
