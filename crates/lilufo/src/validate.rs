//! Structural, compatibility-by-construction, dyadic-grid, tangent-lock, HOI, and specimen validation.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Serialize;

use crate::model::{
    AxesDocument, Contour, Document, FORMAT_NAME, FORMAT_VERSION, Glyph, GridMembership, GridSpec,
    KerningTable, OriginSample, Sample, Segment, StatTable, TangentAxis, TangentConstraint,
    Trajectory, TrajectoryCurve,
};

/// Severity of a validation diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
}

/// One structured diagnostic pinpointing exact `(style, glyph, target)` addresses for CLI and AI agents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

/// Dyadic / grid compliance statistics across a document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GridStats {
    pub structure_points: usize,
    pub optical_points: usize,
    pub off_grid_points: usize,
}

/// Full validation result returned by [`validate`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct ValidationReport {
    pub ok: bool,
    pub glyph_count: usize,
    pub sample_count: usize,
    pub trajectory_count: usize,
    pub specimen_evidence_count: usize,
    pub grid_stats: GridStats,
    pub diagnostics: Vec<Diagnostic>,
}

impl ValidationReport {
    fn error(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            code,
            path: path.into(),
            message: message.into(),
        });
    }

    fn warn(&mut self, code: &'static str, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            code,
            path: path.into(),
            message: message.into(),
        });
    }
}

/// Validate a `Document` against the `lilufo` v0.1 specification.
pub fn validate(doc: &Document) -> ValidationReport {
    let mut report = ValidationReport::default();

    if doc.font.format != FORMAT_NAME {
        report.error(
            "invalid_format",
            "font.format",
            format!("expected {:?}, got {:?}", FORMAT_NAME, doc.font.format),
        );
    }
    if doc.font.format_version != FORMAT_VERSION {
        report.error(
            "unsupported_version",
            "font.format_version",
            format!(
                "expected {:?}, got {:?}",
                FORMAT_VERSION, doc.font.format_version
            ),
        );
    }
    if doc.font.upm == 0 {
        report.error("invalid_upm", "font.upm", "UPM must be greater than 0");
    }
    if doc.font.license.spdx.trim().is_empty() {
        report.error(
            "missing_license",
            "font.license.spdx",
            "SPDX license identifier is required",
        );
    }

    if let Some(axes) = &doc.axes {
        validate_axes_doc("axes", axes, &mut report);
    }

    if let Some(stat) = &doc.font.stat {
        validate_stat_table(stat, &mut report);
    }

    if let Some(specimens) = &doc.specimens {
        for (sheet_id, sheet) in &specimens.sheets {
            if !doc.font.assets.contains_key(&sheet.asset) {
                report.error(
                    "missing_specimen_asset",
                    format!("specimens.{sheet_id}"),
                    format!(
                        "asset pointer {:?} is missing from font.assets",
                        sheet.asset
                    ),
                );
            }
            for line in &sheet.lines {
                if line.basis().is_none() {
                    report.error(
                        "invalid_specimen_calibration",
                        format!("specimens.{sheet_id}.{}", line.id),
                        "specimen line needs non-zero baseline_px length and positive px_per_upm",
                    );
                }
            }
        }
    }

    let styles = doc.style_entries();
    if styles.is_empty() {
        report.error(
            "missing_style",
            "styles",
            "document must define at least one style",
        );
    }

    let grid = doc.design.as_ref().and_then(|d| d.grid.as_ref());

    for (style_name, style_info, kerning, glyphs) in styles {
        if style_info.vertical_metrics.typo_ascender <= style_info.vertical_metrics.typo_descender {
            report.error(
                "invalid_vertical_metrics",
                format!("{style_name}.style.vertical_metrics"),
                "typo_ascender must be greater than typo_descender",
            );
        }

        // Verify locked production baseline vertical metrics for both single-style and multi-style families.
        if let Some(baseline) = doc
            .proofs
            .as_ref()
            .and_then(|p| p.production_baseline.as_ref())
        {
            let expected_vm = baseline.style_vertical_metrics.get(style_name).or_else(|| {
                let target_style = baseline.style.as_deref().unwrap_or("default");
                (style_name == target_style
                    || (target_style == "default" && style_name == "upright"))
                    .then_some(&baseline.vertical_metrics)
            });
            if let Some(expected) = expected_vm
                && expected != &style_info.vertical_metrics
            {
                report.error(
                    "baseline_vertical_metrics_drift",
                    format!("{style_name}.style.vertical_metrics"),
                    "style vertical metrics diverge from locked proofs/production-baseline.json",
                );
            }
        }

        if let Some(style_axes) = &style_info.axes {
            validate_axes_doc(&format!("{style_name}.style.axes"), style_axes, &mut report);
        }
        let active_axes = style_info.axes.as_ref().or(doc.axes.as_ref());
        if let Some(stroke) = &style_info.default_stroke {
            validate_stroke_spec(
                &format!("{style_name}.style.default_stroke"),
                stroke,
                &mut report,
            );
        }
        for (idx, sample) in style_info.stroke_samples.iter().enumerate() {
            let path = format!("{style_name}.style.stroke_samples[{idx}]");
            if let Err(err) = sample.at.resolve(active_axes) {
                report.error("invalid_stroke_sample_location", format!("{path}.at"), err);
            }
            validate_stroke_numbers(
                &path,
                sample.width,
                sample.height,
                sample.angle,
                sample.position,
                None,
                &mut report,
            );
        }
        validate_kerning_tables(style_name, active_axes, kerning, glyphs, &mut report);
        validate_component_cycles(style_name, glyphs, &mut report);
        for (glyph_name, glyph) in glyphs {
            report.glyph_count += 1;
            validate_glyph(
                doc,
                active_axes,
                style_name,
                glyph_name,
                glyph,
                grid,
                &mut report,
            );
        }
        crate::metrics_expr::validate_style_metric_expressions(
            style_name,
            glyphs,
            &mut report.diagnostics,
        );
    }

    report.ok = !report
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error);
    report
}

