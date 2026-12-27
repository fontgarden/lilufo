//! Exact OpenType `VariationModel`, sparse delta, and Higher-Order Interpolation (HOI) evaluator.

use std::collections::{BTreeMap, BTreeSet};

use kurbo::{BezPath, Point};

use crate::model::axes::tent_scalar;
use crate::model::hoi::{
    HandlePolicy, TrajectoryCurve, TrajectoryFrame, catmull_rom_hermite_controls, chord_to_world,
    circular_arc_deviation, evaluate_multi_axis_deviation, nonlinear_deviations,
    quad_to_cubic_controls,
};
use crate::model::{
    AxesDocument, Contour, CoordMap, Document, Glyph, KerningTable, ResolvedStroke, Sample,
    SampleInterpolation, Segment, StyleInfo, TangentAxis, TangentConstraint, VarcComponent,
};

/// Raw evaluated coordinate rows (`contour_id -> segment_key -> [[x, y], ...]`).
pub type ContourRows = BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>;

/// Result of evaluating a glyph at an arbitrary designspace coordinate.
#[derive(Clone, Debug)]
pub struct EvaluatedGlyph {
    pub width: f64,
    pub v_advance: Option<f64>,
    pub anchors: BTreeMap<String, [f64; 2]>,
    pub components: Vec<VarcComponent>,
    pub contours: Vec<EvaluatedContour>,
    /// Raw evaluated coordinate rows (`contour_id -> segment_key -> [[x, y], ...]`) for exact UFO export.
    pub contour_rows: ContourRows,
}

