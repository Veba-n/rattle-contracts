use rattle_contracts::prelude::*;

#[exempt(reason = "valid long reason here", expires = "2026-02-31")]
fn bad() {}

fn main() {}
