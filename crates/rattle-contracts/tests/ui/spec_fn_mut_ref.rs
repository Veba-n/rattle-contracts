use rattle_contracts::prelude::*;

#[spec_fn]
fn bad(x: &mut i32) -> i32 {
    *x
}

fn main() {}
