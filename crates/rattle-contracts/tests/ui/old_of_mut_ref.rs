use rattle_contracts::prelude::*;

#[ensures(*old(&mut x) == 0)]
fn bad(mut x: i32) -> i32 {
    x += 1;
    x
}

fn main() {}
