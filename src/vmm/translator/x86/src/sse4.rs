//! The SSE3, SSSE3, SSE4.1 and SSE4.2 instructions on XMM registers. Lane
//! operations are the IR's vector operations; horizontal ones shuffle the
//! even and odd lanes into scratch registers and combine them; blends,
//! duplications, PALIGNR and INSERTPS are shuffles; BLENDV selects through
//! XMM0's sign mask; PTEST tests the halves as values. MPSADBW, PHMINPOSUW
//! and the string comparisons, which no host instruction resembles, are
//! helpers on the state. The string comparisons read memory at any
//! alignment, set the flags raw and write RCX or XMM0.
use crate::{
    Lower, State,
    fpu::{scratch, xmm_offset},
};
use iced_x86::{Code, Instruction, Mnemonic, OpKind};
use thufur_translator::{
    Rounding,
    ir::{Accumulate, Binary, Condition, Float, Lanes, Precision, Type, Unary, Value, Vector},
};

use Precision::{Double, Single};

const LANES: &[(Mnemonic, Vector)] = &[
    (Mnemonic::Pabsb, Vector::Abs(Lanes::B)),
    (Mnemonic::Pabsw, Vector::Abs(Lanes::H)),
    (Mnemonic::Pabsd, Vector::Abs(Lanes::S)),
    (Mnemonic::Psignb, Vector::Sign(Lanes::B)),
    (Mnemonic::Psignw, Vector::Sign(Lanes::H)),
    (Mnemonic::Psignd, Vector::Sign(Lanes::S)),
    (Mnemonic::Pmaddubsw, Vector::MulPairsBytes),
    (Mnemonic::Pmulhrsw, Vector::MulHighRound),
    (Mnemonic::Pshufb, Vector::Lookup),
    (Mnemonic::Pminsb, Vector::Min(Lanes::B, true)),
    (Mnemonic::Pmaxsb, Vector::Max(Lanes::B, true)),
    (Mnemonic::Pminuw, Vector::Min(Lanes::H, false)),
    (Mnemonic::Pmaxuw, Vector::Max(Lanes::H, false)),
    (Mnemonic::Pminsd, Vector::Min(Lanes::S, true)),
    (Mnemonic::Pmaxsd, Vector::Max(Lanes::S, true)),
    (Mnemonic::Pminud, Vector::Min(Lanes::S, false)),
    (Mnemonic::Pmaxud, Vector::Max(Lanes::S, false)),
    (Mnemonic::Pmulld, Vector::Mul(Lanes::S, Accumulate::None)),
    (Mnemonic::Pmuldq, Vector::MulWide(true)),
    (Mnemonic::Pcmpeqq, Vector::Equal(Lanes::D)),
    (Mnemonic::Pcmpgtq, Vector::Greater(Lanes::D, true)),
    (Mnemonic::Packusdw, Vector::Pack(Lanes::S, true)),
    (Mnemonic::Pmovsxbw, Vector::Extend(Lanes::B, Lanes::H, true)),
    (Mnemonic::Pmovsxbd, Vector::Extend(Lanes::B, Lanes::S, true)),
    (Mnemonic::Pmovsxbq, Vector::Extend(Lanes::B, Lanes::D, true)),
    (Mnemonic::Pmovsxwd, Vector::Extend(Lanes::H, Lanes::S, true)),
    (Mnemonic::Pmovsxwq, Vector::Extend(Lanes::H, Lanes::D, true)),
    (Mnemonic::Pmovsxdq, Vector::Extend(Lanes::S, Lanes::D, true)),
    (
        Mnemonic::Pmovzxbw,
        Vector::Extend(Lanes::B, Lanes::H, false),
    ),
    (
        Mnemonic::Pmovzxbd,
        Vector::Extend(Lanes::B, Lanes::S, false),
    ),
    (
        Mnemonic::Pmovzxbq,
        Vector::Extend(Lanes::B, Lanes::D, false),
    ),
    (
        Mnemonic::Pmovzxwd,
        Vector::Extend(Lanes::H, Lanes::S, false),
    ),
    (
        Mnemonic::Pmovzxwq,
        Vector::Extend(Lanes::H, Lanes::D, false),
    ),
    (
        Mnemonic::Pmovzxdq,
        Vector::Extend(Lanes::S, Lanes::D, false),
    ),
];

