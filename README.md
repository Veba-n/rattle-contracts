# `rattle-contracts`

[![CI](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rattle-contracts.svg)](https://crates.io/crates/rattle-contracts)
[![docs.rs](https://docs.rs/rattle-contracts/badge.svg)](https://docs.rs/rattle-contracts)
[![MSRV libs 1.71+ | CLI 1.88+](https://img.shields.io/badge/MSRV-libs%201.71%2B%20%7C%20CLI%201.88%2B-blue.svg)](docs/ecosystem-and-migration.md)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

> **Independent Community Project:** Inspired by Anthropic's Rattle (`anthropics/rattle`). Not affiliated with or endorsed by Anthropic.
>
> **Repository:** [Veba-n/rattle-contracts](https://github.com/Veba-n/rattle-contracts) · **License:** `MIT OR Apache-2.0` · **Docs:** [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [Ecosystem & Migration](docs/ecosystem-and-migration.md)

Stable-Rust (`libs 1.71+` Edition 2021, `CLI 1.88+` Edition 2024) Design-by-Contract workspace combining:
- **`#[no_std]` runtime core (`rattle-core`)** with zero mandatory `alloc`, `ContractViolation` reports, `audit-only`, `custom-handler`, and optional `log` / `tracing` / `defmt` / `portable-atomic` backends.
- **Rust-analyzer-friendly proc-macros (`rattle-macros`)**: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, and `#[exempt]`.
- **Canonical IR & PR diff (`rattle-ir`)**: deterministic `contracts-manifest.json` (`schema_version = 1`) distinguishing contract edits from `ImplOnlyChanged`.
- **Enforcement & ratchet CLI (`cargo-rattle-contracts`)**: stable `syn` AST scanner with `rattle.toml`, `baseline.json` ratchet, strict `#[exempt]` hygiene, tautology warnings, syntactic purity & `#[opaque]` boundary checks, and `AGENTS.md` scaffolding (`cargo rattle-contracts init`).

## Workspace Crates

| Crate | Purpose | Published |
| :--- | :--- | :---: |
| [`rattle-contracts`](crates/rattle-contracts) | Public facade crate (`prelude::*`, feature flags, `loop_check!`) | Yes |
| [`rattle-core`](crates/rattle-core) | `#![no_std]` runtime primitives & violation handlers | Yes |
| [`rattle-macros`](crates/rattle-macros) | Proc-macro DSL (`#[contract]`, `#[requires]`, `#[ensures]`, ...) | Yes |
| [`rattle-ir`](crates/rattle-ir) | Canonical manifest IR, FNV-1a hashing, boundary map, PR diff | Yes |
| [`cargo-rattle-contracts`](crates/cargo-rattle-contracts) | Stable `syn` enforcement, ratchet, map, proptest/kani codegen CLI | Yes |
| [`rattle-lint`](crates/rattle-lint) | Isolated nightly `rustc_private` HIR/Ty companion | Repo only |

## Quickstart

```toml
[dependencies]
rattle-contracts = "0.4.0"
```

```rust
use rattle_contracts::prelude::*;

#[derive(Debug)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

impl Account {
    #[contract(
        requires(amount > 0, "amount must be positive"),
        ok_ensures(self.balance == old(self.balance) - amount),
        err_ensures(self.balance == old(self.balance)),
    )]
    pub fn withdraw(&mut self, amount: u64) -> Result<(), &'static str> {
        if self.balance < amount {
            return Err("insufficient balance");
        }
        self.balance -= amount;
        Ok(())
    }
}
```

```bash
cargo install cargo-rattle-contracts
cargo rattle-contracts init
cargo rattle-contracts check --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps --manifest target/rattle-manifest.json
cargo rattle-contracts check --format sarif > target/rattle.sarif
cargo rattle-contracts map --format mermaid -o target/boundary-map.mmd
cargo rattle-contracts proptest -o tests/rattle_proptest.rs
cargo rattle-contracts proptest --arbitrary --type-binding T=u32 -o tests/rattle_proptest_generic.rs
cargo rattle-contracts kani -o tests/rattle_kani.rs
cargo rattle-contracts doctor
```

## Ecosystem Positioning

| Tool | Stable Rust | Mandatory Coverage / Ratchet | `spec` / `opaque` & PR Diff | Formal Proof |
| :--- | :---: | :---: | :---: | :---: |
| `contracts` crate | Yes | No | No | No |
| `core::contracts` (`#128044`) | Nightly | No | No | Hook target |
| Kani / Verus / Creusot | Toolchain | No | Varies | Yes |
| **`rattle-contracts`** | **Yes (`libs 1.71+`, `CLI 1.88+`)** | **Yes (`cargo-rattle-contracts`)** | **Yes (`rattle-ir`)** | Phase 2/3 bridges |

## Feature Flags

- `default = ["std", "runtime-checks-debug"]`
- `std`: enables `std` integration.
- `runtime-checks`: force checks on in all profiles including `--release`.
- `runtime-checks-debug`: enable checks when `debug_assertions` is active (debug & default tests).
- `runtime-checks-off`: disable runtime checks via constant folding (`CHECKS_ENABLED = false`).
- `audit-only`: do not panic on violation (top-level binary crates only — due to Cargo feature unification, prefer `custom-handler` in shared workspaces).
- `custom-handler`: register a lock-free `fn(&ContractViolation<'_>)` hook via `set_violation_handler`.
- `log`: emit `log::error!` diagnostics on contract violations before panic / `audit-only` return.
- `tracing`: emit structured `tracing::error!` events on contract violations.
- `defmt`: implement `defmt::Format` on `ClauseKind` / `ContractViolation<'_>` and emit `defmt::error!` (`rustc 1.81+`).
- `portable-atomic`: use `portable_atomic::AtomicPtr` for `custom-handler` on embedded targets lacking native pointer CAS atomics.
- `core-contracts`: optional **nightly** bridge (`#![feature(contracts)]`) emitting `#[::core::contracts::requires(...)]` / `#[::core::contracts::ensures(|ret| ...)]` alongside runtime checks (`old(...)` clauses stay on runtime snapshots).

See [docs/ecosystem-and-migration.md](docs/ecosystem-and-migration.md) for the full MSRV matrix, `contracts 0.6.11` migration guide, `external_contract_attrs` recipes, and SARIF Code Scanning workflow.

## Phase 3 Nightly Companion & Current Limitations

`cargo-rattle-contracts` runs purely on stable `syn` AST inspection (`1.88+`):
- Functions emitted by macros and cross-module type aliases are invisible to `syn` (covered by the isolated nightly wrapper in `crates/rattle-lint/` using stable `__RATTLE_MARKER_*` HIR markers and `RATTLE_LINT_DENY=1`).
- `cargo-rattle-contracts` includes syntactic interior-mutability checks (`Cell`, `RefCell`, `Mutex`, `RwLock`, `Atomic*`) on `#[spec_fn]`, out-of-line `mod foo;` propagation for `#[opaque]`/`#[spec]`, and same-name trait-to-impl LSP advisory warnings (`trait_contract_weakened`, `trait_precondition_strengthened`).
- `cargo rattle-contracts proptest` and `cargo rattle-contracts kani` support primitives, slices, tuples, fixed arrays (`<= 32`), `Option`, `Result`, standard sets/maps, `&T`/`&mut T`, constructor-backed `&self`/`&mut self` methods (`new`, `with_capacity`, `default`), `--arbitrary`, and `--type-binding T=<Type>`. Running generated files requires adding `proptest = "1"` (plus `arbitrary = "1"` with `--arbitrary`) or installing `kani-verifier`.
- `crates/rattle-lint` (`RUSTC_WORKSPACE_WRAPPER`) and downstream compilation with `--features core-contracts` require a nightly toolchain with `rustc-dev` (`cargo rattle-contracts doctor` checks readiness).

## Agent Plugin (Antigravity & Claude Code)

Install the bundled [`rattle-contracts` plugin/skill](plugins/rattle-contracts) to let coding agents scaffold contracts, enforce ratchet baselines, and inspect IR diffs automatically:

```text
# Claude Code
/plugin marketplace add Veba-n/rattle-contracts
/plugin install rattle-contracts@rattle-contracts
```

```sh
# Antigravity (or standalone Claude Code skill)
sh plugins/rattle-contracts/install.sh both
```

## License

Dual-licensed under `MIT OR Apache-2.0`.
