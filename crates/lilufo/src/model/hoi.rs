//! Higher-Order Interpolation (HOI) trajectories, multi-axis deviation math,
//! circular-arc lowering, and OpenType `avar` v2 / `sampled_gvar` solvers.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::axes::LocationSpec;

/// Coordinate frame in which HOI trajectory controls are authored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrajectoryFrame {
    /// Absolute font-unit coordinates `[x, y]`.
    #[default]
    World,
    /// Relative to the chord `P0 -> P1`: `[along_fraction, perpendicular_units]`.
    /// Losslessly interconvertible with Glyphs 4 `nodeAttr.hoi` and scales across orthogonal axes.
    Chord,
}

/// How connected off-curve outline handles move when their parent on-curve node follows a curved trajectory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandlePolicy {
    /// Connected incoming/outgoing cubic handles inherit the parent node's nonlinear displacement.
    #[default]
    FollowNode,
    /// Connected handles scale and rotate proportionally to each adjacent segment's new chord
    /// (preserving smooth drawn-stroke retractions and locked H/V tangents without manual `.in`/`.out`).
    ProportionalChord,
    /// Connected handles rotate around the parent node along the circular-arc rotation angle.
    RotateWithTangent,
    /// Handles are controlled by explicit separate `.in`/`.out` trajectory targets.
    Explicit,
}

/// Spatial trajectory shape over an axis span.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrajectoryCurve {
    /// Quadratic Bernstein Bézier curve: 1 control point per target node/anchor/component.
    QuadraticBezier {
        controls: BTreeMap<String, [f64; 2]>,
    },
    /// Cubic Bernstein Bézier curve: 2 control points per target node/anchor/component.
    CubicBezier {
        controls: BTreeMap<String, [[f64; 2]; 2]>,
    },
    /// Circular arc around `center` preventing midpoint shrinkage of rotating strokes.
    CircularArc {
        center: [f64; 2],
        /// `"cw"` or `"ccw"`.
        direction: String,
        /// Optional explicit sweep angle in degrees (required when sweeping > 180 deg or full 360 deg where `P0 == P1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sweep_deg: Option<f64>,
    },
}

/// Temporal progression / easing `s(t)` along a trajectory span.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TrajectoryTiming {
    /// Named preset: `"linear"`, `"ease_in"`, `"ease_out"`, `"ease_in_out"`.
    #[default]
    Linear,
    Preset(String),
    /// 1D cubic timing curve `(0,0) -> p1 -> p2 -> (1,1)` evaluated by Newton-Raphson.
    Cubic1d {
        kind: String,
        p1: [f64; 2],
        p2: [f64; 2],
    },
}

impl TrajectoryTiming {
    /// Evaluate eased progress `s(t)` for normalized interval progress `t in [0, 1]`.
    pub fn progress(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Preset(name) => match name.as_str() {
                "ease_in" => t * t,
                "ease_out" => t * (2.0 - t),
                "ease_in_out" => t * t * (3.0 - 2.0 * t),
                _ => t,
            },
            Self::Cubic1d { p1, p2, .. } => eval_cubic_timing(p1[0], p1[1], p2[0], p2[1], t),
        }
    }

    /// Upper bounds `(max |s'(t)|, max |s''(t)|)` on `[0, 1]` for conservative error sampling.
    pub fn derivative_bounds(&self) -> (f64, f64) {
        match self {
            Self::Linear => (1.0, 0.0),
            Self::Preset(name) => match name.as_str() {
                "ease_in" | "ease_out" => (2.0, 2.0),
                "ease_in_out" => (1.5, 6.0),
                _ => (1.0, 0.0),
            },
            Self::Cubic1d { .. } => (3.0, 6.0),
        }
    }
}

/// Exact OpenType `avar` v2 + 3-axis `gvar` monomial delta vectors `(Delta1, Delta2, Delta3)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoiMonomialDeltas {
    /// Coefficient of `s`.
    pub d1: [f64; 2],
    /// Coefficient of `s^2` (2-axis product tent).
    pub d2: [f64; 2],
    /// Coefficient of `s^3` (3-axis product tent).
    pub d3: [f64; 2],
}

