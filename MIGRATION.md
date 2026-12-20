# Google Fonts Migration & Adoption Path

This brief summarizes how `lilufo` fits into the Google Fonts toolchain **today** (with zero disruption to `gftools-builder`, `fontc 2.0`, `fontspector`, and `diffenator3`) and **tomorrow** (via a direct Rust `lilufo <-> babelfont::Font` / `fontir` bridge inside the Google Fonts Rust stack).
For a live 60-minute terminal walkthrough and Q&A playbook based on these verified numbers, see [`docs/JAN7-GOOGLE-FONTS-RUNBOOK.md`](docs/JAN7-GOOGLE-FONTS-RUNBOOK.md).

---

## 1. Proven Real-World Benchmarks

All benchmarks below were migrated, compiled, and verified end-to-end on real Google Fonts production sources (**Inter Roman**, 3,017 glyphs -> 3,018 with `U+20C1`, 6 masters; **Blocksync**, 629 glyphs, SIL OFL 1.1) and the `lilufo` HOI lab fonts (`01-hoi-kinetic.lilufo.json`, `04-neogrotesk-a.lilufo`):

| Metric | Legacy UFO 3 / `.glyphspackage` | **`lilufo` (`v0.1`)** | Result |
| :--- | :--- | :--- | :--- |
| **Inter Roman (3,017 glyphs, 6 masters, 24 `.fea` includes)** | 21,557 UFO files (15.5 MB) · 3,019 `.glyphspackage` files (6.5 MB) | **52 self-contained files · 11.6 MB** (`other.json` = 4 glyphs; 0 build-affecting losses in `--loss-report`) | **414× fewer files than UFO · 58× fewer than `.glyphspackage`** |
| **Inter Roman `fontc` build & `lilufo verify` parity** | `828,576 B` `.ttf` (`fvar` flags `0, 0`; requires external `features/` dir) | **`828,440 B` `.ttf` (`fvar` flags `0, 0`) · tolerance-0 PASS (0 mismatches)** across `upm=2048`, `vertical_metrics`, `name`, `OS/2`, `fvar` flags/order, `GDEF` classes, `STAT` digest, 2,852 `cmap`, 9,051 advances (`@default`, `wght=900,opsz=14`, `wght=100,opsz=32`), 3,017 bboxes, and HarfRust shaping (`P-` `[1344, 972]`, `o"` `[1058, 432]`) | **16/19 OpenType tables bit-for-bit identical; 0 `fontspector` diffs across 207 checks** |
| **Blocksync (629 glyphs, `wdth` + `wght`)** | 4,837 files · 19.1 MB + 72-line `build_interpolation.py` | **11 files · 2.3 MB** · 0 custom build scripts | **440× fewer files, 8.3× smaller** |
| **Blocksync glyph-location parity (630 × 9)** | Reference baseline | **5,670 / 5,670 checks: 0-unit width & bbox diff** | **Lossless round-trip across 9 grid points** |
| **`fontspector --profile googlefonts` (Blocksync)** | Production gate | **131 PASS · 4 WARN · 0 FAIL · 0 FATAL** | **Google Fonts QA clean** |
| **Blocksync-HOI (5 axes, 629 glyphs, 20 HOI trajectories)** | ~53k `.glif` files (~230 MB) if authored in UFO 3 | **12 files · 2.7 MB** (+0 extra master folders) | **Dual OpenType compilation (`sampled_gvar` + `avar2_polynomial`)** |
| **Blocksync-HOI binary (`sampled_gvar` vs. `avar2_polynomial`)** | 156 sampled masters · **355 KB** `.ttf` | **20 masters (6 hidden `avar` v2 axes) · 207 KB `.ttf`** | **7.8× fewer masters · 42% smaller** |
| **Neo-Grotesk 2-Axis HOI (`04-neogrotesk-a.lilufo`, `wght`×`opsz`)** | 34 sampled masters (28 peaks, `fontc`) · **8,532 B** `.ttf` (`4,252 B` WOFF2) | **18 masters (6 hidden `avar` v2 axes, `fontmake`) · 5,496 B `.ttf` (`2,688 B` WOFF2)** | **-35.6% TTF / -36.8% WOFF2 · 2,187-location (`81×27`) max bbox diff `0.8747u` (`A`) / `0.9334u` (`a`)** |
| **Kinetic HOI (`01-hoi-kinetic.lilufo.json`)** | 58 sampled masters (51 peaks incl. sparse `support` boundary clamps) · **4,224 B** | **16 masters (6 hidden `avar` v2 axes) · 4,116 B** | **Exact sparse boundary (`o` advance `587` vs source `586.67`) · `> 90°` arcs auto-fallback without collapse** |

