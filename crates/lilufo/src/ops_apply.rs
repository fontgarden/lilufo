//! Atomic `base_sha256`-guarded semantic `ops` applicator and proposal stager.

use crate::canonical::sha256_short;
use crate::model::{
    Document, EditBatch, EditOp, HandleSide, Proposal, Segment, TangentAxis, TangentConstraint,
};

/// Options controlling how an [`EditBatch`] is applied.
#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    /// Stage into `glyph.proposals[id]` instead of mutating live geometry.
    pub as_proposal: Option<String>,
    /// Author string when staging a proposal.
    pub author: String,
    /// Rationale string when staging a proposal.
    pub rationale: String,
    /// Explicit human authorization to directly mutate an `approved` or `locked` glyph.
    pub user_approved: bool,
}

/// Apply an [`EditBatch`] with strict SHA-256 precondition and workflow `status` guardrails.
pub fn apply_ops(
    doc: &mut Document,
    batch: &EditBatch,
    opts: &ApplyOptions,
) -> Result<String, String> {
    let glyph = doc
        .glyph_mut(batch.style.as_deref(), &batch.glyph)
        .ok_or_else(|| format!("glyph {:?} not found", batch.glyph))?;

    let current_hash = if batch.target == "origin" {
        sha256_short(&glyph.origin)?
    } else {
        let sample = glyph
            .samples
            .iter()
            .find(|s| s.id == batch.target)
            .ok_or_else(|| format!("sample {:?} not found in {:?}", batch.target, batch.glyph))?;
        sha256_short(sample)?
    };

    if current_hash != batch.base_sha256 {
        return Err(format!(
            "stale base_sha256 for {}.{}: expected {}, current is {}",
            batch.glyph, batch.target, batch.base_sha256, current_hash
        ));
    }

    if let Some(proposal_id) = &opts.as_proposal {
        glyph.proposals.insert(
            proposal_id.clone(),
            Proposal {
                target: batch.target.clone(),
                base_sha256: current_hash.clone(),
                author: if opts.author.is_empty() {
                    "lilufo-cli".to_owned()
                } else {
                    opts.author.clone()
                },
                rationale: opts.rationale.clone(),
                ops: batch.ops.clone(),
                sample: None,
                origin: None,
            },
        );
        return Ok(current_hash);
    }

    if glyph.status.is_protected() && !opts.user_approved {
        return Err(format!(
            "glyph {:?} has status {:?}; stage a proposal or pass explicit user authorization",
            batch.glyph, glyph.status
        ));
    }

    // H8 fix: stage every operation on a clone before committing so a mid-batch error
    // leaves `doc` 100% untouched for both Rust callers and the CLI.
    if batch.target == "origin" {
        let mut staged_origin = glyph.origin.clone();
        let mut staged_trajs = glyph.trajectories.clone();
        for op in &batch.ops {
            if let EditOp::SetTrajectory { trajectory } = op {
                upsert_trajectory(&mut staged_trajs, trajectory.clone());
            } else {
                apply_op_to_origin(&mut staged_origin, op)?;
            }
        }
        let new_hash = sha256_short(&staged_origin)?;
        staged_origin.sha256 = Some(new_hash.clone());
        glyph.origin = staged_origin;
        glyph.trajectories = staged_trajs;
        Ok(new_hash)
    } else {
        let origin_contours = glyph.origin.contours.clone();
        let origin_width = glyph.origin.width;
        let sample_idx = glyph
            .samples
            .iter()
            .position(|s| s.id == batch.target)
            .ok_or_else(|| format!("sample {:?} not found", batch.target))?;
        let mut staged_sample = glyph.samples[sample_idx].clone();
        let mut staged_trajs = glyph.trajectories.clone();
        for op in &batch.ops {
            if let EditOp::SetTrajectory { trajectory } = op {
                upsert_trajectory(&mut staged_trajs, trajectory.clone());
            } else {
                apply_op_to_sample(&origin_contours, origin_width, &mut staged_sample, op)?;
            }
        }
        let new_hash = sha256_short(&staged_sample)?;
        staged_sample.sha256 = Some(new_hash.clone());
        glyph.samples[sample_idx] = staged_sample;
        glyph.trajectories = staged_trajs;
        Ok(new_hash)
    }
}

fn upsert_trajectory(trajs: &mut Vec<crate::model::Trajectory>, traj: crate::model::Trajectory) {
    if let Some(existing) = trajs.iter_mut().find(|t| t.id == traj.id) {
        *existing = traj;
    } else {
        trajs.push(traj);
    }
}

