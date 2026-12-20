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
    EvaluatedGlyph, evaluate_glyph, evaluate_kerning, missing_orthogonal_brackets,
    normalize_location,
};
use crate::model::hoi::{
    HandlePolicy, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming, chord_to_world,
    circular_arc_bound_samples, circular_arc_sweep, circular_arc_to_cubic, curvature_bound_samples,
    nonlinear_deviations, quad_to_cubic_controls,
};
use crate::model::{
    AxesDocument, Axis, AxisKind, Contour, CoordMap, Document, Glyph, HoiCompileMode, KerningTable,
    SampleInterpolation, Segment, SmoothKind, StyleInfo, VarcComponent,
};

/// One hidden-axis polynomial HOI span lowered into OpenType `avar` v2 + 3-master `gvar`.
#[derive(Clone, Debug)]
struct Avar2HoiSpan {
    span_key: (String, i64, i64),
    axis_tag: String,
    a0: f64,
    a1: f64,
    timing: TrajectoryTiming,
    /// Three hidden companion axis tags `[H1, H2, H3]` (`0..=100`, `hidden=1`).
    hidden_tags: [String; 3],
    /// Human-readable names `[H1_name, H2_name, H3_name]`.
    hidden_names: [String; 3],
}

/// Optional polynomial master override for one of the 3 hidden-axis HOI masters (`degree 1, 2, or 3`).
#[derive(Clone, Debug)]
struct PolyMasterOverride {
    span_key: (String, i64, i64),
    /// `1` -> `Default + 3*dc1`, `2` -> `Default + 3*dc2 - 3*dc1`, `3` -> `Default` (so `d3 = 3*dc1 - 3*dc2`).
    stage: u8,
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

/// Export a `lilufo` document using an explicit [`HoiCompileMode`] (`SampledGvar` or `Avar2Polynomial`).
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
    let (resolved_style_key, style_info, kerning_map, glyphs) = match style_name {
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

    let axes = doc.axes.as_ref();
    let default_loc = axes.map(AxesDocument::default_location).unwrap_or_default();

    // 1. Collect all required master locations:
    //    default origin + authored full samples + missing orthogonal brackets + sparse delta peaks + HOI peaks.
    let mut master_locs: Vec<(String, CoordMap, Option<PolyMasterOverride>)> = Vec::new();
    let mut seen_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();

    let mut push_loc = |label: String, loc: CoordMap, poly: Option<PolyMasterOverride>| -> bool {
        let filled = fill_defaults(axes, &loc);
        let key = coord_key(&filled);
        if seen_keys.insert(key) {
            master_locs.push((label, filled, poly));
            true
        } else {
            false
        }
    };

    push_loc("Default".to_owned(), default_loc.clone(), None);

    let mut full_sample_locs: Vec<CoordMap> = vec![default_loc.clone()];
    for glyph in glyphs.values() {
        for sample in &glyph.samples {
            let loc = sample.at.resolve(axes)?;
            let is_sparse_only = sample.deltas.is_some()
                && sample.contours.is_empty()
                && sample.width.is_none()
                && sample.anchors.is_empty()
                && sample.components.is_empty();
            if !is_sparse_only {
                let filled = fill_defaults(axes, &loc);
                if !full_sample_locs
                    .iter()
                    .any(|x| coord_key(x) == coord_key(&filled))
                {
                    full_sample_locs.push(filled.clone());
                }
            }
            push_loc(sample.id.clone(), loc, None);
        }
    }

    // Automatically add missing orthogonal axis-default supports (e.g., normal-width Bold/Black).
    let brackets = missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs);
    for (idx, (u_loc, _, _, _)) in brackets.into_iter().enumerate() {
        push_loc(format!("AutoSupport{idx}"), u_loc, None);
    }

    // Analytically collect HOI trajectory spans.
    let max_err = doc
        .font
        .compile_policy
        .as_ref()
        .and_then(|p| p.hoi_max_error_units)
        .unwrap_or(0.5);
    let mut hoi_peak_count = 0usize;
    let mut avar2_spans: Vec<Avar2HoiSpan> = Vec::new();
    let mut avar2_span_seen: BTreeSet<(String, i64, i64)> = BTreeSet::new();

