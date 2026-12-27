//! Isomorphic Directory (`.lilufo/`), Single-File (`.lilufo.json`), and Stream (`.lilufo.jsonl`) I/O
//! plus deterministic Script / Unicode Block Shard routing.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical::{sha256_short, to_canonical_json};
use crate::model::{
    AxesDocument, ColorDocument, DesignSystem, Document, FeatureRecipe, FeaturesDocument, FontInfo,
    Glyph, KerningTable, ProductionBaseline, ProofSpecimen, ProofsDocument, Proposal,
    ShapingAssertion, ShardingPolicy, SpecimensDocument, StyleDocument, StyleInfo,
};

#[derive(Serialize, Deserialize)]
struct GlyphShardFile {
    format_shard: String,
    glyphs: BTreeMap<String, Glyph>,
}

#[derive(Serialize, Deserialize)]
struct ProposalFile {
    glyph: String,
    id: String,
    proposal: Proposal,
}

#[derive(Serialize, Deserialize)]
struct StreamRecord {
    path: String,
    data: Value,
}

/// Infer an ISO 15924 lowercase script tag from a Unicode scalar code point across major global scripts.
pub fn infer_script_from_cp(cp: u32) -> Option<&'static str> {
    match cp {
        0x0041..=0x005A
        | 0x0061..=0x007A
        | 0x00C0..=0x02AF
        | 0x1D00..=0x1DBF
        | 0x1E00..=0x1EFF
        | 0x2C60..=0x2C7F
        | 0xA720..=0xA7FF
        | 0xAB30..=0xAB6F
        | 0xFB00..=0xFB06 => Some("latn"),
        0x0370..=0x03FF | 0x1F00..=0x1FFF => Some("grek"),
        0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => Some("cyrl"),
        0x0530..=0x058F => Some("armn"),
        0x0590..=0x05FF => Some("hebr"),
        0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            Some("arab")
        }
        0x07C0..=0x07FF => Some("nkoo"),
        0x0900..=0x097F | 0x1CD0..=0x1CFF | 0xA8E0..=0xA8FF | 0x11B00..=0x11B5F => Some("deva"),
        0x0980..=0x09FF => Some("beng"),
        0x0A00..=0x0A7F => Some("guru"),
        0x0A80..=0x0AFF => Some("gujr"),
        0x0B00..=0x0B7F => Some("orya"),
        0x0B80..=0x0BFF | 0x11FC0..=0x11FFF => Some("taml"),
        0x0C00..=0x0C7F => Some("telu"),
        0x0C80..=0x0CFF => Some("knda"),
        0x0D00..=0x0D7F => Some("mlym"),
        0x0D80..=0x0DFF | 0x111E0..=0x111FF => Some("sinh"),
        0x0E00..=0x0E7F => Some("thai"),
        0x0E80..=0x0EFF => Some("laoo"),
        0x0F00..=0x0FFF => Some("tibt"),
        0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => Some("mymr"),
        0x10A0..=0x10FF => Some("geor"),
        0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F | 0x1E7E0..=0x1E7FF => Some("ethi"),
        0x1780..=0x17FF | 0x19E0..=0x19FF => Some("khmr"),
        0x2D30..=0x2D7F => Some("tfng"),
        0x3040..=0x30FF => Some("hrkt"),
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Some("hang"),
        0x3400..=0x4DBF | 0x4E00..=0x9FFF => Some("hani"),
        0xA500..=0xA63F => Some("vaii"),
        0x1E900..=0x1E95F => Some("adlm"),
        _ => None,
    }
}

/// Infer an ISO 15924 lowercase script tag from an unencoded glyph's naming convention
/// (for example `ka-deva.half`, `dvII`, `beh-ar.init`, `pe-persian`, `tav-hb`, `ka-beng`).
pub fn infer_script_from_glyph_name(name: &str) -> Option<&'static str> {
    let base = name.split('.').next().unwrap_or(name);
    if base.strip_prefix("dv").is_some_and(|rest| {
        rest.chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    }) {
        return Some("deva");
    }
    let low = base.to_ascii_lowercase();
    let has_tag = |tag: &str| {
        let hyphen = format!("-{tag}");
        let under = format!("-{tag}_");
        low.ends_with(&hyphen) || low.contains(&under)
    };
    const SUFFIX_MAP: &[(&str, &str)] = &[
        ("deva", "deva"),
        ("dv", "deva"),
        ("arab", "arab"),
        ("ar", "arab"),
        ("persian", "arab"),
        ("urdu", "arab"),
        ("hebr", "hebr"),
        ("hb", "hebr"),
        ("beng", "beng"),
        ("taml", "taml"),
        ("telu", "telu"),
        ("knda", "knda"),
        ("mlym", "mlym"),
        ("gujr", "gujr"),
        ("guru", "guru"),
        ("orya", "orya"),
        ("sinh", "sinh"),
        ("thai", "thai"),
        ("laoo", "laoo"),
        ("tibt", "tibt"),
        ("mymr", "mymr"),
        ("geor", "geor"),
        ("ethi", "ethi"),
        ("khmr", "khmr"),
        ("nkoo", "nkoo"),
        ("tfng", "tfng"),
        ("vaii", "vaii"),
        ("adlm", "adlm"),
        ("armn", "armn"),
        ("cyrl", "cyrl"),
        ("cy", "cyrl"),
        ("grek", "grek"),
    ];
    for &(suffix, script) in SUFFIX_MAP {
        if has_tag(suffix) {
            return Some(script);
        }
    }
    if low.contains("cyrillic") {
        return Some("cyrl");
    }
    if low.contains("greek") {
        return Some("grek");
    }
    None
}

