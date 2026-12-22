#![no_std]

//! `#![no_std]` runtime primitives and violation handling for `rattle-contracts`.
//!
//! `rattle-core` has zero mandatory allocations (`default = []`) and provides:
//! - [`CHECKS_ENABLED`] — compile-time gate controlled by Cargo features
//!   (`runtime-checks-off` > `runtime-checks` > `runtime-checks-debug` > off).
//! - [`ClauseKind`] and [`ContractViolation`] — structured metadata for failed clauses.
//! - [`handle_violation`] — violation dispatch pipeline:
//!   1. User hook registered via `set_violation_handler` *(requires `custom-handler`)*
//!   2. Telemetry emission (`tracing`, `log`, `defmt`, when enabled)
//!   3. Early return when `audit-only` is enabled
//!   4. Panic with formatted source location and clause expression
//! - [`Invariant`] and [`implies`] — core trait and boolean implication helper.
//!
//! # `no_std` Example
//!
//! ```rust
//! use rattle_core::{implies, ClauseKind, ContractViolation, Invariant};
//!
//! struct BoundedCounter {
//!     count: u8,
//!     limit: u8,
//! }
//!
//! impl Invariant for BoundedCounter {
//!     fn check_invariant(&self) -> bool {
//!         self.count <= self.limit
//!     }
//! }
//!
//! let counter = BoundedCounter { count: 2, limit: 5 };
//! assert!(counter.check_invariant());
//! assert!(implies(counter.count > 0, counter.limit > 0));
//!
//! let violation = ContractViolation {
//!     kind: ClauseKind::Invariant,
//!     function: "BoundedCounter::check",
//!     file: file!(),
//!     line: line!(),
//!     column: column!(),
//!     expression: "self.count <= self.limit",
//!     message: None,
//! };
//! assert_eq!(violation.kind.as_str(), "invariant");
//! ```

#[cfg(feature = "std")]
extern crate std;

#[cfg(all(
    feature = "custom-handler",
    not(feature = "portable-atomic"),
    not(target_has_atomic = "ptr")
))]
compile_error!(
    "rattle-core: `custom-handler` requires pointer-width atomics; enable the `portable-atomic` feature on targets without native `target_has_atomic = \"ptr\"` (e.g., thumbv6m-none-eabi)"
);

#[cfg(all(feature = "custom-handler", not(feature = "portable-atomic")))]
use core::sync::atomic::{AtomicPtr, Ordering};
#[cfg(all(feature = "custom-handler", feature = "portable-atomic"))]
use portable_atomic::{AtomicPtr, Ordering};

/// Compile-time constant governing whether macro-emitted checks execute.
///
/// Using a const on `rattle-core` (re-exported via `rattle-contracts`) lets
/// downstream crates toggle checks strictly via Cargo features without needing
/// custom `build.rs` cfg flags or nightly features.
///
/// Precedence:
/// 1. `runtime-checks-off` -> always `false`
/// 2. `runtime-checks` -> always `true` (including `--release`)
/// 3. `runtime-checks-debug` -> `cfg!(debug_assertions)`
/// 4. otherwise -> `false`
pub const CHECKS_ENABLED: bool = !cfg!(feature = "runtime-checks-off")
    && (cfg!(feature = "runtime-checks")
        || (cfg!(feature = "runtime-checks-debug") && cfg!(debug_assertions)));

/// Kind of contract clause that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ClauseKind {
    Requires,
    Ensures,
    Invariant,
    LoopInvariant,
}

impl ClauseKind {
    /// Returns the canonical lowercase snake_case label for this clause kind.
    ///
    /// ```rust
    /// use rattle_core::ClauseKind;
    ///
    /// assert_eq!(ClauseKind::Requires.as_str(), "requires");
    /// assert_eq!(ClauseKind::Ensures.as_str(), "ensures");
    /// assert_eq!(ClauseKind::Invariant.as_str(), "invariant");
    /// assert_eq!(ClauseKind::LoopInvariant.as_str(), "loop_invariant");
    /// ```
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Ensures => "ensures",
            Self::Invariant => "invariant",
            Self::LoopInvariant => "loop_invariant",
        }
    }
}

/// Structured runtime contract violation report.
///
/// ```rust
/// use rattle_core::{ClauseKind, ContractViolation};
///
/// let violation = ContractViolation {
///     kind: ClauseKind::Requires,
///     function: "withdraw",
///     file: "src/lib.rs",
///     line: 42,
///     column: 5,
///     expression: "amount > 0",
///     message: Some("amount must be positive"),
/// };
///
/// assert_eq!(violation.kind.as_str(), "requires");
/// assert_eq!(violation.expression, "amount > 0");
/// assert_eq!(violation.message, Some("amount must be positive"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractViolation<'a> {
    pub kind: ClauseKind,
    pub function: &'a str,
    pub file: &'a str,
    pub line: u32,
    pub column: u32,
    pub expression: &'a str,
    pub message: Option<&'a str>,
}

#[cfg(feature = "defmt")]
impl defmt::Format for ContractViolation<'_> {
    fn format(&self, fmt: defmt::Formatter) {
        defmt::write!(
            fmt,
            "ContractViolation {{ kind: {}, function: {}, file: {}, line: {}, column: {}, expression: {}, message: {} }}",
            self.kind,
            self.function,
            self.file,
            self.line,
            self.column,
            self.expression,
            self.message,
        );
    }
}

