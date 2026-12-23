#![allow(unknown_lints, unexpected_cfgs)]
// Intentionally NO `use rattle_contracts::prelude::*;` to verify fully-qualified
// non-prelude macro and attribute paths across Edition 2021/2024 callers.

#[test]
fn qualified_paths_requires_ensures_contract_and_loop_check() {
    #[rattle_contracts::requires(a > 0)]
    #[rattle_contracts::ensures(ret == a + 1)]
    fn inc(a: i32) -> i32 {
        a + 1
    }

    #[rattle_contracts::contract(
        requires(limit > 0),
        ensures(ret == old(limit) * 2),
    )]
    fn double(limit: usize) -> usize {
        let mut acc = 0usize;
        let mut i = 0usize;
        while i < limit {
            rattle_contracts::loop_check!(acc == i * 2, "accumulator matches 2*i");
            acc += 2;
            i += 1;
        }
        rattle_contracts::loop_check!(acc == limit * 2);
        acc
    }

    assert_eq!(inc(4), 5);
    assert_eq!(double(5), 10);
}

#[test]
fn unsafe_fn_retains_unsafe_context_in_ed2021_wrapper() {
    #[rattle_contracts::requires(!ptr.is_null())]
    #[rattle_contracts::ensures(ret == *ptr)]
    unsafe fn read_raw(ptr: *const i32) -> i32 {
        // Direct deref inside `unsafe fn` without an inner `unsafe {}` block
        // verifies the macro wrapper preserves `unsafe` context (no E0133).
        *ptr
    }

    #[rattle_contracts::requires(x >= 0)]
    #[rattle_contracts::ensures(ret == x)]
    unsafe fn unsafe_without_ops(x: i32) -> i32 {
        // Verifies `unused_unsafe` lint does not trigger on `unsafe fn` with safe body.
        x
    }

    let val = 42i32;
    // SAFETY: `val` is a valid stack i32.
    assert_eq!(unsafe { read_raw(&val) }, 42);
    assert_eq!(unsafe { unsafe_without_ops(7) }, 7);
}

#[tokio::test]
async fn unsafe_async_fn_retains_unsafe_context() {
    #[rattle_contracts::requires(!ptr.is_null())]
    #[rattle_contracts::ensures(ret == *ptr)]
    async unsafe fn read_raw_async(ptr: *const i32) -> i32 {
        let via_await = async { 1i32 }.await;
        *ptr + via_await - 1
    }

    let val = 99i32;
    // SAFETY: `val` is a valid stack i32.
    assert_eq!(unsafe { read_raw_async(&val) }.await, 99);
}

#[test]
fn elided_lifetime_reference_returns_compile_and_coerce() {
    struct Holder {
        text: String,
        num: i32,
    }

    impl Holder {
        #[rattle_contracts::requires(flag || !self.text.is_empty())]
        #[rattle_contracts::ensures(!ret.is_empty())]
        fn get_str(&self, flag: bool) -> &str {
            if flag {
                return &self.text;
            }
            "fallback"
        }

        #[rattle_contracts::ensures(ret.is_some() => *ret.unwrap() == self.num)]
        fn get_opt(&self, present: bool) -> Option<&i32> {
            if present {
                Some(&self.num)
            } else {
                None
            }
        }

        #[rattle_contracts::requires(delta > 0)]
        #[rattle_contracts::ensures(*ret == old(self.num) + delta)]
        fn add_and_borrow(&mut self, delta: i32) -> &mut i32 {
            self.num += delta;
            &mut self.num
        }
    }

    let mut h = Holder {
        text: String::from("hello"),
        num: 10,
    };
    assert_eq!(h.get_str(true), "hello");
    assert_eq!(h.get_str(false), "fallback");
    assert_eq!(h.get_opt(true), Some(&10));
    assert_eq!(h.get_opt(false), None);
    assert_eq!(*h.add_and_borrow(5), 15);
}

