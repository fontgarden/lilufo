//! Glyph records, topology-once `origin`, causal zero-duplication segments,
//! compatible coordinate `samples`, sparse `deltas`, `VARC`, `variants`, `evidence`, and `proposals`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::{Value, json};

use super::axes::{CoordMap, LocationSpec};
use super::hoi::Trajectory;
use super::ops::EditOp;

/// Workflow review state, strictly distinct from visual `mark_color`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GlyphStatus {
    #[default]
    Draft,
    NeedsReview,
    NeedsRevision,
    Approved,
    Locked,
}

impl GlyphStatus {
    /// Whether automated agents must stage `proposals` rather than mutating this glyph directly.
    pub fn is_protected(self) -> bool {
        matches!(self, Self::Approved | Self::Locked)
    }
}

/// Smoothness intent at an on-curve node join.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SmoothKind {
    #[default]
    Corner,
    G1,
    G2,
}

/// Tangent lock constraint at an on-curve node (`"h"`, `"v"`, or explicit angle in degrees).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TangentConstraint {
    Axis(TangentAxis),
    Degrees(f64),
}

/// Horizontal or vertical tangent lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TangentAxis {
    #[serde(rename = "h")]
    Horizontal,
    #[serde(rename = "v")]
    Vertical,
}

/// Optional attributes attached to an on-curve segment endpoint in `origin`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NodeAttrs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smooth: Option<SmoothKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangent: Option<TangentConstraint>,
}

impl NodeAttrs {
    pub fn is_empty(&self) -> bool {
        self.smooth.is_none() && self.tangent.is_none()
    }
}

/// Causal zero-duplication contour segment tuple (spec §7.2).
///
/// Serializes as a compact 1-line JSON array:
/// - `["M", "bottom", [288, -12], {"smooth": "g2", "tangent": "h"}]`
/// - `["L", "bar_end", [516, 232]]`
/// - `["Q", "mid", [cx, cy], ..., [x, y], ...]`
/// - `["C", "right", [452, -12], [536, 104], [536, 264], {"smooth": "g2", "tangent": "v"}]`
/// - `["H", "arch", [288, 540]]`
/// - `["Z"]` (line close), `["ZC", [c1x, c1y], [c2x, c2y]]` (cubic close), or `["ZQ", [cx, cy], ...]` (quadratic close)
/// - `["Q_RING", "ring0", [[cx0, cy0], [cx1, cy1], ...]]`
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Move {
        id: String,
        to: [f64; 2],
        attrs: Option<NodeAttrs>,
    },
    Line {
        id: String,
        to: [f64; 2],
        attrs: Option<NodeAttrs>,
    },
    Quad {
        id: String,
        controls: Vec<[f64; 2]>,
        to: [f64; 2],
        attrs: Option<NodeAttrs>,
    },
    Cubic {
        id: String,
        c1: [f64; 2],
        c2: [f64; 2],
        to: [f64; 2],
        attrs: Option<NodeAttrs>,
    },
    Hyper {
        id: String,
        to: [f64; 2],
        attrs: Option<NodeAttrs>,
    },
    /// Straight-line close back to `Move` without repeating `[x0, y0]`.
    Close,
    /// Cubic Bézier close back to `Move` (`"ZC"`) without repeating `[x0, y0]`.
    CloseCubic { c1: [f64; 2], c2: [f64; 2] },
    /// Quadratic Bézier / TrueType implied-midpoint close back to `Move` (`"ZQ"`).
    CloseQuad { controls: Vec<[f64; 2]> },
    /// Pure off-curve TrueType quadratic loop (zero explicit on-curve points).
    QuadRing { id: String, controls: Vec<[f64; 2]> },
}

impl Segment {
    /// Coordinate key used in topology-once `sample.contours[contour_id]`.
    pub fn sample_key(&self) -> Option<&str> {
        match self {
            Self::Move { id, .. }
            | Self::Line { id, .. }
            | Self::Quad { id, .. }
            | Self::Cubic { id, .. }
            | Self::Hyper { id, .. }
            | Self::QuadRing { id, .. } => Some(id.as_str()),
            Self::CloseCubic { .. } => Some("Z"),
            Self::CloseQuad { controls } if !controls.is_empty() => Some("Z"),
            Self::Close | Self::CloseQuad { .. } => None,
        }
    }

