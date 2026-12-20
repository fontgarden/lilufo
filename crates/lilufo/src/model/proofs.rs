//! Verification proofs and dormant-font surgical-hotfix baseline locks (`proofs/`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::axes::CoordMap;
use super::style::VerticalMetrics;

/// One expected HarfBuzz/HarfRust shaped glyph position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ShapedGlyphExpectation {
    pub glyph: String,
    pub x_advance: i32,
    #[serde(default)]
    pub y_advance: i32,
    #[serde(default)]
    pub x_offset: i32,
    #[serde(default)]
    pub y_offset: i32,
}

/// One declarative HarfRust shaping assertion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ShapingAssertion {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub at: CoordMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    pub expected: Vec<ShapedGlyphExpectation>,
}

/// Locked `OS/2` flags contract for dormant-catalog surgical rebuilds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Os2FlagsBaseline {
    pub weight_class: u16,
    pub width_class: u16,
    pub fs_type: u16,
    pub fs_selection: u16,
}

/// Locked `fvar` axis range contract for variable production binaries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FvarAxisBaseline {
    pub tag: String,
    pub min: f64,
    pub default: f64,
    pub max: f64,
}

/// Frozen production contract captured from a live served `.ttf` binary (`production-baseline.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProductionBaseline {
    /// SHA-256 of the served binary this baseline was captured from.
    pub served_ttf_sha256: String,
    pub captured_date: String,
    /// Optional style key in multi-style families (defaults to `"default"` or `"upright"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub vertical_metrics: VerticalMetrics,
    /// Optional per-style locked vertical metrics for multi-style families (`upright`, `italic`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub style_vertical_metrics: BTreeMap<String, VerticalMetrics>,
    /// Optional locked OpenType `name` IDs (`"1"`, `"2"`, `"4"`, `"6"`, `"16"`, `"17"`) preventing CSS/OS mismatch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    /// Optional locked `OS/2` classification and selection flags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os2_flags: Option<Os2FlagsBaseline>,
    /// Optional locked `fvar` variable axis ranges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fvar_axes: Vec<FvarAxisBaseline>,
    /// Optional SHA-256 digest of the canonical `STAT` table specification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat_digest: Option<String>,
    /// Expected Unicode scalar -> glyph name mappings (`U+0041` -> `"A"`).
    #[serde(default)]
    pub cmap: BTreeMap<String, String>,
    /// Expected advance widths keyed by bookmark or location tag -> glyph name -> width.
    #[serde(default)]
    pub advances: BTreeMap<String, BTreeMap<String, i32>>,
    /// Optional default-location bounding boxes `[x_min, y_min, x_max, y_max]` for untouched-glyph lock.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub glyph_bboxes: BTreeMap<String, [i32; 4]>,
    /// Core shaping regression checks.
    #[serde(default)]
    pub shaping: Vec<ShapingAssertion>,
}

/// Proof waterfall / specimen line for visual A/B comparison (`specimens.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProofSpecimen {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub at: CoordMap,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

/// Aggregated `proofs/` directory payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProofsDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production_baseline: Option<ProductionBaseline>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shaping: Vec<ShapingAssertion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specimens: Vec<ProofSpecimen>,
}
