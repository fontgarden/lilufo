use std::collections::BTreeMap;

use lilufo::canonical::to_canonical_json;
use lilufo::evaluate::{evaluate_glyph, evaluate_kerning};
use lilufo::io::{load_jsonl, load_jsonl_str, load_path, save_dir, save_jsonl, to_jsonl_string};
use lilufo::metrics_expr::{
    MetricExpr, MetricField, MetricRef, MetricRefSide, glyph_x_bounds, parse_metric_expr,
    sync_document_metric_expressions, sync_metric_expressions,
};
use lilufo::model::{
    AxesDocument, Axis, AxisKind, Bookmark, BookmarkCoverage, Contour, ContourRole, Document,
    FORMAT_NAME, FORMAT_VERSION, FontInfo, Glyph, GlyphStatus, KerningDirection, KerningPair,
    KerningTable, LicenseInfo, LocalizedText, LocationSpec, OriginSample, Segment, StyleInfo,
    VarcComponent, VerticalMetrics, Winding,
};
use lilufo::validate::{Severity, validate};
use serde_json::{Value, json};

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
            anchors: BTreeMap::from([("top".into(), [0.5 * (x0 + x1), 700.0])]),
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
                        id: "bl".into(),
                        to: [x0, 0.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "br".into(),
                        to: [x1, 0.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "tr".into(),
                        to: [x1, 700.0],
                        attrs: None,
                    },
                    Segment::Line {
                        id: "tl".into(),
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

fn empty_glyph(width: f64) -> Glyph {
    let mut g = rect_glyph(0.0, 0.0, width);
    g.origin.contours.clear();
    g.origin.anchors.clear();
    g.category = Some("separator".into());
    g
}

fn static_doc(glyphs: BTreeMap<String, Glyph>) -> Document {
    Document {
        font: FontInfo {
            format: FORMAT_NAME.into(),
            format_version: FORMAT_VERSION.into(),
            family_name: LocalizedText::Plain("Static Demo".into()),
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
        style: Some(StyleInfo {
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
        }),
        kerning: BTreeMap::new(),
        glyphs,
    }
}

// ---------------------------------------------------------------------------
// [P0-1] Static-First Zero-Boilerplate Mode
// ---------------------------------------------------------------------------

#[test]
fn p0_1_origin_at_defaults_when_omitted_and_skips_empty_on_serialize() {
    let raw = r#"{
      "font": {
        "format": "lilufo",
        "format_version": "0.1",
        "family_name": "Zero Boilerplate",
        "upm": 1000,
        "version": [1, 0],
        "license": {"spdx": "OFL-1.1"}
      },
      "style": {
        "name": "Regular",
        "ascender": 800,
        "descender": -200,
        "vertical_metrics": {
          "locked": true,
          "use_typo_metrics": true,
          "typo_ascender": 800,
          "typo_descender": -200,
          "typo_line_gap": 0,
          "win_ascent": 980,
          "win_descent": 240,
          "hhea_ascender": 800,
          "hhea_descender": -200,
          "hhea_line_gap": 0
        }
      },
      "glyphs": {
        "H": {
          "unicodes": ["U+0048"],
          "origin": {
            "width": 680,
            "contours": [
              {
                "id": "outer",
                "segments": [
                  ["M", "bl", [64, 0]],
                  ["L", "br", [616, 0]],
                  ["L", "tr", [616, 700]],
                  ["L", "tl", [64, 700]],
                  ["Z"]
                ]
              }
            ]
          }
        }
      }
    }"#;

    let doc: Document = serde_json::from_str(raw).expect("parse static doc without origin.at");
    assert!(doc.axes.is_none());
    assert!(doc.glyphs["H"].origin.at.is_empty());

    let report = validate(&doc);
    assert!(report.ok, "unexpected errors: {:?}", report.diagnostics);
    assert!(report.diagnostics.is_empty());

    let eval = evaluate_glyph(&doc, None, "H", &BTreeMap::new()).expect("evaluate static glyph");
    assert_eq!(eval.width, 680.0);

    let canonical = to_canonical_json(&doc.glyphs["H"].origin).expect("canonical origin");
    assert!(
        !canonical.contains("\"at\""),
        "empty static origin.at should be omitted from canonical JSON:\n{canonical}"
    );
}

#[test]
fn p0_1_static_kerning_default_empty_and_scalar_shorthand() {
    let raw_table = r#"{
      "direction": "ltr",
      "groups_first": {"A": ["A", "Aacute"]},
      "groups_second": {"V": ["V", "W"]},
      "pairs": [
        ["@A", "@V", -48],
        ["T", "o", {"@default": -32}],
        ["L", "T", {"": -24}],
        ["A", "V", 0]
      ]
    }"#;

    let table: KerningTable =
        serde_json::from_str(raw_table).expect("parse static kerning table with scalar shorthand");
    assert_eq!(table.pairs[0].2.get("@default"), Some(&-48.0));
    assert_eq!(table.pairs[3].2.get("@default"), Some(&0.0));

    // Evaluate with axes = None (1-master static font).
    let evaluated =
        evaluate_kerning(None, &table, &BTreeMap::new()).expect("evaluate static kerning");
    assert_eq!(evaluated.get(&("@A".into(), "@V".into())), Some(&-48.0));
    assert_eq!(evaluated.get(&("T".into(), "o".into())), Some(&-32.0));
    assert_eq!(evaluated.get(&("L".into(), "T".into())), Some(&-24.0));
    // Explicit 0 glyph-glyph exception preserved over class pair.
    assert_eq!(evaluated.get(&("A".into(), "V".into())), Some(&0.0));

    // Canonical serialization round-trips losslessly.
    let canonical = to_canonical_json(&table).expect("canonical kerning");
    let roundtrip: KerningTable = serde_json::from_str(&canonical).expect("roundtrip kerning");
    assert_eq!(roundtrip, table);

    // Non-default unknown bookmark still fails cleanly when axes is None.
    let bad_table = KerningTable {
        direction: KerningDirection::Ltr,
        groups_first: BTreeMap::new(),
        groups_second: BTreeMap::new(),
        pairs: vec![KerningPair(
            "A".into(),
            "V".into(),
            BTreeMap::from([("@bold".into(), -50.0)]),
        )],
    };
    let err = evaluate_kerning(None, &bad_table, &BTreeMap::new())
        .expect_err("non-default bookmark must fail without axes");
    assert!(err.contains("without an axes document"), "got: {err}");
}

#[test]
fn p0_1_variable_default_bookmark_fallback_and_explicit_override() {
    let mut axes = AxesDocument {
        axes: vec![Axis {
            tag: "wght".into(),
            name: "Weight".into(),
            kind: AxisKind::Continuous,
            hidden: false,
            min: 300.0,
            default: 400.0,
            max: 900.0,
            values: vec![],
            map: vec![],
        }],
        avar2: vec![],
        bookmarks: BTreeMap::from([(
            "bold".into(),
            Bookmark {
                at: BTreeMap::from([("wght".into(), 700.0)]),
                coverage: BookmarkCoverage::Full,
            },
        )]),
        instances: vec![],
    };

    // Without explicit "default" bookmark, "@default" resolves to axes.default_location() (wght=400).
    let resolved = LocationSpec::Bookmark("@default".into())
        .resolve(Some(&axes))
        .expect("@default resolves to axes default");
    assert_eq!(resolved, BTreeMap::from([("wght".into(), 400.0)]));

    let table = KerningTable {
        direction: KerningDirection::Ltr,
        groups_first: BTreeMap::new(),
        groups_second: BTreeMap::new(),
        pairs: vec![KerningPair(
            "A".into(),
            "V".into(),
            BTreeMap::from([("@default".into(), -48.0), ("@bold".into(), -64.0)]),
        )],
    };
    let at_reg = evaluate_kerning(
        Some(&axes),
        &table,
        &BTreeMap::from([("wght".into(), 400.0)]),
    )
    .expect("eval regular");
    let at_mid = evaluate_kerning(
        Some(&axes),
        &table,
        &BTreeMap::from([("wght".into(), 550.0)]),
    )
    .expect("eval midpoint");
    let at_bold = evaluate_kerning(
        Some(&axes),
        &table,
        &BTreeMap::from([("wght".into(), 700.0)]),
    )
    .expect("eval bold");
    assert!((at_reg[&("A".into(), "V".into())] - (-48.0)).abs() < 1e-6);
    assert!((at_mid[&("A".into(), "V".into())] - (-56.0)).abs() < 1e-6);
    assert!((at_bold[&("A".into(), "V".into())] - (-64.0)).abs() < 1e-6);

    // Explicit "default" bookmark override takes precedence.
    axes.bookmarks.insert(
        "default".into(),
        Bookmark {
            at: BTreeMap::from([("wght".into(), 500.0)]),
            coverage: BookmarkCoverage::Full,
        },
    );
    let overridden = LocationSpec::Bookmark("@default".into())
        .resolve(Some(&axes))
        .expect("explicit default bookmark");
    assert_eq!(overridden, BTreeMap::from([("wght".into(), 500.0)]));
}

// ---------------------------------------------------------------------------
// [P0-2] Metadata-First & Progressive Per-Glyph Streaming `.lilufo.jsonl`
// ---------------------------------------------------------------------------

#[test]
fn p0_2_jsonl_emits_metadata_headers_before_glyphs_kerning_and_proofs() {
    let mut doc = static_doc(BTreeMap::from([
        ("H".into(), rect_glyph(64.0, 616.0, 680.0)),
        ("O".into(), rect_glyph(44.0, 676.0, 720.0)),
    ]));
    doc.design_md = Some("# Aesthetic brief\n".into());
    doc.kerning.insert(
        "ltr".into(),
        KerningTable {
            direction: KerningDirection::Ltr,
            groups_first: BTreeMap::new(),
            groups_second: BTreeMap::new(),
            pairs: vec![KerningPair(
                "H".into(),
                "O".into(),
                BTreeMap::from([("@default".into(), -10.0)]),
            )],
        },
    );
    doc.features = Some(lilufo::model::FeaturesDocument {
        main_fea: Some("languagesystem DFLT dflt;\n".into()),
        recipes: vec![],
        generated: BTreeMap::new(),
        includes: BTreeMap::new(),
    });

    let stream = to_jsonl_string(&doc).expect("serialize jsonl");
    let paths: Vec<String> = stream
        .lines()
        .map(|line| {
            let v: Value = serde_json::from_str(line).expect("parse stream record");
            v["path"].as_str().expect("path string").to_owned()
        })
        .collect();

    let pos = |p: &str| {
        paths
            .iter()
            .position(|x| x == p)
            .unwrap_or_else(|| panic!("missing {p} in {paths:?}"))
    };
    let glyph_pos = paths
        .iter()
        .position(|p| p.starts_with("glyphs/"))
        .expect("glyph shard present");
    let kern_pos = pos("kerning/ltr.json");
    let fea_pos = pos("features/main.fea");

    assert_eq!(pos("font.json"), 0, "font.json must be emitted first");
    assert!(pos("DESIGN.md") < pos("style.json"));
    assert!(
        pos("style.json") < glyph_pos,
        "style.json must arrive before any glyph shard: {paths:?}"
    );
    assert!(glyph_pos < kern_pos, "glyphs before kerning: {paths:?}");
    assert!(kern_pos < fea_pos, "kerning before features: {paths:?}");
}

#[test]
fn p0_2_progressive_per_glyph_sse_upserts_overwrites_deletes_and_compacts() {
    let base = static_doc(BTreeMap::new());
    let font_val = serde_json::to_value(&base.font).unwrap();
    let style_val = serde_json::to_value(base.style.as_ref().unwrap()).unwrap();

    let mut h_draft = rect_glyph(80.0, 560.0, 620.0);
    h_draft.unicodes = vec!["U+0048".into()];
    let mut h_refined = rect_glyph(64.0, 616.0, 680.0);
    h_refined.unicodes = vec!["U+0048".into()];
    h_refined.status = GlyphStatus::NeedsReview;

    let mut o_draft = rect_glyph(44.0, 676.0, 720.0);
    o_draft.unicodes = vec!["U+004F".into()];

    let mut a_glyph = rect_glyph(40.0, 600.0, 640.0);
    a_glyph.unicodes = vec!["U+0041".into()];

    let lines = [
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "style.json", "data": style_val}),
        // Stream drafts progressively without any pre-existing shard line.
        json!({"path": "glyphs/latn-ascii.json#H", "data": h_draft}),
        json!({"path": "glyphs/latn-ascii.json#O", "data": o_draft}),
        // Later SSE event refines H (overwriting draft) and deletes O (null).
        json!({"path": "glyphs/latn-ascii.json#H", "data": h_refined}),
        json!({"path": "glyphs/latn-ascii.json#O", "data": Value::Null}),
        json!({"path": "glyphs/latn-ascii.json#A", "data": a_glyph}),
    ];
    let stream_text = lines
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";

    let tmp = tempfile::tempdir().expect("tempdir");
    let sse_path = tmp.path().join("live.lilufo.jsonl");
    std::fs::write(&sse_path, &stream_text).expect("write sse jsonl");

    let doc = load_jsonl(&sse_path).expect("load progressive SSE jsonl");
    assert_eq!(doc.glyphs.len(), 2);
    assert!(
        !doc.glyphs.contains_key("O"),
        "O should be deleted via null"
    );
    assert_eq!(doc.glyphs["H"].origin.width, 680.0);
    assert_eq!(doc.glyphs["H"].status, GlyphStatus::NeedsReview);
    assert_eq!(doc.glyphs["A"].origin.width, 640.0);

    // Compact back to canonical .lilufo directory and .lilufo.jsonl.
    let dir_out = tmp.path().join("compacted.lilufo");
    save_dir(&doc, &dir_out).expect("save_dir");
    let from_dir = load_path(&dir_out).expect("reload dir");
    assert_eq!(
        to_canonical_json(&doc).unwrap(),
        to_canonical_json(&from_dir).unwrap()
    );

    let jsonl_out = tmp.path().join("compacted.lilufo.jsonl");
    save_jsonl(&doc, &jsonl_out).expect("save_jsonl");
    let compacted_text = std::fs::read_to_string(&jsonl_out).unwrap();
    assert!(
        !compacted_text.contains('#'),
        "compacted jsonl should emit canonical block shards without fragment paths"
    );
    let from_compacted = load_jsonl(&jsonl_out).expect("reload compacted jsonl");
    assert_eq!(
        to_canonical_json(&doc).unwrap(),
        to_canonical_json(&from_compacted).unwrap()
    );

    // Multi-style fragment upserts work too.
    let multi_stream = [
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "styles/upright/style.json", "data": style_val}),
        json!({"path": "styles/italic/style.json", "data": style_val}),
        json!({"path": "styles/upright/glyphs/latn-ascii.json#H", "data": h_refined}),
        json!({"path": "styles/italic/glyphs/latn-ascii.json#H", "data": h_draft}),
    ]
    .iter()
    .map(|v| serde_json::to_string(v).unwrap())
    .collect::<Vec<_>>()
    .join("\n");
    let multi_doc = load_jsonl_str(&multi_stream).expect("load multi-style sse");
    assert_eq!(multi_doc.styles["upright"].glyphs["H"].origin.width, 680.0);
    assert_eq!(multi_doc.styles["italic"].glyphs["H"].origin.width, 620.0);

    // Duplicate glyph across two distinct shards is still rejected.
    let dup_stream = [
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "style.json", "data": style_val}),
        json!({"path": "glyphs/latn-ascii.json#H", "data": h_refined}),
        json!({"path": "glyphs/other.json#H", "data": h_draft}),
    ]
    .iter()
    .map(|v| serde_json::to_string(v).unwrap())
    .collect::<Vec<_>>()
    .join("\n");
    let dup_err = load_jsonl_str(&dup_stream).expect_err("duplicate across shards must fail");
    assert!(dup_err.contains("duplicate glyph"), "got: {dup_err}");

    // Malformed fragment paths fail cleanly.
    let bad_frag = [
        json!({"path": "font.json", "data": font_val}),
        json!({"path": "style.json", "data": style_val}),
        json!({"path": "glyphs/latn-ascii.json#", "data": h_refined}),
    ]
    .iter()
    .map(|v| serde_json::to_string(v).unwrap())
    .collect::<Vec<_>>()
    .join("\n");
    assert!(load_jsonl_str(&bad_frag).is_err());
}

