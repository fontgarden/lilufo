//! Deterministic, safe-Rust, font-grade stroke expansion for live `Contour.stroke` outlines.
//!
//! Supports monoline and elliptical/calligraphic nibs (`width`, `height`, `angle`),
//! inside/center/outside offset `position` (`-1.0..=1.0`), independent `start_cap` and `end_cap`
//! (`Butt`, `Round`, `Square`), corner `join` (`Round`, `Miter`, `Bevel`) with `miter_limit`,
//! boolean `linesweeper` `BinaryOp::Union` overlap removal (`FillRule::NonZero`),
//! outer (`ccw`) / counter (`cw`) nesting & winding resolution, and conversion back into
//! causal zero-duplication `lilufo::model::Contour` records + [`ContourRows`].

use std::collections::BTreeMap;

use kurbo::{
    Affine, BezPath, Cap, CubicBez, Join, ParamCurve as _, ParamCurveArclen as _, PathEl, PathSeg,
    Point, Shape as _, Vec2,
};

use crate::evaluate::{ContourRows, EvaluatedGlyph};
use crate::model::{Contour, ContourRole, ResolvedStroke, Segment, StrokeCap, StrokeJoin, Winding};

/// Configuration controlling stroke expansion precision, rounding, and overlap removal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeExpandOptions {
    /// Override each stroke's `remove_overlap` flag when `Some`; otherwise honor `ResolvedStroke.remove_overlap`.
    pub remove_overlap: Option<bool>,
    /// Round expanded coordinates to integer font units (default `true` for font compilation; `false` for sub-unit icons).
    pub round_coords: bool,
    /// Curve approximation tolerance in pen units (default `0.25`; `0.08` for sub-unit icons).
    pub tolerance: f64,
    /// When merging contours in a glyph, also union closed unstroked filled contours with expanded strokes.
    pub merge_filled_with_strokes: bool,
}

impl Default for StrokeExpandOptions {
    fn default() -> Self {
        Self {
            remove_overlap: None,
            round_coords: true,
            tolerance: 0.25,
            merge_filled_with_strokes: false,
        }
    }
}

impl StrokeExpandOptions {
    /// High-precision stroke expansion tuned for sub-unit UI icons (unrounded curves, `0.08` tolerance).
    pub fn icon() -> Self {
        Self {
            remove_overlap: None,
            round_coords: false,
            tolerance: 0.08,
            merge_filled_with_strokes: false,
        }
    }
}

fn cap_to_kurbo(cap: StrokeCap) -> Cap {
    match cap {
        StrokeCap::Butt => Cap::Butt,
        StrokeCap::Round => Cap::Round,
        StrokeCap::Square => Cap::Square,
    }
}

fn join_to_kurbo(join: StrokeJoin) -> Join {
    match join {
        StrokeJoin::Round => Join::Round,
        StrokeJoin::Miter => Join::Miter,
        StrokeJoin::Bevel => Join::Bevel,
    }
}

/// Split a multi-subpath [`BezPath`] into individual subpath [`BezPath`]s.
pub fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
    let mut paths = Vec::new();
    let mut current = BezPath::new();
    for element in path.elements() {
        if matches!(element, PathEl::MoveTo(_)) && !current.elements().is_empty() {
            paths.push(current);
            current = BezPath::new();
        }
        current.push(*element);
    }
    if !current.elements().is_empty() {
        paths.push(current);
    }
    paths
}

fn path_is_closed(path: &BezPath) -> bool {
    matches!(path.elements().last(), Some(PathEl::ClosePath))
}

fn finish_closed_path(path: &BezPath, round_coords: bool) -> BezPath {
    let mut output = BezPath::new();
    let mut last_pt: Option<Point> = None;
    let map_pt = |pt: Point| if round_coords { pt.round() } else { pt };
    let eps = if round_coords { 0.25 } else { 1e-4 };
    for element in path.elements() {
        match *element {
            PathEl::MoveTo(point) => {
                let p = map_pt(point);
                output.move_to(p);
                last_pt = Some(p);
            }
            PathEl::LineTo(point) => {
                let p = map_pt(point);
                if last_pt.is_none_or(|prev| prev.distance(p) > eps) {
                    output.line_to(p);
                    last_pt = Some(p);
                }
            }
            PathEl::QuadTo(control, point) => {
                let c = map_pt(control);
                let p = map_pt(point);
                output.quad_to(c, p);
                last_pt = Some(p);
            }
            PathEl::CurveTo(first, second, point) => {
                let c1 = map_pt(first);
                let c2 = map_pt(second);
                let p = map_pt(point);
                output.curve_to(c1, c2, p);
                last_pt = Some(p);
            }
            PathEl::ClosePath => output.close_path(),
        }
    }
    if !output.is_empty() && !matches!(output.elements().last(), Some(PathEl::ClosePath)) {
        output.close_path();
    }
    output
}