/// Deterministic block-shard name for a glyph (spec §6.2), producing lowercase ASCII filenames
/// with zero case-mangling on macOS/Windows filesystems.
pub fn shard_for_glyph(name: &str, glyph: &Glyph, policy: ShardingPolicy) -> String {
    if policy == ShardingPolicy::PerGlyph {
        return sanitize_shard(name);
    }
    if name == ".notdef"
        || name == "space"
        || name == "nbspace"
        || glyph.category.as_deref() == Some("separator")
    {
        return "base".to_owned();
    }
    if !glyph.export
        || name.starts_with("_part.")
        || name.starts_with("_stroke.")
        || glyph.category.as_deref() == Some("part")
    {
        return "parts".to_owned();
    }
    if glyph.category.as_deref() == Some("mark") {
        return "marks".to_owned();
    }

    let first_cp = glyph.unicodes.first().and_then(|u| parse_unicode(u));

    if policy == ShardingPolicy::Unicode256
        && let Some(cp) = first_cp
        && cp >= 0x3400
    {
        return format!("u{:04x}", cp & !0xFF);
    }

    if let Some(cp) = first_cp {
        return match cp {
            // Rule 5: Controls & space
            0x0000..=0x0020 | 0x007F..=0x009F => "base".to_owned(),
            // Rule 6: ASCII printable
            0x0021..=0x007E => "latn-ascii".to_owned(),
            // Rule 7: Latin Extended & Latin ligatures
            0x00A0..=0x02AF
            | 0x1D00..=0x1DBF
            | 0x1E00..=0x1EFF
            | 0x2C60..=0x2C7F
            | 0xA720..=0xA7FF
            | 0xAB30..=0xAB6F
            | 0xFB00..=0xFB06 => "latn-ext".to_owned(),
            // Rule 8: Combining marks & spacing modifiers
            0x02B0..=0x036F | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F => {
                "marks".to_owned()
            }
            // Rule 9: Greek
            0x0370..=0x03FF | 0x1F00..=0x1FFF => "grek".to_owned(),
            // Rule 10: Cyrillic
            0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => "cyrl".to_owned(),
            // Rule 11: Hebrew
            0x0590..=0x05FF => "hebr".to_owned(),
            // Rule 12: Arabic
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x0870..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => "arab".to_owned(),
            // Rule 13: Devanagari
            0x0900..=0x097F | 0x1CD0..=0x1CFF | 0xA8E0..=0xA8FF | 0x11B00..=0x11B5F => {
                "deva".to_owned()
            }
            // Rule 14: Other Indic scripts
            0x0980..=0x09FF => "beng".to_owned(),
            0x0A00..=0x0A7F => "guru".to_owned(),
            0x0A80..=0x0AFF => "gujr".to_owned(),
            0x0B00..=0x0B7F => "orya".to_owned(),
            0x0B80..=0x0BFF | 0x11FC0..=0x11FFF => "taml".to_owned(),
            0x0C00..=0x0C7F => "telu".to_owned(),
            0x0C80..=0x0CFF => "knda".to_owned(),
            0x0D00..=0x0D7F => "mlym".to_owned(),
            0x0D80..=0x0DFF | 0x111E0..=0x111FF => "sinh".to_owned(),
            // Rule 15: Southeast Asian scripts
            0x0E00..=0x0E7F => "thai".to_owned(),
            0x0E80..=0x0EFF => "laoo".to_owned(),
            0x0F00..=0x0FFF => "tibt".to_owned(),
            0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => "mymr".to_owned(),
            0x1780..=0x17FF | 0x19E0..=0x19FF => "khmr".to_owned(),
            // Rule 16: African scripts
            0x07C0..=0x07FF => "nkoo".to_owned(),
            0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F | 0x1E7E0..=0x1E7FF => {
                "ethi".to_owned()
            }
            0x2D30..=0x2D7F => "tfng".to_owned(),
            0xA500..=0xA63F => "vaii".to_owned(),
            0x1E900..=0x1E95F => "adlm".to_owned(),
            // Rule 17: Punctuation & Symbols
            0x2000..=0x2BFF | 0x2E00..=0x2E7F => "punct-symbols".to_owned(),
            // Rule 18: Hiragana
            0x3040..=0x309F => "hrkt-hiragana".to_owned(),
            // Rule 19: Katakana
            0x30A0..=0x30FF => "hrkt-katakana".to_owned(),
            // Rule 20: Hangul
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => {
                format!("hang-u{:04x}", cp & !0xFF)
            }
            // Rule 21: Han
            0x3400..=0x4DBF | 0x4E00..=0x9FFF => format!("hani-u{:04x}", cp & !0xFF),
            // Rule 22: Private Use Area
            0xE000..=0xF8FF => format!("pua-u{:04x}", cp & !0xFF),
            0xF0000..=0x10FFFF => format!("pua-u{:05x}", cp & !0xFF),
            // Rule 23: Supplementary Symbols
            0x1F000..=0x1FFFF => "symbols-supp".to_owned(),
            // Rules 27-29: Unlisted encoded scalars fall through to explicit/inferred script
            _ => match glyph.script.as_deref().or_else(|| infer_script_from_cp(cp)) {
                Some("latn") => "latn-ext".to_owned(),
                Some(other) => sanitize_shard(other),
                None => "other".to_owned(),
            },
        };
    }

    // Unencoded glyphs (OpenType shaping forms, stylistic alternates, and ligatures):
    // route deterministically by functional suffix so 1,000+ Arabic/Devanagari/Latin
    // shaping glyphs don't collapse into one oversized shard (spec §6.2).
    let inferred_script = glyph
        .script
        .as_deref()
        .or_else(|| infer_script_from_glyph_name(name));
    let script_prefix = inferred_script
        .map(sanitize_shard)
        .unwrap_or_else(|| "other".to_owned());
    let (base_name, suffix) = name.split_once('.').unwrap_or((name, ""));
    let suffixes: Vec<&str> = suffix.split('.').filter(|s| !s.is_empty()).collect();
    if suffixes.iter().any(|s| {
        matches!(
            *s,
            "init"
                | "medi"
                | "fina"
                | "isol"
                | "half"
                | "cjct"
                | "vatu"
                | "rphf"
                | "blwf"
                | "pstf"
                | "pref"
                | "abvs"
                | "blws"
                | "psts"
                | "pres"
        )
    }) {
        return format!("{script_prefix}-forms");
    }
    if base_name.contains('_')
        || suffixes
            .iter()
            .any(|s| matches!(*s, "liga" | "dlig" | "rlig" | "calt" | "clig"))
    {
        return format!("{script_prefix}-ligas");
    }
    if suffixes.iter().any(|s| {
        matches!(
            *s,
            "sc" | "smcp"
                | "c2sc"
                | "tnum"
                | "onum"
                | "pnum"
                | "lnum"
                | "tf"
                | "lf"
                | "osf"
                | "tosf"
                | "zero"
                | "slash"
                | "numr"
                | "dnom"
                | "sups"
                | "subs"
                | "case"
                | "titl"
                | "salt"
                | "alt"
                | "swsh"
                | "circled"
                | "squared"
                | "1"
                | "2"
                | "3"
                | "4"
        ) || s.starts_with("locl")
            || (s.len() == 4
                && (s.starts_with("ss") || s.starts_with("cv"))
                && s[2..].bytes().all(|b| b.is_ascii_digit()))
    }) {
        return format!("{script_prefix}-alts");
    }

    match inferred_script {
        Some("latn") => "latn-ext".to_owned(),
        Some(other) => sanitize_shard(other),
        None => "other".to_owned(),
    }
}

