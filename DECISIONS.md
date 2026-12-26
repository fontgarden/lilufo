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

## D12. Independent Adversarial Review Hardening & Profile Boundaries (Accepted 2026-12-20)

Following an independent adversarial engineering review of commit `773cbfd`, all critical (`C1`–`C6`), high (`H1`–`H8`), medium (`M1`–`M4`), and positioning (`L1`) findings were resolved and codified into `v0.1.0-draft.4`:

- **Critical correctness & catalog-safety fixes (`C1`–`C6`):**
  - **C1 (Per-master kerning zero & exception fidelity):** DesignSpace/UFO import resolves the exact UFO 3 4-level fallback `(g1, g2) -> (g1, @G2) -> (@G1, g2) -> (@G1, @G2) -> 0` per master so unkerned masters never inherit another master's kerning; `evaluate_kerning` preserves explicit `0` overrides for glyph-glyph, glyph-class, and class-glyph exceptions so underlying class kerning never leaks through.
  - **C2 (Production baseline lock completeness):** `proofs/production-baseline.json` and `lilufo verify` now verify `head.unitsPerEm` (`upm`), `fvar` axis count/order/ranges/`flags`, semantic `GDEF` glyph classes (`gdef_classes`), canonical `STAT` digests (`stat_digest`), expanded `name` IDs (`1, 2, 4, 6, 7, 13, 14, 16, 17`), shaping `script`/`direction`/`language`/`cluster`, strict OpenType feature spec parsing, and an independent `--bbox-tolerance` alongside strict `0`-unit advance and shaping locks.
  - **C3 (Exact OpenType `VariationModel`):** `compute_master_supports` implements the exact `fontTools.varLib.models.VariationModel` master sort order, per-axis range initialization, and largest-ratio multi-axis box splitting, reproducing diagonal multi-axis masters identically.
  - **C4 (`avar2_polynomial` arc sweep dispatch & fail-closed guard):** Compiler dispatch measures actual per-target, per-slice circular-arc sweeps across all orthogonal slices, routing any inferred or explicit sweep $> 90^\circ$ to adaptive `sampled_gvar` and failing closed if an unsupported arc reaches polynomial evaluation.
  - **C5 (Sparse `support` boundary clamping):** UFO/DesignSpace lowering emits explicit boundary anchor locations (and interior on-axis projections) for sparse `support` tents so `VariationModel` clips sparse deltas at exact authored `[min, peak, max]` edges.
  - **C6 (Fail-closed migration & structured loss ledger):** `tools/import_designspace.py` emits a structured loss report (`--loss-report`, fail-closed on build-affecting incompatibilities unless `--allow-lossy`), preserves `license.text`, `license.url`, and `names.trademark`, marks unidentified licenses `spdx: "UNSPECIFIED"` instead of guessing `OFL-1.1`, parses raw XML `<axis hidden="...">` attributes (fixing DS 4.1 `hidden="0"`), and honors per-source `layerName`.
