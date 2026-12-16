use super::*;
use thufur_translator::ir::{Arithmetic, Condition, Convert, FloatForm, IntConversion, Precision};

pub(super) fn immediate(imm: u64, double: bool) -> u64 {
    let (exponent, fraction) = if double { (11, 52) } else { (8, 23) };
    let top = if imm & 64 == 0 {
        1 << (exponent - 1)
    } else {
        (1 << (exponent - 1)) - 4
    };
    ((imm >> 7) << (exponent + fraction)) | (top << fraction) | ((imm & 63) << (fraction - 4))
}

impl Insn {
    fn fp_pair(self) -> bool {
        self.0 & 0xbfa0_fc00 == 0x2e20_d400 || self.0 & 0xffbf_fc00 == 0x7e30_d800
    }
}

impl Lower<'_> {
    fn track_inputs(&mut self, ty: Type, lanes: u32, inputs: &[u32]) {
        if self.mode & system::TRACK_FLUSH == 0 {
            return;
        }
        let (mask, min) = if ty == Type::I64 {
            (u64::MAX >> 1, 1 << 52)
        } else {
            (0x7fff_ffff, 1 << 23)
        };
        let limit = self.block.constant(ty, min - 1);
        let mut found = self.block.constant(Type::I8, 0);
        for &input in inputs {
            for lane in 0..lanes {
                let bits = self.block.get(ty, input + lane * u32::from(ty.bytes()));
                let magnitude = self.imm(Binary::And, bits, mask);
                let index = self.imm(Binary::Sub, magnitude, 1);
                let tiny = self.block.compare(Condition::Ult, index, limit);
                found = self.block.binary(Binary::Or, found, tiny);
            }
        }
        self.fp_flag(found, thufur_translator::DENORMAL);
    }

    fn fp_flag(&mut self, condition: Value, flag: u32) {
        let set = self.block.zext(Type::I32, condition);
        let flag = self.shift(Binary::Shl, set, flag.trailing_zeros());
        let fpsr = offset_of!(State, fpsr) as u32;
        let old = self.block.get(Type::I32, fpsr);
        let new = self.block.binary(Binary::Or, old, flag);
        self.block.set(fpsr, new);
    }

    // FPCR tests tininess before rounding. Without FZ only the interval
    // between the largest subnormal and the least normal can round up
    // without setting underflow. With FZ convert a signed zero instead to
    // keep the flush from setting inexact.
    fn narrow_input(&mut self, src: u32, scratch: u32) -> u32 {
        let flush = self.mode & system::FLUSH != 0;
        let min = f64::from(f32::MIN_POSITIVE).to_bits();
        let start = if flush {
            f64::MIN_POSITIVE.to_bits()
        } else {
            f64::from(f32::MIN_POSITIVE.next_down()).to_bits() + 1
        };
        let input = self.block.get(Type::I64, src);
        let magnitude = self.imm(Binary::And, input, i64::MAX as u64);
        let index = self.imm(Binary::Sub, magnitude, start);
        let count = self.block.constant(Type::I64, min - start);
        let tiny = self.block.compare(Condition::Ult, index, count);
        self.fp_flag(tiny, thufur_translator::UNDERFLOW);
        if !flush {
            return src;
        }
        let sign = self.imm(Binary::And, input, 1 << 63);
        let value = self.block.select(tiny, sign, input);
        self.block.set(scratch, value);
        scratch
    }

    fn default_nan(&mut self, dst: u32, ty: Type) {
        if self.mode & system::DEFAULT_NAN == 0 {
            return;
        }
        let (mask, inf, quiet) = if ty == Type::I64 {
            (i64::MAX as u64, f64::INFINITY.to_bits(), 1 << 51)
        } else {
            (i32::MAX as u64, u64::from(f32::INFINITY.to_bits()), 1 << 22)
        };
        let bits = self.block.get(ty, dst);
        let magnitude = self.imm(Binary::And, bits, mask);
        let infinity = self.block.constant(ty, inf);
        let nan = self.block.compare(Condition::Ult, infinity, magnitude);
        let default = self.block.constant(ty, inf | quiet);
        let result = self.block.select(nan, default, bits);
        self.block.set(dst, result);
    }

    fn fp_arithmetic(&mut self, i: Insn, op: Arithmetic) {
        let [dst, mut a, mut b] = [i.rd(), i.rn(), i.rm()].map(vreg);
        let p = if i.bit(22) {
            Precision::Double
        } else {
            Precision::Single
        };
        let form = if i.bit(28) {
            // Only the scalar three-source encoding names a separate addend.
            let addend = if i.bit(24) && !i.bit(30) {
                vreg(i.field(10, 5))
            } else {
                dst
            };
            FloatForm::Scalar { addend }
        } else {
            FloatForm::Packed {
                wide: i.bit(30),
                scratch: SCRATCH,
            }
        };
        if i.bit(24) && i.bit(23) {
            b = self.indexed(i, i.field(22, 2));
        } else if i.fp_pair() {
            let scale = 2 + i.field(22, 1);
            if i.bit(28) {
                b = a + (1 << scale);
            } else {
                [a, b] = self.pair_inputs(i, scale);
            }
        }
        if self.mode & system::TRACK_FLUSH != 0 {
            let ty = if p == Precision::Single {
                Type::I32
            } else {
                Type::I64
            };
            let (lanes, c) = match form {
                FloatForm::Scalar { addend } => (1, addend),
                FloatForm::Packed { wide, .. } => {
                    ((8 << u32::from(wide)) / u32::from(ty.bytes()), dst)
                }
            };
            let n = match op {
                Arithmetic::Sqrt => 1,
                Arithmetic::MulAdd { .. } => 3,
                _ => 2,
            };
            self.track_inputs(ty, lanes, &[a, b, c][..n]);
        }
        let flush = self.mode & system::TRACK_INEXACT != 0;
        self.block.arithmetic(op, p, form, [dst, a, b], i.0, flush);
    }

    pub(super) fn indexed_float(&mut self, i: Insn) -> Option<()> {
        let double = i.bit(22);
        let wide = i.bit(30);
        if (!wide && (i.bit(28) || double)) || (double && i.bit(21)) {
            return None;
        }
        let op = match i.field(14, 2) {
            0 | 1 => Arithmetic::MulAdd {
                neg_product: i.bit(14),
                neg_addend: false,
            },
            2 if i.bit(29) => Arithmetic::MulExtended,
            2 => Arithmetic::Mul,
            _ => return None,
        };
        self.fp_arithmetic(i, op);
        Some(())
    }

    pub(super) fn precision_change(&mut self, i: Insn) {
        let high = i.bit(30);
        let narrow = !i.bit(12);
        let a = vreg(i.rn()) + if high && !narrow { 8 } else { 0 };
        let dst = vreg(i.rd());
        let (op, in_ty, out_ty) = if narrow {
            (Convert::Narrow(false), Type::I64, Type::I32)
        } else {
            (Convert::Widen(false), Type::I32, Type::I64)
        };
        self.track_inputs(in_ty, 2, &[a]);
        let src = if narrow && !NATIVE_FPCR {
            let lo = self.narrow_input(a, SCRATCH);
            self.narrow_input(a + 8, SCRATCH + 8);
            lo
        } else {
            a
        };
        let out = if high && narrow { SCRATCH } else { dst };
        self.block.vector(Vector::Convert(op), out, src, src);
        self.default_nan(out, out_ty);
        self.default_nan(out + u32::from(out_ty.bytes()), out_ty);
        if out != dst {
            let value = self.block.get(Type::I64, out);
            self.block.set(dst + 8, value);
        }
    }

    fn fp_lanes(&mut self, i: Insn) -> Option<()> {
        use thufur_translator::ir::{Float, Relation};
        let scalar = i.bit(28);
        let wide = i.bit(30);
        let double = i.bit(22);
        if !wide && (scalar || double) {
            return None;
        }
        let (p, ty) = if double {
            (Precision::Double, Type::I64)
        } else {
            (Precision::Single, Type::I32)
        };
        let a = vreg(i.rn());
        let b = vreg(i.rm());
        let lanes = if scalar {
            1
        } else {
            (8 << i.field(30, 1)) / u32::from(ty.bytes())
        };
        let dst = vreg(i.rd());
        if i.0 & 0x8fbf_fc00 == 0x0ea1_b800 {
            self.track_inputs(ty, lanes, &[a]);
            self.block.vector(
                Vector::Convert(Convert::Saturate {
                    precision: p,
                    size: i.vector_size(),
                    unsigned: i.bit(29),
                }),
                dst,
                a,
                a,
            );
            return Some(());
        }
        if !scalar && i.0 & 0x9f3f_ec00 == 0x0e21_8800 {
            let mode = match (i.bit(29), i.bit(23), i.bit(12)) {
                (false, false, false) => Some(Rounding::Nearest),
                (false, false, true) => Some(Rounding::Down),
                (false, true, false) => Some(Rounding::Up),
                (false, true, true) => Some(Rounding::Zero),
                (true, _, true) => None,
                _ => return None,
            };
            let op = Float::Round(mode, i.bit(29) && !i.bit(23));
            self.track_inputs(ty, lanes, &[a]);
            let src = if wide {
                a
            } else {
                let low = self.block.get(Type::I64, a);
                self.halves(SCRATCH, low, false);
                SCRATCH
            };
            self.block
                .vector(Vector::Float(op, p, false), dst, src, src);
            for lane in 0..lanes {
                self.default_nan(dst + lane * u32::from(ty.bytes()), ty);
            }
            return Some(());
        }
        let (op, left, right) = match i.0 & 0xafa0_fc00 {
            0x0e20_e400 => (Relation::Equal, a, b),
            0x2e20_e400 | 0x2e20_ec00 => (Relation::LessEqual, b, a),
            0x2ea0_e400 | 0x2ea0_ec00 => (Relation::Less, b, a),
            0x0ea0_c800 if i.rm() == 0 => (Relation::Less, ZERO, a),
            0x2ea0_c800 if i.rm() == 0 => (Relation::LessEqual, ZERO, a),
            0x0ea0_d800 if i.rm() == 0 => (Relation::Equal, a, ZERO),
            0x2ea0_d800 if i.rm() == 0 => (Relation::LessEqual, a, ZERO),
            0x0ea0_e800 if i.rm() == 0 => (Relation::Less, a, ZERO),
            _ => return None,
        };
        self.track_inputs(ty, lanes, &[left, right]);
        let abs = i.bit(11) && i.bit(10);
        let mut inputs = [left, right];
        // A spare lane must not raise invalid on a signaling NaN.
        for (input, temp) in inputs.iter_mut().zip([SCRATCH, SCRATCH + 16]) {
            if *input == ZERO || (wide && !abs) {
                continue;
            }
            for offset in [0, 8].into_iter().take(1 + usize::from(wide && !scalar)) {
                let bits = self.block.get(Type::I64, *input + offset);
                let bits = if abs {
                    self.imm(
                        Binary::And,
                        bits,
                        if double {
                            i64::MAX as u64
                        } else {
                            0x7fff_ffff_7fff_ffff
                        },
                    )
                } else {
                    bits
                };
                self.block.set(temp + offset, bits);
            }
            if !wide {
                self.clear_high(temp);
            }
            *input = temp;
        }
        self.block.vector(
            Vector::Float(Float::Compare(op), p, scalar),
            dst,
            inputs[0],
            inputs[1],
        );
        if scalar && !double {
            let zero = self.block.constant(Type::I32, 0);
            self.block.set(dst + 4, zero);
        }
        if scalar || !wide {
            self.clear_high(dst);
        }
        Some(())
    }

    pub(super) fn packed(&mut self, i: Insn) -> Option<()> {
        if !i.bit(30) && i.bit(22) {
            return None;
        }
        let op = match i.0 & 0xbfa0_fc00 {
            0x0e20_d400 => Arithmetic::Add,
            _ if i.fp_pair() => Arithmetic::Add,
            0x0ea0_d400 => Arithmetic::Sub,
            0x2e20_dc00 => Arithmetic::Mul,
            0x0e20_dc00 | 0x1e20_dc00 if !i.bit(28) || i.bit(30) => Arithmetic::MulExtended,
            0x2e20_fc00 => Arithmetic::Div,
            0x2ea0_f800 if i.rm() == 1 => Arithmetic::Sqrt,
            0x0e20_cc00 | 0x0ea0_cc00 => Arithmetic::MulAdd {
                neg_product: i.bit(23),
                neg_addend: false,
            },
            _ => return self.fp_lanes(i),
        };
        self.fp_arithmetic(i, op);
        Some(())
    }

    fn int_float(&mut self, dst: u32, p: Precision, value: Value, unsigned: bool, fraction: u32) {
        let ty = if p == Precision::Double {
            Type::I64
        } else {
            Type::I32
        };
        if !unsigned {
            self.block.int_to_float(dst, p, value);
        } else if self.block.ty(value) == Type::I32 {
            let extended = self.block.zext(Type::I64, value);
            self.block.int_to_float(dst, p, extended);
        } else {
            // Above i64::MAX halve with a sticky bit so rounding is
            // unchanged, then restore the exponent.
            let zero = self.block.constant(Type::I64, 0);
            let large = self.block.compare(Condition::Slt, value, zero);
            let low = self.imm(Binary::And, value, 1);
            let half = self.shift(Binary::Shr, value, 1);
            let odd = self.block.binary(Binary::Or, half, low);
            let input = self.block.select(large, odd, value);
            self.block.int_to_float(dst, p, input);
            let bits = self.block.get(ty, dst);
            let exponent = self.block.zext(ty, large);
            let unit = self.shift(
                Binary::Shl,
                exponent,
                if p == Precision::Double { 52 } else { 23 },
            );
            let result = self.block.binary(Binary::Add, bits, unit);
            self.block.set(dst, result);
        }
        if fraction != 0 {
            // Even 2^-64 is normal. Scaling a nonzero result changes only the exponent.
            let bits = self.block.get(ty, dst);
            let zero = self.block.constant(ty, 0);
            let empty = self.block.compare(Condition::Eq, bits, zero);
            let delta = u64::from(fraction) << if p == Precision::Double { 52 } else { 23 };
            let scaled = self.imm(Binary::Sub, bits, delta);
            let result = self.block.select(empty, zero, scaled);
            self.block.set(dst, result);
        }
    }

    pub(super) fn int_float_vector(&mut self, i: Insn, fraction: u32) {
        let (a, dst) = (vreg(i.rn()), vreg(i.rd()));
        let (p, ty) = if i.bit(22) {
            (Precision::Double, Type::I64)
        } else {
            (Precision::Single, Type::I32)
        };
        if i.bit(30) && !i.bit(28) && !i.bit(29) && !i.bit(22) && fraction == 0 {
            self.block
                .vector(Vector::Convert(Convert::FromInt(p)), dst, a, a);
            return;
        }
        let bytes = if i.bit(28) {
            u32::from(ty.bytes())
        } else {
            8 << i.field(30, 1)
        };
        for offset in (0..bytes).step_by(ty.bytes().into()) {
            let value = self.block.get(ty, a + offset);
            self.int_float(dst + offset, p, value, i.bit(29), fraction);
        }
        if bytes == 4 {
            let zero = self.block.constant(Type::I32, 0);
            self.block.set(dst + 4, zero);
        }
    }

    pub(super) fn sign(&mut self, i: Insn, src: u32, negate: bool) {
        // These operations change only sign bits, including on signaling NaNs.
        let sign = if i.bit(22) {
            1 << 63
        } else {
            0x8000_0000_8000_0000
        };
        let (op, mask) = if negate {
            (Binary::Xor, sign)
        } else {
            (Binary::And, !sign)
        };
        let dst = vreg(i.rd());
        for offset in [0, 8]
            .into_iter()
            .take(1 + usize::from(i.bit(30) && !i.bit(28)))
        {
            let bits = self.block.get(Type::I64, src + offset);
            let result = self.imm(op, bits, mask);
            self.block.set(dst + offset, result);
        }
    }

    pub(super) fn absolute_difference(&mut self, i: Insn) {
        self.fp_arithmetic(i, Arithmetic::Sub);
        self.sign(i, vreg(i.rd()), false);
    }

    pub(super) fn scalar(&mut self, i: Insn) -> Option<()> {
        use thufur_translator::ir::Float;
        let (dst, a, b) = (vreg(i.rd()), vreg(i.rn()), vreg(i.rm()));
        let double = i.bit(22);
        let (p, ty) = if double {
            (Precision::Double, Type::I64)
        } else {
            (Precision::Single, Type::I32)
        };
        if i.0 & 0x7fbe_0000 == 0x1e02_0000 {
            let value = self.read(i.ty(), i.rn());
            self.int_float(dst, p, value, i.bit(16), 64 - i.field(10, 6));
            if !double {
                let zero = self.block.constant(Type::I32, 0);
                self.block.set(dst + 4, zero);
            }
            self.clear_high(dst);
            return Some(());
        }
        let operation = match i.0 & 0x803f_fc00 {
            _ if i.bit(24) => Some(Arithmetic::MulAdd {
                neg_product: i.bit(21) ^ i.bit(15),
                neg_addend: i.bit(21),
            }),
            0x0021_c000 => Some(Arithmetic::Sqrt),
            _ if i.field(30, 2) == 0 && i.field(10, 2) == 2 => Some(match i.field(12, 4) {
                0 | 8 => Arithmetic::Mul,
                1 => Arithmetic::Div,
                2 => Arithmetic::Add,
                3 => Arithmetic::Sub,
                _ => return None,
            }),
            _ => None,
        };
        if let Some(op) = operation {
            self.fp_arithmetic(i, op);
            if matches!(op, Arithmetic::Mul) && i.bit(15) {
                let value = self.block.get(ty, dst);
                let negated = self.imm(Binary::Xor, value, 1 << (8 * ty.bytes() - 1));
                self.block.set(dst, negated);
            }
            return Some(());
        }
        let mut single = !double;
        match i.0 & 0x803f_fc00 {
            _ if i.0 & 0x003e_fc00 == 0x0038_0000 => {
                self.track_inputs(ty, 1, &[a]);
                let value = self.block.float_to_int(
                    i.ty(),
                    a,
                    p,
                    IntConversion::Saturate {
                        unsigned: i.bit(16),
                    },
                );
                self.write(i.rd(), value);
                return Some(());
            }
            0x0026_0000 | 0x8026_0000 if i.ty() == ty => {
                let value = self.block.get(ty, a);
                self.write(i.rd(), value);
                return Some(());
            }
            0x0027_0000 | 0x8027_0000 if i.ty() == ty => {
                let value = self.read(ty, i.rn());
                self.block.set(dst, value);
            }
            0x0022_0000 | 0x8022_0000 | 0x0023_0000 | 0x8023_0000 => {
                let value = self.read(i.ty(), i.rn());
                self.int_float(dst, p, value, i.bit(16), 0);
            }
            _ if i.bit(31) => return None,
            0x0020_4000 | 0x0020_c000 | 0x0021_4000 => {
                let value = self.block.get(ty, a);
                let sign = 1 << if double { 63 } else { 31 };
                let value = if i.bit(16) {
                    self.imm(Binary::Xor, value, sign)
                } else if i.bit(15) {
                    self.imm(Binary::And, value, sign - 1)
                } else {
                    value
                };
                self.block.set(dst, value);
            }
            0x0022_4000 | 0x0022_c000 if double != i.bit(15) => {
                let convert = if double {
                    Convert::Narrow(true)
                } else {
                    Convert::Widen(true)
                };
                self.track_inputs(ty, 1, &[a]);
                let src = if double && !NATIVE_FPCR {
                    self.narrow_input(a, SCRATCH)
                } else {
                    a
                };
                self.block.vector(Vector::Convert(convert), dst, src, src);
                single = double;
                self.default_nan(dst, if single { Type::I32 } else { Type::I64 });
            }
            0x0024_4000 | 0x0024_c000 | 0x0025_4000 | 0x0025_c000 | 0x0027_4000 | 0x0027_c000 => {
                let direction = match i.field(15, 3) {
                    0 => Some(Rounding::Nearest),
                    1 => Some(Rounding::Up),
                    2 => Some(Rounding::Down),
                    3 => Some(Rounding::Zero),
                    _ => None,
                };
                let op = Float::Round(direction, i.field(15, 3) == 6);
                self.track_inputs(ty, 1, &[a]);
                self.block.vector(Vector::Float(op, p, true), dst, a, a);
                self.default_nan(dst, ty);
            }
            _ if i.field(10, 2) == 3 => {
                let condition = self.condition(i.field(12, 4));
                let yes = self.block.get(ty, a);
                let no = self.block.get(ty, b);
                let value = self.block.select(condition, yes, no);
                self.block.set(dst, value);
            }
            _ if i.field(10, 2) == 1 || (i.0 & 0xfc07 == 0x2000 && (!i.bit(3) || i.rm() == 0)) => {
                let (a, b, condition) = if i.bit(10) {
                    // A skipped FCCMP must not signal on an unordered input.
                    let condition = self.condition(i.field(12, 4));
                    let zero = self.block.constant(ty, 0);
                    for (off, src) in [(SCRATCH, a), (SCRATCH + 8, b)] {
                        let input = self.block.get(ty, src);
                        let value = self.block.select(condition, input, zero);
                        self.block.set(off, value);
                    }
                    (SCRATCH, SCRATCH + 8, Some(condition))
                } else {
                    (a, if i.bit(3) { ZERO } else { b }, None)
                };
                self.track_inputs(ty, 1, &[a, b]);
                let relation = self.block.float_compare(a, b, p, i.bit(4));
                let mut test = |condition, code| {
                    let code = self.block.constant(Type::I8, code);
                    self.block.compare(condition, relation, code)
                };
                let flags = [
                    test(Condition::Eq, 1),
                    test(Condition::Eq, 2),
                    test(Condition::Ne, 1),
                    self.imm(Binary::And, relation, 1),
                ];
                if let Some(test) = condition {
                    self.conditional_flags(i, test, flags);
                } else {
                    self.set_flags(flags);
                }
                return Some(());
            }
            _ if i.0 & 0x1fe0 == 0x1000 => {
                let imm = u64::from(i.field(13, 8));
                let bits = immediate(imm, double);
                let value = self.block.constant(ty, bits);
                self.block.set(dst, value);
            }
            _ => return None,
        }
        if single {
            let zero = self.block.constant(Type::I32, 0);
            self.block.set(dst + 4, zero);
        }
        self.clear_high(dst);
        Some(())
    }
}