fn parse_unicode(text: &str) -> Option<u32> {
    let hex = text
        .trim()
        .strip_prefix("U+")
        .or_else(|| text.trim().strip_prefix("u+"))
        .unwrap_or(text.trim());
    u32::from_str_radix(hex, 16).ok()
}

fn sanitize_shard(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "other".to_owned()
    } else {
        cleaned
    }
}

/// Recompute and stamp canonical `sha256` digests on every glyph `origin` and `sample` in a document.
pub fn stamp_hashes(doc: &mut Document) -> Result<(), String> {
    let stamp_glyphs = |glyphs: &mut BTreeMap<String, Glyph>| -> Result<(), String> {
        for glyph in glyphs.values_mut() {
            glyph.origin.sha256 = Some(sha256_short(&glyph.origin)?);
            for sample in &mut glyph.samples {
                sample.sha256 = Some(sha256_short(sample)?);
            }
            for variant in &mut glyph.variants {
                variant.origin.sha256 = Some(sha256_short(&variant.origin)?);
                for sample in &mut variant.samples {
                    sample.sha256 = Some(sha256_short(sample)?);
                }
            }
        }
        Ok(())
    };
    stamp_glyphs(&mut doc.glyphs)?;
    for style in doc.styles.values_mut() {
        stamp_glyphs(&mut style.glyphs)?;
    }
    Ok(())
}

/// Load a `lilufo` font from a `.lilufo/` directory, a `.lilufo.json` single file, or a `.lilufo.jsonl` stream.
pub fn load_path(path: &Path) -> Result<Document, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_dir() {
        load_dir(path)
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
    {
        load_jsonl(path)
    } else {
        load_single_file(path)
    }
}

