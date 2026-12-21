# January 7, 2027 — Google Fonts Engineering Meeting Runbook (`lilufo`)

**Format:** 60-minute live terminal & code walkthrough — **zero slide deck**.
**Audience:** Google Fonts engineering, Fontations (`fontc` / `skrifa` / `harfrust`), `babelfont-rs`, and `gftools` / `fontspector` / `diffenator3` maintainers.
**Presenter:** Eli · **Spec Baseline:** `lilufo` `v0.1.0-draft.4` (`Apache-2.0` code / `CC BY 4.0` + `OWFa 1.0` spec).

---

## Core Thesis (30-Second Opening)

`lilufo` is an open, standalone, deterministic JSON font source format built to **complement — not replace — the Google Fonts Rust stack** (`fontc 2.0`, `babelfont-rs`, `fontspector`, `diffenator3`, and `gftools-builder`).
It requires **zero AI runtime** to author, validate, or compile, and targets three concrete production problems that remain unsolved across UFO 3, `.glyphspackage`, `.fontra`, and monolithic `.babelfont`:

1. **Zero-reflow dormant catalog maintenance:** Checked-in `proofs/production-baseline.json` reflow lockfiles (`lilufo verify` via Fontations `skrifa` + `harfrust`) paired with 1-file surgical hotfix diffs inside `gftools-builder`.
2. **First-class multi-axis nonlinear variation (HOI):** Topology-once node IDs + zero-endpoint HOI trajectories compiled deterministically to both compact `avar` v2 polynomials (`-36.8%` WOFF2) and universal `sampled_gvar` binaries.
3. **Human + tool + agent Git hygiene at catalog scale:** Deterministic ~12–52-file semantic block shards (eliminating 20,000-file UFO PR explosions, filename case-mangling, and late topological incompatibility errors).

---

## Pre-Meeting Staging Checklist ("Never Crash on Zoom")

Complete this checklist **at least 30 minutes before joining** so every live command executes in `< 6s` with deterministic hashes and offline safety:

### 1. Pin & Verify Tool Versions (Exact Proven Matrix)

```sh
# Ensure globally installed lilufo matches the current repo build (never run a stale ~/.cargo/bin/lilufo!)
cargo install --path /Users/eli/GH/repos/lilufo/crates/lilufo-cli --locked

lilufo --version          # current v0.1 build
fontc --version           # 2.0.1
fontspector --version     # 1.9.3
python3 -c "import gftools; print(gftools.__version__)"      # 0.10.8
hb-subset --version       # 15.1.0
python3 -c "import fontTools; print(fontTools.__version__)"  # 4.68.0
```

### 2. Pre-Stage Clean Demo Workspace (`/tmp/jan7-demo/`)

- [ ] Copy `examples/gftools-builder-pilot/` and the staged Inter Roman `.lilufo/` pilot repo (`Inter.lilufo/`, 52 files, clean `git status`) into `/tmp/jan7-demo/inter-pilot/`.
- [ ] Pre-commit a clean baseline branch `main` and a prepared `hotfix/u20c1` commit (touching **1/52 files**, `Inter.lilufo/glyphs/punct-symbols.json`, `+186 / -0` lines) so `git diff --stat main..hotfix/u20c1` works instantly without live typing errors.
- [ ] Pre-stage a one-line mutation script (`/tmp/jan7-demo/nudge_A.py`) that shifts `A` `@regular` advance width `1413 -> 1414` (`+1u`) and reverts cleanly via `git checkout --`.
- [ ] Export `SOURCE_DATE_EPOCH=1700000000` in every demo terminal pane so `fontc` and `gftools-builder` emit bit-for-bit identical SHA-256 binaries (`83b559e8d2048cb5ac3b21720fae03751cd6333a9cdf2928c6b446e7f6bc2d4a`).
- [ ] Pre-run `fontspector 1.9.3 --profile googlefonts --skip-network` once into `/tmp/jan7-demo/backups/` (and keep pre-compiled `neo-sampled.ttf`, `neo-avar2.ttf`, and `hb-subset` outputs alongside) so if Zoom video encoding steals CPU you can switch seamlessly to verified artifacts.
- [ ] Set terminal font to `16–18pt`, high-contrast theme, two panes: left = commands, right = `git diff` / JSON inspection.

