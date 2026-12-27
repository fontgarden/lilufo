//! **lilufo** — Language-Model & Interpolation-Optimized Little Unified Font Object.
//!
//! Pure safe Rust (`#![forbid(unsafe_code)]`) library implementing the `lilufo` v0.1
//! specification: typed data model, normative canonical JSON formatting, isomorphic
//! directory / single-file / JSONL stream I/O, compatibility-by-construction validation,
//! multi-axis Higher-Order Interpolation (HOI) evaluation, pixel-to-UPM specimen
//! calibration, and `base_sha256`-guarded semantic edit operations.

pub mod canonical;
pub mod evaluate;
pub mod export_ufo;
pub mod io;
pub mod metrics_expr;
pub mod model;
pub mod ops_apply;
pub mod stroke;
pub mod validate;
pub mod verify;

pub use canonical::{sha256_full, sha256_short, to_canonical_json};
pub use evaluate::{
    EvaluatedContour, EvaluatedGlyph, evaluate_glyph, evaluate_glyph_with_options,
    evaluate_style_stroke,
};
pub use export_ufo::{
    ExportReport, ExportedSource, export_designspace, export_designspace_masters_only,
    export_designspace_with_mode,
};
pub use io::{
    infer_script_from_cp, infer_script_from_glyph_name, load_dir, load_jsonl, load_jsonl_str,
    load_path, load_single_file, save_dir, save_jsonl, save_single_file, shard_for_glyph,
    stamp_hashes, to_jsonl_string,
};
pub use metrics_expr::{
    MetricExpr, MetricField, MetricRef, MetricRefSide, MetricSyncReport, glyph_x_bounds,
    parse_metric_expr, sync_document_metric_expressions, sync_metric_expressions,
    validate_style_metric_expressions,
};
pub use model::{Document, EditBatch, EditOp};
pub use ops_apply::{ApplyOptions, apply_ops};
pub use stroke::{
    StrokeExpandOptions, bezpath_to_contours, contours_topology_signature,
    expand_and_merge_strokes, expand_stroke, expand_stroked_glyph_masters, split_subpaths,
};
pub use validate::{Diagnostic, GridStats, Severity, ValidationReport, validate};
pub use verify::{
    BaselineMismatch, BaselineVerifyReport, ShapingCaptureRequest, VerifyOptions,
    capture_production_baseline, capture_production_baseline_with_shaping, parse_codepoint,
    verify_binary_against_baseline,
};

/// Generate the JSON Schema for a full `lilufo` Single-File Document (`*.lilufo.json`).
pub fn document_json_schema() -> schemars::Schema {
    schemars::schema_for!(Document)
}