#[test]
fn generic_where_clause_fn_and_struct_invariant() {
    #[rattle_contracts::requires(a <= b)]
    #[rattle_contracts::ensures(ret >= a && ret <= b)]
    fn clamp_pair<T>(val: T, a: T, b: T) -> T
    where
        T: PartialOrd + Copy,
    {
        if val < a {
            a
        } else if val > b {
            b
        } else {
            val
        }
    }

    #[rattle_contracts::invariant(self.min <= self.max)]
    struct OrderedBounds<T>
    where
        T: PartialOrd + Copy,
    {
        min: T,
        max: T,
    }

    #[rattle_contracts::invariant]
    impl<T> OrderedBounds<T>
    where
        T: PartialOrd + Copy,
    {
        fn try_new(min: T, max: T) -> Option<Self> {
            if min <= max {
                Some(Self { min, max })
            } else {
                None
            }
        }

        fn span_contains(&self, v: T) -> bool {
            v >= self.min && v <= self.max
        }
    }

    assert_eq!(clamp_pair(15, 0, 10), 10);
    let bounds = OrderedBounds::try_new(2, 8).expect("valid bounds");
    assert!(bounds.span_contains(5));
    assert!(OrderedBounds::try_new(9, 1).is_none());
}

#[test]
fn impl_trait_return_and_exempt_helper() {
    #[rattle_contracts::requires(n > 0)]
    #[rattle_contracts::ensures(true)]
    fn up_to(n: usize) -> impl Iterator<Item = usize> {
        0..n
    }

    #[rattle_contracts::exempt(reason = "pure display formatting helper", expires = "2099-12-31")]
    fn format_label(v: usize) -> String {
        format!("item:{v}")
    }

    let items: Vec<usize> = up_to(3).collect();
    assert_eq!(items, vec![0, 1, 2]);
    assert_eq!(format_label(3), "item:3");
}

#[test]
fn enum_invariant_and_for_loop_invariant() {
    #[rattle_contracts::invariant(self.is_valid())]
    enum BucketState {
        Empty,
        Active { used: usize, cap: usize },
    }

    impl BucketState {
        fn is_valid(&self) -> bool {
            match self {
                Self::Empty => true,
                Self::Active { used, cap } => *cap > 0 && *used <= *cap,
            }
        }
    }

    #[rattle_contracts::invariant]
    impl BucketState {
        fn active(used: usize, cap: usize) -> Option<Self> {
            if cap == 0 || used > cap {
                None
            } else {
                Some(Self::Active { used, cap })
            }
        }

        #[rattle_contracts::requires(steps <= 4)]
        fn advance(&mut self, steps: usize) {
            if let Self::Active { used, cap } = self {
                for _ in 0..steps {
                    if *used < *cap {
                        *used += 1;
                    }
                }
            }
        }

        #[rattle_contracts::exempt(
            reason = "pure display formatting helper",
            expires = "2099-12-31"
        )]
        fn label(&self) -> &'static str {
            match self {
                Self::Empty => "empty",
                Self::Active { .. } => "active",
            }
        }
    }

    #[rattle_contracts::requires(limit <= 10)]
    #[rattle_contracts::ensures(ret <= limit)]
    fn count_even_for(limit: usize) -> usize {
        let mut count = 0usize;
        #[rattle_contracts::loop_invariant(count <= limit)]
        for i in 0..limit {
            if i % 2 == 1 {
                continue;
            }
            count += 1;
        }
        count
    }

    let empty = BucketState::Empty;
    assert_eq!(empty.label(), "empty");
    let mut state = BucketState::active(1, 3).expect("valid");
    assert_eq!(state.label(), "active");
    state.advance(1);
    assert_eq!(count_even_for(6), 3);
}