    /// Expected number of `[x, y]` coordinate pairs in a compatible sample row for this segment.
    pub fn sample_arity(&self) -> usize {
        match self {
            Self::Move { .. } | Self::Line { .. } | Self::Hyper { .. } => 1,
            Self::Quad { controls, .. } => controls.len() + 1,
            Self::Cubic { .. } => 3,
            Self::Close => 0,
            Self::CloseCubic { .. } => 2,
            Self::CloseQuad { controls } | Self::QuadRing { controls, .. } => controls.len(),
        }
    }

    /// Extract all coordinate pairs `[x, y]` owned by this segment in canonical order.
    pub fn coords(&self) -> Vec<[f64; 2]> {
        match self {
            Self::Move { to, .. } | Self::Line { to, .. } | Self::Hyper { to, .. } => vec![*to],
            Self::Quad { controls, to, .. } => {
                let mut out = controls.clone();
                out.push(*to);
                out
            }
            Self::Cubic { c1, c2, to, .. } => vec![*c1, *c2, *to],
            Self::Close => vec![],
            Self::CloseCubic { c1, c2 } => vec![*c1, *c2],
            Self::CloseQuad { controls } | Self::QuadRing { controls, .. } => controls.clone(),
        }
    }

    /// On-curve endpoint coordinate, if this segment defines an explicit on-curve node.
    pub fn on_curve(&self) -> Option<(&str, [f64; 2])> {
        match self {
            Self::Move { id, to, .. }
            | Self::Line { id, to, .. }
            | Self::Quad { id, to, .. }
            | Self::Cubic { id, to, .. }
            | Self::Hyper { id, to, .. } => Some((id.as_str(), *to)),
            Self::Close
            | Self::CloseCubic { .. }
            | Self::CloseQuad { .. }
            | Self::QuadRing { .. } => None,
        }
    }

    /// Node attributes if present.
    pub fn attrs(&self) -> Option<&NodeAttrs> {
        match self {
            Self::Move { attrs, .. }
            | Self::Line { attrs, .. }
            | Self::Quad { attrs, .. }
            | Self::Cubic { attrs, .. }
            | Self::Hyper { attrs, .. } => attrs.as_ref(),
            Self::Close
            | Self::CloseCubic { .. }
            | Self::CloseQuad { .. }
            | Self::QuadRing { .. } => None,
        }
    }
}

impl JsonSchema for Segment {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Segment".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let pt = json!({
            "type": "array",
            "prefixItems": [{"type": "number"}, {"type": "number"}],
            "items": false,
            "minItems": 2,
            "maxItems": 2
        });
        let attrs = json!({
            "type": "object",
            "properties": {
                "smooth": {"enum": ["corner", "g1", "g2"]},
                "tangent": {"oneOf": [{"enum": ["h", "v"]}, {"type": "number"}]}
            },
            "additionalProperties": false
        });
        let node_id = json!({
            "type": "string",
            "pattern": "^[A-Za-z_][A-Za-z0-9_]*$",
            "not": {"enum": ["Z", "ZC", "ZQ"]}
        });
        schemars::json_schema!({
            "description": "Causal zero-duplication contour segment tuple: M, L, Q, C, H, Z, ZC, ZQ, or Q_RING.",
            "oneOf": [
                {
                    "type": "array",
                    "prefixItems": [{"enum": ["M", "L", "H"]}, node_id, pt, attrs],
                    "minItems": 3,
                    "maxItems": 4,
                    "items": false
                },
                {
                    "type": "array",
                    "prefixItems": [{"const": "C"}, node_id, pt, pt, pt, attrs],
                    "minItems": 5,
                    "maxItems": 6,
                    "items": false
                },
                {
                    "type": "array",
                    "prefixItems": [{"const": "Q"}, node_id, pt, pt],
                    "minItems": 4,
                    "items": {"oneOf": [pt, attrs]}
                },
                {
                    "type": "array",
                    "prefixItems": [{"const": "Z"}],
                    "minItems": 1,
                    "maxItems": 1,
                    "items": false
                },
                {
                    "type": "array",
                    "prefixItems": [{"const": "ZC"}, pt, pt],
                    "minItems": 3,
                    "maxItems": 3,
                    "items": false
                },
                {
                    "type": "array",
                    "prefixItems": [{"const": "ZQ"}, pt],
                    "minItems": 2,
                    "items": pt
                },
                {
                    "type": "array",
                    "prefixItems": [
                        {"const": "Q_RING"},
                        node_id,
                        {"type": "array", "minItems": 2, "items": pt}
                    ],
                    "minItems": 3,
                    "maxItems": 3,
                    "items": false
                }
            ]
        })
    }
}