/// Load a Single-File Quickstart `.lilufo.json`.
pub fn load_single_file(path: &Path) -> Result<Document, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Save a `Document` as a canonical Single-File Quickstart `.lilufo.json`.
pub fn save_single_file(doc: &Document, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let text = to_canonical_json(doc)?;
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Load a canonical `.lilufo/` directory package.
pub fn load_dir(dir: &Path) -> Result<Document, String> {
    let font: FontInfo = read_json(&dir.join("font.json"))?;
    let axes: Option<AxesDocument> = read_optional_json(&dir.join("axes.json"))?;
    let design: Option<DesignSystem> = read_optional_json(&dir.join("design.json"))?;
    let design_md = read_optional_text(&dir.join("DESIGN.md"))?;
    let specimens: Option<SpecimensDocument> = read_optional_json(&dir.join("specimens.json"))?;
    let color: Option<ColorDocument> = read_optional_json(&dir.join("color.json"))?;
    let features = load_features(&dir.join("features"))?;
    let proofs = load_proofs(&dir.join("proofs"))?;

    let styles_dir = dir.join("styles");
    let mut styles = BTreeMap::new();
    let mut root_style = None;
    let mut root_kerning = BTreeMap::new();
    let mut root_glyphs = BTreeMap::new();

    if styles_dir.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(&styles_dir)
            .map_err(|e| format!("{}: {e}", styles_dir.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let p = entry.path();
            if p.is_dir() {
                let key = entry.file_name().to_string_lossy().into_owned();
                let style_doc = load_style_dir(&p)?;
                styles.insert(key, style_doc);
            }
        }
    } else {
        let style_doc = load_style_dir(dir)?;
        root_style = Some(style_doc.style);
        root_kerning = style_doc.kerning;
        root_glyphs = style_doc.glyphs;
    }

    Ok(Document {
        font,
        axes,
        design,
        design_md,
        specimens,
        color,
        features,
        proofs,
        styles,
        style: root_style,
        kerning: root_kerning,
        glyphs: root_glyphs,
    })
}

/// Save a `Document` into a clean, canonical block-sharded `.lilufo/` directory package.
pub fn save_dir(doc: &Document, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let policy = doc.font.sharding.unwrap_or_default();

    write_canonical_json(&dir.join("font.json"), &doc.font)?;
    if let Some(axes) = &doc.axes {
        write_canonical_json(&dir.join("axes.json"), axes)?;
    }
    if let Some(design) = &doc.design {
        write_canonical_json(&dir.join("design.json"), design)?;
    }
    if let Some(md) = &doc.design_md {
        fs::write(dir.join("DESIGN.md"), ensure_lf(md)).map_err(|e| format!("DESIGN.md: {e}"))?;
    }
    if let Some(specimens) = &doc.specimens {
        write_canonical_json(&dir.join("specimens.json"), specimens)?;
    }
    if let Some(color) = &doc.color {
        write_canonical_json(&dir.join("color.json"), color)?;
    }
    if let Some(features) = &doc.features {
        save_features(&dir.join("features"), features)?;
    }
    if let Some(proofs) = &doc.proofs {
        save_proofs(&dir.join("proofs"), proofs)?;
    }

    if !doc.styles.is_empty() {
        for (key, style_doc) in &doc.styles {
            let safe_key = sanitize_single_segment(key, "style")?;
            save_style_dir(&dir.join("styles").join(safe_key), style_doc, policy)?;
        }
    } else if let Some(style) = &doc.style {
        let style_doc = StyleDocument {
            style: style.clone(),
            kerning: doc.kerning.clone(),
            glyphs: doc.glyphs.clone(),
        };
        save_style_dir(dir, &style_doc, policy)?;
    }
    Ok(())
}

/// Serialize a `Document` into metadata-first canonical `.lilufo.jsonl` lines.
pub fn to_jsonl_string(doc: &Document) -> Result<String, String> {
    let entries = collect_stream_entries(doc)?;
    let mut out = String::new();
    for entry in entries {
        let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

/// Save a `Document` as a metadata-first canonical streaming `.lilufo.jsonl`.
pub fn save_jsonl(doc: &Document, path: &Path) -> Result<(), String> {
    let out = to_jsonl_string(doc)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}

/// Load a streaming `.lilufo.jsonl` bundle from text into a `Document`.
///
/// Supports both whole-shard records (`glyphs/<shard>.json`) and progressive per-glyph SSE
/// upsert/delete fragment records (`glyphs/<shard>.json#<glyph_name>` or
/// `styles/<style>/glyphs/<shard>.json#<glyph_name>` where `"data": null` deletes the glyph).
pub fn load_jsonl_str(text: &str) -> Result<Document, String> {
    load_jsonl_str_with_label(text, "<stream>")
}

/// Load a streaming `.lilufo.jsonl` bundle into a `Document`.
pub fn load_jsonl(path: &Path) -> Result<Document, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    load_jsonl_str_with_label(&text, &path.display().to_string())
}

fn load_jsonl_str_with_label(text: &str, label: &str) -> Result<Document, String> {
    use std::collections::BTreeSet;
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    let mut seen_whole_paths: BTreeSet<String> = BTreeSet::new();
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let rec: StreamRecord =
            serde_json::from_str(line).map_err(|e| format!("{label}:{}: {e}", idx + 1))?;
        if let Some((shard_path, glyph_name)) = rec.path.split_once('#') {
            if !is_glyph_shard_path(shard_path) || glyph_name.is_empty() || glyph_name.contains('#')
            {
                return Err(format!(
                    "{label}:{}: invalid glyph stream fragment path {:?}",
                    idx + 1,
                    rec.path
                ));
            }
            let shard_val = entries.entry(shard_path.to_owned()).or_insert_with(|| {
                serde_json::json!({
                    "format_shard": "glyphs",
                    "glyphs": {},
                })
            });
            let glyphs_map = shard_val
                .as_object_mut()
                .and_then(|obj| obj.get_mut("glyphs"))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    format!(
                        "{label}:{}: target shard {:?} does not contain a glyphs object",
                        idx + 1,
                        shard_path
                    )
                })?;
            if rec.data.is_null() {
                glyphs_map.remove(glyph_name);
            } else {
                if !rec.data.is_object() {
                    return Err(format!(
                        "{label}:{}: glyph fragment {:?} data must be a glyph object or null",
                        idx + 1,
                        rec.path
                    ));
                }
                glyphs_map.insert(glyph_name.to_owned(), rec.data);
            }
        } else {
            if !seen_whole_paths.insert(rec.path.clone()) {
                return Err(format!(
                    "{label}:{}: duplicate stream path {:?}",
                    idx + 1,
                    rec.path
                ));
            }
            entries.insert(rec.path, rec.data);
        }
    }
    from_stream_entries(&entries)
}

fn is_style_section(path: &str, section: &str) -> bool {
    if path.starts_with(section) {
        return true;
    }
    if let Some(rest) = path.strip_prefix("styles/")
        && let Some((style_name, tail)) = rest.split_once('/')
    {
        return !style_name.is_empty() && tail.starts_with(section);
    }
    false
}

