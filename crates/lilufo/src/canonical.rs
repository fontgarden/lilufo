//! Normative canonical JSON serialization, 4-decimal coordinate normalization, and SHA-256 hashing.

use serde::Serialize;
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};

/// Normalize a floating-point coordinate per spec §2.3:
/// round to at most 4 decimal places, normalize `-0.0` to `0`, and emit exact integers for whole units.
pub fn normalize_number(value: f64) -> Result<Value, String> {
    if !value.is_finite() {
        return Err(format!("non-finite coordinate {value}"));
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        Ok(Value::Number(Number::from(clean as i64)))
    } else {
        Number::from_f64(clean)
            .map(Value::Number)
            .ok_or_else(|| format!("cannot represent {clean} as JSON number"))
    }
}

/// Recursively normalize all numeric values in a JSON tree to canonical 4-decimal / integer representation.
pub fn normalize_value(value: Value) -> Result<Value, String> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(Value::Number(Number::from(i)))
            } else if let Some(u) = n.as_u64() {
                Ok(Value::Number(Number::from(u)))
            } else if let Some(f) = n.as_f64() {
                normalize_number(f)
            } else {
                Ok(Value::Number(n))
            }
        }
        Value::Array(items) => items
            .into_iter()
            .map(normalize_value)
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k, normalize_value(v)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other),
    }
}

/// Format any `Serialize` value into normative canonical `lilufo` JSON with LF ending.
///
/// Block structures use 2-space indentation, while leaf arrays (contour segments, coordinate tuples,
/// kerning pairs, anchors, and compact small objects) serialize cleanly on a single line.
pub fn to_canonical_json<T: Serialize>(value: &T) -> Result<String, String> {
    let raw = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let normalized = normalize_value(raw)?;
    let mut out = String::new();
    format_value(&normalized, 0, &mut out);
    out.push('\n');
    Ok(out)
}

/// Compute the 16-hex-character canonical content hash of a serializable value,
/// omitting top-level `"sha256"` and `"proposals"` keys per spec §2.5.
pub fn sha256_short<T: Serialize>(value: &T) -> Result<String, String> {
    let full = sha256_full(value)?;
    Ok(full[..16].to_owned())
}

/// Compute the full 64-hex-character SHA-256 digest of raw binary asset bytes.
pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

/// Compute the full 64-hex-character SHA-256 content hash over compact canonical JSON bytes.
pub fn sha256_full<T: Serialize>(value: &T) -> Result<String, String> {
    let mut raw = serde_json::to_value(value).map_err(|e| e.to_string())?;
    if let Value::Object(map) = &mut raw {
        map.remove("sha256");
        map.remove("proposals");
    }
    let normalized = normalize_value(raw)?;
    let bytes = serde_json::to_vec(&normalized).map_err(|e| e.to_string())?;
    Ok(sha256_bytes_hex(&bytes))
}

fn format_value(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            if is_inline_array(items) {
                format_inline(value, out);
                return;
            }
            out.push_str("[\n");
            for (idx, item) in items.iter().enumerate() {
                push_indent(indent + 2, out);
                format_value(item, indent + 2, out);
                if idx + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            if is_inline_object(map) {
                format_inline(value, out);
                return;
            }
            out.push_str("{\n");
            for (idx, (key, val)) in map.iter().enumerate() {
                push_indent(indent + 2, out);
                out.push_str(&serde_json::to_string(key).expect("string serializes"));
                out.push_str(": ");
                format_value(val, indent + 2, out);
                if idx + 1 < map.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push('}');
        }
        _ => {
            out.push_str(&serde_json::to_string(value).expect("primitive serializes"));
        }
    }
}

fn is_inline_array(items: &[Value]) -> bool {
    // Segment tuples, coordinate arrays `[[x, y], ...]`, kerning pairs, and flat primitive arrays
    // serialize on one line for 1-line Git diffs and `edit_file` uniqueness.
    if items.len() > 16 {
        return false;
    }
    if items.iter().all(is_scalar) {
        return true;
    }
    // Segment tuple: starts with operator string (`M`, `L`, `Q`, `C`, `H`, `Z`, `Q_RING`).
    if let Some(op) = items.first().and_then(Value::as_str)
        && matches!(op, "M" | "L" | "Q" | "C" | "H" | "Z" | "Q_RING")
    {
        return true;
    }
    // Array of 2D points `[[x, y], ...]` (sample coordinate rows, baseline_px, piecewise axis map).
    if items.iter().all(|v| {
        v.as_array()
            .is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_number))
    }) {
        return true;
    }
    // Kerning pair `[side1, side2, {loc: val}]`.
    if items.len() == 3
        && items[0].is_string()
        && items[1].is_string()
        && items[2]
            .as_object()
            .is_some_and(|m| m.len() <= 8 && m.values().all(Value::is_number))
    {
        return true;
    }
    false
}

fn is_inline_object(map: &Map<String, Value>) -> bool {
    if map.len() > 6 {
        return false;
    }
    let all_compact = map.values().all(|v| {
        is_scalar(v)
            || v.as_array()
                .is_some_and(|a| a.len() <= 4 && a.iter().all(is_scalar))
    });
    if !all_compact {
        return false;
    }
    let mut probe = String::new();
    format_inline(&Value::Object(map.clone()), &mut probe);
    probe.len() <= 110
}

fn is_scalar(v: &Value) -> bool {
    matches!(
        v,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

fn format_inline(value: &Value, out: &mut String) {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                format_inline(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (idx, (k, v)) in map.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                out.push_str(&serde_json::to_string(k).expect("string serializes"));
                out.push_str(": ");
                format_inline(v, out);
            }
            out.push('}');
        }
        _ => out.push_str(&serde_json::to_string(value).expect("primitive serializes")),
    }
}

fn push_indent(spaces: usize, out: &mut String) {
    for _ in 0..spaces {
        out.push(' ');
    }
}
