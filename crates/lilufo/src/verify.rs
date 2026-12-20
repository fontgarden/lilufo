//! Dormant-catalog binary verification and Surgical Hotfix Mode (`proofs/production-baseline.json`).
//!
//! Uses Google Fonts' Fontations (`skrifa` + `harfrust`) directly in pure safe Rust to verify
//! compiled `.ttf`/`.otf` binaries against a locked production baseline with 0-unit reflow drift.

use std::collections::{BTreeMap, BTreeSet};

use harfrust::{ShaperData, ShaperInstance, UnicodeBuffer};
use serde::Serialize;
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::os2::SelectionFlags;
use skrifa::setting::VariationSetting;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

use crate::canonical::sha256_bytes_hex;
use crate::model::{
    AxesDocument, CoordMap, FvarAxisBaseline, LocationSpec, Os2FlagsBaseline, ProductionBaseline,
    ShapedGlyphExpectation, ShapingAssertion, VerticalMetrics,
};

/// Options controlling Surgical Hotfix binary verification.
#[derive(Clone, Debug, Default)]
pub struct VerifyOptions {
    /// Allowed newly added Unicode code points (for example `U+20C1`) not present in the baseline `cmap`.
    pub allow_added_codepoints: BTreeSet<u32>,
    /// Maximum tolerated advance-width / shaping-position drift in font units (default `0`).
    pub tolerance: i32,
    /// Optional independent tolerance for glyph bounding-box edges (defaults to `tolerance`).
    pub bbox_tolerance: Option<i32>,
}

/// One failure reported during binary baseline verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BaselineMismatch {
    pub category: &'static str,
    pub subject: String,
    pub expected: String,
    pub actual: String,
}

/// Result returned by [`verify_binary_against_baseline`].
#[derive(Clone, Debug, Default, Serialize)]
pub struct BaselineVerifyReport {
    pub ok: bool,
    pub binary_sha256: String,
    pub vertical_metrics_ok: bool,
    pub cmap_checked: usize,
    pub cmap_added_allowed: usize,
    pub advances_checked: usize,
    pub shaping_checked: usize,
    pub mismatches: Vec<BaselineMismatch>,
}

/// Configuration for capturing one HarfRust shaping assertion into a [`ProductionBaseline`].
#[derive(Clone, Debug, Default)]
pub struct ShapingCaptureRequest {
    pub id: String,
    pub text: String,
    pub at: CoordMap,
    pub script: Option<String>,
    pub direction: Option<String>,
    pub language: Option<String>,
    pub features: Vec<String>,
}

/// Capture a fresh [`ProductionBaseline`] from a live served `.ttf`/`.otf` binary.
pub fn capture_production_baseline(
    ttf_bytes: &[u8],
    captured_date: &str,
    advance_locations: &[(String, CoordMap)],
    shaping_samples: &[(String, String, CoordMap, Vec<String>)],
) -> Result<ProductionBaseline, String> {
    let requests: Vec<ShapingCaptureRequest> = shaping_samples
        .iter()
        .map(|(id, text, coords, features)| ShapingCaptureRequest {
            id: id.clone(),
            text: text.clone(),
            at: coords.clone(),
            script: None,
            direction: None,
            language: None,
            features: features.clone(),
        })
        .collect();
    capture_production_baseline_with_shaping(ttf_bytes, captured_date, advance_locations, &requests)
}

