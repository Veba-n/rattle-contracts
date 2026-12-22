use rattle_contracts::prelude::*;

#[requires(x = 1)]
fn bad(mut x: i32) -> i32 {
    x
}

fn main() {}
