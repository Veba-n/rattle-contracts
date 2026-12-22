#![cfg(feature = "custom-handler")]

use std::sync::Mutex;

use rattle_contracts::prelude::*;
use rattle_contracts::{
    clear_violation_handler, set_violation_handler, ClauseKind, ContractViolation,
};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static CAPTURED: Mutex<Vec<(ClauseKind, String, String)>> = Mutex::new(Vec::new());

fn record(v: &ContractViolation<'_>) {
    CAPTURED
        .lock()
        .expect("lock")
        .push((v.kind, v.function.to_owned(), v.expression.to_owned()));
}

#[test]
fn custom_handler_receives_exact_boundary_metadata() {
    let _guard = TEST_LOCK.lock().expect("test lock");
    CAPTURED.lock().expect("lock").clear();
    set_violation_handler(record);

    #[contract(
        requires(x > 0),
        ensures(ret > x),
    )]
    fn bad_fn(x: i32) -> i32 {
        x
    }

    let _ = bad_fn(0);
    clear_violation_handler();

    let events = CAPTURED.lock().expect("lock").clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, ClauseKind::Requires);
    assert_eq!(events[0].1, "bad_fn");
    assert_eq!(events[0].2, "x > 0");
    assert_eq!(events[1].0, ClauseKind::Ensures);
    assert_eq!(events[1].1, "bad_fn");
    assert_eq!(events[1].2, "ret > x");
}

#[test]
fn concurrent_custom_handler_toggle_is_race_and_leak_free() {
    let _guard = TEST_LOCK.lock().expect("test lock");
    fn noop(_v: &ContractViolation<'_>) {}

    #[requires(x > 0)]
    fn checked(x: i32) -> i32 {
        x
    }

    set_violation_handler(noop);
    let handles: Vec<_> = (0..8)
        .map(|i| {
            std::thread::spawn(move || {
                for j in 0..200 {
                    if (i + j) % 10 == 0 {
                        set_violation_handler(noop);
                    }
                    let _ = checked(0);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("thread ok");
    }
    clear_violation_handler();
}