fn union_clean_path(path: &BezPath) -> Option<BezPath> {
    if path.is_empty() {
        return Some(BezPath::new());
    }
    let result = linesweeper::binary_op(
        path,
        &BezPath::new(),
        linesweeper::FillRule::NonZero,
        linesweeper::BinaryOp::Union,
    )
    .ok()?;
    let mut combined = BezPath::new();
    for contour in result.contours() {
        combined.extend(contour.path.elements().iter().copied());
    }
    Some(combined)
}

fn offset_single_closed(
    path: &BezPath,
    delta: f64,
    stroke: &ResolvedStroke,
    tolerance: f64,
) -> Option<BezPath> {
    if delta.abs() <= 1e-6 {
        return Some(path.clone());
    }
    let band_style = kurbo::Stroke::new(delta.abs() * 2.0)
        .with_join(join_to_kurbo(stroke.join))
        .with_miter_limit(stroke.miter_limit);
    let band = kurbo::stroke(
        path.elements().iter().copied(),
        &band_style,
        &kurbo::StrokeOpts::default(),
        tolerance,
    );
    let op = if delta > 0.0 {
        linesweeper::BinaryOp::Union
    } else {
        linesweeper::BinaryOp::Difference
    };
    let result = linesweeper::binary_op(path, &band, linesweeper::FillRule::NonZero, op).ok()?;
    let mut combined = BezPath::new();
    for contour in result.contours() {
        combined.extend(contour.path.elements().iter().copied());
    }
    Some(combined)
}

/// Shift an open centerline laterally by `offset` along its left unit normal.
fn offset_open_centerline(path: &BezPath, offset: f64, tolerance: f64) -> BezPath {
    if offset.abs() <= 1e-6 {
        return path.clone();
    }
    let mut out = BezPath::new();
    for seg in path.segments() {
        match seg {
            kurbo::PathSeg::Line(line) => {
                let dir = line.p1 - line.p0;
                let len = dir.hypot();
                if len <= 1e-9 {
                    continue;
                }
                let n = Vec2::new(-dir.y / len, dir.x / len) * offset;
                let p0 = line.p0 + n;
                let p1 = line.p1 + n;
                if out.is_empty() {
                    out.move_to(p0);
                } else {
                    out.line_to(p0);
                }
                out.line_to(p1);
            }
            kurbo::PathSeg::Quad(quad) => {
                let cubic = quad.raise();
                offset_cubic_safe(&mut out, cubic, offset, tolerance);
            }
            kurbo::PathSeg::Cubic(cubic) => {
                offset_cubic_safe(&mut out, cubic, offset, tolerance);
            }
        }
    }
    out
}

fn offset_cubic_safe(out: &mut BezPath, cubic: kurbo::CubicBez, offset: f64, tolerance: f64) {
    let chord = cubic.p3 - cubic.p0;
    let chord_len = chord.hypot();
    let d1 = (cubic.p1 - cubic.p0).cross(chord).abs();
    let d2 = (cubic.p2 - cubic.p0).cross(chord).abs();
    if chord_len <= 1e-9 || (d1 <= 1e-6 * chord_len && d2 <= 1e-6 * chord_len) {
        if chord_len > 1e-9 {
            let n = Vec2::new(-chord.y / chord_len, chord.x / chord_len) * offset;
            let p0 = cubic.p0 + n;
            let p1 = cubic.p3 + n;
            if out.is_empty() {
                out.move_to(p0);
            } else {
                out.line_to(p0);
            }
            out.line_to(p1);
        }
        return;
    }
    let mut fitted = BezPath::new();
    kurbo::offset::offset_cubic(cubic, offset, tolerance, &mut fitted);
    append_open_subpath(out, &fitted);
}

fn append_open_subpath(dst: &mut BezPath, src: &BezPath) {
    for el in src.elements() {
        match *el {
            PathEl::MoveTo(pt) => {
                if dst.is_empty() {
                    dst.move_to(pt);
                } else {
                    dst.line_to(pt);
                }
            }
            PathEl::ClosePath => {}
            other => dst.push(other),
        }
    }
}

