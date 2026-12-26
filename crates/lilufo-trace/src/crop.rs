//! Specimen crop slicing, border padding, optional border-speck removal, upscaling,
//! and exact pixel-to-UPM coordinate transforms.

use std::collections::VecDeque;

use img2bez::image::{GrayImage, Luma, imageops};
use lilufo::model::{EvidenceRef, SpecimenLine};

/// White border margin added on all 4 sides of a crop before tracing so ink
/// near `crop_px` edges never touches the image boundary.
pub const BORDER_PAD_PX: u32 = 12;

/// Auto-upscale threshold: crops whose max dimension is below this are upscaled
/// by `AUTO_UPSCALE_FACTOR` via CatmullRom before tracing.
pub const AUTO_UPSCALE_MAX_DIM: u32 = 240;

/// Default upscale factor for small specimen crops.
pub const AUTO_UPSCALE_FACTOR: u32 = 4;

/// A cropped specimen slice together with its exact sheet-pixel coordinate frame.
#[derive(Clone, Debug)]
pub struct SlicedCrop {
    /// Raw (unpadded) grayscale crop corresponding to integer sheet pixels
    /// `[raw_x0 .. raw_x0 + raw_w, raw_y0 .. raw_y0 + raw_h]`.
    pub raw_crop: GrayImage,
    /// Optional border-speck-cleaned copy of `raw_crop` (identical to `raw_crop`
    /// when `clean_border_specks == false`).
    pub trace_crop: GrayImage,
    /// Top-left sheet pixel coordinate of `raw_crop` (integer pixel origin).
    pub raw_x0: i64,
    pub raw_y0: i64,
    /// Dimensions of `raw_crop`.
    pub raw_w: u32,
    pub raw_h: u32,
    /// White border padding applied on all 4 sides when building the traced bitmap.
    pub pad_px: u32,
    /// Upscale factor applied to the padded image before calling `img2bez`.
    pub upscale: u32,
    /// Number of tiny border-touching specks removed (0 if disabled or none found).
    pub removed_specks: usize,
    /// Otsu threshold computed on `trace_crop`.
    pub otsu_threshold: u8,
}

impl SlicedCrop {
    /// Height in un-upscaled padded pixels (`raw_h + 2 * pad_px`).
    pub fn padded_height(&self) -> u32 {
        self.raw_h + 2 * self.pad_px
    }

    /// Width in un-upscaled padded pixels (`raw_w + 2 * pad_px`).
    pub fn padded_width(&self) -> u32 {
        self.raw_w + 2 * self.pad_px
    }

    /// Build the padded (and optionally CatmullRom-upscaled) grayscale bitmap ready
    /// for `img2bez::trace_gray`.
    pub fn build_trace_bitmap(&self) -> GrayImage {
        let pw = self.padded_width();
        let ph = self.padded_height();
        let mut padded = GrayImage::from_pixel(pw, ph, Luma([255]));
        for y in 0..self.raw_h {
            for x in 0..self.raw_w {
                padded.put_pixel(
                    x + self.pad_px,
                    y + self.pad_px,
                    *self.trace_crop.get_pixel(x, y),
                );
            }
        }
        if self.upscale > 1 {
            imageops::resize(
                &padded,
                pw * self.upscale,
                ph * self.upscale,
                imageops::FilterType::CatmullRom,
            )
        } else {
            padded
        }
    }

    /// Exact `img2bez::TraceOptions::em_height` matching `line.px_per_upm` for the padded crop.
    ///
    /// Because `img2bez` maps the full bitmap height to `opts.em_height` in y-up coordinates,
    /// setting `em_height = padded_height / px_per_upm` ensures the traced outline is natively
    /// at exact UPM scale regardless of the `upscale` multiplier.
    pub fn em_height_for_line(&self, line: &SpecimenLine) -> f64 {
        f64::from(self.padded_height()) / line.px_per_upm
    }

    /// Convert a point `(x_bez, y_bez)` from `img2bez` neutral y-up space
    /// (with `opts.em_height = self.em_height_for_line(line)`) into calibrated
    /// glyph UPM coordinates relative to `ev.origin_px`.
    pub fn bez_to_calibrated_upm(
        &self,
        pt: [f64; 2],
        line: &SpecimenLine,
        ev: &EvidenceRef,
    ) -> Option<[f64; 2]> {
        let px_per_upm = line.px_per_upm;
        let pad_f = f64::from(self.pad_px);
        let padded_h_f = f64::from(self.padded_height());

        // `img2bez` maps y-up padded pixel `(x_pad, padded_h - y_pad)` by `scale = 1 / px_per_upm`.
        let x_pad = pt[0] * px_per_upm;
        let y_pad = padded_h_f - pt[1] * px_per_upm;

        let sheet_x = (self.raw_x0 as f64 - pad_f) + x_pad;
        let sheet_y = (self.raw_y0 as f64 - pad_f) + y_pad;
        line.pixel_to_upm([sheet_x, sheet_y], ev.origin_px)
    }
}

