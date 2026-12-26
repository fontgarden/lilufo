//! 4-panel Set-of-Mark diagnostic PNG renderer (`1200 x 360` px) with built-in
//! crisp `5x7` bitmap pixel font for Gemini vision inspection.

use std::fs;
use std::path::Path;

use kurbo::{BezPath, Shape};
use lilufo::model::{Contour, EvidenceRef, Segment, SmoothKind, SpecimenLine};
use tiny_skia::{
    Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Stroke, Transform,
};

use crate::convert::lilufo_contour_to_bezpath;
use crate::crop::SlicedCrop;
use crate::diff::{DiffEvaluation, apply_transform, bezpaths_to_skia_path, upm_to_crop_transform};

const TOTAL_W: u32 = 1200;
const TOTAL_H: u32 = 360;
const PANEL_W: u32 = 300;
const HEADER_H: u32 = 24;
const CONTENT_PAD: f64 = 16.0;

/// Optional typographic vertical metric guides in UPM for Panel 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct VerticalGuides {
    pub x_height: Option<f64>,
    pub cap_height: Option<f64>,
}

/// Inputs required to render the 4-panel Set-of-Mark diagnostic PNG.
pub struct FourPanelInput<'a> {
    pub glyph_name: &'a str,
    pub contours: &'a [Contour],
    pub advance_width: f64,
    pub crop: &'a SlicedCrop,
    pub line: &'a SpecimenLine,
    pub evidence: &'a EvidenceRef,
    pub diff: &'a DiffEvaluation,
    pub guides: VerticalGuides,
}

#[derive(Clone, Copy, Debug)]
struct PanelViewport {
    vx0: f64,
    vy0: f64,
    view_scale: f64,
    pad_x: f64,
    pad_y: f64,
}

struct NodeMarker {
    id: String,
    pos: (f32, f32),
    smooth: bool,
    centroid: (f32, f32),
}

