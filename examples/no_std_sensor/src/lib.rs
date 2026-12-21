#![no_std]

use core::sync::atomic::{AtomicUsize, Ordering};
use rattle_contracts::prelude::*;
use rattle_contracts::{ContractViolation, set_violation_handler};

static VIOLATIONS: AtomicUsize = AtomicUsize::new(0);

#[exempt(reason = "global violation telemetry callback required by custom-handler")]
pub fn on_violation(_v: &ContractViolation<'_>) {
    VIOLATIONS.fetch_add(1, Ordering::Relaxed);
}

#[contract(
    requires(raw <= 4095, "12-bit ADC sample out of range"),
    ensures(ret <= 3300),
)]
pub fn adc_to_millivolts(raw: u16) -> u16 {
    ((u32::from(raw) * 3300) / 4095) as u16
}

#[exempt(reason = "initialization helper wiring audit callback for embedded host")]
pub fn init_audit_hook() {
    set_violation_handler(on_violation);
}

#[ensures(ret == VIOLATIONS.load(Ordering::Relaxed))]
pub fn violation_count() -> usize {
    VIOLATIONS.load(Ordering::Relaxed)
}
