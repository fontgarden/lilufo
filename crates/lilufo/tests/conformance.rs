use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lilufo::evaluate::evaluate_glyph;
use lilufo::io::{load_path, shard_for_glyph};
use lilufo::model::{Glyph, GlyphStatus, LocationSpec, OriginSample, ShardingPolicy};
use lilufo::validate::{Severity, validate};
use serde::Deserialize;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

#[derive(Deserialize)]
struct GoldenSuite {
    source: String,
    tolerance: f64,
    vectors: Vec<GoldenVector>,
}

#[derive(Deserialize)]
struct GoldenVector {
    id: String,
    glyph: String,
    at: BTreeMap<String, f64>,
    width: f64,
    nodes: BTreeMap<String, [f64; 2]>,
}

#[test]
fn conformance_invalid_fixtures_fail_with_expected_diagnostic_codes() {
    let invalid_dir = repo_root().join("conformance/invalid");
    let mut entries: Vec<PathBuf> = fs::read_dir(&invalid_dir)
        .expect("read conformance/invalid")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    entries.sort();
    assert!(
        !entries.is_empty(),
        "expected invalid conformance fixtures in {}",
        invalid_dir.display()
    );

    for path in entries {
        let stem = path
            .file_name()
            .and_then(|s| s.to_str())
            .expect("filename")
            .strip_suffix(".lilufo.json")
            .expect("expected *.lilufo.json");
        let doc = load_path(&path)
            .unwrap_or_else(|e| panic!("fixture {} should parse as JSON: {e}", path.display()));
        let report = validate(&doc);
        assert!(
            !report.ok,
            "invalid fixture {} unexpectedly passed validation",
            path.display()
        );
        let has_expected_code = report
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.code == stem);
        assert!(
            has_expected_code,
            "fixture {} expected error code {:?}, got {:?}",
            path.display(),
            stem,
            report.diagnostics
        );
    }
}

#[test]
fn conformance_golden_hoi_evaluation_vectors_match() {
    let root = repo_root();
    let text = fs::read_to_string(root.join("conformance/golden/hoi-vectors.json"))
        .expect("read golden hoi-vectors.json");
    let suite: GoldenSuite = serde_json::from_str(&text).expect("parse hoi-vectors.json");
    let doc = load_path(&root.join(&suite.source)).expect("load golden source");

    for vec_case in &suite.vectors {
        let eval = evaluate_glyph(&doc, None, &vec_case.glyph, &vec_case.at)
            .unwrap_or_else(|e| panic!("vector {} failed: {e}", vec_case.id));
        assert!(
            (eval.width - vec_case.width).abs() <= suite.tolerance,
            "vector {} width expected {}, got {}",
            vec_case.id,
            vec_case.width,
            eval.width
        );
        for (addr, &[ex, ey]) in &vec_case.nodes {
            let (cid, nid) = addr.split_once('.').expect("contour.node");
            let contour = eval
                .contours
                .iter()
                .find(|c| c.id == cid)
                .unwrap_or_else(|| panic!("vector {} missing contour {cid}", vec_case.id));
            let [ax, ay] = contour.nodes[nid];
            assert!(
                (ax - ex).abs() <= suite.tolerance && (ay - ey).abs() <= suite.tolerance,
                "vector {} node {addr}: expected [{ex}, {ey}], got [{ax}, {ay}]",
                vec_case.id
            );
        }
    }
}

#[derive(Deserialize)]
struct ShardRoutingSuite {
    cases: Vec<ShardRoutingCase>,
}

#[derive(Deserialize)]
struct ShardRoutingCase {
    id: String,
    #[serde(default)]
    policy: ShardingPolicy,
    name: String,
    #[serde(default)]
    unicodes: Vec<String>,
    #[serde(default)]
    script: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default = "default_true")]
    export: bool,
    expected: String,
}

fn default_true() -> bool {
    true
}

#[test]
fn conformance_golden_shard_routing_matches_spec_6_2() {
    let root = repo_root();
    let text = fs::read_to_string(root.join("conformance/golden/shard-routing.json"))
        .expect("read golden shard-routing.json");
    let suite: ShardRoutingSuite = serde_json::from_str(&text).expect("parse shard-routing.json");
    assert!(
        suite.cases.len() >= 50,
        "expected comprehensive shard-routing vectors"
    );

    for case in &suite.cases {
        let glyph = Glyph {
            unicodes: case.unicodes.clone(),
            variation_sequences: vec![],
            production_name: None,
            script: case.script.clone(),
            category: case.category.clone(),
            opentype_category: None,
            export: case.export,
            sort_key: None,
            status: GlyphStatus::Draft,
            mark_color: None,
            note: None,
            local_axes: vec![],
            origin: OriginSample {
                at: LocationSpec::Coords(BTreeMap::new()),
                sha256: None,
                width: 500.0,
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
            evidence: vec![],
            proposals: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };
        let actual = shard_for_glyph(&case.name, &glyph, case.policy);
        assert_eq!(
            actual, case.expected,
            "shard-routing case {:?} (name={:?}, unicodes={:?}, script={:?}, category={:?}, export={}, policy={:?})",
            case.id, case.name, case.unicodes, case.script, case.category, case.export, case.policy
        );
    }
}
