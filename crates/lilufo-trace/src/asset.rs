//! Content-addressed specimen image resolution and SHA-256 verification.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use img2bez::image::{self, GrayImage};
use lilufo::model::{AssetPointer, Document};
use sha2::{Digest, Sha256};

/// A resolved specimen sheet image decoded into 8-bit grayscale.
#[derive(Clone, Debug)]
pub struct ResolvedSpecimen {
    pub path: PathBuf,
    pub sha256: String,
    pub image: GrayImage,
}

/// Cache of decoded specimen sheet images keyed by `sheet_id`.
#[derive(Default)]
pub struct SpecimenCache {
    sheets: BTreeMap<String, ResolvedSpecimen>,
}

impl SpecimenCache {
    pub fn get_or_load(
        &mut self,
        doc: &Document,
        lilufo_path: &Path,
        specimen_dir: Option<&Path>,
        sheet_id: &str,
    ) -> Result<&ResolvedSpecimen, String> {
        if !self.sheets.contains_key(sheet_id) {
            let resolved = resolve_specimen_image(doc, lilufo_path, specimen_dir, sheet_id)?;
            self.sheets.insert(sheet_id.to_owned(), resolved);
        }
        Ok(&self.sheets[sheet_id])
    }
}

/// Resolve, SHA-256 verify, and decode the specimen image referenced by `sheet_id`.
pub fn resolve_specimen_image(
    doc: &Document,
    lilufo_path: &Path,
    specimen_dir: Option<&Path>,
    sheet_id: &str,
) -> Result<ResolvedSpecimen, String> {
    let specimens = doc
        .specimens
        .as_ref()
        .ok_or_else(|| format!("document has no specimens.json (needed for sheet {sheet_id:?})"))?;
    let sheet = specimens
        .sheets
        .get(sheet_id)
        .ok_or_else(|| format!("specimen sheet {sheet_id:?} not found in specimens.json"))?;
    let asset = doc.font.assets.get(&sheet.asset).ok_or_else(|| {
        format!(
            "asset pointer {:?} referenced by sheet {sheet_id:?} not found in font.assets",
            sheet.asset
        )
    })?;

    let path = resolve_asset_path(asset, lilufo_path, specimen_dir)?;
    let bytes = fs::read(&path)
        .map_err(|e| format!("failed to read specimen image {}: {e}", path.display()))?;

    let actual_sha = sha256_hex(&bytes);
    verify_asset_sha256(asset, &actual_sha, &path)?;

    let decoded = image::load_from_memory(&bytes)
        .map_err(|e| format!("failed to decode specimen image {}: {e}", path.display()))?
        .into_luma8();

    Ok(ResolvedSpecimen {
        path,
        sha256: actual_sha,
        image: decoded,
    })
}

/// Locate an asset URI on disk across `--specimen-dir`, `<lilufo_path>`, `<lilufo_path>/..`,
/// and `<lilufo_path>/../..`.
pub fn resolve_asset_path(
    asset: &AssetPointer,
    lilufo_path: &Path,
    specimen_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let raw_uri = asset.uri.trim();
    let stripped = raw_uri
        .strip_prefix("local://")
        .or_else(|| raw_uri.strip_prefix("file://"))
        .unwrap_or(raw_uri);

    if stripped.is_empty() {
        return Err(format!("empty asset URI {:?}", asset.uri));
    }

    let rel_path = Path::new(stripped);
    let mut candidates: Vec<PathBuf> = Vec::new();

    if rel_path.is_absolute() {
        candidates.push(rel_path.to_path_buf());
    }

    if let Some(dir) = specimen_dir {
        candidates.push(dir.join(rel_path));
        if let Some(name) = rel_path.file_name() {
            candidates.push(dir.join(name));
        }
    }

    // Build base directories from `<lilufo_path>`, `<lilufo_path>/..`, and `<lilufo_path>/../..`.
    let base_dir = if lilufo_path.is_dir() {
        lilufo_path.to_path_buf()
    } else {
        lilufo_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };

    let mut search_roots = vec![base_dir.clone()];
    if let Some(p1) = base_dir.parent() {
        search_roots.push(p1.to_path_buf());
        if let Some(p2) = p1.parent() {
            search_roots.push(p2.to_path_buf());
        }
    }
    // Also check direct ancestors of `lilufo_path` itself if `lilufo_path` was a file.
    if !lilufo_path.is_dir()
        && let Some(p1) = lilufo_path.parent()
        && let Some(p2) = p1.parent()
        && let Some(p3) = p2.parent()
    {
        search_roots.push(p3.to_path_buf());
    }

    for root in &search_roots {
        candidates.push(root.join(rel_path));
    }

    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let searched = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "could not locate specimen asset URI {:?}; searched: {searched}",
        asset.uri
    ))
}

fn verify_asset_sha256(asset: &AssetPointer, actual_hex: &str, path: &Path) -> Result<(), String> {
    let expected_raw = asset.sha256.trim();
    if expected_raw.is_empty() {
        return Ok(());
    }
    let expected = expected_raw
        .strip_prefix("sha256:")
        .unwrap_or(expected_raw)
        .to_ascii_lowercase();
    if actual_hex != expected {
        return Err(format!(
            "SHA-256 mismatch for {}: expected {expected}, got {actual_hex}",
            path.display()
        ));
    }
    Ok(())
}

/// Compute lowercase hex SHA-256 digest of raw bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