impl Serialize for Segment {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut items: Vec<Value> = Vec::new();
        match self {
            Self::Move { id, to, attrs } => {
                items.push(json!("M"));
                items.push(json!(id));
                items.push(json!(to));
                if let Some(a) = attrs.as_ref().filter(|a| !a.is_empty()) {
                    items.push(serde_json::to_value(a).map_err(serde::ser::Error::custom)?);
                }
            }
            Self::Line { id, to, attrs } => {
                items.push(json!("L"));
                items.push(json!(id));
                items.push(json!(to));
                if let Some(a) = attrs.as_ref().filter(|a| !a.is_empty()) {
                    items.push(serde_json::to_value(a).map_err(serde::ser::Error::custom)?);
                }
            }
            Self::Quad {
                id,
                controls,
                to,
                attrs,
            } => {
                items.push(json!("Q"));
                items.push(json!(id));
                for c in controls {
                    items.push(json!(c));
                }
                items.push(json!(to));
                if let Some(a) = attrs.as_ref().filter(|a| !a.is_empty()) {
                    items.push(serde_json::to_value(a).map_err(serde::ser::Error::custom)?);
                }
            }
            Self::Cubic {
                id,
                c1,
                c2,
                to,
                attrs,
            } => {
                items.push(json!("C"));
                items.push(json!(id));
                items.push(json!(c1));
                items.push(json!(c2));
                items.push(json!(to));
                if let Some(a) = attrs.as_ref().filter(|a| !a.is_empty()) {
                    items.push(serde_json::to_value(a).map_err(serde::ser::Error::custom)?);
                }
            }
            Self::Hyper { id, to, attrs } => {
                items.push(json!("H"));
                items.push(json!(id));
                items.push(json!(to));
                if let Some(a) = attrs.as_ref().filter(|a| !a.is_empty()) {
                    items.push(serde_json::to_value(a).map_err(serde::ser::Error::custom)?);
                }
            }
            Self::Close => {
                items.push(json!("Z"));
            }
            Self::CloseCubic { c1, c2 } => {
                items.push(json!("ZC"));
                items.push(json!(c1));
                items.push(json!(c2));
            }
            Self::CloseQuad { controls } => {
                items.push(json!("ZQ"));
                for c in controls {
                    items.push(json!(c));
                }
            }
            Self::QuadRing { id, controls } => {
                items.push(json!("Q_RING"));
                items.push(json!(id));
                items.push(json!(controls));
            }
        }
        items.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Segment {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items: Vec<Value> = Vec::deserialize(deserializer)?;
        let Some(op) = items.first().and_then(Value::as_str) else {
            return Err(de::Error::custom(
                "segment must start with an operator string",
            ));
        };
        let parse_pt = |val: &Value| -> Result<[f64; 2], D::Error> {
            serde_json::from_value(val.clone()).map_err(de::Error::custom)
        };
        let parse_attrs = |val: Option<&Value>| -> Result<Option<NodeAttrs>, D::Error> {
            match val {
                Some(v) if v.is_object() => Ok(Some(
                    serde_json::from_value(v.clone()).map_err(de::Error::custom)?,
                )),
                Some(_) => Err(de::Error::custom("expected node attributes object")),
                None => Ok(None),
            }
        };
        let need_id = |val: Option<&Value>| -> Result<String, D::Error> {
            val.and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| de::Error::custom(format!("segment {op} requires string node id")))
        };