/// One evaluated contour with exact `kurbo::BezPath`, resolved node positions,
/// and optional resolved live stroke parameters at the query location.
#[derive(Clone, Debug)]
pub struct EvaluatedContour {
    pub id: String,
    pub path: BezPath,
    pub nodes: BTreeMap<String, [f64; 2]>,
    pub stroke: Option<ResolvedStroke>,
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

/// Normalized designspace coordinate map (`axis_tag -> [-1.0, 1.0]`).
pub type NormalizedLoc = BTreeMap<String, f64>;

/// Normalize a user-space coordinate map using the document's `axes.json` mappings (`avar` v1).
pub fn normalize_location(
    axes: Option<&AxesDocument>,
    origin_loc: &CoordMap,
    user_loc: &CoordMap,
) -> NormalizedLoc {
    let mut out = NormalizedLoc::new();
    if let Some(axes_doc) = axes {
        for axis in &axes_doc.axes {
            let val = user_loc
                .get(&axis.tag)
                .or_else(|| origin_loc.get(&axis.tag))
                .copied()
                .unwrap_or(axis.default);
            let n = axis.normalize(val);
            if n.abs() > 1e-9 {
                out.insert(axis.tag.clone(), round_norm(n));
            }
        }
    } else {
        for (tag, &val) in user_loc {
            let orig = origin_loc.get(tag).copied().unwrap_or(0.0);
            if (val - orig).abs() > 1e-9 {
                out.insert(tag.clone(), round_norm(val - orig));
            }
        }
    }
    out
}

fn round_norm(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn loc_key(loc: &NormalizedLoc) -> Vec<(String, i64)> {
    loc.iter()
        .filter(|(_, v)| v.abs() > 1e-9)
        .map(|(k, v)| (k.clone(), (v * 1_000_000.0).round() as i64))
        .collect()
}

/// Evaluate OpenType master tent supports for a set of normalized locations (including empty origin).
///
/// Implements the exact `fontTools.varLib.models.VariationModel` master sort order,
/// axis-range initialization, and largest-ratio multi-axis box splitting algorithm.
pub fn compute_master_supports(
    locations: &[NormalizedLoc],
) -> (Vec<usize>, Vec<BTreeMap<String, [f64; 3]>>) {
    // 1. Collect per-axis value ranges `(min <= 0, max >= 0)` and on-axis point sets.
    let mut axis_ranges: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let mut axis_points: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut on_axis_counts: BTreeMap<String, usize> = BTreeMap::new();

    for loc in locations {
        for (axis, &v) in loc {
            let entry = axis_ranges.entry(axis.clone()).or_insert((0.0, 0.0));
            if v < entry.0 {
                entry.0 = v;
            }
            if v > entry.1 {
                entry.1 = v;
            }
        }
        if loc.len() == 1
            && let Some((axis, &v)) = loc.iter().next()
        {
            *on_axis_counts.entry(axis.clone()).or_insert(0) += 1;
            let pts = axis_points.entry(axis.clone()).or_insert_with(|| vec![0.0]);
            if !pts.iter().any(|&p| (p - v).abs() < 1e-9) {
                pts.push(v);
            }
        }
    }

    // Order axes by decreasing on-axis master count, tie-breaking by tag.
    let mut axis_order: Vec<String> = axis_ranges.keys().cloned().collect();
    axis_order.sort_by(|a, b| {
        let ca = on_axis_counts.get(a).copied().unwrap_or(0);
        let cb = on_axis_counts.get(b).copied().unwrap_or(0);
        cb.cmp(&ca).then_with(|| a.cmp(b))
    });
    let axis_rank: BTreeMap<&str, usize> = axis_order
        .iter()
        .enumerate()
        .map(|(i, a)| (a.as_str(), i))
        .collect();

    // 2. Sort masters by `fontTools.varLib.models.VariationModel.getMasterLocationsSortKeyFunc`:
    //    `(rank, -on_point_count, ordered_axis_indices, ordered_axes, signs, abs_values)`.
    let mut order: Vec<usize> = (0..locations.len()).collect();
    order.sort_by(|&ia, &ib| {
        let sort_key = |loc: &NormalizedLoc| {
            let rank = loc.len();
            let on_point_count = loc
                .iter()
                .filter(|(ax, v)| {
                    axis_points
                        .get(*ax)
                        .is_some_and(|pts| pts.iter().any(|p| (p - **v).abs() < 1e-9))
                })
                .count();
            let mut ordered: Vec<&String> = loc.keys().collect();
            ordered.sort_by_key(|ax| {
                (
                    axis_rank.get(ax.as_str()).copied().unwrap_or(0x10000),
                    (*ax).as_str(),
                )
            });
            let idx_vec: Vec<usize> = ordered
                .iter()
                .map(|ax| axis_rank.get(ax.as_str()).copied().unwrap_or(0x10000))
                .collect();
            let names: Vec<String> = ordered.iter().map(|ax| (*ax).clone()).collect();
            let signs: Vec<i8> = ordered
                .iter()
                .map(|ax| {
                    let v = loc[*ax];
                    if v < 0.0 {
                        -1
                    } else if v > 0.0 {
                        1
                    } else {
                        0
                    }
                })
                .collect();
            let abs_vals: Vec<i64> = ordered
                .iter()
                .map(|ax| (loc[*ax].abs() * 1_000_000.0).round() as i64)
                .collect();
            (
                rank,
                std::cmp::Reverse(on_point_count),
                idx_vec,
                names,
                signs,
                abs_vals,
            )
        };
        sort_key(&locations[ia])
            .cmp(&sort_key(&locations[ib]))
            .then_with(|| ia.cmp(&ib))
    });

    // 3. Initialize full regions and split strictly against earlier same-axis-set masters.
    let mut regions: Vec<BTreeMap<String, [f64; 3]>> = Vec::with_capacity(order.len());
    for &idx in &order {
        let mut region = BTreeMap::new();
        for (axis, &peak) in &locations[idx] {
            let (ax_min, ax_max) = axis_ranges.get(axis).copied().unwrap_or((-1.0, 1.0));
            if peak > 0.0 {
                region.insert(axis.clone(), [0.0, peak, ax_max]);
            } else {
                region.insert(axis.clone(), [ax_min, peak, 0.0]);
            }
        }
        regions.push(region);
    }

    let mut supports: Vec<BTreeMap<String, [f64; 3]>> = Vec::with_capacity(regions.len());
    for i in 0..regions.len() {
        let mut region = regions[i].clone();
        for prev in &regions[..i] {
            // Only masters active on the EXACT same axis set participate.
            if prev.len() != region.len() || !prev.keys().all(|k| region.contains_key(k)) {
                continue;
            }
            // Relevant iff every prev peak sits inside `(lower, upper)` or equals `peak`.
            let relevant = region.iter().all(|(axis, &[lower, peak, upper])| {
                let prev_peak = prev[axis][1];
                (prev_peak - peak).abs() < 1e-12 || (lower < prev_peak && prev_peak < upper)
            });
            if !relevant {
                continue;
            }

            // Split in whichever direction(s) maximize range ratio (keeping ties for symmetry).
            let mut best_axes: Vec<(String, [f64; 3])> = Vec::new();
            let mut best_ratio = -1.0_f64;
            for (axis, &[lower, loc_v, upper]) in &region {
                let val = prev[axis][1];
                let (new_triple, ratio) = if val < loc_v - 1e-12 {
                    let denom = lower - loc_v;
                    if denom.abs() < 1e-12 {
                        continue;
                    }
                    ([val, loc_v, upper], (val - loc_v) / denom)
                } else if val > loc_v + 1e-12 {
                    let denom = upper - loc_v;
                    if denom.abs() < 1e-12 {
                        continue;
                    }
                    ([lower, loc_v, val], (val - loc_v) / denom)
                } else {
                    continue;
                };
                if ratio > best_ratio + 1e-12 {
                    best_axes.clear();
                    best_ratio = ratio;
                    best_axes.push((axis.clone(), new_triple));
                } else if (ratio - best_ratio).abs() <= 1e-12 {
                    best_axes.push((axis.clone(), new_triple));
                }
            }
            for (axis, triple) in best_axes {
                region.insert(axis, triple);
            }
        }
        supports.push(region);
    }

    (order, supports)
}

/// Evaluate one normalized OpenType support box at normalized query `q`.
pub fn support_scalar(support: &BTreeMap<String, [f64; 3]>, q: &NormalizedLoc) -> f64 {
    let mut scalar = 1.0;
    for (axis, &[min, peak, max]) in support {
        let v = q.get(axis).copied().unwrap_or(0.0);
        let s = tent_scalar(min, peak, max, v);
        if s == 0.0 {
            return 0.0;
        }
        scalar *= s;
    }
    scalar
}

/// Compute missing axis-default bracket locations (such as `(wdth=100, wght=700)` when
/// `(wdth=75, wght=700)` and `(wdth=125, wght=700)` exist without an authored center master).
pub fn missing_orthogonal_brackets(
    axes: Option<&AxesDocument>,
    origin_loc: &CoordMap,
    sample_locs: &[CoordMap],
) -> Vec<(CoordMap, usize, usize, f64)> {
    let norms: Vec<NormalizedLoc> = sample_locs
        .iter()
        .map(|loc| normalize_location(axes, origin_loc, loc))
        .collect();
    let existing: BTreeSet<Vec<(String, i64)>> = norms.iter().map(loc_key).collect();

    let mut out = Vec::new();
    let mut added: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();

    for i in 0..norms.len() {
        if norms[i].len() != 2 {
            continue;
        }
        for (drop_axis, &val_i) in &norms[i] {
            if val_i >= 0.0 {
                continue;
            }
            let Some((keep_axis, &keep_val)) = norms[i].iter().find(|(k, _)| *k != drop_axis)
            else {
                continue;
            };
            // Target location has `keep_axis = keep_val` and `drop_axis = 0`.
            let mut target_norm = NormalizedLoc::new();
            target_norm.insert(keep_axis.clone(), keep_val);
            let tkey = loc_key(&target_norm);
            if existing.contains(&tkey) || added.contains(&tkey) {
                continue;
            }
            // Find the opposite-side partner on `drop_axis > 0` with identical `keep_axis`.
            if let Some(j) = norms.iter().position(|n| {
                n.len() == 2
                    && n.get(keep_axis)
                        .is_some_and(|&v| (v - keep_val).abs() < 1e-6)
                    && n.get(drop_axis).is_some_and(|&v| v > 0.0)
            }) {
                let val_j = norms[j][drop_axis];
                let t = (0.0 - val_i) / (val_j - val_i);
                let mut user_loc = origin_loc.clone();
                if let Some(&u_keep) = sample_locs[i].get(keep_axis) {
                    user_loc.insert(keep_axis.clone(), u_keep);
                }
                if let Some(ax) = axes.and_then(|a| a.axis(drop_axis)) {
                    user_loc.insert(drop_axis.clone(), ax.default);
                }
                added.insert(tkey);
                out.push((user_loc, i, j, t));
            }
        }
    }
    out
}

/// Per-component interpolation state supporting both decomposed `VARC` fields and legacy affine matrices.
#[derive(Clone, Debug)]
struct ComponentState {
    use_affine: bool,
    affine: [f64; 6],
    translate: [f64; 2],
    rotate: f64,
    scale: [f64; 2],
    skew: [f64; 2],
    center: [f64; 2],
    location: BTreeMap<String, f64>,
}

impl ComponentState {
    fn from_comp(c: &VarcComponent) -> Self {
        Self {
            use_affine: c.affine.is_some(),
            affine: c.to_affine(),
            translate: c.translate,
            rotate: c.rotate,
            scale: c.scale,
            skew: c.skew,
            center: c.center,
            location: c.location.clone(),
        }
    }

    fn zero_like(&self) -> Self {
        Self {
            use_affine: self.use_affine,
            affine: [0.0; 6],
            translate: [0.0, 0.0],
            rotate: 0.0,
            scale: [0.0, 0.0],
            skew: [0.0, 0.0],
            center: [0.0, 0.0],
            location: self.location.keys().map(|k| (k.clone(), 0.0)).collect(),
        }
    }

    fn lerp(a: &Self, b: &Self, t: f64) -> Self {
        let mut affine = [0.0; 6];
        for k in 0..6 {
            affine[k] = a.affine[k] + t * (b.affine[k] - a.affine[k]);
        }
        let mut location = BTreeMap::new();
        for (k, &va) in &a.location {
            let vb = b.location.get(k).copied().unwrap_or(va);
            location.insert(k.clone(), va + t * (vb - va));
        }
        for (k, &vb) in &b.location {
            if !location.contains_key(k) {
                location.insert(k.clone(), t * vb);
            }
        }
        Self {
            use_affine: a.use_affine || b.use_affine,
            affine,
            translate: [
                a.translate[0] + t * (b.translate[0] - a.translate[0]),
                a.translate[1] + t * (b.translate[1] - a.translate[1]),
            ],
            rotate: a.rotate + t * (b.rotate - a.rotate),
            scale: [
                a.scale[0] + t * (b.scale[0] - a.scale[0]),
                a.scale[1] + t * (b.scale[1] - a.scale[1]),
            ],
            skew: [
                a.skew[0] + t * (b.skew[0] - a.skew[0]),
                a.skew[1] + t * (b.skew[1] - a.skew[1]),
            ],
            center: [
                a.center[0] + t * (b.center[0] - a.center[0]),
                a.center[1] + t * (b.center[1] - a.center[1]),
            ],
            location,
        }
    }

    fn add_scaled(&mut self, d: &Self, w: f64) {
        self.use_affine = self.use_affine || d.use_affine;
        for k in 0..6 {
            self.affine[k] += w * d.affine[k];
        }
        for k in 0..2 {
            self.translate[k] += w * d.translate[k];
            self.scale[k] += w * d.scale[k];
            self.skew[k] += w * d.skew[k];
            self.center[k] += w * d.center[k];
        }
        self.rotate += w * d.rotate;
        for (k, &dv) in &d.location {
            *self.location.entry(k.clone()).or_insert(0.0) += w * dv;
        }
    }
}

/// Snapshot of a full glyph state used as a master in `VariationModel`.
#[derive(Clone, Debug)]
struct MasterState {
    norm: NormalizedLoc,
    width: f64,
    v_advance: Option<f64>,
    anchors: BTreeMap<String, [f64; 2]>,
    components: Vec<ComponentState>,
    rows: BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>,
}

impl MasterState {
    fn from_origin(glyph: &Glyph) -> Self {
        let mut rows = BTreeMap::new();
        for contour in &glyph.origin.contours {
            let mut cmap = BTreeMap::new();
            for seg in &contour.segments {
                if let Some(key) = seg.sample_key() {
                    cmap.insert(key.to_owned(), seg.coords());
                }
            }
            rows.insert(contour.id.clone(), cmap);
        }
        let components = glyph
            .origin
            .components
            .iter()
            .map(ComponentState::from_comp)
            .collect();
        Self {
            norm: NormalizedLoc::new(),
            width: glyph.origin.width,
            v_advance: glyph.origin.v_advance,
            anchors: glyph.origin.anchors.clone(),
            components,
            rows,
        }
    }

    fn from_sample(
        glyph: &Glyph,
        base: &Self,
        sample: &Sample,
        norm: NormalizedLoc,
    ) -> Result<Self, String> {
        let mut state = base.clone();
        state.norm = norm;
        if let Some(w) = sample.width {
            state.width = w;
        }
        if let Some(va) = sample.v_advance {
            state.v_advance = Some(va);
        }
        for (name, pos) in &sample.anchors {
            state.anchors.insert(name.clone(), *pos);
        }
        for (idx, comp) in glyph.origin.components.iter().enumerate() {
            if let Some(override_comp) = sample.components.get(&comp.id) {
                let mut cs = ComponentState::from_comp(override_comp);
                cs.use_affine = state.components[idx].use_affine || override_comp.affine.is_some();
                state.components[idx] = cs;
            }
        }
        for (cid, sample_rows) in &sample.contours {
            let Some(cur_rows) = state.rows.get_mut(cid) else {
                return Err(format!(
                    "sample {:?} references contour {:?} absent from origin",
                    sample.id, cid
                ));
            };
            for (key, pts) in sample_rows {
                let Some(origin_pts) = cur_rows.get(key) else {
                    return Err(format!(
                        "sample {:?} supplies row key {:?} absent from origin contour {:?}",
                        sample.id, key, cid
                    ));
                };
                if pts.len() != origin_pts.len() {
                    return Err(format!(
                        "incompatible arity in sample {:?} contour {:?} key {:?}: expected {}, got {}",
                        sample.id,
                        cid,
                        key,
                        origin_pts.len(),
                        pts.len()
                    ));
                }
                cur_rows.insert(key.clone(), pts.clone());
            }
        }
        Ok(state)
    }

    fn lerp(a: &Self, b: &Self, t: f64, norm: NormalizedLoc) -> Self {
        let mut out = a.clone();
        out.norm = norm;
        out.width = a.width + t * (b.width - a.width);
        out.v_advance = match (a.v_advance, b.v_advance) {
            (Some(va), Some(vb)) => Some(va + t * (vb - va)),
            (Some(va), None) => Some(va),
            (None, Some(vb)) => Some(vb),
            (None, None) => None,
        };
        for (name, pos_a) in &a.anchors {
            if let Some(pos_b) = b.anchors.get(name) {
                out.anchors.insert(
                    name.clone(),
                    [
                        pos_a[0] + t * (pos_b[0] - pos_a[0]),
                        pos_a[1] + t * (pos_b[1] - pos_a[1]),
                    ],
                );
            }
        }
        for (idx, comp_a) in a.components.iter().enumerate() {
            out.components[idx] = ComponentState::lerp(comp_a, &b.components[idx], t);
        }
        for (cid, rows_a) in &a.rows {
            if let Some(rows_b) = b.rows.get(cid)
                && let Some(rows_out) = out.rows.get_mut(cid)
            {
                for (key, pts_a) in rows_a {
                    if let Some(pts_b) = rows_b.get(key)
                        && let Some(pts_out) = rows_out.get_mut(key)
                    {
                        for ((po, pa), pb) in pts_out.iter_mut().zip(pts_a).zip(pts_b) {
                            po[0] = pa[0] + t * (pb[0] - pa[0]);
                            po[1] = pa[1] + t * (pb[1] - pa[1]);
                        }
                    }
                }
            }
        }
        out
    }

    fn add_scaled(&mut self, delta: &Self, weight: f64) {
        self.width += weight * delta.width;
        if let Some(dv) = delta.v_advance {
            *self.v_advance.get_or_insert(0.0) += weight * dv;
        }
        for (name, d) in &delta.anchors {
            if let Some(cur) = self.anchors.get_mut(name) {
                cur[0] += weight * d[0];
                cur[1] += weight * d[1];
            }
        }
        for (cur, d) in self.components.iter_mut().zip(&delta.components) {
            cur.add_scaled(d, weight);
        }
        for (cid, d_rows) in &delta.rows {
            if let Some(cur_rows) = self.rows.get_mut(cid) {
                for (key, d_pts) in d_rows {
                    if let Some(cur_pts) = cur_rows.get_mut(key) {
                        for (c, d) in cur_pts.iter_mut().zip(d_pts) {
                            c[0] += weight * d[0];
                            c[1] += weight * d[1];
                        }
                    }
                }
            }
        }
    }

    fn zero_like(&self) -> Self {
        let mut rows = BTreeMap::new();
        for (cid, cmap) in &self.rows {
            let mut zmap = BTreeMap::new();
            for (k, pts) in cmap {
                zmap.insert(k.clone(), vec![[0.0, 0.0]; pts.len()]);
            }
            rows.insert(cid.clone(), zmap);
        }
        Self {
            norm: NormalizedLoc::new(),
            width: 0.0,
            v_advance: self.v_advance.map(|_| 0.0),
            anchors: self
                .anchors
                .keys()
                .map(|k| (k.clone(), [0.0, 0.0]))
                .collect(),
            components: self
                .components
                .iter()
                .map(ComponentState::zero_like)
                .collect(),
            rows,
        }
    }
}

/// Evaluate a glyph at user-space coordinates `at`, applying the full OpenType `VariationModel`,
/// sparse regional `deltas`, and multi-axis HOI `trajectories`.
pub fn evaluate_glyph(
    doc: &Document,
    style_name: Option<&str>,
    glyph_name: &str,
    at: &CoordMap,
) -> Result<EvaluatedGlyph, String> {
    evaluate_glyph_with_options(doc, style_name, glyph_name, at, true)
}

/// Evaluate a glyph at user-space coordinates `at`, optionally skipping HOI nonlinear deviations
/// (`trajectories` and `hoi_pass_through` splines) when `apply_hoi` is `false`.
pub fn evaluate_glyph_with_options(
    doc: &Document,
    style_name: Option<&str>,
    glyph_name: &str,
    at: &CoordMap,
    apply_hoi: bool,
) -> Result<EvaluatedGlyph, String> {
    let entries = doc.style_entries();
    let (_, style_info, _, glyphs) = match style_name {
        Some(want) => entries
            .into_iter()
            .find(|(k, _, _, _)| *k == want)
            .ok_or_else(|| format!("style {want:?} not found"))?,
        None => entries
            .into_iter()
            .next()
            .ok_or_else(|| "document defines no styles".to_owned())?,
    };
    let glyph = glyphs
        .get(glyph_name)
        .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
    let active_axes = style_info.axes.as_ref().or(doc.axes.as_ref());
    let style_stroke = evaluate_style_stroke(style_info, active_axes, at)?;
    evaluate_glyph_inner(glyph, active_axes, style_stroke.as_ref(), at, apply_hoi)
}

/// Evaluate a style's default stroke across `style.stroke_samples` at user-space location `at`.
pub fn evaluate_style_stroke(
    style: &StyleInfo,
    axes: Option<&AxesDocument>,
    at: &CoordMap,
) -> Result<Option<ResolvedStroke>, String> {
    let Some(base_spec) = style.default_stroke.as_ref() else {
        return Ok(None);
    };
    let Some(base) = base_spec.resolve(None) else {
        return Ok(None);
    };
    if style.stroke_samples.is_empty() {
        return Ok(Some(base));
    }
    let default_loc = axes.map(AxesDocument::default_location).unwrap_or_default();
    let mut query = default_loc.clone();
    for (k, v) in at {
        query.insert(k.clone(), *v);
    }
    let query_norm = normalize_location(axes, &default_loc, &query);

    let mut samples: Vec<(NormalizedLoc, [f64; 4])> = Vec::new();
    samples.push((
        NormalizedLoc::new(),
        [base.width, base.height, base.angle, base.position],
    ));
    for sample in &style.stroke_samples {
        let loc = sample.at.resolve(axes)?;
        let norm = normalize_location(axes, &default_loc, &loc);
        let width = sample.width.unwrap_or(base.width);
        let height = sample.height.unwrap_or_else(|| {
            if sample.width.is_some() {
                width
            } else {
                base.height
            }
        });
        let angle = sample.angle.unwrap_or(base.angle);
        let position = sample.position.unwrap_or(base.position);
        samples.push((norm, [width, height, angle, position]));
    }
    let [width, height, angle, position] = interpolate_stroke_quad(&samples, &query_norm);
    Ok(Some(ResolvedStroke {
        width: width.max(0.01),
        height: height.max(0.01),
        angle,
        position: position.clamp(-1.0, 1.0),
        ..base
    }))
}

fn interpolate_stroke_quad(
    samples: &[(NormalizedLoc, [f64; 4])],
    query: &NormalizedLoc,
) -> [f64; 4] {
    if samples.len() <= 1 {
        return samples.first().map_or([0.0; 4], |s| s.1);
    }
    let norms: Vec<NormalizedLoc> = samples.iter().map(|(n, _)| n.clone()).collect();
    let (order, supports) = compute_master_supports(&norms);
    let mut deltas: Vec<[f64; 4]> = Vec::with_capacity(order.len());
    for (pos_i, &idx_i) in order.iter().enumerate() {
        let mut d = samples[idx_i].1;
        for pos_j in 0..pos_i {
            let s = support_scalar(&supports[pos_j], &norms[idx_i]);
            if s != 0.0 {
                for c in 0..4 {
                    d[c] -= s * deltas[pos_j][c];
                }
            }
        }
        deltas.push(d);
    }
    let mut out = [0.0; 4];
    for (pos, delta) in deltas.iter().enumerate() {
        let w = support_scalar(&supports[pos], query);
        if w != 0.0 {
            for c in 0..4 {
                out[c] += w * delta[c];
            }
        }
    }
    out
}

/// Evaluate a directional kerning table at user-space coordinates `at`.
pub fn evaluate_kerning(
    axes: Option<&AxesDocument>,
    table: &KerningTable,
    at: &CoordMap,
) -> Result<BTreeMap<(String, String), f64>, String> {
    let default_loc = axes.map(AxesDocument::default_location).unwrap_or_default();
    let mut query = default_loc.clone();
    for (k, v) in at {
        query.insert(k.clone(), *v);
    }
    let query_norm = normalize_location(axes, &default_loc, &query);

    let mut out = BTreeMap::new();
    for pair in &table.pairs {
        let mut user_locs: Vec<CoordMap> = Vec::new();
        let mut norms: Vec<NormalizedLoc> = Vec::new();
        let mut vals: Vec<f64> = Vec::new();
        let mut has_origin = false;

        for (loc_key_str, &val) in &pair.2 {
            let loc = resolve_kerning_location_key(loc_key_str, axes)?;
            let norm = normalize_location(axes, &default_loc, &loc);
            if norm.is_empty() {
                has_origin = true;
            }
            user_locs.push(loc);
            norms.push(norm);
            vals.push(val);
        }
        if !has_origin {
            user_locs.insert(0, default_loc.clone());
            norms.insert(0, NormalizedLoc::new());
            vals.insert(0, 0.0);
        }

        // Synthesize missing orthogonal brackets (e.g., normal-width Bold/Black kerning).
        let brackets = missing_orthogonal_brackets(axes, &default_loc, &user_locs);
        for (u_loc, i, j, t) in brackets {
            let norm = normalize_location(axes, &default_loc, &u_loc);
            let v = vals[i] + t * (vals[j] - vals[i]);
            norms.push(norm);
            vals.push(v);
        }

        let (order, supports) = compute_master_supports(&norms);
        let mut deltas: Vec<f64> = Vec::with_capacity(order.len());
        for (pos_i, &idx_i) in order.iter().enumerate() {
            let mut d = vals[idx_i];
            for pos_j in 0..pos_i {
                let s = support_scalar(&supports[pos_j], &norms[idx_i]);
                if s != 0.0 {
                    d -= s * deltas[pos_j];
                }
            }
            deltas.push(d);
        }

        let mut value = 0.0;
        for (pos, &d) in deltas.iter().enumerate() {
            let s = support_scalar(&supports[pos], &query_norm);
            if s != 0.0 {
                value += s * d;
            }
        }
        // C1 fix: retain explicit zero values for exception pairs (glyph-glyph, glyph-class,
        // class-glyph) so class kerning never leaks through an intentional 0 exception.
        let is_exception = !(pair.0.starts_with('@') && pair.1.starts_with('@'));
        if value.abs() > 1e-6 || is_exception {
            out.insert((pair.0.clone(), pair.1.clone()), value);
        }
    }
    Ok(out)
}

/// Resolve a kerning value key: either a `@bookmark` alias (including built-in `"@default"` / `""`)
/// or a canonical coordinate string such as `"wght=700,opsz=8"` (spec §11.1).
fn resolve_kerning_location_key(
    key: &str,
    axes: Option<&AxesDocument>,
) -> Result<CoordMap, String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Ok(axes.map(AxesDocument::default_location).unwrap_or_default());
    }
    if trimmed.contains('=') {
        let mut out = CoordMap::new();
        for part in trimmed.split(',').filter(|s| !s.trim().is_empty()) {
            let (tag, raw) = part
                .split_once('=')
                .ok_or_else(|| format!("invalid kerning coordinate key {key:?}"))?;
            let val: f64 = raw
                .trim()
                .parse()
                .map_err(|_| format!("invalid number {raw:?} in kerning key {key:?}"))?;
            out.insert(tag.trim().to_owned(), val);
        }
        Ok(out)
    } else {
        crate::model::LocationSpec::Bookmark(trimmed.to_owned()).resolve(axes)
    }
}

