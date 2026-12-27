//! Structural, compatibility-by-construction, dyadic-grid, tangent-lock, HOI, and specimen validation.

use std::collections::HashSet;

use serde::Serialize;

use crate::model::{
    Contour, Document, FORMAT_NAME, FORMAT_VERSION, Glyph, GridMembership, GridSpec, Segment,
    TangentAxis, TangentConstraint, TrajectoryCurve,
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
        let mut seen = HashSet::new();
        for axis in &axes.axes {
            if !seen.insert(axis.tag.as_str()) {
                report.error(
                    "duplicate_axis",
                    format!("axes.{}", axis.tag),
                    "duplicate axis tag",
                );
            }
            if !(axis.min <= axis.default && axis.default <= axis.max) {
                report.error(
                    "invalid_axis_range",
                    format!("axes.{}", axis.tag),
                    format!(
                        "default {} must lie within [{}..={}]",
                        axis.default, axis.min, axis.max
                    ),
                );
            }
        }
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

    for (style_name, style_info, _kerning, glyphs) in styles {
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

fn validate_glyph(
    doc: &Document,
    axes: Option<&crate::model::AxesDocument>,
    style_name: &str,
    glyph_name: &str,
    glyph: &Glyph,
    grid: Option<&GridSpec>,
    report: &mut ValidationReport,
) {
    let gpath = format!("{style_name}.glyphs.{glyph_name}");

    if let Err(err) = glyph.origin.at.resolve(axes) {
        report.error("invalid_origin_location", format!("{gpath}.origin.at"), err);
    }

    // Collect valid contour IDs and `(contour_id.node_id)` addresses from `origin`.
    let mut contour_ids = HashSet::new();
    let mut node_addresses = HashSet::new();
    for contour in &glyph.origin.contours {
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
        validate_contour_origin(&gpath, contour, grid, &mut node_addresses, report);
    }

    // Validate compatibility-by-construction on every variation sample.
    for sample in &glyph.samples {
        report.sample_count += 1;
        let spath = format!("{gpath}.samples.{}", sample.id);
        if let Err(err) = sample.at.resolve(axes) {
            report.error("invalid_sample_location", format!("{spath}.at"), err);
        }

        if !sample.contours.is_empty() {
            for contour in &glyph.origin.contours {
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
    for traj in &glyph.trajectories {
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
                    check_traj_target(&tpath, key, &node_addresses, glyph, report);
                }
            }
            TrajectoryCurve::CubicBezier { controls } => {
                for key in controls.keys() {
                    check_traj_target(&tpath, key, &node_addresses, glyph, report);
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
    glyph: &Glyph,
    report: &mut ValidationReport,
) {
    if let Some(anchor) = target.strip_prefix("anchor:") {
        if !glyph.origin.anchors.contains_key(anchor) {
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
        if !glyph.origin.components.iter().any(|c| c.id == comp) {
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
