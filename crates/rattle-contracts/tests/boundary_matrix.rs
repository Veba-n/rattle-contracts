use rattle_contracts::prelude::*;

#[test]
fn numeric_boundaries_and_overflow_guards() {
    #[contract(
        requires(b != 0, "divisor cannot be zero"),
        ok_ensures(ret.unwrap() == a / b),
        err_ensures(a == i32::MIN && b == -1),
    )]
    fn checked_div_boundary(a: i32, b: i32) -> Result<i32, &'static str> {
        a.checked_div(b).ok_or("overflow")
    }

    assert_eq!(checked_div_boundary(i32::MAX, 1), Ok(i32::MAX));
    assert_eq!(checked_div_boundary(0, i32::MIN), Ok(0));
    assert_eq!(checked_div_boundary(i32::MIN, -1), Err("overflow"));
}

#[test]
#[should_panic(expected = "rattle contract violation [requires]")]
fn numeric_boundary_zero_divisor_rejected() {
    #[requires(b != 0)]
    fn div(a: i32, b: i32) -> i32 {
        a / b
    }
    let _ = div(10, 0);
}

#[test]
fn slice_boundaries_with_short_circuit() {
    #[contract(
        requires(idx <= slice.len()),
        some_ensures(idx < slice.len() && *ret.as_ref().unwrap() == slice[idx]),
        none_ensures(idx == slice.len()),
    )]
    fn get_bounded(slice: &[u64], idx: usize) -> Option<u64> {
        slice.get(idx).copied()
    }

    assert_eq!(get_bounded(&[], 0), None);
    assert_eq!(get_bounded(&[7], 0), Some(7));
    assert_eq!(get_bounded(&[7], 1), None);
    assert_eq!(get_bounded(&[10, 20, 30], 2), Some(30));
    assert_eq!(get_bounded(&[10, 20, 30], 3), None);
}

#[test]
fn option_variant_sugar_catches_bad_none() {
    let result = std::panic::catch_unwind(|| {
        #[contract(
            requires(flag),
            none_ensures(!flag),
            some_ensures(ret.unwrap() == 1),
        )]
        fn bad(flag: bool) -> Option<u8> {
            let _ = flag;
            None
        }
        let _ = bad(true);
    });
    assert!(result.is_err());
}

#[test]
fn result_err_ensures_runs_on_try_and_early_return() {
    #[contract(
        requires(limit > 0),
        ok_ensures(ret.unwrap() <= limit),
        err_ensures(ret.unwrap_err() == "exceeded" || ret.unwrap_err() == "empty"),
    )]
    fn parse_bounded(raw: &str, limit: u64) -> Result<u64, &'static str> {
        if raw.is_empty() {
            return Err("empty");
        }
        let parsed = raw.parse::<u64>().map_err(|_| "exceeded")?;
        if parsed > limit {
            return Err("exceeded");
        }
        Ok(parsed)
    }

    assert_eq!(parse_bounded("10", 20), Ok(10));
    assert_eq!(parse_bounded("", 20), Err("empty"));
    assert_eq!(parse_bounded("99", 20), Err("exceeded"));
}

#[test]
#[should_panic(expected = "err_ensures")]
fn result_err_ensures_panics_on_unexpected_err_variant() {
    #[contract(err_ensures(ret.unwrap_err() == "expected"))]
    fn bad() -> Result<(), &'static str> {
        Err("unexpected")
    }
    let _ = bad();
}

#[test]
fn multi_old_dedup_copy_and_clone_fields() {
    struct Uncloneable;
    struct State {
        _guard: Uncloneable,
        counter: u64,
        label: String,
    }

    impl State {
        #[contract(
            requires(!suffix.is_empty()),
            ensures(self.counter == old(self.counter) + 1),
            ensures(self.label.starts_with(old(self.label).as_str())),
            ensures(self.label.len() == old(self.label).len() + suffix.len()),
            ensures(ret == old(self.counter) + 1),
        )]
        fn record(&mut self, suffix: &str) -> u64 {
            self.counter += 1;
            self.label.push_str(suffix);
            self.counter
        }
    }

    let mut s = State {
        _guard: Uncloneable,
        counter: 4,
        label: "evt:".to_owned(),
    };
    assert_eq!(s.record("ok"), 5);
    assert_eq!(s.label, "evt:ok");
}

#[test]
fn nested_loop_continue_outer_and_break_value() {
    #[contract(requires(rows <= 5 && cols <= 5), ensures(ret <= rows * cols))]
    fn count_pairs(rows: usize, cols: usize) -> usize {
        let mut r = 0usize;
        let mut count = 0usize;
        #[loop_invariant(r <= rows && count <= r * cols)]
        'outer: while r < rows {
            r += 1;
            let mut c = 0usize;
            #[loop_invariant(c <= cols)]
            while c < cols {
                c += 1;
                if c == 2 && r == 1 {
                    continue 'outer;
                }
                if c == 4 {
                    continue;
                }
                count += 1;
            }
        }
        let stopped = {
            let mut idx = 0usize;
            #[loop_invariant(idx <= 4)]
            loop {
                if idx == 4 {
                    break idx;
                }
                idx += 1;
            }
        };
        assert_eq!(stopped, 4);
        count
    }

    assert_eq!(count_pairs(3, 4), 7);
}

#[test]
#[should_panic(expected = "type invariant failed (exit)")]
fn impl_invariant_catches_corrupting_mutation() {
    #[invariant(self.used <= self.cap)]
    struct Bucket {
        used: usize,
        cap: usize,
    }

    #[invariant]
    impl Bucket {
        fn new(cap: usize) -> Self {
            Self { used: 0, cap }
        }

        #[exempt(reason = "diagnostic accessor guaranteed safe by type invariant")]
        fn used(&self) -> usize {
            self.used
        }

        fn corrupt(&mut self) {
            self.used = self.cap + 1;
        }
    }

    let mut b = Bucket::new(4);
    assert_eq!(b.used(), 0);
    b.corrupt();
}

#[tokio::test]
async fn async_variant_ensures_across_await_and_try() {
    #[derive(Debug)]
    struct Vault {
        amount: u64,
    }

    impl Vault {
        #[contract(
            requires(delta > 0),
            ok_ensures(self.amount == old(self.amount) - delta),
            err_ensures(self.amount == old(self.amount)),
        )]
        async fn debit(&mut self, delta: u64) -> Result<u64, &'static str> {
            let avail = async { self.amount }.await;
            let next = avail.checked_sub(delta).ok_or("low")?;
            self.amount = next;
            Ok(next)
        }
    }

    let mut v = Vault { amount: 25 };
    assert_eq!(v.debit(10).await, Ok(15));
    assert_eq!(v.debit(99).await, Err("low"));
    assert_eq!(v.amount, 15);
}