/// Expand one contour [`BezPath`] using full font-grade [`ResolvedStroke`] parameters.
pub fn expand_stroke(
    path: &BezPath,
    stroke: &ResolvedStroke,
    opts: StrokeExpandOptions,
) -> Vec<BezPath> {
    if !stroke.width.is_finite()
        || !stroke.height.is_finite()
        || !stroke.angle.is_finite()
        || !stroke.position.is_finite()
        || !stroke.miter_limit.is_finite()
        || stroke.width <= 0.0
        || stroke.height <= 0.0
        || path.is_empty()
    {
        return Vec::new();
    }
    let ratio = stroke.height / stroke.width;
    let is_elliptical = (ratio - 1.0).abs() > 1e-6 || stroke.angle.abs() > 1e-6;
    let (to_pen, from_pen) = if is_elliptical {
        let rad = stroke.angle.to_radians();
        let from_pen = Affine::rotate(rad) * Affine::scale_non_uniform(1.0, ratio);
        let to_pen = Affine::scale_non_uniform(1.0, 1.0 / ratio) * Affine::rotate(-rad);
        (to_pen, from_pen)
    } else {
        (Affine::IDENTITY, Affine::IDENTITY)
    };
    let pen_path = if is_elliptical {
        to_pen * path.clone()
    } else {
        path.clone()
    };
    let pos = stroke.position.clamp(-1.0, 1.0);
    let closed = path_is_closed(&pen_path);
    let tolerance = opts.tolerance.clamp(0.01, 2.0);
    let pen_expanded = if closed && pos.abs() > 1e-6 {
        // Asymmetric inside/outside stroke on a closed contour:
        // outer = offset(d + w/2), inner = offset(d - w/2), band = outer \ inner.
        let shift = pos * (stroke.width * 0.5);
        let outer_delta = shift + stroke.width * 0.5;
        let inner_delta = shift - stroke.width * 0.5;
        let outer = offset_single_closed(&pen_path, outer_delta, stroke, tolerance);
        let inner = offset_single_closed(&pen_path, inner_delta, stroke, tolerance);
        match (outer, inner) {
            (Some(outer), Some(inner)) => linesweeper::binary_op(
                &outer,
                &inner,
                linesweeper::FillRule::NonZero,
                linesweeper::BinaryOp::Difference,
            )
            .ok()
            .map(|res| {
                let mut combined = BezPath::new();
                for contour in res.contours() {
                    combined.extend(contour.path.elements().iter().copied());
                }
                combined
            })
            .unwrap_or_else(|| {
                let kstyle = kurbo::Stroke::new(stroke.width)
                    .with_start_cap(cap_to_kurbo(stroke.start_cap))
                    .with_end_cap(cap_to_kurbo(stroke.end_cap))
                    .with_join(join_to_kurbo(stroke.join))
                    .with_miter_limit(stroke.miter_limit);
                kurbo::stroke(
                    pen_path.elements().iter().copied(),
                    &kstyle,
                    &kurbo::StrokeOpts::default(),
                    tolerance,
                )
            }),
            _ => BezPath::new(),
        }
    } else {
        let work_path = if !closed && pos.abs() > 1e-6 {
            offset_open_centerline(&pen_path, pos * (stroke.width * 0.5), tolerance)
        } else {
            pen_path
        };
        let kstyle = kurbo::Stroke::new(stroke.width)
            .with_start_cap(cap_to_kurbo(stroke.start_cap))
            .with_end_cap(cap_to_kurbo(stroke.end_cap))
            .with_join(join_to_kurbo(stroke.join))
            .with_miter_limit(stroke.miter_limit);
        kurbo::stroke(
            work_path.elements().iter().copied(),
            &kstyle,
            &kurbo::StrokeOpts::default(),
            tolerance,
        )
    };
    let world = if is_elliptical {
        from_pen * pen_expanded
    } else {
        pen_expanded
    };
    let do_remove_overlap = opts.remove_overlap.unwrap_or(stroke.remove_overlap);
    let cleaned = if do_remove_overlap {
        union_clean_path(&world).unwrap_or(world)
    } else {
        world
    };
    split_subpaths(&cleaned)
        .iter()
        .map(|sub| finish_closed_path(sub, opts.round_coords))
        .filter(|sub| !sub.is_empty())
        .collect()
}

/// Expand all stroked contours in a mixed glyph (stroked centerlines + regular filled contours)
/// and union overlapping strokes into one clean non-overlapping [`BezPath`].
///
/// Unstroked open helper contours are skipped; unstroked closed contours are preserved (and
/// optionally unioned with expanded strokes when `opts.merge_filled_with_strokes` is `true`).
pub fn expand_and_merge_strokes(
    items: &[(&BezPath, Option<&ResolvedStroke>)],
    opts: StrokeExpandOptions,
) -> BezPath {
    let mut mergeable_strokes = BezPath::new();
    let mut unmerged_strokes = BezPath::new();
    let mut filled = BezPath::new();
    let mut round_merged = false;

    for &(path, stroke) in items {
        if path.is_empty() {
            continue;
        }
        match stroke {
            Some(resolved) => {
                let use_union = opts.remove_overlap.unwrap_or(resolved.remove_overlap);
                if use_union {
                    // Expand without per-contour union or rounding when running one combined union.
                    let per_contour = StrokeExpandOptions {
                        remove_overlap: Some(false),
                        round_coords: false,
                        tolerance: opts.tolerance,
                        merge_filled_with_strokes: false,
                    };
                    round_merged |= opts.round_coords;
                    for sub in expand_stroke(path, resolved, per_contour) {
                        mergeable_strokes.extend(sub.elements().iter().copied());
                    }
                } else {
                    let per_contour = StrokeExpandOptions {
                        remove_overlap: Some(false),
                        ..opts
                    };
                    for sub in expand_stroke(path, resolved, per_contour) {
                        unmerged_strokes.extend(sub.elements().iter().copied());
                    }
                }
            }
            None => {
                if path_is_closed(path) {
                    filled.extend(path.elements().iter().copied());
                }
            }
        }
    }

    let mut out = BezPath::new();
    if opts.merge_filled_with_strokes {
        let mut all = mergeable_strokes;
        all.extend(filled.elements().iter().copied());
        if !all.is_empty() {
            let merged = union_clean_path(&all).unwrap_or(all);
            for sub in split_subpaths(&merged) {
                let cleaned = finish_closed_path(&sub, round_merged);
                out.extend(cleaned.elements().iter().copied());
            }
        }
        out.extend(unmerged_strokes.elements().iter().copied());
    } else {
        if !mergeable_strokes.is_empty() {
            let merged = union_clean_path(&mergeable_strokes).unwrap_or(mergeable_strokes);
            for sub in split_subpaths(&merged) {
                let cleaned = finish_closed_path(&sub, round_merged);
                out.extend(cleaned.elements().iter().copied());
            }
        }
        out.extend(unmerged_strokes.elements().iter().copied());
        out.extend(filled.elements().iter().copied());
    }
    out
}

