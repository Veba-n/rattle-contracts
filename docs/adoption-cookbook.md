# Adoption Cookbook

Copy-pasteable recipes for adopting `rattle-contracts` (`0.4.0`) in greenfield libraries, multi-crate workspaces, `#![no_std]` firmware, `async`/`unsafe` code, property/formal testing, and GitHub Actions CI.

---

## 1. Greenfield Edition 2021 Library Crate (`rustc 1.71+`)

```toml
# Cargo.toml
[package]
name = "bounded-ledger"
version = "0.1.0"
edition = "2021"
rust-version = "1.71"

[dependencies]
rattle-contracts = "0.4.0"
```

```rust
// src/lib.rs
use rattle_contracts::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant] // Bare `#[invariant]` on `impl` enforces `Account::check_invariant`
impl Account {
    #[contract(
        requires(credit_limit > 0, "credit limit must be positive"),
        ok_ensures(ret.as_ref().unwrap().balance() == initial),
        err_ensures(initial > credit_limit),
    )]
    pub fn new(initial: u64, credit_limit: u64) -> Result<Self, &'static str> {
        if initial > credit_limit {
            return Err("initial balance exceeds credit limit");
        }
        Ok(Self { balance: initial, credit_limit })
    }

    #[contract(
        requires(amount > 0, "withdraw amount must be positive"),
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

---

## 2. Legacy Multi-Crate Cargo Workspace Ratchet

Workspace roots typically have no root `src/` directory, so set `[paths].include` in `rattle.toml`:

```toml
# rattle.toml at workspace root
[policy]
default_scope = "pub"
require_exempt_reason_min_len = 10

[ratchet]
baseline = "rattle-baseline.json"
allow_growth = false

[paths]
include = ["crates/*/src/**/*.rs"]
exclude = ["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]
```

Ratchet workflow:

```bash
# 1. Snapshot legacy uncontracted public items once
cargo rattle-contracts baseline

# 2. Enforce: existing baselined items warn; NEW uncontracted items fail (exit 1)
cargo rattle-contracts check --baseline rattle-baseline.json

# 3. Fast PR check on changed Rust files only
cargo rattle-contracts check --baseline rattle-baseline.json --changed-since origin/main

# 4. Compare manifests in PR review (distinguishes contract edits from ImplOnlyChanged)
cargo rattle-contracts manifest -o target/head-manifest.json
cargo rattle-contracts diff target/base-manifest.json target/head-manifest.json --format md --fail-on-removed

# 5. Shrink baseline as teams add contracts (refuses growth without --allow-growth)
cargo rattle-contracts baseline --update
```

---

## 3. Embedded `#![no_std]` Targets

### Cortex-M0 / M0+ (`thumbv6m-none-eabi`, no native pointer CAS atomics)

`thumbv6m-none-eabi` lacks native `target_has_atomic = "ptr"`. Enable `portable-atomic` alongside `custom-handler`, and use `log` or `defmt` (MSRV `1.81+` for `defmt`):

```toml
[dependencies]
rattle-contracts = { version = "0.4.0", default-features = false, features = [
  "runtime-checks",
  "audit-only",
  "custom-handler",
  "portable-atomic",
  "defmt", # or "log"
] }
```

```rust
#![no_std]

use portable_atomic::{AtomicUsize, Ordering};
use rattle_contracts::prelude::*;
use rattle_contracts::{ContractViolation, set_violation_handler};

static VIOLATIONS: AtomicUsize = AtomicUsize::new(0);

#[exempt(reason = "global violation telemetry callback required by custom-handler")]
pub fn on_violation(_v: &ContractViolation<'_>) {
    VIOLATIONS.fetch_add(1, Ordering::Relaxed);
}

#[exempt(reason = "firmware startup hook registering contract violation handler")]
pub fn init_contracts() {
    set_violation_handler(on_violation);
}

#[contract(
    requires(raw <= 4095, "12-bit ADC sample out of range"),
    ensures(ret <= 3300),
)]
pub fn adc_to_millivolts(raw: u16) -> u16 {
    ((u32::from(raw) * 3300) / 4095) as u16
}
```

### Cortex-M4F / M7 (`thumbv7em-none-eabihf`, native pointer atomics)

Targets with native `target_has_atomic = "ptr"` can use `custom-handler` without `portable-atomic`, and optionally `tracing`:

```toml
[dependencies]
rattle-contracts = { version = "0.4.0", default-features = false, features = [
  "runtime-checks-debug",
  "custom-handler",
  "tracing",
] }
```

---

## 4. `async fn`, `unsafe fn`, Elided Lifetimes, `where` Clauses & `#[opaque]`

All of the following compile cleanly on Edition 2021 (`1.71+`) and Edition 2024:

```rust
use rattle_contracts::prelude::*;

#[derive(Debug)]
#[invariant(self.items.len() <= self.cap)]
pub struct BoundedVec<T>
where
    T: Clone,
{
    items: Vec<T>,
    cap: usize,
}

#[invariant]
impl<T> BoundedVec<T>
where
    T: Clone,
{
    #[requires(cap > 0)]
    #[ensures(ret.cap == cap)]
    pub fn with_capacity(cap: usize) -> Self {
        Self { items: Vec::with_capacity(cap), cap }
    }

    // Elided reference lifetimes (`&str`, `Option<&T>`) are preserved by the macro wrapper.
    #[requires(idx < self.items.len())]
    #[ensures(ret.is_some())]
    pub fn get_checked(&self, idx: usize) -> Option<&T> {
        self.items.get(idx)
    }
}

#[contract(
    requires(!input.is_empty()),
    ensures(ret.len() == input.len()),
)]
pub async fn normalize_async(input: &str) -> String {
    input.to_ascii_lowercase()
}

/// # Safety
/// `ptr` must be non-null and aligned for reads of `u32`.
#[contract(
    requires(!ptr.is_null(), "raw pointer must be non-null"),
    ensures(ret >= 0),
)]
pub unsafe fn read_nonnull_u32(ptr: *const u32) -> u64 {
    u64::from(unsafe { *ptr })
}

#[opaque]
pub mod vault_boundary {
    use rattle_contracts::prelude::*;

    #[opaque]
    pub struct SealedKey {
        bytes: [u8; 32], // private: `pub` fields on `#[opaque] pub struct` fail check
    }

    #[requires(seed != 0)]
    #[ensures(ret.bytes[0] == seed)]
    pub fn derive(seed: u8) -> SealedKey {
        let mut bytes = [0u8; 32];
        bytes[0] = seed;
        SealedKey { bytes }
    }
}
```

---

## 5. `proptest` & `kani` Workflows

```toml
# Cargo.toml
[dev-dependencies]
proptest = "1"
arbitrary = { version = "1", features = ["derive"] } # only needed with `--arbitrary`
```

```bash
# Generate runnable property tests (supports constructor-backed &self / &mut self methods)
cargo rattle-contracts proptest -o tests/rattle_proptest.rs
cargo test --tests

# Generic functions/types + custom types implementing `arbitrary::Arbitrary`
cargo rattle-contracts proptest --arbitrary --type-binding T=u32 -o tests/rattle_proptest_generic.rs

# Generate #[cfg(kani)] harnesses
cargo rattle-contracts kani --arbitrary --type-binding T=u32 -o tests/rattle_kani.rs
cargo kani
```

**Practical tips for generated tests:**
- **Accessor pattern for private fields:** Expose `#[exempt(reason = "pure field accessor guaranteed by type invariant")] pub fn len(&self) -> usize` and reference `self.len()` inside `ensures(...)` instead of private fields like `self.len`, so generated external integration tests in `tests/` compile without field-visibility errors.
- **Avoid `usize` capacity OOMs:** When a constructor or function takes a `cap: usize` / `len: usize` used to allocate (`Vec::with_capacity(cap)`), constrain it in `#[requires(cap > 0 && cap <= 4096)]` (or `<= 1024`). Otherwise `proptest` or `kani` can sample `usize::MAX` and abort with OOM.
- **Skipped items:** `async fn`, `unsafe fn`, and `&self`/`&mut self` methods whose type lacks a discovered public `new` / `with_capacity` / `default` constructor are emitted with `// SKIPPED ...` comments rather than broken code.

---

## 6. GitHub Actions CI + SARIF `v2.1.0` Code Scanning

```yaml
name: Rattle Contracts

on:
  pull_request:
  push:
    branches: [main]

permissions:
  security-events: write
  contents: read

jobs:
  contracts:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install cargo-rattle-contracts --locked
      - name: Enforce contracts & emit SARIF 2.1.0 (%SRCROOT%)
        run: |
          cargo rattle-contracts check \
            --baseline rattle-baseline.json \
            --deny-unchecked-calls \
            --warn-opaque-entries \
            --warn-io-gaps \
            --format sarif > target/rattle.sarif
        continue-on-error: true
      - uses: github/codeql-action/upload-sarif@v3
        with:
          sarif_file: target/rattle.sarif
      - name: Enforce hard exit gate
        run: cargo rattle-contracts check --baseline rattle-baseline.json --format github
```

---

## 7. Troubleshooting FAQ

**`#[invariant]` on `impl` fails to compile with "takes no arguments"**
: `#[invariant(expr)]` goes on the `struct` or `enum` definition. The `impl` block takes bare `#[invariant]` with no arguments.

**Enabling `runtime-checks-off` in one dependency disables checks across the whole workspace**
: Cargo unifies features across dependencies. Put `runtime-checks-off` (and `audit-only`) only on top-level binary profiles/builds, never in library crate `[dependencies]`. Prefer `custom-handler` in shared libraries.

**`core-contracts` or `rattle-lint` fails on stable `rustc`**
: Both the `core-contracts` feature (`#![feature(contracts)]`) and `crates/rattle-lint` (`rustc_private`) require a nightly toolchain (`rustup toolchain install nightly --component rustc-dev`). Run `cargo rattle-contracts doctor` to check readiness.

**`tracing` or `custom-handler` fails to compile on `thumbv6m-none-eabi`**
: Cortex-M0 (`thumbv6m-none-eabi`) lacks native pointer CAS atomics (`target_has_atomic = "ptr"`). Enable `"portable-atomic"` with `"custom-handler"`, and use `"log"` or `"defmt"` (`rustc 1.81+`) instead of `"tracing"` (which requires native pointer atomics, e.g., `thumbv7em-none-eabihf`).

**`cargo rattle-contracts check` prints `0 items checked in Cargo workspace root`**
: The default `[paths].include` is `["src/**/*.rs"]`. In a multi-crate workspace, set `include = ["crates/*/src/**/*.rs"]` in `rattle.toml` or pass `--root crates/my-crate`.

**`check` fails on existing functions even though `rattle-baseline.json` exists**
: Ratchet mode is opt-in per invocation: pass `--baseline rattle-baseline.json` to `cargo rattle-contracts check`. Without `--baseline`, the CLI prints a `note:` reminder on stderr and treats all `missing_contract` findings as errors.