fn validate_axes_doc(prefix: &str, axes: &AxesDocument, report: &mut ValidationReport) {
    let mut seen = HashSet::new();
    for axis in &axes.axes {
        if !seen.insert(axis.tag.as_str()) {
            report.error(
                "duplicate_axis",
                format!("{prefix}.{}", axis.tag),
                "duplicate axis tag",
            );
        }
        if !(axis.min.is_finite()
            && axis.default.is_finite()
            && axis.max.is_finite()
            && axis.min <= axis.default
            && axis.default <= axis.max)
        {
            report.error(
                "invalid_axis_range",
                format!("{prefix}.{}", axis.tag),
                format!(
                    "default {} must lie within [{}..={}]",
                    axis.default, axis.min, axis.max
                ),
            );
        }
        for (idx, pair) in axis.map.iter().enumerate() {
            if !pair[0].is_finite() || !pair[1].is_finite() {
                report.error(
                    "invalid_axis_map",
                    format!("{prefix}.{}.map[{idx}]", axis.tag),
                    "axis map entry must contain finite coordinates",
                );
            }
            if idx > 0 {
                let prev = axis.map[idx - 1];
                if pair[0] <= prev[0] || pair[1] < prev[1] {
                    report.error(
                        "invalid_axis_map",
                        format!("{prefix}.{}.map[{idx}]", axis.tag),
                        format!(
                            "axis map must be strictly increasing in user space and non-decreasing in design space: [{}, {}] follows [{}, {}]",
                            pair[0], pair[1], prev[0], prev[1]
                        ),
                    );
                }
            }
        }
    }

    for (idx, rule) in axes.avar2.iter().enumerate() {
        let rpath = format!("{prefix}.avar2[{idx}]");
        for (tag, &[min, peak, max]) in &rule.when {
            if !seen.contains(tag.as_str()) {
                report.error(
                    "unknown_avar2_axis",
                    format!("{rpath}.when.{tag}"),
                    format!("avar2 condition references unknown axis {tag:?}"),
                );
            }
            if !min.is_finite()
                || !peak.is_finite()
                || !max.is_finite()
                || !(min <= peak && peak <= max)
            {
                report.error(
                    "invalid_avar2_rule",
                    format!("{rpath}.when.{tag}"),
                    format!("avar2 tent [{min}, {peak}, {max}] must satisfy min <= peak <= max"),
                );
            }
        }
        for (tag, &delta) in &rule.set {
            if !seen.contains(tag.as_str()) {
                report.error(
                    "unknown_avar2_axis",
                    format!("{rpath}.set.{tag}"),
                    format!("avar2 output references unknown axis {tag:?}"),
                );
            }
            if !delta.is_finite() {
                report.error(
                    "invalid_avar2_rule",
                    format!("{rpath}.set.{tag}"),
                    "avar2 output delta must be finite",
                );
            }
        }
    }
}