fn evaluate_glyph_inner(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    style_stroke: Option<&ResolvedStroke>,
    at: &CoordMap,
    apply_hoi: bool,
) -> Result<EvaluatedGlyph, String> {
    // Stage 1: Default completion.
    let origin_loc = glyph.origin.at.resolve(axes)?;
    let mut raw_query = axes.map(AxesDocument::default_location).unwrap_or_default();
    for (k, v) in &origin_loc {
        raw_query.insert(k.clone(), *v);
    }
    for (k, v) in at {
        raw_query.insert(k.clone(), *v);
    }

    // Stages 2 & 3: avar1 normalization + multi-axis avar2 coupling ONCE -> effective query.
    let query = match axes {
        Some(axes_doc) => axes_doc.apply_avar2(&raw_query),
        None => raw_query,
    };

    evaluate_glyph_at_effective_with_stroke(glyph, axes, style_stroke, &query, apply_hoi)
}

/// Pure field evaluator on an already-coupled effective location `query` (never reapplies `avar2`).
pub(crate) fn evaluate_glyph_at_effective(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    query: &CoordMap,
    apply_hoi: bool,
) -> Result<EvaluatedGlyph, String> {
    evaluate_glyph_at_effective_with_stroke(glyph, axes, None, query, apply_hoi)
}