        match op {
            "M" => {
                if !(3..=4).contains(&items.len()) {
                    return Err(de::Error::custom("M segment expects 3 or 4 items"));
                }
                Ok(Self::Move {
                    id: need_id(items.get(1))?,
                    to: parse_pt(&items[2])?,
                    attrs: parse_attrs(items.get(3))?,
                })
            }
            "L" => {
                if !(3..=4).contains(&items.len()) {
                    return Err(de::Error::custom("L segment expects 3 or 4 items"));
                }
                Ok(Self::Line {
                    id: need_id(items.get(1))?,
                    to: parse_pt(&items[2])?,
                    attrs: parse_attrs(items.get(3))?,
                })
            }
            "H" => {
                if !(3..=4).contains(&items.len()) {
                    return Err(de::Error::custom("H segment expects 3 or 4 items"));
                }
                Ok(Self::Hyper {
                    id: need_id(items.get(1))?,
                    to: parse_pt(&items[2])?,
                    attrs: parse_attrs(items.get(3))?,
                })
            }
            "C" => {
                if !(5..=6).contains(&items.len()) {
                    return Err(de::Error::custom("C segment expects 5 or 6 items"));
                }
                Ok(Self::Cubic {
                    id: need_id(items.get(1))?,
                    c1: parse_pt(&items[2])?,
                    c2: parse_pt(&items[3])?,
                    to: parse_pt(&items[4])?,
                    attrs: parse_attrs(items.get(5))?,
                })
            }
            "Q" => {
                let has_attrs = items.last().is_some_and(Value::is_object);
                let end = if has_attrs {
                    items.len() - 1
                } else {
                    items.len()
                };
                if end < 4 {
                    return Err(de::Error::custom(
                        "Q segment needs id, >=1 control, and endpoint",
                    ));
                }
                let id = need_id(items.get(1))?;
                let mut controls = Vec::with_capacity(end - 3);
                for v in &items[2..end - 1] {
                    controls.push(parse_pt(v)?);
                }
                let to = parse_pt(&items[end - 1])?;
                let attrs = if has_attrs {
                    parse_attrs(items.last())?
                } else {
                    None
                };
                Ok(Self::Quad {
                    id,
                    controls,
                    to,
                    attrs,
                })
            }
            "Z" => {
                if items.len() == 1 {
                    Ok(Self::Close)
                } else if items.len() == 3 {
                    // Legacy v0.1-draft shorthand `["Z", c1, c2]` -> cubic close.
                    Ok(Self::CloseCubic {
                        c1: parse_pt(&items[1])?,
                        c2: parse_pt(&items[2])?,
                    })
                } else {
                    let mut controls = Vec::with_capacity(items.len() - 1);
                    for v in &items[1..] {
                        controls.push(parse_pt(v)?);
                    }
                    Ok(Self::CloseQuad { controls })
                }
            }
            "ZC" => {
                if items.len() != 3 {
                    return Err(de::Error::custom("ZC segment expects [\"ZC\", c1, c2]"));
                }
                Ok(Self::CloseCubic {
                    c1: parse_pt(&items[1])?,
                    c2: parse_pt(&items[2])?,
                })
            }
            "ZQ" => {
                if items.len() < 2 {
                    return Err(de::Error::custom(
                        "ZQ segment requires at least 1 off-curve control",
                    ));
                }
                let mut controls = Vec::with_capacity(items.len() - 1);
                for v in &items[1..] {
                    controls.push(parse_pt(v)?);
                }
                Ok(Self::CloseQuad { controls })
            }
            "Q_RING" => {
                if items.len() != 3 {
                    return Err(de::Error::custom(
                        "Q_RING expects [\"Q_RING\", id, [[x,y], ...]]",
                    ));
                }
                let id = need_id(items.get(1))?;
                let controls: Vec<[f64; 2]> =
                    serde_json::from_value(items[2].clone()).map_err(de::Error::custom)?;
                if controls.len() < 2 {
                    return Err(de::Error::custom(
                        "Q_RING requires at least 2 off-curve controls",
                    ));
                }
                Ok(Self::QuadRing { id, controls })
            }
            other => Err(de::Error::custom(format!(
                "unknown segment operator {other:?}"
            ))),
        }
    }
}

