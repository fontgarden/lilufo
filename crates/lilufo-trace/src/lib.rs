//! **lilufo-trace** — Direct `specimens.json` + `design.json` -> `img2bez` -> `lilufo`
//! outline tracing and 4-panel Set-of-Mark pixel-diff IoU verification.

#![forbid(unsafe_code)]

pub mod asset;
pub mod convert;
pub mod crop;
pub mod diff;
pub mod render;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use img2bez::{Outline, Profile, TraceOptions};
use lilufo::model::{Document, EvidenceRef, Glyph, GridSpec, OriginSample, Proposal, SpecimenLine};
use lilufo::{
    ValidationReport, load_path, save_dir, save_jsonl, save_single_file, sha256_short,
    stamp_hashes, validate,
};
use serde::Serialize;
use serde_json::json;

use crate::asset::SpecimenCache;
use crate::convert::{ConvertedOutline, outline_to_lilufo_contours};
use crate::crop::{SlicedCrop, slice_specimen_crop};
use crate::diff::{DiffEvaluation, DiffMetrics, estimate_centroid_x_shift_upm, evaluate_diff};
use crate::render::{FourPanelInput, VerticalGuides, render_four_panel_png};

/// Extension key recorded on traced `OriginSample`s so `proof-diff` can invert the
/// exact horizontal placement shift relative to `evidence[0].origin_px`.
pub const TRACE_EXTENSION_KEY: &str = "lilufo_trace";

/// Options for `trace_document`.
#[derive(Clone, Debug)]
pub struct TraceRunOptions {
    pub style: Option<String>,
    pub specimen_dir: Option<PathBuf>,
    pub glyphs: Vec<String>,
    pub all: bool,
    pub profile: Profile,
    pub upscale: Option<u32>,
    pub lsb: f64,
    pub rsb: f64,
    pub clean_border_specks: bool,
    pub as_proposal: Option<String>,
    pub overwrite_approved: bool,
    pub proof_dir: Option<PathBuf>,
}

impl Default for TraceRunOptions {
    fn default() -> Self {
        Self {
            style: None,
            specimen_dir: None,
            glyphs: Vec::new(),
            all: false,
            profile: Profile::Wild,
            upscale: None,
            lsb: 48.0,
            rsb: 48.0,
            clean_border_specks: false,
            as_proposal: None,
            overwrite_approved: false,
            proof_dir: None,
        }
    }
}

/// Options for `proof_diff_document`.
#[derive(Clone, Debug)]
pub struct ProofDiffOptions {
    pub style: Option<String>,
    pub specimen_dir: Option<PathBuf>,
    pub glyphs: Vec<String>,
    pub all: bool,
    pub proposal: Option<String>,
    pub clean_border_specks: bool,
    pub proof_dir: PathBuf,
}

/// Per-glyph trace or diff outcome.
#[derive(Clone, Debug, Serialize)]
pub struct GlyphTraceResult {
    pub glyph: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub sheet: String,
    pub line: String,
    pub width: f64,
    pub upscale: u32,
    pub removed_specks: usize,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<DiffMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof_path: Option<String>,
}

/// Top-level JSON / CLI report for `trace` and `proof-diff`.
#[derive(Clone, Debug, Serialize)]
pub struct TraceRunReport {
    pub lilufo_path: String,
    pub command: String,
    pub traced_count: usize,
    pub skipped_count: usize,
    pub mean_iou: f64,
    pub min_iou: f64,
    pub total_off_grid_points: usize,
    pub validation_ok: bool,
    pub validation_errors: usize,
    pub validation_warnings: usize,
    pub total_elapsed_ms: u64,
    pub glyphs: Vec<GlyphTraceResult>,
}

/// Per-glyph tracing parameters for [`trace_glyph_from_evidence`].
#[derive(Clone, Copy, Debug)]
pub struct TraceGlyphParams {
    pub profile: Profile,
    pub upscale: Option<u32>,
    pub clean_border_specks: bool,
    pub lsb: f64,
    pub rsb: f64,
}

impl Default for TraceGlyphParams {
    fn default() -> Self {
        Self {
            profile: Profile::Wild,
            upscale: None,
            clean_border_specks: false,
            lsb: 48.0,
            rsb: 48.0,
        }
    }
}

/// Trace one glyph from its calibrated `evidence[0]` and `SpecimenLine`, returning the
/// converted `lilufo` contours, placement metrics, sliced crop, and exact silhouette diff.
pub fn trace_glyph_from_evidence(
    sheet_img: &img2bez::image::GrayImage,
    line: &SpecimenLine,
    ev: &EvidenceRef,
    grid: Option<&GridSpec>,
    params: TraceGlyphParams,
) -> Result<(ConvertedOutline, SlicedCrop, DiffEvaluation), String> {
    let crop = slice_specimen_crop(
        sheet_img,
        ev.crop_px,
        params.clean_border_specks,
        params.upscale,
    )?;
    let trace_bmp = crop.build_trace_bitmap();
    let (tw, th) = trace_bmp.dimensions();

    let fine_grid = grid
        .and_then(GridSpec::finest_step)
        .map(i32::from)
        .unwrap_or(1);
    let struct_grid = grid
        .and_then(|g| g.structure_step)
        .filter(|&s| i32::from(s) > fine_grid)
        .map(i32::from)
        .unwrap_or(0);

    let opts = TraceOptions::for_profile(params.profile)
        .with_em_height(crop.em_height_for_line(line))
        .with_grid(fine_grid)
        .with_structure_grid(struct_grid);

    let neutral_outline = img2bez::trace_gray(tw, th, trace_bmp.into_raw(), &opts)
        .map_err(|e| format!("img2bez trace failed: {e}"))?;

    let calibrated = transform_outline_to_calibrated_upm(&neutral_outline, &crop, line, ev)?;
    let converted = outline_to_lilufo_contours(&calibrated, grid, params.lsb, params.rsb)?;
    let diff = evaluate_diff(
        &converted.contours,
        &crop,
        line,
        ev,
        converted.x_shift_upm,
        grid,
    )?;

    Ok((converted, crop, diff))
}

fn transform_outline_to_calibrated_upm(
    outline: &Outline,
    crop: &SlicedCrop,
    line: &SpecimenLine,
    ev: &EvidenceRef,
) -> Result<Outline, String> {
    let mut contours = Vec::with_capacity(outline.contours.len());
    for c in &outline.contours {
        let mut pts = Vec::with_capacity(c.points.len());
        for p in &c.points {
            let [ux, uy] = crop
                .bez_to_calibrated_upm([p.x, p.y], line, ev)
                .ok_or_else(|| format!("invalid specimen line calibration for {:?}", line.id))?;
            pts.push(img2bez::OutlinePoint {
                x: ux,
                y: uy,
                kind: p.kind,
                smooth: p.smooth,
            });
        }
        contours.push(img2bez::Contour { points: pts });
    }
    Ok(Outline { contours })
}