fn validate_stat_table(stat: &StatTable, report: &mut ValidationReport) {
    let mut declared_axes = HashSet::new();
    for (idx, axis) in stat.design_axes.iter().enumerate() {
        if axis.tag.len() != 4 || !axis.tag.is_ascii() {
            report.error(
                "invalid_stat_axis",
                format!("font.stat.design_axes[{idx}]"),
                format!("STAT axis tag {:?} must be 4 ASCII bytes", axis.tag),
            );
        }
        if !declared_axes.insert(axis.tag.as_str()) {
            report.error(
                "duplicate_stat_axis",
                format!("font.stat.design_axes[{idx}]"),
                format!("duplicate STAT design axis tag {:?}", axis.tag),
            );
        }
    }
    for (idx, av) in stat.axis_values.iter().enumerate() {
        let path = format!("font.stat.axis_values[{idx}]");
        if let Some(tag) = &av.axis
            && !declared_axes.is_empty()
            && !declared_axes.contains(tag.as_str())
        {
            report.error(
                "unknown_stat_axis",
                format!("{path}.axis"),
                format!("STAT axis value references undeclared axis {tag:?}"),
            );
        }
        for (tag, &val) in &av.location {
            if !declared_axes.is_empty() && !declared_axes.contains(tag.as_str()) {
                report.error(
                    "unknown_stat_axis",
                    format!("{path}.location.{tag}"),
                    format!("STAT Format 4 location references undeclared axis {tag:?}"),
                );
            }
            if !val.is_finite() {
                report.error(
                    "invalid_stat_value",
                    format!("{path}.location.{tag}"),
                    "STAT axis value must be finite",
                );
            }
        }
        if let (Some(min), Some(max)) = (av.range_min, av.range_max)
            && (!min.is_finite() || !max.is_finite() || min > max)
        {
            report.error(
                "invalid_stat_range",
                path,
                format!("STAT range_min ({min}) must be <= range_max ({max})"),
            );
        }
    }
}

fn validate_kerning_tables(
    style_name: &str,
    axes: Option<&AxesDocument>,
    kerning: &BTreeMap<String, KerningTable>,
    glyphs: &BTreeMap<String, Glyph>,
    report: &mut ValidationReport,
) {
    for (table_name, table) in kerning {
        let tpath = format!("{style_name}.kerning.{table_name}");
        for (group, members) in &table.groups_first {
            for m in members {
                if !glyphs.contains_key(m) {
                    report.warn(
                        "unknown_kerning_glyph",
                        format!("{tpath}.groups_first.{group}"),
                        format!(
                            "kerning first-side group {group:?} references unknown glyph {m:?}"
                        ),
                    );
                }
            }
        }
        for (group, members) in &table.groups_second {
            for m in members {
                if !glyphs.contains_key(m) {
                    report.warn(
                        "unknown_kerning_glyph",
                        format!("{tpath}.groups_second.{group}"),
                        format!(
                            "kerning second-side group {group:?} references unknown glyph {m:?}"
                        ),
                    );
                }
            }
        }
        for (pidx, pair) in table.pairs.iter().enumerate() {
            let ppath = format!("{tpath}.pairs[{pidx}]");
            check_kerning_side(
                &ppath,
                &pair.0,
                &table.groups_first,
                "public.kern1.",
                glyphs,
                report,
            );
            check_kerning_side(
                &ppath,
                &pair.1,
                &table.groups_second,
                "public.kern2.",
                glyphs,
                report,
            );
            for (loc_key, &val) in &pair.2 {
                if !val.is_finite() {
                    report.error(
                        "invalid_kerning_value",
                        format!("{ppath}.{loc_key}"),
                        "kerning value must be finite",
                    );
                }
                if let Err(err) = validate_kerning_location_key(loc_key, axes) {
                    report.error(
                        "invalid_kerning_location",
                        format!("{ppath}.{loc_key}"),
                        err,
                    );
                }
            }
        }
    }
}

