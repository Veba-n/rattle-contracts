# Ecosystem Integration and Migration Guide

## Split MSRV Matrix

`rattle-contracts` separates library MSRV from CLI tooling MSRV so embedded and conservative Rust projects can adopt contracts without upgrading their library toolchain to Edition 2024:

| Component | Edition | Minimum Rust Version | Notes |
| :--- | :---: | :---: | :--- |
| `rattle-core` (`#![no_std]`) | `2021` | `1.71+` | Verified in CI (`msrv-libs` job); optional `defmt` requires `1.81+` (per `defmt` crate) |
| `rattle-ir` | `2021` | `1.71+` | Canonical manifest, boundary map, and diff IR |
| `rattle-macros` | `2021` | `1.71+` | Proc-macro DSL (`async { ... }.await`, no let-chains) |
| `rattle-contracts` | `2021` | `1.71+` | Public facade crate |
| `cargo-rattle-contracts` | `2024` | `1.88+` | Standalone CLI binary (`cargo binstall` / `cargo install`) |
| `rattle-lint` / `core-contracts` | `2024` | Nightly (`rustc-dev`) | Optional repo-only HIR companion and `#![feature(contracts)]` bridge |

## Feature Flag Matrix

| Feature | Crate(s) | Default | Purpose |
| :--- | :--- | :---: | :--- |
| `std` | `rattle-contracts`, `rattle-core` | Yes | Enables `std` integration |
| `runtime-checks-debug` | `rattle-contracts`, `rattle-core` | Yes | Checks active when `cfg!(debug_assertions)` is true |
| `runtime-checks` | `rattle-contracts`, `rattle-core` | No | Forces checks on in all profiles including `--release` |
| `runtime-checks-off` | `rattle-contracts`, `rattle-core` | No | Constant-folds `CHECKS_ENABLED = false` (highest precedence) |
| `audit-only` | `rattle-contracts`, `rattle-core` | No | Suppresses panic after handlers/logging (use in top-level binaries only) |
| `custom-handler` | `rattle-contracts`, `rattle-core` | No | Registers lock-free `fn(&ContractViolation<'_>)` via `set_violation_handler` |
| `log` | `rattle-contracts`, `rattle-core` | No | Emits `log::error!` on contract violation before panic / `audit-only` return |
| `tracing` | `rattle-contracts`, `rattle-core` | No | Emits structured `tracing::error!` event on contract violation |
| `defmt` | `rattle-contracts`, `rattle-core` | No | Derives/implements `defmt::Format` and emits `defmt::error!` (`rustc 1.81+`) |
| `portable-atomic` | `rattle-contracts`, `rattle-core` | No | Uses `portable_atomic::AtomicPtr` for `custom-handler` on targets without native CAS |
| `core-contracts` | `rattle-contracts`, `rattle-macros` | No | Nightly `#![feature(contracts)]` bridge emitting `::core::contracts::{requires, ensures}` |

> **Feature Precedence:** `CHECKS_ENABLED` resolves in order: `runtime-checks-off` (false) > `runtime-checks` (true) > `runtime-checks-debug` (`cfg!(debug_assertions)`).
> Because Cargo unifies features across a workspace, prefer `custom-handler` over `audit-only` in libraries.

## Migrating from `contracts` (`0.6.11`)

`rattle-contracts` brings stable enforcement, ratchet baselines, `#![no_std]` support, and IR diffing while keeping attribute ergonomics close to `contracts`:

| `contracts` (`0.6.11`) | `rattle-contracts` (`0.6.1`) | Notes |
| :--- | :--- | :--- |
| `#[requires(x > 0)]` | `#[requires(x > 0)]` | Supports optional message: `#[requires(x > 0, "positive")]` |
| `#[ensures(ret > x)]` | `#[ensures(ret > x)]` | Return value is bound as `ret` |
| `#[invariant(self.n > 0)]` | `#[invariant(self.n > 0)]` | Place on `struct`/`enum` and `#[invariant]` on `impl` blocks |
| `#[debug_requires(...)]` | Feature `runtime-checks-debug` | Default feature; use `#[cfg_attr(debug_assertions, requires(...))]` if per-fn |
| `#[test_requires(...)]` | `#[cfg_attr(test, requires(...))]` | `cargo-rattle-contracts` scans `cfg_attr` inner clauses |
| `a -> b` / `implies` | `a => b` or `implies(a, b)` | Short-circuiting implication lowering (`!(a) \|\| (b)`) |
| N/A | `ok_ensures(...)`, `err_ensures(...)`, `some_ensures(...)`, `none_ensures(...)` | Inside `#[contract(...)]` for `Result`/`Option` returns |
| N/A | `rattle-baseline.json` + `external_contract_attrs` | Incremental migration without rewriting every file at once |

## `external_contract_attrs` Recipes (`rattle.toml`)

During migration or when interoperating with `kani` / `core::contracts`, configure `policy.external_contract_attrs` in `rattle.toml` so `cargo rattle-contracts check` counts external attributes as contracted:

```toml
# Incremental migration from the `contracts` crate:
[policy]
external_contract_attrs = [
  "contracts::requires",
  "contracts::ensures",
  "contracts::invariant",
]
```

```toml
# Kani proof attributes:
[policy]
external_contract_attrs = [
  "kani::requires",
  "kani::ensures",
]
```

```toml
# Nightly stdlib core::contracts (#128044):
[policy]
external_contract_attrs = [
  "core::contracts::requires",
  "core::contracts::ensures",
]
```

## `proptest` and `arbitrary` Setup

Add `proptest` (and optionally `arbitrary` when using `--arbitrary`) under `[dev-dependencies]`:

```toml
[dev-dependencies]
proptest = "1"
arbitrary = { version = "1", features = ["derive"] } # optional, for --arbitrary
```

Generate property tests and Kani harnesses:

```bash
# Default: primitive/slice/tuple/array/Result/Option/collection/constructor-backed &self methods
cargo rattle-contracts proptest -o tests/rattle_proptest.rs
cargo rattle-contracts kani -o tests/rattle_kani.rs

# Instantiate generic functions/types and fall back to arbitrary::Arbitrary / kani::any for custom structs
cargo rattle-contracts proptest --arbitrary --type-binding T=u32 -o tests/rattle_proptest.rs
cargo rattle-contracts kani --arbitrary --type-binding T=u32 -o tests/rattle_kani.rs
```

For `&self` / `&mut self` methods, `cargo-rattle-contracts` indexes public constructors (`new`, `with_capacity`, `default`) returning `Self`, `Option<Self>`, or `Result<Self, _>`, assumes constructor `requires`, skips `None`/`Err` branches, invokes the method, and asserts `::rattle_contracts::Invariant::check_invariant(&__self)` when the owning type declares `#[invariant]`.

## SARIF GitHub Code Scanning Workflow

Upload contract enforcement findings directly to GitHub Security -> Code Scanning:

```yaml
name: Rattle Contracts SARIF

on:
  pull_request:
  push:
    branches: [main]

permissions:
  security-events: write
  contents: read

jobs:
  rattle-sarif:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install cargo-rattle-contracts --locked
      - name: Run contract checks (SARIF 2.1.0)
        run: |
          cargo rattle-contracts check \
            --format sarif \
            --deny-unchecked-calls \
            --warn-opaque-entries \
            --warn-io-gaps > rattle.sarif
        continue-on-error: true
      - uses: github/codeql-action/upload-sarif@v3
        with:
          sarif_file: rattle.sarif
```
