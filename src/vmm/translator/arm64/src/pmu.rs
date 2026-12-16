//! The PMU guests see: PMUv3 with the cycle counter and no event counters,
//! counting guest time at the processor's nominal rate, or in nanoseconds
//! when that is unknown. Windows Boot Manager
//! reads the cycle counter unconditionally. The 64-bit counter never
//! overflows in practice, so the overflow interrupt is never raised.
use serde::{Deserialize, Serialize};

const PMCR: u16 = 0xdce0;
const CNTENSET: u16 = 0xdce1;
const CNTENCLR: u16 = 0xdce2;
const OVSCLR: u16 = 0xdce3;
const SWINC: u16 = 0xdce4;
const SELR: u16 = 0xdce5;
const CEID0: u16 = 0xdce6;
const CEID1: u16 = 0xdce7;
const CCNTR: u16 = 0xdce8;
const USERENR: u16 = 0xdcf0;
const OVSSET: u16 = 0xdcf3;
const INTENSET: u16 = 0xc4f1;
const INTENCLR: u16 = 0xc4f2;
const CCFILTR: u16 = 0xdf7f;

/// PMCR_EL0: enable, cycle-counter reset, and the writable D, X, DP and LC
/// bits; LC reads as one, as Armv8.5 requires.
const PMCR_E: u64 = 1 << 0;
const PMCR_C: u64 = 1 << 2;
const PMCR_WRITABLE: u64 = PMCR_E | 0b111 << 3;
const PMCR_LC: u64 = 1 << 6;
/// The cycle counter's bit in the enable, overflow and interrupt masks.
const CYCLES: u64 = 1 << 31;

pub fn cycles(nanoseconds: u64, mhz: u32) -> u64 {
    match mhz {
        0 => nanoseconds,
        _ => (u128::from(nanoseconds) * u128::from(mhz) / 1000) as u64,
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Pmu {
    control: u64,
    enabled: u64,
    interrupts: u64,
    filter: u64,
    user: u64,
    select: u64,
    /// Both the count and the time it was taken are in guest cycles.
    count: u64,
    since: u64,
}

impl Pmu {
    pub(super) fn allows_el0(&self, reg: u16, read: bool) -> bool {
        let enabled = self.user & 1 != 0;
        match reg {
            USERENR => read,
            CCNTR => enabled || (read && self.user & 4 != 0),
            SWINC => !read && (enabled || self.user & 2 != 0),
            CEID0 | CEID1 => read && enabled,
            PMCR | CNTENSET | CNTENCLR | OVSCLR | OVSSET | SELR | CCFILTR => enabled,
            _ => false,
        }
    }

    pub fn implements(reg: u16) -> bool {
        matches!(
            reg,
            PMCR | CNTENSET
                | CNTENCLR
                | OVSCLR
                | SWINC
                | SELR
                | CEID0
                | CEID1
                | CCNTR
                | USERENR
                | OVSSET
                | INTENSET
                | INTENCLR
                | CCFILTR
        )
    }

    fn counting(&self) -> bool {
        self.control & PMCR_E != 0 && self.enabled & CYCLES != 0
    }

    fn cycles(&self, now: u64) -> u64 {
        if self.counting() {
            self.count.wrapping_add(now.wrapping_sub(self.since))
        } else {
            self.count
        }
    }

    /// Folds the elapsed count in before the counting state changes.
    fn settle(&mut self, now: u64) {
        self.count = self.cycles(now);
        self.since = now;
    }

    pub fn read(&self, reg: u16, now: u64) -> u64 {
        match reg {
            PMCR => self.control | PMCR_LC,
            CNTENSET | CNTENCLR => self.enabled,
            INTENSET | INTENCLR => self.interrupts,
            CCNTR => self.cycles(now),
            CCFILTR => self.filter,
            USERENR => self.user,
            SELR => self.select,
            // No events are counted and the counter never overflows.
            _ => 0,
        }
    }

    pub fn write(&mut self, reg: u16, value: u64, now: u64) {
        self.settle(now);
        match reg {
            PMCR => {
                if value & PMCR_C != 0 {
                    self.count = 0;
                }
                self.control = value & PMCR_WRITABLE;
            }
            CNTENSET => self.enabled |= value & CYCLES,
            CNTENCLR => self.enabled &= !value,
            INTENSET => self.interrupts |= value & CYCLES,
            INTENCLR => self.interrupts &= !value,
            CCNTR => self.count = value,
            // Filtering by exception level does not change guest time.
            CCFILTR => self.filter = value & 0xfc00_0000,
            USERENR => self.user = value & 0xf,
            SELR => self.select = value & 0x1f,
            _ => {}
        }
    }
}
