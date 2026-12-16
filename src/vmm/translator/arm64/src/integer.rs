use super::*;
use thufur_translator::ir::{Condition, Unary};

extern "C" fn crc32<const BYTES: usize>(_: *mut u8, crc: u64, data: u64) -> u64 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 1;
        while i < 256 {
            let mut v = i as u32;
            let mut n = 8;
            while n > 0 {
                v = (v >> 1) ^ (0xedb8_8320 & (v & 1).wrapping_neg());
                n -= 1;
            }
            table[i] = v;
            i += 1;
        }
        table
    };
    let mut crc = crc as u32;
    for byte in &data.to_le_bytes()[..BYTES] {
        crc = (crc >> 8) ^ TABLE[usize::from(crc as u8 ^ byte)];
    }
    u64::from(crc)
}

fn mask(bits: u32) -> u64 {
    u64::MAX >> (64 - bits)
}

fn width(ty: Type) -> u32 {
    u32::from(ty.bytes()) * 8
}

/// A rotated run of ones repeated to the register width. N and the
/// leading ones of imms encode the power-of-two element size.
fn bitmask(i: Insn) -> Option<u64> {
    let s = i.field(10, 6);
    let size = ((i.field(22, 1) << 6) | (!s & 63)).checked_ilog2()?;
    let bits = 1 << size;
    let ones = (s & (bits - 1)) + 1;
    if ones == bits || bits > width(i.ty()) {
        return None;
    }
    let pattern = (u64::MAX / mask(bits)) * mask(ones);
    Some(pattern.rotate_right(i.field(16, 6)) & mask(width(i.ty())))
}

