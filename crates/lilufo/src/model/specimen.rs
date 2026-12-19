//! Calibrated specimen sheets and pixel-to-UPM transforms for image-to-OpenType workflows (`specimens.json`).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::axes::CoordMap;

/// Origin of a specimen reference image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpecimenProvenance {
    /// Historical or public-domain printed type specimen scan.
    #[default]
    PublicDomainScan,
    /// Reference sheet synthesized by a conditioned image model (such as Nano Banana / Imagen).
    GeneratedReference,
    /// Contemporary designer calligraphy or drawing scan.
    DesignerScan,
}

/// One calibrated line of text inside a specimen image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpecimenLine {
    pub id: String,
    pub text: String,
    /// Designspace location represented by this line (for example `{"opsz": 72}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub at: CoordMap,
    /// Deskew baseline segment `[[x0, y0], [x1, y1]]` in image pixel coordinates (`y` downward).
    pub baseline_px: [[f64; 2]; 2],
    /// Observed capital height in pixels along the line normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_height_px: Option<f64>,
    /// Observed lowercase x-height in pixels along the line normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_height_px: Option<f64>,
    /// Linear scale factor in pixels per font unit (`cap_height_px / cap_height_upm`).
    pub px_per_upm: f64,
}

impl SpecimenLine {
    /// Unit tangent `(ux, uy)` along the baseline and upward unit normal `(vx, vy)` (decreasing pixel `y`).
    pub fn basis(&self) -> Option<([f64; 2], [f64; 2])> {
        let [a, b] = self.baseline_px;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len < 1e-6 || self.px_per_upm <= 0.0 || !self.px_per_upm.is_finite() {
            return None;
        }
        let u = [dx / len, dy / len];
        // Image y points downward, so font +y points toward decreasing pixel y.
        let v = [u[1], -u[0]];
        Some((u, v))
    }

    /// Map an image pixel point `(px, py)` into font units relative to `origin_px`.
    pub fn pixel_to_upm(&self, px: [f64; 2], origin_px: [f64; 2]) -> Option<[f64; 2]> {
        let (u, v) = self.basis()?;
        let rx = px[0] - origin_px[0];
        let ry = px[1] - origin_px[1];
        let x = (rx * u[0] + ry * u[1]) / self.px_per_upm;
        let y = (rx * v[0] + ry * v[1]) / self.px_per_upm;
        Some([x, y])
    }

    /// Map a font-unit coordinate `(x, y)` back into image pixel coordinates relative to `origin_px`.
    pub fn upm_to_pixel(&self, upm: [f64; 2], origin_px: [f64; 2]) -> Option<[f64; 2]> {
        let (u, v) = self.basis()?;
        let sx = upm[0] * self.px_per_upm;
        let sy = upm[1] * self.px_per_upm;
        Some([
            origin_px[0] + sx * u[0] + sy * v[0],
            origin_px[1] + sx * u[1] + sy * v[1],
        ])
    }

    /// Baseline skew angle in degrees (positive = tilted downward to the right in pixel space).
    pub fn skew_degrees(&self) -> f64 {
        let [a, b] = self.baseline_px;
        (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees()
    }
}

/// One specimen sheet linked to a content-addressed asset pointer in `font.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpecimenSheet {
    /// Key inside `font.assets`.
    pub asset: String,
    #[serde(default)]
    pub provenance: SpecimenProvenance,
    pub width_px: u32,
    pub height_px: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_note: Option<String>,
    #[serde(default)]
    pub lines: Vec<SpecimenLine>,
}

/// Top-level `specimens.json` document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpecimensDocument {
    #[serde(default)]
    pub sheets: BTreeMap<String, SpecimenSheet>,
}