#[cfg(all(
    not(feature = "runtime-checks-off"),
    not(feature = "audit-only"),
    not(feature = "custom-handler"),
    any(
        feature = "runtime-checks",
        all(feature = "runtime-checks-debug", debug_assertions)
    )
))]
#[test]
fn option_self_constructor_invariant_failure_panics() {
    #[rattle_contracts::invariant(self.0 > 0)]
    struct Positive(i32);

    #[rattle_contracts::invariant]
    impl Positive {
        fn bad_option(v: i32) -> Option<Self> {
            Some(Self(v))
        }
    }

    let res = std::panic::catch_unwind(|| {
        let _ = Positive::bad_option(-1);
    });
    assert!(
        res.is_err(),
        "Some(invalid Self) must fail constructor invariant"
    );
}

#[cfg(feature = "runtime-checks-off")]
#[test]
fn runtime_checks_off_skips_checks_and_old_capture_even_with_runtime_checks() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static OLD_EVALS: AtomicUsize = AtomicUsize::new(0);

    struct TrapClone(i32);
    impl Clone for TrapClone {
        fn clone(&self) -> Self {
            panic!("old() must not clone when runtime-checks-off is enabled");
        }
    }

    #[rattle_contracts::contract(
        requires(false, "must be skipped"),
        ensures(ret == old({
            OLD_EVALS.fetch_add(1, Ordering::SeqCst);
            state.clone()
        }).0 + 1),
        ensures(false, "must also be skipped"),
    )]
    fn skipped(state: &mut TrapClone) -> i32 {
        state.0 += 1;
        state.0
    }

    let mut s = TrapClone(10);
    assert_eq!(skipped(&mut s), 11);
    assert_eq!(OLD_EVALS.load(Ordering::SeqCst), 0);
}

#[cfg(all(feature = "audit-only", not(feature = "custom-handler")))]
#[test]
fn audit_only_does_not_panic_on_violation() {
    #[rattle_contracts::requires(x > 0, "audit-only should not panic")]
    #[rattle_contracts::ensures(ret > 100)]
    fn audited(x: i32) -> i32 {
        x
    }

    assert_eq!(audited(-5), -5);
}

#[cfg(all(
    feature = "custom-handler",
    not(feature = "runtime-checks-off"),
    not(feature = "audit-only"),
    any(
        feature = "runtime-checks",
        all(feature = "runtime-checks-debug", debug_assertions)
    )
))]
#[test]
fn clear_violation_handler_restores_panic_behavior() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static HITS: AtomicUsize = AtomicUsize::new(0);

    fn count_handler(_v: &rattle_contracts::ContractViolation<'_>) {
        HITS.fetch_add(1, Ordering::SeqCst);
    }

    #[rattle_contracts::requires(x > 0)]
    fn positive_only(x: i32) -> i32 {
        x
    }

    rattle_contracts::set_violation_handler(count_handler);
    assert_eq!(positive_only(0), 0);
    assert_eq!(HITS.load(Ordering::SeqCst), 1);

    rattle_contracts::clear_violation_handler();
    let res = std::panic::catch_unwind(|| {
        let _ = positive_only(0);
    });
    assert!(
        res.is_err(),
        "clearing custom handler must restore panic behavior"
    );
}

#[cfg(any(feature = "log", feature = "tracing"))]
#[test]
fn logging_features_compile_and_execute_cleanly() {
    #[rattle_contracts::requires(x >= 0)]
    #[rattle_contracts::ensures(ret >= x)]
    fn identity(x: i32) -> i32 {
        x
    }

    assert_eq!(identity(3), 3);
}