- **High-severity evaluation, lowering, validation, and atomicity fixes (`H1`–`H8`):**
  - **H1 (Single-pass simultaneous `avar2`):** `axes.avar2` evaluates all rules simultaneously from the common raw input, sums deltas before clamping once, and executes exactly once (variants, trajectory boundaries, and post-coupling DesignSpace master export evaluate directly at effective coordinates without re-entering `avar2`).
  - **H2 (`avar2_polynomial` span keying & `proportional_chord` routing):** Routes `proportional_chord` trajectories to adaptive `sampled_gvar`, keys hidden companion spans by `(axis, a0, a1, timing)` so differing timings never collide, and allocates unique non-wrapping hidden axis tags.
  - **H3 (Multi-axis `hoi_pass_through`):** Uses interpolating `VariationModel` orthogonal-slice weights (partitioning cleanly to `1.0` across same-side slices), covers contours, width, and anchors, and exports smooth intermediate peaks across all active axes and slices.
  - **H4 (Post-`avar1` join differentiation & `sampled_gvar` breakpoints):** `join_lower`/`join_upper` differentiate with respect to post-`avar1` normalized coordinates (preserving exact $C^1$/$G^1$ joins under nonlinear `axis.map`); `sampled_gvar` defaults `hoi_max_error_units = 0.25`, caps adaptive segments at 64, and inserts interior `axis.map` user-space breakpoints.
  - **H5 (`VARC` skew matrix & decomposed interpolation):** Fixes spec §8.3 skew matrix to $K(k_x, k_y) = \begin{pmatrix}1 & \tan k_x \\ \tan k_y & 1\end{pmatrix}$ matching Rust and `fontTools.misc.transform.DecomposedTransform`; interpolates decomposed `VARC` parameters directly (avoiding $180^\circ$ matrix collapse) while interpolating legacy `affine` overrides entry-wise.
  - **H6 (Strict contour grammar & reserved node IDs):** Reserves `"Z"`, `"ZC"`, and `"ZQ"` as forbidden node IDs across schema, validator, and evaluator; requires `M` only at index 0, `Z`/`ZC`/`ZQ` only at the final index of non-open `M` contours, standalone `Q_RING`, and exact sample row key sets matching `origin`.
  - **H7 (DesignSpace 5 lowering parity):** Lowers `variants` to OpenType `rvrn` (`<rules processing="first">`), collects variant-only and metric-only sample locations, interpolates `metric_samples` via `VariationModel`, and emits DesignSpace 5 `STAT` `<labels>`.
  - **H8 (Atomic `apply_ops` & stale file pruning):** `apply_ops` stages all `EditBatch` operations (including `set_component` and `set_trajectory`) on clones before committing so mid-batch failures leave the document untouched; `save_dir` prunes stale managed `.json` files in `glyphs/`, `kerning/`, and `proposals/`.
- **Modularization, hygiene, and positioning (`M1`–`M4`, `L1`):**
  - **M1 (Shard routing & duplicate-key rejection):** Unlisted encoded scalars with `script == "latn"` route deterministically to `latn-ext.json`; duplicate glyph keys across shards fail load immediately in Directory and Stream profiles.
  - **M2 (Core & Profile Architecture + lossless exact floats):** Modularizes `spec/v0.1.md` §1 into four explicit layers (**Source Core**, **Variation & HOI Profile**, **Catalog Assurance Profile**, and **Optional Authoring Profiles**), and preserves lossless exact IEEE-754 floats inside opaque `extensions`, `migrated_vendor_data`, and component transforms (`affine`, `scale`, `skew`) during canonical formatting.
  - **M3 (OpenType-accurate RTL kerning):** Lowers RTL kerning tables to script-scoped `kern` lookups (`script arab; language dflt;`, `lookupflag IgnoreMarks;`) instead of `lookupflag RightToLeft` (which only affects cursive attachment in GPOS).
  - **M4 (Subpath sanitization & case-safe proposal filenames):** Rejects absolute or `..` traversal paths in `features/includes/` and `features/generated/` and uses hash-disambiguated case-insensitive-safe filenames in `proposals/`.
  - **L1 (Durable positioning & license reconciliation):** Leads with **`lilufo`** as an open, experimental standalone font source format for nonlinear variation (HOI) and reproducible catalog maintenance—explicitly separate from UFO 3, keeping the full name cleanly documented underneath—and reconciles licensing clearly (`Apache-2.0` for code/examples; `CC BY 4.0 / OWFa 1.0` for specification text).

## D13. Ecosystem Interoperability, Complex-Script Compilation Fidelity, `VARC` Default, and 2-Axis `avar2` Basis Roadmap (Accepted 2026-12-20)

