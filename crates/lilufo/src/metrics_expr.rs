//! Executable type-design metric expressions (`lsb_expr`, `rsb_expr`, `width_expr`).
//!
//! Supports standard metrics key syntax:
//! - Plain numeric constants: `=64`, `=-12`, `=48.5`
//! - Same-side glyph references: `=H`, `=n`, `=O`, `=zero` (in `width_expr`)
//! - Opposite-side glyph references: `=|H` (`rsb` of `H` when used in `lsb_expr`; `lsb` of `H` when used in `rsb_expr`)
//! - Self-metric references: `=lsb`, `=rsb`, `=width` (for example `rsb_expr: "=lsb"` on symmetric glyphs)
//! - Explicit side selectors: `=H.lsb`, `=H.rsb`, `=zero.width`
//! - Linear arithmetic modifiers: `=H+12`, `=H-8`, `=o*0.9`, `=H/2`, `=o*0.9+4`

use std::collections::{BTreeMap, BTreeSet};

use kurbo::{Affine, BezPath, Point, Rect, Shape as _};

use crate::canonical::sha256_short;
use crate::model::{Contour, ContourRole, Document, Glyph, Segment, Winding};
use crate::validate::{Diagnostic, Severity};

/// Horizontal metric slot governed by an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MetricField {
    Lsb,
    Rsb,
    Width,
}

impl MetricField {
    /// JSON field name on `OriginSample` for this metric's expression.
    pub fn expr_field_name(self) -> &'static str {
        match self {
            Self::Lsb => "lsb_expr",
            Self::Rsb => "rsb_expr",
            Self::Width => "width_expr",
        }
    }

    /// Human-readable metric name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lsb => "lsb",
            Self::Rsb => "rsb",
            Self::Width => "width",
        }
    }
}

/// Which side of a referenced glyph to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricRefSide {
    /// Same side as the referencing field (`lsb -> lsb`, `rsb -> rsb`, `width -> width`).
    Same,
    /// Opposite horizontal sidebearing (`=|H`: `rsb` when in `lsb_expr`, `lsb` when in `rsb_expr`).
    Opposite,
    /// Explicit `.lsb`, `.rsb`, or `.width` selector.
    Explicit(MetricField),
}

/// Target referenced by a metric expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MetricRef {
    /// Another metric on the same glyph (`=lsb`, `=rsb`, `=width`).
    SelfMetric(MetricField),
    /// A metric on another (or named) glyph (`=H`, `=|H`, `=H.rsb`).
    Glyph { name: String, side: MetricRefSide },
}

/// Parsed horizontal metric expression.
#[derive(Clone, Debug, PartialEq)]
pub enum MetricExpr {
    /// Plain numeric constant such as `=64` or `=-12`.
    Constant(f64),
    /// Linear transform `target * scale + offset` over a referenced metric.
    ScaledRef {
        target: MetricRef,
        scale: f64,
        offset: f64,
    },
}

impl MetricExpr {
    /// Resolve the concrete `(glyph_name, MetricField)` dependency of this expression, if any.
    pub fn resolve_target(
        &self,
        self_glyph: &str,
        self_field: MetricField,
    ) -> Result<Option<(String, MetricField)>, String> {
        match self {
            Self::Constant(_) => Ok(None),
            Self::ScaledRef { target, .. } => match target {
                MetricRef::SelfMetric(field) => Ok(Some((self_glyph.to_owned(), *field))),
                MetricRef::Glyph { name, side } => {
                    let field = match side {
                        MetricRefSide::Same => self_field,
                        MetricRefSide::Opposite => match self_field {
                            MetricField::Lsb => MetricField::Rsb,
                            MetricField::Rsb => MetricField::Lsb,
                            MetricField::Width => {
                                return Err(
                                    "opposite-side '|' reference is not valid in width_expr"
                                        .to_owned(),
                                );
                            }
                        },
                        MetricRefSide::Explicit(f) => *f,
                    };
                    Ok(Some((name.clone(), field)))
                }
            },
        }
    }

    /// Evaluate this expression given the optional resolved value of its target dependency.
    pub fn evaluate(&self, ref_value: Option<f64>) -> Result<f64, String> {
        match self {
            Self::Constant(v) => Ok(*v),
            Self::ScaledRef { scale, offset, .. } => {
                let base = ref_value.ok_or_else(|| {
                    "missing referenced metric value during expression evaluation".to_owned()
                })?;
                let val = base * scale + offset;
                if !val.is_finite() {
                    return Err("metric expression evaluated to non-finite value".to_owned());
                }
                Ok(val)
            }
        }
    }
}

