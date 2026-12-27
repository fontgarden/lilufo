//! Lower a `lilufo` document to DesignSpace 5 + UFO 3 for compilation via `fontc` or `gftools builder`.
//!
//! Automatically resolves:
//! - Missing orthogonal axis-default brackets (eliminating manual `build_interpolation.py` scripts).
//! - Sparse regional `deltas` (parametric axes without redundant full-master duplication).
//! - Analytical error-bounded Higher-Order Interpolation (HOI) intermediate peaks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::evaluate::{
    ContourRows, EvaluatedGlyph, NormalizedLoc, collect_target_positions, compute_master_supports,
    enforce_trajectory_joins, evaluate_glyph_at_effective, evaluate_glyph_at_effective_with_stroke,
    evaluate_glyph_with_options, evaluate_kerning, evaluate_style_stroke,
    missing_orthogonal_brackets, normalize_location, support_scalar,
};
use crate::model::axes::tent_scalar;
use crate::model::hoi::{
    HandlePolicy, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming, chord_to_world,
    circular_arc_bound_samples, circular_arc_sweep, circular_arc_to_cubic, curvature_bound_samples,
    nonlinear_deviations, quad_to_cubic_controls,
};
use crate::model::{
    AxesDocument, Axis, AxisKind, BookmarkCoverage, Contour, ContourRole, CoordMap, Document,
    Glyph, HoiCompileMode, KerningDirection, KerningPair, KerningTable, LocationSpec,
    SampleInterpolation, Segment, SmoothKind, StatTable, StyleInfo, StyleMetricSample,
    VarcComponent, Winding,
};
use crate::stroke::expand_stroked_glyph_masters;

/// Unique key for an `avar` v2 HOI span: `(axis, a0_milli, a1_milli, timing_json, trig_sweep_mdeg)`.
/// `trig_sweep_mdeg` is `None` for monomial/Bernstein spans and `Some(millidegrees)` for trigonometric arcs.
type Avar2SpanKey = (String, i64, i64, String, Option<i64>);

/// One hidden companion axis channel for `Avar2Basis` (Bernstein or Trigonometric).
#[derive(Clone, Debug)]
struct BasisChannel {
    /// Component index: `0` = `dc1` / quad `dc` / trig `r0`, `1` = `dc2` / trig `r0_perp`.
    component: u8,
    /// Positive peak magnitude `M` multiplying the raw component vector.
    scale: f64,
    /// `+1.0` or `-1.0` so single-sided negative functions map cleanly onto `[0, 100]`.
    sign: f64,
    /// True when the normalized curve crosses zero (`min=-100, default=0, max=100`);
    /// false when single-sided (`min=0, default=0, max=100`).
    bipolar: bool,
    /// Sampled `(t, h_val)` stops for `t in [0, 1]` and `h_val in [-100, 100]` (or `[0, 100]`).
    stops: Vec<(f64, f64)>,
}

/// Lowering basis family for an `avar` v2 HOI span.
#[derive(Clone, Debug)]
enum Avar2SpanKind {
    /// Legacy 2- or 3-axis monomial polynomial lowering (`Avar2Polynomial`).
    Monomial {
        /// True when the span sits on the negative side of `axis.default` (`a1 <= default`),
        /// so hidden axes ramp `0` at `a1` -> `100` at `a0` and `(dc1, dc2)` swap symmetrically.
        reversed: bool,
        /// True iff every trajectory sharing this span is a strict degree-2 `QuadraticBezier`.
        quadratic_only: bool,
    },
    /// 1-axis quadratic or 2-axis cubic Bernstein basis lowering (`Avar2Basis`).
    Bernstein {
        quadratic_only: bool,
        channels: Vec<BasisChannel>,
    },
    /// 2-axis trigonometric circular-arc basis lowering (`Avar2Basis`) for any signed sweep angle.
    TrigArc {
        sweep_rad: f64,
        channels: Vec<BasisChannel>,
    },
}

/// One hidden-axis HOI span lowered into OpenType `avar` v2 + `gvar`.
#[derive(Clone, Debug)]
struct Avar2HoiSpan {
    span_key: Avar2SpanKey,
    axis_tag: String,
    a0: f64,
    a1: f64,
    /// Whether any trajectory on this span varies across orthogonal axes (`support`, `chord`, or `circular_arc`).
    needs_orthogonal_slices: bool,
    timing: TrajectoryTiming,
    kind: Avar2SpanKind,
    /// Allocated hidden companion axis tags (`hidden=1`).
    hidden_tags: Vec<String>,
    /// Human-readable names matching `hidden_tags`.
    hidden_names: Vec<String>,
}

/// One planned master location collected prior to UFO emission.
#[derive(Clone, Debug)]
struct MasterEntry {
    label: String,
    loc: CoordMap,
    /// Coordinate key over the original (non-hidden) axes for sparse/full classification.
    base_key: Vec<(String, i64)>,
    poly_override: Option<HoiMasterOverride>,
}

/// Optional hidden-axis master override for `avar2_polynomial` or `avar2_basis`.
#[derive(Clone, Debug)]
enum HoiMasterOverride {
    /// Legacy monomial polynomial stage (`1`, `2`, or `3`).
    Monomial {
        span_key: Avar2SpanKey,
        /// Orthogonal slice user coordinates (with `span.axis_tag` pinned to `default`).
        orth_loc: CoordMap,
        reversed: bool,
        /// `1` -> `Base + 3*dc1`, `2` -> `Base + 3*dc2 - 3*dc1`, `3` -> `Base`.
        stage: u8,
    },
    /// Rank-1 basis master (`Avar2Basis`): one hidden axis at `+100` or `-100`, all others `0`.
    Basis {
        span_key: Avar2SpanKey,
        /// Orthogonal slice user coordinates (with `span.axis_tag` pinned to `default`).
        orth_loc: CoordMap,
        /// True for trigonometric circular-arc basis, false for Bernstein basis.
        is_trig: bool,
        /// Component index (`0` or `1`).
        component: u8,
        /// Signed multiplier (`±scale * sign`) applied to the component vector (`dc1`/`dc2` or `r0`/`r0_perp`).
        factor: f64,
    },
}

/// `(rule_name, base_glyph, alt_glyph, condition_box)` exported to DesignSpace `<rules>`.
type VariantRule = (String, String, String, BTreeMap<String, [f64; 2]>);

/// One exported master UFO source and its user-space designspace coordinates.
#[derive(Clone, Debug)]
pub struct ExportedSource {
    pub filename: String,
    pub location: CoordMap,
}

/// Summary returned after exporting a `lilufo` document to DesignSpace + UFO.
#[derive(Clone, Debug)]
pub struct ExportReport {
    pub designspace_path: PathBuf,
    pub master_count: usize,
    pub hoi_peak_count: usize,
    pub glyph_count: usize,
    pub hoi_mode: HoiCompileMode,
    pub avar2_axis_count: usize,
    pub sources: Vec<ExportedSource>,
}

/// Export a `lilufo` document (or one named style) into a complete DesignSpace 5 + UFO 3 tree
/// using `SampledGvar` (universally compatible with `fontc`, DirectWrite, and PDF).
pub fn export_designspace(
    doc: &Document,
    style_name: Option<&str>,
    out_dir: &Path,
) -> Result<ExportReport, String> {
    export_designspace_inner(doc, style_name, out_dir, HoiCompileMode::SampledGvar, true)
}

/// Export a `lilufo` document using an explicit [`HoiCompileMode`] (`SampledGvar`, `Avar2Polynomial`, or `Avar2Basis`).
pub fn export_designspace_with_mode(
    doc: &Document,
    style_name: Option<&str>,
    out_dir: &Path,
    hoi_mode: HoiCompileMode,
) -> Result<ExportReport, String> {
    export_designspace_inner(doc, style_name, out_dir, hoi_mode, true)
}

/// Export only the real authored masters (plus any missing orthogonal axis-default brackets),
/// without baking HOI trajectories into intermediate UFOs. Intended for interactive GUI editors
/// (such as Runebender) that load `lilufo` trajectories natively.
pub fn export_designspace_masters_only(
    doc: &Document,
    style_name: Option<&str>,
    out_dir: &Path,
) -> Result<ExportReport, String> {
    export_designspace_inner(doc, style_name, out_dir, HoiCompileMode::SampledGvar, false)
}

