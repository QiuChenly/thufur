//! What system operations share: faults, linear accesses as a level reaches
//! them, and RFLAGS as POPF and IRET write it. A fault is its vector above
//! its error code, or above [`NO_CODE`].
use crate::{
    ARITHMETIC, Flags, Kind, State, paging, rflags,
    segment::{Stack, cpl},
};
use thufur_translator::{Access, Error, Mapping, Memory};

pub const CR0_PE: u64 = 1;
pub const CR0_NE: u64 = 1 << 5;
pub const CR0_PG: u64 = 1 << 31;
pub const CR0_WP: u64 = 1 << 16;
pub const DEBUG: u64 = 1;
pub const NMI: u64 = 2;
pub const BREAKPOINT: u64 = 3;
pub const OVERFLOW: u64 = 4;
pub const BOUND: u64 = 5;
pub const INVALID_OPCODE: u64 = 6;
pub const DOUBLE_FAULT: u64 = 8;
pub const GENERAL_PROTECTION: u64 = 13;
pub const PAGE_FAULT: u64 = 14;
pub const SIMD_FAULT: u64 = 19;

pub(crate) const TF: u64 = 1 << 8;
pub(crate) const IF: u64 = 1 << 9;
pub(crate) const DF: u64 = 1 << 10;
pub(crate) const IOPL: u64 = 3 << 12;
pub(crate) const NT: u64 = 1 << 14;
pub(crate) const RF: u64 = 1 << 16;
pub(crate) const VM: u64 = 1 << 17;
pub(crate) const AC: u64 = 1 << 18;
const ID: u64 = 1 << 21;

/// The error code of a fault that has none.
pub const NO_CODE: u64 = 1 << 31;

pub fn fault(vector: u64, code: u64) -> u64 {
    vector << 32 | code
}

pub fn exception(vector: u64) -> u64 {
    vector << 32 | NO_CODE
}

/// What stops a system operation: a guest fault, with the address a page
/// fault reports, or what the frontend does not model.
pub(crate) enum Raised {
    Fault(u64, u64),
    Error(Error),
}

