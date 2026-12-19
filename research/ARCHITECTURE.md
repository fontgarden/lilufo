# Architecture & Pre-Specification Research Study

Last updated: 2026-12-17.

This document consolidates the research, prior-art audits, mathematical derivations, and architectural trade-offs behind `lilufo` (`v0.1` draft specification in [`../spec/v0.1.md`](../spec/v0.1.md)).

---

## 1. Strategic context and problem statement

For fifteen years, font source formats assumed that typefaces were drawn manually inside one of three desktop applications (Glyphs, RoboFont, or FontLab).
Four structural shifts have invalidated that model:

1. **Collapsing software creation costs:** Foundries, script specialists, and individual designers now build custom tools, parametric generators, and linters with AI-assisted software engineering.
2. **Pure editor-free AI workflows:** Developers and creative technologists increasingly create variable web fonts directly inside agentic harnesses like Google Antigravity (`agy`) and Gemini CLI paired with live browser previews (such as modern kinetic web variable-font showcases like [Mittel Grotesk](https://tympanus.net/codrops/2026/12/17/mittel-grotesk-variable-font/)), without opening a traditional desktop font editor.
3. **Hybrid human-agent collaboration:** Professional workflows combine GUI editors (such as [Runebender](https://runebender.org/)), MCP servers, headless Rust compilers (`fontc`), QA suites (`fontspector`), and multi-agent swarms mutating repositories concurrently.
4. **Dormant catalog maintenance & 2036-scale data corpora:** A global font service like Google Fonts serves nearly 2,000 families to billions of devices, over 80% of which are no longer actively maintained by their original authors, while over the next decade (2026–2036) open font collections will scale into 100,000+ family machine-learning and data-engineering corpora.

Coupling SIL Open Font License (OFL) repositories to a proprietary or single-editor format creates severe long-term data-engineering debt (see [googlefonts-project-template#64](https://github.com/googlefonts/googlefonts-project-template/issues/64)).

---

## 2. Audit of existing font source formats (and lessons from outside fonts)

### 2.1 UFO 3 and `.designspace` (DesignSpace 5)

[Unified Font Object (UFO)](https://unifiedfontobject.org/) got the philosophical foundation right: vendor-neutral governance, archival longevity, and plain text.
However, UFO 3 + DesignSpace 5 breaks down on modern variable OpenType engineering and AI workflows:

- **Master-major filesystem explosion:** An 18-master, 3,000-glyph family explodes into 54,000+ `.glif` XML files across 18 `.ufo` folders (and 450,000+ files on 7-master CJK), forcing tools and agents to synchronize $N$ files across $N$ directories to inspect or edit one letter.
- **1990s "full master" assumption:** Sparse intermediate shapes, parametric axes, glyph-local `VARC` axes, `avar2` fences, and Higher-Order Interpolation (HOI) require awkward hacks or fake "control master" `.ufo` directories containing exploded non-glyph geometry.
- **2x3 affine component matrices:** Linearly interpolating raw 6-float affine matrices shears and collapses rotated components.
- **Vendor lock-in smuggled back via `lib.plist`:** Leaving metrics formulas (`=H`), smart-component poles, export flags, and auto-features unstandardized led to incompatible private keys (`com.schriftgestaltung.*`, `com.typemytype.robofont.*`, `com.github.googlei18n.ufo2ft.*`).
- **XML verbosity and the `.glif` cyclic start-point trap:** `.glif` consumes ~15–18 tokens per point and stores incoming off-curve handles for closed cubic point `0` at the *very end* of the point array (`N-2`, `N-1`), fighting causal left-to-right transformer generation.

### 2.2 `.glyphs` and `.glyphspackage`

[Glyphs](https://glyphsapp.com/) succeeded because its glyph-major ergonomics, metrics keys, smart components, and auto-features matched designer workflows.
As an archival standard for the OFL ecosystem, however, it is a liability:

- **Single-vendor proprietary lock-in:** Controlled by a closed-source, $300, macOS-only application.
- **Undocumented compiler magic:** Open-source compilers (`glyphsLib`, `fontc`'s `glyphs2fontir`, and Runebender's 284 KB Glyphs codec) must continually reverse-engineer undocumented binary behavior, causing silent compiler drift when dormant 8-year-old `.glyphs` files are rebuilt with newer toolchains.
- **Git extremes:** Monolithic 40+ MB `.glyphs` NeXTSTEP ASCII plists turn a 1-field metadata edit into a whole-font conflict and crash GitHub PR diffs, while `.glyphspackage` swings to thousands of case-escaped (`A_.glyph`) tiny NeXTSTEP plist files.

### 2.3 `.fontra`

[Fontra](https://fontra.xyz/) got two geometric fundamentals right: variable-first glyph grouping (`VariableGlyph`) and 8-parameter decomposed component transforms ready for OpenType `VARC`.
However, `.fontra` repeats several structural mistakes of `.glyphs`:

1. **No standalone versioned specification:** Its de facto definition is whatever Fontra's `GPL-3.0` Python backend (`fontra/backends/fontra.py`) serializes from its internal WebSocket runtime objects.
2. **Silent schema drift broke external Rust tools:** Unversioned serialization shifts (`contours` point objects to `PackedPath` flat arrays, kerning/location layout changes) left `babelfont-rs 0.2.6` reading zero outlines, forcing 2,200+ lines of clean-room Rust in Runebender.
3. **`PackedPath` WebSocket compression leaked onto disk:** Splitting outlines across three index-coupled arrays (`coordinates` of length $2N$, bitmask `pointTypes` of length $N$, and `contourInfo` end indices) with `json.dumps(indent=0)` is fragile in Git merges and causes off-by-one array desynchronization when edited by scripts or LLMs.
4. **Still trapped in 1-file-per-glyph + ad-hoc CSVs:** Creates 3,000 to 65,535 `A^G.json` case-escaped files, centralizes glyph order in a conflict-prone semicolon `glyph-info.csv`, uses stateful CRLF semicolon CSVs for `kerning.csv`, and lacks a native HOI trajectory schema.

### 2.4 Lessons from formats outside fonts

Auditing CAD, game-engine, and collaborative formats yields direct mechanical lessons:
- **KiCad S-expressions & RFC 8785:** Put pretty-printed canonical serialization (key order, fixed decimal precision, no exponents) directly in the spec so two tools always write identical bytes.
- **Penpot v3 & Automerge:** Stable in-object IDs plus a closed, schema-validated patch vocabulary (`ops`) with hash preconditions enable safe agent and multiplayer edits.
- **UnityYAMLMerge & Dolt:** In-file record keys let a small structural merge driver resolve concurrent edits to distinct objects or columns without sidecar `.meta` fragility.
- **Jupyter / nbformat (negative lesson):** Never mix ephemeral runtime caches or thumbnails into Git-tracked sources; keep `.cache/` outside the source tree.
- **DVC & Hugging Face Xet:** Keep binary weights and reference scans out of text files via content-addressed SHA-256 pointer records.

---

## 3. Six architectural pillars

### Pillar 1: Semantic Block Sharding + Single-File Quickstart (solving the Git granularity paradox)

| Project scale | `.glyphs` | `.glyphspackage` / `.fontra` | UFO + DesignSpace | **`lilufo` Block-Sharded Repo** |
| :--- | :--- | :--- | :--- | :--- |
| **Quick Web Showcase** (100 glyphs, 2 axes) | 1 file (~2 MB) | ~105 files | ~410 files | **1 file (`*.lilufo.json`) or ~6 files** |
| **Latin + Italic Family** (1,200 glyphs, 6 poles) | 2 files (~24 MB) | ~1,210 files *(GitHub truncates >1k)* | ~7,225 files | **~16 files** (Upright + Italic unified) |
| **Pan-European / Inter** (6,000 glyphs R+I, 18 poles) | 2 files (~95 MB) | ~6,010 files | ~108,100 files | **~36 files** |
| **Full CJK + Latin** (65,535 glyphs, 7 poles) | 1 file (~600 MB) | ~65,540 files *(syscall storm)* | ~458,750 files | **~220 files** (~300 glyphs/shard) |

- **Top-level isolation by concern:** `font.json`, `axes.json`, `design.json`, `features/`, and `kerning/` sit in separate files so metadata edits are 5-line PRs.
- **Unified Upright + Italic family workspaces:** `styles/upright/` and `styles/italic/` share one family root, retiring `sources/config.yaml` drift and giving editors and AI agents full cross-style context (with root `glyphs/` shorthand allowed for single-style fonts).
- **Deterministic ~50–200-glyph Script/Unicode Block Shards (`glyphs/latn-ascii.json`, `glyphs/hrkt-hiragana.json`):** Eliminates `A_.glif` / `A^G.json` case-escaping forever (`"A"` and `"a"` are JSON keys inside lowercase ASCII shard filenames), removes central `contents.plist` / `glyph-info.csv` merge bottlenecks, loads 100x faster, and enables **live-editor + headless-agent concurrency** (editors diff and reload changed shards in memory by per-glyph `sha256` without disturbing unsaved edits to sibling glyphs in the same shard).

### Pillar 2: Post-"master" variation field + topology-once compatibility + world-class HOI

Compiled OpenType 1.9+ fonts (`fvar`, `STAT`, `avar` v1/v2, `gvar`, `HVAR`, `MVAR`, `VARC`, `FeatureVariations`) do not have "masters"; requiring full masters across $d$ axes causes an $O(2^d)$ explosion ($2^{12} = 4,096$ corners on 12-axis parametric designs like Roboto Flex or Amstelvar).

1. **Topology declared once in `origin`:** `origin` defines base geometry *and* authoritative contour topology (`M`, `L`, `Q`, `C`, `H`, `Z`, `Q_RING` causal segments, stable contour/node IDs, `winding`, `smooth`, `tangent`).
   Compatible `samples` at `@bookmarks` or arbitrary coordinates supply **only node-ID coordinate rows** (cutting multi-sample tokens by ~45% and guaranteeing compatibility by construction) or **node-ID sparse `deltas` with `support` tents** (ending stale duplicate brace layers).
2. **Four non-linear / HOI mechanisms separated cleanly:**
   - Global/multi-axis coordinate remapping and fencing in `axes.json` (`avar` v1 and `avar` v2 `ItemVariationStore`),
   - Per-node/anchor/component spatial & temporal trajectories (`cubic_bezier`, `quadratic_bezier`, `relative_chord` for lossless Glyphs 4 `nodeAttr.hoi` round-trip, and `circular_arc` preventing the $29.3\%$ midpoint shrinkage of rotating strokes),
   - Smooth $C^1/C^2$ `hoi_pass_through` intermediate target drawings, and
   - Condition-gated topological `variants` (`GSUB` `FeatureVariations` / `VARC`).

### Pillar 3: Pure editor-free AI workflows (`agy` / Antigravity without a GUI editor) & Eli's dyadic vector method

- **Zero-ceremony `Family.lilufo.json` single-file quickstart:** An agent in `agy` writes an entire compilable variable font in one `write_file` call, compiles `.woff2` in <80 ms via a standalone zero-Python Rust CLI, previews via node-ID-annotated PNG proofs or a hot-reloading localhost HTML/CSS playground, and splits into shards (`lilufo split`) when scaling up.
- **High-level `construction` primitives (`svg_path`, boolean CSG `primitives`, `skeleton_stroke`, `hyperbezier`, `varc`):** Lowered deterministically to authoritative canonical `contours` right beside `construction`.
- **Two-tier dyadic self-labeling grids (`structure_step` + `optical_step`):** Supports 1024-UPM dyadic workflows (such as 8-unit structural nodes and 2-unit optical corrections) where grid divisibility self-labels structural vs. optical points for lossless tokenization and automated grid QA, while keeping 1000-UPM arbitrary-coordinate fonts equally first-class.
- **High-craft Image-to-OpenType specimen revival (`specimens.json` + `evidence` + `_part.*`):** Solves why naive auto-tracing of public-domain letterpress scans or Google image-model sheets (such as Nano Banana) yields low-quality wobbly fonts.
  By attaching calibrated pixel-to-UPM specimen lines (`baseline_px` deskew + `px_per_upm` + multi-optical-size `at: {"opsz": 72}`) and multi-crop `evidence` per glyph, AI workflows align repeated instances of the same letter for consensus denoising, extract shared bracketed serifs and ball terminals into reusable `_part.*` `VARC` anatomy, condition image models to generate missing characters (`"provenance": "generated_reference"`), and iterate against both silhouette IoU overlays and `design.json` G2/stem invariants.

### Pillar 4: 2036-scale data engineering & ML foundation corpora

- **3-tier physical isomorphism:** Sharded Git JSON <-> Single-file `.lilufo.jsonl`/`.lilufoz` Wasm stream <-> Columnar **Apache Parquet / Arrow** tables (`fonts.parquet`, `axes.parquet`, `glyph_samples.parquet`, `trajectories.parquet`, `kerning.parquet`) ingestible at 10+ GB/s in BigQuery, DuckDB, Polars, and PyTorch/JAX dataloaders.
- **Canonical Contour Normal Form:** Deterministic `ccw`/`cw` winding, spatial contour sorting, lowest-extremum start nodes, and dual exact + `1.0`-UPM normalized Arrow views collapse sequence entropy.
- **100% declarative hermetic `fontc` builds (zero `build.py`), mandatory SPDX license lineage, and RLVR verifiers (`design.json` + `proofs/`).**

### Pillar 5: Dormant production font maintenance (Google Fonts' 1,500+ unmaintained families)

1. **Zero-heuristic materialized lowering:** Locked vertical reflow metrics (`typo`, `win`, `hhea`, `use_typo_metrics`), `STAT` Formats 1–4, materialized `features/generated/*.fea`, and lowered `contours` ensure rebuilding an untouched source 15 years later never drifts.
2. **`proofs/production-baseline.json` ("Surgical Hotfix Mode"):** Captures the live served `.ttf` contract so adding a new currency symbol (`--against-baseline --allow-added-codepoints U+20C1`) proves **0.00-unit drift** on line height, existing advances, and HarfRust shaping.
3. **Auto-extracted `design.json` DNA on migration**, **quarantined `migrated_vendor_data` + SHA-256 lineage**, and **first-class Binary-Revival mode (`Q_RING` + `gvar`)** for orphaned binary-only families.

### Pillar 6: Seven institutional gates for Google Fonts' migration off `.glyphs`

1. Automated binary-equivalence migration proof (`fontc(migrate(F.glyphs)) == fontc(F.glyphs)`) across HarfRust shaping and offline `fontspector -p googlefonts`.
2. Pure safe-Rust `*2fontir` frontend inside `fontc` (`Apache-2.0`, zero Python).
3. Unified Upright + Italic workspaces retiring `sources/config.yaml`.
4. Contractor `.glyphspackage` and UFO export escape hatches during transition years.
5. Neutral governance plus a ~300-line `fontra` storage backend plugin.
6. 30-year plain-JSON archival legibility.
7. Zero-install WebAssembly PR review in under two seconds.

---

## 4. Verified pre-implementation research findings

### Finding 1: `avar` v2 renderer survival, multi-axis HOI math, and `glyf` conversion

- **Platform & subsetter status (Dec 2026):** Apple CoreText (macOS/iOS/Safari), FreeType/HarfBuzz (Linux/Android/Chrome 148+), HarfBuzz `hb-subset` (single-pass `avar` v2 partial instancing via `rebaseTent` + offset compensation), and `fontc 2.0.1` (`fontbe`) all natively support `avar` v2.
  **Critical gap:** Native **Microsoft DirectWrite** on Windows and legacy PDF RIPs do **not** parse `avar` v2 tables.
  *Conclusion:* Dual compilation (`avar2_polynomial` `.woff2` + error-bounded $\varepsilon \le \frac{M}{8n^2}$ `sampled_gvar` `.ttf`) from one clean `.lilufo` source is essential.
- **Multi-axis HOI composition formula:** Expressing cubic controls via pure nonlinear deviations $\Delta C_1 = C_1 - (\frac{2}{3}P_0 + \frac{1}{3}P_1)$ and $\Delta C_2 = C_2 - (\frac{1}{3}P_0 + \frac{2}{3}P_1)$ yields:
  $$\mathbf{P}(\mathbf{u}) = \mathbf{P}_{\text{base}}(\mathbf{u}) + S_{\perp}(\mathbf{u}_{\perp}) \cdot \big(3s(1-s)^2 \Delta C_1 + 3s^2(1-s)\Delta C_2\big)$$
  which vanishes identically at $s=0$ and $s=1$ across all orthogonal axes (`wdth`, `opsz`) and scales/rotates naturally in `"frame": "chord"`.
  Remapping $t \mapsto s(t)$ in `avar` before `gvar` multiplies $s^3$ prevents `ease-in-out` composition from blowing up to degree 9 in `gvar`.
- **Topology-locked `glyf` conversion:** Passing `origin`, all `samples`, and virtual HOI Bernstein control polygons simultaneously into `kurbo::cubics_to_quadratic_splines(&[CubicBez], tolerance)` locks identical quadratic subdivision counts across all variation peaks.

### Finding 2: Real Google Fonts corpus traps resolved in `v0.1`

From Runebender's 50-family corpus audit:
- **`Noto Sans Telugu` zero-on-curve contours:** Proves `Q_RING` (100% off-curve TrueType implied-midpoint loops) is required in `v0.1`.
- **`Cairo` / `Rubik` / `Heebo` LTR+RTL kerning collision:** Solved by separating `"direction": "ltr" | "rtl" | "ttb"` in `kerning/*.json`.
- **`Cabin` / `Noto Sans Arabic` Glyphs 2 user vs. design coordinates:** Solved by explicit user bounds + piecewise `map` in `axes.json`.
- **`Rubik` / `Readex Pro` `STAT` & nested components + `Bodoni Moda` GPOS Class 0:** Solved by full `STAT` Formats 1–4, `max_component_depth`, and behavioral HarfRust cluster hashes in `production-baseline.json`.

### Finding 3: Monotonic node-ID algebra & world-script completeness

- Auto-migrated contours/nodes receive `"c0"` / `"n0".."nk"` in Canonical Normal Form; splitting segment `n2 -> n3` mints `"n{max+1}"` **without renumbering existing nodes**, and deleting a referenced node suspends its delta/trajectory explicitly instead of shifting indices.
- Samples include optional vertical CJKV metrics (`v_advance`, `v_origin`, `tsb_expr`, `bsb_expr`), all 7 `fontc` OpenType anchor roles (`top`, `_top`, `top_1`, `_2`, `caret_1`, `vcaret_1`, `entry`, `exit`), optional `color.json` (`CPAL` + variable `COLRv1` paint trees), and 4-decimal canonical float rounding.
