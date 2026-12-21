use rattle_contracts::prelude::*;

#[requires(x > 0)]
const fn bad(x: i32) -> i32 {
    x
}

fn main() {}