impl From<Error> for Raised {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

pub(crate) type Raise<T> = Result<T, Raised>;

pub(crate) fn general(code: u64) -> Raised {
    Raised::Fault(fault(GENERAL_PROTECTION, code), 0)
}

pub(crate) fn invalid() -> Raised {
    Raised::Fault(exception(INVALID_OPCODE), 0)
}

/// The physical address of linear `address` for `access` at the state's
/// CPL.
pub fn walk(state: &State, memory: &Memory, address: u64, access: Access) -> Result<u64, u64> {
    translate(state, memory, address, access).map(|mapping| mapping.physical)
}

/// [`walk`], with whether the page is global and its size.
pub(crate) fn translate(
    state: &State,
    memory: &Memory,
    address: u64,
    access: Access,
) -> Result<Mapping, u64> {
    paging::walk(state, memory, address, access, cpl(state) == 3).map(|mapping| Mapping {
        physical: mapping.physical & state.a20,
        ..mapping
    })
}

/// CMPXCHG16B at linear `address`, which is 16-byte aligned: RDX:RAX against
/// the memory, which takes RCX:RBX where they match and otherwise loads into
/// the first pair, and ZF tells which.
pub(crate) fn exchange16(state: &mut State, memory: &Memory, address: u64) -> Raise<()> {
    let physical =
        walk(state, memory, address, Access::Write).map_err(|f| Raised::Fault(f, address))?;
    let pair = |low: u64, high: u64| u128::from(high) << 64 | u128::from(low);
    let expected = pair(state.regs[0], state.regs[2]);
    let new = pair(state.regs[3], state.regs[1]);
    let held = memory
        .exchange16(physical, expected, new)
        .unwrap_or_else(|| {
            // Outside writable RAM in two halves, as a device takes no
            // access wider than eight bytes.
            let halves = [physical, physical + 8];
            let mut bytes = [0; 16];
            for (at, half) in halves.into_iter().zip(bytes.chunks_mut(8)) {
                memory.load(at, half);
            }
            let held = u128::from_le_bytes(bytes);
            if held == expected {
                for (at, half) in halves.into_iter().zip(new.to_le_bytes().chunks(8)) {
                    memory.store(at, half);
                }
            }
            held
        });
    let mut flags = crate::arithmetic(state) & !crate::ZF;
    if held == expected {
        flags |= crate::ZF;
    } else {
        (state.regs[0], state.regs[2]) = (held as u64, (held >> 64) as u64);
    }
    set_arithmetic(state, flags);
    Ok(())
}

pub(crate) fn set_arithmetic(state: &mut State, flags: u64) {
    state.flags = Flags {
        kind: Kind::Raw as u64 | 8 << 8,
        a: flags,
        b: 0,
        result: 0,
    };
}

/// Each page's part of the `len` bytes at linear `address` for `access`:
/// its physical address and its range of the bytes; a page fault walks
/// before anything is accessed.
fn pieces(
    state: &State,
    memory: &Memory,
    address: u64,
    len: usize,
    access: Access,
    user: bool,
) -> Raise<[(u64, std::ops::Range<usize>); 2]> {
    let first = (0x1000 - (address & 0xfff) as usize).min(len);
    let mut pieces = [(0, 0..first), (0, first..len)];
    for (physical, range) in &mut pieces {
        if range.start != range.end {
            let at = address.wrapping_add(range.start as u64);
            *physical = paging::walk(state, memory, at, access, user)
                .map(|mapping| mapping.physical)
                .map_err(|fault| Raised::Fault(fault, at))?;
        }
    }
    Ok(pieces)
}

/// The `size` bytes at linear `address`, as CPL 3 reads them where `user`,
/// else as the supervisor does, for the descriptor tables, the TSS and a
/// handler's stack.
pub(crate) fn read_at(
    state: &State,
    memory: &Memory,
    address: u64,
    size: usize,
    user: bool,
) -> Raise<u64> {
    let mut bytes = [0xff; 8];
    for (physical, range) in pieces(state, memory, address, size, Access::Read, user)? {
        access_read(state, memory, physical, &mut bytes[range]);
    }
    Ok(u64::from_le_bytes(bytes) & (u64::MAX >> (64 - 8 * size)))
}

/// Writes the `size` low bytes of `value` at linear `address`, as
/// [`read_at`] reads, after checking every page.
pub(crate) fn write_at(
    state: &State,
    memory: &Memory,
    address: u64,
    value: u64,
    size: usize,
    user: bool,
) -> Raise<()> {
    let bytes = value.to_le_bytes();
    for (physical, range) in pieces(state, memory, address, size, Access::Write, user)? {
        access_write(state, memory, physical, &bytes[range]);
    }
    Ok(())
}

/// Reads physical `address`: from the APIC where it claims it, else from
/// memory or the machine; outside RAM a read finds what the machine answers.
fn access_read(state: &State, memory: &Memory, address: u64, data: &mut [u8]) {
    if crate::apic::claims(state, address) {
        crate::apic::read(state, address, data);
    } else {
        memory.load(address, data);
    }
}

/// Writes physical `address`, as [`access_read`] reads, but for the APIC,
/// whose side effects need the state mutable: those writes wait in `memory`
/// for the end of the operation.
fn access_write(state: &State, memory: &Memory, address: u64, data: &[u8]) {
    if crate::apic::claims(state, address) {
        memory.defer(address, data);
    } else {
        memory.store(address, data);
    }
}

/// The `size` bytes at linear `address`, as the state's CPL reads them;
/// outside RAM they read as all ones.
pub(crate) fn read(state: &State, memory: &Memory, address: u64, size: usize) -> Raise<u64> {
    read_at(state, memory, address, size, cpl(state) == 3)
}

/// Writes the `size` low bytes of `value` at linear `address` as the
/// state's CPL does, after checking every page; outside RAM they are
/// dropped.
pub(crate) fn write(
    state: &State,
    memory: &Memory,
    address: u64,
    value: u64,
    size: usize,
) -> Raise<()> {
    write_at(state, memory, address, value, size, cpl(state) == 3)
}

/// The pages an operation that steps through memory reached last, one for
/// reads and one for writes, as a TLB keeps them: it walks again only on
/// another page.
#[derive(Default)]
pub(crate) struct Walked {
    read: Option<(u64, u64)>,
    write: Option<(u64, u64)>,
}

impl Walked {
    /// The physical address of linear `address` for `access`.
    pub(crate) fn physical(
        &mut self,
        state: &State,
        memory: &Memory,
        address: u64,
        access: Access,
    ) -> Raise<u64> {
        let slot = match access {
            Access::Write => &mut self.write,
            _ => &mut self.read,
        };
        let (page, offset) = (address >> 12, address & 0xfff);
        if let Some((walked, physical)) = *slot
            && walked == page
        {
            return Ok(physical | offset);
        }
        let at =
            walk(state, memory, address, access).map_err(|fault| Raised::Fault(fault, address))?;
        *slot = Some((page, at & !0xfff));
        Ok(at)
    }

