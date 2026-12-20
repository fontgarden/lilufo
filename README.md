# lilufo

**lilufo** (*Language-Model & Interpolation-Optimized Little Unified Font Object*) is an open, editor-agnostic source format specification, reference Rust crate, and CLI for OpenType variable fonts, long-term font catalog maintenance, and AI-assisted type engineering.
It is plain deterministic JSON (zero AI runtime required to edit, validate, or compile), inspired by the open-standard philosophy of [Unified Font Object (UFO)](https://unifiedfontobject.org/) and designed from the ground up for variable fields, Higher-Order Interpolation (HOI), specimen-grounded revival, Git collaboration, and reproducible compilation via [`fontc`](https://github.com/googlefonts/fontc).

## Why a new source format?

Existing font source formats were designed before variable fonts matured and before software agents collaborated with type designers in Git:

- **UFO 3 + DesignSpace 5** is vendor-neutral, but explodes multi-master families into 5,000 to 450,000 XML `.glif` files across separate master directories, lacks native variable components (`VARC`) and Higher-Order Interpolation (HOI), and pushes design intent (metrics formulas, smart poles, auto-features) into incompatible vendor `lib.plist` keys.
- **`.glyphs` and `.glyphspackage`** provide great multi-master ergonomics, but tie the open-source SIL Open Font License (OFL) ecosystem to a closed-source, macOS-only commercial application with undocumented compiler magic, monolithic 40+ MB NeXTSTEP plists (or thousands of case-escaped tiny files), and silent compiler drift on dormant sources.
- **`.fontra`** groups variations per glyph, but has no standalone versioned specification independent of Fontra's `GPL-3.0` Python backend, leaks WebSocket wire arrays (`PackedPath`) and CRLF semicolon CSVs onto disk, still creates thousands of per-glyph files, and lacks native HOI trajectories.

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
   Causal zero-duplication contours, two-tier dyadic drawing grids (`structure_step` + `optical_step`), declarative `construction` recipes, node-ID multimodal proof grounding, `base_sha256`-guarded `proposals`, and lossless 1:1 projection to streaming JSONL and Apache Parquet / Arrow tables.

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

## Format comparison

| Dimension | UFO 3 + DesignSpace 5 | `.glyphs` / `.glyphspackage` | `.fontra` | **lilufo (`v0.1`)** |
| :--- | :--- | :--- | :--- | :--- |
| **Governance & Spec** | Neutral public spec | Proprietary single-app (macOS) | Coupled to `fontra.py` | **Standalone spec + JSON Schemas** |
| **Reference License** | Permissive | Closed app + OSS `glyphsLib` | `GPL-3.0` Python server | **`Apache-2.0` safe Rust crate & CLI** |
| **File Granularity** | $M \times G$ files (3.6k–458k) | 1 monolith or $G$ files | $G$ files (600–65k) + CSVs | **12–36 block shards** (or 1-file quickstart) |
| **Variation Model** | Static masters + XML glue | Masters + brace/bracket layers | `VariableGlyph` layers | **Topology-once `origin` + sparse field/deltas** |
| **Higher-Order Interp.** | None (fake designspace UFOs) | Single-axis `nodeAttr.hoi` | None (only `avar2` maps) | **Multi-axis node-ID HOI -> `avar2` or `gvar`** |
| **Variable Components** | Private `lib.plist` extension | Proprietary Smart Components | Native decomposed `VARC` | **Native decomposed `VARC` + local axes** |
| **Specimen Revival** | Uncalibrated background image | Manual background image | None | **Deskewed `specimens.json` + multi-crop `evidence`** |
| **Dormant Font Safety** | Python bit-rot, no binary lock | Implicit compiler drift | Unversioned schema drift | **Materialized lowering + `production-baseline.json`** |
| **Editor-Free AI (`agy`)** | 25+ XML files + Python `venv` | Closed binary / plist syntax | `PackedPath` index fragility | **1-file quickstart, `construction`, `<80ms` CLI** |
| **Corpus / ML Scale** | Slow XML syscalls, random order | Slow `glyphsLib`, `build.py` | Parallel array desync | **Canonical Normal Form + 1:1 Parquet / Arrow** |

## Repository layout

- [`spec/v0.1.md`](spec/v0.1.md): Normative `v0.1` draft specification (package profiles, canonical JSON serialization, 7-stage variation pipeline, HOI math and dual lowering, `VARC`, `design.json`, dormant baseline locks, specimen calibration, conformance levels, and agent edit protocol).
- [`spec/schemas/`](spec/schemas): Machine-readable JSON Schemas (`lilufo-document.schema.json` and `lilufo-ops.schema.json`) generated directly from the Rust data model.
- [`conformance/`](conformance): Language-agnostic negative validation fixtures and golden numerical HOI evaluation vectors.
- [`MIGRATION.md`](MIGRATION.md): Google Fonts adoption path and real-world 3,017-glyph `Inter Roman`, 629-glyph `Blocksync` / `Blocksync-HOI`, and 2-axis `04-neogrotesk-a` (`sampled_gvar` vs. `avar` v2) benchmarks.
- [`spec/examples/minimal.lilufo.json`](spec/examples/minimal.lilufo.json): Self-contained Single-File Quickstart reference example.
- [`crates/lilufo/`](crates/lilufo): Safe Rust (`#![forbid(unsafe_code)]`) data model, schema-ordered canonical formatter + RFC 8785 JCS hasher, isomorphic I/O, validator, 7-stage HOI variation evaluator, dual `sampled_gvar` / `avar2_polynomial` exporter, Fontations (`skrifa` + `harfrust`) baseline verifier, and `base_sha256`-guarded semantic ops engine.
- [`crates/lilufo-cli/`](crates/lilufo-cli): `lilufo` command-line tool (`check`, `fmt`, `split`, `pack`, `eval`, `apply`, `export-designspace`, `compile`, `verify`, `capture-baseline`, `schema`).
- [`examples/`](examples): Validated demonstration fonts for HOI, dormant Google Fonts catalog maintenance, and specimen-to-OpenType revival.
- [`research/ARCHITECTURE.md`](research/ARCHITECTURE.md): Deep architectural research, format audits, Google Fonts migration gates, Gemini/Antigravity mechanics, and pre-implementation findings.
- [`DECISIONS.md`](DECISIONS.md): Architectural decision log (D1–D11).

## License

Code and examples in this repository are licensed under [Apache-2.0](LICENSE) (specification text dual-licensable under CC BY 4.0 / OWFa 1.0 for unrestricted industry implementation).
