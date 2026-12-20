# Google Fonts Migration & Adoption Path

This brief summarizes how `lilufo` fits into the Google Fonts toolchain **today** (with zero disruption to `gftools builder` and `fontspector`) and **tomorrow** (as a native Rust frontend inside `googlefonts/fontc`).

## 1. Proven Real-World Benchmarks

All benchmarks below were migrated, compiled, and verified end-to-end on real Google Fonts production sources (**Inter Roman**, 3,017 glyphs, 6 masters; **Blocksync**, 629 glyphs, SIL OFL 1.1) and the `lilufo` HOI lab fonts (`01-hoi-kinetic.lilufo.json`, `04-neogrotesk-a.lilufo`):

| Metric | Legacy UFO 3 / `.glyphspackage` | **`lilufo` (`v0.1`)** | Result |
| :--- | :--- | :--- | :--- |
| **Inter Roman (3,017 glyphs, 6 masters, 24 `.fea` includes)** | 21,557 UFO files (15.5 MB) · 3,019 `.glyphspackage` files (6.5 MB) | **52 self-contained files · 11.6 MB** (`other.json` = 4 glyphs; 0 build-affecting losses in `--loss-report`) | **414× fewer files than UFO · 58× fewer than `.glyphspackage`** |
| **Inter Roman `fontc` build & `lilufo verify` parity** | `828,576 B` `.ttf` (`fvar` flags `0, 0`; requires external `features/` dir) | **`828,440 B` `.ttf` (`fvar` flags `0, 0`) · tolerance-0 PASS (0 mismatches)** across `upm=2048`, `vertical_metrics`, `name`, `OS/2`, `fvar` flags/order, `GDEF` classes, `STAT` digest, 2,852 `cmap`, 9,051 advances (`@default`, `wght=900,opsz=14`, `wght=100,opsz=32`), 3,017 bboxes, and HarfRust shaping (`P-` `[1344, 972]`, `o"` `[1058, 432]`) | **Zero-tolerance round-trip parity (1024-UPM negative control rejected)** |
| **Blocksync (629 glyphs, `wdth` + `wght`)** | 4,837 files · 19.1 MB + 72-line `build_interpolation.py` | **11 files · 2.3 MB** · 0 custom build scripts | **440× fewer files, 8.3× smaller** |
| **Blocksync glyph-location parity (630 × 9)** | Reference baseline | **5,670 / 5,670 checks: 0-unit width & bbox diff** | **Lossless round-trip across 9 grid points** |
| **`fontspector --profile googlefonts` (Blocksync)** | Production gate | **131 PASS · 4 WARN · 0 FAIL · 0 FATAL** | **Google Fonts QA clean** |
| **Blocksync-HOI (5 axes, 629 glyphs, 20 HOI trajectories)** | ~53k `.glif` files (~230 MB) if authored in UFO 3 | **12 files · 2.7 MB** (+0 extra master folders) | **Dual OpenType compilation (`sampled_gvar` + `avar2_polynomial`)** |
| **Blocksync-HOI binary (`sampled_gvar` vs. `avar2_polynomial`)** | 156 sampled masters · **355 KB** `.ttf` | **20 masters (6 hidden `avar` v2 axes) · 207 KB `.ttf`** | **7.8× fewer masters · 42% smaller** |
| **Neo-Grotesk 2-Axis HOI (`04-neogrotesk-a.lilufo`, `wght`×`opsz`)** | 34 sampled masters (28 peaks, `fontc`) · **8,568 B** `.ttf` | **18 masters (6 hidden `avar` v2 axes, `fontmake`) · 5,532 B `.ttf`** | **35.4% smaller · full 2,187-location (`81×27`) cross-backend max bbox diff `0.8747u` (`A`) / `0.9334u` (`a`)** |
| **Kinetic HOI (`01-hoi-kinetic.lilufo.json`)** | 73 sampled masters (66 peaks incl. sparse `support` boundary clamps) · **4,088 B** | **19 masters (6 hidden `avar` v2 axes) · 3,872 B** | **Exact sparse boundary (`o` advance `587` vs source `586.67`) · `> 90°` arcs auto-fallback without collapse** |

