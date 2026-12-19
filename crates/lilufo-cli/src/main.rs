//! `lilufo` command-line tool for validating, formatting, splitting, packing, evaluating HOI,
//! calibrating specimen coordinates, and generating JSON Schemas.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, ExitCode};

use clap::{Parser, Subcommand};
use lilufo::model::EditBatch;
use lilufo::{
    ApplyOptions, apply_ops, document_json_schema, evaluate_glyph, export_designspace, load_path,
    ops_json_schema, save_dir, save_jsonl, save_single_file, stamp_hashes, to_canonical_json,
    validate,
};

#[derive(Parser)]
#[command(
    name = "lilufo",
    version,
    about = "Language-Model & Interpolation-Optimized Little Unified Font Object CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate a .lilufo/, .lilufo.json, or .lilufo.jsonl font source.
    Check {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Format into normative canonical JSON and refresh SHA-256 content hashes.
    Fmt {
        path: PathBuf,
        #[arg(long)]
        check: bool,
    },
    /// Split a single-file .lilufo.json (or .lilufo.jsonl) into a block-sharded .lilufo/ directory.
    Split {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Pack a .lilufo/ directory into a single .lilufo.json or streaming .lilufo.jsonl bundle.
    Pack {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Evaluate a glyph at arbitrary axis coordinates (including sparse deltas & HOI trajectories).
    Eval {
        path: PathBuf,
        #[arg(long)]
        glyph: String,
        #[arg(long)]
        style: Option<String>,
        /// Comma-separated coordinates, e.g. `wght=550,opsz=8`.
        #[arg(long, default_value = "")]
        at: String,
        #[arg(long)]
        svg: bool,
    },
    /// Apply a hash-guarded semantic EditBatch JSON (directly if authorized, or as a proposal).
    Apply {
        path: PathBuf,
        #[arg(long)]
        ops: PathBuf,
        #[arg(long)]
        as_proposal: Option<String>,
        #[arg(long, default_value = "lilufo-cli")]
        author: String,
        #[arg(long, default_value = "")]
        rationale: String,
        #[arg(long)]
        user_approved: bool,
    },
    /// Lower a lilufo source into a DesignSpace 5 + UFO 3 directory (resolving sparse deltas & HOI).
    ExportDesignspace {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        style: Option<String>,
    },
    /// Compile a lilufo source directly into a variable/static OpenType `.ttf` via `fontc`.
    Compile {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        style: Option<String>,
        /// Path to the `fontc` executable (defaults to `fontc` on PATH).
        #[arg(long, default_value = "fontc")]
        fontc: PathBuf,
        /// Optional directory to keep the lowered DesignSpace + UFO intermediates for inspection.
        #[arg(long)]
        keep_designspace: Option<PathBuf>,
    },
    /// Emit JSON Schemas (`lilufo-document.schema.json` and `lilufo-ops.schema.json`).
    Schema {
        #[arg(short, long)]
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Check { path, json } => {
            let doc = load_path(&path)?;
            let report = validate(&doc);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "{}: {} ({} glyphs, {} samples, {} HOI trajectories, {} specimen crops; grid: {} struct / {} opt / {} off)",
                    path.display(),
                    if report.ok { "OK" } else { "FAILED" },
                    report.glyph_count,
                    report.sample_count,
                    report.trajectory_count,
                    report.specimen_evidence_count,
                    report.grid_stats.structure_points,
                    report.grid_stats.optical_points,
                    report.grid_stats.off_grid_points,
                );
                for diag in &report.diagnostics {
                    println!(
                        "  [{:?}] {} ({}): {}",
                        diag.severity, diag.code, diag.path, diag.message
                    );
                }
            }
            if !report.ok {
                return Err("validation failed".into());
            }
            Ok(())
        }
        Command::Fmt { path, check } => {
            let mut doc = load_path(&path)?;
            stamp_hashes(&mut doc)?;
            if path.is_dir() {
                if check {
                    let tmp = std::env::temp_dir()
                        .join(format!("lilufo-fmt-check-{}", std::process::id()));
                    let _ = fs::remove_dir_all(&tmp);
                    save_dir(&doc, &tmp)?;
                    let diff = dirs_differ(&path, &tmp)?;
                    let _ = fs::remove_dir_all(&tmp);
                    if diff {
                        return Err(format!("{} is not in canonical form", path.display()));
                    }
                } else {
                    save_dir(&doc, &path)?;
                }
            } else {
                let formatted = to_canonical_json(&doc)?;
                if check {
                    let existing = fs::read_to_string(&path).map_err(|e| e.to_string())?;
                    if existing != formatted {
                        return Err(format!("{} is not in canonical form", path.display()));
                    }
                } else {
                    fs::write(&path, formatted).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
        Command::Split { input, out } => {
            let mut doc = load_path(&input)?;
            stamp_hashes(&mut doc)?;
            save_dir(&doc, &out)?;
            println!("split {} -> {}", input.display(), out.display());
            Ok(())
        }
        Command::Pack { input, out } => {
            let mut doc = load_path(&input)?;
            stamp_hashes(&mut doc)?;
            if out
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                save_jsonl(&doc, &out)?;
            } else {
                save_single_file(&doc, &out)?;
            }
            println!("packed {} -> {}", input.display(), out.display());
            Ok(())
        }
        Command::Eval {
            path,
            glyph,
            style,
            at,
            svg,
        } => {
            let doc = load_path(&path)?;
            let coords = parse_coords(&at)?;
            let evaluated = evaluate_glyph(&doc, style.as_deref(), &glyph, &coords)?;
            if svg {
                println!("{}", evaluated.to_svg_d());
            } else {
                println!(
                    "glyph={} width={} contours={} anchors={}",
                    glyph,
                    evaluated.width,
                    evaluated.contours.len(),
                    evaluated.anchors.len()
                );
                for c in &evaluated.contours {
                    println!("  contour {} ({} nodes):", c.id, c.nodes.len());
                    for (nid, pt) in &c.nodes {
                        println!("    {}.{}: [{:.2}, {:.2}]", c.id, nid, pt[0], pt[1]);
                    }
                }
            }
            Ok(())
        }
        Command::Apply {
            path,
            ops,
            as_proposal,
            author,
            rationale,
            user_approved,
        } => {
            let mut doc = load_path(&path)?;
            let ops_text =
                fs::read_to_string(&ops).map_err(|e| format!("{}: {e}", ops.display()))?;
            let batch: EditBatch = serde_json::from_str(&ops_text).map_err(|e| e.to_string())?;
            let hash = apply_ops(
                &mut doc,
                &batch,
                &ApplyOptions {
                    as_proposal,
                    author,
                    rationale,
                    user_approved,
                },
            )?;
            if path.is_dir() {
                save_dir(&doc, &path)?;
            } else {
                save_single_file(&doc, &path)?;
            }
            println!("applied batch; sha256={hash}");
            Ok(())
        }
        Command::ExportDesignspace { input, out, style } => {
            let doc = load_path(&input)?;
            let report = export_designspace(&doc, style.as_deref(), &out)?;
            println!(
                "exported {} ({} masters, {} HOI peaks, {} glyphs)",
                report.designspace_path.display(),
                report.master_count,
                report.hoi_peak_count,
                report.glyph_count
            );
            Ok(())
        }
        Command::Compile {
            input,
            out,
            style,
            fontc,
            keep_designspace,
        } => {
            let doc = load_path(&input)?;
            let temp_dir = keep_designspace.clone().unwrap_or_else(|| {
                std::env::temp_dir().join(format!("lilufo-compile-{}", std::process::id()))
            });
            if keep_designspace.is_none() {
                let _ = fs::remove_dir_all(&temp_dir);
            }
            let report = export_designspace(&doc, style.as_deref(), &temp_dir)?;
            if let Some(parent) = out.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let status = ProcessCommand::new(&fontc)
                .arg(&report.designspace_path)
                .arg("--output-file")
                .arg(&out)
                .status()
                .map_err(|e| format!("failed to launch {}: {e}", fontc.display()))?;
            if keep_designspace.is_none() {
                let _ = fs::remove_dir_all(&temp_dir);
            }
            if !status.success() {
                return Err(format!("fontc exited with status {status}"));
            }
            println!(
                "compiled {} -> {} ({} masters, {} HOI peaks, {} glyphs)",
                input.display(),
                out.display(),
                report.master_count,
                report.hoi_peak_count,
                report.glyph_count
            );
            Ok(())
        }
        Command::Schema { out } => {
            fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            let doc_schema =
                serde_json::to_string_pretty(&document_json_schema()).map_err(|e| e.to_string())?;
            let ops_schema =
                serde_json::to_string_pretty(&ops_json_schema()).map_err(|e| e.to_string())?;
            fs::write(
                out.join("lilufo-document.schema.json"),
                format!("{doc_schema}\n"),
            )
            .map_err(|e| e.to_string())?;
            fs::write(
                out.join("lilufo-ops.schema.json"),
                format!("{ops_schema}\n"),
            )
            .map_err(|e| e.to_string())?;
            println!("wrote schemas into {}", out.display());
            Ok(())
        }
    }
}

fn parse_coords(input: &str) -> Result<BTreeMap<String, f64>, String> {
    let mut map = BTreeMap::new();
    for pair in input.split(',').filter(|s| !s.trim().is_empty()) {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| format!("expected axis=value pair, got {pair:?}"))?;
        let val: f64 = v
            .trim()
            .parse()
            .map_err(|_| format!("invalid number {v:?} for axis {k:?}"))?;
        map.insert(k.trim().to_owned(), val);
    }
    Ok(map)
}

fn dirs_differ(a: &std::path::Path, b: &std::path::Path) -> Result<bool, String> {
    let mut files_a = BTreeMap::new();
    let mut files_b = BTreeMap::new();
    collect_files(a, a, &mut files_a)?;
    collect_files(b, b, &mut files_b)?;
    Ok(files_a != files_b)
}

fn collect_files(
    root: &std::path::Path,
    cur: &std::path::Path,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    for entry in fs::read_dir(cur).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .into_owned();
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            out.insert(rel, bytes);
        }
    }
    Ok(())
}