/// Summary returned by [`sync_metric_expressions`] and [`sync_document_metric_expressions`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricSyncReport {
    /// Names of glyphs whose geometry or advance width changed.
    pub updated_glyphs: Vec<String>,
    /// Total number of metric expressions evaluated.
    pub evaluated_fields: usize,
}

/// Parse a metric expression string such as `"=H"`, `"=|H"`, `"=lsb"`, `"=H+12"`, `"=o*0.9"`, or `"=64"`.
pub fn parse_metric_expr(raw: &str) -> Result<MetricExpr, String> {
    let trimmed = raw.trim();
    let Some(body) = trimmed.strip_prefix('=') else {
        return Err(format!(
            "metric expression {raw:?} must begin with '=' (e.g. \"=H\", \"=64\")"
        ));
    };
    let body = body.trim();
    if body.is_empty() {
        return Err(format!("metric expression {raw:?} is empty after '='"));
    }

    // 1. Plain numeric constant (`=64`, `=-12`, `=48.5`).
    if let Ok(val) = body.parse::<f64>() {
        if val.is_finite() {
            return Ok(MetricExpr::Constant(val));
        }
        return Err(format!("non-finite numeric constant in {raw:?}"));
    }

    // 2. Optional trailing additive modifier (`+num` or `-num`).
    let mut rest = body;
    let mut offset = 0.0_f64;
    if let Some((lhs, op, rhs)) = split_trailing_additive(rest) {
        let rhs_trim = rhs.trim();
        let lhs_trim = lhs.trim_end();
        if op == '+' {
            if lhs_trim.is_empty() || rhs_trim.is_empty() {
                return Err(format!("invalid '+' operand in metric expression {raw:?}"));
            }
            let num: f64 = rhs_trim
                .parse()
                .map_err(|_| format!("invalid numeric offset {rhs_trim:?} in {raw:?}"))?;
            if !num.is_finite() {
                return Err(format!("non-finite numeric offset in {raw:?}"));
            }
            offset = num;
            rest = lhs_trim;
        } else {
            // `op == '-'`: distinguish subtraction (`=H-8`, `=a-hira-6`) from hyphenated glyph names (`=a-hira`).
            let has_space_around =
                lhs.ends_with(char::is_whitespace) || rhs.starts_with(char::is_whitespace);
            if rhs_trim.is_empty() {
                return Err(format!("trailing '-' without operand in {raw:?}"));
            }
            if let Ok(num) = rhs_trim.parse::<f64>() {
                if !num.is_finite() {
                    return Err(format!("non-finite numeric offset in {raw:?}"));
                }
                if !lhs_trim.is_empty() && !rhs_trim.starts_with(['+', '-']) {
                    offset = -num;
                    rest = lhs_trim;
                }
            } else if has_space_around {
                return Err(format!("invalid numeric offset {rhs_trim:?} in {raw:?}"));
            }
        }
    }

    // 3. Optional multiplicative modifier (`*num` or `/num`).
    let mut scale = 1.0_f64;
    if let Some(pos) = rest.rfind(['*', '/']) {
        let op = rest.as_bytes()[pos] as char;
        let lhs_trim = rest[..pos].trim_end();
        let rhs_trim = rest[pos + 1..].trim();
        if lhs_trim.is_empty() || rhs_trim.is_empty() {
            return Err(format!(
                "invalid '{op}' operand in metric expression {raw:?}"
            ));
        }
        let num: f64 = rhs_trim
            .parse()
            .map_err(|_| format!("invalid numeric factor {rhs_trim:?} in {raw:?}"))?;
        if !num.is_finite() {
            return Err(format!("non-finite numeric factor in {raw:?}"));
        }
        if op == '/' {
            if num == 0.0 {
                return Err(format!("division by zero in metric expression {raw:?}"));
            }
            scale = 1.0 / num;
        } else {
            scale = num;
        }
        rest = lhs_trim;
    }

    // 4. Parse the target reference token.
    let target = parse_metric_ref(rest, raw)?;
    Ok(MetricExpr::ScaledRef {
        target,
        scale,
        offset,
    })
}

