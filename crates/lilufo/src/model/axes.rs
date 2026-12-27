//! Variation space axes, `avar` v1/v2 mappings, bookmarks, and named instances (`axes.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Axis coordinate map keyed by OpenType 4-character axis tag or glyph-local axis name.
pub type CoordMap = BTreeMap<String, f64>;

/// A designspace location specified either by a `@bookmark` alias or explicit coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LocationSpec {
    /// Named bookmark reference such as `"@regular"` or `"@bold"`.
    Bookmark(String),
    /// Explicit coordinate map such as `{"wght": 700, "opsz": 8}`.
    Coords(CoordMap),
}

impl Default for LocationSpec {
    fn default() -> Self {
        Self::Coords(CoordMap::new())
    }
}

impl LocationSpec {
    /// Returns `true` when this location is an empty coordinate map (static font default).
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Coords(coords) if coords.is_empty())
    }

    /// Resolve this location spec to explicit coordinates using an optional `AxesDocument`.
    ///
    /// Built-in `"@default"` (and empty string `""`) resolves to:
    /// - `axes.bookmarks["default"]` if explicitly defined in `axes`,
    /// - otherwise `axes.default_location()` when `axes` is `Some`,
    /// - otherwise an empty `CoordMap` when `axes` is `None` (static single-master font).
    pub fn resolve(&self, axes: Option<&AxesDocument>) -> Result<CoordMap, String> {
        match self {
            Self::Coords(coords) => Ok(coords.clone()),
            Self::Bookmark(name) => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Ok(axes.map(AxesDocument::default_location).unwrap_or_default());
                }
                let key = trimmed.strip_prefix('@').unwrap_or(trimmed);
                if key == "default" {
                    return Ok(match axes {
                        Some(axes) => axes
                            .bookmarks
                            .get("default")
                            .map(|b| b.at.clone())
                            .unwrap_or_else(|| axes.default_location()),
                        None => CoordMap::new(),
                    });
                }
                let Some(axes) = axes else {
                    return Err(format!(
                        "bookmark {name:?} referenced without an axes document"
                    ));
                };
                let Some(bookmark) = axes.bookmarks.get(key) else {
                    return Err(format!("unknown bookmark {name:?}"));
                };
                Ok(bookmark.at.clone())
            }
        }
    }
}

/// Axis classification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AxisKind {
    /// Continuous OpenType `fvar` user axis (`wght`, `wdth`, `opsz`).
    #[default]
    Continuous,
    /// Discrete style axis (`ital`: `[0, 1]`).
    Discrete,
    /// Hidden internal or parametric structural axis (`XOPQ`, `YOPQ`, `XTRA`).
    Parametric,
}

/// One designspace axis definition (font-wide or glyph-local).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Axis {
    pub tag: String,
    pub name: String,
    #[serde(default)]
    pub kind: AxisKind,
    #[serde(default)]
    pub hidden: bool,
    pub min: f64,
    pub default: f64,
    pub max: f64,
    /// Discrete allowed values when `kind == Discrete`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<f64>,
    /// Optional piecewise `[user, design]` coordinate mapping (`avar` v1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub map: Vec<[f64; 2]>,
}

impl Axis {
    /// Map a user-space value into design space through `self.map`.
    pub fn user_to_design(&self, user: f64) -> f64 {
        if self.map.is_empty() {
            return user;
        }
        let first = self.map[0];
        if user <= first[0] {
            return first[1] + (user - first[0]);
        }
        for pair in self.map.windows(2) {
            let [x0, y0] = pair[0];
            let [x1, y1] = pair[1];
            if user <= x1 {
                let span = x1 - x0;
                return if span.abs() < f64::EPSILON {
                    y0
                } else {
                    y0 + (user - x0) / span * (y1 - y0)
                };
            }
        }
        let last = self.map[self.map.len() - 1];
        last[1] + (user - last[0])
    }

    /// Map a design-space value back into user space through the inverse of `self.map`.
    pub fn design_to_user(&self, design: f64) -> f64 {
        if self.map.is_empty() {
            return design;
        }
        let first = self.map[0];
        if design <= first[1] {
            return first[0] + (design - first[1]);
        }
        for pair in self.map.windows(2) {
            let [x0, y0] = pair[0];
            let [x1, y1] = pair[1];
            if design <= y1 {
                let span = y1 - y0;
                return if span.abs() < f64::EPSILON {
                    x0
                } else {
                    x0 + (design - y0) / span * (x1 - x0)
                };
            }
        }
        let last = self.map[self.map.len() - 1];
        last[0] + (design - last[1])
    }