/// Convert a [`BezPath`] of closed subpaths into canonical `lilufo` [`Contour`]s and [`ContourRows`]
/// with outer (`ccw`) / counter (`cw`) winding and parent contour linkage resolved.
pub fn bezpath_to_contours(path: &BezPath) -> (Vec<Contour>, ContourRows) {
    let mut subpaths: Vec<BezPath> = split_subpaths(path)
        .into_iter()
        .filter(|sub| !sub.is_empty() && sub.area().abs() > 1e-6)
        .map(|mut sub| {
            if !path_is_closed(&sub) {
                sub.close_path();
            }
            sub
        })
        .collect();

    if subpaths.is_empty() {
        return (Vec::new(), ContourRows::new());
    }

    let n = subpaths.len();
    let areas: Vec<f64> = subpaths.iter().map(|s| s.area()).collect();
    let bboxes: Vec<kurbo::Rect> = subpaths.iter().map(|s| s.bounding_box()).collect();

    // Determine nesting depth and parent for every closed subpath.
    let mut is_counter = vec![false; n];
    let mut parent_raw: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        let probe = subpath_probe_point(&subpaths[i]);
        let mut enclosing: Vec<usize> = Vec::new();
        if let Some(pt) = probe {
            for j in 0..n {
                if j != i
                    && areas[j].abs() > areas[i].abs() + 1e-3
                    && bboxes[j].contains(pt)
                    && subpaths[j].winding(pt) != 0
                {
                    enclosing.push(j);
                }
            }
        }
        let counter = enclosing.len() % 2 == 1;
        is_counter[i] = counter;
        if counter {
            parent_raw[i] = enclosing
                .into_iter()
                .min_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()));
        }

        // In Y-up font coordinates, `kurbo::BezPath::area()` is positive for CCW and negative for CW.
        let want_ccw = !counter;
        let cur_ccw = areas[i] > 0.0;
        if want_ccw != cur_ccw {
            subpaths[i] = subpaths[i].reverse_subpaths();
        }
    }

    // Order in Canonical Contour Normal Form: outers by (min_y, min_x), each followed by its counters.
    let cmp_bbox = |&a: &usize, &b: &usize| {
        bboxes[a]
            .y0
            .total_cmp(&bboxes[b].y0)
            .then_with(|| bboxes[a].x0.total_cmp(&bboxes[b].x0))
            .then_with(|| a.cmp(&b))
    };
    let mut outers: Vec<usize> = (0..n).filter(|&i| !is_counter[i]).collect();
    outers.sort_by(cmp_bbox);

    let mut ordered: Vec<usize> = Vec::with_capacity(n);
    let mut visited = vec![false; n];
    for o in outers {
        ordered.push(o);
        visited[o] = true;
        let mut children: Vec<usize> = (0..n)
            .filter(|&c| is_counter[c] && parent_raw[c] == Some(o))
            .collect();
        children.sort_by(cmp_bbox);
        for c in children {
            ordered.push(c);
            visited[c] = true;
        }
    }
    let mut remaining: Vec<usize> = (0..n).filter(|&i| !visited[i]).collect();
    remaining.sort_by(cmp_bbox);
    ordered.extend(remaining);

    let mut raw_to_id: BTreeMap<usize, String> = BTreeMap::new();
    for (out_idx, &raw_idx) in ordered.iter().enumerate() {
        raw_to_id.insert(raw_idx, format!("c{out_idx}"));
    }

    let mut contours = Vec::with_capacity(ordered.len());
    let mut rows = ContourRows::new();

    for &raw_idx in &ordered {
        let cid = raw_to_id[&raw_idx].clone();
        let role = if is_counter[raw_idx] {
            ContourRole::Counter
        } else {
            ContourRole::Outer
        };
        let winding = if is_counter[raw_idx] {
            Winding::Cw
        } else {
            Winding::Ccw
        };
        let parent = parent_raw[raw_idx].and_then(|p| raw_to_id.get(&p).cloned());
        if let Some((segments, seg_rows)) = closed_subpath_to_segments(&subpaths[raw_idx]) {
            contours.push(Contour {
                id: cid.clone(),
                role,
                parent,
                winding,
                stroke: None,
                segments,
            });
            rows.insert(cid, seg_rows);
        }
    }

    (contours, rows)
}

