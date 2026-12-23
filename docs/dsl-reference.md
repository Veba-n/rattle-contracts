# DSL, Configuration & CLI Reference

Complete reference for `rattle-contracts` (`0.6.2`) attributes, expression operators, Mode A `#[cfg(kani)]` formal verification lowering, static purity/anti-gaming checks, `rattle.toml` configuration (`[policy]`, `[ratchet]`, `[paths]`, `[verify]`), manifest/`ProofStatus`/baseline schemas, and `cargo rattle-contracts` CLI flags.

---

## Attribute & Macro Reference

All attributes and macros are exported from `rattle_contracts::prelude::*` (and at the crate root `rattle_contracts::*`). Qualified paths such as `#[rattle_contracts::requires(...)]` or `#[rattle_contracts::prelude::ensures(...)]` are also recognized by both the proc-macros and `cargo-rattle-contracts`.

| Attribute / Macro | Applies To | Arguments | Runtime & Static Behavior |
| :--- | :--- | :--- | :--- |
| `#[requires(...)]` | `fn`, method | `expr [, "msg"]` | Evaluated before body execution. Forbids `old(...)` and `ret`. |
| `#[ensures(...)]` | `fn`, method | `expr [, "msg"]` | Evaluated after body execution. Binds return value to `ret`; supports `old(...)`. |
| `#[contract(...)]` | `fn`, method | Comma-separated clauses | Combines `requires`, `ensures`, `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures`, `invariant`, and `spec`. |
| `#[invariant(...)]` | `struct`, `enum` | `expr [, "msg"]` | Implements `rattle_contracts::Invariant::check_invariant(&self) -> bool`. Stack multiple attrs (`&&`-combined). |
| `#[invariant]` | `impl` block | **None** | Injects entry/exit `check_invariant` checks on non-`#[exempt]`, non-`const` methods and `Self`/`Option<Self>`/`Result<Self, _>` constructors. |
| `#[invariant(...)]` | `fn`, method | `expr [, "msg"]` | Checks `expr` at both entry (for `&self`, `&mut self`, `self`) and exit (for `&self`, `&mut self`). |
| `#[loop_invariant(...)]` | `loop`, `while`, `for` | `expr [, "msg"]` | Checked per iteration; must appear inside a `#[contract]`, `#[requires]`, or `#[ensures]` function. |
| `loop_check!(...)` | Statement | `expr [, "msg"]` | Macro for standalone loops outside contracted functions. |
| `#[spec]` | `mod` | **None** | Marks a pure specification module for boundary mapping and spec twins. |
| `#[spec_fn]` | `fn` | **None** | Pure specification helper; rejects `async`, `&mut`, `unsafe` blocks, and interior mutability. |
| `#[opaque]` | `mod`, `struct`, `enum`, `fn` | **None** | Marks an opaque trust boundary; restricts public fields and `internal`/`raw` re-exports. |
| `#[exempt(...)]` | `fn`, method | `reason = "..." [, owner = "..."] [, expires = "YYYY-MM-DD"]` | Justified contract exemption; audited by `cargo-rattle-contracts`. Skips `#[invariant]` injection on `impl` methods. |

### `#[contract(...)]` Clauses & Variant Sugar Expansion

`#[contract(...)]` accepts any combination of the following clauses:

- `requires(expr [, "msg"])` — precondition checked on entry.
- `ensures(expr [, "msg"])` — postcondition checked on exit (`ret` and `old(...)` allowed).
- `ok_ensures(expr [, "msg"])` — checked only when `ret` is `Ok(_)`.
- `err_ensures(expr [, "msg"])` — checked only when `ret` is `Err(_)`.
- `some_ensures(expr [, "msg"])` — checked only when `ret` is `Some(_)`.
- `none_ensures(expr [, "msg"])` — checked only when `ret` is `None`.
- `invariant(expr [, "msg"])` — function-level entry/exit invariant (`old(...)` forbidden).
- `spec(path::to::spec_item)` — associates a specification twin reference in `contracts-manifest.json`.