// ---------------------------------------------------------------------------
// [P0-3] Executable Metrics Expressions (`lsb_expr`, `rsb_expr`, `width_expr`)
// ---------------------------------------------------------------------------

#[test]
fn p0_3_parse_metric_expr_grammar_and_rejects_invalid_syntax() {
    assert_eq!(
        parse_metric_expr("=64").unwrap(),
        MetricExpr::Constant(64.0)
    );
    assert_eq!(
        parse_metric_expr("=-12.5").unwrap(),
        MetricExpr::Constant(-12.5)
    );
    assert_eq!(
        parse_metric_expr("=H").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "H".into(),
                side: MetricRefSide::Same,
            },
            scale: 1.0,
            offset: 0.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=|H").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "H".into(),
                side: MetricRefSide::Opposite,
            },
            scale: 1.0,
            offset: 0.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=lsb").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::SelfMetric(MetricField::Lsb),
            scale: 1.0,
            offset: 0.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=H+12").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "H".into(),
                side: MetricRefSide::Same,
            },
            scale: 1.0,
            offset: 12.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=H-8").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "H".into(),
                side: MetricRefSide::Same,
            },
            scale: 1.0,
            offset: -8.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=o*0.9").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "o".into(),
                side: MetricRefSide::Same,
            },
            scale: 0.9,
            offset: 0.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=a-hira").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "a-hira".into(),
                side: MetricRefSide::Same,
            },
            scale: 1.0,
            offset: 0.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=a-hira-6").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "a-hira".into(),
                side: MetricRefSide::Same,
            },
            scale: 1.0,
            offset: -6.0,
        }
    );
    assert_eq!(
        parse_metric_expr("=zero.tnum.width").unwrap(),
        MetricExpr::ScaledRef {
            target: MetricRef::Glyph {
                name: "zero.tnum".into(),
                side: MetricRefSide::Explicit(MetricField::Width),
            },
            scale: 1.0,
            offset: 0.0,
        }
    );

    for bad in [
        "H", "=", "=|", "=H+", "=H-", "=H/0", "=H*abc", "==H", "=H - bad",
    ] {
        assert!(
            parse_metric_expr(bad).is_err(),
            "expected syntax error for {bad:?}"
        );
    }
}

