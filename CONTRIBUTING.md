# Contributing to `rattle-contracts`

Thank you for helping build stable-Rust Design-by-Contract tooling!

## Workspace Overview
- `crates/rattle-ir`: pure-data `ContractManifest`, `fnv1a_hex`, and `diff_manifests`.
- `crates/rattle-core`: `#![no_std]` runtime (`ContractViolation`, `Invariant`, `OldCapture`, `CHECKS_ENABLED`).
- `crates/rattle-macros`: proc-macro DSL parser (`=>`, `old()`, `ret`), single-pass AST lowering, and `syn::Error::new_spanned` diagnostics.
- `crates/rattle-contracts`: public facade crate re-exporting `prelude::*` and feature flags.
- `crates/cargo-rattle-contracts`: stable CLI (`init`, `check`, `baseline`, `manifest`, `diff`).

## Local Verification
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p rattle-core --no-default-features
cargo check -p rattle-contracts --no-default-features --features runtime-checks-debug
cargo check -p rattle-contracts --no-default-features --features "audit-only,custom-handler,runtime-checks"
cargo run -p cargo-rattle-contracts -- check --manifest target/rattle-manifest.json
```

## Good First Issues
- Add more `trybuild` UI error fixtures in `crates/rattle-contracts/tests/ui/`.
- Expand tautology & purity pattern fixtures in `crates/cargo-rattle-contracts/tests/cli_integration.rs`.
- Add idiomatic examples under `examples/`.