Exact expansion of `Option`/`Result` variant sugar clauses (`ret` always remains the full `Result<T, E>` or `Option<T>` value):

| Sugar Clause | Proc-Macro Lowering (`rattle-macros`) | Scanner / Manifest IR Form (`rattle-ir`) |
| :--- | :--- | :--- |
| `ok_ensures(expr)` | `(!ret.is_ok() \|\| (expr))` | `ret.is_ok() => (expr)` |
| `err_ensures(expr)` | `(!ret.is_err() \|\| (expr))` | `ret.is_err() => (expr)` |
| `some_ensures(expr)` | `(!ret.is_some() \|\| (expr))` | `ret.is_some() => (expr)` |
| `none_ensures(expr)` | `(!ret.is_none() \|\| (expr))` | `ret.is_none() => (expr)` |

### Stacked Attribute Execution Order

Stacked attributes on the same function (`#[requires(...)]`, `#[ensures(...)]`, `#[invariant(...)]`, `#[contract(...)]`) are coalesced in top-to-bottom source order and lowered into a single wrapper:

1. **Entry checks** (guarded by `if CHECKS_ENABLED`):
   1. Type invariant entry check (when inside `#[invariant] impl`, for `&self`, `&mut self`, or `self`).
   2. Function-level `#[invariant(...)]` clauses (when a `self` receiver exists), in source order.
   3. `#[requires(...)]` / `contract(requires(...))` clauses, in source order.
   4. `old(...)` snapshot capture (only evaluated when `CHECKS_ENABLED` is `true`).
2. **Function body** (wrapped in `__rattle_call_once` for sync `fn` or `async { ... }.await` for `async fn`, so early `return`s still run exit checks).
3. **Exit checks** (guarded by `if CHECKS_ENABLED`):
   1. Type invariant exit check (for `&self`/`&mut self`, or constructors returning `Self`, `Option<Self>`, or `Result<Self, _>`).
   2. Function-level `#[invariant(...)]` exit checks (for `&self`/`&mut self`), in source order.
   3. `#[ensures(...)]` / `*_ensures(...)` clauses, in source order.

### `#[invariant]` Placement Rules

1. **On `struct` or `enum`:** `#[invariant(self.len <= self.cap)]` generates `impl Invariant for MyType`. Multiple `#[invariant(...)]` attributes on the same type are conjoined (`&&`).
2. **On `impl` block:** Use bare `#[invariant]` with **no arguments**. Passing an expression to `#[invariant(...)]` on an `impl` block is a compile error.
   - Methods with `&self` / `&mut self` check `Invariant::check_invariant(self)` on entry and exit.
   - Methods taking `self` by value check `Invariant::check_invariant(&self)` on entry.
   - Associated constructors returning `Self`, `Option<Self>`, or `Result<Self, _>` check the invariant on exit (unwrapping `Some`/`Ok`).
   - `const fn` methods and methods annotated with `#[exempt(...)]` are skipped.

### Mode A `#[cfg(kani)]` Formal Verification Lowering (`kani` Feature)

When the `kani` Cargo feature is enabled on `rattle-contracts` / `rattle-macros` and compiled under `#[cfg(kani)]` (for example via `cargo kani --features kani` or `cargo rattle-contracts verify`):
- **Preconditions (`requires`, entry type/function `invariant`):** Lowered to `::kani::assume(expr)` (assuming entry contracts when verifying a function body or contract boundary).
- **Postconditions (`ensures`, `*_ensures`, exit type/function `invariant`) and `#[loop_invariant]`:** Lowered to `::kani::assert(expr, ...)` so CBMC verifies every path up to the configured unwind bound.
- **Anti-vacuity reachability probe:** Exit checks emit `::kani::cover!(true, "rattle_post_reachable")` (or equivalent post-state cover probe) so Kani detects vacuously-true contracts caused by contradictory or unreachable preconditions (`ProofStatus::Vacuous`).

