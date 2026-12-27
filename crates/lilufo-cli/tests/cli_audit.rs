use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use lilufo::canonical::sha256_short;
use lilufo::io::{load_jsonl, load_path, save_jsonl};
use lilufo::model::{EditBatch, EditOp};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn audit_16_cli_fmt_check_handles_assets_dir_and_apply_preserves_jsonl() {
    let bin = env!("CARGO_BIN_EXE_lilufo");

    // 1. `lilufo fmt --check` on a directory package containing `assets/` (`03-enormous-revival.lilufo`)
    //    must succeed cleanly instead of failing on unmanaged binary assets.
    let revival_dir = repo_root().join("examples/03-enormous-revival.lilufo");
    assert!(revival_dir.join("assets").is_dir());
    let out = Command::new(bin)
        .args(["fmt", "--check"])
        .arg(&revival_dir)
        .output()
        .expect("run lilufo fmt --check");
    assert!(
        out.status.success(),
        "lilufo fmt --check failed on package with assets/: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. `lilufo apply` on a `.lilufo.jsonl` file must write back `.lilufo.jsonl` (not single-file JSON).
    let tmp = tempfile::tempdir().expect("tempdir");
    let doc = load_path(&repo_root().join("spec/examples/minimal.lilufo.json")).expect("load");
    let jsonl_path = tmp.path().join("Minimal.lilufo.jsonl");
    save_jsonl(&doc, &jsonl_path).expect("save_jsonl");

    let base_sha = sha256_short(&doc.glyphs["o"].origin).expect("sha");
    let batch = EditBatch {
        style: None,
        glyph: "o".into(),
        target: "origin".into(),
        base_sha256: base_sha,
        ops: vec![EditOp::SetMetrics {
            lsb_delta: 0.0,
            rsb_delta: 12.0,
            width: None,
        }],
    };
    let ops_path = tmp.path().join("patch.json");
    fs::write(&ops_path, serde_json::to_string_pretty(&batch).unwrap()).unwrap();

    let apply_out = Command::new(bin)
        .arg("apply")
        .arg(&jsonl_path)
        .arg("--ops")
        .arg(&ops_path)
        .arg("--user-approved")
        .output()
        .expect("run lilufo apply");
    assert!(
        apply_out.status.success(),
        "lilufo apply failed: stdout={} stderr={}",
        String::from_utf8_lossy(&apply_out.stdout),
        String::from_utf8_lossy(&apply_out.stderr)
    );

    // Reload strictly as JSONL and verify the metric edit persisted in JSONL format.
    let reloaded = load_jsonl(&jsonl_path).expect("output must still be valid .lilufo.jsonl");
    assert_eq!(
        reloaded.glyphs["o"].origin.width,
        doc.glyphs["o"].origin.width + 12.0
    );
}