#[test]
fn p0_3_validate_detects_syntax_unknown_glyph_cycles_and_drift() {
    // 1. Invalid syntax + unknown glyph + opposite-side in width_expr.
    let mut bad_g = rect_glyph(60.0, 560.0, 620.0);
    bad_g.origin.lsb_expr = Some("=MissingGlyph".into());
    bad_g.origin.rsb_expr = Some("H+12".into());
    bad_g.origin.width_expr = Some("=|bad".into());
    let doc = static_doc(BTreeMap::from([("bad".into(), bad_g)]));
    let report = validate(&doc);
    assert!(!report.ok);
    let invalid_count = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error && d.code == "invalid_metric_expr")
        .count();
    assert_eq!(invalid_count, 3, "got: {:?}", report.diagnostics);

    // 2. Cycles: direct self-cycle (`lsb_expr: "=lsb"`) and mutual 2-glyph cycle (`A <-> B`).
    let mut a = rect_glyph(60.0, 560.0, 620.0);
    a.origin.lsb_expr = Some("=B".into());
    let mut b = rect_glyph(60.0, 560.0, 620.0);
    b.origin.lsb_expr = Some("=A".into());
    let mut c = rect_glyph(60.0, 560.0, 620.0);
    c.origin.lsb_expr = Some("=lsb".into());
    let mut cyc_doc = static_doc(BTreeMap::from([
        ("A".into(), a),
        ("B".into(), b),
        ("C".into(), c),
    ]));
    let cyc_report = validate(&cyc_doc);
    assert!(!cyc_report.ok);
    let cycle_diags: Vec<_> = cyc_report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error && d.code == "metric_expr_cycle")
        .collect();
    assert_eq!(cycle_diags.len(), 3, "got: {:?}", cyc_report.diagnostics);

    // Atomicity: sync_metric_expressions fails on cycle without mutating glyphs.
    let before = cyc_doc.glyphs.clone();
    assert!(sync_metric_expressions(&mut cyc_doc.glyphs).is_err());
    assert_eq!(cyc_doc.glyphs, before);

    // 3. Drift warning (> 1.0u warns; <= 1.0u stays clean).
    let h = rect_glyph(64.0, 616.0, 680.0);
    let mut n_ok = rect_glyph(64.8, 564.8, 628.8); // lsb=64.8 (0.8u drift <= 1.0u), rsb=64
    n_ok.origin.lsb_expr = Some("=H".into());
    n_ok.origin.rsb_expr = Some("=H".into());
    let mut n_drift = rect_glyph(72.0, 572.0, 660.0); // lsb=72 (8u drift), rsb=88 (24u drift)
    n_drift.origin.lsb_expr = Some("=H".into());
    n_drift.origin.rsb_expr = Some("=H".into());
    let drift_doc = static_doc(BTreeMap::from([
        ("H".into(), h),
        ("N_ok".into(), n_ok),
        ("N_drift".into(), n_drift),
    ]));
    let drift_report = validate(&drift_doc);
    assert!(drift_report.ok, "drift is a warning, not an error");
    let drift_warnings: Vec<_> = drift_report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning && d.code == "metric_expr_drift")
        .collect();
    assert_eq!(
        drift_warnings.len(),
        2,
        "got: {:?}",
        drift_report.diagnostics
    );
    assert!(drift_warnings.iter().all(|d| d.path.contains("N_drift")));
}