/// Generate the strict `response_schema`-compatible JSON Schema for semantic [`EditBatch`] patches.
pub fn ops_json_schema() -> schemars::Schema {
    schemars::schema_for!(EditBatch)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::model::hoi::{
        avar2_monomial_deltas, circular_arc_to_cubic, curvature_bound_samples,
        evaluate_multi_axis_deviation, nonlinear_deviations,
    };
    use crate::model::{
        AxesDocument, Axis, AxisKind, Bookmark, BookmarkCoverage, Contour, ContourRole,
        DesignSystem, FORMAT_NAME, FORMAT_VERSION, FontInfo, Glyph, GlyphStatus, GridSpec,
        HandlePolicy, LicenseInfo, LocalizedText, LocationSpec, NodeAttrs, OriginSample, Sample,
        Segment, SmoothKind, SparseDeltas, SpecimenLine, StyleInfo, TangentAxis, TangentConstraint,
        Trajectory, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming, VerticalMetrics, Winding,
    };

    fn sample_doc() -> Document {
        let mut bookmarks = BTreeMap::new();
        bookmarks.insert(
            "regular".into(),
            Bookmark {
                at: BTreeMap::from([("wght".into(), 400.0), ("opsz".into(), 14.0)]),
                coverage: BookmarkCoverage::Full,
            },
        );
        bookmarks.insert(
            "bold".into(),
            Bookmark {
                at: BTreeMap::from([("wght".into(), 700.0), ("opsz".into(), 14.0)]),
                coverage: BookmarkCoverage::Full,
            },
        );

        let origin = OriginSample {
            at: LocationSpec::Bookmark("@regular".into()),
            sha256: None,
            width: 576.0,
            lsb_expr: None,
            rsb_expr: None,
            width_expr: None,
            v_advance: None,
            v_origin: None,
            tsb_expr: None,
            bsb_expr: None,
            anchors: BTreeMap::from([("top".into(), [288.0, 540.0])]),
            components: vec![],
            construction: None,
            contours: vec![Contour {
                id: "outer".into(),
                role: ContourRole::Outer,
                parent: None,
                winding: Winding::Ccw,
                stroke: None,
                segments: vec![
                    Segment::Move {
                        id: "bottom".into(),
                        to: [288.0, -12.0],
                        attrs: Some(NodeAttrs {
                            smooth: Some(SmoothKind::G2),
                            tangent: Some(TangentConstraint::Axis(TangentAxis::Horizontal)),
                        }),
                    },
                    Segment::Cubic {
                        id: "right".into(),
                        c1: [452.0, -12.0],
                        c2: [536.0, 104.0],
                        to: [536.0, 264.0],
                        attrs: Some(NodeAttrs {
                            smooth: Some(SmoothKind::G2),
                            tangent: Some(TangentConstraint::Axis(TangentAxis::Vertical)),
                        }),
                    },
                    Segment::Cubic {
                        id: "top".into(),
                        c1: [536.0, 424.0],
                        c2: [452.0, 540.0],
                        to: [288.0, 540.0],
                        attrs: Some(NodeAttrs {
                            smooth: Some(SmoothKind::G2),
                            tangent: Some(TangentConstraint::Axis(TangentAxis::Horizontal)),
                        }),
                    },
                    Segment::Cubic {
                        id: "left".into(),
                        c1: [124.0, 540.0],
                        c2: [40.0, 424.0],
                        to: [40.0, 264.0],
                        attrs: Some(NodeAttrs {
                            smooth: Some(SmoothKind::G2),
                            tangent: Some(TangentConstraint::Axis(TangentAxis::Vertical)),
                        }),
                    },
                    Segment::CloseCubic {
                        c1: [40.0, 104.0],
                        c2: [124.0, -12.0],
                    },
                ],
            }],
            extensions: BTreeMap::new(),
        };

        let bold_rows = BTreeMap::from([
            ("bottom".into(), vec![[304.0, -12.0]]),
            (
                "right".into(),
                vec![[484.0, -12.0], [576.0, 104.0], [576.0, 264.0]],
            ),
            (
                "top".into(),
                vec![[576.0, 424.0], [484.0, 540.0], [304.0, 540.0]],
            ),
            (
                "left".into(),
                vec![[124.0, 540.0], [32.0, 424.0], [32.0, 264.0]],
            ),
            ("Z".into(), vec![[32.0, 104.0], [124.0, -12.0]]),
        ]);

        let glyph = Glyph {
            unicodes: vec!["U+006F".into()],
            variation_sequences: vec![],
            production_name: None,
            script: Some("latn".into()),
            category: Some("letter".into()),
            opentype_category: None,
            export: true,
            sort_key: None,
            status: GlyphStatus::Approved,
            mark_color: None,
            note: None,
            local_axes: vec![],
            origin,
            samples: vec![
                Sample {
                    id: "bold".into(),
                    at: LocationSpec::Bookmark("@bold".into()),
                    sha256: None,
                    interpolation: model::SampleInterpolation::LinearPeak,
                    support: BTreeMap::new(),
                    width: Some(608.0),
                    v_advance: None,
                    anchors: BTreeMap::from([("top".into(), [304.0, 540.0])]),
                    components: BTreeMap::new(),
                    contours: BTreeMap::from([("outer".into(), bold_rows)]),
                    strokes: BTreeMap::new(),
                    mark_color: None,
                    deltas: None,
                    extensions: BTreeMap::new(),
                },
                Sample {
                    id: "micro".into(),
                    at: LocationSpec::Coords(BTreeMap::from([
                        ("wght".into(), 700.0),
                        ("opsz".into(), 8.0),
                    ])),
                    sha256: None,
                    interpolation: model::SampleInterpolation::LinearPeak,
                    support: BTreeMap::from([
                        ("wght".into(), [500.0, 700.0, 700.0]),
                        ("opsz".into(), [8.0, 8.0, 14.0]),
                    ]),
                    width: None,
                    v_advance: None,
                    anchors: BTreeMap::new(),
                    components: BTreeMap::new(),
                    contours: BTreeMap::new(),
                    strokes: BTreeMap::new(),
                    mark_color: None,
                    deltas: Some(SparseDeltas {
                        width: Some(16.0),
                        v_advance: None,
                        nodes: BTreeMap::from([("outer.right".into(), [8.0, 0.0])]),
                        anchors: BTreeMap::new(),
                    }),
                    extensions: BTreeMap::new(),
                },
            ],
            trajectories: vec![Trajectory {
                id: "bowl_curve".into(),
                axis: "wght".into(),
                span: [
                    LocationSpec::Bookmark("@regular".into()),
                    LocationSpec::Bookmark("@bold".into()),
                ],
                support: BTreeMap::new(),
                targets: vec![],
                frame: TrajectoryFrame::Chord,
                handle_policy: HandlePolicy::FollowNode,
                curve: TrajectoryCurve::CubicBezier {
                    controls: BTreeMap::from([(
                        "outer.right".into(),
                        [[0.33, 16.0], [0.67, 16.0]],
                    )]),
                },
                timing: TrajectoryTiming::Linear,
                join_lower: None,
                join_upper: None,
                suspended: None,
            }],
            variants: vec![],
            evidence: vec![],
            proposals: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };

        let mut doc = Document {
            font: FontInfo {
                format: FORMAT_NAME.into(),
                format_version: FORMAT_VERSION.into(),
                family_name: LocalizedText::Plain("Test Grotesk".into()),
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
                glyph_order: vec![],
                sharding: None,
                stat: None,
                compile_policy: None,
                assets: BTreeMap::new(),
                migrated_vendor_data: BTreeMap::new(),
                extensions: BTreeMap::new(),
            },
            axes: Some(AxesDocument {
                axes: vec![
                    Axis {
                        tag: "wght".into(),
                        name: "Weight".into(),
                        kind: AxisKind::Continuous,
                        hidden: false,
                        min: 400.0,
                        default: 400.0,
                        max: 700.0,
                        values: vec![],
                        map: vec![],
                    },
                    Axis {
                        tag: "opsz".into(),
                        name: "Optical Size".into(),
                        kind: AxisKind::Continuous,
                        hidden: false,
                        min: 8.0,
                        default: 14.0,
                        max: 72.0,
                        values: vec![],
                        map: vec![],
                    },
                ],
                avar2: vec![],
                bookmarks,
                instances: vec![],
            }),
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
                scripts: BTreeMap::new(),
            }),
            design_md: None,
            specimens: None,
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
                    locked: true,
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
                ascender: None,
                descender: None,
                cap_height: None,
                x_height: None,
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
            glyphs: BTreeMap::from([("o".into(), glyph)]),
        };
        stamp_hashes(&mut doc).expect("stamp hashes");
        doc
    }

    #[test]
    fn isomorphic_dir_single_stream_roundtrip() {
        let doc = sample_doc();
        let report = validate(&doc);
        assert!(report.ok, "expected valid doc: {:?}", report.diagnostics);
        assert_eq!(report.grid_stats.off_grid_points, 0);

        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("Test.lilufo");
        let single = tmp.path().join("Test.lilufo.json");
        let stream = tmp.path().join("Test.lilufo.jsonl");

        save_dir(&doc, &dir).expect("save dir");
        save_single_file(&doc, &single).expect("save single");
        save_jsonl(&doc, &stream).expect("save jsonl");

        let from_dir = load_path(&dir).expect("load dir");
        let from_single = load_path(&single).expect("load single");
        let from_stream = load_path(&stream).expect("load jsonl");

        assert_eq!(doc, from_dir);
        assert_eq!(doc, from_single);
        assert_eq!(doc, from_stream);
    }

    #[test]
    fn hoi_multi_axis_and_avar2_monomial_math() {
        let p0 = [100.0, 0.0];
        let p1 = [0.0, 100.0];
        let center = [0.0, 0.0];
        let (c1, c2, _sweep) = circular_arc_to_cubic(p0, p1, center, false, None);

        // Verify avar2 monomial deltas reproduce Bernstein evaluation identically at t=0.5.
        let mono = avar2_monomial_deltas(p0, c1, c2, p1);
        let s = 0.5;
        let eval_mono = [
            p0[0] + s * mono.d1[0] + s * s * mono.d2[0] + s * s * s * mono.d3[0],
            p0[1] + s * mono.d1[1] + s * s * mono.d2[1] + s * s * s * mono.d3[1],
        ];
        let radius = eval_mono[0].hypot(eval_mono[1]);
        assert!(
            (radius - 100.0).abs() < 0.05,
            "arc midpoint radius was {radius}"
        );

        // Verify zero-endpoint deviation vanishes at s=0 and s=1.
        let (dc1, dc2) = nonlinear_deviations(p0, c1, c2, p1);
        assert_eq!(
            evaluate_multi_axis_deviation(dc1, dc2, 0.0, 1.0),
            [0.0, 0.0]
        );
        assert_eq!(
            evaluate_multi_axis_deviation(dc1, dc2, 1.0, 1.0),
            [0.0, 0.0]
        );

        let (_m, segments) =
            curvature_bound_samples(p0, c1, c2, p1, &TrajectoryTiming::Linear, 0.25);
        assert!((4..=64).contains(&segments));
    }

    #[test]
    fn evaluate_hoi_and_sparse_delta_and_ops_guard() {
        let mut doc = sample_doc();
        // Midpoint along wght=550 should show HOI perpendicular offset on outer.right (+y).
        let mid = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval mid");
        let right = mid.contours[0].nodes["right"];
        assert!((right[0] - 556.0).abs() < 1e-6);
        assert!(
            (right[1] - 276.0).abs() < 0.2,
            "HOI should bend y from 264 to ~276, got {}",
            right[1]
        );

        // Ops guard refuses direct edit of Approved glyph without authorization.
        let base_hash = doc.glyphs["o"].origin.sha256.clone().expect("hash");
        let batch = EditBatch {
            style: None,
            glyph: "o".into(),
            target: "origin".into(),
            base_sha256: base_hash,
            ops: vec![EditOp::SetMetrics {
                lsb_delta: 8.0,
                rsb_delta: 8.0,
                width: None,
            }],
        };
        assert!(apply_ops(&mut doc, &batch, &ApplyOptions::default()).is_err());

        // Staging as a proposal succeeds and leaves approved origin unchanged.
        apply_ops(
            &mut doc,
            &batch,
            &ApplyOptions {
                as_proposal: Some("spacing-test".into()),
                author: "test-agent".into(),
                rationale: "widen o".into(),
                user_approved: false,
            },
        )
        .expect("stage proposal");
        assert_eq!(doc.glyphs["o"].origin.width, 576.0);
        assert!(doc.glyphs["o"].proposals.contains_key("spacing-test"));
    }

    #[test]
    fn specimen_pixel_to_upm_calibration_roundtrip() {
        let line = SpecimenLine {
            id: "line_72pt".into(),
            text: "ENORMOUS".into(),
            at: BTreeMap::from([("opsz".into(), 72.0)]),
            baseline_px: [[100.0, 344.0], [1908.0, 349.0]],
            cap_height_px: Some(218.0),
            x_height_px: Some(144.0),
            px_per_upm: 0.2868,
        };
        let origin_px = [200.0, 344.3];
        let upm = [300.0, 760.0];
        let px = line.upm_to_pixel(upm, origin_px).expect("upm_to_pixel");
        let back = line.pixel_to_upm(px, origin_px).expect("pixel_to_upm");
        assert!((back[0] - upm[0]).abs() < 1e-6);
        assert!((back[1] - upm[1]).abs() < 1e-6);
    }

    #[test]
    fn canonical_json_preserves_schema_field_order() {
        let doc = sample_doc();
        let font_json = to_canonical_json(&doc.font).expect("font json");
        let idx_format = font_json.find("\"format\"").expect("format key");
        let idx_family = font_json.find("\"family_name\"").expect("family_name key");
        let idx_upm = font_json.find("\"upm\"").expect("upm key");
        let idx_license = font_json.find("\"license\"").expect("license key");
        assert!(
            idx_format < idx_family && idx_family < idx_upm && idx_upm < idx_license,
            "expected normative schema field order in font.json, got:\n{font_json}"
        );

        let origin_json = to_canonical_json(&doc.glyphs["o"].origin).expect("origin json");
        let idx_at = origin_json.find("\"at\"").expect("at");
        let idx_width = origin_json.find("\"width\"").expect("width");
        let idx_contours = origin_json.find("\"contours\"").expect("contours");
        assert!(
            idx_at < idx_width && idx_width < idx_contours,
            "expected metadata/width before contours in origin:\n{origin_json}"
        );
    }

    #[test]
    fn full_variation_pipeline_avar2_variants_passthrough_and_360_arc() {
        use crate::model::{Avar2Rule, SampleInterpolation, Variant};

        let mut doc = sample_doc();
        // Add avar2 coupling: at opsz=8, nudge wght by +100.
        doc.axes.as_mut().unwrap().avar2.push(Avar2Rule {
            when: BTreeMap::from([("opsz".into(), [8.0, 8.0, 14.0])]),
            set: BTreeMap::from([("wght".into(), 100.0)]),
        });
        // Add variant switch for wght >= 650 with a distinct width (999).
        let mut var_origin = doc.glyphs["o"].origin.clone();
        var_origin.width = 999.0;
        doc.glyphs.get_mut("o").unwrap().variants.push(Variant {
            id: "heavy_alt".into(),
            when: BTreeMap::from([("wght".into(), [650.0, 700.0])]),
            origin: var_origin,
            samples: vec![],
            trajectories: vec![],
        });

        // Query wght=600, opsz=8 -> avar2 shifts effective wght to 700 -> triggers heavy_alt variant!
        let eval_var = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 600.0), ("opsz".into(), 8.0)]),
        )
        .expect("eval variant");
        assert!((eval_var.width - 999.0).abs() < 1e-6);

        // Test full 360-degree CircularArc (P0 == P1 with sweep_deg = 360) and anchor trajectory.
        let mut spin_doc = sample_doc();
        let g = spin_doc.glyphs.get_mut("o").unwrap();
        g.samples.clear();
        g.trajectories = vec![Trajectory {
            id: "spin360".into(),
            axis: "wght".into(),
            span: [
                LocationSpec::Bookmark("@regular".into()),
                LocationSpec::Bookmark("@bold".into()),
            ],
            support: BTreeMap::new(),
            targets: vec!["outer.*".into(), "anchor:top".into()],
            frame: TrajectoryFrame::World,
            handle_policy: HandlePolicy::RotateWithTangent,
            curve: TrajectoryCurve::CircularArc {
                center: [288.0, 264.0],
                direction: "ccw".into(),
                sweep_deg: Some(360.0),
            },
            timing: TrajectoryTiming::Linear,
            join_lower: None,
            join_upper: None,
            suspended: None,
        }];
        let half = evaluate_glyph(
            &spin_doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval 360 half");
        // At t=0.5 of a 360 deg spin around [288, 264], anchor:top [288, 540] rotates 180 deg to [288, -12]!
        let anchor_top = half.anchors["top"];
        assert!(
            (anchor_top[0] - 288.0).abs() < 1e-4 && (anchor_top[1] - (-12.0)).abs() < 1e-4,
            "expected 180 deg rotated anchor [288, -12], got {anchor_top:?}"
        );

        // Test hoi_pass_through Catmull-Rom smooth spline.
        let mut pt_doc = sample_doc();
        let g2 = pt_doc.glyphs.get_mut("o").unwrap();
        g2.trajectories.clear();
        let mut mid_sample = g2.samples[0].clone();
        mid_sample.id = "mid_pt".into();
        mid_sample.at = LocationSpec::Coords(BTreeMap::from([
            ("wght".into(), 550.0),
            ("opsz".into(), 14.0),
        ]));
        mid_sample.interpolation = SampleInterpolation::HoiPassThrough;
        // Lift right node by +40 at wght=550 (above linear midpoint 264).
        if let Some(pts) = mid_sample
            .contours
            .get_mut("outer")
            .and_then(|r| r.get_mut("right"))
        {
            pts[2] = [556.0, 304.0];
        }
        g2.samples.insert(0, mid_sample);
        // At exact knot wght=550, node MUST pass strictly through [556, 304].
        let at_knot = evaluate_glyph(
            &pt_doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval pass-through knot");
        assert!((at_knot.contours[0].nodes["right"][1] - 304.0).abs() < 1e-6);
        // At quarter wght=475, Catmull-Rom curve should be smooth and strictly above linear midpoint 284.
        let at_qtr = evaluate_glyph(
            &pt_doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 475.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval pass-through quarter");
        assert!(
            at_qtr.contours[0].nodes["right"][1] > 284.0,
            "expected smooth Catmull-Rom overshoot above linear 284, got {}",
            at_qtr.contours[0].nodes["right"][1]
        );
    }

    #[test]
    fn explicit_in_out_handle_trajectories_validate_and_evaluate() {
        let mut doc = sample_doc();
        let g = doc.glyphs.get_mut("o").unwrap();
        g.trajectories = vec![Trajectory {
            id: "explicit_handles".into(),
            axis: "wght".into(),
            span: [
                LocationSpec::Bookmark("@regular".into()),
                LocationSpec::Bookmark("@bold".into()),
            ],
            support: BTreeMap::new(),
            targets: vec![],
            frame: TrajectoryFrame::Chord,
            handle_policy: HandlePolicy::Explicit,
            curve: TrajectoryCurve::CubicBezier {
                controls: BTreeMap::from([
                    ("outer.right".into(), [[0.33, 0.0], [0.67, 0.0]]),
                    ("outer.right.in".into(), [[0.33, 24.0], [0.67, 24.0]]),
                    ("outer.right.out".into(), [[0.33, -24.0], [0.67, -24.0]]),
                ]),
            },
            timing: TrajectoryTiming::Linear,
            join_lower: None,
            join_upper: None,
            suspended: None,
        }];
        let report = validate(&doc);
        assert!(
            report.ok,
            "expected valid explicit handle trajectory: {:?}",
            report.diagnostics
        );

        let mid = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval explicit handle mid");
        // On-curve node stays on linear midpoint [556, 264] (zero perpendicular offset).
        assert!((mid.contours[0].nodes["right"][1] - 264.0).abs() < 1e-6);
        // Incoming handle (outer.right c2: [536,104]->[576,104]) bends +y by ~18u.
        let right_in = mid.contour_rows["outer"]["right"][1];
        assert!(
            right_in[1] > 118.0,
            "expected outer.right.in to curve upward from 104, got {right_in:?}"
        );
        // Outgoing handle (outer.top c1: [536,424]->[576,424]) bends -y by ~18u.
        let right_out = mid.contour_rows["outer"]["top"][0];
        assert!(
            right_out[1] < 410.0,
            "expected outer.right.out to curve downward from 424, got {right_out:?}"
        );
    }

    #[test]
    fn unambiguous_zc_zq_varc_matrix_and_open_contour_export() {
        // 1. VARC DecomposedTransform golden vector matching fontTools.misc.transform.DecomposedTransform:
        //    translate=(10, 20), scale=(2.0, 1.5), skewX=15 deg -> [2.0, 0.0, 0.535898, 1.5, 10.0, 20.0].
        let comp = model::VarcComponent {
            id: "c0".into(),
            base: "base".into(),
            translate: [10.0, 20.0],
            rotate: 0.0,
            scale: [2.0, 1.5],
            skew: [15.0, 0.0],
            center: [0.0, 0.0],
            affine: None,
            location: BTreeMap::new(),
            glyf_flags: vec![],
        };
        let m = comp.to_affine();
        assert!((m[0] - 2.0).abs() < 1e-6);
        assert!(m[1].abs() < 1e-6);
        assert!((m[2] - (2.0 * 15.0_f64.to_radians().tan())).abs() < 1e-6);
        assert!((m[3] - 1.5).abs() < 1e-6);
        assert!((m[4] - 10.0).abs() < 1e-6);
        assert!((m[5] - 20.0).abs() < 1e-6);

        // 90 deg CCW rotation around center (100, 0): point (200, 0) -> (100, 100).
        let rot = model::VarcComponent {
            id: "r0".into(),
            base: "base".into(),
            translate: [0.0, 0.0],
            rotate: 90.0,
            scale: [1.0, 1.0],
            skew: [0.0, 0.0],
            center: [100.0, 0.0],
            affine: None,
            location: BTreeMap::new(),
            glyf_flags: vec![],
        };
        let rm = rot.to_affine();
        let px = rm[0] * 200.0 + rm[2] * 0.0 + rm[4];
        let py = rm[1] * 200.0 + rm[3] * 0.0 + rm[5];
        assert!((px - 100.0).abs() < 1e-6 && (py - 100.0).abs() < 1e-6);

        // 2. Unambiguous 2-control quadratic close (`ZQ`) vs 2-control cubic close (`ZC`)
        //    and non-exporting `open` helper contours.
        let mut doc = sample_doc();
        let g = doc.glyphs.get_mut("o").unwrap();
        g.samples.clear();
        g.trajectories.clear();
        g.origin.contours = vec![
            Contour {
                id: "quad_close".into(),
                role: ContourRole::Outer,
                parent: None,
                winding: Winding::Ccw,
                stroke: None,
                segments: vec![
                    Segment::Move {
                        id: "n0".into(),
                        to: [0.0, 0.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "n1".into(),
                        to: [400.0, 0.0],
                        attrs: None,
                    },
                    Segment::CloseQuad {
                        controls: vec![[400.0, 400.0], [0.0, 400.0]],
                    },
                ],
            },
            Contour {
                id: "helper_open".into(),
                role: ContourRole::Open,
                parent: None,
                winding: Winding::Open,
                stroke: None,
                segments: vec![
                    Segment::Move {
                        id: "s0".into(),
                        to: [50.0, 50.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "s1".into(),
                        to: [350.0, 350.0],
                        attrs: None,
                    },
                ],
            },
        ];
        // Verify canonical JSON emits "ZQ" (not ambiguous "Z") and roundtrips cleanly.
        let json_txt = to_canonical_json(&doc).expect("canonical json");
        assert!(json_txt.contains("\"ZQ\""));
        let reparsed: Document = serde_json::from_str(&json_txt).expect("reparse ZQ");
        assert_eq!(doc, reparsed);

        // Verify evaluated BezPath emits quadratic segments (not cubic!) for 2-control ZQ.
        let eval = evaluate_glyph(&doc, None, "o", &BTreeMap::new()).expect("eval ZQ");
        let svg_d = eval.to_svg_d();
        assert!(
            svg_d.contains('Q') && !svg_d.contains('C'),
            "expected ZQ to evaluate as quadratic, got {svg_d}"
        );

        // Verify UFO export writes type="qcurve" for 2-control ZQ and omits the open helper contour.
        let tmp = tempfile::tempdir().expect("tempdir");
        let report = export_designspace(&doc, None, tmp.path()).expect("export ds");
        let glif = std::fs::read_to_string(
            tmp.path()
                .join(&report.sources[0].filename)
                .join("glyphs/o.glif"),
        )
        .expect("read o.glif");
        assert!(
            glif.contains("type=\"qcurve\""),
            "expected qcurve close in glif:\n{glif}"
        );
        assert!(
            !glif.contains("helper_open"),
            "open helper contour must not export to UFO:\n{glif}"
        );
    }

    #[test]
    fn avar2_polynomial_multi_axis_support_and_below_default_span() {
        let mut doc = sample_doc();
        // Expand wght to 100..900 (default 400) and add a full Display opsz=72 master.
        {
            let axes = doc.axes.as_mut().unwrap();
            axes.axes[0].min = 100.0;
            axes.axes[0].max = 900.0;
            axes.bookmarks.insert(
                "thin".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 100.0), ("opsz".into(), 14.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
            axes.bookmarks.insert(
                "display".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 400.0), ("opsz".into(), 72.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
        }
        let g = doc.glyphs.get_mut("o").unwrap();
        let mut thin_s = g.samples[0].clone();
        thin_s.id = "thin".into();
        thin_s.at = LocationSpec::Bookmark("@thin".into());
        let mut disp_s = g.samples[0].clone();
        disp_s.id = "display".into();
        disp_s.at = LocationSpec::Bookmark("@display".into());
        g.samples.push(thin_s);
        g.samples.push(disp_s);

        // 1. Positive span with orthogonal support disabling HOI at opsz=72!
        g.trajectories[0].support = BTreeMap::from([("opsz".into(), [8.0, 14.0, 40.0])]);
        // 2. Negative-side span (@thin 100 -> @regular 400, where default=400).
        g.trajectories.push(Trajectory {
            id: "thin_curve".into(),
            axis: "wght".into(),
            span: [
                LocationSpec::Bookmark("@thin".into()),
                LocationSpec::Bookmark("@regular".into()),
            ],
            support: BTreeMap::new(),
            targets: vec![],
            frame: TrajectoryFrame::Chord,
            handle_policy: HandlePolicy::FollowNode,
            curve: TrajectoryCurve::CubicBezier {
                controls: BTreeMap::from([("outer.right".into(), [[0.33, 20.0], [0.67, 10.0]])]),
            },
            timing: TrajectoryTiming::Linear,
            join_lower: None,
            join_upper: None,
            suspended: None,
        });

        let tmp = tempfile::tempdir().expect("tempdir");
        let report = export_designspace_with_mode(
            &doc,
            None,
            tmp.path(),
            model::HoiCompileMode::Avar2Polynomial,
        )
        .expect("export avar2 multi-axis");

        // 2 spans * 3 hidden axes = 6 hidden avar2 axes!
        assert_eq!(report.avar2_axis_count, 6);
        let ds_xml = std::fs::read_to_string(&report.designspace_path).expect("read ds");
        // Verify negative-side span maps wght=100 -> H=100 (keeping default wght=400 at H=0!).
        assert!(
            ds_xml.contains("xvalue=\"100\""),
            "expected negative-side mapping at wght=100:\n{ds_xml}"
        );
        // Verify cross-axis polynomial slice masters were emitted for opsz=72 (`_s1_poly1`).
        assert!(
            report.sources.iter().any(|s| s
                .location
                .get("opsz")
                .is_some_and(|&v| (v - 72.0).abs() < 1e-3)
                && s.location
                    .get("H001")
                    .is_some_and(|&v| (v - 100.0).abs() < 1e-3)),
            "expected cross-axis (opsz=72, H001=100) master in sources: {:?}",
            report.sources
        );
        // Verify on the opsz=72 cross-axis poly1 master, outer.right stays at Display base y=264
        // (zero HOI deviation because support [8, 14, 40] evaluates to S_perp=0 at opsz=72!).
        let disp_poly1 = report
            .sources
            .iter()
            .find(|s| {
                s.location
                    .get("opsz")
                    .is_some_and(|&v| (v - 72.0).abs() < 1e-3)
                    && s.location
                        .get("H001")
                        .is_some_and(|&v| (v - 100.0).abs() < 1e-3)
                    && s.location.get("H002").is_some_and(|&v| v.abs() < 1e-3)
            })
            .expect("find disp poly1");
        let disp_glif =
            std::fs::read_to_string(tmp.path().join(&disp_poly1.filename).join("glyphs/o.glif"))
                .expect("read disp poly1 glif");
        assert!(
            disp_glif
                .contains("y=\"264\" type=\"curve\" smooth=\"yes\" identifier=\"outer.right\""),
            "expected S_perp=0 to preserve Display y=264 on opsz=72 poly1:\n{disp_glif}"
        );
    }

    #[test]
    fn proportional_chord_handles_metric_hoi_and_c1_joins() {
        let mut doc = sample_doc();
        {
            let axes = doc.axes.as_mut().unwrap();
            axes.axes[0].min = 100.0;
            axes.bookmarks.insert(
                "thin".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 100.0), ("opsz".into(), 14.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
        }
        let g = doc.glyphs.get_mut("o").unwrap();
        let mut thin = g.samples[0].clone();
        thin.id = "thin".into();
        thin.at = LocationSpec::Bookmark("@thin".into());
        thin.width = Some(540.0);
        // Move thin outer.right left to 500 so Thin(500) -> Regular(536) -> Bold(576) forms a 2-span chain.
        if let Some(pts) = thin
            .contours
            .get_mut("outer")
            .and_then(|r| r.get_mut("right"))
        {
            pts[2] = [500.0, 264.0];
        }
        g.samples.push(thin);

        // 1. ProportionalChord + metric:width HOI + mutual C1 join across @regular (wght=400).
        g.trajectories = vec![
            Trajectory {
                id: "thin_to_reg".into(),
                axis: "wght".into(),
                span: [
                    LocationSpec::Bookmark("@thin".into()),
                    LocationSpec::Bookmark("@regular".into()),
                ],
                support: BTreeMap::new(),
                targets: vec![],
                frame: TrajectoryFrame::Chord,
                handle_policy: HandlePolicy::ProportionalChord,
                curve: TrajectoryCurve::CubicBezier {
                    controls: BTreeMap::from([("outer.right".into(), [[0.33, 0.0], [0.67, 0.0]])]),
                },
                timing: TrajectoryTiming::Linear,
                join_lower: None,
                join_upper: Some("c1".into()),
                suspended: None,
            },
            Trajectory {
                id: "reg_to_bold".into(),
                axis: "wght".into(),
                span: [
                    LocationSpec::Bookmark("@regular".into()),
                    LocationSpec::Bookmark("@bold".into()),
                ],
                support: BTreeMap::new(),
                targets: vec![],
                frame: TrajectoryFrame::Chord,
                handle_policy: HandlePolicy::ProportionalChord,
                curve: TrajectoryCurve::CubicBezier {
                    controls: BTreeMap::from([
                        ("outer.right".into(), [[0.33, 40.0], [0.67, 40.0]]),
                        ("metric:width".into(), [[0.15, 0.0], [0.45, 0.0]]),
                    ]),
                },
                timing: TrajectoryTiming::Linear,
                join_lower: Some("c1".into()),
                join_upper: None,
                suspended: None,
            },
        ];

        let report = validate(&doc);
        assert!(
            report.ok,
            "expected valid Step 3 doc: {:?}",
            report.diagnostics
        );

        // Verify C1 velocity continuity across wght=400 via central finite difference on outer.right.y!
        let eps = 0.5;
        let below = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 400.0 - eps), ("opsz".into(), 14.0)]),
        )
        .expect("eval below");
        let at_knot = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 400.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval knot");
        let above = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 400.0 + eps), ("opsz".into(), 14.0)]),
        )
        .expect("eval above");
        let dy_left =
            (at_knot.contours[0].nodes["right"][1] - below.contours[0].nodes["right"][1]) / eps;
        let dy_right =
            (above.contours[0].nodes["right"][1] - at_knot.contours[0].nodes["right"][1]) / eps;
        assert!(
            (dy_left - dy_right).abs() < 0.05,
            "expected C1 derivative continuity at wght=400, got left={dy_left:.4}, right={dy_right:.4}"
        );

        // Verify metric:width HOI curves width smoothly below linear midpoint 592 at wght=550.
        let mid = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]),
        )
        .expect("eval mid");
        assert!(
            mid.width < 590.0,
            "expected metric:width HOI ease-in below linear 592, got {}",
            mid.width
        );
        // Verify ProportionalChord preserves vertical tangent lock (`x == outer.right.x`) on outer.right's handles!
        let right_x = mid.contours[0].nodes["right"][0];
        let right_in_x = mid.contour_rows["outer"]["right"][1][0];
        assert!(
            (right_in_x - right_x).abs() < 1e-6,
            "expected ProportionalChord to honor vertical tangent lock: node_x={right_x}, handle_x={right_in_x}"
        );
    }

    #[test]
    fn google_fonts_catalog_sharding_hinting_uvs_and_directional_kerning() {
        let mut doc = sample_doc();
        let base_g = doc.glyphs["o"].clone();

        // 1. Deterministic unencoded shaping glyph sharding.
        let mut arab_init = base_g.clone();
        arab_init.unicodes.clear();
        arab_init.script = Some("arab".into());
        assert_eq!(
            shard_for_glyph(
                "beh-ar.init",
                &arab_init,
                model::ShardingPolicy::ScriptBlock
            ),
            "arab-forms"
        );

        let mut latn_ss01 = base_g.clone();
        latn_ss01.unicodes.clear();
        latn_ss01.script = Some("latn".into());
        assert_eq!(
            shard_for_glyph("a.ss01", &latn_ss01, model::ShardingPolicy::ScriptBlock),
            "latn-alts"
        );
        assert_eq!(
            shard_for_glyph("f_f_i", &latn_ss01, model::ShardingPolicy::ScriptBlock),
            "latn-ligas"
        );

        let mut deva_half = base_g.clone();
        deva_half.unicodes.clear();
        deva_half.script = Some("deva".into());
        assert_eq!(
            shard_for_glyph(
                "ka-deva.half",
                &deva_half,
                model::ShardingPolicy::ScriptBlock
            ),
            "deva-forms"
        );

        // 2. Hinting (BlueValues, StemSnap, gasp), UVS (cmap Format 14), and RTL/TTB + coord-key kerning.
        doc.style.as_mut().unwrap().hinting = Some(model::HintingInfo {
            blue_values: vec![-12, 0, 528, 540],
            stem_snap_h: vec![76, 84],
            stem_snap_v: vec![88, 96],
            gasp: vec![model::GaspRecord {
                max_ppem: 65535,
                behavior: vec![0, 1, 2, 3],
            }],
            ..Default::default()
        });
        doc.glyphs
            .get_mut("o")
            .unwrap()
            .variation_sequences
            .push(["U+2600".into(), "U+FE0F".into()]);

        // Add an extra glyph so both LTR and RTL kerning pairs coexist cleanly alongside TTB vkrn.
        let mut a_glyph = doc.glyphs["o"].clone();
        a_glyph.unicodes = vec!["U+0041".into()];
        doc.glyphs.insert("A".into(), a_glyph);
        let mut alef_glyph = doc.glyphs["o"].clone();
        alef_glyph.unicodes = vec!["U+0627".into()];
        alef_glyph.script = Some("arab".into());
        doc.glyphs.insert("alef-ar".into(), alef_glyph);

        doc.kerning.insert(
            "latn".into(),
            model::KerningTable {
                direction: model::KerningDirection::Ltr,
                groups_first: BTreeMap::from([("round".into(), vec!["o".into()])]),
                groups_second: BTreeMap::from([("A".into(), vec!["A".into()])]),
                pairs: vec![model::KerningPair(
                    "@round".into(),
                    "@A".into(),
                    BTreeMap::from([("@regular".into(), -20.0), ("@bold".into(), -30.0)]),
                )],
            },
        );
        doc.kerning.insert(
            "rtl".into(),
            model::KerningTable {
                direction: model::KerningDirection::Rtl,
                groups_first: BTreeMap::from([("round".into(), vec!["alef-ar".into()])]),
                groups_second: BTreeMap::new(),
                pairs: vec![model::KerningPair(
                    "@round".into(),
                    "alef-ar".into(),
                    BTreeMap::from([("wght=400,opsz=14".into(), -36.0)]),
                )],
            },
        );
        doc.kerning.insert(
            "ttb".into(),
            model::KerningTable {
                direction: model::KerningDirection::Ttb,
                groups_first: BTreeMap::from([(
                    "vert".into(),
                    vec!["o".into(), "nonexistent_glyph".into()],
                )]),
                groups_second: BTreeMap::new(),
                pairs: vec![
                    model::KerningPair(
                        "@vert".into(),
                        "o".into(),
                        BTreeMap::from([("@regular".into(), -24.0), ("@bold".into(), 0.0)]),
                    ),
                    // Missing glyph pair MUST be filtered out of features.fea.
                    model::KerningPair(
                        "missing_glyph".into(),
                        "o".into(),
                        BTreeMap::from([("@regular".into(), -12.0)]),
                    ),
                ],
            },
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        let report = export_designspace(&doc, None, tmp.path()).expect("export ds");
        let ufo = tmp.path().join(&report.sources[0].filename);
        let fontinfo = std::fs::read_to_string(ufo.join("fontinfo.plist")).expect("fontinfo");
        assert!(fontinfo.contains("postscriptBlueValues"));
        assert!(fontinfo.contains("postscriptStemSnapH"));
        assert!(fontinfo.contains("openTypeGaspRangeRecords"));

        let lib_plist = std::fs::read_to_string(ufo.join("lib.plist")).expect("lib.plist");
        assert!(lib_plist.contains("public.unicodeVariationSequences"));
        assert!(lib_plist.contains("FE0F") && lib_plist.contains("2600"));

        // Both LTR and RTL pairs + collision-free groups MUST survive together in groups.plist & kerning.plist.
        let groups_plist = std::fs::read_to_string(ufo.join("groups.plist")).expect("groups.plist");
        assert!(groups_plist.contains("public.kern1.round"));
        assert!(groups_plist.contains("public.kern1.rtl_round"));
        let kern_plist = std::fs::read_to_string(ufo.join("kerning.plist")).expect("kerning.plist");
        assert!(
            kern_plist.contains("-20") && kern_plist.contains("-36"),
            "both LTR (-20) and RTL (-36) pairs must be merged into kerning.plist:\n{kern_plist}"
        );
        assert!(
            !kern_plist.contains("-24"),
            "TTB vertical kerning must stay in features.fea, not kerning.plist:\n{kern_plist}"
        );

        // features.fea MUST NOT emit raw `feature kern` (which would wipe LTR kerning.plist),
        // and MUST filter missing glyphs from `feature vkrn` while preserving 0 on the Bold master.
        let fea = std::fs::read_to_string(ufo.join("features.fea")).expect("features.fea");
        assert!(
            !fea.contains("feature kern"),
            "RTL kerning must not emit raw feature kern block:\n{fea}"
        );
        assert!(fea.contains("feature vkrn"));
        assert!(fea.contains("<0 0 0 -24>;"));
        assert!(
            !fea.contains("nonexistent_glyph") && !fea.contains("missing_glyph"),
            "missing glyphs must be filtered from vkrn:\n{fea}"
        );
        let bold_src = report
            .sources
            .iter()
            .find(|s| {
                s.location
                    .get("wght")
                    .is_some_and(|&w| (w - 700.0).abs() < 1e-3)
                    && s.location
                        .get("opsz")
                        .is_some_and(|&o| (o - 14.0).abs() < 1e-3)
            })
            .expect("bold source");
        let bold_fea =
            std::fs::read_to_string(tmp.path().join(&bold_src.filename).join("features.fea"))
                .expect("bold features.fea");
        assert!(
            bold_fea.contains("<0 0 0 0>;"),
            "0-valued master must retain explicit <0 0 0 0> in vkrn for VF merging:\n{bold_fea}"
        );
    }

    #[test]
    fn proposals_separate_from_glyph_shards_and_roundtrip_losslessly() {
        let mut doc = sample_doc();
        doc.glyphs.get_mut("o").unwrap().proposals.insert(
            "tighten-sb".into(),
            model::Proposal {
                target: "origin".into(),
                base_sha256: "0123456789abcdef".into(),
                author: "gemini-agent".into(),
                rationale: "Optical spacing adjustment".into(),
                ops: vec![model::EditOp::SetMetrics {
                    width: Some(570.0),
                    lsb_delta: 0.0,
                    rsb_delta: 0.0,
                }],
                sample: None,
                origin: None,
            },
        );
        doc.glyphs.get_mut("o").unwrap().opentype_category = Some("base".into());
        doc.features = Some(model::FeaturesDocument {
            main_fea: Some("include(features/ccmp.fea);\n".into()),
            recipes: vec![],
            generated: BTreeMap::new(),
            includes: BTreeMap::from([(
                "features/ccmp.fea".into(),
                "feature ccmp { } ccmp;\n".into(),
            )]),
        });

        let tmp = tempfile::tempdir().expect("tempdir");
        let dir_path = tmp.path().join("prop.lilufo");
        save_dir(&doc, &dir_path).expect("save_dir");

        // Production glyph shard MUST stay pure (zero embedded proposals)!
        let shard_text =
            std::fs::read_to_string(dir_path.join("glyphs/latn-ascii.json")).expect("shard");
        assert!(
            !shard_text.contains("tighten-sb"),
            "proposals must not pollute glyphs/<shard>.json:\n{shard_text}"
        );
        assert!(dir_path.join("proposals/o--tighten-sb.json").is_file());
        assert!(
            dir_path
                .join("features/includes/features/ccmp.fea")
                .is_file()
        );

        // Directory -> Document -> JSONL -> Document round-trip preserves proposals + includes!
        let from_dir = load_dir(&dir_path).expect("load_dir");
        assert_eq!(from_dir, doc);
        let jsonl_path = tmp.path().join("prop.lilufo.jsonl");
        save_jsonl(&from_dir, &jsonl_path).expect("save_jsonl");
        let from_jsonl = load_jsonl(&jsonl_path).expect("load_jsonl");
        assert_eq!(from_jsonl, doc);

        // Export verifies `public.openTypeCategories` + materialized `features/ccmp.fea`.
        let ds_dir = tmp.path().join("ds");
        let rep = export_designspace(&doc, None, &ds_dir).expect("export_designspace");
        assert!(ds_dir.join("features/ccmp.fea").is_file());
        let lib_plist =
            std::fs::read_to_string(ds_dir.join(&rep.sources[0].filename).join("lib.plist"))
                .expect("lib.plist");
        assert!(lib_plist.contains("public.openTypeCategories"));
    }

    #[test]
    fn independent_review_regression_suite_c1_through_m2() {
        // C3: Diagonal full-master reproduction `(0,0)=500, (0.5,0.5)=500, (1,1)=900` -> `500.0` at `(0.5,0.5)`.
        let mut doc = sample_doc();
        {
            let g = doc.glyphs.get_mut("o").unwrap();
            g.origin.width = 500.0;
            g.samples = vec![
                Sample {
                    id: "half".into(),
                    at: LocationSpec::Coords(BTreeMap::from([
                        ("wght".into(), 550.0),
                        ("opsz".into(), 43.0),
                    ])),
                    sha256: None,
                    interpolation: model::SampleInterpolation::LinearPeak,
                    support: BTreeMap::new(),
                    width: Some(500.0),
                    v_advance: None,
                    anchors: BTreeMap::new(),
                    components: BTreeMap::new(),
                    contours: BTreeMap::new(),
                    strokes: BTreeMap::new(),
                    mark_color: None,
                    deltas: None,
                    extensions: BTreeMap::new(),
                },
                Sample {
                    id: "full".into(),
                    at: LocationSpec::Coords(BTreeMap::from([
                        ("wght".into(), 700.0),
                        ("opsz".into(), 72.0),
                    ])),
                    sha256: None,
                    interpolation: model::SampleInterpolation::LinearPeak,
                    support: BTreeMap::new(),
                    width: Some(900.0),
                    v_advance: None,
                    anchors: BTreeMap::new(),
                    components: BTreeMap::new(),
                    contours: BTreeMap::new(),
                    strokes: BTreeMap::new(),
                    mark_color: None,
                    deltas: None,
                    extensions: BTreeMap::new(),
                },
            ];
            g.trajectories.clear();
        }
        let diag = evaluate_glyph(
            &doc,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 43.0)]),
        )
        .expect("eval diagonal");
        assert!(
            (diag.width - 500.0).abs() < 1e-6,
            "C3 failed: expected 500.0 at diagonal midpoint, got {}",
            diag.width
        );

        // H1: Single-pass avar2 coupling with matching variant must NOT apply twice (`560`, not `620`).
        {
            let axes = doc.axes.as_mut().unwrap();
            axes.avar2 = vec![model::Avar2Rule {
                when: BTreeMap::from([("opsz".into(), [14.0, 72.0, 72.0])]),
                set: BTreeMap::from([("wght".into(), 60.0)]),
            }];
            let g = doc.glyphs.get_mut("o").unwrap();
            g.samples = vec![Sample {
                id: "heavy".into(),
                at: LocationSpec::Coords(BTreeMap::from([("wght".into(), 700.0)])),
                sha256: None,
                interpolation: model::SampleInterpolation::LinearPeak,
                support: BTreeMap::new(),
                width: Some(800.0),
                v_advance: None,
                anchors: BTreeMap::new(),
                components: BTreeMap::new(),
                contours: BTreeMap::new(),
                strokes: BTreeMap::new(),
                mark_color: None,
                deltas: None,
                extensions: BTreeMap::new(),
            }];
            g.variants = vec![model::Variant {
                id: "equal".into(),
                when: BTreeMap::from([("opsz".into(), [43.0, 72.0])]),
                origin: g.origin.clone(),
                samples: g.samples.clone(),
                trajectories: vec![],
            }];
        }
        let coupled = evaluate_glyph(&doc, None, "o", &BTreeMap::from([("opsz".into(), 72.0)]))
            .expect("eval coupled");
        assert!(
            (coupled.width - 560.0).abs() < 1e-6,
            "H1 failed: expected 560.0 (single-pass avar2), got {}",
            coupled.width
        );

        // H6: Node ID `"Z"` is rejected by BOTH validator and evaluator.
        let mut z_doc = sample_doc();
        z_doc.glyphs.get_mut("o").unwrap().origin.contours[0].segments = vec![
            Segment::Move {
                id: "Z".into(),
                to: [11.0, 22.0],
                attrs: None,
            },
            Segment::Line {
                id: "p".into(),
                to: [110.0, 120.0],
                attrs: None,
            },
            Segment::CloseCubic {
                c1: [70.0, 80.0],
                c2: [90.0, 100.0],
            },
        ];
        z_doc.glyphs.get_mut("o").unwrap().samples.clear();
        z_doc.glyphs.get_mut("o").unwrap().trajectories.clear();
        let z_report = validate(&z_doc);
        assert!(
            z_report
                .diagnostics
                .iter()
                .any(|d| d.code == "reserved_node_id"),
            "H6 failed: expected reserved_node_id diagnostic"
        );
        assert!(evaluate_glyph(&z_doc, None, "o", &BTreeMap::new()).is_err());

        // C1: Explicit zero kerning exception survives `evaluate_kerning`.
        let kern_tbl = model::KerningTable {
            direction: model::KerningDirection::Ltr,
            groups_first: BTreeMap::from([("A".into(), vec!["A".into(), "Aacute".into()])]),
            groups_second: BTreeMap::from([("V".into(), vec!["V".into()])]),
            pairs: vec![
                model::KerningPair(
                    "@A".into(),
                    "@V".into(),
                    BTreeMap::from([("@regular".into(), -50.0), ("@bold".into(), 0.0)]),
                ),
                model::KerningPair(
                    "Aacute".into(),
                    "V".into(),
                    BTreeMap::from([("@regular".into(), 0.0), ("@bold".into(), -20.0)]),
                ),
            ],
        };
        let eval_reg =
            evaluate::evaluate_kerning(doc.axes.as_ref(), &kern_tbl, &BTreeMap::new()).unwrap();
        assert_eq!(
            eval_reg.get(&("Aacute".into(), "V".into())).copied(),
            Some(0.0),
            "C1 failed: explicit zero glyph exception must be retained"
        );
        let eval_bold = evaluate::evaluate_kerning(
            doc.axes.as_ref(),
            &kern_tbl,
            &BTreeMap::from([("wght".into(), 700.0)]),
        )
        .unwrap();
        assert!(
            !eval_bold.contains_key(&("@A".into(), "@V".into())),
            "C1 failed: class pair with 0 at bold should evaluate to 0"
        );

        // H8: Atomic `apply_ops` leaves doc untouched if op #2 fails; stale shards removed on overwrite;
        // M2: Opaque extensions preserve exact floats (`0.12345678`) through canonical formatting!
        let mut atomic_doc = sample_doc();
        stamp_hashes(&mut atomic_doc).unwrap();
        let base_hash = atomic_doc.glyphs["o"].origin.sha256.clone().unwrap();
        let orig_width = atomic_doc.glyphs["o"].origin.width;
        atomic_doc.glyphs.get_mut("o").unwrap().status = GlyphStatus::Draft;
        let bad_batch = model::EditBatch {
            style: None,
            glyph: "o".into(),
            target: "origin".into(),
            base_sha256: base_hash,
            ops: vec![
                model::EditOp::SetMetrics {
                    lsb_delta: 0.0,
                    rsb_delta: 0.0,
                    width: Some(999.0),
                },
                model::EditOp::MoveNode {
                    contour: "nonexistent".into(),
                    node: "x".into(),
                    dx: 10.0,
                    dy: 0.0,
                    carry_handles: true,
                },
            ],
        };
        assert!(apply_ops(&mut atomic_doc, &bad_batch, &ApplyOptions::default()).is_err());
        assert_eq!(
            atomic_doc.glyphs["o"].origin.width, orig_width,
            "H8 failed: failed EditBatch must not partially mutate glyph"
        );

        atomic_doc.font.extensions.insert(
            "org.example.exact".into(),
            serde_json::json!({"prec": 0.12345678}),
        );
        let canon = to_canonical_json(&atomic_doc).unwrap();
        assert!(
            canon.contains("0.12345678"),
            "M2 failed: opaque extension float must not be truncated by fmt"
        );

        // H8 stale shard cleanup on second `save_dir` after removing a glyph.
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("clean.lilufo");
        let mut sdoc = sample_doc();
        let mut extra = sdoc.glyphs["o"].clone();
        extra.unicodes = vec!["U+0391".into()]; // grek.json
        sdoc.glyphs.insert("Alpha".into(), extra);
        save_dir(&sdoc, &pkg).unwrap();
        assert!(pkg.join("glyphs/grek.json").is_file());
        sdoc.glyphs.remove("Alpha");
        save_dir(&sdoc, &pkg).unwrap();
        assert!(
            !pkg.join("glyphs/grek.json").exists(),
            "H8 failed: stale shard grek.json must be removed on overwrite"
        );

        // H7: STAT `<labels>` + `rvrn` (`processing="first"`) + interpolated `metric_samples`.
        let mut stat_doc = sample_doc();
        stat_doc.font.stat = Some(model::StatTable {
            elidable_fallback_name: Some("Regular".into()),
            design_axes: vec![model::StatDesignAxis {
                tag: "wght".into(),
                name: "Weight".into(),
                ordering: 0,
            }],
            axis_values: vec![model::StatAxisValue {
                axis: Some("wght".into()),
                name: "Regular".into(),
                value: Some(400.0),
                range_min: None,
                range_max: None,
                linked_value: Some(700.0),
                location: BTreeMap::new(),
                elidable: true,
                older_sibling: false,
            }],
        });
        let g = stat_doc.glyphs.get_mut("o").unwrap();
        g.variants = vec![model::Variant {
            id: "alt".into(),
            when: BTreeMap::from([("wght".into(), [600.0, 700.0])]),
            origin: g.origin.clone(),
            samples: vec![],
            trajectories: vec![],
        }];
        let ds_out = tmp.path().join("stat-ds");
        let rep = export_designspace(&stat_doc, None, &ds_out).unwrap();
        let ds_xml = std::fs::read_to_string(&rep.designspace_path).unwrap();
        assert!(ds_xml.contains("<labels>") && ds_xml.contains("linkeduservalue=\"700\""));
        assert!(ds_xml.contains("<rules processing=\"first\">"));
    }

    #[test]
    fn compile_policy_defaults_ufo2ft_filters_os2_selection_and_instance_family_name() {
        // 1. CompilePolicy default varc_mode is "flatten", while "native" remains valid.
        let default_policy: model::CompilePolicy = serde_json::from_str("{}").expect("default");
        assert_eq!(default_policy.varc_mode, model::VarcMode::Flatten);
        let native_policy: model::CompilePolicy =
            serde_json::from_str(r#"{"varc_mode": "native"}"#).expect("native");
        assert_eq!(native_policy.varc_mode, model::VarcMode::Native);

        // 2. ufo2ft_filters, feature_writers, os2_selection, and NamedInstance.family_name export cleanly.
        let mut doc = sample_doc();
        doc.font.compile_policy = Some(model::CompilePolicy {
            varc_mode: model::VarcMode::default(),
            ufo2ft_filters: vec![
                serde_json::json!({
                    "name": "propagateAnchors",
                    "pre": true,
                    "kwargs": {"depth": 2, "ratio": 0.5, "note": "A & B <test>"}
                }),
                serde_json::json!({
                    "name": "eraseOpenCorners",
                    "namespace": "glyphsLib.filters"
                }),
            ],
            feature_writers: vec![serde_json::json!({
                "module": "ufo2ft.featureWriters.kernFeatureWriter",
                "class": "KernFeatureWriter",
                "options": {"quantization": 1}
            })],
            ..Default::default()
        });
        doc.style.as_mut().unwrap().os2_selection = vec![7, 8, 9];
        doc.axes.as_mut().unwrap().instances = vec![
            model::NamedInstance {
                name: "Regular".into(),
                family_name: None,
                at: LocationSpec::Bookmark("@regular".into()),
                glyph_swaps: BTreeMap::new(),
            },
            model::NamedInstance {
                name: "Regular".into(),
                family_name: Some("Test Grotesk UI".into()),
                at: LocationSpec::Bookmark("@regular".into()),
                glyph_swaps: BTreeMap::new(),
            },
        ];

        // Canonical JSON round-trip preserves all new fields.
        let canon = to_canonical_json(&doc).expect("canonical json");
        let reparsed: Document = serde_json::from_str(&canon).expect("reparse");
        assert_eq!(reparsed, doc);

        let tmp = tempfile::tempdir().expect("tempdir");
        let rep = export_designspace(&doc, None, tmp.path()).expect("export");
        let ufo = tmp.path().join(&rep.sources[0].filename);

        let lib_plist = std::fs::read_to_string(ufo.join("lib.plist")).expect("lib.plist");
        assert!(lib_plist.contains("<key>com.github.googlei18n.ufo2ft.filters</key>"));
        assert!(lib_plist.contains("<string>propagateAnchors</string>"));
        assert!(lib_plist.contains("<true/>"));
        assert!(lib_plist.contains("<integer>2</integer>"));
        assert!(lib_plist.contains("<real>0.5</real>"));
        assert!(lib_plist.contains("A &amp; B &lt;test&gt;"));
        assert!(lib_plist.contains("<key>com.github.googlei18n.ufo2ft.featureWriters</key>"));
        assert!(lib_plist.contains("<string>KernFeatureWriter</string>"));

        let fontinfo = std::fs::read_to_string(ufo.join("fontinfo.plist")).expect("fontinfo.plist");
        assert!(
            fontinfo.contains("<key>openTypeOS2Selection</key>")
                && fontinfo.contains("<integer>7</integer>")
                && fontinfo.contains("<integer>8</integer>")
                && fontinfo.contains("<integer>9</integer>"),
            "expected bits 7, 8, 9 in openTypeOS2Selection:\n{fontinfo}"
        );

        let ds_xml = std::fs::read_to_string(&rep.designspace_path).expect("ds xml");
        assert!(
            ds_xml.contains("familyname=\"Test Grotesk\" stylename=\"Regular\"")
                && ds_xml.contains("familyname=\"Test Grotesk UI\" stylename=\"Regular\"")
                && ds_xml.contains("filename=\"instance_ufos/Test_Grotesk-Regular.ufo\"")
                && ds_xml.contains("filename=\"instance_ufos/Test_Grotesk_UI-Regular.ufo\""),
            "expected distinct multi-family instance entries:\n{ds_xml}"
        );
    }

    #[test]
    fn export_designspace_masters_only_skips_hoi_c5_and_uses_clean_labels() {
        let mut doc = sample_doc();
        // Add an intermediate full sample at wght=550 inside the 400..700 HOI trajectory span
        // so we can prove `!bake_hoi` evaluates WITHOUT applying HOI trajectories!
        let mut mid_sample = doc.glyphs["o"].samples[0].clone();
        mid_sample.id = "medium".into();
        mid_sample.at = LocationSpec::Coords(BTreeMap::from([
            ("wght".into(), 550.0),
            ("opsz".into(), 14.0),
        ]));
        // Set linear midpoint for outer.right = [556, 264] (HOI bends y to ~276).
        if let Some(pts) = mid_sample
            .contours
            .get_mut("outer")
            .and_then(|r| r.get_mut("right"))
        {
            pts[2] = [556.0, 264.0];
        }
        doc.glyphs.get_mut("o").unwrap().samples.push(mid_sample);

        // Verify evaluate_glyph_with_options(..., false) skips HOI while true applies it.
        let loc_mid = BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]);
        let without_hoi =
            evaluate_glyph_with_options(&doc, None, "o", &loc_mid, false).expect("no hoi");
        let with_hoi =
            evaluate_glyph_with_options(&doc, None, "o", &loc_mid, true).expect("with hoi");
        assert!((without_hoi.contours[0].nodes["right"][1] - 264.0).abs() < 1e-6);
        assert!(with_hoi.contours[0].nodes["right"][1] > 274.0);

        // Rename default bookmark to snake_case `thin_display` to verify title-casing + clean labels.
        {
            let axes = doc.axes.as_mut().unwrap();
            let reg = axes.bookmarks.remove("regular").unwrap();
            axes.bookmarks.insert("thin_display".into(), reg);
        }
        doc.glyphs.get_mut("o").unwrap().origin.at = LocationSpec::Bookmark("@thin_display".into());
        doc.glyphs.get_mut("o").unwrap().trajectories[0].span[0] =
            LocationSpec::Bookmark("@thin_display".into());

        let tmp = tempfile::tempdir().expect("tempdir");
        let rep = export_designspace_masters_only(&doc, None, tmp.path()).expect("masters only");
        assert_eq!(rep.hoi_peak_count, 0);

        // No synthetic C5 `_edge*` or `_proj_*` masters and no `HOI_*` masters.
        for src in &rep.sources {
            assert!(
                !src.filename.contains("_edge")
                    && !src.filename.contains("_proj_")
                    && !src.filename.contains("HOI_"),
                "masters_only must not emit synthetic C5/HOI masters: {:?}",
                rep.sources
            );
        }
        // Default master uses title-cased bookmark "Thin Display" (NOT "Upright"), and unique names omit `_idx`.
        let ds_xml = std::fs::read_to_string(&rep.designspace_path).expect("ds xml");
        assert!(
            ds_xml.contains("stylename=\"Thin Display\"")
                && !ds_xml.contains("stylename=\"Upright\""),
            "expected title-cased default bookmark label Thin Display:\n{ds_xml}"
        );
        assert!(
            ds_xml.contains("stylename=\"Bold\"")
                && !ds_xml.contains("Bold_1")
                && ds_xml.contains("stylename=\"medium\""),
            "expected clean unique master labels without _idx suffix:\n{ds_xml}"
        );

        // Verify medium master UFO at wght=550 evaluated WITHOUT HOI bending (y == 264, not 276).
        let med_src = rep
            .sources
            .iter()
            .find(|s| {
                s.location
                    .get("wght")
                    .is_some_and(|&w| (w - 550.0).abs() < 1e-3)
            })
            .expect("medium source");
        let med_glif =
            std::fs::read_to_string(tmp.path().join(&med_src.filename).join("glyphs/o.glif"))
                .expect("read medium glif");
        assert!(
            med_glif.contains("y=\"264\" type=\"curve\" smooth=\"yes\" identifier=\"outer.right\""),
            "masters_only must evaluate without HOI bending:\n{med_glif}"
        );
    }

    #[test]
    fn sparse_designspace_layer_export_contains_only_sampled_glyphs_and_no_kerning() {
        let mut doc = sample_doc();
        {
            let axes = doc.axes.as_mut().unwrap();
            axes.axes.truncate(1); // single wght axis [400..700]
            axes.axes[0].max = 900.0;
            axes.bookmarks.clear();
            axes.bookmarks.insert(
                "regular".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 400.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
            axes.bookmarks.insert(
                "black".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 900.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
            axes.bookmarks.insert(
                "layer_160".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 700.0)]),
                    coverage: BookmarkCoverage::Sparse,
                },
            );
        }
        // Base glyph `o` only has @regular and @black (no sparse sample).
        let base_o = doc.glyphs.get_mut("o").unwrap();
        base_o.trajectories.clear();
        base_o.samples.truncate(1);
        base_o.samples[0].id = "black".into();
        base_o.samples[0].at = LocationSpec::Bookmark("@black".into());

        // Sparse Hebrew glyph `tav-hb` has @regular, @black, AND sparse @layer_160.
        let mut tav = doc.glyphs["o"].clone();
        tav.unicodes = vec!["U+05EA".into()];
        tav.script = Some("hebr".into());
        let mut sparse_s = tav.samples[0].clone();
        sparse_s.id = "layer_160".into();
        sparse_s.at = LocationSpec::Bookmark("@layer_160".into());
        sparse_s.width = Some(620.0);
        tav.samples.push(sparse_s);
        doc.glyphs.insert("tav-hb".into(), tav);

        doc.kerning.insert(
            "latn".into(),
            model::KerningTable {
                direction: model::KerningDirection::Ltr,
                groups_first: BTreeMap::new(),
                groups_second: BTreeMap::new(),
                pairs: vec![model::KerningPair(
                    "o".into(),
                    "o".into(),
                    BTreeMap::from([("@regular".into(), -20.0), ("@black".into(), -40.0)]),
                )],
            },
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        let rep = export_designspace(&doc, None, tmp.path()).expect("export sparse");
        let sparse_src = rep
            .sources
            .iter()
            .find(|s| {
                s.location
                    .get("wght")
                    .is_some_and(|&w| (w - 700.0).abs() < 1e-3)
            })
            .expect("sparse layer source");
        let sparse_ufo = tmp.path().join(&sparse_src.filename);

        assert!(!sparse_ufo.join("kerning.plist").exists());
        assert!(!sparse_ufo.join("groups.plist").exists());
        assert!(!sparse_ufo.join("lib.plist").exists());
        assert!(!sparse_ufo.join("features.fea").exists());

        let contents =
            std::fs::read_to_string(sparse_ufo.join("glyphs/contents.plist")).expect("contents");
        assert!(
            contents.contains("<key>tav-hb</key>") && !contents.contains("<key>o</key>"),
            "sparse UFO must contain ONLY glyphs sampled at that location:\n{contents}"
        );
        let sparse_fi =
            std::fs::read_to_string(sparse_ufo.join("fontinfo.plist")).expect("sparse fontinfo");
        assert!(
            !sparse_fi.contains("openTypeOS2") && !sparse_fi.contains("<key>ascender</key>"),
            "sparse UFO fontinfo must be minimal:\n{sparse_fi}"
        );

        let ds_xml = std::fs::read_to_string(&rep.designspace_path).expect("ds xml");
        // Only default source gets copyLib/copyInfo/copyFeatures; sparse source omits them.
        assert_eq!(ds_xml.matches("<lib copy=\"1\"/>").count(), 1);
        assert_eq!(ds_xml.matches("<info copy=\"1\"/>").count(), 1);
        assert_eq!(ds_xml.matches("<features copy=\"1\"/>").count(), 1);
    }

    #[test]
    fn avar2_fences_quadratic_two_axis_and_pass_through_error_bound() {
        // 1. axes.avar2 [min, peak, max] fence emits boundary zero-mappings at min and max.
        let mut fence_doc = sample_doc();
        fence_doc.glyphs.get_mut("o").unwrap().trajectories.clear();
        fence_doc.axes.as_mut().unwrap().avar2 = vec![model::Avar2Rule {
            when: BTreeMap::from([("opsz".into(), [24.0, 48.0, 60.0])]),
            set: BTreeMap::from([("wght".into(), 60.0)]),
        }];
        let tmp = tempfile::tempdir().expect("tempdir");
        let rep = export_designspace(&fence_doc, None, &tmp.path().join("fence")).expect("fence");
        let ds_xml = std::fs::read_to_string(&rep.designspace_path).expect("fence ds");
        assert!(
            ds_xml.contains("<dimension name=\"Optical Size\" xvalue=\"24\"/>")
                && ds_xml.contains("<dimension name=\"Optical Size\" xvalue=\"48\"/>")
                && ds_xml.contains("<dimension name=\"Optical Size\" xvalue=\"60\"/>")
                && ds_xml.contains("<dimension name=\"Weight\" xvalue=\"460\"/>")
                && ds_xml.contains("<dimension name=\"Weight\" xvalue=\"400\"/>"),
            "expected [min, peak, max] boundary zero-mappings in avar2 <mappings>:\n{ds_xml}"
        );

        // 2. Quadratic-only span in avar2_polynomial allocates ONLY 2 hidden axes (H001, H002).
        let mut quad_doc = sample_doc();
        quad_doc.glyphs.get_mut("o").unwrap().samples.truncate(1);
        quad_doc.glyphs.get_mut("o").unwrap().trajectories = vec![Trajectory {
            id: "quad_bowl".into(),
            axis: "wght".into(),
            span: [
                LocationSpec::Bookmark("@regular".into()),
                LocationSpec::Bookmark("@bold".into()),
            ],
            support: BTreeMap::new(),
            targets: vec![],
            frame: TrajectoryFrame::Chord,
            handle_policy: HandlePolicy::FollowNode,
            curve: TrajectoryCurve::QuadraticBezier {
                controls: BTreeMap::from([("outer.right".into(), [0.5, 24.0])]),
            },
            timing: TrajectoryTiming::Linear,
            join_lower: None,
            join_upper: None,
            suspended: None,
        }];
        let qrep = export_designspace_with_mode(
            &quad_doc,
            None,
            &tmp.path().join("quad"),
            model::HoiCompileMode::Avar2Polynomial,
        )
        .expect("quad avar2");
        assert_eq!(qrep.avar2_axis_count, 2);
        assert_eq!(qrep.hoi_peak_count, 2);
        let qds = std::fs::read_to_string(&qrep.designspace_path).expect("quad ds");
        assert!(qds.contains("tag=\"H001\"") && qds.contains("tag=\"H002\""));
        assert!(
            !qds.contains("tag=\"H003\""),
            "quadratic-only span must not allocate dead 3rd hidden axis H003:\n{qds}"
        );

        // 3. hoi_pass_through computes adaptive segment count from hoi_max_error_units (not hardcoded 4).
        let mut pt_doc = sample_doc();
        {
            let g = pt_doc.glyphs.get_mut("o").unwrap();
            g.trajectories.clear();
            g.samples.truncate(1);
            let mut mid = g.samples[0].clone();
            mid.id = "mid_pt".into();
            mid.at = LocationSpec::Coords(BTreeMap::from([
                ("wght".into(), 550.0),
                ("opsz".into(), 14.0),
            ]));
            mid.interpolation = model::SampleInterpolation::HoiPassThrough;
            if let Some(pts) = mid
                .contours
                .get_mut("outer")
                .and_then(|r| r.get_mut("right"))
            {
                pts[2] = [556.0, 384.0]; // +120u vertical arch creating large Catmull-Rom curvature!
            }
            g.samples.insert(0, mid);
        }
        pt_doc.font.compile_policy = Some(model::CompilePolicy {
            hoi_max_error_units: Some(0.25),
            ..Default::default()
        });
        let tight = export_designspace(&pt_doc, None, &tmp.path().join("pt_tight")).expect("tight");
        pt_doc
            .font
            .compile_policy
            .as_mut()
            .unwrap()
            .hoi_max_error_units = Some(4.0);
        let loose = export_designspace(&pt_doc, None, &tmp.path().join("pt_loose")).expect("loose");
        assert!(
            tight.hoi_peak_count > loose.hoi_peak_count && tight.hoi_peak_count > 12,
            "tight hoi_max_error_units should emit more pass-through peaks than loose/hardcoded-4: tight={}, loose={}",
            tight.hoi_peak_count,
            loose.hoi_peak_count
        );
    }

    /// Build a minimal valid SFNT binary with `STAT` + `name` using configurable `STAT` name IDs
    /// so we can test `STAT` semantic digest invariance under dynamic `nameID >= 256` renumbering.
    fn build_minimal_stat_ttf(axis_name_id: u16, value_name_id: u16) -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000u16.to_be_bytes()); // unitsPerEm

        let mut hhea = vec![0u8; 36];
        hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes()); // numberOfHMetrics

        let mut maxp = vec![0u8; 6];
        maxp[0..4].copy_from_slice(&0x0000_5000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&1u16.to_be_bytes());

        let mut os2 = vec![0u8; 96];
        os2[0..2].copy_from_slice(&4u16.to_be_bytes()); // version 4
        os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
        os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
        os2[62..64].copy_from_slice(&0x00C0u16.to_be_bytes()); // REGULAR | USE_TYPO_METRICS
        os2[68..70].copy_from_slice(&800i16.to_be_bytes()); // sTypoAscender
        os2[70..72].copy_from_slice(&(-200i16).to_be_bytes()); // sTypoDescender
        os2[74..76].copy_from_slice(&800u16.to_be_bytes()); // usWinAscent
        os2[76..78].copy_from_slice(&200u16.to_be_bytes()); // usWinDescent

        let mut hmtx = vec![0u8; 4];
        hmtx[0..2].copy_from_slice(&500u16.to_be_bytes());

        // Minimal cmap format 4 with sentinel 0xFFFF segment.
        let mut cmap = Vec::new();
        cmap.extend_from_slice(&0u16.to_be_bytes()); // version
        cmap.extend_from_slice(&1u16.to_be_bytes()); // numTables
        cmap.extend_from_slice(&3u16.to_be_bytes()); // platformID=3
        cmap.extend_from_slice(&1u16.to_be_bytes()); // encodingID=1
        cmap.extend_from_slice(&12u32.to_be_bytes()); // offset
        cmap.extend_from_slice(&4u16.to_be_bytes()); // format=4
        cmap.extend_from_slice(&24u16.to_be_bytes()); // length
        cmap.extend_from_slice(&0u16.to_be_bytes()); // language
        cmap.extend_from_slice(&2u16.to_be_bytes()); // segCountX2=2 (1 seg)
        cmap.extend_from_slice(&2u16.to_be_bytes()); // searchRange
        cmap.extend_from_slice(&0u16.to_be_bytes()); // entrySelector
        cmap.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // endCode
        cmap.extend_from_slice(&0u16.to_be_bytes()); // reservedPad
        cmap.extend_from_slice(&0xFFFFu16.to_be_bytes()); // startCode
        cmap.extend_from_slice(&1i16.to_be_bytes()); // idDelta
        cmap.extend_from_slice(&0u16.to_be_bytes()); // idRangeOffset

        // Build `name` table with Windows Unicode English UTF-16BE records for axis_name_id & value_name_id.
        let mut name_records: Vec<(u16, Vec<u8>)> = vec![
            (
                axis_name_id,
                "Weight".encode_utf16().flat_map(u16::to_be_bytes).collect(),
            ),
            (
                value_name_id,
                "Regular"
                    .encode_utf16()
                    .flat_map(u16::to_be_bytes)
                    .collect(),
            ),
        ];
        name_records.sort_by_key(|(id, _)| *id);
        let storage_offset = (6 + name_records.len() * 12) as u16;
        let mut name_tbl = Vec::new();
        name_tbl.extend_from_slice(&0u16.to_be_bytes()); // version
        name_tbl.extend_from_slice(&(name_records.len() as u16).to_be_bytes());
        name_tbl.extend_from_slice(&storage_offset.to_be_bytes());
        let mut str_blob = Vec::new();
        for (nid, bytes) in &name_records {
            name_tbl.extend_from_slice(&3u16.to_be_bytes()); // platformID=Windows
            name_tbl.extend_from_slice(&1u16.to_be_bytes()); // encodingID=Unicode BMP
            name_tbl.extend_from_slice(&0x0409u16.to_be_bytes()); // languageID=en-US
            name_tbl.extend_from_slice(&nid.to_be_bytes());
            name_tbl.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
            name_tbl.extend_from_slice(&(str_blob.len() as u16).to_be_bytes());
            str_blob.extend_from_slice(bytes);
        }
        name_tbl.extend_from_slice(&str_blob);

        // Build `STAT` v1.1 table: 1 design axis (`wght`), 1 Format 1 axis value (`400.0`).
        let mut stat = Vec::new();
        stat.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
        stat.extend_from_slice(&1u16.to_be_bytes()); // minorVersion
        stat.extend_from_slice(&8u16.to_be_bytes()); // designAxisSize
        stat.extend_from_slice(&1u16.to_be_bytes()); // designAxisCount
        stat.extend_from_slice(&20u32.to_be_bytes()); // designAxesOffset
        stat.extend_from_slice(&1u16.to_be_bytes()); // axisValueCount
        stat.extend_from_slice(&28u32.to_be_bytes()); // offsetToAxisValueOffsets
        stat.extend_from_slice(&value_name_id.to_be_bytes()); // elidableFallbackNameID
        // DesignAxisRecord at offset 20 (8 bytes)
        stat.extend_from_slice(b"wght");
        stat.extend_from_slice(&axis_name_id.to_be_bytes());
        stat.extend_from_slice(&0u16.to_be_bytes());
        // AxisValueOffsets at offset 28 (2 bytes -> offset 2 to AxisValueFormat1)
        stat.extend_from_slice(&2u16.to_be_bytes());
        // AxisValueFormat1 at offset 30 (12 bytes)
        stat.extend_from_slice(&1u16.to_be_bytes()); // format 1
        stat.extend_from_slice(&0u16.to_be_bytes()); // axisIndex
        stat.extend_from_slice(&2u16.to_be_bytes()); // flags = ELIDABLE
        stat.extend_from_slice(&value_name_id.to_be_bytes());
        stat.extend_from_slice(&(400i32 << 16).to_be_bytes()); // Fixed 400.0

        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"OS/2", os2),
            (b"STAT", stat),
            (b"cmap", cmap),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"maxp", maxp),
            (b"name", name_tbl),
        ];
        tables.sort_by_key(|(tag, _)| *tag);

        let num_tables = tables.len() as u16;
        let mut out = Vec::new();
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&num_tables.to_be_bytes());
        out.extend_from_slice(&128u16.to_be_bytes());
        out.extend_from_slice(&3u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());

        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in &tables {
            out.extend_from_slice(*tag);
            out.extend_from_slice(&0u32.to_be_bytes()); // checksum
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in &tables {
            out.extend_from_slice(data);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        out
    }

    #[test]
    fn verify_stat_name_resolution_and_strict_bookmark_resolution() {
        let ttf_256 = build_minimal_stat_ttf(256, 257);
        let ttf_310 = build_minimal_stat_ttf(310, 311);

        let baseline =
            capture_production_baseline(&ttf_256, "2026-12-20", &[], &[]).expect("capture 256");
        assert!(baseline.stat_digest.is_some());

        // Dynamic STAT nameID renumbering (256/257 -> 310/311) MUST NOT cause a false mismatch!
        let report =
            verify_binary_against_baseline(&ttf_310, &baseline, None, &VerifyOptions::default())
                .expect("verify 310");
        assert!(
            report.ok,
            "renumbered STAT nameIDs with identical strings must match: {:?}",
            report.mismatches
        );

        // Unresolvable `@bookmark` in `baseline.advances` MUST return Err (never silently fall back to @default!).
        let mut bm_baseline = baseline.clone();
        bm_baseline
            .advances
            .insert("@bold".into(), BTreeMap::from([("gid0".into(), 500)]));
        let err_no_source =
            verify_binary_against_baseline(&ttf_256, &bm_baseline, None, &VerifyOptions::default());
        assert!(
            err_no_source.is_err(),
            "missing --source axes document for @bold must error, not fall back to @default"
        );

        let doc = sample_doc();
        let mut unknown_bm = baseline;
        unknown_bm.advances.insert(
            "@does_not_exist".into(),
            BTreeMap::from([("gid0".into(), 500)]),
        );
        let err_unknown = verify_binary_against_baseline(
            &ttf_256,
            &unknown_bm,
            doc.axes.as_ref(),
            &VerifyOptions::default(),
        );
        assert!(
            err_unknown.is_err(),
            "unknown @bookmark must return an explicit error"
        );
    }

    #[test]
    fn global_script_sharding_and_unencoded_suffix_inference() {
        let doc = sample_doc();
        let mut g = doc.glyphs["o"].clone();
        g.script = None;

        let encoded_cases = [
            ("U+0531", "armn"), // Armenian
            ("U+0870", "arab"), // Arabic Extended-B
            ("U+0985", "beng"), // Bengali
            ("U+0A05", "guru"), // Gurmukhi
            ("U+0A85", "gujr"), // Gujarati
            ("U+0B05", "orya"), // Oriya
            ("U+0B85", "taml"), // Tamil
            ("U+0C05", "telu"), // Telugu
            ("U+0C85", "knda"), // Kannada
            ("U+0D05", "mlym"), // Malayalam
            ("U+0D85", "sinh"), // Sinhala
            ("U+0E81", "laoo"), // Lao
            ("U+0F40", "tibt"), // Tibetan
            ("U+1000", "mymr"), // Myanmar
            ("U+10D0", "geor"), // Georgian
            ("U+1200", "ethi"), // Ethiopic
            ("U+1780", "khmr"), // Khmer
            ("U+1CD0", "deva"), // Vedic Extensions
            ("U+A8E0", "deva"), // Devanagari Extended
        ];
        for (cp, expected) in encoded_cases {
            g.unicodes = vec![cp.into()];
            assert_eq!(
                shard_for_glyph("test", &g, model::ShardingPolicy::ScriptBlock),
                expected,
                "codepoint {cp} should route to shard {expected}"
            );
        }

        // Unencoded glyph-name suffix/prefix inference when `glyph.script` is None.
        g.unicodes.clear();
        let unencoded_cases = [
            ("ka-deva.half", "deva-forms"),
            ("dvII", "deva"),
            ("dvK_Ra", "deva-ligas"),
            ("dvKa.half", "deva-forms"),
            ("beh-ar.init", "arab-forms"),
            ("tav-hb.alt", "hebr-alts"),
            ("ka-beng.half", "beng-forms"),
            ("ka-taml", "taml"),
            ("ka-telu", "telu"),
            ("ka-knda", "knda"),
            ("ka-mlym", "mlym"),
            ("ka-gujr", "gujr"),
            ("ka-guru", "guru"),
        ];
        for (name, expected) in unencoded_cases {
            assert_eq!(
                shard_for_glyph(name, &g, model::ShardingPolicy::ScriptBlock),
                expected,
                "unencoded glyph {name} should route to shard {expected}"
            );
        }
    }

    #[test]
    fn avar2_basis_bernstein_default_crossing_and_trig_arcs() {
        let tmp = tempfile::tempdir().expect("tempdir");

        // 1. Cubic Bernstein span allocates ONLY 2 hidden axes (H001, H002) and 2 rank-1 HOI masters.
        let mut cubic_doc = sample_doc();
        cubic_doc.glyphs.get_mut("o").unwrap().samples.truncate(1);
        let crep = export_designspace_with_mode(
            &cubic_doc,
            None,
            &tmp.path().join("basis_cubic"),
            model::HoiCompileMode::Avar2Basis,
        )
        .expect("basis cubic");
        assert_eq!(
            crep.avar2_axis_count, 2,
            "cubic Bernstein span must allocate 2 hidden axes, not 3"
        );
        assert_eq!(crep.hoi_peak_count, 2);
        let cds = std::fs::read_to_string(&crep.designspace_path).expect("cubic ds");
        assert!(cds.contains("tag=\"H001\"") && cds.contains("tag=\"H002\""));
        assert!(!cds.contains("tag=\"H003\""));

        // 2. Quadratic-only Bernstein span allocates ONLY 1 hidden axis (H001) and 1 rank-1 HOI master.
        let mut quad_doc = sample_doc();
        quad_doc.glyphs.get_mut("o").unwrap().samples.truncate(1);
        quad_doc.glyphs.get_mut("o").unwrap().trajectories = vec![Trajectory {
            id: "quad_bowl".into(),
            axis: "wght".into(),
            span: [
                LocationSpec::Bookmark("@regular".into()),
                LocationSpec::Bookmark("@bold".into()),
            ],
            support: BTreeMap::new(),
            targets: vec![],
            frame: TrajectoryFrame::Chord,
            handle_policy: HandlePolicy::FollowNode,
            curve: TrajectoryCurve::QuadraticBezier {
                controls: BTreeMap::from([("outer.right".into(), [0.5, 24.0])]),
            },
            timing: TrajectoryTiming::Linear,
            join_lower: None,
            join_upper: None,
            suspended: None,
        }];
        let qrep = export_designspace_with_mode(
            &quad_doc,
            None,
            &tmp.path().join("basis_quad"),
            model::HoiCompileMode::Avar2Basis,
        )
        .expect("basis quad");
        assert_eq!(
            qrep.avar2_axis_count, 1,
            "quadratic-only Bernstein span must allocate 1 hidden axis"
        );
        assert_eq!(qrep.hoi_peak_count, 1);
        let qds = std::fs::read_to_string(&qrep.designspace_path).expect("quad ds");
        assert!(qds.contains("tag=\"H001\"") && !qds.contains("tag=\"H002\""));

        // 3. Default-crossing cubic span (wght 100..900 crossing default=400) compiles cleanly
        //    in Avar2Basis with 2 bipolar hidden axes and exact zero endpoints.
        let mut cross_doc = sample_doc();
        {
            let axes = cross_doc.axes.as_mut().unwrap();
            axes.axes[0].min = 100.0;
            axes.axes[0].default = 400.0;
            axes.axes[0].max = 900.0;
            axes.bookmarks.insert(
                "thin".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 100.0), ("opsz".into(), 14.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
            axes.bookmarks.insert(
                "black".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 900.0), ("opsz".into(), 14.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
            let g = cross_doc.glyphs.get_mut("o").unwrap();
            g.samples.truncate(1);
            g.samples[0].id = "black".into();
            g.samples[0].at = LocationSpec::Bookmark("@black".into());
            let mut thin = g.samples[0].clone();
            thin.id = "thin".into();
            thin.at = LocationSpec::Bookmark("@thin".into());
            thin.width = Some(540.0);
            g.samples.push(thin);
            g.trajectories = vec![Trajectory {
                id: "cross_default_cubic".into(),
                axis: "wght".into(),
                span: [
                    LocationSpec::Bookmark("@thin".into()),
                    LocationSpec::Bookmark("@black".into()),
                ],
                support: BTreeMap::new(),
                targets: vec![],
                frame: TrajectoryFrame::Chord,
                handle_policy: HandlePolicy::FollowNode,
                curve: TrajectoryCurve::CubicBezier {
                    controls: BTreeMap::from([(
                        "outer.right".into(),
                        [[0.33, 28.0], [0.67, 14.0]],
                    )]),
                },
                timing: TrajectoryTiming::Linear,
                join_lower: None,
                join_upper: None,
                suspended: None,
            }];
        }
        let xrep = export_designspace_with_mode(
            &cross_doc,
            None,
            &tmp.path().join("basis_cross"),
            model::HoiCompileMode::Avar2Basis,
        )
        .expect("basis default-crossing");
        assert_eq!(xrep.avar2_axis_count, 2);
        let xds = std::fs::read_to_string(&xrep.designspace_path).expect("cross ds");
        assert!(
            xds.contains("minimum=\"-100\" default=\"0\" maximum=\"100\""),
            "default-crossing residual basis axes must be bipolar [-100, 0, 100]:\n{xds}"
        );
        // Verify endpoints wght=100 and wght=900 map hidden axes to 0.
        assert!(xds.contains("<dimension name=\"Weight\" xvalue=\"100\"/>"));
        assert!(xds.contains("<dimension name=\"Weight\" xvalue=\"900\"/>"));

        // 4. 180-deg and 360-deg circular arcs compile cleanly into 2 hidden axes and 3 HOI masters
        //    (no 64-master sampled_gvar blowup!).
        for (deg, label) in [(180.0_f64, "arc180"), (360.0_f64, "arc360")] {
            let mut arc_doc = sample_doc();
            arc_doc.axes = Some(AxesDocument {
                axes: vec![Axis {
                    tag: "SPIN".into(),
                    name: "Spin".into(),
                    kind: AxisKind::Continuous,
                    hidden: false,
                    min: 0.0,
                    default: 0.0,
                    max: deg,
                    values: vec![],
                    map: vec![],
                }],
                avar2: vec![],
                bookmarks: BTreeMap::from([
                    (
                        "start".into(),
                        Bookmark {
                            at: BTreeMap::from([("SPIN".into(), 0.0)]),
                            coverage: BookmarkCoverage::Full,
                        },
                    ),
                    (
                        "end".into(),
                        Bookmark {
                            at: BTreeMap::from([("SPIN".into(), deg)]),
                            coverage: BookmarkCoverage::Full,
                        },
                    ),
                ]),
                instances: vec![],
            });
            let center = [320.0_f64, 320.0_f64];
            let pts0 = [
                ("bl", [280.0, 80.0]),
                ("br", [360.0, 80.0]),
                ("tr", [360.0, 560.0]),
                ("tl", [280.0, 560.0]),
            ];
            let (sin_a, cos_a) = deg.to_radians().sin_cos();
            let rot = |p: [f64; 2]| -> [f64; 2] {
                let rx = p[0] - center[0];
                let ry = p[1] - center[1];
                [
                    center[0] + cos_a * rx - sin_a * ry,
                    center[1] + sin_a * rx + cos_a * ry,
                ]
            };
            let end_rows: BTreeMap<String, Vec<[f64; 2]>> = pts0
                .iter()
                .map(|(k, p)| ((*k).to_owned(), vec![rot(*p)]))
                .collect();
            let bar_glyph = Glyph {
                unicodes: vec!["U+002B".into()],
                variation_sequences: vec![],
                production_name: None,
                script: Some("zyyy".into()),
                category: Some("symbol".into()),
                opentype_category: None,
                export: true,
                sort_key: None,
                status: GlyphStatus::Approved,
                mark_color: None,
                note: None,
                local_axes: vec![],
                origin: OriginSample {
                    at: LocationSpec::Bookmark("@start".into()),
                    sha256: None,
                    width: 640.0,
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
                    contours: vec![Contour {
                        id: "bar".into(),
                        role: ContourRole::Outer,
                        parent: None,
                        winding: Winding::Ccw,
                        stroke: None,
                        segments: vec![
                            Segment::Move {
                                id: "bl".into(),
                                to: pts0[0].1,
                                attrs: None,
                            },
                            Segment::Line {
                                id: "br".into(),
                                to: pts0[1].1,
                                attrs: None,
                            },
                            Segment::Line {
                                id: "tr".into(),
                                to: pts0[2].1,
                                attrs: None,
                            },
                            Segment::Line {
                                id: "tl".into(),
                                to: pts0[3].1,
                                attrs: None,
                            },
                            Segment::Close,
                        ],
                    }],
                    extensions: BTreeMap::new(),
                },
                samples: vec![Sample {
                    id: "end".into(),
                    at: LocationSpec::Bookmark("@end".into()),
                    sha256: None,
                    interpolation: model::SampleInterpolation::LinearPeak,
                    support: BTreeMap::new(),
                    width: Some(640.0),
                    v_advance: None,
                    anchors: BTreeMap::new(),
                    components: BTreeMap::new(),
                    contours: BTreeMap::from([("bar".into(), end_rows)]),
                    strokes: BTreeMap::new(),
                    mark_color: None,
                    deltas: None,
                    extensions: BTreeMap::new(),
                }],
                trajectories: vec![Trajectory {
                    id: format!("spin_{label}"),
                    axis: "SPIN".into(),
                    span: [
                        LocationSpec::Bookmark("@start".into()),
                        LocationSpec::Bookmark("@end".into()),
                    ],
                    support: BTreeMap::new(),
                    targets: vec!["bar.*".into()],
                    frame: TrajectoryFrame::World,
                    handle_policy: HandlePolicy::RotateWithTangent,
                    curve: TrajectoryCurve::CircularArc {
                        center,
                        direction: "ccw".into(),
                        sweep_deg: Some(deg),
                    },
                    timing: TrajectoryTiming::Linear,
                    join_lower: None,
                    join_upper: None,
                    suspended: None,
                }],
                variants: vec![],
                evidence: vec![],
                proposals: BTreeMap::new(),
                extensions: BTreeMap::new(),
            };
            arc_doc.glyphs = BTreeMap::from([("plus".into(), bar_glyph)]);
            let arep = export_designspace_with_mode(
                &arc_doc,
                None,
                &tmp.path().join(label),
                model::HoiCompileMode::Avar2Basis,
            )
            .expect("basis trig arc");
            assert_eq!(
                arep.avar2_axis_count, 2,
                "{label} must allocate exactly 2 hidden trigonometric axes"
            );
            assert_eq!(
                arep.hoi_peak_count, 3,
                "{label} must emit 3 rank-1 HOI masters (1 unipolar + 1 bipolar), not 20-64 sampled masters"
            );
            assert_eq!(
                arep.master_count, 5,
                "{label} total masters = 2 base + 3 HOI"
            );
        }
    }

    #[test]
    fn live_strokes_mix_with_outlines_validate_and_interpolate_across_axes() {
        let mut doc = sample_doc();
        let style = doc.style.as_mut().unwrap();
        style.default_stroke = Some(model::StrokeSpec {
            inherit: false,
            width: Some(72.0),
            cap: Some(model::StrokeCap::Round),
            join: Some(model::StrokeJoin::Round),
            ..Default::default()
        });
        style.stroke_samples = vec![
            model::StyleStrokeSample {
                at: LocationSpec::Coords(BTreeMap::from([("wght".into(), 700.0)])),
                width: Some(108.0),
                height: None,
                angle: None,
                position: None,
            },
            model::StyleStrokeSample {
                at: LocationSpec::Coords(BTreeMap::from([("opsz".into(), 72.0)])),
                width: Some(48.0),
                height: None,
                angle: None,
                position: None,
            },
        ];
        let g = doc.glyphs.get_mut("o").unwrap();
        g.samples.clear();
        g.trajectories.clear();
        // Mix a stroked open centerline with a regular filled outline contour.
        g.origin.contours.push(Contour {
            id: "slash".into(),
            role: ContourRole::Open,
            parent: None,
            winding: Winding::Open,
            stroke: Some(model::StrokeSpec {
                inherit: true,
                ..Default::default()
            }),
            segments: vec![
                Segment::Move {
                    id: "s0".into(),
                    to: [100.0, 100.0],
                    attrs: None,
                },
                Segment::Line {
                    id: "s1".into(),
                    to: [400.0, 400.0],
                    attrs: None,
                },
            ],
        });

        let report = validate(&doc);
        assert!(
            report.ok,
            "stroke document validates: {:?}",
            report.diagnostics
        );

        let canonical = to_canonical_json(&doc).expect("canonical json");
        let reparsed: Document = serde_json::from_str(&canonical).expect("round-trip json");
        assert_eq!(
            reparsed.style.as_ref().unwrap().default_stroke,
            doc.style.as_ref().unwrap().default_stroke
        );

        // At default (wght=400, opsz=14): outer has no stroke, slash inherits 72u.
        let at_default =
            evaluate_glyph(&reparsed, None, "o", &BTreeMap::new()).expect("eval default");
        assert!(at_default.contours[0].stroke.is_none());
        let s0 = at_default.contours[1]
            .stroke
            .expect("slash has resolved stroke");
        assert!((s0.width - 72.0).abs() < 1e-6);

        // At wght=550 (midpoint between 400 and 700): slash interpolates smoothly to 90u.
        let at_mid = evaluate_glyph(
            &reparsed,
            None,
            "o",
            &BTreeMap::from([("wght".into(), 550.0)]),
        )
        .expect("eval mid");
        let s_mid = at_mid.contours[1].stroke.expect("mid stroke");
        assert!(
            (s_mid.width - 90.0).abs() < 1e-4,
            "expected interpolated stroke width 90, got {}",
            s_mid.width
        );

        // Stroked open contours export to UFO GLIFs as open `type="move"` contours for editors.
        let tmp = std::env::temp_dir().join("lilufo_live_stroke_ufo_export_test");
        let _ = std::fs::remove_dir_all(&tmp);
        let export = export_designspace_masters_only(&reparsed, None, &tmp)
            .expect("export masters with stroked open contour");
        let glif = std::fs::read_to_string(
            tmp.join(&export.sources[0].filename)
                .join("glyphs")
                .join("o.glif"),
        )
        .expect("o.glif written");
        assert!(
            glif.contains("identifier=\"slash\""),
            "stroked open contour exported to GLIF: {glif}"
        );
        assert!(
            glif.contains("type=\"move\""),
            "stroked open contour exported as UFO open path: {glif}"
        );

        // Compilation lowering (`export_designspace`, `bake_hoi == true`) expands stroked
        // centerlines into closed filled UFO contours while keeping `EvaluatedGlyph::to_expanded_bezpath`
        // consistent.
        let expanded_bez = at_default.to_expanded_bezpath(true);
        assert!(
            !expanded_bez.elements().is_empty(),
            "to_expanded_bezpath produces non-empty closed geometry"
        );
        let tmp_compile = tempfile::tempdir().expect("tempdir");
        let compiled_export =
            export_designspace(&reparsed, None, tmp_compile.path()).expect("export_designspace");
        let compiled_glif = std::fs::read_to_string(
            tmp_compile
                .path()
                .join(&compiled_export.sources[0].filename)
                .join("glyphs")
                .join("o.glif"),
        )
        .expect("compiled o.glif written");
        assert!(
            !compiled_glif.contains("type=\"move\""),
            "compilation lowering must expand stroked open contours into closed outlines: {compiled_glif}"
        );
        assert!(
            compiled_glif.contains("<contour "),
            "compilation lowering must emit closed contours: {compiled_glif}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