---

## Minute-by-Minute 4-Act Live Flow (60 Minutes)

### Opening — Minutes 0–5: Framing & Ecosystem Fit

- **Goal:** Establish shared ground in the first 3 minutes so the room hears "collaborative partner to `fontc 2.0` / `babelfont-rs` / `fontspector` / `diffenator3`," not "yet another competing format."
- **Key talking points:**
  - Google Fonts already built an extraordinary Rust stack: `fontc 2.0` (now supporting `.fontra`, `VARC`, `avar2`), `babelfont-rs`, `fontspector`, `diffenator3`, and Fontations (`skrifa` + `harfrust`).
  - `lilufo` is built directly *on* Fontations (`skrifa`, `harfrust`, `kurbo`, `#![forbid(unsafe_code)]`, `Apache-2.0`) and lowers directly into `gftools-builder` + `fontc` today.
  - Show [`README.md`](../README.md) format comparison table briefly: highlight what `lilufo` contributes alongside `.babelfont` (topology-once node IDs, multi-axis zero-endpoint HOI, deterministic block sharding, checked-in dormant reflow lockfiles).

---

### Act 1 — Minutes 5–20: Dormant Catalog Surgical Hotfix Inside `gftools-builder`

**Story:** A dormant 3,017-glyph, 6-master variable font (`Inter Roman`, `upm=2048`) needs Unicode 17.0's Saudi Riyal Sign (`U+20C1`) without risking 1 unit of reflow anywhere on the web.

1. **Inspect the package & Git diff (Minutes 5–8):**
   ```sh
   find sources/Inter.lilufo -type f | wc -l          # 52 files (vs 21,557 UFO / 3,019 .glyphspackage)
   git diff --stat main..hotfix/u20c1                 # 1 file changed, 186 insertions(+), 0 deletions(-)
   git diff main..hotfix/u20c1 -- sources/Inter.lilufo/glyphs/punct-symbols.json | head -n 45
   ```
   - Point out: all 6 masters (`@thin`, `@display_thin`, `@regular`, `@display`, `@black`, `@display_black`) live in **one** readable hunk of `glyphs/punct-symbols.json`, with contour topology declared **once** in `origin` and only coordinate rows in `samples`.
   - Call out baseline parity before the hotfix: `Inter-orig.ttf` (UFO -> `fontc`, `828,576 B`) vs `Inter-v2.ttf` (`.lilufo` -> `fontc`, `828,440 B`) have **16 / 19 OpenType tables 100% bit-for-bit identical** (`glyf`, `gvar`, `hmtx`, `HVAR`, `cmap`, `GSUB`, `fvar`, `avar`, `STAT`, `OS/2`, `name`, `post`, `hhea`, `maxp`, `loca`, `MVAR`).

2. **Run the 4-step `gftools-builder 0.10.8` Ninja recipe live (Minutes 8–13):**
   Show [`examples/gftools-builder-pilot/sources/config.yaml`](../examples/gftools-builder-pilot/sources/config.yaml) and run:
   ```sh
   export SOURCE_DATE_EPOCH=1700000000
   gftools-builder sources/config.yaml
   ```
   - Walk through the 4 Ninja steps:
     1. `lilufo export-designspace Inter.lilufo --out build/ds`
     2. `fontc build/ds/Inter.designspace --output-file ../fonts/variable/Inter[opsz,wght].ttf --build-dir build/fontc`
     3. `postprocess: exec` -> `lilufo verify ../fonts/variable/Inter[opsz,wght].ttf --baseline ../proofs/production-baseline.json --tolerance 0 --allow-added-codepoints U+20C1`
     4. `compress` -> `fonttools ttLib.woff2 compress` (`333,556 B` via `gftools-builder`, `333,264 B` direct vs `333,840 B` `Inter-orig.woff2`; Ninja dependency-gated behind `verify` so `.woff2` is **never emitted** if verification fails).
   - Confirm bit-for-bit reproducibility:
     ```sh
     shasum -a 256 'fonts/variable/Inter[opsz,wght].ttf'
     # 83b559e8d2048cb5ac3b21720fae03751cd6333a9cdf2928c6b446e7f6bc2d4a (828,796 B)
     # Matches direct `lilufo compile` across 19/19 OpenType tables!
     ```

