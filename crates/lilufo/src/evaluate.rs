//! Exact multi-axis variation field, sparse delta, and Higher-Order Interpolation (HOI) evaluator.

use std::collections::BTreeMap;

use kurbo::{BezPath, Point};

use crate::model::axes::tent_scalar;
use crate::model::hoi::{
    HandlePolicy, TrajectoryCurve, TrajectoryFrame, chord_to_world, circular_arc_to_cubic,
    evaluate_multi_axis_deviation, nonlinear_deviations, quad_to_cubic_controls,
};
use crate::model::{AxesDocument, Contour, CoordMap, Document, Glyph, Segment};

/// Result of evaluating a glyph at an arbitrary designspace coordinate.
#[derive(Clone, Debug)]
pub struct EvaluatedGlyph {
    pub width: f64,
    pub anchors: BTreeMap<String, [f64; 2]>,
    pub contours: Vec<EvaluatedContour>,
}

/// One evaluated contour with exact `kurbo::BezPath` and resolved node positions.
#[derive(Clone, Debug)]
pub struct EvaluatedContour {
    pub id: String,
    pub path: BezPath,
    pub nodes: BTreeMap<String, [f64; 2]>,
}

impl EvaluatedGlyph {
    /// Render all contours into an SVG `<path d="...">` string (y-up font units).
    pub fn to_svg_d(&self) -> String {
        let mut combined = BezPath::new();
        for c in &self.contours {
            for el in c.path.elements() {
                combined.push(*el);
            }
        }
        combined.to_svg()
    }
}

/// Evaluate a glyph at user-space coordinates `at`, applying linear/sparse samples and HOI trajectories.
pub fn evaluate_glyph(
    doc: &Document,
    style_name: Option<&str>,
    glyph_name: &str,
    at: &CoordMap,
) -> Result<EvaluatedGlyph, String> {
    let glyph = doc
        .glyph(style_name, glyph_name)
        .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
    evaluate_glyph_inner(glyph, doc.axes.as_ref(), at)
}

