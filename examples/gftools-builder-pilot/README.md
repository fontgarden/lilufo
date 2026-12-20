# Google Fonts `gftools-builder` Stage-1 Pilot (`lilufo` Dormant-Catalog Hotfix)

This directory contains a verified, copy-pasteable Stage-1 Google Fonts `gftools-builder` template for building, regression-gating, and compressing a `.lilufo/` variable font source directly inside standard Google Fonts CI without custom Python build scripts.

It reproduces the **Inter Roman dormant-catalog surgical hotfix pilot** (adding `U+20C1` Saudi Riyal Sign across all 6 masters of 3,017-glyph Inter Roman: `opsz` 14–32 × `wght` 100–900, `upm=2048`).

## Verified Toolchain

| Tool | Verified Version | Role |
| :--- | :--- | :--- |
| `gftools-builder` (`gftools`) | `0.10.8` | 4-step Ninja build & `compress` pipeline |
| `fontc` | `2.0.1` | Production variable OpenType `.ttf` compiler |
| `lilufo` | `0.1.0-alpha.1` (`v0.1.0-draft.4`) | `export-designspace`, `check`, `fmt`, `capture-baseline`, `verify` |
| `fontTools` | `4.68.0` | WOFF2 compression (`ttLib.woff2`) & subsetting cross-checks |
| `fontspector` | `1.9.3` | `--profile googlefonts` QA parity verification (207 checks) |
| `hb-subset` | `15.1.0` | Variable & static-pinned web subsetting verification |

Install the current `lilufo` CLI from the repository root before running:

```sh
cargo install --path crates/lilufo-cli
```

## Expected Repository Layout

```text
<pilot-workdir>/
  proofs/
    production-baseline.json      # Locked served-binary contract
  sources/
    config.yaml                   # Copied from this directory
    Inter.lilufo/                 # Canonical block-sharded source (52 files)
  fonts/
    variable/Inter[opsz,wght].ttf # Built & verified variable TTF
    webfonts/Inter[opsz,wght].woff2
```

## Step-by-Step Reproduction

### 1. Capture the Dormant Production Baseline

Before editing or migrating, lock the currently served binary (`Inter-orig.ttf`) into `proofs/production-baseline.json`:

```sh
mkdir -p proofs sources
lilufo capture-baseline path/to/Inter-orig.ttf \
  -o proofs/production-baseline.json \
  --at wght=900,opsz=14 \
  --at wght=100,opsz=32 \
  --shape "AVATAR P- o\" 2027"
```

### 2. Import Upstream DesignSpace + UFO to Canonical `.lilufo/`

```sh
python3 path/to/lilufo/tools/import_designspace.py \
  path/to/Inter.designspace \
  -o sources/Inter.lilufo \
  --lilufo-bin lilufo \
  --loss-report proofs/inter-loss-report.json

lilufo fmt sources/Inter.lilufo
lilufo check sources/Inter.lilufo
```

Confirm canonical idempotence (`git diff` after `lilufo fmt` is empty) and `build_affecting_loss_count: 0` in `proofs/inter-loss-report.json`.

### 3. Apply the Surgical Hotfix (`U+20C1` Saudi Riyal Sign)

Add `uni20C1` (`U+20C1`, Unicode 17.0 / SAMA 2025, 2 compatible non-overlapping CCW contours across all 6 masters) to `sources/Inter.lilufo/glyphs/punct-symbols.json`, then format and validate:

```sh
lilufo fmt sources/Inter.lilufo
lilufo check sources/Inter.lilufo
git diff --stat
```

**Measured diff footprint:**

- **Files modified:** **`1 / 52`** (`sources/Inter.lilufo/glyphs/punct-symbols.json`)
- **Line diff:** **`+186 / -0` lines** (compared to `12+` files in 6-master UFO 3: 6 `.glif` files + 6 `contents.plist` files)
- **`lilufo check`:** `OK (3018 glyphs, 15015 samples, 0 HOI trajectories, 0 specimen crops; grid: 0 struct / 0 opt / 0 off)`

### 4. Build, Verify, and Compress via `gftools-builder`

Copy [`sources/config.yaml`](sources/config.yaml) into `<pilot-workdir>/sources/config.yaml` and run with a deterministic `SOURCE_DATE_EPOCH`:

```sh
SOURCE_DATE_EPOCH=1700000000 gftools-builder sources/config.yaml
```

Expected 4-step Ninja execution:

```text
[1/4] exec
lilufo export-designspace Inter.lilufo --out build/ds
[2/4] exec
fontc build/ds/Inter.designspace --output-file ../fonts/variable/Inter[opsz,wght].ttf --build-dir build/fontc
[3/4] exec
lilufo verify ../fonts/variable/Inter[opsz,wght].ttf --baseline ../proofs/production-baseline.json --tolerance 0 --allow-added-codepoints U+20C1
[4/4] compress
fonttools ttLib.woff2 compress -o ../fonts/webfonts/Inter[opsz,wght].woff2 ../fonts/variable/Inter[opsz,wght].ttf
```

`gftools-builder` orders `compress` behind the `postprocess: exec` verification stamp automatically, so `.woff2` is **never emitted** if `lilufo verify` fails.

### 5. Positive & Negative Regression Gate Checks

Verify both the positive hotfix contract and fail-closed rejection behavior:

```sh
# Positive hotfix gate (exit 0, mismatches=0):
lilufo verify fonts/variable/Inter\[opsz,wght\].ttf \
  --baseline proofs/production-baseline.json \
  --tolerance 0 \
  --allow-added-codepoints U+20C1

# Negative gate: unlisted codepoint MUST fail (exit 1):
#   FAIL (mismatches=1): [cmap_unexpected_addition] U+20C1: expected <absent>, got uni20C1
lilufo verify fonts/variable/Inter\[opsz,wght\].ttf \
  --baseline proofs/production-baseline.json \
  --tolerance 0
```

| Gate Case | Exit | Verified Result |
| :--- | :---: | :--- |
| Unmodified baseline round-trip (`Inter-v2.ttf`, `--tolerance 0`) | `0` | `PASS (vertical_metrics=OK, cmap=2852 checked / 0 allowed additions, advances=9051, shaping=2, mismatches=0)` |
| Hotfix positive gate (`--tolerance 0 --allow-added-codepoints U+20C1`) | `0` | `PASS (vertical_metrics=OK, cmap=2852 checked / 1 allowed additions, advances=9051, shaping=2, mismatches=0)` |
| Hotfix without allowlist (`--tolerance 0`) | `1` | `FAIL (mismatches=1): [cmap_unexpected_addition] U+20C1: expected <absent>, got uni20C1` |
| Synthetic `+1u` reflow mutation (`A` `@regular` width `1413 -> 1414`) | `1` | `FAIL (mismatches=4): [advance_drift] @default:A: expected 1413, got 1414` + 3 `[shaping_drift]` mismatches |

### 6. Google Fonts QA (`fontspector 1.9.3`)

Run `fontspector` side-by-side against the original UFO-compiled binary:

```sh
fontspector --profile googlefonts --skip-network -J 2 \
  --json proofs/fontspector-hotfixed.json \
  fonts/variable/Inter\[opsz,wght\].ttf
```

- **Result:** **`0` check-status diffs across all 207 checks** between `Inter-orig.ttf` (UFO -> `fontc`), `Inter-v2.ttf` (`.lilufo` -> `fontc`), and `Inter-hotfixed.ttf` (`.lilufo` + `U+20C1` -> `fontc`):
  - `106 PASS · 22 WARN (32 sub) · 14 FAIL (48 sub) · 0 FATAL · 4 INFO · 61 SKIP`
  - **`0` `uni20C1` findings** across all checks (including `contour_count`).
- **`gftools-fix-font` note:** Adding `- operation: fix` directly before `- postprocess: exec` improves 6 checks and reduces subresult FAILs from `48 -> 29` while keeping `vertical_metrics`, `cmap`, `advances`, `shaping`, `glyph_bbox`, and `fvar_axes` at `0` mismatches (only updating `nameID=13`/`14` license URLs). Use `- operation: fix` whenever the locked baseline was captured from an already-`gftools-fix-font`-processed Google Fonts binary.

### 7. Bit-for-Bit Reproducibility Check (`19 / 19` Tables)

Compare `gftools-builder` output against direct `lilufo compile` with the same `SOURCE_DATE_EPOCH`:

```sh
SOURCE_DATE_EPOCH=1700000000 lilufo compile sources/Inter.lilufo -o /tmp/Inter-direct.ttf
shasum -a 256 fonts/variable/Inter\[opsz,wght\].ttf /tmp/Inter-direct.ttf
```

- **Result:** Both emit the exact same **`828,796 B`** binary and SHA-256 (`83b559e8d2048cb5ac3b21720fae03751cd6333a9cdf2928c6b446e7f6bc2d4a`) across **`19 / 19` OpenType tables**.
- Without `SOURCE_DATE_EPOCH`, **`18 / 19` tables** are identical (only `head.created`, `head.modified`, and `head.checkSumAdjustment` vary).
- Against the unmodified upstream UFO build (`Inter-orig.ttf`, `828,576 B`), unmodified `Inter-v2.ttf` (`828,440 B`) matches **`16 / 19` tables bit-for-bit** (`glyf`, `gvar`, `hmtx`, `HVAR`, `cmap`, `GSUB`, `fvar`, `avar`, `STAT`, `OS/2`, `name`, `post`, `hhea`, `maxp`, `loca`, `MVAR`).

### 8. Web Delivery & `hb-subset 15.1.0` Results

Test WOFF2 compression and variable/static subsetting with `hb-subset`:

```sh
# Variable subset retaining U+0020-007E, U+20AC, U+20C1:
hb-subset fonts/variable/Inter\[opsz,wght\].ttf \
  --unicodes=U+0020-007E,U+20AC,U+20C1 \
  -o /tmp/Inter-var-sub.ttf

# Static instance pin at Display Black (opsz=32, wght=900):
hb-subset fonts/variable/Inter\[opsz,wght\].ttf \
  --unicodes=U+0020-007E,U+20AC,U+20C1 \
  --variations="opsz=32,wght=900" \
  -o /tmp/Inter-display-black.ttf
```

| Artifact / Operation | Size (`hb-subset 15.1.0` / `fontTools 4.68.0`) | Verified Details |
| :--- | ---: | :--- |
| Full WOFF2 (`Inter[opsz,wght].woff2`) | `333,264–333,556 B` (`40.21%`) | Matches `Inter-orig.woff2` (`333,840 B`) |
| Variable subset (`U+0020–007E, U+20AC, U+20C1`) | `82,428 B` / `82,428 B` | Orig `82,080 B`; `uni20C1` intact (`adv=1420`, `bbox=(140, 0, 1280, 1490)`) |
| Static pin default (`opsz=14,wght=400`) | `28,640 B` / `28,516 B` | Static (`fvar=0, gvar=False`), `uni20C1` `adv=1420`, `bbox=(140, 0, 1280, 1490)` |
| Static pin Display Black (`opsz=32,wght=900`) | `28,840 B` / `28,716 B` | Static (`fvar=0, gvar=False`), `uni20C1` `adv=1548`, `bbox=(84, 0, 1464, 1490)` |

**Hidden-axis static instancing note for HOI `avar2_polynomial` fonts:** When statically pinning an `avar2_polynomial` font (such as `examples/04-neogrotesk-a.lilufo`) with `hb-subset 15.1.0` or `fontTools.varLib.instancer`, pinning *only* visible user axes (e.g., `wght=650,opsz=14`) leaves hidden `H*` companion axes (`flags & 0x0001`) alive and leaves raw `glyf` un-HOI'd (`39u` off on `a`). Explicitly dropping hidden axes (`H*=drop` in `hb-subset` or `None` in `fontTools.varLib.instancer`) evaluates `avar` v2 into an exact static outline (`1,464 B`, `0u` error); alternatively, serve `lilufo`'s `sampled_gvar` output to static instancers.

## Local Incremental Rebuild Nuance

Ninja tracks only the top-level directory mtime of `sources/Inter.lilufo`. Editing a nested shard (`sources/Inter.lilufo/glyphs/punct-symbols.json`) updates `glyphs/`, not `Inter.lilufo/`. Clean CI checkouts always rebuild from scratch; for local iterative edits, either clean `sources/build/ds` before re-running `gftools-builder`:

```sh
rm -rf sources/build/ds
SOURCE_DATE_EPOCH=1700000000 gftools-builder sources/config.yaml
```

or list watched shard paths explicitly under `needs:` in `sources/config.yaml`.
