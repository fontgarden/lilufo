//! Normative canonical JSON serialization, schema-ordered formatting, 4-decimal coordinate
//! normalization, and RFC 8785 (JCS) SHA-256 content hashing.

use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use sha2::{Digest, Sha256};

/// Order-preserving JSON AST used to guarantee normative schema field order on disk
/// without requiring external `indexmap` dependencies or breaking `BTreeMap` lexicographical order.
#[derive(Clone, Debug, PartialEq)]
enum OrderedJson {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    /// Lossless IEEE-754 float preserved inside opaque `extensions`, `migrated_vendor_data`, and
    /// component transform fields (`affine`, `scale`, `skew`) so `F2Dot14` / `f32` precision is never lost.
    ExactFloat(f64),
    String(String),
    Array(Vec<OrderedJson>),
    Object(Vec<(String, OrderedJson)>),
}

impl OrderedJson {
    fn is_scalar(&self) -> bool {
        matches!(
            self,
            Self::Null
                | Self::Bool(_)
                | Self::Int(_)
                | Self::Uint(_)
                | Self::Float(_)
                | Self::ExactFloat(_)
                | Self::String(_)
        )
    }

    fn is_number(&self) -> bool {
        matches!(
            self,
            Self::Int(_) | Self::Uint(_) | Self::Float(_) | Self::ExactFloat(_)
        )
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[OrderedJson]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    fn as_object(&self) -> Option<&[(String, OrderedJson)]> {
        match self {
            Self::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }
}

/// Normalize a floating-point coordinate per spec §2.3:
/// reject non-finite values, round to at most 4 decimal places, normalize `-0.0` to `0`,
/// and emit exact integers when the fractional part is zero.
fn normalize_f64(value: f64, exact: bool) -> Result<OrderedJson, String> {
    if !value.is_finite() {
        return Err(format!("non-finite coordinate {value}"));
    }
    if exact {
        let clean = if value == 0.0 { 0.0 } else { value };
        return if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
            Ok(OrderedJson::Int(clean as i64))
        } else {
            Ok(OrderedJson::ExactFloat(clean))
        };
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    if clean.fract() == 0.0 && clean.abs() < 9.0e15 {
        Ok(OrderedJson::Int(clean as i64))
    } else {
        Ok(OrderedJson::Float(clean))
    }
}

/// Format a normalized `OrderedJson` scalar to JSON text.
fn write_scalar(value: &OrderedJson, out: &mut String) {
    match value {
        OrderedJson::Null => out.push_str("null"),
        OrderedJson::Bool(true) => out.push_str("true"),
        OrderedJson::Bool(false) => out.push_str("false"),
        OrderedJson::Int(i) => out.push_str(&i.to_string()),
        OrderedJson::Uint(u) => out.push_str(&u.to_string()),
        OrderedJson::Float(f) => {
            // Normalized floats have at most 4 decimal places and non-zero fractional part.
            let mut s = format!("{f:.4}");
            while s.ends_with('0') {
                s.pop();
            }
            if s.ends_with('.') {
                s.pop();
            }
            if s == "-0" {
                out.push('0');
            } else {
                out.push_str(&s);
            }
        }
        OrderedJson::ExactFloat(f) => {
            let clean = if *f == 0.0 { 0.0 } else { *f };
            out.push_str(&serde_json::to_string(&clean).expect("finite float serializes"));
        }
        OrderedJson::String(s) => {
            out.push_str(&serde_json::to_string(s).expect("string serializes"));
        }
        OrderedJson::Array(_) | OrderedJson::Object(_) => {
            unreachable!("write_scalar called on container");
        }
    }
}

/// Format any `Serialize` value into normative canonical `lilufo` JSON with LF ending.
///
/// Structural fields preserve exact schema order (keeping metadata and metrics ahead of contour
/// arrays), user maps (`BTreeMap`) sort in UTF-8 lexicographical order, numbers round to <= 4
/// decimal places, and compact rows (segments, sample coordinates, anchors, kerning pairs)
/// serialize on one line.
pub fn to_canonical_json<T: Serialize>(value: &T) -> Result<String, String> {
    let ast = to_ordered_json(value)?;
    let mut out = String::new();
    format_value(&ast, 0, &mut out);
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

/// Compute the full 64-hex-character SHA-256 content hash over RFC 8785 (JCS) canonical JSON bytes
/// with top-level `"sha256"` and `"proposals"` omitted (spec §2.5).
pub fn sha256_full<T: Serialize>(value: &T) -> Result<String, String> {
    let mut ast = to_ordered_json(value)?;
    if let OrderedJson::Object(entries) = &mut ast {
        entries.retain(|(k, _)| k != "sha256" && k != "proposals");
    }
    let mut jcs = String::new();
    write_jcs(&ast, &mut jcs);
    Ok(sha256_bytes_hex(jcs.as_bytes()))
}

/// Serialize `OrderedJson` using RFC 8785 (JSON Canonicalization Scheme):
/// no extraneous whitespace, keys sorted by UTF-16 code-unit order, normalized numbers.
fn write_jcs(value: &OrderedJson, out: &mut String) {
    match value {
        OrderedJson::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_jcs(item, out);
            }
            out.push(']');
        }
        OrderedJson::Object(entries) => {
            let mut sorted: Vec<&(String, OrderedJson)> = entries.iter().collect();
            sorted.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (idx, (k, v)) in sorted.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("string serializes"));
                out.push(':');
                write_jcs(v, out);
            }
            out.push('}');
        }
        scalar => write_scalar(scalar, out),
    }
}