#[test]
fn p0_3_sync_metric_expressions_evaluates_dag_and_eliminates_drift() {
    // Symmetric H: lsb=64, rsb=lsb -> shifts x from [80..580] to [64..564], width=628.
    let mut h = rect_glyph(80.0, 580.0, 700.0);
    h.origin.lsb_expr = Some("=64".into());
    h.origin.rsb_expr = Some("=lsb".into());

    // N depends on H's lsb and opposite-side |H (H's lsb in rsb_expr -> 64).
    let mut n = rect_glyph(100.0, 600.0, 650.0);
    n.origin.lsb_expr = Some("=H".into());
    n.origin.rsb_expr = Some("=|H".into());

    // Round o: lsb=40, rsb=40 (width=580, x=[40..540]).
    let o = rect_glyph(40.0, 540.0, 580.0);

    // B: lsb = H + 12 (76), rsb = o * 0.9 (36). Ink width = 450 -> x=[76..526], width=562.
    let mut b = rect_glyph(50.0, 500.0, 550.0);
    b.origin.lsb_expr = Some("=H+12".into());
    b.origin.rsb_expr = Some("=o*0.9".into());

    // Tabular figures: one matches zero's advance width (600) without moving contours.
    let zero = rect_glyph(50.0, 550.0, 600.0);
    let mut one = rect_glyph(140.0, 360.0, 480.0);
    one.origin.width_expr = Some("=zero".into());

    // Space: empty glyph deriving width from H's synced width (628 * 0.5 = 314).
    let mut space = empty_glyph(200.0);
    space.origin.width_expr = Some("=H*0.5".into());

    // Composite referencing H: should not double-shift when H shifts.
    let mut h_comp = empty_glyph(700.0);
    h_comp.category = Some("letter".into());
    h_comp.origin.components.push(VarcComponent {
        id: "base".into(),
        base: "H".into(),
        translate: [0.0, 0.0],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: None,
        location: BTreeMap::new(),
        glyf_flags: vec![],
    });
    h_comp.origin.lsb_expr = Some("=H".into());
    h_comp.origin.rsb_expr = Some("=H".into());

    let mut doc = static_doc(BTreeMap::from([
        ("B".into(), b),
        ("H".into(), h),
        ("H_comp".into(), h_comp),
        ("N".into(), n),
        ("o".into(), o),
        ("one".into(), one),
        ("space".into(), space),
        ("zero".into(), zero),
    ]));

    // Before sync, validation flags metric_expr_drift warnings.
    let pre = validate(&doc);
    assert!(pre.ok);
    assert!(
        pre.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Warning && d.code == "metric_expr_drift")
    );

    let sync_rep = sync_document_metric_expressions(&mut doc, None).expect("sync metrics");
    assert_eq!(sync_rep.evaluated_fields, 10);
    assert!(!sync_rep.updated_glyphs.is_empty());

    // Verify exact synced coordinates, anchors, and widths.
    assert_eq!(glyph_x_bounds(&doc.glyphs, "H"), Some((64.0, 564.0)));
    assert_eq!(doc.glyphs["H"].origin.width, 628.0);
    assert_eq!(doc.glyphs["H"].origin.anchors["top"][0], 314.0);

    assert_eq!(glyph_x_bounds(&doc.glyphs, "N"), Some((64.0, 564.0)));
    assert_eq!(doc.glyphs["N"].origin.width, 628.0);

    assert_eq!(glyph_x_bounds(&doc.glyphs, "B"), Some((76.0, 526.0)));
    assert_eq!(doc.glyphs["B"].origin.width, 562.0);

    assert_eq!(glyph_x_bounds(&doc.glyphs, "one"), Some((140.0, 360.0)));
    assert_eq!(doc.glyphs["one"].origin.width, 600.0);

    assert_eq!(doc.glyphs["space"].origin.width, 314.0);

    // Composite H_comp stayed aligned with shifted H (no double shift!).
    assert_eq!(glyph_x_bounds(&doc.glyphs, "H_comp"), Some((64.0, 564.0)));
    assert_eq!(doc.glyphs["H_comp"].origin.width, 628.0);
    assert_eq!(doc.glyphs["H_comp"].origin.components[0].translate[0], 0.0);

    // After sync, validation passes with ZERO errors and ZERO warnings!
    let post = validate(&doc);
    assert!(post.ok, "unexpected errors: {:?}", post.diagnostics);
    assert!(
        post.diagnostics.is_empty(),
        "expected 0 warnings after sync, got: {:?}",
        post.diagnostics
    );
}