fn apply_op_to_origin(origin: &mut crate::model::OriginSample, op: &EditOp) -> Result<(), String> {
    match op {
        EditOp::MoveNode {
            contour,
            node,
            dx,
            dy,
            carry_handles,
        } => {
            let c = origin
                .contours
                .iter_mut()
                .find(|c| &c.id == contour)
                .ok_or_else(|| format!("contour {contour:?} not found"))?;
            let idx = c
                .segments
                .iter()
                .position(|s| s.on_curve().is_some_and(|(id, _)| id == node))
                .ok_or_else(|| format!("node {contour}.{node} not found"))?;
            match &mut c.segments[idx] {
                Segment::Move { to, .. } | Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
                    to[0] += dx;
                    to[1] += dy;
                }
                Segment::Cubic { c2, to, .. } => {
                    to[0] += dx;
                    to[1] += dy;
                    if *carry_handles {
                        c2[0] += dx;
                        c2[1] += dy;
                    }
                }
                Segment::Quad { to, .. } => {
                    to[0] += dx;
                    to[1] += dy;
                }
                Segment::Close
                | Segment::CloseCubic { .. }
                | Segment::CloseQuad { .. }
                | Segment::QuadRing { .. } => {}
            }
            if *carry_handles {
                if matches!(c.segments[idx], Segment::Move { .. })
                    && let Some(Segment::CloseCubic { c2, .. }) = c.segments.last_mut()
                {
                    c2[0] += dx;
                    c2[1] += dy;
                }
                if let Some(Segment::Cubic { c1, .. } | Segment::CloseCubic { c1, .. }) =
                    c.segments.get_mut(idx + 1)
                {
                    c1[0] += dx;
                    c1[1] += dy;
                }
            }
            Ok(())
        }
        EditOp::ScaleHandle {
            contour,
            node,
            side,
            ratio,
        } => {
            let c = origin
                .contours
                .iter_mut()
                .find(|c| &c.id == contour)
                .ok_or_else(|| format!("contour {contour:?} not found"))?;
            let idx = c
                .segments
                .iter()
                .position(|s| s.on_curve().is_some_and(|(id, _)| id == node))
                .ok_or_else(|| format!("node {contour}.{node} not found"))?;
            let (_, pos) = c.segments[idx].on_curve().expect("checked on_curve");
            let scale = |pt: &mut [f64; 2]| {
                pt[0] = pos[0] + (pt[0] - pos[0]) * ratio;
                pt[1] = pos[1] + (pt[1] - pos[1]) * ratio;
            };
            if matches!(side, HandleSide::In | HandleSide::Both) {
                match &mut c.segments[idx] {
                    Segment::Cubic { c2, .. } => scale(c2),
                    Segment::Move { .. } => {
                        if let Some(Segment::CloseCubic { c2, .. }) = c.segments.last_mut() {
                            scale(c2);
                        }
                    }
                    _ => {}
                }
            }
            if matches!(side, HandleSide::Out | HandleSide::Both)
                && let Some(next) = c.segments.get_mut(idx + 1)
            {
                match next {
                    Segment::Cubic { c1, .. } | Segment::CloseCubic { c1, .. } => scale(c1),
                    _ => {}
                }
            }
            Ok(())
        }
        EditOp::SetMetrics {
            lsb_delta,
            rsb_delta,
            width,
        } => {
            if lsb_delta.abs() > 1e-9 {
                for contour in &mut origin.contours {
                    for seg in &mut contour.segments {
                        shift_segment_x(seg, *lsb_delta);
                    }
                }
                for anchor in origin.anchors.values_mut() {
                    anchor[0] += lsb_delta;
                }
                for comp in &mut origin.components {
                    if let Some(aff) = &mut comp.affine {
                        aff[4] += lsb_delta;
                    } else {
                        comp.translate[0] += lsb_delta;
                    }
                }
            }
            if let Some(w) = width {
                origin.width = *w;
            } else {
                origin.width += lsb_delta + rsb_delta;
            }
            Ok(())
        }
        EditOp::SetAnchor { name, x, y } => {
            origin.anchors.insert(name.clone(), [*x, *y]);
            Ok(())
        }
        EditOp::SetComponent { component } => {
            if let Some(existing) = origin.components.iter_mut().find(|c| c.id == component.id) {
                *existing = component.clone();
            } else {
                origin.components.push(component.clone());
            }
            Ok(())
        }
        EditOp::SetTrajectory { .. } => Ok(()),
        EditOp::EnforceConstraints { contour } => {
            let c = origin
                .contours
                .iter_mut()
                .find(|c| &c.id == contour)
                .ok_or_else(|| format!("contour {contour:?} not found"))?;
            let len = c.segments.len();
            for idx in 0..len {
                let Some((_, pos)) = c.segments[idx].on_curve() else {
                    continue;
                };
                let Some(tangent) = c.segments[idx].attrs().and_then(|a| a.tangent) else {
                    continue;
                };
                let snap = |handle: &mut [f64; 2]| match tangent {
                    TangentConstraint::Axis(TangentAxis::Horizontal) => handle[1] = pos[1],
                    TangentConstraint::Axis(TangentAxis::Vertical) => handle[0] = pos[0],
                    TangentConstraint::Degrees(_) => {}
                };
                match &mut c.segments[idx] {
                    Segment::Cubic { c2, .. } => snap(c2),
                    Segment::Move { .. } => {
                        if let Some(Segment::CloseCubic { c2, .. }) = c.segments.last_mut() {
                            snap(c2);
                        }
                    }
                    _ => {}
                }
                if let Some(Segment::Cubic { c1, .. } | Segment::CloseCubic { c1, .. }) =
                    c.segments.get_mut(idx + 1)
                {
                    snap(c1);
                }
            }
            Ok(())
        }
    }
}

