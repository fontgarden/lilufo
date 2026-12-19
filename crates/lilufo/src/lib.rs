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

pub use canonical::{normalize_number, sha256_full, sha256_short, to_canonical_json};
pub use evaluate::{EvaluatedContour, EvaluatedGlyph, evaluate_glyph};
pub use export_ufo::{ExportReport, export_designspace};
pub use io::{
    load_dir, load_jsonl, load_path, load_single_file, save_dir, save_jsonl, save_single_file,
    shard_for_glyph, stamp_hashes,
};
pub use model::{Document, EditBatch, EditOp};
pub use ops_apply::{ApplyOptions, apply_ops};
pub use validate::{Diagnostic, GridStats, Severity, ValidationReport, validate};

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
}
