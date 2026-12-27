use std::collections::BTreeMap;

use lilufo::canonical::sha256_short;
use lilufo::evaluate::evaluate_glyph;
use lilufo::export_ufo::export_designspace;
use lilufo::io::{load_jsonl_str, save_dir, to_jsonl_string};
use lilufo::model::{
    Avar2Rule, AxesDocument, Axis, AxisKind, Bookmark, BookmarkCoverage, Contour, ContourRole,
    Document, EditBatch, EditOp, FORMAT_NAME, FORMAT_VERSION, FontInfo, Glyph, GlyphStatus,
    KerningDirection, KerningPair, KerningTable, LicenseInfo, LocalizedText, LocationSpec,
    OriginSample, Sample, SampleInterpolation, Segment, StatAxisValue, StatDesignAxis, StatTable,
    StrokeCap, StrokeJoin, StrokeSpec, StyleDocument, StyleInfo, StyleStrokeSample, VarcComponent,
    Variant, VerticalMetrics, Winding,
};
use lilufo::ops_apply::{ApplyOptions, apply_ops};
use lilufo::stroke::{contours_topology_signature, expand_stroked_glyph_masters};
use lilufo::validate::{Severity, validate};
use serde_json::json;

fn basic_style() -> StyleInfo {
    StyleInfo {
        name: "Regular".into(),
        italic_angle: 0.0,
        axis_pins: BTreeMap::new(),
        axes: None,
        vertical_metrics: VerticalMetrics {
            locked: true,
            use_typo_metrics: true,
            typo_ascender: 800,
            typo_descender: -200,
            typo_line_gap: 0,
            win_ascent: 980,
            win_descent: 240,
            hhea_ascender: 800,
            hhea_descender: -200,
            hhea_line_gap: 0,
        },
        ascender: Some(800),
        descender: Some(-200),
        cap_height: Some(700),
        x_height: Some(500),
        underline_position: Some(-100),
        underline_thickness: Some(50),
        strikeout_position: None,
        strikeout_size: None,
        os2_fs_type: None,
        os2_weight_class: Some(400),
        os2_width_class: Some(5),
        os2_selection: vec![],
        os2_panose: None,
        caret_offset: None,
        is_fixed_pitch: false,
        hinting: None,
        default_stroke: None,
        stroke_samples: vec![],
        metric_samples: vec![],
        extensions: BTreeMap::new(),
    }
}

fn rect_glyph(x0: f64, x1: f64, width: f64) -> Glyph {
    Glyph {
        unicodes: vec![],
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
            at: LocationSpec::default(),
            sha256: None,
            width,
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
                id: "outer".into(),
                role: ContourRole::Outer,
                parent: None,
                winding: Winding::Ccw,
                stroke: None,
                segments: vec![
                    Segment::Move {
                        id: "n0".into(),
                        to: [x0, 0.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "n1".into(),
                        to: [x1, 0.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "n2".into(),
                        to: [x1, 700.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "n3".into(),
                        to: [x0, 700.0],
                        attrs: None,
                    },
                    Segment::Close,
                ],
            }],
            extensions: BTreeMap::new(),
        },
        samples: vec![],
        trajectories: vec![],
        variants: vec![],
        evidence: vec![],
        proposals: BTreeMap::new(),
        extensions: BTreeMap::new(),
    }
}