fn evaluate_glyph_inner(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    at: &CoordMap,
) -> Result<EvaluatedGlyph, String> {
    let origin_loc = glyph.origin.at.resolve(axes)?;
    let mut query = axes.map(AxesDocument::default_location).unwrap_or_default();
    for (k, v) in &origin_loc {
        query.insert(k.clone(), *v);
    }
    for (k, v) in at {
        query.insert(k.clone(), *v);
    }

    // Working coordinate buffer keyed by `contour_id -> segment_key -> Vec<[f64; 2]>`.
    let mut width = glyph.origin.width;
    let mut anchors = glyph.origin.anchors.clone();
    let mut coords: BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>> = BTreeMap::new();

    for contour in &glyph.origin.contours {
        let mut rows = BTreeMap::new();
        for seg in &contour.segments {
            if let Some(key) = seg.sample_key() {
                rows.insert(key.to_owned(), seg.coords());
            }
        }
        coords.insert(contour.id.clone(), rows);
    }

    // 1. Apply full variation samples and sparse delta samples using OpenType regional support tents.
    for sample in &glyph.samples {
        let sample_loc = sample.at.resolve(axes)?;
        let weight = sample_scalar(axes, &origin_loc, &sample_loc, &sample.support, &query);
        if weight.abs() < 1e-9 {
            continue;
        }
        if let Some(sample_w) = sample.width {
            width += weight * (sample_w - glyph.origin.width);
        }
        for (name, pos) in &sample.anchors {
            if let Some(orig) = glyph.origin.anchors.get(name)
                && let Some(cur) = anchors.get_mut(name)
            {
                cur[0] += weight * (pos[0] - orig[0]);
                cur[1] += weight * (pos[1] - orig[1]);
            }
        }
        for (cid, sample_rows) in &sample.contours {
            let Some(orig_contour) = glyph.origin.contours.iter().find(|c| &c.id == cid) else {
                continue;
            };
            let Some(cur_rows) = coords.get_mut(cid) else {
                continue;
            };
            for seg in &orig_contour.segments {
                let Some(key) = seg.sample_key() else {
                    continue;
                };
                if let (Some(sample_pts), Some(cur_pts)) =
                    (sample_rows.get(key), cur_rows.get_mut(key))
                {
                    let orig_pts = seg.coords();
                    for ((cur, orig), target) in cur_pts.iter_mut().zip(&orig_pts).zip(sample_pts) {
                        cur[0] += weight * (target[0] - orig[0]);
                        cur[1] += weight * (target[1] - orig[1]);
                    }
                }
            }
        }
        if let Some(deltas) = &sample.deltas {
            if let Some(dw) = deltas.width {
                width += weight * dw;
            }
            for (name, delta) in &deltas.anchors {
                if let Some(cur) = anchors.get_mut(name) {
                    cur[0] += weight * delta[0];
                    cur[1] += weight * delta[1];
                }
            }
            for (target, delta) in &deltas.nodes {
                apply_node_delta(
                    &glyph.origin.contours,
                    &mut coords,
                    target,
                    [weight * delta[0], weight * delta[1]],
                    true,
                );
            }
        }
    }

    // 2. Apply multi-axis Higher-Order Interpolation (HOI) nonlinear deviations.
    for traj in &glyph.trajectories {
        if traj.suspended.is_some() {
            continue;
        }
        let lower_loc = traj.span[0].resolve(axes)?;
        let upper_loc = traj.span[1].resolve(axes)?;
        let a0 = lower_loc.get(&traj.axis).copied().unwrap_or(0.0);
        let a1 = upper_loc.get(&traj.axis).copied().unwrap_or(1.0);
        if (a1 - a0).abs() < 1e-9 {
            continue;
        }
        let q_val = query.get(&traj.axis).copied().unwrap_or(a0);
        let t = (q_val - a0) / (a1 - a0);
        if t <= 0.0 || t >= 1.0 {
            continue;
        }

        // Orthogonal axis support tent scalar `S_perp`.
        let mut s_perp = 1.0;
        for (orth_axis, &[min, peak, max]) in &traj.support {
            let val = query.get(orth_axis).copied().unwrap_or(peak);
            s_perp *= tent_scalar(min, peak, max, val);
        }
        if s_perp.abs() < 1e-9 {
            continue;
        }

        let s = traj.timing.progress(t);

        // Compute base endpoint positions `(P0, P1)` at the current orthogonal coordinates.
        let mut loc_lower = query.clone();
        loc_lower.insert(traj.axis.clone(), a0);
        let mut loc_upper = query.clone();
        loc_upper.insert(traj.axis.clone(), a1);

        let base_p0 = evaluate_linear_nodes(glyph, axes, &loc_lower)?;
        let base_p1 = evaluate_linear_nodes(glyph, axes, &loc_upper)?;

        match &traj.curve {
            TrajectoryCurve::QuadraticBezier { controls } => {
                for (target, ctrl) in controls {
                    let (Some(&p0), Some(&p1)) = (base_p0.get(target), base_p1.get(target)) else {
                        continue;
                    };
                    let q_world = match traj.frame {
                        TrajectoryFrame::World => *ctrl,
                        TrajectoryFrame::Chord => chord_to_world(p0, p1, *ctrl),
                    };
                    let (c1, c2) = quad_to_cubic_controls(p0, q_world, p1);
                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                    let dev = evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
                    let carry = traj.handle_policy != HandlePolicy::Explicit;
                    apply_node_delta(&glyph.origin.contours, &mut coords, target, dev, carry);
                }
            }
            TrajectoryCurve::CubicBezier { controls } => {
                for (target, [ctrl1, ctrl2]) in controls {
                    let (Some(&p0), Some(&p1)) = (base_p0.get(target), base_p1.get(target)) else {
                        continue;
                    };
                    let (c1, c2) = match traj.frame {
                        TrajectoryFrame::World => (*ctrl1, *ctrl2),
                        TrajectoryFrame::Chord => (
                            chord_to_world(p0, p1, *ctrl1),
                            chord_to_world(p0, p1, *ctrl2),
                        ),
                    };
                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                    let dev = evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
                    let carry = traj.handle_policy != HandlePolicy::Explicit;
                    apply_node_delta(&glyph.origin.contours, &mut coords, target, dev, carry);
                }
            }
            TrajectoryCurve::CircularArc { center, direction } => {
                let clockwise = direction == "cw";
                let target_keys: Vec<String> = base_p0
                    .keys()
                    .filter(|k| matches_any_pattern(k, &traj.targets))
                    .cloned()
                    .collect();
                for target in target_keys {
                    let (Some(&p0), Some(&p1)) = (base_p0.get(&target), base_p1.get(&target))
                    else {
                        continue;
                    };
                    let (c1, c2, _sweep) = circular_arc_to_cubic(p0, p1, *center, clockwise);
                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                    let dev = evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
                    let carry = traj.handle_policy != HandlePolicy::Explicit;
                    apply_node_delta(&glyph.origin.contours, &mut coords, &target, dev, carry);
                }
            }
        }
    }

    // 3. Reconstruct exact `kurbo::BezPath` contours.
    let mut out_contours = Vec::with_capacity(glyph.origin.contours.len());
    for contour in &glyph.origin.contours {
        let rows = &coords[&contour.id];
        let (path, nodes) = build_bezpath(contour, rows);
        out_contours.push(EvaluatedContour {
            id: contour.id.clone(),
            path,
            nodes,
        });
    }

    Ok(EvaluatedGlyph {
        width,
        anchors,
        contours: out_contours,
    })
}

