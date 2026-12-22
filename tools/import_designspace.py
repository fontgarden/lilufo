#!/usr/bin/env python3
"""Losslessly import an OpenType DesignSpace 5 + UFO 3 family into a canonical `.lilufo/` package.

Usage:
    python3 tools/import_designspace.py path/to/Family.designspace -o path/to/Family.lilufo \\
        [--lilufo-bin target/debug/lilufo]
"""

from __future__ import annotations

import argparse
import copy
import json
import math
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

from fontTools.designspaceLib import DesignSpaceDocument
from fontTools.pens.recordingPen import RecordingPointPen
from fontTools.ufoLib import UFOReader


class LossyImportError(ValueError):
    """Raised in strict mode when one or more build-affecting losses are detected."""

    def __init__(self, message: str, loss_report: dict[str, Any]) -> None:
        super().__init__(message)
        self.loss_report = loss_report


def clean_num(v: float) -> int | float:
    r = round(float(v), 4)
    if r == 0.0:
        r = 0.0
    if abs(r - round(r)) < 1e-6:
        return int(round(r))
    return r


def slugify(name: str) -> str:
    out = []
    for ch in name.lower():
        if ch.isalnum():
            out.append(ch)
        elif not out or out[-1] != "_":
            out.append("_")
    return "".join(out).strip("_") or "master"


def design_to_user(axis_map: list[tuple[float, float]], design_val: float) -> float:
    if not axis_map:
        return design_val
    pairs = sorted(axis_map, key=lambda p: p[1])
    if design_val <= pairs[0][1]:
        return pairs[0][0] + (design_val - pairs[0][1])
    for (u0, d0), (u1, d1) in zip(pairs, pairs[1:]):
        if design_val <= d1:
            span = d1 - d0
            if abs(span) < 1e-9:
                return u0
            return u0 + (design_val - d0) / span * (u1 - u0)
    return pairs[-1][0] + (design_val - pairs[-1][1])


def signed_area(pts: list[tuple[float, float]]) -> float:
    if len(pts) < 3:
        return 0.0
    area = 0.0
    for i, (x0, y0) in enumerate(pts):
        x1, y1 = pts[(i + 1) % len(pts)]
        area += x0 * y1 - x1 * y0
    return 0.5 * area


def parse_ufo_glyph(glyph_set: Any, glyph_name: str) -> dict[str, Any]:
    class _GlyphProxy:
        width = 0.0
        unicodes: list[int] = []
        anchors: list[dict[str, Any]] = []
        lib: dict[str, Any] = {}

    g = _GlyphProxy()
    g.unicodes = []
    g.anchors = []
    g.lib = {}
    pen = RecordingPointPen()
    glyph_set.readGlyph(glyph_name, g, pen)

    contours: list[list[tuple[tuple[float, float], str | None, bool]]] = []
    components: list[tuple[str, tuple[float, ...]]] = []
    current: list[tuple[tuple[float, float], str | None, bool]] | None = None

    for op, args, kwargs in pen.value:
        if op == "beginPath":
            current = []
        elif op == "addPoint":
            pt = (float(args[0][0]), float(args[0][1]))
            seg_type = args[1]
            smooth = bool(args[2]) if len(args) > 2 else False
            if current is not None:
                current.append((pt, seg_type, smooth))
        elif op == "endPath":
            if current is not None and current:
                contours.append(current)
            current = None
        elif op == "addComponent":
            base, transform = args[0], tuple(float(x) for x in args[1])
            components.append((base, transform))

    anchors: dict[str, list[int | float]] = {}
    for a in g.anchors:
        name = a.get("name")
        if name:
            anchors[str(name)] = [clean_num(a["x"]), clean_num(a["y"])]

    return {
        "width": clean_num(g.width),
        "unicodes": [f"U+{u:04X}" for u in g.unicodes],
        "anchors": anchors,
        "contours": contours,
        "components": components,
        "lib": dict(g.lib),
    }


def ufo_contour_to_lilufo(
    cid: str,
    points: list[tuple[tuple[float, float], str | None, bool]],
) -> tuple[dict[str, Any], list[tuple[str, int]]]:
    """Convert a UFO point contour into a causal `lilufo` contour and return `(contour, schema)`."""
    on_indices = [i for i, (_, st, _) in enumerate(points) if st is not None]
    if not on_indices:
        # Pure off-curve quadratic ring (`Q_RING`).
        ctrls = [[clean_num(p[0]), clean_num(p[1])] for p, _, _ in points]
        return (
            {
                "id": cid,
                "role": "outer",
                "winding": "ccw",
                "segments": [["Q_RING", "ring0", ctrls]],
            },
            [("ring0", len(ctrls))],
        )

    # Rotate contour so index 0 is the first on-curve point (UFO closed contours may start off-curve).
    first_on = on_indices[0]
    pts = points[first_on:] + points[:first_on]
    is_open = pts[0][1] == "move"

    on_coords = [p for p, st, _ in pts if st is not None]
    area = signed_area(on_coords)
    winding = "open" if is_open else ("ccw" if area >= 0 else "cw")
    role = "open" if is_open else ("outer" if area >= 0 else "counter")

    segments: list[list[Any]] = []
    schema: list[tuple[str, int]] = []

    p0, _, sm0 = pts[0]
    m_seg: list[Any] = ["M", "n0", [clean_num(p0[0]), clean_num(p0[1])]]
    if sm0:
        m_seg.append({"smooth": "g1"})
    segments.append(m_seg)
    schema.append(("n0", 1))

    off_buf: list[list[int | float]] = []
    node_idx = 1
    for p, seg_type, smooth in pts[1:]:
        if seg_type is None:
            off_buf.append([clean_num(p[0]), clean_num(p[1])])
            continue
        nid = f"n{node_idx}"
        node_idx += 1
        end = [clean_num(p[0]), clean_num(p[1])]
        if seg_type == "line":
            seg: list[Any] = ["L", nid, end]
            schema.append((nid, 1))
        elif seg_type == "curve":
            if len(off_buf) != 2:
                raise ValueError(f"contour {cid}: cubic segment expected 2 controls, got {len(off_buf)}")
            seg = ["C", nid, off_buf[0], off_buf[1], end]
            schema.append((nid, 3))
        elif seg_type == "qcurve":
            seg = ["Q", nid, *off_buf, end]
            schema.append((nid, len(off_buf) + 1))
        else:
            seg = ["L", nid, end]
            schema.append((nid, 1))
        if smooth:
            seg.append({"smooth": "g1"})
        segments.append(seg)
        off_buf = []

    if not is_open:
        close_seg_type = pts[0][1]
        if off_buf:
            if close_seg_type == "curve" and len(off_buf) == 2:
                segments.append(["ZC", off_buf[0], off_buf[1]])
            else:
                segments.append(["ZQ", *off_buf])
            schema.append(("Z", len(off_buf)))
        else:
            segments.append(["Z"])

    return (
        {
            "id": cid,
            "role": role,
            "winding": winding,
            "segments": segments,
        },
        schema,
    )