/// Slice `[cx, cy, cw, ch]` from a full grayscale specimen sheet, optionally clean tiny
/// border-touching edge specks, and compute padding & upscale parameters.
pub fn slice_specimen_crop(
    sheet_img: &GrayImage,
    crop_px: [f64; 4],
    clean_border_specks: bool,
    explicit_upscale: Option<u32>,
) -> Result<SlicedCrop, String> {
    let [cx, cy, cw, ch] = crop_px;
    if !cx.is_finite() || !cy.is_finite() || !cw.is_finite() || !ch.is_finite() {
        return Err(format!("non-finite crop_px: {crop_px:?}"));
    }
    if cw <= 0.0 || ch <= 0.0 {
        return Err(format!(
            "crop_px must have positive width and height: {crop_px:?}"
        ));
    }

    let raw_x0 = cx.floor() as i64;
    let raw_y0 = cy.floor() as i64;
    let raw_x1 = (cx + cw).ceil() as i64;
    let raw_y1 = (cy + ch).ceil() as i64;
    let raw_w = (raw_x1 - raw_x0).max(1) as u32;
    let raw_h = (raw_y1 - raw_y0).max(1) as u32;

    let (img_w, img_h) = sheet_img.dimensions();
    let mut raw_crop = GrayImage::from_pixel(raw_w, raw_h, Luma([255]));
    for y in 0..raw_h {
        let sy = raw_y0 + i64::from(y);
        if sy < 0 || sy >= i64::from(img_h) {
            continue;
        }
        for x in 0..raw_w {
            let sx = raw_x0 + i64::from(x);
            if sx < 0 || sx >= i64::from(img_w) {
                continue;
            }
            raw_crop.put_pixel(x, y, *sheet_img.get_pixel(sx as u32, sy as u32));
        }
    }

    let (trace_crop, removed_specks) = if clean_border_specks {
        remove_border_specks(&raw_crop)
    } else {
        (raw_crop.clone(), 0)
    };

    let otsu_threshold = otsu_level(&trace_crop);
    let pad_px = BORDER_PAD_PX;
    let padded_max = (raw_w + 2 * pad_px).max(raw_h + 2 * pad_px);
    let upscale = match explicit_upscale {
        Some(u) => u.max(1),
        None => {
            if padded_max < AUTO_UPSCALE_MAX_DIM {
                AUTO_UPSCALE_FACTOR
            } else {
                1
            }
        }
    };

    Ok(SlicedCrop {
        raw_crop,
        trace_crop,
        raw_x0,
        raw_y0,
        raw_w,
        raw_h,
        pad_px,
        upscale,
        removed_specks,
        otsu_threshold,
    })
}

/// Standard Otsu binarization threshold for an 8-bit grayscale image.
pub fn otsu_level(img: &GrayImage) -> u8 {
    let mut hist = [0u64; 256];
    for p in img.pixels() {
        hist[usize::from(p.0[0])] += 1;
    }
    let total: u64 = hist.iter().sum();
    if total == 0 {
        return 127;
    }

    let mut sum_all = 0.0f64;
    for (i, &count) in hist.iter().enumerate() {
        sum_all += (i as f64) * (count as f64);
    }

    let mut sum_bg = 0.0f64;
    let mut weight_bg = 0u64;
    let mut best_var = -1.0f64;
    let mut best_thresh = 127u8;

    for (t, &count) in hist.iter().enumerate() {
        weight_bg += count;
        if weight_bg == 0 {
            continue;
        }
        let weight_fg = total - weight_bg;
        if weight_fg == 0 {
            break;
        }
        sum_bg += (t as f64) * (count as f64);
        let mean_bg = sum_bg / (weight_bg as f64);
        let mean_fg = (sum_all - sum_bg) / (weight_fg as f64);
        let diff = mean_bg - mean_fg;
        let var_between = (weight_bg as f64) * (weight_fg as f64) * diff * diff;
        if var_between > best_var {
            best_var = var_between;
            best_thresh = t as u8;
        }
    }
    best_thresh
}

