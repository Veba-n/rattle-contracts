#![no_std]
#![allow(unknown_lints, unexpected_cfgs)]

use rattle_contracts::prelude::*;

#[contract(
    requires(x < u32::MAX),
    ensures(ret == x + 1 && ret > 0),
)]
pub fn inc_bounded(x: u32) -> u32 {
    x + 1
}

#[contract(
    requires(lo <= hi),
    ensures(ret >= lo && ret <= hi),
)]
pub fn clamp_u32(val: u32, lo: u32, hi: u32) -> u32 {
    if val < lo {
        lo
    } else if val > hi {
        hi
    } else {
        val
    }
}

#[contract(
    requires(a <= 1_000_000 && b <= 1_000_000),
    ensures(ret == a + b && ret >= a && ret >= b),
)]
pub fn add_nonneg(a: u32, b: u32) -> u32 {
    a + b
}
