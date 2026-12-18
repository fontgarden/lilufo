# lilufo

**lilufo** is an open, editor-agnostic source format specification for OpenType variable fonts, long-term font catalog maintenance, and AI-assisted type engineering.
It is inspired by the open-standard philosophy of [Unified Font Object (UFO)](https://unifiedfontobject.org/) and is designed from the ground up for variable fields, Higher-Order Interpolation (HOI), Git collaboration, and reproducible compilation via [`fontc`](https://github.com/googlefonts/fontc).

> **Naming status:** `.lilufo` is the working package extension while the final acronym expansion or `*UFO` family name (see [`DECISIONS.md`](DECISIONS.md#open-decision-final-name-and-acronym)) is finalized ahead of tagging `v0.1`.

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
   Instead of requiring $2^d$ full masters, each glyph defines its contour topology, causal prefix segments (`M`, `L`, `Q`, `C`, `H`, `Z`, `Q_RING`), and stable node IDs **once** in `origin`.
   Compatible `samples` at named bookmarks (`@bold`) or arbitrary coordinates supply **only node-ID coordinate rows or sparse `deltas` with `support` tents**, making topological incompatibility a parse error rather than a late build failure.
3. **First-class Higher-Order Interpolation (HOI) with dual OpenType lowering:**
   Curved and rotating node/anchor/component trajectories stay clean on the real user axis, addressed by stable node IDs and decomposed via zero-endpoint nonlinear deviations so multi-axis spaces (`wght` x `wdth`) compose cleanly.
   Compilers lower the exact same source either to ultra-compact OpenType `avar` v2 polynomial axes (for web `.woff2` and modern engines) or to analytical error-bounded ($\varepsilon \le \frac{M}{8n^2}$) sparse `gvar` peaks (for native Windows DirectWrite and legacy PDF compatibility).
4. **Dormant catalog durability & Surgical Hotfix Mode:**
   Explicitly materialized vertical metrics, `STAT` tables, generated `.fea`, and lowered `contours` eliminate version-dependent compiler drift over 15+ years, while `proofs/production-baseline.json` locks existing line-height reflow and HarfRust shaping when patching unmaintained catalog fonts.
5. **AI-native & 2036 corpus ready:**
   Causal zero-duplication contours, two-tier dyadic drawing grids (`structure_step` + `optical_step`), declarative `construction` recipes, node-ID multimodal proof grounding, `base_sha256`-guarded `proposals`, and lossless 1:1 projection to streaming JSONL and Apache Parquet / Arrow tables.

## Format comparison

| Dimension | UFO 3 + DesignSpace 5 | `.glyphs` / `.glyphspackage` | `.fontra` | **lilufo (`v0.1` draft)** |
| :--- | :--- | :--- | :--- | :--- |
| **Governance & Spec** | Neutral public spec | Proprietary single-app (macOS) | Coupled to `fontra.py` | **Standalone spec + JSON Schemas** |
| **Reference License** | Permissive | Closed app + OSS `glyphsLib` | `GPL-3.0` Python server | **`Apache-2.0` Rust / Python / Wasm** |
| **File Granularity** | $M \times G$ files (3.6k–458k) | 1 monolith or $G$ files | $G$ files (600–65k) + CSVs | **12–36 block shards** (or 1-file quickstart) |
| **Variation Model** | Static masters + XML glue | Masters + brace/bracket layers | `VariableGlyph` layers | **Topology-once `origin` + sparse field/deltas** |
| **Higher-Order Interp.** | None (fake gemowespace UFOs) | Single-axis `nodeAttr.hoi` | None (only `avar2` maps) | **Multi-axis node-ID HOI -> `avar2` or `gvar`** |
| **Variable Components** | Private `lib.plist` extension | Proprietary Smart Components | Native decomposed `VARC` | **Native decomposed `VARC` + local axes** |
| **Dormant Font Safety** | Python bit-rot, no binary lock | Implicit compiler drift | Unversioned schema drift | **Materialized lowering + `production-baseline.json`** |
| **Editor-Free AI (`agy`)** | 25+ XML files + Python `venv` | Closed binary / plist syntax | `PackedPath` index fragility | **1-file quickstart, `construction`, `<80ms` CLI** |
| **Corpus / ML Scale** | Slow XML syscalls, random order | Slow `glyphsLib`, `build.py` | Parallel array desync | **Canonical Normal Form + 1:1 Parquet / Arrow** |

## Repository layout

- [`spec/v0.1.md`](spec/v0.1.md): Normative `v0.1` draft specification (package profiles, canonical JSON serialization, variation field, HOI math and lowering, `VARC`, `design.json`, dormant baseline locks, and agent edit protocol).
- [`spec/examples/minimal.lilufo.json`](spec/examples/minimal.lilufo.json): Self-contained Single-File Quickstart example demonstrating topology-once contours, sparse deltas, HOI trajectories, and revision-guarded proposals.
- [`research/ARCHITECTURE.md`](research/ARCHITECTURE.md): Deep architectural research, format audits, Google Fonts migration gates, Gemini/Antigravity mechanics, and pre-implementation findings.
- [`DECISIONS.md`](DECISIONS.md): Architectural decision log and open naming choice.

## License

Code and examples in this repository are licensed under [Apache-2.0](LICENSE) (specification text dual-licensable under CC BY 4.0 / OWFa 1.0 for unrestricted industry implementation).