/// Run the full `trace` workflow on a `.lilufo` package or single file, saving canonically
/// with stamped SHA-256 hashes and validating with `lilufo::validate`.
pub fn trace_document(
    lilufo_path: &Path,
    opts: &TraceRunOptions,
) -> Result<(TraceRunReport, ValidationReport), String> {
    let t0 = Instant::now();
    let mut doc = load_path(lilufo_path)?;
    let resolved_style = resolve_style_key(&doc, opts.style.as_deref())?;
    let target_names =
        resolve_target_glyphs(&doc, resolved_style.as_deref(), &opts.glyphs, opts.all)?;
    let explicit_list = !opts.glyphs.is_empty();

    let grid = doc.design.as_ref().and_then(|d| d.grid.clone());
    let guides = extract_vertical_guides(&doc, resolved_style.as_deref());
    let mut cache = SpecimenCache::default();
    let mut results = Vec::with_capacity(target_names.len());
    let mut traced_count = 0usize;
    let mut skipped_count = 0usize;

    for glyph_name in target_names {
        let gt0 = Instant::now();
        let (ev_idx, ev, status, existing_origin) = {
            let glyph = doc
                .glyph(resolved_style.as_deref(), &glyph_name)
                .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
            let Some((ev_idx, ev)) = select_primary_evidence(&glyph.evidence) else {
                if explicit_list {
                    return Err(format!(
                        "glyph {glyph_name:?} has no calibrated specimen evidence"
                    ));
                }
                skipped_count += 1;
                continue;
            };
            (ev_idx, ev.clone(), glyph.status, glyph.origin.clone())
        };

        let line = find_specimen_line(&doc, &ev.sheet, &ev.line)?;

        // Respect Approved/Locked review protection unless staging a proposal or explicitly overriding.
        if status.is_protected() && opts.as_proposal.is_none() && !opts.overwrite_approved {
            if explicit_list {
                return Err(format!(
                    "glyph {glyph_name:?} is {status:?}; pass --as-proposal <id> or --overwrite-approved"
                ));
            }
            skipped_count += 1;
            results.push(GlyphTraceResult {
                glyph: glyph_name,
                status: "skipped_protected".into(),
                note: Some(format!(
                    "glyph status is {status:?}; pass --as-proposal or --overwrite-approved"
                )),
                sheet: ev.sheet,
                line: ev.line,
                width: existing_origin.width,
                upscale: 1,
                removed_specks: 0,
                elapsed_ms: gt0.elapsed().as_millis() as u64,
                metrics: None,
                proof_path: None,
            });
            continue;
        }

        let resolved =
            cache.get_or_load(&doc, lilufo_path, opts.specimen_dir.as_deref(), &ev.sheet)?;
        let (converted, crop, diff) = trace_glyph_from_evidence(
            &resolved.image,
            &line,
            &ev,
            grid.as_ref(),
            TraceGlyphParams {
                profile: opts.profile,
                upscale: opts.upscale,
                clean_border_specks: opts.clean_border_specks,
                lsb: opts.lsb,
                rsb: opts.rsb,
            },
        )?;

        let mut updated_origin = existing_origin.clone();
        updated_origin.width = converted.width;
        updated_origin.contours = converted.contours.clone();
        updated_origin.sha256 = None;
        updated_origin.extensions.insert(
            TRACE_EXTENSION_KEY.into(),
            json!({
                "x_shift_upm": round4(converted.x_shift_upm),
                "lsb": round4(opts.lsb),
                "rsb": round4(opts.rsb),
                "profile": profile_name(opts.profile),
                "upscale": crop.upscale,
                "measured_iou": round4(diff.metrics.iou),
                "soft_iou": round4(diff.metrics.soft_iou),
                "max_error_upm": round4(diff.metrics.max_error_upm),
            }),
        );

        let proof_path = if let Some(proof_dir) = &opts.proof_dir {
            let out_png = proof_dir.join(format!("{}.png", sanitize_filename(&glyph_name)));
            let line_guides = guides_with_line_fallback(guides, &line);
            render_four_panel_png(
                &out_png,
                &FourPanelInput {
                    glyph_name: &glyph_name,
                    contours: &converted.contours,
                    advance_width: converted.width,
                    crop: &crop,
                    line: &line,
                    evidence: &ev,
                    diff: &diff,
                    guides: line_guides,
                },
            )?;
            Some(out_png.display().to_string())
        } else {
            None
        };

        let glyph_mut = doc
            .glyph_mut(resolved_style.as_deref(), &glyph_name)
            .ok_or_else(|| format!("glyph {glyph_name:?} vanished"))?;

        let result_status = if let Some(proposal_id) = &opts.as_proposal {
            let base_sha = glyph_mut
                .origin
                .sha256
                .clone()
                .map(Ok)
                .unwrap_or_else(|| sha256_short(&glyph_mut.origin))?;
            glyph_mut.proposals.insert(
                proposal_id.clone(),
                Proposal {
                    target: "origin".into(),
                    base_sha256: base_sha,
                    author: "lilufo-trace".into(),
                    rationale: format!(
                        "traced from {}/{} via img2bez ({:?}, IoU {:.1}%)",
                        ev.sheet,
                        ev.line,
                        opts.profile,
                        diff.metrics.iou * 100.0
                    ),
                    ops: Vec::new(),
                    sample: None,
                    origin: Some(updated_origin),
                },
            );
            format!("proposal:{proposal_id}")
        } else {
            glyph_mut.origin = updated_origin;
            if let Some(ev_slot) = glyph_mut.evidence.get_mut(ev_idx) {
                ev_slot.measured_iou = Some(round4(diff.metrics.iou));
            }
            "traced".into()
        };

        traced_count += 1;
        results.push(GlyphTraceResult {
            glyph: glyph_name,
            status: result_status,
            note: None,
            sheet: ev.sheet,
            line: ev.line,
            width: converted.width,
            upscale: crop.upscale,
            removed_specks: crop.removed_specks,
            elapsed_ms: gt0.elapsed().as_millis() as u64,
            metrics: Some(diff.metrics),
            proof_path,
        });
    }

    stamp_hashes(&mut doc)?;
    let validation = validate(&doc);
    if !validation.ok {
        let errs: Vec<String> = validation
            .diagnostics
            .iter()
            .filter(|d| d.severity == lilufo::Severity::Error)
            .map(|d| format!("{} ({}): {}", d.code, d.path, d.message))
            .collect();
        return Err(format!(
            "refusing to overwrite {} because traced document failed validation: {}",
            lilufo_path.display(),
            errs.join("; ")
        ));
    }
    save_document(&doc, lilufo_path)?;

    let report = build_report(
        lilufo_path,
        "trace",
        traced_count,
        skipped_count,
        results,
        &validation,
        t0.elapsed().as_millis() as u64,
    );
    Ok((report, validation))
}

