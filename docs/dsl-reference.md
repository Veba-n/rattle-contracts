# DSL, Configuration & CLI Reference

Complete reference for `rattle-contracts` (`0.4.0`) attributes, expression operators, static purity/anti-gaming checks, `rattle.toml` configuration, and `cargo rattle-contracts` CLI flags.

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

### `#[contract(...)]` Clauses

`#[contract(...)]` accepts any combination of the following clauses:

- `requires(expr [, "msg"])` — precondition checked on entry.
- `ensures(expr [, "msg"])` — postcondition checked on exit (`ret` and `old(...)` allowed).
- `ok_ensures(expr [, "msg"])` — lowers to `(!ret.is_ok() || (expr))`; checked when `ret` is `Ok(_)`. `ret` remains the full `Result<T, E>` (e.g., `ret.as_ref().unwrap()`).
- `err_ensures(expr [, "msg"])` — lowers to `(!ret.is_err() || (expr))`; checked when `ret` is `Err(_)`.
- `some_ensures(expr [, "msg"])` — lowers to `(!ret.is_some() || (expr))`; checked when `ret` is `Some(_)`.
- `none_ensures(expr [, "msg"])` — lowers to `(!ret.is_none() || (expr))`; checked when `ret` is `None`.
- `invariant(expr [, "msg"])` — function-level entry/exit invariant (`old(...)` forbidden).
- `spec(path::to::spec_item)` — associates a specification twin reference in `contracts-manifest.json`.

### `#[invariant]` Placement Rules

1. **On `struct` or `enum`:** `#[invariant(self.len <= self.cap)]` generates `impl Invariant for MyType`. Multiple `#[invariant(...)]` attributes on the same type are conjoined (`&&`).
2. **On `impl` block:** Use bare `#[invariant]` with **no arguments**. Passing an expression to `#[invariant(...)]` on an `impl` block is a compile error.
   - Methods with `&self` / `&mut self` check `Invariant::check_invariant(self)` on entry and exit.
   - Methods taking `self` by value check `Invariant::check_invariant(&self)` on entry.
   - Associated constructors returning `Self`, `Option<Self>`, or `Result<Self, _>` check the invariant on exit (unwrapping `Some`/`Ok`).
   - `const fn` methods and methods annotated with `#[exempt(...)]` are skipped.

---

## Expression Operators & Semantics

| Construct | Context | Semantics & Constraints |
| :--- | :--- | :--- |
| `ret` | `ensures`, `*_ensures` | Binds the function's return value (for `async fn`, the awaited `Output`). Function parameters cannot be named `ret`. |
| `old(expr)` | `ensures`, `*_ensures` | Captures `expr` before body execution using autoref specialization (`Copy` copies bitwise without `.clone()`; non-`Copy` `Clone` calls `.clone()`). Skipped completely when `CHECKS_ENABLED` is `false`. |
| `a => b` | Any contract clause | Right-associative short-circuiting implication lowered to `(!(a) \|\| (b))`. Descends into `(...)` but leaves `{...}` `match` arms untouched (max nesting depth: 64). |
| `implies(a, b)` | Any contract clause / manual code | `pub const fn implies(premise: bool, conclusion: bool) -> bool` (`!premise \|\| conclusion`). Evaluates both arguments eagerly as a normal function call; lowered to `(!a \|\| b)` in `proptest`/`kani` codegen. |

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
- `--deny-unchecked-calls` — error when contracted functions call uncontracted (`missing`) functions
- `--warn-io-gaps` — warn on inputs/outputs unconstrained by `requires`/`ensures`
- `--warn-opaque-entries` — warn when non-opaque functions call `#[opaque]` boundaries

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
Compares two `contracts-manifest.json` snapshots for PR review (`Added`, `Removed`, `ContractChanged`, `ImplOnlyChanged`, etc.).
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
