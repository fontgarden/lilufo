//! `lilufo` command-line tool for validating, formatting, splitting, packing, evaluating HOI,
//! calibrating specimen coordinates, and generating JSON Schemas.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, ExitCode};

use clap::{Parser, Subcommand, ValueEnum};
use lilufo::model::{EditBatch, HoiCompileMode, ProductionBaseline};
use lilufo::{
    ApplyOptions, ShapingCaptureRequest, VerifyOptions, apply_ops,
    capture_production_baseline_with_shaping, document_json_schema, evaluate_glyph,
    export_designspace_with_mode, load_path, ops_json_schema, parse_codepoint, save_dir,
    save_jsonl, save_single_file, stamp_hashes, sync_document_metric_expressions,
    to_canonical_json, validate, verify_binary_against_baseline,
};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliHoiMode {
    SampledGvar,
    Avar2Polynomial,
    Avar2Basis,
    Dual,
}

impl From<CliHoiMode> for HoiCompileMode {
    fn from(m: CliHoiMode) -> Self {
        match m {
            CliHoiMode::SampledGvar => Self::SampledGvar,
            CliHoiMode::Avar2Polynomial => Self::Avar2Polynomial,
            CliHoiMode::Avar2Basis => Self::Avar2Basis,
            CliHoiMode::Dual => Self::Dual,
        }
    }
}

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
    /// Lower a lilufo source into a DesignSpace 5/5.1 + UFO 3 directory (sampled_gvar or avar2_polynomial).
    ExportDesignspace {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        style: Option<String>,
        /// HOI lowering mode (`sampled-gvar`, `avar2-polynomial`, `avar2-basis`, or `dual`).
        #[arg(long, value_enum, default_value_t = CliHoiMode::SampledGvar)]
        hoi_mode: CliHoiMode,
    },
    /// Compile a lilufo source directly into a variable/static OpenType `.ttf` via `fontc` / `fontmake`.
    Compile {
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        style: Option<String>,
        /// HOI lowering mode (`sampled-gvar`, `avar2-polynomial`, `avar2-basis`, or `dual`).
        #[arg(long, value_enum, default_value_t = CliHoiMode::SampledGvar)]
        hoi_mode: CliHoiMode,
        /// Path to the `fontc` executable (used for `sampled-gvar`).
        #[arg(long, default_value = "fontc")]
        fontc: PathBuf,
        /// Path to the `fontmake` executable (used for `avar2-polynomial` OpenType `avar` v2 emission).
        #[arg(long, default_value = "fontmake")]
        fontmake: PathBuf,
        /// Optional directory to keep the lowered DesignSpace + UFO intermediates for inspection.
        #[arg(long)]
        keep_designspace: Option<PathBuf>,
    },
    /// Verify a compiled `.ttf`/`.otf` binary against a locked `production-baseline.json` (Surgical Hotfix Mode).
    Verify {
        /// Path to the compiled OpenType binary (`.ttf` / `.otf`).
        binary: PathBuf,
        /// Path to `proofs/production-baseline.json` (or a `.lilufo` source containing one).
        #[arg(long)]
        baseline: PathBuf,
        /// Optional `.lilufo` source used to resolve `@bookmark` locations in `advances`.
        #[arg(long)]
        source: Option<PathBuf>,
        /// Comma-separated newly added Unicode code points permitted in `cmap` (e.g. `U+20C1,U+20C2`).
        #[arg(long, default_value = "")]
        allow_added_codepoints: String,
        /// Maximum tolerated advance/shaping drift in font units (default `0`).
        #[arg(long, default_value_t = 0)]
        tolerance: i32,
        /// Optional independent tolerance for glyph bounding-box edges (defaults to `--tolerance`).
        #[arg(long)]
        bbox_tolerance: Option<i32>,
        #[arg(long)]
        json: bool,
    },
    /// Capture a frozen `proofs/production-baseline.json` contract from a served `.ttf`/`.otf` binary.
    CaptureBaseline {
        /// Path to the served OpenType binary (`.ttf` / `.otf`).
        binary: PathBuf,
        /// Output JSON file (e.g. `proofs/production-baseline.json`).
        #[arg(short, long)]
        out: PathBuf,
        /// Capture date string (`YYYY-MM-DD`).
        #[arg(long, default_value = "2026-12-20")]
        date: String,
        /// Sample text strings to lock via HarfRust shaping (repeatable).
        #[arg(long)]
        shape: Vec<String>,
        /// Optional variation coordinates (`wght=900,opsz=14`) at which to lock advances (repeatable).
        #[arg(long)]
        at: Vec<String>,
        /// Optional ISO 15924 / OpenType script tag for shaping samples (e.g. `Arab`, `Deva`, `Latn`).
        #[arg(long)]
        script: Option<String>,
        /// Optional text direction for shaping samples (`ltr`, `rtl`, `ttb`, `btt`).
        #[arg(long)]
        direction: Option<String>,
        /// Optional BCP-47 language tag for shaping samples (e.g. `ar`, `hi`, `ur`).
        #[arg(long)]
        language: Option<String>,
        /// Comma-separated or repeatable OpenType feature overrides (e.g. `kern,+ss01,-liga`).
        #[arg(long)]
        features: Vec<String>,
        /// Optional variation coordinates (`wght=700,wdth=75`) at which to capture shaping samples (repeatable).
        #[arg(long)]
        shape_at: Vec<String>,
    },
    /// Evaluate `lsb_expr`, `rsb_expr`, and `width_expr` in topological order and update glyph metrics.
    SyncMetrics {
        path: PathBuf,
        #[arg(long)]
        style: Option<String>,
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
                    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
                    save_dir(&doc, tmp.path())?;
                    let diff = dirs_differ(&path, tmp.path())?;
                    if diff {
                        return Err(format!("{} is not in canonical form", path.display()));
                    }
                } else {
                    save_dir(&doc, &path)?;
                }
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                if check {
                    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
                    let tmp_file = tmp.path().join("formatted.jsonl");
                    save_jsonl(&doc, &tmp_file)?;
                    let formatted = fs::read_to_string(&tmp_file).map_err(|e| e.to_string())?;
                    let existing = fs::read_to_string(&path).map_err(|e| e.to_string())?;
                    if existing != formatted {
                        return Err(format!("{} is not in canonical form", path.display()));
                    }
                } else {
                    save_jsonl(&doc, &path)?;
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
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                save_jsonl(&doc, &path)?;
            } else {
                save_single_file(&doc, &path)?;
            }
            println!("applied batch; sha256={hash}");
            Ok(())
        }
        Command::ExportDesignspace {
            input,
            out,
            style,
            hoi_mode,
        } => {
            let doc = load_path(&input)?;
            let report =
                export_designspace_with_mode(&doc, style.as_deref(), &out, hoi_mode.into())?;
            println!(
                "exported {} ({} masters, {} HOI peaks, {} avar2 axes, {} glyphs, mode={:?})",
                report.designspace_path.display(),
                report.master_count,
                report.hoi_peak_count,
                report.avar2_axis_count,
                report.glyph_count,
                report.hoi_mode,
            );
            Ok(())
        }
        Command::Compile {
            input,
            out,
            style,
            hoi_mode,
            fontc,
            fontmake,
            keep_designspace,
        } => {
            let doc = load_path(&input)?;
            let mode: HoiCompileMode = hoi_mode.into();
            let compile_one = |m: HoiCompileMode,
                               out_ttf: &PathBuf,
                               ds_keep: Option<PathBuf>|
             -> Result<(), String> {
                let owned_tmp = if ds_keep.is_none() {
                    Some(tempfile::tempdir().map_err(|e| e.to_string())?)
                } else {
                    None
                };
                let temp_dir = ds_keep
                    .as_deref()
                    .unwrap_or_else(|| owned_tmp.as_ref().expect("tempdir").path());
                let report = export_designspace_with_mode(&doc, style.as_deref(), temp_dir, m)?;
                if let Some(parent) = out_ttf.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let status = if matches!(
                    m,
                    HoiCompileMode::Avar2Polynomial | HoiCompileMode::Avar2Basis
                ) {
                    ProcessCommand::new(&fontmake)
                        .arg("-m")
                        .arg(&report.designspace_path)
                        .arg("-o")
                        .arg("variable")
                        .arg("--output-path")
                        .arg(out_ttf)
                        .status()
                        .map_err(|e| format!("failed to launch {}: {e}", fontmake.display()))?
                } else {
                    ProcessCommand::new(&fontc)
                        .arg(&report.designspace_path)
                        .arg("--output-file")
                        .arg(out_ttf)
                        .status()
                        .map_err(|e| format!("failed to launch {}: {e}", fontc.display()))?
                };
                drop(owned_tmp);
                if !status.success() {
                    return Err(format!("compiler exited with status {status}"));
                }
                let size_bytes = fs::metadata(out_ttf).map(|m| m.len()).unwrap_or(0);
                println!(
                    "compiled {} -> {} ({size_bytes} bytes, {} masters, {} HOI peaks, {} avar2 axes, {} glyphs, mode={:?})",
                    input.display(),
                    out_ttf.display(),
                    report.master_count,
                    report.hoi_peak_count,
                    report.avar2_axis_count,
                    report.glyph_count,
                    report.hoi_mode,
                );
                Ok(())
            };

            match mode {
                HoiCompileMode::Dual => {
                    compile_one(HoiCompileMode::SampledGvar, &out, keep_designspace.clone())?;
                    let stem = out.file_stem().and_then(|s| s.to_str()).unwrap_or("output");
                    let avar2_out = out.with_file_name(format!("{stem}-avar2.ttf"));
                    let avar2_keep = keep_designspace.map(|p| p.with_extension("avar2"));
                    compile_one(HoiCompileMode::Avar2Polynomial, &avar2_out, avar2_keep)?;
                }
                other => compile_one(other, &out, keep_designspace)?,
            }
            Ok(())
        }
        Command::Verify {
            binary,
            baseline,
            source,
            allow_added_codepoints,
            tolerance,
            bbox_tolerance,
            json,
        } => {
            let ttf_bytes = fs::read(&binary).map_err(|e| format!("{}: {e}", binary.display()))?;
            let (baseline_doc, source_axes) = if baseline.is_dir()
                || baseline
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".lilufo.json") || n.ends_with(".lilufo.jsonl"))
            {
                let doc = load_path(&baseline)?;
                let pb = doc
                    .proofs
                    .as_ref()
                    .and_then(|p| p.production_baseline.clone())
                    .ok_or_else(|| {
                        format!(
                            "{} has no proofs/production-baseline.json",
                            baseline.display()
                        )
                    })?;
                (pb, doc.axes)
            } else {
                let text = fs::read_to_string(&baseline)
                    .map_err(|e| format!("{}: {e}", baseline.display()))?;
                let pb: ProductionBaseline = serde_json::from_str(&text)
                    .map_err(|e| format!("{}: {e}", baseline.display()))?;
                let axes = match &source {
                    Some(src) => load_path(src)?.axes,
                    None => None,
                };
                (pb, axes)
            };
            let mut allow_set = std::collections::BTreeSet::new();
            for item in allow_added_codepoints
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let cp =
                    parse_codepoint(item).ok_or_else(|| format!("invalid code point {item:?}"))?;
                allow_set.insert(cp);
            }
            let report = verify_binary_against_baseline(
                &ttf_bytes,
                &baseline_doc,
                source_axes.as_ref(),
                &VerifyOptions {
                    allow_added_codepoints: allow_set,
                    tolerance,
                    bbox_tolerance,
                },
            )?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "{}: {} (vertical_metrics={}, cmap={} checked / {} allowed additions, advances={}, shaping={}, mismatches={})",
                    binary.display(),
                    if report.ok { "PASS" } else { "FAIL" },
                    if report.vertical_metrics_ok {
                        "OK"
                    } else {
                        "DRIFT"
                    },
                    report.cmap_checked,
                    report.cmap_added_allowed,
                    report.advances_checked,
                    report.shaping_checked,
                    report.mismatches.len(),
                );
                for m in &report.mismatches {
                    println!(
                        "  [{}] {}: expected {}, got {}",
                        m.category, m.subject, m.expected, m.actual
                    );
                }
            }
            if !report.ok {
                return Err("baseline verification failed".into());
            }
            Ok(())
        }
        Command::CaptureBaseline {
            binary,
            out,
            date,
            shape,
            at,
            script,
            direction,
            language,
            features,
            shape_at,
        } => {
            let ttf_bytes = fs::read(&binary).map_err(|e| format!("{}: {e}", binary.display()))?;
            let mut advance_locs: Vec<(String, BTreeMap<String, f64>)> =
                vec![("@default".to_owned(), BTreeMap::new())];
            for loc_str in &at {
                let parsed = parse_coords(loc_str)?;
                advance_locs.push((loc_str.clone(), parsed));
            }
            let parsed_features: Vec<String> = features
                .iter()
                .flat_map(|item| item.split(','))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let shape_locs: Vec<(Option<usize>, BTreeMap<String, f64>)> = if shape_at.is_empty() {
                vec![(None, BTreeMap::new())]
            } else {
                let mut locs = Vec::with_capacity(shape_at.len());
                for (lidx, loc_str) in shape_at.iter().enumerate() {
                    let trimmed = loc_str.trim();
                    let coords =
                        if trimmed.is_empty() || trimmed == "@default" || trimmed == "default" {
                            BTreeMap::new()
                        } else {
                            parse_coords(trimmed)?
                        };
                    locs.push((Some(lidx), coords));
                }
                locs
            };
            let mut shaping_inputs: Vec<ShapingCaptureRequest> =
                Vec::with_capacity(shape.len() * shape_locs.len());
            for (sidx, text) in shape.iter().enumerate() {
                for (lidx_opt, coords) in &shape_locs {
                    let id = match lidx_opt {
                        Some(lidx) => format!("sample_{sidx}_at_{lidx}"),
                        None => format!("sample_{sidx}"),
                    };
                    shaping_inputs.push(ShapingCaptureRequest {
                        id,
                        text: text.clone(),
                        at: coords.clone(),
                        script: script.clone(),
                        direction: direction.clone(),
                        language: language.clone(),
                        features: parsed_features.clone(),
                    });
                }
            }
            let pb = capture_production_baseline_with_shaping(
                &ttf_bytes,
                &date,
                &advance_locs,
                &shaping_inputs,
            )?;
            if let Some(parent) = out.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&out, to_canonical_json(&pb)?)
                .map_err(|e| format!("{}: {e}", out.display()))?;
            println!(
                "captured baseline {} -> {} ({} cmap entries, {} shaping checks)",
                binary.display(),
                out.display(),
                pb.cmap.len(),
                pb.shaping.len(),
            );
            Ok(())
        }
        Command::SyncMetrics { path, style } => {
            let mut doc = load_path(&path)?;
            let report = sync_document_metric_expressions(&mut doc, style.as_deref())?;
            if path.is_dir() {
                save_dir(&doc, &path)?;
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
            {
                save_jsonl(&doc, &path)?;
            } else {
                save_single_file(&doc, &path)?;
            }
            println!(
                "synced {} metric expression(s); updated {} glyph(s)",
                report.evaluated_fields,
                report.updated_glyphs.len()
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
            // Skip unmanaged binary/cache directories (`assets/`, `.cache/`) not emitted by `save_dir`.
            if cur == root
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| matches!(n, "assets" | ".cache"))
            {
                continue;
            }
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