fn basic_doc(glyphs: BTreeMap<String, Glyph>) -> Document {
    Document {
        font: FontInfo {
            format: FORMAT_NAME.into(),
            format_version: FORMAT_VERSION.into(),
            family_name: LocalizedText::Plain("Audit Test".into()),
            upm: 1000,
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
        axes: None,
        design: None,
        design_md: None,
        specimens: None,
        color: None,
        features: None,
        proofs: None,
        styles: BTreeMap::new(),
        style: Some(basic_style()),
        kerning: BTreeMap::new(),
        glyphs,
    }
}

// ---------------------------------------------------------------------------
// Audit #13: Path traversal in save_dir/jsonl and duplicate whole-file stream paths
// ---------------------------------------------------------------------------

#[test]
fn audit_13_save_dir_and_jsonl_reject_style_and_kerning_path_traversal() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let pkg_dir = tmp.path().join("pkg.lilufo");

    for evil_key in [
        "../../escape",
        "../escape",
        "/abs",
        "a/b",
        "a\\b",
        "C:evil",
        "",
        "..",
    ] {
        // Malicious kerning shard key.
        let mut doc = basic_doc(BTreeMap::from([(
            "H".into(),
            rect_glyph(60.0, 560.0, 620.0),
        )]));
        doc.kerning.insert(
            evil_key.into(),
            KerningTable {
                direction: KerningDirection::Ltr,
                groups_first: BTreeMap::new(),
                groups_second: BTreeMap::new(),
                pairs: vec![],
            },
        );
        assert!(
            save_dir(&doc, &pkg_dir).is_err(),
            "save_dir must reject kerning key {evil_key:?}"
        );
        assert!(
            to_jsonl_string(&doc).is_err(),
            "to_jsonl_string must reject kerning key {evil_key:?}"
        );

        // Malicious style key.
        let mut multi = basic_doc(BTreeMap::new());
        multi.style = None;
        multi.styles.insert(
            evil_key.into(),
            StyleDocument {
                style: basic_style(),
                kerning: BTreeMap::new(),
                glyphs: BTreeMap::from([("H".into(), rect_glyph(60.0, 560.0, 620.0))]),
            },
        );
        assert!(
            save_dir(&multi, &pkg_dir).is_err(),
            "save_dir must reject style key {evil_key:?}"
        );
        assert!(
            to_jsonl_string(&multi).is_err(),
            "to_jsonl_string must reject style key {evil_key:?}"
        );
    }

    assert!(
        !tmp.path().join("escape.json").exists(),
        "no file may escape target directory"
    );
}

#[test]
fn audit_13_jsonl_rejects_duplicate_whole_file_paths() {
    let doc = basic_doc(BTreeMap::new());
    let font_val = serde_json::to_value(&doc.font).unwrap();
    let style_val = serde_json::to_value(doc.style.as_ref().unwrap()).unwrap();

    let dup_stream = [
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "style.json", "data": style_val}),
    ]
    .iter()
    .map(|v| serde_json::to_string(v).unwrap())
    .collect::<Vec<_>>()
    .join("\n");

    let err = load_jsonl_str(&dup_stream).expect_err("duplicate whole-file path must fail");
    assert!(err.contains("duplicate stream path"), "got: {err}");
}

// ---------------------------------------------------------------------------
// Audit #14: Validate variants, component cycles, metadata, and no-panic guards
// ---------------------------------------------------------------------------