/// One authored Higher-Order Interpolation trajectory record inside a glyph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Trajectory {
    pub id: String,
    /// Primary axis tag along which this trajectory acts (for example `"wght"`, `"ROT1"`).
    pub axis: String,
    /// Lower and upper span endpoints `[lower, upper]` (bookmarks or numeric coordinates).
    pub span: [LocationSpec; 2],
    /// Optional orthogonal axis support tents `{axis: [min, peak, max]}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub support: BTreeMap<String, [f64; 3]>,
    /// Target IDs (`"outer.right"`, `"arm.*"`, `"anchor:top"`, `"component:comp0"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default)]
    pub frame: TrajectoryFrame,
    #[serde(default)]
    pub handle_policy: HandlePolicy,
    pub curve: TrajectoryCurve,
    #[serde(default = "default_timing")]
    pub timing: TrajectoryTiming,
    /// Optional join continuity hint at the lower span boundary (`"g1_smooth"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_lower: Option<String>,
    /// Optional join continuity hint at the upper span boundary (`"g1_smooth"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_upper: Option<String>,
    /// Populated when a destructive edit removed a targeted node ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended: Option<BTreeMap<String, String>>,
}

fn default_timing() -> TrajectoryTiming {
    TrajectoryTiming::Preset("linear".to_owned())
}

/// Convert a chord-relative control `[along_fraction, perp_units]` into world coordinates for `p0 -> p1`.
pub fn chord_to_world(p0: [f64; 2], p1: [f64; 2], rel: [f64; 2]) -> [f64; 2] {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    let base_x = p0[0] + dx * rel[0];
    let base_y = p0[1] + dy * rel[0];
    if len < 1e-9 {
        return [base_x, base_y + rel[1]];
    }
    // Left-hand unit normal to chord `p0 -> p1`.
    let nx = -dy / len;
    let ny = dx / len;
    [base_x + nx * rel[1], base_y + ny * rel[1]]
}

/// Elevate a quadratic Bernstein control `q` on `p0 -> p1` into exact equivalent cubic controls `(c1, c2)`.
pub fn quad_to_cubic_controls(p0: [f64; 2], q: [f64; 2], p1: [f64; 2]) -> ([f64; 2], [f64; 2]) {
    let c1 = [
        p0[0] + (2.0 / 3.0) * (q[0] - p0[0]),
        p0[1] + (2.0 / 3.0) * (q[1] - p0[1]),
    ];
    let c2 = [
        p1[0] + (2.0 / 3.0) * (q[0] - p1[0]),
        p1[1] + (2.0 / 3.0) * (q[1] - p1[1]),
    ];
    (c1, c2)
}

/// Resolve the signed angular sweep (radians) for a circular arc from `p0` to `p1` around `center`.
///
/// When `sweep_deg` is provided, it overrides endpoint angle inference so arcs > 180 deg and
/// full 360 deg rotations (`p0 == p1`) evaluate unambiguously.
pub fn circular_arc_sweep(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    clockwise: bool,
    sweep_deg: Option<f64>,
) -> f64 {
    if let Some(deg) = sweep_deg {
        let mag = deg.abs().to_radians();
        return if clockwise { -mag } else { mag };
    }
    let v0 = [p0[0] - center[0], p0[1] - center[1]];
    let v1 = [p1[0] - center[0], p1[1] - center[1]];
    let a0 = v0[1].atan2(v0[0]);
    let a1 = v1[1].atan2(v1[0]);
    let mut sweep = a1 - a0;
    if clockwise {
        while sweep > 0.0 {
            sweep -= std::f64::consts::TAU;
        }
    } else {
        while sweep < 0.0 {
            sweep += std::f64::consts::TAU;
        }
    }
    sweep
}

/// Convert a circular arc from `p0` to `p1` around `center` into minimal-error cubic Bernstein controls.
pub fn circular_arc_to_cubic(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    clockwise: bool,
    sweep_deg: Option<f64>,
) -> ([f64; 2], [f64; 2], f64) {
    let v0 = [p0[0] - center[0], p0[1] - center[1]];
    let v1 = [p1[0] - center[0], p1[1] - center[1]];
    let sweep = circular_arc_sweep(p0, p1, center, clockwise, sweep_deg);
    let kappa = (4.0 / 3.0) * (sweep / 4.0).tan();
    // Tangent vectors perpendicular to radius vectors `v0` and `v1` in sweep direction.
    let c1 = [p0[0] - kappa * v0[1], p0[1] + kappa * v0[0]];
    let c2 = [p1[0] + kappa * v1[1], p1[1] - kappa * v1[0]];
    (c1, c2, sweep)
}