---

## Expression Operators & Semantics

| Construct | Context | Semantics & Constraints |
| :--- | :--- | :--- |
| `ret` | `ensures`, `*_ensures` | Binds the function's return value (for `async fn`, the awaited `Output`). Function parameters cannot be named `ret`. |
| `old(expr)` | `ensures`, `*_ensures` | Captures `expr` before body execution using autoref specialization (`Copy` copies bitwise without `.clone()`; non-`Copy` `Clone` calls `.clone()`). Skipped completely when `CHECKS_ENABLED` is `false`. |
| `a => b` | Any contract clause | Right-associative short-circuiting implication lowered to `(!(a) \|\| (b))`. Descends into `(...)` but leaves `{...}` `match` arms untouched (max nesting depth: 64). |
| `implies(a, b)` | Any contract clause / manual code | `pub const fn implies(premise: bool, conclusion: bool) -> bool` (`!premise \|\| conclusion`). Evaluates both arguments eagerly as a normal function call; lowered to `(!a \|\| b)` in `proptest`/`kani` codegen. |

**`old(...)` `Copy` vs `Clone` Semantics (`OldCapture`):**
- `old(expr)` lowers to `(&OldCapture(&(#expr))).__rattle_capture()`.
- If `expr` evaluates to a `T: Copy` type, Rust method resolution selects `CopyCapture<T>` implemented for `&OldCapture<'_, T>` and performs a bitwise `*self.0` copy **without** calling `.clone()` (even if `T` also implements `Clone` or `Clone` is expensive/absent).
- If `expr` evaluates to a non-`Copy` `T: Clone` type, resolution falls back to `CloneCapture<T>` implemented for `OldCapture<'_, T>` and calls `self.0.clone()`.
- When `CHECKS_ENABLED` is `false`, `old(...)` expressions and `.clone()` calls are skipped completely.

**Compile-time `old(...)` rejections:**
- `old(...)` inside `#[requires]`, `#[invariant]`, or `#[loop_invariant]`
- Nested `old(old(...))`
- `old(ret)`
- Mutable references (`&mut`) inside `old(...)`

---

## Purity & Anti-Gaming Rules

### Compile-Time Macro Checks (`rattle-macros`)

- Contract expressions reject `unsafe` blocks, assignment (`=`), and `.await`.
- `#[spec_fn]` rejects `async fn`, `&mut self`, `&mut` parameters, and `unsafe` blocks.
- `#[exempt(...)]` validates non-empty `reason = "..."` and ISO `YYYY-MM-DD` `expires = "..."` at compile time.

### Static Enforcement (`cargo rattle-contracts check`)

| Rule ID | Severity | Trigger |
| :--- | :--- | :--- |
| `missing_contract` | Error (baseline-eligible) | In-scope function lacks contracts and `#[exempt]`. |
| `exempt_reason_too_short` | Error | `#[exempt]` `reason` length is below `require_exempt_reason_min_len`. |
| `exempt_reason_generic` | Error | `#[exempt]` `reason` matches a token in `banned_exempt_reasons`. |
| `exempt_missing_owner` | Error | `require_exempt_owner = true` and `owner = "..."` is absent or empty. |
| `exempt_invalid_date` | Error | `expires` is not a valid `YYYY-MM-DD` calendar date. |
| `exempt_expired` | Error | `expires` is earlier than today's UTC date (`enforce_exempt_expiry = true`). |
| `tautology` | Warning (or Error if `deny_tautology`) | Clause is `true` or `x == x` (without `.` member access) when `warn_tautology = true`. |
| `duplicate_clause` | Warning | Repeated identical `requires` or `ensures` clause on the same item. |
| `impure_contract` | Error | Clause uses `unsafe`, `=`, `async`, `.await`, `&mut`, a denied method, or a denied macro. |
| `impure_spec_fn` | Error | `#[spec_fn]` uses `&mut`, interior mutability (`Cell`, `RefCell`, `UnsafeCell`, `Mutex`, `RwLock`, `Atomic*`), or impure body ops. |
| `opaque_leak` | Error | `#[opaque]` module has a `pub use` referencing `internal`, `raw`, or `internal_*`. |
| `opaque_field_leak` | Error | `#[opaque] pub struct` exposes a `pub` field. |
| `trait_contract_weakened` | Warning | Same-name trait impl omits a `ensures` clause declared on the trait method (LSP check). |
| `trait_precondition_strengthened` | Warning | Same-name trait impl adds a `requires` clause absent from the trait method (LSP check). |
| `unchecked_call_boundary` | Error (with `--deny-unchecked-calls`) | Contracted function calls an uncontracted (`missing`) function. |
| `unconstrained_input` / `unconstrained_output` | Warning (with `--warn-io-gaps`) | Parameter or non-`()` return lacks references in `requires`/`ensures`. |
| `opaque_boundary_entry` | Warning (with `--warn-opaque-entries`) | Non-opaque function calls into an `#[opaque]` item. |