/// The horizontal operations: what combines each pair, and its lanes'
/// bytes.
const PAIRS: &[(Mnemonic, Vector, usize)] = &[
    (Mnemonic::Phaddw, Vector::Add(Lanes::H), 2),
    (Mnemonic::Phaddd, Vector::Add(Lanes::S), 4),
    (Mnemonic::Phaddsw, Vector::AddSaturate(Lanes::H, true), 2),
    (Mnemonic::Phsubw, Vector::Sub(Lanes::H), 2),
    (Mnemonic::Phsubd, Vector::Sub(Lanes::S), 4),
    (Mnemonic::Phsubsw, Vector::SubSaturate(Lanes::H, true), 2),
    (
        Mnemonic::Haddps,
        Vector::Float(Float::Add, Single, false),
        4,
    ),
    (
        Mnemonic::Haddpd,
        Vector::Float(Float::Add, Double, false),
        8,
    ),
    (
        Mnemonic::Hsubps,
        Vector::Float(Float::Sub, Single, false),
        4,
    ),
    (
        Mnemonic::Hsubpd,
        Vector::Float(Float::Sub, Double, false),
        8,
    ),
];

/// A shuffle's indices taking each `bytes`-byte lane `lane` of the 32
/// bytes that `pick` names.
fn pick(bytes: usize, lane: impl Fn(usize) -> Option<usize>) -> [u8; 16] {
    std::array::from_fn(|i| match lane(i / bytes) {
        Some(lane) => (lane * bytes + i % bytes) as u8,
        None => 0xff,
    })
}

/// A blend's indices: lane `i` of the second where bit `i` of `mask` is
/// set, else of the first.
fn blend(bytes: usize, mask: u8) -> [u8; 16] {
    let lanes = 16 / bytes;
    pick(bytes, |i| Some(i + lanes * usize::from(mask >> i & 1)))
}

fn register(state: &State, index: u64) -> [u8; 16] {
    let xmm = state.fpu.xmm[index as usize & 0xff].0;
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&xmm[0].to_le_bytes());
    bytes[8..].copy_from_slice(&xmm[1].to_le_bytes());
    bytes
}

fn set_register(state: &mut State, index: u64, bytes: [u8; 16]) {
    let low = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let high = u64::from_le_bytes(bytes[8..].try_into().unwrap());
    state.fpu.xmm[index as usize & 0xff].0 = [low, high];
}

/// MPSADBW of the registers `indices` holds, the destination's in its low
/// byte, with `imm`'s offsets.
extern "C" fn sum_differences(state: *mut u8, indices: u64, imm: u64) -> u64 {
    // SAFETY: Generated code passes the vCPU's state.
    let state = unsafe { &mut *state.cast::<State>() };
    let (a, b) = (register(state, indices), register(state, indices >> 8));
    let (first, second) = (4 * (imm as usize >> 2 & 1), 4 * (imm as usize & 3));
    let mut result = [0; 16];
    for word in 0..8 {
        let sum: u16 = (0..4)
            .map(|k| u16::from(a[first + word + k].abs_diff(b[second + k])))
            .sum();
        result[2 * word..2 * word + 2].copy_from_slice(&sum.to_le_bytes());
    }
    set_register(state, indices, result);
    0
}

/// PHMINPOSUW: the source's least unsigned word and its index.
extern "C" fn minimum_position(state: *mut u8, indices: u64, _: u64) -> u64 {
    // SAFETY: Generated code passes the vCPU's state.
    let state = unsafe { &mut *state.cast::<State>() };
    let source = register(state, indices >> 8);
    let words: Vec<u16> = (0..8)
        .map(|i| u16::from_le_bytes([source[2 * i], source[2 * i + 1]]))
        .collect();
    let (index, &least) = words
        .iter()
        .enumerate()
        .min_by_key(|&(index, &word)| (word, index))
        .unwrap();
    let mut result = [0; 16];
    result[..2].copy_from_slice(&least.to_le_bytes());
    result[2] = index as u8;
    set_register(state, indices, result);
    0
}

