#![no_std]

//! Stable-Rust Design-by-Contract inspired by Anthropic's Rattle.
//!
//! > Independent community project — not affiliated with or endorsed by Anthropic.
//! >
//! > Repository: <https://github.com/Veba-n/rattle-contracts>

#[doc(hidden)]
pub use rattle_core as __core;

pub use rattle_core::{implies, ClauseKind, ContractViolation, Invariant, CHECKS_ENABLED};

#[cfg(feature = "custom-handler")]
pub use rattle_core::{clear_violation_handler, set_violation_handler, ViolationHandler};

pub use rattle_macros::{
    contract, ensures, exempt, invariant, loop_invariant, opaque, requires, spec, spec_fn,
};

/// Re-exports the full contract DSL for ergonomic `use rattle_contracts::prelude::*;`.
pub mod prelude {
    pub use crate::{
        contract, ensures, exempt, implies, invariant, loop_invariant, opaque, requires, spec,
        spec_fn, Invariant,
    };
}

/// Checks a loop invariant inside a standalone (uncontracted) loop.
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
