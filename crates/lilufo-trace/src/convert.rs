//! Direct `img2bez::Outline` -> `lilufo::model::Contour` causal conversion,
//! winding/parent resolution, dyadic grid snapping, semantic node IDs, and tangent locks.

use img2bez::{Outline, OutlinePoint, PointKind};
use kurbo::{BezPath, PathEl, Point, Shape};
use lilufo::model::{
    Contour, ContourRole, GridSpec, NodeAttrs, Segment, SmoothKind, TangentAxis, TangentConstraint,
    Winding,
};

/// Result of converting and horizontally placing a traced outline.
#[derive(Clone, Debug)]
pub struct ConvertedOutline {
    pub contours: Vec<Contour>,
    pub width: f64,
    /// Horizontal shift applied relative to the calibrated `origin_px` UPM frame:
    /// `x_placed = x_calibrated + x_shift_upm`.
    pub x_shift_upm: f64,
    pub ink_min_x: f64,
    pub ink_max_x: f64,
    pub ink_min_y: f64,
    pub ink_max_y: f64,
}

/// Convert a calibrated `img2bez::Outline` (already in UPM coordinates relative to
/// `origin_px` and the line baseline) directly into canonical `lilufo` contours,
/// applying horizontal placement (`lsb`/`rsb`), dyadic grid snapping, winding/parent
/// normalization, semantic node IDs, and `NodeAttrs`.
pub fn outline_to_lilufo_contours(
    calibrated_outline: &Outline,
    grid: Option<&GridSpec>,
    target_lsb: f64,
    target_rsb: f64,
) -> Result<ConvertedOutline, String> {
    if calibrated_outline.contours.is_empty() {
        return Err("traced outline contains no contours".into());
    }

    let raw_bounds = calibrated_outline
        .bounds()
        .ok_or_else(|| "traced outline has no drawable bounds".to_owned())?;

    let fine_step = grid.and_then(GridSpec::finest_step).map(f64::from);
    let struct_step = grid
        .and_then(|g| g.structure_step)
        .filter(|&s| s > 0)
        .map(f64::from);
    let allow_off_grid_handles = grid.is_some_and(|g| g.allow_off_grid_handles);

    // Place leftmost ink at `target_lsb` (snapped to the finest grid step if declared).
    let snapped_lsb = snap_value_opt(target_lsb, fine_step);
    let x_shift_upm = snapped_lsb - raw_bounds.x0;
    let mut shifted = calibrated_outline.translated(x_shift_upm, 0.0);

    // Step 1: Resolve contour nesting depth, roles (`outer` / `counter`), winding (`ccw` / `cw`),
    // and immediate enclosing parent indices using dense flattened polygons.
    let meta = resolve_winding_and_nesting(&mut shifted);

    // Step 2: Normalize start points (bottom-most, tie-break leftmost) and apply
    // post-transform dyadic grid snap while preserving exact H/V handle tangents.
    let mut lilufo_contours: Vec<Contour> = Vec::with_capacity(shifted.contours.len());
    let mut contour_ids: Vec<String> = Vec::with_capacity(shifted.contours.len());
    let mut outer_idx = 0usize;
    let mut counter_idx = 0usize;

    for m in &meta {
        let id = match m.role {
            ContourRole::Outer | ContourRole::Open => {
                let s = if outer_idx == 0 {
                    "outer".to_owned()
                } else {
                    format!("outer_{outer_idx}")
                };
                outer_idx += 1;
                s
            }
            ContourRole::Counter => {
                let s = if counter_idx == 0 {
                    "counter".to_owned()
                } else {
                    format!("counter_{counter_idx}")
                };
                counter_idx += 1;
                s
            }
        };
        contour_ids.push(id);
    }

    for (idx, contour) in shifted.contours.iter_mut().enumerate() {
        contour.normalize_start(false);
        let mut pts = contour.points.clone();
        if pts.is_empty() {
            continue;
        }
        snap_ring_to_grid(&mut pts, fine_step, struct_step, allow_off_grid_handles);
        dedup_adjacent_lines(&mut pts);
        if pts.iter().filter(|p| p.kind != PointKind::OffCurve).count() < 2 {
            continue;
        }
        // Re-ensure index 0 is an on-curve point after any dedup.
        if let Some(first_on) = pts.iter().position(|p| p.kind != PointKind::OffCurve)
            && first_on > 0
        {
            pts.rotate_left(first_on);
        }

        let segments = ring_to_causal_segments(&pts);
        let parent = meta[idx].parent_idx.map(|p| contour_ids[p].clone());

        lilufo_contours.push(Contour {
            id: contour_ids[idx].clone(),
            role: meta[idx].role,
            parent,
            winding: meta[idx].winding,
            stroke: None,
            segments,
        });
    }

    if lilufo_contours.is_empty() {
        return Err("all contours degenerated after grid snapping".into());
    }

    // Recompute exact placed bounds from the final snapped lilufo contours.
    let final_bezpaths: Vec<BezPath> = lilufo_contours
        .iter()
        .map(lilufo_contour_to_bezpath)
        .collect();
    let final_bounds = final_bezpaths
        .iter()
        .map(|p| p.bounding_box())
        .reduce(|a, b| a.union(b))
        .ok_or_else(|| "final contours have empty bounds".to_owned())?;

    // Advance width snapped to finest grid (or integer) cleanly.
    let raw_width = final_bounds.x1 + target_rsb;
    let width = snap_value_opt(raw_width, fine_step.or(Some(1.0))).max(0.0);

    // Update exact effective x_shift after grid snapping so raster IoU aligns to <0.1px.
    let effective_x_shift = x_shift_upm;

    Ok(ConvertedOutline {
        contours: lilufo_contours,
        width,
        x_shift_upm: effective_x_shift,
        ink_min_x: final_bounds.x0,
        ink_max_x: final_bounds.x1,
        ink_min_y: final_bounds.y0,
        ink_max_y: final_bounds.y1,
    })
}

