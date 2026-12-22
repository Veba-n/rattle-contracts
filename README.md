# `rattle-contracts`

**[English](https://github.com/Veba-n/rattle-contracts/blob/main/README.md) · [Türkçe](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md)**

[![CI](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/ci.yml)
[![Kani Verification](https://github.com/Veba-n/rattle-contracts/actions/workflows/kani.yml/badge.svg)](https://github.com/Veba-n/rattle-contracts/actions/workflows/kani.yml)
[![crates.io](https://img.shields.io/crates/v/rattle-contracts.svg)](https://crates.io/crates/rattle-contracts)
[![docs.rs](https://docs.rs/rattle-contracts/badge.svg)](https://docs.rs/rattle-contracts)
[![MSRV libs 1.71+ | CLI 1.88+](https://img.shields.io/badge/MSRV-libs%201.71%2B%20%7C%20CLI%201.88%2B-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/Veba-n/rattle-contracts/blob/main/README.md#license)

> **Independent Community Project:** Inspired by Anthropic's Rattle (`anthropics/rattle`). Not affiliated with or endorsed by Anthropic.
>
> **Docs:** [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) · [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) · [Architecture](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) · [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) · [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) · [Türkçe Docs](https://github.com/Veba-n/rattle-contracts/blob/main/docs/tr/README.md) · [Changelog](https://github.com/Veba-n/rattle-contracts/blob/main/CHANGELOG.md) · [Security](https://github.com/Veba-n/rattle-contracts/blob/main/SECURITY.md)

**Hybrid Design-by-Contract & Formal Verification Bridge** for Stable Rust (`v0.6.1`, `libs 1.71+` Edition 2021, `CLI 1.88+` Edition 2024):
- **`rattle-core` (`#![no_std]`)**: zero mandatory `alloc`, `ContractViolation` telemetry, `custom-handler`, `audit-only`, and optional `log` / `tracing` / `defmt` / `portable-atomic` backends.
- **`rattle-macros`**: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`, `loop_check!`, and Mode A `#[cfg(kani)]` (`kani` feature) lowering with `kani::assume`, `kani::assert`, and `kani::cover!("rattle_post_reachable")`.
- **`rattle-ir` & `cargo-rattle-contracts`**: deterministic `contracts-manifest.json` (`schema_version = 1`) with `ProofStatus` / `ProofInfo`, `ImplOnlyChanged` + `ProofStatusChanged` PR diffs, ratchet `rattle-baseline.json`, SARIF `2.1.0`, boundary maps, `proptest`/`kani` codegen, and `verify` (cached Kani proof runner + `--require-proved` gate).

## What This Proves vs. Doesn't Prove

`rattle-contracts` combines runtime contracts, static policy enforcement, and bounded formal verification — without claiming unbounded static proof where none exists:

| Layer / Backend | Status | What It Proves / Checks | What It Does **Not** Prove |
| :--- | :---: | :--- | :--- |
| **`debug` runtime** (`runtime-checks-debug`) | `v0.3+` | Executes `requires`, `ensures`, `invariant`, and `loop_invariant` on inputs hit during tests/dev runs (`cfg!(debug_assertions)`). | Exhaustive safety across untested inputs; disabled in `--release` builds. |
| **`release` `runtime-checks`** | `v0.3+` | Enforces contracts in production builds (or logs via `custom-handler` / `audit-only`). | Compile-time absence of violations; relies on executing the path at runtime. |
| **`Kani` CBMC bounded model checking** (`kani` Mode A / `kani-contracts` Mode B + `verify`) | **`v0.5.0+`** | Symbolically checks **all** inputs/paths up to loop/recursion unwind bounds (`proved` vs `bounded_proved`), detects `counterexample`s, and flags `vacuous` contracts via `kani::cover!`. Mode B (`kani-contracts`) lowers to `-Zfunction-contracts` (`(*result)`, notes `#[kani::modifies]`). | Unbounded loops beyond `--unwind` (reported as `bounded_proved`, not `proved`), external FFI/opaque bodies, or unverified dependencies. |
| **`Creusot`** (`creusot` feature + `verify --backend creusot`) | **`v0.6.1` (experimental, advisory CI — not yet verified green with the real tool)** | Deductive Pearlite/Why3 proofs via `#[cfg_attr(..., creusot::...)]`, `impl Invariant` trait on structs, and `result` / `old(...)` lowering. Reuses `ProofStatus::Proved` (`backend: "creusot"`). | Items outside supported Pearlite subset (marked `skipped`); CI workflow (`creusot.yml`) is advisory (`continue-on-error: true`) until pinned toolchain CI goes green. |
| **`Flux`** (`flux` feature + `verify --backend flux`) | **`v0.6.1` (experimental, advisory CI — not yet verified green with the real tool)** | Refinement-type verification over the non-`old` scalar/slice subset via `#[cfg_attr(..., flux::sig(...))]`. Reuses `ProofStatus::Proved` (`backend: "flux"`). | Contracts using `old(...)` or non-scalar/slice types (marked `skipped`); CI workflow (`flux.yml`) is advisory (`continue-on-error: true`) until pinned nightly CI goes green. |
| **`Verus`** (`verus` codegen + `verify --backend verus`) | **`v0.6.1` (CI-verified on `examples/formal_core`: positive `proved=3`, mutant `counterexamples=1`)** | Generates standalone `verus! { ... }` modules with `old(self).field` and verifies unbounded SMT proofs (`ProofStatus::Proved`, `backend: "verus"`). | Unsupported/unavailable bodies are marked `skipped` (never emitted with `external_body` or `admit()`); `verus.yml` is still `continue-on-error: true` until a second clean run. |
| **`rattle-lint` MIR→Z3** | `v0.7` (planned) | Compiler-integrated MIR-to-Z3 static solver pass inside nightly `rattle-lint`. | Not yet shipped (current `rattle-lint` checks HIR markers & `#[spec_fn]` type purity only). |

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
cargo rattle-contracts verify --root examples/bank_account --require-proved
```

## Workspace Crates

| Crate | Purpose | Published |
| :--- | :--- | :---: |
| [`rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-contracts) | Public facade (`prelude::*`, feature flags, `loop_check!`) | Yes |
| [`rattle-core`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-core) | `#![no_std]` runtime primitives & violation handlers | Yes |
| [`rattle-macros`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-macros) | Proc-macro DSL (`#[contract]`, `#[requires]`, `#[ensures]`, `kani` lowering) | Yes |
| [`rattle-ir`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-ir) | Canonical manifest IR, `ProofStatus`, FNV-1a hashing, boundary map, PR diff | Yes |
| [`cargo-rattle-contracts`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/cargo-rattle-contracts) | Stable `syn` enforcement, ratchet, map, `proptest`/`kani` codegen & `verify` runner | Yes |
| [`rattle-lint`](https://github.com/Veba-n/rattle-contracts/tree/main/crates/rattle-lint) | Isolated nightly `rustc_private` HIR/Ty companion | Repo only |

## CLI Subcommands

| Subcommand | Purpose | Key Flags |
| :--- | :--- | :--- |
| `init` | Scaffold `rattle.toml`, `AGENTS.md`, optional CI workflow | `--root`, `--with-ci`, `--force` |
| `check` | Enforce coverage, hygiene, purity, tautology, opaque & proof-gate rules | `--strict`, `--baseline`, `--changed-since`, `--format text\|json\|github\|sarif`, `--manifest`, `--manifest-in`, `--deny-unchecked-calls`, `--warn-io-gaps`, `--warn-opaque-entries`, `--require-proved`, `--allow-bounded` |
| `verify` | Run Kani / Creusot / Flux / Verus verification, cache results, update manifest `ProofStatus` | `--backend kani\|creusot\|flux\|verus`, `--manifest`, `--unwind`, `--timeout-secs`, `--no-cache`, `--require-proved`, `--allow-bounded`, `--include-private`, `--arbitrary`, `--type-binding`, `--format text\|json\|github\|sarif`, `-o/--output` |
| `map` | Render input/output/boundary call graph (with `proof_status` & `proved_nodes`) | `--format text\|mermaid\|dot\|json`, `-o/--output` |
| `baseline` | Create or shrink `rattle-baseline.json` for ratchet adoption | `--output`, `--update`, `--allow-growth` |
| `manifest` | Emit deterministic sorted `contracts-manifest.json` | `--strict`, `-o/--output` |
| `diff` | Compare two manifests (`ContractChanged` vs `ImplOnlyChanged` vs `ProofStatusChanged`) | `<old> <new>`, `--format md\|json`, `--fail-on-removed` |
| `proptest` | Generate runnable property tests from contracts | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `kani` | Generate `#[cfg(kani)]` proof harnesses from contracts | `--manifest`, `--crate-name`, `--include-private`, `--arbitrary`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `verus` | Generate standalone `verus! { ... }` proof modules from contracts | `--manifest`, `--crate-name`, `--include-private`, `--type-binding PARAM=TYPE`, `-o/--output` |
| `doctor` | Probe `rustc`, nightly/`rustc-dev`, `cargo-kani`, config & `proptest` | `--root` |

Exit codes: `0` ok · `1` check/proof-gate failure or `diff --fail-on-removed` · `2` config/parse/runtime/baseline-growth error. See the [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) for all flags.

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

[verify]
backend = "kani"
harness_path = "tests/rattle_kani.rs"
cache_path = "target/rattle-proof-cache.json"
timeout_secs = 120
require_proved = false
arbitrary = false
type_bindings = {} # e.g. { T = "u32" }
```

## Formal Verification Bridge (`kani`, `verify`, `ProofStatus`)

Enable the `kani` feature in `Cargo.toml` so `rattle-macros` lowers contracts under `#[cfg(kani)]` (Mode A): `requires(...)` compiles to `kani::assume(...)`, `ensures(...)` / `invariant(...)` / `loop_invariant(...)` compile to `kani::assert(...)`, and exit checks emit `kani::cover!(..., "rattle_post_reachable")` to catch vacuously-true contracts where preconditions are unsatisfiable.

`cargo rattle-contracts verify` executes Kani harnesses, caches proofs via a transitive FNV-1a key, records each item's `ProofStatus` (`not_checked`, `proved`, `bounded_proved`, `counterexample`, `inconclusive`, `vacuous`, `skipped`) in `contracts-manifest.json`, and enforces `--require-proved` (verified in CI by [`.github/workflows/kani.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/kani.yml)). You can also gate precomputed manifests directly via `cargo rattle-contracts check --manifest-in target/proved.json --require-proved` (add `--allow-bounded` to permit `bounded_proved`).

## Adoption Patterns

- **`#![no_std]` embedded:** Use `default-features = false` with `custom-handler` + `audit-only`. Targets without native pointer atomics (`thumbv6m-none-eabi`) must add `portable-atomic` and use `log` or `defmt` (`1.81+`); `tracing` requires native pointer atomics (`thumbv7em-none-eabihf`).
- **`async fn` & `unsafe fn`:** Supported directly in `#[contract]` / `#[requires]` / `#[ensures]`, alongside elided-lifetime reference returns and generic `where` clauses.
- **Workspace ratchet:** Set `include = ["crates/*/src/**/*.rs"]`, run `cargo rattle-contracts baseline`, and gate PRs with `check --baseline rattle-baseline.json --changed-since origin/main`.
- **`contracts` crate migration:** Add `"contracts::requires"`, `"contracts::ensures"`, and `"contracts::invariant"` to `policy.external_contract_attrs` to adopt enforcement incrementally.

Copy-paste recipes for every pattern live in the [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) and [Ecosystem & Migration Guide](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md).

### PR Contract Diff (`ImplOnlyChanged`, `ProofStatusChanged`) & `proptest`

`cargo rattle-contracts diff` separates body-only edits (`ImplOnlyChanged`) and proof status transitions (`ProofStatusChanged`) from contract edits:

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
- **Release-build profiles:**

| Profile / Feature | `cargo test` / Debug | `cargo build --release` | Recommended Use |
| :--- | :---: | :---: | :--- |
| `runtime-checks-debug` *(default)* | Active | Compiled out | General libraries/apps where zero release overhead is desired |
| `runtime-checks` | Active | **Active** | Safety-critical / security boundaries enforcing contracts in production |
| `runtime-checks-off` | Compiled out | Compiled out | Global override when contracts are discharged purely by formal proofs |

- **`v0.6.1` security & verifier hardening:** `--trust-config-bins` gate for config-supplied verifier binaries, workspace-confined proof paths, `audit_no_proof_escapes` AST pass, process-group kill on timeout, SHA-256 proof cache keys, and `--jobs` parallel verification.
- **Violation handling & logging:** `custom-handler`, `audit-only` (top-level binaries only), `log`, `tracing`, `defmt` (`1.81+`), `portable-atomic`.
- **Formal & nightly bridges:** `kani` (Mode A `#[cfg(kani)]` `kani::assume` / `kani::assert` / `kani::cover!` lowering), `kani-contracts` (Mode B `-Zfunction-contracts` with `(*result)` and `#[kani::modifies]`), `creusot`, `flux` (emitting `#[cfg_attr(...)]` with `#[allow(unknown_lints, unexpected_cfgs)]`), and `core-contracts` (`#![feature(contracts)]`, nightly).
- **MSRV & targets:** Libraries (`rattle-core`, `rattle-ir`, `rattle-macros`, `rattle-contracts`) target **`1.71+`** (Edition 2021; `defmt` needs `1.81+`). `cargo-rattle-contracts` targets **`1.88+`** (Edition 2024). `core-contracts` and `rattle-lint` require **nightly**. Verified across Linux, macOS, and Windows; `rustc` `1.71` / `1.81` / `1.88`; cross targets `thumbv6m-none-eabi`, `thumbv7em-none-eabihf`, and `wasm32-unknown-unknown`; blocking Kani proof CI ([`kani.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/kani.yml)); and advisory deductive CI ([`creusot.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/creusot.yml), [`flux.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/flux.yml), [`verus.yml`](https://github.com/Veba-n/rattle-contracts/blob/main/.github/workflows/verus.yml), `continue-on-error: true`).
- **`docs.rs`:** Builds with `["std", "runtime-checks-debug", "custom-handler", "log", "tracing", "defmt", "portable-atomic"]` (omitting `core-contracts` and `runtime-checks-off`).

## Documentation

| Document | Language | Coverage |
| :--- | :---: | :--- |
| [DSL & CLI Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md) | EN | Attributes, variant sugar, `OldCapture`, `kani` Mode A, `rattle.toml` (`[verify]`), `ProofStatus`, `verify`/`check` CLI flags |
| [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md) | EN | Greenfield, 50k-LOC Phase 0–4 migration, `#![no_std]` handlers, `proptest`/`kani`/`verify`, SARIF CI, Windows/macOS tips |
| [Architecture & Internals](https://github.com/Veba-n/rattle-contracts/blob/main/docs/architecture.md) | EN | 6-crate diagram, macro & `#[cfg(kani)]` lowering, `rattle-ir` `ProofStatus`/FNV-1a/`diff`, transitive proof cache, `rattle-lint` |
| [Examples Walkthrough](https://github.com/Veba-n/rattle-contracts/blob/main/docs/examples-walkthrough.md) | EN | `bank_account`, `bounded_ring_buffer`, `no_std_sensor`, SARIF `2.1.0` output, nightly `rattle-lint` |
| [Ecosystem & Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md) | EN | Split MSRV matrix, feature matrix, `contracts 0.6.11` migration, `proptest`/`kani`, SARIF workflow |
| [Türkçe Giriş (`README.tr.md`)](https://github.com/Veba-n/rattle-contracts/blob/main/README.tr.md) | TR | Kurulum, 30 saniyelik örnek, hibrit doğrulama tablosu, CLI özeti, `verify`/`ProofStatus` ve Türkçe doküman dizini |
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
