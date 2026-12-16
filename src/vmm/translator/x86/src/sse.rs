//! The SSE and SSE2 instructions on XMM registers, which the state holds:
//! moves through 64-bit halves, and lane operations, shuffles and
//! conversions as the IR's vector operations on the registers in place;
//! [`sse4`](crate::sse4) has the later extensions and PEXTRW and PINSRW. A
//! memory operand loads into the scratch register first, a 16-byte one
//! raising #GP unless it is aligned or an unaligned move's. COMISS and
//! UCOMISS set ZF, PF and CF as raw flags.
use crate::{
    Lower,
    fpu::{SCRATCH, xmm_offset},
    mmx,
    system::{self, GENERAL_PROTECTION},
    width,
};
use iced_x86::{Instruction, Mnemonic, OpKind, Register};
use thufur_translator::ir::{
    Accumulate, Binary, Condition, Convert, Float, IntConversion, Lanes, Precision, Relation, Type,
    Unary, Value, Vector,
};

use Precision::{Double, Single};

/// The instructions that combine each lane of the destination with the
/// source's, or convert the source's into it.
pub(crate) const LANES: &[(Mnemonic, Vector)] = &[
    (Mnemonic::Andps, Vector::And),
    (Mnemonic::Andpd, Vector::And),
    (Mnemonic::Pand, Vector::And),
    (Mnemonic::Andnps, Vector::AndNot),
    (Mnemonic::Andnpd, Vector::AndNot),
    (Mnemonic::Pandn, Vector::AndNot),
    (Mnemonic::Orps, Vector::Or),
    (Mnemonic::Orpd, Vector::Or),
    (Mnemonic::Por, Vector::Or),
    (Mnemonic::Xorps, Vector::Xor),
    (Mnemonic::Xorpd, Vector::Xor),
    (Mnemonic::Pxor, Vector::Xor),
    (Mnemonic::Paddb, Vector::Add(Lanes::B)),
    (Mnemonic::Paddw, Vector::Add(Lanes::H)),
    (Mnemonic::Paddd, Vector::Add(Lanes::S)),
    (Mnemonic::Paddq, Vector::Add(Lanes::D)),
    (Mnemonic::Psubb, Vector::Sub(Lanes::B)),
    (Mnemonic::Psubw, Vector::Sub(Lanes::H)),
    (Mnemonic::Psubd, Vector::Sub(Lanes::S)),
    (Mnemonic::Psubq, Vector::Sub(Lanes::D)),
    (Mnemonic::Paddsb, Vector::AddSaturate(Lanes::B, true)),
    (Mnemonic::Paddsw, Vector::AddSaturate(Lanes::H, true)),
    (Mnemonic::Paddusb, Vector::AddSaturate(Lanes::B, false)),
    (Mnemonic::Paddusw, Vector::AddSaturate(Lanes::H, false)),
    (Mnemonic::Psubsb, Vector::SubSaturate(Lanes::B, true)),
    (Mnemonic::Psubsw, Vector::SubSaturate(Lanes::H, true)),
    (Mnemonic::Psubusb, Vector::SubSaturate(Lanes::B, false)),
    (Mnemonic::Psubusw, Vector::SubSaturate(Lanes::H, false)),
    (Mnemonic::Pmullw, Vector::Mul(Lanes::H, Accumulate::None)),
    (Mnemonic::Pmulhw, Vector::MulHigh(true)),
    (Mnemonic::Pmulhuw, Vector::MulHigh(false)),
    (Mnemonic::Pmuludq, Vector::MulWide(false)),
    (Mnemonic::Pmaddwd, Vector::MulPairs),
    (Mnemonic::Psadbw, Vector::SumDifferences),
    (Mnemonic::Pavgb, Vector::Average(Lanes::B)),
    (Mnemonic::Pavgw, Vector::Average(Lanes::H)),
    (Mnemonic::Pminub, Vector::Min(Lanes::B, false)),
    (Mnemonic::Pmaxub, Vector::Max(Lanes::B, false)),
    (Mnemonic::Pminsw, Vector::Min(Lanes::H, true)),
    (Mnemonic::Pmaxsw, Vector::Max(Lanes::H, true)),
    (Mnemonic::Pcmpeqb, Vector::Equal(Lanes::B)),
    (Mnemonic::Pcmpeqw, Vector::Equal(Lanes::H)),
    (Mnemonic::Pcmpeqd, Vector::Equal(Lanes::S)),
    (Mnemonic::Pcmpgtb, Vector::Greater(Lanes::B, true)),
    (Mnemonic::Pcmpgtw, Vector::Greater(Lanes::H, true)),
    (Mnemonic::Pcmpgtd, Vector::Greater(Lanes::S, true)),
    (Mnemonic::Packsswb, Vector::Pack(Lanes::H, false)),
    (Mnemonic::Packssdw, Vector::Pack(Lanes::S, false)),
    (Mnemonic::Packuswb, Vector::Pack(Lanes::H, true)),
    (Mnemonic::Cvtss2sd, Vector::Convert(Convert::Widen(true))),
    (Mnemonic::Cvtps2pd, Vector::Convert(Convert::Widen(false))),
    (Mnemonic::Cvtsd2ss, Vector::Convert(Convert::Narrow(true))),
    (Mnemonic::Cvtpd2ps, Vector::Convert(Convert::Narrow(false))),
    (
        Mnemonic::Cvtdq2ps,
        Vector::Convert(Convert::FromInt(Single)),
    ),
    (
        Mnemonic::Cvtdq2pd,
        Vector::Convert(Convert::FromInt(Double)),
    ),
    (
        Mnemonic::Cvtps2dq,
        Vector::Convert(Convert::ToInt(Single, false)),
    ),
    (
        Mnemonic::Cvttps2dq,
        Vector::Convert(Convert::ToInt(Single, true)),
    ),
    (
        Mnemonic::Cvtpd2dq,
        Vector::Convert(Convert::ToInt(Double, false)),
    ),
    (
        Mnemonic::Cvttpd2dq,
        Vector::Convert(Convert::ToInt(Double, true)),
    ),
];