/// Role of a contour in Canonical Contour Normal Form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContourRole {
    #[default]
    Outer,
    Counter,
    Open,
}

/// Contour winding direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Winding {
    #[default]
    Ccw,
    Cw,
    Open,
}

/// Line cap style at open contour endpoints when expanding a live stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeCap {
    Butt,
    #[default]
    Round,
    Square,
}

/// Corner join style when expanding a live stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeJoin {
    #[default]
    Round,
    Miter,
    Bevel,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Live non-destructive stroke specification attached to a contour or style default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StrokeSpec {
    /// When `true`, inherit unset fields from `style.default_stroke` (and `style.stroke_samples`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub inherit: bool,
    /// Primary horizontal stroke width in font units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    /// Optional perpendicular nib height in font units (defaults to `width` for a circular pen).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Nib rotation angle in degrees counter-clockwise (default `0.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    /// Offset placement relative to the path: `-1.0` left/inside, `0.0` center, `+1.0` right/outside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    /// Cap at the start of an open contour (defaults to `cap`, then `round`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_cap: Option<StrokeCap>,
    /// Cap at the end of an open contour (defaults to `cap`, then `round`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_cap: Option<StrokeCap>,
    /// Shorthand cap applied to both start and end when `start_cap`/`end_cap` are omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<StrokeCap>,
    /// Corner join style (`round`, `miter`, `bevel`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<StrokeJoin>,
    /// Miter limit ratio when `join == miter` (default `4.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub miter_limit: Option<f64>,
    /// Whether self-intersections and overlapping strokes should be unioned during expansion (default `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_overlap: Option<bool>,
}

/// Per-contour stroke overrides inside a variation [`Sample`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContourStrokeOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
}

/// Fully resolved stroke parameters for rendering or expansion at a designspace location.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ResolvedStroke {
    pub width: f64,
    pub height: f64,
    pub angle: f64,
    pub position: f64,
    pub start_cap: StrokeCap,
    pub end_cap: StrokeCap,
    pub join: StrokeJoin,
    pub miter_limit: f64,
    pub remove_overlap: bool,
}

impl StrokeSpec {
    /// Resolve this stroke spec against an optional evaluated style default stroke.
    /// Returns `None` if neither specifies a positive width.
    pub fn resolve(&self, style_default: Option<&ResolvedStroke>) -> Option<ResolvedStroke> {
        let base = self.inherit.then_some(style_default).flatten();
        let width = self
            .width
            .or_else(|| base.map(|b| b.width))
            .filter(|w| w.is_finite() && *w > 0.0)?;
        let height = self
            .height
            .or_else(|| {
                if self.width.is_some() {
                    Some(width)
                } else {
                    base.map(|b| b.height)
                }
            })
            .unwrap_or(width);
        let angle = self.angle.or_else(|| base.map(|b| b.angle)).unwrap_or(0.0);
        let position = self
            .position
            .or_else(|| base.map(|b| b.position))
            .unwrap_or(0.0);
        let start_cap = self
            .start_cap
            .or(self.cap)
            .or_else(|| base.map(|b| b.start_cap))
            .unwrap_or(StrokeCap::Round);
        let end_cap = self
            .end_cap
            .or(self.cap)
            .or_else(|| base.map(|b| b.end_cap))
            .unwrap_or(StrokeCap::Round);
        let join = self
            .join
            .or_else(|| base.map(|b| b.join))
            .unwrap_or(StrokeJoin::Round);
        let miter_limit = self
            .miter_limit
            .or_else(|| base.map(|b| b.miter_limit))
            .unwrap_or(4.0);
        let remove_overlap = self
            .remove_overlap
            .or_else(|| base.map(|b| b.remove_overlap))
            .unwrap_or(true);
        Some(ResolvedStroke {
            width,
            height,
            angle,
            position,
            start_cap,
            end_cap,
            join,
            miter_limit,
            remove_overlap,
        })
    }
}