    // Group sampled_gvar trajectories by `(axis, a0, a1)` and find worst-case required segments.
    let mut span_segments: BTreeMap<(String, i64, i64), (f64, f64, usize)> = BTreeMap::new();
    if bake_hoi {
        for glyph in glyphs.values() {
            for traj in &glyph.trajectories {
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
                let key = (
                    traj.axis.clone(),
                    (a0 * 1000.0).round() as i64,
                    (a1 * 1000.0).round() as i64,
                );
                let can_use_avar2_poly = effective_mode == HoiCompileMode::Avar2Polynomial
                    && match &traj.curve {
                        TrajectoryCurve::QuadraticBezier { .. }
                        | TrajectoryCurve::CubicBezier { .. } => true,
                        TrajectoryCurve::CircularArc { sweep_deg, .. } => {
                            sweep_deg.is_none_or(|d| d.abs() <= 90.5)
                        }
                    };
                if can_use_avar2_poly {
                    if avar2_span_seen.insert(key.clone()) {
                        let idx = avar2_spans.len();
                        let code = char::from_digit((idx % 36) as u32, 36)
                            .unwrap_or('x')
                            .to_ascii_uppercase();
                        avar2_spans.push(Avar2HoiSpan {
                            span_key: key,
                            axis_tag: traj.axis.clone(),
                            a0,
                            a1,
                            timing: traj.timing.clone(),
                            hidden_tags: [
                                format!("H{code}A1"),
                                format!("H{code}A2"),
                                format!("H{code}A3"),
                            ],
                            hidden_names: [
                                format!("HOI {idx} Axis 1"),
                                format!("HOI {idx} Axis 2"),
                                format!("HOI {idx} Axis 3"),
                            ],
                        });
                    }
                    continue;
                }
                let segs =
                    estimate_trajectory_segments(doc, resolved_style_key, glyph, traj, max_err)?;
                let entry = span_segments.entry(key).or_insert((a0, a1, 2));
                entry.2 = entry.2.max(segs).clamp(2, 16);
            }
            // Also emit smooth intermediate peaks for `hoi_pass_through` knot chains.
            let mut pt_axes: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for sample in &glyph.samples {
                if sample.interpolation == SampleInterpolation::HoiPassThrough
                    && let Ok(loc) = sample.at.resolve(axes)
                {
                    let norm = normalize_location(axes, &default_loc, &loc);
                    if norm.len() == 1
                        && let Some((ax_tag, _)) = norm.iter().next()
                        && let Some(&u) = loc.get(ax_tag)
                    {
                        pt_axes.entry(ax_tag.clone()).or_default().push(u);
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
                        let entry = span_segments.entry(key).or_insert((pair[0], pair[1], 4));
                        entry.2 = entry.2.max(4);
                    }
                }
            }
        }
    }

    // Build augmented AxesDocument when avar2 polynomial hidden companion axes are present.
    let mut export_axes = axes.cloned().unwrap_or_default();
    for span in &avar2_spans {
        for k in 0..3 {
            export_axes.axes.push(Axis {
                tag: span.hidden_tags[k].clone(),
                name: span.hidden_names[k].clone(),
                kind: AxisKind::Parametric,
                hidden: true,
                min: 0.0,
                default: 0.0,
                max: 100.0,
                values: vec![],
                map: vec![],
            });
        }
    }
    // Fill hidden companion axes to default=0 on all already-collected base masters.
    for (_, loc, _) in &mut master_locs {
        for span in &avar2_spans {
            for tag in &span.hidden_tags {
                loc.entry(tag.clone()).or_insert(0.0);
            }
        }
    }
    // Emit exactly 3 polynomial hidden-axis masters per avar2 HOI span:
    //   stage 1: (H1=100, H2=0, H3=0)     -> Default + 3*dc1
    //   stage 2: (H1=100, H2=100, H3=0)   -> Default + 3*dc2 - 3*dc1
    //   stage 3: (H1=100, H2=100, H3=100) -> Default (gives delta3 = 3*dc1 - 3*dc2)
    for span in &avar2_spans {
        let mut base = fill_defaults(Some(&export_axes), &default_loc);
        for (stage, active_count) in [(1u8, 1usize), (2u8, 2usize), (3u8, 3usize)] {
            for (k, tag) in span.hidden_tags.iter().enumerate() {
                base.insert(tag.clone(), if k < active_count { 100.0 } else { 0.0 });
            }
            let key = coord_key(&base);
            if seen_keys.insert(key) {
                master_locs.push((
                    format!("HOI_{}_poly{stage}", span.axis_tag),
                    base.clone(),
                    Some(PolyMasterOverride {
                        span_key: span.span_key.clone(),
                        stage,
                    }),
                ));
                hoi_peak_count += 1;
            }
        }
    }

