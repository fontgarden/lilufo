//! Content-addressed specimen image resolution and SHA-256 verification.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use img2bez::image::{self, GrayImage};
use lilufo::model::{AssetPointer, Document};
use sha2::{Digest, Sha256};

/// Maximum specimen image file size read into memory (64 MiB).
pub const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;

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

    // Require a non-empty SHA-256 digest before touching the filesystem.
    if asset.sha256.trim().is_empty() {
        return Err(format!(
            "asset pointer {:?} is missing a required sha256 digest",
            sheet.asset
        ));
    }

    let path = resolve_asset_path(asset, lilufo_path, specimen_dir)?;

    // Check file size BEFORE reading into RAM to block DoS / unbounded reads.
    let meta = fs::metadata(&path)
        .map_err(|e| format!("failed to inspect specimen image {}: {e}", path.display()))?;
    let file_len = meta.len();
    if file_len > MAX_ASSET_BYTES {
        return Err(format!(
            "specimen image {} ({file_len} bytes) exceeds maximum allowed size ({MAX_ASSET_BYTES} bytes)",
            path.display()
        ));
    }
    if asset.size > 0 && file_len != asset.size {
        return Err(format!(
            "asset size / SHA-256 mismatch for {}: expected {} bytes, got {file_len} bytes",
            path.display(),
            asset.size
        ));
    }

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

/// Locate an asset URI on disk strictly confined inside the `.lilufo` package root, an explicit
/// `--specimen-dir`, or (for `local://.local-specimens/...` / `local://.cache/...`) a dedicated
/// local specimen cache directory.
///
/// Forbids `file://` URIs, absolute paths, `..` traversal, backslashes, and symlinks escaping
/// the allowed canonical root directories.
pub fn resolve_asset_path(
    asset: &AssetPointer,
    lilufo_path: &Path,
    specimen_dir: Option<&Path>,
) -> Result<PathBuf, String> {
    let raw_uri = asset.uri.trim();
    if raw_uri.is_empty() {
        return Err(format!("empty asset URI {:?}", asset.uri));
    }
    if raw_uri.starts_with("file://") {
        return Err(format!(
            "file:// asset URI {:?} is forbidden; use a relative or local:// path",
            asset.uri
        ));
    }

    let is_local_scheme = raw_uri.starts_with("local://");
    let stripped = raw_uri
        .strip_prefix("local://")
        .or_else(|| raw_uri.strip_prefix("pkg://"))
        .unwrap_or(raw_uri);

    if stripped.is_empty()
        || stripped.contains('\0')
        || stripped.contains('\\')
        || stripped.starts_with('/')
        || has_windows_drive_prefix(stripped)
    {
        return Err(format!(
            "forbidden or malformed asset URI {:?}: must be a clean relative path",
            asset.uri
        ));
    }

    let rel_path = sanitize_asset_rel_path(stripped, &asset.uri)?;

    // Build canonical allowed `(root_dir, candidate_path)` pairs.
    let mut checks: Vec<(PathBuf, PathBuf)> = Vec::new();

    if let Some(dir) = specimen_dir {
        checks.push((dir.to_path_buf(), dir.join(&rel_path)));
        if let Some(name) = rel_path.file_name() {
            checks.push((dir.to_path_buf(), dir.join(name)));
        }
    }

    let base_dir = if lilufo_path.is_dir() {
        lilufo_path.to_path_buf()
    } else {
        lilufo_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };

    // Always allow paths confined strictly inside the `.lilufo` package root.
    checks.push((base_dir.clone(), base_dir.join(&rel_path)));

    // For `local://.local-specimens/...` or `local://.cache/...`, allow repository-level
    // specimen cache directories up to 2 ancestors above the package, strictly confined inside
    // that `.local-specimens` or `.cache` subdirectory.
    if is_local_scheme
        && let Some(first_comp) = rel_path.components().next()
        && let Component::Normal(first_seg) = first_comp
        && (first_seg == ".local-specimens" || first_seg == ".cache")
    {
        let mut ancestor = base_dir.parent();
        for _ in 0..2 {
            let Some(parent) = ancestor else {
                break;
            };
            let allowed_cache_root = parent.join(first_seg);
            checks.push((allowed_cache_root, parent.join(&rel_path)));
            ancestor = parent.parent();
        }
    }

    let mut searched = Vec::new();
    for (root, candidate) in checks {
        searched.push(candidate.display().to_string());
        if !candidate.is_file() {
            continue;
        }
        let canon_root = fs::canonicalize(&root).map_err(|e| {
            format!(
                "failed to canonicalize allowed asset root {}: {e}",
                root.display()
            )
        })?;
        let canon_candidate = fs::canonicalize(&candidate).map_err(|e| {
            format!(
                "failed to canonicalize specimen asset {}: {e}",
                candidate.display()
            )
        })?;
        if !canon_candidate.starts_with(&canon_root) {
            return Err(format!(
                "specimen asset URI {:?} resolves outside allowed root {}",
                asset.uri,
                canon_root.display()
            ));
        }
        return Ok(canon_candidate);
    }

    Err(format!(
        "could not locate specimen asset URI {:?}; searched: {}",
        asset.uri,
        searched.join(", ")
    ))
}

fn sanitize_asset_rel_path(stripped: &str, raw_uri: &str) -> Result<PathBuf, String> {
    let p = Path::new(stripped);
    if p.is_absolute() {
        return Err(format!("absolute asset URI {raw_uri:?} is forbidden"));
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path traversal forbidden in asset URI {raw_uri:?}"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("empty relative path in asset URI {raw_uri:?}"));
    }
    Ok(clean)
}

fn has_windows_drive_prefix(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn verify_asset_sha256(asset: &AssetPointer, actual_hex: &str, path: &Path) -> Result<(), String> {
    let expected_raw = asset.sha256.trim();
    if expected_raw.is_empty() {
        return Err(format!(
            "missing required SHA-256 digest for asset {}",
            path.display()
        ));
    }
    let expected = expected_raw
        .strip_prefix("sha256:")
        .unwrap_or(expected_raw)
        .to_ascii_lowercase();
    if actual_hex != expected {
        // Deliberately omit `actual_hex` to prevent hash-oracle probing of local files.
        return Err(format!(
            "SHA-256 mismatch for {}: expected {expected}",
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