/// Find the rightmost `+` or `-` that is not the unary sign immediately following `*` or `/`.
fn split_trailing_additive(s: &str) -> Option<(&str, char, &str)> {
    let bytes = s.as_bytes();
    let mut idx = bytes.len();
    while idx > 0 {
        idx -= 1;
        let ch = bytes[idx] as char;
        if ch == '+' || ch == '-' {
            let before = s[..idx].trim_end();
            if before.ends_with('*') || before.ends_with('/') {
                continue;
            }
            return Some((&s[..idx], ch, &s[idx + 1..]));
        }
    }
    None
}

fn parse_metric_ref(token: &str, raw: &str) -> Result<MetricRef, String> {
    if token.is_empty() {
        return Err(format!(
            "missing target reference in metric expression {raw:?}"
        ));
    }
    if token.chars().any(char::is_whitespace) || token.contains(['=', '+', '*', '/']) {
        return Err(format!(
            "invalid target reference {token:?} in metric expression {raw:?}"
        ));
    }

    match token {
        "lsb" => return Ok(MetricRef::SelfMetric(MetricField::Lsb)),
        "rsb" => return Ok(MetricRef::SelfMetric(MetricField::Rsb)),
        "width" => return Ok(MetricRef::SelfMetric(MetricField::Width)),
        _ => {}
    }

    if let Some(after_bar) = token.strip_prefix('|') {
        if after_bar.is_empty() || after_bar.contains('|') {
            return Err(format!(
                "invalid opposite-side reference {token:?} in metric expression {raw:?}"
            ));
        }
        return Ok(MetricRef::Glyph {
            name: after_bar.to_owned(),
            side: MetricRefSide::Opposite,
        });
    }

    if token.contains('|') {
        return Err(format!(
            "unexpected '|' in target reference {token:?} of metric expression {raw:?}"
        ));
    }

    for (suffix, field) in [
        (".lsb", MetricField::Lsb),
        (".rsb", MetricField::Rsb),
        (".width", MetricField::Width),
    ] {
        if let Some(glyph_name) = token.strip_suffix(suffix)
            && !glyph_name.is_empty()
        {
            return Ok(MetricRef::Glyph {
                name: glyph_name.to_owned(),
                side: MetricRefSide::Explicit(field),
            });
        }
    }

    Ok(MetricRef::Glyph {
        name: token.to_owned(),
        side: MetricRefSide::Same,
    })
}

/// Compute the exact horizontal bounding box `(x_min, x_max)` of a glyph's `origin` geometry
/// (closed contours, stroked contours, and recursively transformed components).
///
/// Returns `None` for empty glyphs with no contours or non-empty components (such as `space`).
pub fn glyph_x_bounds(glyphs: &BTreeMap<String, Glyph>, glyph_name: &str) -> Option<(f64, f64)> {
    let mut stack = BTreeSet::new();
    let rect = glyph_bbox_recursive(glyphs, glyph_name, Affine::IDENTITY, &mut stack, 0)?;
    Some((rect.x0, rect.x1))
}

fn glyph_bbox_recursive(
    glyphs: &BTreeMap<String, Glyph>,
    glyph_name: &str,
    transform: Affine,
    stack: &mut BTreeSet<String>,
    depth: usize,
) -> Option<Rect> {
    if depth > 16 || !stack.insert(glyph_name.to_owned()) {
        return None;
    }
    let glyph = glyphs.get(glyph_name)?;
    let mut acc: Option<Rect> = None;
    let mut union = |rect: Rect| {
        acc = Some(match acc {
            Some(prev) => prev.union(rect),
            None => rect,
        });
    };

    for contour in &glyph.origin.contours {
        let is_unstroked_open = (contour.role == ContourRole::Open
            || contour.winding == Winding::Open)
            && contour.stroke.is_none();
        if is_unstroked_open {
            continue;
        }
        if let Some(path) = contour_to_bezpath(contour) {
            let transformed = transform * path;
            if !transformed.elements().is_empty() {
                union(transformed.bounding_box());
            }
        }
    }

    for comp in &glyph.origin.components {
        let comp_aff = Affine::new(comp.to_affine());
        if let Some(r) =
            glyph_bbox_recursive(glyphs, &comp.base, transform * comp_aff, stack, depth + 1)
        {
            union(r);
        }
    }

    stack.remove(glyph_name);
    acc
}