/// Render and write the 4-panel Set-of-Mark diagnostic PNG (`1200 x 360` px):
///
/// 1. **Panel 1 (Raw Crop + Metric Guides):** Grayscale scan crop + thin cyan baseline,
///    x-height, and cap-height lines.
/// 2. **Panel 2 (Clean Vector Fill):** Pure black-on-white rendered `lilufo` glyph + light gray
///    LSB/RSB advance box lines.
/// 3. **Panel 3 (Pixel Diff Overlay):** Dark gray (`#222`) agreement, bright Red (`#E53935`)
///    missing scan ink, bright Blue (`#1E88E5`) extra vector ink.
/// 4. **Panel 4 (Node-ID Set-of-Mark Wireframe):** Thin outline, gray handle lines, purple
///    off-curve dots, green smooth on-curve dots, orange corner squares, crisp `5x7` bitmap
///    header (`IoU: 96.4%  nodes: 22`) and staggered node labels.
pub fn render_four_panel_png(output_path: &Path, input: &FourPanelInput<'_>) -> Result<(), String> {
    let FourPanelInput {
        glyph_name,
        contours,
        advance_width,
        crop,
        line,
        evidence: ev,
        diff,
        guides,
    } = *input;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create proof directory {}: {e}", parent.display()))?;
    }

    let mut canvas = Pixmap::new(TOTAL_W, TOTAL_H)
        .ok_or_else(|| "failed to allocate 1200x360 pixmap".to_owned())?;
    canvas.fill(Color::WHITE);

    let paths: Vec<BezPath> = contours.iter().map(lilufo_contour_to_bezpath).collect();
    let upm_to_crop = upm_to_crop_transform(line, ev, crop, diff.metrics.x_shift_upm, 1.0)
        .ok_or_else(|| "invalid specimen line transform".to_owned())?;

    // Compute a shared crop-space viewport framed around `raw_crop` (expanded if the
    // vector extends slightly beyond the crop) so all 4 panels align 1:1 visually.
    let mut vx0 = 0.0f64;
    let mut vy0 = 0.0f64;
    let mut vx1 = f64::from(crop.raw_w);
    let mut vy1 = f64::from(crop.raw_h);

    if let Some(bb) = paths
        .iter()
        .map(|p| p.bounding_box())
        .reduce(|a, b| a.union(b))
    {
        for (ux, uy) in [
            (bb.x0, bb.y0),
            (bb.x1, bb.y0),
            (bb.x0, bb.y1),
            (bb.x1, bb.y1),
        ] {
            let (cx, cy) = apply_transform(ux, uy, upm_to_crop);
            vx0 = vx0.min(f64::from(cx));
            vy0 = vy0.min(f64::from(cy));
            vx1 = vx1.max(f64::from(cx));
            vy1 = vy1.max(f64::from(cy));
        }
    }

    let span_w = (vx1 - vx0).max(1.0);
    let span_h = (vy1 - vy0).max(1.0);
    let avail_w = f64::from(PANEL_W) - CONTENT_PAD * 2.0;
    let avail_h = f64::from(TOTAL_H - HEADER_H) - CONTENT_PAD * 2.0;
    let view_scale = (avail_w / span_w).min(avail_h / span_h);
    let drawn_w = span_w * view_scale;
    let drawn_h = span_h * view_scale;
    let pad_x = (f64::from(PANEL_W) - drawn_w) * 0.5;
    let pad_y = f64::from(HEADER_H) + (f64::from(TOTAL_H - HEADER_H) - drawn_h) * 0.5;
    let viewport = PanelViewport {
        vx0,
        vy0,
        view_scale,
        pad_x,
        pad_y,
    };

    let upm_to_panel = |panel_idx: u32| -> Transform {
        let s = view_scale as f32;
        let px0 = (f64::from(panel_idx * PANEL_W) + pad_x - vx0 * view_scale) as f32;
        let py0 = (pad_y - vy0 * view_scale) as f32;
        Transform {
            sx: upm_to_crop.sx * s,
            kx: upm_to_crop.kx * s,
            ky: upm_to_crop.ky * s,
            sy: upm_to_crop.sy * s,
            tx: upm_to_crop.tx * s + px0,
            ty: upm_to_crop.ty * s + py0,
        }
    };

    // ── Panel 1: Raw Crop + Metric Guides ─────────────────────────────────────
    draw_grayscale_crop(&mut canvas, 0, &crop.raw_crop, viewport);
    let t0 = upm_to_panel(0);
    let cyan = Color::from_rgba8(0, 172, 193, 255);
    let cyan_soft = Color::from_rgba8(0, 172, 193, 180);
    draw_upm_horizontal_guide(&mut canvas, 0, t0, 0.0, cyan, false);
    if let Some(xh) = guides.x_height {
        draw_upm_horizontal_guide(&mut canvas, 0, t0, xh, cyan_soft, true);
    }
    if let Some(ch) = guides.cap_height {
        draw_upm_horizontal_guide(&mut canvas, 0, t0, ch, cyan_soft, true);
    }

    // ── Panel 2: Clean Vector Fill + Advance Box ──────────────────────────────
    let t1 = upm_to_panel(1);
    let guide_gray = Color::from_rgba8(180, 180, 180, 255);
    draw_upm_horizontal_guide(
        &mut canvas,
        1,
        t1,
        0.0,
        Color::from_rgba8(215, 215, 215, 255),
        false,
    );
    draw_upm_vertical_guide(&mut canvas, 1, t1, 0.0, guide_gray);
    draw_upm_vertical_guide(&mut canvas, 1, t1, advance_width, guide_gray);

    if let Some(sk_path) = bezpaths_to_skia_path(&paths, t1) {
        let mut fill_paint = Paint::default();
        fill_paint.set_color(Color::BLACK);
        fill_paint.anti_alias = true;
        canvas.fill_path(
            &sk_path,
            &fill_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // ── Panel 3: Pixel Diff Overlay ───────────────────────────────────────────
    draw_diff_overlay(&mut canvas, 2, diff, viewport);

    // ── Panel 4: Node-ID Set-of-Mark Wireframe ────────────────────────────────
    let t3 = upm_to_panel(3);
    draw_wireframe_and_som(&mut canvas, 3, contours, &paths, t3);

    // ── Panel Headers & Dark Borders ──────────────────────────────────────────
    draw_panel_chrome(&mut canvas, glyph_name, advance_width, diff);

    let png_bytes = encode_png(&canvas)?;
    fs::write(output_path, png_bytes)
        .map_err(|e| format!("failed to write PNG {}: {e}", output_path.display()))?;

    Ok(())
}

fn draw_grayscale_crop(
    canvas: &mut Pixmap,
    panel_idx: u32,
    crop: &img2bez::image::GrayImage,
    vp: PanelViewport,
) {
    let px_left = panel_idx * PANEL_W + 1;
    let px_right = (panel_idx + 1) * PANEL_W - 1;
    let py_top = HEADER_H + 1;
    let py_bot = TOTAL_H - 1;
    let (cw, ch) = crop.dimensions();
    let origin_x = f64::from(panel_idx * PANEL_W) + vp.pad_x;

    let pixels = canvas.pixels_mut();
    for py in py_top..py_bot {
        let cy = vp.vy0 + (f64::from(py) + 0.5 - vp.pad_y) / vp.view_scale;
        if cy < 0.0 || cy >= f64::from(ch) {
            continue;
        }
        let sy = (cy.floor() as u32).min(ch - 1);
        for px in px_left..px_right {
            let cx = vp.vx0 + (f64::from(px) + 0.5 - origin_x) / vp.view_scale;
            if cx < 0.0 || cx >= f64::from(cw) {
                continue;
            }
            let sx = (cx.floor() as u32).min(cw - 1);
            let luma = crop.get_pixel(sx, sy).0[0];
            pixels[(py * TOTAL_W + px) as usize] = opaque(luma, luma, luma);
        }
    }
}

fn draw_diff_overlay(
    canvas: &mut Pixmap,
    panel_idx: u32,
    diff: &DiffEvaluation,
    vp: PanelViewport,
) {
    let px_left = panel_idx * PANEL_W + 1;
    let px_right = (panel_idx + 1) * PANEL_W - 1;
    let py_top = HEADER_H + 1;
    let py_bot = TOTAL_H - 1;
    let cw = diff.width;
    let ch = diff.height;
    let origin_x = f64::from(panel_idx * PANEL_W) + vp.pad_x;

    let agree = opaque(0x22, 0x22, 0x22);
    let scan_only = opaque(0xE5, 0x39, 0x35); // Bright Red: scan ink missing from vector
    let vec_only = opaque(0x1E, 0x88, 0xE5); // Bright Blue: extra vector ink outside scan

    let pixels = canvas.pixels_mut();
    for py in py_top..py_bot {
        let cy = vp.vy0 + (f64::from(py) + 0.5 - vp.pad_y) / vp.view_scale;
        if cy < 0.0 || cy >= f64::from(ch) {
            continue;
        }
        let sy = (cy.floor() as u32).min(ch - 1);
        for px in px_left..px_right {
            let cx = vp.vx0 + (f64::from(px) + 0.5 - origin_x) / vp.view_scale;
            if cx < 0.0 || cx >= f64::from(cw) {
                continue;
            }
            let sx = (cx.floor() as u32).min(cw - 1);
            let idx = (sy * cw + sx) as usize;
            let color = match (diff.scan_mask[idx], diff.vec_mask[idx]) {
                (true, true) => agree,
                (true, false) => scan_only,
                (false, true) => vec_only,
                (false, false) => continue,
            };
            pixels[(py * TOTAL_W + px) as usize] = color;
        }
    }
}

fn draw_upm_horizontal_guide(
    canvas: &mut Pixmap,
    panel_idx: u32,
    t: Transform,
    y_upm: f64,
    color: Color,
    dashed: bool,
) {
    let (ax, ay) = apply_transform(-2000.0, y_upm, t);
    let (bx, by) = apply_transform(4000.0, y_upm, t);
    let left = (panel_idx * PANEL_W + 1) as f32;
    let right = ((panel_idx + 1) * PANEL_W - 1) as f32;
    let top = (HEADER_H + 1) as f32;
    let bot = (TOTAL_H - 1) as f32;

    if let Some((p0, p1)) = clip_segment_to_rect((ax, ay), (bx, by), left, top, right, bot) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let mut stroke = Stroke {
            width: 1.0,
            ..Default::default()
        };
        if dashed {
            stroke.dash = tiny_skia::StrokeDash::new(vec![4.0, 3.0], 0.0);
        }
        stroke_line(canvas, p0, p1, &paint, &stroke);
    }
}