/// Capture a fresh [`ProductionBaseline`] from a live served `.ttf`/`.otf` binary with explicit
/// per-sample script, direction, language, feature overrides, and variable locations.
pub fn capture_production_baseline_with_shaping(
    ttf_bytes: &[u8],
    captured_date: &str,
    advance_locations: &[(String, CoordMap)],
    shaping_samples: &[ShapingCaptureRequest],
) -> Result<ProductionBaseline, String> {
    let font = FontRef::new(ttf_bytes).map_err(|e| format!("parsing font binary: {e}"))?;
    let hb_font =
        harfrust::FontRef::new(ttf_bytes).map_err(|e| format!("parsing font for harfrust: {e}"))?;
    let glyph_count = font.maxp().map(|m| u32::from(m.num_glyphs())).unwrap_or(0);
    let vm = read_vertical_metrics(&font)?;
    let glyph_names = font.glyph_names();

    let mut cmap = BTreeMap::new();
    for (cp, gid) in font.charmap().mappings() {
        let key = format_codepoint(cp);
        let name = glyph_name(&glyph_names, gid);
        cmap.insert(key, name);
    }

    let mut advances = BTreeMap::new();
    let default_locs = if advance_locations.is_empty() {
        vec![("@default".to_owned(), CoordMap::new())]
    } else {
        advance_locations.to_vec()
    };
    for (label, coords) in &default_locs {
        let settings = to_variation_settings(coords);
        let loc = font.axes().location(&settings);
        let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::new(loc.coords()));
        let mut per_glyph = BTreeMap::new();
        for gid_u32 in 0..glyph_count {
            let gid = GlyphId::new(gid_u32);
            let name = glyph_name(&glyph_names, gid);
            let adv = metrics.advance_width(gid).unwrap_or(0.0).round() as i32;
            per_glyph.insert(name, adv);
        }
        advances.insert(label.clone(), per_glyph);
    }

    let shaper_data = ShaperData::new(&hb_font);
    let mut shaping = Vec::with_capacity(shaping_samples.len());
    for req in shaping_samples {
        let expected = shape_with_harfrust(
            &font,
            &hb_font,
            &shaper_data,
            &glyph_names,
            &req.text,
            &req.at,
            req.script.as_deref(),
            req.direction.as_deref(),
            req.language.as_deref(),
            &req.features,
        )?;
        shaping.push(ShapingAssertion {
            id: req.id.clone(),
            text: req.text.clone(),
            at: req.at.clone(),
            script: req.script.clone(),
            direction: req.direction.clone(),
            language: req.language.clone(),
            features: req.features.clone(),
            expected,
        });
    }

    let upm = font.head().ok().map(|h| h.units_per_em());
    let names = read_locked_names(&font);
    let os2_flags = read_os2_flags(&font);
    let fvar_axes = read_fvar_axes(&font);
    let gdef_classes = read_gdef_classes(&font, &glyph_names, glyph_count);
    let stat_digest = read_stat_digest(&font);
    let glyph_bboxes = read_glyph_bboxes(&font, &glyph_names, glyph_count);

    Ok(ProductionBaseline {
        served_ttf_sha256: sha256_bytes_hex(ttf_bytes),
        captured_date: captured_date.to_owned(),
        upm,
        style: None,
        vertical_metrics: vm,
        style_vertical_metrics: BTreeMap::new(),
        names,
        os2_flags,
        fvar_axes,
        gdef_classes,
        stat_digest,
        cmap,
        advances,
        glyph_bboxes,
        shaping,
    })
}