---

## 2. Proven `gftools-builder 0.10.8` Recipe, Surgical Hotfix, `fontspector` & Reproducibility

### 2.1 Four-Step Ninja Recipe (`examples/gftools-builder-pilot/`)

Verified live with `gftools-builder 0.10.8`, `fontc 2.0.1`, `fontspector 1.9.3`, and `fontTools 4.68.0` (see [`examples/gftools-builder-pilot/`](examples/gftools-builder-pilot)):

```yaml
# Run with: SOURCE_DATE_EPOCH=1700000000 gftools-builder sources/config.yaml
cleanUp: false
recipe:
  build/ds/Inter.designspace:
    - source: Inter.lilufo
    - operation: exec
      exe: lilufo
      args: export-designspace $in --out build/ds
  ../fonts/variable/Inter[opsz,wght].ttf:
    - source: build/ds/Inter.designspace
    - operation: exec
      exe: fontc
      args: $in --output-file $out --build-dir build/fontc
    - postprocess: exec
      exe: lilufo
      args: verify $in --baseline ../proofs/production-baseline.json --tolerance 0 --allow-added-codepoints U+20C1
  ../fonts/webfonts/Inter[opsz,wght].woff2:
    - source: ../fonts/variable/Inter[opsz,wght].ttf
    - operation: compress
```

All **4/4 Ninja steps** execute with exit code `0` (`export-designspace` -> `fontc` -> `postprocess: exec` `lilufo verify` -> `compress`), and `gftools-builder` automatically gates `.woff2` compression behind the `postprocess: exec` verification stamp so a failing build never emits a webfont.

**Operational notes proven during live integration:**
- In `gftools-builder`, `- source:` and `- operation:` must be separate YAML list items (`gftools/builder/__init__.py:133–139`).
- Invoking `fontc` via `operation: exec` runs cleanly under standard `gftools-builder sources/config.yaml` and avoids the upstream `gftools-builder --experimental-fontc` `KeyError: 'sources'` bug on custom `recipe:` configs (`gftools/builder/fontc.py:112`).
- For dormant Google Fonts whose baseline is captured from a `gftools-fix-font`-processed binary, insert `operation: fix` directly before `postprocess: exec` (`lilufo verify`).
- Because Ninja tracks only top-level directory mtime on `Inter.lilufo`, CI clean checkouts always rebuild cleanly, whereas local incremental runs should clean `build/ds` or list watched shards under `needs:`.

### 2.2 Surgical Dormant-Catalog Hotfix (`U+20C1` Saudi Riyal Sign on Inter Roman)

Adding `uni20C1` (`U+20C1`, Unicode 17.0 / SAMA 2025, 2 non-overlapping CCW contours across all 6 masters):

