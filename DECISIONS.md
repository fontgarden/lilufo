# Architectural Decisions

Accepted architectural decisions for the `v0.1` specification are recorded below.
A decision may be superseded only by an explicit new entry that cites the reason and evidence.

## D1. Standalone vendor-neutral format with lossless converters (2026-10-19, reaffirmed 2026-12-17)

`lilufo` is an independent, openly specified font source format, not an extension of UFO 3 and not owned by any single editor.
The reference library (`Apache-2.0`, `#![forbid(unsafe_code)]` Rust with Python, Wasm, and CLI bindings) must provide:
- Direct lowering to Google Fonts' `fontc` intermediate representation (`fontir`),
- Lossless import/export with UFO 3 + DesignSpace 5 (emitting an explicit loss report when advanced `avar2`, `VARC`, or HOI constructs are baked for UFO), and
- High-fidelity migration from `.glyphs` (v2/v3), `.glyphspackage`, `.fontra`, and binary `.ttf`/`.otf` fonts.

## D2. Semantic Block Sharding + Single-File Quickstart + Stream/Parquet isomorphism (2026-12-17)

*Supersedes the October 2026 1-file-per-glyph working assumption.*

Testing 3,000 to 65,535 glyphs proved that 1 file per glyph still triggers GitHub >1,000-file truncation, 800-file PR bombs, case-insensitive OS filename mangling (`A_.glif`, `A^G.json`), and tens of thousands of filesystem/HTTP calls.
Instead, one logical data model maps losslessly across three physical profiles:
1. **Git Directory Profile (`Family.lilufo/`):** Isolates top-level concerns (`font.json`, `axes.json`, `design.json`, `features/`, `kerning/`) and partitions glyphs deterministically into ~50–200-glyph Script/Unicode block shards (`glyphs/latn-ascii.json`, `glyphs/hrkt-hiragana.json`, etc., yielding ~12–36 files for typical families and ~220 files for 65,535-glyph CJK) with zero filename case-escaping.
   Live editors and Git merge drivers diff and merge shards **by glyph key and `sha256`**, allowing a live GUI editor holding unsaved edits on glyph `a` and a headless CLI agent editing glyph `b` on disk to share a shard without conflict.
2. **Single-File Quickstart Profile (`Family.lilufo.json`):** Embeds the exact directory map in a single JSON file for zero-ceremony AI/web bootstrapping, losslessly splittable via `split`.
3. **Stream & Corpus Analytics Profiles (`Family.lilufo.jsonl` / `.lilufoz` and Apache Parquet / Arrow tables):** Single-request Wasm streaming and 10+ GB/s columnar querying/training across 100,000+ font repositories.

## D3. Whole-family workspace packaging (2026-12-17)

Coordinated styles of a typeface family (such as Upright and Italic) live together inside one unified `.lilufo/` root (`styles/upright/` and `styles/italic/`), sharing authoritative family metadata, `STAT` axis values, `design.json` physical tokens, feature recipes, and proofs while retaining independent glyph topologies per style.
Single-style families without a separate Italic topology may place `style.json`, `glyphs/`, and `kerning/` directly at the package root.

## D4. Strict canonical JSON serialization (2026-12-17)

*Resolves the October 2026 serialization candidate evaluation (XML vs. custom text DSL vs. strict JSON).*

Every structured file in the package uses standard UTF-8 JSON under a normative canonical formatting profile:
- `\n` (LF) newlines on all operating systems,
- Fixed schema property order (metadata and metrics precede contour arrays for fast windowed reads),
- Exact integers for whole font units (`560`, never `560.0`), at most 4 decimal places for fractional coordinates (`0.0001` unit resolution, stripping trailing zeros and normalizing `-0` to `0`),
- Pretty-printed 2-space block structure with **one single self-contained line** per contour segment, sample coordinate row, anchor, component, and kerning pair.
Two compliant tools saving the same logical font must emit identical SHA-256 bytes.

## D5. Post-master variation field + topology-once compatibility by construction (2026-12-17)

*Unifies October's topology/geometry split with post-master sparse variation fields.*

