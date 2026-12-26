//! Direct in-memory bridge from [`lilufo::Document`] to [`babelfont::Font`] and `fontc`.
//!
//! Eliminates all temporary UFO directories, `.glif`/`.plist` XML serialization, and subprocess
//! invocations by feeding a constructed [`babelfont::Font`] straight into
//! [`babelfont::convertors::fontir::BabelfontIrSource`] and [`fontc::generate_font`].

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use babelfont::convertors::fontir::{BabelfontIrSource, CompilationOptions};
use babelfont::filters::{FontFilter as _, RetainGlyphs};
use fontdrasil::coords::{DesignCoord, DesignLocation, UserCoord};
use lilufo::evaluate::{
    ContourRows, EvaluatedGlyph, NormalizedLoc, compute_master_supports,
    evaluate_glyph_with_options, evaluate_kerning, missing_orthogonal_brackets, normalize_location,
    support_scalar,
};
use lilufo::model::hoi::{
    Trajectory, TrajectoryCurve, TrajectoryFrame, chord_to_world, circular_arc_bound_samples,
    curvature_bound_samples, quad_to_cubic_controls,
};
use lilufo::model::{
    AxesDocument, Axis, BookmarkCoverage, Contour, ContourRole, CoordMap, Document, Glyph,
    KerningDirection, KerningPair, KerningTable, LocationSpec, Sample, SampleInterpolation,
    Segment, SmoothKind, StyleInfo, StyleMetricSample, VarcComponent, Winding,
};
use lilufo::parse_codepoint;
use lilufo::stroke::expand_stroked_glyph_masters;

const UNDATED_SOURCE_CREATION_DATE: &str = "2000-01-01T00:00:00Z";

type CoordKey = Vec<(String, i64)>;

#[derive(Clone, Debug)]
struct PlannedMaster {
    id: String,
    label: String,
    user_loc: CoordMap,
    design_loc: DesignLocation,
    base_key: CoordKey,
    is_sparse: bool,
}

