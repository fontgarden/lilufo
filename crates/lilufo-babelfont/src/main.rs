//! `lilufo-fontc` — direct in-memory `lilufo` -> `babelfont::Font` -> `fontc` CLI compiler.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use lilufo_babelfont::{compile_babelfont_direct, lilufo_to_babelfont};

#[derive(Debug, Parser)]
#[command(
    name = "lilufo-fontc",
    about = "Compile a lilufo font directly to an OpenType variable TTF in memory via babelfont + fontc"
)]
struct Cli {
    /// Input `.lilufo` directory, `.lilufo.json`, or `.lilufo.jsonl` file.
    input: PathBuf,

    /// Output OpenType `.ttf` path.
    #[arg(short = 'o', long = "output")]
    output: PathBuf,

    /// Optional style key for multi-style documents (defaults to the first style).
    #[arg(long)]
    style: Option<String>,

    /// Optionally write the intermediate interoperable `.babelfont` JSON file.
    #[arg(long = "save-babelfont")]
    save_babelfont: Option<PathBuf>,
}

fn run(cli: Cli) -> Result<(), String> {
    let total_start = Instant::now();

    let load_start = Instant::now();
    let doc = lilufo::load_path(&cli.input)?;
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;

    let convert_start = Instant::now();
    let font = lilufo_to_babelfont(&doc, cli.style.as_deref())?;
    let convert_ms = convert_start.elapsed().as_secs_f64() * 1000.0;

    let master_count = font.masters.len();
    let glyph_count = font.glyphs.len();

    if let Some(bf_path) = &cli.save_babelfont {
        if let Some(parent) = bf_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(&font)
            .map_err(|e| format!("serializing babelfont JSON: {e}"))?;
        fs::write(bf_path, json).map_err(|e| format!("writing {}: {e}", bf_path.display()))?;
    }

    let fontc_start = Instant::now();
    let ttf_bytes = compile_babelfont_direct(font)?;
    let fontc_ms = fontc_start.elapsed().as_secs_f64() * 1000.0;

    if let Some(parent) = cli.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    fs::write(&cli.output, &ttf_bytes)
        .map_err(|e| format!("writing {}: {e}", cli.output.display()))?;

    let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Compiled {} -> {} ({} bytes, {} masters, {} glyphs) in {:.1} ms (load {:.1} ms, babelfont {:.1} ms, fontc {:.1} ms)",
        cli.input.display(),
        cli.output.display(),
        ttf_bytes.len(),
        master_count,
        glyph_count,
        total_ms,
        load_ms,
        convert_ms,
        fontc_ms,
    );
    Ok(())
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