| Gate / Check | Result | Exact Evidence |
| :--- | :--- | :--- |
| **Git diff footprint** | **`1 / 52` files touched** | `Inter.lilufo/glyphs/punct-symbols.json`: **`+186 / -0` lines** (vs. `12+` files in 6-master UFO 3: 6 `.glif` + 6 `contents.plist`). |
| **Compiled binary** | `828,796 B` (`+356 B`) | `lilufo check` OK (`3,018` glyphs, `15,015` samples); `lilufo fmt` idempotent (`0` diff). |
| **Positive hotfix gate** | **PASS (`exit=0`)** | `lilufo verify Inter-hotfixed.ttf --tolerance 0 --allow-added-codepoints U+20C1` -> `mismatches=0` (`cmap=2852 checked / 1 allowed additions`, `advances=9051`, `shaping=2`). |
| **Fail-closed (no allowlist)** | **FAIL (`exit=1`)** | Without `--allow-added-codepoints`: `mismatches=1` — `[cmap_unexpected_addition] U+20C1: expected <absent>, got uni20C1`. |
| **Fail-closed (`+1u` drift on `A`)** | **FAIL (`exit=1`)** | Shifting `A` `@regular` width `1413 -> 1414` fails immediately (`mismatches=4`): `[advance_drift] @default:A: expected 1413, got 1414` + 3 `[shaping_drift]` mismatches. |
| **`fontspector 1.9.3 --profile googlefonts`** | **0 diffs / 207 checks** | Identical statuses and subresults across `Inter-orig.ttf`, `Inter-v2.ttf`, and `Inter-hotfixed.ttf` (`106 PASS · 22 WARN / 32 sub · 14 FAIL / 48 sub · 0 FATAL · 4 INFO · 61 SKIP`); **0 `uni20C1` findings** (including `contour_count`). Adding `gftools-fix-font` cuts subresult FAILs `48 -> 29` with 0 metric/cmap/advance/shaping/bbox diffs. |

### 2.3 Bit-for-Bit Reproducibility

| Comparison | Result | Exact Verification |
| :--- | :--- | :--- |
| `lilufo export-designspace` run 1 vs. run 2 | **Bit-for-bit identical** | `0` diffs across `.designspace`, 6 UFOs, and features. |
| `lilufo compile` run 1 vs. run 2 (`SOURCE_DATE_EPOCH=1700000000`) | **`19 / 19` tables identical** | Both emit SHA-256 `83b559e8d2048cb5ac3b21720fae03751cd6333a9cdf2928c6b446e7f6bc2d4a` (`828,796 B`). |
| `gftools-builder` vs. direct `lilufo compile` (`SOURCE_DATE_EPOCH=1700000000`) | **`19 / 19` tables identical** | Same SHA-256 `83b559e8d2048cb5ac3b21720fae03751cd6333a9cdf2928c6b446e7f6bc2d4a`. (Without `SOURCE_DATE_EPOCH`, `18/19` tables match; only `head` timestamps/checksum differ.) |
| Original UFO build (`Inter-orig.ttf`, `828,576 B`) vs. `.lilufo` build (`Inter-v2.ttf`, `828,440 B`) | **`16 / 19` tables bit-for-bit identical** | `glyf`, `gvar`, `hmtx`, `HVAR`, `cmap`, `GSUB`, `fvar`, `avar`, `STAT`, `OS/2`, `name`, `post`, `hhea`, `maxp`, `loca`, `MVAR` are **100% identical**; only `GDEF` (`3,094 -> 3,064 B`, 18 -> 17 VarData buckets), `GPOS` (`138,480 -> 138,374 B`, same 6 lookups/subtables), and `head` timestamps account for the `-136 B` delta. |

---

## 3. Web Delivery: WOFF2 & `hb-subset 15.1.0` / `fontTools 4.68.0` Subsetting

### 3.1 Inter Roman Web Delivery

- **WOFF2 compression:** `Inter-orig.woff2` = `333,840 B` (`40.29%`) vs. `Inter-v2.woff2` = `333,464 B` (`40.25%`); `Inter-hotfixed.woff2` = **`333,264 B`** (`40.21%`, `333,556 B` via `gftools-builder` / `333,436 B` after `gftools-fix-font`).
- **Subsetting (`U+0020–007E, U+20AC, U+20C1`):** Variable subset is `82,080 B` (orig) vs. `82,428 B` (hotfixed, `uni20C1` intact: `adv=1420`, `bbox=(140, 0, 1280, 1490)`); static pins produce `28,640 B` (`hb-subset`) / `28,516 B` (`fontTools`) at default (`opsz=14,wght=400`) and `28,840 B` / `28,716 B` at Display Black (`opsz=32,wght=900`).

### 3.2 `04-neogrotesk-a` HOI Web Delivery & Hidden-Axis Static Instancing Finding

