//! The OS Lock starts locked. With no external debugger, the debug
//! communications channel has no data and drops what the guest sends.
use super::{Lower, State, Type, Value, system};
use serde::{Deserialize, Serialize};

const OSLAR: u16 = 0x8084;
const OSLSR: u16 = 0x808c;
const OSDLR: u16 = 0x809c;
pub const MDCCSR: u16 = 0x9808;
const DBGDTR: u16 = 0x9820;
/// DBGDTRRX_EL0 when read, DBGDTRTX_EL0 when written.
const DBGDTR_RX_TX: u16 = 0x9828;
pub const MDSCR: u16 = 0x8012;
const MDCCINT: u16 = 0x8010;
/// MDSCR_EL1.TDCC, which traps EL0's comms channel accesses to EL1.
pub const TDCC: u64 = 1 << 12;

pub fn comms(reg: u16) -> bool {
    matches!(reg, MDCCSR | DBGDTR | DBGDTR_RX_TX)
}

/// The debug registers a hardware backend holds for the guest: the
/// breakpoint and watchpoint banks (op0 2, op1 0, CRn 0, op2 4–7) and
/// MDCCINT_EL1. The others read as zero and ignore writes.
pub fn native(reg: u16) -> bool {
    reg == MDCCINT || (reg >> 7 == 0x8000 >> 7 && reg & 7 >= 4)
}
/// OSLSR_EL1.OSLM: the OS Lock is implemented, as in Armv8.
const OS_LOCK_MODEL: u64 = 1 << 3;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OsLock {
    locked: bool,
    double: bool,
}

impl Default for OsLock {
    fn default() -> Self {
        Self {
            locked: true,
            double: false,
        }
    }
}

impl OsLock {
    pub fn read(&self, reg: u16) -> Option<u64> {
        match reg {
            OSLSR => Some(OS_LOCK_MODEL | u64::from(self.locked) << 1),
            OSDLR => Some(self.double.into()),
            MDCCSR | DBGDTR | DBGDTR_RX_TX => Some(0),
            _ => None,
        }
    }

    pub fn write(&mut self, reg: u16, value: u64) -> bool {
        match reg {
            OSLAR => self.locked = value & 1 != 0,
            OSDLR => self.double = value & 1 != 0,
            DBGDTR | DBGDTR_RX_TX => {}
            _ => return false,
        }
        true
    }
}

const SS: u64 = 1;
const KDE: u64 = 1 << 13;
const MDE: u64 = 1 << 15;
pub(super) const PSTATE_SS: u64 = 1 << 21;
pub(super) const INSTRUCTION: u64 = 1 << 10;
pub(super) const DATA: u64 = 1 << 11;
pub(super) const HIT: u64 = 1 << 62;

// The low bits match DBGWCR_EL1.LSC. A read-modify-write can trigger either.
pub(super) fn access(bytes: u64, load: bool) -> u64 {
    (bytes << 2) | if load { 1 } else { 2 }
}

// Two breakpoint/watchpoint pairs. Only the last breakpoint matches a context ID.
#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct Monitor {
    lock: OsLock,
    pub(super) control: u64,
    points: [[u64; 4]; 2],
    comms: u64,
}

impl Monitor {
    pub(super) fn read(&self, reg: u16) -> Option<u64> {
        match reg {
            MDSCR => Some(self.control),
            MDCCINT => Some(self.comms),
            0x8004..=0x8007 | 0x800c..=0x800f => {
                Some(self.points[usize::from(reg >> 3 & 1)][usize::from(reg & 3)])
            }
            _ => self.lock.read(reg),
        }
    }

    pub(super) fn write(&mut self, reg: u16, value: u64) -> bool {
        match reg {
            MDSCR => self.control = value & (SS | TDCC | KDE | MDE),
            MDCCINT => self.comms = value & (3 << 29),
            0x8004..=0x8007 | 0x800c..=0x800f => {
                let mask = [!3, 0xff_e1e7, !3, 0x1f1f_ffff][usize::from(reg & 3)];
                self.points[usize::from(reg >> 3 & 1)][usize::from(reg & 3)] = value & mask;
            }
            _ => return self.lock.write(reg, value),
        }
        true
    }

    pub(super) fn mode(&self, user: bool, pstate: u64) -> u64 {
        if self.control & (MDE | SS) == 0
            || self.lock.locked
            || self.lock.double
            || (!user && (self.control & KDE == 0 || pstate & (1 << 9) != 0))
        {
            return 0;
        }
        let mut flags = if self.control & SS != 0 {
            INSTRUCTION
        } else {
            0
        };
        if self.control & MDE != 0 {
            for &[_, bcr, _, wcr] in &self.points {
                if bcr & 1 != 0 {
                    flags |= INSTRUCTION;
                }
                if wcr & 1 != 0 {
                    flags |= DATA;
                }
            }
        }
        flags
    }

    pub(super) fn event(
        &self,
        user: bool,
        pstate: &mut u64,
        context: u64,
        address: u64,
        access: u64,
    ) -> Option<u64> {
        let syndrome = |ec: u64| ((ec | u64::from(!user)) << 26) | system::IL;
        if access == 0 && self.control & SS != 0 {
            if *pstate & PSTATE_SS == 0 {
                return Some(syndrome(0x32) | (1 << 24));
            }
            *pstate &= !PSTATE_SS;
        }
        if self.control & MDE == 0 {
            return None;
        }
        let enabled =
            |cr: u64| cr & 1 != 0 && cr & (2 << u32::from(user)) != 0 && cr >> 14 & 3 != 2;
        let [id, ctrl, _, _] = self.points[1];
        let matches_context = id as u32 == context as u32;
        let linked = |cr: u64| {
            cr & (1 << 20) == 0
                || (cr >> 16 & 15 == 1 && ctrl >> 20 == 3 && enabled(ctrl) && matches_context)
        };
        for (index, &[bvr, bcr, wvr, wcr]) in self.points.iter().enumerate() {
            if access == 0 {
                if enabled(bcr)
                    && linked(bcr)
                    && match bcr >> 20 {
                        0 | 1 => bvr == address && bcr >> 5 & 15 == 15,
                        2 => index == 1 && matches_context,
                        _ => false,
                    }
                {
                    return Some(syndrome(0x30));
                }
            } else if enabled(wcr) && linked(wcr) && wcr >> 3 & access & 3 != 0 {
                let mask = wcr >> 24 & 31;
                let matches = |byte: u64| {
                    if mask >= 3 {
                        (byte ^ wvr) >> mask == 0
                    } else {
                        let offset = byte.wrapping_sub(wvr);
                        offset < 8 && wcr >> (5 + offset) & 1 != 0
                    }
                };
                if (0..access >> 2).any(|n| matches(address.wrapping_add(n))) {
                    return Some(syndrome(0x34) | ((access & 2) << 5));
                }
            }
        }
        None
    }
}

// The normal mode emits neither calls nor per-access tests.
extern "C" fn check(state: *mut u8, address: u64, access: u64) -> u64 {
    // SAFETY: The block runs with a live State. Only its unpinned register bank is accessed.
    let regs = unsafe { &mut (*state.cast::<State>()).regs };
    u64::from(regs.debug_event(address, access))
}

impl Lower<'_> {
    pub(super) fn debug_check(&mut self, address: Value, access: u64) {
        let access = self.block.constant(Type::I64, access);
        let hit = self.block.call(check, address, access);
        self.block.check(hit, HIT);
    }

    pub(super) fn watch(&mut self, address: Value, bytes: u64, load: bool) {
        if self.mode & DATA != 0 {
            self.debug_check(address, access(bytes, load));
        }
    }
}