/// Verify a compiled `.ttf`/`.otf` binary against a locked [`ProductionBaseline`] (spec §12).
pub fn verify_binary_against_baseline(
    ttf_bytes: &[u8],
    baseline: &ProductionBaseline,
    axes: Option<&AxesDocument>,
    opts: &VerifyOptions,
) -> Result<BaselineVerifyReport, String> {
    let font = FontRef::new(ttf_bytes).map_err(|e| format!("parsing font binary: {e}"))?;
    let mut report = BaselineVerifyReport {
        binary_sha256: sha256_bytes_hex(ttf_bytes),
        vertical_metrics_ok: true,
        ..Default::default()
    };

    // 0. Locked `head.unitsPerEm` (prevents silent em-scale reflow bugs when unscaled units match).
    if let Some(exp_upm) = baseline.upm {
        match font.head().ok().map(|h| h.units_per_em()) {
            Some(act_upm) if act_upm == exp_upm => {}
            other => report.mismatches.push(BaselineMismatch {
                category: "upm",
                subject: "head.unitsPerEm".to_owned(),
                expected: exp_upm.to_string(),
                actual: other.map_or_else(|| "<missing>".to_owned(), |v| v.to_string()),
            }),
        }
    }

    // 1. Locked vertical reflow metrics (`OS/2` + `hhea`).
    let actual_vm = read_vertical_metrics(&font)?;
    let exp = &baseline.vertical_metrics;
    let vm_checks = [
        (
            "use_typo_metrics",
            exp.use_typo_metrics.to_string(),
            actual_vm.use_typo_metrics.to_string(),
        ),
        (
            "typo_ascender",
            exp.typo_ascender.to_string(),
            actual_vm.typo_ascender.to_string(),
        ),
        (
            "typo_descender",
            exp.typo_descender.to_string(),
            actual_vm.typo_descender.to_string(),
        ),
        (
            "typo_line_gap",
            exp.typo_line_gap.to_string(),
            actual_vm.typo_line_gap.to_string(),
        ),
        (
            "win_ascent",
            exp.win_ascent.to_string(),
            actual_vm.win_ascent.to_string(),
        ),
        (
            "win_descent",
            exp.win_descent.to_string(),
            actual_vm.win_descent.to_string(),
        ),
        (
            "hhea_ascender",
            exp.hhea_ascender.to_string(),
            actual_vm.hhea_ascender.to_string(),
        ),
        (
            "hhea_descender",
            exp.hhea_descender.to_string(),
            actual_vm.hhea_descender.to_string(),
        ),
        (
            "hhea_line_gap",
            exp.hhea_line_gap.to_string(),
            actual_vm.hhea_line_gap.to_string(),
        ),
    ];
    for (field, e_str, a_str) in vm_checks {
        if e_str != a_str {
            report.vertical_metrics_ok = false;
            report.mismatches.push(BaselineMismatch {
                category: "vertical_metrics",
                subject: field.to_owned(),
                expected: e_str,
                actual: a_str,
            });
        }
    }

    // 2. Character map (`cmap`) parity + Surgical Hotfix allowlist.
    let glyph_names = font.glyph_names();
    let glyph_count = font.maxp().map(|m| u32::from(m.num_glyphs())).unwrap_or(0);
    let mut actual_cmap: BTreeMap<u32, String> = BTreeMap::new();
    let mut name_to_gid: BTreeMap<String, GlyphId> = BTreeMap::new();
    for gid_u32 in 0..glyph_count {
        let gid = GlyphId::new(gid_u32);
        name_to_gid.insert(glyph_name(&glyph_names, gid), gid);
    }
    for (cp, gid) in font.charmap().mappings() {
        actual_cmap.insert(cp, glyph_name(&glyph_names, gid));
    }

    let mut baseline_cps = BTreeSet::new();
    for (cp_str, expected_glyph) in &baseline.cmap {
        let cp = parse_codepoint(cp_str)
            .ok_or_else(|| format!("invalid baseline codepoint {cp_str:?}"))?;
        baseline_cps.insert(cp);
        report.cmap_checked += 1;
        match actual_cmap.get(&cp) {
            None => report.mismatches.push(BaselineMismatch {
                category: "cmap_missing",
                subject: format_codepoint(cp),
                expected: expected_glyph.clone(),
                actual: "<missing>".to_owned(),
            }),
            Some(actual_glyph) if actual_glyph != expected_glyph => {
                report.mismatches.push(BaselineMismatch {
                    category: "cmap_remapped",
                    subject: format_codepoint(cp),
                    expected: expected_glyph.clone(),
                    actual: actual_glyph.clone(),
                });
            }
            Some(_) => {}
        }
    }
    if !baseline.cmap.is_empty() {
        for (cp, gname) in &actual_cmap {
            if !baseline_cps.contains(cp) {
                if opts.allow_added_codepoints.contains(cp) {
                    report.cmap_added_allowed += 1;
                } else {
                    report.mismatches.push(BaselineMismatch {
                        category: "cmap_unexpected_addition",
                        subject: format_codepoint(*cp),
                        expected: "<absent>".to_owned(),
                        actual: gname.clone(),
                    });
                }
            }
        }
    }

    // 3. Per-location advance widths (`hmtx` + `HVAR` / `gvar` via `skrifa`).
    for (loc_label, expected_map) in &baseline.advances {
        let coords = resolve_location_label(loc_label, axes)?;
        let settings = to_variation_settings(&coords);
        let loc = font.axes().location(&settings);
        let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::new(loc.coords()));
        for (gname, &exp_adv) in expected_map {
            report.advances_checked += 1;
            let Some(&gid) = name_to_gid.get(gname) else {
                report.mismatches.push(BaselineMismatch {
                    category: "advance_missing_glyph",
                    subject: format!("{loc_label}:{gname}"),
                    expected: exp_adv.to_string(),
                    actual: "<missing>".to_owned(),
                });
                continue;
            };
            let actual_adv = metrics.advance_width(gid).unwrap_or(0.0).round() as i32;
            if (actual_adv - exp_adv).abs() > opts.tolerance {
                report.mismatches.push(BaselineMismatch {
                    category: "advance_drift",
                    subject: format!("{loc_label}:{gname}"),
                    expected: exp_adv.to_string(),
                    actual: actual_adv.to_string(),
                });
            }
        }
    }

    // 4. HarfRust shaping assertions.
    let hb_font =
        harfrust::FontRef::new(ttf_bytes).map_err(|e| format!("parsing font for harfrust: {e}"))?;
    let shaper_data = ShaperData::new(&hb_font);
    for assertion in &baseline.shaping {
        report.shaping_checked += 1;
        let actual = shape_with_harfrust(
            &font,
            &hb_font,
            &shaper_data,
            &glyph_names,
            &assertion.text,
            &assertion.at,
            assertion.script.as_deref(),
            assertion.direction.as_deref(),
            assertion.language.as_deref(),
            &assertion.features,
        )?;
        if actual.len() != assertion.expected.len() {
            report.mismatches.push(BaselineMismatch {
                category: "shaping_length",
                subject: assertion.id.clone(),
                expected: format!("{} glyph(s)", assertion.expected.len()),
                actual: format!("{} glyph(s)", actual.len()),
            });
            continue;
        }
        for (idx, (exp_g, act_g)) in assertion.expected.iter().zip(&actual).enumerate() {
            let cluster_mismatch = exp_g.cluster.is_some_and(|ec| act_g.cluster != Some(ec));
            if exp_g.glyph != act_g.glyph
                || cluster_mismatch
                || (exp_g.x_advance - act_g.x_advance).abs() > opts.tolerance
                || (exp_g.y_advance - act_g.y_advance).abs() > opts.tolerance
                || (exp_g.x_offset - act_g.x_offset).abs() > opts.tolerance
                || (exp_g.y_offset - act_g.y_offset).abs() > opts.tolerance
            {
                report.mismatches.push(BaselineMismatch {
                    category: "shaping_drift",
                    subject: format!("{}[{idx}]", assertion.id),
                    expected: format!(
                        "{}(adv={},{},off={},{},cl={:?})",
                        exp_g.glyph,
                        exp_g.x_advance,
                        exp_g.y_advance,
                        exp_g.x_offset,
                        exp_g.y_offset,
                        exp_g.cluster
                    ),
                    actual: format!(
                        "{}(adv={},{},off={},{},cl={:?})",
                        act_g.glyph,
                        act_g.x_advance,
                        act_g.y_advance,
                        act_g.x_offset,
                        act_g.y_offset,
                        act_g.cluster
                    ),
                });
            }
        }
    }

    // 5. Locked OpenType `name` IDs ("1", "2", "4", "6", "16", "17").
    if !baseline.names.is_empty() {
        let actual_names = read_locked_names(&font);
        for (id, exp_val) in &baseline.names {
            match actual_names.get(id) {
                Some(act_val) if act_val == exp_val => {}
                other => report.mismatches.push(BaselineMismatch {
                    category: "name_table",
                    subject: format!("nameID={id}"),
                    expected: exp_val.clone(),
                    actual: other.cloned().unwrap_or_else(|| "<missing>".to_owned()),
                }),
            }
        }
    }

    // 6. Locked `OS/2` flags (`usWeightClass`, `usWidthClass`, `fsType`, `fsSelection`).
    if let Some(exp_os2) = &baseline.os2_flags {
        match read_os2_flags(&font) {
            None => report.mismatches.push(BaselineMismatch {
                category: "os2_flags",
                subject: "OS/2".to_owned(),
                expected: format!("{exp_os2:?}"),
                actual: "<missing>".to_owned(),
            }),
            Some(act_os2) => {
                for (field, e, a) in [
                    ("weight_class", exp_os2.weight_class, act_os2.weight_class),
                    ("width_class", exp_os2.width_class, act_os2.width_class),
                    ("fs_type", exp_os2.fs_type, act_os2.fs_type),
                    ("fs_selection", exp_os2.fs_selection, act_os2.fs_selection),
                ] {
                    if e != a {
                        report.mismatches.push(BaselineMismatch {
                            category: "os2_flags",
                            subject: field.to_owned(),
                            expected: e.to_string(),
                            actual: a.to_string(),
                        });
                    }
                }
            }
        }
    }

    // 7. Locked `fvar` axis inventory (exact order, count, ranges, and hidden flags).
    if !baseline.fvar_axes.is_empty() {
        let actual_axes = read_fvar_axes(&font);
        if actual_axes.len() != baseline.fvar_axes.len() {
            report.mismatches.push(BaselineMismatch {
                category: "fvar_axis_count",
                subject: "fvar".to_owned(),
                expected: format!("{} axes", baseline.fvar_axes.len()),
                actual: format!("{} axes", actual_axes.len()),
            });
        }
        for (idx, exp_ax) in baseline.fvar_axes.iter().enumerate() {
            match actual_axes.get(idx) {
                None => report.mismatches.push(BaselineMismatch {
                    category: "fvar_axis",
                    subject: exp_ax.tag.clone(),
                    expected: format!(
                        "{}/{}/{} flags={}",
                        exp_ax.min, exp_ax.default, exp_ax.max, exp_ax.flags
                    ),
                    actual: "<missing>".to_owned(),
                }),
                Some(act_ax)
                    if act_ax.tag != exp_ax.tag
                        || act_ax.flags != exp_ax.flags
                        || (act_ax.min - exp_ax.min).abs() > 1e-3
                        || (act_ax.default - exp_ax.default).abs() > 1e-3
                        || (act_ax.max - exp_ax.max).abs() > 1e-3 =>
                {
                    report.mismatches.push(BaselineMismatch {
                        category: "fvar_axis",
                        subject: format!("fvar[{idx}]:{}", exp_ax.tag),
                        expected: format!(
                            "{} {}/{}/{} flags={}",
                            exp_ax.tag, exp_ax.min, exp_ax.default, exp_ax.max, exp_ax.flags
                        ),
                        actual: format!(
                            "{} {}/{}/{} flags={}",
                            act_ax.tag, act_ax.min, act_ax.default, act_ax.max, act_ax.flags
                        ),
                    });
                }
                Some(_) => {}
            }
        }
    }

    // 7b. Locked semantic `GDEF` glyph class map.
    if !baseline.gdef_classes.is_empty() {
        let actual_gdef = read_gdef_classes(&font, &glyph_names, glyph_count);
        for (gname, &exp_cls) in &baseline.gdef_classes {
            if actual_gdef.get(gname).copied() != Some(exp_cls) {
                report.mismatches.push(BaselineMismatch {
                    category: "gdef_class",
                    subject: gname.clone(),
                    expected: exp_cls.to_string(),
                    actual: actual_gdef
                        .get(gname)
                        .map_or_else(|| "<none>".to_owned(), ToString::to_string),
                });
            }
        }
        for (gname, &act_cls) in &actual_gdef {
            if !baseline.gdef_classes.contains_key(gname) {
                let is_allowed_new = actual_cmap
                    .iter()
                    .any(|(cp, gn)| gn == gname && opts.allow_added_codepoints.contains(cp));
                if !is_allowed_new {
                    report.mismatches.push(BaselineMismatch {
                        category: "gdef_class",
                        subject: gname.clone(),
                        expected: "<none>".to_owned(),
                        actual: act_cls.to_string(),
                    });
                }
            }
        }
    }

    // 7c. Locked `STAT` semantic digest when recorded.
    if let Some(exp_stat) = &baseline.stat_digest {
        match read_stat_digest(&font) {
            Some(act_stat) if &act_stat == exp_stat => {}
            other => report.mismatches.push(BaselineMismatch {
                category: "stat_digest",
                subject: "STAT".to_owned(),
                expected: exp_stat.clone(),
                actual: other.unwrap_or_else(|| "<missing>".to_owned()),
            }),
        }
    }

    // 8. Untouched-glyph bounding box lock at default location (with independent bbox tolerance).
    let bb_tol = opts.bbox_tolerance.unwrap_or(opts.tolerance);
    if !baseline.glyph_bboxes.is_empty() {
        let actual_bboxes = read_glyph_bboxes(&font, &glyph_names, glyph_count);
        for (gname, exp_bb) in &baseline.glyph_bboxes {
            match actual_bboxes.get(gname) {
                None => report.mismatches.push(BaselineMismatch {
                    category: "glyph_bbox",
                    subject: gname.clone(),
                    expected: format!("{exp_bb:?}"),
                    actual: "<missing>".to_owned(),
                }),
                Some(act_bb) if (0..4).any(|i| (act_bb[i] - exp_bb[i]).abs() > bb_tol) => {
                    report.mismatches.push(BaselineMismatch {
                        category: "glyph_bbox",
                        subject: gname.clone(),
                        expected: format!("{exp_bb:?}"),
                        actual: format!("{act_bb:?}"),
                    });
                }
                Some(_) => {}
            }
        }
    }

    report.ok = report.mismatches.is_empty();
    Ok(report)
}

