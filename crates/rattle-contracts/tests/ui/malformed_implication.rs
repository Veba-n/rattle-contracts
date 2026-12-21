use rattle_contracts::prelude::*;

#[requires( => x > 0)]
fn bad(x: i32) -> i32 {
    x
}

fn main() {}