/// The floating-point lane operations, in the packed single, packed
/// double, scalar single and scalar double forms.
const FLOATS: &[([Mnemonic; 4], Float)] = &[
    (
        [
            Mnemonic::Addps,
            Mnemonic::Addpd,
            Mnemonic::Addss,
            Mnemonic::Addsd,
        ],
        Float::Add,
    ),
    (
        [
            Mnemonic::Subps,
            Mnemonic::Subpd,
            Mnemonic::Subss,
            Mnemonic::Subsd,
        ],
        Float::Sub,
    ),
    (
        [
            Mnemonic::Mulps,
            Mnemonic::Mulpd,
            Mnemonic::Mulss,
            Mnemonic::Mulsd,
        ],
        Float::Mul,
    ),
    (
        [
            Mnemonic::Divps,
            Mnemonic::Divpd,
            Mnemonic::Divss,
            Mnemonic::Divsd,
        ],
        Float::Div,
    ),
    (
        [
            Mnemonic::Minps,
            Mnemonic::Minpd,
            Mnemonic::Minss,
            Mnemonic::Minsd,
        ],
        Float::Min,
    ),
    (
        [
            Mnemonic::Maxps,
            Mnemonic::Maxpd,
            Mnemonic::Maxss,
            Mnemonic::Maxsd,
        ],
        Float::Max,
    ),
    (
        [
            Mnemonic::Sqrtps,
            Mnemonic::Sqrtpd,
            Mnemonic::Sqrtss,
            Mnemonic::Sqrtsd,
        ],
        Float::Sqrt,
    ),
    (
        [
            Mnemonic::Rcpps,
            Mnemonic::INVALID,
            Mnemonic::Rcpss,
            Mnemonic::INVALID,
        ],
        Float::Reciprocal,
    ),
    (
        [
            Mnemonic::Rsqrtps,
            Mnemonic::INVALID,
            Mnemonic::Rsqrtss,
            Mnemonic::INVALID,
        ],
        Float::ReciprocalRoot,
    ),
    (
        [
            Mnemonic::Cmpps,
            Mnemonic::Cmppd,
            Mnemonic::Cmpss,
            Mnemonic::Cmpsd,
        ],
        Float::Compare(Relation::Equal),
    ),
];