pub(crate) fn evaluate_glyph_at_effective_with_stroke(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    style_stroke: Option<&ResolvedStroke>,
    query: &CoordMap,
    apply_hoi: bool,
) -> Result<EvaluatedGlyph, String> {
    // Reject reserved closure node IDs (`"Z"`, `"ZC"`, `"ZQ"`) before indexing coordinate rows.
    for contour in &glyph.origin.contours {
        for seg in &contour.segments {
            if let Some((nid, _)) = seg.on_curve()
                && matches!(nid, "Z" | "ZC" | "ZQ")
            {
                return Err(format!(
                    "contour {:?} uses reserved node ID {nid:?}",
                    contour.id
                ));
            }
        }
    }

    // Stage 4: Topological variant substitution (`when` condition boxes) using already-coupled `query`.
    if let Some(variant) = glyph.variants.iter().find(|v| {
        !v.when.is_empty()
            && v.when.iter().all(|(axis_tag, &[min, max])| {
                let val = query
                    .get(axis_tag)
                    .copied()
                    .or_else(|| axes.and_then(|a| a.axis(axis_tag)).map(|a| a.default))
                    .unwrap_or(0.0);
                val >= min - 1e-9 && val <= max + 1e-9
            })
    }) {
        let mut switched = glyph.clone();
        switched.origin = variant.origin.clone();
        switched.samples = variant.samples.clone();
        switched.trajectories = variant.trajectories.clone();
        switched.variants.clear();
        return evaluate_glyph_at_effective_with_stroke(
            &switched,
            axes,
            style_stroke,
            query,
            apply_hoi,
        );
    }

    let origin_loc = glyph.origin.at.resolve(axes)?;
    let query_norm = normalize_location(axes, &origin_loc, query);

    let origin_state = MasterState::from_origin(glyph);

    // 1. Separate full variation masters from sparse delta samples.
    let mut full_user_locs: Vec<CoordMap> = vec![origin_loc.clone()];
    let mut full_states: Vec<MasterState> = vec![origin_state.clone()];
    let mut sparse_samples: Vec<&Sample> = Vec::new();
    let mut seen_norm_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::from([Vec::new()]);

    for sample in &glyph.samples {
        if sample.deltas.is_some()
            && sample.contours.is_empty()
            && sample.width.is_none()
            && sample.v_advance.is_none()
            && sample.anchors.is_empty()
            && sample.components.is_empty()
        {
            sparse_samples.push(sample);
            continue;
        }
        let sample_loc = sample.at.resolve(axes)?;
        let norm = normalize_location(axes, &origin_loc, &sample_loc);
        let nkey = loc_key(&norm);
        if norm.is_empty() || !seen_norm_keys.insert(nkey) {
            if sample.deltas.is_some() {
                sparse_samples.push(sample);
            }
            continue;
        }
        let state = MasterState::from_sample(glyph, &origin_state, sample, norm)?;
        full_user_locs.push(sample_loc);
        full_states.push(state);
        if sample.deltas.is_some() {
            sparse_samples.push(sample);
        }
    }

    // Auto-synthesize missing orthogonal axis-default brackets (e.g., Blocksync `(wdth=100, wght=700/900)`).
    let brackets = missing_orthogonal_brackets(axes, &origin_loc, &full_user_locs);
    for (u_loc, i, j, t) in brackets {
        let norm = normalize_location(axes, &origin_loc, &u_loc);
        if seen_norm_keys.insert(loc_key(&norm)) {
            let interp = MasterState::lerp(&full_states[i], &full_states[j], t, norm);
            full_states.push(interp);
        }
    }

    // If any full sample sets `affine` on component `idx`, mark `use_affine` consistently across states.
    for idx in 0..origin_state.components.len() {
        if full_states.iter().any(|s| s.components[idx].use_affine) {
            for s in &mut full_states {
                s.components[idx].use_affine = true;
            }
        }
    }

    // Solve exact OpenType `VariationModel` master supports and deltas.
    let norms: Vec<NormalizedLoc> = full_states.iter().map(|s| s.norm.clone()).collect();
    let (order, supports) = compute_master_supports(&norms);
    let mut master_deltas: Vec<MasterState> = Vec::with_capacity(order.len());
    for (pos_i, &idx_i) in order.iter().enumerate() {
        let mut delta = full_states[idx_i].clone();
        for pos_j in 0..pos_i {
            let s = support_scalar(&supports[pos_j], &norms[idx_i]);
            if s != 0.0 {
                let sub = master_deltas[pos_j].clone();
                delta.add_scaled(&sub, -s);
            }
        }
        master_deltas.push(delta);
    }

    // Accumulate full-master variation field at `query_norm`.
    let mut current = origin_state.zero_like();
    for (pos, delta) in master_deltas.iter().enumerate() {
        let s = support_scalar(&supports[pos], &query_norm);
        if s != 0.0 {
            current.add_scaled(delta, s);
        }
    }

    let mut width = current.width;
    let mut v_advance = current.v_advance;
    let mut anchors = current.anchors;
    let mut coords = current.rows;
    let mut components: Vec<VarcComponent> = glyph
        .origin
        .components
        .iter()
        .zip(&current.components)
        .map(|(orig_comp, cs)| {
            let mut c = orig_comp.clone();
            if cs.use_affine {
                c.affine = Some(cs.affine);
                c.translate = [cs.affine[4], cs.affine[5]];
            } else {
                c.affine = None;
                c.translate = cs.translate;
                c.rotate = cs.rotate;
                c.scale = cs.scale;
                c.skew = cs.skew;
                c.center = cs.center;
                c.location = cs.location.clone();
            }
            c
        })
        .collect();

    // Stage 5b: Smooth `hoi_pass_through` Catmull-Rom cubic Hermite nonlinear deviation
    // across ordered 1D/multi-axis knot chains containing one or more `HoiPassThrough` full samples.
    let has_pass_through = apply_hoi
        && glyph
            .samples
            .iter()
            .any(|s| s.interpolation == SampleInterpolation::HoiPassThrough);
    if has_pass_through {
        apply_hoi_pass_through(
            glyph,
            axes,
            &origin_loc,
            &full_states,
            &query_norm,
            &mut width,
            &mut anchors,
            &mut coords,
        );
    }

    // 2. Apply sparse regional `deltas` using explicit user-space tents or normalized default tents.
    for sample in sparse_samples {
        let Some(deltas) = &sample.deltas else {
            continue;
        };
        let sample_loc = sample.at.resolve(axes)?;
        let weight = sparse_sample_scalar(axes, &origin_loc, &sample_loc, &sample.support, query);
        if weight.abs() < 1e-9 {
            continue;
        }
        if let Some(dw) = deltas.width {
            width += weight * dw;
        }
        if let Some(dv) = deltas.v_advance
            && let Some(va) = v_advance.as_mut()
        {
            *va += weight * dv;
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

    // 3. Apply multi-axis Higher-Order Interpolation (HOI) nonlinear deviations (spec §4.1 stage 7).
    if apply_hoi {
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
            // Evaluate span progress `t` in post-avar1 normalized space when axis metadata is present.
            let t = if let Some(ax) = axes.and_then(|a| a.axis(&traj.axis)) {
                let n0 = ax.normalize(a0);
                let n1 = ax.normalize(a1);
                let nq = ax.normalize(q_val);
                if (n1 - n0).abs() < 1e-9 {
                    (q_val - a0) / (a1 - a0)
                } else {
                    (nq - n0) / (n1 - n0)
                }
            } else {
                (q_val - a0) / (a1 - a0)
            };
            if t <= 0.0 || t >= 1.0 {
                continue;
            }

            let mut s_perp = 1.0;
            for (orth_axis, &[min, peak, max]) in &traj.support {
                let val = query.get(orth_axis).copied().unwrap_or(peak);
                s_perp *= tent_scalar(min, peak, max, val);
            }
            if s_perp.abs() < 1e-9 {
                continue;
            }

            let s = traj.timing.progress(t);

            let mut loc_lower = query.clone();
            loc_lower.insert(traj.axis.clone(), a0);
            let mut loc_upper = query.clone();
            loc_upper.insert(traj.axis.clone(), a1);

            let eval_p0 = evaluate_linear_at_effective(glyph, axes, &loc_lower)?;
            let eval_p1 = evaluate_linear_at_effective(glyph, axes, &loc_upper)?;
            let base_p0 = collect_target_positions(&glyph.origin.contours, &eval_p0);
            let base_p1 = collect_target_positions(&glyph.origin.contours, &eval_p1);
            let pre_coords =
                (traj.handle_policy == HandlePolicy::ProportionalChord).then(|| coords.clone());

            match &traj.curve {
                TrajectoryCurve::QuadraticBezier { controls } => {
                    for (pattern, ctrl) in controls {
                        let matched = expand_target_keys(pattern, &base_p0);
                        for target in matched {
                            let (Some(&p0), Some(&p1)) =
                                (base_p0.get(&target), base_p1.get(&target))
                            else {
                                continue;
                            };
                            let q_world = match traj.frame {
                                TrajectoryFrame::World => *ctrl,
                                TrajectoryFrame::Chord => chord_to_world(p0, p1, *ctrl),
                            };
                            let (mut c1, mut c2) = quad_to_cubic_controls(p0, q_world, p1);
                            enforce_trajectory_joins(
                                glyph, axes, query, traj, &target, a0, a1, p0, p1, &mut c1, &mut c2,
                            );
                            let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                            let dev = evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
                            let carry = traj.handle_policy == HandlePolicy::FollowNode;
                            apply_trajectory_delta(
                                &glyph.origin.contours,
                                &mut coords,
                                &mut width,
                                &mut v_advance,
                                &mut anchors,
                                &mut components,
                                &target,
                                dev,
                                carry,
                            );
                        }
                    }
                }
                TrajectoryCurve::CubicBezier { controls } => {
                    for (pattern, [ctrl1, ctrl2]) in controls {
                        let matched = expand_target_keys(pattern, &base_p0);
                        for target in matched {
                            let (Some(&p0), Some(&p1)) =
                                (base_p0.get(&target), base_p1.get(&target))
                            else {
                                continue;
                            };
                            let (mut c1, mut c2) = match traj.frame {
                                TrajectoryFrame::World => (*ctrl1, *ctrl2),
                                TrajectoryFrame::Chord => (
                                    chord_to_world(p0, p1, *ctrl1),
                                    chord_to_world(p0, p1, *ctrl2),
                                ),
                            };
                            enforce_trajectory_joins(
                                glyph, axes, query, traj, &target, a0, a1, p0, p1, &mut c1, &mut c2,
                            );
                            let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                            let dev = evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
                            let carry = traj.handle_policy == HandlePolicy::FollowNode;
                            apply_trajectory_delta(
                                &glyph.origin.contours,
                                &mut coords,
                                &mut width,
                                &mut v_advance,
                                &mut anchors,
                                &mut components,
                                &target,
                                dev,
                                carry,
                            );
                        }
                    }
                }
                TrajectoryCurve::CircularArc {
                    center,
                    direction,
                    sweep_deg,
                } => {
                    let clockwise = direction == "cw";
                    let rows_p0 = &eval_p0.contour_rows;
                    let rows_p1 = &eval_p1.contour_rows;
                    for contour in &glyph.origin.contours {
                        let Some(cur_rows) = coords.get_mut(&contour.id) else {
                            continue;
                        };
                        let (Some(r0), Some(r1)) =
                            (rows_p0.get(&contour.id), rows_p1.get(&contour.id))
                        else {
                            continue;
                        };
                        for seg in &contour.segments {
                            let Some(key) = seg.sample_key() else {
                                continue;
                            };
                            let addr = format!("{}.{key}", contour.id);
                            if !matches_any_pattern(&addr, &traj.targets) {
                                continue;
                            }
                            if let (Some(pts_cur), Some(pts0), Some(pts1)) =
                                (cur_rows.get_mut(key), r0.get(key), r1.get(key))
                            {
                                for ((cur, &p0), &p1) in pts_cur.iter_mut().zip(pts0).zip(pts1) {
                                    let dev = circular_arc_deviation(
                                        p0, p1, *center, clockwise, *sweep_deg, s, s_perp,
                                    );
                                    cur[0] += dev[0];
                                    cur[1] += dev[1];
                                }
                            }
                        }
                    }
                    for (aname, pos) in &mut anchors {
                        let addr = format!("anchor:{aname}");
                        if matches_any_pattern(&addr, &traj.targets)
                            && let (Some(&p0), Some(&p1)) = (base_p0.get(&addr), base_p1.get(&addr))
                        {
                            let dev = circular_arc_deviation(
                                p0, p1, *center, clockwise, *sweep_deg, s, s_perp,
                            );
                            pos[0] += dev[0];
                            pos[1] += dev[1];
                        }
                    }
                    for comp in &mut components {
                        let addr = format!("component:{}", comp.id);
                        if matches_any_pattern(&addr, &traj.targets)
                            && let (Some(&p0), Some(&p1)) = (base_p0.get(&addr), base_p1.get(&addr))
                        {
                            let dev = circular_arc_deviation(
                                p0, p1, *center, clockwise, *sweep_deg, s, s_perp,
                            );
                            comp.translate[0] += dev[0];
                            comp.translate[1] += dev[1];
                            if let Some(m) = comp.affine.as_mut() {
                                m[4] += dev[0];
                                m[5] += dev[1];
                            }
                        }
                    }
                }
            }
            if let Some(before) = pre_coords {
                apply_proportional_chord_handles(&glyph.origin.contours, &before, &mut coords);
            }
        }
    }

    // 4. Reconstruct exact `kurbo::BezPath` contours and resolve live strokes.
    let mut out_contours = Vec::with_capacity(glyph.origin.contours.len());
    for contour in &glyph.origin.contours {
        let rows = coords
            .get(&contour.id)
            .ok_or_else(|| format!("missing evaluated contour {:?}", contour.id))?;
        let (path, nodes) = build_bezpath(contour, rows)?;
        let stroke =
            evaluate_contour_stroke(contour, style_stroke, glyph, axes, &origin_loc, &query_norm)?;
        out_contours.push(EvaluatedContour {
            id: contour.id.clone(),
            path,
            nodes,
            stroke,
        });
    }

    Ok(EvaluatedGlyph {
        width,
        v_advance,
        anchors,
        components,
        contours: out_contours,
        contour_rows: coords,
    })
}

fn evaluate_contour_stroke(
    contour: &Contour,
    style_stroke: Option<&ResolvedStroke>,
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    origin_loc: &CoordMap,
    query_norm: &NormalizedLoc,
) -> Result<Option<ResolvedStroke>, String> {
    let Some(spec) = contour.stroke.as_ref() else {
        return Ok(None);
    };
    let Some(base) = spec.resolve(style_stroke) else {
        return Ok(None);
    };
    let mut samples: Vec<(NormalizedLoc, [f64; 4])> = Vec::new();
    samples.push((
        NormalizedLoc::new(),
        [base.width, base.height, base.angle, base.position],
    ));
    for sample in &glyph.samples {
        let Some(over) = sample.strokes.get(&contour.id) else {
            continue;
        };
        let sample_loc = sample.at.resolve(axes)?;
        let norm = normalize_location(axes, origin_loc, &sample_loc);
        let width = over.width.unwrap_or(base.width);
        let height = over.height.unwrap_or_else(|| {
            if over.width.is_some() {
                width
            } else {
                base.height
            }
        });
        let angle = over.angle.unwrap_or(base.angle);
        let position = over.position.unwrap_or(base.position);
        samples.push((norm, [width, height, angle, position]));
    }
    if samples.len() <= 1 {
        return Ok(Some(base));
    }
    let [width, height, angle, position] = interpolate_stroke_quad(&samples, query_norm);
    Ok(Some(ResolvedStroke {
        width: width.max(0.01),
        height: height.max(0.01),
        angle,
        position: position.clamp(-1.0, 1.0),
        ..base
    }))
}

fn evaluate_linear_at_effective(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    effective_loc: &CoordMap,
) -> Result<EvaluatedGlyph, String> {
    let mut temp = glyph.clone();
    temp.trajectories.clear();
    temp.variants.clear();
    evaluate_glyph_at_effective(&temp, axes, effective_loc, false)
}

pub(crate) fn collect_target_positions(
    contours: &[Contour],
    eval: &EvaluatedGlyph,
) -> BTreeMap<String, [f64; 2]> {
    let mut map = BTreeMap::new();
    for contour in &eval.contours {
        for (nid, pos) in &contour.nodes {
            map.insert(format!("{}.{nid}", contour.id), *pos);
        }
    }
    for contour in contours {
        let Some(rows) = eval.contour_rows.get(&contour.id) else {
            continue;
        };
        for (seg_idx, seg) in contour.segments.iter().enumerate() {
            let Some((nid, _)) = seg.on_curve() else {
                continue;
            };
            match seg {
                Segment::Cubic { .. } => {
                    if let Some(pts) = rows.get(nid)
                        && pts.len() == 3
                    {
                        map.insert(format!("{}.{nid}.in", contour.id), pts[1]);
                    }
                }
                Segment::Move { .. } => {
                    if matches!(contour.segments.last(), Some(Segment::CloseCubic { .. }))
                        && let Some(pts) = rows.get("Z")
                        && pts.len() == 2
                    {
                        map.insert(format!("{}.{nid}.in", contour.id), pts[1]);
                    }
                }
                _ => {}
            }
            if let Some(next) = contour.segments.get(seg_idx + 1) {
                match next {
                    Segment::Cubic { id, .. } => {
                        if let Some(pts) = rows.get(id.as_str())
                            && pts.len() == 3
                        {
                            map.insert(format!("{}.{nid}.out", contour.id), pts[0]);
                        }
                    }
                    Segment::CloseCubic { .. } => {
                        if let Some(pts) = rows.get("Z")
                            && pts.len() == 2
                        {
                            map.insert(format!("{}.{nid}.out", contour.id), pts[0]);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    map.insert("metric:width".into(), [eval.width, 0.0]);
    if let Some(va) = eval.v_advance {
        map.insert("metric:v_advance".into(), [va, 0.0]);
    }
    for (aname, pos) in &eval.anchors {
        map.insert(format!("anchor:{aname}"), *pos);
    }
    for comp in &eval.components {
        map.insert(format!("component:{}", comp.id), comp.translate);
        map.insert(format!("component:{}.rotate", comp.id), [comp.rotate, 0.0]);
        map.insert(format!("component:{}.scale", comp.id), comp.scale);
    }
    map
}

fn expand_target_keys(pattern: &str, positions: &BTreeMap<String, [f64; 2]>) -> Vec<String> {
    if let Some(prefix) = pattern.strip_suffix('*') {
        positions
            .keys()
            .filter(|k| k.starts_with(prefix) && !k.ends_with(".in") && !k.ends_with(".out"))
            .cloned()
            .collect()
    } else {
        vec![pattern.to_owned()]
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_trajectory_delta(
    contours: &[Contour],
    coords: &mut BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>,
    width: &mut f64,
    v_advance: &mut Option<f64>,
    anchors: &mut BTreeMap<String, [f64; 2]>,
    components: &mut [VarcComponent],
    target: &str,
    delta: [f64; 2],
    carry_handles: bool,
) {
    if target == "metric:width" {
        *width += delta[0];
        return;
    }
    if target == "metric:v_advance" {
        if let Some(va) = v_advance.as_mut() {
            *va += delta[0];
        }
        return;
    }
    if let Some(aname) = target.strip_prefix("anchor:") {
        if let Some(pos) = anchors.get_mut(aname) {
            pos[0] += delta[0];
            pos[1] += delta[1];
        }
        return;
    }
    if let Some(comp_spec) = target.strip_prefix("component:") {
        if let Some(cid) = comp_spec.strip_suffix(".rotate") {
            if let Some(comp) = components.iter_mut().find(|c| c.id == cid) {
                comp.rotate += delta[0];
                comp.affine = None;
            }
            return;
        }
        if let Some(cid) = comp_spec.strip_suffix(".scale") {
            if let Some(comp) = components.iter_mut().find(|c| c.id == cid) {
                comp.scale[0] += delta[0];
                comp.scale[1] += delta[1];
                comp.affine = None;
            }
            return;
        }
        if let Some(comp) = components.iter_mut().find(|c| c.id == comp_spec) {
            comp.translate[0] += delta[0];
            comp.translate[1] += delta[1];
            if let Some(m) = comp.affine.as_mut() {
                m[4] += delta[0];
                m[5] += delta[1];
            }
        }
        return;
    }
    apply_node_delta(contours, coords, target, delta, carry_handles);
}

/// Apply `HandlePolicy::ProportionalChord`: for every cubic segment whose endpoints moved under HOI,
/// transform its incoming/outgoing cubic handles by the similarity map (scale + rotation) carrying
/// the pre-HOI segment chord onto the post-HOI chord, then honor explicit H/V tangent locks.
fn apply_proportional_chord_handles(
    contours: &[Contour],
    before: &ContourRows,
    after: &mut ContourRows,
) {
    let similarity_map = |a0: [f64; 2],
                          b0: [f64; 2],
                          a1: [f64; 2],
                          b1: [f64; 2],
                          h0: [f64; 2],
                          anchor0: [f64; 2],
                          anchor1: [f64; 2]|
     -> [f64; 2] {
        let v0 = [b0[0] - a0[0], b0[1] - a0[1]];
        let v1 = [b1[0] - a1[0], b1[1] - a1[1]];
        let len0 = v0[0].hypot(v0[1]);
        let len1 = v1[0].hypot(v1[1]);
        let rel = [h0[0] - anchor0[0], h0[1] - anchor0[1]];
        if len0 < 1e-6 || len1 < 1e-6 {
            return [anchor1[0] + rel[0], anchor1[1] + rel[1]];
        }
        let scale = len1 / len0;
        let dtheta = v1[1].atan2(v1[0]) - v0[1].atan2(v0[0]);
        let (sin_t, cos_t) = dtheta.sin_cos();
        [
            anchor1[0] + scale * (cos_t * rel[0] - sin_t * rel[1]),
            anchor1[1] + scale * (sin_t * rel[0] + cos_t * rel[1]),
        ]
    };
    let snap_tangent = |handle: &mut [f64; 2],
                        anchor: [f64; 2],
                        tangent: Option<TangentConstraint>| match tangent {
        Some(TangentConstraint::Axis(TangentAxis::Horizontal)) => handle[1] = anchor[1],
        Some(TangentConstraint::Axis(TangentAxis::Vertical)) => handle[0] = anchor[0],
        _ => {}
    };

    for contour in contours {
        let (Some(pre_rows), Some(cur_rows)) =
            (before.get(&contour.id), after.get_mut(&contour.id))
        else {
            continue;
        };
        let mut prev_id: Option<&str> = None;
        let mut prev_tangent: Option<TangentConstraint> = None;
        let mut start_id: Option<&str> = None;
        let mut start_tangent: Option<TangentConstraint> = None;

        for seg in &contour.segments {
            match seg {
                Segment::Move { id, attrs, .. } => {
                    prev_id = Some(id.as_str());
                    prev_tangent = attrs.as_ref().and_then(|a| a.tangent);
                    start_id = prev_id;
                    start_tangent = prev_tangent;
                }
                Segment::Cubic { id, attrs, .. } => {
                    if let Some(a_id) = prev_id
                        && let (Some(pa0), Some(pa1), Some(pb0), Some(pb1)) = (
                            pre_rows.get(a_id).and_then(|r| r.last()).copied(),
                            cur_rows.get(a_id).and_then(|r| r.last()).copied(),
                            pre_rows.get(id.as_str()).and_then(|r| r.last()).copied(),
                            cur_rows.get(id.as_str()).and_then(|r| r.last()).copied(),
                        )
                        && ((pa0[0] - pa1[0]).abs() > 1e-6
                            || (pa0[1] - pa1[1]).abs() > 1e-6
                            || (pb0[0] - pb1[0]).abs() > 1e-6
                            || (pb0[1] - pb1[1]).abs() > 1e-6)
                        && let (Some(pre_c), Some(cur_c)) =
                            (pre_rows.get(id.as_str()), cur_rows.get_mut(id.as_str()))
                        && pre_c.len() == 3
                        && cur_c.len() == 3
                    {
                        let mut c1 = similarity_map(pa0, pb0, pa1, pb1, pre_c[0], pa0, pa1);
                        let mut c2 = similarity_map(pa0, pb0, pa1, pb1, pre_c[1], pb0, pb1);
                        snap_tangent(&mut c1, pa1, prev_tangent);
                        snap_tangent(&mut c2, pb1, attrs.as_ref().and_then(|a| a.tangent));
                        cur_c[0] = c1;
                        cur_c[1] = c2;
                    }
                    prev_id = Some(id.as_str());
                    prev_tangent = attrs.as_ref().and_then(|a| a.tangent);
                }
                Segment::CloseCubic { .. } => {
                    if let (Some(a_id), Some(b_id)) = (prev_id, start_id)
                        && let (Some(pa0), Some(pa1), Some(pb0), Some(pb1)) = (
                            pre_rows.get(a_id).and_then(|r| r.last()).copied(),
                            cur_rows.get(a_id).and_then(|r| r.last()).copied(),
                            pre_rows.get(b_id).and_then(|r| r.last()).copied(),
                            cur_rows.get(b_id).and_then(|r| r.last()).copied(),
                        )
                        && ((pa0[0] - pa1[0]).abs() > 1e-6
                            || (pa0[1] - pa1[1]).abs() > 1e-6
                            || (pb0[0] - pb1[0]).abs() > 1e-6
                            || (pb0[1] - pb1[1]).abs() > 1e-6)
                        && let (Some(pre_z), Some(cur_z)) =
                            (pre_rows.get("Z"), cur_rows.get_mut("Z"))
                        && pre_z.len() == 2
                        && cur_z.len() == 2
                    {
                        let mut c1 = similarity_map(pa0, pb0, pa1, pb1, pre_z[0], pa0, pa1);
                        let mut c2 = similarity_map(pa0, pb0, pa1, pb1, pre_z[1], pb0, pb1);
                        snap_tangent(&mut c1, pa1, prev_tangent);
                        snap_tangent(&mut c2, pb1, start_tangent);
                        cur_z[0] = c1;
                        cur_z[1] = c2;
                    }
                }
                _ => {
                    if let Some((id, _)) = seg.on_curve() {
                        prev_id = Some(id);
                        prev_tangent = seg.attrs().and_then(|a| a.tangent);
                    }
                }
            }
        }
    }
}

/// Enforce optional `join_lower` / `join_upper` (`"c1"` / `"g1"` / `"g1_smooth"`) continuity
/// between consecutive trajectory spans sharing an interior knot on the same axis, differentiating
/// with respect to post-`avar1` normalized coordinates so axis maps preserve exact continuity.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enforce_trajectory_joins(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    query: &CoordMap,
    traj: &crate::model::hoi::Trajectory,
    target: &str,
    a0: f64,
    a1: f64,
    p0: [f64; 2],
    p1: [f64; 2],
    c1: &mut [f64; 2],
    c2: &mut [f64; 2],
) {
    let span_param_len = |u0: f64, u1: f64| -> f64 {
        if let Some(ax) = axes.and_then(|a| a.axis(&traj.axis)) {
            let dn = (ax.normalize(u1) - ax.normalize(u0)).abs();
            if dn > 1e-9 {
                return dn;
            }
        }
        (u1 - u0).abs()
    };
    let h_self = span_param_len(a0, a1);
    if h_self < 1e-9 {
        return;
    }
    type CubicWorld = ([f64; 2], [f64; 2], [f64; 2], [f64; 2]);
    let neighbor_controls =
        |other: &crate::model::hoi::Trajectory, oa0: f64, oa1: f64| -> Option<CubicWorld> {
            let mut l0 = query.clone();
            l0.insert(other.axis.clone(), oa0);
            let mut l1 = query.clone();
            l1.insert(other.axis.clone(), oa1);
            let e0 = evaluate_linear_at_effective(glyph, axes, &l0).ok()?;
            let e1 = evaluate_linear_at_effective(glyph, axes, &l1).ok()?;
            let m0 = collect_target_positions(&glyph.origin.contours, &e0);
            let m1 = collect_target_positions(&glyph.origin.contours, &e1);
            let (&op0, &op1) = (m0.get(target)?, m1.get(target)?);
            match &other.curve {
                TrajectoryCurve::CubicBezier { controls } => {
                    let [oc1, oc2] = controls.get(target)?;
                    let (w1, w2) = match other.frame {
                        TrajectoryFrame::World => (*oc1, *oc2),
                        TrajectoryFrame::Chord => (
                            chord_to_world(op0, op1, *oc1),
                            chord_to_world(op0, op1, *oc2),
                        ),
                    };
                    Some((op0, w1, w2, op1))
                }
                TrajectoryCurve::QuadraticBezier { controls } => {
                    let oc = controls.get(target)?;
                    let qw = match other.frame {
                        TrajectoryFrame::World => *oc,
                        TrajectoryFrame::Chord => chord_to_world(op0, op1, *oc),
                    };
                    let (w1, w2) = quad_to_cubic_controls(op0, qw, op1);
                    Some((op0, w1, w2, op1))
                }
                TrajectoryCurve::CircularArc { .. } => None,
            }
        };

    if let Some(kind) = traj.join_lower.as_deref()
        && matches!(kind, "c1" | "g1" | "g1_smooth")
    {
        for other in &glyph.trajectories {
            if other.id == traj.id || other.axis != traj.axis || other.suspended.is_some() {
                continue;
            }
            let (Ok(ol0), Ok(ol1)) = (other.span[0].resolve(axes), other.span[1].resolve(axes))
            else {
                continue;
            };
            let oa0 = ol0.get(&other.axis).copied().unwrap_or(0.0);
            let oa1 = ol1.get(&other.axis).copied().unwrap_or(0.0);
            let h_other = span_param_len(oa0, oa1);
            if (oa1 - a0).abs() > 1e-4 || h_other < 1e-9 {
                continue;
            }
            if let Some((_, _, other_c2, other_p1)) = neighbor_controls(other, oa0, oa1) {
                let v_in = [
                    3.0 * (other_p1[0] - other_c2[0]) / h_other,
                    3.0 * (other_p1[1] - other_c2[1]) / h_other,
                ];
                let v_out = [
                    3.0 * (c1[0] - p0[0]) / h_self,
                    3.0 * (c1[1] - p0[1]) / h_self,
                ];
                let mutual = other
                    .join_upper
                    .as_deref()
                    .is_some_and(|j| matches!(j, "c1" | "g1" | "g1_smooth"));
                let v = if mutual {
                    [0.5 * (v_in[0] + v_out[0]), 0.5 * (v_in[1] + v_out[1])]
                } else {
                    v_in
                };
                if kind == "c1" {
                    *c1 = [p0[0] + (h_self / 3.0) * v[0], p0[1] + (h_self / 3.0) * v[1]];
                } else {
                    let vlen = v[0].hypot(v[1]);
                    let clen = (c1[0] - p0[0]).hypot(c1[1] - p0[1]);
                    if vlen > 1e-9 {
                        *c1 = [p0[0] + clen * v[0] / vlen, p0[1] + clen * v[1] / vlen];
                    }
                }
                break;
            }
        }
    }

    if let Some(kind) = traj.join_upper.as_deref()
        && matches!(kind, "c1" | "g1" | "g1_smooth")
    {
        for other in &glyph.trajectories {
            if other.id == traj.id || other.axis != traj.axis || other.suspended.is_some() {
                continue;
            }
            let (Ok(ol0), Ok(ol1)) = (other.span[0].resolve(axes), other.span[1].resolve(axes))
            else {
                continue;
            };
            let oa0 = ol0.get(&other.axis).copied().unwrap_or(0.0);
            let oa1 = ol1.get(&other.axis).copied().unwrap_or(0.0);
            let h_other = span_param_len(oa0, oa1);
            if (oa0 - a1).abs() > 1e-4 || h_other < 1e-9 {
                continue;
            }
            if let Some((other_p0, other_c1, _, _)) = neighbor_controls(other, oa0, oa1) {
                let v_in = [
                    3.0 * (p1[0] - c2[0]) / h_self,
                    3.0 * (p1[1] - c2[1]) / h_self,
                ];
                let v_out = [
                    3.0 * (other_c1[0] - other_p0[0]) / h_other,
                    3.0 * (other_c1[1] - other_p0[1]) / h_other,
                ];
                let mutual = other
                    .join_lower
                    .as_deref()
                    .is_some_and(|j| matches!(j, "c1" | "g1" | "g1_smooth"));
                let v = if mutual {
                    [0.5 * (v_in[0] + v_out[0]), 0.5 * (v_in[1] + v_out[1])]
                } else {
                    v_out
                };
                if kind == "c1" {
                    *c2 = [p1[0] - (h_self / 3.0) * v[0], p1[1] - (h_self / 3.0) * v[1]];
                } else {
                    let vlen = v[0].hypot(v[1]);
                    let clen = (p1[0] - c2[0]).hypot(p1[1] - c2[1]);
                    if vlen > 1e-9 {
                        *c2 = [p1[0] - clen * v[0] / vlen, p1[1] - clen * v[1] / vlen];
                    }
                }
                break;
            }
        }
    }
}

/// Apply normative Catmull-Rom cubic Hermite smooth deviation along any 1D or multi-axis
/// orthogonal slice chain containing one or more `SampleInterpolation::HoiPassThrough` samples (spec §9.1),
/// using interpolating `VariationModel` slice weights so same-side slices never over-accumulate.
#[allow(clippy::too_many_arguments)]
fn apply_hoi_pass_through(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    origin_loc: &CoordMap,
    full_states: &[MasterState],
    query_norm: &NormalizedLoc,
    width: &mut f64,
    anchors: &mut BTreeMap<String, [f64; 2]>,
    coords: &mut ContourRows,
) {
    let mut active_axes: BTreeSet<String> = BTreeSet::new();
    for sample in &glyph.samples {
        if sample.interpolation == SampleInterpolation::HoiPassThrough
            && let Ok(loc) = sample.at.resolve(axes)
        {
            let norm = normalize_location(axes, origin_loc, &loc);
            for ax in norm.keys() {
                active_axes.insert(ax.clone());
            }
        }
    }

    for axis_tag in active_axes {
        let q_u = query_norm.get(&axis_tag).copied().unwrap_or(0.0);

        type SliceChain<'a> = (NormalizedLoc, Vec<(f64, &'a MasterState)>);
        let mut slice_groups: BTreeMap<Vec<(String, i64)>, SliceChain<'_>> = BTreeMap::new();
        for st in full_states {
            let mut orth = NormalizedLoc::new();
            for (k, &v) in &st.norm {
                if k != &axis_tag && v.abs() >= 1e-6 {
                    orth.insert(k.clone(), v);
                }
            }
            let key = loc_key(&orth);
            let u = st.norm.get(&axis_tag).copied().unwrap_or(0.0);
            slice_groups
                .entry(key)
                .or_insert_with(|| (orth, Vec::new()))
                .1
                .push((u, st));
        }

        let mut valid_slices: Vec<(NormalizedLoc, Vec<(f64, &MasterState)>)> = Vec::new();
        for (_, (orth, mut knots)) in slice_groups {
            if knots.len() < 3 {
                continue;
            }
            knots.sort_by(|a, b| a.0.total_cmp(&b.0));
            let has_pt = glyph.samples.iter().any(|s| {
                s.interpolation == SampleInterpolation::HoiPassThrough
                    && s.at.resolve(axes).ok().is_some_and(|loc| {
                        let mut n = normalize_location(axes, origin_loc, &loc);
                        n.remove(&axis_tag);
                        loc_key(&n) == loc_key(&orth)
                    })
            });
            if has_pt {
                valid_slices.push((orth, knots));
            }
        }
        if valid_slices.is_empty() {
            continue;
        }

        // Compute interpolating orthogonal-slice weights via `VariationModel`:
        // ensures exact weight `1.0` at every authored slice and `0.0` elsewhere, never > 1.0.
        let mut orth_query = query_norm.clone();
        orth_query.remove(&axis_tag);
        let has_zero_slice = valid_slices.iter().any(|(o, _)| o.is_empty());
        let mut model_locs: Vec<NormalizedLoc> =
            valid_slices.iter().map(|(o, _)| o.clone()).collect();
        let zero_dummy_idx = if has_zero_slice {
            None
        } else {
            model_locs.push(NormalizedLoc::new());
            Some(model_locs.len() - 1)
        };
        let (order, supports) = compute_master_supports(&model_locs);
        let n_slices = valid_slices.len();
        let mut slice_weights = vec![0.0; n_slices];
        // For each basis indicator e_j, solve VariationModel deltas and evaluate at `orth_query`.
        for (slice_idx, weight_slot) in slice_weights.iter_mut().enumerate() {
            let mut deltas = vec![0.0; order.len()];
            for (pos_i, &orig_i) in order.iter().enumerate() {
                let mut d = if orig_i == slice_idx { 1.0 } else { 0.0 };
                for pos_j in 0..pos_i {
                    let s = support_scalar(&supports[pos_j], &model_locs[orig_i]);
                    if s != 0.0 {
                        d -= s * deltas[pos_j];
                    }
                }
                deltas[pos_i] = d;
            }
            let mut val = 0.0;
            for (pos, &d) in deltas.iter().enumerate() {
                let s = support_scalar(&supports[pos], &orth_query);
                if s != 0.0 {
                    val += s * d;
                }
            }
            let _ = zero_dummy_idx;
            *weight_slot = val;
        }

        for ((_, knots), slice_w) in valid_slices.into_iter().zip(slice_weights) {
            if slice_w.abs() < 1e-9 {
                continue;
            }
            let Some(k) = (0..knots.len() - 1)
                .find(|&i| q_u > knots[i].0 + 1e-9 && q_u < knots[i + 1].0 - 1e-9)
            else {
                continue;
            };
            let (u0, st0) = knots[k];
            let (u1, st1) = knots[k + 1];
            let s = (q_u - u0) / (u1 - u0);

            // Smooth width deviation.
            let w_prev = k
                .checked_sub(1)
                .map(|pi| (knots[pi].0, [knots[pi].1.width, 0.0]));
            let w_next = knots.get(k + 2).map(|(un, stn)| (*un, [stn.width, 0.0]));
            let (wc1, wc2) = catmull_rom_hermite_controls(
                w_prev,
                u0,
                [st0.width, 0.0],
                u1,
                [st1.width, 0.0],
                w_next,
            );
            let (wdc1, wdc2) = nonlinear_deviations([st0.width, 0.0], wc1, wc2, [st1.width, 0.0]);
            *width += evaluate_multi_axis_deviation(wdc1, wdc2, s, slice_w)[0];

            // Smooth anchor deviations.
            for (aname, &p0) in &st0.anchors {
                if let (Some(&p1), Some(cur_a)) = (st1.anchors.get(aname), anchors.get_mut(aname)) {
                    let prev = k
                        .checked_sub(1)
                        .and_then(|pi| knots[pi].1.anchors.get(aname).map(|&p| (knots[pi].0, p)));
                    let next = knots
                        .get(k + 2)
                        .and_then(|(un, stn)| stn.anchors.get(aname).map(|&p| (*un, p)));
                    let (c1, c2) = catmull_rom_hermite_controls(prev, u0, p0, u1, p1, next);
                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                    let dev = evaluate_multi_axis_deviation(dc1, dc2, s, slice_w);
                    cur_a[0] += dev[0];
                    cur_a[1] += dev[1];
                }
            }

            // Smooth contour coordinate deviations.
            for (cid, rows0) in &st0.rows {
                let (Some(rows1), Some(cur_rows)) = (st1.rows.get(cid), coords.get_mut(cid)) else {
                    continue;
                };
                for (key, pts0) in rows0 {
                    let (Some(pts1), Some(cur_pts)) = (rows1.get(key), cur_rows.get_mut(key))
                    else {
                        continue;
                    };
                    for idx in 0..cur_pts.len() {
                        let p0 = pts0[idx];
                        let p1 = pts1[idx];
                        let prev = k.checked_sub(1).and_then(|pi| {
                            knots[pi]
                                .1
                                .rows
                                .get(cid)
                                .and_then(|r| r.get(key))
                                .and_then(|pts| pts.get(idx))
                                .map(|&p| (knots[pi].0, p))
                        });
                        let next = knots.get(k + 2).and_then(|(un, stn)| {
                            stn.rows
                                .get(cid)
                                .and_then(|r| r.get(key))
                                .and_then(|pts| pts.get(idx))
                                .map(|&p| (*un, p))
                        });
                        let (c1, c2) = catmull_rom_hermite_controls(prev, u0, p0, u1, p1, next);
                        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                        let dev = evaluate_multi_axis_deviation(dc1, dc2, s, slice_w);
                        cur_pts[idx][0] += dev[0];
                        cur_pts[idx][1] += dev[1];
                    }
                }
            }
        }
    }
}

fn sparse_sample_scalar(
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
        let orig = origin_loc
            .get(axis_tag)
            .copied()
            .or_else(|| axes.and_then(|a| a.axis(axis_tag)).map(|ax| ax.default))
            .unwrap_or(peak);
        if (peak - orig).abs() < 1e-9 {
            continue;
        }
        active_axis = true;
        let q = query.get(axis_tag).copied().unwrap_or(orig);
        let t = ((q - orig) / (peak - orig)).clamp(0.0, 1.0);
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
                if matches!(contour.segments.last(), Some(Segment::CloseCubic { .. }))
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
                Segment::CloseCubic { .. } => {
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
) -> Result<(BezPath, BTreeMap<String, [f64; 2]>), String> {
    let mut path = BezPath::new();
    let mut nodes = BTreeMap::new();
    let mut start_pt = Point::ZERO;

    let get_row = |key: &str| -> Result<&[[f64; 2]], String> {
        rows.get(key).map(Vec::as_slice).ok_or_else(|| {
            format!(
                "missing evaluated coordinates for contour {:?} segment {:?}",
                contour.id, key
            )
        })
    };

    for seg in &contour.segments {
        match seg {
            Segment::Move { id, .. } => {
                let pts = get_row(id)?;
                let pt = *pts.first().ok_or_else(|| {
                    format!(
                        "expected at least 1 point for M segment {}.{}",
                        contour.id, id
                    )
                })?;
                start_pt = Point::new(pt[0], pt[1]);
                path.move_to(start_pt);
                nodes.insert(id.clone(), pt);
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let pts = get_row(id)?;
                let pt = *pts.first().ok_or_else(|| {
                    format!(
                        "expected at least 1 point for L/H segment {}.{}",
                        contour.id, id
                    )
                })?;
                path.line_to(Point::new(pt[0], pt[1]));
                nodes.insert(id.clone(), pt);
            }
            Segment::Cubic { id, .. } => {
                let pts = get_row(id)?;
                if pts.len() < 3 {
                    return Err(format!(
                        "expected 3 points for cubic segment {}.{}, got {}",
                        contour.id,
                        id,
                        pts.len()
                    ));
                }
                path.curve_to(
                    Point::new(pts[0][0], pts[0][1]),
                    Point::new(pts[1][0], pts[1][1]),
                    Point::new(pts[2][0], pts[2][1]),
                );
                nodes.insert(id.clone(), pts[2]);
            }
            Segment::Quad { id, .. } => {
                let pts = get_row(id)?;
                let (&end, ctrls) = pts.split_last().ok_or_else(|| {
                    format!(
                        "empty coordinate row for quad segment {}.{}",
                        contour.id, id
                    )
                })?;
                emit_quad_chain(&mut path, ctrls, Point::new(end[0], end[1]));
                nodes.insert(id.clone(), end);
            }
            Segment::Close => {
                path.close_path();
            }
            Segment::CloseCubic { .. } => {
                let ctrls = get_row("Z")?;
                if ctrls.len() < 2 {
                    return Err(format!(
                        "expected 2 controls for ZC closure on contour {:?}, got {}",
                        contour.id,
                        ctrls.len()
                    ));
                }
                path.curve_to(
                    Point::new(ctrls[0][0], ctrls[0][1]),
                    Point::new(ctrls[1][0], ctrls[1][1]),
                    start_pt,
                );
                path.close_path();
            }
            Segment::CloseQuad { .. } => {
                let ctrls = get_row("Z")?;
                emit_quad_chain(&mut path, ctrls, start_pt);
                path.close_path();
            }
            Segment::QuadRing { id, .. } => {
                let ctrls = get_row(id)?;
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
    Ok((path, nodes))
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
