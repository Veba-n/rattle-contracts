use rattle_contracts::prelude::*;

#[invariant(self.x > 0)]
fn bad() {}

fn main() {}