impl State {
    /// The first signaling NaN wins over quiet operands. Fused operations
    /// examine the addend first and apply the signs before propagation.
    pub(crate) fn nan(&mut self, i: Insn) {
        let (sign, inf, quiet) = if i.bit(22) {
            (1u64 << 63, 0x7ff0_0000_0000_0000, 1 << 51)
        } else {
            (1 << 31, 0x7f80_0000, 1 << 22)
        };
        let packed = !i.bit(28);
        let indexed = i.bit(24) && i.bit(23);
        let fused = if indexed {
            !i.bit(15)
        } else {
            i.bit(24) || (packed && i.field(10, 6) == 0x33)
        };
        let width = if i.bit(22) { 64 } else { 32 };
        let lanes = if packed {
            (64 << i.field(30, 1)) / width
        } else {
            1
        };
        let abs = |x| x & (sign - 1);
        let mask = sign | (sign - 1);
        let mut output = if packed { self.scratch[0] } else { 0 };
        let absolute = i.0 & 0xafa0_fc00 == 0x2ea0_d400;
        if absolute {
            output &= u128::MAX / u128::from(mask) * u128::from(sign - 1);
        }
        for lane in 0..lanes {
            let shift = lane * width;
            let bits = |v: u128| (v >> shift) as u64 & mask;
            if packed && abs(bits(output)) <= inf {
                continue;
            }
            let input = |reg: u32| bits(self.v[reg as usize]);
            let mut a = input(i.rn());
            let b = if i.fp_pair() {
                if packed {
                    a = bits(self.scratch[1]);
                    bits(self.scratch[2])
                } else {
                    bits(self.v[i.rn() as usize] >> width)
                }
            } else if indexed {
                bits(self.scratch[1])
            } else if !fused && (i.field(10, 2) == 0 || (packed && i.field(10, 6) == 0x3e)) {
                0
            } else {
                input(i.rm())
            };
            let mut c = 0;
            if fused {
                if packed || indexed {
                    c = input(i.rd());
                    if i.bit(if indexed { 14 } else { 23 }) {
                        a ^= sign;
                    }
                } else {
                    c = input(i.field(10, 5));
                    if i.bit(21) {
                        c ^= sign;
                    }
                    if i.bit(15) ^ i.bit(21) {
                        a ^= sign;
                    }
                }
            }
            let invalid =
                fused && ((abs(a) == inf && abs(b) == 0) || (abs(b) == inf && abs(a) == 0));
            let mut result = inf | quiet;
            let inputs = [c, a, b];
            if inputs.iter().any(|&v| abs(v) > inf && v & quiet == 0) {
                self.fpsr |= thufur_translator::INVALID;
            }
            if invalid && abs(c) > inf && c & quiet != 0 {
                self.fpsr |= thufur_translator::INVALID;
            } else if self.fpcr & (1 << 25) == 0
                && let Some(value) = inputs
                    .into_iter()
                    .filter(|&v| abs(v) > inf)
                    .min_by_key(|v| v & quiet)
            {
                result = value | quiet;
            }
            if absolute {
                result &= !sign;
            } else if !packed && !fused && i.field(12, 4) == 8 {
                result ^= sign;
            }
            output = (output & !(u128::from(mask) << shift)) | u128::from(result) << shift;
        }
        self.v[i.rd() as usize] = output;
    }