## 2. Two-Stage Google Fonts Adoption Path

### Stage 1 — Reversible External Pilot Inside `gftools builder`
No rewrite of Google Fonts CI is required to pilot `lilufo` on representative families while preserving original sources, build recipes, and served binaries:
1. Convert an existing UFO 3 + DesignSpace 5 family into canonical `.lilufo/` with `python3 tools/import_designspace.py --loss-report loss-report.json`. Any incompatible topology or build-affecting loss fails closed unless explicitly opted in.
2. Wire `sources/config.yaml` via `gftools builder`'s standard `operation: exec` recipe to call `lilufo export-designspace` and feed `fontc` / `fontmake` with explicit dependency tracking across shards and feature includes.
3. For dormant catalog maintenance, capture the served binary's frozen reflow contract once (including `upm`, `fvar` flags/order, `GDEF` classes, `STAT` digest, multi-location advances via `--at`, and explicit shaping runs):
   ```sh
   lilufo capture-baseline served/Family.ttf \
     -o sources/Family.lilufo/proofs/production-baseline.json \
     --at "wght=900,opsz=14" --at "wght=100,opsz=32" \
     --shape "AVATAR 2027"
   ```
   Every future surgical hotfix (for example adding a newly standardized currency symbol like `U+20C1`) is gated in pure safe Rust via Fontations (`skrifa` + `harfrust`):
   ```sh
   lilufo verify fonts/variable/Family.ttf --baseline sources/Family.lilufo --allow-added-codepoints U+20C1
   ```
   Any UPM change, vertical metric drift, `fvar`/`GDEF`/`STAT` mismatch, unintended `cmap` change, advance-width reflow (checked at tolerance 0 independently of `--bbox-tolerance`), or HarfRust shaping mismatch fails CI immediately with `exit 1`.

### Stage 2 — Native `fontir` / `fontc` Source Frontend (Separate Milestone)
Because `crates/lilufo` is `#![forbid(unsafe_code)]`, `Apache-2.0`, edition 2024 Rust built on `kurbo` and `skrifa`, adding a direct `lilufo2fontir` frontend crate inside `googlefonts/fontc` is a separate upstream milestone after Stage 1 validation:
- Eliminates intermediate UFO/XML serialization,
- Lowers sparse `deltas` directly to glyph-local `gvar` / `ItemVariationStore` tuples without global master expansion,
- Emits both universal `sampled_gvar` `.ttf` and compact `avar` v2 polynomial binaries from one compiler pipeline, and
- Maps `VarcComponent` directly to OpenType `VARC` and `variants` directly to `GSUB` `FeatureVariations`.
Open design questions to settle jointly with `fontc` maintainers before upstreaming include where to preserve custom sparse supports through `fontir`, ownership of `avar` v2 polynomial vs. sampled lowering, and `VARC` emission testing.

## 3. Interchange & Explicit Loss Reporting Contract

Every importer (`UFO 3 + DesignSpace 5`, and planned `.glyphs` v2/v3, `.fontra`, and binary `.ttf` decompilers) follows three strict rules:
1. **Zero silent data loss:** Any unmapped vendor lib key or legacy hint is quarantined verbatim in `font.json -> migrated_vendor_data` (never silently dropped and never allowed to alter compilation implicitly). License provenance is preserved verbatim (`spdx: "UNSPECIFIED"` if absent; never silently defaulted to `OFL-1.1`).
2. **Machine-readable migration ledger:** `--loss-report <path>` emits structured JSON listing every archived, corrected (e.g. legacy DesignSpace 4.1 `hidden="0"`), or incompatible source entry with its source path, destination, disposition, and build consequence. Incompatible contour or component topology fails closed by default.
3. **Explicit lowering diagnostics on downgrade:** Exporting `.lilufo` back to legacy UFO 3 / DesignSpace 5 reports every sparse delta, `VARC` transform, or HOI trajectory lowered or routed to adaptive fallback (such as `> 90°` circular arcs or proportional-chord handles).