/// PCMPESTRI, PCMPESTRM, PCMPISTRI and PCMPISTRM of the registers
/// `operands` holds, with explicit lengths in RAX and RDX (64-bit for a
/// REX.W) or up to a zero element, writing RCX's index or XMM0's mask;
/// returns the flags in RFLAGS's layout.
extern "C" fn compare_strings(state: *mut u8, operands: u64, imm: u64) -> u64 {
    // SAFETY: Generated code passes the vCPU's state.
    let state = unsafe { &mut *state.cast::<State>() };
    let (explicit, wide, mask) = (
        operands >> 16 & 1 != 0,
        operands >> 17 & 1 != 0,
        operands >> 18 & 1 != 0,
    );
    let (words, signed) = (imm & 1 != 0, imm & 2 != 0);
    let count = if words { 8 } else { 16 };
    let elements = |bytes: [u8; 16]| -> Vec<i32> {
        (0..count)
            .map(|i| match (words, signed) {
                (true, true) => i32::from(i16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])),
                (true, false) => i32::from(u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])),
                (false, true) => i32::from(bytes[i] as i8),
                (false, false) => i32::from(bytes[i]),
            })
            .collect()
    };
    let (a, b) = (
        elements(register(state, operands)),
        elements(register(state, operands >> 8)),
    );
    let length = |values: &[i32], register: usize| match explicit {
        true => {
            let value = state.regs[register];
            let magnitude = match wide {
                true => (value as i64).unsigned_abs(),
                false => u64::from((value as i32).unsigned_abs()),
            };
            magnitude.min(count as u64) as usize
        }
        false => values.iter().position(|&value| value == 0).unwrap_or(count),
    };
    let (la, lb) = (length(&a, 0), length(&b, 2));
    let aggregation = imm >> 2 & 3;
    // Whether b[i] and a[j] meet the aggregation's test, with its rules for
    // invalid elements.
    let test = |i: usize, j: usize| -> bool {
        let (va, vb) = (j < la, i < lb);
        match aggregation {
            0 => va && vb && b[i] == a[j],
            1 => {
                va && vb
                    && if j.is_multiple_of(2) {
                        b[i] >= a[j]
                    } else {
                        b[i] <= a[j]
                    }
            }
            2 => match (va, vb) {
                (false, false) => true,
                (true, true) => b[i] == a[j],
                _ => false,
            },
            _ => match (va, vb) {
                (false, _) => true,
                (true, false) => false,
                (true, true) => b[i] == a[j],
            },
        }
    };
    let mut result = 0u32;
    for i in 0..count {
        let set = match aggregation {
            0 => (0..count).any(|j| test(i, j)),
            1 => (0..count / 2).any(|k| test(i, 2 * k) && test(i, 2 * k + 1)),
            2 => test(i, i),
            _ => (0..count - i).all(|k| test(i + k, k)),
        };
        result |= u32::from(set) << i;
    }
    let all = (1u32 << count) - 1;
    result = match imm >> 4 & 3 {
        1 => !result & all,
        3 => result ^ ((1 << lb) - 1),
        _ => result,
    };
    if mask {
        let bytes: [u8; 16] = match imm & 0x40 != 0 {
            true => std::array::from_fn(|byte| match result >> (byte / (16 / count)) & 1 {
                1 => 0xff,
                _ => 0,
            }),
            false => {
                let mut bytes = [0; 16];
                bytes[..2].copy_from_slice(&(result as u16).to_le_bytes());
                bytes
            }
        };
        set_register(state, 0, bytes);
    } else {
        let index = match (result, imm & 0x40 != 0) {
            (0, _) => count as u32,
            (_, false) => result.trailing_zeros(),
            (_, true) => 31 - result.leading_zeros(),
        };
        state.regs[1] = index.into();
    }
    let flags = [
        (result != 0, 1),
        (lb < count, 1 << 6),
        (la < count, 1 << 7),
        (result & 1 != 0, 1 << 11),
    ];
    flags
        .into_iter()
        .filter(|&(set, _)| set)
        .fold(0, |flags, (_, bit)| flags | bit)
}