"Masters" are treated as optional UI bookmarks (`@regular`, `@bold` in `axes.json`), not the underlying data model.
Within each glyph:
- `origin` declares the base coordinate geometry **and** the authoritative contour topology once: causal prefix segments (`M`, `L`, `Q`, `C`, `H`, `Z`, `Q_RING` with zero start/end coordinate duplication), stable contour IDs, stable node IDs, winding (`ccw` outer, `cw` counters in Canonical Normal Form), and tangent/smoothness constraints.
- Compatible full `samples` at other designspace coordinates **do not re-declare operators, winding, or smoothness**; they provide only coordinate tuples keyed by `origin`'s node IDs.
- Regional optical corrections may be stored as node-ID sparse `deltas` with an explicit `support` tent (`MultiItemVariationStore` / `gvar` region), avoiding stale duplicate brace-layer outlines.
- Genuine topological switches (such as double-bar vs. single-bar `dollar`) live in `variants` with condition boxes (`GSUB` `FeatureVariations` / `VARC`).

## D6. First-class Higher-Order Interpolation (HOI) with dual OpenType compilation (2026-12-17)

Curved and rotating trajectories (`cubic_bezier`, `quadratic_bezier`, `relative_chord` for lossless Glyphs 4 `nodeAttr.hoi` interchange, `circular_arc`, and `hoi_pass_through` target shapes) are authored cleanly on the real user axis, addressed by stable node/anchor/component IDs, and evaluated via zero-endpoint nonlinear deviations $(\Delta C_1, \Delta C_2)$ so multi-axis spaces (`wght` x `wdth`) never overwrite orthogonal axis deltas.
Compilers deterministically support both **exact `avar` v2 polynomial linked-axis lowering** (for modern web `.woff2`, CoreText, FreeType, HarfBuzz, and `hb-subset`) and **analytical error-bounded ($\varepsilon \le \frac{M}{8n^2}$) `sampled_gvar` lowering** (for native Windows DirectWrite and legacy PDF compatibility), using single-pass multi-sample `kurbo::cubics_to_quadratic_splines` topology locking for TrueType `glyf`.

## D7. Dormant catalog durability and zero-reflow baseline locks (2026-12-17)

To support 15+ year maintenance of unmaintained production fonts (such as the dormant majority of Google Fonts):
- No compilation behavior relies on unversioned compiler guesswork: locked vertical reflow metrics (`typo`, `win`, `hhea`, `use_typo_metrics`), `STAT` Formats 1–4, `features/generated/*.fea` from `features/recipes.json`, and lowered `contours` beside `construction` are explicitly materialized in the repository.
- `proofs/production-baseline.json` records the served binary's line-height metrics, character map, instance advances, and HarfRust shaping digests so surgical hotfixes (such as adding a new currency code point) verify **0.00-unit drift** on existing characters.
- Unmapped legacy vendor fields survive in a quarantined non-compiling `migrated_vendor_data` record, and binary-only orphaned `.ttf` families decompile cleanly via `Q_RING` and `gvar` peaks.

## D8. AI harness, dyadic grid, asset pointer, and edit-protocol separation (2026-12-17)

- `design.json` encodes machine-verifiable physical tokens per script and pole, including optional two-tier dyadic grids (`structure_step` and `optical_step`) for self-labeling ML tokenization and grid QA.
- Binary assets (reference scans, `.ntf` neural weights) are referenced via content-addressed pointer objects (`{sha256, size, media_type, uri}`), and ephemeral caches stay in gitignored `.cache/`.
- Workflow `status` (`draft | needs_review | needs_revision | approved | locked`) is distinct from visual `mark_color`; automated agents may never overwrite `approved` or `locked` geometry directly and instead stage `base_sha256`-guarded `proposals` or apply flat `response_schema`-validated semantic `ops`.

## D9. Working name and expansion (Accepted 2026-12-19)

The format name is **`lilufo`** (`.lilufo` directory package, `.lilufo.json` single-file quickstart, `.lilufo.jsonl` / `.lilufoz` streaming bundle), standing for **Language-Model & Interpolation-Optimized Little Unified Font Object**.

- **Plain deterministic core:** No language model or AI runtime is ever required to open, edit, validate, or compile a `.lilufo` font.
- **Model-paradigm durability:** Although the text serialization is explicitly optimized for today's causal language models and coding harnesses (causal prefix contours, zero-duplication `"Z"`, progressive layout, unique line anchors), the underlying logical invariants (Canonical Contour Normal Form, stable cross-sample node correspondence, 1:1 Apache Parquet / Arrow columnar tensors, SPDX license lineage, RLVR verifiers, and representation-independent `construction` / `neural` slots) are model-agnostic and remain directly usable if future non-LLM AI architectures replace autoregressive transformers.