impl Lower<'_> {
    pub(super) fn immediate(&mut self, i: Insn, pc: u64) -> Option<()> {
        let ty = i.ty();
        let op = i.field(29, 2);
        let value = match i.field(23, 3) {
            0 | 1 => {
                let delta = (i.signed(5, 19) << 2) | u64::from(op);
                let address = if i.bit(31) {
                    (pc & !0xfff).wrapping_add(delta << 12)
                } else {
                    pc.wrapping_add(delta)
                };
                self.block.constant(Type::I64, address)
            }
            2 => {
                let a = self.block.get(ty, reg(i.rn()));
                let b = u64::from(i.field(10, 12)) << (12 * i.field(22, 1));
                let b = self.block.constant(ty, b);
                self.add_sub(i, a, b, true, false);
                return Some(());
            }
            4 => {
                let bits = bitmask(i)?;
                let a = self.read(ty, i.rn());
                let b = self.block.constant(ty, bits);
                self.logical(i, a, b, true);
                return Some(());
            }
            5 => {
                let shift = i.field(21, 2) * 16;
                if shift >= width(ty) {
                    return None;
                }
                let bits = u64::from(i.field(5, 16)) << shift;
                match op {
                    0 => self.block.constant(ty, !bits & mask(width(ty))),
                    2 => self.block.constant(ty, bits),
                    3 => {
                        let old = self.read(ty, i.rd());
                        let rest = self.imm(Binary::And, old, !(0xffff << shift) & mask(width(ty)));
                        self.imm(Binary::Or, rest, bits)
                    }
                    _ => return None,
                }
            }
            6 | 7 if i.bit(22) == i.bit(31) => {
                let s = i.field(10, 6);
                let r = i.field(16, 6);
                let bits = width(ty);
                if s >= bits {
                    return None;
                }
                if i.bit(23) {
                    if op != 0 || i.bit(21) {
                        return None;
                    }
                    let lo = self.read(ty, i.rm());
                    if s == 0 {
                        lo
                    } else if i.rm() == i.rn() {
                        self.shift(Binary::Ror, lo, s)
                    } else {
                        let hi = self.read(ty, i.rn());
                        let hi = self.shift(Binary::Shl, hi, bits - s);
                        let lo = self.shift(Binary::Shr, lo, s);
                        self.block.binary(Binary::Or, hi, lo)
                    }
                } else {
                    if r >= bits || op == 3 {
                        return None;
                    }
                    let src = self.read(ty, i.rn());
                    let (from, to) = if r <= s { (r, 0) } else { (0, bits - r) };
                    let field = mask(s + 1 - from) << to;
                    let part = if op == 0 {
                        let left = bits - 1 - s;
                        let value = self.shift(Binary::Shl, src, left);
                        self.shift(Binary::Sar, value, left + from)
                    } else {
                        let value = self.shift(Binary::Shr, src, from);
                        if s + 1 == bits || to == bits - 1 - s {
                            value
                        } else {
                            self.imm(Binary::And, value, field >> to)
                        }
                    };
                    let part = self.shift(Binary::Shl, part, to);
                    if op == 1 {
                        let old = self.read(ty, i.rd());
                        let rest = self.imm(Binary::And, old, !field & mask(bits));
                        self.block.binary(Binary::Or, rest, part)
                    } else {
                        part
                    }
                }
            }
            _ => return None,
        };
        self.write(i.rd(), value);
        Some(())
    }

    fn nz(&mut self, result: Value) -> [Value; 2] {
        let zero = self.block.constant(self.block.ty(result), 0);
        [Condition::Slt, Condition::Eq].map(|cc| self.block.compare(cc, result, zero))
    }

    fn logical(&mut self, i: Insn, a: Value, b: Value, sp: bool) {
        let op = i.field(29, 2);
        let kind = [Binary::And, Binary::Or, Binary::Xor, Binary::And][op as usize];
        let result = if i.rn() == 31 && matches!(op, 1 | 2) {
            b
        } else {
            self.block.binary(kind, a, b)
        };
        if op == 3 {
            let [n, z] = self.nz(result);
            let zero = self.block.constant(Type::I8, 0);
            self.set_flags([n, z, zero, n]);
        }
        if sp && op != 3 {
            self.write_sp(i.rd(), result);
        } else {
            self.write(i.rd(), result);
        }
    }

    fn arithmetic(&mut self, i: Insn, a: Value, b: Value, carry: bool) -> Value {
        let sub = i.bit(30);
        let op = if sub { Binary::Sub } else { Binary::Add };
        let mut result = self.block.binary(op, a, b);
        if carry {
            let c = self.flags()[2];
            let extra = if sub { self.imm(Binary::Xor, c, 1) } else { c };
            let extra = self.block.zext(i.ty(), extra);
            result = self.block.binary(op, result, extra);
        }
        result
    }

    fn arithmetic_flags(
        &mut self,
        i: Insn,
        a: Value,
        b: Value,
        result: Value,
        carry: bool,
    ) -> [Value; 4] {
        let [n, z] = self.nz(result);
        let sub = i.bit(30);
        // The unbounded signed sum is negative iff a <= !b. With
        // carry-in, equality in either comparison takes the incoming bit.
        let bound = if sub {
            b
        } else {
            self.block.unary(Unary::Not, b)
        };
        let (c, lt) = if carry {
            let old = self.flags()[2];
            let equal = self.block.compare(Condition::Eq, result, a);
            let less = self.block.compare(Condition::Ult, result, a);
            let c = self.block.select(equal, old, less);
            let equal = self.block.compare(Condition::Eq, a, bound);
            let less = self.block.compare(Condition::Slt, a, bound);
            let borrow = self.imm(Binary::Xor, old, 1);
            (c, self.block.select(equal, borrow, less))
        } else if sub {
            (
                self.block.compare(Condition::Uge, a, b),
                self.block.compare(Condition::Slt, a, b),
            )
        } else {
            (
                self.block.compare(Condition::Ult, result, a),
                self.block.compare(Condition::Sle, a, bound),
            )
        };
        [n, z, c, lt]
    }

    fn add_sub(&mut self, i: Insn, a: Value, b: Value, sp: bool, carry: bool) {
        let result = self.arithmetic(i, a, b, carry);
        if i.bit(29) {
            let flags = self.arithmetic_flags(i, a, b, result, carry);
            self.set_flags(flags);
        }
        if sp && !i.bit(29) {
            self.write_sp(i.rd(), result);
        } else {
            self.write(i.rd(), result);
        }
    }

    pub(super) fn extended(&mut self, i: Insn, ty: Type, shift: u32) -> Value {
        let from = super::memory::size(i.field(13, 2));
        let from = if from.bytes() > ty.bytes() { ty } else { from };
        let src = self.read(from, i.rm());
        let value = if i.bit(15) {
            self.block.sext(ty, src)
        } else {
            self.block.zext(ty, src)
        };
        self.shift(Binary::Shl, value, shift)
    }

    fn rev16(&mut self, value: Value) -> Value {
        let bits = 8;
        let mask = mask(width(self.block.ty(value))) / ((1 << bits) + 1);
        let lo = self.imm(Binary::And, value, mask);
        let hi = self.shift(Binary::Shr, value, bits);
        let hi = self.imm(Binary::And, hi, mask);
        let lo = self.shift(Binary::Shl, lo, bits);
        self.block.binary(Binary::Or, lo, hi)
    }

    pub(super) fn register(&mut self, i: Insn) -> Option<()> {
        let ty = i.ty();
        let shift = i.field(10, 6);
        match i.field(24, 5) {
            10 | 11 => {
                let add = i.bit(24);
                let kind = i.field(22, 2);
                if add && i.bit(21) {
                    if kind != 0 || i.field(10, 3) > 4 {
                        return None;
                    }
                    let a = self.block.get(ty, reg(i.rn()));
                    let b = self.extended(i, ty, i.field(10, 3));
                    self.add_sub(i, a, b, true, false);
                } else {
                    if shift >= width(ty) || (add && kind == 3) {
                        return None;
                    }
                    let op = [Binary::Shl, Binary::Shr, Binary::Sar, Binary::Ror][kind as usize];
                    let b = self.read(ty, i.rm());
                    let b = self.shift(op, b, shift);
                    let a = self.read(ty, i.rn());
                    if add {
                        self.add_sub(i, a, b, false, false);
                    } else {
                        let b = if i.bit(21) {
                            self.block.unary(Unary::Not, b)
                        } else {
                            b
                        };
                        self.logical(i, a, b, false);
                    }
                }
            }
            26 => {
                let a = self.read(ty, i.rn());
                match i.0 & 0x7fe0_0000 {
                    _ if i.0 & 0xffe0_7c10 == 0xba00_0400 => {
                        let rotated = self.shift(Binary::Ror, a, i.field(15, 6));
                        self.write_nzcv(rotated, 3, i.field(0, 4));
                    }
                    _ if i.0 & 0xffff_bc1f == 0x3a00_080d => {
                        let ty = if i.bit(14) { Type::I16 } else { Type::I8 };
                        let low = self.block.trunc(ty, a);
                        let zero = self.block.constant(ty, 0);
                        let n = self.block.compare(Condition::Slt, low, zero);
                        let z = self.block.compare(Condition::Eq, low, zero);
                        let c = self.flags()[2];
                        // V is the sign bit xor the next bit, so LT is the next bit.
                        let next = self.shift(Binary::Shr, a, width(ty));
                        let bit = self.imm(Binary::And, next, 1);
                        let lt = self.block.trunc(Type::I8, bit);
                        self.set_flags([n, z, c, lt]);
                    }
                    0x1a00_0000 | 0x3a00_0000 | 0x5a00_0000 | 0x7a00_0000 if shift == 0 => {
                        let b = self.read(ty, i.rm());
                        self.add_sub(i, a, b, false, true);
                    }
                    0x3a40_0000 | 0x7a40_0000 if !i.bit(10) && !i.bit(4) => {
                        let test = self.condition(i.field(12, 4));
                        let b = if i.bit(11) {
                            self.block.constant(ty, i.rm().into())
                        } else {
                            self.read(ty, i.rm())
                        };
                        let result = self.arithmetic(i, a, b, false);
                        let flags = self.arithmetic_flags(i, a, b, result, false);
                        self.conditional_flags(i, test, flags);
                    }
                    0x1a80_0000 | 0x5a80_0000 if !i.bit(11) => {
                        let test = self.condition(i.field(12, 4));
                        let b = self.read(ty, i.rm());
                        let b = match (i.bit(30), i.bit(10)) {
                            (false, false) => b,
                            (false, true) => self.imm(Binary::Add, b, 1),
                            (true, false) => self.block.unary(Unary::Not, b),
                            (true, true) => self.block.unary(Unary::Neg, b),
                        };
                        let result = self.block.select(test, a, b);
                        self.write(i.rd(), result);
                    }
                    0x1ac0_0000 => {
                        let b = self.read(ty, i.rm());
                        let result = match shift {
                            2 | 3 => self.divide(ty, a, b, i.bit(10)),
                            8..=11 => {
                                let op = [Binary::Shl, Binary::Shr, Binary::Sar, Binary::Ror]
                                    [shift as usize - 8];
                                let b = self.imm(Binary::And, b, u64::from(width(ty) - 1));
                                self.block.binary(op, a, b)
                            }
                            16..=23 if i.bit(31) == (shift & 3 == 3) => {
                                let scale = shift & 3;
                                if i.bit(12) {
                                    let crc = self.block.trunc(Type::I32, a);
                                    let data = self.block.trunc(memory::size(scale), b);
                                    self.block.crc32c(crc, data)
                                } else {
                                    let helper = [crc32::<1>, crc32::<2>, crc32::<4>, crc32::<8>]
                                        [scale as usize];
                                    self.block.call(helper, a, b)
                                }
                            }
                            _ => return None,
                        };
                        self.write(i.rd(), result);
                    }
                    0x5ac0_0000 if i.rm() == 0 => {
                        let result = match shift {
                            0 => self.block.unary(Unary::ReverseBits, a),
                            1 => self.rev16(a),
                            2 if ty == Type::I32 => self.block.unary(Unary::Swap, a),
                            2 | 3 if ty == Type::I64 => {
                                let swap = self.block.unary(Unary::Swap, a);
                                if shift == 2 {
                                    self.shift(Binary::Ror, swap, 32)
                                } else {
                                    swap
                                }
                            }
                            4 => self.block.unary(Unary::LeadingZeros, a),
                            5 => {
                                let sign = self.shift(Binary::Sar, a, width(ty) - 1);
                                let same = self.block.binary(Binary::Xor, a, sign);
                                let count = self.block.unary(Unary::LeadingZeros, same);
                                self.imm(Binary::Sub, count, 1)
                            }
                            _ => return None,
                        };
                        self.write(i.rd(), result);
                    }
                    _ => return None,
                }
            }
            27 if i.field(29, 2) == 0 => {
                let kind = i.field(21, 3);
                let ra = i.field(10, 5);
                let long = matches!(kind, 1 | 5);
                if kind != 0 && ty != Type::I64 {
                    return None;
                }
                let mut operand = |index| {
                    if !long {
                        return self.read(ty, index);
                    }
                    let x = self.read(Type::I32, index);
                    if i.bit(23) {
                        self.block.zext(ty, x)
                    } else {
                        self.block.sext(ty, x)
                    }
                };
                let a = operand(i.rn());
                let b = operand(i.rm());
                let result = match kind {
                    0 | 1 | 5 => {
                        let product = self.block.binary(Binary::Mul, a, b);
                        if ra == 31 && !i.bit(15) {
                            product
                        } else {
                            let acc = self.read(ty, ra);
                            self.block.binary(
                                if i.bit(15) { Binary::Sub } else { Binary::Add },
                                acc,
                                product,
                            )
                        }
                    }
                    2 | 6 if ra == 31 && !i.bit(15) => {
                        let op = if i.bit(23) {
                            Binary::MulHighUnsigned
                        } else {
                            Binary::MulHighSigned
                        };
                        self.block.binary(op, a, b)
                    }
                    _ => return None,
                };
                self.write(i.rd(), result);
            }
            _ => return None,
        }
        Some(())
    }

    fn divide(&mut self, ty: Type, a: Value, b: Value, signed: bool) -> Value {
        // Keep both exceptional inputs away from the host's trapping divide.
        let zero = self.block.constant(ty, 0);
        let one = self.block.constant(ty, 1);
        let by_zero = self.block.compare(Condition::Eq, b, zero);
        let mut divisor = self.block.select(by_zero, one, b);
        let op = if signed {
            let min = self.block.constant(ty, 1 << (width(ty) - 1));
            let minus_one = self.block.constant(ty, mask(width(ty)));
            let min = self.block.compare(Condition::Eq, a, min);
            let neg = self.block.compare(Condition::Eq, b, minus_one);
            let overflow = self.block.binary(Binary::And, min, neg);
            divisor = self.block.select(overflow, one, divisor);
            Binary::DivSigned
        } else {
            Binary::DivUnsigned
        };
        let result = self.block.binary(op, a, divisor);
        self.block.select(by_zero, zero, result)
    }
}