fn draw_upm_vertical_guide(
    canvas: &mut Pixmap,
    panel_idx: u32,
    t: Transform,
    x_upm: f64,
    color: Color,
) {
    let (ax, ay) = apply_transform(x_upm, -2000.0, t);
    let (bx, by) = apply_transform(x_upm, 4000.0, t);
    let left = (panel_idx * PANEL_W + 1) as f32;
    let right = ((panel_idx + 1) * PANEL_W - 1) as f32;
    let top = (HEADER_H + 1) as f32;
    let bot = (TOTAL_H - 1) as f32;

    if let Some((p0, p1)) = clip_segment_to_rect((ax, ay), (bx, by), left, top, right, bot) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.0,
            ..Default::default()
        };
        stroke_line(canvas, p0, p1, &paint, &stroke);
    }
}

fn draw_wireframe_and_som(
    canvas: &mut Pixmap,
    panel_idx: u32,
    contours: &[Contour],
    paths: &[BezPath],
    t: Transform,
) {
    // Faint fill + crisp thin outline.
    if let Some(sk_path) = bezpaths_to_skia_path(paths, t) {
        let mut faint = Paint::default();
        faint.set_color(Color::from_rgba8(230, 236, 244, 140));
        faint.anti_alias = true;
        canvas.fill_path(
            &sk_path,
            &faint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );

        let mut stroke_paint = Paint::default();
        stroke_paint.set_color(Color::from_rgba8(40, 40, 40, 255));
        stroke_paint.anti_alias = true;
        let stroke = Stroke {
            width: 1.25,
            ..Default::default()
        };
        canvas.stroke_path(
            &sk_path,
            &stroke_paint,
            &stroke,
            Transform::identity(),
            None,
        );
    }

    let mut handle_paint = Paint::default();
    handle_paint.set_color(Color::from_rgba8(140, 140, 140, 255));
    handle_paint.anti_alias = true;
    let handle_stroke = Stroke {
        width: 1.0,
        ..Default::default()
    };

    let mut off_pts: Vec<(f32, f32)> = Vec::new();
    let mut on_nodes: Vec<NodeMarker> = Vec::new();

    for contour in contours {
        // Compute contour centroid in panel space to push labels outward cleanly.
        let mut cx_sum = 0.0f32;
        let mut cy_sum = 0.0f32;
        let mut on_cnt = 0usize;
        for seg in &contour.segments {
            if let Some((_, pos)) = seg.on_curve() {
                let p = apply_transform(pos[0], pos[1], t);
                cx_sum += p.0;
                cy_sum += p.1;
                on_cnt += 1;
            }
        }
        let centroid = if on_cnt > 0 {
            (cx_sum / on_cnt as f32, cy_sum / on_cnt as f32)
        } else {
            (
                (panel_idx * PANEL_W + PANEL_W / 2) as f32,
                (TOTAL_H / 2) as f32,
            )
        };

        let mut start_pt: Option<(f32, f32)> = None;
        let mut prev_pt: Option<(f32, f32)> = None;

        for seg in &contour.segments {
            match seg {
                Segment::Move { id, to, attrs } => {
                    let p = apply_transform(to[0], to[1], t);
                    start_pt = Some(p);
                    prev_pt = Some(p);
                    let smooth = attrs
                        .as_ref()
                        .and_then(|a| a.smooth)
                        .is_some_and(|s| s != SmoothKind::Corner);
                    on_nodes.push(NodeMarker {
                        id: id.clone(),
                        pos: p,
                        smooth,
                        centroid,
                    });
                }
                Segment::Line { id, to, attrs } | Segment::Hyper { id, to, attrs } => {
                    let p = apply_transform(to[0], to[1], t);
                    prev_pt = Some(p);
                    let smooth = attrs
                        .as_ref()
                        .and_then(|a| a.smooth)
                        .is_some_and(|s| s != SmoothKind::Corner);
                    on_nodes.push(NodeMarker {
                        id: id.clone(),
                        pos: p,
                        smooth,
                        centroid,
                    });
                }
                Segment::Cubic {
                    id,
                    c1,
                    c2,
                    to,
                    attrs,
                } => {
                    let pc1 = apply_transform(c1[0], c1[1], t);
                    let pc2 = apply_transform(c2[0], c2[1], t);
                    let pp = apply_transform(to[0], to[1], t);
                    if let Some(prev) = prev_pt {
                        stroke_line(canvas, prev, pc1, &handle_paint, &handle_stroke);
                    }
                    stroke_line(canvas, pp, pc2, &handle_paint, &handle_stroke);
                    off_pts.push(pc1);
                    off_pts.push(pc2);
                    let smooth = attrs
                        .as_ref()
                        .and_then(|a| a.smooth)
                        .is_some_and(|s| s != SmoothKind::Corner);
                    on_nodes.push(NodeMarker {
                        id: id.clone(),
                        pos: pp,
                        smooth,
                        centroid,
                    });
                    prev_pt = Some(pp);
                }
                Segment::Quad {
                    id,
                    controls,
                    to,
                    attrs,
                } => {
                    let pp = apply_transform(to[0], to[1], t);
                    for c in controls {
                        let pc = apply_transform(c[0], c[1], t);
                        if let Some(prev) = prev_pt {
                            stroke_line(canvas, prev, pc, &handle_paint, &handle_stroke);
                        }
                        stroke_line(canvas, pp, pc, &handle_paint, &handle_stroke);
                        off_pts.push(pc);
                    }
                    let smooth = attrs
                        .as_ref()
                        .and_then(|a| a.smooth)
                        .is_some_and(|s| s != SmoothKind::Corner);
                    on_nodes.push(NodeMarker {
                        id: id.clone(),
                        pos: pp,
                        smooth,
                        centroid,
                    });
                    prev_pt = Some(pp);
                }
                Segment::CloseCubic { c1, c2 } => {
                    let pc1 = apply_transform(c1[0], c1[1], t);
                    let pc2 = apply_transform(c2[0], c2[1], t);
                    if let Some(prev) = prev_pt {
                        stroke_line(canvas, prev, pc1, &handle_paint, &handle_stroke);
                    }
                    if let Some(sp) = start_pt {
                        stroke_line(canvas, sp, pc2, &handle_paint, &handle_stroke);
                    }
                    off_pts.push(pc1);
                    off_pts.push(pc2);
                }
                Segment::CloseQuad { controls } => {
                    for c in controls {
                        let pc = apply_transform(c[0], c[1], t);
                        if let Some(prev) = prev_pt {
                            stroke_line(canvas, prev, pc, &handle_paint, &handle_stroke);
                        }
                        if let Some(sp) = start_pt {
                            stroke_line(canvas, sp, pc, &handle_paint, &handle_stroke);
                        }
                        off_pts.push(pc);
                    }
                }
                Segment::Close | Segment::QuadRing { .. } => {}
            }
        }
    }

    // Purple off-curve dots.
    let purple = Color::from_rgba8(126, 87, 194, 255);
    for &(x, y) in &off_pts {
        draw_circle(canvas, x, y, 2.5, purple, Some(Color::WHITE));
    }

    // Green smooth on-curve dots, orange corner squares.
    let green = Color::from_rgba8(46, 125, 50, 255);
    let orange = Color::from_rgba8(239, 108, 0, 255);
    for node in &on_nodes {
        let (x, y) = node.pos;
        if node.smooth {
            draw_circle(canvas, x, y, 3.5, green, Some(Color::WHITE));
        } else {
            draw_square(canvas, x, y, 3.0, orange, Some(Color::WHITE));
        }
    }

    // Staggered non-overlapping 5x7 pixel-font node labels inside Panel 4.
    let min_x = (panel_idx * PANEL_W + 4) as i32;
    let max_x = ((panel_idx + 1) * PANEL_W - 4) as i32;
    let min_y = (HEADER_H + 4) as i32;
    let max_y = (TOTAL_H - 4) as i32;
    let mut placed_boxes: Vec<(i32, i32, i32, i32)> = Vec::new();

    for node in &on_nodes {
        let label = &node.id;
        let (nx, ny) = node.pos;
        let (cx, cy) = node.centroid;
        let tw = text_width_px(label, 1) as i32;
        let th = 7i32;
        let dx = nx - cx;
        let dy = ny - cy;
        let len = dx.hypot(dy).max(1.0);
        let ux = dx / len;
        let uy = dy / len;

        // Try candidate offsets staggered clearly outward beyond half label width/height
        // so the label pill never overlaps its own node marker.
        let half_w = (tw as f32) * 0.5;
        let half_h = (th as f32) * 0.5;
        let ox = ux * (half_w + 8.0);
        let oy = uy * (half_h + 8.0);
        let ox2 = ux * (half_w + 15.0);
        let oy2 = uy * (half_h + 15.0);
        let candidates = [
            (nx + ox - half_w, ny + oy - half_h),
            (nx + ox2 - half_w, ny + oy2 - half_h),
            (nx + 7.0, ny - 11.0),
            (nx - (tw as f32) - 7.0, ny - 11.0),
            (nx + 7.0, ny + 5.0),
            (nx - (tw as f32) - 7.0, ny + 5.0),
            (nx - half_w, ny - 15.0),
            (nx - half_w, ny + 9.0),
        ];

        let mut chosen: Option<(i32, i32)> = None;
        for &(cand_x, cand_y) in &candidates {
            let x0 = (cand_x.round() as i32).clamp(min_x + 1, (max_x - tw - 1).max(min_x + 1));
            let y0 = (cand_y.round() as i32).clamp(min_y + 1, (max_y - th - 1).max(min_y + 1));
            let box_rect = (x0 - 2, y0 - 2, x0 + tw + 2, y0 + th + 2);
            let overlaps = placed_boxes.iter().any(|&(ax0, ay0, ax1, ay1)| {
                box_rect.0 < ax1 && box_rect.2 > ax0 && box_rect.1 < ay1 && box_rect.3 > ay0
            });
            if !overlaps {
                placed_boxes.push(box_rect);
                chosen = Some((x0, y0));
                break;
            }
        }

        if let Some((lx, ly)) = chosen {
            fill_rect_px(
                canvas,
                lx - 1,
                ly - 1,
                tw + 2,
                th + 2,
                opaque(255, 255, 255),
            );
            draw_text_5x7(canvas, lx, ly, label, 1, opaque(28, 28, 28));
        }
    }
}