fn format_value(value: &OrderedJson, indent: usize, out: &mut String) {
    match value {
        OrderedJson::Array(items) => {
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
        OrderedJson::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            if is_inline_object(entries) {
                format_inline(value, out);
                return;
            }
            out.push_str("{\n");
            for (idx, (key, val)) in entries.iter().enumerate() {
                push_indent(indent + 2, out);
                out.push_str(&serde_json::to_string(key).expect("string serializes"));
                out.push_str(": ");
                format_value(val, indent + 2, out);
                if idx + 1 < entries.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(indent, out);
            out.push('}');
        }
        scalar => write_scalar(scalar, out),
    }
}

fn is_inline_array(items: &[OrderedJson]) -> bool {
    if items.len() > 16 {
        return false;
    }
    if items.iter().all(OrderedJson::is_scalar) {
        return true;
    }
    // Segment tuple: starts with operator string (`M`, `L`, `Q`, `C`, `H`, `Z`, `ZC`, `ZQ`, `Q_RING`).
    if let Some(op) = items.first().and_then(OrderedJson::as_str)
        && matches!(
            op,
            "M" | "L" | "Q" | "C" | "H" | "Z" | "ZC" | "ZQ" | "Q_RING"
        )
    {
        return true;
    }
    // Array of 2D points `[[x, y], ...]` (sample coordinate rows, baseline_px, piecewise axis map).
    if items.iter().all(|v| {
        v.as_array()
            .is_some_and(|a| a.len() == 2 && a.iter().all(OrderedJson::is_number))
    }) {
        return true;
    }
    // Kerning pair `[side1, side2, {loc: val}]`.
    if items.len() == 3
        && items[0].as_str().is_some()
        && items[1].as_str().is_some()
        && items[2]
            .as_object()
            .is_some_and(|m| m.len() <= 8 && m.iter().all(|(_, v)| v.is_number()))
    {
        return true;
    }
    false
}

fn is_inline_object(entries: &[(String, OrderedJson)]) -> bool {
    if entries.len() > 6 {
        return false;
    }
    let all_compact = entries.iter().all(|(_, v)| {
        v.is_scalar()
            || v.as_array()
                .is_some_and(|a| a.len() <= 4 && a.iter().all(OrderedJson::is_scalar))
    });
    if !all_compact {
        return false;
    }
    let mut probe = String::new();
    format_inline(&OrderedJson::Object(entries.to_vec()), &mut probe);
    probe.len() <= 110
}

fn format_inline(value: &OrderedJson, out: &mut String) {
    match value {
        OrderedJson::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                format_inline(item, out);
            }
            out.push(']');
        }
        OrderedJson::Object(entries) => {
            out.push('{');
            for (idx, (k, v)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                out.push_str(&serde_json::to_string(k).expect("string serializes"));
                out.push_str(": ");
                format_inline(v, out);
            }
            out.push('}');
        }
        scalar => write_scalar(scalar, out),
    }
}

fn push_indent(spaces: usize, out: &mut String) {
    for _ in 0..spaces {
        out.push(' ');
    }
}

// ---------------------------------------------------------------------------
// Direct order-preserving serde Serializer -> OrderedJson
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct SerError(String);

impl std::fmt::Display for SerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SerError {}

impl ser::Error for SerError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

fn to_ordered_json<T: Serialize>(value: &T) -> Result<OrderedJson, String> {
    value
        .serialize(OrderedSerializer {
            exact_floats: false,
        })
        .map_err(|e| e.0)
}

#[derive(Clone, Copy)]
struct OrderedSerializer {
    exact_floats: bool,
}

fn preserves_exact_floats(key: &str) -> bool {
    matches!(
        key,
        "extensions"
            | "migrated_vendor_data"
            | "affine"
            | "scale"
            | "skew"
            | "ufo2ft_filters"
            | "feature_writers"
    )
}

impl Serializer for OrderedSerializer {
    type Ok = OrderedJson;
    type Error = SerError;