def extract_sample_contour_rows(
    points: list[tuple[tuple[float, float], str | None, bool]],
    schema: list[tuple[str, int]],
) -> dict[str, list[list[int | float]]]:
    on_indices = [i for i, (_, st, _) in enumerate(points) if st is not None]
    if not on_indices:
        ctrls = [[clean_num(p[0]), clean_num(p[1])] for p, _, _ in points]
        return {"ring0": ctrls}

    first_on = on_indices[0]
    pts = points[first_on:] + points[:first_on]
    rows: dict[str, list[list[int | float]]] = {}

    p0 = pts[0][0]
    rows["n0"] = [[clean_num(p0[0]), clean_num(p0[1])]]
    off_buf: list[list[int | float]] = []
    node_idx = 1
    for p, seg_type, _ in pts[1:]:
        if seg_type is None:
            off_buf.append([clean_num(p[0]), clean_num(p[1])])
            continue
        nid = f"n{node_idx}"
        node_idx += 1
        end = [clean_num(p[0]), clean_num(p[1])]
        rows[nid] = [*off_buf, end]
        off_buf = []

    if off_buf:
        rows["Z"] = off_buf

    # Verify compatibility against origin schema.
    for key, expected_arity in schema:
        if key not in rows or len(rows[key]) != expected_arity:
            raise ValueError(
                f"incompatible sample segment {key!r}: expected {expected_arity}, got {len(rows.get(key, []))}"
            )
    return rows


def clean_exact_scalar(v: float) -> int | float:
    """Preserve exact IEEE-754 float precision for affine scale/rotation entries (F2Dot14/f32)."""
    f = float(v)
    if f == 0.0:
        return 0
    if abs(f - round(f)) < 1e-12:
        return int(round(f))
    return f


def json_safe(obj: Any) -> Any:
    """Convert plistlib objects (bytes, datetime, tuples, sets) cleanly into JSON-serializable values."""
    if obj is None or isinstance(obj, (bool, int, float, str)):
        return obj
    if isinstance(obj, bytes):
        return obj.hex()
    if isinstance(obj, (list, tuple)):
        return [json_safe(x) for x in obj]
    if isinstance(obj, (set, frozenset)):
        return [json_safe(x) for x in sorted(obj, key=str)]
    if isinstance(obj, dict):
        return {str(k): json_safe(v) for k, v in obj.items()}
    return str(obj)


def parse_raw_axis_hidden(ds_path: Path) -> dict[str, bool]:
    """Read raw XML `<axis hidden="...">` attributes directly so DS 4.1 `hidden="0"` is False."""
    out: dict[str, bool] = {}
    try:
        tree = ET.parse(ds_path)
        for ax_el in tree.getroot().findall("./axes/axis"):
            tag = ax_el.attrib.get("tag")
            raw = ax_el.attrib.get("hidden")
            if tag is not None and raw is not None:
                out[tag] = raw.strip().lower() in ("1", "true", "yes")
    except Exception:
        pass
    return out


def component_to_lilufo(idx: int, base: str, tr: tuple[float, ...]) -> dict[str, Any]:
    xx, xy, yx, yy = [clean_exact_scalar(x) for x in tr[:4]]
    dx, dy = clean_num(tr[4]), clean_num(tr[5])
    comp: dict[str, Any] = {
        "id": f"c{idx}",
        "base": base,
        "translate": [dx, dy],
    }
    if (xx, xy, yx, yy) != (1, 0, 0, 1):
        comp["affine"] = [xx, xy, yx, yy, dx, dy]
    return comp


def rgba_to_hex(raw: str | None) -> str | None:
    if not raw:
        return None
    parts = [p.strip() for p in raw.split(",")]
    if len(parts) < 3:
        return raw
    try:
        r, g, b = [max(0, min(255, int(round(float(parts[i]) * 255)))) for i in range(3)]
        return f"#{r:02x}{g:02x}{b:02x}"
    except ValueError:
        return raw


_INCLUDE_RE = re.compile(r'^\s*include\(\s*([^)]+?)\s*\)\s*;', re.MULTILINE)


def collect_fea_includes(
    fea_text: str,
    search_roots: list[Path],
    collected: dict[str, str],
) -> None:
    """Recursively resolve AFDKO `include(rel/path.fea);` directives into `collected`."""
    for match in _INCLUDE_RE.finditer(fea_text):
        raw_rel = match.group(1).strip().strip('"').strip("'")
        rel_norm = raw_rel.replace("\\", "/").lstrip("./")
        if not rel_norm or rel_norm.startswith("/") or ".." in Path(rel_norm).parts:
            continue
        if rel_norm in collected:
            continue
        found: Path | None = None
        for base in search_roots:
            cand = base / rel_norm
            if cand.is_file():
                found = cand
                break
        if found is None:
            continue
        text = found.read_text(encoding="utf-8")
        collected[rel_norm] = text
        collect_fea_includes(text, [found.parent, *search_roots], collected)


_UNI_NAME_RE = re.compile(r"^uni([0-9A-Fa-f]{4})+$")
_U_NAME_RE = re.compile(r"^u([0-9A-Fa-f]{4,6})$")

_HARMLESS_UFO2FT_KEYS = {
    "com.github.googlei18n.ufo2ft.debug",
}


