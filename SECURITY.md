# Security Policy

## Reporting a Vulnerability

Please report security vulnerabilities privately through [GitHub Security Advisories](https://github.com/Veba-n/rattle-contracts/security/advisories/new) rather than opening a public issue.

### Supported Versions

| Version | Supported | Notes |
| :--- | :---: | :--- |
| `0.4.x` | Yes | Active maintenance (`libs` MSRV `1.71+`, CLI `1.88+`) |
| `0.3.x` | No | Upgrade to `0.4.x` (`schema_version = 1` manifests and baselines remain compatible) |

## `unsafe` Code Policy and Invariants

`rattle-core` (`#![no_std]`) contains **one** `unsafe` block in the entire workspace:

- **Location:** `try_custom_handler` in `crates/rattle-core/src/lib.rs` (compiled only when `--features custom-handler` is enabled).
- **Operation:** `core::mem::transmute::<*mut (), ViolationHandler>(ptr)` on the pointer loaded from `CUSTOM_HANDLER` (`AtomicPtr<()>`).
- **Safety invariants:**
  1. Compile-time `const _` assertions verify `size_of::<ViolationHandler>() == size_of::<*mut ()>()` and `align_of::<ViolationHandler>() == align_of::<*mut ()>()`.
  2. `CUSTOM_HANDLER` is private to `rattle-core` and is only ever written by `set_violation_handler(handler: ViolationHandler)` (`handler as *mut ()` with `Ordering::Release`) or cleared to `null_mut()` by `clear_violation_handler`.
  3. `try_custom_handler` loads with `Ordering::Acquire` and returns early if `ptr.is_null()` before transmuting.
- **No `unreachable_unchecked`:** Runtime contract failures never invoke `core::hint::unreachable_unchecked`; they call the registered custom handler or `panic!` (unless `audit-only` is active).

## Schema and CLI Input Safety

- **IR Schema Stability (`schema_version = 1`):** `ContractManifest`, `BoundaryMap`, `ManifestDiff`, and `BaselineFile` use additive `#[serde(default)]` fields within `schema_version = 1` and reject unknown schema versions explicitly via `rattle_ir::validate_schema_version` so incompatible future formats fail loudly instead of silently misparsing.
- **CLI Boundaries (`cargo-rattle-contracts`):** Source and JSON inputs are read through regular-file checks with bounded size limits (`MAX_SOURCE_BYTES = 16 MiB`, `MAX_JSON_BYTES = 64 MiB`), and `--changed-since <git-ref>` validates refs against flag injection and `..` range syntax before invoking `git`.
