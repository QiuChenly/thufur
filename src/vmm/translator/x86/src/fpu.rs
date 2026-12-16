//! The x87 and SSE state: XMM0 to XMM15 and MXCSR, and the x87 registers
//! with their control, status and tag words. MXCSR's rounding control and
//! flush to zero are the environment generated code runs in, and the
//! exceptions it raises collect in MXCSR's flags. FXSAVE and FXRSTOR are
//! system operations, so they see the flags so far. LDMXCSR and STMXCSR,
//! which 64-bit Windows runs at every system call, leave the block only to
//! collect flags or for a new value, which applies from the next block.
//! CR0.EM, CR0.TS, CR0.MP and
//! CR4.OSFXSR are in the mode key and raise #UD or #NM at translation;
//! [`x87`](crate::x87) has the x87 instructions.
use crate::{
    CHANGE_MXCSR, EMULATION, FXRSTOR, FXSAVE, FXSR, Lower, MONITOR, State, TASK_SWITCHED,
    system::{self, GENERAL_PROTECTION, INVALID_OPCODE, Raise, Raised},
};
use iced_x86::{CpuidFeature, Instruction, Mnemonic};
use serde::{Deserialize, Serialize};
use std::mem::offset_of;
use thufur_translator::{
    Access, DENORMAL, DIVIDE, Environment, INEXACT, INVALID, Memory, OVERFLOW, Rounding, UNDERFLOW,
    ir::{Binary, Condition, Exit, Type},
};

pub const DEVICE_NOT_AVAILABLE: u64 = 7;
/// MXCSR's exception flags, which nothing translated depends on.
const MXCSR_FLAGS: u64 = 0x3f;

const CR4_OSXMMEXCPT: u64 = 1 << 10;

/// MXCSR's bits that FXRSTOR and LDMXCSR accept, its denormals-are-zero
/// and flush-to-zero bits and its reset value.
pub const MXCSR_MASK: u64 = 0xffff;
const DENORMALS_ARE_ZERO: u64 = 1 << 6;
const FLUSH_TO_ZERO: u64 = 1 << 15;
const MXCSR: u64 = 0x1f80;
/// The x87 control word's reset value.
const FCW: u64 = 0x37f;

/// A 128-bit register as its low and high halves.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Xmm(pub [u64; 2]);

#[repr(C)]
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Fpu {
    /// XMM0 to XMM15, then the scratch registers where the IR keeps an
    /// operand from memory, a shift's count and intermediate results.
    pub xmm: [Xmm; 16 + SCRATCHES],
    pub mxcsr: u64,
    /// The x87 control and status words, the abridged tag word FXSAVE
    /// stores, the last opcode and the last instruction's and operand's
    /// addresses.
    pub fcw: u64,
    pub fsw: u64,
    pub ftw: u64,
    pub fop: u64,
    pub fip: u64,
    pub fdp: u64,
    /// R0 to R7, 80 bits each in the low ten bytes.
    pub st: [Xmm; 8],
    /// The status and tag words an x87 store commits once it has stored.
    pub stored: [u64; 2],
    /// Whether FERR# was asserted for the pending exception, with CR0.NE
    /// clear.
    pub ferr: u64,
}

impl Default for Fpu {
    fn default() -> Self {
        Self {
            xmm: [Xmm::default(); 16 + SCRATCHES],
            mxcsr: MXCSR,
            fcw: FCW,
            fsw: 0,
            ftw: 0,
            fop: 0,
            fip: 0,
            fdp: 0,
            st: [Xmm::default(); 8],
            stored: [0; 2],
            ferr: 0,
        }
    }
}

pub(crate) const fn xmm_offset(index: usize) -> u32 {
    (offset_of!(State, fpu.xmm) + size_of::<Xmm>() * index) as u32
}

const SCRATCHES: usize = 6;

/// The field of scratch register `index`.
pub(crate) const fn scratch(index: usize) -> u32 {
    xmm_offset(16 + index)
}

/// The scratch register that keeps a register a trapping instruction may
/// have to leave unchanged.
pub(crate) const UNDO: u32 = scratch(SCRATCHES - 1);

/// The scratch register memory operands load into.
pub(crate) const SCRATCH: u32 = scratch(0);

/// The environment MXCSR sets: its rounding control, DAZ and FTZ, with
/// x86's alternate handling.
pub(crate) fn environment(state: &State) -> Environment {
    let rounding = match state.fpu.mxcsr >> 13 & 3 {
        0 => Rounding::Nearest,
        1 => Rounding::Down,
        2 => Rounding::Up,
        _ => Rounding::Zero,
    };
    Environment {
        rounding,
        flush_inputs: state.fpu.mxcsr & DENORMALS_ARE_ZERO != 0,
        flush_results: state.fpu.mxcsr & FLUSH_TO_ZERO != 0,
        default_nan: false,
        alternate: true,
    }
}