/// Run the `proof-diff` workflow on an existing `.lilufo` package or single file, evaluating
/// exact raster silhouette IoU and rendering 4-panel Set-of-Mark PNGs without mutating the font.
pub fn proof_diff_document(
    lilufo_path: &Path,
    opts: &ProofDiffOptions,
) -> Result<(TraceRunReport, ValidationReport), String> {
    let t0 = Instant::now();
    let doc = load_path(lilufo_path)?;
    let validation = validate(&doc);
    let resolved_style = resolve_style_key(&doc, opts.style.as_deref())?;
    let target_names =
        resolve_target_glyphs(&doc, resolved_style.as_deref(), &opts.glyphs, opts.all)?;
    let explicit_list = !opts.glyphs.is_empty();

    let grid = doc.design.as_ref().and_then(|d| d.grid.clone());
    let guides = extract_vertical_guides(&doc, resolved_style.as_deref());
    let mut cache = SpecimenCache::default();
    let mut results = Vec::with_capacity(target_names.len());
    let mut evaluated_count = 0usize;
    let mut skipped_count = 0usize;

    for glyph_name in target_names {
        let gt0 = Instant::now();
        let glyph = doc
            .glyph(resolved_style.as_deref(), &glyph_name)
            .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
        let Some((_, ev)) = select_primary_evidence(&glyph.evidence) else {
            if explicit_list {
                return Err(format!(
                    "glyph {glyph_name:?} has no calibrated specimen evidence"
                ));
            }
            skipped_count += 1;
            continue;
        };
        let line = find_specimen_line(&doc, &ev.sheet, &ev.line)?;

        let origin: &OriginSample = if let Some(pid) = &opts.proposal {
            let prop = glyph
                .proposals
                .get(pid)
                .ok_or_else(|| format!("glyph {glyph_name:?} has no proposal {pid:?}"))?;
            prop.origin.as_ref().ok_or_else(|| {
                format!("proposal {pid:?} on glyph {glyph_name:?} has no origin geometry")
            })?
        } else {
            &glyph.origin
        };

        let resolved =
            cache.get_or_load(&doc, lilufo_path, opts.specimen_dir.as_deref(), &ev.sheet)?;
        let crop = slice_specimen_crop(
            &resolved.image,
            ev.crop_px,
            opts.clean_border_specks,
            Some(1),
        )?;

        let x_shift_upm = resolve_x_shift_for_diff(origin, &crop, &line, ev, grid.as_ref())?;
        let diff = evaluate_diff(
            &origin.contours,
            &crop,
            &line,
            ev,
            x_shift_upm,
            grid.as_ref(),
        )?;

        let out_png = opts
            .proof_dir
            .join(format!("{}.png", sanitize_filename(&glyph_name)));
        let line_guides = guides_with_line_fallback(guides, &line);
        render_four_panel_png(
            &out_png,
            &FourPanelInput {
                glyph_name: &glyph_name,
                contours: &origin.contours,
                advance_width: origin.width,
                crop: &crop,
                line: &line,
                evidence: ev,
                diff: &diff,
                guides: line_guides,
            },
        )?;

        evaluated_count += 1;
        results.push(GlyphTraceResult {
            glyph: glyph_name,
            status: opts
                .proposal
                .as_ref()
                .map(|p| format!("diff_proposal:{p}"))
                .unwrap_or_else(|| "diff".into()),
            note: None,
            sheet: ev.sheet.clone(),
            line: ev.line.clone(),
            width: origin.width,
            upscale: 1,
            removed_specks: crop.removed_specks,
            elapsed_ms: gt0.elapsed().as_millis() as u64,
            metrics: Some(diff.metrics),
            proof_path: Some(out_png.display().to_string()),
        });
    }

    let report = build_report(
        lilufo_path,
        "proof-diff",
        evaluated_count,
        skipped_count,
        results,
        &validation,
        t0.elapsed().as_millis() as u64,
    );
    Ok((report, validation))
}

fn resolve_x_shift_for_diff(
    origin: &OriginSample,
    crop: &SlicedCrop,
    line: &SpecimenLine,
    ev: &EvidenceRef,
    grid: Option<&GridSpec>,
) -> Result<f64, String> {
    if let Some(shift) = origin
        .extensions
        .get(TRACE_EXTENSION_KEY)
        .and_then(|v| v.get("x_shift_upm"))
        .and_then(|v| v.as_f64())
        && shift.is_finite()
    {
        return Ok(shift);
    }

    // Check raw origin_px alignment first; if overlap is very poor, check whether a pure
    // horizontal baseline alignment (e.g. a hand-spaced glyph whose LSB shifted) matches better.
    let direct = evaluate_diff(&origin.contours, crop, line, ev, 0.0, grid)?;
    if direct.metrics.iou >= 0.5 {
        return Ok(0.0);
    }
    if let Some(cx_shift) = estimate_centroid_x_shift_upm(&origin.contours, crop, line, ev) {
        let aligned = evaluate_diff(&origin.contours, crop, line, ev, cx_shift, grid)?;
        if aligned.metrics.iou > direct.metrics.iou + 0.05 {
            return Ok(cx_shift);
        }
    }
    Ok(0.0)
}

/// Deterministically pick the primary evidence crop for a glyph: highest positive `weight`,
/// breaking ties by lowest declaration index (so equal-weight arrays pick index 0).
fn select_primary_evidence(evidence: &[EvidenceRef]) -> Option<(usize, &EvidenceRef)> {
    evidence
        .iter()
        .enumerate()
        .max_by(|(idx_a, a), (idx_b, b)| {
            let wa = if a.weight.is_finite() { a.weight } else { 0.0 };
            let wb = if b.weight.is_finite() { b.weight } else { 0.0 };
            wa.total_cmp(&wb).then_with(|| idx_b.cmp(idx_a))
        })
}