    /// Normalize a user-space coordinate into `[-1.0, 1.0]` around `self.default`.
    pub fn normalize(&self, user: f64) -> f64 {
        let design = self.user_to_design(user);
        let d_min = self.user_to_design(self.min);
        let d_def = self.user_to_design(self.default);
        let d_max = self.user_to_design(self.max);
        if (design - d_def).abs() < f64::EPSILON {
            0.0
        } else if design < d_def {
            let span = d_def - d_min;
            if span.abs() < f64::EPSILON {
                0.0
            } else {
                ((design - d_def) / span).clamp(-1.0, 0.0)
            }
        } else {
            let span = d_max - d_def;
            if span.abs() < f64::EPSILON {
                0.0
            } else {
                ((design - d_def) / span).clamp(0.0, 1.0)
            }
        }
    }

    /// Denormalize `[-1.0, 1.0]` back into user space via `design_to_user`.
    pub fn denormalize(&self, norm: f64) -> f64 {
        let d_min = self.user_to_design(self.min);
        let d_def = self.user_to_design(self.default);
        let d_max = self.user_to_design(self.max);
        let design = if norm < 0.0 {
            d_def + norm.clamp(-1.0, 0.0) * (d_def - d_min)
        } else {
            d_def + norm.clamp(0.0, 1.0) * (d_max - d_def)
        };
        self.design_to_user(design).clamp(self.min, self.max)
    }
}

/// Multi-dimensional axis coupling or designspace fence rule (`avar` Version 2.0).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Avar2Rule {
    /// Regional tent `[min, peak, max]` in user space per axis tag.
    pub when: BTreeMap<String, [f64; 3]>,
    /// Output coordinate adjustments per target axis tag.
    pub set: CoordMap,
}

/// Expected glyph coverage at a named bookmark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BookmarkCoverage {
    /// Traditional master-like bookmark expected across all non-invariant glyphs.
    #[default]
    Full,
    /// Optional sparse correction coordinate.
    Sparse,
}

/// A named designspace bookmark (`@regular`, `@bold`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Bookmark {
    pub at: CoordMap,
    #[serde(default)]
    pub coverage: BookmarkCoverage,
}

/// A named static export instance (`fvar` NamedInstanceRecord).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NamedInstance {
    pub name: String,
    /// Optional family name override for multi-family DesignSpace instances (e.g. `"Noto Sans Devanagari UI"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
    pub at: LocationSpec,
    /// Declarative static-instance glyph swaps (replacing Glyphs `Rename Glyphs` custom parameters).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub glyph_swaps: BTreeMap<String, String>,
}

/// Variation space document (`axes.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AxesDocument {
    #[serde(default)]
    pub axes: Vec<Axis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub avar2: Vec<Avar2Rule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bookmarks: BTreeMap<String, Bookmark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<NamedInstance>,
}

impl AxesDocument {
    /// Look up an axis by tag.
    pub fn axis(&self, tag: &str) -> Option<&Axis> {
        self.axes.iter().find(|axis| axis.tag == tag)
    }

    /// Default coordinates across all defined axes.
    pub fn default_location(&self) -> CoordMap {
        self.axes
            .iter()
            .map(|axis| (axis.tag.clone(), axis.default))
            .collect()
    }

    /// Apply multi-axis `avar2` coupling rules simultaneously from the common user-space input
    /// (spec §4.1 stage 3), summing all rule deltas before clamping once to `[min, max]`.
    pub fn apply_avar2(&self, user_loc: &CoordMap) -> CoordMap {
        if self.avar2.is_empty() {
            return user_loc.clone();
        }
        let mut deltas: BTreeMap<String, f64> = BTreeMap::new();
        for rule in &self.avar2 {
            let mut weight = 1.0;
            for (axis_tag, &[min, peak, max]) in &rule.when {
                let val = user_loc
                    .get(axis_tag)
                    .copied()
                    .or_else(|| self.axis(axis_tag).map(|a| a.default))
                    .unwrap_or(peak);
                weight *= tent_scalar(min, peak, max, val);
                if weight == 0.0 {
                    break;
                }
            }
            if weight.abs() < 1e-9 {
                continue;
            }
            for (target_tag, &delta) in &rule.set {
                *deltas.entry(target_tag.clone()).or_insert(0.0) += weight * delta;
            }
        }
        let mut eff = user_loc.clone();
        for (target_tag, total_delta) in deltas {
            if let Some(ax) = self.axis(&target_tag) {
                let base = user_loc.get(&target_tag).copied().unwrap_or(ax.default);
                eff.insert(target_tag, (base + total_delta).clamp(ax.min, ax.max));
            }
        }
        eff
    }
}

/// Evaluate a standard OpenType triangular support tent `[min, peak, max]` at coordinate `value`.
pub fn tent_scalar(min: f64, peak: f64, max: f64, value: f64) -> f64 {
    if (value - peak).abs() < 1e-9 {
        return 1.0;
    }
    if value < peak {
        if value <= min || (peak - min).abs() < 1e-9 {
            0.0
        } else {
            ((value - min) / (peak - min)).clamp(0.0, 1.0)
        }
    } else if value >= max || (max - peak).abs() < 1e-9 {
        0.0
    } else {
        ((max - value) / (max - peak)).clamp(0.0, 1.0)
    }
}
