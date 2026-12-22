# `rattle-lint` (Isolated Nightly `rustc_private` Companion)

This crate is intentionally **excluded** from the root `rattle-contracts` workspace so day-to-day library users stay on **stable Rust (`1.71+` libs / `1.88+` CLI)**.

## Capabilities

### Implemented (v0.4)
1. **Macro-expanded coverage with zero-cost HIR markers**: inspects `rustc_hir` free functions (`ItemKind::Fn`) and inherent `impl` methods (`ImplItemKind::Fn`) while skipping trait `impl`s (`imp.of_trait.is_some()`, eliminating `#[derive(...)]` and `Invariant::check_invariant` noise). Recognizes doc-hidden `const` markers emitted by `rattle-macros` (`__RATTLE_MARKER_CONTRACT`, `__RATTLE_MARKER_SPEC_FN`, `__RATTLE_MARKER_EXEMPT`) so consumed proc-macro attributes are accurately detected post-expansion.
2. **Type-resolved purity on `#[spec_fn]`**: inspects parameter types, return type, and body typeck `node_types()` to flag interior mutability (`Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`, `Atomic*`) even behind type aliases or inside local expressions.
3. **Strict CI gate (`RATTLE_LINT_DENY=1` / `true`)**: fails the compiler wrapper with a non-zero exit code whenever any `rattle-lint` finding is emitted.

### Planned (v0.5+)
4. **Alias-aware `#[opaque]` boundaries**: enforce contract-only access across re-exports and type aliases.
5. **Cross-crate trait LSP contract checks**: compare `trait` method contracts with concrete `impl` methods after trait/type resolution.

## Building & Running (Nightly CI Only)
```bash
cd crates/rattle-lint
cargo build --release
RUSTC_WORKSPACE_WRAPPER=$PWD/target/release/rattle-lint RATTLE_LINT_DENY=1 cargo check --manifest-path /path/to/your/Cargo.toml
```

> **Toolchain note:** `rust-toolchain.toml` and `.github/workflows/nightly-lint.yml` pin `nightly-2026-12-21` (`rustc-dev`).