---

## `rattle.toml` Schema Reference

All fields use `#[serde(default)]` and are optional.

### `[policy]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `default_scope` | `"pub" \| "pub_crate" \| "all"` | `"pub"` | Minimum item visibility requiring contracts or `#[exempt]`. |
| `require_exempt_reason_min_len` | `usize` | `10` | Minimum trimmed character length for `#[exempt(reason = "...")]`. |
| `banned_exempt_reasons` | `Vec<String>` | `["todo", "fixme", "trivial", "none", "n/a", "skip", "later", "temp"]` | Disallowed placeholder words in exemption reasons. |
| `require_exempt_owner` | `bool` | `false` | Require `owner = "..."` on every `#[exempt]`. |
| `enforce_exempt_expiry` | `bool` | `true` | Fail on expired or invalid `expires = "YYYY-MM-DD"` dates. |
| `warn_tautology` | `bool` | `true` | Emit `tautology` diagnostics for `true` / `x == x`. |
| `deny_tautology` | `bool` | `false` | Escalate `tautology` diagnostics from warning to error. |
| `purity_denied_methods` | `Vec<String>` | `["push", "pop", "insert", "remove", "clear", "write", "send", "set"]` | Method names rejected in contract clauses and `#[spec_fn]` bodies. |
| `purity_denied_macros` | `Vec<String>` | `["println", "eprintln", "print", "eprint", "dbg", "todo", "unimplemented"]` | Macro names rejected in contract clauses and `#[spec_fn]` bodies. |
| `external_contract_attrs` | `Vec<String>` | `[]` | External attribute paths treated as contracts (e.g., `"contracts::requires"`, `"kani::ensures"`). |

### `[ratchet]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `baseline` | `PathBuf` | `"rattle-baseline.json"` | Default baseline file location checked for ratchet hints. |
| `allow_growth` | `bool` | `false` | Allow `baseline --update` to add new uncontracted items without `--allow-growth`. |

### `[paths]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `include` | `Vec<String>` | `["src/**/*.rs"]` | Glob patterns of Rust files to scan. Use `["crates/*/src/**/*.rs"]` at workspace roots. |
| `exclude` | `Vec<String>` | `["target/**", "**/tests/**", "**/benches/**", "**/examples/**"]` | Glob patterns excluded from scanning (`#[cfg(test)]` modules are also skipped). |

