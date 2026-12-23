# Architecture & Internals

Technical reference for the `rattle-contracts` (`0.6.2`) workspace: crate layering, proc-macro & Mode A `#[cfg(kani)]` lowering, `rattle-ir` canonical data model (`ProofStatus`, FNV-1a, `diff`, `BoundaryMap`), static scanner/codegen/`verify` pipelines with transitive proof caching, security invariants, and the nightly `rattle-lint` HIR/Ty companion.

---

## 1. Workspace & Crate Layering

`rattle-contracts` separates `#![no_std]` runtime primitives, compile-time proc-macro expansion, deterministic manifest/diff IR, static enforcement/codegen, and optional nightly compiler lints into six crates:

```mermaid
flowchart TD
    User["User Crate (Edition 2021/2024, std or #![no_std])"] --> Facade["rattle-contracts (Public Facade & prelude::*)"]
    Facade --> Core["rattle-core (#![no_std] Runtime: CHECKS_ENABLED, OldCapture, handle_violation)"]
    Facade --> Macros["rattle-macros (Proc-Macro DSL: #[contract], #[requires], #[ensures], #[invariant])"]
    Macros -. "emits calls to __core & HIR markers" .-> Core
    Macros -. "optional nightly bridge (core-contracts)" .-> CoreContracts["core::contracts (#![feature(contracts)])"]

    CLI["cargo-rattle-contracts (CLI 1.88+ Ed.2024: syn Scanner, Ratchet, SARIF, proptest/kani)"] --> IR["rattle-ir (ContractManifest v1, FNV-1a, diff_manifests, BoundaryMap)"]
    User -. "scanned as .rs source & Cargo.toml" .-> CLI

    Lint["rattle-lint (Nightly rustc_private HIR/Ty Companion)"] -. "reads __RATTLE_MARKER_* & TyCtxt" .-> User
    Macros -. "injects __RATTLE_MARKER_*" .-> Lint
```

| Crate | Edition / MSRV | Role |
| :--- | :--- | :--- |
| `rattle-core` | `2021` / `1.71+` (`defmt` `1.81+`) | Zero-mandatory-alloc `#![no_std]` runtime (`CHECKS_ENABLED`, `ContractViolation`, `Invariant`, `OldCapture`, `handle_violation`, `implies`). |
| `rattle-macros` | `2021` / `1.71+` | Attribute & function-like proc-macros (`#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`, `#[opaque]`, `#[exempt]`, `loop_check!`). |
| `rattle-contracts` | `2021` / `1.71+` | Public facade re-exporting `rattle-core` (`__core` + `prelude::*`) and `rattle-macros`, plus `loop_check!`. |
| `rattle-ir` | `2021` / `1.71+` | Serializable IR (`ContractManifest`, `ManifestDiff`, `BoundaryMap`) with `schema_version = 1` and 64-bit FNV-1a hashing. |
| `cargo-rattle-contracts` | `2024` / `1.88+` | Standalone `syn`-based static scanner, ratchet baseline manager, SARIF/GitHub reporter, boundary mapper, and `proptest`/`kani` generator. |
| `rattle-lint` | `2024` / Nightly (`rustc-dev`) | Repo-only `rustc_driver` wrapper verifying post-expansion HIR markers and `TyCtxt` interior-mutability purity. |

---

## 2. Proc-Macro Lowering Pipeline (`rattle-macros`)

All function-level contract attributes (`#[contract]`, `#[requires]`, `#[ensures]`, `#[invariant]`) converge in `lower_fn_with_type_invariant` (`crates/rattle-macros/src/lower.rs`).

### 2.1 Stacked Attribute Coalescing

`coalesce_fn_attrs` drains the function's remaining attributes in top-to-bottom source order:
- Recognizes unqualified names (`requires`, `ensures`, `invariant`, `contract`, `exempt`) as well as `rattle_contracts::*`, `rattle_macros::*`, and `rattle_contracts::prelude::*`.
- Accumulates all clauses into a single `ParsedContracts` struct (`requires`, `ensures`, `invariants`, `specs`).
- Keeps `#[exempt(...)]` and non-rattle attributes (e.g., `#[inline]`, `#[allow(...)]`, `#[doc = ...]`) intact on the emitted function.
- Rejects `const fn` at compile time, directing callers to `#[exempt(...)]` because runtime contract dispatch is invalid in const evaluation.
- Rejects parameters named `ret` when any `ensures` clause is present, and rejects `ret` inside `ensures` on unit `()` functions.