fn draw_panel_chrome(
    canvas: &mut Pixmap,
    glyph_name: &str,
    advance_width: f64,
    diff: &DiffEvaluation,
) {
    let header_bg = opaque(244, 245, 247);
    let border = opaque(40, 40, 40);
    let text_dark = opaque(24, 24, 24);

    // Header band across top of all 4 panels.
    fill_rect_px(canvas, 0, 0, TOTAL_W as i32, HEADER_H as i32, header_bg);

    // Horizontal divider below header.
    fill_rect_px(canvas, 0, HEADER_H as i32, TOTAL_W as i32, 1, border);
    // Outer frame borders.
    fill_rect_px(canvas, 0, 0, TOTAL_W as i32, 1, border);
    fill_rect_px(canvas, 0, (TOTAL_H - 1) as i32, TOTAL_W as i32, 1, border);
    fill_rect_px(canvas, 0, 0, 1, TOTAL_H as i32, border);
    fill_rect_px(canvas, (TOTAL_W - 1) as i32, 0, 1, TOTAL_H as i32, border);

    // Vertical panel separators.
    for p in 1..4 {
        fill_rect_px(canvas, (p * PANEL_W) as i32, 0, 1, TOTAL_H as i32, border);
    }

    let iou_pct = diff.metrics.iou * 100.0;
    let p1_title = format!("1. SCAN  {glyph_name}");
    let p2_title = format!("2. VECTOR  W:{:.0}", advance_width);
    let p3_title = format!("3. DIFF  IoU: {iou_pct:.1}%");
    let p4_title = format!("IoU: {iou_pct:.1}%  nodes: {}", diff.metrics.on_curve_count);

    draw_text_5x7(canvas, 8, 9, &p1_title, 1, text_dark);
    draw_text_5x7(canvas, (PANEL_W + 8) as i32, 9, &p2_title, 1, text_dark);
    draw_text_5x7(canvas, (PANEL_W * 2 + 8) as i32, 9, &p3_title, 1, text_dark);
    draw_text_5x7(canvas, (PANEL_W * 3 + 8) as i32, 9, &p4_title, 1, text_dark);
}

