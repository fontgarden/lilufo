use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lilufo::canonical::{sha256_bytes_hex, to_canonical_json};
use lilufo::evaluate::evaluate_glyph;
use lilufo::io::{load_path, save_dir, save_jsonl, save_single_file};
use lilufo::validate::{Severity, validate};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn all_spec_and_demo_examples_validate_cleanly_and_roundtrip() {
    let root = repo_root();
    let targets = [
        root.join("spec/examples/minimal.lilufo.json"),
        root.join("examples/01-hoi-kinetic.lilufo.json"),
        root.join("examples/02-dormant-rescue.lilufo"),
        root.join("examples/03-enormous-revival.lilufo"),
        root.join("examples/04-neogrotesk-a.lilufo"),
    ];

    let tmp = tempfile::tempdir().expect("tempdir");

    for (idx, path) in targets.iter().enumerate() {
        let doc =
            load_path(path).unwrap_or_else(|e| panic!("failed to load {}: {e}", path.display()));
        let report = validate(&doc);
        assert!(
            report.ok,
            "{} failed validation: {:?}",
            path.display(),
            report.diagnostics
        );
        let warnings: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
            .collect();
        assert!(
            warnings.is_empty(),
            "{} produced unexpected warnings: {warnings:?}",
            path.display()
        );
        assert_eq!(
            report.grid_stats.off_grid_points,
            0,
            "{} had off-grid points",
            path.display()
        );

        let baseline = to_canonical_json(&doc).expect("canonical json");

        let dir_out = tmp.path().join(format!("roundtrip_{idx}.lilufo"));
        save_dir(&doc, &dir_out).expect("save_dir");
        let from_dir = load_path(&dir_out).expect("load dir");
        assert_eq!(
            baseline,
            to_canonical_json(&from_dir).expect("canonical from dir"),
            "directory roundtrip drifted for {}",
            path.display()
        );

        let single_out = tmp.path().join(format!("roundtrip_{idx}.lilufo.json"));
        save_single_file(&doc, &single_out).expect("save_single_file");
        let from_single = load_path(&single_out).expect("load single");
        assert_eq!(
            baseline,
            to_canonical_json(&from_single).expect("canonical from single"),
            "single-file roundtrip drifted for {}",
            path.display()
        );

        let stream_out = tmp.path().join(format!("roundtrip_{idx}.lilufo.jsonl"));
        save_jsonl(&doc, &stream_out).expect("save_jsonl");
        let from_stream = load_path(&stream_out).expect("load jsonl");
        assert_eq!(
            baseline,
            to_canonical_json(&from_stream).expect("canonical from jsonl"),
            "jsonl roundtrip drifted for {}",
            path.display()
        );
    }
}

#[test]
fn hoi_kinetic_example_preserves_circular_arc_radius_and_cubic_lift() {
    let path = repo_root().join("examples/01-hoi-kinetic.lilufo.json");
    let doc = load_path(&path).expect("load 01-hoi-kinetic");

    let loc_mid = BTreeMap::from([("wght".into(), 550.0), ("opsz".into(), 14.0)]);
    let o_mid = evaluate_glyph(&doc, None, "o", &loc_mid).expect("eval o");
    let outer = o_mid
        .contours
        .iter()
        .find(|c| c.id == "outer")
        .expect("outer contour");
    assert!(
        (outer.nodes["right"][1] - 272.25).abs() < 1e-6,
        "expected chord-frame cubic lift to y=272.25, got {}",
        outer.nodes["right"][1]
    );

    let loc_rot = BTreeMap::from([("ROT1".into(), 45.0)]);
    let plus_45 = evaluate_glyph(&doc, None, "plus", &loc_rot).expect("eval plus");
    let bar = plus_45
        .contours
        .iter()
        .find(|c| c.id == "bar")
        .expect("bar contour");
    let pivot = [320.0_f64, 320.0_f64];
    let expected_radius = ((80.0_f64 - 320.0).powi(2) + (280.0_f64 - 320.0).powi(2)).sqrt();
    for corner in ["bl", "br", "tl", "tr"] {
        let p = bar.nodes[corner];
        let r = ((p[0] - pivot[0]).powi(2) + (p[1] - pivot[1]).powi(2)).sqrt();
        assert!(
            (r - expected_radius).abs() < 1e-4,
            "corner {corner} radius {r} diverged from {expected_radius}"
        );
    }
}

#[test]
fn dormant_rescue_example_preserves_multi_style_and_production_baseline() {
    let path = repo_root().join("examples/02-dormant-rescue.lilufo");
    let doc = load_path(&path).expect("load 02-dormant-rescue");

    assert!(doc.styles.contains_key("upright"));
    assert!(doc.styles.contains_key("italic"));
    assert!(
        doc.proofs
            .as_ref()
            .and_then(|p| p.production_baseline.as_ref())
            .is_some()
    );
    assert!(!doc.font.migrated_vendor_data.is_empty());
    assert!(
        doc.features
            .as_ref()
            .is_some_and(|f| !f.generated.is_empty())
    );
}

#[test]
fn enormous_revival_assets_match_verified_sha256_and_size() {
    let dir = repo_root().join("examples/03-enormous-revival.lilufo");
    let doc = load_path(&dir).expect("load 03-enormous-revival");

    assert!(!doc.font.assets.is_empty());
    for (name, asset) in &doc.font.assets {
        let asset_path = dir.join(&asset.uri);
        let bytes = std::fs::read(&asset_path)
            .unwrap_or_else(|e| panic!("missing asset {name} at {}: {e}", asset_path.display()));
        assert_eq!(bytes.len() as u64, asset.size, "asset {name} size mismatch");
        assert_eq!(
            sha256_bytes_hex(&bytes),
            asset.sha256,
            "asset {name} sha256 mismatch"
        );
    }

    let specimens = doc.specimens.as_ref().expect("specimens.json");
    let sheet = specimens
        .sheets
        .get("enormous_1890")
        .expect("enormous_1890 sheet");
    assert_eq!(sheet.lines.len(), 2);
    assert!(doc.glyphs.contains_key("_part.serif_foot"));
    assert_eq!(doc.glyphs["O"].evidence.len(), 3);
}