/// Resolve the target style key. On multi-style documents when `requested` is `None`, prefer
/// `"upright"`, `"regular"`, `"roman"`, or any upright (`italic_angle == 0`) style instead of
/// falling back blindly to the first alphabetical key (such as `"italic"`).
fn resolve_style_key(doc: &Document, requested: Option<&str>) -> Result<Option<String>, String> {
    if !doc.styles.is_empty() {
        if let Some(want) = requested {
            if doc.styles.contains_key(want) {
                return Ok(Some(want.to_owned()));
            }
            return Err(format!("style {want:?} not found in document"));
        }
        for preferred in ["upright", "regular", "roman", "default"] {
            if doc.styles.contains_key(preferred) {
                return Ok(Some(preferred.to_owned()));
            }
        }
        if let Some((k, _)) = doc
            .styles
            .iter()
            .find(|(_, s)| s.style.italic_angle.abs() < 1e-6)
        {
            return Ok(Some(k.clone()));
        }
        return doc
            .styles
            .keys()
            .next()
            .cloned()
            .map(Some)
            .ok_or_else(|| "document has no styles".to_owned());
    }
    if let Some(want) = requested
        && want != "default"
    {
        return Err(format!("style {want:?} not found in single-style document"));
    }
    Ok(None)
}

fn resolve_target_glyphs(
    doc: &Document,
    style: Option<&str>,
    explicit: &[String],
    all: bool,
) -> Result<Vec<String>, String> {
    let glyphs = primary_glyph_map(doc, style)?;
    if !explicit.is_empty() {
        for name in explicit {
            if !glyphs.contains_key(name) {
                return Err(format!("glyph {name:?} not found in document"));
            }
        }
        return Ok(explicit.to_vec());
    }
    let with_evidence: Vec<String> = glyphs
        .iter()
        .filter(|(_, g)| !g.evidence.is_empty())
        .map(|(k, _)| k.clone())
        .collect();
    if with_evidence.is_empty() {
        return Err(if all {
            "no glyphs in document carry specimen evidence".into()
        } else {
            "specify --glyphs <csv> or --all (no glyphs with specimen evidence found)".into()
        });
    }
    Ok(with_evidence)
}

fn primary_glyph_map<'a>(
    doc: &'a Document,
    style: Option<&str>,
) -> Result<&'a BTreeMap<String, Glyph>, String> {
    if !doc.styles.is_empty() {
        match style {
            Some(key) => doc
                .styles
                .get(key)
                .map(|s| &s.glyphs)
                .ok_or_else(|| format!("style {key:?} not found")),
            None => doc
                .styles
                .values()
                .next()
                .map(|s| &s.glyphs)
                .ok_or_else(|| "document has no styles".to_owned()),
        }
    } else {
        Ok(&doc.glyphs)
    }
}

fn find_specimen_line(
    doc: &Document,
    sheet_id: &str,
    line_id: &str,
) -> Result<SpecimenLine, String> {
    let specimens = doc
        .specimens
        .as_ref()
        .ok_or_else(|| "document has no specimens.json".to_owned())?;
    let sheet = specimens
        .sheets
        .get(sheet_id)
        .ok_or_else(|| format!("unknown specimen sheet {sheet_id:?}"))?;
    sheet
        .lines
        .iter()
        .find(|l| l.id == line_id)
        .cloned()
        .ok_or_else(|| format!("specimen sheet {sheet_id:?} has no line {line_id:?}"))
}

fn extract_vertical_guides(doc: &Document, style: Option<&str>) -> VerticalGuides {
    let mut guides = VerticalGuides::default();
    if let Some(design) = &doc.design {
        let script = design
            .scripts
            .get("latn")
            .or_else(|| design.scripts.values().next());
        if let Some(sc) = script {
            guides.x_height = sc.zones.get("x_height").map(|z| z.y);
            guides.cap_height = sc.zones.get("cap_height").map(|z| z.y);
        }
    }
    let style_info = if !doc.styles.is_empty() {
        style
            .and_then(|k| doc.styles.get(k))
            .or_else(|| doc.styles.values().next())
            .map(|s| &s.style)
    } else {
        doc.style.as_ref()
    };
    if let Some(st) = style_info {
        guides.x_height = guides.x_height.or(st.x_height.map(f64::from));
        guides.cap_height = guides.cap_height.or(st.cap_height.map(f64::from));
    }
    guides
}

fn guides_with_line_fallback(mut guides: VerticalGuides, line: &SpecimenLine) -> VerticalGuides {
    if line.px_per_upm > 0.0 {
        if guides.x_height.is_none() {
            guides.x_height = line.x_height_px.map(|px| px / line.px_per_upm);
        }
        if guides.cap_height.is_none() {
            guides.cap_height = line.cap_height_px.map(|px| px / line.px_per_upm);
        }
    }
    guides
}

fn save_document(doc: &Document, path: &Path) -> Result<(), String> {
    if path.is_dir() {
        save_dir(doc, path)
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
    {
        save_jsonl(doc, path)
    } else {
        save_single_file(doc, path)
    }
}

fn build_report(
    lilufo_path: &Path,
    command: &str,
    traced_count: usize,
    skipped_count: usize,
    glyphs: Vec<GlyphTraceResult>,
    validation: &ValidationReport,
    total_elapsed_ms: u64,
) -> TraceRunReport {
    let ious: Vec<f64> = glyphs
        .iter()
        .filter_map(|g| g.metrics.as_ref().map(|m| m.iou))
        .collect();
    let mean_iou = if ious.is_empty() {
        0.0
    } else {
        ious.iter().sum::<f64>() / (ious.len() as f64)
    };
    let min_iou = ious.iter().copied().fold(f64::INFINITY, f64::min);
    let min_iou = if min_iou.is_finite() { min_iou } else { 0.0 };
    let total_off_grid_points: usize = glyphs
        .iter()
        .filter_map(|g| g.metrics.as_ref().map(|m| m.off_grid_points))
        .sum();
    let validation_errors = validation
        .diagnostics
        .iter()
        .filter(|d| d.severity == lilufo::Severity::Error)
        .count();
    let validation_warnings = validation
        .diagnostics
        .iter()
        .filter(|d| d.severity == lilufo::Severity::Warning)
        .count();

    TraceRunReport {
        lilufo_path: lilufo_path.display().to_string(),
        command: command.to_owned(),
        traced_count,
        skipped_count,
        mean_iou: round4(mean_iou),
        min_iou: round4(min_iou),
        total_off_grid_points,
        validation_ok: validation.ok,
        validation_errors,
        validation_warnings,
        total_elapsed_ms,
        glyphs,
    }
}

fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    while out.contains("..") {
        out = out.replace("..", "__");
    }
    if let Some(rest) = out.strip_prefix('.') {
        out = format!("_{rest}");
    }
    if out.is_empty() { "glyph".into() } else { out }
}