| Case (`04-neogrotesk-a`, `U+0061` `'a'`) | `sampled_gvar` (`hb` / `ft`) | `avar2_polynomial` (`hb` / `ft`) | `'a'` `xMax` (`sampled` vs. `avar2`) | Outcome |
| :--- | :--- | :--- | :--- | :--- |
| **Full WOFF2** | `4,252 B` | **`2,688 B` (`-36.8%`)** | `526.37` vs. `525.75` (`0.62u`) | Major wire-size win for `avar` v2 |
| **Variable glyph subset (`U+0061`)** | `6,504 B` / `6,504 B` (`fvar=2`) | **`4,664 B` / `4,664 B` (`-28.3%`)** | `526.37` vs. `525.75` (`0.62u`) | `avar` v2 intact; clean subsetting |
| **Partial pin (`opsz=14`, `wght` variable)** | `4,364 B` / `4,364 B` (`fvar=1`) | **`3,496 B` / `3,496 B` (`-19.9%`)** | `526.37` vs. `525.75` (`0.62u`) | HOI intact across variable `wght` |
| **Pin ONLY visible axes (`wght=650,opsz=14`)** | `1,216 B` / `1,216 B` (static) | `2,496 B` / `2,556 B` (`fvar=6, gvar=True`) | **`526` vs. `565` (raw `glyf`, 39u off!)** | **Critical instancer trap:** hidden `H001..H006` axes remain alive and raw `glyf` is un-HOI'd |
| **Pin visible + drop hidden (`wght=650,opsz=14,H*=drop`)** | `1,216 B` / `1,216 B` (static) | **`1,464 B` (static, `fvar=0, gvar=False, avar=False`)** | **`526` vs. `526` (`0u` error!)** | **Verified fix:** dropping hidden `fvar` axes (`flags & 0x0001`) evaluates `avar` v2 into an exact static `glyf` |

**Why this matters for Google Fonts CSS2 / CDN pipelines:** Pinning only visible user axes in `hb-subset 15.1.0` or `fontTools 4.68.0` leaves hidden `avar2` axes alive and leaves the static `glyf` outline 39 units off (`xMax = 565` instead of `526`), relying on a residual constant-region `avar` v2 table. Static instancing pipelines must either drop all hidden `fvar` axes (`flags & 0x0001`, i.e., `H*=drop` in `hb-subset` or `None` in `fontTools.varLib.instancer`) or serve `lilufo`'s `sampled_gvar` binary — directly validating `lilufo`'s default `dual` (`sampled_gvar` + `avar2_polynomial`) lowering mode.

---

## 4. Complex-Script Real-World Pilot (7 Families)

To stress-test non-Latin shaping, cursive attachment, Indic reordering, sparse DesignSpace layers, and incompatible-topology refusal beyond Latin demos, we migrated and verified seven real-world complex-script families end-to-end with `fontc`, `uharfbuzz`, and `lilufo verify`:

| Family | Scripts & Complexity | UFO -> `.lilufo/` Footprint | Shaping & Binary Parity | Hardening Driven by Pilot |
| :--- | :--- | :--- | :--- | :--- |
| **Noto Naskh Arabic** | Arabic Naskh, 48 anchor families (`wght` 400..700, 2 masters, 1,422 glyphs) | `2,941` -> **`17` files** (`3.48 MB` -> `2.51 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches)**; byte-identical on every table except `head`; `4/4` runs exact | Verified clean multi-tier Arabic anchor & shaping round-trip |
| **Noto Sans Arabic** | Arabic/Persian/Urdu/Sindhi, `ccmp`/`init`/`medi`/`fina`/`rlig`/`locl`/`rtlm` (`wght`×`wdth`, 8 masters, 1,418 glyphs) | `11,465` -> **`18` files** (`13.85 MB` -> `7.61 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches)**; **`18 / 19` OpenType tables byte-identical** (`diff=['head']`); `0 B` diff (`487,260 B`); **`84 / 84` variable `uharfbuzz` runs exact** | Fixed `OS/2.fsSelection` bit 8 (`WWS`: `448`) & expanded Arabic shard routing |
| **Noto Sans Devanagari** | Devanagari (`HIN`/`MAR`/`NEP`), 171 GSUB + 28 GPOS lookups (`wght`×`wdth`, 6 masters, 854 glyphs) | `5,179` -> **`15` files** (`11.90 MB` -> `5.26 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches)**; **`16 / 18` tables byte-identical** (`glyf`, `gvar`, `GSUB`, `GPOS`, `GDEF` exact); `0 B` diff (`512,868 B`); **`84 / 84` variable `uharfbuzz` runs exact** | Fixed `OS/2.fsSelection` `WWS`, `eraseOpenCorners` (`jh_r-deva`), `-deva` shard routing, and `instance.familyName` |
| **Aref Ruqaa Regular** | Arabic Ruqaa calligraphy, live `GPOS curs` LookupType 3 (325 covered glyphs, 522 total) | `1,135` -> **`13` files** (`1.59 MB` -> `0.83 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches)**; **`0 B` diff (`91,932 B`)**; **`8 / 8` `GPOS curs` cascades exact** up to **`1,472u`** | Fixed `eraseOpenCorners` preservation (eliminated 24u guillemet bbox diff) |
| **Golshan** | Persian Nastaliq (406 `entry` + 626 `exit` anchors, 1,280 glyphs) | `2,607` -> **`15` files** (`25.93 MB` -> `1.83 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches)**; **`4 / 4` shaping runs exact** | Fixed `eraseOpenCorners` & `feature_writers` preservation (`0` losses) |
| **Rubik** | Arabic + Hebrew + Cyrillic + Latin; sparse `{160}` 2-glyph layer; `<rules>` `rvrn`; `<map>`; `propagateAnchors` (1,178 glyphs) | `4,955` -> **`20` files** (`11.01 MB` -> `3.23 MB`) | **`lilufo verify --tolerance 0` PASS (`0` mismatches across 885 `cmap` & 4,712 advances)**; **`16 / 19` tables byte-identical** (`GDEF`, `GSUB` incl. `rvrn`, `glyf`, `gvar`, `HVAR` exact); **`+88 B`** (`354,792 -> 354,880 B`, down from `+104 KB` pre-fix) | Fixed `compile_policy.ufo2ft_filters` + `feature_writers`, sparse `<source layer="...">` export, DesignSpace `<rules>` (`rvrn`), and bidi-safe RTL kerning |
| **Poppins Devanagari** | 4-master `.glyphs` with mixed decomposed/component masters | — | Correctly **refused** in strict mode (`994` categorized losses flushed to `--loss-report` before exit `1`); `--allow-lossy` succeeds cleanly (`641/641` glyphs routed to `deva`) | Fixed `--loss-report` flush before strict refusal and guarded segment-arity mismatch under `--allow-lossy` |

---

## 5. Ecosystem Alignment: `diffenator3`, `fontspector`, `babelfont-rs`, and `VARC` vs. `HVF`

- **How `lilufo verify` complements `diffenator3` and `fontspector`:**
  - **`fontspector`** validates 200+ Google Fonts OpenType & policy rules on a built binary.
  - **`diffenator3`** performs rich PR-time visual, metric, and shaping comparisons between an *old* binary and a *new* binary for human review.
  - **`lilufo verify` + `proofs/production-baseline.json`** fills the third slot: a **checked-in, allowlist-driven CI reflow lockfile** stored right inside the source repository. Even 15 years after the original author leaves — without keeping legacy binaries or old Python environments around — CI enforces exact `upm`, locked vertical metrics, `name`, `OS/2`, `fvar` flags/order, `GDEF`, `STAT`, `cmap` (with explicit `--allow-added-codepoints`), multi-location advances, and HarfRust shaping regressions in one safe-Rust command.
- **Interoperability with `babelfont-rs` and `fontc 2.0`:**
  - `fontc 2.0` (with `.fontra`, `VARC`, and `avar2` support) and `babelfont-rs` are interoperable allies in the Google Fonts Rust stack. Stage 2 (`v0.2`) targets a direct Rust `lilufo <-> babelfont::Font` / `fontir` bridge rather than maintaining a separate compiler stack.
- **OpenType `VARC` vs. Apple `HVF` (`hvgl`) — why `varc_mode` defaults to `"flatten"`:**
  - While `fontc 2.0`, HarfBuzz, and FreeType support OpenType `VARC`, Apple's CoreText/Safari ships proprietary **`HVF` (`hvgl`)** rather than `VARC`, and Windows DirectWrite does not yet render `VARC`. Defaulting `compile_policy.varc_mode` to `"flatten"` guarantees universal rendering across every browser, OS, and PDF consumer today while keeping `"native"` available as an explicit opt-in.

---

## 6. Two-Stage Google Fonts Adoption Path

### Stage 1 — Reversible External Pilot Inside `gftools-builder` (Available Today)

No rewrite of Google Fonts CI is required to pilot `lilufo` on representative families while keeping original sources, build recipes, and served binaries intact:
1. Migrate an existing UFO 3 + DesignSpace 5 family into canonical `.lilufo/` with `python3 tools/import_designspace.py --loss-report loss-report.json`. Incompatible topology or build-affecting losses fail closed by default.
2. Wire `sources/config.yaml` via `gftools-builder`'s `operation: exec` recipe (Section 2.1) to run `lilufo export-designspace` -> `fontc` -> (`gftools-fix-font` when applicable) -> `postprocess: exec` `lilufo verify` -> `compress`.
3. Capture the served binary's frozen reflow contract once:
   ```sh
   lilufo capture-baseline served/Family.ttf \
     -o sources/Family.lilufo/proofs/production-baseline.json \
     --at "wght=900,opsz=14" --at "wght=100,opsz=32" \
     --shape "AVATAR 2027"
   ```
   Every future surgical hotfix (such as adding `U+20C1`) is gated in pure safe Rust via Fontations (`skrifa` + `harfrust`):
   ```sh
   lilufo verify fonts/variable/Family.ttf --baseline sources/Family.lilufo --allow-added-codepoints U+20C1
   ```

### Stage 2 — Direct Rust `babelfont-rs` / `fontir` Bridge (`v0.2` Milestone)

Because `crates/lilufo` is `#![forbid(unsafe_code)]`, `Apache-2.0`, edition 2024 Rust built on `kurbo`, `skrifa`, and `harfrust`, adding a direct Rust `lilufo <-> babelfont::Font` / `fontir` bridge is a clean Stage-2 milestone after Stage-1 validation:
- Eliminates temporary UFO/XML serialization AND eliminates Python `fontmake` for `avar2_polynomial` compilation (emitting directly into `fontc 2.0`'s `avar2` backend),
- Lowers sparse `deltas` directly to glyph-local `gvar` / `ItemVariationStore` tuples without global master expansion,
- Adds 2-axis Bernstein (`B1, B2`) & trigonometric (`cos θ - 1, sin θ`) `avar2` basis lowering (3 -> 2 hidden axes, default-crossing spans, 2-master $360^\circ$ arcs), and
- Maps `VarcComponent` directly to OpenType `VARC` (opt-in `"native"`, default `"flatten"`) and `variants` directly to `GSUB` `FeatureVariations`.

---

## 7. Interchange & Explicit Loss Reporting Contract

Every importer (`UFO 3 + DesignSpace 5`, and planned `babelfont-rs` bridge for `.glyphs` v2/v3 / `.fontra`, plus binary `.ttf` decompiler) follows three strict rules:
1. **Zero silent data loss:** Build-affecting `ufo2ft` filters (`compile_policy.ufo2ft_filters`: `propagateAnchors`, `eraseOpenCorners`, `flattenComponents`), `compile_policy.feature_writers`, and `openTypeOS2Selection` bits (`style.json` `os2_selection`) map to first-class compiling fields; any remaining unmapped vendor lib key is quarantined verbatim in `font.json -> migrated_vendor_data`. License provenance is preserved verbatim (`spdx: "UNSPECIFIED"` if absent; never guessed as `OFL-1.1`).
2. **Machine-readable migration ledger:** `--loss-report <path>` emits structured JSON listing every archived, corrected (e.g., legacy DesignSpace 4.1 `hidden="0"`), or incompatible source entry with source path, destination, disposition, and build consequence. Incompatible contour or component topology fails closed by default (writing the loss report before exiting).
3. **Explicit lowering diagnostics on downgrade:** Exporting `.lilufo` back to legacy UFO 3 / DesignSpace 5 reports every sparse delta, `VARC` transform, or HOI trajectory lowered or routed to adaptive fallback (such as `> 90°` circular arcs or proportional-chord handles).