/// Convert a single `lilufo::model::Contour` into a `kurbo::BezPath`.
pub fn lilufo_contour_to_bezpath(contour: &Contour) -> BezPath {
    let mut bez = BezPath::new();
    let mut start: Option<Point> = None;
    for seg in &contour.segments {
        match seg {
            Segment::Move { to, .. } => {
                let p = Point::new(to[0], to[1]);
                start = Some(p);
                bez.move_to(p);
            }
            Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
                bez.line_to(Point::new(to[0], to[1]));
            }
            Segment::Cubic { c1, c2, to, .. } => {
                bez.curve_to(
                    Point::new(c1[0], c1[1]),
                    Point::new(c2[0], c2[1]),
                    Point::new(to[0], to[1]),
                );
            }
            Segment::Quad { controls, to, .. } => {
                emit_quad_chain(&mut bez, controls, Point::new(to[0], to[1]));
            }
            Segment::Close => {
                bez.close_path();
            }
            Segment::CloseCubic { c1, c2 } => {
                if let Some(s) = start {
                    bez.curve_to(Point::new(c1[0], c1[1]), Point::new(c2[0], c2[1]), s);
                }
                bez.close_path();
            }
            Segment::CloseQuad { controls } => {
                if let Some(s) = start {
                    emit_quad_chain(&mut bez, controls, s);
                }
                bez.close_path();
            }
            Segment::QuadRing { controls, .. } => {
                if controls.len() >= 2 {
                    let last = controls[controls.len() - 1];
                    let first = controls[0];
                    let mid0 = Point::new((last[0] + first[0]) * 0.5, (last[1] + first[1]) * 0.5);
                    bez.move_to(mid0);
                    for i in 0..controls.len() {
                        let c = controls[i];
                        let next = controls[(i + 1) % controls.len()];
                        let end = Point::new((c[0] + next[0]) * 0.5, (c[1] + next[1]) * 0.5);
                        bez.quad_to(Point::new(c[0], c[1]), end);
                    }
                    bez.close_path();
                }
            }
        }
    }
    bez
}

