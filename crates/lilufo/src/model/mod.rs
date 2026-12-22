//! Core typed data model for `lilufo` v0.1.

pub mod axes;
pub mod color;
pub mod design;
pub mod features;
pub mod font;
pub mod glyph;
pub mod hoi;
pub mod kerning;
pub mod ops;
pub mod proofs;
pub mod specimen;
pub mod style;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use axes::{
    Avar2Rule, AxesDocument, Axis, AxisKind, Bookmark, BookmarkCoverage, CoordMap, LocationSpec,
    NamedInstance,
};
pub use color::{ColorDocument, ColorPalette};
pub use design::{DesignSystem, GridMembership, GridSpec, ScriptDesign, StemTargets, VerticalZone};
pub use features::{FeatureRecipe, FeaturesDocument};
pub use font::{
    AssetPointer, CompilePolicy, ExtraNames, FORMAT_NAME, FORMAT_VERSION, FontInfo, HoiCompileMode,
    LicenseInfo, LineageInfo, LocalizedText, OutlineFormat, ShardingPolicy, StatAxisValue,
    StatDesignAxis, StatTable, VarcMode,
};
pub use glyph::{
    ConstructionRecipe, Contour, ContourRole, ContourStrokeOverride, EvidenceRef, Glyph,
    GlyphStatus, NodeAttrs, OriginSample, Proposal, ResolvedStroke, Sample, SampleInterpolation,
    Segment, SmoothKind, SparseDeltas, StrokeCap, StrokeJoin, StrokeSpec, TangentAxis,
    TangentConstraint, VarcComponent, Variant, Winding,
};
pub use hoi::{
    HandlePolicy, HoiMonomialDeltas, Trajectory, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming,
};
pub use kerning::{KerningDirection, KerningPair, KerningTable};
pub use ops::{EditBatch, EditOp, HandleSide};
pub use proofs::{
    FvarAxisBaseline, Os2FlagsBaseline, ProductionBaseline, ProofSpecimen, ProofsDocument,
    ShapedGlyphExpectation, ShapingAssertion,
};
pub use specimen::{SpecimenLine, SpecimenProvenance, SpecimenSheet, SpecimensDocument};
pub use style::{
    GaspRecord, HintingInfo, StyleDocument, StyleInfo, StyleMetricSample, StyleStrokeSample,
    VerticalMetrics,
};

/// Complete logical `lilufo` font family document (supporting single-style shorthand and multi-style families).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Document {
    pub font: FontInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<AxesDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design: Option<DesignSystem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_md: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specimens: Option<SpecimensDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<FeaturesDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proofs: Option<ProofsDocument>,
    /// Multi-style workspace map (`"upright"`, `"italic"`). Empty when single-style root shorthand is used.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub styles: BTreeMap<String, StyleDocument>,
    /// Single-style root shorthand style info (used when `styles` is empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<StyleInfo>,
    /// Single-style root shorthand kerning tables.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kerning: BTreeMap<String, KerningTable>,
    /// Single-style root shorthand glyphs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub glyphs: BTreeMap<String, Glyph>,
}

/// Borrowed tuple representing one style's name, metadata, kerning tables, and glyphs.
pub type StyleEntry<'a> = (
    &'a str,
    &'a StyleInfo,
    &'a BTreeMap<String, KerningTable>,
    &'a BTreeMap<String, Glyph>,
);

impl Document {
    /// Iterate over all styles uniformly whether stored in root shorthand or `styles/*`.
    pub fn style_entries(&self) -> Vec<StyleEntry<'_>> {
        if !self.styles.is_empty() {
            self.styles
                .iter()
                .map(|(k, doc)| (k.as_str(), &doc.style, &doc.kerning, &doc.glyphs))
                .collect()
        } else if let Some(style) = &self.style {
            vec![("default", style, &self.kerning, &self.glyphs)]
        } else {
            Vec::new()
        }
    }

    /// Look up one style's glyphs by optional style key (`None` picks the first or root style).
    pub fn glyph(&self, style_name: Option<&str>, glyph_name: &str) -> Option<&Glyph> {
        if !self.styles.is_empty() {
            let doc = match style_name {
                Some(name) => self.styles.get(name)?,
                None => self.styles.values().next()?,
            };
            doc.glyphs.get(glyph_name)
        } else {
            self.glyphs.get(glyph_name)
        }
    }

    /// Mutable lookup of one glyph by optional style key.
    pub fn glyph_mut(&mut self, style_name: Option<&str>, glyph_name: &str) -> Option<&mut Glyph> {
        if !self.styles.is_empty() {
            let doc = match style_name {
                Some(name) => self.styles.get_mut(name)?,
                None => self.styles.values_mut().next()?,
            };
            doc.glyphs.get_mut(glyph_name)
        } else {
            self.glyphs.get_mut(glyph_name)
        }
    }
}