fn evaluate_linear_nodes(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    at: &CoordMap,
) -> Result<BTreeMap<String, [f64; 2]>, String> {
    let mut temp = glyph.clone();
    temp.trajectories.clear();
    let eval = evaluate_glyph_inner(&temp, axes, at)?;
    let mut map = BTreeMap::new();
    for contour in eval.contours {
        for (nid, pos) in contour.nodes {
            map.insert(format!("{}.{nid}", contour.id), pos);
        }
    }
    Ok(map)
}

fn sample_scalar(
    axes: Option<&AxesDocument>,
    origin_loc: &CoordMap,
    sample_loc: &CoordMap,
    explicit_support: &BTreeMap<String, [f64; 3]>,
    query: &CoordMap,
) -> f64 {
    if !explicit_support.is_empty() {
        let mut scalar = 1.0;
        for (axis, &[min, peak, max]) in explicit_support {
            let val = query.get(axis).copied().unwrap_or(peak);
            scalar *= tent_scalar(min, peak, max, val);
        }
        return scalar;
    }
    let mut scalar = 1.0;
    let mut active_axis = false;
    for (axis_tag, &peak) in sample_loc {
        let orig = origin_loc.get(axis_tag).copied().unwrap_or(peak);
        if (peak - orig).abs() < 1e-9 {
            continue;
        }
        active_axis = true;
        let q = query.get(axis_tag).copied().unwrap_or(orig);
        let (min, max) = if peak > orig {
            let axis_max = axes
                .and_then(|a| a.axis(axis_tag))
                .map_or(peak, |ax| ax.max)
                .max(peak);
            (orig, axis_max + (axis_max - orig).max(1.0))
        } else {
            let axis_min = axes
                .and_then(|a| a.axis(axis_tag))
                .map_or(peak, |ax| ax.min)
                .min(peak);
            (axis_min - (orig - axis_min).max(1.0), orig)
        };
        let t = ((q - orig) / (peak - orig)).clamp(0.0, 1.0);
        let _ = (min, max);
        scalar *= t;
    }
    if active_axis { scalar } else { 0.0 }
}

fn apply_node_delta(
    contours: &[Contour],
    coords: &mut BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>,
    target: &str,
    delta: [f64; 2],
    carry_handles: bool,
) {
    let (base, handle_only) = if let Some(s) = target.strip_suffix(".in") {
        (s, Some("in"))
    } else if let Some(s) = target.strip_suffix(".out") {
        (s, Some("out"))
    } else {
        (target, None)
    };
    let Some((cid, nid)) = base.split_once('.') else {
        return;
    };
    let Some(contour) = contours.iter().find(|c| c.id == cid) else {
        return;
    };
    let Some(rows) = coords.get_mut(cid) else {
        return;
    };
    let Some(seg_idx) = contour
        .segments
        .iter()
        .position(|s| s.on_curve().is_some_and(|(id, _)| id == nid))
    else {
        return;
    };

    let move_in_handle =
        |rows: &mut BTreeMap<String, Vec<[f64; 2]>>| match &contour.segments[seg_idx] {
            Segment::Cubic { .. } => {
                if let Some(pts) = rows.get_mut(nid)
                    && pts.len() == 3
                {
                    pts[1][0] += delta[0];
                    pts[1][1] += delta[1];
                }
            }
            Segment::Move { .. } => {
                if let Some(Segment::Close { controls }) = contour.segments.last()
                    && controls.len() == 2
                    && let Some(pts) = rows.get_mut("Z")
                    && pts.len() == 2
                {
                    pts[1][0] += delta[0];
                    pts[1][1] += delta[1];
                }
            }
            _ => {}
        };

    let move_out_handle = |rows: &mut BTreeMap<String, Vec<[f64; 2]>>| {
        if let Some(next) = contour.segments.get(seg_idx + 1) {
            match next {
                Segment::Cubic { id, .. } => {
                    if let Some(pts) = rows.get_mut(id.as_str())
                        && pts.len() == 3
                    {
                        pts[0][0] += delta[0];
                        pts[0][1] += delta[1];
                    }
                }
                Segment::Close { controls } if controls.len() == 2 => {
                    if let Some(pts) = rows.get_mut("Z")
                        && pts.len() == 2
                    {
                        pts[0][0] += delta[0];
                        pts[0][1] += delta[1];
                    }
                }
                _ => {}
            }
        }
    };

    match handle_only {
        Some("in") => move_in_handle(rows),
        Some("out") => move_out_handle(rows),
        _ => {
            if let Some(pts) = rows.get_mut(nid)
                && let Some(last) = pts.last_mut()
            {
                last[0] += delta[0];
                last[1] += delta[1];
            }
            if carry_handles {
                move_in_handle(rows);
                move_out_handle(rows);
            }
        }
    }
}