/// CMPPS's predicates in their immediate's order.
const RELATIONS: [Relation; 8] = [
    Relation::Equal,
    Relation::Less,
    Relation::LessEqual,
    Relation::Unordered,
    Relation::NotEqual,
    Relation::NotLess,
    Relation::NotLessEqual,
    Relation::Ordered,
];

/// The forms' precision and whether they are scalar.
const FORMS: [(Precision, bool); 4] = [
    (Single, false),
    (Double, false),
    (Single, true),
    (Double, true),
];

fn xmm(register: Register) -> Option<usize> {
    let index = (register as usize).checked_sub(Register::XMM0 as usize)?;
    (register.is_xmm() && index < 16).then_some(index)
}

pub(crate) fn lane_operation(mnemonic: Mnemonic) -> Option<Vector> {
    LANES
        .iter()
        .find(|&&(lanes, _)| lanes == mnemonic)
        .map(|&(_, op)| op)
}

/// A PUNPCK's or UNPCK's indices: the low or high elements of `bytes` of
/// the first operand and the second in turn.
fn interleave(bytes: usize, high: bool) -> [u8; 16] {
    let start = if high { 8 } else { 0 };
    std::array::from_fn(|i| {
        let (element, which, byte) = (i / (2 * bytes), i / bytes % 2, i % bytes);
        (16 * which + start + element * bytes + byte) as u8
    })
}

/// The indices of four-byte (or `size`-byte) elements chosen from the
/// sources each element names.
fn elements(size: usize, chosen: [usize; 4]) -> [u8; 16] {
    std::array::from_fn(|i| (chosen[i / size.max(4)] * size + i % size) as u8)
}