#[test]
fn audit_14_validate_checks_variants_component_cycles_axes_kerning_and_stat() {
    // 1. Variant with duplicate node ID + unknown variant condition axis.
    let mut bad_variant_origin = rect_glyph(60.0, 560.0, 620.0).origin;
    bad_variant_origin.contours[0].segments[1] = Segment::Line {
        id: "n0".into(), // duplicate of Move id "n0"
        to: [560.0, 0.0],
        attrs: None,
    };
    let mut dollar = rect_glyph(60.0, 560.0, 620.0);
    dollar.variants.push(Variant {
        id: "open_bars".into(),
        when: BTreeMap::from([("NOPE".into(), [650.0, 900.0])]),
        origin: bad_variant_origin,
        samples: vec![],
        trajectories: vec![],
    });

    // 2. Cyclic components `_part.a -> _part.b -> _part.a`.
    let mut part_a = rect_glyph(0.0, 100.0, 100.0);
    part_a.origin.components.push(VarcComponent {
        id: "c0".into(),
        base: "_part.b".into(),
        translate: [0.0, 0.0],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: None,
        location: BTreeMap::new(),
        glyf_flags: vec![],
    });
    let mut part_b = rect_glyph(0.0, 100.0, 100.0);
    part_b.origin.components.push(VarcComponent {
        id: "c0".into(),
        base: "_part.a".into(),
        translate: [0.0, 0.0],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: None,
        location: BTreeMap::new(),
        glyf_flags: vec![],
    });

    let mut doc = basic_doc(BTreeMap::from([
        ("dollar".into(), dollar),
        ("_part.a".into(), part_a),
        ("_part.b".into(), part_b),
    ]));

    // 3. Non-monotonic axis.map + invalid avar2 rule.
    doc.axes = Some(AxesDocument {
        axes: vec![Axis {
            tag: "wght".into(),
            name: "Weight".into(),
            kind: AxisKind::Continuous,
            hidden: false,
            min: 300.0,
            default: 400.0,
            max: 900.0,
            values: vec![],
            map: vec![[300.0, 300.0], [700.0, 700.0], [600.0, 650.0]], // non-monotonic!
        }],
        avar2: vec![Avar2Rule {
            when: BTreeMap::from([("FAKE".into(), [900.0, 400.0, 300.0])]), // unknown + inverted!
            set: BTreeMap::from([("wght".into(), 10.0)]),
        }],
        bookmarks: BTreeMap::new(),
        instances: vec![],
    });

    // 4. Invalid STAT table referencing undeclared axis.
    doc.font.stat = Some(StatTable {
        elidable_fallback_name: None,
        design_axes: vec![StatDesignAxis {
            tag: "wght".into(),
            name: "Weight".into(),
            ordering: 0,
        }],
        axis_values: vec![StatAxisValue {
            axis: Some("wdth".into()), // undeclared in design_axes!
            name: "Condensed".into(),
            value: Some(75.0),
            range_min: None,
            range_max: None,
            linked_value: None,
            location: BTreeMap::new(),
            elidable: false,
            older_sibling: false,
        }],
    });

    // 5. Invalid kerning group & unknown kerning bookmark.
    doc.kerning.insert(
        "ltr".into(),
        KerningTable {
            direction: KerningDirection::Ltr,
            groups_first: BTreeMap::new(),
            groups_second: BTreeMap::new(),
            pairs: vec![KerningPair(
                "@missing_grp".into(),
                "dollar".into(),
                BTreeMap::from([("@no_such_bookmark".into(), -20.0)]),
            )],
        },
    );

    let report = validate(&doc);
    assert!(!report.ok);
    let error_codes: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code)
        .collect();

    for expected in [
        "duplicate_node_id",
        "invalid_variant_condition",
        "component_cycle",
        "invalid_axis_map",
        "unknown_avar2_axis",
        "invalid_avar2_rule",
        "unknown_stat_axis",
        "unknown_kerning_group",
        "invalid_kerning_location",
    ] {
        assert!(
            error_codes.contains(&expected),
            "expected error code {expected:?}, got {error_codes:?}"
        );
    }
}