#[test]
fn p0_3_opposite_side_asymmetric_glyph_and_cubic_exact_extrema() {
    // Asymmetric P: lsb = 60, rsb = 30 (x: [60..510], width: 540).
    let p = rect_glyph(60.0, 510.0, 540.0);

    // Q reads opposite side of P: lsb = |P -> P.rsb (30), rsb = |P -> P.lsb (60).
    let mut q = rect_glyph(100.0, 500.0, 600.0);
    q.origin.lsb_expr = Some("=|P".into());
    q.origin.rsb_expr = Some("=|P".into());

    // Cubic oval whose off-curve handles sit at x=50 and x=550, while exact curve extrema sit
    // at x=40 (on-curve) and x=540 (on-curve) — verifies kurbo exact bounding box.
    let mut oval = empty_glyph(580.0);
    oval.category = Some("letter".into());
    oval.origin.contours.push(Contour {
        id: "outer".into(),
        role: ContourRole::Outer,
        parent: None,
        winding: Winding::Ccw,
        stroke: None,
        segments: vec![
            Segment::Move {
                id: "bottom".into(),
                to: [290.0, 0.0],
                attrs: None,
            },
            Segment::Cubic {
                id: "right".into(),
                c1: [430.0, 0.0],
                c2: [540.0, 110.0],
                to: [540.0, 250.0],
                attrs: None,
            },
            Segment::Cubic {
                id: "top".into(),
                c1: [540.0, 390.0],
                c2: [430.0, 500.0],
                to: [290.0, 500.0],
                attrs: None,
            },
            Segment::Cubic {
                id: "left".into(),
                c1: [150.0, 500.0],
                c2: [40.0, 390.0],
                to: [40.0, 250.0],
                attrs: None,
            },
            Segment::CloseCubic {
                c1: [40.0, 110.0],
                c2: [150.0, 0.0],
            },
        ],
    });
    oval.origin.lsb_expr = Some("=|P".into()); // P.rsb = 30 -> shift by -10 to [30..530]
    oval.origin.rsb_expr = Some("=lsb".into()); // rsb = 30 -> width = 560

    let mut doc = static_doc(BTreeMap::from([
        ("P".into(), p),
        ("Q".into(), q),
        ("oval".into(), oval),
    ]));
    sync_document_metric_expressions(&mut doc, None).expect("sync asymmetric + cubic");

    assert_eq!(glyph_x_bounds(&doc.glyphs, "Q"), Some((30.0, 430.0)));
    assert_eq!(doc.glyphs["Q"].origin.width, 490.0); // 430 + 60 (P.lsb)

    let (ox0, ox1) = glyph_x_bounds(&doc.glyphs, "oval").expect("oval bounds");
    assert!((ox0 - 30.0).abs() < 1e-6, "expected oval x0=30, got {ox0}");
    assert!(
        (ox1 - 530.0).abs() < 1e-6,
        "expected oval x1=530, got {ox1}"
    );
    assert!((doc.glyphs["oval"].origin.width - 560.0).abs() < 1e-6);

    let report = validate(&doc);
    assert!(report.ok);
    assert!(
        report.diagnostics.is_empty(),
        "got: {:?}",
        report.diagnostics
    );
}