## D10. Calibrated Specimen Evidence for High-Craft Image-to-OpenType Workflows (Accepted 2026-12-19)

To lift AI image-to-font workflows (from public-domain historical scans or Google image models such as Nano Banana / Imagen) from wobbly auto-traces to professional type-design quality, `lilufo` adds an optional first-class **`specimens.json`** file and per-glyph **`evidence`** array:

- Specimen sheets are referenced by content-addressed SHA-256 asset pointers with explicit provenance (`"public_domain_scan"` vs. `"generated_reference"`), keeping multi-megabyte rasters out of JSON diffs.
- Each specimen line records deskewed pixel-to-UPM calibration (`baseline_px`, `cap_height_px`, `x_height_px`, `px_per_upm`) and optional designspace coordinates (such as `{"opsz": 72}` vs. `{"opsz": 60}` printed on the same specimen page).
- Glyphs link to one or more observed pixel crops (`evidence`), enabling multi-instance consensus denoising, calibrated vector-over-specimen overlay verification (`IoU` + Hausdorff error + G2 continuity + `design.json` stem enforcement), and atomic `_part.*` serif/terminal extraction for extrapolating missing characters cleanly.

## D11. `v0.1` Spec & Production-Catalog Hardening (Accepted 2026-12-20)

Following a full pre-demo audit of `spec/v0.1.md` and real-world 3,017-glyph Google Fonts (`Inter Roman`) round-trip migration testing, six precision upgrades were adopted into `v0.1.0-draft.3`:

1. **Unambiguous closing operators (`"Z"`, `"ZC"`, `"ZQ"`):** Eliminates the 2-control cubic vs. 2-control quadratic ambiguity on `"Z"` in both JSON Schema (`oneOf`) and evaluators, while accepting legacy `["Z", ...]` on read.
2. **Normative OpenType `VARC` matrix order:** Locks decomposed component lowering strictly to $T(t_x+c_x, t_y+c_y) \cdot R(\theta) \cdot S(s_x, s_y) \cdot K(k_x, k_y) \cdot T(-c_x, -c_y)$ matching `fontTools.misc.transform.DecomposedTransform`, plus explicit TrueType `glyf_flags`.
3. **Full multi-axis & negative-side `avar2_polynomial` HOI:** Supports below-default HOI spans (`a1 <= default` via reversed hidden ramps keeping `default` at `H = 0`), orthogonal-slice cross-axis polynomial masters, `.in`/`.out` handle trajectories, `proportional_chord` handle scaling, metric/VARC HOI targets, `c1`/`g1` inter-span joins, and 2D `hoi_pass_through`.
4. **Pure glyph shards via `proposals/` directory separation:** Strips staged `proposals` out of `glyphs/<shard>.json` into `proposals/<glyph>--<id>.json` in Directory and Stream profiles so production glyph geometry stays diff-clean without sacrificing single-file isomorphism.
5. **Production Google Fonts catalog completeness:** Adds `style.hinting` (`gasp`, PostScript blues/stems), per-style `style.axes`, `glyph.variation_sequences` (`cmap` Format 14), `glyph.opentype_category` (`GDEF` / `public.openTypeCategories`, fixing false mark classification on component anchors), deterministic unencoded shaping + PUA sharding (`<script>-forms`, `<script>-ligas`, `<script>-alts`, `pua-u*`), self-contained `features/includes/` bundling, RTL/TTB `.fea` kerning lowering, and expanded `production-baseline.json` (`names`, `os2_flags`, `fvar_axes`, `glyph_bboxes`).
6. **Verified 3,017-glyph Inter Roman round-trip:** `Inter-Roman` (6 masters, 3,017 glyphs, 24 modular `.fea` includes) migrates from 21,557 UFO files (or 3,019 `.glyphspackage` files) to 52 self-contained `.lilufo` files, compiles via `fontc` in ~5s, and passes `lilufo verify` with **0 mismatches** across vertical metrics, `name`, `OS/2`, `fvar`, 2,852 `cmap` entries, 3,017 advances & bounding boxes, and multi-script HarfRust shaping.