fn check_kerning_side(
    ppath: &str,
    side: &str,
    groups: &BTreeMap<String, Vec<String>>,
    ufo_prefix: &str,
    glyphs: &BTreeMap<String, Glyph>,
    report: &mut ValidationReport,
) {
    if let Some(group) = side.strip_prefix('@') {
        let bare = group.strip_prefix(ufo_prefix).unwrap_or(group);
        if !groups.contains_key(group) && !groups.contains_key(bare) {
            report.error(
                "unknown_kerning_group",
                ppath,
                format!("kerning pair references undefined group {side:?}"),
            );
        }
    } else if !glyphs.contains_key(side) {
        report.warn(
            "unknown_kerning_glyph",
            ppath,
            format!("kerning pair references unknown glyph {side:?}"),
        );
    }
}

fn validate_kerning_location_key(key: &str, axes: Option<&AxesDocument>) -> Result<(), String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.contains('=') {
        for part in trimmed.split(',').filter(|s| !s.trim().is_empty()) {
            let (tag, raw) = part
                .split_once('=')
                .ok_or_else(|| format!("invalid kerning coordinate key {key:?}"))?;
            let val: f64 = raw
                .trim()
                .parse()
                .map_err(|_| format!("invalid number {raw:?} in kerning key {key:?}"))?;
            if !val.is_finite() {
                return Err(format!("non-finite number {raw:?} in kerning key {key:?}"));
            }
            if let Some(axes_doc) = axes
                && axes_doc.axis(tag.trim()).is_none()
            {
                return Err(format!(
                    "kerning coordinate key {key:?} references unknown axis {:?}",
                    tag.trim()
                ));
            }
        }
        Ok(())
    } else {
        crate::model::LocationSpec::Bookmark(trimmed.to_owned())
            .resolve(axes)
            .map(|_| ())
    }
}

fn validate_component_cycles(
    style_name: &str,
    glyphs: &BTreeMap<String, Glyph>,
    report: &mut ValidationReport,
) {
    let mut adj: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (gname, glyph) in glyphs {
        let entry = adj.entry(gname.as_str()).or_default();
        for comp in &glyph.origin.components {
            entry.insert(comp.base.as_str());
        }
        for sample in &glyph.samples {
            for comp in sample.components.values() {
                entry.insert(comp.base.as_str());
            }
        }
        for variant in &glyph.variants {
            for comp in &variant.origin.components {
                entry.insert(comp.base.as_str());
            }
            for sample in &variant.samples {
                for comp in sample.components.values() {
                    entry.insert(comp.base.as_str());
                }
            }
        }
    }

    // 0 = unvisited, 1 = on current DFS stack, 2 = completely explored.
    let mut color: BTreeMap<&str, u8> = BTreeMap::new();
    let mut reported: HashSet<&str> = HashSet::new();
    for gname in glyphs.keys() {
        let start = gname.as_str();
        if color.get(start).copied().unwrap_or(0) == 0 {
            let mut stack_path: Vec<&str> = Vec::new();
            dfs_component_cycles(
                start,
                &adj,
                &mut color,
                &mut stack_path,
                &mut reported,
                style_name,
                report,
            );
        }
    }
}

fn dfs_component_cycles<'a>(
    node: &'a str,
    adj: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    color: &mut BTreeMap<&'a str, u8>,
    stack_path: &mut Vec<&'a str>,
    reported: &mut HashSet<&'a str>,
    style_name: &str,
    report: &mut ValidationReport,
) {
    color.insert(node, 1);
    stack_path.push(node);
    if let Some(neighbors) = adj.get(node) {
        for &next in neighbors {
            match color.get(next).copied().unwrap_or(0) {
                1 => {
                    if reported.insert(node) {
                        report.error(
                            "component_cycle",
                            format!("{style_name}.glyphs.{node}.origin.components"),
                            format!("cyclic component reference detected: {node:?} -> {next:?}"),
                        );
                    }
                }
                0 if adj.contains_key(next) => {
                    dfs_component_cycles(
                        next, adj, color, stack_path, reported, style_name, report,
                    );
                }
                _ => {}
            }
        }
    }
    stack_path.pop();
    color.insert(node, 2);
}