fn read_locked_names(font: &FontRef<'_>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for id in [1u16, 2, 4, 6, 7, 13, 14, 16, 17] {
        let strings = font.localized_strings(StringId::new(id));
        if let Some(s) = strings
            .english_or_first()
            .map(|ls| ls.chars().collect::<String>())
        {
            out.insert(id.to_string(), s);
        }
    }
    out
}

fn read_os2_flags(font: &FontRef<'_>) -> Option<Os2FlagsBaseline> {
    let os2 = font.os2().ok()?;
    Some(Os2FlagsBaseline {
        weight_class: os2.us_weight_class(),
        width_class: os2.us_width_class(),
        fs_type: os2.fs_type(),
        fs_selection: os2.fs_selection().bits(),
    })
}

fn read_fvar_axes(font: &FontRef<'_>) -> Vec<FvarAxisBaseline> {
    let raw_flags: Vec<u16> = font
        .fvar()
        .ok()
        .and_then(|fvar| fvar.axes().ok())
        .map(|axes| axes.iter().map(|a| a.flags()).collect())
        .unwrap_or_default();
    font.axes()
        .iter()
        .enumerate()
        .map(|(idx, ax)| FvarAxisBaseline {
            tag: ax.tag().to_string(),
            min: f64::from(ax.min_value()),
            default: f64::from(ax.default_value()),
            max: f64::from(ax.max_value()),
            flags: raw_flags
                .get(idx)
                .copied()
                .unwrap_or_else(|| if ax.is_hidden() { 1 } else { 0 }),
        })
        .collect()
}