3. **Run both fail-closed negative controls live (Minutes 13–17):**
   ```sh
   # Negative control A: drop --allow-added-codepoints -> exit 1
   lilufo verify 'fonts/variable/Inter[opsz,wght].ttf' --baseline proofs/production-baseline.json --tolerance 0
   # FAIL (mismatches=1): [cmap_unexpected_addition] U+20C1: expected <absent>, got uni20C1

   # Negative control B: +1u width drift on 'A' (1413 -> 1414) -> clean build/ds & rebuild -> exit 1
   python3 /tmp/jan7-demo/nudge_A.py && rm -rf sources/build/ds && gftools-builder sources/config.yaml
   # FAIL (mismatches=4): [advance_drift] @default:A: expected 1413, got 1414 + 3 [shaping_drift]
   git checkout -- sources/Inter.lilufo && rm -rf sources/build/ds
   ```

4. **Show `fontspector 1.9.3 --profile googlefonts` parity (Minutes 17–20):**
   - `Inter-orig.ttf`, `Inter-v2.ttf`, and `Inter-hotfixed.ttf` produce **0 status diffs and 0 FAIL/WARN/FATAL message diffs across all 207 checks** (`106 PASS · 22 WARN · 14 FAIL · 0 FATAL · 4 INFO · 61 SKIP`), with **0 `uni20C1` findings** (including `contour_count`).
   - Mention the `gftools-fix-font` finding transparently: adding `operation: fix` before `postprocess: exec` cuts subresult FAILs from `48 -> 29` while keeping 0 metric/cmap/advance/shaping/bbox diffs against a `gftools-fix-font`-processed baseline.

---

### Act 2 — Minutes 20–35: Multi-Axis Nonlinear Variation (HOI), WOFF2 & `hb-subset`

