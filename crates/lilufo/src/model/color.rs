//! Readable OpenType `CPAL` palettes and variable `COLRv1` paint trees (`color.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One `CPAL` color palette (`[r, g, b, a]` in `0.0..=1.0`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ColorPalette {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usable_with_light_bg: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usable_with_dark_bg: Option<bool>,
    pub colors: Vec<[f64; 4]>,
}

/// Color document (`color.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ColorDocument {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub palettes: Vec<ColorPalette>,
    /// Tagged JSON `COLRv1` paint DAGs keyed by glyph name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colr_v1: BTreeMap<String, Value>,
}