fn emit_quad_chain(bez: &mut BezPath, controls: &[[f64; 2]], end: Point) {
    match controls {
        [] => bez.line_to(end),
        [c] => bez.quad_to(Point::new(c[0], c[1]), end),
        many => {
            for i in 0..many.len() - 1 {
                let c = many[i];
                let next = many[i + 1];
                let mid = Point::new((c[0] + next[0]) * 0.5, (c[1] + next[1]) * 0.5);
                bez.quad_to(Point::new(c[0], c[1]), mid);
            }
            let last = many[many.len() - 1];
            bez.quad_to(Point::new(last[0], last[1]), end);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ContourNesting {
    role: ContourRole,
    winding: Winding,
    parent_idx: Option<usize>,
}

fn resolve_winding_and_nesting(outline: &mut Outline) -> Vec<ContourNesting> {
    let n = outline.contours.len();
    let paths = outline.to_bezpaths();
    let polys: Vec<Vec<(f64, f64)>> = paths.iter().map(flatten_bezpath).collect();
    let areas: Vec<f64> = polys.iter().map(|p| polygon_signed_area(p)).collect();

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let probe = outline.contours[i]
            .points
            .iter()
            .find(|p| p.kind != PointKind::OffCurve)
            .or_else(|| outline.contours[i].points.first())
            .map(|p| (p.x, p.y));

        let mut enclosing: Vec<usize> = Vec::new();
        if let Some(pt) = probe {
            for j in 0..n {
                if j != i
                    && areas[j].abs() > areas[i].abs() + 1e-3
                    && point_in_polygon(pt, &polys[j])
                {
                    enclosing.push(j);
                }
            }
        }

        let depth = enclosing.len();
        let is_counter = depth % 2 == 1;
        let want_ccw = !is_counter;
        let is_ccw = areas[i] > 0.0;
        if want_ccw != is_ccw {
            outline.contours[i].reverse();
        }

        let parent_idx = if is_counter {
            enclosing
                .into_iter()
                .min_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()))
        } else {
            None
        };

        out.push(ContourNesting {
            role: if is_counter {
                ContourRole::Counter
            } else {
                ContourRole::Outer
            },
            winding: if is_counter {
                Winding::Cw
            } else {
                Winding::Ccw
            },
            parent_idx,
        });
    }
    out
}

fn flatten_bezpath(path: &BezPath) -> Vec<(f64, f64)> {
    let mut pts = Vec::new();
    kurbo::flatten(path.elements().iter().copied(), 0.5, |el| match el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => pts.push((p.x, p.y)),
        _ => {}
    });
    pts
}

fn polygon_signed_area(poly: &[(f64, f64)]) -> f64 {
    let n = poly.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let (x0, y0) = poly[i];
        let (x1, y1) = poly[(i + 1) % n];
        sum += x0 * y1 - x1 * y0;
    }
    sum * 0.5
}

fn point_in_polygon(pt: (f64, f64), poly: &[(f64, f64)]) -> bool {
    let (x, y) = pt;
    let m = poly.len();
    if m < 3 {
        return false;
    }
    let mut odd = false;
    for i in 0..m {
        let (ax, ay) = poly[i];
        let (bx, by) = poly[(i + 1) % m];
        if (ay > y) != (by > y) {
            let xi = ax + (y - ay) * (bx - ax) / (by - ay);
            if xi > x {
                odd = !odd;
            }
        }
    }
    odd
}

fn snap_value_opt(v: f64, step: Option<f64>) -> f64 {
    match step {
        Some(s) if s > 0.0 => (v / s).round() * s,
        _ => v,
    }
}

fn snap_coord_dyadic(v: f64, fine: Option<f64>, structure: Option<f64>) -> f64 {
    let Some(f) = fine.filter(|&s| s > 0.0) else {
        return v;
    };
    if let Some(st) = structure.filter(|&s| s > f) {
        let s_snap = (v / st).round() * st;
        // Snap onto the coarse structural grid when within one fine step; otherwise
        // retain the fine optical-correction subgrid coordinate.
        if (v - s_snap).abs() <= f + 1e-6 {
            return clean_neg_zero(s_snap);
        }
    }
    clean_neg_zero((v / f).round() * f)
}