fn validate_glyph(
    doc: &Document,
    axes: Option<&AxesDocument>,
    style_name: &str,
    glyph_name: &str,
    glyph: &Glyph,
    grid: Option<&GridSpec>,
    report: &mut ValidationReport,
) {
    let gpath = format!("{style_name}.glyphs.{glyph_name}");

    validate_layer_set(
        axes,
        &gpath,
        &glyph.origin,
        &glyph.samples,
        &glyph.trajectories,
        grid,
        report,
    );

    // Validate every topological variant with the exact same structural checks as the base glyph.
    let mut seen_variant_ids = HashSet::new();
    for variant in &glyph.variants {
        let vpath = format!("{gpath}.variants.{}", variant.id);
        if !seen_variant_ids.insert(variant.id.as_str()) {
            report.error(
                "duplicate_variant_id",
                &vpath,
                format!("duplicate variant ID {:?}", variant.id),
            );
        }
        for (tag, &[min, max]) in &variant.when {
            if let Some(axes_doc) = axes
                && axes_doc.axis(tag).is_none()
            {
                report.error(
                    "invalid_variant_condition",
                    format!("{vpath}.when.{tag}"),
                    format!("variant condition references unknown axis {tag:?}"),
                );
            }
            if !min.is_finite() || !max.is_finite() || min > max {
                report.error(
                    "invalid_variant_condition",
                    format!("{vpath}.when.{tag}"),
                    format!("variant condition range [{min}, {max}] must satisfy min <= max"),
                );
            }
        }
        validate_layer_set(
            axes,
            &vpath,
            &variant.origin,
            &variant.samples,
            &variant.trajectories,
            grid,
            report,
        );
    }

    // Validate calibrated specimen evidence references.
    for ev in &glyph.evidence {
        report.specimen_evidence_count += 1;
        let Some(specimens) = &doc.specimens else {
            report.error(
                "missing_specimens_doc",
                format!("{gpath}.evidence"),
                format!(
                    "evidence references sheet {:?} but specimens.json is absent",
                    ev.sheet
                ),
            );
            continue;
        };
        let Some(sheet) = specimens.sheets.get(&ev.sheet) else {
            report.error(
                "unknown_specimen_sheet",
                format!("{gpath}.evidence"),
                format!("unknown specimen sheet {:?}", ev.sheet),
            );
            continue;
        };
        if !sheet.lines.iter().any(|l| l.id == ev.line) {
            report.error(
                "unknown_specimen_line",
                format!("{gpath}.evidence"),
                format!("specimen sheet {:?} has no line {:?}", ev.sheet, ev.line),
            );
        }
    }
}