def infer_script_from_cp(cp: int) -> str | None:
    if (
        0x0041 <= cp <= 0x02AF
        or 0x1D00 <= cp <= 0x1DBF
        or 0x1E00 <= cp <= 0x1EFF
        or 0x2C60 <= cp <= 0x2C7F
        or 0xA720 <= cp <= 0xA7FF
        or 0xAB30 <= cp <= 0xAB6F
        or 0xFB00 <= cp <= 0xFB06
    ):
        return "latn"
    if 0x0370 <= cp <= 0x03FF or 0x1F00 <= cp <= 0x1FFF:
        return "grek"
    if 0x0400 <= cp <= 0x052F or 0x2DE0 <= cp <= 0x2DFF or 0xA640 <= cp <= 0xA69F:
        return "cyrl"
    if 0x0530 <= cp <= 0x058F:
        return "armn"
    if 0x0590 <= cp <= 0x05FF or 0xFB1D <= cp <= 0xFB4F:
        return "hebr"
    if (
        0x0600 <= cp <= 0x06FF
        or 0x0750 <= cp <= 0x077F
        or 0x0870 <= cp <= 0x089F
        or 0x08A0 <= cp <= 0x08FF
        or 0xFB50 <= cp <= 0xFDFF
        or 0xFE70 <= cp <= 0xFEFF
    ):
        return "arab"
    if (
        0x0900 <= cp <= 0x097F
        or 0x1CD0 <= cp <= 0x1CFF
        or 0xA8E0 <= cp <= 0xA8FF
    ):
        return "deva"
    if 0x0980 <= cp <= 0x09FF:
        return "beng"
    if 0x0A00 <= cp <= 0x0A7F:
        return "guru"
    if 0x0A80 <= cp <= 0x0AFF:
        return "gujr"
    if 0x0B00 <= cp <= 0x0B7F:
        return "orya"
    if 0x0B80 <= cp <= 0x0BFF:
        return "taml"
    if 0x0C00 <= cp <= 0x0C7F:
        return "telu"
    if 0x0C80 <= cp <= 0x0CFF:
        return "knda"
    if 0x0D00 <= cp <= 0x0D7F:
        return "mlym"
    if 0x0D80 <= cp <= 0x0DFF:
        return "sinh"
    if 0x0E00 <= cp <= 0x0E7F:
        return "thai"
    if 0x0E80 <= cp <= 0x0EFF:
        return "laoo"
    if 0x0F00 <= cp <= 0x0FFF:
        return "tibt"
    if 0x1000 <= cp <= 0x109F:
        return "mymr"
    if 0x10A0 <= cp <= 0x10FF:
        return "geor"
    if 0x1200 <= cp <= 0x139F:
        return "ethi"
    if 0x1780 <= cp <= 0x17FF:
        return "khmr"
    if 0x3040 <= cp <= 0x30FF:
        return "hrkt"
    if 0x1100 <= cp <= 0x11FF or 0x3130 <= cp <= 0x318F or 0xAC00 <= cp <= 0xD7AF:
        return "hang"
    if 0x3400 <= cp <= 0x4DBF or 0x4E00 <= cp <= 0x9FFF:
        return "hani"
    return None


def infer_script_from_name(base: str) -> str | None:
    """Infer an ISO 15924 lowercase script tag from an unencoded glyph base name."""
    if len(base) >= 3 and base.startswith("dv") and (base[2].isupper() or base[2].isdigit()):
        return "deva"
    low = base.lower()
    for suffix, script in (
        ("deva", "deva"),
        ("dv", "deva"),
        ("arab", "arab"),
        ("ar", "arab"),
        ("persian", "arab"),
        ("farsi", "arab"),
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
        ("armn", "armn"),
        ("cyrl", "cyrl"),
        ("cy", "cyrl"),
        ("grek", "grek"),
    ):
        if low.endswith(f"-{suffix}") or f"-{suffix}_" in low:
            return script
    if "cyrillic" in low:
        return "cyrl"
    if "greek" in low:
        return "grek"
    if _UNI_NAME_RE.match(base):
        return infer_script_from_cp(int(base[3:7], 16))
    m_u = _U_NAME_RE.match(base)
    if m_u:
        return infer_script_from_cp(int(m_u.group(1), 16))
    return None


def is_sparse_source(src: Any) -> bool:
    """Return True when a DesignSpace source targets a non-default UFO layer."""
    layer = getattr(src, "layerName", None)
    return bool(layer) and layer != "public.default"


def extract_hinting(info: Any) -> dict[str, Any] | None:
    hint: dict[str, Any] = {}
    gasp_raw = getattr(info, "openTypeGaspRangeRecords", None)
    if gasp_raw:
        hint["gasp"] = [
            {
                "max_ppem": int(rec["rangeMaxPPEM"]),
                "behavior": [int(b) for b in rec.get("rangeGaspBehavior", [])],
            }
            for rec in gasp_raw
        ]
    for ufo_k, lil_k in [
        ("postscriptBlueValues", "blue_values"),
        ("postscriptOtherBlues", "other_blues"),
        ("postscriptFamilyBlues", "family_blues"),
        ("postscriptFamilyOtherBlues", "family_other_blues"),
        ("postscriptStemSnapH", "stem_snap_h"),
        ("postscriptStemSnapV", "stem_snap_v"),
    ]:
        vals = getattr(info, ufo_k, None)
        if vals:
            hint[lil_k] = [int(round(v)) for v in vals]
    if getattr(info, "postscriptBlueScale", None) is not None:
        hint["blue_scale"] = clean_num(info.postscriptBlueScale)
    if getattr(info, "postscriptBlueShift", None) is not None:
        hint["blue_shift"] = int(round(info.postscriptBlueShift))
    if getattr(info, "postscriptBlueFuzz", None) is not None:
        hint["blue_fuzz"] = int(round(info.postscriptBlueFuzz))
    return hint or None