fn profile_name(p: Profile) -> &'static str {
    if p == Profile::Clean {
        "clean"
    } else if p == Profile::Photo {
        "photo"
    } else {
        "wild"
    }
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use img2bez::image::{GrayImage, Luma};
    use lilufo::model::{
        AssetPointer, ContourRole, DesignSystem, EvidenceRef, FORMAT_NAME, FORMAT_VERSION,
        FontInfo, Glyph, GlyphStatus, GridSpec, LicenseInfo, LocalizedText, LocationSpec,
        OriginSample, ScriptDesign, SpecimenLine, SpecimenProvenance, SpecimenSheet,
        SpecimensDocument, StyleInfo, VerticalMetrics, VerticalZone, Winding,
    };
    use lilufo::{load_path, save_dir, stamp_hashes};

    use super::*;
    use crate::asset::sha256_hex;

    /// Build a synthetic grayscale specimen sheet containing:
    /// - an anti-aliased ring (`O`, outer + inner counter) at `crop_px = [40, 40, 220, 220]`
    /// - an anti-aliased vertical stem (`I`) with a small 2x3 border speck bleeding on the right
    ///   edge at `crop_px = [300, 40, 140, 220]`
    fn create_synthetic_specimen_project(dir: &Path, clean_only: bool) -> (PathBuf, PathBuf) {
        let img_w = 500u32;
        let img_h = 320u32;
        let mut sheet = GrayImage::from_pixel(img_w, img_h, Luma([255]));

        // Calibrated baseline at y = 240, px_per_upm = 0.25 (so 180px = 720 UPM).
        let baseline_y = 240.0f64;
        let px_per_upm = 0.25f64;

        // Draw anti-aliased ring ("O"): center at (150, 150) => y_upm = (240 - 150)/0.25 = 360.
        // Outer radius = 90px (360 UPM => y in [0..720]), inner radius = 52px (208 UPM).
        for y in 40..260u32 {
            for x in 40..260u32 {
                let d = ((f64::from(x) + 0.5 - 150.0).powi(2)
                    + (f64::from(y) + 0.5 - 150.0).powi(2))
                .sqrt();
                let d_out = d - 90.0;
                let d_in = 52.0 - d;
                let signed = d_out.max(d_in); // negative inside ring ink
                let alpha = (0.5 - signed).clamp(0.0, 1.0);
                let luma = ((1.0 - alpha) * 255.0).round() as u8;
                sheet.put_pixel(x, y, Luma([luma]));
            }
        }

        // Draw anti-aliased stem ("I"): x in [346..394] (48px = 192 UPM), y in [60..240] (180px = 720 UPM).
        for y in 58..242u32 {
            for x in 344..396u32 {
                let cx = f64::from(x) + 0.5;
                let cy = f64::from(y) + 0.5;
                let dx = (cx - 370.0).abs() - 24.0;
                let dy = (cy - 150.0).abs() - 90.0;
                let signed = dx.max(dy);
                let alpha = (0.5 - signed).clamp(0.0, 1.0);
                let luma = ((1.0 - alpha) * 255.0).round() as u8;
                sheet.put_pixel(x, y, Luma([luma]));
            }
        }

        // Add a tiny border-touching neighbor overhang speck on the right border of "I"'s crop (x=438..440, y=130..136).
        if !clean_only {
            for y in 130..137u32 {
                for x in 437..440u32 {
                    sheet.put_pixel(x, y, Luma([20]));
                }
            }
        }

        let spec_dir = dir.join(".local-specimens");
        fs::create_dir_all(&spec_dir).expect("mkdir specimens");
        let spec_path = spec_dir.join("synthetic-specimen.png");
        sheet.save(&spec_path).expect("save specimen png");
        let png_bytes = fs::read(&spec_path).expect("read png bytes");
        let sha = sha256_hex(&png_bytes);

        let mut zones = BTreeMap::new();
        zones.insert(
            "baseline".into(),
            VerticalZone {
                y: 0.0,
                overshoot: -12.0,
            },
        );
        zones.insert(
            "x_height".into(),
            VerticalZone {
                y: 520.0,
                overshoot: 12.0,
            },
        );
        zones.insert(
            "cap_height".into(),
            VerticalZone {
                y: 720.0,
                overshoot: 12.0,
            },
        );

        let mut scripts = BTreeMap::new();
        scripts.insert(
            "latn".into(),
            ScriptDesign {
                controls: vec!["O".into(), "I".into()],
                zones,
                ..Default::default()
            },
        );

        let line = SpecimenLine {
            id: "line_1".into(),
            text: "OI".into(),
            at: BTreeMap::new(),
            baseline_px: [[20.0, baseline_y], [480.0, baseline_y]],
            cap_height_px: Some(180.0),
            x_height_px: Some(130.0),
            px_per_upm,
        };

        let mut sheets = BTreeMap::new();
        sheets.insert(
            "sheet_1".into(),
            SpecimenSheet {
                asset: "specimen_scan".into(),
                provenance: SpecimenProvenance::PublicDomainScan,
                width_px: img_w,
                height_px: img_h,
                source_note: Some("synthetic test sheet".into()),
                prompt_note: None,
                lines: vec![line],
            },
        );

        let mut assets = BTreeMap::new();
        assets.insert(
            "specimen_scan".into(),
            AssetPointer {
                sha256: sha,
                size: png_bytes.len() as u64,
                media_type: "image/png".into(),
                uri: "local://.local-specimens/synthetic-specimen.png".into(),
            },
        );

        let make_glyph = |uni: &str, crop_px: [f64; 4], origin_px: [f64; 2]| Glyph {
            unicodes: vec![uni.into()],
            variation_sequences: vec![],
            production_name: None,
            script: Some("latn".into()),
            category: Some("letter".into()),
            opentype_category: None,
            export: true,
            sort_key: None,
            status: GlyphStatus::Draft,
            mark_color: None,
            note: None,
            local_axes: vec![],
            origin: OriginSample {
                at: LocationSpec::Coords(BTreeMap::new()),
                sha256: None,
                width: 600.0,
                lsb_expr: None,
                rsb_expr: None,
                width_expr: None,
                v_advance: None,
                v_origin: None,
                tsb_expr: None,
                bsb_expr: None,
                anchors: BTreeMap::new(),
                components: vec![],
                construction: None,
                contours: vec![],
                extensions: BTreeMap::new(),
            },
            samples: vec![],
            trajectories: vec![],
            variants: vec![],
            evidence: vec![EvidenceRef {
                sheet: "sheet_1".into(),
                line: "line_1".into(),
                crop_px,
                origin_px,
                weight: 1.0,
                target_iou: Some(0.95),
                measured_iou: None,
            }],
            proposals: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };

        let mut glyphs = BTreeMap::new();
        glyphs.insert(
            "O".into(),
            make_glyph("U+004F", [40.0, 40.0, 220.0, 220.0], [50.0, baseline_y]),
        );
        glyphs.insert(
            "I".into(),
            make_glyph("U+0049", [300.0, 40.0, 140.0, 220.0], [330.0, baseline_y]),
        );

        let mut doc = Document {
            font: FontInfo {
                format: FORMAT_NAME.into(),
                format_version: FORMAT_VERSION.into(),
                family_name: LocalizedText::Plain("Synthetic Trace".into()),
                upm: 1024,
                version: [1, 0],
                vendor_id: None,
                created: None,
                license: LicenseInfo {
                    spdx: "OFL-1.1".into(),
                    reserved_names: vec![],
                    copyright: None,
                    text: None,
                    url: None,
                },
                lineage: None,
                names: None,
                meta_languages: BTreeMap::new(),
                glyph_order: vec!["O".into(), "I".into()],
                sharding: None,
                stat: None,
                compile_policy: None,
                assets,
                migrated_vendor_data: BTreeMap::new(),
                extensions: BTreeMap::new(),
            },
            axes: None,
            design: Some(DesignSystem {
                format_version: Some("0.1".into()),
                provenance: Some("authored".into()),
                grid: Some(GridSpec {
                    modulus: None,
                    structure_step: Some(8),
                    optical_step: Some(2),
                    allow_off_grid_handles: false,
                }),
                continuity_default: Some("g2".into()),
                scripts,
            }),
            design_md: None,
            specimens: Some(SpecimensDocument { sheets }),
            color: None,
            features: None,
            proofs: None,
            styles: BTreeMap::new(),
            style: Some(StyleInfo {
                name: "Upright".into(),
                italic_angle: 0.0,
                axis_pins: BTreeMap::new(),
                axes: None,
                vertical_metrics: VerticalMetrics {
                    locked: false,
                    use_typo_metrics: true,
                    typo_ascender: 816,
                    typo_descender: -208,
                    typo_line_gap: 0,
                    win_ascent: 1024,
                    win_descent: 256,
                    hhea_ascender: 816,
                    hhea_descender: -208,
                    hhea_line_gap: 0,
                },
                ascender: Some(816),
                descender: Some(-208),
                cap_height: Some(720),
                x_height: Some(520),
                underline_position: None,
                underline_thickness: None,
                strikeout_position: None,
                strikeout_size: None,
                caret_offset: None,
                os2_fs_type: None,
                os2_selection: vec![],
                os2_weight_class: None,
                os2_width_class: None,
                os2_panose: None,
                is_fixed_pitch: false,
                metric_samples: vec![],
                default_stroke: None,
                stroke_samples: vec![],
                hinting: None,
                extensions: BTreeMap::new(),
            }),
            kerning: BTreeMap::new(),
            glyphs,
        };
        stamp_hashes(&mut doc).expect("stamp hashes");

        // Place font under `sources/Synthetic.lilufo` so relative `local://.local-specimens/...`
        // tests `<lilufo_path>/../..` discovery automatically!
        let lilufo_path = dir.join("sources").join("Synthetic.lilufo");
        save_dir(&doc, &lilufo_path).expect("save lilufo dir");
        (lilufo_path, spec_path)
    }

    #[test]
    fn synthetic_circle_and_stem_trace_validate_iou_and_four_panel_png() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (lilufo_path, _spec_path) = create_synthetic_specimen_project(tmp.path(), false);
        let proof_dir = tmp.path().join("proofs");

        let (report, validation) = trace_document(
            &lilufo_path,
            &TraceRunOptions {
                all: true,
                profile: Profile::Clean,
                clean_border_specks: true,
                lsb: 48.0,
                rsb: 48.0,
                proof_dir: Some(proof_dir.clone()),
                ..Default::default()
            },
        )
        .expect("trace_document succeeds");

        assert!(
            validation.ok,
            "expected lilufo::validate to pass with 0 errors: {:?}",
            validation.diagnostics
        );
        assert_eq!(
            validation.grid_stats.off_grid_points, 0,
            "expected 100% dyadic grid compliance: {:?}",
            validation.diagnostics
        );
        assert_eq!(
            report.validation_warnings, 0,
            "expected 0 validation warnings (tangent locks + grid): {:?}",
            validation.diagnostics
        );
        assert_eq!(report.traced_count, 2);

        for g in &report.glyphs {
            let m = g.metrics.as_ref().expect("metrics present");
            assert!(
                m.iou > 0.93,
                "expected IoU > 0.93 for glyph {}, got {:.4} (max_err={:.2}u)",
                g.glyph,
                m.iou,
                m.max_error_upm
            );
            assert_eq!(m.off_grid_points, 0);
            let png_path = PathBuf::from(g.proof_path.as_ref().expect("proof path"));
            assert!(png_path.is_file(), "proof PNG should exist: {:?}", png_path);

            // Verify 4-panel PNG decodes cleanly to exact 1200x360 dimensions.
            let decoded = img2bez::image::open(&png_path).expect("decode 4-panel png");
            assert_eq!(decoded.width(), 1200);
            assert_eq!(decoded.height(), 360);
        }

        // Verify "I" removed the tiny border-touching neighbor speck.
        let i_res = report.glyphs.iter().find(|g| g.glyph == "I").unwrap();
        assert_eq!(i_res.removed_specks, 1);

        // Reload saved .lilufo and verify winding, parent linkage, semantic node IDs, and measured_iou.
        let reloaded = load_path(&lilufo_path).expect("reload lilufo");
        let o_glyph = reloaded.glyph(None, "O").expect("glyph O");
        assert_eq!(
            o_glyph.origin.contours.len(),
            2,
            "O should have outer + counter"
        );
        let outer = o_glyph
            .origin
            .contours
            .iter()
            .find(|c| c.role == ContourRole::Outer)
            .expect("outer contour");
        let counter = o_glyph
            .origin
            .contours
            .iter()
            .find(|c| c.role == ContourRole::Counter)
            .expect("counter contour");
        assert_eq!(outer.id, "outer");
        assert_eq!(outer.winding, Winding::Ccw);
        assert_eq!(counter.id, "counter");
        assert_eq!(counter.winding, Winding::Cw);
        assert_eq!(counter.parent.as_deref(), Some("outer"));

        let outer_node_ids: Vec<&str> = outer
            .segments
            .iter()
            .filter_map(|s| s.on_curve().map(|(id, _)| id))
            .collect();
        assert!(
            outer_node_ids.contains(&"bottom"),
            "node ids: {outer_node_ids:?}"
        );
        assert!(
            outer_node_ids.contains(&"top"),
            "node ids: {outer_node_ids:?}"
        );
        assert!(
            outer_node_ids.contains(&"left"),
            "node ids: {outer_node_ids:?}"
        );
        assert!(
            outer_node_ids.contains(&"right"),
            "node ids: {outer_node_ids:?}"
        );
        assert!(o_glyph.evidence[0].measured_iou.unwrap_or(0.0) > 0.93);

        // Run standalone `proof-diff` against the saved `.lilufo` and verify identical high IoU.
        let diff_dir = tmp.path().join("diff_proofs");
        let (diff_report, diff_val) = proof_diff_document(
            &lilufo_path,
            &ProofDiffOptions {
                style: None,
                specimen_dir: None,
                glyphs: vec![],
                all: true,
                proposal: None,
                clean_border_specks: true,
                proof_dir: diff_dir,
            },
        )
        .expect("proof_diff_document");
        assert!(diff_val.ok);
        assert!(
            diff_report.min_iou > 0.93,
            "proof-diff min_iou was {}",
            diff_report.min_iou
        );
    }

    #[test]
    fn approved_glyph_protection_and_proposal_workflow() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (lilufo_path, _) = create_synthetic_specimen_project(tmp.path(), true);

        // Mark "O" as Approved.
        let mut doc = load_path(&lilufo_path).expect("load");
        doc.glyph_mut(None, "O").unwrap().status = GlyphStatus::Approved;
        stamp_hashes(&mut doc).unwrap();
        save_dir(&doc, &lilufo_path).unwrap();

        // Direct explicit trace of Approved glyph must fail without --overwrite-approved or --as-proposal.
        let err = trace_document(
            &lilufo_path,
            &TraceRunOptions {
                glyphs: vec!["O".into()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("Approved"), "unexpected error: {err}");

        // Staging as a proposal succeeds and leaves origin untouched.
        let (prop_report, prop_val) = trace_document(
            &lilufo_path,
            &TraceRunOptions {
                glyphs: vec!["O".into()],
                profile: Profile::Clean,
                as_proposal: Some("trace-v1".into()),
                ..Default::default()
            },
        )
        .expect("trace as proposal");
        assert!(prop_val.ok);
        assert_eq!(prop_report.glyphs[0].status, "proposal:trace-v1");

        let reloaded = load_path(&lilufo_path).unwrap();
        let o = reloaded.glyph(None, "O").unwrap();
        assert!(
            o.origin.contours.is_empty(),
            "approved origin must remain untouched"
        );
        assert!(o.proposals.contains_key("trace-v1"));

        // Run `proof-diff --proposal trace-v1` and verify IoU > 0.93.
        let (diff_report, _) = proof_diff_document(
            &lilufo_path,
            &ProofDiffOptions {
                style: None,
                specimen_dir: None,
                glyphs: vec!["O".into()],
                all: false,
                proposal: Some("trace-v1".into()),
                clean_border_specks: false,
                proof_dir: tmp.path().join("prop_proofs"),
            },
        )
        .expect("proof-diff proposal");
        assert!(diff_report.glyphs[0].metrics.as_ref().unwrap().iou > 0.93);
    }

    #[test]
    fn sha256_verification_rejects_corrupted_specimen() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (lilufo_path, spec_path) = create_synthetic_specimen_project(tmp.path(), true);

        // Corrupt specimen image bytes so SHA-256 no longer matches `font.assets`.
        let mut bytes = fs::read(&spec_path).unwrap();
        bytes.push(0xAA);
        fs::write(&spec_path, bytes).unwrap();

        let err = trace_document(
            &lilufo_path,
            &TraceRunOptions {
                glyphs: vec!["O".into()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("SHA-256 mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn audit_13_asset_security_forbids_traversal_file_uri_empty_sha_and_hash_oracle() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (lilufo_path, spec_path) = create_synthetic_specimen_project(tmp.path(), true);

        // 1. file:// URI rejected.
        let mut doc = load_path(&lilufo_path).unwrap();
        doc.font.assets.get_mut("specimen_scan").unwrap().uri =
            format!("file://{}", spec_path.display());
        assert!(
            crate::asset::resolve_specimen_image(&doc, &lilufo_path, None, "sheet_1").is_err(),
            "file:// URI must be rejected"
        );

        // 2. Parent traversal `..` rejected.
        doc.font.assets.get_mut("specimen_scan").unwrap().uri = "local://../../etc/passwd".into();
        assert!(
            crate::asset::resolve_specimen_image(&doc, &lilufo_path, None, "sheet_1").is_err(),
            ".. path traversal must be rejected"
        );

        // 3. Empty sha256 rejected.
        let mut doc_empty_sha = load_path(&lilufo_path).unwrap();
        doc_empty_sha
            .font
            .assets
            .get_mut("specimen_scan")
            .unwrap()
            .sha256 = String::new();
        let err =
            crate::asset::resolve_specimen_image(&doc_empty_sha, &lilufo_path, None, "sheet_1")
                .unwrap_err();
        assert!(err.contains("sha256"), "got: {err}");

        // 4. Hash mismatch must NOT leak the actual file's SHA-256 (anti-oracle).
        let actual_sha = crate::asset::sha256_hex(&fs::read(&spec_path).unwrap());
        let mut doc_bad_sha = load_path(&lilufo_path).unwrap();
        doc_bad_sha
            .font
            .assets
            .get_mut("specimen_scan")
            .unwrap()
            .sha256 = "0000000000000000000000000000000000000000000000000000000000000000".into();
        let mismatch_err =
            crate::asset::resolve_specimen_image(&doc_bad_sha, &lilufo_path, None, "sheet_1")
                .unwrap_err();
        assert!(
            mismatch_err.contains("SHA-256 mismatch"),
            "got: {mismatch_err}"
        );
        assert!(
            !mismatch_err.contains(&actual_sha),
            "error must not leak actual file SHA-256: {mismatch_err}"
        );
    }

    #[test]
    fn audit_16_trace_multi_style_default_refuses_invalid_save_and_evidence_weight() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (lilufo_path, _) = create_synthetic_specimen_project(tmp.path(), true);

        // Convert single-style project into multi-style with alphabetical "italic" + "upright".
        let mut doc = load_path(&lilufo_path).unwrap();
        let upright_style = doc.style.take().unwrap();
        let upright_glyphs = std::mem::take(&mut doc.glyphs);
        let mut italic_style = upright_style.clone();
        italic_style.name = "Italic".into();
        italic_style.italic_angle = -11.0;

        // Put a higher-weight second evidence entry on "O" in upright to test deterministic weight selection.
        let mut upright_glyphs_weighted = upright_glyphs.clone();
        let ev0 = upright_glyphs_weighted["O"].evidence[0].clone();
        let mut ev1 = ev0.clone();
        ev1.weight = 2.5;
        upright_glyphs_weighted
            .get_mut("O")
            .unwrap()
            .evidence
            .push(ev1);

        doc.styles.insert(
            "italic".into(),
            lilufo::model::StyleDocument {
                style: italic_style,
                kerning: BTreeMap::new(),
                glyphs: upright_glyphs,
            },
        );
        doc.styles.insert(
            "upright".into(),
            lilufo::model::StyleDocument {
                style: upright_style,
                kerning: BTreeMap::new(),
                glyphs: upright_glyphs_weighted,
            },
        );
        let multi_path = tmp.path().join("sources").join("Multi.lilufo");
        save_dir(&doc, &multi_path).unwrap();

        // Omitting --style must target "upright" (NOT alphabetical "italic") and update evidence[1].
        let (rep, val) = trace_document(
            &multi_path,
            &TraceRunOptions {
                glyphs: vec!["O".into()],
                ..Default::default()
            },
        )
        .expect("trace default upright style");
        assert!(val.ok);
        assert_eq!(rep.traced_count, 1);

        let reloaded = load_path(&multi_path).unwrap();
        assert!(
            !reloaded.styles["upright"].glyphs["O"]
                .origin
                .contours
                .is_empty()
        );
        assert!(
            reloaded.styles["italic"].glyphs["O"]
                .origin
                .contours
                .is_empty(),
            "italic style should remain untouched when default upright style is traced"
        );
        assert!(
            reloaded.styles["upright"].glyphs["O"].evidence[1]
                .measured_iou
                .is_some(),
            "higher-weight evidence[1] should be selected and updated"
        );

        // Corrupt vertical metrics so validation fails, and confirm trace_document refuses to overwrite disk!
        let mut invalid_doc = load_path(&multi_path).unwrap();
        invalid_doc
            .styles
            .get_mut("upright")
            .unwrap()
            .style
            .vertical_metrics
            .typo_ascender = -500; // invalid (< typo_descender)
        let invalid_path = tmp.path().join("sources").join("Invalid.lilufo.json");
        save_single_file(&invalid_doc, &invalid_path).unwrap();
        let disk_before = fs::read_to_string(&invalid_path).unwrap();

        let err = trace_document(
            &invalid_path,
            &TraceRunOptions {
                style: Some("italic".into()),
                glyphs: vec!["O".into()],
                ..Default::default()
            },
        )
        .expect_err("must refuse to save when validation fails");
        assert!(err.contains("refusing to overwrite"), "got: {err}");
        let disk_after = fs::read_to_string(&invalid_path).unwrap();
        assert_eq!(
            disk_before, disk_after,
            "file on disk must not be modified when validation fails"
        );
    }

    #[test]
    fn small_crop_auto_upscale_and_skewed_baseline_preserve_upm_and_iou() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // Small 100x100 sheet (<240px crop -> triggers auto 4x CatmullRom upscale)
        // with a tilted baseline (~3.4 degrees downward to the right).
        let img_w = 140u32;
        let img_h = 120u32;
        let mut sheet = GrayImage::from_pixel(img_w, img_h, Luma([255]));
        let line = SpecimenLine {
            id: "tilted".into(),
            text: "o".into(),
            at: BTreeMap::new(),
            baseline_px: [[10.0, 92.0], [130.0, 99.0]],
            cap_height_px: Some(72.0),
            x_height_px: Some(52.0),
            px_per_upm: 0.1,
        };
        let origin_px = [22.0, 92.7];

        // Draw an anti-aliased circle centered in UPM at (360, 260) with outer R=260, inner R=140.
        for y in 0..img_h {
            for x in 0..img_w {
                let [ux, uy] = line
                    .pixel_to_upm([f64::from(x) + 0.5, f64::from(y) + 0.5], origin_px)
                    .unwrap();
                let d_upm = (ux - 360.0).hypot(uy - 260.0);
                let signed_px = (d_upm - 260.0).max(140.0 - d_upm) * line.px_per_upm;
                let alpha = (0.5 - signed_px).clamp(0.0, 1.0);
                let luma = ((1.0 - alpha) * 255.0).round() as u8;
                sheet.put_pixel(x, y, Luma([luma]));
            }
        }

        let ev = EvidenceRef {
            sheet: "s".into(),
            line: "tilted".into(),
            crop_px: [20.0, 20.0, 84.0, 84.0],
            origin_px,
            weight: 1.0,
            target_iou: Some(0.93),
            measured_iou: None,
        };
        let grid = GridSpec {
            modulus: None,
            structure_step: Some(8),
            optical_step: Some(2),
            allow_off_grid_handles: false,
        };

        let (converted, crop, diff) = trace_glyph_from_evidence(
            &sheet,
            &line,
            &ev,
            Some(&grid),
            TraceGlyphParams {
                profile: Profile::Clean,
                upscale: None, // auto-upscale
                clean_border_specks: false,
                lsb: 48.0,
                rsb: 48.0,
            },
        )
        .expect("trace small tilted crop");

        assert_eq!(
            crop.upscale, 4,
            "small crop (<240px) should auto-upscale 4x"
        );
        assert_eq!(diff.metrics.off_grid_points, 0);
        assert!(
            diff.metrics.iou > 0.93,
            "expected tilted small-crop IoU > 0.93, got {:.4}",
            diff.metrics.iou
        );
        // Verify vertical UPM bounds land cleanly near [0, 520] after deskewing.
        assert!(
            converted.ink_min_y.abs() < 16.0 && (converted.ink_max_y - 520.0).abs() < 16.0,
            "unexpected vertical UPM bounds: [{}, {}]",
            converted.ink_min_y,
            converted.ink_max_y
        );

        let png_out = tmp.path().join("tilted_o.png");
        render_four_panel_png(
            &png_out,
            &FourPanelInput {
                glyph_name: "o",
                contours: &converted.contours,
                advance_width: converted.width,
                crop: &crop,
                line: &line,
                evidence: &ev,
                diff: &diff,
                guides: VerticalGuides {
                    x_height: Some(520.0),
                    cap_height: Some(720.0),
                },
            },
        )
        .expect("render tilted 4-panel png");
        assert!(png_out.is_file());
    }

    #[test]
    fn sanitize_filename_preserves_case_and_blocks_traversal() {
        assert_eq!(sanitize_filename("O"), "O");
        assert_eq!(sanitize_filename("A.ss01"), "A.ss01");
        assert_eq!(sanitize_filename("ka-deva_ra"), "ka-deva_ra");
        assert_eq!(sanitize_filename(".notdef"), "_notdef");
        assert_eq!(sanitize_filename(".."), "__");
        assert_eq!(sanitize_filename("../etc/passwd"), "___etc_passwd");
        assert_eq!(sanitize_filename(""), "glyph");
    }
}
