# `rattle-contracts`

**[English](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) · [Türkçe](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md)**

[![CI](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/rattle-contracts.svg)](https://crates.io/crates/rattle-contracts)
[![docs.rs](https://docs.rs/rattle-contracts/badge.svg)](https://docs.rs/rattle-contracts)
[![MSRV libs 1.71+ | CLI 1.88+](https://img.shields.io/badge/MSRV-libs%201.71%2B%20%7C%20CLI%201.88%2B-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/README.md#license)

> **Independent Community Project:** Inspired by Anthropic's Rattle (`anthropics/rattle`). Not affiliated with or endorsed by Anthropic.
>
> **Docs:** [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) · [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) · [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) · [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) · [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) · [Türkçe Docs](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) · [Changelog](https://github.com/Veba-n/rattle-contracts/blob/main/CHANGELOG.md) · [Security](https://github.com/Veba-n/rattle-contracts/blob/main/SECURITY.md)

Stable-Rust Design-by-Contract workspace (`v0.4.1`, `libs 1.71+` Edition 2021, `CLI 1.88+` Edition 2024):
- **`rattle-core` (`#![no_std]`)**: zero mandatory `alloc`, `ContractViolation` telemetry, `custom-handler`, `audit-only`, and optional `log` / `tracing` / `defmt` / `portable-atomic` backends.
- **`rattle-macros`**: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`, and `loop_check!`.
- **`rattle-ir` & `cargo-rattle-contracts`**: deterministic `contracts-manifest.json` (`schema_version = 1`), `ImplOnlyChanged` PR diffs, ratchet `rattle-baseline.json`, SARIF `2.1.0`, boundary maps, and `proptest`/`kani` codegen.

## Install

```bash
cargo add rattle-contracts
cargo binstall cargo-rattle-contracts   # or: cargo install cargo-rattle-contracts --locked
```

## 30-Second Example

```rust
use rattle_contracts::prelude::*;

#[derive(Debug)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant]
impl Account {
    #[contract(
        requires(amount > 0, "amount must be positive"),
        ok_ensures(self.balance() == old(self.balance()) - amount),
        err_ensures(self.balance() == old(self.balance())),
    )]
    pub fn withdraw(&mut self, amount: u64) -> Result<(), &'static str> {
        if self.balance < amount {
            return Err("insufficient balance");
        }
        self.balance -= amount;
        Ok(())
    }

    #[exempt(reason = "pure field accessor guaranteed by type invariant")]
    pub fn balance(&self) -> u64 {
        self.balance
    }
}
```

```bash
cargo rattle-contracts init
cargo rattle-contracts check --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
```

## Workspace Crates

| Crate | Purpose | Published |
| :--- | :--- | :---: |
| [`rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-contracts) | Public facade (`prelude::*`, feature flags, `loop_check!`) | Yes |
| [`rattle-core`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-core) | `#![no_std]` runtime primitives & violation handlers | Yes |
| [`rattle-macros`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-macros) | Proc-macro DSL (`#[contract]`, `#[requires]`, `#[ensures]`, ...) | Yes |
| [`rattle-ir`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-ir) | Canonical manifest IR, FNV-1a hashing, boundary map, PR diff | Yes |
| [`cargo-rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/cargo-rattle-contracts) | Stable `syn` enforcement, ratchet, map, `proptest`/`kani` CLI | Yes |
| [`rattle-lint`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-lint) | Isolated nightly `rustc_private` HIR/Ty companion | Repo only |

## CLI Subcommands

| Subcommand | Purpose | Key Flags |
| :--- | :--- | :--- |
| `init` | Scaffold `rattle.toml`, `AGENTS.md`, optional CI workflow | `--root`, `--with-ci`, `--force` |
| `check` | Enforce coverage, hygiene, purity, tautology & opaque rules | `--strict`, `--baseline`, `--changed-since`, `--format text\|json\|github\|sarif`, `--manifest`, `--deny-unchecked-calls`, `--warn-io-gaps`, `--warn-opaque-entries` |
| `map` | Render input/output/boundary call graph | `--format text\|mermaid\|dot\|json`, `-o/--output` |
| `baseline` | Create or shrink `rattle-baseline.json` for ratchet adoption | `--output`, `--update`, `--allow-growth` |
| `manifest` | Emit deterministic sorted `contracts-manifest.json` | `--strict`, `-o/--output` |
| `diff` | Compare two manifests (`ContractChanged` vs `ImplOnlyChanged`) | `<old> <new>`, `--format md\|json`, `--fail-on-removed` |
| `proptest` | Generate runnable property tests from contracts | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `kani` | Generate `#[cfg(kani)]` proof harnesses from contracts | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `doctor` | Probe `rustc`, nightly/`rustc-dev`, `cargo-kani`, config & `proptest` | `--root` |

Exit codes: `0` ok · `1` check error(s) or `diff --fail-on-removed` · `2` config/parse/runtime/baseline-growth error. See the [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) for all flags.

## Minimal `rattle.toml`

```toml
[policy]
default_scope = "pub" # "pub" | "pub_crate" | "all"
require_exempt_reason_min_len = 10
enforce_exempt_expiry = true
warn_tautology = true
deny_tautology = false
external_contract_attrs = [] # e.g. ["contracts::requires", "kani::ensures"]

[ratchet]
baseline = "rattle-baseline.json"
allow_growth = false

[paths]
include = ["src/**/*.rs"] # multi-crate workspace root: ["crates/*/src/**/*.rs"]
exclude = ["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]
```

## Adoption Patterns

- **`#![no_std]` embedded:** Use `default-features = false` with `custom-handler` + `audit-only`. Targets without native pointer atomics (`thumbv6m-none-eabi`) must add `portable-atomic` and use `log` or `defmt` (`1.81+`); `tracing` requires native pointer atomics (`thumbv7em-none-eabihf`).
- **`async fn` & `unsafe fn`:** Supported directly in `#[contract]` / `#[requires]` / `#[ensures]`, alongside elided-lifetime reference returns and generic `where` clauses.
- **Workspace ratchet:** Set `include = ["crates/*/src/**/*.rs"]`, run `cargo rattle-contracts baseline`, and gate PRs with `check --baseline rattle-baseline.json --changed-since origin/main`.
- **`contracts` crate migration:** Add `"contracts::requires"`, `"contracts::ensures"`, and `"contracts::invariant"` to `policy.external_contract_attrs` to adopt enforcement incrementally.

Copy-paste recipes for every pattern live in the [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) and [Ecosystem & Migration Guide](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md).

### PR Contract Diff (`ImplOnlyChanged`) & `proptest`

`cargo rattle-contracts diff` separates body-only edits (`ImplOnlyChanged`) from contract edits:

```markdown
## Rattle Contract Diff

| Item | Location | Changes |
| :--- | :--- | :--- |
| `crate::Account::withdraw` | `src/lib.rs:19` | ImplOnlyChanged |
```

Generate runnable property tests (including constructor-backed `&self` / `&mut self` methods as in [`examples/bank_account`](https://github.com/Veba-n/rattle-contracts/tree/main/examples/bank_account)):

```bash
cargo rattle-contracts proptest --root examples/bank_account -o examples/bank_account/tests/rattle_proptests.rs
cargo test -p example-bank-account --tests
```

## Feature Flags, MSRV & Verification Matrix

- **Defaults:** `default = ["std", "runtime-checks-debug"]`.
- **Check toggles:** `runtime-checks-off` (false, highest precedence) > `runtime-checks` (always on) > `runtime-checks-debug` (`debug_assertions`).
- **Violation handling & logging:** `custom-handler`, `audit-only` (top-level binaries only), `log`, `tracing`, `defmt` (`1.81+`), `portable-atomic`.
- **Nightly bridge:** `core-contracts` (`#![feature(contracts)]`).
- **MSRV & targets:** Libraries (`rattle-core`, `rattle-ir`, `rattle-macros`, `rattle-contracts`) target **`1.71+`** (Edition 2021; `defmt` needs `1.81+`). `cargo-rattle-contracts` targets **`1.88+`** (Edition 2024). `core-contracts` and `rattle-lint` require **nightly**. Verified across Linux, macOS, and Windows; `rustc` `1.71` / `1.81` / `1.88`; and cross targets `thumbv6m-none-eabi`, `thumbv7em-none-eabihf`, and `wasm32-unknown-unknown`.
- **`docs.rs`:** Builds with `["std", "runtime-checks-debug", "custom-handler", "log", "tracing", "defmt", "portable-atomic"]` (omitting `core-contracts` and `runtime-checks-off`).
- **`v0.4.1` test coverage:** **97** workspace unit/integration tests + **17** `trybuild` UI compile-fail tests + **13** doctests.

## Documentation

| Document | Language | Coverage |
| :--- | :---: | :--- |
| [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) | EN | Attributes, variant sugar, `OldCapture`, `external_contract_attrs`, `rattle.toml`, baseline/manifest schemas, CLI flags |
| [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) | EN | Greenfield, 50k-LOC Phase 0–4 migration, `#![no_std]` handlers, `proptest`/`kani`, SARIF CI, Windows/macOS tips |
| [Architecture & Internals](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) | EN | 6-crate diagram, macro lowering, `rattle-ir` FNV-1a & `diff`, scanner/codegen pipeline, security bounds, `rattle-lint` |
| [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) | EN | `bank_account`, `bounded_ring_buffer`, `no_std_sensor`, SARIF `2.1.0` output, nightly `rattle-lint` |
| [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) | EN | Split MSRV matrix, feature matrix, `contracts 0.6.11` migration, `proptest`/`kani`, SARIF workflow |
| [Türkçe Giriş (`README.tr.md`)](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md) | TR | Kurulum, 30 saniyelik örnek, CLI özeti, feature bayrakları ve Türkçe doküman dizini |
| [Türkçe Dokümantasyon Merkezi](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) | TR | Türkçe rehberler için okuma sırası ve bağlantılar (`dsl-rehberi.md`, `kullanim-tarifleri.md`, `mimari.md`) |

## Agent Plugin (Antigravity & Claude Code)

Install the bundled [`rattle-contracts` plugin/skill](https://github.com/Veba-n/rattle-contracts/tree/main/plugins/rattle-contracts):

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

Dual-licensed under `MIT OR Apache-2.0`. See [LICENSE-MIT](https://github.com/Veba-n/rattle-contracts/blob/main/LICENSE-MIT) and [LICENSE-APACHE](https://github.com/Veba-n/rattle-contracts/blob/main/LICENSE-APACHE).