fn contour_to_bezpath(contour: &Contour) -> Option<BezPath> {
    if contour.segments.is_empty() {
        return None;
    }
    let mut path = BezPath::new();
    let mut start: Option<Point> = None;
    for seg in &contour.segments {
        match seg {
            Segment::Move { to, .. } => {
                let p = Point::new(to[0], to[1]);
                path.move_to(p);
                start = Some(p);
            }
            Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
                path.line_to(Point::new(to[0], to[1]));
            }
            Segment::Cubic { c1, c2, to, .. } => {
                path.curve_to(
                    Point::new(c1[0], c1[1]),
                    Point::new(c2[0], c2[1]),
                    Point::new(to[0], to[1]),
                );
            }
            Segment::Quad { controls, to, .. } => {
                push_quad_chain(&mut path, controls, Point::new(to[0], to[1]));
            }
            Segment::Close => {
                path.close_path();
            }
            Segment::CloseCubic { c1, c2 } => {
                if let Some(p0) = start {
                    path.curve_to(Point::new(c1[0], c1[1]), Point::new(c2[0], c2[1]), p0);
                }
                path.close_path();
            }
            Segment::CloseQuad { controls } => {
                if let Some(p0) = start {
                    push_quad_chain(&mut path, controls, p0);
                }
                path.close_path();
            }
            Segment::QuadRing { controls, .. } => {
                if controls.len() >= 2 {
                    let n = controls.len();
                    let mid = |a: [f64; 2], b: [f64; 2]| {
                        Point::new(0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]))
                    };
                    path.move_to(mid(controls[n - 1], controls[0]));
                    for i in 0..n {
                        let c = Point::new(controls[i][0], controls[i][1]);
                        let next_on = mid(controls[i], controls[(i + 1) % n]);
                        path.quad_to(c, next_on);
                    }
                    path.close_path();
                }
            }
        }
    }
    Some(path)
}

fn push_quad_chain(path: &mut BezPath, controls: &[[f64; 2]], end: Point) {
    if controls.is_empty() {
        path.line_to(end);
        return;
    }
    for i in 0..controls.len() - 1 {
        let c = Point::new(controls[i][0], controls[i][1]);
        let next = controls[i + 1];
        let implied = Point::new(0.5 * (c.x + next[0]), 0.5 * (c.y + next[1]));
        path.quad_to(c, implied);
    }
    let last = controls[controls.len() - 1];
    path.quad_to(Point::new(last[0], last[1]), end);
}

#[derive(Clone, Copy, Debug)]
struct GlyphInitialMetrics {
    width: f64,
    bounds: Option<(f64, f64)>,
}

impl GlyphInitialMetrics {
    fn lsb(self) -> Option<f64> {
        self.bounds.map(|(x0, _)| x0)
    }

    fn rsb(self) -> Option<f64> {
        self.bounds.map(|(_, x1)| self.width - x1)
    }

    fn ink_width(self) -> Option<f64> {
        self.bounds.map(|(x0, x1)| x1 - x0)
    }

    fn get(self, field: MetricField) -> Option<f64> {
        match field {
            MetricField::Lsb => self.lsb(),
            MetricField::Rsb => self.rsb(),
            MetricField::Width => Some(self.width),
        }
    }
}

type NodeKey = (String, MetricField);

struct MetricAnalysis {
    initial: BTreeMap<String, GlyphInitialMetrics>,
    explicit_exprs: BTreeMap<NodeKey, (String, MetricExpr, Option<NodeKey>)>,
    resolved: BTreeMap<NodeKey, f64>,
    diagnostics: Vec<Diagnostic>,
}