    /// [`read`] through the pages walked.
    pub(crate) fn read(
        &mut self,
        state: &State,
        memory: &Memory,
        address: u64,
        size: usize,
    ) -> Raise<u64> {
        if (address & 0xfff) as usize + size > 0x1000 {
            return read(state, memory, address, size);
        }
        let physical = self.physical(state, memory, address, Access::Read)?;
        let mut bytes = [0xff; 8];
        access_read(state, memory, physical, &mut bytes[..size]);
        Ok(u64::from_le_bytes(bytes) & (u64::MAX >> (64 - 8 * size)))
    }

    /// [`write`] through the pages walked.
    pub(crate) fn write(
        &mut self,
        state: &State,
        memory: &Memory,
        address: u64,
        value: u64,
        size: usize,
    ) -> Raise<()> {
        if (address & 0xfff) as usize + size > 0x1000 {
            return write(state, memory, address, value, size);
        }
        let physical = self.physical(state, memory, address, Access::Write)?;
        access_write(state, memory, physical, &value.to_le_bytes()[..size]);
        Ok(())
    }
}

/// The RFLAGS bits that IRET and POPF write: IOPL only from CPL 0 and IF
/// only at or below IOPL.
pub(crate) fn writable(state: &State) -> u64 {
    writable_at(cpl(state), state.rflags >> 12 & 3)
}

/// The RFLAGS bits that IRET and POPF write at `cpl` under `iopl`.
pub(crate) fn writable_at(cpl: u64, iopl: u64) -> u64 {
    let mut writable = ARITHMETIC | TF | IF | DF | IOPL | NT | AC | ID;
    if cpl > 0 {
        writable &= !IOPL;
    }
    if cpl > iopl {
        writable &= !IF;
    }
    writable
}

/// Sets RFLAGS, keeping its arithmetic flags as a raw flag operation.
pub(crate) fn set_rflags(state: &mut State, flags: u64) {
    state.rflags = flags & !ARITHMETIC;
    state.flags = Flags {
        kind: Kind::Raw as u64 | 8 << 8,
        a: flags,
        ..Flags::default()
    };
}

/// POPF of `size` bytes: pops RFLAGS or its low word, clearing RF; in
/// virtual-8086 mode below IOPL 3 it raises #GP.
pub(crate) fn popf(state: &mut State, memory: &Memory, size: u64) -> Raise<()> {
    if state.rflags & VM != 0 && state.rflags & IOPL != IOPL {
        return Err(general(0));
    }
    let mut stack = Stack::current(state);
    let flags = stack.pop(state, memory, size)?;
    let mut writable = writable(state);
    if size == 2 {
        writable &= 0xffff;
    }
    if state.rflags & VM != 0 {
        writable &= !IOPL;
    }
    let kept = if size == 2 { u64::MAX } else { !RF };
    set_rflags(state, rflags(state) & kept & !writable | flags & writable);
    stack.commit(state);
    Ok(())
}