/// What a block in the mode that traps SIMD exceptions left to check.
pub(crate) fn check_simd(state: &mut State) -> Option<u64> {
    let raised = std::mem::take(&mut state.simd_raised);
    let guarded = std::mem::take(&mut state.simd_undo);
    let masks = state.fpu.mxcsr >> 7 & 0x3f;
    if guarded == 0 || raised & !masks == 0 {
        return None;
    }
    let register = guarded as usize - 1;
    state.fpu.xmm[register] = state.fpu.xmm[16 + SCRATCHES - 1];
    state.rip = state.simd_ip;
    Some(match state.cr4 & CR4_OSXMMEXCPT {
        0 => INVALID_OPCODE,
        _ => system::SIMD_FAULT,
    })
}

pub(crate) fn traps(state: &State) -> bool {
    state.fpu.mxcsr >> 7 & 0x3f != 0x3f
}

pub(crate) fn raised(state: &mut State, exceptions: u32) {
    let flags = [
        (INVALID, 1),
        (DENORMAL, 1 << 1),
        (DIVIDE, 1 << 2),
        (OVERFLOW, 1 << 3),
        (UNDERFLOW, 1 << 4),
        (INEXACT, 1 << 5),
    ];
    for (exception, flag) in flags {
        if exceptions & exception != 0 {
            state.fpu.mxcsr |= flag;
            state.simd_raised |= flag;
        }
    }
}

fn general() -> Raised {
    Raised::Fault(system::fault(GENERAL_PROTECTION, 0), 0)
}

pub(crate) fn load_mxcsr(state: &mut State, value: u64) -> Raise<()> {
    if value & !MXCSR_MASK != 0 {
        return Err(general());
    }
    state.fpu.mxcsr = value;
    Ok(())
}

/// The 32 bytes FXSAVE stores before the registers, in its 64-bit format
/// or with 32-bit addresses and null selectors.
fn header(state: &State, wide: bool) -> [u64; 4] {
    let fpu = &state.fpu;
    let words = fpu.fcw | fpu.fsw << 16 | (fpu.ftw & 0xff) << 32 | (fpu.fop & 0x7ff) << 48;
    let (ip, dp) = match wide {
        true => (fpu.fip, fpu.fdp),
        false => (fpu.fip & 0xffff_ffff, fpu.fdp & 0xffff_ffff),
    };
    [words, ip, dp, fpu.mxcsr | MXCSR_MASK << 32]
}

/// The physical x87 register of stack register ST(`index`).
fn physical(state: &State, index: usize) -> usize {
    (state.fpu.fsw as usize >> 11 & 7).wrapping_add(index) & 7
}

/// FXSAVE to the 16-byte-aligned `address`: the header, ST(0) to ST(7)
/// and the XMM registers, leaving the rest of the 512 bytes.
pub(crate) fn fxsave(state: &State, memory: &Memory, address: u64, wide: bool) -> Raise<()> {
    if address & 15 != 0 {
        return Err(general());
    }
    let mut image = header(state, wide).to_vec();
    for index in 0..8 {
        let register = state.fpu.st[physical(state, index)].0;
        image.extend([register[0], register[1] & 0xffff]);
    }
    image.extend(state.fpu.xmm[..16].iter().flat_map(|xmm| xmm.0));
    // Both pages fault before either changes.
    for at in [address, address + 8 * image.len() as u64 - 1] {
        system::walk(state, memory, at, Access::Write).map_err(|fault| Raised::Fault(fault, at))?;
    }
    for (index, &word) in image.iter().enumerate() {
        system::write(state, memory, address + 8 * index as u64, word, 8)?;
    }
    Ok(())
}

pub(crate) fn fxrstor(state: &mut State, memory: &Memory, address: u64, wide: bool) -> Raise<()> {
    if address & 15 != 0 {
        return Err(general());
    }
    let mut image = [0; 52];
    for (index, word) in image.iter_mut().enumerate() {
        *word = system::read(state, memory, address + 8 * index as u64, 8)?;
    }
    let mxcsr = image[3] & 0xffff_ffff;
    if mxcsr & !MXCSR_MASK != 0 {
        return Err(general());
    }
    let fpu = &mut state.fpu;
    let words = image[0];
    (fpu.fcw, fpu.fsw, fpu.ftw, fpu.fop) = (
        words & 0xffff,
        words >> 16 & 0xffff,
        words >> 32 & 0xff,
        words >> 48 & 0x7ff,
    );
    (fpu.fip, fpu.fdp) = match wide {
        true => (image[1], image[2]),
        false => (image[1] & 0xffff_ffff, image[2] & 0xffff_ffff),
    };
    fpu.mxcsr = mxcsr;
    for index in 0..8 {
        let at = 4 + 2 * index;
        let register = physical(state, index);
        state.fpu.st[register] = Xmm([image[at], image[at + 1] & 0xffff]);
    }
    for (index, xmm) in state.fpu.xmm[..16].iter_mut().enumerate() {
        *xmm = Xmm([image[20 + 2 * index], image[21 + 2 * index]]);
    }
    Ok(())
}