Following end-to-end Google Fonts `gftools-builder 0.10.8` + `fontspector 1.9.3` + `hb-subset 15.1.0` testing on Inter Roman and `04-neogrotesk-a`, and a 7-family complex-script stress pilot across Arabic, Hebrew, Persian Nastaliq, and Devanagari (`Noto Naskh Arabic`, `Noto Sans Arabic`, `Noto Sans Devanagari`, `Aref Ruqaa`, `Golshan`, `Rubik`, `Poppins Devanagari`), four strategic and technical decisions were adopted:

1. **Interoperating with `babelfont-rs`, `fontc 2.0`, `fontspector`, and `diffenator3` as ecosystem allies:**
   - `lilufo` is positioned as a peer source format and verification layer inside the Google Fonts Rust stack rather than a competitor to `babelfont-rs`, `fontc 2.0` (which adds `.fontra`, `VARC`, and `avar2` support), `fontspector`, or `diffenator3`.
   - `lilufo`'s `v0.2` bridge targets `lilufo <-> babelfont::Font` and `fontir` directly in Rust (eliminating temporary UFO export and Python `fontmake` for `avar2` lowering), while `lilufo` contributes four capabilities complementary to `.babelfont` and `.fontra`: topology-once node IDs, multi-axis zero-endpoint HOI trajectories, deterministic semantic block sharding, and checked-in dormant reflow lockfiles (`proofs/production-baseline.json` + `lilufo verify`, complementing PR-time `diffenator3` visual diffs and `fontspector` QA).
2. **Defaulting `compile_policy.varc_mode` to `"flatten"`:**
   - Although OpenType `VARC` is supported by `fontc 2.0`, HarfBuzz, and FreeType, Apple's CoreText/Safari ships proprietary `HVF` (`hvgl`) instead of OpenType `VARC`, and Windows DirectWrite does not yet render `VARC`.
   - Consequently, `compile_policy.varc_mode` defaults to `"flatten"` for universal web, OS, and PDF safety, while preserving `"native"` as an explicit opt-in for `VARC`-capable toolchains and future cross-platform rollout.
3. **Promoting build-affecting `ufo2ft` filters, `feature_writers`, and full `openTypeOS2Selection` bits to first-class compiling fields:**
   - The 7-family complex-script pilot proved that quarantining `com.github.googlei18n.ufo2ft.filters` (`propagateAnchors`, `eraseOpenCorners`, `flattenComponents`) and `com.github.googlei18n.ufo2ft.featureWriters` in non-compiling `migrated_vendor_data` causes silent `GDEF` misclassification (turning 24 Arabic, Persian, and Cyrillic glyphs in `Rubik` into zero-advance marks) and un-erased open corners (`jh_r-deva` bowtie in `Noto Sans Devanagari`, 24-unit guillemet bbox error in `Aref Ruqaa`, `MUSLIM_DATE` outline diff in `Golshan`).
   - Similarly, preserving only bit 7 (`USE_TYPO_METRICS`) of `openTypeOS2Selection` silently strips bit 8 (`WWS = 256`, failing `OS/2.fsSelection` `448 -> 192` on `Noto Sans Arabic` and `Noto Sans Devanagari`) and bit 9 (`OBLIQUE = 512`).
   - `compile_policy.ufo2ft_filters`, `compile_policy.feature_writers`, and full `OS/2.fsSelection` bit preservation (`style.json` `os2_selection`, matching UFO 3 `openTypeOS2Selection`) are therefore promoted to first-class compiling fields alongside sparse `<source layer="...">` export, DesignSpace `<rules>` (`rvrn`), `axes.instances[].family_name`, bidi-safe RTL kerning, and expanded complex-script shard routing.
