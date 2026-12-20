//! OpenType feature sources and deterministic materialized recipes (`features/`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One declarative feature recipe (materialized into `features/generated/<name>.fea`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeatureRecipe {
    pub generator: String,
    pub version: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
}

/// Complete OpenType feature workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeaturesDocument {
    /// Entry-point `.fea` source (`features/main.fea`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_fea: Option<String>,
    /// Declarative generator recipes (`features/recipes.json`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recipes: Vec<FeatureRecipe>,
    /// Materialized `.fea` files (`features/generated/<name>.fea`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub generated: BTreeMap<String, String>,
    /// Handwritten modular `.fea` files referenced by `include(...)` directives (`features/includes/<rel_path>`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub includes: BTreeMap<String, String>,
}
