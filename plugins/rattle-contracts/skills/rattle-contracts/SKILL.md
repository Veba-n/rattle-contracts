---
name: rattle-contracts
description: Set up, author, enforce, diff, and verify Design-by-Contract specifications in Rust projects (libs MSRV 1.71+ Ed. 2021, CLI 1.88+ Ed. 2024) using `rattle-contracts` and `cargo-rattle-contracts`. Use when adding contracts, scaffolding `rattle.toml`/CI, ratcheting legacy code with `baseline`, checking PR contract diffs, emitting SARIF, mapping opaque boundaries, or generating `proptest`/`kani` harnesses.
---

# `rattle-contracts` Skill

Independent community Design-by-Contract toolkit for stable Rust (`libs 1.71+`, `CLI 1.88+`, `#![no_std]` compatible), inspired by Anthropic's Rattle (`https://github.com/Veba-n/rattle-contracts`).

## 1. Install & Check Readiness

If `cargo rattle-contracts` is missing:

```bash
cargo binstall cargo-rattle-contracts   # prebuilt release binary (Linux/macOS/Windows)
# or build from crates.io:
cargo install cargo-rattle-contracts
```

Add the library dependency to the target Rust crate:

```bash
cargo add rattle-contracts
# for #![no_std] crates (optional log/tracing/defmt/portable-atomic backends available):
cargo add rattle-contracts --no-default-features --features runtime-checks-debug
```

Check local toolchain readiness:

```bash
cargo rattle-contracts doctor
```

## 2. Adopt in a Repository (Ratchet Workflow)

1. Scaffold `rattle.toml`, `AGENTS.md`, and GitHub Actions CI:
   ```bash
   cargo rattle-contracts init --with-ci
   ```
2. On existing/legacy codebases, lock current uncontracted items without rewriting everything at once:
   ```bash
   cargo rattle-contracts baseline --output rattle-baseline.json
   ```
3. Enforce on every change (baselined items warn; new missing contracts fail):
   ```bash
   cargo rattle-contracts check --baseline rattle-baseline.json --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps --manifest target/rattle-manifest.json
   # or emit SARIF 2.1.0 for GitHub Code Scanning:
   cargo rattle-contracts check --format sarif --deny-unchecked-calls --warn-opaque-entries > target/rattle.sarif
   ```
   *(If migrating incrementally from `contracts`, `kani`, or `core::contracts`, configure `policy.external_contract_attrs` in `rattle.toml`.)*
4. As legacy items get contracts, shrink the baseline (never pass `--allow-growth` to hide regressions):
   ```bash
   cargo rattle-contracts baseline --update --output rattle-baseline.json
   ```

## 3. Contract DSL (`use rattle_contracts::prelude::*;`)

- **Pre/postconditions:** `#[requires(amount > 0, "positive")]`, `#[ensures(ret >= old(self.balance))]`, or combined `#[contract(requires(...), ok_ensures(...), err_ensures(...))]`.
- **Implication & snapshots:** `a => b` (or `implies(a, b)`), `old(expr)` inside postconditions (`requires` forbids `old(...)`), `ret` for non-unit return values.
- **Type & loop invariants:** `#[invariant(self.balance <= self.credit_limit)]`, `#[loop_invariant(...)]` (or `rattle_contracts::loop_check!(...)`).
- **Purity & boundaries:** Put abstract reference helpers inside `#[spec]` modules with `#[spec_fn]`. Mark encapsulated modules/structs/fns with `#[opaque]` so callers depend on contracts rather than raw fields.
- **Exemptions:** `#[exempt(reason = "pure display formatting adapter")]` — concrete reason >= 10 chars, optional `expires = "YYYY-MM-DD"`.

## 4. Mapping, PR Diffs, & Harness Generation

```bash
# Boundary map (text, mermaid, dot, or json)
cargo rattle-contracts map --format mermaid -o target/boundary-map.mmd

# Deterministic manifest & PR diff (distinguishes contract changes from ImplOnlyChanged)
cargo rattle-contracts manifest -o target/rattle-manifest.json
cargo rattle-contracts diff old-manifest.json target/rattle-manifest.json --format md --fail-on-removed

# Changed-files-only check against a git ref
cargo rattle-contracts check --changed-since origin/main --deny-unchecked-calls

# Property tests & Kani proof harnesses (primitives, tuples, arrays<=32, Result/Option, collections, &T/&mut T, constructor-backed &self/&mut self methods)
cargo rattle-contracts proptest -o tests/rattle_proptest.rs
cargo rattle-contracts proptest --arbitrary --type-binding T=u32 -o tests/rattle_proptest_generic.rs
cargo rattle-contracts kani -o tests/rattle_kani.rs
cargo rattle-contracts kani --arbitrary --type-binding T=u32 -o tests/rattle_kani_generic.rs
```

## 5. Verification & Anti-Gaming Rules

- Never silence failures with tautologies (`#[requires(true)]`, `#[ensures(x == x)]`) or generic exemption reasons (`todo`, `trivial`, `skip`).
- Keep `#[spec_fn]` free of `&mut`, `unsafe`, `.await`, I/O macros (`println!`, `dbg!`), interior mutability (`Cell`, `RefCell`, `Mutex`, `RwLock`, `Atomic*`), and mutating methods.
- Running generated `proptest` suites requires `cargo add --dev proptest` (plus `cargo add --dev arbitrary --features arbitrary/derive` when `--arbitrary` is used); Kani harnesses require `cargo-kani`.
- Feature flag `core-contracts` and the repo-only `crates/rattle-lint` wrapper (`RATTLE_LINT_DENY=1`) require a nightly toolchain with `rustc-dev`.