### `[verify]`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `backend` | `"kani"` | `"kani"` | Formal verification backend invoked by `cargo rattle-contracts verify`. |
| `harness_path` | `PathBuf` | `"tests/rattle_kani.rs"` | Path where generated `#[cfg(kani)]` verification harnesses are written. |
| `cache_path` | `PathBuf` | `"target/rattle-proof-cache.json"` | Path to the transitive FNV-1a proof cache file. |
| `unwind` | `Option<u32>` | `None` | Optional default CBMC loop/recursion unwind bound (`--default-unwind`). |
| `timeout_secs` | `u64` | `120` | Per-harness verification timeout in seconds. |
| `require_proved` | `bool` | `false` | Fail `verify` (and `check` when enabled) unless items achieve `proved` (or `bounded_proved` with `--allow-bounded`). |
| `arbitrary` | `bool` | `false` | Enable `kani::any::<T>()` fallback for custom parameter types during harness generation. |
| `type_bindings` | `BTreeMap<String, String>` | `{}` | Default generic type bindings (e.g., `type_bindings = { T = "u32" }`). |
| `kani_bin` | `Option<PathBuf>` | `None` | Explicit path to the `cargo-kani` / `kani` binary when overriding `PATH` discovery. |

### `#[cfg_attr]` & `external_contract_attrs` Matching Rules

When scanning source files, `cargo-rattle-contracts` normalizes both `#[cfg_attr(...)]` and external contract attributes:
- **`#[cfg_attr(cond, ...)]` recursion:** Unwraps arbitrary `cfg_attr` conditions recursively up to depth **8** (regardless of active Cargo features), recognizing nested `requires`, `ensures`, `*_ensures`, `invariant`, `contract`, `exempt`, `opaque`, `spec`, `spec_fn`, and configured `external_contract_attrs`.
- **Pattern normalization:** Strips whitespace and leading `::` from both the attribute path and each entry in `policy.external_contract_attrs`. An attribute matches if `norm_attr == norm_pat` or `norm_attr.ends_with("::<norm_pat>")`.
- **Message stripping (`, "msg"`):** For list-style attributes (`#[attr(expr, "msg")]`), tokens after the top-level comma are stripped so only `expr` is extracted into the manifest. Name-value attributes (`#[attr = "expr"]`) are also supported.
- **Closure prefix stripping (`|ret|` / `|result|`):** For `ensures`, `post`, `debug_ensures`, `test_ensures`, `ok_ensures`, `err_ensures`, `some_ensures`, and `none_ensures`, if the extracted expression is a single-argument closure whose parameter is `ret` or `result` (e.g., `#[core::contracts::ensures(|ret| ret > x)]`), the `|ret|` header is stripped so `ret > x` is recorded uniformly.
- **Attribute kind mapping (by final path segment, case-insensitive):**
  - `requires`, `pre`, `debug_requires`, `test_requires` -> `requires`
  - `ensures`, `post`, `debug_ensures`, `test_ensures` -> `ensures`
  - `ok_ensures`, `err_ensures`, `some_ensures`, `none_ensures` -> variant sugar `ensures`
  - `invariant`, `debug_invariant`, `test_invariant` -> `invariants`

---

## Manifest, Baseline & Boundary Map Schemas (`schema_version = 1`)

All JSON artifacts produced by `rattle-ir` and `cargo-rattle-contracts` carry `"schema_version": 1` and validate versions strictly via `validate_schema_version` (empty `{}` or unsupported versions are rejected). Optional fields use `#[serde(default)]` for forward/backward compatibility across `0.3.x`, `0.4.x`, and `0.5.0` `schema_version = 1` tools.

### `ProofStatus` & Manifest Proof Metadata

`ContractItem` in `contracts-manifest.json` carries an optional `proof: ProofInfo` block (omitted during serialization when at its `not_checked` default) and `ManifestSummary` tracks proof counts:

| `ProofStatus` (JSON / snake_case) | Meaning | Gate Behavior (`--require-proved`) |
| :--- | :--- | :--- |
| `not_checked` | No formal verification result recorded (default for `v0.3`/`v0.4` manifests). | Fails `--require-proved`. |
| `proved` | Unbounded Kani verification succeeded with reachable postcondition cover (`rattle_post_reachable`). | Passes. |
| `bounded_proved` | Verification succeeded only under an explicit `--unwind` loop/recursion bound. | Fails `--require-proved` unless `--allow-bounded` is passed. |
| `counterexample` | Solver found a concrete counterexample violating an assertion/contract. | Always fails. |
| `inconclusive` | Solver timed out, errored, or returned an unknown result. | Fails `--require-proved`. |
| `vacuous` | `kani::cover!("rattle_post_reachable")` was unreachable (unsatisfiable `requires` or dead postcondition). | Fails `--require-proved` (vacuous proof rejected). |
| `skipped` | Item was intentionally skipped (e.g., unsupported signature, `async`/`unsafe`, or no constructor). | Fails `--require-proved` when in scope. |

### `rattle-baseline.json` Format & Ratchet Lifecycle

```json
{
  "schema_version": 1,
  "entries": [
    {
      "id": "src::legacy::parse_header",
      "file": "src/legacy.rs",
      "rule": "missing_contract"
    }
  ]
}
```

- Entries are deduplicated and sorted by `(id, file, rule)`.
- Only `baseline_eligible` diagnostics (`missing_contract`) are recorded; hygiene, purity, and opaque violations cannot be suppressed by a baseline.
- **Lifecycle:**
  1. `cargo rattle-contracts baseline` snapshots current `missing_contract` items.
  2. `cargo rattle-contracts check --baseline rattle-baseline.json` downgrades baselined entries to warnings while failing (`exit 1`) on any newly added uncontracted item.
  3. `cargo rattle-contracts baseline --update` removes resolved entries and refuses growth (`exit 2`) unless `--allow-growth` is explicitly passed.

### `map` Output Formats (`text` / `mermaid` / `dot` / `json`)

`cargo rattle-contracts map` builds a `BoundaryMap` (`schema_version = 1`) over all function-like items:
- **`text`:** Lists each node (`id`, `file:line`, `req`, `ens`, `exits`, `out`) followed by `summary: nodes=... edges=... unchecked_edges=... opaque_crossings=... unconstrained_inputs=... unconstrained_outputs=...`.
- **`mermaid`:** Emits `flowchart LR` with node IDs hashed by 6-char FNV-1a suffixes, `[OPAQUE]` tags, `(CONTRACTED)` / `(EXEMPT)` / `(MISSING)` / `(LOCAL)` labels, and `-->` edges (`-.->|UNCHECKED|` for unchecked boundaries, `==>|OPAQUE|` for opaque crossings).
- **`dot`:** Emits `digraph rattle_boundaries { rankdir=LR; ... }` with status colors (`darkgreen`, `gray40`, `crimson`, `steelblue`) and dashed/bold boundary edges.
- **`json`:** Emits the full `BoundaryMap`: `schema_version`, `nodes` (`id`, `file`, `line`, `status`, `proof_status`, `opaque`, `inputs`, `output_ty`, `entry_guards`, `exit_guarantees`, `exit_points`, `unconstrained_inputs`, `constrains_output`), `edges` (`caller`, `callee`, `callee_resolved`, `callee_status`, `crosses_opaque`, `unchecked_boundary`), `findings` (`uncontracted_callee`, `unconstrained_input`, `unconstrained_output`, `opaque_boundary_entry`), and `summary` (including `proved_nodes`).

---

## CLI Reference (`cargo rattle-contracts`)

Can be invoked either as `cargo rattle-contracts <subcommand>` or `cargo-rattle-contracts <subcommand>`.

### Subcommands & Flags

#### `init`
Scaffolds `rattle.toml`, `AGENTS.md`, and optionally `.github/workflows/contracts.yml`, then prints an initial dry-run summary.
- `--root <PATH>` (default `.`)
- `--with-ci` — also writes `.github/workflows/contracts.yml`
- `--force` — overwrite existing scaffold files

