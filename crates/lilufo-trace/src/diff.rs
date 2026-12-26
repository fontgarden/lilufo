//! Exact `tiny-skia` supersampled raster silhouette IoU, soft coverage L1/IoU,
//! and O(W*H) Euclidean distance-transform boundary error evaluation.

use img2bez::image::GrayImage;
use kurbo::{BezPath, PathEl};
use lilufo::model::{Contour, EvidenceRef, GridMembership, GridSpec, SpecimenLine};
use serde::Serialize;

use crate::convert::lilufo_contour_to_bezpath;
use crate::crop::{SlicedCrop, otsu_level};

/// Supersampling factor for anti-aliased `tiny-skia` rasterization into crop pixels.
const SUPERSAMPLE: u32 = 4;

/// Numeric silhouette & topology metrics for one glyph compared against its specimen crop.
#[derive(Clone, Debug, Serialize)]
pub struct DiffMetrics {
    pub iou: f64,
    pub soft_iou: f64,
    pub soft_l1: f64,
    pub max_error_upm: f64,
    pub on_curve_count: usize,
    pub contour_count: usize,
    pub off_grid_points: usize,
    pub scan_ink_px: usize,
    pub vec_ink_px: usize,
    pub intersection_px: usize,
    pub union_px: usize,
    pub x_shift_upm: f64,
}

/// Full diff evaluation output, including per-pixel masks for Panel 3 rendering.
#[derive(Clone, Debug)]
pub struct DiffEvaluation {
    pub metrics: DiffMetrics,
    pub width: u32,
    pub height: u32,
    /// Binary scan ink mask (length `width * height`, row-major).
    pub scan_mask: Vec<bool>,
    /// Binary vector ink mask (length `width * height`, row-major).
    pub vec_mask: Vec<bool>,
}

/// Build the exact `tiny_skia::Transform` mapping glyph UPM coordinates `(x, y)`
/// (shifted horizontally by `-x_shift_upm` to align back onto `ev.origin_px`)
/// into `raw_crop` pixel space multiplied by `scale_mul`.
pub fn upm_to_crop_transform(
    line: &SpecimenLine,
    ev: &EvidenceRef,
    crop: &SlicedCrop,
    x_shift_upm: f64,
    scale_mul: f64,
) -> Option<tiny_skia::Transform> {
    let (u, v) = line.basis()?;
    let s = line.px_per_upm;
    let ox = ev.origin_px[0] - (crop.raw_x0 as f64);
    let oy = ev.origin_px[1] - (crop.raw_y0 as f64);

    // sheet_x - raw_x0 = ox + ((x - x_shift) * u0 + y * v0) * s
    // sheet_y - raw_y0 = oy + ((x - x_shift) * u1 + y * v1) * s
    let sx = (u[0] * s * scale_mul) as f32;
    let kx = (v[0] * s * scale_mul) as f32;
    let ky = (u[1] * s * scale_mul) as f32;
    let sy = (v[1] * s * scale_mul) as f32;
    let tx = ((ox - x_shift_upm * u[0] * s) * scale_mul) as f32;
    let ty = ((oy - x_shift_upm * u[1] * s) * scale_mul) as f32;

    Some(tiny_skia::Transform {
        sx,
        kx,
        ky,
        sy,
        tx,
        ty,
    })
}

/// Convert a slice of `kurbo::BezPath`s into one combined `tiny_skia::Path`.
pub fn bezpaths_to_skia_path(
    paths: &[BezPath],
    transform: tiny_skia::Transform,
) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    for path in paths {
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    let (x, y) = apply_transform(p.x, p.y, transform);
                    pb.move_to(x, y);
                }
                PathEl::LineTo(p) => {
                    let (x, y) = apply_transform(p.x, p.y, transform);
                    pb.line_to(x, y);
                }
                PathEl::QuadTo(c, p) => {
                    let (cx, cy) = apply_transform(c.x, c.y, transform);
                    let (px, py) = apply_transform(p.x, p.y, transform);
                    pb.quad_to(cx, cy, px, py);
                }
                PathEl::CurveTo(c1, c2, p) => {
                    let (c1x, c1y) = apply_transform(c1.x, c1.y, transform);
                    let (c2x, c2y) = apply_transform(c2.x, c2.y, transform);
                    let (px, py) = apply_transform(p.x, p.y, transform);
                    pb.cubic_to(c1x, c1y, c2x, c2y, px, py);
                }
                PathEl::ClosePath => pb.close(),
            }
        }
    }
    pb.finish()
}

