//! Style metadata and locked OpenType vertical reflow metrics (`style.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::axes::CoordMap;
use super::glyph::Glyph;
use super::kerning::KerningTable;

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

/// Style-level header (`style.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StyleInfo {
    pub name: String,
    #[serde(default)]
    pub italic_angle: f64,
    /// Fixed axis coordinates for this style (for example `{"ital": 1}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axis_pins: CoordMap,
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