fn export_designspace_inner(
    doc: &Document,
    style_name: Option<&str>,
    out_dir: &Path,
    hoi_mode: HoiCompileMode,
    bake_hoi: bool,
) -> Result<ExportReport, String> {
    let effective_mode = match hoi_mode {
        HoiCompileMode::Dual => HoiCompileMode::SampledGvar,
        other => other,
    };
    let entries = doc.style_entries();
    let (_resolved_style_key, style_info, kerning_map, glyphs) = match style_name {
        Some(want) => entries
            .into_iter()
            .find(|(k, _, _, _)| *k == want)
            .ok_or_else(|| format!("style {want:?} not found"))?,
        None => entries
            .into_iter()
            .next()
            .ok_or_else(|| "document defines no styles".to_owned())?,
    };

    fs::create_dir_all(out_dir).map_err(|e| format!("creating {}: {e}", out_dir.display()))?;

    let axes = style_info.axes.as_ref().or(doc.axes.as_ref());
    let default_loc = axes.map(AxesDocument::default_location).unwrap_or_default();

    // 1. Collect all required master locations:
    //    default origin + authored full/sparse samples + missing orthogonal brackets + sparse delta peaks + HOI peaks.
    let mut master_locs: Vec<MasterEntry> = Vec::new();
    let mut seen_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
    let mut full_master_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
    let mut sparse_glyphs_by_loc: BTreeMap<Vec<(String, i64)>, BTreeSet<String>> = BTreeMap::new();

    let mut push_loc =
        |label: String, loc: CoordMap, poly: Option<HoiMasterOverride>, mark_full: bool| -> bool {
            let filled = fill_defaults(axes, &loc);
            let key = coord_key(&filled);
            if mark_full {
                full_master_keys.insert(key.clone());
            }
            if seen_keys.insert(key.clone()) {
                master_locs.push(MasterEntry {
                    label,
                    loc: filled,
                    base_key: key,
                    poly_override: poly,
                });
                true
            } else {
                false
            }
        };

    push_loc("Default".to_owned(), default_loc.clone(), None, true);

    let mut full_sample_locs: Vec<CoordMap> = vec![default_loc.clone()];
    let mut collect_sample = |owner_glyph: &str,
                              sample: &crate::model::Sample|
     -> Result<(), String> {
        let loc = sample.at.resolve(axes)?;
        let filled = fill_defaults(axes, &loc);
        let key = coord_key(&filled);
        sparse_glyphs_by_loc
            .entry(key.clone())
            .or_default()
            .insert(owner_glyph.to_owned());

        let sparse = is_sparse_sample(sample, axes, &key);
        if !sparse && !full_sample_locs.iter().any(|x| coord_key(x) == key) {
            full_sample_locs.push(filled);
        }
        push_loc(sample.id.clone(), loc.clone(), None, !sparse);

        // C5 fix: emit explicit `support` boundary anchor locations so `VariationModel` clips
        // sparse tents at the exact authored `[min, peak, max]` edges instead of expanding to `default`.
        // Skip synthetic support-boundary masters when `!bake_hoi` (interactive editor master loading).
        if bake_hoi && !sample.support.is_empty() {
            let filled_peak = fill_defaults(axes, &loc);
            let mut per_axis_edges: Vec<(String, Vec<f64>)> = Vec::new();
            for (tag, &[smin, speak, smax]) in &sample.support {
                let (ax_min, ax_def, ax_max) = axes
                    .and_then(|a| a.axis(tag))
                    .map_or((smin.min(speak), speak, smax.max(speak)), |a| {
                        (a.min, a.default, a.max)
                    });
                let mut edges = vec![speak.clamp(ax_min, ax_max)];
                for bound in [smin, smax] {
                    let b = bound.clamp(ax_min, ax_max);
                    if (b - speak).abs() > 1e-4
                        && (b - ax_def).abs() > 1e-4
                        && !edges.iter().any(|e| (*e - b).abs() < 1e-4)
                    {
                        edges.push(b);
                    }
                }
                per_axis_edges.push((tag.clone(), edges));
            }
            // Emit boundary edge combinations along the support axes (bounded by active support axes).
            let mut combos: Vec<CoordMap> = vec![filled_peak.clone()];
            for (tag, edges) in &per_axis_edges {
                let mut next = Vec::new();
                for base in &combos {
                    for &v in edges {
                        let mut c = base.clone();
                        c.insert(tag.clone(), v);
                        next.push(c);
                    }
                }
                combos = next;
                if combos.len() > 64 {
                    combos.truncate(64);
                }
            }
            for (eidx, edge_loc) in combos.into_iter().enumerate() {
                if coord_key(&edge_loc) != coord_key(&filled_peak) {
                    push_loc(
                        format!("{}_edge{eidx}", sample.id),
                        edge_loc.clone(),
                        None,
                        true,
                    );
                    // Also ensure on-axis default projection exists for interior boundary edges.
                    for (tag, _) in &per_axis_edges {
                        if let Some(&ev) = edge_loc.get(tag)
                            && let Some(ax) = axes.and_then(|a| a.axis(tag))
                            && (ev - ax.default).abs() > 1e-4
                        {
                            let mut proj = default_loc.clone();
                            proj.insert(tag.clone(), ev);
                            push_loc(format!("{}_proj_{tag}_{eidx}", sample.id), proj, None, true);
                        }
                    }
                }
            }
        }
        Ok(())
    };

    for (gname, glyph) in glyphs {
        for sample in &glyph.samples {
            collect_sample(gname, sample)?;
        }
        // H7 fix: also collect variant-only samples into master locations.
        for variant in &glyph.variants {
            let alt_name = format!("{gname}.{}", variant.id);
            for sample in &variant.samples {
                collect_sample(&alt_name, sample)?;
            }
        }
    }
    // H7 fix: also collect metric-only sample locations.
    for (midx, ms) in style_info.metric_samples.iter().enumerate() {
        let loc = ms.at.resolve(axes)?;
        push_loc(format!("MetricSample{midx}"), loc, None, true);
    }
    // During compilation lowering (`bake_hoi`), also collect style-level `stroke_samples`
    // locations when any glyph inherits `style.default_stroke`.
    if bake_hoi
        && glyphs.values().any(|g| {
            g.origin
                .contours
                .iter()
                .any(|c| c.stroke.as_ref().is_some_and(|s| s.inherit))
        })
    {
        for (sidx, ss) in style_info.stroke_samples.iter().enumerate() {
            let loc = ss.at.resolve(axes)?;
            push_loc(format!("StrokeSample{sidx}"), loc, None, true);
        }
    }

    // Automatically add missing orthogonal axis-default supports (e.g., normal-width Bold/Black).
    let brackets = missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs);
    for (idx, (u_loc, _, _, _)) in brackets.into_iter().enumerate() {
        push_loc(format!("AutoSupport{idx}"), u_loc, None, true);
    }

    // Snapshot orthogonal full-master slices BEFORE HOI dispatch so CircularArc sweep checks and
    // cross-axis polynomial/sampled peaks see every orthogonal pole.
    let mut full_slices_snapshot = full_sample_locs.clone();
    for (u_loc, _, _, _) in missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs) {
        full_slices_snapshot.push(u_loc);
    }

    // Analytically collect HOI trajectory spans (spec §9.3 default tolerance = 0.25 font units).
    let max_err = doc
        .font
        .compile_policy
        .as_ref()
        .and_then(|p| p.hoi_max_error_units)
        .unwrap_or(0.25);
    let mut hoi_peak_count = 0usize;
    let mut avar2_spans: Vec<Avar2HoiSpan> = Vec::new();
    let mut avar2_span_seen: BTreeSet<Avar2SpanKey> = BTreeSet::new();
    // Trajectories handled by `avar2` per glyph (keyed by glyph name -> set of trajectory IDs),
    // stripped during non-default `sampled_gvar` fallback master evaluation to prevent double-contribution.
    let mut avar2_handled_trajs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut used_axis_tags: BTreeSet<String> = axes
        .map(|a| a.axes.iter().map(|ax| ax.tag.clone()).collect())
        .unwrap_or_default();

    // Group sampled_gvar trajectories by `(axis, a0, a1)` and find worst-case required segments.
    let mut span_segments: BTreeMap<(String, i64, i64), (f64, f64, usize)> = BTreeMap::new();
    if bake_hoi {
        let mut next_hidden_idx = 0usize;
        for (gname, glyph) in glyphs {
            // Collect trajectories from base glyph AND any topological variants.
            let mut all_trajs: Vec<(String, &crate::model::Trajectory)> = glyph
                .trajectories
                .iter()
                .map(|t| (gname.clone(), t))
                .collect();
            for v in &glyph.variants {
                let alt_name = format!("{gname}.{}", v.id);
                for t in &v.trajectories {
                    all_trajs.push((alt_name.clone(), t));
                }
            }
            for (owner_name, traj) in all_trajs {
                if traj.suspended.is_some() {
                    continue;
                }
                let l0 = traj.span[0].resolve(axes)?;
                let l1 = traj.span[1].resolve(axes)?;
                let a0 = l0.get(&traj.axis).copied().unwrap_or(0.0);
                let a1 = l1.get(&traj.axis).copied().unwrap_or(1.0);
                if (a1 - a0).abs() < 1e-9 {
                    continue;
                }
                let tkey = timing_key(&traj.timing);
                let a0_m = (a0 * 1000.0).round() as i64;
                let a1_m = (a1 * 1000.0).round() as i64;
                let poly_key: Avar2SpanKey = (traj.axis.clone(), a0_m, a1_m, tkey.clone(), None);
                let sample_key = (traj.axis.clone(), a0_m, a1_m);
                let ax_default = axes
                    .and_then(|a| a.axis(&traj.axis))
                    .map_or(a0, |a| a.default);
                let (lo, hi) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
                let crosses_default = lo < ax_default - 1e-4 && hi > ax_default + 1e-4;
                let reversed = hi <= ax_default + 1e-4;
                let needs_orth = !traj.support.is_empty()
                    || traj.frame == TrajectoryFrame::Chord
                    || traj.frame == TrajectoryFrame::World
                    || matches!(traj.curve, TrajectoryCurve::CircularArc { .. });
                let is_strict_quadratic =
                    matches!(traj.curve, TrajectoryCurve::QuadraticBezier { .. })
                        && traj.join_lower.as_deref().is_none_or(|j| j == "corner")
                        && traj.join_upper.as_deref().is_none_or(|j| j == "corner");

                // Analyze CircularArc sweeps across ALL targets & orthogonal slices once.
                let arc_analysis = match &traj.curve {
                    TrajectoryCurve::CircularArc {
                        center,
                        direction,
                        sweep_deg,
                    } => Some(analyze_circular_arc(
                        glyph,
                        axes,
                        &default_loc,
                        &full_slices_snapshot,
                        traj,
                        a0,
                        a1,
                        *center,
                        direction == "cw",
                        *sweep_deg,
                    )?),
                    _ => None,
                };

                if effective_mode == HoiCompileMode::Avar2Basis
                    && traj.handle_policy != HandlePolicy::ProportionalChord
                {
                    let basis_choice: Option<(Avar2SpanKey, Avar2SpanKind)> = match &arc_analysis {
                        Some(info) if info.max_abs_sweep > std::f64::consts::FRAC_PI_2 + 1e-4 => {
                            info.uniform_trig_sweep.map(|sweep_rad| {
                                let sweep_mdeg = (sweep_rad.to_degrees() * 1000.0).round() as i64;
                                let key = (
                                    traj.axis.clone(),
                                    a0_m,
                                    a1_m,
                                    tkey.clone(),
                                    Some(sweep_mdeg),
                                );
                                (
                                    key,
                                    Avar2SpanKind::TrigArc {
                                        sweep_rad,
                                        channels: Vec::new(),
                                    },
                                )
                            })
                        }
                        _ => Some((
                            poly_key.clone(),
                            Avar2SpanKind::Bernstein {
                                quadratic_only: is_strict_quadratic,
                                channels: Vec::new(),
                            },
                        )),
                    };

                    if let Some((bkey, bkind)) = basis_choice {
                        if avar2_span_seen.insert(bkey.clone()) {
                            avar2_spans.push(Avar2HoiSpan {
                                span_key: bkey,
                                axis_tag: traj.axis.clone(),
                                a0,
                                a1,
                                needs_orthogonal_slices: needs_orth,
                                timing: traj.timing.clone(),
                                kind: bkind,
                                hidden_tags: Vec::new(),
                                hidden_names: Vec::new(),
                            });
                        } else if let Some(existing) =
                            avar2_spans.iter_mut().find(|s| s.span_key == bkey)
                        {
                            if needs_orth {
                                existing.needs_orthogonal_slices = true;
                            }
                            if let Avar2SpanKind::Bernstein { quadratic_only, .. } =
                                &mut existing.kind
                                && !is_strict_quadratic
                            {
                                *quadratic_only = false;
                            }
                        }
                        avar2_handled_trajs
                            .entry(owner_name)
                            .or_default()
                            .insert(traj.id.clone());
                        continue;
                    }
                }

                let arc_ok_for_poly = arc_analysis
                    .as_ref()
                    .is_none_or(|info| info.max_abs_sweep <= std::f64::consts::FRAC_PI_2 + 1e-4);
                let can_use_avar2_poly = effective_mode == HoiCompileMode::Avar2Polynomial
                    && !crosses_default
                    && traj.handle_policy != HandlePolicy::ProportionalChord
                    && arc_ok_for_poly;
                if can_use_avar2_poly {
                    if avar2_span_seen.insert(poly_key.clone()) {
                        avar2_spans.push(Avar2HoiSpan {
                            span_key: poly_key,
                            axis_tag: traj.axis.clone(),
                            a0,
                            a1,
                            needs_orthogonal_slices: needs_orth,
                            timing: traj.timing.clone(),
                            kind: Avar2SpanKind::Monomial {
                                reversed,
                                quadratic_only: is_strict_quadratic,
                            },
                            hidden_tags: Vec::new(),
                            hidden_names: Vec::new(),
                        });
                    } else if let Some(existing) =
                        avar2_spans.iter_mut().find(|s| s.span_key == poly_key)
                    {
                        if needs_orth {
                            existing.needs_orthogonal_slices = true;
                        }
                        if let Avar2SpanKind::Monomial { quadratic_only, .. } = &mut existing.kind
                            && !is_strict_quadratic
                        {
                            *quadratic_only = false;
                        }
                    }
                    avar2_handled_trajs
                        .entry(owner_name)
                        .or_default()
                        .insert(traj.id.clone());
                    continue;
                }
                let segs = estimate_trajectory_segments(axes, glyph, traj, max_err)?;
                let entry = span_segments.entry(sample_key).or_insert((a0, a1, 2));
                entry.2 = entry.2.max(segs).clamp(2, 64);
            }
            // H3 fix: emit smooth intermediate peaks for `hoi_pass_through` knot chains across
            // ALL axes & orthogonal slices using actual deviation-bounded segment counts.
            let mut pt_axes: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for sample in &glyph.samples {
                if sample.interpolation == SampleInterpolation::HoiPassThrough
                    && let Ok(loc) = sample.at.resolve(axes)
                {
                    let norm = normalize_location(axes, &default_loc, &loc);
                    for ax_tag in norm.keys() {
                        if let Some(&u) = loc.get(ax_tag) {
                            pt_axes.entry(ax_tag.clone()).or_default().push(u);
                        }
                    }
                }
            }
            for (ax_tag, mut vals) in pt_axes {
                if let Some(ax) = axes.and_then(|a| a.axis(&ax_tag)) {
                    vals.push(ax.default);
                    for sample in &glyph.samples {
                        if let Ok(loc) = sample.at.resolve(axes)
                            && let Some(&u) = loc.get(&ax_tag)
                        {
                            vals.push(u);
                        }
                    }
                    vals.sort_by(f64::total_cmp);
                    vals.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
                    for pair in vals.windows(2) {
                        let key = (
                            ax_tag.clone(),
                            (pair[0] * 1000.0).round() as i64,
                            (pair[1] * 1000.0).round() as i64,
                        );
                        let segs = estimate_pass_through_segments(
                            axes,
                            glyph,
                            &default_loc,
                            &ax_tag,
                            pair[0],
                            pair[1],
                            max_err,
                        )?;
                        let entry = span_segments.entry(key).or_insert((pair[0], pair[1], segs));
                        entry.2 = entry.2.max(segs).clamp(4, 64);
                    }
                }
            }
        }
        // Build basis channels (for Avar2Basis) and allocate exact hidden axis count per span.
        for (idx, span) in avar2_spans.iter_mut().enumerate() {
            let t_def = axes.and_then(|a| a.axis(&span.axis_tag)).and_then(|ax| {
                let n0 = ax.normalize(span.a0);
                let n1 = ax.normalize(span.a1);
                if (n0 < -1e-6 && n1 > 1e-6) || (n1 < -1e-6 && n0 > 1e-6) {
                    Some((-n0) / (n1 - n0))
                } else {
                    None
                }
            });
            let timing = span.timing.clone();
            let is_linear_timing = matches!(&timing, TrajectoryTiming::Linear)
                || matches!(&timing, TrajectoryTiming::Preset(p) if p == "linear");
            let count = match &mut span.kind {
                Avar2SpanKind::Monomial { quadratic_only, .. } => {
                    if *quadratic_only {
                        2
                    } else {
                        3
                    }
                }
                Avar2SpanKind::Bernstein {
                    quadratic_only,
                    channels,
                } => {
                    let num_steps = if is_linear_timing { 20 } else { 24 };
                    channels.clear();
                    if *quadratic_only {
                        if let Some(ch) = build_basis_channel(0, num_steps, t_def, |t| {
                            let s = timing.progress(t);
                            3.0 * s * (1.0 - s)
                        }) {
                            channels.push(ch);
                        }
                    } else {
                        if let Some(ch0) = build_basis_channel(0, num_steps, t_def, |t| {
                            let s = timing.progress(t);
                            let omt = 1.0 - s;
                            3.0 * s * omt * omt
                        }) {
                            channels.push(ch0);
                        }
                        if let Some(ch1) = build_basis_channel(1, num_steps, t_def, |t| {
                            let s = timing.progress(t);
                            3.0 * s * s * (1.0 - s)
                        }) {
                            channels.push(ch1);
                        }
                    }
                    channels.len()
                }
                Avar2SpanKind::TrigArc {
                    sweep_rad,
                    channels,
                } => {
                    let theta_total = *sweep_rad;
                    let num_steps = if theta_total.abs() <= std::f64::consts::PI + 1e-4 {
                        24
                    } else {
                        36
                    };
                    let cos_end_minus_1 = theta_total.cos() - 1.0;
                    let sin_end = theta_total.sin();
                    channels.clear();
                    if let Some(ch0) = build_basis_channel(0, num_steps, t_def, |t| {
                        let s = timing.progress(t);
                        ((s * theta_total).cos() - 1.0) - s * cos_end_minus_1
                    }) {
                        channels.push(ch0);
                    }
                    if let Some(ch1) = build_basis_channel(1, num_steps, t_def, |t| {
                        let s = timing.progress(t);
                        (s * theta_total).sin() - s * sin_end
                    }) {
                        channels.push(ch1);
                    }
                    channels.len()
                }
            };
            span.hidden_tags =
                allocate_hidden_tags(count, &mut next_hidden_idx, &mut used_axis_tags);
            span.hidden_names = (1..=count).map(|k| format!("HOI {idx} Axis {k}")).collect();
        }
    }

    // Build augmented AxesDocument when avar2 hidden companion axes are present.
    let mut export_axes = axes.cloned().unwrap_or_default();
    for span in &avar2_spans {
        for (ch_idx, (tag, name)) in span.hidden_tags.iter().zip(&span.hidden_names).enumerate() {
            let axis_min = match &span.kind {
                Avar2SpanKind::Bernstein { channels, .. }
                | Avar2SpanKind::TrigArc { channels, .. }
                    if channels.get(ch_idx).is_some_and(|c| c.bipolar) =>
                {
                    -100.0
                }
                _ => 0.0,
            };
            export_axes.axes.push(Axis {
                tag: tag.clone(),
                name: name.clone(),
                kind: AxisKind::Parametric,
                hidden: true,
                min: axis_min,
                default: 0.0,
                max: 100.0,
                values: vec![],
                map: vec![],
            });
        }
    }
    // Fill hidden companion axes to default=0 on all already-collected base masters.
    for entry in &mut master_locs {
        for span in &avar2_spans {
            for tag in &span.hidden_tags {
                entry.loc.entry(tag.clone()).or_insert(0.0);
            }
        }
    }
    let mut seen_export_keys: BTreeSet<Vec<(String, i64)>> =
        master_locs.iter().map(|e| coord_key(&e.loc)).collect();

    // Emit hidden-axis masters per avar2 HOI span on the default slice, plus cross-axis
    // interaction masters on any non-default orthogonal pole when chord/support varies.
    for span in &avar2_spans {
        let mut poly_slices: Vec<CoordMap> = vec![default_loc.clone()];
        let mut poly_seen: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
        poly_seen.insert(coord_key(&default_loc));
        if span.needs_orthogonal_slices {
            let ax_def = axes
                .and_then(|a| a.axis(&span.axis_tag))
                .map_or(span.a0, |a| a.default);
            for loc in &full_slices_snapshot {
                let mut orth = fill_defaults(axes, loc);
                orth.insert(span.axis_tag.clone(), ax_def);
                if poly_seen.insert(coord_key(&orth)) {
                    poly_slices.push(orth);
                }
            }
        }
        match &span.kind {
            Avar2SpanKind::Monomial { reversed, .. } => {
                let max_stage = span.hidden_tags.len() as u8;
                for (slice_idx, orth_loc) in poly_slices.into_iter().enumerate() {
                    let mut base = fill_defaults(Some(&export_axes), &orth_loc);
                    let slice_tag = if slice_idx == 0 {
                        String::new()
                    } else {
                        format!("_s{slice_idx}")
                    };
                    for stage in 1..=max_stage {
                        let active_count = usize::from(stage);
                        for (k, tag) in span.hidden_tags.iter().enumerate() {
                            base.insert(tag.clone(), if k < active_count { 100.0 } else { 0.0 });
                        }
                        let key = coord_key(&base);
                        if seen_export_keys.insert(key.clone()) {
                            full_master_keys.insert(key.clone());
                            master_locs.push(MasterEntry {
                                label: format!("HOI_{}{slice_tag}_poly{stage}", span.axis_tag),
                                loc: base.clone(),
                                base_key: key,
                                poly_override: Some(HoiMasterOverride::Monomial {
                                    span_key: span.span_key.clone(),
                                    orth_loc: orth_loc.clone(),
                                    reversed: *reversed,
                                    stage,
                                }),
                            });
                            hoi_peak_count += 1;
                        }
                    }
                }
            }
            Avar2SpanKind::Bernstein { channels, .. } | Avar2SpanKind::TrigArc { channels, .. } => {
                let is_trig = matches!(span.kind, Avar2SpanKind::TrigArc { .. });
                let kind_tag = if is_trig { "trig" } else { "bern" };
                for (slice_idx, orth_loc) in poly_slices.into_iter().enumerate() {
                    let slice_tag = if slice_idx == 0 {
                        String::new()
                    } else {
                        format!("_s{slice_idx}")
                    };
                    for (ch_idx, (ch, htag)) in channels.iter().zip(&span.hidden_tags).enumerate() {
                        let poles: &[(f64, &str)] = if ch.bipolar {
                            &[(100.0, "p"), (-100.0, "n")]
                        } else {
                            &[(100.0, "")]
                        };
                        for &(pole_val, pole_suffix) in poles {
                            let mut loc = fill_defaults(Some(&export_axes), &orth_loc);
                            loc.insert(htag.clone(), pole_val);
                            let key = coord_key(&loc);
                            if seen_export_keys.insert(key.clone()) {
                                full_master_keys.insert(key.clone());
                                let sign_mul = if pole_val >= 0.0 { 1.0 } else { -1.0 };
                                master_locs.push(MasterEntry {
                                    label: format!(
                                        "HOI_{}{slice_tag}_{kind_tag}{}{pole_suffix}",
                                        span.axis_tag,
                                        ch_idx + 1
                                    ),
                                    loc,
                                    base_key: key,
                                    poly_override: Some(HoiMasterOverride::Basis {
                                        span_key: span.span_key.clone(),
                                        orth_loc: orth_loc.clone(),
                                        is_trig,
                                        component: ch.component,
                                        factor: sign_mul * ch.scale * ch.sign,
                                    }),
                                });
                                hoi_peak_count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // Emit intermediate HOI masters along each sampled_gvar trajectory span at every orthogonal full-master slice,
    // including any `axis.map` user-space breakpoints inside `(a0, a1)` (H4 fix).
    for ((axis_tag, _, _), (a0, a1, seg_count)) in span_segments {
        let mut orth_slices: Vec<CoordMap> = Vec::new();
        let mut orth_seen: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();
        for loc in &full_slices_snapshot {
            let v = loc.get(&axis_tag).copied().unwrap_or(a0);
            if (v - a0).abs() < 1e-4 || (v - a1).abs() < 1e-4 {
                let mut slice = loc.clone();
                slice.insert(axis_tag.clone(), a0);
                if orth_seen.insert(coord_key(&slice)) {
                    orth_slices.push(slice);
                }
            }
        }
        if orth_slices.is_empty() {
            orth_slices.push(default_loc.clone());
        }
        let mut sample_u_vals: Vec<f64> = Vec::new();
        for k in 1..seg_count {
            let t = k as f64 / seg_count as f64;
            sample_u_vals.push(((a0 + t * (a1 - a0)) * 100.0).round() / 100.0);
        }
        let (lo_u, hi_u) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
        if let Some(ax) = axes.and_then(|a| a.axis(&axis_tag)) {
            for &[u_bp, _] in &ax.map {
                if u_bp > lo_u + 1e-4 && u_bp < hi_u - 1e-4 {
                    sample_u_vals.push(u_bp);
                }
            }
        }
        sample_u_vals.sort_by(f64::total_cmp);
        sample_u_vals.dedup_by(|a, b| (*a - *b).abs() < 1e-4);

        for slice in orth_slices {
            for (k_idx, u_val) in sample_u_vals.iter().enumerate() {
                let mut peak = fill_defaults(Some(&export_axes), &slice);
                peak.insert(axis_tag.clone(), *u_val);
                let pkey = coord_key(&peak);
                if seen_export_keys.insert(pkey.clone()) {
                    full_master_keys.insert(pkey.clone());
                    master_locs.push(MasterEntry {
                        label: format!("HOI_{axis_tag}_{}of{}", k_idx + 1, sample_u_vals.len() + 1),
                        loc: peak,
                        base_key: pkey,
                        poly_override: None,
                    });
                    hoi_peak_count += 1;
                }
            }
        }
    }

    // 2. Determine glyph export order, variant alternate glyphs, and production name mapping.
    let mut glyph_order = resolve_glyph_order(doc, glyphs);
    let mut ps_names: BTreeMap<String, String> = BTreeMap::new();
    let mut skip_export: Vec<String> = Vec::new();
    let mut variant_rules: Vec<VariantRule> = Vec::new();
    let mut extra_variant_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();

    for gname in glyph_order.clone() {
        if let Some(g) = glyphs.get(&gname) {
            if let Some(pname) = &g.production_name {
                ps_names.insert(gname.clone(), pname.clone());
            }
            if !g.export {
                skip_export.push(gname.clone());
            }
            for variant in &g.variants {
                let alt_name = format!("{gname}.{}", variant.id);
                if !glyphs.contains_key(&alt_name) && !extra_variant_glyphs.contains_key(&alt_name)
                {
                    let mut alt_glyph = g.clone();
                    alt_glyph.unicodes.clear();
                    alt_glyph.production_name = None;
                    alt_glyph.origin = variant.origin.clone();
                    alt_glyph.samples = variant.samples.clone();
                    alt_glyph.trajectories = variant.trajectories.clone();
                    alt_glyph.variants.clear();
                    extra_variant_glyphs.insert(alt_name.clone(), alt_glyph);
                    glyph_order.push(alt_name.clone());
                }
                variant_rules.push((
                    format!("variant_{gname}_{}", variant.id),
                    gname.clone(),
                    alt_name,
                    variant.when.clone(),
                ));
            }
        }
    }

    // Build an export-only view of glyphs where base glyphs strip `variants` (so they stay
    // topologically compatible across all masters) and alternate variant glyphs are exported beside them.
    let mut export_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();
    for (name, g) in glyphs {
        let mut clean = g.clone();
        clean.variants.clear();
        export_glyphs.insert(name.clone(), clean);
    }
    export_glyphs.extend(extra_variant_glyphs);

    // Combine horizontal LTR + RTL kerning groups & tables for UFO export so fontc/ufo2ft's
    // bidi-aware KernFeatureWriter emits proper LTR + RTL GPOS kern lookups together.
    let merged_kerning = merge_horizontal_kerning(kerning_map);

    // During compilation lowering (`bake_hoi == true`), pre-expand stroked glyphs across all
    // participating masters so OpenType compilers receive closed filled contours with guaranteed
    // cross-master topology compatibility. Interactive master exports (`bake_hoi == false`)
    // preserve live unexpanded centerline contours untouched.
    let mut expanded_strokes: BTreeMap<(usize, String), (Vec<Contour>, ContourRows)> =
        BTreeMap::new();
    if bake_hoi {
        let mut eval_doc = doc.clone();
        eval_doc.axes = axes.cloned();
        eval_doc.styles.clear();
        eval_doc.style = Some(style_info.clone());
        eval_doc.glyphs = export_glyphs.clone();
        let has_authored_avar2 = doc.axes.as_ref().is_some_and(|a| !a.avar2.is_empty())
            || axes.is_some_and(|a| !a.avar2.is_empty());

        for gname in &glyph_order {
            let Some(glyph) = export_glyphs.get(gname) else {
                continue;
            };
            if !glyph.origin.contours.iter().any(|c| c.stroke.is_some()) {
                continue;
            }
            let mut master_indices: Vec<usize> = Vec::new();
            let mut evals: Vec<EvaluatedGlyph> = Vec::new();
            for (idx, entry) in master_locs.iter().enumerate() {
                let is_sparse_master = idx > 0
                    && entry.poly_override.is_none()
                    && !full_master_keys.contains(&entry.base_key);
                if is_sparse_master
                    && !sparse_glyphs_by_loc
                        .get(&entry.base_key)
                        .is_some_and(|set| set.contains(gname))
                {
                    continue;
                }
                let eval = if let Some(poly) = entry.poly_override.as_ref() {
                    evaluate_hoi_override_master(&eval_doc, gname, glyph, &default_loc, poly)?
                } else {
                    let filtered_opt = filter_avar2_trajectories_for_loc(
                        glyph,
                        axes,
                        &entry.loc,
                        avar2_handled_trajs.get(gname),
                    );
                    let eval_glyph = filtered_opt.as_ref().unwrap_or(glyph);
                    if has_authored_avar2 || filtered_opt.is_some() {
                        let style_stroke = evaluate_style_stroke(style_info, axes, &entry.loc)?;
                        evaluate_glyph_at_effective_with_stroke(
                            eval_glyph,
                            axes,
                            style_stroke.as_ref(),
                            &entry.loc,
                            true,
                        )?
                    } else {
                        evaluate_glyph_with_options(&eval_doc, None, gname, &entry.loc, true)?
                    }
                };
                master_indices.push(idx);
                evals.push(eval);
            }
            if evals.iter().any(EvaluatedGlyph::has_stroked_contours) {
                let expanded_list = expand_stroked_glyph_masters(&evals);
                for (m_idx, exp) in master_indices.into_iter().zip(expanded_list) {
                    expanded_strokes.insert((m_idx, gname.clone()), exp);
                }
            }
        }
    }

    // 3. Emit each master UFO directory (full or sparse).
    let family_name = doc.font.family_name.primary();
    let family_slug = sanitize_filename(family_name);
    let mut ds_sources: Vec<(String, String, CoordMap, bool)> = Vec::new();
    let mut used_style_labels: BTreeSet<String> = BTreeSet::new();
    let mut used_ufo_filenames: BTreeSet<String> = BTreeSet::new();

    for (idx, entry) in master_locs.iter().enumerate() {
        let raw_label = if idx == 0 {
            bookmark_name_for_loc(axes, &entry.loc).unwrap_or_else(|| style_info.name.clone())
        } else if entry.poly_override.is_none() {
            bookmark_name_for_loc(axes, &entry.loc)
                .unwrap_or_else(|| sanitize_filename(&entry.label))
        } else {
            sanitize_filename(&entry.label)
        };
        let style_label = unique_master_label(&raw_label, idx, &mut used_style_labels);
        let ufo_filename =
            unique_ufo_filename(&family_slug, &style_label, idx, &mut used_ufo_filenames);
        let ufo_dir = out_dir.join(&ufo_filename);
        let is_sparse_master =
            idx > 0 && entry.poly_override.is_none() && !full_master_keys.contains(&entry.base_key);
        if is_sparse_master
            && let Some(sparse_glyphs) = sparse_glyphs_by_loc.get(&entry.base_key)
            && !sparse_glyphs.is_empty()
        {
            write_sparse_master_ufo(
                doc,
                axes,
                style_info,
                &style_label,
                &entry.loc,
                &glyph_order,
                sparse_glyphs,
                &export_glyphs,
                &avar2_handled_trajs,
                idx,
                &expanded_strokes,
                bake_hoi,
                &ufo_dir,
            )?;
        } else {
            write_master_ufo(
                doc,
                axes,
                style_info,
                &style_label,
                &entry.loc,
                entry.poly_override.as_ref(),
                &default_loc,
                &glyph_order,
                &export_glyphs,
                &avar2_handled_trajs,
                &ps_names,
                &skip_export,
                &merged_kerning,
                kerning_map,
                idx,
                &expanded_strokes,
                bake_hoi,
                &ufo_dir,
            )?;
        }
        ds_sources.push((style_label, ufo_filename, entry.loc.clone(), idx == 0));
    }

    // 3b. Materialize bundled `features/includes/*` relative to `out_dir` (the parent directory
    //     of every exported `.ufo`, per UFO 3 `features.fea` include resolution rules).
    if let Some(features) = &doc.features {
        for (rel, content) in &features.includes {
            let clean = crate::io::sanitize_rel_subpath(rel)?;
            let dst = out_dir.join(clean);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            fs::write(&dst, content).map_err(|e| format!("{}: {e}", dst.display()))?;
        }
    }

    // 4. Write DesignSpace 5 (or 5.1 when avar2 mappings are present) XML.
    let ds_path = out_dir.join(format!("{family_slug}.designspace"));
    let ds_axes = if !avar2_spans.is_empty() {
        Some(&export_axes)
    } else {
        axes
    };
    let ds_xml = render_designspace(
        ds_axes,
        family_name,
        doc.font.stat.as_ref(),
        &ds_sources,
        &avar2_spans,
        &variant_rules,
        &ps_names,
        &skip_export,
    )?;
    fs::write(&ds_path, ds_xml).map_err(|e| format!("writing {}: {e}", ds_path.display()))?;

    let avar2_axis_count: usize = avar2_spans.iter().map(|s| s.hidden_tags.len()).sum();
    Ok(ExportReport {
        designspace_path: ds_path,
        master_count: master_locs.len(),
        hoi_peak_count,
        glyph_count: glyph_order.len(),
        hoi_mode: effective_mode,
        avar2_axis_count,
        sources: ds_sources
            .into_iter()
            .map(|(_, filename, location, _)| ExportedSource { filename, location })
            .collect(),
    })
}

struct CircularArcAnalysis {
    max_abs_sweep: f64,
    /// Present when every targeted point across all orthogonal slices shares the same signed sweep
    /// angle and constant radius around `center` (eligible for exact 2-axis trigonometric lowering).
    uniform_trig_sweep: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
fn analyze_circular_arc(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    default_loc: &CoordMap,
    full_slices_snapshot: &[CoordMap],
    traj: &crate::model::Trajectory,
    a0: f64,
    a1: f64,
    center: [f64; 2],
    cw: bool,
    sweep_deg: Option<f64>,
) -> Result<CircularArcAnalysis, String> {
    let ax_default = axes
        .and_then(|a| a.axis(&traj.axis))
        .map_or(a0, |a| a.default);
    let mut check_slices: Vec<CoordMap> = vec![default_loc.clone()];
    for loc in full_slices_snapshot {
        let mut s = fill_defaults(axes, loc);
        s.insert(traj.axis.clone(), ax_default);
        if !check_slices.iter().any(|x| coord_key(x) == coord_key(&s)) {
            check_slices.push(s);
        }
    }
    let mut max_abs_sweep = sweep_deg.map_or(0.0_f64, |d| d.abs().to_radians());
    let mut ref_sweep: Option<f64> = sweep_deg.map(|d| {
        let mag = d.abs().to_radians();
        if cw { -mag } else { mag }
    });
    let mut uniform_ok = true;

    let mut check_pair = |p0: [f64; 2], p1: [f64; 2]| {
        let sw = circular_arc_sweep(p0, p1, center, cw, sweep_deg);
        max_abs_sweep = max_abs_sweep.max(sw.abs());
        match ref_sweep {
            Some(rs) => {
                if (sw - rs).abs() > 1e-3 {
                    uniform_ok = false;
                }
            }
            None => ref_sweep = Some(sw),
        }
        // Verify constant radius (rigid rotation: rotating r0 by sw lands on r1).
        let r0 = [p0[0] - center[0], p0[1] - center[1]];
        let r1 = [p1[0] - center[0], p1[1] - center[1]];
        let (sin_s, cos_s) = sw.sin_cos();
        let rx = cos_s * r0[0] - sin_s * r0[1];
        let ry = sin_s * r0[0] + cos_s * r0[1];
        if (rx - r1[0]).hypot(ry - r1[1]) > 0.25 {
            uniform_ok = false;
        }
    };

    for orth in &check_slices {
        let mut loc0 = orth.clone();
        loc0.insert(traj.axis.clone(), a0);
        let mut loc1 = orth.clone();
        loc1.insert(traj.axis.clone(), a1);
        let e0 = evaluate_glyph_at_effective(glyph, axes, &loc0, false)?;
        let e1 = evaluate_glyph_at_effective(glyph, axes, &loc1, false)?;
        for contour in &glyph.origin.contours {
            let (Some(r0), Some(r1)) = (
                e0.contour_rows.get(&contour.id),
                e1.contour_rows.get(&contour.id),
            ) else {
                continue;
            };
            for seg in &contour.segments {
                let Some(k) = seg.sample_key() else {
                    continue;
                };
                let addr = format!("{}.{k}", contour.id);
                if !traj.targets.iter().any(|pat| {
                    pat.strip_suffix('*')
                        .map_or(addr == *pat, |pref| addr.starts_with(pref))
                }) {
                    continue;
                }
                if let (Some(pts0), Some(pts1)) = (r0.get(k), r1.get(k)) {
                    for (&p0, &p1) in pts0.iter().zip(pts1) {
                        check_pair(p0, p1);
                    }
                }
            }
        }
        let m0 = collect_target_positions(&glyph.origin.contours, &e0);
        let m1 = collect_target_positions(&glyph.origin.contours, &e1);
        for (addr, &p0) in &m0 {
            if (addr.starts_with("anchor:") || addr.starts_with("component:"))
                && traj.targets.iter().any(|pat| {
                    pat.strip_suffix('*')
                        .map_or(addr == pat, |pref| addr.starts_with(pref))
                })
                && let Some(&p1) = m1.get(addr)
            {
                check_pair(p0, p1);
            }
        }
    }

    Ok(CircularArcAnalysis {
        max_abs_sweep,
        uniform_trig_sweep: if uniform_ok { ref_sweep } else { None },
    })
}

fn tent_at_default(t: f64, t_def: Option<f64>) -> f64 {
    match t_def {
        Some(td) if td > 1e-9 && td < 1.0 - 1e-9 => {
            if t <= td {
                (t / td).clamp(0.0, 1.0)
            } else {
                ((1.0 - t) / (1.0 - td)).clamp(0.0, 1.0)
            }
        }
        _ => 0.0,
    }
}

fn build_basis_channel(
    component: u8,
    num_steps: usize,
    t_def: Option<f64>,
    raw_fn: impl Fn(f64) -> f64,
) -> Option<BasisChannel> {
    let f_def = t_def.map(&raw_fn).unwrap_or(0.0);
    let eval_res = |t: f64| raw_fn(t) - tent_at_default(t, t_def) * f_def;

    // Sample densely on [0, 1] to find exact bounds so no stop overflows [-100, 100].
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    const PROBE_STEPS: usize = 1024;
    for k in 0..=PROBE_STEPS {
        let t = k as f64 / PROBE_STEPS as f64;
        let v = eval_res(t);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    let abs_max = min_v.abs().max(max_v.abs());
    if abs_max < 1e-9 {
        return None;
    }

    let (bipolar, sign, scale) = if min_v < -1e-6 * abs_max && max_v > 1e-6 * abs_max {
        (true, 1.0, abs_max)
    } else if max_v >= 1e-6 * abs_max {
        (false, 1.0, max_v)
    } else {
        (false, -1.0, -min_v)
    };

    let mut t_samples: Vec<f64> = (0..=num_steps)
        .map(|k| k as f64 / num_steps as f64)
        .collect();
    if let Some(td) = t_def {
        t_samples.push(td);
    }
    t_samples.sort_by(f64::total_cmp);
    t_samples.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

    let lo_clamp = if bipolar { -100.0 } else { 0.0 };
    let stops = t_samples
        .into_iter()
        .map(|t| {
            let v = eval_res(t);
            let h = ((sign * v / scale) * 100.0).clamp(lo_clamp, 100.0);
            let h_clean = if h.abs() < 1e-6 { 0.0 } else { h };
            (t, h_clean)
        })
        .collect();

    Some(BasisChannel {
        component,
        scale,
        sign,
        bipolar,
        stops,
    })
}

fn filter_avar2_trajectories_for_loc(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    user_loc: &CoordMap,
    handled_ids: Option<&BTreeSet<String>>,
) -> Option<Glyph> {
    let ids = handled_ids?;
    if ids.is_empty() {
        return None;
    }
    let needs_strip = glyph.trajectories.iter().any(|t| {
        if !ids.contains(&t.id) {
            return false;
        }
        let ax_def = axes
            .and_then(|a| a.axis(&t.axis))
            .map_or(0.0, |a| a.default);
        let u = user_loc.get(&t.axis).copied().unwrap_or(ax_def);
        (u - ax_def).abs() > 1e-4
    });
    if !needs_strip {
        return None;
    }
    let mut filtered = glyph.clone();
    filtered.trajectories.retain(|t| {
        if !ids.contains(&t.id) {
            return true;
        }
        let ax_def = axes
            .and_then(|a| a.axis(&t.axis))
            .map_or(0.0, |a| a.default);
        let u = user_loc.get(&t.axis).copied().unwrap_or(ax_def);
        (u - ax_def).abs() <= 1e-4
    });
    Some(filtered)
}

fn timing_key(timing: &TrajectoryTiming) -> String {
    serde_json::to_string(timing).unwrap_or_else(|_| "linear".to_owned())
}

fn is_sparse_sample(
    sample: &crate::model::Sample,
    axes: Option<&AxesDocument>,
    filled_key: &[(String, i64)],
) -> bool {
    let is_delta_only = sample.deltas.is_some()
        && sample.contours.is_empty()
        && sample.width.is_none()
        && sample.v_advance.is_none()
        && sample.anchors.is_empty()
        && sample.components.is_empty();
    if is_delta_only {
        return true;
    }
    if let Some(axes_doc) = axes {
        if let LocationSpec::Bookmark(raw) = &sample.at {
            let bkey = raw.strip_prefix('@').unwrap_or(raw);
            if let Some(bm) = axes_doc.bookmarks.get(bkey) {
                return bm.coverage == BookmarkCoverage::Sparse;
            }
        }
        let mut matched_full = false;
        let mut matched_sparse = false;
        for bm in axes_doc.bookmarks.values() {
            if coord_key(&fill_defaults(Some(axes_doc), &bm.at)) == filled_key {
                match bm.coverage {
                    BookmarkCoverage::Full => matched_full = true,
                    BookmarkCoverage::Sparse => matched_sparse = true,
                }
            }
        }
        if matched_sparse && !matched_full {
            return true;
        }
    }
    false
}

fn title_case_label(raw: &str) -> String {
    let words: Vec<String> = raw
        .split(|c: char| c == '_' || c == '-' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = String::with_capacity(w.len());
                    for c in first.to_uppercase() {
                        s.push(c);
                    }
                    s.push_str(chars.as_str());
                    s
                }
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        raw.to_owned()
    } else {
        words.join(" ")
    }
}

fn bookmark_name_for_loc(axes: Option<&AxesDocument>, loc: &CoordMap) -> Option<String> {
    let axes_doc = axes?;
    let mut base_loc = axes_doc.default_location();
    for ax in &axes_doc.axes {
        if let Some(&v) = loc.get(&ax.tag) {
            base_loc.insert(ax.tag.clone(), v);
        }
    }
    let target_key = coord_key(&base_loc);
    // Prefer Full coverage bookmarks when multiple bookmarks point to the same location.
    for want_coverage in [BookmarkCoverage::Full, BookmarkCoverage::Sparse] {
        for (bname, bm) in &axes_doc.bookmarks {
            if bm.coverage == want_coverage
                && coord_key(&fill_defaults(Some(axes_doc), &bm.at)) == target_key
            {
                let titled = title_case_label(bname);
                if !titled.is_empty() {
                    return Some(titled);
                }
            }
        }
    }
    None
}

fn unique_master_label(raw: &str, idx: usize, used: &mut BTreeSet<String>) -> String {
    if used.insert(raw.to_ascii_lowercase()) {
        return raw.to_owned();
    }
    let mut candidate = format!("{raw}_{idx}");
    let mut suffix = idx + 1;
    while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{raw}_{suffix}");
        suffix += 1;
    }
    candidate
}

fn unique_ufo_filename(
    family_slug: &str,
    style_label: &str,
    idx: usize,
    used: &mut BTreeSet<String>,
) -> String {
    let style_slug = sanitize_filename(style_label);
    let mut candidate = format!("{family_slug}-{style_slug}.ufo");
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }
    let mut suffix = idx.max(1);
    loop {
        candidate = format!("{family_slug}-{style_slug}_{suffix}.ufo");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn allocate_hidden_tags(
    count: usize,
    counter: &mut usize,
    used: &mut BTreeSet<String>,
) -> Vec<String> {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    loop {
        let idx = *counter;
        *counter += 1;
        let hi = DIGITS[(idx / 36) % 36] as char;
        let lo = DIGITS[idx % 36] as char;
        let tags: Vec<String> = (1..=count).map(|k| format!("H{hi}{lo}{k}")).collect();
        if tags.iter().all(|t| !used.contains(t)) {
            for t in &tags {
                used.insert(t.clone());
            }
            return tags;
        }
    }
}

/// Estimate error-bounded segment count between adjacent `hoi_pass_through` samples `[u0, u1]`
/// from the maximum evaluated spline deviation against the linear chord, clamped to `[4, 64]`.
fn estimate_pass_through_segments(
    axes: Option<&AxesDocument>,
    glyph: &Glyph,
    default_loc: &CoordMap,
    axis_tag: &str,
    u0: f64,
    u1: f64,
    max_err: f64,
) -> Result<usize, String> {
    let mut pt_glyph = glyph.clone();
    pt_glyph.trajectories.clear();

    let mut slices: Vec<CoordMap> = vec![default_loc.clone()];
    let mut slice_seen: BTreeSet<Vec<(String, i64)>> = BTreeSet::from([coord_key(default_loc)]);
    let ax_def = axes
        .and_then(|a| a.axis(axis_tag))
        .map_or(u0, |a| a.default);
    for sample in &glyph.samples {
        if sample.interpolation == SampleInterpolation::HoiPassThrough
            && let Ok(loc) = sample.at.resolve(axes)
        {
            let mut orth = fill_defaults(axes, &loc);
            orth.insert(axis_tag.to_owned(), ax_def);
            if slice_seen.insert(coord_key(&orth)) {
                slices.push(orth);
            }
        }
    }

    let axis_obj = axes.and_then(|a| a.axis(axis_tag));
    let mut max_dev = 0.0_f64;

    for slice in &slices {
        let mut loc0 = slice.clone();
        loc0.insert(axis_tag.to_owned(), u0);
        let mut loc1 = slice.clone();
        loc1.insert(axis_tag.to_owned(), u1);
        let e0 = evaluate_glyph_at_effective(&pt_glyph, axes, &loc0, true)?;
        let e1 = evaluate_glyph_at_effective(&pt_glyph, axes, &loc1, true)?;

        for t in [0.25_f64, 0.5, 0.75] {
            let u_t = if let Some(ax) = axis_obj {
                let n0 = ax.normalize(u0);
                let n1 = ax.normalize(u1);
                ax.denormalize(n0 + t * (n1 - n0))
            } else {
                u0 + t * (u1 - u0)
            };
            let mut loc_t = slice.clone();
            loc_t.insert(axis_tag.to_owned(), u_t);
            let et = evaluate_glyph_at_effective(&pt_glyph, axes, &loc_t, true)?;

            let lin_w = e0.width + t * (e1.width - e0.width);
            max_dev = max_dev.max((et.width - lin_w).abs());

            for (aname, &pt) in &et.anchors {
                if let (Some(&p0), Some(&p1)) = (e0.anchors.get(aname), e1.anchors.get(aname)) {
                    let lx = p0[0] + t * (p1[0] - p0[0]);
                    let ly = p0[1] + t * (p1[1] - p0[1]);
                    max_dev = max_dev.max((pt[0] - lx).hypot(pt[1] - ly));
                }
            }

            for (cid, rows_t) in &et.contour_rows {
                if let (Some(rows0), Some(rows1)) =
                    (e0.contour_rows.get(cid), e1.contour_rows.get(cid))
                {
                    for (seg_key, pts_t) in rows_t {
                        if let (Some(pts0), Some(pts1)) = (rows0.get(seg_key), rows1.get(seg_key)) {
                            for ((&pt, &p0), &p1) in pts_t.iter().zip(pts0).zip(pts1) {
                                let lx = p0[0] + t * (p1[0] - p0[0]);
                                let ly = p0[1] + t * (p1[1] - p0[1]);
                                max_dev = max_dev.max((pt[0] - lx).hypot(pt[1] - ly));
                            }
                        }
                    }
                }
            }
        }
    }

    let tol = max_err.max(1e-4);
    let segs = ((2.0 * max_dev / tol).sqrt().ceil() as usize).clamp(4, 64);
    Ok(segs)
}

fn estimate_trajectory_segments(
    axes: Option<&AxesDocument>,
    glyph: &Glyph,
    traj: &crate::model::Trajectory,
    max_err: f64,
) -> Result<usize, String> {
    let l0 = traj.span[0].resolve(axes)?;
    let l1 = traj.span[1].resolve(axes)?;
    let e0 = evaluate_glyph_at_effective(glyph, axes, &l0, false)?;
    let e1 = evaluate_glyph_at_effective(glyph, axes, &l1, false)?;

    let p0_map = collect_target_positions(&glyph.origin.contours, &e0);
    let p1_map = collect_target_positions(&glyph.origin.contours, &e1);

    let mut worst = 2usize;
    match &traj.curve {
        TrajectoryCurve::QuadraticBezier { controls } => {
            for (pattern, ctrl) in controls {
                for target in expand_poly_targets(pattern, &p0_map) {
                    if let (Some(&p0), Some(&p1)) = (p0_map.get(&target), p1_map.get(&target)) {
                        let qw = match traj.frame {
                            TrajectoryFrame::World => *ctrl,
                            TrajectoryFrame::Chord => chord_to_world(p0, p1, *ctrl),
                        };
                        let (c1, c2) = quad_to_cubic_controls(p0, qw, p1);
                        let (_, n) = curvature_bound_samples(p0, c1, c2, p1, &traj.timing, max_err);
                        worst = worst.max(n);
                    }
                }
            }
        }
        TrajectoryCurve::CubicBezier { controls } => {
            for (pattern, [ctrl1, ctrl2]) in controls {
                for target in expand_poly_targets(pattern, &p0_map) {
                    if let (Some(&p0), Some(&p1)) = (p0_map.get(&target), p1_map.get(&target)) {
                        let (c1, c2) = match traj.frame {
                            TrajectoryFrame::World => (*ctrl1, *ctrl2),
                            TrajectoryFrame::Chord => (
                                chord_to_world(p0, p1, *ctrl1),
                                chord_to_world(p0, p1, *ctrl2),
                            ),
                        };
                        let (_, n) = curvature_bound_samples(p0, c1, c2, p1, &traj.timing, max_err);
                        worst = worst.max(n);
                    }
                }
            }
        }
        TrajectoryCurve::CircularArc {
            center,
            direction,
            sweep_deg,
        } => {
            let cw = direction == "cw";
            for (target, &p0) in &p0_map {
                if !traj.targets.is_empty()
                    && !traj.targets.iter().any(|pat| {
                        pat.strip_suffix('*')
                            .map_or(target == pat, |pref| target.starts_with(pref))
                    })
                {
                    continue;
                }
                if let Some(&p1) = p1_map.get(target) {
                    let (_, n) = circular_arc_bound_samples(
                        p0,
                        p1,
                        *center,
                        cw,
                        *sweep_deg,
                        &traj.timing,
                        max_err,
                    );
                    worst = worst.max(n);
                }
            }
        }
    }
    Ok(worst)
}

fn expand_poly_targets(pattern: &str, positions: &BTreeMap<String, [f64; 2]>) -> Vec<String> {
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
fn write_sparse_master_ufo(
    doc: &Document,
    active_axes: Option<&AxesDocument>,
    style_info: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
    glyph_order: &[String],
    sparse_glyphs: &BTreeSet<String>,
    glyphs: &BTreeMap<String, Glyph>,
    avar2_handled_trajs: &BTreeMap<String, BTreeSet<String>>,
    master_idx: usize,
    expanded_strokes: &BTreeMap<(usize, String), (Vec<Contour>, ContourRows)>,
    bake_hoi: bool,
    ufo_dir: &Path,
) -> Result<(), String> {
    let glyphs_dir = ufo_dir.join("glyphs");
    fs::create_dir_all(&glyphs_dir)
        .map_err(|e| format!("creating {}: {e}", glyphs_dir.display()))?;

    // metainfo.plist
    fs::write(
        ufo_dir.join("metainfo.plist"),
        "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n    <key>creator</key>\n    <string>org.fontgarden.lilufo</string>\n    <key>formatVersion</key>\n    <integer>3</integer>\n  </dict>\n</plist>\n",
    )
    .map_err(|e| e.to_string())?;

    // layercontents.plist
    fs::write(
        ufo_dir.join("layercontents.plist"),
        "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <array>\n    <array>\n      <string>public.default</string>\n      <string>glyphs</string>\n    </array>\n  </array>\n</plist>\n",
    )
    .map_err(|e| e.to_string())?;

    // Minimal fontinfo.plist (omits vertical metrics / OS/2 / kerning so sparse layers never pollute MVAR/kern).
    fs::write(
        ufo_dir.join("fontinfo.plist"),
        render_minimal_fontinfo_plist(doc, style_label),
    )
    .map_err(|e| e.to_string())?;

    let mut used_filenames: BTreeSet<String> = BTreeSet::new();
    let mut contents: BTreeMap<String, String> = BTreeMap::new();

    let mut eval_doc = doc.clone();
    eval_doc.axes = active_axes.cloned();
    eval_doc.styles.clear();
    eval_doc.style = Some(style_info.clone());
    eval_doc.glyphs = glyphs.clone();

    let has_authored_avar2 = doc.axes.as_ref().is_some_and(|a| !a.avar2.is_empty())
        || active_axes.is_some_and(|a| !a.avar2.is_empty());

    for gname in glyph_order {
        if !sparse_glyphs.contains(gname) {
            continue;
        }
        let Some(glyph) = glyphs.get(gname) else {
            continue;
        };
        let filtered_opt = filter_avar2_trajectories_for_loc(
            glyph,
            active_axes,
            user_loc,
            avar2_handled_trajs.get(gname),
        );
        let eval_glyph = filtered_opt.as_ref().unwrap_or(glyph);
        let eval = if has_authored_avar2 || filtered_opt.is_some() {
            let style_stroke = evaluate_style_stroke(style_info, active_axes, user_loc)?;
            evaluate_glyph_at_effective_with_stroke(
                eval_glyph,
                active_axes,
                style_stroke.as_ref(),
                user_loc,
                bake_hoi,
            )?
        } else {
            evaluate_glyph_with_options(&eval_doc, None, gname, user_loc, bake_hoi)?
        };
        let fname = unique_glif_filename(gname, &mut used_filenames);
        let mark_rgba = resolve_mark_color_rgba(glyph, active_axes, user_loc);
        let expanded_override = expanded_strokes.get(&(master_idx, gname.clone()));
        let glif_xml = render_glif(gname, glyph, &eval, mark_rgba.as_deref(), expanded_override)?;
        fs::write(glyphs_dir.join(&fname), glif_xml).map_err(|e| e.to_string())?;
        contents.insert(gname.clone(), fname);
    }

    fs::write(
        glyphs_dir.join("contents.plist"),
        render_contents_plist(&contents),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_master_ufo(
    doc: &Document,
    active_axes: Option<&AxesDocument>,
    style_info: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
    poly_override: Option<&HoiMasterOverride>,
    default_loc: &CoordMap,
    glyph_order: &[String],
    glyphs: &BTreeMap<String, Glyph>,
    avar2_handled_trajs: &BTreeMap<String, BTreeSet<String>>,
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
    kerning: &KerningTable,
    all_kerning: &BTreeMap<String, KerningTable>,
    master_idx: usize,
    expanded_strokes: &BTreeMap<(usize, String), (Vec<Contour>, ContourRows)>,
    bake_hoi: bool,
    ufo_dir: &Path,
) -> Result<(), String> {
    let glyphs_dir = ufo_dir.join("glyphs");
    fs::create_dir_all(&glyphs_dir)
        .map_err(|e| format!("creating {}: {e}", glyphs_dir.display()))?;

    // metainfo.plist
    fs::write(
        ufo_dir.join("metainfo.plist"),
        "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n    <key>creator</key>\n    <string>org.fontgarden.lilufo</string>\n    <key>formatVersion</key>\n    <integer>3</integer>\n  </dict>\n</plist>\n",
    )
    .map_err(|e| e.to_string())?;

    // layercontents.plist
    fs::write(
        ufo_dir.join("layercontents.plist"),
        "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <array>\n    <array>\n      <string>public.default</string>\n      <string>glyphs</string>\n    </array>\n  </array>\n</plist>\n",
    )
    .map_err(|e| e.to_string())?;

    // fontinfo.plist (including MVAR metric_samples overrides matching `user_loc`)
    fs::write(
        ufo_dir.join("fontinfo.plist"),
        render_fontinfo_plist(doc, active_axes, style_info, style_label, user_loc),
    )
    .map_err(|e| e.to_string())?;

    // lib.plist (including ufo2ft filters/featureWriters and public.unicodeVariationSequences)
    fs::write(
        ufo_dir.join("lib.plist"),
        render_lib_plist(doc, glyph_order, glyphs, ps_names, skip_export),
    )
    .map_err(|e| e.to_string())?;

    // groups.plist (merged horizontal LTR + RTL kerning groups)
    fs::write(ufo_dir.join("groups.plist"), render_groups_plist(kerning))
        .map_err(|e| e.to_string())?;

    // kerning.plist (merged horizontal LTR + RTL pairs; fontc/ufo2ft splits bidi GPOS kern cleanly)
    let eval_kern = evaluate_kerning(active_axes, kerning, user_loc)?;
    fs::write(
        ufo_dir.join("kerning.plist"),
        render_kerning_plist(&eval_kern),
    )
    .map_err(|e| e.to_string())?;

    // features.fea + any materialized `features/generated/*.fea` + TTB vertical `vkrn` lookups
    let vkrn_fea = render_vertical_kerning_fea(active_axes, all_kerning, user_loc, glyphs)?;
    if let Some(features) = &doc.features {
        if let Some(fea) = &features.main_fea {
            let mut combined = fea.clone();
            if !vkrn_fea.is_empty() {
                combined.push('\n');
                combined.push_str(&vkrn_fea);
            }
            fs::write(ufo_dir.join("features.fea"), combined).map_err(|e| e.to_string())?;
        } else if !vkrn_fea.is_empty() {
            fs::write(ufo_dir.join("features.fea"), &vkrn_fea).map_err(|e| e.to_string())?;
        }
        if !features.generated.is_empty() {
            let gen_dir = ufo_dir.join("generated");
            for (name, content) in &features.generated {
                let clean = crate::io::sanitize_rel_subpath(name)?;
                let dst = gen_dir.join(clean);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::write(&dst, content).map_err(|e| e.to_string())?;
            }
        }
    } else if !vkrn_fea.is_empty() {
        fs::write(ufo_dir.join("features.fea"), &vkrn_fea).map_err(|e| e.to_string())?;
    }

    // glyphs/*.glif + glyphs/contents.plist
    let mut used_filenames: BTreeSet<String> = BTreeSet::new();
    let mut contents: BTreeMap<String, String> = BTreeMap::new();

    // Create a lightweight single-style wrapper for evaluating export_glyphs (including variants).
    let mut eval_doc = doc.clone();
    eval_doc.axes = active_axes.cloned();
    eval_doc.styles.clear();
    eval_doc.style = Some(style_info.clone());
    eval_doc.glyphs = glyphs.clone();

    for gname in glyph_order {
        let Some(glyph) = glyphs.get(gname) else {
            continue;
        };
        let eval = if let Some(poly) = poly_override {
            evaluate_hoi_override_master(&eval_doc, gname, glyph, default_loc, poly)?
        } else {
            let filtered_opt = filter_avar2_trajectories_for_loc(
                glyph,
                active_axes,
                user_loc,
                avar2_handled_trajs.get(gname),
            );
            let eval_glyph = filtered_opt.as_ref().unwrap_or(glyph);
            if doc.axes.as_ref().is_some_and(|a| !a.avar2.is_empty())
                || active_axes.is_some_and(|a| !a.avar2.is_empty())
                || filtered_opt.is_some()
            {
                // H1 fix: when DesignSpace exports `<mappings>` for authored `avar2`, masters live in
                // already-mapped post-coupling designspace so evaluate directly without re-applying avar2.
                let style_stroke = evaluate_style_stroke(style_info, active_axes, user_loc)?;
                evaluate_glyph_at_effective_with_stroke(
                    eval_glyph,
                    active_axes,
                    style_stroke.as_ref(),
                    user_loc,
                    bake_hoi,
                )?
            } else {
                evaluate_glyph_with_options(&eval_doc, None, gname, user_loc, bake_hoi)?
            }
        };
        let fname = unique_glif_filename(gname, &mut used_filenames);
        let mark_rgba = resolve_mark_color_rgba(glyph, active_axes, user_loc);
        let expanded_override = expanded_strokes.get(&(master_idx, gname.clone()));
        let glif_xml = render_glif(gname, glyph, &eval, mark_rgba.as_deref(), expanded_override)?;
        fs::write(glyphs_dir.join(&fname), glif_xml).map_err(|e| e.to_string())?;
        contents.insert(gname.clone(), fname);
    }

    fs::write(
        glyphs_dir.join("contents.plist"),
        render_contents_plist(&contents),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

/// Evaluate one hidden-axis HOI master override (`avar2_polynomial` monomial or `avar2_basis`
/// Bernstein / trigonometric basis) at an orthogonal slice `orth_loc`.
fn evaluate_hoi_override_master(
    eval_doc: &Document,
    gname: &str,
    glyph: &Glyph,
    _default_loc: &CoordMap,
    override_spec: &HoiMasterOverride,
) -> Result<EvaluatedGlyph, String> {
    let _ = gname;
    let orth_loc = match override_spec {
        HoiMasterOverride::Monomial { orth_loc, .. }
        | HoiMasterOverride::Basis { orth_loc, .. } => orth_loc,
    };
    let mut base = evaluate_glyph_at_effective(glyph, eval_doc.axes.as_ref(), orth_loc, true)?;
    if glyph.trajectories.is_empty() {
        return Ok(base);
    }
    if matches!(override_spec, HoiMasterOverride::Monomial { stage: 3, .. }) {
        return Ok(base);
    }

    let axes = eval_doc.axes.as_ref();
    let target_span_key = match override_spec {
        HoiMasterOverride::Monomial { span_key, .. }
        | HoiMasterOverride::Basis { span_key, .. } => span_key,
    };

    for traj in &glyph.trajectories {
        if traj.suspended.is_some() || traj.handle_policy == HandlePolicy::ProportionalChord {
            continue;
        }
        let l0 = traj.span[0].resolve(axes)?;
        let l1 = traj.span[1].resolve(axes)?;
        let a0 = l0.get(&traj.axis).copied().unwrap_or(0.0);
        let a1 = l1.get(&traj.axis).copied().unwrap_or(1.0);
        let a0_m = (a0 * 1000.0).round() as i64;
        let a1_m = (a1 * 1000.0).round() as i64;
        let tkey = timing_key(&traj.timing);

        // Quick pre-filter on `(axis, a0, a1, timing)` before evaluating endpoints.
        if traj.axis != target_span_key.0
            || a0_m != target_span_key.1
            || a1_m != target_span_key.2
            || tkey != target_span_key.3
        {
            continue;
        }

        // Evaluate orthogonal support attenuation S_perp at `orth_loc`.
        let mut s_perp = 1.0;
        for (orth_axis, &[min, peak, max]) in &traj.support {
            let val = orth_loc.get(orth_axis).copied().unwrap_or(peak);
            s_perp *= tent_scalar(min, peak, max, val);
        }
        if s_perp.abs() < 1e-9 {
            continue;
        }

        let mut loc0 = orth_loc.clone();
        loc0.insert(traj.axis.clone(), a0);
        let mut loc1 = orth_loc.clone();
        loc1.insert(traj.axis.clone(), a1);
        let e0 = evaluate_glyph_at_effective(glyph, axes, &loc0, false)?;
        let e1 = evaluate_glyph_at_effective(glyph, axes, &loc1, false)?;

        let p0_nodes = collect_target_positions(&glyph.origin.contours, &e0);
        let p1_nodes = collect_target_positions(&glyph.origin.contours, &e1);

        // Branch 1: Trigonometric circular-arc basis (`is_trig == true`).
        if let HoiMasterOverride::Basis {
            is_trig: true,
            component,
            factor,
            ..
        } = override_spec
        {
            let TrajectoryCurve::CircularArc {
                center,
                direction,
                sweep_deg,
            } = &traj.curve
            else {
                continue;
            };
            let Some(want_sweep_mdeg) = target_span_key.4 else {
                continue;
            };
            let cw = direction == "cw";
            let trig_delta = |p0: [f64; 2], p1: [f64; 2]| -> Option<[f64; 2]> {
                let sw = circular_arc_sweep(p0, p1, *center, cw, *sweep_deg);
                let sw_mdeg = (sw.to_degrees() * 1000.0).round() as i64;
                if (sw_mdeg - want_sweep_mdeg).abs() > 100 {
                    return None;
                }
                let r0 = [p0[0] - center[0], p0[1] - center[1]];
                let v = if *component == 0 { r0 } else { [-r0[1], r0[0]] };
                Some([factor * s_perp * v[0], factor * s_perp * v[1]])
            };
            for contour in &glyph.origin.contours {
                let (Some(cur_rows), Some(r0), Some(r1)) = (
                    base.contour_rows.get_mut(&contour.id),
                    e0.contour_rows.get(&contour.id),
                    e1.contour_rows.get(&contour.id),
                ) else {
                    continue;
                };
                for seg in &contour.segments {
                    let Some(key) = seg.sample_key() else {
                        continue;
                    };
                    let addr = format!("{}.{key}", contour.id);
                    if !traj.targets.iter().any(|pat| {
                        pat.strip_suffix('*')
                            .map_or(addr == *pat, |pref| addr.starts_with(pref))
                    }) {
                        continue;
                    }
                    if let (Some(pts_cur), Some(pts0), Some(pts1)) =
                        (cur_rows.get_mut(key), r0.get(key), r1.get(key))
                    {
                        for ((cur, &p0), &p1) in pts_cur.iter_mut().zip(pts0).zip(pts1) {
                            if let Some(delta) = trig_delta(p0, p1) {
                                cur[0] += delta[0];
                                cur[1] += delta[1];
                            }
                        }
                    }
                }
            }
            for (aname, pos) in &mut base.anchors {
                let addr = format!("anchor:{aname}");
                if traj.targets.iter().any(|pat| {
                    pat.strip_suffix('*')
                        .map_or(addr == *pat, |pref| addr.starts_with(pref))
                }) && let (Some(&p0), Some(&p1)) = (p0_nodes.get(&addr), p1_nodes.get(&addr))
                    && let Some(delta) = trig_delta(p0, p1)
                {
                    pos[0] += delta[0];
                    pos[1] += delta[1];
                }
            }
            for comp in &mut base.components {
                let addr = format!("component:{}", comp.id);
                if traj.targets.iter().any(|pat| {
                    pat.strip_suffix('*')
                        .map_or(addr == *pat, |pref| addr.starts_with(pref))
                }) && let (Some(&p0), Some(&p1)) = (p0_nodes.get(&addr), p1_nodes.get(&addr))
                    && let Some(delta) = trig_delta(p0, p1)
                {
                    comp.translate[0] += delta[0];
                    comp.translate[1] += delta[1];
                    if let Some(m) = comp.affine.as_mut() {
                        m[4] += delta[0];
                        m[5] += delta[1];
                    }
                }
            }
            continue;
        }

        // Branch 2: Monomial or Bernstein cubic/quadratic/<=90deg-arc basis (`target_span_key.4.is_none()`).
        if target_span_key.4.is_some() {
            continue;
        }

        let coeff = |dc1_in: [f64; 2], dc2_in: [f64; 2], s_p: f64| -> [f64; 2] {
            match override_spec {
                HoiMasterOverride::Monomial {
                    reversed, stage, ..
                } => {
                    let (dc1, dc2) = if *reversed {
                        (dc2_in, dc1_in)
                    } else {
                        (dc1_in, dc2_in)
                    };
                    match stage {
                        1 => [3.0 * dc1[0] * s_p, 3.0 * dc1[1] * s_p],
                        2 => [
                            (3.0 * dc2[0] - 3.0 * dc1[0]) * s_p,
                            (3.0 * dc2[1] - 3.0 * dc1[1]) * s_p,
                        ],
                        _ => [0.0, 0.0],
                    }
                }
                HoiMasterOverride::Basis {
                    component, factor, ..
                } => {
                    let v = if *component == 0 { dc1_in } else { dc2_in };
                    [factor * s_p * v[0], factor * s_p * v[1]]
                }
            }
        };

        match &traj.curve {
            TrajectoryCurve::QuadraticBezier { controls } => {
                let carry = traj.handle_policy == HandlePolicy::FollowNode;
                for (pattern, ctrl) in controls {
                    for target in expand_poly_targets(pattern, &p0_nodes) {
                        let (Some(&p0), Some(&p1)) = (p0_nodes.get(&target), p1_nodes.get(&target))
                        else {
                            continue;
                        };
                        let qw = match traj.frame {
                            TrajectoryFrame::World => *ctrl,
                            TrajectoryFrame::Chord => chord_to_world(p0, p1, *ctrl),
                        };
                        let (mut c1, mut c2) = quad_to_cubic_controls(p0, qw, p1);
                        enforce_trajectory_joins(
                            glyph, axes, orth_loc, traj, &target, a0, a1, p0, p1, &mut c1, &mut c2,
                        );
                        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                        let delta = coeff(dc1, dc2, s_perp);
                        apply_poly_delta(&glyph.origin.contours, &mut base, &target, delta, carry);
                    }
                }
            }
            TrajectoryCurve::CubicBezier { controls } => {
                let carry = traj.handle_policy == HandlePolicy::FollowNode;
                for (pattern, [ctrl1, ctrl2]) in controls {
                    for target in expand_poly_targets(pattern, &p0_nodes) {
                        let (Some(&p0), Some(&p1)) = (p0_nodes.get(&target), p1_nodes.get(&target))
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
                            glyph, axes, orth_loc, traj, &target, a0, a1, p0, p1, &mut c1, &mut c2,
                        );
                        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                        let delta = coeff(dc1, dc2, s_perp);
                        apply_poly_delta(&glyph.origin.contours, &mut base, &target, delta, carry);
                    }
                }
            }
            TrajectoryCurve::CircularArc {
                center,
                direction,
                sweep_deg,
            } => {
                let cw = direction == "cw";
                for contour in &glyph.origin.contours {
                    let (Some(cur_rows), Some(r0), Some(r1)) = (
                        base.contour_rows.get_mut(&contour.id),
                        e0.contour_rows.get(&contour.id),
                        e1.contour_rows.get(&contour.id),
                    ) else {
                        continue;
                    };
                    for seg in &contour.segments {
                        let Some(key) = seg.sample_key() else {
                            continue;
                        };
                        let addr = format!("{}.{key}", contour.id);
                        if !traj.targets.iter().any(|pat| {
                            pat.strip_suffix('*')
                                .map_or(addr == *pat, |pref| addr.starts_with(pref))
                        }) {
                            continue;
                        }
                        if let (Some(pts_cur), Some(pts0), Some(pts1)) =
                            (cur_rows.get_mut(key), r0.get(key), r1.get(key))
                        {
                            for ((cur, &p0), &p1) in pts_cur.iter_mut().zip(pts0).zip(pts1) {
                                let sweep = circular_arc_sweep(p0, p1, *center, cw, *sweep_deg);
                                if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-4 {
                                    continue;
                                }
                                let (c1, c2, _) =
                                    circular_arc_to_cubic(p0, p1, *center, cw, *sweep_deg);
                                let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                                let delta = coeff(dc1, dc2, s_perp);
                                cur[0] += delta[0];
                                cur[1] += delta[1];
                            }
                        }
                    }
                }
                for (aname, pos) in &mut base.anchors {
                    let addr = format!("anchor:{aname}");
                    if traj.targets.iter().any(|pat| {
                        pat.strip_suffix('*')
                            .map_or(addr == *pat, |pref| addr.starts_with(pref))
                    }) && let (Some(&p0), Some(&p1)) = (p0_nodes.get(&addr), p1_nodes.get(&addr))
                    {
                        let sweep = circular_arc_sweep(p0, p1, *center, cw, *sweep_deg);
                        if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-4 {
                            continue;
                        }
                        let (c1, c2, _) = circular_arc_to_cubic(p0, p1, *center, cw, *sweep_deg);
                        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                        let delta = coeff(dc1, dc2, s_perp);
                        pos[0] += delta[0];
                        pos[1] += delta[1];
                    }
                }
                for comp in &mut base.components {
                    let addr = format!("component:{}", comp.id);
                    if traj.targets.iter().any(|pat| {
                        pat.strip_suffix('*')
                            .map_or(addr == *pat, |pref| addr.starts_with(pref))
                    }) && let (Some(&p0), Some(&p1)) = (p0_nodes.get(&addr), p1_nodes.get(&addr))
                    {
                        let sweep = circular_arc_sweep(p0, p1, *center, cw, *sweep_deg);
                        if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-4 {
                            continue;
                        }
                        let (c1, c2, _) = circular_arc_to_cubic(p0, p1, *center, cw, *sweep_deg);
                        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                        let delta = coeff(dc1, dc2, s_perp);
                        comp.translate[0] += delta[0];
                        comp.translate[1] += delta[1];
                        if let Some(m) = comp.affine.as_mut() {
                            m[4] += delta[0];
                            m[5] += delta[1];
                        }
                    }
                }
            }
        }
    }

    Ok(base)
}

fn apply_poly_delta(
    contours: &[Contour],
    eval: &mut EvaluatedGlyph,
    target: &str,
    delta: [f64; 2],
    carry_handles: bool,
) {
    if target == "metric:width" {
        eval.width += delta[0];
        return;
    }
    if target == "metric:v_advance" {
        if let Some(va) = eval.v_advance.as_mut() {
            *va += delta[0];
        }
        return;
    }
    if let Some(aname) = target.strip_prefix("anchor:") {
        if let Some(pos) = eval.anchors.get_mut(aname) {
            pos[0] += delta[0];
            pos[1] += delta[1];
        }
        return;
    }
    if let Some(comp_spec) = target.strip_prefix("component:") {
        if let Some(cid) = comp_spec.strip_suffix(".rotate") {
            if let Some(comp) = eval.components.iter_mut().find(|c| c.id == cid) {
                comp.rotate += delta[0];
                comp.affine = None;
            }
            return;
        }
        if let Some(cid) = comp_spec.strip_suffix(".scale") {
            if let Some(comp) = eval.components.iter_mut().find(|c| c.id == cid) {
                comp.scale[0] += delta[0];
                comp.scale[1] += delta[1];
                comp.affine = None;
            }
            return;
        }
        if let Some(comp) = eval.components.iter_mut().find(|c| c.id == comp_spec) {
            comp.translate[0] += delta[0];
            comp.translate[1] += delta[1];
            if let Some(m) = comp.affine.as_mut() {
                m[4] += delta[0];
                m[5] += delta[1];
            }
        }
        return;
    }
    let (base_target, handle_only) = if let Some(s) = target.strip_suffix(".in") {
        (s, Some("in"))
    } else if let Some(s) = target.strip_suffix(".out") {
        (s, Some("out"))
    } else {
        (target, None)
    };
    let Some((cid, nid)) = base_target.split_once('.') else {
        return;
    };
    let Some(contour) = contours.iter().find(|c| c.id == cid) else {
        return;
    };
    let Some(rows) = eval.contour_rows.get_mut(cid) else {
        return;
    };
    let Some(seg_idx) = contour
        .segments
        .iter()
        .position(|s| s.on_curve().is_some_and(|(id, _)| id == nid))
    else {
        return;
    };
    let move_in = |rows: &mut BTreeMap<String, Vec<[f64; 2]>>| match &contour.segments[seg_idx] {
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
    let move_out = |rows: &mut BTreeMap<String, Vec<[f64; 2]>>| {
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
        Some("in") => move_in(rows),
        Some("out") => move_out(rows),
        _ => {
            if let Some(pts) = rows.get_mut(nid)
                && let Some(last) = pts.last_mut()
            {
                last[0] += delta[0];
                last[1] += delta[1];
            }
            if carry_handles {
                move_in(rows);
                move_out(rows);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_designspace(
    axes_doc: Option<&AxesDocument>,
    family_name: &str,
    stat: Option<&StatTable>,
    sources: &[(String, String, CoordMap, bool)],
    avar2_spans: &[Avar2HoiSpan],
    variant_rules: &[VariantRule],
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
) -> Result<String, String> {
    let has_mappings = !avar2_spans.is_empty() || axes_doc.is_some_and(|a| !a.avar2.is_empty());
    let ds_version = if has_mappings { "5.1" } else { "5.0" };
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    out.push_str(&format!("<designspace format=\"{ds_version}\">\n"));

    out.push_str("  <axes>\n");
    if let Some(axes) = axes_doc {
        for ax in &axes.axes {
            let hidden = if ax.hidden { " hidden=\"1\"" } else { "" };
            out.push_str(&format!(
                "    <axis tag=\"{}\" name=\"{}\" minimum=\"{}\" default=\"{}\" maximum=\"{}\"{}>\n",
                xml_esc(&ax.tag),
                xml_esc(&ax.name),
                fmt_num(ax.min),
                fmt_num(ax.default),
                fmt_num(ax.max),
                hidden
            ));
            for [u, d] in &ax.map {
                out.push_str(&format!(
                    "      <map input=\"{}\" output=\"{}\"/>\n",
                    fmt_num(*u),
                    fmt_num(*d)
                ));
            }
            // Emit DesignSpace 5 per-axis STAT labels (Formats 1, 2, 3) when authored in `font.stat`.
            if let Some(stat_spec) = stat {
                let axis_labels: Vec<_> = stat_spec
                    .axis_values
                    .iter()
                    .filter(|av| av.axis.as_deref() == Some(ax.tag.as_str()))
                    .collect();
                if !axis_labels.is_empty() {
                    out.push_str("      <labels>\n");
                    for av in axis_labels {
                        let mut attrs = format!("name=\"{}\"", xml_esc(&av.name));
                        if let Some(v) = av.value {
                            attrs.push_str(&format!(" uservalue=\"{}\"", fmt_num(v)));
                        }
                        if let Some(lo) = av.range_min {
                            attrs.push_str(&format!(" userminimum=\"{}\"", fmt_num(lo)));
                        }
                        if let Some(hi) = av.range_max {
                            attrs.push_str(&format!(" usermaximum=\"{}\"", fmt_num(hi)));
                        }
                        if let Some(lv) = av.linked_value {
                            attrs.push_str(&format!(" linkeduservalue=\"{}\"", fmt_num(lv)));
                        }
                        if av.elidable {
                            attrs.push_str(" elidable=\"true\"");
                        }
                        if av.older_sibling {
                            attrs.push_str(" oldersiblingfontattribute=\"true\"");
                        }
                        out.push_str(&format!("        <label {attrs}/>\n"));
                    }
                    out.push_str("      </labels>\n");
                }
            }
            out.push_str("    </axis>\n");
        }
        if has_mappings {
            out.push_str("    <mappings>\n");
            // 1. Authored multi-axis avar2 rules (in design-space coordinates for DesignSpace 5.1),
            //    including `[min, peak, max]` boundary zero-mappings so VariationModel clamps each fence.
            let mut avar2_mappings: Vec<(CoordMap, BTreeSet<String>)> = Vec::new();
            let mut avar2_input_index: BTreeMap<Vec<(String, i64)>, usize> = BTreeMap::new();
            let default_axes_loc = axes.default_location();
            let default_axes_key = coord_key(&default_axes_loc);
            for rule in &axes.avar2 {
                let mut per_axis_stops: Vec<(String, Vec<f64>)> = Vec::new();
                for (tag, &[rmin, rpeak, rmax]) in &rule.when {
                    let Some(ax) = axes.axis(tag) else {
                        continue;
                    };
                    let peak_c = rpeak.clamp(ax.min, ax.max);
                    let mut stops = vec![peak_c];
                    for bound in [rmin, rmax] {
                        let b = bound.clamp(ax.min, ax.max);
                        if (b - peak_c).abs() > 1e-4
                            && (b - ax.default).abs() > 1e-4
                            && !stops.iter().any(|s| (*s - b).abs() < 1e-4)
                        {
                            stops.push(b);
                        }
                    }
                    per_axis_stops.push((tag.clone(), stops));
                }
                let mut combos: Vec<CoordMap> = vec![CoordMap::new()];
                for (tag, stops) in &per_axis_stops {
                    let mut next = Vec::new();
                    for base in &combos {
                        for &val in stops {
                            let mut c = base.clone();
                            c.insert(tag.clone(), val);
                            next.push(c);
                        }
                    }
                    combos = next;
                    if combos.len() > 64 {
                        combos.truncate(64);
                    }
                }
                for in_loc in combos {
                    let filled_in = fill_defaults(Some(axes), &in_loc);
                    let fkey = coord_key(&filled_in);
                    if fkey == default_axes_key {
                        continue;
                    }
                    if let Some(&existing_idx) = avar2_input_index.get(&fkey) {
                        for tag in rule.set.keys() {
                            avar2_mappings[existing_idx].1.insert(tag.clone());
                        }
                    } else {
                        let idx = avar2_mappings.len();
                        avar2_input_index.insert(fkey, idx);
                        let targets: BTreeSet<String> = rule.set.keys().cloned().collect();
                        avar2_mappings.push((in_loc, targets));
                    }
                }
            }
            for (in_loc, target_tags) in avar2_mappings {
                let filled_in = fill_defaults(Some(axes), &in_loc);
                let eff = axes.apply_avar2(&filled_in);
                out.push_str("      <mapping>\n        <input>\n");
                for (tag, &val) in &in_loc {
                    if let Some(ax) = axes.axis(tag) {
                        out.push_str(&format!(
                            "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                            xml_esc(&ax.name),
                            fmt_num(ax.user_to_design(val))
                        ));
                    }
                }
                out.push_str("        </input>\n        <output>\n");
                for tag in &target_tags {
                    if let Some(ax) = axes.axis(tag) {
                        let target = eff
                            .get(tag)
                            .copied()
                            .unwrap_or(ax.default)
                            .clamp(ax.min, ax.max);
                        out.push_str(&format!(
                            "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                            xml_esc(&ax.name),
                            fmt_num(ax.user_to_design(target))
                        ));
                    }
                }
                out.push_str("        </output>\n      </mapping>\n");
            }
            // 2. HOI companion-axis avar2 mappings (Monomial, Bernstein, or Trigonometric).
            //    Merge by exact design-space input coordinate so shared span endpoints or overlapping
            //    spans never emit duplicate `<input>` blocks into DesignSpace 5.1 `<mappings>`.
            type HoiMappingRow = (Vec<(String, f64)>, BTreeMap<String, f64>);
            let mut hoi_mappings: Vec<HoiMappingRow> = Vec::new();
            let mut hoi_input_index: BTreeMap<Vec<(String, i64)>, usize> = BTreeMap::new();
            let mut push_hoi_mapping =
                |src_ax_name: &str, d_in: f64, outputs: Vec<(String, f64)>| {
                    let key = vec![(src_ax_name.to_owned(), (d_in * 10_000.0).round() as i64)];
                    if let Some(&idx) = hoi_input_index.get(&key) {
                        for (hname, hval) in outputs {
                            hoi_mappings[idx].1.insert(hname, hval);
                        }
                    } else {
                        let idx = hoi_mappings.len();
                        hoi_input_index.insert(key, idx);
                        let mut out_map = BTreeMap::new();
                        for (hname, hval) in outputs {
                            out_map.insert(hname, hval);
                        }
                        hoi_mappings.push((vec![(src_ax_name.to_owned(), d_in)], out_map));
                    }
                };

            for span in avar2_spans {
                let Some(src_ax) = axes.axis(&span.axis_tag) else {
                    continue;
                };
                match &span.kind {
                    Avar2SpanKind::Monomial { reversed, .. } => {
                        let is_linear_timing = matches!(&span.timing, TrajectoryTiming::Linear)
                            || matches!(&span.timing, TrajectoryTiming::Preset(p) if p == "linear");
                        let mut stops: Vec<(f64, f64)> = Vec::new();
                        if *reversed {
                            if (span.a1 - src_ax.default).abs() > 1e-4 {
                                stops.push((span.a1, 0.0));
                            }
                            if !is_linear_timing {
                                for k in (1..8).rev() {
                                    let t = k as f64 / 8.0;
                                    let u = span.a0 + t * (span.a1 - span.a0);
                                    stops.push((u, (1.0 - span.timing.progress(t)) * 100.0));
                                }
                            }
                            stops.push((span.a0, 100.0));
                            if (span.a0 - src_ax.min).abs() > 1e-4 {
                                stops.push((src_ax.min, 100.0));
                            }
                        } else {
                            if (span.a0 - src_ax.default).abs() > 1e-4 {
                                stops.push((span.a0, 0.0));
                            }
                            if !is_linear_timing {
                                for k in 1..8 {
                                    let t = k as f64 / 8.0;
                                    let u = span.a0 + t * (span.a1 - span.a0);
                                    stops.push((u, span.timing.progress(t) * 100.0));
                                }
                            }
                            stops.push((span.a1, 100.0));
                            if (span.a1 - src_ax.max).abs() > 1e-4 {
                                stops.push((src_ax.max, 100.0));
                            }
                        }
                        for (u_val, h_val) in stops {
                            let d_val = src_ax.user_to_design(u_val);
                            let outs: Vec<(String, f64)> = span
                                .hidden_names
                                .iter()
                                .map(|n| (n.clone(), h_val))
                                .collect();
                            push_hoi_mapping(&src_ax.name, d_val, outs);
                        }
                    }
                    Avar2SpanKind::Bernstein { channels, .. }
                    | Avar2SpanKind::TrigArc { channels, .. } => {
                        if channels.is_empty() {
                            continue;
                        }
                        let n0 = src_ax.normalize(span.a0);
                        let n1 = src_ax.normalize(span.a1);
                        let d_min = src_ax.user_to_design(src_ax.min);
                        let d_def = src_ax.user_to_design(src_ax.default);
                        let d_max = src_ax.user_to_design(src_ax.max);
                        let norm_to_design = |n: f64| -> f64 {
                            if n < 0.0 {
                                d_def + n.clamp(-1.0, 0.0) * (d_def - d_min)
                            } else {
                                d_def + n.clamp(0.0, 1.0) * (d_max - d_def)
                            }
                        };
                        let num_stops = channels[0].stops.len();
                        for stop_idx in 0..num_stops {
                            let t = channels[0].stops[stop_idx].0;
                            let n_t = n0 + t * (n1 - n0);
                            // Omit exact default origin (OpenType avar2 maps origin -> 0 implicitly).
                            if n_t.abs() < 1e-6 {
                                continue;
                            }
                            let d_t = norm_to_design(n_t);
                            let outs: Vec<(String, f64)> = channels
                                .iter()
                                .zip(&span.hidden_names)
                                .map(|(ch, hname)| (hname.clone(), ch.stops[stop_idx].1))
                                .collect();
                            push_hoi_mapping(&src_ax.name, d_t, outs);
                        }
                        // Clamp hidden axes to 0 at axis extremes when the span does not reach them.
                        let (n_lo, n_hi) = if n0 <= n1 { (n0, n1) } else { (n1, n0) };
                        let zero_outs: Vec<(String, f64)> = span
                            .hidden_names
                            .iter()
                            .map(|hname| (hname.clone(), 0.0))
                            .collect();
                        if n_lo > -1.0 + 1e-4 && (d_min - d_def).abs() > 1e-4 {
                            push_hoi_mapping(&src_ax.name, d_min, zero_outs.clone());
                        }
                        if n_hi < 1.0 - 1e-4 && (d_max - d_def).abs() > 1e-4 {
                            push_hoi_mapping(&src_ax.name, d_max, zero_outs);
                        }
                    }
                }
            }

            for (inputs, outputs) in hoi_mappings {
                out.push_str("      <mapping>\n        <input>\n");
                for (ax_name, d_val) in &inputs {
                    out.push_str(&format!(
                        "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                        xml_esc(ax_name),
                        fmt_num(*d_val)
                    ));
                }
                out.push_str("        </input>\n        <output>\n");
                for (hname, h_val) in &outputs {
                    out.push_str(&format!(
                        "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                        xml_esc(hname),
                        fmt_num(*h_val)
                    ));
                }
                out.push_str("        </output>\n      </mapping>\n");
            }
            out.push_str("    </mappings>\n");
        }
    }
    out.push_str("  </axes>\n");

    out.push_str("  <sources>\n");
    for (style_label, filename, user_loc, is_default_full) in sources {
        out.push_str(&format!(
            "    <source filename=\"{}\" name=\"{} {}\" familyname=\"{}\" stylename=\"{}\">\n",
            xml_esc(filename),
            xml_esc(family_name),
            xml_esc(style_label),
            xml_esc(family_name),
            xml_esc(style_label),
        ));
        if *is_default_full {
            out.push_str("      <lib copy=\"1\"/>\n");
            out.push_str("      <info copy=\"1\"/>\n");
            out.push_str("      <features copy=\"1\"/>\n");
        }
        out.push_str("      <location>\n");
        if let Some(axes) = axes_doc {
            for ax in &axes.axes {
                let u = user_loc.get(&ax.tag).copied().unwrap_or(ax.default);
                let d = ax.user_to_design(u);
                out.push_str(&format!(
                    "        <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                    xml_esc(&ax.name),
                    fmt_num(d)
                ));
            }
        }
        out.push_str("      </location>\n");
        out.push_str("    </source>\n");
    }
    out.push_str("  </sources>\n");

    if let Some(axes) = axes_doc
        && !axes.instances.is_empty()
    {
        out.push_str("  <instances>\n");
        for inst in &axes.instances {
            let loc = inst.at.resolve(Some(axes))?;
            let inst_family = inst.family_name.as_deref().unwrap_or(family_name);
            let inst_slug: String = inst
                .name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            out.push_str(&format!(
                "    <instance familyname=\"{}\" stylename=\"{}\" name=\"{} {}\" filename=\"instance_ufos/{}-{}.ufo\">\n",
                xml_esc(inst_family),
                xml_esc(&inst.name),
                xml_esc(inst_family),
                xml_esc(&inst.name),
                xml_esc(&sanitize_filename(inst_family)),
                xml_esc(&inst_slug),
            ));
            out.push_str("      <location>\n");
            for ax in &axes.axes {
                let u = loc.get(&ax.tag).copied().unwrap_or(ax.default);
                let d = ax.user_to_design(u);
                out.push_str(&format!(
                    "        <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                    xml_esc(&ax.name),
                    fmt_num(d)
                ));
            }
            out.push_str("      </location>\n");
            out.push_str("    </instance>\n");
        }
        out.push_str("  </instances>\n");
    }

    // Emit DesignSpace 5 Format 4 multi-axis STAT `<labels>` when present in `font.stat`.
    if let Some(stat_spec) = stat {
        let f4_labels: Vec<_> = stat_spec
            .axis_values
            .iter()
            .filter(|av| av.axis.is_none() && !av.location.is_empty())
            .collect();
        if !f4_labels.is_empty() {
            out.push_str("  <labels>\n");
            for av in f4_labels {
                let mut attrs = format!("name=\"{}\"", xml_esc(&av.name));
                if av.elidable {
                    attrs.push_str(" elidable=\"true\"");
                }
                if av.older_sibling {
                    attrs.push_str(" oldersiblingfontattribute=\"true\"");
                }
                out.push_str(&format!("    <label {attrs}>\n"));
                for (tag, &val) in &av.location {
                    let ax_name = axes_doc
                        .and_then(|a| a.axis(tag))
                        .map_or(tag.as_str(), |a| a.name.as_str());
                    out.push_str(&format!(
                        "      <dimension name=\"{}\" uservalue=\"{}\"/>\n",
                        xml_esc(ax_name),
                        fmt_num(val)
                    ));
                }
                out.push_str("    </label>\n");
            }
            out.push_str("  </labels>\n");
        }
    }

    if !variant_rules.is_empty() {
        // H7 fix: DesignSpace `processing="first"` maps to OpenType `rvrn` (matching spec §8.4).
        out.push_str("  <rules processing=\"first\">\n");
        for (rule_name, base_glyph, alt_glyph, when) in variant_rules {
            out.push_str(&format!("    <rule name=\"{}\">\n", xml_esc(rule_name)));
            out.push_str("      <conditionset>\n");
            for (tag, &[min, max]) in when {
                let (ax_name, d_min, d_max) = if let Some(ax) = axes_doc.and_then(|a| a.axis(tag)) {
                    (
                        ax.name.as_str(),
                        ax.user_to_design(min),
                        ax.user_to_design(max),
                    )
                } else {
                    (tag.as_str(), min, max)
                };
                out.push_str(&format!(
                    "        <condition name=\"{}\" minimum=\"{}\" maximum=\"{}\"/>\n",
                    xml_esc(ax_name),
                    fmt_num(d_min),
                    fmt_num(d_max),
                ));
            }
            out.push_str("      </conditionset>\n");
            out.push_str(&format!(
                "      <sub name=\"{}\" with=\"{}\"/>\n",
                xml_esc(base_glyph),
                xml_esc(alt_glyph),
            ));
            out.push_str("    </rule>\n");
        }
        out.push_str("  </rules>\n");
    }

    if !ps_names.is_empty() || !skip_export.is_empty() {
        out.push_str("  <lib>\n    <dict>\n");
        if !ps_names.is_empty() {
            out.push_str("      <key>UFO.lib</key>\n      <dict>\n        <key>public.postscriptNames</key>\n        <dict>\n");
            for (k, v) in ps_names {
                out.push_str(&format!(
                    "          <key>{}</key>\n          <string>{}</string>\n",
                    xml_esc(k),
                    xml_esc(v)
                ));
            }
            out.push_str("        </dict>\n      </dict>\n");
        }
        if !skip_export.is_empty() {
            out.push_str("      <key>public.skipExportGlyphs</key>\n      <array>\n");
            for g in skip_export {
                out.push_str(&format!("        <string>{}</string>\n", xml_esc(g)));
            }
            out.push_str("      </array>\n");
        }
        out.push_str("    </dict>\n  </lib>\n");
    }

    out.push_str("</designspace>\n");
    Ok(out)
}

fn render_minimal_fontinfo_plist(doc: &Document, style_label: &str) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    push_plist_str(&mut out, "familyName", doc.font.family_name.primary());
    push_plist_str(&mut out, "styleName", style_label);
    push_plist_int(&mut out, "unitsPerEm", i64::from(doc.font.upm));
    out.push_str("  </dict>\n</plist>\n");
    out
}

fn render_fontinfo_plist(
    doc: &Document,
    active_axes: Option<&AxesDocument>,
    style: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
) -> String {
    let vm = &style.vertical_metrics;
    let default_loc = active_axes
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let interp_i16 =
        |base: Option<i16>, extract: fn(&StyleMetricSample) -> Option<i16>| -> Option<i16> {
            let base_v = base?;
            if style.metric_samples.is_empty() {
                return Some(base_v);
            }
            let mut norms: Vec<NormalizedLoc> = vec![NormalizedLoc::new()];
            let mut vals: Vec<f64> = vec![f64::from(base_v)];
            for ms in &style.metric_samples {
                if let Some(v) = extract(ms)
                    && let Ok(loc) = ms.at.resolve(active_axes)
                {
                    let norm = normalize_location(active_axes, &default_loc, &loc);
                    if !norm.is_empty() {
                        norms.push(norm);
                        vals.push(f64::from(v));
                    }
                }
            }
            if norms.len() == 1 {
                return Some(base_v);
            }
            let (order, supports) = compute_master_supports(&norms);
            let mut deltas = vec![0.0; order.len()];
            for (pos_i, &idx_i) in order.iter().enumerate() {
                let mut d = vals[idx_i];
                for pos_j in 0..pos_i {
                    let s = support_scalar(&supports[pos_j], &norms[idx_i]);
                    if s != 0.0 {
                        d -= s * deltas[pos_j];
                    }
                }
                deltas[pos_i] = d;
            }
            let q_norm = normalize_location(active_axes, &default_loc, user_loc);
            let mut out_v = 0.0;
            for (pos, &d) in deltas.iter().enumerate() {
                let s = support_scalar(&supports[pos], &q_norm);
                if s != 0.0 {
                    out_v += s * d;
                }
            }
            Some(out_v.round() as i16)
        };
    let asc = interp_i16(Some(style.ascender.unwrap_or(vm.typo_ascender)), |m| {
        m.ascender
    })
    .unwrap_or(vm.typo_ascender);
    let desc = interp_i16(Some(style.descender.unwrap_or(vm.typo_descender)), |m| {
        m.descender
    })
    .unwrap_or(vm.typo_descender);
    let cap_height = interp_i16(style.cap_height, |m| m.cap_height);
    let x_height = interp_i16(style.x_height, |m| m.x_height);
    let underline_position = interp_i16(style.underline_position, |m| m.underline_position);
    let underline_thickness = interp_i16(style.underline_thickness, |m| m.underline_thickness);
    let strikeout_position = interp_i16(style.strikeout_position, |m| m.strikeout_position);
    let strikeout_size = interp_i16(style.strikeout_size, |m| m.strikeout_size);
    let caret_offset = interp_i16(style.caret_offset, |m| m.caret_offset);

    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    push_plist_int(&mut out, "ascender", i64::from(asc));
    if let Some(cap) = cap_height {
        push_plist_int(&mut out, "capHeight", i64::from(cap));
    }
    if let Some(copy) = &doc.font.license.copyright {
        push_plist_str(&mut out, "copyright", copy);
    }
    push_plist_int(&mut out, "descender", i64::from(desc));
    push_plist_str(&mut out, "familyName", doc.font.family_name.primary());
    push_plist_num(&mut out, "italicAngle", style.italic_angle);
    if let Some(created) = &doc.font.created {
        push_plist_str(&mut out, "openTypeHeadCreated", created);
    }
    push_plist_int(
        &mut out,
        "openTypeHheaAscender",
        i64::from(vm.hhea_ascender),
    );
    if let Some(co) = caret_offset {
        push_plist_int(&mut out, "openTypeHheaCaretOffset", i64::from(co));
    }
    push_plist_int(
        &mut out,
        "openTypeHheaDescender",
        i64::from(vm.hhea_descender),
    );
    push_plist_int(&mut out, "openTypeHheaLineGap", i64::from(vm.hhea_line_gap));
    if let Some(names) = &doc.font.names {
        if let Some(v) = &names.designer {
            push_plist_str(&mut out, "openTypeNameDesigner", v);
        }
        if let Some(v) = &names.designer_url {
            push_plist_str(&mut out, "openTypeNameDesignerURL", v);
        }
        if let Some(v) = &names.manufacturer {
            push_plist_str(&mut out, "openTypeNameManufacturer", v);
        }
        if let Some(v) = &names.manufacturer_url {
            push_plist_str(&mut out, "openTypeNameManufacturerURL", v);
        }
        if let Some(v) = &names.description {
            push_plist_str(&mut out, "openTypeNameDescription", v);
        }
        if let Some(v) = &names.sample_text {
            push_plist_str(&mut out, "openTypeNameSampleText", v);
        }
        if let Some(v) = &names.trademark {
            push_plist_str(&mut out, "trademark", v);
        }
    }
    if let Some(text) = &doc.font.license.text {
        push_plist_str(&mut out, "openTypeNameLicense", text);
    } else if doc.font.license.spdx == "OFL-1.1" {
        push_plist_str(
            &mut out,
            "openTypeNameLicense",
            "This Font Software is licensed under the SIL Open Font License, Version 1.1. This license is available with a FAQ at: https://scripts.sil.org/OFL",
        );
    }
    if let Some(url) = &doc.font.license.url {
        push_plist_str(&mut out, "openTypeNameLicenseURL", url);
    } else if doc.font.license.spdx == "OFL-1.1" {
        push_plist_str(
            &mut out,
            "openTypeNameLicenseURL",
            "https://scripts.sil.org/OFL",
        );
    }
    if let Some(panose) = style.os2_panose {
        out.push_str("    <key>openTypeOS2Panose</key>\n    <array>\n");
        for b in panose {
            out.push_str(&format!("      <integer>{b}</integer>\n"));
        }
        out.push_str("    </array>\n");
    }
    let mut os2_sel: BTreeSet<u16> = style.os2_selection.iter().copied().collect();
    if vm.use_typo_metrics {
        os2_sel.insert(7);
    }
    if !os2_sel.is_empty() {
        out.push_str("    <key>openTypeOS2Selection</key>\n    <array>\n");
        for bit in os2_sel {
            out.push_str(&format!("      <integer>{bit}</integer>\n"));
        }
        out.push_str("    </array>\n");
    }
    if let Some(sp) = strikeout_position {
        push_plist_int(&mut out, "openTypeOS2StrikeoutPosition", i64::from(sp));
    }
    if let Some(ss) = strikeout_size {
        push_plist_int(&mut out, "openTypeOS2StrikeoutSize", i64::from(ss));
    }
    out.push_str("    <key>openTypeOS2Type</key>\n");
    if let Some(fs_type) = style.os2_fs_type
        && fs_type != 0
    {
        out.push_str("    <array>\n");
        for bit in 0..16u16 {
            if (fs_type & (1 << bit)) != 0 {
                out.push_str(&format!("      <integer>{bit}</integer>\n"));
            }
        }
        out.push_str("    </array>\n");
    } else {
        out.push_str("    <array/>\n");
    }
    push_plist_int(
        &mut out,
        "openTypeOS2TypoAscender",
        i64::from(vm.typo_ascender),
    );
    push_plist_int(
        &mut out,
        "openTypeOS2TypoDescender",
        i64::from(vm.typo_descender),
    );
    push_plist_int(
        &mut out,
        "openTypeOS2TypoLineGap",
        i64::from(vm.typo_line_gap),
    );
    if let Some(vendor) = &doc.font.vendor_id {
        push_plist_str(&mut out, "openTypeOS2VendorID", vendor);
    }
    push_plist_int(
        &mut out,
        "openTypeOS2WeightClass",
        i64::from(style.os2_weight_class.unwrap_or(400)),
    );
    push_plist_int(
        &mut out,
        "openTypeOS2WidthClass",
        i64::from(style.os2_width_class.unwrap_or(5)),
    );
    push_plist_int(&mut out, "openTypeOS2WinAscent", i64::from(vm.win_ascent));
    push_plist_int(&mut out, "openTypeOS2WinDescent", i64::from(vm.win_descent));
    if let Some(hint) = &style.hinting {
        if !hint.gasp.is_empty() {
            out.push_str("    <key>openTypeGaspRangeRecords</key>\n    <array>\n");
            for rec in &hint.gasp {
                out.push_str("      <dict>\n");
                out.push_str(&format!(
                    "        <key>rangeMaxPPEM</key>\n        <integer>{}</integer>\n",
                    rec.max_ppem
                ));
                out.push_str("        <key>rangeGaspBehavior</key>\n        <array>\n");
                for &b in &rec.behavior {
                    out.push_str(&format!("          <integer>{b}</integer>\n"));
                }
                out.push_str("        </array>\n      </dict>\n");
            }
            out.push_str("    </array>\n");
        }
        let push_i16_array = |out: &mut String, key: &str, vals: &[i16]| {
            if !vals.is_empty() {
                out.push_str(&format!("    <key>{key}</key>\n    <array>\n"));
                for &v in vals {
                    out.push_str(&format!("      <integer>{v}</integer>\n"));
                }
                out.push_str("    </array>\n");
            }
        };
        push_i16_array(&mut out, "postscriptBlueValues", &hint.blue_values);
        push_i16_array(&mut out, "postscriptOtherBlues", &hint.other_blues);
        push_i16_array(&mut out, "postscriptFamilyBlues", &hint.family_blues);
        push_i16_array(
            &mut out,
            "postscriptFamilyOtherBlues",
            &hint.family_other_blues,
        );
        if let Some(bs) = hint.blue_scale {
            push_plist_num(&mut out, "postscriptBlueScale", bs);
        }
        if let Some(sh) = hint.blue_shift {
            push_plist_int(&mut out, "postscriptBlueShift", i64::from(sh));
        }
        if let Some(fz) = hint.blue_fuzz {
            push_plist_int(&mut out, "postscriptBlueFuzz", i64::from(fz));
        }
        push_i16_array(&mut out, "postscriptStemSnapH", &hint.stem_snap_h);
        push_i16_array(&mut out, "postscriptStemSnapV", &hint.stem_snap_v);
    }
    if style.is_fixed_pitch {
        out.push_str("    <key>postscriptIsFixedPitch</key>\n    <true/>\n");
    }
    if let Some(up) = underline_position {
        push_plist_int(&mut out, "postscriptUnderlinePosition", i64::from(up));
    }
    if let Some(ut) = underline_thickness {
        push_plist_int(&mut out, "postscriptUnderlineThickness", i64::from(ut));
    }
    push_plist_str(&mut out, "styleName", style_label);
    push_plist_int(&mut out, "unitsPerEm", i64::from(doc.font.upm));
    push_plist_int(&mut out, "versionMajor", i64::from(doc.font.version[0]));
    push_plist_int(&mut out, "versionMinor", i64::from(doc.font.version[1]));
    if let Some(xh) = x_height {
        push_plist_int(&mut out, "xHeight", i64::from(xh));
    }
    out.push_str("  </dict>\n</plist>\n");
    out
}

fn render_lib_plist(
    doc: &Document,
    glyph_order: &[String],
    glyphs: &BTreeMap<String, Glyph>,
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    if let Some(policy) = &doc.font.compile_policy {
        if !policy.feature_writers.is_empty() {
            out.push_str("    <key>com.github.googlei18n.ufo2ft.featureWriters</key>\n");
            push_plist_json_value(
                &mut out,
                &serde_json::Value::Array(policy.feature_writers.clone()),
                4,
            );
        }
        if !policy.ufo2ft_filters.is_empty() {
            out.push_str("    <key>com.github.googlei18n.ufo2ft.filters</key>\n");
            push_plist_json_value(
                &mut out,
                &serde_json::Value::Array(policy.ufo2ft_filters.clone()),
                4,
            );
        }
    }
    out.push_str("\t<key>public.glyphOrder</key>\n\t<array>\n");
    for g in glyph_order {
        out.push_str(&format!("\t\t<string>{}</string>\n", xml_esc(g)));
    }
    out.push_str("\t</array>\n");

    let ot_cats: BTreeMap<&str, &str> = glyphs
        .iter()
        .filter_map(|(name, g)| {
            g.opentype_category
                .as_deref()
                .map(|cat| (name.as_str(), cat))
        })
        .collect();
    if !ot_cats.is_empty() {
        out.push_str("    <key>public.openTypeCategories</key>\n    <dict>\n");
        for (name, cat) in ot_cats {
            out.push_str(&format!(
                "      <key>{}</key>\n      <string>{}</string>\n",
                xml_esc(name),
                xml_esc(cat)
            ));
        }
        out.push_str("    </dict>\n");
    }

    if !doc.font.meta_languages.is_empty() {
        out.push_str("    <key>public.openTypeMeta</key>\n    <dict>\n");
        for (tag, langs) in &doc.font.meta_languages {
            out.push_str(&format!(
                "      <key>{}</key>\n      <array>\n",
                xml_esc(tag)
            ));
            for lang in langs {
                out.push_str(&format!("        <string>{}</string>\n", xml_esc(lang)));
            }
            out.push_str("      </array>\n");
        }
        out.push_str("    </dict>\n");
    }

    if !ps_names.is_empty() {
        out.push_str("    <key>public.postscriptNames</key>\n    <dict>\n");
        for (k, v) in ps_names {
            out.push_str(&format!(
                "      <key>{}</key>\n      <string>{}</string>\n",
                xml_esc(k),
                xml_esc(v)
            ));
        }
        out.push_str("    </dict>\n");
    }

    if !skip_export.is_empty() {
        out.push_str("    <key>public.skipExportGlyphs</key>\n    <array>\n");
        for g in skip_export {
            out.push_str(&format!("      <string>{}</string>\n", xml_esc(g)));
        }
        out.push_str("    </array>\n");
    }

    // Emit OpenType `cmap` Format 14 Unicode Variation Sequences when declared on glyphs.
    let mut uvs_map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (gname, glyph) in glyphs {
        for [base, sel] in &glyph.variation_sequences {
            let sel_hex = sel
                .trim()
                .strip_prefix("U+")
                .or_else(|| sel.trim().strip_prefix("u+"))
                .unwrap_or(sel.trim())
                .to_ascii_uppercase();
            let base_hex = base
                .trim()
                .strip_prefix("U+")
                .or_else(|| base.trim().strip_prefix("u+"))
                .unwrap_or(base.trim())
                .to_ascii_uppercase();
            uvs_map
                .entry(sel_hex)
                .or_default()
                .insert(base_hex, gname.clone());
        }
    }
    if !uvs_map.is_empty() {
        out.push_str("    <key>public.unicodeVariationSequences</key>\n    <dict>\n");
        for (sel_hex, bases) in uvs_map {
            out.push_str(&format!(
                "      <key>{}</key>\n      <dict>\n",
                xml_esc(&sel_hex)
            ));
            for (base_hex, gname) in bases {
                out.push_str(&format!(
                    "        <key>{}</key>\n        <string>{}</string>\n",
                    xml_esc(&base_hex),
                    xml_esc(&gname)
                ));
            }
            out.push_str("      </dict>\n");
        }
        out.push_str("    </dict>\n");
    }

    out.push_str("  </dict>\n</plist>\n");
    out
}

fn render_groups_plist(kerning: &KerningTable) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    for (g, members) in &kerning.groups_first {
        let key = if g.starts_with("public.kern1.") {
            g.clone()
        } else {
            format!("public.kern1.{}", g.trim_start_matches('@'))
        };
        out.push_str(&format!("    <key>{}</key>\n    <array>\n", xml_esc(&key)));
        for m in members {
            out.push_str(&format!("      <string>{}</string>\n", xml_esc(m)));
        }
        out.push_str("    </array>\n");
    }
    for (g, members) in &kerning.groups_second {
        let key = if g.starts_with("public.kern2.") {
            g.clone()
        } else {
            format!("public.kern2.{}", g.trim_start_matches('@'))
        };
        out.push_str(&format!("    <key>{}</key>\n    <array>\n", xml_esc(&key)));
        for m in members {
            out.push_str(&format!("      <string>{}</string>\n", xml_esc(m)));
        }
        out.push_str("    </array>\n");
    }
    out.push_str("  </dict>\n</plist>\n");
    out
}

fn render_kerning_plist(pairs: &BTreeMap<(String, String), f64>) -> String {
    let mut by_first: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    for ((first, second), &val) in pairs {
        let f_key = normalize_kern_key(first, 1);
        let s_key = normalize_kern_key(second, 2);
        by_first.entry(f_key).or_default().insert(s_key, val);
    }

    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    for (first, seconds) in by_first {
        out.push_str(&format!("    <key>{}</key>\n    <dict>\n", xml_esc(&first)));
        for (second, val) in seconds {
            out.push_str(&format!(
                "      <key>{}</key>\n      {}\n",
                xml_esc(&second),
                plist_num_elem(val)
            ));
        }
        out.push_str("    </dict>\n");
    }
    out.push_str("  </dict>\n</plist>\n");
    out
}

fn normalize_kern_key(raw: &str, side: u8) -> String {
    if let Some(stripped) = raw.strip_prefix('@') {
        if stripped.starts_with("public.kern") {
            stripped.to_owned()
        } else {
            format!("public.kern{side}.{stripped}")
        }
    } else {
        raw.to_owned()
    }
}

fn render_contents_plist(contents: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    for (gname, fname) in contents {
        out.push_str(&format!(
            "    <key>{}</key>\n    <string>{}</string>\n",
            xml_esc(gname),
            xml_esc(fname)
        ));
    }
    out.push_str("  </dict>\n</plist>\n");
    out
}

fn hex_to_ufo_mark_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let a = if hex.len() == 8 {
        u8::from_str_radix(&hex[6..8], 16).ok()?
    } else {
        255
    };
    let fmt_c = |v: u8| -> String {
        if v == 0 {
            "0".to_string()
        } else if v == 255 {
            "1".to_string()
        } else {
            fmt_num((f64::from(v) / 255.0 * 10000.0).round() / 10000.0)
        }
    };
    Some(format!(
        "{},{},{},{}",
        fmt_c(r),
        fmt_c(g),
        fmt_c(b),
        fmt_c(a)
    ))
}

fn resolve_mark_color_rgba(
    glyph: &Glyph,
    axes: Option<&AxesDocument>,
    user_loc: &CoordMap,
) -> Option<String> {
    let target_key = coord_key(&fill_defaults(axes, user_loc));
    for sample in &glyph.samples {
        let Some(sample_mc) = sample.mark_color.as_deref() else {
            continue;
        };
        if let Ok(resolved) = sample.at.resolve(axes)
            && coord_key(&fill_defaults(axes, &resolved)) == target_key
        {
            let trimmed = sample_mc.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                return None;
            }
            return hex_to_ufo_mark_color(trimmed);
        }
    }
    glyph.mark_color.as_deref().and_then(hex_to_ufo_mark_color)
}

fn render_glif(
    gname: &str,
    glyph: &Glyph,
    eval: &EvaluatedGlyph,
    mark_color_rgba: Option<&str>,
    expanded_override: Option<&(Vec<Contour>, ContourRows)>,
) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    out.push_str(&format!(
        "<glyph name=\"{}\" format=\"2\">\n",
        xml_esc(gname)
    ));
    if let Some(va) = eval.v_advance {
        out.push_str(&format!(
            "  <advance width=\"{}\" height=\"{}\"/>\n",
            fmt_num(eval.width),
            fmt_num(va)
        ));
    } else {
        out.push_str(&format!("  <advance width=\"{}\"/>\n", fmt_num(eval.width)));
    }

    for u in &glyph.unicodes {
        let hex = u
            .strip_prefix("U+")
            .or_else(|| u.strip_prefix("u+"))
            .unwrap_or(u);
        out.push_str(&format!("  <unicode hex=\"{}\"/>\n", xml_esc(hex)));
    }

    for (aname, pos) in &eval.anchors {
        out.push_str(&format!(
            "  <anchor x=\"{}\" y=\"{}\" name=\"{}\"/>\n",
            fmt_num(pos[0]),
            fmt_num(pos[1]),
            xml_esc(aname)
        ));
    }

    let has_outline = if let Some((exp_contours, _)) = expanded_override {
        !eval.components.is_empty() || !exp_contours.is_empty()
    } else {
        !eval.components.is_empty() || !glyph.origin.contours.is_empty()
    };

    if has_outline {
        out.push_str("  <outline>\n");
        for comp in &eval.components {
            render_glif_component(&mut out, comp);
        }
        if let Some((exp_contours, exp_rows)) = expanded_override {
            for contour in exp_contours {
                if let Some(rows) = exp_rows.get(&contour.id) {
                    render_glif_contour(&mut out, contour, rows)?;
                }
            }
        } else {
            for contour in &glyph.origin.contours {
                // Unstroked open contours are non-exporting helper/skeleton geometry per spec §7.2;
                // stroked open contours carry live artwork and export as UFO open contours (`type="move"`).
                if contour.stroke.is_none()
                    && (contour.role == ContourRole::Open || contour.winding == Winding::Open)
                {
                    continue;
                }
                if let Some(rows) = eval.contour_rows.get(&contour.id) {
                    render_glif_contour(&mut out, contour, rows)?;
                }
            }
        }
        out.push_str("  </outline>\n");
    }

    if let Some(rgba) = mark_color_rgba {
        out.push_str("  <lib>\n    <dict>\n      <key>public.markColor</key>\n      <string>");
        out.push_str(&xml_esc(rgba));
        out.push_str("</string>\n    </dict>\n  </lib>\n");
    }

    out.push_str("</glyph>\n");
    Ok(out)
}

fn render_glif_component(out: &mut String, comp: &VarcComponent) {
    let m = comp.to_affine();
    out.push_str(&format!("    <component base=\"{}\"", xml_esc(&comp.base)));
    if (m[0] - 1.0).abs() > 1e-9 {
        out.push_str(&format!(" xScale=\"{}\"", fmt_exact_float(m[0])));
    }
    if m[1].abs() > 1e-9 {
        out.push_str(&format!(" xyScale=\"{}\"", fmt_exact_float(m[1])));
    }
    if m[2].abs() > 1e-9 {
        out.push_str(&format!(" yxScale=\"{}\"", fmt_exact_float(m[2])));
    }
    if (m[3] - 1.0).abs() > 1e-9 {
        out.push_str(&format!(" yScale=\"{}\"", fmt_exact_float(m[3])));
    }
    if m[4].abs() > 1e-6 {
        out.push_str(&format!(" xOffset=\"{}\"", fmt_num(m[4])));
    }
    if m[5].abs() > 1e-6 {
        out.push_str(&format!(" yOffset=\"{}\"", fmt_num(m[5])));
    }
    out.push_str("/>\n");
}

fn render_glif_contour(
    out: &mut String,
    contour: &Contour,
    rows: &BTreeMap<String, Vec<[f64; 2]>>,
) -> Result<(), String> {
    if contour.segments.is_empty() {
        return Ok(());
    }
    let close_type = match contour.segments.last() {
        Some(Segment::Close) => "line",
        Some(Segment::CloseCubic { .. }) => "curve",
        Some(Segment::CloseQuad { .. }) => "qcurve",
        _ => "move",
    };

    let get_row = |key: &str| -> Result<&[[f64; 2]], String> {
        rows.get(key).map(Vec::as_slice).ok_or_else(|| {
            format!(
                "missing evaluated coordinates for contour {:?} segment {:?}",
                contour.id, key
            )
        })
    };

    out.push_str(&format!(
        "    <contour identifier=\"{}\">\n",
        xml_esc(&contour.id)
    ));
    for seg in &contour.segments {
        let smooth_attr = seg
            .attrs()
            .and_then(|a| a.smooth)
            .is_some_and(|s| matches!(s, SmoothKind::G1 | SmoothKind::G2));
        let smooth = if smooth_attr { " smooth=\"yes\"" } else { "" };

        match seg {
            Segment::Move { id, .. } => {
                let pts = get_row(id)?;
                let p = *pts.first().ok_or_else(|| {
                    format!(
                        "expected at least 1 point for M segment {}.{}",
                        contour.id, id
                    )
                })?;
                let pt_id = format!("{}.{id}", contour.id);
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"{close_type}\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let pts = get_row(id)?;
                let p = *pts.first().ok_or_else(|| {
                    format!(
                        "expected at least 1 point for L/H segment {}.{}",
                        contour.id, id
                    )
                })?;
                let pt_id = format!("{}.{id}", contour.id);
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"line\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1]),
                    xml_esc(&pt_id),
                ));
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
                let pt_id = format!("{}.{id}", contour.id);
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\"/>\n",
                    fmt_num(pts[0][0]),
                    fmt_num(pts[0][1])
                ));
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\"/>\n",
                    fmt_num(pts[1][0]),
                    fmt_num(pts[1][1])
                ));
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"curve\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(pts[2][0]),
                    fmt_num(pts[2][1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Quad { id, .. } => {
                let pts = get_row(id)?;
                let (&end, ctrls) = pts.split_last().ok_or_else(|| {
                    format!(
                        "empty coordinate row for quad segment {}.{}",
                        contour.id, id
                    )
                })?;
                let pt_id = format!("{}.{id}", contour.id);
                for c in ctrls {
                    out.push_str(&format!(
                        "      <point x=\"{}\" y=\"{}\"/>\n",
                        fmt_num(c[0]),
                        fmt_num(c[1])
                    ));
                }
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"qcurve\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(end[0]),
                    fmt_num(end[1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Close => {}
            Segment::CloseCubic { .. } | Segment::CloseQuad { .. } => {
                if let Some(pts) = rows.get("Z") {
                    for c in pts {
                        out.push_str(&format!(
                            "      <point x=\"{}\" y=\"{}\"/>\n",
                            fmt_num(c[0]),
                            fmt_num(c[1])
                        ));
                    }
                }
            }
            Segment::QuadRing { id, .. } => {
                let pts = get_row(id)?;
                for c in pts {
                    out.push_str(&format!(
                        "      <point x=\"{}\" y=\"{}\"/>\n",
                        fmt_num(c[0]),
                        fmt_num(c[1])
                    ));
                }
            }
        }
    }
    out.push_str("    </contour>\n");
    Ok(())
}

fn fill_defaults(axes: Option<&AxesDocument>, loc: &CoordMap) -> CoordMap {
    let mut out = axes.map(AxesDocument::default_location).unwrap_or_default();
    for (k, v) in loc {
        out.insert(k.clone(), *v);
    }
    out
}

fn coord_key(loc: &CoordMap) -> Vec<(String, i64)> {
    loc.iter()
        .map(|(k, v)| (k.clone(), (v * 10_000.0).round() as i64))
        .collect()
}

fn resolve_glyph_order(doc: &Document, glyphs: &BTreeMap<String, Glyph>) -> Vec<String> {
    let mut out = Vec::with_capacity(glyphs.len());
    let mut seen = BTreeSet::new();
    for g in &doc.font.glyph_order {
        if glyphs.contains_key(g) && seen.insert(g.clone()) {
            out.push(g.clone());
        }
    }
    for g in glyphs.keys() {
        if seen.insert(g.clone()) {
            out.push(g.clone());
        }
    }
    out
}

fn merge_horizontal_kerning(tables: &BTreeMap<String, KerningTable>) -> KerningTable {
    let mut out = KerningTable::default();
    for (table_key, table) in tables {
        if !matches!(
            table.direction,
            KerningDirection::Ltr | KerningDirection::Rtl
        ) {
            continue;
        }
        let mut remap_first: BTreeMap<String, String> = BTreeMap::new();
        for (g, members) in &table.groups_first {
            let target_name = match out.groups_first.get(g) {
                Some(existing) if existing != members => {
                    let mut candidate = format!("{table_key}_{g}");
                    let mut n = 1usize;
                    while out
                        .groups_first
                        .get(&candidate)
                        .is_some_and(|ex| ex != members)
                    {
                        candidate = format!("{table_key}_{g}_{n}");
                        n += 1;
                    }
                    remap_first.insert(g.clone(), candidate.clone());
                    candidate
                }
                _ => g.clone(),
            };
            out.groups_first.insert(target_name, members.clone());
        }
        let mut remap_second: BTreeMap<String, String> = BTreeMap::new();
        for (g, members) in &table.groups_second {
            let target_name = match out.groups_second.get(g) {
                Some(existing) if existing != members => {
                    let mut candidate = format!("{table_key}_{g}");
                    let mut n = 1usize;
                    while out
                        .groups_second
                        .get(&candidate)
                        .is_some_and(|ex| ex != members)
                    {
                        candidate = format!("{table_key}_{g}_{n}");
                        n += 1;
                    }
                    remap_second.insert(g.clone(), candidate.clone());
                    candidate
                }
                _ => g.clone(),
            };
            out.groups_second.insert(target_name, members.clone());
        }
        let rewrite_side = |side: &str, remap: &BTreeMap<String, String>| -> String {
            if let Some(raw_g) = side.strip_prefix('@')
                && let Some(new_g) = remap.get(raw_g)
            {
                return format!("@{new_g}");
            }
            side.to_owned()
        };
        for pair in &table.pairs {
            out.pairs.push(KerningPair(
                rewrite_side(&pair.0, &remap_first),
                rewrite_side(&pair.1, &remap_second),
                pair.2.clone(),
            ));
        }
    }
    out
}

/// Render TTB vertical kerning tables (`feature vkrn`) into `.fea` with glyph-existence filtering
/// and explicit 0-valued master preservation for variable-font GPOS merging.
fn render_vertical_kerning_fea(
    axes: Option<&AxesDocument>,
    tables: &BTreeMap<String, KerningTable>,
    user_loc: &CoordMap,
    glyphs: &BTreeMap<String, Glyph>,
) -> Result<String, String> {
    let mut out = String::new();
    for (idx, table) in tables.values().enumerate() {
        if table.direction != KerningDirection::Ttb {
            continue;
        }
        let prefix = format!("lilufo_ttb_{idx}");
        let mut valid_first: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (g, members) in &table.groups_first {
            let kept: Vec<String> = members
                .iter()
                .filter(|m| glyphs.contains_key(*m))
                .cloned()
                .collect();
            if !kept.is_empty() {
                valid_first.insert(g.clone(), kept);
            }
        }
        let mut valid_second: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (g, members) in &table.groups_second {
            let kept: Vec<String> = members
                .iter()
                .filter(|m| glyphs.contains_key(*m))
                .cloned()
                .collect();
            if !kept.is_empty() {
                valid_second.insert(g.clone(), kept);
            }
        }
        let evaluated = evaluate_kerning(axes, table, user_loc)?;
        let side_exists = |s: &str, valid_groups: &BTreeMap<String, Vec<String>>| -> bool {
            if let Some(g) = s.strip_prefix('@') {
                valid_groups.contains_key(g)
            } else {
                glyphs.contains_key(s)
            }
        };
        let mut emit_pairs: BTreeMap<(String, String), i32> = BTreeMap::new();
        for pair in &table.pairs {
            if !side_exists(&pair.0, &valid_first) || !side_exists(&pair.1, &valid_second) {
                continue;
            }
            let is_exception = !(pair.0.starts_with('@') && pair.1.starts_with('@'));
            let has_nonzero_anywhere = pair.2.values().any(|v| v.abs() > 1e-6);
            if !is_exception && !has_nonzero_anywhere {
                continue;
            }
            let key = (pair.0.clone(), pair.1.clone());
            let val = evaluated.get(&key).copied().unwrap_or(0.0).round() as i32;
            emit_pairs.insert(key, val);
        }
        if emit_pairs.is_empty() {
            continue;
        }
        let mut used_first: BTreeSet<&str> = BTreeSet::new();
        let mut used_second: BTreeSet<&str> = BTreeSet::new();
        for (a, b) in emit_pairs.keys() {
            if let Some(g) = a.strip_prefix('@') {
                used_first.insert(g);
            }
            if let Some(g) = b.strip_prefix('@') {
                used_second.insert(g);
            }
        }
        for (g, members) in &valid_first {
            if used_first.contains(g.as_str()) {
                out.push_str(&format!("@{prefix}_1_{g} = [{}];\n", members.join(" ")));
            }
        }
        for (g, members) in &valid_second {
            if used_second.contains(g.as_str()) {
                out.push_str(&format!("@{prefix}_2_{g} = [{}];\n", members.join(" ")));
            }
        }
        let resolve = |s: &str, side: u8| -> String {
            if let Some(g) = s.strip_prefix('@') {
                format!("@{prefix}_{side}_{g}")
            } else {
                s.to_owned()
            }
        };
        out.push_str(&format!("feature vkrn {{\n  lookup {prefix} {{\n"));
        for ((a, b), v) in emit_pairs {
            out.push_str(&format!(
                "    pos {} {} <0 0 0 {v}>;\n",
                resolve(&a, 1),
                resolve(&b, 2)
            ));
        }
        out.push_str(&format!("  }} {prefix};\n}} vkrn;\n"));
    }
    Ok(out)
}

fn unique_glif_filename(glyph_name: &str, used: &mut BTreeSet<String>) -> String {
    let mut stem = String::with_capacity(glyph_name.len() + 8);
    for (idx, ch) in glyph_name.chars().enumerate() {
        if idx == 0 && ch == '.' {
            stem.push('_');
            continue;
        }
        if ch.is_ascii_uppercase() {
            stem.push(ch);
            stem.push('_');
        } else if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            stem.push(ch);
        } else {
            stem.push('_');
        }
    }
    if stem.is_empty() {
        stem.push('_');
    }
    let mut candidate = format!("{stem}.glif");
    let mut counter = 1u32;
    while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{stem}{counter:015}.glif");
        counter += 1;
    }
    candidate
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "Font".to_owned()
    } else {
        cleaned
    }
}

fn fmt_exact_float(v: f64) -> String {
    let clean = if v == 0.0 { 0.0 } else { v };
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        format!("{}", clean as i64)
    } else {
        format!("{clean}")
    }
}

fn fmt_num(v: f64) -> String {
    let rounded = (v * 10_000.0).round() / 10_000.0;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        format!("{}", clean as i64)
    } else {
        let s = format!("{clean:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn plist_num_elem(v: f64) -> String {
    let rounded = (v * 10_000.0).round() / 10_000.0;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        format!("<integer>{}</integer>", clean as i64)
    } else {
        format!("<real>{}</real>", fmt_num(clean))
    }
}

fn push_plist_json_value(out: &mut String, val: &serde_json::Value, indent: usize) {
    let pad = " ".repeat(indent);
    match val {
        serde_json::Value::Null => {
            out.push_str(&format!("{pad}<string></string>\n"));
        }
        serde_json::Value::Bool(true) => {
            out.push_str(&format!("{pad}<true/>\n"));
        }
        serde_json::Value::Bool(false) => {
            out.push_str(&format!("{pad}<false/>\n"));
        }
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&format!("{pad}<integer>{i}</integer>\n"));
            } else if let Some(u) = n.as_u64() {
                out.push_str(&format!("{pad}<integer>{u}</integer>\n"));
            } else if let Some(f) = n.as_f64() {
                let clean = if f == 0.0 { 0.0 } else { f };
                out.push_str(&format!("{pad}<real>{clean}</real>\n"));
            }
        }
        serde_json::Value::String(s) => {
            out.push_str(&format!("{pad}<string>{}</string>\n", xml_esc(s)));
        }
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                out.push_str(&format!("{pad}<array/>\n"));
            } else {
                out.push_str(&format!("{pad}<array>\n"));
                for item in items {
                    push_plist_json_value(out, item, indent + 2);
                }
                out.push_str(&format!("{pad}</array>\n"));
            }
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                out.push_str(&format!("{pad}<dict/>\n"));
            } else {
                out.push_str(&format!("{pad}<dict>\n"));
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let child_pad = " ".repeat(indent + 2);
                for k in keys {
                    out.push_str(&format!("{child_pad}<key>{}</key>\n", xml_esc(k)));
                    push_plist_json_value(out, &map[k], indent + 2);
                }
                out.push_str(&format!("{pad}</dict>\n"));
            }
        }
    }
}

fn push_plist_str(out: &mut String, key: &str, val: &str) {
    out.push_str(&format!(
        "    <key>{}</key>\n    <string>{}</string>\n",
        xml_esc(key),
        xml_esc(val)
    ));
}

fn push_plist_int(out: &mut String, key: &str, val: i64) {
    out.push_str(&format!(
        "    <key>{}</key>\n    <integer>{val}</integer>\n",
        xml_esc(key)
    ));
}

fn push_plist_num(out: &mut String, key: &str, val: f64) {
    out.push_str(&format!(
        "    <key>{}</key>\n    {}\n",
        xml_esc(key),
        plist_num_elem(val)
    ));
}

fn xml_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[allow(dead_code)]
fn _unused_normalize_check(doc: &Document, loc: &CoordMap) {
    let _ = normalize_location(doc.axes.as_ref(), &CoordMap::new(), loc);
}