fn build_bezpath(
    contour: &Contour,
    rows: &BTreeMap<String, Vec<[f64; 2]>>,
) -> (BezPath, BTreeMap<String, [f64; 2]>) {
    let mut path = BezPath::new();
    let mut nodes = BTreeMap::new();
    let mut start_pt = Point::ZERO;

    for seg in &contour.segments {
        match seg {
            Segment::Move { id, .. } => {
                let pt = rows[id][0];
                start_pt = Point::new(pt[0], pt[1]);
                path.move_to(start_pt);
                nodes.insert(id.clone(), pt);
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let pt = rows[id][0];
                path.line_to(Point::new(pt[0], pt[1]));
                nodes.insert(id.clone(), pt);
            }
            Segment::Cubic { id, .. } => {
                let pts = &rows[id];
                path.curve_to(
                    Point::new(pts[0][0], pts[0][1]),
                    Point::new(pts[1][0], pts[1][1]),
                    Point::new(pts[2][0], pts[2][1]),
                );
                nodes.insert(id.clone(), pts[2]);
            }
            Segment::Quad { id, .. } => {
                let pts = &rows[id];
                let end = pts[pts.len() - 1];
                let ctrls = &pts[..pts.len() - 1];
                emit_quad_chain(&mut path, ctrls, Point::new(end[0], end[1]));
                nodes.insert(id.clone(), end);
            }
            Segment::Close { controls } => {
                if controls.is_empty() {
                    path.close_path();
                } else {
                    let ctrls = &rows["Z"];
                    if ctrls.len() == 2 {
                        path.curve_to(
                            Point::new(ctrls[0][0], ctrls[0][1]),
                            Point::new(ctrls[1][0], ctrls[1][1]),
                            start_pt,
                        );
                    } else {
                        emit_quad_chain(&mut path, ctrls, start_pt);
                    }
                    path.close_path();
                }
            }
            Segment::QuadRing { id, .. } => {
                let ctrls = &rows[id];
                if ctrls.len() >= 2 {
                    let last = ctrls[ctrls.len() - 1];
                    let first = ctrls[0];
                    let start = Point::new(0.5 * (last[0] + first[0]), 0.5 * (last[1] + first[1]));
                    path.move_to(start);
                    for i in 0..ctrls.len() {
                        let c = ctrls[i];
                        let next = ctrls[(i + 1) % ctrls.len()];
                        let mid = Point::new(0.5 * (c[0] + next[0]), 0.5 * (c[1] + next[1]));
                        path.quad_to(Point::new(c[0], c[1]), mid);
                    }
                    path.close_path();
                }
            }
        }
    }
    (path, nodes)
}

fn emit_quad_chain(path: &mut BezPath, controls: &[[f64; 2]], end: Point) {
    if controls.is_empty() {
        path.line_to(end);
        return;
    }
    for i in 0..controls.len() - 1 {
        let c = controls[i];
        let next = controls[i + 1];
        let mid = Point::new(0.5 * (c[0] + next[0]), 0.5 * (c[1] + next[1]));
        path.quad_to(Point::new(c[0], c[1]), mid);
    }
    let last = controls[controls.len() - 1];
    path.quad_to(Point::new(last[0], last[1]), end);
}

fn matches_any_pattern(candidate: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    patterns.iter().any(|pat| {
        if let Some(prefix) = pat.strip_suffix('*') {
            candidate.starts_with(prefix)
        } else {
            candidate == pat
        }
    })
}