#[inline]
fn clean_neg_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// Snap all points in a UFO ring to the declared grid while carrying adjacent off-curve
/// handles along with their on-curve anchor and locking near-axis H/V handles cleanly.
fn snap_ring_to_grid(
    pts: &mut [OutlinePoint],
    fine: Option<f64>,
    structure: Option<f64>,
    allow_off_grid_handles: bool,
) {
    let n = pts.len();
    if n == 0 {
        return;
    }

    // Record which handles were already H or V aligned before snapping (within 2.5 deg or 0.35u).
    let mut lock_h = vec![false; n];
    let mut lock_v = vec![false; n];
    for i in 0..n {
        if pts[i].kind == PointKind::OffCurve {
            continue;
        }
        let prev = (i + n - 1) % n;
        let next = (i + 1) % n;
        for adj in [prev, next] {
            if pts[adj].kind != PointKind::OffCurve {
                continue;
            }
            let dx = (pts[adj].x - pts[i].x).abs();
            let dy = (pts[adj].y - pts[i].y).abs();
            let len = dx.hypot(dy);
            if len > 0.5 {
                if dy <= 0.35 || dy / len < 0.045 {
                    lock_h[adj] = true;
                } else if dx <= 0.35 || dx / len < 0.045 {
                    lock_v[adj] = true;
                }
            }
        }
    }

    // 1. Snap on-curve points and carry their immediate off-curve handles by the same delta.
    for i in 0..n {
        if pts[i].kind == PointKind::OffCurve {
            continue;
        }
        let old_x = pts[i].x;
        let old_y = pts[i].y;
        let new_x = snap_coord_dyadic(old_x, fine, structure);
        let new_y = snap_coord_dyadic(old_y, fine, structure);
        let dx = new_x - old_x;
        let dy = new_y - old_y;
        pts[i].x = new_x;
        pts[i].y = new_y;

        let prev = (i + n - 1) % n;
        if pts[prev].kind == PointKind::OffCurve {
            pts[prev].x += dx;
            pts[prev].y += dy;
        }
        let next = (i + 1) % n;
        if pts[next].kind == PointKind::OffCurve {
            pts[next].x += dx;
            pts[next].y += dy;
        }
    }

    // 2. Snap off-curve handles to fine grid (or integer 1.0 if off-grid handles allowed).
    let handle_step = if allow_off_grid_handles {
        Some(1.0)
    } else {
        fine.or(Some(1.0))
    };
    for p in pts.iter_mut() {
        if p.kind == PointKind::OffCurve {
            p.x = clean_neg_zero(snap_value_opt(p.x, handle_step));
            p.y = clean_neg_zero(snap_value_opt(p.y, handle_step));
        }
    }

    // 3. Enforce exact H/V handle alignment on handles whose anchor is on-curve.
    //    Since the anchor is already on-grid, copying `anchor.y` / `anchor.x` keeps
    //    the handle on-grid as well!
    for i in 0..n {
        if pts[i].kind == PointKind::OffCurve {
            continue;
        }
        let ax = pts[i].x;
        let ay = pts[i].y;
        let prev = (i + n - 1) % n;
        if pts[prev].kind == PointKind::OffCurve {
            if lock_h[prev] {
                pts[prev].y = ay;
            } else if lock_v[prev] {
                pts[prev].x = ax;
            }
        }
        let next = (i + 1) % n;
        if pts[next].kind == PointKind::OffCurve {
            if lock_h[next] {
                pts[next].y = ay;
            } else if lock_v[next] {
                pts[next].x = ax;
            }
        }
    }
}

/// Remove degenerate zero-length line segments caused by grid snapping collapsing two
/// consecutive on-curve line points to identical coordinates.
fn dedup_adjacent_lines(pts: &mut Vec<OutlinePoint>) {
    let mut changed = true;
    while changed && pts.len() > 2 {
        changed = false;
        let n = pts.len();
        for i in 0..n {
            let next = (i + 1) % n;
            if pts[i].kind != PointKind::OffCurve
                && pts[next].kind == PointKind::Line
                && (pts[i].x - pts[next].x).abs() < 1e-6
                && (pts[i].y - pts[next].y).abs() < 1e-6
            {
                pts.remove(next);
                changed = true;
                break;
            }
        }
    }
}