/// Whether an instruction is an x87, MMX, SSE to SSE4.2 or FXSR one, which
/// [`Lower::available`] checks.
pub(crate) fn uses(instruction: &Instruction) -> bool {
    instruction.mnemonic() == Mnemonic::Wait
        || instruction.cpuid_features().iter().any(|feature| {
            matches!(
                feature,
                CpuidFeature::FPU
                    | CpuidFeature::FPU287
                    | CpuidFeature::FPU387
                    | CpuidFeature::MMX
                    | CpuidFeature::SSE
                    | CpuidFeature::SSE2
                    | CpuidFeature::SSE3
                    | CpuidFeature::SSSE3
                    | CpuidFeature::SSE4_1
                    | CpuidFeature::SSE4_2
                    | CpuidFeature::FXSR
            )
        })
}

impl Lower<'_> {
    /// Raises #UD or #NM at an x87 or SSE instruction the mode key
    /// disables, ending the block; returns whether it did not.
    pub(crate) fn available(&mut self, instruction: &Instruction) -> bool {
        let set = |bit: u64| self.mode & bit != 0;
        let (em, ts) = (set(EMULATION), set(TASK_SWITCHED));
        // FISTTP, an SSE3 instruction, is an x87 one.
        let x87 = instruction.mnemonic() == Mnemonic::Fisttp;
        let sse = !x87
            && instruction.cpuid_features().iter().any(|feature| {
                matches!(
                    feature,
                    CpuidFeature::SSE
                        | CpuidFeature::SSE2
                        | CpuidFeature::SSE3
                        | CpuidFeature::SSSE3
                        | CpuidFeature::SSE4_1
                        | CpuidFeature::SSE4_2
                )
            });
        let mmx = self.is_mmx(instruction);
        let vector = match instruction.mnemonic() {
            Mnemonic::Wait => (ts && set(MONITOR)).then_some(DEVICE_NOT_AVAILABLE),
            _ if mmx && em => Some(INVALID_OPCODE),
            _ if sse && (em || !set(FXSR)) => Some(INVALID_OPCODE),
            _ if ts || (em && !sse) => Some(DEVICE_NOT_AVAILABLE),
            _ => None,
        };
        if let Some(vector) = vector {
            let at = self.ip(instruction);
            self.finish(Exit::Raise(system::exception(vector), at));
        }
        vector.is_none()
    }

    /// Runs the instruction again after the dispatcher takes the exceptions
    /// generated code raised, if it raised any.
    fn collect_exceptions(&mut self) {
        let raised = self.block.raised();
        self.block.check(raised, system::exception(crate::RETRY));
    }

    pub(crate) fn fpu(&mut self, instruction: &Instruction) -> Option<()> {
        match instruction.mnemonic() {
            Mnemonic::Ldmxcsr => {
                self.collect_exceptions();
                let address = self.address(instruction)?;
                let value = self.block.load(Type::I32, address);
                let value = self.block.zext(Type::I64, value);
                // 64-bit Windows loads one at every system call and its
                // return, which differ in their flags at most; any other
                // change leaves the block, and the instruction runs again.
                let field = offset_of!(State, fpu.mxcsr) as u32;
                let held = self.block.get(Type::I64, field);
                let difference = self.block.binary(Binary::Xor, value, held);
                let control = self.block.constant(Type::I64, !MXCSR_FLAGS);
                let difference = self.block.binary(Binary::And, difference, control);
                let zero = self.block.constant(Type::I64, 0);
                let changed = self.block.compare(Condition::Ne, difference, zero);
                self.block.set(offset_of!(State, operand) as u32, value);
                self.block.check(changed, system::exception(CHANGE_MXCSR));
                self.block.set(field, value);
            }
            Mnemonic::Stmxcsr => {
                self.collect_exceptions();
                let address = self.address(instruction)?;
                let field = offset_of!(State, fpu.mxcsr) as u32;
                let value = self.block.get(Type::I32, field);
                self.block.store(address, value);
            }
            Mnemonic::Fxsave | Mnemonic::Fxsave64 | Mnemonic::Fxrstor | Mnemonic::Fxrstor64 => {
                let address = self.address(instruction)?;
                let operation = match instruction.mnemonic() {
                    Mnemonic::Fxsave | Mnemonic::Fxsave64 => FXSAVE,
                    _ => FXRSTOR,
                };
                let wide = matches!(
                    instruction.mnemonic(),
                    Mnemonic::Fxsave64 | Mnemonic::Fxrstor64
                );
                self.system(
                    instruction,
                    operation | u64::from(wide) << 16,
                    Some(address),
                );
            }
            _ => return None,
        }
        Some(())
    }
}
