# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.2] - 2026-12-23

### Fixed
- Creusot `v0.16.0` compatibility: updated Pearlite lowering paths to `::creusot_std::*`, added `CreusotIntLifter` (`(#lit).into()`), wrapped verified function bodies with `#pure_block`, used `--help` probe (v0.16 rejects `--version`), removed deprecated `prove` arg, classified compile errors as `Inconclusive`, and parsed `Proved (N files) ✔` summaries.
- Flux (`nightly-2026-11-23`) compatibility: passed `RUSTFLAGS="--cfg flux"` and `--features flux`, parsed ANSI-stripped `summary. N functions processed: M checked; T trusted; I ignored.` lines (`checked > 0 && trusted == 0`), classified `error[FLUX]` / `error[E0999]` / `postcondition cannot be proved` as `Counterexample`, added `lower_int_bound_const` for `{u,i}{8..128}::{MIN,MAX}` bounds, and skipped `self`/`Self`/invariants from refinement eligibility.
- Preserved caller-set explicit `cmd.get_envs()` overrides across `env_clear()` in verifier subprocess execution.
- Silenced `unexpected_cfgs` warnings in `examples/formal_core/src/lib.rs` and `compat_matrix.rs`; removed redundant `package.homepage` across workspace manifests.

### Changed
- Promoted `creusot.yml`, `flux.yml`, and `verus.yml` from advisory (`continue-on-error: true`) to **blocking** CI workflows after real upstream tool verification on `examples/formal_core` (positive `proved=3`, negative mutant `error[proof_counterexample]` / `counterexamples=1`). Negative mutant steps now assert both non-zero exit and `error[proof_counterexample]` (`counterexamples=1`).
- Added `actions/cache@v4` caching for Creusot (`opam` + `v0.16.0` toolchain) and Flux (`liquid-fixpoint` + `cargo-flux`).
- Updated `README.md`, `README.tr.md`, `docs/tr/README.md`, and `docs/adoption-cookbook.md` to reflect 5/5 blocking verified workflows.

## [0.6.1] - 2026-12-22

### Security
- `rattle.toml` `verifier_bin` / `kani_bin` are refused unless `--trust-config-bins` (or `RATTLE_TRUST_CONFIG_BINS=1`) or an explicit CLI flag is given.
- Harness / cache / source paths are confined to the workspace root (`..`, symlink escapes rejected); writes are atomic and refuse symlink leaves.
- `audit_no_proof_escapes` now also parses sources with `syn` (attributes, `cfg_attr`, `macro_rules!`, `include!`), scans the whole crate `src/`, and fails closed on unparseable files.
- Verifier subprocesses run with a cleared, allow-listed environment and are killed as a process group on timeout.

### Fixed
- Creusot multi-goal results can no longer be masked as `Proved` by an earlier `valid` goal; ambiguous short names fail closed.
- Flux no longer reports `Proved` for a silent exit-0; it requires `[package.metadata.flux] enabled = true` and explicit verification output.
- Verus compile/environment errors are `Inconclusive`, not `Counterexample`; the generated module is verified with `--crate-type=lib` and a canonical path.
- Kani harness file was written to the wrong directory when `--root` was relative (path confinement bug).
- Generated `proptest`/`kani` headers no longer embed the crate version (stops CI diffs on every release).
- Windows: TOML path escaping in tests; release workflow tolerates macOS runner cancellation.

### Changed
- Proof cache keys use SHA-256 (CLI only) and include `Cargo.lock` and `rustc` version; dependency graph built once (`O(N+E)`); `verify --jobs N` runs Kani harnesses in parallel.
- Added `examples/formal_core` and pinned Creusot/Flux/Verus workflows. CI evidence: Kani proves `examples/bank_account` (3/3); Verus proves `examples/formal_core` (3/3) and rejects a mutated postcondition. Creusot and Flux remain experimental/advisory.

## [0.6.0] - 2026-12-22