fn read_gdef_classes(
    font: &FontRef<'_>,
    glyph_names: &skrifa::GlyphNames<'_>,
    glyph_count: u32,
) -> BTreeMap<String, u16> {
    let mut out = BTreeMap::new();
    let Ok(gdef) = font.gdef() else {
        return out;
    };
    let Some(Ok(class_def)) = gdef.glyph_class_def() else {
        return out;
    };
    for gid_u32 in 0..glyph_count {
        let gid = GlyphId::new(gid_u32);
        let cls = class_def.get(gid.to_u32() as u16);
        if cls != 0 {
            out.insert(glyph_name(glyph_names, gid), cls as u16);
        }
    }
    out
}

fn read_stat_digest(font: &FontRef<'_>) -> Option<String> {
    use skrifa::raw::tables::stat::AxisValue;
    let stat = font.stat().ok()?;
    let resolve_name = |id: skrifa::raw::types::NameId| -> String {
        font.localized_strings(StringId::new(id.to_u16()))
            .english_or_first()
            .map(|ls| ls.chars().collect::<String>())
            .unwrap_or_else(|| id.to_u16().to_string())
    };
    let mut canonical = String::new();
    if let Ok(axes) = stat.design_axes() {
        for ax in axes {
            canonical.push_str(&format!(
                "axis:{}:{}:{};",
                ax.axis_tag(),
                ax.axis_ordering(),
                resolve_name(ax.axis_name_id())
            ));
        }
    }
    if let Some(Ok(vals)) = stat.offset_to_axis_values() {
        for av in vals.axis_values().iter().flatten() {
            match av {
                AxisValue::Format1(v) => canonical.push_str(&format!(
                    "f1:{}:{}:{}:{};",
                    v.axis_index(),
                    v.flags().bits(),
                    resolve_name(v.value_name_id()),
                    v.value().to_bits()
                )),
                AxisValue::Format2(v) => canonical.push_str(&format!(
                    "f2:{}:{}:{}:{}:{}:{};",
                    v.axis_index(),
                    v.flags().bits(),
                    resolve_name(v.value_name_id()),
                    v.nominal_value().to_bits(),
                    v.range_min_value().to_bits(),
                    v.range_max_value().to_bits()
                )),
                AxisValue::Format3(v) => canonical.push_str(&format!(
                    "f3:{}:{}:{}:{}:{};",
                    v.axis_index(),
                    v.flags().bits(),
                    resolve_name(v.value_name_id()),
                    v.value().to_bits(),
                    v.linked_value().to_bits()
                )),
                AxisValue::Format4(v) => {
                    canonical.push_str(&format!(
                        "f4:{}:{}:",
                        v.flags().bits(),
                        resolve_name(v.value_name_id())
                    ));
                    for rec in v.axis_values() {
                        canonical.push_str(&format!(
                            "({},{})",
                            rec.axis_index(),
                            rec.value().to_bits()
                        ));
                    }
                    canonical.push(';');
                }
            }
        }
    }
    if let Some(fallback_id) = stat.elided_fallback_name_id() {
        canonical.push_str(&format!("fallback:{};", resolve_name(fallback_id)));
    }
    Some(sha256_bytes_hex(canonical.as_bytes()))
}