fn validate_layer_set(
    axes: Option<&AxesDocument>,
    gpath: &str,
    origin: &OriginSample,
    samples: &[Sample],
    trajectories: &[Trajectory],
    grid: Option<&GridSpec>,
    report: &mut ValidationReport,
) {
    if let Err(err) = origin.at.resolve(axes) {
        report.error("invalid_origin_location", format!("{gpath}.origin.at"), err);
    }

    // Collect valid contour IDs and `(contour_id.node_id)` addresses from `origin`.
    let mut contour_ids = HashSet::new();
    let mut node_addresses = HashSet::new();
    for contour in &origin.contours {
        if !contour_ids.insert(contour.id.as_str()) {
            report.error(
                "duplicate_contour_id",
                format!("{gpath}.origin.{}", contour.id),
                "duplicate contour ID in origin",
            );
        }
        if let Some(stroke) = &contour.stroke {
            validate_stroke_spec(
                &format!("{gpath}.origin.{}.stroke", contour.id),
                stroke,
                report,
            );
        }
        validate_contour_origin(gpath, contour, grid, &mut node_addresses, report);
    }

    // Validate compatibility-by-construction on every variation sample.
    for sample in samples {
        report.sample_count += 1;
        let spath = format!("{gpath}.samples.{}", sample.id);
        if let Err(err) = sample.at.resolve(axes) {
            report.error("invalid_sample_location", format!("{spath}.at"), err);
        }

        if !sample.contours.is_empty() {
            for contour in &origin.contours {
                let Some(sample_rows) = sample.contours.get(&contour.id) else {
                    report.error(
                        "incompatible_missing_contour",
                        format!("{spath}.contours.{}", contour.id),
                        "full sample omits contour declared in origin",
                    );
                    continue;
                };
                let mut expected_keys = HashSet::new();
                for seg in &contour.segments {
                    let Some(key) = seg.sample_key() else {
                        continue;
                    };
                    expected_keys.insert(key);
                    let expected_arity = seg.sample_arity();
                    match sample_rows.get(key) {
                        None => report.error(
                            "incompatible_missing_node",
                            format!("{spath}.contours.{}.{key}", contour.id),
                            format!("missing coordinate row for origin segment key {key:?}"),
                        ),
                        Some(coords) if coords.len() != expected_arity => report.error(
                            "incompatible_arity",
                            format!("{spath}.contours.{}.{key}", contour.id),
                            format!(
                                "expected {expected_arity} coordinate pair(s) matching origin, found {}",
                                coords.len()
                            ),
                        ),
                        Some(coords) => {
                            if let Some(grid_spec) = grid {
                                record_grid_points(coords, grid_spec, &mut report.grid_stats);
                            }
                        }
                    }
                }
                for row_key in sample_rows.keys() {
                    if !expected_keys.contains(row_key.as_str()) {
                        report.error(
                            "incompatible_extra_node",
                            format!("{spath}.contours.{}.{row_key}", contour.id),
                            format!(
                                "sample supplies row key {row_key:?} absent from origin contour"
                            ),
                        );
                    }
                }
            }
            for extra_contour in sample.contours.keys() {
                if !contour_ids.contains(extra_contour.as_str()) {
                    report.error(
                        "incompatible_extra_contour",
                        format!("{spath}.contours.{extra_contour}"),
                        "sample references contour ID absent from origin",
                    );
                }
            }
        }

        for (cid, stroke_override) in &sample.strokes {
            let path = format!("{spath}.strokes.{cid}");
            if !contour_ids.contains(cid.as_str()) {
                report.error(
                    "unknown_stroke_contour",
                    &path,
                    "sample stroke override references contour ID absent from origin",
                );
            }
            validate_stroke_numbers(
                &path,
                stroke_override.width,
                stroke_override.height,
                stroke_override.angle,
                stroke_override.position,
                None,
                report,
            );
        }

        if let Some(deltas) = &sample.deltas {
            for target in deltas.nodes.keys() {
                let base_target = target
                    .strip_suffix(".in")
                    .or_else(|| target.strip_suffix(".out"))
                    .unwrap_or(target);
                if !node_addresses.contains(base_target) {
                    report.error(
                        "unknown_delta_target",
                        format!("{spath}.deltas.nodes.{target}"),
                        format!("sparse delta targets unknown node {base_target:?}"),
                    );
                }
            }
        }
    }

    // Validate HOI trajectories.
    for traj in trajectories {
        report.trajectory_count += 1;
        let tpath = format!("{gpath}.trajectories.{}", traj.id);
        for endpoint in &traj.span {
            if let Err(err) = endpoint.resolve(axes) {
                report.error("invalid_trajectory_span", format!("{tpath}.span"), err);
            }
        }
        for (field, join) in [
            ("join_lower", &traj.join_lower),
            ("join_upper", &traj.join_upper),
        ] {
            if let Some(kind) = join
                && !matches!(kind.as_str(), "corner" | "g1" | "g1_smooth" | "c1")
            {
                report.error(
                    "invalid_trajectory_join",
                    format!("{tpath}.{field}"),
                    format!(
                        "unknown join continuity {kind:?} (expected corner, g1, g1_smooth, or c1)"
                    ),
                );
            }
        }
        match &traj.curve {
            TrajectoryCurve::QuadraticBezier { controls } => {
                for key in controls.keys() {
                    check_traj_target(&tpath, key, &node_addresses, origin, report);
                }
            }
            TrajectoryCurve::CubicBezier { controls } => {
                for key in controls.keys() {
                    check_traj_target(&tpath, key, &node_addresses, origin, report);
                }
            }
            TrajectoryCurve::CircularArc { direction, .. } => {
                if direction != "cw" && direction != "ccw" {
                    report.error(
                        "invalid_arc_direction",
                        format!("{tpath}.curve.direction"),
                        "circular_arc direction must be \"cw\" or \"ccw\"",
                    );
                }
            }
        }
    }
}

fn validate_stroke_spec(
    path: &str,
    stroke: &crate::model::StrokeSpec,
    report: &mut ValidationReport,
) {
    validate_stroke_numbers(
        path,
        stroke.width,
        stroke.height,
        stroke.angle,
        stroke.position,
        stroke.miter_limit,
        report,
    );
}