fn stroke_line(pixmap: &mut Pixmap, a: (f32, f32), b: (f32, f32), paint: &Paint, stroke: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    if let Some(path) = pb.finish() {
        pixmap.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}

fn draw_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, r: f32, fill: Color, border: Option<Color>) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, r);
    if let Some(path) = pb.finish() {
        let mut fp = Paint::default();
        fp.set_color(fill);
        fp.anti_alias = true;
        pixmap.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);
        if let Some(bc) = border {
            let mut bp = Paint::default();
            bp.set_color(bc);
            bp.anti_alias = true;
            let st = Stroke {
                width: 1.0,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &bp, &st, Transform::identity(), None);
        }
    }
}

fn draw_square(
    pixmap: &mut Pixmap,
    cx: f32,
    cy: f32,
    half: f32,
    fill: Color,
    border: Option<Color>,
) {
    let Some(rect) = tiny_skia::Rect::from_ltrb(cx - half, cy - half, cx + half, cy + half) else {
        return;
    };
    let path = PathBuilder::from_rect(rect);
    let mut fp = Paint::default();
    fp.set_color(fill);
    fp.anti_alias = false;
    pixmap.fill_path(&path, &fp, FillRule::Winding, Transform::identity(), None);
    if let Some(bc) = border {
        let mut bp = Paint::default();
        bp.set_color(bc);
        bp.anti_alias = false;
        let st = Stroke {
            width: 1.0,
            ..Default::default()
        };
        pixmap.stroke_path(&path, &bp, &st, Transform::identity(), None);
    }
}