fn read_glyph_bboxes(
    font: &FontRef<'_>,
    glyph_names: &skrifa::GlyphNames<'_>,
    glyph_count: u32,
) -> BTreeMap<String, [i32; 4]> {
    let mut out = BTreeMap::new();
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    for gid_u32 in 0..glyph_count {
        let gid = GlyphId::new(gid_u32);
        if let Some(bb) = metrics.bounds(gid) {
            out.insert(
                glyph_name(glyph_names, gid),
                [
                    bb.x_min.round() as i32,
                    bb.y_min.round() as i32,
                    bb.x_max.round() as i32,
                    bb.y_max.round() as i32,
                ],
            );
        }
    }
    out
}

fn read_vertical_metrics(font: &FontRef<'_>) -> Result<VerticalMetrics, String> {
    let os2 = font.os2().map_err(|e| format!("missing OS/2 table: {e}"))?;
    let hhea = font
        .hhea()
        .map_err(|e| format!("missing hhea table: {e}"))?;
    Ok(VerticalMetrics {
        locked: true,
        use_typo_metrics: os2
            .fs_selection()
            .contains(SelectionFlags::USE_TYPO_METRICS),
        typo_ascender: os2.s_typo_ascender(),
        typo_descender: os2.s_typo_descender(),
        typo_line_gap: os2.s_typo_line_gap(),
        win_ascent: os2.us_win_ascent(),
        win_descent: os2.us_win_descent(),
        hhea_ascender: hhea.ascender().to_i16(),
        hhea_descender: hhea.descender().to_i16(),
        hhea_line_gap: hhea.line_gap().to_i16(),
    })
}