#[inline]
pub fn apply_transform(x: f64, y: f64, t: tiny_skia::Transform) -> (f32, f32) {
    let xf = x as f32;
    let yf = y as f32;
    (t.sx * xf + t.kx * yf + t.tx, t.ky * xf + t.sy * yf + t.ty)
}

/// Evaluate exact supersampled silhouette IoU, soft coverage L1/IoU, boundary error in UPM,
/// and topology/grid stats for `contours` against `crop.trace_crop`.
pub fn evaluate_diff(
    contours: &[Contour],
    crop: &SlicedCrop,
    line: &SpecimenLine,
    ev: &EvidenceRef,
    x_shift_upm: f64,
    grid: Option<&GridSpec>,
) -> Result<DiffEvaluation, String> {
    let w = crop.raw_w;
    let h = crop.raw_h;
    if w == 0 || h == 0 {
        return Err("empty crop dimensions".into());
    }

    let paths: Vec<BezPath> = contours.iter().map(lilufo_contour_to_bezpath).collect();
    let transform = upm_to_crop_transform(line, ev, crop, x_shift_upm, f64::from(SUPERSAMPLE))
        .ok_or_else(|| format!("invalid specimen line calibration for {:?}", line.id))?;

    let vec_cov = rasterize_coverage(&paths, w, h, SUPERSAMPLE, transform)?;
    let (scan_mask, scan_cov) = scan_masks(&crop.trace_crop);

    let total = (w as usize) * (h as usize);
    let mut vec_mask = vec![false; total];
    let mut scan_ink_px = 0usize;
    let mut vec_ink_px = 0usize;
    let mut inter_px = 0usize;
    let mut union_px = 0usize;

    let mut soft_inter = 0.0f64;
    let mut soft_union = 0.0f64;
    let mut soft_abs_diff = 0.0f64;

    for i in 0..total {
        let s_ink = scan_mask[i];
        let v_ink = vec_cov[i] >= 0.5;
        vec_mask[i] = v_ink;
        if s_ink {
            scan_ink_px += 1;
        }
        if v_ink {
            vec_ink_px += 1;
        }
        if s_ink && v_ink {
            inter_px += 1;
        }
        if s_ink || v_ink {
            union_px += 1;
        }
        let sc = scan_cov[i];
        let vc = vec_cov[i];
        soft_inter += sc.min(vc);
        soft_union += sc.max(vc);
        soft_abs_diff += (sc - vc).abs();
    }

    let iou = if union_px > 0 {
        (inter_px as f64) / (union_px as f64)
    } else {
        1.0
    };
    let soft_iou = if soft_union > 1e-9 {
        soft_inter / soft_union
    } else {
        1.0
    };
    let soft_l1 = if soft_union > 1e-9 {
        soft_abs_diff / soft_union
    } else {
        0.0
    };

    let max_err_px = symmetric_boundary_hausdorff_px(w as usize, h as usize, &scan_mask, &vec_mask);
    let max_error_upm = if line.px_per_upm > 0.0 {
        max_err_px / line.px_per_upm
    } else {
        0.0
    };

    let (on_curve_count, off_grid_points) = count_nodes_and_off_grid(contours, grid);

    Ok(DiffEvaluation {
        metrics: DiffMetrics {
            iou,
            soft_iou,
            soft_l1,
            max_error_upm,
            on_curve_count,
            contour_count: contours.len(),
            off_grid_points,
            scan_ink_px,
            vec_ink_px,
            intersection_px: inter_px,
            union_px,
            x_shift_upm,
        },
        width: w,
        height: h,
        scan_mask,
        vec_mask,
    })
}