/// Convert a [`lilufo::Document`] (or one named style) directly into an in-memory
/// [`babelfont::Font`] with zero temporary UFO files or XML serialization.
///
/// Higher-Order Interpolation (HOI) trajectories and `hoi_pass_through` splines are analytically
/// sampled at error-bounded intermediate peaks via [`lilufo::evaluate_glyph`] so `fontc` compiles
/// them directly into `gvar`.
pub fn lilufo_to_babelfont(
    doc: &Document,
    style_name: Option<&str>,
) -> Result<babelfont::Font, String> {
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

    let active_axes = style_info.axes.as_ref().or(doc.axes.as_ref());
    let default_loc = active_axes
        .map(AxesDocument::default_location)
        .unwrap_or_default();

    // 1. Collect all required master locations: default + full/sparse samples + support edges +
    //    metric samples + missing orthogonal brackets + analytical HOI peaks.
    let mut raw_masters: Vec<(String, CoordMap, CoordKey)> = Vec::new();
    let mut seen_keys: BTreeSet<CoordKey> = BTreeSet::new();
    let mut full_master_keys: BTreeSet<CoordKey> = BTreeSet::new();
    let mut sparse_glyphs_by_loc: BTreeMap<CoordKey, BTreeSet<String>> = BTreeMap::new();

    let mut push_loc = |label: String, loc: CoordMap, mark_full: bool| {
        let filled = fill_defaults(active_axes, &loc);
        let key = coord_key(&filled);
        if mark_full {
            full_master_keys.insert(key.clone());
        }
        if seen_keys.insert(key.clone()) {
            raw_masters.push((label, filled, key));
        }
    };

    push_loc("Default".to_owned(), default_loc.clone(), true);

    let mut full_sample_locs: Vec<CoordMap> = vec![default_loc.clone()];
    let mut collect_sample = |owner_glyph: &str, sample: &Sample| -> Result<(), String> {
        let loc = sample.at.resolve(active_axes)?;
        let filled = fill_defaults(active_axes, &loc);
        let key = coord_key(&filled);
        sparse_glyphs_by_loc
            .entry(key.clone())
            .or_default()
            .insert(owner_glyph.to_owned());

        let sparse = is_sparse_sample(sample, active_axes, &key);
        if !sparse && !full_sample_locs.iter().any(|x| coord_key(x) == key) {
            full_sample_locs.push(filled.clone());
        }
        push_loc(sample.id.clone(), loc.clone(), !sparse);

        if !sample.support.is_empty() {
            let mut per_axis_edges: Vec<(String, Vec<f64>)> = Vec::new();
            for (tag, &[smin, speak, smax]) in &sample.support {
                let (ax_min, ax_def, ax_max) = active_axes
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
            let mut combos: Vec<CoordMap> = vec![filled.clone()];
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
                if coord_key(&edge_loc) != key {
                    push_loc(format!("{}_edge{eidx}", sample.id), edge_loc.clone(), true);
                    for (tag, _) in &per_axis_edges {
                        if let Some(&ev) = edge_loc.get(tag)
                            && let Some(ax) = active_axes.and_then(|a| a.axis(tag))
                            && (ev - ax.default).abs() > 1e-4
                        {
                            let mut proj = default_loc.clone();
                            proj.insert(tag.clone(), ev);
                            push_loc(format!("{}_proj_{tag}_{eidx}", sample.id), proj, true);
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
        for variant in &glyph.variants {
            let alt_name = format!("{gname}.{}", variant.id);
            for sample in &variant.samples {
                collect_sample(&alt_name, sample)?;
            }
        }
    }
    for (midx, ms) in style_info.metric_samples.iter().enumerate() {
        let loc = ms.at.resolve(active_axes)?;
        push_loc(format!("MetricSample{midx}"), loc, true);
    }
    if glyphs.values().any(|g| {
        g.origin
            .contours
            .iter()
            .any(|c| c.stroke.as_ref().is_some_and(|s| s.inherit))
    }) {
        for (sidx, ss) in style_info.stroke_samples.iter().enumerate() {
            let loc = ss.at.resolve(active_axes)?;
            push_loc(format!("StrokeSample{sidx}"), loc, true);
        }
    }

    // Automatically add missing orthogonal axis-default brackets.
    let brackets = missing_orthogonal_brackets(active_axes, &default_loc, &full_sample_locs);
    let mut full_slices_snapshot = full_sample_locs.clone();
    for (idx, (u_loc, _, _, _)) in brackets.into_iter().enumerate() {
        full_slices_snapshot.push(u_loc.clone());
        push_loc(format!("AutoSupport{idx}"), u_loc, true);
    }

    // Build a single-style evaluation document for consistent `lilufo::evaluate_glyph` calls.
    let mut glyph_order = resolve_glyph_order(doc, glyphs);
    let mut extra_variant_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();
    for gname in glyph_order.clone() {
        if let Some(g) = glyphs.get(&gname) {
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
                    glyph_order.push(alt_name);
                }
            }
        }
    }

    let mut export_glyphs: BTreeMap<String, Glyph> = BTreeMap::new();
    for (name, g) in glyphs {
        let mut clean = g.clone();
        clean.variants.clear();
        export_glyphs.insert(name.clone(), clean);
    }
    export_glyphs.extend(extra_variant_glyphs);

    let mut eval_doc = doc.clone();
    eval_doc.axes = active_axes.cloned();
    eval_doc.styles.clear();
    eval_doc.style = Some(style_info.clone());
    eval_doc.glyphs = export_glyphs.clone();

    // Analytically collect sampled HOI peaks for trajectories and `hoi_pass_through` splines.
    let max_err = doc
        .font
        .compile_policy
        .as_ref()
        .and_then(|p| p.hoi_max_error_units)
        .unwrap_or(0.25);

    let mut span_segments: BTreeMap<(String, i64, i64), (f64, f64, usize)> = BTreeMap::new();
    for (gname, glyph) in &export_glyphs {
        for traj in &glyph.trajectories {
            if traj.suspended.is_some() {
                continue;
            }
            let l0 = traj.span[0].resolve(active_axes)?;
            let l1 = traj.span[1].resolve(active_axes)?;
            let a0 = l0.get(&traj.axis).copied().unwrap_or(0.0);
            let a1 = l1.get(&traj.axis).copied().unwrap_or(1.0);
            if (a1 - a0).abs() < 1e-9 {
                continue;
            }
            let sample_key = (
                traj.axis.clone(),
                (a0 * 1000.0).round() as i64,
                (a1 * 1000.0).round() as i64,
            );
            let segs =
                estimate_trajectory_segments(&eval_doc, active_axes, gname, glyph, traj, max_err)?;
            let entry = span_segments.entry(sample_key).or_insert((a0, a1, 2));
            entry.2 = entry.2.max(segs).clamp(2, 64);
        }

        // `hoi_pass_through` knot chains.
        let mut pt_axes: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for sample in &glyph.samples {
            if sample.interpolation == SampleInterpolation::HoiPassThrough
                && let Ok(loc) = sample.at.resolve(active_axes)
            {
                let norm = normalize_location(active_axes, &default_loc, &loc);
                for ax_tag in norm.keys() {
                    if let Some(&u) = loc.get(ax_tag) {
                        pt_axes.entry(ax_tag.clone()).or_default().push(u);
                    }
                }
            }
        }
        for (ax_tag, mut vals) in pt_axes {
            if let Some(ax) = active_axes.and_then(|a| a.axis(&ax_tag)) {
                vals.push(ax.default);
                for sample in &glyph.samples {
                    if let Ok(loc) = sample.at.resolve(active_axes)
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
                        &eval_doc,
                        active_axes,
                        gname,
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
        if let Some(ax) = active_axes.and_then(|a| a.axis(&axis_tag)) {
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
                let mut peak = fill_defaults(active_axes, &slice);
                peak.insert(axis_tag.clone(), *u_val);
                push_loc(
                    format!("HOI_{axis_tag}_{}of{}", k_idx + 1, sample_u_vals.len() + 1),
                    peak,
                    true,
                );
            }
        }
    }

    // 2. Construct `babelfont::Font` with axes, names, version, OS/2 values, and features.
    let mut font = babelfont::Font::new();
    font.upm = doc.font.upm;
    font.version = (doc.font.version[0], doc.font.version[1]);
    apply_creation_date(&mut font, doc.font.created.as_deref())?;

    if let Some(axes_doc) = active_axes {
        font.axes = axes_doc
            .axes
            .iter()
            .map(convert_axis)
            .collect::<Result<Vec<_>, _>>()?;
    }

    apply_font_metadata(&mut font, doc, style_info)?;

    // Horizontal kerning (LTR + RTL merged).
    let merged_kerning = merge_horizontal_kerning(kerning_map);
    apply_kern_groups(&mut font, &merged_kerning);

    // Features (main_fea with inlined generated/includes + optional TTB vertical kerning).
    let vkrn_fea =
        render_vertical_kerning_fea(active_axes, kerning_map, &default_loc, &export_glyphs)?;
    let mut fea_text = doc
        .features
        .as_ref()
        .and_then(|f| {
            f.main_fea
                .as_deref()
                .map(|main| inline_feature_includes(main, f, 0))
        })
        .unwrap_or_default();
    if !vkrn_fea.is_empty() {
        if !fea_text.is_empty() {
            fea_text.push('\n');
        }
        fea_text.push_str(&vkrn_fea);
    }
    if !fea_text.is_empty() {
        font.features = babelfont::Features::from_fea(&fea_text);
    }
    font.source = None;
    font.features.include_paths.clear();

    // 3. Plan masters (full vs sparse) and build `font.masters` for every full master.
    let mut used_labels: BTreeSet<String> = BTreeSet::new();
    let mut planned: Vec<PlannedMaster> = Vec::with_capacity(raw_masters.len());
    for (idx, (raw_name, user_loc, base_key)) in raw_masters.into_iter().enumerate() {
        let base_label = if idx == 0 {
            bookmark_name_for_loc(active_axes, &user_loc).unwrap_or_else(|| style_info.name.clone())
        } else {
            bookmark_name_for_loc(active_axes, &user_loc).unwrap_or(raw_name)
        };
        let label = unique_label(&base_label, idx, &mut used_labels);
        let id = format!("master-{idx}");
        let design_loc = user_to_design_location(active_axes, &user_loc)?;
        let is_sparse = idx > 0 && !full_master_keys.contains(&base_key);
        planned.push(PlannedMaster {
            id,
            label,
            user_loc,
            design_loc,
            base_key,
            is_sparse,
        });
    }

    let default_master_id = planned
        .first()
        .map(|m| m.id.clone())
        .ok_or_else(|| "document produced no default master".to_owned())?;

    for pm in &planned {
        if pm.is_sparse {
            continue;
        }
        let mut master = babelfont::Master::new(&pm.label, &pm.id, pm.design_loc.clone());
        apply_master_metrics(&mut master, active_axes, style_info, &pm.user_loc)?;
        let eval_kern = evaluate_kerning(active_axes, &merged_kerning, &pm.user_loc)?;
        apply_master_kerning(&mut master, &eval_kern)?;
        font.masters.push(master);
    }

    // 4. Populate glyphs and all full + sparse layers directly from `evaluate_glyph`.
    for gname in &glyph_order {
        let Some(glyph) = export_glyphs.get(gname) else {
            continue;
        };
        let mut bf_glyph = babelfont::Glyph::new(gname);
        bf_glyph.exported = glyph.export;
        bf_glyph.production_name = glyph.production_name.as_deref().map(Into::into);
        bf_glyph.codepoints = glyph
            .unicodes
            .iter()
            .filter_map(|u| parse_codepoint(u))
            .collect();
        bf_glyph.category = convert_glyph_category(glyph);

        let has_stroke = glyph.origin.contours.iter().any(|c| c.stroke.is_some());
        if has_stroke {
            let mut layer_entries: Vec<(&PlannedMaster, EvaluatedGlyph)> = Vec::new();
            for pm in &planned {
                if pm.is_sparse {
                    let participates = sparse_glyphs_by_loc
                        .get(&pm.base_key)
                        .is_some_and(|set| set.contains(gname));
                    if !participates {
                        continue;
                    }
                }
                let eval = evaluate_glyph_with_options(&eval_doc, None, gname, &pm.user_loc, true)?;
                layer_entries.push((pm, eval));
            }
            let evals: Vec<EvaluatedGlyph> = layer_entries.iter().map(|(_, e)| e.clone()).collect();
            let expanded_list = if evals.iter().any(EvaluatedGlyph::has_stroked_contours) {
                Some(expand_stroked_glyph_masters(&evals))
            } else {
                None
            };
            for (idx, (pm, eval)) in layer_entries.into_iter().enumerate() {
                let (layer_id, master_type) = if pm.is_sparse {
                    (
                        format!("{}:{}", pm.id, gname),
                        babelfont::LayerType::AssociatedWithMaster(default_master_id.clone()),
                    )
                } else {
                    (
                        pm.id.clone(),
                        babelfont::LayerType::DefaultForMaster(pm.id.clone()),
                    )
                };
                let mut layer = if let Some(ref exp_list) = expanded_list {
                    let (ref exp_contours, ref exp_rows) = exp_list[idx];
                    build_layer_from_contours(
                        exp_contours,
                        exp_rows,
                        &eval,
                        layer_id,
                        pm.label.clone(),
                        master_type,
                    )?
                } else {
                    build_layer(glyph, &eval, layer_id, pm.label.clone(), master_type)?
                };
                if pm.is_sparse {
                    layer.location = Some(pm.design_loc.clone());
                }
                bf_glyph.layers.push(layer);
            }
        } else {
            for pm in &planned {
                if pm.is_sparse {
                    let participates = sparse_glyphs_by_loc
                        .get(&pm.base_key)
                        .is_some_and(|set| set.contains(gname));
                    if !participates {
                        continue;
                    }
                    let eval =
                        evaluate_glyph_with_options(&eval_doc, None, gname, &pm.user_loc, true)?;
                    let mut layer = build_layer(
                        glyph,
                        &eval,
                        format!("{}:{}", pm.id, gname),
                        pm.label.clone(),
                        babelfont::LayerType::AssociatedWithMaster(default_master_id.clone()),
                    )?;
                    layer.location = Some(pm.design_loc.clone());
                    bf_glyph.layers.push(layer);
                } else {
                    let eval =
                        evaluate_glyph_with_options(&eval_doc, None, gname, &pm.user_loc, true)?;
                    let layer = build_layer(
                        glyph,
                        &eval,
                        pm.id.clone(),
                        pm.label.clone(),
                        babelfont::LayerType::DefaultForMaster(pm.id.clone()),
                    )?;
                    bf_glyph.layers.push(layer);
                }
            }
        }

        font.glyphs.push(bf_glyph);
    }

    // 5. Named instances.
    if let Some(axes_doc) = active_axes {
        for (idx, inst) in axes_doc.instances.iter().enumerate() {
            let loc = inst.at.resolve(Some(axes_doc))?;
            let design_loc = user_to_design_location(Some(axes_doc), &loc)?;
            let mut bf_inst = babelfont::Instance {
                id: format!("instance-{idx}"),
                name: inst.name.as_str().into(),
                location: design_loc,
                ..babelfont::Instance::default()
            };
            if let Some(fam) = &inst.family_name {
                bf_inst.custom_names.family_name = fam.as_str().into();
            }
            font.instances.push(bf_inst);
        }
    }

    Ok(font)
}

/// Compile an already-constructed [`babelfont::Font`] directly to OpenType `.ttf` bytes in memory
/// via [`BabelfontIrSource`] and [`fontc::generate_font`].
pub fn compile_babelfont_direct(mut font: babelfont::Font) -> Result<Vec<u8>, String> {
    if font.masters.is_empty() || font.glyphs.is_empty() {
        return Err("the font needs at least one master and one glyph".to_owned());
    }
    let features = std::mem::take(&mut font.features);
    let exported_names: Vec<String> = font
        .glyphs
        .iter()
        .filter(|g| g.exported)
        .map(|g| g.name.to_string())
        .collect();
    RetainGlyphs::new(exported_names)
        .apply(&mut font)
        .map_err(|e| format!("RetainGlyphs: {e}"))?;
    font.features = features;
    font.source = None;
    font.features.include_paths.clear();

    let source = BabelfontIrSource::new(font, CompilationOptions::default());
    fontc::generate_font(Box::new(source), fontc::Options::default())
        .map_err(|e| format!("fontc compilation failed: {e}"))
}

/// Compile a [`lilufo::Document`] directly to OpenType variable `.ttf` bytes in memory
/// with zero temporary UFO files and zero subprocesses.
pub fn compile_lilufo_direct(doc: &Document, style_name: Option<&str>) -> Result<Vec<u8>, String> {
    let font = lilufo_to_babelfont(doc, style_name)?;
    compile_babelfont_direct(font)
}

fn inline_feature_includes(
    src: &str,
    features: &lilufo::model::FeaturesDocument,
    depth: usize,
) -> String {
    if depth >= 16 {
        return src.to_owned();
    }
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("include")
            && let Some(after_open) = rest.trim_start().strip_prefix('(')
            && let Some((raw_path, _)) = after_open.split_once(')')
        {
            let rel = raw_path.trim().trim_matches('"').trim_matches('\'');
            let resolved = rel
                .strip_prefix("generated/")
                .and_then(|k| features.generated.get(k))
                .or_else(|| features.generated.get(rel))
                .or_else(|| features.includes.get(rel));
            if let Some(included) = resolved {
                out.push_str(&inline_feature_includes(included, features, depth + 1));
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn convert_axis(ax: &Axis) -> Result<babelfont::Axis, String> {
    let tag_bytes: &[u8; 4] = ax
        .tag
        .as_bytes()
        .try_into()
        .map_err(|_| format!("axis tag {:?} must be 4 ASCII bytes", ax.tag))?;
    let mut bf_axis = babelfont::Axis::new(ax.name.clone(), babelfont::Tag::new(tag_bytes));
    bf_axis.min = Some(UserCoord::new(ax.min));
    bf_axis.default = Some(UserCoord::new(ax.default));
    bf_axis.max = Some(UserCoord::new(ax.max));
    bf_axis.hidden = ax.hidden;

    if !ax.map.is_empty() {
        let mut map: Vec<(f64, f64)> = ax.map.iter().map(|&[u, d]| (u, d)).collect();
        // Babelfont requires the default coordinate explicitly in the map.
        if !map.iter().any(|(u, _)| (*u - ax.default).abs() < 1e-6) {
            map.push((ax.default, ax.user_to_design(ax.default)));
            map.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        bf_axis.map = Some(
            map.into_iter()
                .map(|(u, d)| (UserCoord::new(u), DesignCoord::new(d)))
                .collect(),
        );
    }
    Ok(bf_axis)
}

fn user_to_design_location(
    axes: Option<&AxesDocument>,
    user_loc: &CoordMap,
) -> Result<DesignLocation, String> {
    let Some(axes_doc) = axes else {
        return Ok(DesignLocation::default());
    };
    axes_doc
        .axes
        .iter()
        .map(|ax| {
            let tag_bytes: &[u8; 4] = ax
                .tag
                .as_bytes()
                .try_into()
                .map_err(|_| format!("axis tag {:?} must be 4 ASCII bytes", ax.tag))?;
            let u = user_loc.get(&ax.tag).copied().unwrap_or(ax.default);
            let d = ax.user_to_design(u);
            Ok((babelfont::Tag::new(tag_bytes), DesignCoord::new(d)))
        })
        .collect()
}

fn apply_creation_date(font: &mut babelfont::Font, raw: Option<&str>) -> Result<(), String> {
    font.date = match raw {
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.len() == 19
                && trimmed.as_bytes()[4] == b'/'
                && trimmed.as_bytes()[7] == b'/'
                && trimmed.as_bytes()[10] == b' '
            {
                let iso = format!("{}Z", trimmed.replace('/', "-").replace(' ', "T"));
                iso.parse()
                    .map_err(|_| format!("invalid creation date {trimmed:?}"))?
            } else {
                trimmed
                    .parse()
                    .or_else(|_| UNDATED_SOURCE_CREATION_DATE.parse())
                    .map_err(|_| format!("invalid creation date {trimmed:?}"))?
            }
        }
        None => UNDATED_SOURCE_CREATION_DATE
            .parse()
            .map_err(|_| "invalid fallback creation date".to_owned())?,
    };
    Ok(())
}

fn apply_font_metadata(
    font: &mut babelfont::Font,
    doc: &Document,
    style: &StyleInfo,
) -> Result<(), String> {
    font.names.family_name = doc.font.family_name.primary().into();
    font.names.preferred_subfamily_name = style.name.as_str().into();
    font.names.typographic_subfamily = style.name.as_str().into();

    if let Some(copy) = &doc.font.license.copyright {
        font.names.copyright = copy.as_str().into();
    }
    if let Some(text) = &doc.font.license.text {
        font.names.license = text.as_str().into();
    } else if doc.font.license.spdx == "OFL-1.1" {
        font.names.license = "This Font Software is licensed under the SIL Open Font License, Version 1.1. This license is available with a FAQ at: https://scripts.sil.org/OFL".into();
    }
    if let Some(url) = &doc.font.license.url {
        font.names.license_url = url.as_str().into();
    } else if doc.font.license.spdx == "OFL-1.1" {
        font.names.license_url = "https://scripts.sil.org/OFL".into();
    }
    if let Some(names) = &doc.font.names {
        if let Some(v) = &names.designer {
            font.names.designer = v.as_str().into();
        }
        if let Some(v) = &names.designer_url {
            font.names.designer_url = v.as_str().into();
        }
        if let Some(v) = &names.manufacturer {
            font.names.manufacturer = v.as_str().into();
        }
        if let Some(v) = &names.manufacturer_url {
            font.names.manufacturer_url = v.as_str().into();
        }
        if let Some(v) = &names.description {
            font.names.description = v.as_str().into();
        }
        if let Some(v) = &names.sample_text {
            font.names.sample_text = v.as_str().into();
        }
        if let Some(v) = &names.trademark {
            font.names.trademark = v.as_str().into();
        }
    }

    let mut sel_bits: u16 = 0;
    for &bit in &style.os2_selection {
        if bit < 16 {
            sel_bits |= 1 << bit;
        }
    }
    if style.vertical_metrics.use_typo_metrics {
        sel_bits |= 1 << 7;
    }
    if sel_bits != 0 {
        font.custom_ot_values.os2_fs_selection = Some(sel_bits);
    }
    if let Some(fs_type) = style.os2_fs_type {
        font.custom_ot_values.os2_fs_type = Some(fs_type);
    }
    font.custom_ot_values.os2_us_weight_class = Some(style.os2_weight_class.unwrap_or(400));
    font.custom_ot_values.os2_us_width_class = Some(style.os2_width_class.unwrap_or(5));
    if let Some(vendor) = doc
        .font
        .vendor_id
        .as_deref()
        .filter(|v| !v.trim().is_empty())
    {
        font.custom_ot_values.os2_vendor_id = Some(
            vendor
                .parse()
                .map_err(|e| format!("invalid vendor ID {vendor:?}: {e}"))?,
        );
    }
    Ok(())
}

fn apply_master_metrics(
    master: &mut babelfont::Master,
    active_axes: Option<&AxesDocument>,
    style: &StyleInfo,
    user_loc: &CoordMap,
) -> Result<(), String> {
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

    master
        .metrics
        .insert(babelfont::MetricType::Ascender, i32::from(asc));
    master
        .metrics
        .insert(babelfont::MetricType::Descender, i32::from(desc));
    master.metrics.insert(
        babelfont::MetricType::TypoAscender,
        i32::from(vm.typo_ascender),
    );
    master.metrics.insert(
        babelfont::MetricType::TypoDescender,
        i32::from(vm.typo_descender),
    );
    master.metrics.insert(
        babelfont::MetricType::TypoLineGap,
        i32::from(vm.typo_line_gap),
    );
    master
        .metrics
        .insert(babelfont::MetricType::WinAscent, i32::from(vm.win_ascent));
    master
        .metrics
        .insert(babelfont::MetricType::WinDescent, i32::from(vm.win_descent));
    master.metrics.insert(
        babelfont::MetricType::HheaAscender,
        i32::from(vm.hhea_ascender),
    );
    master.metrics.insert(
        babelfont::MetricType::HheaDescender,
        i32::from(vm.hhea_descender),
    );
    master.metrics.insert(
        babelfont::MetricType::HheaLineGap,
        i32::from(vm.hhea_line_gap),
    );
    master.metrics.insert(
        babelfont::MetricType::ItalicAngle,
        style.italic_angle.round() as i32,
    );

    if let Some(cap) = interp_i16(style.cap_height, |m| m.cap_height) {
        master
            .metrics
            .insert(babelfont::MetricType::CapHeight, i32::from(cap));
    }
    if let Some(xh) = interp_i16(style.x_height, |m| m.x_height) {
        master
            .metrics
            .insert(babelfont::MetricType::XHeight, i32::from(xh));
    }
    if let Some(up) = interp_i16(style.underline_position, |m| m.underline_position) {
        master
            .metrics
            .insert(babelfont::MetricType::UnderlinePosition, i32::from(up));
    }
    if let Some(ut) = interp_i16(style.underline_thickness, |m| m.underline_thickness) {
        master
            .metrics
            .insert(babelfont::MetricType::UnderlineThickness, i32::from(ut));
    }
    if let Some(sp) = interp_i16(style.strikeout_position, |m| m.strikeout_position) {
        master
            .metrics
            .insert(babelfont::MetricType::StrikeoutPosition, i32::from(sp));
    }
    if let Some(ss) = interp_i16(style.strikeout_size, |m| m.strikeout_size) {
        master
            .metrics
            .insert(babelfont::MetricType::StrikeoutSize, i32::from(ss));
    }
    if let Some(co) = interp_i16(style.caret_offset, |m| m.caret_offset) {
        master
            .metrics
            .insert(babelfont::MetricType::HheaCaretOffset, i32::from(co));
    }
    Ok(())
}

fn apply_kern_groups(font: &mut babelfont::Font, kerning: &KerningTable) {
    font.first_kern_groups.clear();
    font.second_kern_groups.clear();
    for (g, members) in &kerning.groups_first {
        let key = if g.starts_with("public.kern1.") {
            g.clone()
        } else {
            format!("public.kern1.{}", g.trim_start_matches('@'))
        };
        font.first_kern_groups.insert(
            key.into(),
            members.iter().map(|m| m.as_str().into()).collect(),
        );
    }
    for (g, members) in &kerning.groups_second {
        let key = if g.starts_with("public.kern2.") {
            g.clone()
        } else {
            format!("public.kern2.{}", g.trim_start_matches('@'))
        };
        font.second_kern_groups.insert(
            key.into(),
            members.iter().map(|m| m.as_str().into()).collect(),
        );
    }
}

fn apply_master_kerning(
    master: &mut babelfont::Master,
    pairs: &BTreeMap<(String, String), f64>,
) -> Result<(), String> {
    for ((first, second), &val) in pairs {
        if !val.is_finite() {
            return Err(format!("non-finite kerning value for ({first}, {second})"));
        }
        let rounded = val.round();
        if rounded < f64::from(i16::MIN) || rounded > f64::from(i16::MAX) {
            return Err(format!(
                "kerning value {rounded} out of i16 range for ({first}, {second})"
            ));
        }
        let left = normalize_babelfont_kern_key(first, 1);
        let right = normalize_babelfont_kern_key(second, 2);
        master
            .kerning
            .insert((left.into(), right.into()), rounded as i16);
    }
    Ok(())
}

fn normalize_babelfont_kern_key(raw: &str, side: u8) -> String {
    if let Some(stripped) = raw.strip_prefix('@') {
        if stripped.starts_with("public.kern") {
            format!("@{stripped}")
        } else {
            format!("@public.kern{side}.{stripped}")
        }
    } else {
        raw.to_owned()
    }
}

fn convert_glyph_category(glyph: &Glyph) -> babelfont::GlyphCategory {
    match glyph.opentype_category.as_deref() {
        Some("base") => babelfont::GlyphCategory::Base,
        Some("mark") => babelfont::GlyphCategory::Mark,
        Some("ligature") => babelfont::GlyphCategory::Ligature,
        Some(other) => babelfont::GlyphCategory::Custom(other.to_owned()),
        None => {
            if glyph.origin.anchors.keys().any(|a| a.starts_with('_')) {
                babelfont::GlyphCategory::Mark
            } else {
                babelfont::GlyphCategory::Base
            }
        }
    }
}

fn build_layer(
    glyph: &Glyph,
    eval: &EvaluatedGlyph,
    id: String,
    name: String,
    master: babelfont::LayerType,
) -> Result<babelfont::Layer, String> {
    build_layer_from_contours(
        &glyph.origin.contours,
        &eval.contour_rows,
        eval,
        id,
        name,
        master,
    )
}

fn build_layer_from_contours(
    contours: &[Contour],
    contour_rows: &ContourRows,
    eval: &EvaluatedGlyph,
    id: String,
    name: String,
    master: babelfont::LayerType,
) -> Result<babelfont::Layer, String> {
    let mut layer = babelfont::Layer {
        id: Some(id),
        name: Some(name),
        master,
        ..babelfont::Layer::new(eval.width as f32)
    };

    for (aname, &[x, y]) in &eval.anchors {
        layer.anchors.push(babelfont::Anchor {
            x,
            y,
            name: aname.clone(),
            ..babelfont::Anchor::default()
        });
    }

    for comp in &eval.components {
        layer
            .shapes
            .push(babelfont::Shape::Component(convert_component(comp)));
    }

    for contour in contours {
        if contour.role == ContourRole::Open || contour.winding == Winding::Open {
            continue;
        }
        if let Some(rows) = contour_rows.get(&contour.id)
            && let Some(path) = convert_contour(contour, rows)?
        {
            layer.shapes.push(babelfont::Shape::Path(path));
        }
    }

    Ok(layer)
}

fn convert_component(comp: &VarcComponent) -> babelfont::Component {
    let m = comp.to_affine();
    let affine = kurbo::Affine::new(m);
    babelfont::Component {
        reference: comp.base.as_str().into(),
        transform: affine.into(),
        location: Default::default(),
        format_specific: babelfont::FormatSpecific::default(),
    }
}

fn convert_contour(
    contour: &Contour,
    rows: &BTreeMap<String, Vec<[f64; 2]>>,
) -> Result<Option<babelfont::Path>, String> {
    if contour.segments.is_empty() {
        return Ok(None);
    }
    let close_type = match contour.segments.last() {
        Some(Segment::Close) => babelfont::NodeType::Line,
        Some(Segment::CloseCubic { .. }) => babelfont::NodeType::Curve,
        Some(Segment::CloseQuad { .. }) => babelfont::NodeType::QCurve,
        Some(Segment::QuadRing { .. }) => babelfont::NodeType::OffCurve,
        _ => babelfont::NodeType::Move,
    };
    let closed = close_type != babelfont::NodeType::Move;
    let mut nodes: Vec<babelfont::Node> = Vec::new();

    for seg in &contour.segments {
        let smooth = seg
            .attrs()
            .and_then(|a| a.smooth)
            .is_some_and(|s| matches!(s, SmoothKind::G1 | SmoothKind::G2));

        match seg {
            Segment::Move { id, .. } => {
                let p = rows
                    .get(id)
                    .and_then(|pts| pts.first())
                    .ok_or_else(|| format!("missing evaluated coords for {}.{}", contour.id, id))?;
                nodes.push(babelfont::Node {
                    x: p[0],
                    y: p[1],
                    nodetype: close_type,
                    smooth,
                    ..babelfont::Node::default()
                });
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let p = rows
                    .get(id)
                    .and_then(|pts| pts.first())
                    .ok_or_else(|| format!("missing evaluated coords for {}.{}", contour.id, id))?;
                nodes.push(babelfont::Node {
                    x: p[0],
                    y: p[1],
                    nodetype: babelfont::NodeType::Line,
                    smooth,
                    ..babelfont::Node::default()
                });
            }
            Segment::Cubic { id, .. } => {
                let pts = rows
                    .get(id)
                    .ok_or_else(|| format!("missing evaluated coords for {}.{}", contour.id, id))?;
                if pts.len() != 3 {
                    return Err(format!(
                        "expected 3 points for cubic {}.{}, got {}",
                        contour.id,
                        id,
                        pts.len()
                    ));
                }
                nodes.push(babelfont::Node {
                    x: pts[0][0],
                    y: pts[0][1],
                    nodetype: babelfont::NodeType::OffCurve,
                    smooth: false,
                    ..babelfont::Node::default()
                });
                nodes.push(babelfont::Node {
                    x: pts[1][0],
                    y: pts[1][1],
                    nodetype: babelfont::NodeType::OffCurve,
                    smooth: false,
                    ..babelfont::Node::default()
                });
                nodes.push(babelfont::Node {
                    x: pts[2][0],
                    y: pts[2][1],
                    nodetype: babelfont::NodeType::Curve,
                    smooth,
                    ..babelfont::Node::default()
                });
            }
            Segment::Quad { id, .. } => {
                let pts = rows
                    .get(id)
                    .ok_or_else(|| format!("missing evaluated coords for {}.{}", contour.id, id))?;
                if pts.is_empty() {
                    return Err(format!("empty quad segment {}.{}", contour.id, id));
                }
                for c in &pts[..pts.len() - 1] {
                    nodes.push(babelfont::Node {
                        x: c[0],
                        y: c[1],
                        nodetype: babelfont::NodeType::OffCurve,
                        smooth: false,
                        ..babelfont::Node::default()
                    });
                }
                let end = pts[pts.len() - 1];
                nodes.push(babelfont::Node {
                    x: end[0],
                    y: end[1],
                    nodetype: babelfont::NodeType::QCurve,
                    smooth,
                    ..babelfont::Node::default()
                });
            }
            Segment::Close => {}
            Segment::CloseCubic { .. } | Segment::CloseQuad { .. } => {
                if let Some(pts) = rows.get("Z") {
                    for c in pts {
                        nodes.push(babelfont::Node {
                            x: c[0],
                            y: c[1],
                            nodetype: babelfont::NodeType::OffCurve,
                            smooth: false,
                            ..babelfont::Node::default()
                        });
                    }
                }
            }
            Segment::QuadRing { id, .. } => {
                let pts = rows
                    .get(id)
                    .ok_or_else(|| format!("missing evaluated coords for {}.{}", contour.id, id))?;
                for c in pts {
                    nodes.push(babelfont::Node {
                        x: c[0],
                        y: c[1],
                        nodetype: babelfont::NodeType::OffCurve,
                        smooth: false,
                        ..babelfont::Node::default()
                    });
                }
            }
        }
    }

    if nodes.is_empty() {
        return Ok(None);
    }

    Ok(Some(babelfont::Path {
        nodes,
        closed,
        ..babelfont::Path::default()
    }))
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

fn is_sparse_sample(
    sample: &Sample,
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

fn unique_label(raw: &str, idx: usize, used: &mut BTreeSet<String>) -> String {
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

fn collect_target_positions(
    contours: &[Contour],
    eval: &EvaluatedGlyph,
) -> BTreeMap<String, [f64; 2]> {
    let mut map = BTreeMap::new();
    map.insert("metric:width".to_owned(), [eval.width, 0.0]);
    if let Some(va) = eval.v_advance {
        map.insert("metric:v_advance".to_owned(), [va, 0.0]);
    }
    for (aname, &pos) in &eval.anchors {
        map.insert(format!("anchor:{aname}"), pos);
    }
    for comp in &eval.components {
        map.insert(format!("component:{}", comp.id), comp.translate);
    }
    for contour in contours {
        let Some(rows) = eval.contour_rows.get(&contour.id) else {
            continue;
        };
        for seg in &contour.segments {
            if let Some((nid, _)) = seg.on_curve()
                && let Some(pts) = rows.get(nid)
                && let Some(&last) = pts.last()
            {
                map.insert(format!("{}.{nid}", contour.id), last);
            }
        }
    }
    map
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

fn estimate_trajectory_segments(
    eval_doc: &Document,
    axes: Option<&AxesDocument>,
    gname: &str,
    glyph: &Glyph,
    traj: &Trajectory,
    max_err: f64,
) -> Result<usize, String> {
    let l0 = traj.span[0].resolve(axes)?;
    let l1 = traj.span[1].resolve(axes)?;
    let e0 = evaluate_glyph_with_options(eval_doc, None, gname, &l0, false)?;
    let e1 = evaluate_glyph_with_options(eval_doc, None, gname, &l1, false)?;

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

#[allow(clippy::too_many_arguments)]
fn estimate_pass_through_segments(
    eval_doc: &Document,
    axes: Option<&AxesDocument>,
    gname: &str,
    glyph: &Glyph,
    default_loc: &CoordMap,
    axis_tag: &str,
    u0: f64,
    u1: f64,
    max_err: f64,
) -> Result<usize, String> {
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
        let e0 = evaluate_glyph_with_options(eval_doc, None, gname, &loc0, true)?;
        let e1 = evaluate_glyph_with_options(eval_doc, None, gname, &loc1, true)?;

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
            let et = evaluate_glyph_with_options(eval_doc, None, gname, &loc_t, true)?;

            let lin_w = e0.width + t * (e1.width - e0.width);
            max_dev = max_dev.max((et.width - lin_w).abs());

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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kurbo::Shape as _;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::raw::TableProvider as _;
    use skrifa::{FontRef, MetadataProvider as _, Tag};

    use super::*;

    fn examples_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
    }

    fn assert_valid_variable_ttf<'a>(bytes: &'a [u8], label: &str) -> FontRef<'a> {
        let font = FontRef::new(bytes).unwrap_or_else(|e| panic!("{label}: invalid TTF: {e}"));
        assert!(font.fvar().is_ok(), "{label}: missing fvar table");
        assert!(font.gvar().is_ok(), "{label}: missing gvar table");
        assert!(font.glyf().is_ok(), "{label}: missing glyf table");
        assert!(font.cmap().is_ok(), "{label}: missing cmap table");
        assert!(font.hmtx().is_ok(), "{label}: missing hmtx table");
        assert!(font.hvar().is_ok(), "{label}: missing HVAR table");
        font
    }

    #[derive(Default)]
    struct BezPen(kurbo::BezPath);

    impl OutlinePen for BezPen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to((f64::from(x), f64::from(y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to((f64::from(x), f64::from(y)));
        }
        fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
            self.0.quad_to(
                (f64::from(cx0), f64::from(cy0)),
                (f64::from(x), f64::from(y)),
            );
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            self.0.curve_to(
                (f64::from(cx0), f64::from(cy0)),
                (f64::from(cx1), f64::from(cy1)),
                (f64::from(x), f64::from(y)),
            );
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }

    #[test]
    fn compile_all_four_examples_directly() {
        let examples = [
            "01-hoi-kinetic.lilufo.json",
            "02-dormant-rescue.lilufo",
            "03-enormous-revival.lilufo",
            "04-neogrotesk-a.lilufo",
        ];

        for rel in examples {
            let path = examples_dir().join(rel);
            let doc = lilufo::load_path(&path).unwrap_or_else(|e| panic!("load {rel}: {e}"));
            let bytes =
                compile_lilufo_direct(&doc, None).unwrap_or_else(|e| panic!("compile {rel}: {e}"));
            let font = assert_valid_variable_ttf(&bytes, rel);
            assert!(
                !font.axes().is_empty(),
                "{rel}: expected at least one variation axis"
            );
            assert!(
                font.maxp().expect("maxp").num_glyphs() >= 2,
                "{rel}: expected compiled glyphs"
            );
        }
    }

    #[test]
    fn neogrotesk_a_hoi_midpoint_matches_evaluate_glyph() {
        let path = examples_dir().join("04-neogrotesk-a.lilufo");
        let doc = lilufo::load_path(&path).expect("load 04-neogrotesk-a");
        let bytes = compile_lilufo_direct(&doc, None).expect("compile 04-neogrotesk-a");
        let font = assert_valid_variable_ttf(&bytes, "04-neogrotesk-a");

        // Evaluate 'a' at HOI midpoint wght=650, opsz=14 via lilufo::evaluate_glyph.
        let at = BTreeMap::from([("wght".to_owned(), 650.0), ("opsz".to_owned(), 14.0)]);
        let eval = lilufo::evaluate_glyph(&doc, None, "a", &at).expect("evaluate_glyph a");

        // Locate 'a' (U+0061) in the compiled variable TTF and draw at (wght=650, opsz=14).
        let gid = font
            .charmap()
            .map(0x0061_u32)
            .expect("U+0061 ('a') mapped in cmap");
        let location = font.axes().location([
            (Tag::new(b"wght"), 650.0_f32),
            (Tag::new(b"opsz"), 14.0_f32),
        ]);
        let loc_ref = LocationRef::new(location.coords());

        let metrics = font.glyph_metrics(Size::unscaled(), loc_ref);
        let compiled_width = f64::from(metrics.advance_width(gid).expect("advance width"));
        assert!(
            (compiled_width - eval.width).abs() <= 1.5,
            "advance width mismatch at wght=650, opsz=14: compiled={compiled_width}, evaluated={}",
            eval.width
        );

        let mut pen = BezPen::default();
        font.outline_glyphs()
            .get(gid)
            .expect("outline for 'a'")
            .draw(DrawSettings::unhinted(Size::unscaled(), loc_ref), &mut pen)
            .expect("draw 'a'");
        let compiled_bbox = pen.0.bounding_box();

        let mut eval_path = kurbo::BezPath::new();
        for c in &eval.contours {
            for el in c.path.elements() {
                eval_path.push(*el);
            }
        }
        let eval_bbox = eval_path.bounding_box();

        // Tolerance accounts for integer TrueType grid quantization + cubic-to-quad conversion + HOI max_err=0.5.
        for (axis_name, got, want) in [
            ("x0", compiled_bbox.x0, eval_bbox.x0),
            ("y0", compiled_bbox.y0, eval_bbox.y0),
            ("x1", compiled_bbox.x1, eval_bbox.x1),
            ("y1", compiled_bbox.y1, eval_bbox.y1),
        ] {
            assert!(
                (got - want).abs() <= 3.0,
                "bbox {axis_name} mismatch at wght=650, opsz=14: compiled={got:.2}, evaluated={want:.2}"
            );
        }
    }

    #[test]
    fn compile_stroked_open_centerline_font_to_valid_ttf() {
        let raw = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Stroked Icons",
    "upm": 1024,
    "sharding": "per_glyph",
    "version": [1, 0],
    "license": {"spdx": "Apache-2.0"}
  },
  "axes": {
    "axes": [
      {"tag": "opsz", "name": "Optical Size", "min": 12, "default": 16, "max": 24}
    ]
  },
  "style": {
    "name": "Regular",
    "vertical_metrics": {
      "typo_ascender": 768,
      "typo_descender": -256,
      "typo_line_gap": 0,
      "win_ascent": 768,
      "win_descent": 256,
      "hhea_ascender": 768,
      "hhea_descender": -256,
      "hhea_line_gap": 0
    },
    "ascender": 768,
    "descender": -256,
    "cap_height": 768,
    "x_height": 576,
    "default_stroke": {
      "width": 72,
      "cap": "round",
      "join": "round"
    },
    "stroke_samples": [
      {"at": {"opsz": 12}, "width": 84},
      {"at": {"opsz": 24}, "width": 56}
    ]
  },
  "glyphs": {
    ".notdef": {
      "origin": {
        "at": {},
        "width": 768,
        "contours": [
          {
            "id": "box",
            "role": "outer",
            "winding": "ccw",
            "segments": [
              ["M", "n0", [64, 64]],
              ["L", "n1", [704, 64]],
              ["L", "n2", [704, 704]],
              ["L", "n3", [64, 704]],
              ["Z"]
            ]
          }
        ]
      }
    },
    "plus": {
      "unicodes": ["U+E001"],
      "origin": {
        "at": {},
        "width": 768,
        "contours": [
          {
            "id": "v",
            "role": "open",
            "winding": "open",
            "stroke": {"inherit": true},
            "segments": [["M", "m0", [384, 144]], ["L", "l1", [384, 624]]]
          },
          {
            "id": "h",
            "role": "open",
            "winding": "open",
            "stroke": {"inherit": true},
            "segments": [["M", "m0", [144, 384]], ["L", "l1", [624, 384]]]
          }
        ]
      }
    },
    "dash": {
      "unicodes": ["U+E002"],
      "origin": {
        "at": {},
        "width": 768,
        "contours": [
          {
            "id": "bar",
            "role": "open",
            "winding": "open",
            "stroke": {"inherit": true},
            "segments": [["M", "m0", [144, 384]], ["L", "l1", [624, 384]]]
          }
        ]
      }
    }
  }
}"#;
        let doc: Document = serde_json::from_str(raw).expect("parse stroked doc");
        let bytes = compile_lilufo_direct(&doc, None).expect("compile stroked lilufo");
        let font = assert_valid_variable_ttf(&bytes, "stroked-icons");

        for (cp, label) in [(0xE001_u32, "plus"), (0xE002_u32, "dash")] {
            let gid = font
                .charmap()
                .map(cp)
                .unwrap_or_else(|| panic!("{label} mapped in cmap"));
            let mut pen = BezPen::default();
            font.outline_glyphs()
                .get(gid)
                .expect("outline glyph")
                .draw(
                    DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                    &mut pen,
                )
                .expect("draw stroked glyph");
            assert!(
                !pen.0.elements().is_empty(),
                "{label}: expected non-empty compiled glyf outline"
            );
            let bbox = pen.0.bounding_box();
            // Centerline spans [144, 624] + 36u round cap radius on each side => [108, 660].
            assert!(
                (bbox.x0 - 108.0).abs() <= 4.0 && (bbox.x1 - 660.0).abs() <= 4.0,
                "{label}: unexpected default bbox {bbox:?}"
            );
        }
    }
}
