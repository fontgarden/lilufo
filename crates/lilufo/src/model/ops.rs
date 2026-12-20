//! Strict `response_schema`-compatible semantic edit operations (`ops` protocol).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which side of an on-curve node's cubic handle to scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleSide {
    In,
    Out,
    Both,
}

/// One flat, syntax-safe semantic mutation targeting stable IDs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOp {
    /// Translate an on-curve node by `(dx, dy)`, optionally carrying attached cubic handles.
    MoveNode {
        contour: String,
        node: String,
        dx: f64,
        dy: f64,
        #[serde(default = "default_true")]
        carry_handles: bool,
    },
    /// Scale a cubic handle's length along its current tangent direction (zero kink risk).
    ScaleHandle {
        contour: String,
        node: String,
        side: HandleSide,
        ratio: f64,
    },
    /// Adjust advance width and/or shift all geometry by `lsb_delta` + expand width by `lsb_delta + rsb_delta`.
    SetMetrics {
        #[serde(default)]
        lsb_delta: f64,
        #[serde(default)]
        rsb_delta: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f64>,
    },
    /// Create or update an anchor coordinate.
    SetAnchor { name: String, x: f64, y: f64 },
    /// Create or update a decomposed `VARC` component by `component.id`.
    SetComponent {
        component: super::glyph::VarcComponent,
    },
    /// Create or update a glyph HOI trajectory by `trajectory.id`.
    SetTrajectory { trajectory: super::hoi::Trajectory },
    /// Snap cubic handles of a contour to satisfy declared `"tangent": "h" | "v"` constraints.
    EnforceConstraints { contour: String },
}

fn default_true() -> bool {
    true
}

/// Atomic hash-guarded mutation batch emitted by an agent or CLI tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditBatch {
    /// Optional style key (`"upright"`, `"italic"`); defaults to the first/root style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub glyph: String,
    /// `"origin"` or a `sample.id` (for example `"bold"`).
    pub target: String,
    /// Required SHA-256 precondition matching the read layer's canonical content hash.
    pub base_sha256: String,
    pub ops: Vec<EditOp>,
}