#[allow(clippy::too_many_arguments)]
fn shape_with_harfrust(
    font: &FontRef<'_>,
    hb_font: &harfrust::FontRef<'_>,
    shaper_data: &ShaperData,
    glyph_names: &skrifa::GlyphNames<'_>,
    text: &str,
    coords: &CoordMap,
    script: Option<&str>,
    direction: Option<&str>,
    language: Option<&str>,
    features: &[String],
) -> Result<Vec<ShapedGlyphExpectation>, String> {
    let settings = to_variation_settings(coords);
    let loc = font.axes().location(&settings);
    let norm_coords: Vec<harfrust::NormalizedCoord> = loc
        .coords()
        .iter()
        .map(|c| harfrust::NormalizedCoord::from_bits(c.to_bits()))
        .collect();
    let instance = ShaperInstance::from_coords(hb_font, norm_coords);
    let shaper = shaper_data
        .shaper(hb_font)
        .instance(Some(&instance))
        .build();

    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    if let Some(dir) = direction {
        let parsed = match dir.to_ascii_lowercase().as_str() {
            "ltr" => harfrust::Direction::LeftToRight,
            "rtl" => harfrust::Direction::RightToLeft,
            "ttb" => harfrust::Direction::TopToBottom,
            "btt" => harfrust::Direction::BottomToTop,
            other => return Err(format!("invalid shaping direction {other:?}")),
        };
        buffer.set_direction(parsed);
    }
    if let Some(sc) = script {
        let parsed = sc
            .parse::<harfrust::Script>()
            .map_err(|_| format!("invalid shaping script {sc:?}"))?;
        buffer.set_script(parsed);
    }
    if let Some(lang) = language {
        let parsed = lang
            .parse::<harfrust::Language>()
            .map_err(|_| format!("invalid shaping language {lang:?}"))?;
        buffer.set_language(parsed);
    }
    buffer.guess_segment_properties();

    let mut overrides: Vec<harfrust::Feature> = Vec::with_capacity(features.len());
    for feat in features {
        let parsed = parse_feature_spec(feat)
            .ok_or_else(|| format!("invalid OpenType feature specification {feat:?}"))?;
        overrides.push(parsed);
    }

    let shaped = shaper.shape(buffer, &overrides);
    Ok(shaped
        .glyph_infos()
        .iter()
        .zip(shaped.glyph_positions())
        .map(|(info, pos)| ShapedGlyphExpectation {
            glyph: glyph_name(glyph_names, GlyphId::new(info.glyph_id)),
            x_advance: pos.x_advance,
            y_advance: pos.y_advance,
            x_offset: pos.x_offset,
            y_offset: pos.y_offset,
            cluster: Some(info.cluster),
        })
        .collect())
}