/// Sets MXCSR.PE if a ROUND into the register at `register` changed a lane
/// of the source that scratch register 1 keeps; `details` has its first bit
/// for double precision and its second for one lane.
extern "C" fn round_inexact(state: *mut u8, register: u64, details: u64) -> u64 {
    // SAFETY: Generated code passes the vCPU's state and a field in it.
    let (state, result) = unsafe {
        let result = state.add(register as usize).cast::<[u64; 2]>().read();
        (&mut *state.cast::<State>(), result)
    };
    let source = state.fpu.xmm[17].0;
    let (double, scalar) = (details & 1 != 0, details & 2 != 0);
    let changed = |a: u64, b: u64| -> bool {
        match double {
            true => {
                f64::from_bits(a).is_finite() && a != b && f64::from_bits(a) != f64::from_bits(b)
            }
            false => (0..2).any(|lane| {
                let (a, b) = ((a >> (32 * lane)) as u32, (b >> (32 * lane)) as u32);
                let (x, y) = (f32::from_bits(a), f32::from_bits(b));
                (lane == 0 || !scalar) && x.is_finite() && x != y
            }),
        }
    };
    let inexact = changed(source[0], result[0]) || (!scalar && changed(source[1], result[1]));
    if inexact {
        crate::fpu::raised(state, thufur_translator::INEXACT);
    }
    0
}

