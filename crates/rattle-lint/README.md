# `rattle-lint` (Isolated Nightly `rustc_private` Companion)

This crate is intentionally **excluded** from the root `rattle-contracts` workspace so day-to-day users stay on **stable Rust (`1.88+`)**.

## Purpose
Extends `cargo-rattle-contracts`'s stable `syn` AST checks with compiler-resolved HIR/Ty analysis:
1. **Macro-expanded coverage**: inspects `rustc_hir` `Fn` and `ImplItemFn` nodes so functions emitted by macros are never missed.
2. **Type-resolved purity on `#[spec_fn]`**: detects interior mutability (`Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`, `Atomic*`) across type aliases and called helpers.
3. **Alias-aware `#[opaque]` boundaries**: enforces contract-only access across re-exports and type aliases.
4. **Trait-to-impl LSP contract checks**: compares `trait` method contracts with concrete `impl` methods after trait/type resolution.

## Building & Running (Nightly CI Only)
```bash
cd crates/rattle-lint
cargo build --release
RUSTC_WORKSPACE_WRAPPER=$PWD/target/release/rattle-lint cargo check --manifest-path /path/to/your/Cargo.toml
```

> **Status note:** `rust-toolchain.toml` and `.github/workflows/nightly-lint.yml` pin `nightly-2026-12-21` (`rustc-dev`). Builds and runs on nightly CI against the examples; note that proc-macro attributes consumed before HIR lowering are currently flagged as `missing_contract_hir` until inert `#[rattle::...]` tool marker attributes are emitted.