**Story:** Solving nonlinear glyph transitions (like Neo-Grotesk `a`'s curved tail flattening into a foot + preventing early counter collapse across `wght` × `opsz`, or rigid rotation without midpoint shrinkage) without exploding into 150 intermediate UFO masters.

1. **Inspect `04-neogrotesk-a.lilufo` and evaluate live (Minutes 20–24):**
   ```sh
   lilufo check examples/04-neogrotesk-a.lilufo
   lilufo eval examples/04-neogrotesk-a.lilufo --glyph a --at wght=650,opsz=14
   lilufo eval examples/01-hoi-kinetic.lilufo.json --glyph plus --at ROT1=45
   ```
   - Show the zero-endpoint multi-axis equation in [`spec/v0.1.md` §9.2](../spec/v0.1.md#92-normative-multi-axis-evaluation-equation): deviations vanish identically at $s \in \{0, 1\}$, so orthogonal axes (`opsz` / `wdth`) never get clobbered.

2. **Compile dual OpenType binaries & inspect real WOFF2 / `hb-subset 15.1.0` numbers (Minutes 24–31):**
   ```sh
   lilufo compile examples/04-neogrotesk-a.lilufo -o /tmp/jan7-demo/neo.ttf --hoi-mode dual
   ```
   Walk through the verified delivery matrix (`sampled_gvar` via `fontc` vs `avar2_polynomial` via `fontmake`):
   - **Full binary TTF:** `8,532 B` (`34` masters) vs `5,496 B` (`18` masters, 6 hidden `avar` v2 axes) = **`-35.6%`** (cross-backend `81×27` grid max bbox diff `< 0.94u`).
   - **WOFF2:** `4,252 B` vs `2,688 B` = **`-36.8%`**.
   - **Variable glyph subset (`U+0061` `'a'`, `hb-subset 15.1.0`):** `6,504 B` vs `4,664 B` (**`-28.3%`**, `0.62u` agreement).
   - **Partial pin (`opsz=14`, `wght` variable):** `4,364 B` vs `3,496 B` (**`-19.9%`**, `0.62u` agreement, HOI intact).

3. **Live engineering surprise — the `hb-subset 15.1.0` / `fontTools` hidden-axis static instancing trap (Minutes 31–35):**
   Show this directly in the terminal — Google Fonts CDN engineers will immediately care:
   ```sh
   # Trap: pinning ONLY visible axes leaves 6 hidden H* axes alive AND raw glyf 39u off (xMax 565 vs 526)!
   hb-subset /tmp/jan7-demo/neo-avar2.ttf --unicodes=U+0061 --variations="wght=650,opsz=14" --output-file=/tmp/jan7-demo/trap.ttf

   # Fix: explicitly dropping hidden fvar axes (flags & 0x0001) evaluates avar2 -> exact static glyf (1,500 B, xMax 526, 0u error)!
   hb-subset /tmp/jan7-demo/neo-avar2.ttf --unicodes=U+0061 --variations="wght=650,opsz=14,H001=drop,H002=drop,H003=drop,H011=drop,H012=drop,H013=drop" --output-file=/tmp/jan7-demo/fixed.ttf
   ```
   - **Takeaway:** This empirical finding directly validates `lilufo`'s `dual` compile mode (`avar2_polynomial` for variable web serving / hidden-axis-aware instancers; `sampled_gvar` for legacy DirectWrite, PDF, and naive static instancers).
   - Briefly mention the `v0.2` **2-axis Bernstein (`B1, B2`) & trigonometric (`cos θ - 1, sin θ`) `avar2` basis** upgrade: cuts hidden companion axes from `3 -> 2` per cubic span, unlocks default-crossing spans, and enables exact 2-master $360^\circ$ arcs inside `avar` v2.

---

### Act 3 — Minutes 35–47: Complex-Script Stress Test & Radical Honesty

**Story:** "Don't trust a Latin-only demo. We ran `lilufo` across 7 real Arabic, Hebrew, Persian Nastaliq, and Devanagari families — here is what passed bit-for-bit, and here is every single bug it exposed."

1. **Show the verified 6/6 complex-script wins (Minutes 35–39):**
   - **Noto Naskh Arabic** (`1,422` glyphs, 2 masters): `2,941 -> 17` files; **`tolerance 0` PASS (`0` mismatches)**, byte-identical on every OpenType table except `head`.
   - **Noto Sans Arabic** (`1,418` glyphs, 8 masters, `wght`×`wdth`): **`tolerance 0` PASS (`0` mismatches)**, **`18 / 19` OpenType tables byte-identical** (`diff=['head']`, `0 B` diff), `84 / 84` variable `uharfbuzz` runs exact.
   - **Noto Sans Devanagari** (`854` glyphs, 6 masters, `wght`×`wdth`, 171 GSUB + 28 GPOS lookups): **`tolerance 0` PASS (`0` mismatches)**, **`16 / 18` tables byte-identical** (`glyf`/`gvar`/`GSUB`/`GPOS`/`GDEF` exact, `0 B` diff), `84 / 84` variable `uharfbuzz` runs exact (**`168 / 168`** combined with Noto Sans Arabic).
   - **Aref Ruqaa** (`GPOS curs` LookupType 3, 325 glyphs): **`tolerance 0` PASS (`0` mismatches, `0 B` diff)**, **`8 / 8` cursive cascades exact** up to `1,472u`. **Golshan** (Persian Nastaliq): **`tolerance 0` PASS (`0` mismatches)**, **`4 / 4` exact**.
   - **Rubik** (Arabic + Hebrew + Cyrillic + Latin, sparse `{160}` layer, `<rules>` `rvrn`, `propagateAnchors`, 1,178 glyphs): **`tolerance 0` PASS (`0` mismatches across 885 `cmap` & 4,712 advances)**, **`16 / 19` tables byte-identical** (`GDEF`/`GSUB` incl. `rvrn`/`glyf`/`gvar`/`HVAR` exact), `+88 B` delta (down from `+104 KB` before our pilot fixes).

2. **Show what the pilot caught and how we fixed it (Minutes 39–45):**
   Walk straight through the real bugs Rubik & Poppins Devanagari caught before our fixes (radical honesty earns immediate trust):
   - **`ufo2ft` filters (`propagateAnchors`, `eraseOpenCorners`)**: Quarantining them in non-compiling `migrated_vendor_data` initially misclassified 24 glyphs in Rubik's `GDEF` and left un-erased open corners in Devanagari/Ruqaa/Golshan -> promoted `compile_policy.ufo2ft_filters` and `compile_policy.feature_writers` to first-class compiling fields (now verified `0` mismatches across all 4 families!).
   - **Sparse `<source layer="{160}">` layers (Rubik)**: Early importer duplicated parent Light kerning/fontinfo onto the 2-glyph Hebrew sparse layer (`+104 KB` bloat, 45u kerning drift) -> fixed sparse-layer detection and export (`+104 KB -> +88 B`, `0` advance mismatches!).
   - **`OS/2.fsSelection` bit 8 (`WWS = 256`)**: Dropped on Noto Sans Arabic & Devanagari (`448 -> 192`) -> promoted full `os2_selection` bit list to `style.json` (both now pass `tolerance 0` with `0 B` diff!).
   - **DesignSpace `<rules>` (`rvrn`), RTL kerning, and `Poppins Devanagari`**: Strict refusal caught `dvII` component base mismatch cleanly (flushing all 994 categorized losses to `--loss-report` before exiting `1`); Rubik's `rvrn` rules now round-trip cleanly into byte-identical `GSUB`!

3. **2-minute peek at Specimen Revival & AI Hygiene (Minutes 45–47):**
   - Mention `examples/03-enormous-revival.lilufo/` (`specimens.json` deskewed pixel-to-UPM calibration, `base_sha256`-guarded `proposals/` isolated outside `glyphs/`) strictly as an **optional authoring profile** — core `.lilufo` builds never invoke an LLM.

---

### Act 4 — Minutes 47–55: Architecture & the `v0.2` Rust Bridge

- **Today (`v0.1`, Stage 1):** Zero-disruption `gftools-builder` `operation: exec` -> `fontc` -> `lilufo verify` -> `compress`. Already ships canonical I/O, `VariationModel` + `avar2` + HOI evaluator, dual compiler, `skrifa` + `harfrust` verifier, JSON Schemas, and DesignSpace importer.
- **Tomorrow (`v0.2`, Stage 2 — built jointly with Google Fonts engineers):**
  - Direct Rust `lilufo <-> babelfont::Font` / `fontir` bridge (eliminating temp UFOs AND Python `fontmake` for `avar2` compilation — compiling `avar2_polynomial` natively through `fontc 2.0`).
  - 2-axis Bernstein / trigonometric `avar2` basis lowering.
  - Native `VARC` emission via `fontc 2.0` (with `"flatten"` default for CoreText/Safari `HVF` & DirectWrite safety).
  - Apache Arrow/Parquet corpus export, typed `COLRv1`, TrueType hinting/`cvar`, and binary `.ttf` decompiler.

---

### Closing — Minutes 55–60: The Concrete, Reversible Pilot Ask

Do **not** ask Google Fonts to adopt a new catalog format today. Ask for a **bounded, reversible 4-week Stage-1 pilot** on 3 real families:

1. **Pilot 1 — Dormant Catalog Surgical Hotfix (`Inter` or 1 agreed Google Fonts OFL family):**
   - Keep the existing upstream UFO/`.glyphs` repo untouched; evaluate a branch with `sources/config.yaml` (`gftools-builder`) + checked-in `proofs/production-baseline.json` + `lilufo verify` alongside `fontspector` and `diffenator3`.
   - **Success bar:** `0` `fontspector` regressions, `0` reflow mismatches across all served codepoints/instances, `< 5` files touched on a multi-master glyph addition, bit-for-bit identical output under `SOURCE_DATE_EPOCH`.
2. **Pilot 2 — Complex-Script Multi-Axis Round-Trip (`Noto Sans Arabic`, `Noto Sans Devanagari`, `Rubik`):**
   - Validate the hardened `v0.1` importer + `fontc` build across full `uharfbuzz` + `diffenator3` suites to verify `0` shaping regressions and `0` `GDEF`/`OS/2`/`rvrn` diffs.
3. **Pilot 3 — `babelfont-rs` / `fontc 2.0` Scoping Session (1 follow-up design meeting):**
   - Scope a lightweight `lilufo <-> babelfont::Font` bridge and agree on whether `hb-subset` / Google Fonts CSS2 static instancing should explicitly drop hidden `avar2` axes (`flags & 0x0001`).

**Exit criteria:** If any pilot fails its bar, we fix the spec/crate in the open or walk away with **zero disruption** to Google Fonts infrastructure.

---

## Top-12 Hard Q&A Playbook

### Q1. Why not just use `.babelfont` (`babelfont-rs`)?
`babelfont-rs` is awesome and is the right Rust interchange hub across `.glyphs`, UFO, and `.fontra`. We view it as a direct ally, not a rival — our #1 `v0.2` milestone is a direct Rust `lilufo <-> babelfont::Font` bridge. Where `lilufo` adds complementary value is as an **authored Git source format**: topology-once node IDs (structural incompatibility fails at parse time), multi-axis zero-endpoint HOI trajectories, deterministic 12–52-file block sharding (avoiding monolithic JSON merge conflicts), and checked-in `production-baseline.json` reflow lockfiles.

### Q2. `fontc 2.0` already supports `.fontra`, `VARC`, and `avar2` — what does `lilufo` add?
`fontc 2.0` makes `lilufo` *better*, not redundant: `fontc 2.0`'s `avar2` and `VARC` backends are the exact target we want our `v0.2` Rust bridge to emit into directly (removing our last Python `fontmake` dependency for `avar2_polynomial`). As a source format, `.fontra` still creates thousands of per-glyph files (with case-mangled filenames and CRLF CSVs), uses index-based `PackedPath` arrays, has no standalone versioned spec independent of `fontra.py`, and lacks native multi-axis HOI trajectories or dormant reflow lockfiles.

### Q3. We already have `diffenator3` and `fontspector` — why `lilufo verify`?
They solve three orthogonal problems and work best together:
- **`fontspector`** checks Google Fonts policy & OpenType hygiene (207+ checks).
- **`diffenator3`** compares an *old* binary and a *new* binary at PR time for human visual/shaping review.
- **`lilufo verify` + `proofs/production-baseline.json`** is a **checked-in, allowlist-driven CI reflow lockfile** committed right inside the font repo (`served_ttf_sha256`, `upm`, locked vertical metrics, `name`, `OS/2`, `fvar` flags/order, `GDEF`, `STAT`, `cmap`, multi-location advances, HarfRust shaping). Ten years later, a one-command CI gate enforces `--tolerance 0 --allow-added-codepoints U+20C1` even if nobody has the old build environment or binary handy.

### Q4. What about Apple's proprietary `HVF` (`hvgl`) vs OpenType `VARC` (and Windows DirectWrite)?
Apple ships proprietary `HVF` (`hvgl`) on CoreText/Safari rather than OpenType `VARC`, and Windows DirectWrite does not yet ship `VARC`. That is why **`lilufo` defaults `compile_policy.varc_mode` to `"flatten"`** ([Decision D13](../DECISIONS.md)) so fonts work universally across Safari, Windows, Linux, Android, and PDF today, while keeping `"native"` ready as an explicit opt-in for `fontc 2.0` / HarfBuzz / FreeType `VARC` pipelines.

### Q5. Explain the `hb-subset 15.1.0` / `fontTools` static instancing bug you found on `avar2` HOI fonts.
When you run `hb-subset` (15.1.0) or `fontTools.varLib.instancer` (4.68.0) on an `avar2_polynomial` font and pin *only* the visible user axes (`wght=650,opsz=14`), both tools leave the 6 hidden `H001..H006` axes and `gvar` alive (`2,496 B` instead of `1,216 B`) AND leave the raw `glyf` table un-HOI'd (`xMax = 565` vs `526` — **39 units off**), relying on a residual constant-region `avar` v2 table. Explicitly dropping all hidden axes (`flags & 0x0001`, e.g., `H*=drop`) forces evaluation of `avar` v2 and bakes an exact `0u`-error static outline (`1,464 B`, `xMax = 526`). Until every CDN/instancer drops hidden axes automatically, `lilufo`'s `dual` compile mode (`avar2_polynomial` + `sampled_gvar`) protects web delivery cleanly.

### Q6. Why 3 hidden `avar2` axes per cubic span in `v0.1`, and what about default-crossing spans or $360^\circ$ rotations?
In `v0.1`, monomial lowering $(s, s^2, s^3)$ was chosen for simplicity and exactness on one-sided spans; spans strictly crossing `axis.default` ($a_0 < \text{default} < a_1$) and $> 90^\circ$ arcs automatically route to adaptive `sampled_gvar` with a fail-closed guard. In `v0.2` ([Decision D13](../DECISIONS.md)), switching to the **2-axis zero-endpoint Bernstein basis** $B_1(s)=3s(1-s)^2,\; B_2(s)=3s^2(1-s)$ reduces hidden axes from `3 -> 2` (`-33%`) and unlocks default-crossing spans natively, while a **2-axis trigonometric basis** $(\cos\theta - 1,\; \sin\theta)$ handles exact 2-master $360^\circ$ rotations inside `avar` v2.

### Q7. Does `lilufo` actually handle complex scripts (Arabic, Hebrew, Devanagari), or only Latin?
Both — and we tested 7 real families so we could show exact numbers instead of hand-waving. After our Wave-2 complex-script hardening pass, **6/6 interpolable complex-script families pass `lilufo verify --tolerance 0` with `0` mismatches**: Noto Naskh Arabic & Noto Sans Arabic (`18/19` tables byte-identical, `0 B` diff), Noto Sans Devanagari (`16/18` tables byte-identical, `0 B` diff, `168/168` combined variable `uharfbuzz` runs exact), Aref Ruqaa (`0 B` diff, `8/8` `GPOS curs` cascades up to `1,472u`), Golshan (`4/4` exact), and Rubik (`16/19` tables byte-identical including `GDEF` & `GSUB rvrn`, `+88 B` delta). Non-interpolable Poppins Devanagari fails closed in strict mode after flushing all `994` categorized losses to `--loss-report`.

### Q8. Why is it called `lilufo` — does compiling or editing require an LLM?
No — **zero AI runtime** is ever required to author, format, validate, evaluate, or compile `.lilufo`. It is plain deterministic UTF-8 JSON. The historical acronym (*Language-Model & Interpolation-Optimized Little Unified Font Object*) reflects why we cared about causal zero-duplication contours, stable node IDs, progressive key ordering, and `base_sha256`-guarded `proposals/`, which turn out to make Git diffs and programmatic tooling cleaner for humans too.

### Q9. What happens when a type designer uses Glyphs, RoboFont, Fontra, or Runebender?
In Stage 1, `.lilufo` round-trips cleanly to DesignSpace 5 + UFO 3 via `lilufo export-designspace` and `tools/import_designspace.py --loss-report` (failing closed on build-affecting losses, never silently dropping vendor keys). Native editor support starts in Runebender and via the planned `v0.2` `babelfont-rs` bridge, which automatically unlocks `.glyphs`/`.fontra` interchange without writing custom parsers per editor.

### Q10. How did `gftools-builder` behave in practice — any gotchas?
Three real gotchas we already solved and documented in [`MIGRATION.md`](../MIGRATION.md):
1. In `sources/config.yaml`, `- source:` and `- operation:` must be separate YAML list items (`gftools/builder/__init__.py:133–139`).
2. `gftools-builder --experimental-fontc` crashes with `KeyError: 'sources'` on custom `recipe:` configs (`gftools/builder/fontc.py:112`), so calling `fontc` via `operation: exec` under standard `gftools-builder` avoids it completely.
3. Because Ninja tracks top-level mtime on directory inputs (`Inter.lilufo`), CI clean builds always work cleanly while local incremental builds should clean `build/ds` or list watched shards under `needs:`. For served Google Fonts processed by `gftools-fix-font`, place `operation: fix` right before `postprocess: exec` (`lilufo verify`).

### Q11. What is honestly *not* finished yet in `v0.1`?
Clearly listed in [`README.md`](../README.md#implementation-status-v010-draft4):
- Direct Rust `lilufo <-> babelfont::Font` / `fontir` bridge (today `compile` still exports temp DesignSpace + UFO to `fontc` / `fontmake`).
- 2-axis Bernstein / trigonometric `avar2` basis lowering.
- Native `VARC` binary emission (`"flatten"` is shipped & default).
- Apache Arrow / Parquet columnar exporter, typed `COLRv1` paint-graph compiler, TrueType per-glyph hinting / `cvar`, and binary `.ttf` decompiler.

### Q12. What is the rollback plan if a Stage-1 pilot hits an unforeseen edge case?
Total zero-cost rollback: Stage 1 runs in a separate pilot branch via standard `gftools-builder` `operation: exec`, never mutates upstream UFO/`.glyphs` sources, and never ships a binary unless `lilufo verify`, `fontspector`, and `diffenator3` all pass. Closing the branch restores the previous workflow in one commit.
