//! Family metadata, license lineage, STAT table, and declarative build policy (`font.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Normative magic format identifier.
pub const FORMAT_NAME: &str = "lilufo";
/// Current specification version (`MAJOR.MINOR`).
pub const FORMAT_VERSION: &str = "0.1";

/// Either a single default string or a BCP-47 language map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LocalizedText {
    /// Single default string.
    Plain(String),
    /// Language-keyed map (for example `"en"`, `"ja"`).
    Localized(BTreeMap<String, String>),
}

impl LocalizedText {
    /// Primary display text.
    pub fn primary(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Localized(map) => map
                .get("en")
                .or_else(|| map.values().next())
                .map_or("", String::as_str),
        }
    }
}

/// SPDX license metadata and reserved font names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LicenseInfo {
    /// SPDX license identifier (for example `"OFL-1.1"`, `"Apache-2.0"`, `"UNSPECIFIED"`).
    pub spdx: String,
    /// Reserved font names under OFL, if any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reserved_names: Vec<String>,
    /// Copyright notice (`name` ID 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    /// Optional verbatim license description (`name` ID 13 / `openTypeNameLicense`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Optional verbatim license URL (`name` ID 14 / `openTypeNameLicenseURL`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Cryptographic source lineage for migrated or derived families.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LineageInfo {
    /// Source format migrated from (`"glyphs2"`, `"glyphs3"`, `"ufo"`, `"fontra"`, `"ttf"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated_from_format: Option<String>,
    /// SHA-256 digest of the retired upstream source file or archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Upstream repository URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_repo: Option<String>,
    /// Upstream commit hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Provenance classification (`"authored"`, `"migrated"`, `"decompiled_binary"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
}

/// Optional OpenType `name` table entries.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExtraNames {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trademark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_text: Option<String>,
}

/// OpenType `STAT` design axis entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatDesignAxis {
    pub tag: String,
    pub name: String,
    pub ordering: u16,
}

/// OpenType `STAT` axis value record (Formats 1 through 4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatAxisValue {
    /// Format 1-3 single-axis tag; omitted for Format 4 multi-axis values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<String>,
    /// Human-readable style particle (for example `"Regular"`, `"Bold"`, `"Italic"`).
    pub name: String,
    /// Single value (Format 1/3) or nominal value (Format 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// Range lower bound (Format 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_min: Option<f64>,
    /// Range upper bound (Format 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_max: Option<f64>,
    /// Linked bold/italic style value (Format 3, for example `700` on Regular `400`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_value: Option<f64>,
    /// Multi-axis coordinate combination (Format 4).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub location: BTreeMap<String, f64>,
    /// `ELIDABLE_AXIS_VALUE_NAME` flag.
    #[serde(default, skip_serializing_if = "is_false")]
    pub elidable: bool,
    /// `OLDER_SIBLING_FONT_ATTRIBUTE` flag.
    #[serde(default, skip_serializing_if = "is_false")]
    pub older_sibling: bool,
}

/// Unified family OpenType `STAT` table specification.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elidable_fallback_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub design_axes: Vec<StatDesignAxis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axis_values: Vec<StatAxisValue>,
}

/// Target binary outline representation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutlineFormat {
    #[default]
    GlyfQuad,
    Cff2,
    Glyf1,
}

/// Variable component compilation mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VarcMode {
    Native,
    #[default]
    Flatten,
}

/// Higher-Order Interpolation binary lowering target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HoiCompileMode {
    /// Analytical error-bounded sparse `gvar` sampling (universal DirectWrite + PDF support).
    SampledGvar,
    /// Exact OpenType `avar` v2 polynomial linked axes (CoreText, HarfBuzz, FreeType, Chrome 148+).
    Avar2Polynomial,
    /// Compact 2-axis Bernstein & 2-axis trigonometric `avar` v2 basis lowering (supports default-crossing spans & arbitrary-angle arcs).
    Avar2Basis,
    /// Emit both a compact `avar2` web `.woff2` and a universally compatible sampled `.ttf`.
    #[default]
    Dual,
}

/// Declarative compilation settings (eliminating imperative `build.py` scripts).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CompilePolicy {
    #[serde(default)]
    pub outline_format: OutlineFormat,
    #[serde(default)]
    pub varc_mode: VarcMode,
    #[serde(default)]
    pub hoi_compile: HoiCompileMode,
    /// Maximum allowed HOI sampling error in font units for `sampled_gvar` (default `0.25`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hoi_max_error_units: Option<f64>,
    /// Maximum nested component depth (for example `1` to satisfy Google Fonts nested-component QA).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_component_depth: Option<u8>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub autohint: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subset_imports: Vec<Value>,
    /// Build-affecting `com.github.googlei18n.ufo2ft.filters` (such as `propagateAnchors`, `eraseOpenCorners`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ufo2ft_filters: Vec<Value>,
    /// Build-affecting `com.github.googlei18n.ufo2ft.featureWriters`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feature_writers: Vec<Value>,
}

/// Content-addressed pointer to an external binary asset (specimen scan, neural weights).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AssetPointer {
    pub sha256: String,
    pub size: u64,
    pub media_type: String,
    pub uri: String,
}

/// Deterministic shard routing strategy for directory packages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShardingPolicy {
    /// Group glyphs by script and functional block (~50-200 glyphs per shard).
    #[default]
    ScriptBlock,
    /// Group large CJK sets into 256-codepoint Unicode block shards.
    #[serde(rename = "unicode_256", alias = "unicode256")]
    Unicode256,
    /// Write one deterministic shard per glyph (ideal for small icon fonts).
    PerGlyph,
}

/// Top-level `font.json` metadata document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FontInfo {
    pub format: String,
    pub format_version: String,
    pub family_name: LocalizedText,
    pub upm: u16,
    pub version: [u16; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    pub license: LicenseInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<LineageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<ExtraNames>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta_languages: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glyph_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharding: Option<ShardingPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat: Option<StatTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compile_policy: Option<CompilePolicy>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, AssetPointer>,
    /// Quarantined non-compiling vault for unmapped legacy vendor fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub migrated_vendor_data: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