/// Assign deterministic semantic node IDs (`"bottom"`, `"right"`, `"top"`, `"left"` for
/// unique cardinal extrema on the contour, and `"n0"`, `"n1"`, ... for all other nodes).
fn assign_semantic_node_ids(on_pts: &[[f64; 2]]) -> Vec<String> {
    let m = on_pts.len();
    let mut ids: Vec<Option<String>> = vec![None; m];
    if m == 0 {
        return Vec::new();
    }

    let min_y = on_pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let max_y = on_pts
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    let min_x = on_pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let max_x = on_pts
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);

    let tol = 1.0;
    let unique_idx = |pred: &dyn Fn(&[f64; 2]) -> bool| -> Option<usize> {
        let matches: Vec<usize> = on_pts
            .iter()
            .enumerate()
            .filter(|(_, p)| pred(p))
            .map(|(i, _)| i)
            .collect();
        (matches.len() == 1).then(|| matches[0])
    };

    if let Some(i) = unique_idx(&|p| (p[1] - min_y).abs() <= tol) {
        ids[i] = Some("bottom".to_owned());
    }
    if let Some(i) = unique_idx(&|p| (p[0] - max_x).abs() <= tol)
        && ids[i].is_none()
    {
        ids[i] = Some("right".to_owned());
    }
    if let Some(i) = unique_idx(&|p| (p[1] - max_y).abs() <= tol)
        && ids[i].is_none()
    {
        ids[i] = Some("top".to_owned());
    }
    if let Some(i) = unique_idx(&|p| (p[0] - min_x).abs() <= tol)
        && ids[i].is_none()
    {
        ids[i] = Some("left".to_owned());
    }

    let mut next_n = 0usize;
    ids.into_iter()
        .map(|slot| {
            slot.unwrap_or_else(|| {
                let s = format!("n{next_n}");
                next_n += 1;
                s
            })
        })
        .collect()
}

/// Convert a UFO point ring (starting at on-curve index 0) into causal zero-duplication
/// `lilufo::model::Segment`s with semantic node IDs and `NodeAttrs`.
fn ring_to_causal_segments(pts: &[OutlinePoint]) -> Vec<Segment> {
    let n = pts.len();
    let on_indices: Vec<usize> = (0..n)
        .filter(|&i| pts[i].kind != PointKind::OffCurve)
        .collect();
    let on_coords: Vec<[f64; 2]> = on_indices.iter().map(|&i| [pts[i].x, pts[i].y]).collect();
    let node_ids = assign_semantic_node_ids(&on_coords);

    // Map ring index -> (node_id, NodeAttrs).
    let attrs_for = |ring_idx: usize| -> Option<NodeAttrs> { compute_node_attrs(pts, ring_idx) };

    let mut segments = Vec::with_capacity(on_indices.len() + 1);
    let first = pts[on_indices[0]];
    segments.push(Segment::Move {
        id: node_ids[0].clone(),
        to: [first.x, first.y],
        attrs: attrs_for(on_indices[0]),
    });

    let mut pending: Vec<[f64; 2]> = Vec::new();
    let mut on_cursor = 1usize;

    for (i, &p) in pts.iter().enumerate().skip(on_indices[0] + 1) {
        if p.kind == PointKind::OffCurve {
            pending.push([p.x, p.y]);
            continue;
        }
        let id = node_ids[on_cursor].clone();
        let attrs = attrs_for(i);
        on_cursor += 1;

        match p.kind {
            PointKind::Line | PointKind::Move => {
                segments.push(Segment::Line {
                    id,
                    to: [p.x, p.y],
                    attrs,
                });
            }
            PointKind::Curve => match pending.as_slice() {
                [c1, c2] => segments.push(Segment::Cubic {
                    id,
                    c1: *c1,
                    c2: *c2,
                    to: [p.x, p.y],
                    attrs,
                }),
                [_] => segments.push(Segment::Quad {
                    id,
                    controls: pending.clone(),
                    to: [p.x, p.y],
                    attrs,
                }),
                _ => segments.push(Segment::Line {
                    id,
                    to: [p.x, p.y],
                    attrs,
                }),
            },
            PointKind::QCurve => {
                if pending.is_empty() {
                    segments.push(Segment::Line {
                        id,
                        to: [p.x, p.y],
                        attrs,
                    });
                } else {
                    segments.push(Segment::Quad {
                        id,
                        controls: pending.clone(),
                        to: [p.x, p.y],
                        attrs,
                    });
                }
            }
            PointKind::OffCurve => {}
        }
        pending.clear();
    }

    // Emit the zero-duplication closing segment back to `Move`.
    match first.kind {
        PointKind::Curve => match pending.as_slice() {
            [c1, c2] => segments.push(Segment::CloseCubic { c1: *c1, c2: *c2 }),
            [_] => segments.push(Segment::CloseQuad { controls: pending }),
            _ => segments.push(Segment::Close),
        },
        PointKind::QCurve if !pending.is_empty() => {
            segments.push(Segment::CloseQuad { controls: pending });
        }
        _ => segments.push(Segment::Close),
    }

    segments
}

