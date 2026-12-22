#![no_std]

//! Stable-Rust Design-by-Contract inspired by Anthropic's Rattle.
//!
//! > Independent community project — not affiliated with or endorsed by Anthropic.
//! >
//! > Repository: <https://github.com/Veba-n/rattle-contracts>
//!
//! `rattle-contracts` provides procedural-macro contracts (`#[requires]`, `#[ensures]`,
//! `#[contract]`, `#[invariant]`, `#[loop_invariant]`, `#[spec]`, `#[spec_fn]`,
//! `#[opaque]`, `#[exempt]`) backed by a `#![no_std]` runtime (`rattle-core`).
//!
//! # Quickstart
//!
//! ```rust
//! use rattle_contracts::prelude::*;
//!
//! #[invariant(self.balance >= self.reserved)]
//! struct Wallet {
//!     balance: u64,
//!     reserved: u64,
//! }
//!
//! #[invariant]
//! impl Wallet {
//!     #[requires(balance >= reserved)]
//!     fn new(balance: u64, reserved: u64) -> Self {
//!         Self { balance, reserved }
//!     }
//!
//!     #[contract(
//!         requires(amount > 0),
//!         ok_ensures(self.reserved == old(self.reserved) + amount),
//!         err_ensures(self.reserved == old(self.reserved)),
//!     )]
//!     fn try_reserve(&mut self, amount: u64) -> Result<u64, &'static str> {
//!         let available = self.balance - self.reserved;
//!         if amount > available {
//!             return Err("insufficient funds");
//!         }
//!         self.reserved += amount;
//!         Ok(self.balance - self.reserved)
//!     }
//!
//!     #[exempt(reason = "pure read-only balance accessor", expires = "2099-12-31")]
//!     fn available(&self) -> u64 {
//!         self.balance - self.reserved
//!     }
//! }
//!
//! let mut wallet = Wallet::new(100, 20);
//! assert_eq!(wallet.available(), 80);
//! assert_eq!(wallet.try_reserve(30), Ok(50));
//! assert!(wallet.try_reserve(60).is_err());
//! assert_eq!(wallet.available(), 50);
//! ```
//!
//! # Specification Modules and Material Implication
//!
//! Pure specification helpers (`#[spec]` / `#[spec_fn]`) and implication (`a => b` inside
//! contract attributes, or [`implies`] in ordinary Rust expressions) keep behavioral
//! invariants explicit and reusable:
//!
//! ```rust
//! use rattle_contracts::prelude::*;
//!
//! #[spec]
//! mod math_spec {
//!     use rattle_contracts::prelude::*;
//!
//!     #[spec_fn]
//!     pub fn within_cap(val: u32, cap: u32) -> bool {
//!         implies(cap > 0, val <= cap)
//!     }
//! }
//!
//! #[requires(math_spec::within_cap(used, cap))]
//! #[ensures(enforce_cap => ret <= cap)]
//! fn clamped_add(used: u32, delta: u32, cap: u32, enforce_cap: bool) -> u32 {
//!     let sum = used.saturating_add(delta);
//!     if enforce_cap && cap > 0 {
//!         sum.min(cap)
//!     } else {
//!         sum
//!     }
//! }
//!
//! assert_eq!(clamped_add(5, 10, 12, true), 12);
//! assert_eq!(clamped_add(5, 10, 0, false), 15);
//! ```
//!
//! # Crate Overview & Cargo Features
//!
//! - [`prelude`] — re-exports the contract attributes, [`Invariant`], and [`implies`].
//! - [`loop_check!`] — standalone loop invariant check outside contracted functions.
//! - [`CHECKS_ENABLED`], [`ClauseKind`], [`ContractViolation`] — runtime check configuration and violation metadata.
//! - `set_violation_handler` / `clear_violation_handler` *(requires `custom-handler`)* — process-wide violation hook.
//!
//! | Feature | Default | Effect |
//! |---|---|---|
//! | `std` | Yes | Enables `std` support in `rattle-core` |
//! | `runtime-checks-debug` | Yes | Checks active only when `debug_assertions` is enabled |
//! | `runtime-checks` | No | Forces checks on in all profiles (including `--release`) |
//! | `runtime-checks-off` | No | Disables all emitted contract checks and `old(...)` captures |
//! | `audit-only` | No | Emits telemetry without panicking on violation |
//! | `custom-handler` | No | Enables `set_violation_handler` / `clear_violation_handler` |
//! | `log` / `tracing` / `defmt` | No | Emits structured violation diagnostics via the chosen backend |
//! | `portable-atomic` | No | Pointer-atomics fallback for `custom-handler` on targets without native atomics |
//! | `core-contracts` | No | Nightly-only emission of `core::contracts` hooks |
//! | `kani` | No | Emits dual `#[cfg(kani)]` (`kani::assume` / `kani::assert`) and runtime checks |
//!
//! # Further Documentation
//!
//! - [DSL Reference](https://github.com/Veba-n/rattle-contracts/blob/main/docs/dsl-reference.md)
//! - [Adoption Cookbook](https://github.com/Veba-n/rattle-contracts/blob/main/docs/adoption-cookbook.md)
//! - [Ecosystem and Migration](https://github.com/Veba-n/rattle-contracts/blob/main/docs/ecosystem-and-migration.md)

#[doc(hidden)]
pub use rattle_core as __core;

pub use rattle_core::{implies, ClauseKind, ContractViolation, Invariant, CHECKS_ENABLED};