/// Liang-Barsky segment clipping against an axis-aligned rectangle.
fn clip_segment_to_rect(
    a: (f32, f32),
    b: (f32, f32),
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
) -> Option<((f32, f32), (f32, f32))> {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;

    let checks = [
        (-dx, a.0 - left),
        (dx, right - a.0),
        (-dy, a.1 - top),
        (dy, bottom - a.1),
    ];
    for (p, q) in checks {
        if p.abs() < 1e-6 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    Some((
        (a.0 + t0 * dx, a.1 + t0 * dy),
        (a.0 + t1 * dx, a.1 + t1 * dy),
    ))
}

fn fill_rect_px(
    pixmap: &mut Pixmap,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    color: PremultipliedColorU8,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let xs = x0.max(0);
    let ys = y0.max(0);
    let xe = (x0 + w).min(pw);
    let ye = (y0 + h).min(ph);
    if xs >= xe || ys >= ye {
        return;
    }
    let pixels = pixmap.pixels_mut();
    for y in ys..ye {
        let row = (y * pw) as usize;
        for x in xs..xe {
            pixels[row + x as usize] = color;
        }
    }
}

#[inline]
fn opaque(r: u8, g: u8, b: u8) -> PremultipliedColorU8 {
    PremultipliedColorU8::from_rgba(r, g, b, 255).expect("alpha=255 is valid")
}

fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut encoder = png::Encoder::new(&mut buf, pixmap.width(), pixmap.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("png header error: {e}"))?;
    writer
        .write_image_data(pixmap.data())
        .map_err(|e| format!("png encode error: {e}"))?;
    drop(writer);
    Ok(buf)
}

// ── Built-in 5x7 Pixel Bitmap Font ────────────────────────────────────────────

fn text_width_px(text: &str, scale: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    (text.chars().count() * 6 - 1) * scale
}

fn draw_text_5x7(
    pixmap: &mut Pixmap,
    x: i32,
    y: i32,
    text: &str,
    scale: i32,
    color: PremultipliedColorU8,
) {
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let pixels = pixmap.pixels_mut();
    let mut cursor_x = x;

    for ch in text.chars() {
        let rows = glyph_5x7(ch);
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 != 0 {
                    for sy in 0..scale {
                        let py = y + (ry as i32) * scale + sy;
                        if py < 0 || py >= ph {
                            continue;
                        }
                        for sx in 0..scale {
                            let px = cursor_x + rx * scale + sx;
                            if px >= 0 && px < pw {
                                pixels[(py * pw + px) as usize] = color;
                            }
                        }
                    }
                }
            }
        }
        cursor_x += 6 * scale;
    }
}

/// Crisp 5x7 bitmap glyph bitmasks (`A-Z`, `a-z`, `0-9`, `.`, `_`, `-`, `%`, `:`, etc.).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}