fn is_glyph_shard_path(path: &str) -> bool {
    let tail = if let Some(rest) = path.strip_prefix("styles/") {
        let Some((style_name, tail)) = rest.split_once('/') else {
            return false;
        };
        if style_name.is_empty() {
            return false;
        }
        tail
    } else {
        path
    };
    let Some(shard_file) = tail.strip_prefix("glyphs/") else {
        return false;
    };
    let Some(stem) = shard_file.strip_suffix(".json") else {
        return false;
    };
    !stem.is_empty() && !stem.contains('/')
}

fn stream_path_sort_key(path: &str) -> (u8, &str) {
    let priority = if path == "font.json" {
        0
    } else if path == "axes.json" {
        1
    } else if path == "design.json" {
        2
    } else if path == "DESIGN.md" {
        3
    } else if path == "specimens.json" {
        4
    } else if path == "color.json" {
        5
    } else if path == "style.json" || (path.starts_with("styles/") && path.ends_with("/style.json"))
    {
        6
    } else if is_style_section(path, "glyphs/") {
        7
    } else if is_style_section(path, "kerning/") {
        8
    } else if path.starts_with("features/") {
        9
    } else if is_style_section(path, "proposals/") {
        10
    } else if path.starts_with("proofs/") {
        11
    } else {
        12
    };
    (priority, path)
}

