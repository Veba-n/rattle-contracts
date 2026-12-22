# Examples Walkthrough

End-to-end walkthroughs of the three workspace examples (`examples/bank_account`, `examples/bounded_ring_buffer`, `examples/no_std_sensor`), `SARIF v2.1.0` CI output, and the nightly `rattle-lint` HIR/Ty workflow.

---

## 1. `examples/bank_account` — `Result` Contracts, Type Invariants & `proptest`

Located at [`examples/bank_account`](https://github.com/Veba-n/rattle-contracts/tree/main/examples/bank_account).

### Key Source Pattern (`src/lib.rs`)

```rust
use rattle_contracts::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant]
impl Account {
    #[contract(
        requires(credit_limit > 0, "credit limit must be positive"),
        ok_ensures(ret.as_ref().unwrap().balance() == initial && ret.as_ref().unwrap().credit_limit() == credit_limit),
        err_ensures(initial > credit_limit),
    )]
    pub fn new(initial: u64, credit_limit: u64) -> Result<Self, &'static str> {
        if initial > credit_limit {
            return Err("initial balance exceeds credit limit");
        }
        Ok(Self { balance: initial, credit_limit })
    }

    #[contract(
        requires(amount > 0, "deposit amount must be positive"),
        ensures(ret.is_ok() => self.balance() == old(self.balance()) + amount),
    )]
    pub fn deposit(&mut self, amount: u64) -> Result<(), &'static str> {
        let next = self.balance.checked_add(amount).ok_or("overflow")?;
        if next > self.credit_limit {
            return Err("credit limit exceeded");
        }
        self.balance = next;
        Ok(())
    }

    #[exempt(reason = "pure field accessor guaranteed by type invariant")]
    pub fn balance(&self) -> u64 {
        self.balance
    }
}
```

Why this pattern works cleanly everywhere:
- `Account` keeps `balance` and `credit_limit` private, while exposing `#[exempt]` getters (`balance()`, `credit_limit()`) referenced by `ok_ensures` and `ensures`.
- Because `Account` exposes a public constructor (`Account::new(...) -> Result<Self, &'static str>`), `cargo rattle-contracts proptest` can synthesize valid instances for `&mut self` methods (`deposit`, `withdraw`) in an external integration test under `tests/`.

### Static Enforcement & Boundary Map

```bash
cargo rattle-contracts check --root examples/bank_account \
  --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
```

Actual output:

```text
summary: checked=6 contracted=4 exempt=2 missing=0 coverage=100.00% tautologies=0 opaque_violations=0
```

(`checked=6` covers `Account`, `new`, `deposit`, `withdraw`, `balance`, `credit_limit`; private `src/main.rs::main` is excluded under default `pub` scope.)

Render the boundary map as Mermaid:

```bash
cargo rattle-contracts map --root examples/bank_account --format mermaid
```

Actual output:

```mermaid
flowchart LR
    nsrc__lib__Account__balance_fba53f["balance (EXEMPT)\nin: self -> out: u64\nreq:0 ens:0 exits:1"]
    nsrc__lib__Account__credit_limit_775e19["credit_limit (EXEMPT)\nin: self -> out: u64\nreq:0 ens:0 exits:1"]
    nsrc__lib__Account__deposit_0f5bad["deposit (CONTRACTED)\nin: self, amount -> out: Result &lt; () , & 'static str &gt;\nreq:1 ens:1 exits:3"]
    nsrc__lib__Account__new_61cb2e["new (CONTRACTED)\nin: initial, credit_limit -> out: Result &lt; Self , & 'static str &gt;\nreq:1 ens:2 exits:2"]
    nsrc__lib__Account__withdraw_9ce3fb["withdraw (CONTRACTED)\nin: self, amount -> out: Result &lt; () , & 'static str &gt;\nreq:1 ens:2 exits:2"]
    nsrc__main__main_793b26["main (LOCAL)\nin: () -> out: ()\nreq:0 ens:0 exits:1"]
    nsrc__main__main_793b26 --> nsrc__lib__Account__deposit_0f5bad
    nsrc__main__main_793b26 --> nsrc__lib__Account__withdraw_9ce3fb
```

### Generated `proptest` Suite (`tests/rattle_proptests.rs`)

```bash
cargo rattle-contracts proptest --root examples/bank_account -o examples/bank_account/tests/rattle_proptests.rs
cargo test -p example-bank-account --tests
```

Actual generated snippet (`examples/bank_account/tests/rattle_proptests.rs`):

```rust
proptest! {
    #[test]
    fn prop_src_lib_account_deposit(ctor_initial in proptest::arbitrary::any::<u64>(), ctor_credit_limit in proptest::arbitrary::any::<u64>(), amount in proptest::arbitrary::any::<u64>()) {
        proptest::prop_assume!(ctor_credit_limit > 0);
        let mut __self = match example_bank_account::Account::new(ctor_initial, ctor_credit_limit) {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        proptest::prop_assume!(amount > 0);
        let __rattle_old_0 = (__self . balance ()).clone();
        let ret = __self.deposit(amount);
        proptest::prop_assert!((! (ret . is_ok ()) || (__self . balance () == __rattle_old_0 + amount)));
        proptest::prop_assert!(::rattle_contracts::Invariant::check_invariant(&__self));
    }
    // ... plus `prop_src_lib_account_new` and `prop_src_lib_account_withdraw`
}
```

Running `cargo test -p example-bank-account --tests` passes all **3/3** generated property tests.

---

## 2. `examples/bounded_ring_buffer` — `#[spec]`, `#[opaque]`, `#[loop_invariant]`

Located at [`examples/bounded_ring_buffer`](https://github.com/Veba-n/rattle-contracts/tree/main/examples/bounded_ring_buffer).

### Key Source Pattern (`src/main.rs`)

```rust
#[spec]
pub mod ring_spec {
    use rattle_contracts::prelude::*;

    #[spec_fn]
    pub fn within_capacity(len: usize, cap: usize) -> bool {
        len <= cap
    }

    #[spec_fn]
    pub fn sum_slice(values: &[u32]) -> u64 {
        let mut total = 0u64;
        for v in values {
            total += u64::from(*v);
        }
        total
    }
}

#[opaque]
pub mod ring {
    use super::ring_spec;
    use rattle_contracts::prelude::*;

    #[opaque]
    #[derive(Debug)]
    #[invariant(self.len <= self.cap && self.buf.len() == self.cap)]
    pub struct RingBuffer {
        buf: Vec<u32>,
        head: usize,
        len: usize,
        cap: usize,
    }
    // ...
    #[ensures(ret == ring_spec::sum_slice(&self.buf))]
    pub fn raw_backing_sum(&self) -> u64 {
        let mut idx = 0usize;
        let mut acc = 0u64;
        #[loop_invariant(idx <= self.buf.len())]
        while idx < self.buf.len() {
            acc += u64::from(self.buf[idx]);
            idx += 1;
        }
        acc
    }
}
```

### Static Check & Boundary Map

```bash
cargo rattle-contracts check --root examples/bounded_ring_buffer \
  --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
```

Actual output:

```text
summary: checked=7 contracted=7 exempt=0 missing=0 coverage=100.00% tautologies=0 opaque_violations=0
```

```bash
cargo rattle-contracts map --root examples/bounded_ring_buffer --format mermaid
```

Actual output:

```mermaid
flowchart LR
    nsrc__main__main_793b26["main (LOCAL)\nin: () -> out: ()\nreq:0 ens:0 exits:1"]
    nsrc__main__ring__RingBuffer__is_empty_8986b2["is_empty [OPAQUE] (CONTRACTED)\nin: self -> out: bool\nreq:0 ens:1 exits:1"]
    nsrc__main__ring__RingBuffer__len_ae730a["len [OPAQUE] (CONTRACTED)\nin: self -> out: usize\nreq:0 ens:1 exits:1"]
    nsrc__main__ring__RingBuffer__pop_464424["pop [OPAQUE] (CONTRACTED)\nin: self -> out: Option &lt; u32 &gt;\nreq:0 ens:2 exits:2"]
    nsrc__main__ring__RingBuffer__push_b6fafa["push [OPAQUE] (CONTRACTED)\nin: self, value -> out: bool\nreq:0 ens:2 exits:2"]
    nsrc__main__ring__RingBuffer__raw_backing_sum_12338e["raw_backing_sum [OPAQUE] (CONTRACTED)\nin: self -> out: u64\nreq:0 ens:1 exits:1"]
    nsrc__main__ring__RingBuffer__with_capacity_5473f6["with_capacity [OPAQUE] (CONTRACTED)\nin: cap -> out: Self\nreq:1 ens:1 exits:1"]
    nsrc__main__ring_spec__sum_slice_d238f9["sum_slice (LOCAL)\nin: values -> out: u64\nreq:0 ens:0 exits:1"]
    nsrc__main__ring_spec__within_capacity_2eaf06["within_capacity (LOCAL)\nin: len, cap -> out: bool\nreq:0 ens:0 exits:1"]
    nsrc__main__ring__RingBuffer__raw_backing_sum_12338e --> nsrc__main__ring__RingBuffer__len_ae730a
```

### Why `bounded_ring_buffer` Stays `#[opaque]` (and How to Target `proptest`)

In `examples/bounded_ring_buffer`:
1. `RingBuffer` is intentionally `#[opaque]` inside a binary crate (`src/main.rs`) with **private fields** (`buf`, `head`, `len`, `cap`) so external callers cannot violate the ring invariant by mutating indices directly (`check` forbids `pub` fields on `#[opaque] pub struct`).
2. Because `ensures(...)` clauses reference `self.len`, `self.cap`, and `self.buf` directly, running `cargo rattle-contracts proptest --root examples/bounded_ring_buffer` emits tests referencing `__self.len`, `__self.cap`, `__self.buf`, and unconstrained `ctor_cap in proptest::arbitrary::any::<usize>()`, which cannot compile from an external `tests/*.rs` integration test against a private-field binary crate.
3. **To target `proptest` on an `#[opaque]` type:**
   - Put the `#[opaque]` module and `#[spec]` module in `src/lib.rs` (keeping struct fields private!).
   - Expose `#[exempt(reason = "pure field accessor guaranteed by type invariant")]` getters (`pub fn len(&self) -> usize`, `pub fn cap(&self) -> usize`, `pub fn peek_slot(&self, idx: usize) -> u32`).
   - Reference those getters (`self.len()`, `self.cap()`) in `ensures(...)` instead of raw private fields.
   - Bound `cap` in `#[requires(cap > 0 && cap <= 4096)]` so `proptest` does not attempt `vec![0; usize::MAX]` and OOM.

---

## 3. `examples/no_std_sensor` — Standalone `#![no_std]` with `custom-handler` & `audit-only`

Located at [`examples/no_std_sensor`](https://github.com/Veba-n/rattle-contracts/tree/main/examples/no_std_sensor) (kept outside the root `[workspace]` so it retains its own `[dependencies]` feature profile).

### Configuration & Source (`Cargo.toml` + `src/lib.rs`)

```toml
# examples/no_std_sensor/Cargo.toml
[dependencies]
rattle-contracts = { path = "../../crates/rattle-contracts", default-features = false, features = ["runtime-checks", "audit-only", "custom-handler"] }
```

```rust
#![no_std]

use core::sync::atomic::{AtomicUsize, Ordering};
use rattle_contracts::prelude::*;
use rattle_contracts::{ContractViolation, set_violation_handler};

static VIOLATIONS: AtomicUsize = AtomicUsize::new(0);

#[exempt(reason = "global violation telemetry callback required by custom-handler")]
pub fn on_violation(_v: &ContractViolation<'_>) {
    VIOLATIONS.fetch_add(1, Ordering::Relaxed);
}

#[contract(
    requires(raw <= 4095, "12-bit ADC sample out of range"),
    ensures(ret <= 3300),
)]
pub fn adc_to_millivolts(raw: u16) -> u16 {
    ((u32::from(raw) * 3300) / 4095) as u16
}

#[exempt(reason = "initialization helper wiring audit callback for embedded host")]
pub fn init_audit_hook() {
    set_violation_handler(on_violation);
}

#[ensures(ret == VIOLATIONS.load(Ordering::Relaxed))]
pub fn violation_count() -> usize {
    VIOLATIONS.load(Ordering::Relaxed)
}
```

### Verification Commands & Output

```bash
cargo check --manifest-path examples/no_std_sensor/Cargo.toml
cargo rattle-contracts check --root examples/no_std_sensor \
  --deny-unchecked-calls --warn-opaque-entries --warn-io-gaps
```

Actual `check` output:

```text
summary: checked=4 contracted=2 exempt=2 missing=0 coverage=100.00% tautologies=0 opaque_violations=0
```

For Cortex-M0 (`thumbv6m-none-eabi`), add `"portable-atomic"` to `rattle-contracts` features because `thumbv6m` lacks native `target_has_atomic = "ptr"`.

---

## 4. `SARIF v2.1.0` Output Structure (`--format sarif`)

Running `check --format sarif` emits a SARIF `2.1.0` document ready for `github/codeql-action/upload-sarif@v3`. Actual output from running `cargo rattle-contracts check --root examples/bank_account --strict --warn-io-gaps --format sarif`:

```json
{
  "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
  "runs": [
    {
      "results": [
        {
          "level": "error",
          "locations": [
            {
              "physicalLocation": {
                "artifactLocation": {
                  "uri": "src/main.rs",
                  "uriBaseId": "%SRCROOT%"
                },
                "region": {
                  "startLine": 3
                }
              }
            }
          ],
          "message": {
            "text": "function `src::main::main` lacks contract (`#[requires]`/`#[ensures]`/`#[contract]`) or justified `#[exempt(reason = \"...\")]`"
          },
          "ruleId": "missing_contract"
        }
      ],
      "tool": {
        "driver": {
          "informationUri": "https://github.com/Veba-n/rattle-contracts",
          "name": "cargo-rattle-contracts",
          "rules": [
            {
              "defaultConfiguration": {
                "level": "error"
              },
              "id": "missing_contract",
              "shortDescription": {
                "text": "missing_contract"
              }
            }
          ],
          "version": "0.4.1"
        }
      }
    }
  ],
  "version": "2.1.0"
}
```

Key SARIF guarantees:
- File URIs normalize `\` to `/`, percent-encode non-unreserved bytes, and set `"uriBaseId": "%SRCROOT%"`.
- `region.startLine` is clamped to `>= 1`.
- `tool.driver.rules` aggregates each emitted `ruleId` with the highest severity (`"error"` overrides `"warning"`).

---

## 5. Nightly `rattle-lint` HIR / `TyCtxt` Workflow

When you need macro-expanded verification (for example, catching `Cell`/`Mutex`/`Atomic*` wrapped behind type aliases inside `#[spec_fn]` or validating macro-expanded items), use the repo-only `rattle-lint` companion on nightly Rust:

```bash
# 1. Verify toolchain readiness (`rustc-dev` component on nightly)
rustup toolchain install nightly --component rustc-dev
cargo rattle-contracts doctor

# 2. Build rattle-lint once
cargo +nightly build --manifest-path crates/rattle-lint/Cargo.toml

# 3. Run as RUSTC_WORKSPACE_WRAPPER on a target crate
RUSTC_WORKSPACE_WRAPPER="$PWD/crates/rattle-lint/target/debug/rattle-lint" \
RATTLE_LINT_SKIP_CRATES="rattle_core,rattle_ir,rattle_macros" \
RATTLE_LINT_DENY=1 \
  cargo +nightly check -p example-bounded-ring-buffer
```

Diagnostic codes emitted by `rattle-lint`:
- `rattle-lint[impure_spec_fn]` — a `#[spec_fn]` accepts, returns, or evaluates an expression of type `Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`, or `Atomic*` after type checking.
- `rattle-lint[missing_contract_hir]` — a public non-trait-impl item lacks `__RATTLE_MARKER_CONTRACT`, `__RATTLE_MARKER_EXEMPT`, `__RATTLE_MARKER_SPEC_FN`, and contract attributes after macro expansion.
