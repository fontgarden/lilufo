# lilufo

**`lilufo`** is an open, experimental font source format specification, reference Rust crate, and CLI for nonlinear variation (Higher-Order Interpolation) and reproducible catalog maintenance.
It is a standalone, editor-agnostic format separate from UFO 3 (full/historical name: *Language-Model & Interpolation-Optimized Little Unified Font Object*), serialized as plain deterministic UTF-8 JSON with zero AI runtime required to author, validate, or compile—designed from the ground up for post-master variable fields, multi-axis HOI, specimen-grounded revival, Git collaboration, and reproducible compilation via [`fontc`](https://github.com/googlefonts/fontc).

## Why a new source format?

Existing font source formats were designed before variable fonts matured and before software agents collaborated with type designers in Git:

- **UFO 3 + DesignSpace 5** is vendor-neutral, but explodes multi-master families into 5,000 to 450,000 XML `.glif` files across separate master directories, lacks native variable components (`VARC`) and Higher-Order Interpolation (HOI), and pushes design intent (metrics formulas, smart poles, auto-features) into incompatible vendor `lib.plist` keys.
- **`.glyphs` and `.glyphspackage`** provide great multi-master ergonomics, but tie the open-source SIL Open Font License (OFL) ecosystem to a closed-source, macOS-only commercial application with undocumented compiler magic, monolithic 40+ MB NeXTSTEP plists (or thousands of case-escaped tiny files), and silent compiler drift on dormant sources.
- **`.fontra`** groups variations per glyph and is supported by `fontc 2.0`, but has no standalone versioned specification independent of Fontra's `GPL-3.0` Python backend, leaks WebSocket wire arrays (`PackedPath`) and CRLF semicolon CSVs onto disk, still creates thousands of per-glyph files, and lacks native HOI trajectories.
- **`.babelfont` (`babelfont-rs`)** is the open Rust interchange model bridging `.glyphs`, UFO, `.fontra`, and `fontc 2.0` — an interoperable ally in the Google Fonts Rust stack rather than a competitor. As an authored Git source format, its single-file monolithic JSON does not provide semantic block sharding, topology-once node IDs, multi-axis zero-endpoint HOI trajectories, or checked-in dormant reflow lockfiles.

## Core architectural ideas

1. **Semantic Block Sharding (~12–36 pure JSON files, not 1 and not 50,000):**
   Top-level concerns (`font.json`, `axes.json`, `design.json`, `features/`, `kerning/`) are isolated so a metadata fix is a 5-line PR, while glyphs group deterministically into ~50–200-glyph Script/Unicode block shards (`glyphs/latn-ascii.json`, `glyphs/hrkt-hiragana.json`).
   That eliminates `A_.glif` / `A^G.json` filename case-mangling forever, keeps GitHub PRs readable, loads 100x faster, and supports key-level merges so a live GUI editor and a headless CLI agent can edit different glyphs in the same shard without conflict.
   Small pure-AI projects can also start as a single isomorphic `Family.lilufo.json` file and split into shards later.
2. **Post-"master" variation field + topology-once compatibility by construction:**
   Instead of requiring $2^d$ full masters, each glyph defines its contour topology, causal prefix segments (`M`, `L`, `Q`, `C`, `H`, `Z`, `ZC`, `ZQ`, `Q_RING`), and stable node IDs **once** in `origin`.
   Compatible `samples` at named bookmarks (`@bold`) or arbitrary coordinates supply **only node-ID coordinate rows or sparse `deltas` with `support` tents**, making topological incompatibility a parse error rather than a late build failure.
3. **First-class Higher-Order Interpolation (HOI) with dual OpenType lowering:**
   Curved and rotating node/anchor/component trajectories stay clean on the real user axis, addressed by stable node IDs and decomposed via zero-endpoint nonlinear deviations so multi-axis spaces (`wght` x `wdth`) compose cleanly.
   Compilers lower the exact same source either to ultra-compact OpenType `avar` v2 polynomial axes (for web `.woff2` and modern engines) or to analytical error-bounded ($\varepsilon \le \frac{M}{8n^2}$) sparse `gvar` peaks (for native Windows DirectWrite and legacy PDF compatibility).
4. **Dormant catalog durability & Surgical Hotfix Mode:**
   Explicitly materialized vertical metrics, `STAT` tables, generated `.fea`, and lowered `contours` eliminate version-dependent compiler drift over 15+ years, while `proofs/production-baseline.json` locks existing line-height reflow and HarfRust shaping when patching unmaintained catalog fonts.
5. **High-craft Image-to-OpenType specimen revival:**
   Raw AI image-to-font auto-tracing produces wobbly 90-node blobs that bake paper grain, ink squeeze, or image-model jitter into every letter.
   `lilufo` fixes this at the source format level with [`specimens.json`](spec/v0.1.md#14-specimen-evidence-and-image-to-opentype-calibration) deskewed pixel-to-UPM baseline calibration, multi-crop per-glyph `evidence` consensus (reconciling multiple occurrences of `O` or `n` across 72pt and 60pt specimen lines), shared minimal-node G2 `_part.*` `VARC` serifs and terminals, `design.json` stem/overshoot tolerances, and explicit `"generated_reference"` provenance when extrapolating missing characters with image models such as Nano Banana.
6. **AI-native & 2036 corpus ready:**
   Causal zero-duplication contours, two-tier dyadic drawing grids (`structure_step` + `optical_step`), declarative `construction` recipes, node-ID multimodal proof grounding, `base_sha256`-guarded `proposals`, and lossless 1:1 projection to streaming JSONL today (with Apache Parquet / Arrow columnar export planned for `v0.2`).

## Implementation Status (`v0.1.0-draft.4`)

### Shipped & Verified Today (`v0.1`)

- **Isomorphic I/O & canonical formatting:** Single-File Quickstart (`.lilufo.json`), deterministic block-sharded Directory (`.lilufo/`), and Streaming JSONL (`.lilufo.jsonl`) profiles with RFC 8785-style canonical JSON formatting (`lilufo fmt`), `sha256` digests, duplicate-key rejection, stale-file pruning, structural/grid validation (`lilufo check`), and atomic `base_sha256`-guarded semantic ops (`lilufo apply`).
- **Variation & HOI engine:** Exact OpenType `VariationModel`, single-pass simultaneous `avar` v2 coupling, sparse `support`-clamped deltas, topological `variants` (`rvrn`), and multi-axis zero-endpoint HOI evaluation (`cubic_bezier`, `quadratic_bezier`, `circular_arc`, `hoi_pass_through`, `.in`/`.out` handles, `proportional_chord`, post-`avar1` `c1`/`g1` joins).
- **Deterministic OpenType HOI lowering (`sampled_gvar`, `avar2_polynomial`, & `avar2_basis`):** `lilufo export-designspace` and `lilufo compile` targeting universal `sampled_gvar` (via `fontc`), 3-axis monomial `avar2_polynomial`, and **2-axis Bernstein / trigonometric `avar2_basis`** (`--hoi-mode avar2-basis`: 2 hidden axes per cubic span, 1 per quadratic span, native default-crossing spans, and 5-master $360^\circ$ circular arcs vs 65 in `sampled_gvar`), verified end-to-end across Inter Roman, Blocksync, `04-neogrotesk-a`, and 7 real-world complex-script families.
- **Direct Rust `lilufo -> babelfont::Font -> fontc` bridge (prototype):** Decoupled [`crates/lilufo-babelfont/`](crates/lilufo-babelfont) (`lilufo-fontc` CLI) compiles `.lilufo` sources directly in-memory via `BabelfontIrSource` + `fontc 2.0.1` with zero temporary UFO files, zero XML, and zero subprocesses, plus `--save-babelfont` interoperable `.babelfont` export.
- **Dormant reflow lockfile (`lilufo verify`):** Checked-in `proofs/production-baseline.json` CI verification via Google Fonts Fontations (`skrifa` + `harfrust`) with `--allow-added-codepoints` Surgical Hotfix gating, complementing PR-time `diffenator3` diffs and `fontspector` QA.
- **Migration, `gftools-builder`, & schemas:** Fail-closed DesignSpace 5 + UFO 3 importer (`tools/import_designspace.py --loss-report`), verified 4-step Stage-1 `gftools-builder` Ninja recipe ([`examples/gftools-builder-pilot/`](examples/gftools-builder-pilot)), generated JSON Schemas (`spec/schemas/`), and conformance + example test suites.

### Planned Roadmap (`v0.2`)

- **Native `avar2` & `rvrn` inside `lilufo-babelfont` / `fontir`:** Wire `avar2` cross-axis mappings and DesignSpace `rvrn` rules directly into `fontc 2.0` in-memory (removing Python `fontmake` for `avar2_polynomial` / `avar2_basis` compilation as well).
- **Native OpenType `VARC` emission:** Direct `fontc 2.0` `VARC` output paired with default `varc_mode: "flatten"` safety until OpenType `VARC` ships alongside Apple CoreText/Safari `HVF` (`hvgl`) and Windows DirectWrite.
- **Corpus, color, hinting, & binary recovery:** Apache Arrow / Parquet columnar exporter, typed `COLRv1` paint-graph compiler, TrueType per-glyph hinting / `cvar`, and binary `.ttf` decompiler.

## Quickstart (Rust crate & CLI)

Build and run the `#![forbid(unsafe_code)]` reference library and CLI:

```sh
cargo test
cargo run --bin lilufo -- check spec/examples/minimal.lilufo.json
cargo run --bin lilufo -- check examples/01-hoi-kinetic.lilufo.json
cargo run --bin lilufo -- check examples/02-dormant-rescue.lilufo
cargo run --bin lilufo -- check examples/03-enormous-revival.lilufo
```

Evaluate a Higher-Order Interpolation (HOI) glyph at any coordinate:

```sh
cargo run --bin lilufo -- eval examples/01-hoi-kinetic.lilufo.json --glyph o --at wght=550,opsz=14
cargo run --bin lilufo -- eval examples/01-hoi-kinetic.lilufo.json --glyph plus --at ROT1=45
```

Convert losslessly between Single-File Quickstart, Semantic Block Sharded Directory, and Streaming JSONL, lower to DesignSpace + UFO, compile dual OpenType binaries (`sampled-gvar` via `fontc` and exact `avar2-polynomial` via `fontmake`), or verify a compiled `.ttf` against a dormant production baseline using Fontations (`skrifa` + `harfrust`):

```sh
cargo run --bin lilufo -- split examples/01-hoi-kinetic.lilufo.json -o /tmp/hoi.lilufo
cargo run --bin lilufo -- pack examples/02-dormant-rescue.lilufo -o /tmp/rescue.lilufo.jsonl
cargo run --bin lilufo -- export-designspace examples/01-hoi-kinetic.lilufo.json -o /tmp/hoi-ds --hoi-mode avar2-polynomial
cargo run --bin lilufo -- compile examples/01-hoi-kinetic.lilufo.json -o /tmp/hoi.ttf --hoi-mode dual
cargo run --bin lilufo -- verify /tmp/rescue.ttf --baseline examples/02-dormant-rescue.lilufo --allow-added-codepoints U+20C1
cargo run --bin lilufo -- capture-baseline served.ttf -o proofs/production-baseline.json --shape "AVATAR 2027"
cargo run --bin lilufo -- fmt examples/03-enormous-revival.lilufo
cargo run --bin lilufo -- schema --out spec/schemas
```

Import an existing DesignSpace 5 + UFO 3 family losslessly into canonical `.lilufo/`:

```sh
python3 tools/import_designspace.py path/to/Family.designspace -o path/to/Family.lilufo --lilufo-bin target/debug/lilufo
```

## Demo example fonts

- [`examples/01-hoi-kinetic.lilufo.json`](examples/01-hoi-kinetic.lilufo.json): Single-File Quickstart variable font (`wght`, `opsz`, `ROT1`) showcasing chord-frame cubic HOI optical center lift (`o`), exact circular-arc $90^\circ$ rotation HOI with zero midpoint shrinkage (`plus`), sparse optical-size deltas (`micro_counter_open`), and TrueType `Q_RING` loops (`circle`).
- [`examples/02-dormant-rescue.lilufo/`](examples/02-dormant-rescue.lilufo): Unified whole-family (`styles/upright/` + `styles/italic/`) dormant Google Fonts rescue demonstrating locked vertical metrics, `STAT` Formats 1–4, materialized `features/generated/mark.fea`, `proofs/production-baseline.json`, quarantined `migrated_vendor_data`, auto-extracted `design.json`, and a surgical currency glyph addition (`U+20C1`).
- [`examples/03-enormous-revival.lilufo/`](examples/03-enormous-revival.lilufo): High-craft Image-to-OpenType specimen revival anchored to a real verified public-domain 19th-century letterpress specimen (`72 POINT ENORMOUS Establishments` and `60 POINT Undenominational CONFERENCE`), demonstrating dual-line pixel-to-UPM calibration in `specimens.json`, multi-crop `evidence` consensus on `O`, shared G2 `_part.serif_foot` `VARC` serif brackets composed into `I`, and a `DESIGN.md` brief for Nano Banana character extrapolation.
- [`examples/04-neogrotesk-a.lilufo/`](examples/04-neogrotesk-a.lilufo): Minimal two-glyph (`A`, `a`) Neo-Grotesk HOI lab across `wght` `100–900` and `opsz` `14–144`, calibrated to Regular and Black Neo-Grotesk `a` references and using cubic HOI trajectories (`tail_to_foot_hoi`, `counter_and_aperture_hoi`) to solve the classic curved-tail-to-flat-foot and early counter-collapse problem without intermediate master explosion.
- [`examples/gftools-builder-pilot/`](examples/gftools-builder-pilot): Verified Stage-1 Google Fonts `gftools-builder 0.10.8` 4-step Ninja recipe (`export-designspace` -> `fontc` -> `lilufo verify` -> `compress`) reproducing the `U+20C1` Saudi Riyal Sign surgical dormant hotfix on 3,017-glyph Inter Roman (`1/52` files touched, `0` `fontspector` diffs across 207 checks, `19/19` bit-for-bit reproducible OpenType tables).

## Format comparison & Google Fonts Rust stack fit

`lilufo` is designed as an interoperable peer alongside the Google Fonts Rust ecosystem — **`babelfont-rs`**, **`fontc 2.0`** (which adds `.fontra`, `VARC`, and `avar2` support), **`fontspector`**, and **`diffenator3`**.
Rather than replacing those tools, `lilufo` compiles through `fontc` today (with a direct `lilufo <-> babelfont::Font` / `fontir` bridge planned for `v0.2`) and adds four complementary capabilities at the authored source layer: **topology-once node IDs**, **multi-axis zero-endpoint HOI trajectories**, **deterministic semantic block sharding**, and **checked-in dormant reflow lockfiles**.

| Dimension | UFO 3 + DesignSpace 5 | `.glyphs` / `.glyphspackage` | `.fontra` | `.babelfont` (`babelfont-rs`) | **lilufo (`v0.1`)** |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Governance & Spec** | Neutral public spec | Proprietary single-app (macOS) | Coupled to `fontra.py` | Open Rust crate (`babelfont-rs`) | **Standalone spec + JSON Schemas** |
| **Reference License** | Permissive | Closed app + OSS `glyphsLib` | `GPL-3.0` Python server | `Apache-2.0` / `MIT` Rust | **`Apache-2.0` safe Rust crate & CLI** |
| **File Granularity** | $M \times G$ files (3.6k–458k) | 1 monolith or $G$ files | $G$ files (600–65k) + CSVs | 1 monolithic JSON file | **12–52 block shards** (or 1-file quickstart) |
| **Variation Model** | Static masters + XML glue | Masters + brace/bracket layers | `VariableGlyph` layers | Per-glyph master layers | **Topology-once `origin` + node-ID field/deltas** |
| **Higher-Order Interp.** | None (fake designspace UFOs) | Single-axis `nodeAttr.hoi` | None (only `avar2` maps) | None (passes through `avar2` maps) | **Multi-axis zero-endpoint HOI -> `avar2` or `gvar`** |
| **Variable Components** | Private `lib.plist` extension | Proprietary Smart Components | Native decomposed `VARC` | Native `VARC` (via `fontc 2.0`) | **Decomposed `VARC` (`flatten` default; native `v0.2`)** |
| **Specimen Revival** | Uncalibrated background image | Manual background image | None | None | **Deskewed `specimens.json` + multi-crop `evidence`** |
| **Dormant Font Safety** | Python bit-rot, no binary lock | Implicit compiler drift | Unversioned schema drift | Relies on external `diffenator3` / `fontspector` | **Materialized lowering + checked-in `production-baseline.json`** |
| **Editor-Free AI (`agy`)** | 25+ XML files + Python `venv` | Closed binary / plist syntax | `PackedPath` index fragility | Monolithic multi-MB JSON diffs | **1-file quickstart, `construction`, `<80ms` CLI** |
| **Corpus / ML Scale** | Slow XML syscalls, random order | Slow `glyphsLib`, `build.py` | Parallel array desync | Fast Rust parse; monolithic diffs | **Canonical Normal Form + JSONL (`Parquet`/`Arrow` `v0.2`)** |

## Repository layout

- [`spec/v0.1.md`](spec/v0.1.md): Normative `v0.1` draft specification (package profiles, canonical JSON serialization, 7-stage variation pipeline, HOI math and dual lowering, `VARC`, `design.json`, dormant baseline locks, specimen calibration, conformance levels, and agent edit protocol).
- [`spec/schemas/`](spec/schemas): Machine-readable JSON Schemas (`lilufo-document.schema.json` and `lilufo-ops.schema.json`) generated directly from the Rust data model.
- [`conformance/`](conformance): Language-agnostic negative validation fixtures and golden numerical HOI evaluation vectors.
- [`MIGRATION.md`](MIGRATION.md): Google Fonts adoption path, Stage-1 `gftools-builder` + `U+20C1` hotfix + `fontspector` + reproducibility proofs, WOFF2/`hb-subset` hidden-axis findings, 7-family complex-script pilot, and Inter/Blocksync/HOI benchmarks.
- [`docs/JAN7-GOOGLE-FONTS-RUNBOOK.md`](docs/JAN7-GOOGLE-FONTS-RUNBOOK.md): Slide-free 60-minute January 7, 2027 Google Fonts engineering walkthrough runbook, pre-meeting staging checklist, Top-12 Q&A playbook, and reversible pilot ask.
- [`spec/examples/minimal.lilufo.json`](spec/examples/minimal.lilufo.json): Self-contained Single-File Quickstart reference example.
- [`crates/lilufo/`](crates/lilufo): Safe Rust (`#![forbid(unsafe_code)]`) data model, schema-ordered canonical formatter + RFC 8785 JCS hasher, isomorphic I/O, validator, 7-stage HOI variation evaluator, dual `sampled_gvar` / `avar2_polynomial` exporter, Fontations (`skrifa` + `harfrust`) baseline verifier, and `base_sha256`-guarded semantic ops engine.
- [`crates/lilufo-cli/`](crates/lilufo-cli): `lilufo` command-line tool (`check`, `fmt`, `split`, `pack`, `eval`, `apply`, `export-designspace`, `compile`, `verify`, `capture-baseline`, `schema`).
- [`crates/lilufo-babelfont/`](crates/lilufo-babelfont): Standalone `#![forbid(unsafe_code)]` Rust bridge (`lilufo-fontc`) compiling `.lilufo` directly through `babelfont::Font` -> `BabelfontIrSource` -> `fontc 2.0.1` in memory (zero temp UFOs).
- [`examples/`](examples): Validated demonstration fonts for HOI, dormant Google Fonts catalog maintenance, specimen-to-OpenType revival, and [`examples/gftools-builder-pilot/`](examples/gftools-builder-pilot).
- [`research/ARCHITECTURE.md`](research/ARCHITECTURE.md): Deep architectural research, format audits, Google Fonts migration gates, Gemini/Antigravity mechanics, and pre-implementation findings.
- [`DECISIONS.md`](DECISIONS.md): Architectural decision log (D1–D13).

## License

Code and examples in this repository are licensed under [Apache-2.0](LICENSE); specification text is licensed under CC BY 4.0 / OWFa 1.0 for unrestricted industry implementation.
