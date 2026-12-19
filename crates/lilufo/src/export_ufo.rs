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
    TrajectoryCurve, TrajectoryFrame, chord_to_world, circular_arc_to_cubic,
    curvature_bound_samples, quad_to_cubic_controls,
};
use crate::model::{
    AxesDocument, Contour, CoordMap, Document, Glyph, KerningTable, Segment, SmoothKind, StyleInfo,
    VarcComponent,
};

/// Summary returned after exporting a `lilufo` document to DesignSpace + UFO.
#[derive(Clone, Debug)]
pub struct ExportReport {
    pub designspace_path: PathBuf,
    pub master_count: usize,
    pub hoi_peak_count: usize,
    pub glyph_count: usize,
}

/// Export a `lilufo` document (or one named style) into a complete DesignSpace 5 + UFO 3 tree.
pub fn export_designspace(
    doc: &Document,
    style_name: Option<&str>,
    out_dir: &Path,
) -> Result<ExportReport, String> {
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
    let mut master_locs: Vec<(String, CoordMap)> = Vec::new();
    let mut seen_keys: BTreeSet<Vec<(String, i64)>> = BTreeSet::new();

    let mut push_loc = |label: String, loc: CoordMap| -> bool {
        let filled = fill_defaults(axes, &loc);
        let key = coord_key(&filled);
        if seen_keys.insert(key) {
            master_locs.push((label, filled));
            true
        } else {
            false
        }
    };

    push_loc("Default".to_owned(), default_loc.clone());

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
            push_loc(sample.id.clone(), loc);
        }
    }

    // Automatically add missing orthogonal axis-default supports (e.g., normal-width Bold/Black).
    let brackets = missing_orthogonal_brackets(axes, &default_loc, &full_sample_locs);
    for (idx, (u_loc, _, _, _)) in brackets.into_iter().enumerate() {
        push_loc(format!("AutoSupport{idx}"), u_loc);
    }

    // Analytically add HOI intermediate peak locations for every active trajectory span.
    let max_err = doc
        .font
        .compile_policy
        .as_ref()
        .and_then(|p| p.hoi_max_error_units)
        .unwrap_or(0.5);
    let mut hoi_peak_count = 0usize;

    // Group trajectories by `(axis, a0, a1, support_key)` and find worst-case required segments.
    let mut span_segments: BTreeMap<(String, i64, i64), (f64, f64, usize)> = BTreeMap::new();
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
            let segs = estimate_trajectory_segments(doc, resolved_style_key, glyph, traj, max_err)?;
            let key = (
                traj.axis.clone(),
                (a0 * 1000.0).round() as i64,
                (a1 * 1000.0).round() as i64,
            );
            let entry = span_segments.entry(key).or_insert((a0, a1, 2));
            entry.2 = entry.2.max(segs).clamp(2, 8);
        }
    }

    // Emit intermediate HOI masters along each trajectory span at every orthogonal full-master slice.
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
                let mut peak = slice.clone();
                peak.insert(axis_tag.clone(), (u_val * 100.0).round() / 100.0);
                if push_loc(format!("HOI_{axis_tag}_{k}of{seg_count}"), peak) {
                    hoi_peak_count += 1;
                }
            }
        }
    }

    // 2. Determine glyph export order and production name mapping.
    let glyph_order = resolve_glyph_order(doc, glyphs);
    let mut ps_names: BTreeMap<String, String> = BTreeMap::new();
    let mut skip_export: Vec<String> = Vec::new();
    for gname in &glyph_order {
        if let Some(g) = glyphs.get(gname) {
            if let Some(pname) = &g.production_name {
                ps_names.insert(gname.clone(), pname.clone());
            }
            if !g.export {
                skip_export.push(gname.clone());
            }
        }
    }

    // Combine directional LTR kerning groups & tables for UFO export.
    let merged_kerning = merge_ltr_kerning(kerning_map);

    // 3. Emit each master UFO directory.
    let family_name = doc.font.family_name.primary();
    let family_slug = sanitize_filename(family_name);
    let mut ds_sources: Vec<(String, String, CoordMap)> = Vec::new();

    for (idx, (label, user_loc)) in master_locs.iter().enumerate() {
        let style_label = if idx == 0 {
            style_info.name.clone()
        } else {
            format!("{}_{idx}", sanitize_filename(label))
        };
        let ufo_filename = format!("{family_slug}-{style_label}.ufo");
        let ufo_dir = out_dir.join(&ufo_filename);
        write_master_ufo(
            doc,
            resolved_style_key,
            style_info,
            &style_label,
            user_loc,
            &glyph_order,
            glyphs,
            &ps_names,
            &skip_export,
            &merged_kerning,
            &ufo_dir,
        )?;
        ds_sources.push((style_label, ufo_filename, user_loc.clone()));
    }

    // 4. Write DesignSpace 5 XML.
    let ds_path = out_dir.join(format!("{family_slug}.designspace"));
    let ds_xml = render_designspace(doc, family_name, &ds_sources, &ps_names)?;
    fs::write(&ds_path, ds_xml).map_err(|e| format!("writing {}: {e}", ds_path.display()))?;

    Ok(ExportReport {
        designspace_path: ds_path,
        master_count: master_locs.len(),
        hoi_peak_count,
        glyph_count: glyph_order.len(),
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
        TrajectoryCurve::CircularArc { center, direction } => {
            let cw = direction == "cw";
            for (target, &p0) in &p0_map {
                if let Some(&p1) = p1_map.get(target) {
                    let (c1, c2, _) = circular_arc_to_cubic(p0, p1, *center, cw);
                    let (_, n) = curvature_bound_samples(p0, c1, c2, p1, &traj.timing, max_err);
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
    style_key: &str,
    style_info: &StyleInfo,
    style_label: &str,
    user_loc: &CoordMap,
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

    // fontinfo.plist
    fs::write(
        ufo_dir.join("fontinfo.plist"),
        render_fontinfo_plist(doc, style_info, style_label),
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

    // features.fea
    if let Some(fea) = doc.features.as_ref().and_then(|f| f.main_fea.as_deref()) {
        fs::write(ufo_dir.join("features.fea"), fea).map_err(|e| e.to_string())?;
    }

    // glyphs/*.glif + glyphs/contents.plist
    let mut used_filenames: BTreeSet<String> = BTreeSet::new();
    let mut contents: BTreeMap<String, String> = BTreeMap::new();

    for gname in glyph_order {
        let Some(glyph) = glyphs.get(gname) else {
            continue;
        };
        let eval = evaluate_glyph(doc, Some(style_key), gname, user_loc)?;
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

fn render_designspace(
    doc: &Document,
    family_name: &str,
    sources: &[(String, String, CoordMap)],
    ps_names: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n");
    out.push_str("<designspace format=\"5.0\">\n");

    let axes_doc = doc.axes.as_ref();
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

fn render_fontinfo_plist(doc: &Document, style: &StyleInfo, style_label: &str) -> String {
    let vm = &style.vertical_metrics;
    let asc = style.ascender.unwrap_or(vm.typo_ascender);
    let desc = style.descender.unwrap_or(vm.typo_descender);
    let mut out = String::new();
    out.push_str("<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n  <dict>\n");
    push_plist_int(&mut out, "ascender", i64::from(asc));
    if let Some(cap) = style.cap_height {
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
    if vm.use_typo_metrics {
        out.push_str("    <key>openTypeOS2Selection</key>\n    <array>\n      <integer>7</integer>\n    </array>\n");
    }
    out.push_str("    <key>openTypeOS2Type</key>\n    <array/>\n");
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
    push_plist_int(&mut out, "openTypeOS2WeightClass", 400);
    push_plist_int(&mut out, "openTypeOS2WidthClass", 5);
    push_plist_int(&mut out, "openTypeOS2WinAscent", i64::from(vm.win_ascent));
    push_plist_int(&mut out, "openTypeOS2WinDescent", i64::from(vm.win_descent));
    if let Some(up) = style.underline_position {
        push_plist_int(&mut out, "postscriptUnderlinePosition", i64::from(up));
    }
    if let Some(ut) = style.underline_thickness {
        push_plist_int(&mut out, "postscriptUnderlineThickness", i64::from(ut));
    }
    push_plist_str(&mut out, "styleName", style_label);
    push_plist_int(&mut out, "unitsPerEm", i64::from(doc.font.upm));
    push_plist_int(&mut out, "versionMajor", i64::from(doc.font.version[0]));
    push_plist_int(&mut out, "versionMinor", i64::from(doc.font.version[1]));
    if let Some(xh) = style.x_height {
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

    out.push_str("    <contour>\n");
    for seg in &contour.segments {
        let smooth_attr = seg
            .attrs()
            .and_then(|a| a.smooth)
            .is_some_and(|s| matches!(s, SmoothKind::G1 | SmoothKind::G2));
        let smooth = if smooth_attr { " smooth=\"yes\"" } else { "" };

        match seg {
            Segment::Move { id, .. } => {
                let p = rows[id][0];
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"{close_type}\"{smooth}/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1])
                ));
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let p = rows[id][0];
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"line\"{smooth}/>\n",
                    fmt_num(p[0]),
                    fmt_num(p[1])
                ));
            }
            Segment::Cubic { id, .. } => {
                let pts = &rows[id];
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
                    "      <point x=\"{}\" y=\"{}\" type=\"curve\"{smooth}/>\n",
                    fmt_num(pts[2][0]),
                    fmt_num(pts[2][1])
                ));
            }
            Segment::Quad { id, .. } => {
                let pts = &rows[id];
                for c in &pts[..pts.len() - 1] {
                    out.push_str(&format!(
                        "      <point x=\"{}\" y=\"{}\"/>\n",
                        fmt_num(c[0]),
                        fmt_num(c[1])
                    ));
                }
                let end = pts[pts.len() - 1];
                out.push_str(&format!(
                    "      <point x=\"{}\" y=\"{}\" type=\"qcurve\"{smooth}/>\n",
                    fmt_num(end[0]),
                    fmt_num(end[1])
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