/// Estimate an automatic horizontal UPM shift (along the baseline only, never altering `y`)
/// that centers the vector ink horizontally on the scan ink when no recorded `x_shift_upm`
/// is available and raw `origin_px` alignment fails to overlap.
pub fn estimate_centroid_x_shift_upm(
    contours: &[Contour],
    crop: &SlicedCrop,
    line: &SpecimenLine,
    ev: &EvidenceRef,
) -> Option<f64> {
    let (u, _v) = line.basis()?;
    let (scan_mask, _) = scan_masks(&crop.trace_crop);
    let w = crop.raw_w as usize;
    let h = crop.raw_h as usize;

    let mut scan_sum = 0.0f64;
    let mut scan_cnt = 0usize;
    for y in 0..h {
        for x in 0..w {
            if scan_mask[y * w + x] {
                let sheet_x = crop.raw_x0 as f64 + (x as f64) + 0.5;
                let sheet_y = crop.raw_y0 as f64 + (y as f64) + 0.5;
                let rx = sheet_x - ev.origin_px[0];
                let ry = sheet_y - ev.origin_px[1];
                let x_upm = (rx * u[0] + ry * u[1]) / line.px_per_upm;
                scan_sum += x_upm;
                scan_cnt += 1;
            }
        }
    }
    if scan_cnt == 0 {
        return None;
    }
    let scan_cx_upm = scan_sum / (scan_cnt as f64);

    // Compute vector horizontal center from its evaluated BezPath bounds.
    let paths: Vec<BezPath> = contours.iter().map(lilufo_contour_to_bezpath).collect();
    use kurbo::Shape;
    let bbox = paths
        .iter()
        .map(|p| p.bounding_box())
        .reduce(|a, b| a.union(b))?;
    let vec_cx_upm = (bbox.x0 + bbox.x1) * 0.5;
    Some(vec_cx_upm - scan_cx_upm)
}

fn rasterize_coverage(
    paths: &[BezPath],
    w: u32,
    h: u32,
    ss: u32,
    transform: tiny_skia::Transform,
) -> Result<Vec<f64>, String> {
    let sw = w
        .checked_mul(ss)
        .ok_or_else(|| "supersampled width overflow".to_owned())?;
    let sh = h
        .checked_mul(ss)
        .ok_or_else(|| "supersampled height overflow".to_owned())?;
    let mut pm = tiny_skia::Pixmap::new(sw, sh)
        .ok_or_else(|| format!("failed to allocate {sw}x{sh} pixmap"))?;

    if let Some(sk_path) = bezpaths_to_skia_path(paths, transform) {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(tiny_skia::Color::BLACK);
        paint.anti_alias = true;
        pm.fill_path(
            &sk_path,
            &paint,
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::identity(),
            None,
        );
    }

    let pixels = pm.pixels();
    let sw_u = sw as usize;
    let ss_u = ss as usize;
    let denom = (ss_u * ss_u) as f64 * 255.0;
    let mut cov = vec![0.0f64; (w as usize) * (h as usize)];

    for y in 0..(h as usize) {
        for x in 0..(w as usize) {
            let mut sum = 0u32;
            for sy in 0..ss_u {
                let row_off = (y * ss_u + sy) * sw_u + x * ss_u;
                for sx in 0..ss_u {
                    sum += u32::from(pixels[row_off + sx].alpha());
                }
            }
            cov[y * (w as usize) + x] = f64::from(sum) / denom;
        }
    }
    Ok(cov)
}

fn scan_masks(crop: &GrayImage) -> (Vec<bool>, Vec<f64>) {
    let (w, h) = crop.dimensions();
    let total = (w as usize) * (h as usize);
    let thresh = otsu_level(crop);
    let iso = f64::from(thresh) + 0.5;

    let mut lumas: Vec<u8> = crop.pixels().map(|p| p.0[0]).collect();
    lumas.sort_unstable();
    let ink_luma = if lumas.is_empty() {
        0.0
    } else {
        f64::from(lumas[lumas.len() * 2 / 100])
    };
    let bg_luma = if lumas.is_empty() {
        255.0
    } else {
        f64::from(lumas[(lumas.len() * 98 / 100).min(lumas.len() - 1)])
    };
    let span = (bg_luma - ink_luma).max(1.0);

    let mut mask = Vec::with_capacity(total);
    let mut cov = Vec::with_capacity(total);
    for y in 0..h {
        for x in 0..w {
            let v = f64::from(crop.get_pixel(x, y).0[0]);
            mask.push(v < iso);
            cov.push(((bg_luma - v) / span).clamp(0.0, 1.0));
        }
    }
    (mask, cov)
}