    // Emit intermediate HOI masters along each sampled_gvar trajectory span at every orthogonal full-master slice.
    let mut full_slices_snapshot = full_sample_locs.clone();
    for (u_loc, _, _, _) in missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs) {
        full_slices_snapshot.push(u_loc);
    }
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
        for slice in orth_slices {
            for k in 1..seg_count {
                let t = k as f64 / seg_count as f64;
                let u_val = a0 + t * (a1 - a0);
                let mut peak = fill_defaults(Some(&export_axes), &slice);
                peak.insert(axis_tag.clone(), (u_val * 100.0).round() / 100.0);
                let pkey = coord_key(&peak);
                if seen_keys.insert(pkey) {
                    master_locs.push((format!("HOI_{axis_tag}_{k}of{seg_count}"), peak, None));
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

    // Combine directional LTR kerning groups & tables for UFO export.
    let merged_kerning = merge_ltr_kerning(kerning_map);

    // 3. Emit each master UFO directory.
    let family_name = doc.font.family_name.primary();
    let family_slug = sanitize_filename(family_name);
    let mut ds_sources: Vec<(String, String, CoordMap)> = Vec::new();

    for (idx, (label, user_loc, poly_override)) in master_locs.iter().enumerate() {
        let style_label = if idx == 0 {
            style_info.name.clone()
        } else {
            format!("{}_{idx}", sanitize_filename(label))
        };
        let ufo_filename = format!("{family_slug}-{style_label}.ufo");
        let ufo_dir = out_dir.join(&ufo_filename);
        write_master_ufo(
            doc,
            style_info,
            &style_label,
            user_loc,
            poly_override.as_ref(),
            &default_loc,
            &glyph_order,
            &export_glyphs,
            &ps_names,
            &skip_export,
            &merged_kerning,
            &ufo_dir,
        )?;
        ds_sources.push((style_label, ufo_filename, user_loc.clone()));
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
        &ds_sources,
        &avar2_spans,
        &variant_rules,
        &ps_names,
    )?;
    fs::write(&ds_path, ds_xml).map_err(|e| format!("writing {}: {e}", ds_path.display()))?;

    Ok(ExportReport {
        designspace_path: ds_path,
        master_count: master_locs.len(),
        hoi_peak_count,
        glyph_count: glyph_order.len(),
        hoi_mode: effective_mode,
        avar2_axis_count: avar2_spans.len() * 3,
        sources: ds_sources
            .into_iter()
            .map(|(_, filename, location)| ExportedSource { filename, location })
            .collect(),
    })
}

fn estimate_trajectory_segments(
    doc: &Document,
    style_key: &str,
    glyph: &Glyph,
    traj: &crate::model::Trajectory,
    max_err: f64,
) -> Result<usize, String> {
    let axes = doc.axes.as_ref();
    let l0 = traj.span[0].resolve(axes)?;
    let l1 = traj.span[1].resolve(axes)?;
    let gname = doc
        .style_entries()
        .into_iter()
        .find(|(k, _, _, _)| *k == style_key)
        .and_then(|(_, _, _, gs)| gs.iter().find(|(_, g)| std::ptr::eq(*g, glyph)))
        .map(|(n, _)| n.as_str())
        .unwrap_or("");
    let e0 = evaluate_glyph(doc, Some(style_key), gname, &l0)?;
    let e1 = evaluate_glyph(doc, Some(style_key), gname, &l1)?;

    let mut p0_map = BTreeMap::new();
    let mut p1_map = BTreeMap::new();
    for c in &e0.contours {
        for (nid, pos) in &c.nodes {
            p0_map.insert(format!("{}.{nid}", c.id), *pos);
        }
    }
    for c in &e1.contours {
        for (nid, pos) in &c.nodes {
            p1_map.insert(format!("{}.{nid}", c.id), *pos);
        }
    }

    let mut worst = 2usize;
    match &traj.curve {
        TrajectoryCurve::QuadraticBezier { controls } => {
            for (target, ctrl) in controls {
                if let (Some(&p0), Some(&p1)) = (p0_map.get(target), p1_map.get(target)) {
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
        TrajectoryCurve::CubicBezier { controls } => {
            for (target, [ctrl1, ctrl2]) in controls {
                if let (Some(&p0), Some(&p1)) = (p0_map.get(target), p1_map.get(target)) {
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
        TrajectoryCurve::CircularArc {
            center,
            direction,
            sweep_deg,
        } => {
            let cw = direction == "cw";
            for (target, &p0) in &p0_map {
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

#[allow(clippy::too_many_arguments)]
fn write_master_ufo(
    doc: &Document,
    style_info: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
    poly_override: Option<&PolyMasterOverride>,
    default_loc: &CoordMap,
    glyph_order: &[String],
    glyphs: &BTreeMap<String, Glyph>,
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
    kerning: &KerningTable,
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
        render_fontinfo_plist(doc, style_info, style_label, user_loc),
    )
    .map_err(|e| e.to_string())?;

    // lib.plist
    fs::write(
        ufo_dir.join("lib.plist"),
        render_lib_plist(doc, glyph_order, ps_names, skip_export),
    )
    .map_err(|e| e.to_string())?;

    // groups.plist
    fs::write(ufo_dir.join("groups.plist"), render_groups_plist(kerning))
        .map_err(|e| e.to_string())?;

    // kerning.plist
    let eval_kern = evaluate_kerning(doc.axes.as_ref(), kerning, user_loc)?;
    fs::write(
        ufo_dir.join("kerning.plist"),
        render_kerning_plist(&eval_kern),
    )
    .map_err(|e| e.to_string())?;

    // features.fea + any materialized `features/generated/*.fea` files included by `main.fea`
    if let Some(features) = &doc.features {
        if let Some(fea) = &features.main_fea {
            fs::write(ufo_dir.join("features.fea"), fea).map_err(|e| e.to_string())?;
        }
        if !features.generated.is_empty() {
            let gen_dir = ufo_dir.join("generated");
            fs::create_dir_all(&gen_dir).map_err(|e| e.to_string())?;
            for (name, content) in &features.generated {
                fs::write(gen_dir.join(name), content).map_err(|e| e.to_string())?;
            }
        }
    }

    // glyphs/*.glif + glyphs/contents.plist
    let mut used_filenames: BTreeSet<String> = BTreeSet::new();
    let mut contents: BTreeMap<String, String> = BTreeMap::new();

    // Create a lightweight single-style wrapper for evaluating export_glyphs (including variants).
    let mut eval_doc = doc.clone();
    eval_doc.styles.clear();
    eval_doc.style = Some(style_info.clone());
    eval_doc.glyphs = glyphs.clone();

    for gname in glyph_order {
        let Some(glyph) = glyphs.get(gname) else {
            continue;
        };
        let eval = if let Some(poly) = poly_override {
            evaluate_polynomial_master(&eval_doc, gname, glyph, default_loc, poly)?
        } else {
            evaluate_glyph(&eval_doc, None, gname, user_loc)?
        };
        let fname = unique_glif_filename(gname, &mut used_filenames);
        let glif_xml = render_glif(gname, glyph, &eval);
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

/// Evaluate one of the 3 polynomial hidden-axis masters (`stage 1, 2, or 3`) for `avar2_polynomial`:
///   stage 1 (`H1=1`):           `Default + 3*dc1`
///   stage 2 (`H1=1, H2=1`):     `Default + 3*dc2 - 3*dc1`
///   stage 3 (`H1=1, H2=1, H3=1`): `Default` (gives OpenType `gvar` delta3 = `3*dc1 - 3*dc2`).
fn evaluate_polynomial_master(
    eval_doc: &Document,
    gname: &str,
    glyph: &Glyph,
    default_loc: &CoordMap,
    poly: &PolyMasterOverride,
) -> Result<EvaluatedGlyph, String> {
    let mut base = evaluate_glyph(eval_doc, None, gname, default_loc)?;
    if poly.stage == 3 || glyph.trajectories.is_empty() {
        return Ok(base);
    }
    let axes = eval_doc.axes.as_ref();
    let coeff = |dc1: [f64; 2], dc2: [f64; 2]| -> [f64; 2] {
        match poly.stage {
            1 => [3.0 * dc1[0], 3.0 * dc1[1]],
            2 => [3.0 * dc2[0] - 3.0 * dc1[0], 3.0 * dc2[1] - 3.0 * dc1[1]],
            _ => [0.0, 0.0],
        }
    };

    for traj in &glyph.trajectories {
        if traj.suspended.is_some() {
            continue;
        }
        let l0 = traj.span[0].resolve(axes)?;
        let l1 = traj.span[1].resolve(axes)?;
        let a0 = l0.get(&traj.axis).copied().unwrap_or(0.0);
        let a1 = l1.get(&traj.axis).copied().unwrap_or(1.0);
        let key = (
            traj.axis.clone(),
            (a0 * 1000.0).round() as i64,
            (a1 * 1000.0).round() as i64,
        );
        if key != poly.span_key {
            continue;
        }

        let mut loc0 = default_loc.clone();
        loc0.insert(traj.axis.clone(), a0);
        let mut loc1 = default_loc.clone();
        loc1.insert(traj.axis.clone(), a1);
        let e0 = evaluate_glyph(eval_doc, None, gname, &loc0)?;
        let e1 = evaluate_glyph(eval_doc, None, gname, &loc1)?;

        let mut p0_nodes = BTreeMap::new();
        let mut p1_nodes = BTreeMap::new();
        for c in &e0.contours {
            for (nid, pos) in &c.nodes {
                p0_nodes.insert(format!("{}.{nid}", c.id), *pos);
            }
        }
        for c in &e1.contours {
            for (nid, pos) in &c.nodes {
                p1_nodes.insert(format!("{}.{nid}", c.id), *pos);
            }
        }
        for (aname, pos) in &e0.anchors {
            p0_nodes.insert(format!("anchor:{aname}"), *pos);
        }
        for (aname, pos) in &e1.anchors {
            p1_nodes.insert(format!("anchor:{aname}"), *pos);
        }

        match &traj.curve {
            TrajectoryCurve::QuadraticBezier { controls } => {
                let carry = traj.handle_policy != HandlePolicy::Explicit;
                for (target, ctrl) in controls {
                    let (Some(&p0), Some(&p1)) = (p0_nodes.get(target), p1_nodes.get(target))
                    else {
                        continue;
                    };
                    let qw = match traj.frame {
                        TrajectoryFrame::World => *ctrl,
                        TrajectoryFrame::Chord => chord_to_world(p0, p1, *ctrl),
                    };
                    let (c1, c2) = quad_to_cubic_controls(p0, qw, p1);
                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                    let delta = coeff(dc1, dc2);
                    apply_poly_delta(&glyph.origin.contours, &mut base, target, delta, carry);
                }
            }
            TrajectoryCurve::CubicBezier { controls } => {
                let carry = traj.handle_policy != HandlePolicy::Explicit;
                for (target, [ctrl1, ctrl2]) in controls {
                    let (Some(&p0), Some(&p1)) = (p0_nodes.get(target), p1_nodes.get(target))
                    else {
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
                    let delta = coeff(dc1, dc2);
                    apply_poly_delta(&glyph.origin.contours, &mut base, target, delta, carry);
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
                                if sweep.abs() <= std::f64::consts::FRAC_PI_2 + 1e-4 {
                                    let (c1, c2, _) = circular_arc_to_cubic(p0, p1, *center, cw);
                                    let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
                                    let delta = coeff(dc1, dc2);
                                    cur[0] += delta[0];
                                    cur[1] += delta[1];
                                }
                            }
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
    if let Some(aname) = target.strip_prefix("anchor:") {
        if let Some(pos) = eval.anchors.get_mut(aname) {
            pos[0] += delta[0];
            pos[1] += delta[1];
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

fn render_designspace(
    axes_doc: Option<&AxesDocument>,
    family_name: &str,
    sources: &[(String, String, CoordMap)],
    avar2_spans: &[Avar2HoiSpan],
    variant_rules: &[VariantRule],
    ps_names: &BTreeMap<String, String>,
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
            out.push_str("    </axis>\n");
        }
        if has_mappings {
            out.push_str("    <mappings>\n");
            // 1. Authored multi-axis avar2 rules.
            for rule in &axes.avar2 {
                out.push_str("      <mapping>\n        <input>\n");
                for (tag, &[_, peak, _]) in &rule.when {
                    if let Some(ax) = axes.axis(tag) {
                        out.push_str(&format!(
                            "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                            xml_esc(&ax.name),
                            fmt_num(peak)
                        ));
                    }
                }
                out.push_str("        </input>\n        <output>\n");
                for (tag, &delta) in &rule.set {
                    if let Some(ax) = axes.axis(tag) {
                        let base = rule.when.get(tag).map_or(ax.default, |w| w[1]);
                        let target = (base + delta).clamp(ax.min, ax.max);
                        out.push_str(&format!(
                            "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                            xml_esc(&ax.name),
                            fmt_num(target)
                        ));
                    }
                }
                out.push_str("        </output>\n      </mapping>\n");
            }
            // 2. Polynomial HOI companion-axis avar2 mappings: user axis -> (H1=s, H2=s, H3=s).
            for span in avar2_spans {
                let Some(src_ax) = axes.axis(&span.axis_tag) else {
                    continue;
                };
                let is_linear_timing = matches!(&span.timing, TrajectoryTiming::Linear)
                    || matches!(&span.timing, TrajectoryTiming::Preset(p) if p == "linear");
                let mut stops: Vec<(f64, f64)> = Vec::new();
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
                for (u_val, h_val) in stops {
                    out.push_str("      <mapping>\n        <input>\n");
                    out.push_str(&format!(
                        "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                        xml_esc(&src_ax.name),
                        fmt_num(u_val)
                    ));
                    out.push_str("        </input>\n        <output>\n");
                    for hname in &span.hidden_names {
                        out.push_str(&format!(
                            "          <dimension name=\"{}\" xvalue=\"{}\"/>\n",
                            xml_esc(hname),
                            fmt_num(h_val)
                        ));
                    }
                    out.push_str("        </output>\n      </mapping>\n");
                }
            }
            out.push_str("    </mappings>\n");
        }
    }
    out.push_str("  </axes>\n");

    out.push_str("  <sources>\n");
    for (style_label, filename, user_loc) in sources {
        out.push_str(&format!(
            "    <source filename=\"{}\" name=\"{} {}\" familyname=\"{}\" stylename=\"{}\">\n",
            xml_esc(filename),
            xml_esc(family_name),
            xml_esc(style_label),
            xml_esc(family_name),
            xml_esc(style_label),
        ));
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
            let inst_slug: String = inst
                .name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            out.push_str(&format!(
                "    <instance familyname=\"{}\" stylename=\"{}\" name=\"{} {}\" filename=\"instance_ufos/{}-{}.ufo\">\n",
                xml_esc(family_name),
                xml_esc(&inst.name),
                xml_esc(family_name),
                xml_esc(&inst.name),
                xml_esc(&sanitize_filename(family_name)),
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

    if !variant_rules.is_empty() {
        out.push_str("  <rules processing=\"last\">\n");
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

    if !ps_names.is_empty() {
        out.push_str("  <lib>\n    <dict>\n      <key>UFO.lib</key>\n      <dict>\n        <key>public.postscriptNames</key>\n        <dict>\n");
        for (k, v) in ps_names {
            out.push_str(&format!(
                "          <key>{}</key>\n          <string>{}</string>\n",
                xml_esc(k),
                xml_esc(v)
            ));
        }
        out.push_str("        </dict>\n      </dict>\n    </dict>\n  </lib>\n");
    }

    out.push_str("</designspace>\n");
    Ok(out)
}

fn render_fontinfo_plist(
    doc: &Document,
    style: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
) -> String {
    let vm = &style.vertical_metrics;
    let matched_sample = style.metric_samples.iter().find(|ms| {
        ms.at.resolve(doc.axes.as_ref()).is_ok_and(|loc| {
            let filled = fill_defaults(doc.axes.as_ref(), &loc);
            coord_key(&filled) == coord_key(user_loc)
        })
    });
    let asc = matched_sample
        .and_then(|m| m.ascender)
        .or(style.ascender)
        .unwrap_or(vm.typo_ascender);
    let desc = matched_sample
        .and_then(|m| m.descender)
        .or(style.descender)
        .unwrap_or(vm.typo_descender);
    let cap_height = matched_sample
        .and_then(|m| m.cap_height)
        .or(style.cap_height);
    let x_height = matched_sample.and_then(|m| m.x_height).or(style.x_height);
    let underline_position = matched_sample
        .and_then(|m| m.underline_position)
        .or(style.underline_position);
    let underline_thickness = matched_sample
        .and_then(|m| m.underline_thickness)
        .or(style.underline_thickness);
    let strikeout_position = matched_sample
        .and_then(|m| m.strikeout_position)
        .or(style.strikeout_position);
    let strikeout_size = matched_sample
        .and_then(|m| m.strikeout_size)
        .or(style.strikeout_size);
    let caret_offset = matched_sample
        .and_then(|m| m.caret_offset)
        .or(style.caret_offset);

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
    }
    if doc.font.license.spdx == "OFL-1.1" {
        push_plist_str(
            &mut out,
            "openTypeNameLicense",
            "This Font Software is licensed under the SIL Open Font License, Version 1.1. This license is available with a FAQ at: https://scripts.sil.org/OFL",
        );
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
    if vm.use_typo_metrics {
        out.push_str("    <key>openTypeOS2Selection</key>\n    <array>\n      <integer>7</integer>\n    </array>\n");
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
    ps_names: &BTreeMap<String, String>,
    skip_export: &[String],
) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    out.push_str("    <key>public.glyphOrder</key>\n    <array>\n");
    for g in glyph_order {
        out.push_str(&format!("      <string>{}</string>\n", xml_esc(g)));
    }
    out.push_str("    </array>\n");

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

fn render_glif(gname: &str, glyph: &Glyph, eval: &EvaluatedGlyph) -> String {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    out.push_str(&format!(
        "<glyph name=\"{}\" format=\"2\">\n",
        xml_esc(gname)
    ));
    out.push_str(&format!("  <advance width=\"{}\"/>\n", fmt_num(eval.width)));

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

    if !eval.components.is_empty() || !glyph.origin.contours.is_empty() {
        out.push_str("  <outline>\n");
        for comp in &eval.components {
            render_glif_component(&mut out, comp);
        }
        for contour in &glyph.origin.contours {
            if let Some(rows) = eval.contour_rows.get(&contour.id) {
                render_glif_contour(&mut out, contour, rows);
            }
        }
        out.push_str("  </outline>\n");
    }

    out.push_str("</glyph>\n");
    out
}

fn render_glif_component(out: &mut String, comp: &VarcComponent) {
    let m = comp.to_affine();
    out.push_str(&format!("    <component base=\"{}\"", xml_esc(&comp.base)));
    if (m[0] - 1.0).abs() > 1e-6 {
        out.push_str(&format!(" xScale=\"{}\"", fmt_num(m[0])));
    }
    if m[1].abs() > 1e-6 {
        out.push_str(&format!(" xyScale=\"{}\"", fmt_num(m[1])));
    }
    if m[2].abs() > 1e-6 {
        out.push_str(&format!(" yxScale=\"{}\"", fmt_num(m[2])));
    }
    if (m[3] - 1.0).abs() > 1e-6 {
        out.push_str(&format!(" yScale=\"{}\"", fmt_num(m[3])));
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
) {
    if contour.segments.is_empty() {
        return;
    }
    let has_quad = contour
        .segments
        .iter()
        .any(|s| matches!(s, Segment::Quad { .. } | Segment::QuadRing { .. }));
    let close_type = match contour.segments.last() {
        Some(Segment::Close { controls }) if controls.is_empty() => "line",
        Some(Segment::Close { controls }) if controls.len() == 2 && !has_quad => "curve",
        Some(Segment::Close { .. }) => "qcurve",
        _ => "move",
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
                let p = rows[id][0];
                let pt_id = format!("{}.{id}", contour.id);
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"{close_type}\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let p = rows[id][0];
                let pt_id = format!("{}.{id}", contour.id);
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"line\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Cubic { id, .. } => {
                let pts = &rows[id];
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
                let pts = &rows[id];
                let pt_id = format!("{}.{id}", contour.id);
                for c in &pts[..pts.len() - 1] {
                    out.push_str(&format!(
                        "      <point x=\"{}\" y=\"{}\"/>\n",
                        fmt_num(c[0]),
                        fmt_num(c[1])
                    ));
                }
                let end = pts[pts.len() - 1];
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"qcurve\"{smooth} identifier=\"{}\"/>\n",
                    fmt_num(end[0]),
                    fmt_num(end[1]),
                    xml_esc(&pt_id),
                ));
            }
            Segment::Close { controls } => {
                if !controls.is_empty()
                    && let Some(pts) = rows.get("Z")
                {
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
                for c in &rows[id] {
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

fn merge_ltr_kerning(tables: &BTreeMap<String, KerningTable>) -> KerningTable {
    let mut out = KerningTable::default();
    for table in tables.values() {
        for (k, v) in &table.groups_first {
            out.groups_first.insert(k.clone(), v.clone());
        }
        for (k, v) in &table.groups_second {
            out.groups_second.insert(k.clone(), v.clone());
        }
        out.pairs.extend(table.pairs.iter().cloned());
    }
    out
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