/// One contour declared in `origin`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Contour {
    pub id: String,
    #[serde(default)]
    pub role: ContourRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub winding: Winding,
    /// Optional non-destructive live stroke attached to this contour (open or closed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<StrokeSpec>,
    pub segments: Vec<Segment>,
}

/// Decomposed OpenType `VARC` component placement.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VarcComponent {
    pub id: String,
    pub base: String,
    #[serde(default)]
    pub translate: [f64; 2],
    #[serde(default)]
    pub rotate: f64,
    #[serde(default = "default_scale")]
    pub scale: [f64; 2],
    #[serde(default)]
    pub skew: [f64; 2],
    #[serde(default)]
    pub center: [f64; 2],
    /// Optional raw 2x3 UFO affine matrix `[xx, xy, yx, yy, dx, dy]` for lossless legacy import.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affine: Option<[f64; 6]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub location: CoordMap,
    /// Optional TrueType `glyf` composite flags preserved for 0-drift dormant font rebuilds
    /// (`"use_my_metrics"`, `"round_xy_to_grid"`, `"overlap_compound"`, `"unscaled_component_offset"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glyf_flags: Vec<String>,
}

impl VarcComponent {
    /// Convert this component's placement into a PostScript/UFO 2x3 affine matrix `[xx, xy, yx, yy, dx, dy]`
    /// where `x' = xx*x + yx*y + dx` and `y' = xy*x + yy*y + dy`.
    ///
    /// Follows the normative OpenType `VARC` / `fontTools.misc.transform.DecomposedTransform` order:
    /// `T(tx + cx, ty + cy) * R(rotate_deg) * S(sx, sy) * K(skew_x_deg, skew_y_deg) * T(-cx, -cy)`.
    pub fn to_affine(&self) -> [f64; 6] {
        if let Some(m) = self.affine {
            return m;
        }
        let rad = self.rotate.to_radians();
        let (sin_r, cos_r) = rad.sin_cos();
        let sx = self.scale[0];
        let sy = self.scale[1];
        let tan_kx = self.skew[0].to_radians().tan();
        let tan_ky = self.skew[1].to_radians().tan();
        // A = S(sx, sy) * K(kx, ky) = [[sx, sx * tan_kx], [sy * tan_ky, sy]]
        let a00 = sx;
        let a01 = sx * tan_kx;
        let a10 = sy * tan_ky;
        let a11 = sy;
        // L = R(theta) * A = [[xx, yx], [xy, yy]]
        let xx = cos_r * a00 - sin_r * a10;
        let yx = cos_r * a01 - sin_r * a11;
        let xy = sin_r * a00 + cos_r * a10;
        let yy = sin_r * a01 + cos_r * a11;
        let cx = self.center[0];
        let cy = self.center[1];
        let dx = self.translate[0] + cx - (xx * cx + yx * cy);
        let dy = self.translate[1] + cy - (xy * cx + yy * cy);
        [xx, xy, yx, yy, dx, dy]
    }
}

fn default_scale() -> [f64; 2] {
    [1.0, 1.0]
}

/// Optional constructive or neural geometry recipe paired with authoritative lowered `contours`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConstructionRecipe {
    /// `"svg_path"`, `"primitives"`, `"skeleton_stroke"`, `"hyperbezier"`, `"varc_graph"`, `"neural"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_sha256: Option<String>,
    /// Arbitrary typed recipe payload (SVG `d` string, CSG ops, neural asset pointer + inputs).
    #[serde(flatten)]
    pub payload: BTreeMap<String, Value>,
}

