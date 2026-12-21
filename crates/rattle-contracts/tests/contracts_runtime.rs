use rattle_contracts::prelude::*;

#[test]
fn short_circuit_implication_guards_indexing() {
    #[ensures(idx < slice.len() => slice[idx] == 42)]
    fn check_at(slice: &[i32], idx: usize) -> bool {
        slice.get(idx).copied() == Some(42)
    }

    assert!(!check_at(&[10, 20], 99));
    assert!(check_at(&[10, 42], 1));
}

#[test]
fn right_associative_implication() {
    #[requires(a => b => c)]
    fn guarded(a: bool, b: bool, c: bool) -> bool {
        !(a && b) || c
    }

    assert!(guarded(false, true, false));
    assert!(guarded(true, false, false));
    assert!(guarded(true, true, true));
}

#[test]
#[should_panic(expected = "rattle contract violation [requires]")]
fn requires_violation_panics_with_context() {
    #[requires(x > 0, "x must be positive")]
    fn pos(x: i32) -> i32 {
        x
    }
    let _ = pos(0);
}

#[test]
#[should_panic(expected = "rattle contract violation [ensures]")]
fn ensures_runs_on_early_return_and_try_operator() {
    #[ensures(ret.is_ok() => ret == Ok(10))]
    fn tricky(flag: bool) -> Result<i32, &'static str> {
        if flag {
            return Ok(99);
        }
        let val: i32 = Ok::<i32, &'static str>(10)?;
        Ok(val)
    }
    let _ = tricky(true);
}

#[test]
fn stacked_attributes_coalesce_and_old_projects_only_field() {
    struct NonCloneToken;

    struct Account {
        _token: NonCloneToken,
        balance: u64,
        history: Vec<u64>,
    }

    impl Account {
        #[requires(amount > 0)]
        #[requires(self.balance >= amount)]
        #[ensures(self.balance == old(self.balance) - amount)]
        #[ensures(self.history.len() == old(self.history).len() + 1)]
        #[ensures(ret == self.balance)]
        fn withdraw(&mut self, amount: u64) -> u64 {
            self.balance -= amount;
            self.history.push(amount);
            self.balance
        }
    }

    let mut acc = Account {
        _token: NonCloneToken,
        balance: 100,
        history: vec![],
    };
    assert_eq!(acc.withdraw(35), 65);
    assert_eq!(acc.history, vec![35]);
}

#[test]
fn type_invariant_on_struct_and_impl() {
    #[invariant(self.low <= self.high)]
    struct Range {
        low: i32,
        high: i32,
    }

    #[invariant]
    impl Range {
        fn new(low: i32, high: i32) -> Result<Self, &'static str> {
            if low > high {
                return Err("inverted");
            }
            Ok(Self { low, high })
        }

        #[requires(delta >= 0)]
        #[ensures(self.high == old(self.high) + delta)]
        fn widen(&mut self, delta: i32) {
            self.high += delta;
        }
    }

    let mut r = Range::new(2, 5).expect("valid");
    r.widen(3);
    assert_eq!(r.high, 8);
    assert!(Range::new(9, 1).is_err());
}

#[test]
#[should_panic(expected = "type invariant failed (constructor exit)")]
fn type_invariant_catches_bad_constructor() {
    #[invariant(self.val > 0)]
    struct Positive {
        val: i32,
    }

    #[invariant]
    impl Positive {
        fn broken() -> Self {
            Self { val: -5 }
        }
    }
    let _ = Positive::broken();
}

#[test]
fn loop_invariant_handles_continue_and_break_value() {
    #[requires(limit <= 10)]
    #[ensures(ret <= limit)]
    fn count_even(limit: usize) -> usize {
        let mut i = 0usize;
        let mut found = 0usize;
        #[loop_invariant(found <= i && i <= limit)]
        while i < limit {
            i += 1;
            if i % 2 == 1 {
                continue;
            }
            found += 1;
        }
        let val = {
            let mut k = 0usize;
            #[loop_invariant(k <= 3)]
            loop {
                if k == 3 {
                    break k;
                }
                k += 1;
            }
        };
        assert_eq!(val, 3);
        found
    }

    assert_eq!(count_even(6), 3);
}

#[test]
#[should_panic(expected = "rattle contract violation [loop_invariant]")]
fn loop_invariant_runs_on_continue() {
    #[requires(true)]
    fn bad_continue() {
        let mut i = 0i32;
        #[loop_invariant(i <= 2)]
        while i < 5 {
            i += 1;
            if i == 3 {
                continue;
            }
        }
    }
    bad_continue();
}

#[tokio::test]
async fn async_fn_checks_ensures_on_early_return_and_try() {
    struct Wallet {
        balance: u64,
    }

    impl Wallet {
        #[contract(
            requires(amount > 0),
            ensures(ret.is_ok() => self.balance == old(self.balance) - amount),
            ensures(ret.is_err() => self.balance == old(self.balance)),
        )]
        async fn spend(&mut self, amount: u64) -> Result<u64, &'static str> {
            let current = async { self.balance }.await;
            if current < amount {
                return Err("insufficient");
            }
            let updated = current.checked_sub(amount).ok_or("underflow")?;
            self.balance = updated;
            Ok(updated)
        }
    }

    let mut w = Wallet { balance: 50 };
    assert_eq!(w.spend(20).await, Ok(30));
    assert!(w.spend(99).await.is_err());
    assert_eq!(w.balance, 30);
}

#[tokio::test]
#[should_panic(expected = "rattle contract violation [ensures]")]
async fn async_fn_early_return_cannot_bypass_ensures() {
    #[ensures(ret.is_ok() => ret == Ok(1))]
    async fn broken_async() -> Result<i32, &'static str> {
        let x = async { 42 }.await;
        if x == 42 {
            return Ok(x);
        }
        Ok(1)
    }
    let _ = broken_async().await;
}

#[test]
fn spec_and_spec_fn_compile_clean() {
    #[spec]
    mod my_spec {
        use rattle_contracts::prelude::*;
        #[spec_fn]
        pub fn is_positive(x: i32) -> bool {
            x > 0
        }
    }

    #[requires(my_spec::is_positive(x))]
    #[ensures(ret > x)]
    fn bump(x: i32) -> i32 {
        x + 1
    }
    assert_eq!(bump(4), 5);
}