impl Lower<'_> {
    pub(crate) fn xmm(&self, instruction: &Instruction, operand: u32) -> Option<u32> {
        (instruction.op_kind(operand) == OpKind::Register).then_some(())?;
        let register = instruction.op_register(operand);
        if register.is_mm() {
            return Some(mmx::slot(operand));
        }
        Some(xmm_offset(xmm(register)?))
    }

    /// Raises #GP(0) at the instruction unless `address` is 16-byte
    /// aligned.
    pub(crate) fn aligned(&mut self, address: Value) {
        self.block
            .aligned(address, 16, system::fault(GENERAL_PROTECTION, 0));
    }

    /// Loads `bytes` at `address` into the state at `offset`, all of them
    /// before any store.
    pub(crate) fn load_into(&mut self, address: Value, offset: u32, bytes: usize) -> Option<()> {
        let ty = width(bytes.min(8))?;
        let low = self.block.load(ty, address);
        if bytes == 16 {
            let eight = self.block.constant(Type::I64, 8);
            let next = self.block.binary(Binary::Add, address, eight);
            let high = self.block.load(Type::I64, next);
            self.block.set(offset + 8, high);
        }
        self.block.set(offset, low);
        Some(())
    }

    /// The field of XMM operand `operand`, or the scratch register holding
    /// the memory operand, aligned unless `unaligned`.
    pub(crate) fn source(
        &mut self,
        instruction: &Instruction,
        operand: u32,
        unaligned: bool,
    ) -> Option<u32> {
        if instruction.op_kind(operand) != OpKind::Memory {
            return self.xmm(instruction, operand);
        }
        let bytes = instruction.memory_size().size();
        let address = self.address(instruction)?;
        if bytes == 16 && !unaligned {
            self.aligned(address);
        }
        self.load_into(address, SCRATCH, bytes)?;
        Some(SCRATCH)
    }

    /// `op` of the destination with the source into the destination.
    pub(crate) fn lanes(&mut self, instruction: &Instruction, op: Vector) -> Option<()> {
        let dst = self.xmm(instruction, 0)?;
        let src = self.source(instruction, 1, false)?;
        self.block.vector(op, dst, dst, src);
        Some(())
    }

    pub(crate) fn shuffle(
        &mut self,
        instruction: &Instruction,
        both: bool,
        indices: [u8; 16],
    ) -> Option<()> {
        let dst = self.xmm(instruction, 0)?;
        let src = self.source(instruction, 1, false)?;
        let first = if both { dst } else { src };
        self.block.shuffle(dst, first, src, indices);
        Some(())
    }

    /// Copies 16 bytes between XMM registers and memory.
    pub(crate) fn move128(&mut self, instruction: &Instruction, unaligned: bool) -> Option<()> {
        if let Some(dst) = self.xmm(instruction, 0) {
            if let Some(src) = self.xmm(instruction, 1) {
                for half in [0, 8] {
                    let value = self.block.get(Type::I64, src + half);
                    self.block.set(dst + half, value);
                }
                return Some(());
            }
            let address = self.address(instruction)?;
            if !unaligned {
                self.aligned(address);
            }
            return self.load_into(address, dst, 16);
        }
        let src = self.xmm(instruction, 1)?;
        let address = self.address(instruction)?;
        if !unaligned {
            self.aligned(address);
        }
        let (low, high) = (
            self.block.get(Type::I64, src),
            self.block.get(Type::I64, src + 8),
        );
        let eight = self.block.constant(Type::I64, 8);
        let next = self.block.binary(Binary::Add, address, eight);
        self.block.store(address, low);
        self.block.store(next, high);
        Some(())
    }

    /// Writes `value`, zero-extended, to an XMM register's low 64 bits and
    /// clears the rest.
    pub(crate) fn zero_extended(&mut self, dst: u32, value: Value) {
        let value = self.block.zext(Type::I64, value);
        let zero = self.block.constant(Type::I64, 0);
        self.block.set(dst, value);
        self.block.set(dst + 8, zero);
    }

    /// MOVSS and MOVSD with XMM operands, MOVD and MOVQ: the low `ty` of
    /// the source.
    fn move_low(&mut self, instruction: &Instruction, ty: Type, merge: bool) -> Option<()> {
        if let Some(dst) = self.xmm(instruction, 0) {
            let value = match instruction.op1_kind() {
                OpKind::Register if self.xmm(instruction, 1).is_some() => {
                    let src = self.xmm(instruction, 1)?;
                    let value = self.block.get(ty, src);
                    if merge {
                        self.block.set(dst, value);
                        return Some(());
                    }
                    value
                }
                OpKind::Register => {
                    let gpr = self.register(instruction.op1_register())?;
                    self.get(gpr)
                }
                OpKind::Memory => {
                    let address = self.address(instruction)?;
                    self.block.load(ty, address)
                }
                _ => return None,
            };
            self.zero_extended(dst, value);
            return Some(());
        }
        let src = self.xmm(instruction, 1)?;
        let value = self.block.get(ty, src);
        if instruction.op0_kind() == OpKind::Register {
            self.register(instruction.op0_register())?;
        }
        self.set_operand(instruction, value)
    }

    /// A 64-bit half of an XMM register to or from memory, or another's.
    fn move_half(&mut self, instruction: &Instruction, to: u32, from: u32) -> Option<()> {
        match (instruction.op0_kind(), instruction.op1_kind()) {
            (OpKind::Register, OpKind::Register) => {
                let (dst, src) = (self.xmm(instruction, 0)?, self.xmm(instruction, 1)?);
                let value = self.block.get(Type::I64, src + from);
                self.block.set(dst + to, value);
            }
            (OpKind::Register, OpKind::Memory) => {
                let dst = self.xmm(instruction, 0)?;
                let address = self.address(instruction)?;
                let value = self.block.load(Type::I64, address);
                self.block.set(dst + to, value);
            }
            (OpKind::Memory, OpKind::Register) => {
                let src = self.xmm(instruction, 1)?;
                let address = self.address(instruction)?;
                let value = self.block.get(Type::I64, src + from);
                self.block.store(address, value);
            }
            _ => return None,
        }
        Some(())
    }

    /// MOVMSKPS, MOVMSKPD and PMOVMSKB: the sign bits of the lanes.
    fn mask(&mut self, instruction: &Instruction) -> Option<()> {
        let gpr = self.register(instruction.op0_register())?;
        let src = self.xmm(instruction, 1)?;
        let halves = [
            self.block.get(Type::I64, src),
            self.block.get(Type::I64, src + 8),
        ];
        let (signs, per_half): (&[u64], u64) = match instruction.mnemonic() {
            Mnemonic::Movmskpd => (&[63], 1),
            Mnemonic::Movmskps => (&[31, 63], 2),
            _ => (&[], 8),
        };
        let mut bits = self.block.constant(Type::I64, 0);
        for (half, value) in halves.into_iter().enumerate() {
            let gathered = if signs.is_empty() {
                // Each byte's top bit into the top byte, in order.
                let tops = self.block.constant(Type::I64, 0x8080_8080_8080_8080);
                let tops = self.block.binary(Binary::And, value, tops);
                let gather = self.block.constant(Type::I64, 0x0002_0408_1020_4081);
                let gathered = self.block.binary(Binary::Mul, tops, gather);
                let shift = self.block.constant(Type::I64, 56);
                self.block.binary(Binary::Shr, gathered, shift)
            } else {
                let mut gathered = self.block.constant(Type::I64, 0);
                for (lane, &sign) in signs.iter().enumerate() {
                    let shift = self.block.constant(Type::I64, sign);
                    let bit = self.block.binary(Binary::Shr, value, shift);
                    let one = self.block.constant(Type::I64, 1);
                    let bit = self.block.binary(Binary::And, bit, one);
                    let lane = self.block.constant(Type::I64, lane as u64);
                    let bit = self.block.binary(Binary::Shl, bit, lane);
                    gathered = self.block.binary(Binary::Or, gathered, bit);
                }
                gathered
            };
            let shift = self.block.constant(Type::I64, per_half * half as u64);
            let gathered = self.block.binary(Binary::Shl, gathered, shift);
            bits = self.block.binary(Binary::Or, bits, gathered);
        }
        self.put(gpr, bits);
        Some(())
    }

    /// PSLL, PSRL and PSRA by an immediate or by the source's low 64 bits,
    /// clearing or filling with signs from the lane's width on.
    fn lane_shift(
        &mut self,
        instruction: &Instruction,
        lanes: Lanes,
        right: bool,
        signed: bool,
    ) -> Option<()> {
        let dst = self.xmm(instruction, 0)?;
        let bits = match lanes {
            Lanes::B => 8,
            Lanes::H => 16,
            Lanes::S => 32,
            Lanes::D => 64,
        };
        if instruction.op1_kind() == OpKind::Immediate8 {
            let count = instruction.immediate8();
            let op = match (right, signed) {
                _ if count == 0 => return Some(()),
                (_, true) => Vector::ShiftRight(lanes, count.min(bits - 1), true),
                _ if count >= bits => Vector::Xor,
                (false, _) => Vector::ShiftLeft(lanes, count),
                (true, false) => Vector::ShiftRight(lanes, count, false),
            };
            self.block.vector(op, dst, dst, dst);
            return Some(());
        }
        let count = match instruction.op1_kind() {
            OpKind::Memory => {
                let address = self.address(instruction)?;
                if instruction.memory_size().size() == 16 {
                    self.aligned(address);
                }
                self.block.load(Type::I64, address)
            }
            _ => {
                let src = self.xmm(instruction, 1)?;
                self.block.get(Type::I64, src)
            }
        };
        let limit = self.block.constant(Type::I64, 64);
        let over = self.block.compare(Condition::Ugt, count, limit);
        let mut count = self.block.select(over, limit, count);
        if right {
            count = self.block.unary(Unary::Neg, count);
        }
        self.block.set(SCRATCH, count);
        self.block
            .vector(Vector::Shift(lanes, signed), dst, dst, SCRATCH);
        Some(())
    }

    /// COMISS, COMISD, UCOMISS and UCOMISD.
    fn compare_flags(&mut self, instruction: &Instruction, precision: Precision) -> Option<()> {
        let signaling = matches!(instruction.mnemonic(), Mnemonic::Comiss | Mnemonic::Comisd);
        let a = self.xmm(instruction, 0)?;
        let b = self.source(instruction, 1, false)?;
        let code = self.block.float_compare(a, b, precision, signaling);
        let code = self.block.zext(Type::I64, code);
        let constant = |lower: &mut Self, value| lower.block.constant(Type::I64, value);
        let one = constant(self, 1);
        let carry = self.block.binary(Binary::And, code, one);
        let two = constant(self, 2);
        let zero = self.block.binary(Binary::And, code, two);
        let five = constant(self, 5);
        let zero = self.block.binary(Binary::Shl, zero, five);
        let three = constant(self, 3);
        let unordered = self.block.compare(Condition::Eq, code, three);
        let parity = self.block.zext(Type::I64, unordered);
        let shift = constant(self, 2);
        let parity = self.block.binary(Binary::Shl, parity, shift);
        let flags = self.block.binary(Binary::Or, carry, zero);
        let flags = self.block.binary(Binary::Or, flags, parity);
        self.set_raw(flags);
        Some(())
    }

    pub(crate) fn sse(&mut self, instruction: &Instruction) -> Option<()> {
        let mnemonic = instruction.mnemonic();
        if let Some(&(_, op)) = LANES.iter().find(|&&(m, _)| m == mnemonic) {
            return self.lanes(instruction, op);
        }
        for &(forms, op) in FLOATS {
            if let Some(form) = forms.iter().position(|&m| m == mnemonic) {
                let (precision, scalar) = FORMS[form];
                let op = match op {
                    Float::Compare(_) => {
                        Float::Compare(RELATIONS[usize::from(instruction.immediate8() & 7)])
                    }
                    op => op,
                };
                return self.lanes(instruction, Vector::Float(op, precision, scalar));
            }
        }
        match mnemonic {
            Mnemonic::Movaps
            | Mnemonic::Movapd
            | Mnemonic::Movdqa
            | Mnemonic::Movntps
            | Mnemonic::Movntpd
            | Mnemonic::Movntdq => self.move128(instruction, false)?,
            Mnemonic::Movups | Mnemonic::Movupd | Mnemonic::Movdqu => {
                self.move128(instruction, true)?;
            }
            Mnemonic::Movss | Mnemonic::Movsd => {
                let ty = match mnemonic {
                    Mnemonic::Movss => Type::I32,
                    _ => Type::I64,
                };
                self.move_low(instruction, ty, true)?;
            }
            Mnemonic::Movd => self.move_low(instruction, Type::I32, false)?,
            Mnemonic::Movq => self.move_low(instruction, Type::I64, false)?,
            Mnemonic::Movlps | Mnemonic::Movlpd => self.move_half(instruction, 0, 0)?,
            Mnemonic::Movhps | Mnemonic::Movhpd => self.move_half(instruction, 8, 8)?,
            Mnemonic::Movhlps => self.move_half(instruction, 0, 8)?,
            Mnemonic::Movlhps => self.move_half(instruction, 8, 0)?,
            Mnemonic::Movmskps | Mnemonic::Movmskpd | Mnemonic::Pmovmskb => {
                self.mask(instruction)?;
            }
            Mnemonic::Psllw => self.lane_shift(instruction, Lanes::H, false, false)?,
            Mnemonic::Pslld => self.lane_shift(instruction, Lanes::S, false, false)?,
            Mnemonic::Psllq => self.lane_shift(instruction, Lanes::D, false, false)?,
            Mnemonic::Psrlw => self.lane_shift(instruction, Lanes::H, true, false)?,
            Mnemonic::Psrld => self.lane_shift(instruction, Lanes::S, true, false)?,
            Mnemonic::Psrlq => self.lane_shift(instruction, Lanes::D, true, false)?,
            Mnemonic::Psraw => self.lane_shift(instruction, Lanes::H, true, true)?,
            Mnemonic::Psrad => self.lane_shift(instruction, Lanes::S, true, true)?,
            Mnemonic::Pslldq | Mnemonic::Psrldq => {
                let dst = self.xmm(instruction, 0)?;
                let count = usize::from(instruction.immediate8()).min(16);
                let left = mnemonic == Mnemonic::Pslldq;
                let indices = std::array::from_fn(|i| match left {
                    true if i >= count => (i - count) as u8,
                    false if i + count < 16 => (i + count) as u8,
                    _ => 0xff,
                });
                self.block.shuffle(dst, dst, dst, indices);
            }
            Mnemonic::Punpcklbw
            | Mnemonic::Punpcklwd
            | Mnemonic::Punpckldq
            | Mnemonic::Punpcklqdq
            | Mnemonic::Punpckhbw
            | Mnemonic::Punpckhwd
            | Mnemonic::Punpckhdq
            | Mnemonic::Punpckhqdq
            | Mnemonic::Unpcklps
            | Mnemonic::Unpckhps
            | Mnemonic::Unpcklpd
            | Mnemonic::Unpckhpd => {
                let (bytes, high) = match mnemonic {
                    Mnemonic::Punpcklbw => (1, false),
                    Mnemonic::Punpcklwd => (2, false),
                    Mnemonic::Punpckldq | Mnemonic::Unpcklps => (4, false),
                    Mnemonic::Punpcklqdq | Mnemonic::Unpcklpd => (8, false),
                    Mnemonic::Punpckhbw => (1, true),
                    Mnemonic::Punpckhwd => (2, true),
                    Mnemonic::Punpckhdq | Mnemonic::Unpckhps => (4, true),
                    _ => (8, true),
                };
                self.shuffle(instruction, true, interleave(bytes, high))?;
            }
            Mnemonic::Pshufd | Mnemonic::Shufps => {
                let imm = usize::from(instruction.immediate8());
                let chosen = std::array::from_fn(|i| imm >> (2 * i) & 3);
                let mut indices = elements(4, chosen);
                if mnemonic == Mnemonic::Shufps {
                    indices[8..].iter_mut().for_each(|index| *index += 16);
                }
                self.shuffle(instruction, mnemonic == Mnemonic::Shufps, indices)?;
            }
            Mnemonic::Shufpd => {
                let imm = usize::from(instruction.immediate8());
                let chosen = [imm & 1, 2 + (imm >> 1 & 1), 0, 0];
                self.shuffle(instruction, true, elements(8, chosen))?;
            }
            Mnemonic::Pshuflw | Mnemonic::Pshufhw => {
                let imm = usize::from(instruction.immediate8());
                let high = mnemonic == Mnemonic::Pshufhw;
                let word = |i: usize| match (i / 4 == 1) == high {
                    true => 4 * usize::from(high) + (imm >> (2 * (i % 4)) & 3),
                    false => i,
                };
                let indices = std::array::from_fn(|i| (2 * word(i / 2) + i % 2) as u8);
                self.shuffle(instruction, false, indices)?;
            }
            Mnemonic::Maskmovdqu => self.mask_move(instruction)?,
            Mnemonic::Comiss | Mnemonic::Ucomiss => self.compare_flags(instruction, Single)?,
            Mnemonic::Comisd | Mnemonic::Ucomisd => self.compare_flags(instruction, Double)?,
            Mnemonic::Cvtsi2ss | Mnemonic::Cvtsi2sd => {
                let dst = self.xmm(instruction, 0)?;
                let ty = match instruction.op1_kind() {
                    OpKind::Register => width(instruction.op1_register().size())?,
                    _ => width(instruction.memory_size().size())?,
                };
                let value = self.operand(instruction, 1, ty)?;
                let precision = match mnemonic {
                    Mnemonic::Cvtsi2ss => Single,
                    _ => Double,
                };
                self.block.int_to_float(dst, precision, value);
            }
            Mnemonic::Cvtss2si | Mnemonic::Cvttss2si | Mnemonic::Cvtsd2si | Mnemonic::Cvttsd2si => {
                let gpr = self.register(instruction.op0_register())?;
                let src = self.source(instruction, 1, false)?;
                let precision = match mnemonic {
                    Mnemonic::Cvtss2si | Mnemonic::Cvttss2si => Single,
                    _ => Double,
                };
                let conversion = match mnemonic {
                    Mnemonic::Cvttss2si | Mnemonic::Cvttsd2si => IntConversion::Truncate,
                    _ => IntConversion::Round,
                };
                let value = self.block.float_to_int(gpr.ty, src, precision, conversion);
                self.put(gpr, value);
            }
            _ => return None,
        }
        Some(())
    }
}