    type SerializeSeq = SeqBuilder;
    type SerializeTuple = SeqBuilder;
    type SerializeTupleStruct = SeqBuilder;
    type SerializeTupleVariant = TupleVariantBuilder;
    type SerializeMap = MapBuilder;
    type SerializeStruct = MapBuilder;
    type SerializeStructVariant = StructVariantBuilder;

    fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Bool(v))
    }

    fn serialize_i8(self, v: i8) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Int(i64::from(v)))
    }

    fn serialize_i16(self, v: i16) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Int(i64::from(v)))
    }

    fn serialize_i32(self, v: i32) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Int(i64::from(v)))
    }

    fn serialize_i64(self, v: i64) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Int(v))
    }

    fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Uint(u64::from(v)))
    }

    fn serialize_u16(self, v: u16) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Uint(u64::from(v)))
    }

    fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Uint(u64::from(v)))
    }

    fn serialize_u64(self, v: u64) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Uint(v))
    }

    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        normalize_f64(f64::from(v), self.exact_floats).map_err(SerError)
    }

    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        normalize_f64(v, self.exact_floats).map_err(SerError)
    }

    fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::String(v.to_string()))
    }

    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::String(v.to_owned()))
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Array(
            v.iter().map(|&b| OrderedJson::Uint(u64::from(b))).collect(),
        ))
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Null)
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Null)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Null)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::String(variant.to_owned()))
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let v = value.serialize(self)?;
        Ok(OrderedJson::Object(vec![(variant.to_owned(), v)]))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(SeqBuilder {
            items: Vec::with_capacity(len.unwrap_or(0)),
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(SeqBuilder {
            items: Vec::with_capacity(len),
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Ok(SeqBuilder {
            items: Vec::with_capacity(len),
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(TupleVariantBuilder {
            variant: variant.to_owned(),
            items: Vec::with_capacity(len),
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(MapBuilder {
            entries: Vec::with_capacity(len.unwrap_or(0)),
            next_key: None,
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(MapBuilder {
            entries: Vec::with_capacity(len),
            next_key: None,
            exact_floats: self.exact_floats,
        })
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(StructVariantBuilder {
            variant: variant.to_owned(),
            entries: Vec::with_capacity(len),
            exact_floats: self.exact_floats,
        })
    }
}

struct SeqBuilder {
    items: Vec<OrderedJson>,
    exact_floats: bool,
}

impl SerializeSeq for SeqBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(OrderedSerializer {
            exact_floats: self.exact_floats,
        })?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Array(self.items))
    }
}

impl SerializeTuple for SeqBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(OrderedSerializer {
            exact_floats: self.exact_floats,
        })?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Array(self.items))
    }
}

impl SerializeTupleStruct for SeqBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(OrderedSerializer {
            exact_floats: self.exact_floats,
        })?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Array(self.items))
    }
}

struct TupleVariantBuilder {
    variant: String,
    items: Vec<OrderedJson>,
    exact_floats: bool,
}

impl SerializeTupleVariant for TupleVariantBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.items.push(value.serialize(OrderedSerializer {
            exact_floats: self.exact_floats,
        })?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Object(vec![(
            self.variant,
            OrderedJson::Array(self.items),
        )]))
    }
}

struct MapBuilder {
    entries: Vec<(String, OrderedJson)>,
    next_key: Option<String>,
    exact_floats: bool,
}

impl SerializeMap for MapBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        match key.serialize(OrderedSerializer {
            exact_floats: false,
        })? {
            OrderedJson::String(s) => {
                self.next_key = Some(s);
                Ok(())
            }
            other => Err(SerError(format!(
                "JSON object keys must be strings, got {other:?}"
            ))),
        }
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = self
            .next_key
            .take()
            .ok_or_else(|| SerError("serialize_value called before serialize_key".into()))?;
        let exact = self.exact_floats || preserves_exact_floats(&key);
        let val = value.serialize(OrderedSerializer {
            exact_floats: exact,
        })?;
        self.entries.push((key, val));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Object(self.entries))
    }
}

impl SerializeStruct for MapBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        let exact = self.exact_floats || preserves_exact_floats(key);
        let val = value.serialize(OrderedSerializer {
            exact_floats: exact,
        })?;
        self.entries.push((key.to_owned(), val));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Object(self.entries))
    }
}

struct StructVariantBuilder {
    variant: String,
    entries: Vec<(String, OrderedJson)>,
    exact_floats: bool,
}

impl SerializeStructVariant for StructVariantBuilder {
    type Ok = OrderedJson;
    type Error = SerError;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        let exact = self.exact_floats || preserves_exact_floats(key);
        let val = value.serialize(OrderedSerializer {
            exact_floats: exact,
        })?;
        self.entries.push((key.to_owned(), val));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(OrderedJson::Object(vec![(
            self.variant,
            OrderedJson::Object(self.entries),
        )]))
    }
}
