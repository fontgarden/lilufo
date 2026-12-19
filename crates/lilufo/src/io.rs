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
    Glyph, KerningTable, ProductionBaseline, ProofSpecimen, ProofsDocument, ShapingAssertion,
    ShardingPolicy, SpecimensDocument, StyleDocument, StyleInfo,
};

#[derive(Serialize, Deserialize)]
struct GlyphShardFile {
    format_shard: String,
    glyphs: BTreeMap<String, Glyph>,
}

#[derive(Serialize, Deserialize)]
struct StreamRecord {
    path: String,
    data: Value,
}

/// Deterministic block-shard name for a glyph (spec §6.2), producing lowercase ASCII filenames
/// with zero case-mangling on macOS/Windows filesystems.
pub fn shard_for_glyph(name: &str, glyph: &Glyph, policy: ShardingPolicy) -> String {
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
            0x0021..=0x007E => "latn-ascii".to_owned(),
            0x00A0..=0x024F | 0x1E00..=0x1EFF => "latn-ext".to_owned(),
            0x02B0..=0x036F => "marks".to_owned(),
            0x0370..=0x03FF | 0x1F00..=0x1FFF => "grek".to_owned(),
            0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => "cyrl".to_owned(),
            0x0590..=0x05FF => "hebr".to_owned(),
            0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF => "arab".to_owned(),
            0x0900..=0x097F => "deva".to_owned(),
            0x0E00..=0x0E7F => "thai".to_owned(),
            0x2000..=0x2BFF => "punct-symbols".to_owned(),
            0x3040..=0x309F => "hrkt-hiragana".to_owned(),
            0x30A0..=0x30FF => "hrkt-katakana".to_owned(),
            0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => {
                format!("hang-u{:04x}", cp & !0xFF)
            }
            0x3400..=0x4DBF | 0x4E00..=0x9FFF => format!("hani-u{:04x}", cp & !0xFF),
            _ => glyph
                .script
                .as_deref()
                .map_or_else(|| "other".to_owned(), sanitize_shard),
        };
    }

    match glyph.script.as_deref() {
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
            save_style_dir(&dir.join("styles").join(key), style_doc, policy)?;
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

/// Save a `Document` as a sorted single-file streaming `.lilufo.jsonl`.
pub fn save_jsonl(doc: &Document, path: &Path) -> Result<(), String> {
    let entries = collect_stream_entries(doc)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut out = String::new();
    for entry in entries {
        let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        out.push_str(&line);
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}

/// Load a streaming `.lilufo.jsonl` bundle into a `Document`.
pub fn load_jsonl(path: &Path) -> Result<Document, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut entries = BTreeMap::new();
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let rec: StreamRecord = serde_json::from_str(line)
            .map_err(|e| format!("{}:{}: {e}", path.display(), idx + 1))?;
        entries.insert(rec.path, rec.data);
    }
    from_stream_entries(&entries)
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
            map.insert(
                format!("{prefix}kerning/{k}.json"),
                serde_json::to_value(table).map_err(|e| e.to_string())?,
            );
        }
        let mut shards: BTreeMap<String, BTreeMap<String, Glyph>> = BTreeMap::new();
        for (name, glyph) in glyphs {
            let shard = shard_for_glyph(name, glyph, policy);
            shards
                .entry(shard)
                .or_default()
                .insert(name.clone(), glyph.clone());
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
            push_style(
                &mut map,
                &format!("styles/{key}/"),
                &s.style,
                &s.kerning,
                &s.glyphs,
            )?;
        }
    } else if let Some(style) = &doc.style {
        push_style(&mut map, "", style, &doc.kerning, &doc.glyphs)?;
    }

    Ok(map
        .into_iter()
        .map(|(path, data)| StreamRecord { path, data })
        .collect())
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
        }
    }
    let features = (!features.recipes.is_empty()
        || features.main_fea.is_some()
        || !features.generated.is_empty())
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
            glyphs.extend(shard.glyphs);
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
            glyphs.extend(shard.glyphs);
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
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write_canonical_json(&dir.join("style.json"), &style_doc.style)?;
    if !style_doc.kerning.is_empty() {
        let kern_dir = dir.join("kerning");
        fs::create_dir_all(&kern_dir).map_err(|e| format!("{}: {e}", kern_dir.display()))?;
        for (name, table) in &style_doc.kerning {
            write_canonical_json(&kern_dir.join(format!("{name}.json")), table)?;
        }
    }
    let glyphs_dir = dir.join("glyphs");
    fs::create_dir_all(&glyphs_dir).map_err(|e| format!("{}: {e}", glyphs_dir.display()))?;
    let mut shards: BTreeMap<String, BTreeMap<String, Glyph>> = BTreeMap::new();
    for (name, glyph) in &style_doc.glyphs {
        let shard = shard_for_glyph(name, glyph, policy);
        shards
            .entry(shard)
            .or_default()
            .insert(name.clone(), glyph.clone());
    }
    for (shard, shard_glyphs) in shards {
        let file = GlyphShardFile {
            format_shard: "glyphs".to_owned(),
            glyphs: shard_glyphs,
        };
        write_canonical_json(&glyphs_dir.join(format!("{shard}.json")), &file)?;
    }
    Ok(())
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
        let mut entries: Vec<_> = fs::read_dir(&gen_dir)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let p = entry.path();
            if p.is_file() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let content = fs::read_to_string(&p).map_err(|e| e.to_string())?;
                generated.insert(name, content);
            }
        }
    }
    Ok(Some(FeaturesDocument {
        main_fea,
        recipes,
        generated,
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
        fs::create_dir_all(&gen_dir).map_err(|e| e.to_string())?;
        for (name, fea) in &features.generated {
            fs::write(gen_dir.join(name), ensure_lf(fea)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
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
