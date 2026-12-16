mod crypto;
mod estimate;
mod float;
mod precision;

use super::*;
use thufur_translator::ir::{
    Accumulate, ByteProduct, Indices, Lanes, Narrowing, Reduction, Saturating, Saturation, Vector,
    VectorSize, Widening,
};

const LANES: [Lanes; 4] = [Lanes::B, Lanes::H, Lanes::S, Lanes::D];
const ZERO: u32 = offset_of!(State, zero) as u32;
pub(super) const SCRATCH: u32 = offset_of!(State, scratch) as u32;

pub(super) fn vreg(index: u32) -> u32 {
    offset_of!(State, v) as u32 + 16 * index
}

pub(super) fn consecutive(first: u32) -> [u32; 4] {
    std::array::from_fn(|n| vreg((first + n as u32) & 31))
}

impl Insn {
    fn vector_size(self) -> VectorSize {
        if self.bit(28) {
            VectorSize::Scalar
        } else if self.bit(30) {
            VectorSize::Full
        } else {
            VectorSize::Half
        }
    }
}

impl Lower<'_> {
    pub(super) fn clear_high(&mut self, at: u32) {
        let zero = self.block.constant(Type::I64, 0);
        self.block.set(at + 8, zero);
    }

    fn halves(&mut self, dst: u32, value: Value, wide: bool) {
        self.block.set(dst, value);
        if wide {
            self.block.set(dst + 8, value);
        } else {
            self.clear_high(dst);
        }
    }

    pub(super) fn replicate(&mut self, dst: u32, lane: Value, wide: bool) {
        let bits = 8 * self.block.ty(lane).bytes();
        let lane = self.block.zext(Type::I64, lane);
        let repeat = u64::MAX / (u64::MAX >> (64 - bits));
        let value = self.imm(Binary::Mul, lane, repeat);
        self.halves(dst, value, wide);
    }

    fn narrow(&mut self, i: Insn, lanes: Lanes, count: u8) {
        let saturating = if count == 0 { i.bit(14) } else { i.bit(12) };
        let op = match (saturating, i.bit(29)) {
            (false, false) => Narrowing::Shift(count),
            (false, true) => Narrowing::Saturate(Saturation::SignedToUnsigned, count),
            (true, false) => Narrowing::Saturate(Saturation::Signed, count),
            (true, true) => Narrowing::Saturate(Saturation::Unsigned, count),
        };
        let src = vreg(i.rn());
        let narrow = Vector::Narrow {
            op,
            lanes,
            size: i.vector_size(),
            round: count != 0 && i.bit(11),
        };
        self.block.vector(narrow, vreg(i.rd()), src, src);
    }

    fn copy(&mut self, i: Insn) -> Option<()> {
        let (dst, a) = (vreg(i.rd()), vreg(i.rn()));
        let wide = i.bit(30);
        let scale = i.rm().trailing_zeros();
        if scale > 3 {
            return None;
        }
        let ty = memory::size(scale);
        let offset = (i.rm() >> (scale + 1)) << scale;
        match i.field(11, 4) {
            _ if i.bit(29) => {
                let source = i.field(11, 4) & (16 - (1 << scale));
                let lane = self.block.get(ty, a + source);
                self.block.set(dst + offset, lane);
            }
            _ if i.bit(28) => {
                let lane = self.block.get(ty, a + offset);
                let value = self.block.zext(Type::I64, lane);
                self.halves(dst, value, false);
            }
            0 | 1 => {
                if scale == 3 && !wide {
                    return None;
                }
                let lane = if i.bit(11) {
                    self.read(ty, i.rn())
                } else {
                    self.block.get(ty, a + offset)
                };
                self.replicate(dst, lane, wide);
            }
            3 if wide => {
                let lane = self.read(ty, i.rn());
                self.block.set(dst + offset, lane);
            }
            5 | 7 => {
                let sign = !i.bit(12);
                if (sign && scale >= 2 + u32::from(wide)) || (!sign && wide != (scale == 3)) {
                    return None;
                }
                let value = self.block.get(ty, a + offset);
                let value = if sign {
                    self.block
                        .sext(if wide { Type::I64 } else { Type::I32 }, value)
                } else {
                    value
                };
                self.write(i.rd(), value);
            }
            _ => return None,
        }
        Some(())
    }

    fn pair_inputs(&mut self, i: Insn, scale: u32) -> [u32; 2] {
        let stride = 1 << scale;
        let half = if i.bit(30) { 8 } else { 4 };
        // Keep scratch[0] for a floating-point result that may contain NaNs.
        let inputs = [SCRATCH + 16, SCRATCH + 32];
        for (out, odd) in inputs.into_iter().zip([0, stride]) {
            let bytes = std::array::from_fn(|n| {
                let at = n % half;
                (16 * (n / half) + 2 * at - at % stride + odd) as u8
            });
            self.block.shuffle(out, vreg(i.rn()), vreg(i.rm()), bytes);
        }
        inputs
    }

    fn indexed(&mut self, i: Insn, scale: u32) -> u32 {
        let (reg, index) = match scale {
            1 => (i.rm() & 15, i.field(11, 1) << 2 | i.field(20, 2)),
            2 => (i.rm(), i.field(11, 1) << 1 | i.field(21, 1)),
            _ => (i.rm(), i.field(11, 1)),
        };
        let bytes = 1 << scale;
        let mask = std::array::from_fn(|n| (index * bytes + n as u32 % bytes) as u8);
        self.block
            .table(SCRATCH + 16, &[vreg(reg)], Indices::Constant(mask));
        SCRATCH + 16
    }

    pub(super) fn simd(&mut self, i: Insn) -> Option<()> {
        if matches!(i.0 >> 24, 0x5e | 0xce) && self.crypto(i) {
            return Some(());
        }
        if i.0 & 0xfffe_fc00 == 0x9eae_0000 {
            if i.bit(16) {
                let value = self.read(Type::I64, i.rn());
                self.block.set(vreg(i.rd()) + 8, value);
            } else {
                let value = self.block.get(Type::I64, vreg(i.rn()) + 8);
                self.write(i.rd(), value);
            }
            return Some(());
        }
        let extrema = i.0 & 0xffa0_cc00 == 0x1e20_4800
            || (matches!(i.0 & 0x9f20_fc00, 0x0e20_c400 | 0x0e20_f400)
                && (i.bit(30) || !i.bit(22)))
            || (matches!(i.0 & 0xef3f_fc00, 0x6e30_c800 | 0x6e30_f800)
                && (i.bit(28) || !i.bit(22)));
        if extrema
            || matches!(i.0 & 0xffbf_fc00, 0x1e26_4000 | 0x5ea1_f800)
            || i.0 & 0x9fff_fc00 == 0x0ea1_c800
            || (i.bit(30) || !(i.bit(28) || i.bit(22)))
                && (i.0 & 0xbfbf_fc00 == 0x2e21_8800
                    || i.0 & 0x8fbf_fc00 == 0x0ea1_d800
                    || i.0 & 0xaf20_fc00 == 0x0e20_fc00)
        {
            estimate::lower(self.block, i, extrema);
            return Some(());
        }
        if precision::lower(self.block, i) {
            return Some(());
        }
        if i.0 & 0x7fa0_0000 == 0x1e20_0000
            || (i.0 & 0x7fbe_0000 == 0x1e02_0000 && (i.bit(31) || i.bit(15)))
            || i.0 & 0xff80_0000 == 0x1f00_0000
        {
            return self.scalar(i);
        }
        let dst = vreg(i.rd());
        let (a, b) = (vreg(i.rn()), vreg(i.rm()));
        let wide = i.bit(30);
        let scale = i.field(22, 2);
        let lanes = LANES[scale as usize];
        let size = i.vector_size();
        let valid_size = wide || !(i.bit(28) || scale == 3);
        // Unsaturated scalar integer comparisons and shifts only have a D form.
        let integer = if i.bit(28) {
            wide && scale == 3
        } else {
            wide || scale != 3
        };
        match i.0 & 0xbf20_fc00 {
            _ if i.0 & 0xffff_cc00 == 0x4e28_4800 => {
                let inverse = i.bit(12);
                if i.bit(13) {
                    self.block
                        .vector(Vector::AesMixColumns { inverse }, dst, a, a);
                } else {
                    self.block.vector(Vector::AesRound { inverse }, dst, dst, a);
                }
            }
            0x0e20_e000 if scale == 3 => {
                self.block
                    .vector(Vector::Polynomial64 { high: wide }, dst, a, b);
                return Some(());
            }
            0x1e20_8400 | 0x3e20_8400 | 0x1e20_b800
                if wide && scale == 3 && (!i.bit(13) || i.rm() == 17) =>
            {
                let rhs = if i.bit(13) { a + 8 } else { b };
                let lhs = self.block.get(Type::I64, a);
                let rhs = self.block.get(Type::I64, rhs);
                let op = if i.bit(29) { Binary::Sub } else { Binary::Add };
                let result = self.block.binary(op, lhs, rhs);
                self.halves(dst, result, false);
                return Some(());
            }
            op if op & !0x7000 == 0x0e00_0000 && scale == 0 => {
                let rows = consecutive(i.rn());
                self.block.table(
                    dst,
                    &rows[..=i.field(13, 2) as usize],
                    Indices::Field {
                        offset: b,
                        keep: i.bit(12),
                    },
                );
            }
            0x2e20_4800 if i.rm() == 0 && scale < 3 => {
                self.block.vector(Vector::LeadingZeros(lanes), dst, a, a);
            }
            0x0e20_4800 if i.rm() == 0 && scale < 3 => {
                self.block.vector(Vector::Negative(lanes), SCRATCH, a, a);
                self.block.vector(Vector::Xor, dst, a, SCRATCH);
                self.block
                    .vector(Vector::LeadingZeros(lanes), dst, dst, dst);
                self.block.vector(Vector::Equal(lanes), SCRATCH, ZERO, ZERO);
                self.block.vector(Vector::Add(lanes), dst, dst, SCRATCH);
            }
            0x0e20_3800 | 0x2e20_3800 if i.rm() == 16 && scale < 2 + u32::from(wide) => {
                self.block.vector(
                    Vector::Reduce(Reduction::WidenSum(!i.bit(29)), lanes, wide),
                    dst,
                    a,
                    a,
                );
                return Some(());
            }
            0x0e20_5800 if i.rm() == 0 && scale == 0 => {
                self.block.vector(Vector::CountBits, dst, a, a);
            }
            0x0e20_b800 | 0x0e20_a800 | 0x2e20_a800
                if i.rm() >= 16 && scale < 2 + u32::from(wide) =>
            {
                let op = match (i.bit(12), i.rm()) {
                    (true, 17) => Reduction::Sum,
                    (false, 16) => Reduction::Max(!i.bit(29)),
                    (false, 17) => Reduction::Min(!i.bit(29)),
                    _ => return None,
                };
                self.block
                    .vector(Vector::Reduce(op, lanes, wide), dst, a, a);
                return Some(());
            }
            0x0e20_b800 | 0x2e20_b800 | 0x0e20_a800 | 0x1e20_b800 | 0x3e20_b800 | 0x1e20_a800
                if i.rm() == 0 && integer =>
            {
                if i.bit(29) {
                    self.block.vector(Vector::Sub(lanes), dst, ZERO, a);
                } else {
                    let op = if i.bit(12) {
                        Vector::Abs(lanes)
                    } else {
                        Vector::Negative(lanes)
                    };
                    self.block.vector(op, dst, a, a);
                }
            }
            op if scale == 0
                && (matches!(
                    op,
                    0x0e00_0c00 | 0x0e00_0400 | 0x0e00_1c00 | 0x0e00_2c00 | 0x0e00_3c00
                ) || (wide && (op == 0x1e00_0400 || op & !0x7800 == 0x2e00_0400))) =>
            {
                return self.copy(i);
            }
            0x0e20_bc00 | 0x0e20_a400 | 0x2e20_a400 | 0x0e20_ac00 | 0x2e20_ac00 => {
                let op = match i.field(11, 5) {
                    23 if wide || scale != 3 => Vector::Add(lanes),
                    20 if scale != 3 => Vector::Max(lanes, !i.bit(29)),
                    21 if scale != 3 => Vector::Min(lanes, !i.bit(29)),
                    _ => return None,
                };
                let [left, right] = self.pair_inputs(i, scale);
                self.block.vector(op, dst, left, right);
            }
            0x0e00_1800 | 0x0e00_5800 | 0x0e00_2800 | 0x0e00_6800 | 0x0e00_3800 | 0x0e00_7800
                if wide || scale != 3 =>
            {
                let bytes = if wide { 16 } else { 8 };
                let stride = 1 << scale;
                let part = usize::from(i.bit(14));
                let indices = std::array::from_fn(|n| {
                    let lane = n / stride;
                    let count = bytes / stride;
                    let (source, pos) = match i.field(12, 2) {
                        1 => (lane / (count / 2), (lane * 2 % count) + part), // UZP
                        2 => (lane & 1, (lane & !1) + part),                  // TRN
                        _ => (lane & 1, lane / 2 + part * count / 2),         // ZIP
                    };
                    (source * 16 + pos * stride + n % stride) as u8
                });
                self.block.shuffle(dst, a, b, indices);
            }
            _ if i.0 & 0xbfe0_8400 == 0x2e00_0000 => {
                let bytes = if wide { 16 } else { 8 };
                let start = i.field(11, 4) as usize;
                if start >= bytes {
                    return None;
                }
                let indices = std::array::from_fn(|n| {
                    let index = start + n;
                    if n >= bytes {
                        32
                    } else if index < bytes {
                        index as u8
                    } else {
                        (index + 16 - bytes) as u8
                    }
                });
                self.block.shuffle(dst, a, b, indices);
                return Some(());
            }
            0x0e20_0800 | 0x2e20_0800 | 0x0e20_1800 if i.rm() == 0 => {
                let group = if i.bit(12) {
                    2
                } else if i.bit(29) {
                    4
                } else {
                    8
                };
                if (1 << scale) >= group {
                    return None;
                }
                let indices = std::array::from_fn(|n| n as u8 ^ (group - (1 << scale)));
                self.block.shuffle(dst, a, a, indices);
            }
            0x0e20_8c00 | 0x1e20_8c00 if integer => {
                self.block.vector(Vector::Test(lanes), dst, a, b)
            }
            0x0e20_8800 | 0x2e20_8800 | 0x0e20_9800 | 0x2e20_9800 | 0x1e20_8800 | 0x3e20_8800
            | 0x1e20_9800 | 0x3e20_9800
                if i.rm() == 0 && integer =>
            {
                match (i.bit(29), i.bit(12)) {
                    (false, true) => self.block.vector(Vector::Equal(lanes), dst, a, ZERO),
                    (true, false) => self.block.vector(Vector::Negative(lanes), dst, a, a),
                    _ => self
                        .block
                        .vector(Vector::Greater(lanes, true), dst, a, ZERO),
                }
                if i.bit(29) {
                    self.block.vector(Vector::Equal(lanes), dst, dst, ZERO);
                }
            }
            0x0e20_f800 | 0x2e20_f800 if i.rm() == 0 && i.bit(23) && (wide || scale != 3) => {
                self.sign(i, a, i.bit(29));
            }
            _ if i.0 & 0xafa0_fc00 == 0x2ea0_d400 && (wide || !(i.bit(22) || i.bit(28))) => {
                self.absolute_difference(i);
                return Some(());
            }
            0x2e20_5800 if i.rm() == 0 && scale == 0 => {
                self.block.vector(Vector::Equal(Lanes::B), SCRATCH, a, a);
                self.block.vector(Vector::Xor, dst, a, SCRATCH);
            }
            0x2e20_5800 if i.rm() == 0 && scale == 1 => {
                self.block.vector(Vector::ReverseBits, dst, a, a);
            }
            _ if i.0 & 0x8f20_e400 == 0x0e20_4400 && (integer || (i.bit(11) && valid_size)) => {
                let op = Vector::ShiftEach {
                    lanes,
                    size,
                    signed: !i.bit(29),
                    round: i.bit(12),
                    saturate: i.bit(11),
                };
                self.block.vector(op, dst, a, b);
                return Some(());
            }
            _ if i.0 & 0x8f3f_fc00 == 0x0e20_3800 && valid_size => {
                let op = Saturating::MixedAdd { signed: !i.bit(29) };
                self.block
                    .vector(Vector::Saturating { op, lanes, size }, dst, dst, a);
                return Some(());
            }
            _ if i.0 & 0x8f3f_fc00 == 0x0e20_7800 && valid_size => {
                let op = if i.bit(29) {
                    Saturating::Sub { signed: true }
                } else {
                    Saturating::Abs
                };
                self.block
                    .vector(Vector::Saturating { op, lanes, size }, dst, ZERO, a);
                return Some(());
            }
            _ if i.0 & 0x8f20_dc00 == 0x0e20_0c00 && valid_size => {
                let signed = !i.bit(29);
                let op = if i.bit(13) {
                    Saturating::Sub { signed }
                } else {
                    Saturating::Add { signed }
                };
                self.block
                    .vector(Vector::Saturating { op, lanes, size }, dst, a, b);
                return Some(());
            }
            _ if valid_size
                && matches!(scale, 1 | 2)
                && (i.0 & 0xaf20_9c00 == 0x0e20_9000 || i.0 & 0xaf00_3400 == 0x0f00_3000)
                && i.field(if i.bit(24) { 14 } else { 13 }, 2) != 3 =>
            {
                let indexed = i.bit(24);
                let accumulate = match i.field(if indexed { 14 } else { 13 }, 2) {
                    0 => Accumulate::Add,
                    1 => Accumulate::Sub,
                    _ => Accumulate::None,
                };
                let scalar = i.bit(28);
                let op = Widening::DoubleMul { accumulate, scalar };
                let b = if indexed { self.indexed(i, scale) } else { b };
                self.block.vector(
                    Vector::Widen {
                        op,
                        lanes,
                        signed: true,
                        high: wide && !scalar,
                    },
                    dst,
                    a,
                    b,
                );
                return Some(());
            }
            _ if valid_size
                && matches!(scale, 1 | 2)
                && (i.0 & 0xaf20_f400 == 0x2e00_8400 || i.0 & 0xaf00_d400 == 0x2f00_d000) =>
            {
                let indexed = i.bit(24);
                let subtract = i.bit(if indexed { 13 } else { 11 });
                let b = if indexed { self.indexed(i, scale) } else { b };
                self.block.vector(
                    Vector::RoundMulAcc {
                        lanes,
                        size,
                        subtract,
                    },
                    dst,
                    a,
                    b,
                );
                return Some(());
            }
            _ if valid_size
                && matches!(scale, 1 | 2)
                && (i.0 & 0x8f20_fc00 == 0x0e20_b400 || i.0 & 0xaf00_e400 == 0x0f00_c000) =>
            {
                let indexed = i.bit(24);
                let op = Saturating::DoubleMulHigh {
                    round: i.bit(if indexed { 12 } else { 29 }),
                };
                let b = if indexed { self.indexed(i, scale) } else { b };
                self.block
                    .vector(Vector::Saturating { op, lanes, size }, dst, a, b);
                return Some(());
            }
            0x2e20_9c00 if scale == 0 => self.block.vector(Vector::Polynomial, dst, a, b),
            _ if i.0 & 0x9fe0_fc00 == 0x0e80_9400 || i.0 & 0x9fc0_f400 == 0x0f80_e000 => {
                let b = if i.bit(24) { self.indexed(i, 2) } else { b };
                let kind = if i.bit(29) {
                    ByteProduct::Unsigned
                } else {
                    ByteProduct::Signed
                };
                self.block.vector(Vector::DotBytes(kind), dst, a, b);
            }
            _ if i.0 & 0xbfe0_fc00 == 0x0e80_9c00 || i.0 & 0xbf40_f400 == 0x0f00_f000 => {
                let b = if i.bit(24) { self.indexed(i, 2) } else { b };
                // SUDOT selects the unsigned operand by element.
                let (a, b) = if i.bit(23) { (a, b) } else { (b, a) };
                self.block
                    .vector(Vector::DotBytes(ByteProduct::UnsignedSigned), dst, a, b);
            }
            0x0e00_a400 | 0x2e00_a400 | 0x0e00_ac00
                if wide && scale == 2 && !(i.bit(29) && i.bit(11)) =>
            {
                let kind = if i.bit(11) {
                    ByteProduct::UnsignedSigned
                } else if i.bit(29) {
                    ByteProduct::Unsigned
                } else {
                    ByteProduct::Signed
                };
                self.block.vector(Vector::MatrixBytes(kind), dst, a, b);
            }
            0x0e20_9400 | 0x2e20_9400 | 0x0e20_9c00 if scale < 3 => {
                let accumulate = if i.bit(11) {
                    Accumulate::None
                } else if i.bit(29) {
                    Accumulate::Sub
                } else {
                    Accumulate::Add
                };
                self.block.vector(Vector::Mul(lanes, accumulate), dst, a, b);
            }
            _ if i.0 & 0xaf80_3400 == 0x0f80_1000 || i.0 & 0xaf80_f400 == 0x2f80_9000 => {
                return self.indexed_float(i);
            }
            _ if matches!(scale, 1 | 2) && i.0 & 0x9f00_0400 == 0x0f00_0000 => {
                let op = match (i.field(12, 4), i.bit(29)) {
                    (0, true) => Vector::Mul(lanes, Accumulate::Add),
                    (4, true) => Vector::Mul(lanes, Accumulate::Sub),
                    (8, false) => Vector::Mul(lanes, Accumulate::None),
                    (2 | 6 | 10, unsigned) => {
                        let accumulate = match i.field(14, 2) {
                            0 => Accumulate::Add,
                            1 => Accumulate::Sub,
                            _ => Accumulate::None,
                        };
                        Vector::Widen {
                            op: Widening::Mul(accumulate),
                            lanes,
                            signed: !unsigned,
                            high: wide,
                        }
                    }
                    _ => return None,
                };
                let element = self.indexed(i, scale);
                self.block.vector(op, dst, a, element);
                if !matches!(op, Vector::Mul(..)) {
                    return Some(());
                }
            }
            0x0e20_4000 | 0x2e20_4000 | 0x0e20_6000 | 0x2e20_6000 if scale < 3 => {
                let op = if i.bit(13) {
                    Narrowing::Sub
                } else {
                    Narrowing::Add
                };
                self.block.vector(
                    Vector::Narrow {
                        op,
                        lanes,
                        size,
                        round: i.bit(29),
                    },
                    dst,
                    a,
                    b,
                );
                return Some(());
            }
            op if scale < 3 && op & 0x9f20_0c00 == 0x0e20_0000 => {
                let op = match i.field(12, 4) {
                    0 => Widening::Add,
                    1 => Widening::AddWide,
                    2 => Widening::Sub,
                    3 => Widening::SubWide,
                    5 => Widening::AccumulateDiff,
                    7 => Widening::AbsDiff,
                    8 => Widening::Mul(Accumulate::Add),
                    10 => Widening::Mul(Accumulate::Sub),
                    12 => Widening::Mul(Accumulate::None),
                    14 if !i.bit(29) && scale == 0 => Widening::Polynomial,
                    _ => return None,
                };
                let operation = Vector::Widen {
                    op,
                    lanes,
                    signed: !i.bit(29),
                    high: wide,
                };
                self.block.vector(operation, dst, a, b);
                return Some(());
            }
            0x0e20_7400 | 0x2e20_7400 | 0x0e20_7c00 | 0x2e20_7c00 if scale < 3 => {
                let signed = !i.bit(29);
                self.block.vector(Vector::Max(lanes, signed), SCRATCH, a, b);
                self.block
                    .vector(Vector::Min(lanes, signed), SCRATCH + 16, a, b);
                let diff = if i.bit(11) { SCRATCH } else { dst };
                self.block
                    .vector(Vector::Sub(lanes), diff, SCRATCH, SCRATCH + 16);
                if i.bit(11) {
                    self.block.vector(Vector::Add(lanes), dst, dst, diff);
                }
            }
            0x0e20_0400 | 0x2e20_0400 | 0x0e20_1400 | 0x2e20_1400 | 0x0e20_2400 | 0x2e20_2400
                if scale < 3 =>
            {
                let round = i.bit(12);
                if round && i.bit(29) && scale < 2 {
                    self.block.vector(Vector::Average(lanes), dst, a, b);
                } else {
                    // Split the carry out of the sum before halving it.
                    let (bits, combine) = if i.bit(13) {
                        (Vector::AndNot, Vector::Sub(lanes))
                    } else if round {
                        (Vector::Or, Vector::Sub(lanes))
                    } else {
                        (Vector::And, Vector::Add(lanes))
                    };
                    self.block.vector(Vector::Xor, SCRATCH, a, b);
                    self.block.vector(
                        Vector::ShiftRight(lanes, 1, !i.bit(29)),
                        SCRATCH,
                        SCRATCH,
                        SCRATCH,
                    );
                    self.block.vector(bits, dst, a, b);
                    if i.bit(13) {
                        self.block.vector(combine, dst, SCRATCH, dst);
                    } else {
                        self.block.vector(combine, dst, dst, SCRATCH);
                    }
                }
            }
            0x0e20_1c00 if scale == 3 => {
                self.block.vector(Vector::Equal(Lanes::B), SCRATCH, b, b);
                self.block.vector(Vector::Xor, SCRATCH, b, SCRATCH);
                self.block.vector(Vector::Or, dst, a, SCRATCH);
            }
            0x0e20_3400 | 0x2e20_3400 | 0x0e20_3c00 | 0x2e20_3c00 | 0x1e20_3400 | 0x3e20_3400
            | 0x1e20_3c00 | 0x3e20_3c00
                if integer =>
            {
                let gt = Vector::Greater(lanes, !i.bit(29));
                if !i.bit(11) {
                    self.block.vector(gt, dst, a, b);
                } else if scale != 3 {
                    self.block
                        .vector(Vector::Max(lanes, !i.bit(29)), SCRATCH, a, b);
                    self.block.vector(Vector::Equal(lanes), dst, a, SCRATCH);
                } else {
                    self.block.vector(gt, SCRATCH, b, a);
                    self.block.vector(Vector::Equal(lanes), dst, SCRATCH, ZERO);
                }
            }
            0x2e20_1c00 if scale != 0 => {
                // BSL, BIT and BIF differ in which operand supplies the mask.
                let (mask, yes, no) = match scale {
                    1 => (dst, a, b),
                    2 => (b, a, dst),
                    _ => (b, dst, a),
                };
                self.block.vector(Vector::And, SCRATCH, mask, yes);
                self.block.vector(Vector::AndNot, dst, mask, no);
                self.block.vector(Vector::Or, dst, SCRATCH, dst);
            }
            0x0e20_1c00 | 0x2e20_1c00 | 0x0e20_8400 | 0x2e20_8400 | 0x2e20_8c00 | 0x0e20_6400
            | 0x2e20_6400 | 0x0e20_6c00 | 0x2e20_6c00 | 0x3e20_8c00 => {
                let op = match i.field(11, 5) {
                    3 => match i.field(22, 2) | (i.field(29, 1) << 2) {
                        0 => Vector::And,
                        1 => Vector::AndNot,
                        2 => Vector::Or,
                        4 => Vector::Xor,
                        _ => return None,
                    },
                    _ if !integer => return None,
                    12 | 13 if scale == 3 => return None,
                    12 => Vector::Max(lanes, !i.bit(29)),
                    13 => Vector::Min(lanes, !i.bit(29)),
                    16 if i.bit(29) => Vector::Sub(lanes),
                    16 => Vector::Add(lanes),
                    _ => Vector::Equal(lanes),
                };
                if matches!(op, Vector::AndNot) {
                    self.block.vector(op, dst, b, a);
                } else {
                    self.block.vector(op, dst, a, b);
                }
            }
            _ if i.0 & 0x9ff8_0c00 == 0x0f00_0400 => {
                let byte = u64::from((i.field(16, 3) << 5) | i.field(5, 5));
                let mode = i.field(12, 4);
                let op = i.bit(29);
                let mut value = match mode {
                    0..=7 => (byte * 0x0000_0001_0000_0001) << ((mode & 6) * 4),
                    8..=11 => (byte * 0x0001_0001_0001_0001) << ((mode & 2) * 4),
                    12 => ((byte << 8) | 0xff) * 0x0000_0001_0000_0001,
                    13 => ((byte << 16) | 0xffff) * 0x0000_0001_0000_0001,
                    14 if !op => byte * 0x0101_0101_0101_0101,
                    14 => (0..8).fold(0, |v, n| v | ((0xff * ((byte >> n) & 1)) << (8 * n))),
                    15 if !op => float::immediate(byte, false) * 0x0000_0001_0000_0001,
                    15 if wide => float::immediate(byte, true),
                    _ => return None,
                };
                if mode < 14 && op {
                    value = !value;
                }
                if mode < 12 && mode & 1 != 0 {
                    for at in [dst, dst + 8].into_iter().take(1 + usize::from(wide)) {
                        let old = self.block.get(Type::I64, at);
                        let new = self.imm(if op { Binary::And } else { Binary::Or }, old, value);
                        self.block.set(at, new);
                    }
                } else {
                    let value = self.block.constant(Type::I64, value);
                    self.halves(dst, value, wide);
                    return Some(());
                }
            }
            0x2e20_3800 if i.rm() == 1 && scale < 3 => {
                // SHLL places each source element in the top half of a zero lane.
                let size = 1 << scale;
                let start = if wide { 8 } else { 0 };
                let mask = std::array::from_fn(|n| {
                    if n & size == 0 {
                        0xff
                    } else {
                        (start + n / (size * 2) * size + n % size) as u8
                    }
                });
                self.block.table(dst, &[a], Indices::Constant(mask));
                return Some(());
            }
            _ if i.0 & 0x8f80_fc00 == 0x0f00_e400
                && i.field(21, 2) != 0
                && (wide || !(i.bit(22) || i.bit(28))) =>
            {
                let fraction = (if i.bit(22) { 128 } else { 64 }) - i.field(16, 7);
                self.int_float_vector(i, fraction);
            }
            _ if i.0 & 0x8f80_0400 == 0x0f00_0400 => {
                let imm = i.field(16, 7);
                if imm < 8 {
                    return None;
                }
                let scale = imm.ilog2() - 3;
                let bits = 8 << scale;
                let lanes = LANES[scale as usize];
                let count = (bits * 2 - imm) as u8;
                match i.field(11, 5) {
                    12 | 14 if (i.bit(29) || i.bit(12)) && (wide || !(i.bit(28) || scale == 3)) => {
                        let mut src = a;
                        if !i.bit(12) {
                            // SQSHLU also clamps negative inputs when the shift is zero.
                            let op = Saturating::MixedAdd { signed: false };
                            self.block
                                .vector(Vector::Saturating { op, lanes, size }, dst, ZERO, a);
                            src = dst;
                        }
                        let shift = self
                            .block
                            .constant(Type::I64, u64::from(imm - bits) * 0x0101_0101_0101_0101);
                        self.halves(SCRATCH, shift, true);
                        let op = Vector::ShiftEach {
                            lanes,
                            size,
                            signed: !i.bit(29),
                            round: false,
                            saturate: true,
                        };
                        self.block.vector(op, dst, src, SCRATCH);
                        return Some(());
                    }
                    16..=19 if scale < 3 && (!i.bit(28) || (wide && (i.bit(29) || i.bit(12)))) => {
                        self.narrow(i, lanes, count);
                        return Some(());
                    }
                    _ if i.bit(28) && (!wide || scale != 3) => return None,
                    20 if scale < 3 => {
                        let wider = LANES[scale as usize + 1];
                        let op = Vector::Extend(lanes, wider, !i.bit(29));
                        if wide {
                            let hi = self.block.get(Type::I64, a + 8);
                            self.block.set(SCRATCH, hi);
                        }
                        let src = if wide { SCRATCH } else { a };
                        self.block.vector(op, dst, src, src);
                        if imm != bits {
                            self.block.vector(
                                Vector::ShiftLeft(wider, (imm - bits) as u8),
                                dst,
                                dst,
                                dst,
                            );
                        }
                        return Some(());
                    }
                    _ if scale == 3 && !wide => return None,
                    0 | 2 | 4 | 6 => {
                        let op = if i.bit(13) {
                            Vector::RoundRight(lanes, count, !i.bit(29))
                        } else {
                            Vector::ShiftRight(lanes, count, !i.bit(29))
                        };
                        if i.bit(12) {
                            self.block.vector(op, SCRATCH, a, a);
                            self.block.vector(Vector::Add(lanes), dst, dst, SCRATCH);
                        } else {
                            self.block.vector(op, dst, a, a);
                        }
                    }
                    8 if i.bit(29) => {
                        self.block
                            .vector(Vector::ShiftInsert(lanes, -(count as i8)), dst, dst, a)
                    }
                    10 if i.bit(29) => self.block.vector(
                        Vector::ShiftInsert(lanes, (imm - bits) as i8),
                        dst,
                        dst,
                        a,
                    ),
                    10 => {
                        self.block
                            .vector(Vector::ShiftLeft(lanes, (imm - bits) as u8), dst, a, a)
                    }
                    _ => return None,
                }
            }
            0x0e20_2800 | 0x2e20_2800 | 0x0e20_6800 | 0x2e20_6800 if i.rm() == 0 && scale < 3 => {
                let op = Vector::PairSum {
                    lanes,
                    signed: !i.bit(29),
                    accumulate: i.bit(14),
                };
                self.block.vector(op, dst, a, a);
            }
            _ if i.rm() == 1
                && scale < 3
                && matches!(i.0 & 0x8f20_fc00, 0x0e20_2800 | 0x0e20_4800)
                && (!i.bit(28) || (wide && (i.bit(29) || i.bit(14)))) =>
            {
                self.narrow(i, lanes, 0);
                return Some(());
            }
            _ if i.0 & 0x8fbf_fc00 == 0x0e21_d800 && (wide || !(i.bit(22) || i.bit(28))) => {
                self.int_float_vector(i, 0);
            }
            _ if i.0 & 0xbfff_ec00 == 0x0e61_6800 => {
                self.precision_change(i);
                return Some(());
            }
            _ => return self.packed(i),
        }
        if !wide || i.bit(28) {
            self.clear_high(dst);
        }
        Some(())
    }
}