### Added
- **Deductive & Refinement Verification Bridges (`VerifierBackend`):**
  - Refactored `cargo-rattle-contracts` verification into a `VerifierBackend` trait (`verify/{mod,kani,creusot,flux,verus}.rs`) with `verify --backend <kani|creusot|flux|verus>`, `--verifier-bin` (keeping `--kani-bin`), `[verify].verifier_bin`, and `doctor` probes for `cargo-creusot`, `cargo-flux`, `rustc-flux`, and `verus`.
  - Reuses `rattle-ir` `ProofStatus::Proved` (`backend: "creusot"|"flux"|"verus"`) vs. `BoundedProved` (Kani with `--unwind`) with zero breaking schema changes (`schema_version = 1`).
  - Added `creusot`, `flux`, and `kani-contracts` (Mode B `-Zfunction-contracts` with `(*__rattle_res)` and `#[kani::modifies]` note) feature flags in `rattle-macros` / `rattle-contracts`, gated via `#[cfg(feature = "...")]` emitting `#[cfg_attr(...)]` with `#[allow(unknown_lints, unexpected_cfgs)]`.
  - Added Creusot (`impl ::creusot_contracts::Invariant` trait on structs/enums + `result`/`old(...)` lowering), Flux (`flux_lower.rs` sound non-`old` scalar/slice `.len()` refinement subset; unsupported items marked `skipped`), and standalone `verus` codegen (`cargo rattle-contracts verus`, `verus! { ... }` with `old(self).field`, `==>`, pure `#[spec_fn]`, skipping unsupported/unavailable bodies without `external_body`/`admit()`).
  - Added `audit_no_proof_escapes` (comment/literal-aware) blocking `trusted`, `admit()`, `#[verifier::admit]`, `#[verifier::external_body]`, `assume(false)`, `proof_assert!(false)`, `kani::assume(false)`, and `ensures(true)` — audited on source files and generated Verus modules (including `prepare()`).
  - Added cross-platform compiled mock-verifier integration suite (`tests/verify_backends.rs`) and advisory CI workflows [`.github/workflows/creusot.yml`](.github/workflows/creusot.yml), [`.github/workflows/flux.yml`](.github/workflows/flux.yml), and [`.github/workflows/verus.yml`](.github/workflows/verus.yml) (`continue-on-error: true` until upstream verifier toolchains are verified green on CI).

## [0.5.0] - 2026-12-22

### Added
- **Formal Verification Bridge (`kani` feature & Mode A `#[cfg(kani)]` lowering):** Added the `kani` feature on `rattle-macros` / `rattle-contracts` so contracted functions lower under `#[cfg(kani)]` using `kani::assume` for `requires` / entry invariants, `kani::assert` for `ensures` / exit invariants / `#[loop_invariant]`, and `kani::cover!("rattle_post_reachable")` as an anti-vacuity reachability probe.
- **`rattle-ir` Proof Tracking (`ProofStatus`, `ProofInfo`, `ProofStatusChanged`, `BoundaryMap`):**
  - Added `ProofStatus` (`not_checked`, `proved`, `bounded_proved`, `counterexample`, `inconclusive`, `vacuous`, `skipped`) and `ProofInfo` (omitted when `not_checked` for backward-compatible `v0.3`/`v0.4` deserialization), plus `ManifestSummary` proof counters.
  - Added `DiffKind::ProofStatusChanged` in `diff_manifests` and `BoundaryNode::proof_status` / `BoundarySummary::proved_nodes` in `BoundaryMap`.
- **`cargo rattle-contracts verify` & Proof Gate (`--require-proved`):**
  - Added `verify` subcommand (`--root`, `--config`, `--backend`, `--manifest`, `--unwind`, `--timeout-secs`, `--no-cache`, `--require-proved`, `--allow-bounded`, `--include-private`, `--arbitrary`, `--type-binding`, `--format`, `-o/--output`, `--kani-bin`) with FNV-1a transitive proof caching.
  - Added `[verify]` section in `rattle.toml` (`backend`, `harness_path`, `cache_path`, `unwind`, `timeout_secs`, `require_proved`, `arbitrary`, `type_bindings`, `kani_bin`).
  - Added `check --require-proved`, `--allow-bounded`, and `--manifest-in` to enforce non-baselined `proof_required` gates over manifests.
- **Blocking Kani CI Workflow & Updated Docs:** Added [`.github/workflows/kani.yml`](.github/workflows/kani.yml) running `verify --require-proved` and `cargo kani --tests` on `examples/bank_account` with `kani-proof-manifest` artifact upload, plus honest "Hybrid Design-by-Contract & Formal Verification Bridge" documentation in English and Turkish (`README.md`, `README.tr.md`, `docs/*`, `docs/tr/*`).

## [0.4.1] - 2026-12-22

### Added
- **Runnable doctests & real-world compatibility suite:** Added 13 runnable rustdoc doctests across `rattle-contracts`, `rattle-core`, and `rattle-ir`, plus a 6-test end-to-end integration suite (`real_world_compat.rs`).
- **Expanded documentation (English & Turkish):** Added deep English guides (`docs/dsl-reference.md`, `docs/adoption-cookbook.md`, `docs/architecture.md`, `docs/examples-walkthrough.md`) and a complete Turkish documentation suite (`README.tr.md`, `docs/tr/*`).

### Fixed
- `cmd_codegen --root` now passes the target package root when checking `Cargo.toml` for the `rattle-contracts` dependency so external `contracts`/`kani` projects without `rattle-contracts` cleanly skip emitting `Invariant::check_invariant(&__self)`.
- `manifest_allows_rattle_invariant` now checks `[dev-dependencies]` and `[target.*.dependencies]` even when `[dependencies]` is absent.

## [0.4.0] - 2026-12-22

