use rattle_contracts::prelude::*;

#[ensures(ret > 0)]
fn bad(ret: i32) -> i32 {
    ret
}

fn main() {}
