# lilufo v0.1 Conformance Suite

This directory provides a language-agnostic conformance test suite for independent `lilufo` v0.1 implementations (Rust, Python, TypeScript, C++).

## Layout

- `invalid/`: Malformed or topologically incompatible `.lilufo.json` documents that every conforming validator **MUST** reject. Each filename corresponds to the expected diagnostic category (`incompatible_arity`, `incompatible_missing_node`, `unknown_delta_target`, `invalid_axis_range`, `missing_specimen_asset`).
- `golden/hoi-vectors.json`: Deterministic numerical evaluation vectors (tolerance `<= 1e-4` font units) verifying `VariationModel`, sparse regional `deltas`, chord-frame cubic HOI with `ease_in_out` timing, and rigid `circular_arc` rotation against `examples/01-hoi-kinetic.lilufo.json`.

## Running with the reference Rust crate

```sh
cargo test --test conformance
```
