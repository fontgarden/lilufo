//! Style metadata and locked OpenType vertical reflow metrics (`style.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use serde_json::Value;

use super::axes::{AxesDocument, CoordMap, LocationSpec};
use super::glyph::{Glyph, StrokeSpec};
use super::kerning::KerningTable;

/// One OpenType `gasp` range record controlling grid-fitting and grayscale rendering by PPEM.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GaspRecord {
    pub max_ppem: u16,
    /// Bitmask flags: `0x0001` gridfit, `0x0002` do_gray, `0x0004` symmetric_gridfit, `0x0008` symmetric_smoothing.
    pub behavior: Vec<u16>,
}

/// Optional PostScript CFF/Type 1 and TrueType hinting parameters (`style.hinting`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HintingInfo {
    /// PostScript primary alignment zones (`BlueValues`, paired `[min, max, ...]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blue_values: Vec<i16>,
    /// PostScript secondary alignment zones (`OtherBlues`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_blues: Vec<i16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family_blues: Vec<i16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family_other_blues: Vec<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blue_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blue_shift: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blue_fuzz: Option<i16>,
    /// PostScript horizontal stem widths (`StemSnapH`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stem_snap_h: Vec<i16>,
    /// PostScript vertical stem widths (`StemSnapV`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stem_snap_v: Vec<i16>,
    /// OpenType `gasp` range records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gasp: Vec<GaspRecord>,
    /// Deterministic `ttfautohint` CLI options (when autohinting TrueType binaries).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ttfautohint_args: Vec<String>,
    /// Optional archival TrueType `cvt ` table values for dormant hinted fonts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tt_cvt: Vec<i16>,
    /// Optional archival TrueType `fpgm` bytecode (lowercase hex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tt_fpgm_hex: Option<String>,
    /// Optional archival TrueType `prep` bytecode (lowercase hex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tt_prep_hex: Option<String>,
}

/// Explicitly materialized vertical metrics (`OS/2` and `hhea`) preventing unintended reflow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VerticalMetrics {
    /// When `true`, compilers MUST emit these exact values instead of recomputing from glyph bounds.
    #[serde(default = "default_true")]
    pub locked: bool,
    /// Sets `OS/2.fsSelection` bit 7 (`USE_TYPO_METRICS`).
    #[serde(default = "default_true")]
    pub use_typo_metrics: bool,
    pub typo_ascender: i16,
    pub typo_descender: i16,
    pub typo_line_gap: i16,
    pub win_ascent: u16,
    pub win_descent: u16,
    pub hhea_ascender: i16,
    pub hhea_descender: i16,
    pub hhea_line_gap: i16,
}

fn default_true() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Variable style-wide font metric sample lowered to OpenType `MVAR`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleMetricSample {
    pub at: LocationSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ascender: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descender: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_height: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_height: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline_position: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline_thickness: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikeout_position: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikeout_size: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_offset: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_slope_rise: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_slope_run: Option<i16>,
}

/// Variable style-wide default stroke sample evaluated across designspace axes (`wght`, `opsz`, ...).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleStrokeSample {
    pub at: LocationSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
}

/// Style-level header (`style.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleInfo {
    pub name: String,
    #[serde(default)]
    pub italic_angle: f64,
    /// Fixed axis coordinates for this style (for example `{"ital": 1}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axis_pins: CoordMap,
    /// Optional per-style axis override when styles diverge in axis range or `avar` map
    /// (for example Upright having `wght + opsz` while Italic only varies `wght`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<AxesDocument>,
    pub vertical_metrics: VerticalMetrics,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ascender: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descender: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_height: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_height: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline_position: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline_thickness: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikeout_position: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikeout_size: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caret_offset: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os2_fs_type: Option<u16>,
    /// Authored `OS/2.fsSelection` bit indices (for example `[7, 8]` for `USE_TYPO_METRICS` + `WWS`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub os2_selection: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os2_weight_class: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os2_width_class: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os2_panose: Option<[u8; 10]>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_fixed_pitch: bool,
    /// Variable style-wide metric samples (`MVAR`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metric_samples: Vec<StyleMetricSample>,
    /// Optional style-wide default stroke inherited by contours with `stroke.inherit = true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_stroke: Option<StrokeSpec>,
    /// Variable style-wide default stroke samples across axes (for example `wght` or `opsz`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stroke_samples: Vec<StyleStrokeSample>,
    /// Optional PostScript/TrueType hinting and `gasp` configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hinting: Option<HintingInfo>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

/// Complete style payload (metadata, directional kerning tables, and glyph dictionary).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleDocument {
    pub style: StyleInfo,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kerning: BTreeMap<String, KerningTable>,
    #[serde(default)]
    pub glyphs: BTreeMap<String, Glyph>,
}