def import_designspace(
    ds_path: Path,
    *,
    allow_lossy: bool = False,
) -> tuple[dict[str, Any], dict[str, Any]]:
    ds = DesignSpaceDocument.fromfile(ds_path)
    root = ds_path.parent
    raw_hidden = parse_raw_axis_hidden(ds_path)
    loss_entries: list[dict[str, Any]] = []

    default_source = ds.findDefault()
    if default_source is None:
        default_source = ds.sources[0]

    default_ufo_path = root / default_source.filename
    default_reader = UFOReader(default_ufo_path)
    info = type("Info", (), {})()
    default_reader.readInfo(info)
    lib = default_reader.readLib()
    features_text = default_reader.readFeatures()

    # 1. Axes, bookmarks, instances.
    axis_maps = {a.name: list(a.map) for a in ds.axes}

    lilufo_axes = []
    for a in ds.axes:
        if a.tag in raw_hidden:
            hidden_flag = raw_hidden[a.tag]
            if bool(getattr(a, "hidden", False)) != hidden_flag:
                loss_entries.append(
                    {
                        "source_path": f"{ds_path.name}#axes/{a.tag}@hidden",
                        "destination": f"axes.json#axes[{a.tag}].hidden",
                        "disposition": "corrected_legacy_ds_boolean",
                        "build_consequence": "none",
                        "detail": f"DesignSpace XML hidden attribute resolved to {hidden_flag}",
                    }
                )
        else:
            hidden_flag = bool(getattr(a, "hidden", False))
        ax_obj: dict[str, Any] = {
            "tag": a.tag,
            "name": a.name,
            "kind": "continuous",
            "hidden": hidden_flag,
            "min": clean_num(a.minimum),
            "default": clean_num(a.default),
            "max": clean_num(a.maximum),
        }
        if a.map:
            ax_obj["map"] = [[clean_num(u), clean_num(d)] for u, d in a.map]
        lilufo_axes.append(ax_obj)

    def loc_to_user_coords(design_loc: dict[str, float]) -> dict[str, int | float]:
        out: dict[str, int | float] = {}
        for a in ds.axes:
            d_val = design_loc.get(a.name, a.map_forward(a.default) if a.map else a.default)
            u_val = design_to_user(axis_maps[a.name], d_val)
            out[a.tag] = clean_num(u_val)
        return out

    bookmarks: dict[str, Any] = {}
    source_bookmarks: list[tuple[Any, str]] = []
    sparse_bookmarks: set[str] = set()
    for src in ds.sources:
        bname = slugify(src.styleName or src.name or Path(src.filename).stem)
        if bname in bookmarks:
            bname = f"{bname}_{len(bookmarks)}"
        sparse = is_sparse_source(src)
        bookmarks[bname] = {
            "at": loc_to_user_coords(src.location),
            "coverage": "sparse" if sparse else "full",
        }
        if sparse:
            sparse_bookmarks.add(bname)
        source_bookmarks.append((src, bname))

    default_bookmark = next(
        (bname for src, bname in source_bookmarks if src is default_source),
        None,
    )
    if default_bookmark is None:
        default_layer = getattr(default_source, "layerName", None)
        default_bookmark = next(
            bname
            for src, bname in source_bookmarks
            if src.filename == default_source.filename
            and getattr(src, "layerName", None) == default_layer
        )

    # 2. Font metadata (`font.json`) + `style.json`.
    family_name = getattr(info, "familyName", None) or default_source.familyName or ds_path.stem

    instances = []
    for inst in ds.instances:
        inst_obj: dict[str, Any] = {
            "name": inst.styleName or inst.name,
            "at": loc_to_user_coords(inst.location),
        }
        inst_family = getattr(inst, "familyName", None)
        if inst_family and inst_family != family_name:
            inst_obj["family_name"] = str(inst_family)
        instances.append(inst_obj)
    upm = int(round(getattr(info, "unitsPerEm", 1000)))
    ver_major = int(getattr(info, "versionMajor", 1))
    ver_minor = int(getattr(info, "versionMinor", 0))

    copyright_text = getattr(info, "copyright", None)
    lic_text = getattr(info, "openTypeNameLicense", None)
    lic_url = getattr(info, "openTypeNameLicenseURL", None)
    lic_blob = f"{lic_text or ''} {lic_url or ''}".lower()
    if "ofl" in lic_blob or "open font license" in lic_blob:
        spdx_id = "OFL-1.1"
    elif "apache" in lic_blob:
        spdx_id = "Apache-2.0"
    else:
        spdx_id = "UNSPECIFIED"
        loss_entries.append(
            {
                "source_path": f"{default_source.filename}/fontinfo.plist#openTypeNameLicense",
                "destination": "font.json#license.spdx",
                "disposition": "unresolved_license_identifier",
                "build_consequence": "none",
                "detail": "source fontinfo did not identify an SPDX license; marked UNSPECIFIED",
            }
        )
    license_obj: dict[str, Any] = {"spdx": spdx_id, "reserved_names": []}
    if copyright_text:
        license_obj["copyright"] = str(copyright_text)
    if lic_text:
        license_obj["text"] = str(lic_text)
    if lic_url:
        license_obj["url"] = str(lic_url)

    names_obj: dict[str, str] = {}
    for ufo_k, lil_k in [
        ("trademark", "trademark"),
        ("openTypeNameDesigner", "designer"),
        ("openTypeNameDesignerURL", "designer_url"),
        ("openTypeNameManufacturer", "manufacturer"),
        ("openTypeNameManufacturerURL", "manufacturer_url"),
        ("openTypeNameDescription", "description"),
        ("openTypeNameSampleText", "sample_text"),
    ]:
        val = getattr(info, ufo_k, None)
        if val:
            names_obj[lil_k] = str(val)

    font_obj: dict[str, Any] = {
        "format": "lilufo",
        "format_version": "0.1",
        "family_name": family_name,
        "upm": upm,
        "version": [ver_major, ver_minor],
        "license": license_obj,
        "lineage": {
            "migrated_from_format": "ufo",
            "provenance": "migrated",
        },
        "compile_policy": {
            "outline_format": "glyf_quad",
            "varc_mode": "flatten",
            "hoi_compile": "dual",
            "hoi_max_error_units": 0.25,
            "max_component_depth": 1,
            "autohint": False,
        },
    }
    if getattr(info, "openTypeOS2VendorID", None):
        font_obj["vendor_id"] = str(info.openTypeOS2VendorID)
    if getattr(info, "openTypeHeadCreated", None):
        font_obj["created"] = str(info.openTypeHeadCreated)
    if names_obj:
        font_obj["names"] = names_obj
    if "public.openTypeMeta" in lib:
        font_obj["meta_languages"] = lib["public.openTypeMeta"]
    if "public.glyphOrder" in lib:
        font_obj["glyph_order"] = list(lib["public.glyphOrder"])

    # Import DesignSpace 5 STAT axis labels when present.
    stat_design_axes = []
    stat_axis_values = []
    for ord_idx, a in enumerate(ds.axes):
        if getattr(a, "axisLabels", None):
            stat_design_axes.append({"tag": a.tag, "name": a.name, "ordering": ord_idx})
            for lbl in a.axisLabels:
                av: dict[str, Any] = {"axis": a.tag, "name": lbl.name}
                if lbl.userValue is not None:
                    av["value"] = clean_num(lbl.userValue)
                if lbl.userMinimum is not None:
                    av["range_min"] = clean_num(lbl.userMinimum)
                if lbl.userMaximum is not None:
                    av["range_max"] = clean_num(lbl.userMaximum)
                if lbl.linkedUserValue is not None:
                    av["linked_value"] = clean_num(lbl.linkedUserValue)
                if getattr(lbl, "elidable", False):
                    av["elidable"] = True
                if getattr(lbl, "olderSibling", False):
                    av["older_sibling"] = True
                stat_axis_values.append(av)
    if stat_axis_values:
        font_obj["stat"] = {
            "design_axes": stat_design_axes,
            "axis_values": stat_axis_values,
        }

    # Preserve build-affecting `ufo2ft` filters & featureWriters in `compile_policy`.
    ufo2ft_filters_key = "com.github.googlei18n.ufo2ft.filters"
    ufo2ft_writers_key = "com.github.googlei18n.ufo2ft.featureWriters"
    if ufo2ft_filters_key in lib:
        raw_filters = json_safe(lib[ufo2ft_filters_key])
        if raw_filters:
            font_obj["compile_policy"]["ufo2ft_filters"] = raw_filters
            loss_entries.append(
                {
                    "source_path": f"{default_source.filename}/lib.plist#{ufo2ft_filters_key}",
                    "destination": "font.json#compile_policy.ufo2ft_filters",
                    "disposition": "preserved_in_compile_policy",
                    "build_consequence": "none",
                    "detail": "preserved ufo2ft filters in compile_policy.ufo2ft_filters",
                }
            )
    if ufo2ft_writers_key in lib:
        raw_writers = json_safe(lib[ufo2ft_writers_key])
        if raw_writers:
            font_obj["compile_policy"]["feature_writers"] = raw_writers
            loss_entries.append(
                {
                    "source_path": f"{default_source.filename}/lib.plist#{ufo2ft_writers_key}",
                    "destination": "font.json#compile_policy.feature_writers",
                    "disposition": "preserved_in_compile_policy",
                    "build_consequence": "none",
                    "detail": "preserved ufo2ft featureWriters in compile_policy.feature_writers",
                }
            )

    # Archive ALL unmapped vendor lib keys into quarantined `migrated_vendor_data`.
    mapped_lib_keys = {
        "public.glyphOrder",
        "public.openTypeMeta",
        "public.postscriptNames",
        "public.openTypeCategories",
        "public.skipExportGlyphs",
        "public.unicodeVariationSequences",
        ufo2ft_filters_key,
        ufo2ft_writers_key,
    }
    migrated: dict[str, Any] = {}
    for k, v in sorted(lib.items()):
        if k not in mapped_lib_keys:
            migrated[k] = json_safe(v)
            is_unmapped_ufo2ft = (
                k.startswith("com.github.googlei18n.ufo2ft.")
                and k not in _HARMLESS_UFO2FT_KEYS
                and not (k == "com.github.googlei18n.ufo2ft.useProductionNames" and v is True)
            )
            if is_unmapped_ufo2ft:
                loss_entries.append(
                    {
                        "source_path": f"{default_source.filename}/lib.plist#{k}",
                        "destination": f"font.json#migrated_vendor_data.{k}",
                        "disposition": "archived_unmapped_ufo2ft_key",
                        "build_consequence": "build_affecting_loss",
                        "detail": f"unmapped build-affecting ufo2ft key {k!r} archived in migrated_vendor_data",
                    }
                )
            else:
                loss_entries.append(
                    {
                        "source_path": f"{default_source.filename}/lib.plist#{k}",
                        "destination": f"font.json#migrated_vendor_data.{k}",
                        "disposition": "archived_non_compiling",
                        "build_consequence": "non_compiling_archive",
                        "detail": "preserved verbatim in migrated_vendor_data",
                    }
                )
    if migrated:
        font_obj["migrated_vendor_data"] = migrated

    os2_sel = sorted({int(b) for b in (getattr(info, "openTypeOS2Selection", None) or [])})
    typo_asc = int(getattr(info, "openTypeOS2TypoAscender", getattr(info, "ascender", 800)))
    typo_desc = int(getattr(info, "openTypeOS2TypoDescender", getattr(info, "descender", -200)))
    typo_gap = int(getattr(info, "openTypeOS2TypoLineGap", 0))
    win_asc = int(getattr(info, "openTypeOS2WinAscent", max(typo_asc, 0)))
    win_desc = int(getattr(info, "openTypeOS2WinDescent", abs(typo_desc)))
    hhea_asc = int(getattr(info, "openTypeHheaAscender", typo_asc))
    hhea_desc = int(getattr(info, "openTypeHheaDescender", typo_desc))
    hhea_gap = int(getattr(info, "openTypeHheaLineGap", typo_gap))

    style_obj: dict[str, Any] = {
        "name": getattr(info, "styleName", None) or "Regular",
        "italic_angle": clean_num(getattr(info, "italicAngle", 0)),
        "vertical_metrics": {
            "locked": True,
            "use_typo_metrics": (7 in os2_sel) if os2_sel else True,
            "typo_ascender": typo_asc,
            "typo_descender": typo_desc,
            "typo_line_gap": typo_gap,
            "win_ascent": win_asc,
            "win_descent": win_desc,
            "hhea_ascender": hhea_asc,
            "hhea_descender": hhea_desc,
            "hhea_line_gap": hhea_gap,
        },
    }
    if os2_sel:
        style_obj["os2_selection"] = os2_sel
    for ufo_k, lil_k in [
        ("ascender", "ascender"),
        ("descender", "descender"),
        ("capHeight", "cap_height"),
        ("xHeight", "x_height"),
        ("postscriptUnderlinePosition", "underline_position"),
        ("postscriptUnderlineThickness", "underline_thickness"),
        ("openTypeOS2StrikeoutPosition", "strikeout_position"),
        ("openTypeOS2StrikeoutSize", "strikeout_size"),
        ("openTypeHheaCaretOffset", "caret_offset"),
        ("openTypeOS2WeightClass", "os2_weight_class"),
        ("openTypeOS2WidthClass", "os2_width_class"),
    ]:
        val = getattr(info, ufo_k, None)
        if val is not None:
            style_obj[lil_k] = int(round(val))
    panose = getattr(info, "openTypeOS2Panose", None)
    if panose and len(panose) == 10:
        style_obj["os2_panose"] = [int(b) for b in panose]
    os2_type_bits = getattr(info, "openTypeOS2Type", None)
    if os2_type_bits is not None:
        fs_type = 0
        for bit in os2_type_bits:
            fs_type |= 1 << int(bit)
        style_obj["os2_fs_type"] = fs_type
    hinting = extract_hinting(info)
    if hinting:
        style_obj["hinting"] = hinting

    # 3. Read all UFO masters (honoring per-source `layerName` when present).
    readers = {bname: UFOReader(root / src.filename) for src, bname in source_bookmarks}
    glyph_sets = {
        bname: (
            readers[bname].getGlyphSet(layerName=src.layerName)
            if getattr(src, "layerName", None)
            else readers[bname].getGlyphSet()
        )
        for src, bname in source_bookmarks
    }

    # Capture per-master MVAR metric samples when vertical metrics vary across full masters
    # (never read parent UFO fontinfo.plist for sparse `<source layer="...">` layers).
    full_source_bookmarks = [
        (src, bname) for src, bname in source_bookmarks if bname not in sparse_bookmarks
    ]
    metric_samples: list[dict[str, Any]] = []
    for _, bname in full_source_bookmarks:
        if bname == default_bookmark:
            continue
        m_info = type("Info", (), {})()
        readers[bname].readInfo(m_info)
        ms: dict[str, Any] = {"at": f"@{bname}"}
        changed_metric = False
        for ufo_k, lil_k in [
            ("ascender", "ascender"),
            ("descender", "descender"),
            ("capHeight", "cap_height"),
            ("xHeight", "x_height"),
            ("postscriptUnderlinePosition", "underline_position"),
            ("postscriptUnderlineThickness", "underline_thickness"),
            ("openTypeOS2StrikeoutPosition", "strikeout_position"),
            ("openTypeOS2StrikeoutSize", "strikeout_size"),
            ("openTypeHheaCaretOffset", "caret_offset"),
        ]:
            val = getattr(m_info, ufo_k, None)
            if val is not None:
                ival = int(round(val))
                if style_obj.get(lil_k) != ival:
                    ms[lil_k] = ival
                    changed_metric = True
        if changed_metric:
            metric_samples.append(ms)
    if metric_samples:
        style_obj["metric_samples"] = metric_samples

    # Kerning (C1 fix): resolve exact UFO 3 4-level fallback `(g1,g2) -> (g1,@G2) -> (@G1,g2) -> (@G1,@G2) -> 0`
    # across EVERY source master so absent master pairs evaluate to their exact UFO effective value
    # (never leaking another master's kerning into an unkerned master) and explicit 0 exceptions survive.
    groups_raw = default_reader.readGroups()
    groups_first: dict[str, list[str]] = {}
    groups_second: dict[str, list[str]] = {}
    for gname, members in sorted(groups_raw.items()):
        if gname.startswith("public.kern1."):
            groups_first[gname.removeprefix("public.kern1.")] = list(members)
        elif gname.startswith("public.kern2."):
            groups_second[gname.removeprefix("public.kern2.")] = list(members)

    def normalize_kern_side(side: str) -> str:
        if side.startswith("public.kern1."):
            return "@" + side.removeprefix("public.kern1.")
        if side.startswith("public.kern2."):
            return "@" + side.removeprefix("public.kern2.")
        return side

    kern_by_master: dict[str, dict[tuple[str, str], int | float]] = {}
    g1_by_master: dict[str, dict[str, str]] = {}
    g2_by_master: dict[str, dict[str, str]] = {}
    all_pairs: set[tuple[str, str]] = set()

    def build_group_lookup(raw_groups: dict[str, list[str]]) -> tuple[dict[str, str], dict[str, str]]:
        m1: dict[str, str] = {}
        m2: dict[str, str] = {}
        for gn, members in raw_groups.items():
            if gn.startswith("public.kern1."):
                tag = "@" + gn.removeprefix("public.kern1.")
                for member in members:
                    m1[member] = tag
            elif gn.startswith("public.kern2."):
                tag = "@" + gn.removeprefix("public.kern2.")
                for member in members:
                    m2[member] = tag
        return m1, m2

    def_g1, def_g2 = build_group_lookup(groups_raw)
    for _, bname in full_source_bookmarks:
        raw_k = readers[bname].readKerning()
        norm_k = {
            (normalize_kern_side(left), normalize_kern_side(right)): clean_num(val)
            for (left, right), val in raw_k.items()
        }
        kern_by_master[bname] = norm_k
        all_pairs.update(norm_k.keys())
        m_groups = readers[bname].readGroups()
        if m_groups:
            g1_by_master[bname], g2_by_master[bname] = build_group_lookup(m_groups)
        else:
            g1_by_master[bname], g2_by_master[bname] = def_g1, def_g2

    def resolve_master_kern(bname: str, left: str, right: str) -> int | float:
        mk = kern_by_master[bname]
        if (left, right) in mk:
            return mk[(left, right)]
        l_is_grp = left.startswith("@")
        r_is_grp = right.startswith("@")
        if not l_is_grp and not r_is_grp:
            g1 = g1_by_master[bname].get(left)
            g2 = g2_by_master[bname].get(right)
            if g2 and (left, g2) in mk:
                return mk[(left, g2)]
            if g1 and (g1, right) in mk:
                return mk[(g1, right)]
            if g1 and g2 and (g1, g2) in mk:
                return mk[(g1, g2)]
            return 0
        if not l_is_grp and r_is_grp:
            g1 = g1_by_master[bname].get(left)
            if g1 and (g1, right) in mk:
                return mk[(g1, right)]
            return 0
        if l_is_grp and not r_is_grp:
            g2 = g2_by_master[bname].get(right)
            if g2 and (left, g2) in mk:
                return mk[(left, g2)]
            return 0
        return 0

    pair_values: dict[tuple[str, str], dict[str, int | float]] = {}
    for pair_key in sorted(all_pairs):
        left, right = pair_key
        resolved_map = {
            f"@{bname}": resolve_master_kern(bname, left, right)
            for _, bname in full_source_bookmarks
        }
        # Preserve pair whenever non-zero anywhere OR explicitly authored as a glyph exception.
        is_exception = not (left.startswith("@") and right.startswith("@"))
        if is_exception or any(v != 0 for v in resolved_map.values()):
            pair_values[pair_key] = resolved_map

    kerning_doc: dict[str, Any] = {}
    if groups_first or groups_second or pair_values:
        kerning_doc["latn"] = {
            "direction": "ltr",
            "groups_first": groups_first,
            "groups_second": groups_second,
            "pairs": [[k[0], k[1], v] for k, v in sorted(pair_values.items())],
        }

    # Glyphs: topology declared ONCE in `origin`; compatible coordinate rows in `samples`.
    ps_names = dict(lib.get("public.postscriptNames", {}))
    ot_categories = dict(lib.get("public.openTypeCategories", {}))
    ds_lib = dict(getattr(ds, "lib", None) or {})
    skip_export = set(lib.get("public.skipExportGlyphs", [])) | set(
        ds_lib.get("public.skipExportGlyphs", [])
    )
    # Map UFO `public.unicodeVariationSequences` (`{vs_hex: {base_hex: glyph_name}}`) -> per-glyph list.
    uvs_by_glyph: dict[str, list[list[str]]] = {}
    raw_uvs = lib.get("public.unicodeVariationSequences", {})
    if isinstance(raw_uvs, dict):
        for vs_hex, bases in sorted(raw_uvs.items()):
            if not isinstance(bases, dict):
                continue
            for base_hex, gname in sorted(bases.items()):
                uvs_by_glyph.setdefault(str(gname), []).append(
                    [f"U+{int(str(base_hex), 16):04X}", f"U+{int(str(vs_hex), 16):04X}"]
                )
    default_gs = glyph_sets[default_bookmark]
    all_glyph_names = list(lib.get("public.glyphOrder", [])) or sorted(default_gs.keys())
    for extra in sorted(default_gs.keys()):
        if extra not in all_glyph_names:
            all_glyph_names.append(extra)

    # First pass: parse default master to build base-glyph script map for unencoded alternates.
    default_parsed: dict[str, dict[str, Any]] = {}
    script_by_glyph: dict[str, str] = {}
    for gname in all_glyph_names:
        if gname not in default_gs:
            continue
        parsed = parse_ufo_glyph(default_gs, gname)
        default_parsed[gname] = parsed
        if parsed["unicodes"]:
            cp = int(parsed["unicodes"][0].removeprefix("U+"), 16)
            sc = infer_script_from_cp(cp)
            if sc:
                script_by_glyph[gname] = sc

    glyphs_out: dict[str, Any] = {}
    for gname in all_glyph_names:
        if gname not in default_parsed:
            continue
        orig_raw = default_parsed[gname]
        origin_contours = []
        contour_schemas: list[tuple[str, list[tuple[str, int]]]] = []
        for idx, c_pts in enumerate(orig_raw["contours"]):
            cid = f"c{idx}"
            c_obj, schema = ufo_contour_to_lilufo(cid, c_pts)
            origin_contours.append(c_obj)
            contour_schemas.append((cid, schema))

        origin_components = [
            component_to_lilufo(idx, base, tr)
            for idx, (base, tr) in enumerate(orig_raw["components"])
        ]
        origin_rows_by_cid = {
            cid: extract_sample_contour_rows(c_pts, schema)
            for (cid, schema), c_pts in zip(contour_schemas, orig_raw["contours"])
        }

        origin_obj: dict[str, Any] = {
            "at": f"@{default_bookmark}",
            "width": orig_raw["width"],
        }
        if orig_raw["anchors"]:
            origin_obj["anchors"] = orig_raw["anchors"]
        if origin_components:
            origin_obj["components"] = origin_components
        if origin_contours:
            origin_obj["contours"] = origin_contours

        any_master_changed = False
        candidate_samples: list[tuple[dict[str, Any], bool]] = []
        for _, bname in source_bookmarks:
            if bname == default_bookmark:
                continue
            gs = glyph_sets[bname]
            if gname not in gs:
                continue
            s_raw = parse_ufo_glyph(gs, gname)
            sample_obj: dict[str, Any] = {
                "id": bname,
                "at": f"@{bname}",
            }
            changed = False

            if s_raw["width"] != orig_raw["width"]:
                sample_obj["width"] = s_raw["width"]
                changed = True

            diff_anchors = {
                k: v for k, v in s_raw["anchors"].items() if orig_raw["anchors"].get(k) != v
            }
            if diff_anchors:
                sample_obj["anchors"] = diff_anchors
                changed = True

            s_comps = [
                component_to_lilufo(idx, base, tr)
                for idx, (base, tr) in enumerate(s_raw["components"])
            ]
            if [c["base"] for c in s_comps] != [c["base"] for c in origin_components]:
                msg = (
                    f"glyph {gname!r} master {bname!r}: component base mismatch "
                    f"({[c['base'] for c in s_comps]} vs {[c['base'] for c in origin_components]})"
                )
                loss_entries.append(
                    {
                        "source_path": f"{bname}/{gname}.glif#components",
                        "destination": f"glyphs/{gname}#samples.{bname}.components",
                        "disposition": "incompatible_components",
                        "build_consequence": "build_affecting_loss",
                        "detail": msg,
                    }
                )
            else:
                diff_comps = {
                    c["id"]: c
                    for c, orig_c in zip(s_comps, origin_components)
                    if c != orig_c
                }
                if diff_comps:
                    sample_obj["components"] = diff_comps
                    changed = True

            if len(s_raw["contours"]) != len(contour_schemas):
                msg = (
                    f"glyph {gname!r} master {bname!r}: contour count mismatch "
                    f"({len(s_raw['contours'])} vs {len(contour_schemas)})"
                )
                loss_entries.append(
                    {
                        "source_path": f"{bname}/{gname}.glif#contours",
                        "destination": f"glyphs/{gname}#samples.{bname}.contours",
                        "disposition": "incompatible_topology",
                        "build_consequence": "build_affecting_loss",
                        "detail": msg,
                    }
                )
            elif contour_schemas:
                s_contours: dict[str, Any] = {}
                any_contour_changed = False
                for (cid, schema), c_pts in zip(contour_schemas, s_raw["contours"]):
                    try:
                        rows = extract_sample_contour_rows(c_pts, schema)
                    except ValueError as exc:
                        msg = f"glyph {gname!r} master {bname!r} contour {cid!r}: {exc}"
                        loss_entries.append(
                            {
                                "source_path": f"{bname}/{gname}.glif#contours.{cid}",
                                "destination": f"glyphs/{gname}#samples.{bname}.contours.{cid}",
                                "disposition": "incompatible_segment_arity",
                                "build_consequence": "build_affecting_loss",
                                "detail": msg,
                            }
                        )
                        # Under --allow-lossy, skip the incompatible contour while retaining
                        # origin rows so the remaining contours stay topologically valid.
                        s_contours[cid] = copy.deepcopy(origin_rows_by_cid[cid])
                        continue
                    s_contours[cid] = rows
                    if rows != origin_rows_by_cid[cid]:
                        any_contour_changed = True
                if any_contour_changed:
                    sample_obj["contours"] = s_contours
                    changed = True

            if changed:
                any_master_changed = True
            origin_mc = rgba_to_hex(orig_raw["lib"].get("public.markColor"))
            sample_mc = rgba_to_hex(s_raw["lib"].get("public.markColor"))
            if sample_mc != origin_mc:
                sample_obj["mark_color"] = sample_mc or ""
                any_master_changed = True
            candidate_samples.append((sample_obj, changed))

        # Only elide samples entirely on truly invariant glyphs; otherwise keep pin entries
        # so multi-axis brackets stay exact without repeating untouched geometry.
        samples_out = [obj for obj, _ in candidate_samples] if any_master_changed else []

        glyph_entry: dict[str, Any] = {
            "export": gname not in skip_export,
            "status": "draft",
            "origin": origin_obj,
        }
        if orig_raw["unicodes"]:
            glyph_entry["unicodes"] = orig_raw["unicodes"]
        if gname in uvs_by_glyph:
            glyph_entry["variation_sequences"] = uvs_by_glyph[gname]
        inferred_script = script_by_glyph.get(gname)
        if inferred_script is None:
            base = gname.split(".", 1)[0]
            inferred_script = script_by_glyph.get(base)
            if inferred_script is None:
                inferred_script = infer_script_from_name(base)
            if inferred_script is None and "_" in base:
                inferred_script = script_by_glyph.get(base.split("_", 1)[0])
            if inferred_script is None:
                low = base.lower()
                if low.endswith("comb") or low.endswith("cmb"):
                    glyph_entry["category"] = "mark"
        if inferred_script is not None:
            glyph_entry["script"] = inferred_script
        if gname in ot_categories:
            glyph_entry["opentype_category"] = str(ot_categories[gname])
        if gname in ps_names:
            glyph_entry["production_name"] = ps_names[gname]
        mc = rgba_to_hex(orig_raw["lib"].get("public.markColor"))
        if mc:
            glyph_entry["mark_color"] = mc
        if samples_out:
            glyph_entry["samples"] = samples_out

        glyphs_out[gname] = glyph_entry

    # 4. Import DesignSpace `<rules>` (`rvrn` / `rclt` bracket substitutions) into `glyph.variants`.
    axis_by_name = {a.name: a for a in ds.axes}
    for r_idx, rule in enumerate(getattr(ds, "rules", None) or []):
        rule_name = getattr(rule, "name", None) or f"rule_{r_idx}"
        cond_sets = getattr(rule, "conditionSets", None) or []
        subs = getattr(rule, "subs", None) or []
        if len(cond_sets) != 1 or not cond_sets[0] or not subs:
            loss_entries.append(
                {
                    "source_path": f"{ds_path.name}#rules/{rule_name}",
                    "destination": "glyphs/*/variants",
                    "disposition": "unmapped_designspace_rule",
                    "build_consequence": "build_affecting_loss",
                    "detail": (
                        f"DesignSpace rule {rule_name!r} has {len(cond_sets)} conditionSet(s) "
                        f"and {len(subs)} sub(s); cannot map cleanly to glyph.variants"
                    ),
                }
            )
            continue

        when: dict[str, list[int | float]] = {}
        cond_error: str | None = None
        for cond in cond_sets[0]:
            if isinstance(cond, dict):
                ax_name = cond.get("name")
                raw_min = cond.get("minimum")
                raw_max = cond.get("maximum")
            else:
                ax_name = getattr(cond, "name", None)
                raw_min = getattr(cond, "minimum", None)
                raw_max = getattr(cond, "maximum", None)
            ax = axis_by_name.get(ax_name)
            if ax is None:
                cond_error = f"DesignSpace rule {rule_name!r} references unknown axis {ax_name!r}"
                break
            u_min = (
                clean_num(ax.minimum)
                if raw_min is None
                else clean_num(design_to_user(axis_maps[ax.name], float(raw_min)))
            )
            u_max = (
                clean_num(ax.maximum)
                if raw_max is None
                else clean_num(design_to_user(axis_maps[ax.name], float(raw_max)))
            )
            when[ax.tag] = [u_min, u_max] if u_min <= u_max else [u_max, u_min]

        if cond_error is not None or not when:
            loss_entries.append(
                {
                    "source_path": f"{ds_path.name}#rules/{rule_name}",
                    "destination": "glyphs/*/variants",
                    "disposition": "unmapped_designspace_rule",
                    "build_consequence": "build_affecting_loss",
                    "detail": cond_error or f"DesignSpace rule {rule_name!r} has empty condition box",
                }
            )
            continue

        for src_glyph, dst_glyph in subs:
            if src_glyph not in glyphs_out or dst_glyph not in glyphs_out:
                loss_entries.append(
                    {
                        "source_path": f"{ds_path.name}#rules/{rule_name}/{src_glyph}->{dst_glyph}",
                        "destination": f"glyphs/{src_glyph}#variants",
                        "disposition": "unmapped_designspace_rule",
                        "build_consequence": "build_affecting_loss",
                        "detail": (
                            f"DesignSpace rule {rule_name!r} substitution {src_glyph!r} -> {dst_glyph!r} "
                            f"references glyph missing from default master"
                        ),
                    }
                )
                continue
            if dst_glyph.startswith(f"{src_glyph}."):
                vid = dst_glyph.removeprefix(f"{src_glyph}.")
            else:
                vid = slugify(f"{rule_name}_{dst_glyph}")
            existing_ids = {v["id"] for v in glyphs_out[src_glyph].get("variants", [])}
            if vid in existing_ids:
                vid = f"{vid}_{len(existing_ids)}"
            dst_entry = glyphs_out[dst_glyph]
            variant_obj: dict[str, Any] = {
                "id": vid,
                "when": dict(when),
                "origin": copy.deepcopy(dst_entry["origin"]),
            }
            if dst_entry.get("samples"):
                variant_obj["samples"] = copy.deepcopy(dst_entry["samples"])
            glyphs_out[src_glyph].setdefault("variants", []).append(variant_obj)

    doc: dict[str, Any] = {
        "font": font_obj,
        "axes": {
            "axes": lilufo_axes,
            "bookmarks": bookmarks,
            "instances": instances,
        },
        "style": style_obj,
        "glyphs": glyphs_out,
    }
    if kerning_doc:
        doc["kerning"] = kerning_doc
    if features_text and features_text.strip():
        fea_doc: dict[str, Any] = {"main_fea": features_text}
        fea_includes: dict[str, str] = {}
        collect_fea_includes(
            features_text,
            [default_ufo_path.parent, default_ufo_path, root.parent],
            fea_includes,
        )
        if fea_includes:
            fea_doc["includes"] = fea_includes
        doc["features"] = fea_doc

    build_loss_entries = [
        e for e in loss_entries if e["build_consequence"] == "build_affecting_loss"
    ]
    loss_report = {
        "source": str(ds_path),
        "glyph_count": len(glyphs_out),
        "master_count": len(source_bookmarks),
        "build_affecting_loss_count": len(build_loss_entries),
        "entries": loss_entries,
    }
    if build_loss_entries and not allow_lossy:
        first_detail = build_loss_entries[0]["detail"]
        raise LossyImportError(
            f"refusing lossy import ({len(build_loss_entries)} build-affecting loss(es); "
            f"first: {first_detail}); pass --allow-lossy to continue",
            loss_report=loss_report,
        )
    return doc, loss_report