#### `check`
Enforces contract coverage, exemption hygiene, tautology, purity, and opaque rules.
- `--root <PATH>` (default `.`)
- `--config <PATH>` — explicit `rattle.toml` path
- `--strict` — override scope to `all` (requires contracts/exemptions on private functions too)
- `--baseline <PATH>` — downgrade baselined `missing_contract` items to warnings; new violations still fail
- `--changed-since <GIT_REF>` — scan only `.rs` files changed relative to `<git-ref>...HEAD` plus working tree changes
- `--format <text|json|github|sarif>` (default `text`) — SARIF outputs `2.1.0` with `uriBaseId: "%SRCROOT%"`
- `--manifest <PATH>` — also write deterministic `contracts-manifest.json`
- `--manifest-in <PATH>` — load precomputed `ProofStatus` entries from a `verify` manifest
- `--deny-unchecked-calls` — error when contracted functions call uncontracted (`missing`) functions
- `--warn-io-gaps` — warn on inputs/outputs unconstrained by `requires`/`ensures`
- `--warn-opaque-entries` — warn when non-opaque functions call `#[opaque]` boundaries
- `--require-proved` — fail (`exit 1`) unless contracted items in `--manifest-in` / `--manifest` have `ProofStatus::Proved` (non-baselined `proof_required` error)
- `--allow-bounded` — permit `ProofStatus::BoundedProved` alongside `Proved` when `--require-proved` is active

#### `verify`
Runs the formal verification backend (`kani`), caches proofs via transitive FNV-1a keys, updates manifest `ProofStatus`, and optionally enforces `--require-proved`.
- `--root <PATH>` (default `.`)
- `--config <PATH>` — explicit `rattle.toml` path
- `--backend <BACKEND>` — verification backend (`kani`, defaults to `[verify].backend`)
- `--manifest <PATH>` — read/write manifest JSON populated with per-item `ProofStatus` and summary proof counts
- `--unwind <N>` — explicit CBMC loop/recursion unwind bound (classifies passing proofs as `bounded_proved`)
- `--timeout-secs <SECS>` — per-harness timeout in seconds (default `120`)
- `--no-cache` — bypass `[verify].cache_path` and re-run verification for all harnesses
- `--require-proved` — exit `1` if any in-scope contracted item is not `proved`
- `--allow-bounded` — permit `bounded_proved` when `--require-proved` is active
- `--include-private` — include private functions in generated harnesses and verification scope
- `--arbitrary` — fall back to `kani::any::<T>()` for custom parameter types
- `--type-binding <PARAM=TYPE>` — bind generic type parameter to a concrete type (repeatable)
- `--format <text|json|github|sarif>` — diagnostic output format
- `-o, --output <PATH>` — write generated `#[cfg(kani)]` harnesses to file (defaults to `[verify].harness_path`)
- `--kani-bin <PATH>` — override `cargo-kani` / `kani` executable path

#### `map`
Builds an input/output/boundary call graph across the workspace.
- `--root <PATH>` (default `.`), `--config <PATH>`, `--strict`
- `--format <text|mermaid|dot|json>` (default `text`)
- `-o, --output <PATH>` — write to file instead of stdout

#### `baseline`
Generates or shrinks `rattle-baseline.json` for gradual ratchet adoption.
- `--root <PATH>` (default `.`), `--config <PATH>`, `--strict`
- `--output <PATH>` — defaults to `[ratchet].baseline` (`rattle-baseline.json`)
- `--update` — update existing baseline; removes resolved entries and refuses growth unless allowed
- `--allow-growth` — allow `--update` to add new entries

#### `manifest`
Emits a deterministic sorted `contracts-manifest.json` (`schema_version = 1`).
- `--root <PATH>` (default `.`), `--config <PATH>`, `--strict`
- `-o, --output <PATH>` (default `contracts-manifest.json`)

