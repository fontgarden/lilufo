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
pub mod model;
pub mod ops_apply;
pub mod validate;
pub mod verify;

pub use canonical::{sha256_full, sha256_short, to_canonical_json};
pub use evaluate::{EvaluatedContour, EvaluatedGlyph, evaluate_glyph};
pub use export_ufo::{
    ExportReport, ExportedSource, export_designspace, export_designspace_masters_only,
    export_designspace_with_mode,
};
pub use io::{
    load_dir, load_jsonl, load_path, load_single_file, save_dir, save_jsonl, save_single_file,
    shard_for_glyph, stamp_hashes,
};
pub use model::{Document, EditBatch, EditOp};
pub use ops_apply::{ApplyOptions, apply_ops};
pub use validate::{Diagnostic, GridStats, Severity, ValidationReport, validate};
pub use verify::{
    BaselineMismatch, BaselineVerifyReport, VerifyOptions, capture_production_baseline,
    parse_codepoint, verify_binary_against_baseline,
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
                    Segment::Close {
                        controls: vec![[40.0, 104.0], [124.0, -12.0]],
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
            production_name: None,
            script: Some("latn".into()),
            category: Some("letter".into()),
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
                os2_weight_class: None,
                os2_width_class: None,
                os2_panose: None,
                is_fixed_pitch: false,
                metric_samples: vec![],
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
        let (c1, c2, _sweep) = circular_arc_to_cubic(p0, p1, center, false);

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
}