/// Process-wide violation hook registration (requires the `custom-handler` feature).
///
/// # Example
///
/// ```rust
/// use std::sync::atomic::{AtomicBool, Ordering};
/// use rattle_contracts::{
///     clear_violation_handler, set_violation_handler, ContractViolation,
/// };
/// use rattle_contracts::prelude::*;
///
/// static RECORDED: AtomicBool = AtomicBool::new(false);
///
/// fn record_violation(_violation: &ContractViolation<'_>) {
///     RECORDED.store(true, Ordering::SeqCst);
/// }
///
/// #[requires(x > 0)]
/// fn positive(x: i32) -> i32 {
///     x
/// }
///
/// set_violation_handler(record_violation);
/// let _ = positive(0);
/// clear_violation_handler();
///
/// assert!(RECORDED.load(Ordering::SeqCst));
/// ```
#[cfg(feature = "custom-handler")]
pub use rattle_core::set_violation_handler;

/// Clears any previously installed custom violation hook (requires `custom-handler`).
#[cfg(feature = "custom-handler")]
pub use rattle_core::clear_violation_handler;

/// Hook function signature accepted by [`set_violation_handler`] (requires `custom-handler`).
#[cfg(feature = "custom-handler")]
pub use rattle_core::ViolationHandler;

pub use rattle_macros::{
    contract, ensures, exempt, invariant, loop_invariant, opaque, requires, spec, spec_fn,
};

/// Re-exports the full contract DSL for ergonomic `use rattle_contracts::prelude::*;`.
///
/// ```rust
/// use rattle_contracts::prelude::*;
///
/// #[contract(requires(n > 0), ensures(ret == n * 2))]
/// fn double(n: u32) -> u32 {
///     n * 2
/// }
///
/// assert_eq!(double(7), 14);
/// ```
pub mod prelude {
    pub use crate::{
        contract, ensures, exempt, implies, invariant, loop_invariant, opaque, requires, spec,
        spec_fn, Invariant,
    };
}

/// Checks a loop invariant inside a standalone (uncontracted) loop.
///
/// Inside functions annotated with `#[contract]`, `#[requires]`, or `#[ensures]`,
/// prefer `#[loop_invariant(...)]`. Use `loop_check!` when you want an inline
/// loop invariant without a surrounding function contract.
///
/// ```rust
/// let mut idx = 0usize;
/// let limit = 4usize;
///
/// while idx < limit {
///     rattle_contracts::loop_check!(idx < limit, "index remains in bounds");
///     idx += 1;
/// }
///
/// rattle_contracts::loop_check!(idx == limit);
/// ```
#[cfg(feature = "kani")]
#[macro_export]
macro_rules! loop_check {
    ($expr:expr $(,)?) => {{
        #[allow(unknown_lints, unexpected_cfgs)]
        {
            #[cfg(kani)]
            {
                kani::assert(
                    $expr,
                    ::core::concat!("rattle loop_invariant failed: ", ::core::stringify!($expr)),
                );
            }
            #[cfg(not(kani))]
            if $crate::__core::CHECKS_ENABLED && !($expr) {
                $crate::__core::handle_violation($crate::__core::ContractViolation {
                    kind: $crate::__core::ClauseKind::LoopInvariant,
                    function: ::core::module_path!(),
                    file: ::core::file!(),
                    line: ::core::line!(),
                    column: ::core::column!(),
                    expression: ::core::stringify!($expr),
                    message: ::core::option::Option::None,
                });
            }
        }
    }};
    ($expr:expr, $msg:expr $(,)?) => {{
        #[allow(unknown_lints, unexpected_cfgs)]
        {
            #[cfg(kani)]
            {
                kani::assert($expr, $msg);
            }
            #[cfg(not(kani))]
            if $crate::__core::CHECKS_ENABLED && !($expr) {
                $crate::__core::handle_violation($crate::__core::ContractViolation {
                    kind: $crate::__core::ClauseKind::LoopInvariant,
                    function: ::core::module_path!(),
                    file: ::core::file!(),
                    line: ::core::line!(),
                    column: ::core::column!(),
                    expression: ::core::stringify!($expr),
                    message: ::core::option::Option::Some($msg),
                });
            }
        }
    }};
}

/// Checks a loop invariant inside a standalone (uncontracted) loop.
///
/// Inside functions annotated with `#[contract]`, `#[requires]`, or `#[ensures]`,
/// prefer `#[loop_invariant(...)]`. Use `loop_check!` when you want an inline
/// loop invariant without a surrounding function contract.
///
/// ```rust
/// let mut idx = 0usize;
/// let limit = 4usize;
///
/// while idx < limit {
///     rattle_contracts::loop_check!(idx < limit, "index remains in bounds");
///     idx += 1;
/// }
///
/// rattle_contracts::loop_check!(idx == limit);
/// ```
#[cfg(not(feature = "kani"))]
#[macro_export]
macro_rules! loop_check {
    ($expr:expr $(, $msg:expr)? $(,)?) => {
        if $crate::__core::CHECKS_ENABLED && !($expr) {
            let __rattle_msg: ::core::option::Option<&str> = $crate::__opt_msg!($($msg)?);
            $crate::__core::handle_violation($crate::__core::ContractViolation {
                kind: $crate::__core::ClauseKind::LoopInvariant,
                function: ::core::module_path!(),
                file: ::core::file!(),
                line: ::core::line!(),
                column: ::core::column!(),
                expression: ::core::stringify!($expr),
                message: __rattle_msg,
            });
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __opt_msg {
    () => {
        ::core::option::Option::None
    };
    ($msg:expr) => {
        ::core::option::Option::Some($msg)
    };
}