/// User-supplied hook signature when `custom-handler` feature is enabled.
pub type ViolationHandler = fn(&ContractViolation<'_>);

#[cfg(feature = "custom-handler")]
static CUSTOM_HANDLER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

#[cfg(feature = "custom-handler")]
const _: () = assert!(
    core::mem::size_of::<ViolationHandler>() == core::mem::size_of::<*mut ()>()
        && core::mem::align_of::<ViolationHandler>() == core::mem::align_of::<*mut ()>()
);

/// Installs a process-wide violation handler (requires `custom-handler`).
#[cfg(feature = "custom-handler")]
pub fn set_violation_handler(handler: ViolationHandler) {
    CUSTOM_HANDLER.store(handler as *mut (), Ordering::Release);
}

/// Clears any previously installed custom violation handler.
#[cfg(feature = "custom-handler")]
pub fn clear_violation_handler() {
    CUSTOM_HANDLER.store(core::ptr::null_mut(), Ordering::Release);
}

#[cfg(feature = "custom-handler")]
fn try_custom_handler(violation: &ContractViolation<'_>) -> bool {
    let ptr = CUSTOM_HANDLER.load(Ordering::Acquire);
    if ptr.is_null() {
        return false;
    }
    // SAFETY: `set_violation_handler` only ever stores valid `ViolationHandler` function pointers.
    let handler: ViolationHandler = unsafe { core::mem::transmute(ptr) };
    handler(violation);
    true
}

#[cfg(not(feature = "custom-handler"))]
#[inline(always)]
fn try_custom_handler(_violation: &ContractViolation<'_>) -> bool {
    false
}

/// Handles a contract violation according to active crate features.
///
/// Never invokes `unreachable_unchecked`; panics by default unless
/// `audit-only` is enabled or a custom handler is registered.
pub fn handle_violation(violation: ContractViolation<'_>) {
    if try_custom_handler(&violation) {
        return;
    }
    #[cfg(feature = "tracing")]
    tracing::error!(
        kind = violation.kind.as_str(),
        function = violation.function,
        file = violation.file,
        line = violation.line,
        column = violation.column,
        expression = violation.expression,
        message = ?violation.message,
        "rattle contract violation"
    );
    #[cfg(feature = "log")]
    log::error!(
        "rattle contract violation [{}] in {} ({}:{}): {} ({:?})",
        violation.kind.as_str(),
        violation.function,
        violation.file,
        violation.line,
        violation.expression,
        violation.message
    );
    #[cfg(feature = "defmt")]
    defmt::error!("rattle contract violation: {}", violation);
    if cfg!(feature = "audit-only") {
        return;
    }
    match violation.message {
        Some(msg) => panic!(
            "rattle contract violation [{}] in `{}` ({}:{}:{}): `{}` — {}",
            violation.kind.as_str(),
            violation.function,
            violation.file,
            violation.line,
            violation.column,
            violation.expression,
            msg,
        ),
        None => panic!(
            "rattle contract violation [{}] in `{}` ({}:{}:{}): `{}`",
            violation.kind.as_str(),
            violation.function,
            violation.file,
            violation.line,
            violation.column,
            violation.expression,
        ),
    }
}

/// Trait implemented automatically by `#[invariant(...)]` on structs and enums.
///
/// ```rust
/// use rattle_core::Invariant;
///
/// struct NonZeroU32(u32);
///
/// impl Invariant for NonZeroU32 {
///     fn check_invariant(&self) -> bool {
///         self.0 != 0
///     }
/// }
///
/// assert!(NonZeroU32(7).check_invariant());
/// assert!(!NonZeroU32(0).check_invariant());
/// ```
pub trait Invariant {
    fn check_invariant(&self) -> bool;
}

/// Material implication (`premise => conclusion`), helper for manual expressions.
/// Note: macro-emitted `a => b` lowers directly to `!(a) || (b)` for short-circuiting.
///
/// ```rust
/// use rattle_core::implies;
///
/// assert!(implies(false, false));
/// assert!(implies(false, true));
/// assert!(!implies(true, false));
/// assert!(implies(true, true));
/// ```
#[inline(always)]
#[must_use]
pub const fn implies(premise: bool, conclusion: bool) -> bool {
    !premise || conclusion
}

/// Wrapper enabling autoref-specialized `old(...)` snapshot capture:
/// - `Copy` types take the `&OldCapture<'_, T>` impl and copy bitwise without `.clone()`.
/// - Non-`Copy` `Clone` types fall back to `OldCapture<'_, T>` and call `.clone()`.
pub struct OldCapture<'a, T: ?Sized>(pub &'a T);

pub trait CopyCapture<T> {
    fn __rattle_capture(&self) -> T;
}

impl<T: Copy> CopyCapture<T> for &OldCapture<'_, T> {
    #[inline(always)]
    fn __rattle_capture(&self) -> T {
        *self.0
    }
}

pub trait CloneCapture<T> {
    fn __rattle_capture(&self) -> T;
}

impl<T: Clone> CloneCapture<T> for OldCapture<'_, T> {
    #[inline(always)]
    fn __rattle_capture(&self) -> T {
        self.0.clone()
    }
}

/// Helper used by `#[invariant]` on `impl` blocks to inspect constructor return values.
pub trait MaybeInvariantCheck {
    fn __rattle_check_invariant_if_present(&self) -> bool;
}

impl<T: Invariant> MaybeInvariantCheck for T {
    #[inline(always)]
    fn __rattle_check_invariant_if_present(&self) -> bool {
        self.check_invariant()
    }
}

/// Invokes a contracted function body as `FnOnce` so `&mut self -> &mut T` borrows compile.
#[doc(hidden)]
#[inline(always)]
pub fn __rattle_call_once<R, F: FnOnce() -> R>(f: F) -> R {
    f()
}