fn subpath_probe_point(sub: &BezPath) -> Option<Point> {
    if let Some(seg) = sub.segments().next() {
        return Some(seg.eval(0.5));
    }
    sub.elements().iter().find_map(|el| match *el {
        PathEl::MoveTo(p) => Some(p),
        _ => None,
    })
}

type SegmentRows = BTreeMap<String, Vec<[f64; 2]>>;

fn closed_subpath_to_segments(sub: &BezPath) -> Option<(Vec<Segment>, SegmentRows)> {
    let mut path_segs: Vec<PathSeg> = sub
        .segments()
        .filter(|seg| match seg {
            PathSeg::Line(line) => line.p0.distance(line.p1) > 1e-4,
            _ => true,
        })
        .collect();
    if path_segs.is_empty() {
        return None;
    }

    // Rotate closed contour to its canonical start vertex: lowest y, tie-break lowest x (spec §7.3).
    if let Some((best_idx, _)) = path_segs.iter().enumerate().min_by(|(_, a), (_, b)| {
        let pa = a.start();
        let pb = b.start();
        pa.y.total_cmp(&pb.y).then_with(|| pa.x.total_cmp(&pb.x))
    }) {
        path_segs.rotate_left(best_idx);
    }

    let start_pt = path_segs[0].start();
    let mut segments = Vec::with_capacity(path_segs.len() + 1);
    segments.push(Segment::Move {
        id: "n0".to_owned(),
        to: [start_pt.x, start_pt.y],
        attrs: None,
    });

    let last_idx = path_segs.len() - 1;
    let mut node_idx = 1usize;
    let mut closed = false;

    for (idx, seg) in path_segs.into_iter().enumerate() {
        let is_last = idx == last_idx;
        match seg {
            PathSeg::Line(line) => {
                if is_last && line.p1.distance(start_pt) <= 1e-3 {
                    segments.push(Segment::Close);
                    closed = true;
                } else {
                    segments.push(Segment::Line {
                        id: format!("n{node_idx}"),
                        to: [line.p1.x, line.p1.y],
                        attrs: None,
                    });
                    node_idx += 1;
                }
            }
            PathSeg::Quad(quad) => {
                if is_last && quad.p2.distance(start_pt) <= 1e-3 {
                    segments.push(Segment::CloseQuad {
                        controls: vec![[quad.p1.x, quad.p1.y]],
                    });
                    closed = true;
                } else {
                    segments.push(Segment::Quad {
                        id: format!("n{node_idx}"),
                        controls: vec![[quad.p1.x, quad.p1.y]],
                        to: [quad.p2.x, quad.p2.y],
                        attrs: None,
                    });
                    node_idx += 1;
                }
            }
            PathSeg::Cubic(cubic) => {
                if is_last && cubic.p3.distance(start_pt) <= 1e-3 {
                    segments.push(Segment::CloseCubic {
                        c1: [cubic.p1.x, cubic.p1.y],
                        c2: [cubic.p2.x, cubic.p2.y],
                    });
                    closed = true;
                } else {
                    segments.push(Segment::Cubic {
                        id: format!("n{node_idx}"),
                        c1: [cubic.p1.x, cubic.p1.y],
                        c2: [cubic.p2.x, cubic.p2.y],
                        to: [cubic.p3.x, cubic.p3.y],
                        attrs: None,
                    });
                    node_idx += 1;
                }
            }
        }
    }

    if !closed {
        segments.push(Segment::Close);
    }

    let mut seg_rows = BTreeMap::new();
    for seg in &segments {
        if let Some(key) = seg.sample_key() {
            seg_rows.insert(key.to_owned(), seg.coords());
        }
    }

    Some((segments, seg_rows))
}

/// Structural topology signature for checking interpolation compatibility across masters.
pub fn contours_topology_signature(contours: &[Contour]) -> Vec<Vec<u8>> {
    contours
        .iter()
        .map(|c| {
            c.segments
                .iter()
                .map(|seg| match seg {
                    Segment::Move { .. } => 0,
                    Segment::Line { .. } => 1,
                    Segment::Quad { controls, .. } => 10 + controls.len().min(100) as u8,
                    Segment::Cubic { .. } => 2,
                    Segment::Hyper { .. } => 3,
                    Segment::Close => 4,
                    Segment::CloseCubic { .. } => 5,
                    Segment::CloseQuad { controls } => 120 + controls.len().min(100) as u8,
                    Segment::QuadRing { .. } => 6,
                })
                .collect()
        })
        .collect()
}

impl EvaluatedGlyph {
    /// Whether any contour in this evaluated glyph carries a resolved live stroke.
    pub fn has_stroked_contours(&self) -> bool {
        self.contours.iter().any(|c| c.stroke.is_some())
    }

    /// Expand any live-stroked contours into closed filled outlines and combine them with
    /// closed unstroked contours (skipping unstroked open helper contours).
    ///
    /// When `remove_overlap` is `true`, expanded strokes and closed unstroked contours are
    /// unioned via `linesweeper` (`FillRule::NonZero`, `BinaryOp::Union`).
    pub fn to_expanded_bezpath(&self, remove_overlap: bool) -> BezPath {
        self.to_expanded_bezpath_with_options(StrokeExpandOptions {
            remove_overlap: Some(remove_overlap),
            round_coords: false,
            tolerance: 0.25,
            merge_filled_with_strokes: remove_overlap,
        })
    }

