use rattle_contracts::prelude::*;

#[ensures(old(old(x)) == ret)]
fn bad(x: i32) -> i32 {
    x
}

fn main() {}
