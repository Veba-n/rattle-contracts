use rattle_contracts::prelude::*;

#[ensures(old(ret) == 1)]
fn bad(x: i32) -> i32 {
    x
}

fn main() {}