    /// Expand live-stroked contours and combine with closed unstroked contours using explicit
    /// [`StrokeExpandOptions`].
    pub fn to_expanded_bezpath_with_options(&self, opts: StrokeExpandOptions) -> BezPath {
        let items: Vec<(&BezPath, Option<&ResolvedStroke>)> = self
            .contours
            .iter()
            .map(|c| (&c.path, c.stroke.as_ref()))
            .collect();
        expand_and_merge_strokes(&items, opts)
    }

    /// Expand live-stroked contours into closed `lilufo` [`Contour`]s and [`ContourRows`]
    /// suitable for static/variable UFO or OpenType compilation.
    pub fn expand_strokes_to_contours(
        &self,
        opts: StrokeExpandOptions,
    ) -> (Vec<Contour>, ContourRows) {
        let expanded = self.to_expanded_bezpath_with_options(opts);
        bezpath_to_contours(&expanded)
    }
}

/// Expand stroked contours across a slice of evaluated masters for one glyph (`evals[0]` is
/// the default master), ensuring interpolation-compatible closed contour topology across all
/// masters for OpenType `glyf`/`gvar`/`CFF2` compilation.
pub fn expand_stroked_glyph_masters(evals: &[EvaluatedGlyph]) -> Vec<(Vec<Contour>, ContourRows)> {
    if evals.is_empty() {
        return Vec::new();
    }
    let default_opts = StrokeExpandOptions::default();
    let merged: Vec<(Vec<Contour>, ContourRows)> = evals
        .iter()
        .map(|e| e.expand_strokes_to_contours(default_opts))
        .collect();
    if merged.len() <= 1 {
        return merged;
    }
    let sig0 = contours_topology_signature(&merged[0].0);
    if merged
        .iter()
        .skip(1)
        .all(|(cs, _)| contours_topology_signature(cs) == sig0)
    {
        return merged;
    }

    // If overlap-removed masters share the same contour count/winding, harmonize differing
    // adaptive curve segment counts via exact cubic de Casteljau subdivision so variable stroke
    // weights interpolate cleanly in `gvar` instead of collapsing to the default master.
    if let Some(harmonized) = harmonize_master_contours_exact(&merged) {
        return harmonized;
    }

    // Retry without overlap union so crossing straight strokes can interpolate cleanly across masters.
    let unmerged_opts = StrokeExpandOptions {
        remove_overlap: Some(false),
        ..default_opts
    };
    let unmerged: Vec<(Vec<Contour>, ContourRows)> = evals
        .iter()
        .map(|e| e.expand_strokes_to_contours(unmerged_opts))
        .collect();
    let raw_sig0 = contours_topology_signature(&unmerged[0].0);
    if unmerged
        .iter()
        .skip(1)
        .all(|(cs, _)| contours_topology_signature(cs) == raw_sig0)
    {
        return unmerged;
    }
    if let Some(harmonized) = harmonize_master_contours_exact(&unmerged) {
        return harmonized;
    }

    // Final fail-safe: pin every master to the default master's overlap-removed closed outlines
    // so downstream compilers (`fontc`) emit valid closed contours instead of failing interpolation.
    vec![merged[0].clone(); evals.len()]
}

/// Harmonize closed contours across masters when adaptive stroke expansion yields different
/// segment counts or mixed line/cubic segment types, elevating each contour to exact `CubicBez`
/// segments and subdividing the longest segments via de Casteljau until every master has
/// identical topology with zero geometric approximation error.
fn harmonize_master_contours_exact(
    masters: &[(Vec<Contour>, ContourRows)],
) -> Option<Vec<(Vec<Contour>, ContourRows)>> {
    let first_contours = &masters.first()?.0;
    let contour_count = first_contours.len();
    if contour_count == 0 {
        return None;
    }
    for (cs, _) in masters.iter().skip(1) {
        if cs.len() != contour_count {
            return None;
        }
        for (a, b) in first_contours.iter().zip(cs.iter()) {
            if a.role != b.role || a.winding != b.winding {
                return None;
            }
        }
    }

    // Convert every `(master, contour)` into its exact closed cubic chain.
    let mut per_master_cubics: Vec<Vec<Vec<CubicBez>>> = Vec::with_capacity(masters.len());
    for (cs, _) in masters {
        let mut master_chains = Vec::with_capacity(contour_count);
        for c in cs {
            let chain = contour_to_exact_cubics(c)?;
            if chain.is_empty() {
                return None;
            }
            master_chains.push(chain);
        }
        per_master_cubics.push(master_chains);
    }

    // Subdivide each contour chain across masters to match the max cubic count for that contour.
    for c_idx in 0..contour_count {
        let target_len = per_master_cubics
            .iter()
            .map(|m| m[c_idx].len())
            .max()
            .unwrap_or(0);
        if target_len == 0 || target_len > 256 {
            return None;
        }
        for m_chains in &mut per_master_cubics {
            let chain = &mut m_chains[c_idx];
            while chain.len() < target_len {
                let (split_idx, _) = chain
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.arclen(1e-3).total_cmp(&b.arclen(1e-3)))?;
                let (left, right) = chain[split_idx].subdivide();
                chain[split_idx] = left;
                chain.insert(split_idx + 1, right);
            }
        }
    }

    let mut out = Vec::with_capacity(masters.len());
    for (m_idx, (orig_cs, _)) in masters.iter().enumerate() {
        let mut new_cs = Vec::with_capacity(contour_count);
        let mut new_rows = ContourRows::new();
        for (c_idx, orig_c) in orig_cs.iter().enumerate() {
            let chain = &per_master_cubics[m_idx][c_idx];
            let (segments, seg_rows) = exact_cubics_to_segments(chain);
            new_cs.push(Contour {
                id: orig_c.id.clone(),
                role: orig_c.role,
                parent: orig_c.parent.clone(),
                winding: orig_c.winding,
                stroke: None,
                segments,
            });
            new_rows.insert(orig_c.id.clone(), seg_rows);
        }
        out.push((new_cs, new_rows));
    }
    Some(out)
}