fn analyze_style_metrics(style_name: &str, glyphs: &BTreeMap<String, Glyph>) -> MetricAnalysis {
    let mut initial = BTreeMap::new();
    for (gname, glyph) in glyphs {
        initial.insert(
            gname.clone(),
            GlyphInitialMetrics {
                width: glyph.origin.width,
                bounds: glyph_x_bounds(glyphs, gname),
            },
        );
    }

    let mut explicit_exprs: BTreeMap<NodeKey, (String, MetricExpr, Option<NodeKey>)> =
        BTreeMap::new();
    let mut diagnostics = Vec::new();

    for (gname, glyph) in glyphs {
        let fields = [
            (MetricField::Lsb, glyph.origin.lsb_expr.as_deref()),
            (MetricField::Rsb, glyph.origin.rsb_expr.as_deref()),
            (MetricField::Width, glyph.origin.width_expr.as_deref()),
        ];
        for (field, maybe_raw) in fields {
            let Some(raw) = maybe_raw else {
                continue;
            };
            let path = format!(
                "{style_name}.glyphs.{gname}.origin.{}",
                field.expr_field_name()
            );
            if matches!(field, MetricField::Lsb | MetricField::Rsb)
                && initial[gname].bounds.is_none()
            {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    code: "invalid_metric_expr",
                    path,
                    message: format!(
                        "{} {raw:?} cannot be evaluated on empty glyph {gname:?}",
                        field.expr_field_name()
                    ),
                });
                continue;
            }
            let expr = match parse_metric_expr(raw) {
                Ok(e) => e,
                Err(msg) => {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "invalid_metric_expr",
                        path,
                        message: msg,
                    });
                    continue;
                }
            };
            let target = match expr.resolve_target(gname, field) {
                Ok(t) => t,
                Err(msg) => {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "invalid_metric_expr",
                        path,
                        message: msg,
                    });
                    continue;
                }
            };
            if let Some((ref ref_glyph, ref_field)) = target {
                let Some(ref_init) = initial.get(ref_glyph) else {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "invalid_metric_expr",
                        path,
                        message: format!(
                            "metric expression {raw:?} references unknown glyph {ref_glyph:?}"
                        ),
                    });
                    continue;
                };
                if matches!(ref_field, MetricField::Lsb | MetricField::Rsb)
                    && ref_init.bounds.is_none()
                {
                    diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "invalid_metric_expr",
                        path,
                        message: format!(
                            "metric expression {raw:?} references {} of empty glyph {ref_glyph:?}",
                            ref_field.label()
                        ),
                    });
                    continue;
                }
            }
            explicit_exprs.insert((gname.clone(), field), (raw.to_owned(), expr, target));
        }
    }

    // Build dependency graph over all active `(glyph, field)` nodes.
    let mut nodes: BTreeSet<NodeKey> = BTreeSet::new();
    let mut deps: BTreeMap<NodeKey, BTreeSet<NodeKey>> = BTreeMap::new();

    // Include every glyph that has at least one valid explicit expression, plus any referenced node.
    let mut active_glyphs: BTreeSet<String> = BTreeSet::new();
    for ((g, _), (_, _, target)) in &explicit_exprs {
        active_glyphs.insert(g.clone());
        if let Some((rg, _)) = target {
            active_glyphs.insert(rg.clone());
        }
    }
    for g in &active_glyphs {
        for f in [MetricField::Lsb, MetricField::Rsb, MetricField::Width] {
            nodes.insert((g.clone(), f));
        }
    }

    for node in &nodes {
        let (g, f) = node;
        let entry = deps.entry(node.clone()).or_default();
        if let Some((_, _, target)) = explicit_exprs.get(node) {
            if let Some(dep) = target {
                entry.insert(dep.clone());
            }
        } else {
            let has_lsb = explicit_exprs.contains_key(&(g.clone(), MetricField::Lsb));
            let has_rsb = explicit_exprs.contains_key(&(g.clone(), MetricField::Rsb));
            let has_width = explicit_exprs.contains_key(&(g.clone(), MetricField::Width));
            match f {
                MetricField::Width => {
                    if has_lsb {
                        entry.insert((g.clone(), MetricField::Lsb));
                    }
                    if has_rsb {
                        entry.insert((g.clone(), MetricField::Rsb));
                    }
                }
                MetricField::Rsb => {
                    if has_width {
                        entry.insert((g.clone(), MetricField::Width));
                    }
                    if has_width && has_lsb {
                        entry.insert((g.clone(), MetricField::Lsb));
                    }
                }
                MetricField::Lsb => {
                    if has_width && has_rsb {
                        entry.insert((g.clone(), MetricField::Width));
                        entry.insert((g.clone(), MetricField::Rsb));
                    }
                }
            }
        }
    }

    // Deterministic Kahn topological sort.
    let mut in_degree: BTreeMap<NodeKey, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<NodeKey, Vec<NodeKey>> = BTreeMap::new();
    for node in &nodes {
        let d = deps.get(node).map_or(0, BTreeSet::len);
        in_degree.insert(node.clone(), d);
        if let Some(node_deps) = deps.get(node) {
            for dep in node_deps {
                dependents
                    .entry(dep.clone())
                    .or_default()
                    .push(node.clone());
            }
        }
    }

    let mut ready: BTreeSet<NodeKey> = in_degree
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut eval_order = Vec::with_capacity(nodes.len());

    while let Some(u) = ready.pop_first() {
        eval_order.push(u.clone());
        if let Some(children) = dependents.get(&u) {
            for v in children {
                if let Some(deg) = in_degree.get_mut(v) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(v.clone());
                    }
                }
            }
        }
    }

    // Any unvisited explicit expression that can reach itself in `deps` is on a dependency cycle.
    let visited: BTreeSet<NodeKey> = eval_order.iter().cloned().collect();
    for (node, (raw, _, _)) in &explicit_exprs {
        if !visited.contains(node) && node_in_cycle(node, &deps) {
            let (gname, field) = node;
            diagnostics.push(Diagnostic {
                severity: Severity::Error,
                code: "metric_expr_cycle",
                path: format!(
                    "{style_name}.glyphs.{gname}.origin.{}",
                    field.expr_field_name()
                ),
                message: format!(
                    "metric expression {raw:?} on {gname}.{} participates in a dependency cycle",
                    field.label()
                ),
            });
        }
    }

    // Evaluate all acyclic nodes in topological order.
    let mut resolved: BTreeMap<NodeKey, f64> = BTreeMap::new();
    for node in &eval_order {
        let (g, f) = node;
        let init = initial[g];
        if let Some((_, expr, target)) = explicit_exprs.get(node) {
            let ref_val = match target {
                Some(dep) => resolved
                    .get(dep)
                    .copied()
                    .or_else(|| initial.get(&dep.0).and_then(|m| m.get(dep.1))),
                None => None,
            };
            if let Ok(val) = expr.evaluate(ref_val) {
                resolved.insert(node.clone(), val);
            }
        } else {
            let val = match f {
                MetricField::Lsb => {
                    let has_width = explicit_exprs.contains_key(&(g.clone(), MetricField::Width));
                    let has_rsb = explicit_exprs.contains_key(&(g.clone(), MetricField::Rsb));
                    if has_width && has_rsb {
                        match (
                            resolved.get(&(g.clone(), MetricField::Width)).copied(),
                            resolved.get(&(g.clone(), MetricField::Rsb)).copied(),
                            init.ink_width(),
                        ) {
                            (Some(w), Some(rsb), Some(ink)) => Some(w - ink - rsb),
                            _ => init.lsb(),
                        }
                    } else {
                        init.lsb()
                    }
                }
                MetricField::Rsb => {
                    let has_width = explicit_exprs.contains_key(&(g.clone(), MetricField::Width));
                    if has_width {
                        let w = resolved
                            .get(&(g.clone(), MetricField::Width))
                            .copied()
                            .unwrap_or(init.width);
                        let lsb = resolved
                            .get(&(g.clone(), MetricField::Lsb))
                            .copied()
                            .or_else(|| init.lsb());
                        match (lsb, init.ink_width()) {
                            (Some(l), Some(ink)) => Some(w - (l + ink)),
                            _ => init.rsb(),
                        }
                    } else {
                        init.rsb()
                    }
                }
                MetricField::Width => {
                    if let Some(ink) = init.ink_width() {
                        let lsb = resolved
                            .get(&(g.clone(), MetricField::Lsb))
                            .copied()
                            .or_else(|| init.lsb())
                            .unwrap_or(0.0);
                        let rsb = resolved
                            .get(&(g.clone(), MetricField::Rsb))
                            .copied()
                            .or_else(|| init.rsb())
                            .unwrap_or(0.0);
                        Some(lsb + ink + rsb)
                    } else {
                        Some(init.width)
                    }
                }
            };
            if let Some(v) = val {
                resolved.insert(node.clone(), v);
            }
        }
    }

    // Drift check: warn when stored numeric value differs from evaluated expression by > 1.0u.
    for (node, (raw, _, _)) in &explicit_exprs {
        let Some(&expected) = resolved.get(node) else {
            continue;
        };
        let (gname, field) = node;
        let Some(actual) = initial[gname].get(*field) else {
            continue;
        };
        let diff = (actual - expected).abs();
        if diff > 1.0 {
            diagnostics.push(Diagnostic {
                severity: Severity::Warning,
                code: "metric_expr_drift",
                path: format!(
                    "{style_name}.glyphs.{gname}.origin.{}",
                    field.expr_field_name()
                ),
                message: format!(
                    "stored {} ({actual:.2}) differs from {raw:?} (expected {expected:.2}, drift {diff:.2}u > 1.0u)",
                    field.label()
                ),
            });
        }
    }

    MetricAnalysis {
        initial,
        explicit_exprs,
        resolved,
        diagnostics,
    }
}