fn apply_op_to_sample(
    origin_contours: &[crate::model::Contour],
    origin_width: f64,
    sample: &mut crate::model::Sample,
    op: &EditOp,
) -> Result<(), String> {
    match op {
        EditOp::MoveNode {
            contour,
            node,
            dx,
            dy,
            carry_handles,
        } => {
            let orig_c = origin_contours
                .iter()
                .find(|c| &c.id == contour)
                .ok_or_else(|| format!("contour {contour:?} not found"))?;
            let idx = orig_c
                .segments
                .iter()
                .position(|s| s.on_curve().is_some_and(|(id, _)| id == node))
                .ok_or_else(|| format!("node {contour}.{node} not found"))?;
            let rows = sample
                .contours
                .get_mut(contour)
                .ok_or_else(|| format!("sample lacks contour {contour:?}"))?;
            if let Some(pts) = rows.get_mut(node)
                && let Some(last) = pts.last_mut()
            {
                last[0] += dx;
                last[1] += dy;
            }
            if *carry_handles {
                if matches!(orig_c.segments[idx], Segment::Cubic { .. })
                    && let Some(pts) = rows.get_mut(node)
                    && pts.len() == 3
                {
                    pts[1][0] += dx;
                    pts[1][1] += dy;
                } else if matches!(orig_c.segments[idx], Segment::Move { .. })
                    && let Some(pts) = rows.get_mut("Z")
                    && pts.len() == 2
                {
                    pts[1][0] += dx;
                    pts[1][1] += dy;
                }
                if let Some(next) = orig_c.segments.get(idx + 1) {
                    match next {
                        Segment::Cubic { id, .. } => {
                            if let Some(pts) = rows.get_mut(id.as_str())
                                && pts.len() == 3
                            {
                                pts[0][0] += dx;
                                pts[0][1] += dy;
                            }
                        }
                        Segment::CloseCubic { .. } => {
                            if let Some(pts) = rows.get_mut("Z")
                                && pts.len() == 2
                            {
                                pts[0][0] += dx;
                                pts[0][1] += dy;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
        EditOp::SetMetrics {
            lsb_delta,
            rsb_delta,
            width,
        } => {
            if lsb_delta.abs() > 1e-9 {
                for rows in sample.contours.values_mut() {
                    for pts in rows.values_mut() {
                        for pt in pts {
                            pt[0] += lsb_delta;
                        }
                    }
                }
                for anchor in sample.anchors.values_mut() {
                    anchor[0] += lsb_delta;
                }
                for comp in sample.components.values_mut() {
                    if let Some(aff) = &mut comp.affine {
                        aff[4] += lsb_delta;
                    } else {
                        comp.translate[0] += lsb_delta;
                    }
                }
            }
            if let Some(w) = width {
                sample.width = Some(*w);
            } else {
                let base_w = sample.width.unwrap_or(origin_width);
                sample.width = Some(base_w + lsb_delta + rsb_delta);
            }
            Ok(())
        }
        EditOp::SetAnchor { name, x, y } => {
            sample.anchors.insert(name.clone(), [*x, *y]);
            Ok(())
        }
        EditOp::SetComponent { component } => {
            sample
                .components
                .insert(component.id.clone(), component.clone());
            Ok(())
        }
        EditOp::SetTrajectory { .. } => Ok(()),
        EditOp::ScaleHandle { .. } | EditOp::EnforceConstraints { .. } => {
            Err("ScaleHandle and EnforceConstraints currently apply to origin layers".into())
        }
    }
}

fn shift_segment_x(seg: &mut Segment, dx: f64) {
    match seg {
        Segment::Move { to, .. } | Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
            to[0] += dx;
        }
        Segment::Cubic { c1, c2, to, .. } => {
            c1[0] += dx;
            c2[0] += dx;
            to[0] += dx;
        }
        Segment::Quad { controls, to, .. } => {
            for c in controls {
                c[0] += dx;
            }
            to[0] += dx;
        }
        Segment::Close => {}
        Segment::CloseCubic { c1, c2 } => {
            c1[0] += dx;
            c2[0] += dx;
        }
        Segment::CloseQuad { controls } | Segment::QuadRing { controls, .. } => {
            for c in controls {
                c[0] += dx;
            }
        }
    }
}