fn contour_to_exact_cubics(contour: &Contour) -> Option<Vec<CubicBez>> {
    let mut cubics = Vec::new();
    let mut start: Option<Point> = None;
    let mut cur: Option<Point> = None;
    let line_to_cubic = |p0: Point, p1: Point| -> CubicBez {
        CubicBez::new(p0, p0.lerp(p1, 1.0 / 3.0), p0.lerp(p1, 2.0 / 3.0), p1)
    };

    for seg in &contour.segments {
        match seg {
            Segment::Move { to, .. } => {
                let p = Point::new(to[0], to[1]);
                start = Some(p);
                cur = Some(p);
            }
            Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
                let p0 = cur?;
                let p1 = Point::new(to[0], to[1]);
                cubics.push(line_to_cubic(p0, p1));
                cur = Some(p1);
            }
            Segment::Cubic { c1, c2, to, .. } => {
                let p0 = cur?;
                let p3 = Point::new(to[0], to[1]);
                cubics.push(CubicBez::new(
                    p0,
                    Point::new(c1[0], c1[1]),
                    Point::new(c2[0], c2[1]),
                    p3,
                ));
                cur = Some(p3);
            }
            Segment::Quad { controls, to, .. } => {
                let mut p0 = cur?;
                let end = Point::new(to[0], to[1]);
                if controls.is_empty() {
                    cubics.push(line_to_cubic(p0, end));
                } else {
                    for i in 0..controls.len() - 1 {
                        let c = Point::new(controls[i][0], controls[i][1]);
                        let next = controls[i + 1];
                        let implied = Point::new(0.5 * (c.x + next[0]), 0.5 * (c.y + next[1]));
                        cubics.push(kurbo::QuadBez::new(p0, c, implied).raise());
                        p0 = implied;
                    }
                    let last = controls[controls.len() - 1];
                    cubics.push(kurbo::QuadBez::new(p0, Point::new(last[0], last[1]), end).raise());
                }
                cur = Some(end);
            }
            Segment::Close => {
                let p0 = cur?;
                let p1 = start?;
                if p0.distance(p1) > 1e-4 {
                    cubics.push(line_to_cubic(p0, p1));
                }
                cur = Some(p1);
            }
            Segment::CloseCubic { c1, c2 } => {
                let p0 = cur?;
                let p3 = start?;
                cubics.push(CubicBez::new(
                    p0,
                    Point::new(c1[0], c1[1]),
                    Point::new(c2[0], c2[1]),
                    p3,
                ));
                cur = Some(p3);
            }
            Segment::CloseQuad { controls } => {
                let mut p0 = cur?;
                let end = start?;
                if controls.is_empty() {
                    if p0.distance(end) > 1e-4 {
                        cubics.push(line_to_cubic(p0, end));
                    }
                } else {
                    for i in 0..controls.len() - 1 {
                        let c = Point::new(controls[i][0], controls[i][1]);
                        let next = controls[i + 1];
                        let implied = Point::new(0.5 * (c.x + next[0]), 0.5 * (c.y + next[1]));
                        cubics.push(kurbo::QuadBez::new(p0, c, implied).raise());
                        p0 = implied;
                    }
                    let last = controls[controls.len() - 1];
                    cubics.push(kurbo::QuadBez::new(p0, Point::new(last[0], last[1]), end).raise());
                }
                cur = Some(end);
            }
            Segment::QuadRing { .. } => return None,
        }
    }
    Some(cubics)
}