fn node_in_cycle(start: &NodeKey, deps: &BTreeMap<NodeKey, BTreeSet<NodeKey>>) -> bool {
    let mut stack: Vec<NodeKey> = deps
        .get(start)
        .map(|s| s.iter().cloned().collect())
        .unwrap_or_default();
    let mut seen: BTreeSet<NodeKey> = BTreeSet::new();
    while let Some(cur) = stack.pop() {
        if &cur == start {
            return true;
        }
        if !seen.insert(cur.clone()) {
            continue;
        }
        if let Some(nexts) = deps.get(&cur) {
            for n in nexts {
                stack.push(n.clone());
            }
        }
    }
    false
}

/// Validate all metric expressions (`lsb_expr`, `rsb_expr`, `width_expr`) across a style's glyphs,
/// appending `invalid_metric_expr`, `metric_expr_cycle`, and `metric_expr_drift` diagnostics.
pub fn validate_style_metric_expressions(
    style_name: &str,
    glyphs: &BTreeMap<String, Glyph>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let analysis = analyze_style_metrics(style_name, glyphs);
    diagnostics.extend(analysis.diagnostics);
}

/// Topologically evaluate `lsb_expr`, `rsb_expr`, and `width_expr` across a style's glyphs,
/// shifting contour/anchor/component `x` coordinates when `lsb_expr` changes `lsb` and updating
/// `origin.width` when `rsb_expr` or `width_expr` applies.
///
/// Atomic on error: returns `Err(...)` without mutating `glyphs` if any expression has invalid
/// syntax, references an unknown glyph, or participates in a dependency cycle.
pub fn sync_metric_expressions(
    glyphs: &mut BTreeMap<String, Glyph>,
) -> Result<MetricSyncReport, String> {
    let analysis = analyze_style_metrics("style", glyphs);
    if let Some(err) = analysis
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        return Err(format!("{} ({}): {}", err.code, err.path, err.message));
    }

    // Collect glyphs that actually carry at least one expression, ordered so component bases
    // are always shifted before composites referencing them.
    let mut active_set: BTreeSet<String> = BTreeSet::new();
    for (g, _) in analysis.explicit_exprs.keys() {
        active_set.insert(g.clone());
    }
    let ordered_glyphs = order_glyphs_bases_first(&active_set, glyphs);

    let mut report = MetricSyncReport {
        updated_glyphs: Vec::new(),
        evaluated_fields: analysis.explicit_exprs.len(),
    };

    for gname in ordered_glyphs {
        let init = analysis.initial[&gname];
        let mut changed = false;

        // Re-measure current bounds in case a referenced base component already shifted earlier in topological order.
        let cur_bounds = glyph_x_bounds(glyphs, &gname);

        let target_lsb = analysis
            .resolved
            .get(&(gname.clone(), MetricField::Lsb))
            .copied();
        let target_rsb = analysis
            .resolved
            .get(&(gname.clone(), MetricField::Rsb))
            .copied();
        let target_width = analysis
            .resolved
            .get(&(gname.clone(), MetricField::Width))
            .copied();

        let has_lsb_expr = analysis
            .explicit_exprs
            .contains_key(&(gname.clone(), MetricField::Lsb));
        let has_rsb_expr = analysis
            .explicit_exprs
            .contains_key(&(gname.clone(), MetricField::Rsb));
        let has_width_expr = analysis
            .explicit_exprs
            .contains_key(&(gname.clone(), MetricField::Width));

        let dx = if let Some((x_min, _)) = cur_bounds {
            if has_lsb_expr || (has_width_expr && has_rsb_expr) {
                target_lsb.map_or(0.0, |lsb| lsb - x_min)
            } else {
                0.0
            }
        } else {
            0.0
        };

        let glyph = glyphs.get_mut(&gname).expect("glyph present in style map");

        if dx.abs() > 1e-9 {
            for contour in &mut glyph.origin.contours {
                for seg in &mut contour.segments {
                    shift_segment_x(seg, dx);
                }
            }
            for anchor in glyph.origin.anchors.values_mut() {
                anchor[0] += dx;
            }
            for comp in &mut glyph.origin.components {
                if let Some(aff) = &mut comp.affine {
                    aff[4] += dx;
                } else {
                    comp.translate[0] += dx;
                }
            }
            changed = true;
        }

        let new_width = if has_width_expr {
            target_width.unwrap_or(init.width)
        } else if let Some((_, x_max)) = cur_bounds {
            let shifted_x_max = x_max + dx;
            if has_rsb_expr {
                shifted_x_max + target_rsb.unwrap_or(0.0)
            } else if has_lsb_expr {
                // Preserve existing RSB when only LSB changes.
                let old_rsb = glyph.origin.width - x_max;
                shifted_x_max + old_rsb
            } else {
                glyph.origin.width
            }
        } else {
            target_width.unwrap_or(glyph.origin.width)
        };

        if (new_width - glyph.origin.width).abs() > 1e-9 {
            glyph.origin.width = new_width;
            changed = true;
        }

        if changed {
            if glyph.origin.sha256.is_some() {
                glyph.origin.sha256 = Some(sha256_short(&glyph.origin)?);
            }
            report.updated_glyphs.push(gname);
        }
    }

    Ok(report)
}