fn parse_feature_spec(spec: &str) -> Option<harfrust::Feature> {
    let trimmed = spec.trim();
    let (on, tag_str) = if let Some(rest) = trimmed.strip_prefix('-') {
        (0u32, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (1u32, rest)
    } else {
        (1u32, trimmed)
    };
    let bytes: [u8; 4] = tag_str.as_bytes().try_into().ok()?;
    Some(harfrust::Feature::new(harfrust::Tag::new(&bytes), on, ..))
}

fn to_variation_settings(coords: &CoordMap) -> Vec<VariationSetting> {
    coords
        .iter()
        .filter_map(|(tag, &val)| {
            let bytes: [u8; 4] = tag.as_bytes().try_into().ok()?;
            Some(VariationSetting::new(Tag::new(&bytes), val as f32))
        })
        .collect()
}

fn resolve_location_label(label: &str, axes: Option<&AxesDocument>) -> Result<CoordMap, String> {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed == "@default" || trimmed == "default" {
        return Ok(CoordMap::new());
    }
    if trimmed.starts_with('@') {
        let Some(axes_doc) = axes else {
            return Err(format!(
                "cannot resolve advance location bookmark {trimmed:?} without --source axes document"
            ));
        };
        return LocationSpec::Bookmark(trimmed.to_owned()).resolve(Some(axes_doc));
    }
    let mut out = CoordMap::new();
    for pair in trimmed.split(',').filter(|s| !s.trim().is_empty()) {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| format!("invalid advance location {label:?}"))?;
        let val: f64 = v
            .trim()
            .parse()
            .map_err(|_| format!("invalid coordinate {v:?} in {label:?}"))?;
        out.insert(k.trim().to_owned(), val);
    }
    Ok(out)
}

fn glyph_name(names: &skrifa::GlyphNames<'_>, gid: GlyphId) -> String {
    names
        .get(gid)
        .map(|s| s.as_str().to_owned())
        .unwrap_or_else(|| format!("gid{}", gid.to_u32()))
}

/// Parse a Unicode scalar string (`"U+20C1"`, `"u+0041"`, or `"20C1"`).
pub fn parse_codepoint(text: &str) -> Option<u32> {
    let hex = text
        .trim()
        .strip_prefix("U+")
        .or_else(|| text.trim().strip_prefix("u+"))
        .unwrap_or(text.trim());
    u32::from_str_radix(hex, 16).ok()
}

/// Format a Unicode scalar as uppercase `"U+XXXX"`.
pub fn format_codepoint(cp: u32) -> String {
    format!("U+{cp:04X}")
}