fn exact_cubics_to_segments(chain: &[CubicBez]) -> (Vec<Segment>, SegmentRows) {
    let start = chain[0].p0;
    let mut segments = Vec::with_capacity(chain.len() + 1);
    segments.push(Segment::Move {
        id: "n0".to_owned(),
        to: [start.x, start.y],
        attrs: None,
    });
    let last_idx = chain.len() - 1;
    for (idx, c) in chain.iter().enumerate() {
        if idx == last_idx {
            segments.push(Segment::CloseCubic {
                c1: [c.p1.x, c.p1.y],
                c2: [c.p2.x, c.p2.y],
            });
        } else {
            segments.push(Segment::Cubic {
                id: format!("n{}", idx + 1),
                c1: [c.p1.x, c.p1.y],
                c2: [c.p2.x, c.p2.y],
                to: [c.p3.x, c.p3.y],
                attrs: None,
            });
        }
    }
    let mut seg_rows = BTreeMap::new();
    for seg in &segments {
        if let Some(key) = seg.sample_key() {
            seg_rows.insert(key.to_owned(), seg.coords());
        }
    }
    (segments, seg_rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monoline(width: f64) -> ResolvedStroke {
        ResolvedStroke {
            width,
            height: width,
            angle: 0.0,
            position: 0.0,
            start_cap: StrokeCap::Round,
            end_cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            remove_overlap: true,
        }
    }

    fn ccw_square() -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((100.0, 0.0));
        p.line_to((100.0, 100.0));
        p.line_to((0.0, 100.0));
        p.close_path();
        p
    }

    #[test]
    fn kurbo_area_sign_is_positive_for_ccw_in_y_up() {
        let sq = ccw_square();
        assert!(
            sq.area() > 0.0,
            "expected positive area for CCW square in Y-up, got {}",
            sq.area()
        );
    }

    #[test]
    fn expand_stroke_monoline_caps_nib_position_and_union() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((100.0, 0.0));

        // Monoline round caps: 100 + 20 + 20 = 140 wide, 40 tall.
        let out = expand_stroke(&line, &monoline(40.0), StrokeExpandOptions::default());
        assert_eq!(out.len(), 1);
        let bbox = out[0].bounding_box();
        assert!((bbox.width() - 140.0).abs() <= 2.0);
        assert!((bbox.height() - 40.0).abs() <= 2.0);

        // Independent start (Butt) and end (Round) caps -> x in [0, 120].
        let cap_stroke = ResolvedStroke {
            start_cap: StrokeCap::Butt,
            end_cap: StrokeCap::Round,
            ..monoline(40.0)
        };
        let cap_out = expand_stroke(&line, &cap_stroke, StrokeExpandOptions::default());
        let cap_box = cap_out[0].bounding_box();
        assert!((cap_box.x0 - 0.0).abs() <= 1.0);
        assert!((cap_box.x1 - 120.0).abs() <= 1.0);
        assert!((cap_box.height() - 40.0).abs() <= 1.0);

        // Elliptical calligraphic nib (width=80, height=20, angle=0) on horizontal line -> 180x20.
        let nib_stroke = ResolvedStroke {
            width: 80.0,
            height: 20.0,
            angle: 0.0,
            ..monoline(80.0)
        };
        let nib_out = expand_stroke(&line, &nib_stroke, StrokeExpandOptions::default());
        let nib_box = nib_out[0].bounding_box();
        assert!((nib_box.height() - 20.0).abs() <= 2.0);
        assert!((nib_box.width() - 180.0).abs() <= 2.0);

        // Closed square with inside stroke (position = -1.0, width = 20): outer + inner counter.
        let inside_stroke = ResolvedStroke {
            position: -1.0,
            join: StrokeJoin::Miter,
            ..monoline(20.0)
        };
        let inside_out = expand_stroke(
            &ccw_square(),
            &inside_stroke,
            StrokeExpandOptions::default(),
        );
        assert_eq!(inside_out.len(), 2, "outer and inner ring contours");
        let mut combined = BezPath::new();
        for p in &inside_out {
            combined.extend(p.elements().iter().copied());
        }
        let (contours, rows) = bezpath_to_contours(&combined);
        assert_eq!(contours.len(), 2);
        assert_eq!(contours[0].role, ContourRole::Outer);
        assert_eq!(contours[0].winding, Winding::Ccw);
        assert_eq!(contours[1].role, ContourRole::Counter);
        assert_eq!(contours[1].winding, Winding::Cw);
        assert_eq!(contours[1].parent.as_deref(), Some(contours[0].id.as_str()));
        assert_eq!(rows.len(), 2);

        // Crossing '+' strokes unioned via expand_and_merge_strokes produce 1 non-overlapping contour.
        let mut v_bar = BezPath::new();
        v_bar.move_to((384.0, 144.0));
        v_bar.line_to((384.0, 624.0));
        let mut h_bar = BezPath::new();
        h_bar.move_to((144.0, 384.0));
        h_bar.line_to((624.0, 384.0));
        let stroke = monoline(72.0);
        let merged = expand_and_merge_strokes(
            &[(&v_bar, Some(&stroke)), (&h_bar, Some(&stroke))],
            StrokeExpandOptions::icon(),
        );
        assert_eq!(split_subpaths(&merged).len(), 1);
        assert_eq!(merged.winding(Point::new(384.0, 384.0)).abs(), 1);
    }
}