### 2.2 Lowered Execution & Check Order

```text
1. Entry checks (inside `if ::rattle_contracts::__core::CHECKS_ENABLED`):
   a. Type invariant entry check (inside `#[invariant] impl`, for `&self`, `&mut self`, or `self`)
   b. Function-level `#[invariant(...)]` clauses (when a `self` receiver exists)
   c. `#[requires(...)]` clauses in source order
   d. `old(...)` snapshot capture (only when `CHECKS_ENABLED == true`, stored in `Option` bindings)
2. Body execution (unconditionally executed even when `CHECKS_ENABLED == false`)
3. Exit checks (inside `if ::rattle_contracts::__core::CHECKS_ENABLED`):
   a. Unwrap `old(...)` `Option::Some` snapshots
   b. Type invariant exit check (for `&self`/`&mut self`, or constructors returning `Self` / `Option<Self>` / `Result<Self, _>`)
   c. Function-level `#[invariant(...)]` exit checks (for `&self`/`&mut self`)
   d. `#[ensures(...)]` / `*_ensures(...)` clauses in source order
4. Return `ret`
```

When no `old(...)` expressions exist, `entry_checks`, `body_call`, and `exit_checks` use flat `if CHECKS_ENABLED { ... }` blocks with zero `Option` overhead.

### 2.3 `OldCapture` Autoref Copy-vs-Clone Specialization

`old(expr)` captures a pre-state snapshot without forcing `Clone` on `Copy` types or moving out of borrowed receivers. `rattle-macros` rewrites each `old(expr)` to a generated binding `__rattle_old_N`:

```rust
let __rattle_old_0 = {
    use ::rattle_contracts::__core::{CloneCapture as _, CopyCapture as _};
    (&::rattle_contracts::__core::OldCapture(&(#expr))).__rattle_capture()
};
```

In `rattle-core`:
- `CopyCapture<T>` is implemented for `&OldCapture<'_, T>` where `T: Copy` (performs `*self.0`, bitwise copy without `.clone()`).
- `CloneCapture<T>` is implemented for `OldCapture<'_, T>` where `T: Clone` (performs `self.0.clone()`).

Because Rust method resolution probes `&OldCapture` (auto-ref) before `OldCapture` (deref/value), `Copy` values always resolve to `CopyCapture` and non-`Copy` `Clone` values fall back to `CloneCapture`. `OldExtractor` rejects `old(...)` in `requires`/`invariant`/`loop_invariant`, nested `old(old(...))`, `old(ret)`, and `&mut` inside `old(...)`.

### 2.4 `__rattle_call_once` and `fill_elided_lifetimes`

Early `return` statements inside a contracted function body must still pass through exit checks and postconditions. Wrapping the original body in a closure or `async` block solves early returns, but bare closures (`|| { ... }`) can break type inference when a method returns `&mut T` or elided-lifetime references (`fn get(&self) -> &str`, `fn peek(&self) -> Option<&i32>`).

`rattle-macros` handles synchronous bodies with:
- `::rattle_contracts::__core::__rattle_call_once(|| -> FilledReturnTy { ... })`, where `__rattle_call_once<R, F: FnOnce() -> R>(f: F) -> R` anchors closure return inference.
- `fill_elided_lifetimes(ty)` rewrites elided reference lifetimes (`&T` / `&mut T`) in the return annotation to `&'_ T` / `&'_ mut T` (skipping `Type::BareFn` and `ParenthesizedGenericArguments`) so the closure return annotation is valid in Edition 2021 while preserving lifetime coercion.
- For `impl Trait` return types (`returns_impl_trait`), the closure return annotation is omitted so RPIT inference continues to work.

### 2.5 `unsafe fn`, `async fn`, and `core-contracts` Guard

- **`unsafe fn` (Edition 2021 preservation):** In Rust 2021 (and with `unsafe_op_in_unsafe_fn`), moving an `unsafe fn` body into a closure or `async` block loses the enclosing `unsafe` context and triggers `E0133`. When `item_fn.sig.unsafety.is_some()`, `lower.rs` wraps the original body as `#[allow(unused_unsafe)] unsafe #original_block` inside the closure or `async` block.
- **`async fn`:** Sync `__rattle_call_once` cannot await, so `async fn` lowers to `let ret #ret_ty_annot = async { #original_block }.await;`, binding `ret` to the awaited `Output` (not the outer `Future`).
- **Nightly `core-contracts` & Mode A `kani` bridges:**
  - When `--features core-contracts` is active, `lower.rs` emits `#[::core::contracts::requires(#expr)]` and `#[::core::contracts::ensures(|ret| #ens_expr)]`. Two guards apply:
    1. Clauses containing `old(...)` are excluded from `::core::contracts::ensures` (only checked by Rattle's runtime wrapper).
    2. `async fn` never emits `#[::core::contracts::ensures(|ret| ...)]`, because `core::contracts::ensures` sees `ret` as `impl Future` rather than the awaited `Output`.
  - When `--features kani` is active, `lower.rs` emits Mode A `#[cfg(kani)]` instrumentation alongside runtime checks (`#[cfg(not(kani))]` retains runtime dispatch):
    1. `requires(...)` and entry `invariant` checks emit `::kani::assume(...)`.
    2. `ensures(...)`, `*_ensures(...)`, exit `invariant` checks, and `#[loop_invariant]` emit `::kani::assert(...)`.
    3. Exit checks emit `::kani::cover!(true, "rattle_post_reachable")` as an anti-vacuity reachability probe so unsatisfiable preconditions cannot silently pass as `proved`.

### 2.6 `CHECKS_ENABLED` Precedence & `handle_violation` Dispatch

`rattle_core::CHECKS_ENABLED` is a compile-time `pub const bool`:

```rust
pub const CHECKS_ENABLED: bool = !cfg!(feature = "runtime-checks-off")
    && (cfg!(feature = "runtime-checks")
        || (cfg!(feature = "runtime-checks-debug") && cfg!(debug_assertions)));
```

Precedence order: `runtime-checks-off` (`false`) > `runtime-checks` (`true`) > `runtime-checks-debug` (`cfg!(debug_assertions)`) > `false`. Because it is a `const bool`, LLVM dead-code-eliminates entry checks, `old(...)` captures, and exit checks when `CHECKS_ENABLED` is `false`.

When a clause evaluates to `false` at runtime, `rattle_core::handle_violation(ContractViolation<'_>)` dispatches in strict order:
1. **`custom-handler`:** Loads `CUSTOM_HANDLER: AtomicPtr<()>` (`Acquire`). If non-null, calls the registered `fn(&ContractViolation<'_>)` and **returns immediately** (short-circuits telemetry and panic).
2. **`tracing`:** Emits structured `tracing::error!` event (`kind`, `function`, `file`, `line`, `column`, `expression`, `message`).
3. **`log`:** Emits `log::error!` formatted message.
4. **`defmt`:** Emits `defmt::error!` (`ContractViolation` implements `defmt::Format`).
5. **`audit-only` vs panic:** If `cfg!(feature = "audit-only")`, returns cleanly; otherwise `panic!`s with kind, function, file/line/column, expression, and optional message.

On targets without `target_has_atomic = "ptr"` (such as `thumbv6m-none-eabi`), `rattle-core` emits a `compile_error!` if `custom-handler` is enabled without `portable-atomic`.

---

## 3. `rattle-ir` Canonical Data Model

`rattle-ir` defines the interchange format shared by `cargo-rattle-contracts` and downstream CI tools.

### 3.1 `ContractManifest` & `schema_version = 1` Compatibility

`MANIFEST_SCHEMA_VERSION` is `1`. Every `ContractManifest` records `schema_version`, `workspace_root`, deterministically sorted `items` (sorted by `(id, file, line, kind)`), and computed `summary` (`total_checked`, `contracted`, `exempt`, `missing`, `coverage_pct`, `tautology_warnings`, `opaque_violations`, plus proof counts). Each `ContractItem` also carries `proof: ProofInfo` (`status: ProofStatus` among `not_checked`, `proved`, `bounded_proved`, `counterexample`, `inconclusive`, `vacuous`, `skipped`), omitted when at its `not_checked` default.

- **Forward/backward compatibility:** `ContractItem`, `ParamSpec`, `ExemptionInfo`, `ProofInfo`, `ManifestSummary`, and `ContractManifest` use `#[serde(default)]` on optional fields (such as `generics`, `inputs`, `calls`, `unconstrained_inputs`, `constrains_output`, `exit_points`, `requires`, `ensures`, `invariants`, `loop_invariants`, `spec_refs`, `exempt`, `proof`), so older minimal `schema_version = 1` manifests (e.g., `v0.3.0`/`v0.4.x` manifests lacking `generics` or `proof`) deserialize cleanly.
- **Strict version gate:** `ContractManifest::from_json` runs `validate_schema_version(manifest.schema_version, 1, "manifest")`, rejecting `{}` (`schema_version 0`) or unknown versions (`99`) with an explicit error.

### 3.2 Deterministic 64-Bit FNV-1a Body Hashing

`rattle_ir::fnv1a_hex` computes an unkeyed 64-bit FNV-1a hash (offset basis `0xcbf29ce484222325`, prime `0x0100000001b3`) formatted as 16 lowercase hexadecimal digits (`format!("{hash:016x}")`). Hashing normalized function bodies into `ContractItem::body_hash` guarantees cross-platform, cross-run determinism without `HashMap` randomization.

### 3.3 `diff_manifests` Classification

`diff_manifests(old, new)` builds ordered `BTreeMap<&str, &ContractItem>` views by `id` and emits `ManifestDiff` (`schema_version = 1`, `entries`, `has_removed_contracts`):

| Diff Condition | Emitted `DiffKind` |
| :--- | :--- |
| New item with contract / exempt / opaque | `ContractAdded`, `ExemptionAdded`, `OpaqueBoundaryChanged` |
| Removed item with contract / exempt / opaque | `ContractRemoved` (sets `has_removed_contracts = true`), `ExemptionRemoved`, `OpaqueBoundaryChanged` |
| Contracted <-> uncontracted on existing `id` | `ContractAdded` or `ContractRemoved` (sets `has_removed_contracts = true`) |
| Clause vector changes on contracted item | `PreconditionChanged`, `PostconditionChanged`, `InvariantChanged`, `LoopInvariantChanged`, `SpecRefChanged` |
| Exemption changes | `ExemptionAdded`, `ExemptionRemoved`, `ExemptionReasonChanged` |
| `opaque` flag toggled | `OpaqueBoundaryChanged` |
| `proof.status` changed (excluding newly added `NotChecked`) | `ProofStatusChanged` |
| **Zero contract/exempt/opaque changes**, `old.body_hash != new.body_hash` | **`ImplOnlyChanged`** |

### 3.4 `BoundaryMap`

`build_boundary_map(manifest)` (`BOUNDARY_MAP_SCHEMA_VERSION = 1`) constructs a caller/callee & I/O graph over function-like items (`Fn`, `Method`, `TraitMethod`):
- **Nodes (`BoundaryNode`):** Status, `proof_status` (`ProofStatus`), `opaque` flag, `inputs`, `output_ty`, `entry_guards`, `exit_guarantees`, `exit_points`, `unconstrained_inputs`, `constrains_output`.
- **Edges (`BoundaryEdge`):** Resolves `calls` via exact ID first, then unique short name, preferring same-file or same-module candidates on collisions. Flags `unchecked_boundary` (contracted caller invokes resolved `Missing` callee) and `crosses_opaque` (non-opaque caller enters an `opaque` callee).
- **Findings (`BoundaryFinding`):** `uncontracted_callee`, `unconstrained_input`, `unconstrained_output`, `opaque_boundary_entry` (with `BoundarySummary::proved_nodes` counting `proved` + `bounded_proved`).

---

## 4. `cargo-rattle-contracts` Static Scanner & Codegen Pipeline

### 4.1 `syn` Parsing & Attribute Normalization

1. **File discovery:** Walks `--root` respecting `.gitignore` (`ignore` crate) and filtering against `[paths].include` / `[paths].exclude` globs.
2. **`#[cfg(test)]` skipping:** `has_cfg_test` skips `#[cfg(test)]` modules and functions during scanning so unit tests never trigger `missing_contract` or require exemptions.
3. **`#[cfg_attr(...)]` recursion:** `collect_meta` recurses into `#[cfg_attr(cond, ...)]` up to depth `8`, normalizing nested `requires`, `ensures`, `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures`, `invariant`, `contract`, `exempt`, `opaque`, `spec`, `spec_fn`, and configured `external_contract_attrs`.
4. **`external_contract_attrs` matching:** Strips leading `::` and whitespace from patterns, matches exact path or `::suffix`, extracts the expression before `, "msg"` (for list attrs) or value (for name-value attrs), strips 1-argument `|ret|` / `|result|` closure prefixes on `ensures`-family attributes, and maps `pre`/`debug_requires`/`test_requires` -> `requires`, `post`/`debug_ensures`/`test_ensures` -> `ensures`, `debug_invariant`/`test_invariant` -> `invariant`.
5. **Cross-platform paths & `mod.rs`:** `strip_root_prefix` handles relative roots, canonicalized roots, Windows verbatim `\\?\` prefixes, and backslash normalization. `mod_stem_from_rel` strips `.rs` and trailing `::mod` so `src/foo/mod.rs` resolves to module `src::foo`.

### 4.2 Incremental Git Diff (`--changed-since`)

`git_changed_rs_files(root, git_ref)` validates `git_ref`, runs:
- `git -C <root> -c core.quotepath=false diff --name-only --relative --end-of-options <git_ref>...HEAD --`
- `git -C <root> -c core.quotepath=false status --porcelain --untracked-files=all` (stripping `rev-parse --show-prefix` when `--root` is a subdirectory of the git repo)

Only changed `.rs` files matching `[paths]` are rescanned.

### 4.3 Reporting Formats & `SARIF v2.1.0`

`render_diagnostics` emits:
- `text`: human-readable `error[rule]: file:line — msg` + `summary: ...` line.
- `json`: `{ "diagnostics": [...], "summary": { ... } }`.
- `github`: `::error file=...,line=...,title=...::...` + `::notice title=rattle-summary::...`.
- `sarif`: SARIF `2.1.0` (`$schema: "https://json.schemastore.org/sarif-2.1.0.json"`), `tool.driver.name = "cargo-rattle-contracts"`, `rules` aggregated by highest observed severity, and `physicalLocation.artifactLocation` using percent-encoded forward-slash URIs with `"uriBaseId": "%SRCROOT%"` and `region.startLine >= 1`.

### 4.4 `proptest` & `kani` Codegen Pipeline

- **Crate name resolution (`detect_crate_name`):** Reads `<root>/Cargo.toml` and prefers `[lib].name` over `[package].name` (normalizing `-` to `_`). For single-member `[workspace]` roots without `[package]`/`[lib]`, resolves the single member's `Cargo.toml`. Multi-member workspace roots require `--root <pkg>` or `--crate-name <name>`.
- **`implies` lowering:** Token-level rewriter in `codegen.rs` lowers `implies(a, b)` (respecting identifier boundaries so `my_implies(...)` and `obj.implies(...)` are untouched, and handling nested calls) to `(!(a) || (b))`; `a => b` already lowers to `!(a) || (b)`.
- **Constructor-backed methods:** Indexes public constructors (`new`, `with_capacity`, `default`) returning `Self`, `Option<Self>`, or `Result<Self, _>`, assumes constructor `requires(...)`, unwraps `Some`/`Ok` (returning `Ok(())` or `kani::assume` on `None`/`Err`), calls `&self`/`&mut self` methods, and asserts exit guarantees.
- **`check_invariant` dependency guard:** `manifest_allows_rattle_invariant` checks `<workspace_root>/Cargo.toml` `[dependencies]`, `[dev-dependencies]`, and `[target.*.dependencies]` for `rattle-contracts`. If present, emits `::rattle_contracts::Invariant::check_invariant(&__self)`; if absent (e.g., pure `external_contract_attrs` crates), emits a `// NOTE: skipped ...` comment instead of broken code.
- **Explicit skips:** `async fn`, `unsafe fn`, unsupported parameter types (without `--arbitrary`), and methods without a matching public constructor emit `// SKIPPED ...` comments and increment the `Skipped:` header count.

### 4.5 `verify` Runner, Deductive Backends & Transitive FNV-1a Proof Cache

`cargo rattle-contracts verify` orchestrates formal verification across `VerifierBackend` (`kani`, `creusot`, `flux`, `verus`) in four stages:
1. **Harness / module generation & scoping:** Scans the crate, generates `#[cfg(kani)]` harnesses to `[verify].harness_path` (or standalone `verus! { ... }` modules via `verus` codegen), respects `--include-private`, `--arbitrary`, and `--type-binding`, and records `skipped` items when an item falls outside the backend's supported subset (`flux` non-`old` scalar/slice subset; `verus` unsupported/unavailable bodies without `external_body`/`admit()`).
2. **Macro feature gating & anti-escape-hatch audit:** `rattle-macros` gates `#[cfg(feature = "creusot"|"flux"|"kani-contracts")]` via `#[cfg_attr(...)]` with `#[allow(unknown_lints, unexpected_cfgs)]` (`creusot` emits `impl Invariant` on structs + `result`/`old(...)`; `kani-contracts` Mode B targets `-Zfunction-contracts` with `(*result)` and notes `#[kani::modifies]`). `audit_no_proof_escapes` rejects `trusted`, `admit()`, `external_body`, `assume(false)`, and `ensures(true)`.
3. **Transitive FNV-1a cache key:** Computes a deterministic 64-bit FNV-1a key per item covering the item's own contracts and `body_hash`, the transitive closure of resolved callees' contracts/`body_hash`es, and active verification options (`backend`, `unwind`, `arbitrary`, `type_bindings`). Unless `--no-cache` is passed, cache hits in `[verify].cache_path` restore prior `ProofStatus` without re-invoking the backend.
4. **Execution, classification & proof gate:** Invokes the selected backend and classifies outcomes into `ProofStatus`: `proved` (reused across `kani` unbounded, `creusot`, `flux`, and `verus` with `backend` metadata), `bounded_proved` (`kani` pass under explicit `--unwind`), `counterexample`, `vacuous` (unreachable cover probe), `inconclusive`, or `skipped`. Writes updated `ProofInfo` and summary counts to `--manifest` and enforces `--require-proved` (`check --require-proved [--allow-bounded]` applies the same gate over precomputed manifests).

---

## 5. Security & Reliability Invariants

- **Bounded file reads:** `read_to_string_bounded` enforces `MAX_SOURCE_BYTES` (`16 MiB`) on Rust source / `Cargo.toml` / `rattle.toml` reads and `MAX_JSON_BYTES` (`64 MiB`) on `rattle-baseline.json` and `contracts-manifest.json` reads, preventing unbounded memory allocation on malformed inputs.
- **Git-ref validation (`validate_git_ref`):** Rejects empty refs, refs starting with `-`, `..` ranges (while permitting `...` only internally in the constructed diff argument), and any character outside `[A-Za-z0-9._/~^@+-]`, and passes `--end-of-options` before `<git_ref>...HEAD`.
- **GitHub workflow command escaping:** `escape_github_data` escapes `%`, `\r`, `\n`; `escape_github_prop` additionally escapes `:` and `,` to prevent log/annotation injection in CI.
- **No `unreachable_unchecked`:** `rattle-core` never invokes `core::hint::unreachable_unchecked` or turns contract checks into UB optimization hints.
- **Zero silent omissions:** Skipped generated tests/harnesses (`// SKIPPED ...`), skipped `Invariant::check_invariant` checks (`// NOTE: skipped ...`), invalid `schema_version`s, and baseline growth attempts all surface explicit diagnostics or errors.

---

## 6. Companion Nightly `rattle-lint` (HIR / `TyCtxt`)

`crates/rattle-lint` (`#![feature(rustc_private)]`) acts as a `RUSTC_WORKSPACE_WRAPPER` using `rustc_driver::Callbacks::after_analysis` for teams that want post-macro-expansion verification on nightly:

1. **Stable HIR markers:** Instead of fragile span heuristics, `rattle-macros` injects zero-cost `#[doc(hidden)] const __RATTLE_MARKER_CONTRACT: () = ();` (and `__RATTLE_MARKER_SPEC_FN`, `__RATTLE_MARKER_EXEMPT`) at the top of lowered blocks. `rattle-lint` walks `ExprKind::Block` / `ExprKind::Closure` (`detect_rattle_markers`) and falls back to `tcx.hir_attrs` for tool/derive-helper attributes.
2. **Type-level `#[spec_fn]` purity (`IMPURE_TYPE_FRAGMENTS`):** Inspects `tcx.fn_sig` inputs/output and every expression type in `tcx.typeck(def_id).node_types().items_in_stable_order()` for `core::cell::{Cell, RefCell, UnsafeCell}`, `std::sync::{Mutex, RwLock}` (including `poison` / `nonpoison` paths), and `core::sync::atomic::Atomic*`.
3. **Post-expansion public coverage:** Reports `rattle-lint[missing_contract_hir]` on public non-trait-impl functions lacking markers/attributes.
4. **Controls:**
   - `RATTLE_LINT_SKIP_CRATES="crate_a,crate_b"` — comma-separated crate names skipped during workspace runs.
   - `RATTLE_LINT_DENY=1` (or `true`) — exits with `ExitCode::FAILURE` when `callbacks.findings > 0`.