fn count_nodes_and_off_grid(contours: &[Contour], grid: Option<&GridSpec>) -> (usize, usize) {
    let mut on_curve = 0usize;
    let mut off_grid = 0usize;
    for contour in contours {
        for seg in &contour.segments {
            if let Some((_id, pos)) = seg.on_curve() {
                on_curve += 1;
                if let Some(g) = grid
                    && g.classify(pos[0], pos[1]) == GridMembership::OffGrid
                {
                    off_grid += 1;
                }
            }
        }
    }
    (on_curve, off_grid)
}

/// Extract 4-connected boundary pixels (ink pixels adjacent to at least one non-ink pixel
/// or crop edge).
fn extract_boundary(w: usize, h: usize, mask: &[bool]) -> Vec<bool> {
    let mut boundary = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !mask[i] {
                continue;
            }
            let on_edge = x == 0
                || y == 0
                || x + 1 == w
                || y + 1 == h
                || !mask[i - 1]
                || !mask[i + 1]
                || !mask[i - w]
                || !mask[i + w];
            if on_edge {
                boundary[i] = true;
            }
        }
    }
    boundary
}

/// Exact symmetric Hausdorff boundary distance in pixels using Felzenszwalb-Huttenlocher
/// O(W * H) squared Euclidean distance transform.
fn symmetric_boundary_hausdorff_px(w: usize, h: usize, a: &[bool], b: &[bool]) -> f64 {
    let ba = extract_boundary(w, h, a);
    let bb = extract_boundary(w, h, b);
    let has_a = ba.iter().any(|&v| v);
    let has_b = bb.iter().any(|&v| v);
    if !has_a && !has_b {
        return 0.0;
    }
    if !has_a || !has_b {
        return (w as f64).hypot(h as f64);
    }

    let dt_a = euclidean_dt_sq_2d(w, h, &ba);
    let dt_b = euclidean_dt_sq_2d(w, h, &bb);

    let mut max_sq = 0.0f64;
    for i in 0..(w * h) {
        if ba[i] && dt_b[i] > max_sq {
            max_sq = dt_b[i];
        }
        if bb[i] && dt_a[i] > max_sq {
            max_sq = dt_a[i];
        }
    }
    max_sq.sqrt()
}

fn euclidean_dt_sq_2d(w: usize, h: usize, feature: &[bool]) -> Vec<f64> {
    const INF: f64 = 1e18;
    let mut grid = vec![INF; w * h];
    for i in 0..(w * h) {
        if feature[i] {
            grid[i] = 0.0;
        }
    }

    // 1D transform along columns.
    let mut col_in = vec![0.0f64; h];
    let mut col_out = vec![0.0f64; h];
    let mut v = vec![0usize; w.max(h) + 1];
    let mut z = vec![0.0f64; w.max(h) + 2];

    for x in 0..w {
        for y in 0..h {
            col_in[y] = grid[y * w + x];
        }
        dt_1d(&col_in, &mut col_out, &mut v, &mut z);
        for y in 0..h {
            grid[y * w + x] = col_out[y];
        }
    }

    // 1D transform along rows.
    let mut row_out = vec![0.0f64; w];
    for y in 0..h {
        let row_slice = &grid[y * w..(y + 1) * w];
        dt_1d(row_slice, &mut row_out, &mut v, &mut z);
        grid[y * w..(y + 1) * w].copy_from_slice(&row_out);
    }
    grid
}

fn dt_1d(f: &[f64], out: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;

    for q in 1..n {
        let qf = q as f64;
        loop {
            let vk = v[k];
            let vkf = vk as f64;
            let s = ((f[q] + qf * qf) - (f[vk] + vkf * vkf)) / (2.0 * (qf - vkf));
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f64::NEG_INFINITY;
                    z[1] = f64::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
    }

    let mut k = 0usize;
    for (q, slot) in out.iter_mut().enumerate().take(n) {
        let qf = q as f64;
        while z[k + 1] < qf {
            k += 1;
        }
        let d = qf - (v[k] as f64);
        *slot = d * d + f[v[k]];
    }
}
