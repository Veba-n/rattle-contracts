# Contract Workflow (`rattle-contracts`)

This repository enforces Design-by-Contract on public APIs via `rattle-contracts` and `cargo rattle-contracts`.

## Rules for Humans and AI Agents
1. **Write or update contracts alongside code:** Every required function must carry `#[requires(...)]`, `#[ensures(...)]`, `#[contract(...)]`, or a justified `#[exempt(reason = "...")]` (>= 10 characters, no generic placeholders like `todo`/`trivial`).
2. **Keep specifications pure:** Put abstract reference helpers inside `#[spec]` modules with `#[spec_fn]`; avoid `&mut`, `unsafe`, I/O macros, or mutating methods inside contracts.
3. **Preserve `#[opaque]` boundaries:** Callers must rely on the public contract, not exposed internal fields.
4. **Never game the gate:** Do not write tautologies such as `#[requires(true)]` or `#[ensures(x == x)]`.
5. **Verify before merging:**
   - `cargo rattle-contracts check --deny-unchecked-calls`
   - `cargo rattle-contracts map --format text`
   - `cargo rattle-contracts manifest -o contracts-manifest.json`
   - `cargo rattle-contracts diff old-manifest.json contracts-manifest.json --format md`
   - `cargo rattle-contracts proptest -o tests/rattle_proptest.rs` / `cargo rattle-contracts kani -o tests/rattle_kani.rs` (when public contracts change)
   Review changed contracts carefully; `ImplOnlyChanged` entries indicate behavior-contract stability.