fn validate_stroke_numbers(
    path: &str,
    width: Option<f64>,
    height: Option<f64>,
    angle: Option<f64>,
    position: Option<f64>,
    miter_limit: Option<f64>,
    report: &mut ValidationReport,
) {
    if let Some(w) = width
        && (!w.is_finite() || w <= 0.0)
    {
        report.error(
            "invalid_stroke_width",
            format!("{path}.width"),
            format!("stroke width must be finite and > 0, got {w}"),
        );
    }
    if let Some(h) = height
        && (!h.is_finite() || h <= 0.0)
    {
        report.error(
            "invalid_stroke_height",
            format!("{path}.height"),
            format!("stroke height must be finite and > 0, got {h}"),
        );
    }
    if let Some(a) = angle
        && !a.is_finite()
    {
        report.error(
            "invalid_stroke_angle",
            format!("{path}.angle"),
            "stroke angle must be finite",
        );
    }
    if let Some(p) = position
        && (!p.is_finite() || !(-1.0..=1.0).contains(&p))
    {
        report.error(
            "invalid_stroke_position",
            format!("{path}.position"),
            format!("stroke position must be within [-1.0, 1.0], got {p}"),
        );
    }
    if let Some(m) = miter_limit
        && (!m.is_finite() || m <= 0.0)
    {
        report.error(
            "invalid_stroke_miter_limit",
            format!("{path}.miter_limit"),
            format!("stroke miter_limit must be finite and > 0, got {m}"),
        );
    }
}