#### `diff`
Compares two `contracts-manifest.json` snapshots for PR review (`ContractAdded`, `ContractRemoved`, `PreconditionChanged`, `PostconditionChanged`, `InvariantChanged`, `ImplOnlyChanged`, `ProofStatusChanged`, etc.).
- `<OLD> <NEW>` — positional paths to old and new manifest JSON files
- `--format <md|json>` (default `md`)
- `--fail-on-removed` — exit `1` if `has_removed_contracts` is `true`

#### `proptest` / `kani`
Generates runnable `proptest` property tests or `#[cfg(kani)]` proof harnesses from manifest contracts.
- `--root <PATH>` (default `.`), `--config <PATH>`
- `--manifest <PATH>` — read precomputed manifest instead of scanning `--root`
- `--crate-name <NAME>` — override detected crate name
- `--include-private` — include private functions in generated tests/harnesses
- `--arbitrary` — fall back to `arbitrary::Arbitrary` (`proptest`) or `kani::any::<T>()` (`kani`) for custom parameter types
- `--type-binding <PARAM=TYPE>` — bind generic type parameter to a concrete type (repeatable, e.g., `--type-binding T=u32`)
- `-o, --output <PATH>` — write generated Rust source to file instead of stdout

#### `doctor`
Probes local `rustc`, `rustup` nightly (`rustc-dev`), `cargo-kani`, `rattle.toml`, `rattle-baseline.json`, and `proptest` dev-dependency readiness.
- `--root <PATH>` (default `.`)

### Exit Codes

| Code | Meaning |
| :---: | :--- |
| `0` | Success (no errors; `diff` without removed contracts or without `--fail-on-removed`). |
| `1` | Policy/check error(s) in `check`, or `has_removed_contracts == true` with `diff --fail-on-removed`. |
| `2` | Runtime/CLI error: missing explicit `--config`, invalid TOML/JSON, invalid `--type-binding`, invalid `--changed-since` git ref, or rejected baseline growth. |

### Deductive & Refinement Bridges (`v0.6.0`)

- **Features (`rattle-macros` / `rattle-contracts`):** `creusot` (`impl ::creusot_contracts::Invariant` + `result`/`old(...)`), `flux` (non-`old` scalar/slice `.len()` refinement subset via `flux_rs::sig`), and `kani-contracts` (Mode B `-Zfunction-contracts` with `(*__rattle_res)` and `#[kani::modifies]` note). Each is gated with `#[cfg(feature = "...")]` and emits `#[cfg_attr(...)]` + `#[allow(unknown_lints, unexpected_cfgs)]`.
- **CLI & config:** `verify --backend <kani|creusot|flux|verus>` accepts `--verifier-bin <PATH>` (keeping `--kani-bin`), `[verify].verifier_bin` in `rattle.toml`, and `cargo rattle-contracts verus` emits standalone `verus! { ... }` modules (`old(self).field`, `==>`, pure `#[spec_fn]`, skipping unsupported/unavailable bodies without `external_body`/`admit()`). `doctor` also probes `cargo-creusot`, `cargo-flux`, `rustc-flux`, and `verus`.
- **Soundness guards:** `ProofStatus::Proved` (`backend: "creusot"|"flux"|"verus"`) stays distinct from `BoundedProved` (Kani `--unwind`); `audit_no_proof_escapes` blocks `trusted`, `admit()`, `#[verifier::admit]`, `#[verifier::external_body]`, `assume(false)`, `proof_assert!(false)`, `kani::assume(false)`, and `ensures(true)`.

### Environment Variables (`rattle-lint` Nightly Companion)

| Variable | Values | Effect |
| :--- | :--- | :--- |
| `RATTLE_LINT_SKIP_CRATES` | Comma-separated crate names (e.g., `rattle_core,rattle_ir`) | Skips HIR/Ty inspection for listed workspace/dependency crates when running under `RUSTC_WORKSPACE_WRAPPER`. |
| `RATTLE_LINT_DENY` | `1` or `true` | Causes `rattle-lint` to exit with `ExitCode::FAILURE` if `callbacks.findings > 0`. |