impl Lower<'_> {
    /// `op` of the even lanes with the odd ones of the destination then
    /// the source.
    fn pairs(&mut self, instruction: &Instruction, op: Vector, bytes: usize) -> Option<()> {
        let dst = self.xmm(instruction, 0)?;
        let src = self.source(instruction, 1, false)?;
        let (even, odd) = (scratch(1), scratch(2));
        self.block
            .shuffle(even, dst, src, pick(bytes, |lane| Some(2 * lane)));
        self.block
            .shuffle(odd, dst, src, pick(bytes, |lane| Some(2 * lane + 1)));
        self.block.vector(op, dst, even, odd);
        Some(())
    }

    /// A lane of `ty` at an immediate index to a general register or
    /// memory.
    fn extract(&mut self, instruction: &Instruction, ty: Type) -> Option<()> {
        let src = self.xmm(instruction, 1)?;
        let lanes = 16 / u32::from(ty.bytes());
        let lane = u32::from(instruction.immediate8()) % lanes;
        let value = self.block.get(ty, src + lane * u32::from(ty.bytes()));
        match instruction.op0_kind() {
            OpKind::Memory => {
                let address = self.address(instruction)?;
                self.block.store(address, value);
            }
            _ => {
                let gpr = self.register(instruction.op0_register())?;
                let value = self.block.zext(gpr.ty, value);
                self.put(gpr, value);
            }
        }
        Some(())
    }

    /// A lane of `ty` at an immediate index from a general register or
    /// memory.
    fn insert(&mut self, instruction: &Instruction, ty: Type) -> Option<()> {
        let dst = self.xmm(instruction, 0)?;
        let value = match instruction.op1_kind() {
            OpKind::Memory => {
                let address = self.address(instruction)?;
                self.block.load(ty, address)
            }
            _ => {
                let gpr = self.register(instruction.op1_register())?;
                let value = self.get(gpr);
                self.block.trunc(ty, value)
            }
        };
        let lanes = 16 / u32::from(ty.bytes());
        let lane = u32::from(instruction.immediate8()) % lanes;
        self.block.set(dst + lane * u32::from(ty.bytes()), value);
        Some(())
    }

    /// PTEST: ZF where the operands share no bit, CF where the source has
    /// none the destination lacks.
    fn test(&mut self, instruction: &Instruction) -> Option<()> {
        let a = self.xmm(instruction, 0)?;
        let b = self.source(instruction, 1, false)?;
        let mut both = None;
        let mut missing = None;
        for half in [0, 8] {
            let (x, y) = (
                self.block.get(Type::I64, a + half),
                self.block.get(Type::I64, b + half),
            );
            let common = self.block.binary(Binary::And, x, y);
            let lacking = self.block.unary(Unary::Not, x);
            let lacking = self.block.binary(Binary::And, lacking, y);
            both = Some(self.or(both, common));
            missing = Some(self.or(missing, lacking));
        }
        let zero = self.block.constant(Type::I64, 0);
        let zf = self.block.compare(Condition::Eq, both?, zero);
        let cf = self.block.compare(Condition::Eq, missing?, zero);
        let zf = self.block.zext(Type::I64, zf);
        let six = self.block.constant(Type::I64, 6);
        let zf = self.block.binary(Binary::Shl, zf, six);
        let cf = self.block.zext(Type::I64, cf);
        let flags = self.block.binary(Binary::Or, zf, cf);
        self.set_raw(flags);
        Some(())
    }

    fn or(&mut self, value: Option<Value>, other: Value) -> Value {
        match value {
            Some(value) => self.block.binary(Binary::Or, value, other),
            None => other,
        }
    }

    /// A helper on the destination's and the source's registers, by index,
    /// with a source in memory aligned unless `unaligned`.
    fn helper(
        &mut self,
        instruction: &Instruction,
        helper: extern "C" fn(*mut u8, u64, u64) -> u64,
        extra: u64,
        unaligned: bool,
    ) -> Option<Value> {
        let index = |offset: u32| u64::from((offset - xmm_offset(0)) / 16);
        let dst = self.xmm(instruction, 0)?;
        let src = self.source(instruction, 1, unaligned)?;
        let operands = self
            .block
            .constant(Type::I64, index(dst) | index(src) << 8 | extra);
        let imm = self
            .block
            .constant(Type::I64, instruction.immediate8().into());
        Some(self.block.call(helper, operands, imm))
    }

    /// Lowers an SSE3, SSSE3, SSE4.1 or SSE4.2 instruction; `None` if the
    /// frontend lacks it.
    pub(crate) fn sse4(&mut self, instruction: &Instruction) -> Option<()> {
        let mnemonic = instruction.mnemonic();
        if let Some(&(_, op)) = LANES.iter().find(|&&(m, _)| m == mnemonic) {
            return self.lanes(instruction, op);
        }
        if let Some(&(_, op, bytes)) = PAIRS.iter().find(|&&(m, ..)| m == mnemonic) {
            return self.pairs(instruction, op, bytes);
        }
        let imm = instruction.immediate8();
        match mnemonic {
            Mnemonic::Addsubps | Mnemonic::Addsubpd => {
                let (precision, bytes) = match mnemonic {
                    Mnemonic::Addsubps => (Single, 4),
                    _ => (Double, 8),
                };
                let dst = self.xmm(instruction, 0)?;
                let src = self.source(instruction, 1, false)?;
                let (difference, sum) = (scratch(1), scratch(2));
                let (left, right) = (scratch(3), scratch(4));
                let op = |op| Vector::Float(op, precision, false);
                // Each operation sees only its lanes, so the others raise
                // nothing.
                let even = pick(bytes, |lane| (lane & 1 == 0).then_some(lane));
                let odd = pick(bytes, |lane| (lane & 1 != 0).then_some(lane));
                self.block.shuffle(left, dst, dst, even);
                self.block.shuffle(right, src, src, even);
                self.block.vector(op(Float::Sub), difference, left, right);
                self.block.shuffle(left, dst, dst, odd);
                self.block.shuffle(right, src, src, odd);
                self.block.vector(op(Float::Add), sum, left, right);
                let indices = pick(bytes, |lane| Some(lane + (lane & 1) * 16 / bytes));
                self.block.shuffle(dst, difference, sum, indices);
            }
            Mnemonic::Movsldup => self.shuffle(instruction, false, pick(4, |l| Some(l & !1)))?,
            Mnemonic::Movshdup => self.shuffle(instruction, false, pick(4, |l| Some(l | 1)))?,
            Mnemonic::Movddup => self.shuffle(instruction, false, pick(8, |_| Some(0)))?,
            Mnemonic::Lddqu => self.move128(instruction, true)?,
            Mnemonic::Movntdqa => self.move128(instruction, false)?,
            Mnemonic::Palignr => {
                let dst = self.xmm(instruction, 0)?;
                let src = self.source(instruction, 1, false)?;
                let shift = usize::from(imm);
                let indices = pick(1, |i| (i + shift < 32).then_some(i + shift));
                self.block.shuffle(dst, src, dst, indices);
            }
            Mnemonic::Pblendw => self.shuffle(instruction, true, blend(2, imm))?,
            Mnemonic::Blendps => self.shuffle(instruction, true, blend(4, imm & 0xf))?,
            Mnemonic::Blendpd => self.shuffle(instruction, true, blend(8, imm & 3))?,
            Mnemonic::Blendvps | Mnemonic::Blendvpd | Mnemonic::Pblendvb => {
                let lanes = match mnemonic {
                    Mnemonic::Blendvps => Lanes::S,
                    Mnemonic::Blendvpd => Lanes::D,
                    _ => Lanes::B,
                };
                let dst = self.xmm(instruction, 0)?;
                let src = self.source(instruction, 1, false)?;
                let (mask, taken) = (scratch(1), scratch(2));
                let xmm0 = xmm_offset(0);
                self.block.vector(Vector::Negative(lanes), mask, mask, xmm0);
                self.block.vector(Vector::And, taken, mask, src);
                self.block.vector(Vector::AndNot, mask, mask, dst);
                self.block.vector(Vector::Or, dst, mask, taken);
            }
            Mnemonic::Pextrb => self.extract(instruction, Type::I8)?,
            Mnemonic::Pextrw => self.extract(instruction, Type::I16)?,
            Mnemonic::Pextrd | Mnemonic::Extractps => self.extract(instruction, Type::I32)?,
            Mnemonic::Pextrq => self.extract(instruction, Type::I64)?,
            Mnemonic::Pinsrb => self.insert(instruction, Type::I8)?,
            Mnemonic::Pinsrw => self.insert(instruction, Type::I16)?,
            Mnemonic::Pinsrd => self.insert(instruction, Type::I32)?,
            Mnemonic::Pinsrq => self.insert(instruction, Type::I64)?,
            Mnemonic::Insertps => {
                let dst = self.xmm(instruction, 0)?;
                let src = self.source(instruction, 1, false)?;
                let from = match instruction.op1_kind() {
                    OpKind::Memory => 0,
                    _ => usize::from(imm >> 6),
                };
                let to = usize::from(imm >> 4 & 3);
                let indices = pick(4, |lane| match (imm >> lane & 1 != 0, lane == to) {
                    (true, _) => None,
                    (false, true) => Some(4 + from),
                    (false, false) => Some(lane),
                });
                self.block.shuffle(dst, dst, src, indices);
            }
            Mnemonic::Ptest => self.test(instruction)?,
            Mnemonic::Roundps | Mnemonic::Roundpd | Mnemonic::Roundss | Mnemonic::Roundsd => {
                let (precision, scalar) = match mnemonic {
                    Mnemonic::Roundps => (Single, false),
                    Mnemonic::Roundpd => (Double, false),
                    Mnemonic::Roundss => (Single, true),
                    _ => (Double, true),
                };
                let rounding = match imm & 7 {
                    0 => Some(Rounding::Nearest),
                    1 => Some(Rounding::Down),
                    2 => Some(Rounding::Up),
                    3 => Some(Rounding::Zero),
                    _ => None,
                };
                let op = Float::Round(rounding, imm & 8 == 0);
                let inexact = rounding.is_some() && imm & 8 == 0;
                let dst = self.xmm(instruction, 0)?;
                let src = self.source(instruction, 1, false)?;
                let kept = scratch(1);
                self.block.shuffle(kept, src, src, pick(1, Some));
                self.block
                    .vector(Vector::Float(op, precision, scalar), dst, dst, src);
                if inexact {
                    // A fixed mode's FRINT raises nothing.
                    let details = u64::from(precision == Double) | u64::from(scalar) << 1;
                    let details = self.block.constant(Type::I64, details);
                    let register = self.block.constant(Type::I64, u64::from(dst));
                    self.block.call(round_inexact, register, details);
                }
            }
            Mnemonic::Dpps => self.lanes(instruction, Vector::DotProduct(Single, imm))?,
            Mnemonic::Dppd => self.lanes(instruction, Vector::DotProduct(Double, imm))?,
            Mnemonic::Mpsadbw => {
                self.helper(instruction, sum_differences, 0, false)?;
            }
            Mnemonic::Phminposuw => {
                self.helper(instruction, minimum_position, 0, false)?;
            }
            Mnemonic::Pcmpestri
            | Mnemonic::Pcmpestrm
            | Mnemonic::Pcmpistri
            | Mnemonic::Pcmpistrm => {
                let explicit = matches!(mnemonic, Mnemonic::Pcmpestri | Mnemonic::Pcmpestrm);
                let mask = matches!(mnemonic, Mnemonic::Pcmpestrm | Mnemonic::Pcmpistrm);
                let wide = matches!(
                    instruction.code(),
                    Code::Pcmpestri64_xmm_xmmm128_imm8 | Code::Pcmpestrm64_xmm_xmmm128_imm8
                );
                let extra =
                    u64::from(explicit) << 16 | u64::from(wide) << 17 | u64::from(mask) << 18;
                // Unlike other SSE operands, theirs need no alignment.
                let flags = self.helper(instruction, compare_strings, extra, true)?;
                self.set_raw(flags);
            }
            _ => return None,
        }
        Some(())
    }
}