/// Synchronize metric expressions across one named style (or all styles when `style` is `None`)
/// in a [`Document`].
pub fn sync_document_metric_expressions(
    doc: &mut Document,
    style: Option<&str>,
) -> Result<MetricSyncReport, String> {
    if !doc.styles.is_empty() {
        let mut combined = MetricSyncReport::default();
        match style {
            Some(name) => {
                let s = doc
                    .styles
                    .get_mut(name)
                    .ok_or_else(|| format!("style {name:?} not found"))?;
                return sync_metric_expressions(&mut s.glyphs);
            }
            None => {
                for s in doc.styles.values_mut() {
                    let rep = sync_metric_expressions(&mut s.glyphs)?;
                    combined.updated_glyphs.extend(rep.updated_glyphs);
                    combined.evaluated_fields += rep.evaluated_fields;
                }
            }
        }
        Ok(combined)
    } else {
        if let Some(name) = style
            && name != "default"
        {
            return Err(format!("style {name:?} not found"));
        }
        sync_metric_expressions(&mut doc.glyphs)
    }
}

fn order_glyphs_bases_first(
    active: &BTreeSet<String>,
    glyphs: &BTreeMap<String, Glyph>,
) -> Vec<String> {
    let mut in_deg: BTreeMap<String, usize> = BTreeMap::new();
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for g in active {
        let mut bases = BTreeSet::new();
        if let Some(glyph) = glyphs.get(g) {
            for comp in &glyph.origin.components {
                if comp.base != *g && active.contains(&comp.base) {
                    bases.insert(comp.base.clone());
                }
            }
        }
        in_deg.insert(g.clone(), bases.len());
        for base in bases {
            children.entry(base).or_default().push(g.clone());
        }
    }
    let mut ready: BTreeSet<String> = in_deg
        .iter()
        .filter(|&(_, &d)| d == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut out = Vec::with_capacity(active.len());
    while let Some(u) = ready.pop_first() {
        out.push(u.clone());
        if let Some(ch) = children.get(&u) {
            for v in ch {
                if let Some(d) = in_deg.get_mut(v) {
                    *d -= 1;
                    if *d == 0 {
                        ready.insert(v.clone());
                    }
                }
            }
        }
    }
    // Fallback for any cyclic component references: append remaining in deterministic order.
    for g in active {
        if !out.contains(g) {
            out.push(g.clone());
        }
    }
    out
}

fn shift_segment_x(seg: &mut Segment, dx: f64) {
    match seg {
        Segment::Move { to, .. } | Segment::Line { to, .. } | Segment::Hyper { to, .. } => {
            to[0] += dx;
        }
        Segment::Cubic { c1, c2, to, .. } => {
            c1[0] += dx;
            c2[0] += dx;
            to[0] += dx;
        }
        Segment::Quad { controls, to, .. } => {
            for c in controls {
                c[0] += dx;
            }
            to[0] += dx;
        }
        Segment::Close => {}
        Segment::CloseCubic { c1, c2 } => {
            c1[0] += dx;
            c2[0] += dx;
        }
        Segment::CloseQuad { controls } | Segment::QuadRing { controls, .. } => {
            for c in controls {
                c[0] += dx;
            }
        }
    }
}
