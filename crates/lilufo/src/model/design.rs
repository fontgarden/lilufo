//! Machine-verifiable physical design system tokens and dyadic grids (`design.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Drawing coordinate grid specification, supporting both simple modulus and dyadic two-tier grids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GridSpec {
    /// Single uniform coordinate step (for example `1` or `4`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modulus: Option<u16>,
    /// Primary dyadic structural grid step (for example `8` on 1024 UPM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure_step: Option<u16>,
    /// Secondary dyadic optical-correction subgrid step (for example `2` on 1024 UPM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optical_step: Option<u16>,
    /// Whether off-curve handles may leave the declared grid.
    #[serde(default)]
    pub allow_off_grid_handles: bool,
}

impl GridSpec {
    /// Finest valid coordinate quantum declared by this grid, if any.
    pub fn finest_step(&self) -> Option<u16> {
        self.optical_step
            .or(self.structure_step)
            .or(self.modulus)
            .filter(|&step| step > 0)
    }

    /// Classify a coordinate `(x, y)` against this grid.
    pub fn classify(&self, x: f64, y: f64) -> GridMembership {
        let on_step = |step: u16| -> bool {
            let s = f64::from(step);
            (x / s - (x / s).round()).abs() < 1e-4 && (y / s - (y / s).round()).abs() < 1e-4
        };
        if let Some(struct_step) = self.structure_step {
            if struct_step > 0 && on_step(struct_step) {
                return GridMembership::Structure;
            }
            if let Some(opt_step) = self.optical_step
                && opt_step > 0
                && on_step(opt_step)
            {
                return GridMembership::Optical;
            }
            return GridMembership::OffGrid;
        }
        if let Some(modulus) = self.modulus
            && modulus > 0
        {
            return if on_step(modulus) {
                GridMembership::Structure
            } else {
                GridMembership::OffGrid
            };
        }
        GridMembership::Unconstrained
    }
}

/// Grid classification for a single point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMembership {
    /// On the primary structural grid (or single modulus).
    Structure,
    /// On the secondary dyadic optical-correction subgrid.
    Optical,
    /// Violates the finest declared grid step.
    OffGrid,
    /// No grid declared.
    Unconstrained,
}

/// Alignment zone with optical overshoot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VerticalZone {
    pub y: f64,
    #[serde(default)]
    pub overshoot: f64,
}

/// Stem thickness targets and tolerances `[target, tolerance]` at one pole/location.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StemTargets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_stem: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h_stem: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hairline: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch_join_min: Option<f64>,
}

/// Per-script typographic targets (keyed by ISO 15924 lowercase script tag).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScriptDesign {
    /// Approved archetype control glyphs (for example `["H", "O", "n", "o"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<String>,
    /// Optional CJK/Kana em-box `[x_min, y_min, x_max, y_max]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub em_box: Option<[f64; 4]>,
    /// Optional CJK/Kana visual body frame `[x_min, y_min, x_max, y_max]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_frame: Option<[f64; 4]>,
    /// Vertical alignment zones (`cap_height`, `x_height`, `baseline`, `descender`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub zones: BTreeMap<String, VerticalZone>,
    /// Stem targets keyed by bookmark (`"@regular"`) or location tag.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stems: BTreeMap<String, StemTargets>,
}

/// Physical design-system document (`design.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DesignSystem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<String>,
    /// `"authored"` or `"extracted_on_migration"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<GridSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity_default: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scripts: BTreeMap<String, ScriptDesign>,
}
