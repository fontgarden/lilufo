use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

use img2bez::image::{GrayImage, Luma};
use lilufo::model::{
    AssetPointer, DesignSystem, EvidenceRef, FORMAT_NAME, FORMAT_VERSION, FontInfo, Glyph,
    GlyphStatus, GridSpec, LicenseInfo, LocalizedText, LocationSpec, OriginSample, ScriptDesign,
    SpecimenLine, SpecimenProvenance, SpecimenSheet, SpecimensDocument, StyleInfo, VerticalMetrics,
    VerticalZone,
};
use lilufo::{save_dir, stamp_hashes};
use lilufo_trace::asset::sha256_hex;

#[test]
fn cli_trace_and_proof_diff_json_roundtrip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let img_w = 320u32;
    let img_h = 320u32;
    let mut sheet = GrayImage::from_pixel(img_w, img_h, Luma([255]));
    let baseline_y = 250.0f64;
    let px_per_upm = 0.25f64;

    // Anti-aliased ring glyph ("O") centered at (160, 160), outer R=90px, inner R=52px.
    for y in 50..270u32 {
        for x in 50..270u32 {
            let d = ((f64::from(x) + 0.5 - 160.0).powi(2) + (f64::from(y) + 0.5 - 160.0).powi(2))
                .sqrt();
            let signed = (d - 90.0).max(52.0 - d);
            let alpha = (0.5 - signed).clamp(0.0, 1.0);
            let luma = ((1.0 - alpha) * 255.0).round() as u8;
            sheet.put_pixel(x, y, Luma([luma]));
        }
    }

    let spec_dir = tmp.path().join("specimens");
    fs::create_dir_all(&spec_dir).unwrap();
    let spec_path = spec_dir.join("sheet.png");
    sheet.save(&spec_path).unwrap();
    let bytes = fs::read(&spec_path).unwrap();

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

    let mut doc = lilufo::Document {
        font: FontInfo {
            format: FORMAT_NAME.into(),
            format_version: FORMAT_VERSION.into(),
            family_name: LocalizedText::Plain("CLI Test".into()),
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
            glyph_order: vec!["O".into()],
            sharding: None,
            stat: None,
            compile_policy: None,
            assets: BTreeMap::from([(
                "scan".into(),
                AssetPointer {
                    sha256: sha256_hex(&bytes),
                    size: bytes.len() as u64,
                    media_type: "image/png".into(),
                    uri: "local://sheet.png".into(),
                },
            )]),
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
            scripts: BTreeMap::from([(
                "latn".into(),
                ScriptDesign {
                    controls: vec!["O".into()],
                    zones,
                    ..Default::default()
                },
            )]),
        }),
        design_md: None,
        specimens: Some(SpecimensDocument {
            sheets: BTreeMap::from([(
                "s1".into(),
                SpecimenSheet {
                    asset: "scan".into(),
                    provenance: SpecimenProvenance::PublicDomainScan,
                    width_px: img_w,
                    height_px: img_h,
                    source_note: None,
                    prompt_note: None,
                    lines: vec![SpecimenLine {
                        id: "l1".into(),
                        text: "O".into(),
                        at: BTreeMap::new(),
                        baseline_px: [[20.0, baseline_y], [300.0, baseline_y]],
                        cap_height_px: Some(180.0),
                        x_height_px: Some(130.0),
                        px_per_upm,
                    }],
                },
            )]),
        }),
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
        glyphs: BTreeMap::from([(
            "O".into(),
            Glyph {
                unicodes: vec!["U+004F".into()],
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
                    sheet: "s1".into(),
                    line: "l1".into(),
                    crop_px: [50.0, 50.0, 220.0, 220.0],
                    origin_px: [60.0, baseline_y],
                    weight: 1.0,
                    target_iou: Some(0.95),
                    measured_iou: None,
                }],
                proposals: BTreeMap::new(),
                extensions: BTreeMap::new(),
            },
        )]),
    };
    stamp_hashes(&mut doc).unwrap();
    let lilufo_path = tmp.path().join("CliTest.lilufo");
    save_dir(&doc, &lilufo_path).unwrap();

    let bin = env!("CARGO_BIN_EXE_lilufo-trace");
    let trace_proofs = tmp.path().join("trace_proofs");
    let out = Command::new(bin)
        .args([
            "trace",
            lilufo_path.to_str().unwrap(),
            "--specimen-dir",
            spec_dir.to_str().unwrap(),
            "--glyphs",
            "O",
            "--profile",
            "clean",
            "--proof-dir",
            trace_proofs.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run lilufo-trace trace");
    assert!(
        out.status.success(),
        "trace failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let trace_json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("parse trace json");
    assert_eq!(trace_json["validation_ok"], true);
    assert_eq!(trace_json["total_off_grid_points"], 0);
    assert!(trace_json["mean_iou"].as_f64().unwrap() > 0.93);
    assert!(trace_proofs.join("O.png").is_file());

    let diff_proofs = tmp.path().join("diff_proofs");
    let diff_out = Command::new(bin)
        .args([
            "proof-diff",
            lilufo_path.to_str().unwrap(),
            "--specimen-dir",
            spec_dir.to_str().unwrap(),
            "--all",
            "--proof-dir",
            diff_proofs.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run lilufo-trace proof-diff");
    assert!(
        diff_out.status.success(),
        "proof-diff failed: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let diff_json: serde_json::Value =
        serde_json::from_slice(&diff_out.stdout).expect("parse diff json");
    assert!(diff_json["mean_iou"].as_f64().unwrap() > 0.93);
    assert!(diff_proofs.join("O.png").is_file());
}