### Added
- **Split MSRV support:** Library crates (`rattle-core`, `rattle-ir`, `rattle-macros`, `rattle-contracts`) now target Rust `1.71+` (Edition 2021), verified by a dedicated `msrv-libs` CI job, while `cargo-rattle-contracts` targets Rust `1.88+` (Edition 2024).
- **Optional `rattle-core` / `rattle-contracts` ecosystem backends:**
  - `log` and `tracing` structured violation logging before panic / `audit-only` return.
  - `defmt` (`defmt::Format` for `ClauseKind` and `ContractViolation<'_>`, plus `defmt::error!` emission).
  - `portable-atomic` support for `custom-handler` on embedded targets lacking native pointer CAS atomics (e.g., `thumbv6m-none-eabi`).
- **SARIF `2.1.0` & opaque boundary warnings:**
  - `cargo rattle-contracts check --format sarif` emits SARIF `2.1.0` JSON for GitHub Code Scanning.
  - `cargo rattle-contracts check --warn-opaque-entries` emits `opaque_boundary_entry` warnings from the boundary map.
- **External contract attribute recognition & out-of-line module propagation:**
  - `policy.external_contract_attrs` in `rattle.toml` allows treating `contracts::*`, `kani::*`, or `core::contracts::*` attributes as contracted during gradual migration.
  - Out-of-line `mod foo;` declarations with `#[opaque]` or `#[spec]` propagate their context into `foo.rs` / `foo/mod.rs`.
  - Scanner extracts generic type parameters into `ContractItem::generics`.
- **Expanded `proptest` and `kani` codegen:**
  - Constructor-backed `&self` / `&mut self` method generation (discovering `new`, `with_capacity`, `default` returning `Self`, `Option<Self>`, or `Result<Self, _>`, enforcing constructor `requires`, and asserting `Invariant::check_invariant(&__self)` when the owning type declares `#[invariant]`).
  - Support for tuples `(A, B, ...)`, fixed arrays `[T; N]` (`N <= 32`), `Result<T, E>`, `Option<T>`, `BTreeSet`/`HashSet`/`BTreeMap`/`HashMap` (proptest), `&T`, and `&mut T`.
  - `--arbitrary` fallback (`any_arbitrary::<T>()` via `arbitrary::Unstructured` for proptest; `kani::any::<T>()` for Kani).
  - `--type-binding T=<Type>` to instantiate generic functions and methods.
- **Nightly `rattle-lint` improvements:** Stable `__RATTLE_MARKER_*` HIR marker emission from `rattle-macros`, trait-impl/derive false-positive filtering, `#[spec_fn]` type-resolved interior-mutability checks across signatures and bodies, and `RATTLE_LINT_DENY=1`.
- **Release & maturity infrastructure:** Cross-platform `cargo-binstall` + agent-plugin release workflow (`.github/workflows/release.yml`), `SECURITY.md`, and [docs/ecosystem-and-migration.md](docs/ecosystem-and-migration.md).

### Changed
- `ContractManifest::from_json` and `BaselineFile::load` validate `schema_version == 1` strictly via `rattle_ir::validate_schema_version`, while preserving backward compatibility with `v0.3.0` manifests, baselines, and diffs through additive `#[serde(default)]` fields.
- `rattle-macros` lowers async postcondition wrappers using `async { ... }.await` for Rust `1.71+` compatibility.

### Fixed
- **Compatibility, codegen, and CI hardening:** Fixed `mod.rs` path stems, `implies(a, b)` lowering, and `async`/`unsafe` skipping in `proptest`/`kani` codegen; `external_contract_attrs` clause matching, message stripping, and `raw_clauses` tracking; path-qualified and bare marker `#[cfg_attr]` parsing; `#[cfg(test)]` module skipping; `--changed-since` git `--relative` / prefix normalization; SARIF `%SRCROOT%` and URI percent-encoding; `portable-atomic` `compile_error!` guard on targets without native pointer atomics; Edition 2021 `unsafe fn` and nightly `core-contracts` `async fn` lowering; explicit `[package.metadata.docs.rs]` feature sets; and expanded runtime/UI/CLI tests plus bare-metal (`thumbv6m`, `thumbv7em`, `wasm32`), `defmt` MSRV `1.81`, Windows/macOS, and `examples/bank_account` `proptest` CI jobs.

## [0.3.0] - 2026-12-21

### Added
- Initial public workspace release of `rattle-contracts`, `rattle-core`, `rattle-macros`, `rattle-ir`, and `cargo-rattle-contracts`.
- `#![no_std]` runtime contract checks (`CHECKS_ENABLED`, `audit-only`, `custom-handler`, `Invariant`, `OldCapture`).
- Proc-macro DSL: `#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`, and `loop_check!`.
- Deterministic `rattle-ir` manifest (`schema_version = 1`), FNV-1a body hashing, boundary map, and PR contract diffing (`ImplOnlyChanged` vs contract edits).
- Stable `syn`-based CLI (`init`, `check`, `map`, `baseline`, `manifest`, `diff`, `proptest`, `kani`, `doctor`) with ratchet baselines, tautology detection, syntactic purity checks, and `#[opaque]` leak auditing.
- Isolated nightly `rattle-lint` companion and bundled Antigravity / Claude Code plugin (`plugins/rattle-contracts`).