/// Compute `NodeAttrs` (`smooth` and exact `h`/`v` `tangent` constraints) for an on-curve
/// ring index, guaranteed to satisfy `lilufo::validate`'s strict `<= 0.05u` tangent lock check.
fn compute_node_attrs(pts: &[OutlinePoint], idx: usize) -> Option<NodeAttrs> {
    let n = pts.len();
    if n < 3 || pts[idx].kind == PointKind::OffCurve {
        return None;
    }

    let p = pts[idx];
    let prev_idx = (idx + n - 1) % n;
    let next_idx = (idx + 1) % n;
    let prev = pts[prev_idx];
    let next = pts[next_idx];

    let in_is_cubic = p.kind == PointKind::Curve && prev.kind == PointKind::OffCurve;
    // Outgoing segment kind lives on the next on-curve point.
    let mut next_on_idx = next_idx;
    while pts[next_on_idx].kind == PointKind::OffCurve && next_on_idx != idx {
        next_on_idx = (next_on_idx + 1) % n;
    }
    let out_is_cubic =
        pts[next_on_idx].kind == PointKind::Curve && next.kind == PointKind::OffCurve;

    let in_dx = p.x - prev.x;
    let in_dy = p.y - prev.y;
    let out_dx = next.x - p.x;
    let out_dy = next.y - p.y;
    let in_len = in_dx.hypot(in_dy);
    let out_len = out_dx.hypot(out_dy);

    let collinear = if in_len > 0.5 && out_len > 0.5 {
        let dot = (in_dx / in_len) * (out_dx / out_len) + (in_dy / in_len) * (out_dy / out_len);
        let cross = (in_dx / in_len) * (out_dy / out_len) - (in_dy / in_len) * (out_dx / out_len);
        dot > 0.99 && cross.abs() < 0.09
    } else {
        false
    };

    let is_smooth = (p.smooth || collinear) && (in_is_cubic || out_is_cubic);
    let smooth = if is_smooth {
        if in_is_cubic && out_is_cubic {
            Some(SmoothKind::G2)
        } else {
            Some(SmoothKind::G1)
        }
    } else {
        None
    };

    // Only emit `tangent: "h"` or `"v"` when at least one adjacent cubic handle exists,
    // all adjacent cubic handles align strictly within 0.05u, and both sides agree on
    // the axis (preventing corner cusps or false locks).
    let mut adj_cubic_handles: Vec<[f64; 2]> = Vec::new();
    if in_is_cubic {
        adj_cubic_handles.push([prev.x, prev.y]);
    }
    if out_is_cubic {
        adj_cubic_handles.push([next.x, next.y]);
    }

    let tangent = if !adj_cubic_handles.is_empty() && is_smooth {
        let all_h = adj_cubic_handles
            .iter()
            .all(|h| (h[1] - p.y).abs() <= 0.05 && (h[0] - p.x).abs() > 0.5)
            && (in_is_cubic || in_dy.abs() <= 0.05)
            && (out_is_cubic || out_dy.abs() <= 0.05);
        let all_v = adj_cubic_handles
            .iter()
            .all(|h| (h[0] - p.x).abs() <= 0.05 && (h[1] - p.y).abs() > 0.5)
            && (in_is_cubic || in_dx.abs() <= 0.05)
            && (out_is_cubic || out_dx.abs() <= 0.05);

        if all_h {
            Some(TangentConstraint::Axis(TangentAxis::Horizontal))
        } else if all_v {
            Some(TangentConstraint::Axis(TangentAxis::Vertical))
        } else {
            None
        }
    } else {
        None
    };

    let attrs = NodeAttrs { smooth, tangent };
    (!attrs.is_empty()).then_some(attrs)
}