/// Evaluate exact nonlinear deviation from linear chord `p0 -> p1` along a circular arc of arbitrary
/// sweep (including > 90 deg, 180 deg, and full 360 deg loops where `p0 == p1`).
pub fn circular_arc_deviation(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    clockwise: bool,
    sweep_deg: Option<f64>,
    s: f64,
    s_perp: f64,
) -> [f64; 2] {
    let sweep = circular_arc_sweep(p0, p1, center, clockwise, sweep_deg);
    if sweep.abs() <= std::f64::consts::FRAC_PI_2 + 1e-6 {
        let (c1, c2, _) = circular_arc_to_cubic(p0, p1, center, clockwise, sweep_deg);
        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
        return evaluate_multi_axis_deviation(dc1, dc2, s, s_perp);
    }
    let r0 = [p0[0] - center[0], p0[1] - center[1]];
    let r1 = [p1[0] - center[0], p1[1] - center[1]];
    let (sin_neg, cos_neg) = (-sweep).sin_cos();
    let r1_unrot = [
        cos_neg * r1[0] - sin_neg * r1[1],
        sin_neg * r1[0] + cos_neg * r1[1],
    ];
    let r_interp = [
        (1.0 - s) * r0[0] + s * r1_unrot[0],
        (1.0 - s) * r0[1] + s * r1_unrot[1],
    ];
    let (sin_a, cos_a) = (s * sweep).sin_cos();
    let p_arc = [
        center[0] + cos_a * r_interp[0] - sin_a * r_interp[1],
        center[1] + sin_a * r_interp[0] + cos_a * r_interp[1],
    ];
    let p_lin = [(1.0 - s) * p0[0] + s * p1[0], (1.0 - s) * p0[1] + s * p1[1]];
    [
        s_perp * (p_arc[0] - p_lin[0]),
        s_perp * (p_arc[1] - p_lin[1]),
    ]
}

/// Conservative sample-segment count for a circular arc of arbitrary sweep (spec §9.3).
pub fn circular_arc_bound_samples(
    p0: [f64; 2],
    p1: [f64; 2],
    center: [f64; 2],
    clockwise: bool,
    sweep_deg: Option<f64>,
    timing: &TrajectoryTiming,
    max_error_units: f64,
) -> (f64, usize) {
    let sweep = circular_arc_sweep(p0, p1, center, clockwise, sweep_deg);
    if sweep.abs() <= std::f64::consts::FRAC_PI_2 + 1e-6 {
        let (c1, c2, _) = circular_arc_to_cubic(p0, p1, center, clockwise, sweep_deg);
        return curvature_bound_samples(p0, c1, c2, p1, timing, max_error_units);
    }
    let r = (p0[0] - center[0])
        .hypot(p0[1] - center[1])
        .max((p1[0] - center[0]).hypot(p1[1] - center[1]));
    let first = r * sweep.abs();
    let second = r * sweep * sweep;
    let (speed, accel) = timing.derivative_bounds();
    let m = second * speed * speed + first * accel;
    let tol = max_error_units.max(1e-4);
    let n = (m / (8.0 * tol)).sqrt().ceil().max(4.0) as usize;
    (m, n)
}

/// Compute Catmull-Rom cubic Hermite Bézier control points `(c1, c2)` on knot span `[u0, u1]`
/// for normative `hoi_pass_through` samples (spec §9.1).
pub fn catmull_rom_hermite_controls(
    prev: Option<(f64, [f64; 2])>,
    u0: f64,
    p0: [f64; 2],
    u1: f64,
    p1: [f64; 2],
    next: Option<(f64, [f64; 2])>,
) -> ([f64; 2], [f64; 2]) {
    let h = u1 - u0;
    if h.abs() < 1e-9 {
        return (p0, p1);
    }
    let m0 = match prev {
        Some((up, pp)) if (u1 - up).abs() > 1e-9 => {
            [(p1[0] - pp[0]) / (u1 - up), (p1[1] - pp[1]) / (u1 - up)]
        }
        _ => [(p1[0] - p0[0]) / h, (p1[1] - p0[1]) / h],
    };
    let m1 = match next {
        Some((un, pn)) if (un - u0).abs() > 1e-9 => {
            [(pn[0] - p0[0]) / (un - u0), (pn[1] - p0[1]) / (un - u0)]
        }
        _ => [(p1[0] - p0[0]) / h, (p1[1] - p0[1]) / h],
    };
    let c1 = [p0[0] + (h / 3.0) * m0[0], p0[1] + (h / 3.0) * m0[1]];
    let c2 = [p1[0] - (h / 3.0) * m1[0], p1[1] - (h / 3.0) * m1[1]];
    (c1, c2)
}