4. **2-Axis Bernstein & trigonometric `avar2` basis (`v0.2` roadmap) and hidden-axis static instancing awareness:**
   - `v0.1` `avar2_polynomial` uses 3 hidden monomial axes $(s, s^2, s^3)$ per span and routes default-crossing spans ($a_0 < \text{default} < a_1$) and $> 90^\circ$ circular arcs to adaptive `sampled_gvar`.
   - In `v0.2`, replacing the 3-axis monomial basis with the **2-axis zero-endpoint cubic Bernstein basis** $B_1(s) = 3s(1 - s)^2,\; B_2(s) = 3s^2(1 - s)$ reduces hidden companion axes from `3 -> 2` per cubic span (`-33%` hidden `fvar` axes and `gvar` masters) and unlocks quadratic/degree-2 and default-crossing spans natively because both basis functions vanish at $s \in \{0, 1\}$.
   - Extending the same 2-axis architecture to a **trigonometric basis** $(\cos\theta - 1,\; \sin\theta)$ enables exact 2-master $360^\circ$ circular-arc trajectories inside `avar` v2 without `sampled_gvar` fallback.
   - Finally, empirical `hb-subset 15.1.0` / `fontTools 4.68.0` testing showed that pinning only visible axes (`wght=650,opsz=14`) on an `avar2_polynomial` font leaves hidden `H*` axes alive and raw `glyf` un-HOI'd (`xMax = 565` vs `526`, 39u error), whereas explicitly dropping hidden axes (`flags & 0x0001`, e.g., `H*=drop`) evaluates `avar` v2 to an exact static outline (`1,464 B`, `0u` error)—confirming that `dual` (`sampled_gvar` + `avar2_polynomial`) remains the safe default until static instancers drop hidden axes automatically.

## D14. Live Variable Strokes, Deterministic Stroke Expansion, and `per_glyph` Sharding (Accepted 2026-12-26)

To support non-destructive monoline/calligraphic type design and variable UI icon fonts natively inside `lilufo` without baking centerlines on disk:

1. **First-class live variable strokes (`StyleInfo.default_stroke`, `StyleInfo.stroke_samples`, `Contour.stroke`, `Sample.strokes`):**
   - Contours (both open centerlines and closed paths) can carry a declarative `StrokeSpec` supporting circular monoline and rotated elliptical/calligraphic nibs (`width`, `height`, `angle`), asymmetric inside/center/outside offset `position` (`-1.0..=1.0`), independent `start_cap`/`end_cap` (`butt`, `round`, `square`), `join` (`round`, `miter`, `bevel`) with `miter_limit`, `remove_overlap`, and `inherit: true` to inherit style-wide defaults.
   - Style defaults vary across axes (`wght`, `opsz`, ...) via `style.stroke_samples`, and individual contours can override stroke geometry per variation location via `sample.strokes[contour_id]`, evaluated with the exact `VariationModel` pipeline.
2. **Deterministic safe-Rust stroke expansion in `lilufo::stroke` and split editor vs. compilation lowering:**
   - `crates/lilufo/src/stroke.rs` implements pure safe-Rust (`#![forbid(unsafe_code)]`) font-grade stroke expansion over `kurbo` and `linesweeper` (`FillRule::NonZero`, `BinaryOp::Union`), resolving canonical outer (`ccw`) / counter (`cw`) nesting and converting expanded paths back into causal zero-duplication `Contour` + `ContourRows`.
   - Compilation lowering (`export_designspace` / `export_designspace_with_mode` with `bake_hoi == true` and `lilufo-babelfont`) expands stroked contours into closed filled outlines (checking cross-master topology compatibility for variable builds with deterministic fallback), so `fontc` compiles stroked `.lilufo` sources directly into valid OpenType `glyf`/`CFF2` binaries.
   - Interactive master-only lowering (`export_designspace_masters_only`, `bake_hoi == false`) preserves unexpanded stroked open/closed contours untouched so font editors round-trip live centerlines non-destructively.
3. **`sharding: "per_glyph"` policy:**
   - Small icon fonts and component libraries can set `"sharding": "per_glyph"` in `font.json` to emit one deterministic lowercase shard file per glyph (`glyphs/<sanitized-name>.json`), yielding minimal single-file Git diffs per icon without case-mangling on macOS/Windows filesystems.