/// Remove tiny disconnected ink components (`area < 5%` of the dominant component)
/// that touch the outer border of `raw_crop`.
pub fn remove_border_specks(raw_crop: &GrayImage) -> (GrayImage, usize) {
    let (w, h) = raw_crop.dimensions();
    if w < 3 || h < 3 {
        return (raw_crop.clone(), 0);
    }
    let thresh = otsu_level(raw_crop);
    let iso = f64::from(thresh) + 0.5;
    let total = (w as usize) * (h as usize);
    let mut labels = vec![0u32; total];
    let mut comp_areas: Vec<usize> = Vec::new();
    let mut comp_touches_border: Vec<bool> = Vec::new();
    let mut queue: VecDeque<(u32, u32)> = VecDeque::new();

    let is_ink = |x: u32, y: u32| -> bool { f64::from(raw_crop.get_pixel(x, y).0[0]) < iso };

    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if labels[idx] != 0 || !is_ink(x, y) {
                continue;
            }
            let comp_id = (comp_areas.len() + 1) as u32;
            labels[idx] = comp_id;
            queue.push_back((x, y));
            let mut area = 0usize;
            let mut touches = false;

            while let Some((cx, cy)) = queue.pop_front() {
                area += 1;
                if cx == 0 || cy == 0 || cx + 1 == w || cy + 1 == h {
                    touches = true;
                }
                let x_min = cx.saturating_sub(1);
                let x_max = (cx + 1).min(w - 1);
                let y_min = cy.saturating_sub(1);
                let y_max = (cy + 1).min(h - 1);
                for ny in y_min..=y_max {
                    for nx in x_min..=x_max {
                        let nidx = (ny as usize) * (w as usize) + (nx as usize);
                        if labels[nidx] == 0 && is_ink(nx, ny) {
                            labels[nidx] = comp_id;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            comp_areas.push(area);
            comp_touches_border.push(touches);
        }
    }

    if comp_areas.len() <= 1 {
        return (raw_crop.clone(), 0);
    }

    let main_area = comp_areas.iter().copied().max().unwrap_or(0);
    if main_area == 0 {
        return (raw_crop.clone(), 0);
    }

    let mut remove_comp = vec![false; comp_areas.len() + 1];
    let mut removed_count = 0usize;
    for (idx, (&area, &touches)) in comp_areas.iter().zip(&comp_touches_border).enumerate() {
        if touches && area < main_area && (area as f64) < 0.05 * (main_area as f64) {
            remove_comp[idx + 1] = true;
            removed_count += 1;
        }
    }

    if removed_count == 0 {
        return (raw_crop.clone(), 0);
    }

    // Estimate background luma from the 95th percentile so masked regions match paper ground.
    let mut lumas: Vec<u8> = raw_crop.pixels().map(|p| p.0[0]).collect();
    lumas.sort_unstable();
    let bg_luma = lumas[(lumas.len() * 95 / 100).min(lumas.len() - 1)].max(240);

    let mut cleaned = raw_crop.clone();
    let mut masked = vec![false; total];
    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            let lbl = labels[idx] as usize;
            if lbl != 0 && remove_comp[lbl] {
                cleaned.put_pixel(x, y, Luma([bg_luma]));
                masked[idx] = true;
            }
        }
    }

    // Also clear 1px anti-aliased fringe immediately bordering masked specks (only if
    // not adjacent to any kept ink component).
    for y in 0..h {
        for x in 0..w {
            let idx = (y as usize) * (w as usize) + (x as usize);
            if masked[idx] || labels[idx] != 0 {
                continue;
            }
            let x_min = x.saturating_sub(1);
            let x_max = (x + 1).min(w - 1);
            let y_min = y.saturating_sub(1);
            let y_max = (y + 1).min(h - 1);
            let mut near_masked = false;
            let mut near_kept = false;
            for ny in y_min..=y_max {
                for nx in x_min..=x_max {
                    let nidx = (ny as usize) * (w as usize) + (nx as usize);
                    if masked[nidx] {
                        near_masked = true;
                    } else if labels[nidx] != 0 && !remove_comp[labels[nidx] as usize] {
                        near_kept = true;
                    }
                }
            }
            if near_masked && !near_kept {
                cleaned.put_pixel(x, y, Luma([bg_luma]));
            }
        }
    }

    (cleaned, removed_count)
}
