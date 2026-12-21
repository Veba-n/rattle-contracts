# Rattle Contracts Guardrails

When working in a Rust repository that uses `rattle-contracts` or contains `rattle.toml`:

- Write or update `#[contract]`, `#[requires]`, `#[ensures]`, or `#[invariant]` alongside code edits on public items.
- Use `#[exempt(reason = "...")]` only with a concrete reason (>= 10 characters; never `todo`, `fixme`, `trivial`, `none`, `n/a`, `skip`, `later`, or `temp`).
- Keep contract expressions and `#[spec_fn]` helpers pure (no `&mut`, `unsafe`, `.await`, I/O macros, interior mutability, or mutating methods).
- Never bypass gates with tautologies (`#[requires(true)]`, `#[ensures(x == x)]`) or by passing `--allow-growth` to `baseline --update`.
- Run `cargo rattle-contracts check --deny-unchecked-calls` before finishing changes that touch Rust source files.