fn collect_stream_entries(doc: &Document) -> Result<Vec<StreamRecord>, String> {
    let mut map: BTreeMap<String, Value> = BTreeMap::new();
    let policy = doc.font.sharding.unwrap_or_default();
    let insert = |map: &mut BTreeMap<String, Value>, k: String, v: Value| {
        map.insert(k, v);
    };
    insert(
        &mut map,
        "font.json".into(),
        serde_json::to_value(&doc.font).map_err(|e| e.to_string())?,
    );
    if let Some(axes) = &doc.axes {
        insert(
            &mut map,
            "axes.json".into(),
            serde_json::to_value(axes).map_err(|e| e.to_string())?,
        );
    }
    if let Some(design) = &doc.design {
        insert(
            &mut map,
            "design.json".into(),
            serde_json::to_value(design).map_err(|e| e.to_string())?,
        );
    }
    if let Some(md) = &doc.design_md {
        insert(&mut map, "DESIGN.md".into(), Value::String(md.clone()));
    }
    if let Some(specimens) = &doc.specimens {
        insert(
            &mut map,
            "specimens.json".into(),
            serde_json::to_value(specimens).map_err(|e| e.to_string())?,
        );
    }
    if let Some(color) = &doc.color {
        insert(
            &mut map,
            "color.json".into(),
            serde_json::to_value(color).map_err(|e| e.to_string())?,
        );
    }
    if let Some(features) = &doc.features {
        if let Some(main_fea) = &features.main_fea {
            insert(
                &mut map,
                "features/main.fea".into(),
                Value::String(main_fea.clone()),
            );
        }
        if !features.recipes.is_empty() {
            insert(
                &mut map,
                "features/recipes.json".into(),
                serde_json::to_value(&features.recipes).map_err(|e| e.to_string())?,
            );
        }
        for (name, fea) in &features.generated {
            insert(
                &mut map,
                format!("features/generated/{name}"),
                Value::String(fea.clone()),
            );
        }
        for (name, fea) in &features.includes {
            insert(
                &mut map,
                format!("features/includes/{name}"),
                Value::String(fea.clone()),
            );
        }
    }
    if let Some(proofs) = &doc.proofs {
        if let Some(base) = &proofs.production_baseline {
            insert(
                &mut map,
                "proofs/production-baseline.json".into(),
                serde_json::to_value(base).map_err(|e| e.to_string())?,
            );
        }
        if !proofs.shaping.is_empty() {
            insert(
                &mut map,
                "proofs/shaping.json".into(),
                serde_json::to_value(&proofs.shaping).map_err(|e| e.to_string())?,
            );
        }
        if !proofs.specimens.is_empty() {
            insert(
                &mut map,
                "proofs/specimens.json".into(),
                serde_json::to_value(&proofs.specimens).map_err(|e| e.to_string())?,
            );
        }
    }

    let push_style = |map: &mut BTreeMap<String, Value>,
                      prefix: &str,
                      style: &StyleInfo,
                      kerning: &BTreeMap<String, KerningTable>,
                      glyphs: &BTreeMap<String, Glyph>|
     -> Result<(), String> {
        map.insert(
            format!("{prefix}style.json"),
            serde_json::to_value(style).map_err(|e| e.to_string())?,
        );
        for (k, table) in kerning {
            let safe_k = sanitize_single_segment(k, "kerning shard")?;
            map.insert(
                format!("{prefix}kerning/{safe_k}.json"),
                serde_json::to_value(table).map_err(|e| e.to_string())?,
            );
        }
        let mut shards: BTreeMap<String, BTreeMap<String, Glyph>> = BTreeMap::new();
        for (name, glyph) in glyphs {
            let shard = shard_for_glyph(name, glyph, policy);
            let mut clean_glyph = glyph.clone();
            if !clean_glyph.proposals.is_empty() {
                for (pid, prop) in &clean_glyph.proposals {
                    let fname = proposal_filename(name, pid);
                    let pf = ProposalFile {
                        glyph: name.clone(),
                        id: pid.clone(),
                        proposal: prop.clone(),
                    };
                    map.insert(
                        format!("{prefix}proposals/{fname}"),
                        serde_json::to_value(pf).map_err(|e| e.to_string())?,
                    );
                }
                clean_glyph.proposals.clear();
            }
            shards
                .entry(shard)
                .or_default()
                .insert(name.clone(), clean_glyph);
        }
        for (shard, shard_glyphs) in shards {
            let file = GlyphShardFile {
                format_shard: "glyphs".to_owned(),
                glyphs: shard_glyphs,
            };
            map.insert(
                format!("{prefix}glyphs/{shard}.json"),
                serde_json::to_value(file).map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    };

    if !doc.styles.is_empty() {
        for (key, s) in &doc.styles {
            let safe_key = sanitize_single_segment(key, "style")?;
            push_style(
                &mut map,
                &format!("styles/{safe_key}/"),
                &s.style,
                &s.kerning,
                &s.glyphs,
            )?;
        }
    } else if let Some(style) = &doc.style {
        push_style(&mut map, "", style, &doc.kerning, &doc.glyphs)?;
    }

    let mut records: Vec<StreamRecord> = map
        .into_iter()
        .map(|(path, data)| StreamRecord { path, data })
        .collect();
    records.sort_by(|a, b| stream_path_sort_key(&a.path).cmp(&stream_path_sort_key(&b.path)));
    Ok(records)
}

fn from_stream_entries(entries: &BTreeMap<String, Value>) -> Result<Document, String> {
    let get = |k: &str| entries.get(k);
    let font: FontInfo =
        serde_json::from_value(get("font.json").ok_or("stream missing font.json")?.clone())
            .map_err(|e| e.to_string())?;
    let axes = get("axes.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let design = get("design.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let design_md = get("DESIGN.md").and_then(Value::as_str).map(str::to_owned);
    let specimens = get("specimens.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| e.to_string())?;
    let color = get("color.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| e.to_string())?;

    let mut features = FeaturesDocument::default();
    if let Some(s) = get("features/main.fea").and_then(Value::as_str) {
        features.main_fea = Some(s.to_owned());
    }
    if let Some(v) = get("features/recipes.json") {
        features.recipes = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    }
    for (k, v) in entries {
        if let Some(name) = k.strip_prefix("features/generated/")
            && let Some(s) = v.as_str()
        {
            features.generated.insert(name.to_owned(), s.to_owned());
        } else if let Some(name) = k.strip_prefix("features/includes/")
            && let Some(s) = v.as_str()
        {
            features.includes.insert(name.to_owned(), s.to_owned());
        }
    }
    let features = (!features.recipes.is_empty()
        || features.main_fea.is_some()
        || !features.generated.is_empty()
        || !features.includes.is_empty())
    .then_some(features);

    let mut proofs = ProofsDocument::default();
    if let Some(v) = get("proofs/production-baseline.json") {
        proofs.production_baseline =
            Some(serde_json::from_value(v.clone()).map_err(|e| e.to_string())?);
    }
    if let Some(v) = get("proofs/shaping.json") {
        proofs.shaping = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    }
    if let Some(v) = get("proofs/specimens.json") {
        proofs.specimens = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    }
    let proofs = (proofs.production_baseline.is_some()
        || !proofs.shaping.is_empty()
        || !proofs.specimens.is_empty())
    .then_some(proofs);

    let has_styles = entries.keys().any(|k| k.starts_with("styles/"));
    let mut styles = BTreeMap::new();
    let mut root_style = None;
    let mut root_kerning = BTreeMap::new();
    let mut root_glyphs = BTreeMap::new();

    if has_styles {
        let mut style_names = Vec::new();
        for k in entries.keys() {
            if let Some(rest) = k.strip_prefix("styles/")
                && let Some((name, _)) = rest.split_once('/')
                && !style_names.iter().any(|s| s == name)
            {
                style_names.push(name.to_owned());
            }
        }
        for name in style_names {
            let prefix = format!("styles/{name}/");
            let doc = style_from_stream(entries, &prefix)?;
            styles.insert(name, doc);
        }
    } else {
        let doc = style_from_stream(entries, "")?;
        root_style = Some(doc.style);
        root_kerning = doc.kerning;
        root_glyphs = doc.glyphs;
    }

    Ok(Document {
        font,
        axes,
        design,
        design_md,
        specimens,
        color,
        features,
        proofs,
        styles,
        style: root_style,
        kerning: root_kerning,
        glyphs: root_glyphs,
    })
}

fn style_from_stream(
    entries: &BTreeMap<String, Value>,
    prefix: &str,
) -> Result<StyleDocument, String> {
    let style: StyleInfo = serde_json::from_value(
        entries
            .get(&format!("{prefix}style.json"))
            .ok_or_else(|| format!("stream missing {prefix}style.json"))?
            .clone(),
    )
    .map_err(|e| e.to_string())?;
    let mut kerning = BTreeMap::new();
    let mut glyphs = BTreeMap::new();
    let kern_prefix = format!("{prefix}kerning/");
    let glyph_prefix = format!("{prefix}glyphs/");
    let proposal_prefix = format!("{prefix}proposals/");
    let mut staged_proposals: Vec<ProposalFile> = Vec::new();
    for (k, v) in entries {
        if let Some(rest) = k.strip_prefix(&kern_prefix)
            && let Some(stem) = rest.strip_suffix(".json")
        {
            let table: KerningTable =
                serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
            kerning.insert(stem.to_owned(), table);
        } else if k.starts_with(&glyph_prefix) && k.ends_with(".json") {
            let shard: GlyphShardFile =
                serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
            for (gname, g) in shard.glyphs {
                if glyphs.insert(gname.clone(), g).is_some() {
                    return Err(format!("duplicate glyph {gname:?} across shards in stream"));
                }
            }
        } else if k.starts_with(&proposal_prefix) && k.ends_with(".json") {
            let pf: ProposalFile = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
            staged_proposals.push(pf);
        }
    }
    for pf in staged_proposals {
        if let Some(g) = glyphs.get_mut(&pf.glyph) {
            g.proposals.insert(pf.id, pf.proposal);
        }
    }
    Ok(StyleDocument {
        style,
        kerning,
        glyphs,
    })
}

fn load_style_dir(dir: &Path) -> Result<StyleDocument, String> {
    let style: StyleInfo = read_json(&dir.join("style.json"))?;
    let mut kerning = BTreeMap::new();
    let kern_dir = dir.join("kerning");
    if kern_dir.is_dir() {
        for entry in sorted_json_files(&kern_dir)? {
            let stem = entry
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let table: KerningTable = read_json(&entry)?;
            kerning.insert(stem, table);
        }
    }
    let mut glyphs = BTreeMap::new();
    let glyphs_dir = dir.join("glyphs");
    if glyphs_dir.is_dir() {
        for entry in sorted_json_files(&glyphs_dir)? {
            let shard: GlyphShardFile = read_json(&entry)?;
            for (gname, g) in shard.glyphs {
                if glyphs.insert(gname.clone(), g).is_some() {
                    return Err(format!(
                        "duplicate glyph {gname:?} across shards ({})",
                        entry.display()
                    ));
                }
            }
        }
    }
    let proposals_dir = dir.join("proposals");
    if proposals_dir.is_dir() {
        for entry in sorted_json_files(&proposals_dir)? {
            let pf: ProposalFile = read_json(&entry)?;
            if let Some(g) = glyphs.get_mut(&pf.glyph) {
                g.proposals.insert(pf.id, pf.proposal);
            }
        }
    }
    Ok(StyleDocument {
        style,
        kerning,
        glyphs,
    })
}

fn save_style_dir(
    dir: &Path,
    style_doc: &StyleDocument,
    policy: ShardingPolicy,
) -> Result<(), String> {
    use std::collections::BTreeSet;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write_canonical_json(&dir.join("style.json"), &style_doc.style)?;

    let kern_dir = dir.join("kerning");
    let mut written_kern: BTreeSet<String> = BTreeSet::new();
    if !style_doc.kerning.is_empty() {
        fs::create_dir_all(&kern_dir).map_err(|e| format!("{}: {e}", kern_dir.display()))?;
        for (name, table) in &style_doc.kerning {
            let safe_name = sanitize_single_segment(name, "kerning shard")?;
            let fname = format!("{safe_name}.json");
            write_canonical_json(&kern_dir.join(&fname), table)?;
            written_kern.insert(fname);
        }
    }
    remove_stale_json_files(&kern_dir, &written_kern)?;

    let glyphs_dir = dir.join("glyphs");
    fs::create_dir_all(&glyphs_dir).map_err(|e| format!("{}: {e}", glyphs_dir.display()))?;
    let mut shards: BTreeMap<String, BTreeMap<String, Glyph>> = BTreeMap::new();
    let mut staged_proposals: Vec<(String, ProposalFile)> = Vec::new();
    for (name, glyph) in &style_doc.glyphs {
        let shard = shard_for_glyph(name, glyph, policy);
        let mut clean_glyph = glyph.clone();
        if !clean_glyph.proposals.is_empty() {
            for (pid, prop) in &clean_glyph.proposals {
                staged_proposals.push((
                    proposal_filename(name, pid),
                    ProposalFile {
                        glyph: name.clone(),
                        id: pid.clone(),
                        proposal: prop.clone(),
                    },
                ));
            }
            clean_glyph.proposals.clear();
        }
        shards
            .entry(shard)
            .or_default()
            .insert(name.clone(), clean_glyph);
    }
    let mut written_shards: BTreeSet<String> = BTreeSet::new();
    for (shard, shard_glyphs) in shards {
        let fname = format!("{shard}.json");
        let file = GlyphShardFile {
            format_shard: "glyphs".to_owned(),
            glyphs: shard_glyphs,
        };
        write_canonical_json(&glyphs_dir.join(&fname), &file)?;
        written_shards.insert(fname);
    }
    remove_stale_json_files(&glyphs_dir, &written_shards)?;

    let prop_dir = dir.join("proposals");
    let mut written_props: BTreeSet<String> = BTreeSet::new();
    if !staged_proposals.is_empty() {
        fs::create_dir_all(&prop_dir).map_err(|e| format!("{}: {e}", prop_dir.display()))?;
        for (fname, pf) in staged_proposals {
            write_canonical_json(&prop_dir.join(&fname), &pf)?;
            written_props.insert(fname);
        }
    }
    remove_stale_json_files(&prop_dir, &written_props)?;
    Ok(())
}

/// Remove stale managed `.json` files left behind in a previous `split` / `fmt` write (H8 fix).
fn remove_stale_json_files(
    dir: &Path,
    keep: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in sorted_json_files(dir)? {
        let fname = entry
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !keep.contains(&fname) {
            fs::remove_file(&entry)
                .map_err(|e| format!("removing stale {}: {e}", entry.display()))?;
        }
    }
    Ok(())
}

/// Deterministic, case-insensitive-filesystem-safe proposal filename (`<glyph>--<id>.json`).
fn proposal_filename(glyph_name: &str, proposal_id: &str) -> String {
    let g_slug = sanitize_shard(glyph_name);
    let p_slug = sanitize_shard(proposal_id);
    if g_slug == glyph_name && p_slug == proposal_id {
        format!("{g_slug}--{p_slug}.json")
    } else {
        let tag =
            crate::canonical::sha256_bytes_hex(format!("{glyph_name}\0{proposal_id}").as_bytes());
        format!("{g_slug}--{p_slug}-{}.json", &tag[..8])
    }
}

fn load_features(dir: &Path) -> Result<Option<FeaturesDocument>, String> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let main_fea = read_optional_text(&dir.join("main.fea"))?;
    let recipes: Vec<FeatureRecipe> =
        read_optional_json(&dir.join("recipes.json"))?.unwrap_or_default();
    let mut generated = BTreeMap::new();
    let gen_dir = dir.join("generated");
    if gen_dir.is_dir() {
        read_text_tree(&gen_dir, &gen_dir, &mut generated)?;
    }
    let mut includes = BTreeMap::new();
    let inc_dir = dir.join("includes");
    if inc_dir.is_dir() {
        read_text_tree(&inc_dir, &inc_dir, &mut includes)?;
    }
    Ok(Some(FeaturesDocument {
        main_fea,
        recipes,
        generated,
        includes,
    }))
}

fn save_features(dir: &Path, features: &FeaturesDocument) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Some(main) = &features.main_fea {
        fs::write(dir.join("main.fea"), ensure_lf(main)).map_err(|e| e.to_string())?;
    }
    if !features.recipes.is_empty() {
        write_canonical_json(&dir.join("recipes.json"), &features.recipes)?;
    }
    if !features.generated.is_empty() {
        let gen_dir = dir.join("generated");
        write_text_tree(&gen_dir, &features.generated)?;
    }
    if !features.includes.is_empty() {
        let inc_dir = dir.join("includes");
        write_text_tree(&inc_dir, &features.includes)?;
    }
    Ok(())
}

fn read_text_tree(
    root: &Path,
    cur: &Path,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(cur)
        .map_err(|e| format!("{}: {e}", cur.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let p = entry.path();
        if p.is_dir() {
            read_text_tree(root, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let content = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            out.insert(rel, content);
        }
    }
    Ok(())
}

fn write_text_tree(root: &Path, files: &BTreeMap<String, String>) -> Result<(), String> {
    for (rel, content) in files {
        let rel_path = sanitize_rel_subpath(rel)?;
        let dst = root.join(rel_path);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::write(&dst, ensure_lf(content)).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    Ok(())
}

pub(crate) fn sanitize_rel_subpath(rel: &str) -> Result<std::path::PathBuf, String> {
    use std::path::Component;
    if rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.starts_with('/')
        || has_windows_drive_prefix(rel)
    {
        return Err(format!("invalid relative subpath {rel:?}"));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(format!("invalid relative subpath {rel:?}"));
    }
    let mut clean = std::path::PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => return Err(format!("path traversal forbidden in subpath {rel:?}")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("empty relative subpath {rel:?}"));
    }
    Ok(clean)
}

fn sanitize_single_segment<'a>(name: &'a str, kind: &str) -> Result<&'a str, String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || has_windows_drive_prefix(name)
    {
        return Err(format!(
            "invalid {kind} key {name:?}: path traversal or separator forbidden"
        ));
    }
    let clean =
        sanitize_rel_subpath(name).map_err(|e| format!("invalid {kind} key {name:?}: {e}"))?;
    if clean.components().count() != 1 {
        return Err(format!(
            "invalid {kind} key {name:?}: must be a single path segment"
        ));
    }
    Ok(name)
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn load_proofs(dir: &Path) -> Result<Option<ProofsDocument>, String> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let production_baseline: Option<ProductionBaseline> =
        read_optional_json(&dir.join("production-baseline.json"))?;
    let shaping: Vec<ShapingAssertion> =
        read_optional_json(&dir.join("shaping.json"))?.unwrap_or_default();
    let specimens: Vec<ProofSpecimen> =
        read_optional_json(&dir.join("specimens.json"))?.unwrap_or_default();
    Ok(Some(ProofsDocument {
        production_baseline,
        shaping,
        specimens,
    }))
}

fn save_proofs(dir: &Path, proofs: &ProofsDocument) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if let Some(base) = &proofs.production_baseline {
        write_canonical_json(&dir.join("production-baseline.json"), base)?;
    }
    if !proofs.shaping.is_empty() {
        write_canonical_json(&dir.join("shaping.json"), &proofs.shaping)?;
    }
    if !proofs.specimens.is_empty() {
        write_canonical_json(&dir.join("specimens.json"), &proofs.specimens)?;
    }
    Ok(())
}

fn sorted_json_files(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let p = entry.map_err(|e| e.to_string())?.path();
        if p.is_file() && p.extension().is_some_and(|e| e == "json") {
            files.push(p);
        }
    }
    files.sort();
    Ok(files)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_optional_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    if !path.exists() {
        return Ok(None);
    }
    read_json(path).map(Some)
}

fn read_optional_text(path: &Path) -> Result<Option<String>, String> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read_to_string(path)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn write_canonical_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = to_canonical_json(value)?;
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn ensure_lf(text: &str) -> String {
    let mut normalized = text.replace("\r\n", "\n");
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    normalized
}