def main() -> None:
    ap = argparse.ArgumentParser(description="Import DesignSpace + UFO into canonical .lilufo/")
    ap.add_argument("designspace", type=Path)
    ap.add_argument("-o", "--out", type=Path, required=True)
    ap.add_argument("--lilufo-bin", type=Path, default=None)
    ap.add_argument("--loss-report", type=Path, default=None)
    ap.add_argument("--allow-lossy", action="store_true")
    args = ap.parse_args()

    try:
        doc, loss_report = import_designspace(args.designspace, allow_lossy=args.allow_lossy)
    except LossyImportError as exc:
        if args.loss_report:
            args.loss_report.parent.mkdir(parents=True, exist_ok=True)
            args.loss_report.write_text(
                json.dumps(exc.loss_report, indent=2) + "\n", encoding="utf-8"
            )
        print(f"error: {exc}", file=sys.stderr)
        sys.exit(1)

    if args.loss_report:
        args.loss_report.parent.mkdir(parents=True, exist_ok=True)
        args.loss_report.write_text(json.dumps(loss_report, indent=2) + "\n", encoding="utf-8")

    if args.out.suffix == ".json":
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
        if args.lilufo_bin:
            subprocess.run([str(args.lilufo_bin), "fmt", str(args.out)], check=True)
    else:
        with tempfile.TemporaryDirectory(prefix="lilufo-import-") as tmp:
            tmp_json = Path(tmp) / "imported.lilufo.json"
            tmp_json.write_text(json.dumps(doc), encoding="utf-8")
            lilufo_bin = str(args.lilufo_bin or "lilufo")
            subprocess.run([lilufo_bin, "split", str(tmp_json), "-o", str(args.out)], check=True)
            subprocess.run([lilufo_bin, "check", str(args.out)], check=True)


if __name__ == "__main__":
    main()
