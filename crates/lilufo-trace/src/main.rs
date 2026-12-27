//! CLI binary for `lilufo-trace`: specimen-to-`lilufo` outline tracing via `img2bez`
//! and 4-panel Set-of-Mark pixel-diff IoU verification.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use img2bez::Profile;
use lilufo_trace::{
    ProofDiffOptions, TraceRunOptions, TraceRunReport, proof_diff_document, trace_document,
};

#[derive(Parser)]
#[command(
    name = "lilufo-trace",
    about = "Bridge calibrated lilufo specimens directly with img2bez and 4-panel Set-of-Mark IoU verification"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum CliProfile {
    #[default]
    Wild,
    Clean,
    Photo,
}

impl From<CliProfile> for Profile {
    fn from(value: CliProfile) -> Self {
        match value {
            CliProfile::Wild => Profile::Wild,
            CliProfile::Clean => Profile::Clean,
            CliProfile::Photo => Profile::Photo,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Trace calibrated specimen crops into canonical lilufo contours via img2bez.
    Trace {
        /// Path to a `.lilufo/` directory, `.lilufo.json`, or `.lilufo.jsonl`.
        lilufo_path: PathBuf,
        /// Optional style key in a multi-style package (defaults to upright/regular style).
        #[arg(long)]
        style: Option<String>,
        /// Optional base directory for specimen image lookup.
        #[arg(long)]
        specimen_dir: Option<PathBuf>,
        /// Comma-separated list of glyph names to trace.
        #[arg(long, value_delimiter = ',')]
        glyphs: Vec<String>,
        /// Trace all glyphs carrying calibrated specimen evidence.
        #[arg(long)]
        all: bool,
        /// img2bez tracing profile (`wild`, `clean`, or `photo`).
        #[arg(long, value_enum, default_value_t = CliProfile::Wild)]
        profile: CliProfile,
        /// Explicit integer upscale factor before tracing (default: auto 4x for crops <240px).
        #[arg(long)]
        upscale: Option<u32>,
        /// Target left sidebearing in UPM (default: 48.0).
        #[arg(long, default_value_t = 48.0)]
        lsb: f64,
        /// Target right sidebearing in UPM (default: 48.0).
        #[arg(long, default_value_t = 48.0)]
        rsb: f64,
        /// Mask out tiny disconnected neighbor specks (<5% area) touching the raw crop border.
        #[arg(long)]
        clean_border_specks: bool,
        /// Stage traced outlines as a named revision-guarded proposal instead of mutating `origin`.
        #[arg(long)]
        as_proposal: Option<String>,
        /// Allow overwriting glyphs whose workflow status is `approved` or `locked`.
        #[arg(long)]
        overwrite_approved: bool,
        /// Write 4-panel Set-of-Mark diagnostic PNGs (`1200x360`) into this directory.
        #[arg(long)]
        proof_dir: Option<PathBuf>,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Rasterize lilufo outlines against calibrated specimen crops and render 4-panel Set-of-Mark PNGs.
    ProofDiff {
        /// Path to a `.lilufo/` directory, `.lilufo.json`, or `.lilufo.jsonl`.
        lilufo_path: PathBuf,
        /// Optional style key in a multi-style package (defaults to upright/regular style).
        #[arg(long)]
        style: Option<String>,
        /// Optional base directory for specimen image lookup.
        #[arg(long)]
        specimen_dir: Option<PathBuf>,
        /// Comma-separated list of glyph names to verify.
        #[arg(long, value_delimiter = ',')]
        glyphs: Vec<String>,
        /// Verify all glyphs carrying calibrated specimen evidence.
        #[arg(long)]
        all: bool,
        /// Evaluate a named staged proposal instead of `origin`.
        #[arg(long)]
        proposal: Option<String>,
        /// Mask out tiny disconnected neighbor specks (<5% area) touching the raw crop border.
        #[arg(long)]
        clean_border_specks: bool,
        /// Directory where 4-panel Set-of-Mark diagnostic PNGs (`1200x360`) are written.
        #[arg(long)]
        proof_dir: PathBuf,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(ok) => {
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<bool, String> {
    match cli.command {
        Commands::Trace {
            lilufo_path,
            style,
            specimen_dir,
            glyphs,
            all,
            profile,
            upscale,
            lsb,
            rsb,
            clean_border_specks,
            as_proposal,
            overwrite_approved,
            proof_dir,
            json,
        } => {
            let (report, validation) = trace_document(
                &lilufo_path,
                &TraceRunOptions {
                    style,
                    specimen_dir,
                    glyphs,
                    all,
                    profile: profile.into(),
                    upscale,
                    lsb,
                    rsb,
                    clean_border_specks,
                    as_proposal,
                    overwrite_approved,
                    proof_dir,
                },
            )?;
            print_report(&report, json)?;
            if !validation.ok {
                for diag in &validation.diagnostics {
                    eprintln!("  [{:?}] {}: {}", diag.severity, diag.path, diag.message);
                }
            }
            Ok(validation.ok)
        }
        Commands::ProofDiff {
            lilufo_path,
            style,
            specimen_dir,
            glyphs,
            all,
            proposal,
            clean_border_specks,
            proof_dir,
            json,
        } => {
            let (report, _validation) = proof_diff_document(
                &lilufo_path,
                &ProofDiffOptions {
                    style,
                    specimen_dir,
                    glyphs,
                    all,
                    proposal,
                    clean_border_specks,
                    proof_dir,
                },
            )?;
            print_report(&report, json)?;
            Ok(true)
        }
    }
}

fn print_report(report: &TraceRunReport, as_json: bool) -> Result<(), String> {
    if as_json {
        let text = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
        println!("{text}");
        return Ok(());
    }

    println!(
        "lilufo-trace {} | {} glyph(s) processed, {} skipped | mean IoU: {:.2}% (min {:.2}%) | off-grid: {} | valid: {} ({} ms)",
        report.command,
        report.traced_count,
        report.skipped_count,
        report.mean_iou * 100.0,
        report.min_iou * 100.0,
        report.total_off_grid_points,
        report.validation_ok,
        report.total_elapsed_ms,
    );
    for g in &report.glyphs {
        if let Some(m) = &g.metrics {
            println!(
                "  {:<12} {:<18} IoU={:5.1}%  soft={:5.1}%  err={:4.1}u  contours={}  nodes={}  offgrid={}  W={:.0}  ({}ms){}",
                g.glyph,
                g.status,
                m.iou * 100.0,
                m.soft_iou * 100.0,
                m.max_error_upm,
                m.contour_count,
                m.on_curve_count,
                m.off_grid_points,
                g.width,
                g.elapsed_ms,
                g.proof_path
                    .as_ref()
                    .map(|p| format!("  -> {p}"))
                    .unwrap_or_default()
            );
        } else {
            println!(
                "  {:<12} {:<18} {}",
                g.glyph,
                g.status,
                g.note.as_deref().unwrap_or("")
            );
        }
    }
    Ok(())
}