fn validate_contour_origin(
    gpath: &str,
    contour: &Contour,
    grid: Option<&GridSpec>,
    node_addresses: &mut HashSet<String>,
    report: &mut ValidationReport,
) {
    let mut local_ids = HashSet::new();
    let Some(first) = contour.segments.first() else {
        report.warn(
            "empty_contour",
            format!("{gpath}.origin.{}", contour.id),
            "contour has no segments",
        );
        return;
    };
    if !matches!(first, Segment::Move { .. } | Segment::QuadRing { .. }) {
        report.error(
            "invalid_contour_start",
            format!("{gpath}.origin.{}", contour.id),
            "contour must begin with M or Q_RING",
        );
    }
    if matches!(first, Segment::QuadRing { .. }) && contour.segments.len() != 1 {
        report.error(
            "invalid_quad_ring",
            format!("{gpath}.origin.{}", contour.id),
            "Q_RING must be the sole segment in its contour",
        );
    }
    let is_open = contour.role == crate::model::ContourRole::Open
        || contour.winding == crate::model::Winding::Open;
    if matches!(first, Segment::Move { .. })
        && !is_open
        && !matches!(
            contour.segments.last(),
            Some(Segment::Close | Segment::CloseCubic { .. } | Segment::CloseQuad { .. })
        )
    {
        report.error(
            "unclosed_contour",
            format!("{gpath}.origin.{}", contour.id),
            "closed contour starting with M must terminate with Z, ZC, or ZQ",
        );
    }

    let last_idx = contour.segments.len() - 1;
    for (idx, seg) in contour.segments.iter().enumerate() {
        if idx > 0 && matches!(seg, Segment::Move { .. }) {
            report.error(
                "misplaced_move",
                format!("{gpath}.origin.{}.segments[{idx}]", contour.id),
                "M segment is only permitted at index 0",
            );
        }
        if idx < last_idx
            && matches!(
                seg,
                Segment::Close | Segment::CloseCubic { .. } | Segment::CloseQuad { .. }
            )
        {
            report.error(
                "misplaced_close",
                format!("{gpath}.origin.{}.segments[{idx}]", contour.id),
                "closing segment (Z/ZC/ZQ) is only permitted as the final segment",
            );
        }
        if idx > 0 && matches!(seg, Segment::QuadRing { .. }) {
            report.error(
                "invalid_quad_ring",
                format!("{gpath}.origin.{}.segments[{idx}]", contour.id),
                "Q_RING must be the sole segment in its contour",
            );
        }
        if let Some((node_id, pos)) = seg.on_curve() {
            if matches!(node_id, "Z" | "ZC" | "ZQ") {
                report.error(
                    "reserved_node_id",
                    format!("{gpath}.origin.{}.{node_id}", contour.id),
                    format!("node ID {node_id:?} is reserved for contour closure rows"),
                );
            }
            if !local_ids.insert(node_id.to_owned()) {
                report.error(
                    "duplicate_node_id",
                    format!("{gpath}.origin.{}.{node_id}", contour.id),
                    "duplicate node ID within contour",
                );
            }
            node_addresses.insert(format!("{}.{node_id}", contour.id));

            if let Some(grid_spec) = grid {
                match grid_spec.classify(pos[0], pos[1]) {
                    GridMembership::Structure => report.grid_stats.structure_points += 1,
                    GridMembership::Optical => report.grid_stats.optical_points += 1,
                    GridMembership::OffGrid => {
                        report.grid_stats.off_grid_points += 1;
                        report.warn(
                            "off_grid_node",
                            format!("{gpath}.origin.{}.{node_id}", contour.id),
                            format!("node [{}, {}] violates declared grid", pos[0], pos[1]),
                        );
                    }
                    GridMembership::Unconstrained => {}
                }
            }

            // Check explicit horizontal / vertical tangent locks against adjacent cubic handles.
            if let Some(tangent) = seg.attrs().and_then(|a| a.tangent) {
                let incoming_handle = match seg {
                    Segment::Cubic { c2, .. } => Some(*c2),
                    Segment::Move { .. } => match contour.segments.last() {
                        Some(Segment::CloseCubic { c2, .. }) => Some(*c2),
                        _ => None,
                    },
                    _ => None,
                };
                let outgoing_handle = match contour.segments.get(idx + 1) {
                    Some(Segment::Cubic { c1, .. }) => Some(*c1),
                    Some(Segment::CloseCubic { c1, .. }) => Some(*c1),
                    _ => None,
                };
                for handle in [incoming_handle, outgoing_handle].into_iter().flatten() {
                    match tangent {
                        TangentConstraint::Axis(TangentAxis::Horizontal)
                            if (handle[1] - pos[1]).abs() > 0.05 =>
                        {
                            report.warn(
                                "tangent_lock_violation",
                                format!("{gpath}.origin.{}.{node_id}", contour.id),
                                format!(
                                    "handle [{}, {}] violates horizontal tangent lock at y={}",
                                    handle[0], handle[1], pos[1]
                                ),
                            );
                        }
                        TangentConstraint::Axis(TangentAxis::Vertical)
                            if (handle[0] - pos[0]).abs() > 0.05 =>
                        {
                            report.warn(
                                "tangent_lock_violation",
                                format!("{gpath}.origin.{}.{node_id}", contour.id),
                                format!(
                                    "handle [{}, {}] violates vertical tangent lock at x={}",
                                    handle[0], handle[1], pos[0]
                                ),
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn record_grid_points(coords: &[[f64; 2]], grid: &GridSpec, stats: &mut GridStats) {
    if let Some(last) = coords.last() {
        match grid.classify(last[0], last[1]) {
            GridMembership::Structure => stats.structure_points += 1,
            GridMembership::Optical => stats.optical_points += 1,
            GridMembership::OffGrid => stats.off_grid_points += 1,
            GridMembership::Unconstrained => {}
        }
    }
}

fn check_traj_target(
    tpath: &str,
    target: &str,
    node_addresses: &HashSet<String>,
    origin: &OriginSample,
    report: &mut ValidationReport,
) {
    if let Some(anchor) = target.strip_prefix("anchor:") {
        if !origin.anchors.contains_key(anchor) {
            report.error(
                "unknown_trajectory_anchor",
                tpath,
                format!("trajectory targets unknown anchor {anchor:?}"),
            );
        }
        return;
    }
    if let Some(metric) = target.strip_prefix("metric:") {
        if !matches!(metric, "width" | "v_advance") {
            report.error(
                "unknown_trajectory_metric",
                tpath,
                format!(
                    "trajectory targets unknown metric {metric:?} (expected width or v_advance)"
                ),
            );
        }
        return;
    }
    if let Some(comp_spec) = target.strip_prefix("component:") {
        let comp = comp_spec
            .strip_suffix(".rotate")
            .or_else(|| comp_spec.strip_suffix(".scale"))
            .unwrap_or(comp_spec);
        if !origin.components.iter().any(|c| c.id == comp) {
            report.error(
                "unknown_trajectory_component",
                tpath,
                format!("trajectory targets unknown component {comp:?}"),
            );
        }
        return;
    }
    let base_target = target
        .strip_suffix(".in")
        .or_else(|| target.strip_suffix(".out"))
        .unwrap_or(target);
    if !base_target.contains('*') && !node_addresses.contains(base_target) {
        report.error(
            "unknown_trajectory_node",
            tpath,
            format!("trajectory targets unknown node {target:?}"),
        );
    }
}
