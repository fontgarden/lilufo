//! Directional kerning tables (`ltr`, `rtl`, `ttb`) avoiding UFO's LTR/RTL collision.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Writing direction for a kerning table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KerningDirection {
    /// Horizontal left-to-right (`kern`).
    #[default]
    Ltr,
    /// Horizontal right-to-left (`kern`, logical order).
    Rtl,
    /// Vertical top-to-bottom (`vkrn` for CJKV / Mongolian).
    Ttb,
}

/// One kerning pair `[first_side, second_side, {location_or_bookmark: value}]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KerningPair(pub String, pub String, pub BTreeMap<String, f64>);

/// Directional kerning shard (`kerning/<shard>.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KerningTable {
    #[serde(default)]
    pub direction: KerningDirection,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups_first: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups_second: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pairs: Vec<KerningPair>,
}