#[cfg(feature = "kani")]
#[test]
fn kani_feature_dual_lowering_compiles_and_passes_under_not_kani() {
    #[rattle_contracts::invariant(self.count <= self.max)]
    struct KaniBoundedCounter {
        count: u32,
        max: u32,
    }

    #[rattle_contracts::invariant]
    impl KaniBoundedCounter {
        #[rattle_contracts::requires(max > 0)]
        fn try_new(max: u32) -> Option<Self> {
            Some(Self { count: 0, max })
        }

        #[rattle_contracts::contract(
            requires(delta > 0 && self.count + delta <= self.max),
            ensures(self.count == old(self.count) + delta),
            ensures(ret == self.count),
        )]
        fn advance(&mut self, delta: u32) -> u32 {
            self.count += delta;
            self.count
        }
    }

    #[rattle_contracts::requires(n > 0)]
    #[rattle_contracts::ensures(ret == n)]
    fn count_to(n: u32) -> u32 {
        let mut i = 0u32;
        #[rattle_contracts::loop_invariant(i <= n)]
        while i < n {
            i += 1;
        }
        rattle_contracts::loop_check!(i == n, "loop finished at n");
        rattle_contracts::loop_check!(i <= n);
        i
    }

    let mut c = KaniBoundedCounter::try_new(10).expect("valid counter");
    assert_eq!(c.advance(4), 4);
    assert_eq!(c.advance(6), 10);
    assert_eq!(count_to(5), 5);
}

#[cfg(any(
    feature = "creusot",
    feature = "flux",
    feature = "kani",
    feature = "kani-contracts"
))]
#[test]
fn formal_verifier_bridges_compile_and_run_identically_with_cfgs_false() {
    // 1. Sound Flux refinement subset: pure scalar integer fn.
    #[rattle_contracts::requires(x > 0)]
    #[rattle_contracts::ensures(ret >= x + 1)]
    fn bump(x: i32) -> i32 {
        x + 1
    }

    // 2. Sound Flux refinement subset: slice `.len()` + multi-param dependent refinement.
    #[rattle_contracts::requires(xs.len() > 0 && idx < xs.len())]
    #[rattle_contracts::ensures(ret < xs.len())]
    fn checked_idx(xs: &[i32], idx: usize) -> usize {
        let _ = xs[idx];
        idx
    }

    // 3. Non-refinement fn with `old(...)` and `ret`: Flux skips `flux_rs::sig`,
    // while Creusot and Mode B Kani emit their attributes cleanly.
    #[rattle_contracts::requires(*val >= 0 && delta > 0)]
    #[rattle_contracts::ensures(*val == old(*val) + delta)]
    #[rattle_contracts::ensures(ret == *val)]
    fn add_in_place(val: &mut i32, delta: i32) -> i32 {
        *val += delta;
        *val
    }

    // 4. `#[invariant]` on struct + `#[invariant]` on impl (Creusot `impl Invariant` gated).
    #[rattle_contracts::invariant(self.lo <= self.hi)]
    struct Bounds {
        lo: i32,
        hi: i32,
    }

    #[rattle_contracts::invariant]
    impl Bounds {
        #[rattle_contracts::requires(lo <= hi)]
        fn new(lo: i32, hi: i32) -> Self {
            Self { lo, hi }
        }

        #[rattle_contracts::requires(delta >= 0)]
        #[rattle_contracts::ensures(self.hi == old(self.hi) + delta)]
        #[rattle_contracts::ensures(ret == self.hi - self.lo)]
        fn widen(&mut self, delta: i32) -> i32 {
            self.hi += delta;
            self.hi - self.lo
        }
    }

    // 5. Loop invariant + elided-lifetime return (Mode B Kani skips `&#ret_ty` on `&str`).
    #[rattle_contracts::requires(n > 0)]
    #[rattle_contracts::ensures(ret == n)]
    fn sum_steps(n: u32) -> u32 {
        let mut i = 0u32;
        #[rattle_contracts::loop_invariant(i <= n)]
        while i < n {
            i += 1;
        }
        i
    }

    #[rattle_contracts::requires(!s.is_empty())]
    #[rattle_contracts::ensures(!ret.is_empty())]
    fn non_empty_echo(s: &str) -> &str {
        s
    }

    assert_eq!(bump(5), 6);
    assert_eq!(checked_idx(&[10, 20, 30], 1), 1);

    let mut v = 10;
    assert_eq!(add_in_place(&mut v, 5), 15);
    assert_eq!(v, 15);

    let mut b = Bounds::new(2, 5);
    assert_eq!(b.widen(3), 6);
    assert_eq!(sum_steps(4), 4);
    assert_eq!(non_empty_echo("ok"), "ok");
}