    fn float_input(&mut self, raw: u64, double: bool) -> f64 {
        let (mut input, tiny) = if double {
            let x = f64::from_bits(raw);
            (x, x.is_subnormal())
        } else {
            let x = f32::from_bits(raw as u32);
            (f64::from(x), x.is_subnormal())
        };
        if tiny && self.fpcr & (1 << 24) != 0 {
            self.fpsr |= thufur_translator::DENORMAL;
            input = 0.0f64.copysign(input);
        }
        input
    }

    pub(crate) fn convert(&mut self, i: Insn, round_only: bool) {
        let simd = !i.bit(28) || i.bit(30);
        let double = i.bit(22);
        let raw = self.v[i.rn() as usize];
        let fraction = if simd && i.bit(24) {
            (if double { 128 } else { 64 }) - i.field(16, 7)
        } else if !simd && !i.bit(21) {
            64 - i.field(10, 6)
        } else {
            0
        };
        let wide = if round_only {
            i.bit(if simd { 12 } else { 16 })
        } else if simd {
            double
        } else {
            i.bit(31)
        };
        let unsigned = !round_only && i.bit(if simd { 29 } else { 16 });
        let rounding = if round_only {
            if i.bit(if simd { 29 } else { 15 }) {
                (self.fpcr >> 22 & 3) << 3
            } else {
                24
            }
        } else if fraction != 0 {
            24
        } else if !simd {
            i.rm() & !1
        } else if i.bit(14) {
            4
        } else {
            i.field(12, 1) << 4 | i.field(23, 1) << 3
        };
        let width = if double { 64 } else { 32 };
        let lanes = if i.bit(28) {
            1
        } else {
            (64 << i.field(30, 1)) / width
        };
        let mut output = 0;
        for n in 0..lanes {
            let input = self.float_input((raw >> (n * width)) as u64, double);
            let input = input * f64::from_bits(u64::from(1023 + fraction) << 52);
            let rounded = match rounding {
                0 => {
                    // Host nearbyint may still use the guest's FPCR rounding mode.
                    let whole = input.abs().trunc();
                    let fraction = input.abs() - whole;
                    let away = fraction > 0.5 || (fraction == 0.5 && whole as u64 & 1 != 0);
                    (whole + f64::from(u8::from(away))).copysign(input)
                }
                4 => input.round(),
                8 => input.ceil(),
                16 => input.floor(),
                _ => input.trunc(),
            };
            let limit = if wide {
                -(i64::MIN as f64)
            } else {
                -(i32::MIN as f64)
            };
            let range = if unsigned {
                0.0..limit * 2.0
            } else {
                -limit..limit
            };
            let invalid = !range.contains(&rounded);
            if invalid {
                self.fpsr |= thufur_translator::INVALID;
            } else if rounded != input {
                self.fpsr |= thufur_translator::INEXACT;
            }
            // FJCVTZS wraps instead of saturating. Z requires an exact signed
            // result, excluding negative zero and inputs flushed to zero.
            let value = if i.0 & 0xffff_fc00 == system::FJCVTZS {
                let exact = !invalid && rounded == input && (input != 0.0 || raw as u64 == 0);
                self.flags = [0, u8::from(exact), 0, 0];
                let value = if invalid {
                    rounded % 4294967296.0
                } else {
                    rounded
                };
                u64::from(value as i64 as u32)
            } else if round_only {
                // FRINT32/64 return the signed minimum on invalid input.
                let value = if invalid { -limit } else { rounded };
                if double {
                    value.to_bits()
                } else {
                    u64::from((value as f32).to_bits())
                }
            } else {
                match (wide, unsigned) {
                    (true, false) => rounded as i64 as u64,
                    (true, true) => rounded as u64,
                    (false, false) => rounded as i32 as u32 as u64,
                    (false, true) => u64::from(rounded as u32),
                }
            };
            output |= u128::from(value) << (n * width);
        }
        if simd || round_only {
            self.v[i.rd() as usize] = output;
        } else {
            self.write(i.rd(), output as u64);
        }
    }
}