/// Pure nonlinear control deviations `(DeltaC1, DeltaC2)` relative to the chord trisection points.
pub fn nonlinear_deviations(
    p0: [f64; 2],
    c1: [f64; 2],
    c2: [f64; 2],
    p1: [f64; 2],
) -> ([f64; 2], [f64; 2]) {
    let t1 = [
        (2.0 / 3.0) * p0[0] + (1.0 / 3.0) * p1[0],
        (2.0 / 3.0) * p0[1] + (1.0 / 3.0) * p1[1],
    ];
    let t2 = [
        (1.0 / 3.0) * p0[0] + (2.0 / 3.0) * p1[0],
        (1.0 / 3.0) * p0[1] + (2.0 / 3.0) * p1[1],
    ];
    (
        [c1[0] - t1[0], c1[1] - t1[1]],
        [c2[0] - t2[0], c2[1] - t2[1]],
    )
}

/// Evaluate the zero-endpoint multi-axis HOI deviation vector at eased progress `s` and orthogonal tent scalar `s_perp`.
pub fn evaluate_multi_axis_deviation(
    dc1: [f64; 2],
    dc2: [f64; 2],
    s: f64,
    s_perp: f64,
) -> [f64; 2] {
    let omt = 1.0 - s;
    let b1 = 3.0 * s * omt * omt;
    let b2 = 3.0 * s * s * omt;
    [
        s_perp * (b1 * dc1[0] + b2 * dc2[0]),
        s_perp * (b1 * dc1[1] + b2 * dc2[1]),
    ]
}

/// Compute exact OpenType `avar` v2 + 3-axis `gvar` monomial delta vectors `(Delta1, Delta2, Delta3)`.
///
/// Satisfies `P(s) = P0 + s * d1 + s^2 * d2 + s^3 * d3` identically for all `s in [0, 1]`.
pub fn avar2_monomial_deltas(
    p0: [f64; 2],
    c1: [f64; 2],
    c2: [f64; 2],
    p1: [f64; 2],
) -> HoiMonomialDeltas {
    let d1 = [3.0 * (c1[0] - p0[0]), 3.0 * (c1[1] - p0[1])];
    let d2 = [
        3.0 * (p0[0] - 2.0 * c1[0] + c2[0]),
        3.0 * (p0[1] - 2.0 * c1[1] + c2[1]),
    ];
    let d3 = [
        -p0[0] + 3.0 * c1[0] - 3.0 * c2[0] + p1[0],
        -p0[1] + 3.0 * c1[1] - 3.0 * c2[1] + p1[1],
    ];
    HoiMonomialDeltas { d1, d2, d3 }
}

/// Conservative second-derivative bound `M` and required piecewise `gvar` sample segments `n`
/// such that positional sampling error satisfies `M / (8 * n^2) <= max_error_units`.
pub fn curvature_bound_samples(
    p0: [f64; 2],
    c1: [f64; 2],
    c2: [f64; 2],
    p1: [f64; 2],
    timing: &TrajectoryTiming,
    max_error_units: f64,
) -> (f64, usize) {
    let e0 = [c1[0] - p0[0], c1[1] - p0[1]];
    let e1 = [c2[0] - c1[0], c2[1] - c1[1]];
    let e2 = [p1[0] - c2[0], p1[1] - c2[1]];
    let first = 3.0
        * e0[0]
            .hypot(e0[1])
            .max(e1[0].hypot(e1[1]))
            .max(e2[0].hypot(e2[1]));
    let second = 6.0
        * (e1[0] - e0[0])
            .hypot(e1[1] - e0[1])
            .max((e2[0] - e1[0]).hypot(e2[1] - e1[1]));
    let (speed, accel) = timing.derivative_bounds();
    let m = second * speed * speed + first * accel;
    let tol = max_error_units.max(1e-4);
    let n = (m / (8.0 * tol)).sqrt().ceil().max(1.0) as usize;
    (m, n)
}

fn eval_cubic_timing(x1: f64, y1: f64, x2: f64, y2: f64, x_target: f64) -> f64 {
    let mut u = x_target;
    for _ in 0..8 {
        let omt = 1.0 - u;
        let x = 3.0 * omt * omt * u * x1 + 3.0 * omt * u * u * x2 + u * u * u;
        let dx = 3.0 * omt * omt * x1 + 6.0 * omt * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        if dx.abs() < 1e-9 {
            break;
        }
        u = (u - (x - x_target) / dx).clamp(0.0, 1.0);
    }
    let omt = 1.0 - u;
    3.0 * omt * omt * u * y1 + 3.0 * omt * u * u * y2 + u * u * u
}