#[test]
fn audit_14_evaluate_and_export_ufo_never_panic_on_malformed_sample_arity() {
    // Unvalidated glyph with cubic segment in origin, but sample provides only 1 point instead of 3.
    let mut g = rect_glyph(60.0, 560.0, 620.0);
    g.origin.at = LocationSpec::Bookmark("@reg".into());
    g.origin.contours[0].segments = vec![
        Segment::Move {
            id: "p0".into(),
            to: [60.0, 0.0],
            attrs: None,
        },
        Segment::Cubic {
            id: "p1".into(),
            c1: [200.0, 0.0],
            c2: [400.0, 0.0],
            to: [560.0, 0.0],
            attrs: None,
        },
        Segment::Close,
    ];
    g.samples.push(Sample {
        id: "bold".into(),
        at: LocationSpec::Bookmark("@bold".into()),
        sha256: None,
        interpolation: SampleInterpolation::LinearPeak,
        support: BTreeMap::new(),
        width: Some(660.0),
        v_advance: None,
        anchors: BTreeMap::new(),
        components: BTreeMap::new(),
        contours: BTreeMap::from([(
            "outer".into(),
            BTreeMap::from([
                ("p0".into(), vec![[60.0, 0.0]]),
                ("p1".into(), vec![[560.0, 0.0]]), // wrong arity (1 instead of 3)!
            ]),
        )]),
        strokes: BTreeMap::new(),
        mark_color: None,
        deltas: None,
        extensions: BTreeMap::new(),
    });

    let mut doc = basic_doc(BTreeMap::from([("a".into(), g)]));
    doc.axes = Some(AxesDocument {
        axes: vec![Axis {
            tag: "wght".into(),
            name: "Weight".into(),
            kind: AxisKind::Continuous,
            hidden: false,
            min: 400.0,
            default: 400.0,
            max: 700.0,
            values: vec![],
            map: vec![],
        }],
        avar2: vec![],
        bookmarks: BTreeMap::from([
            (
                "reg".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 400.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            ),
            (
                "bold".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 700.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            ),
        ]),
        instances: vec![],
    });

    // Must return Err (not panic!) even when called without validate().
    let eval_res = evaluate_glyph(&doc, None, "a", &BTreeMap::from([("wght".into(), 700.0)]));
    assert!(
        eval_res.is_err(),
        "malformed cubic sample should return Err, not panic"
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let exp_res = export_designspace(&doc, None, tmp.path());
    assert!(
        exp_res.is_err(),
        "export_designspace should return Err on malformed sample, not panic"
    );
}

// ---------------------------------------------------------------------------
// Audit #16: Variable stroke harmonization & SetMetrics components / sample width
// ---------------------------------------------------------------------------

#[test]
fn audit_16_variable_stroke_masters_harmonize_and_actually_vary_in_weight() {
    let mut style = basic_style();
    style.default_stroke = Some(StrokeSpec {
        inherit: false,
        width: Some(36.0),
        height: None,
        angle: None,
        position: None,
        start_cap: Some(StrokeCap::Round),
        end_cap: Some(StrokeCap::Round),
        cap: None,
        join: Some(StrokeJoin::Round),
        miter_limit: None,
        remove_overlap: Some(true),
    });
    style.stroke_samples = vec![StyleStrokeSample {
        at: LocationSpec::Coords(BTreeMap::from([("wght".into(), 900.0)])),
        width: Some(120.0),
        height: None,
        angle: None,
        position: None,
    }];

    // Curved open cubic arch centerline whose adaptive stroke expansion generates different
    // cubic counts at width=36 vs width=120.
    let mut arch = rect_glyph(0.0, 0.0, 600.0);
    arch.origin.at = LocationSpec::Coords(BTreeMap::from([("wght".into(), 300.0)]));
    arch.origin.contours = vec![Contour {
        id: "arch".into(),
        role: ContourRole::Open,
        parent: None,
        winding: Winding::Open,
        stroke: Some(StrokeSpec {
            inherit: true,
            ..StrokeSpec::default()
        }),
        segments: vec![
            Segment::Move {
                id: "left".into(),
                to: [120.0, 0.0],
                attrs: None,
            },
            Segment::Cubic {
                id: "top".into(),
                c1: [120.0, 420.0],
                c2: [480.0, 420.0],
                to: [480.0, 0.0],
                attrs: None,
            },
        ],
    }];

    let mut doc = basic_doc(BTreeMap::from([("n".into(), arch)]));
    doc.style = Some(style);
    doc.axes = Some(AxesDocument {
        axes: vec![Axis {
            tag: "wght".into(),
            name: "Weight".into(),
            kind: AxisKind::Continuous,
            hidden: false,
            min: 300.0,
            default: 300.0,
            max: 900.0,
            values: vec![],
            map: vec![],
        }],
        avar2: vec![],
        bookmarks: BTreeMap::new(),
        instances: vec![],
    });

    let light = evaluate_glyph(&doc, None, "n", &BTreeMap::from([("wght".into(), 300.0)]))
        .expect("eval light");
    let bold = evaluate_glyph(&doc, None, "n", &BTreeMap::from([("wght".into(), 900.0)]))
        .expect("eval bold");

    let expanded = expand_stroked_glyph_masters(&[light, bold]);
    assert_eq!(expanded.len(), 2);

    // Topologies MUST match identically across Light and Bold for variable `gvar` interpolation.
    assert_eq!(
        contours_topology_signature(&expanded[0].0),
        contours_topology_signature(&expanded[1].0),
        "Light and Bold expanded contours must be topologically compatible"
    );

    let x_span = |rows: &BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>| -> (f64, f64) {
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for c_rows in rows.values() {
            for pts in c_rows.values() {
                for &[x, _] in pts {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        (min_x, max_x)
    };
    let (light_min, light_max) = x_span(&expanded[0].1);
    let (bold_min, bold_max) = x_span(&expanded[1].1);
    let light_w = light_max - light_min;
    let bold_w = bold_max - bold_min;

    // Light width ~ 360 + 36 = 396; Bold width ~ 360 + 120 = 480 (strictly wider by ~84u!).
    assert!(
        bold_w > light_w + 60.0,
        "expected Bold expanded stroke ({bold_w:.1}u) to be strictly wider than Light ({light_w:.1}u)"
    );
}

#[test]
fn audit_16_ops_set_metrics_shifts_components_and_inherits_origin_width_on_samples() {
    let mut g = rect_glyph(60.0, 560.0, 620.0);
    g.origin.components.push(VarcComponent {
        id: "comp0".into(),
        base: "accent".into(),
        translate: [100.0, 50.0],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: None,
        location: BTreeMap::new(),
        glyf_flags: vec![],
    });
    g.samples.push(Sample {
        id: "bold".into(),
        at: LocationSpec::Coords(BTreeMap::from([("wght".into(), 700.0)])),
        sha256: None,
        interpolation: SampleInterpolation::LinearPeak,
        support: BTreeMap::new(),
        width: None, // inherits origin.width!
        v_advance: None,
        anchors: BTreeMap::new(),
        components: BTreeMap::from([(
            "comp0".into(),
            VarcComponent {
                id: "comp0".into(),
                base: "accent".into(),
                translate: [110.0, 50.0],
                rotate: 0.0,
                scale: [1.0, 1.0],
                skew: [0.0, 0.0],
                center: [0.0, 0.0],
                affine: None,
                location: BTreeMap::new(),
                glyf_flags: vec![],
            },
        )]),
        contours: BTreeMap::new(),
        strokes: BTreeMap::new(),
        mark_color: None,
        deltas: None,
        extensions: BTreeMap::new(),
    });

    let mut doc = basic_doc(BTreeMap::from([("Aacute".into(), g)]));

    // 1. Apply SetMetrics to origin: shifts component translate[0] by +20 and width by +30.
    let origin_hash = sha256_short(&doc.glyphs["Aacute"].origin).unwrap();
    apply_ops(
        &mut doc,
        &EditBatch {
            style: None,
            glyph: "Aacute".into(),
            target: "origin".into(),
            base_sha256: origin_hash,
            ops: vec![EditOp::SetMetrics {
                lsb_delta: 20.0,
                rsb_delta: 10.0,
                width: None,
            }],
        },
        &ApplyOptions::default(),
    )
    .expect("apply origin SetMetrics");
    assert_eq!(doc.glyphs["Aacute"].origin.width, 650.0);
    assert_eq!(
        doc.glyphs["Aacute"].origin.components[0].translate[0],
        120.0
    );

    // 2. Apply SetMetrics to sample whose width is None (inherited from origin.width = 650):
    //    shifts sample component translate[0] by +15 and computes width = 650 + 15 + 5 = 670!
    let sample_hash = sha256_short(&doc.glyphs["Aacute"].samples[0]).unwrap();
    apply_ops(
        &mut doc,
        &EditBatch {
            style: None,
            glyph: "Aacute".into(),
            target: "bold".into(),
            base_sha256: sample_hash,
            ops: vec![EditOp::SetMetrics {
                lsb_delta: 15.0,
                rsb_delta: 5.0,
                width: None,
            }],
        },
        &ApplyOptions::default(),
    )
    .expect("apply sample SetMetrics");
    assert_eq!(doc.glyphs["Aacute"].samples[0].width, Some(670.0));
    assert_eq!(
        doc.glyphs["Aacute"].samples[0].components["comp0"].translate[0],
        125.0
    );
}
