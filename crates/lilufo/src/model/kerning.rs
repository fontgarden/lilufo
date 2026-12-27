//! Directional kerning tables (`ltr`, `rtl`, `ttb`) avoiding UFO's LTR/RTL collision.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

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

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum KerningValuesInput {
    /// Static scalar shorthand (deserializes as `{"@default": val}`).
    Scalar(f64),
    /// Per-location or per-bookmark kerning value map.
    Map(BTreeMap<String, f64>),
}

fn deserialize_kerning_values<'de, D>(deserializer: D) -> Result<BTreeMap<String, f64>, D::Error>
where
    D: Deserializer<'de>,
{
    match KerningValuesInput::deserialize(deserializer)? {
        KerningValuesInput::Scalar(val) => {
            let mut map = BTreeMap::new();
            map.insert("@default".to_owned(), val);
            Ok(map)
        }
        KerningValuesInput::Map(map) => Ok(map),
    }
}

/// One kerning pair `[first_side, second_side, {location_or_bookmark: value}]`.
///
/// On input, the third element also accepts a plain scalar number (for example `["A", "V", -48]`)
/// as static-font shorthand for `{"@default": -48}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KerningPair(
    pub String,
    pub String,
    #[serde(deserialize_with = "deserialize_kerning_values")]
    #[schemars(with = "KerningValuesInput")]
    pub BTreeMap<String, f64>,
);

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