/// Calibrated specimen crop reference grounding a glyph to a sheet in `specimens.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceRef {
    pub sheet: String,
    pub line: String,
    /// Bounding box `[x, y, width, height]` in image pixel coordinates.
    pub crop_px: [f64; 4],
    /// Glyph origin `(0, 0)` in image pixel coordinates on the line's baseline.
    pub origin_px: [f64; 2],
    #[serde(default = "default_one")]
    pub weight: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_iou: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_iou: Option<f64>,
}

fn default_one() -> f64 {
    1.0
}

/// Authoritative base geometry and topology of a glyph (`origin`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OriginSample {
    #[serde(default, skip_serializing_if = "LocationSpec::is_empty")]
    pub at: LocationSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsb_expr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rsb_expr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_expr: Option<String>,
    /// Optional vertical CJKV advance (`vmtx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_advance: Option<f64>,
    /// Optional vertical CJKV origin (`VORG`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_origin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tsb_expr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bsb_expr: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<String, [f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<VarcComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub construction: Option<ConstructionRecipe>,
    #[serde(default)]
    pub contours: Vec<Contour>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

/// Sub-glyph sparse overrides / deltas relative to the interpolated variation field.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SparseDeltas {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_advance: Option<f64>,
    /// Node or handle deltas keyed by `"<contour>.<node>"`, `"<contour>.<node>.in"`, or `"<contour>.<node>.out"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<String, [f64; 2]>,
    /// Anchor deltas keyed by anchor name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<String, [f64; 2]>,
}

/// Sample interpolation role.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleInterpolation {
    /// Standard OpenType `gvar` peak / linear variation sample.
    #[default]
    LinearPeak,
    /// Smooth $C^1/C^2$ Higher-Order pass-through target drawing.
    HoiPassThrough,
}

/// A variation sample at a designspace location (either topology-once coordinate map or sparse `deltas`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Sample {
    pub id: String,
    pub at: LocationSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_interp")]
    pub interpolation: SampleInterpolation,
    /// Optional explicit OpenType support tent `{axis: [min, peak, max]}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub support: BTreeMap<String, [f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_advance: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<String, [f64; 2]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, VarcComponent>,
    /// Topology-once coordinate rows: `contour_id -> segment_key -> [[x, y], ...]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub contours: BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>,
    /// Optional per-contour stroke overrides at this location (`contour_id -> override`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub strokes: BTreeMap<String, ContourStrokeOverride>,
    /// Optional per-sample mark color override (`#RRGGBB` or `#RRGGBBAA`), inheriting `glyph.mark_color` when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_color: Option<String>,
    /// Sparse regional overrides / deltas (avoiding duplicating untouched contours).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deltas: Option<SparseDeltas>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

fn is_default_interp(v: &SampleInterpolation) -> bool {
    *v == SampleInterpolation::LinearPeak
}

/// Condition-gated alternate topology (`GSUB` `FeatureVariations` / `VARC`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Variant {
    pub id: String,
    /// Axis condition ranges `{axis: [min, max]}`.
    pub when: BTreeMap<String, [f64; 2]>,
    pub origin: OriginSample,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<Sample>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trajectories: Vec<Trajectory>,
}

/// Revision-guarded inline candidate proposal (ignored by default production builds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Proposal {
    pub target: String,
    pub base_sha256: String,
    pub author: String,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<EditOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<Sample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<OriginSample>,
}

/// Complete autonomous glyph record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Glyph {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unicodes: Vec<String>,
    /// Optional Unicode Variation Sequences (`cmap` Format 14): `[["U+2600", "U+FE0F"], ...]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variation_sequences: Vec<[String; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Explicit OpenType `GDEF` class (`"base"`, `"ligature"`, `"mark"`, `"component"`),
    /// corresponding to UFO 3 `public.openTypeCategories`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opentype_category: Option<String>,
    #[serde(default = "default_true")]
    pub export: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_key: Option<String>,
    #[serde(default)]
    pub status: GlyphStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_axes: Vec<super::axes::Axis>,
    pub origin: OriginSample,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<Sample>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trajectories: Vec<Trajectory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<EvidenceRef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proposals: BTreeMap<String, Proposal>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

fn default_true() -> bool {
    true
}
