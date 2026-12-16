use super::*;
use thufur_translator::ir::Condition;

const FLAGS: u32 = offset_of!(State, flags) as u32;

impl Lower<'_> {
    pub(super) fn flags(&mut self) -> [Value; 4] {
        *self.flags.get_or_insert_with(|| {
            std::array::from_fn(|i| self.block.get(Type::I8, FLAGS + i as u32))
        })
    }

    pub(super) fn set_flags(&mut self, flags: [Value; 4]) {
        for (i, flag) in flags.into_iter().enumerate() {
            self.block.set(FLAGS + i as u32, flag);
        }
        self.flags = Some(flags);
    }

    pub(super) fn write_nzcv(&mut self, value: Value, high: u32, mask: u32) {
        let mut flags = self.flags();
        // RMIF selects N and V independently, but the cached predicate is N xor V.
        if mask & 1 == 0 {
            flags[3] = self.block.binary(Binary::Xor, flags[0], flags[3]);
        }
        for (index, flag) in flags.iter_mut().enumerate() {
            if mask & (8 >> index) != 0 {
                let bit = self.shift(Binary::Shr, value, high - index as u32);
                let bit = self.imm(Binary::And, bit, 1);
                *flag = self.block.trunc(Type::I8, bit);
            }
        }
        flags[3] = self.block.binary(Binary::Xor, flags[0], flags[3]);
        self.set_flags(flags);
    }

    pub(super) fn conditional_flags(&mut self, i: Insn, test: Value, flags: [Value; 4]) {
        let immediate = i.field(0, 4) ^ i.field(3, 1);
        let selected = std::array::from_fn(|n| {
            let bit = self
                .block
                .constant(Type::I8, u64::from((immediate >> (3 - n)) & 1));
            self.block.select(test, flags[n], bit)
        });
        self.set_flags(selected);
    }

    pub(super) fn condition(&mut self, cc: u32) -> Value {
        let [n, z, c, lt] = self.flags();
        let yes = match cc >> 1 {
            0 => z,
            1 => c,
            2 => n,
            3 => self.block.binary(Binary::Xor, n, lt),
            4 => self.block.compare(Condition::Ugt, c, z),
            5 => lt,
            6 => self.block.binary(Binary::Or, lt, z),
            _ => return self.block.constant(Type::I8, 1),
        };
        if (cc & 1 != 0) != (cc >= 10) {
            self.imm(Binary::Xor, yes, 1)
        } else {
            yes
        }
    }

    pub(super) fn branch(&mut self, i: Insn, pc: u64) -> Option<()> {
        let next = pc.wrapping_add(4);
        let target = |bits| pc.wrapping_add(i.signed(5, bits) << 2);
        let exit = match i.field(26, 5) {
            0b00101 => {
                if i.bit(31) {
                    self.link(next);
                }
                Exit::Jump(pc.wrapping_add(i.signed(0, 26) << 2))
            }
            0b10101 if i.0 & 0xff00_0010 == 0x5400_0000 => {
                Exit::Branch(self.condition(i.field(0, 4)), target(19), next)
            }
            0b01101 => {
                let mut value = self.read(i.ty(), i.rd());
                let dest = if i.bit(25) {
                    let bit = i.field(19, 5) + i.field(31, 1) * 32;
                    value = self.imm(Binary::And, value, 1 << bit);
                    target(14)
                } else {
                    target(19)
                };
                let zero = self.block.constant(i.ty(), 0);
                let test = if i.bit(24) {
                    Condition::Ne
                } else {
                    Condition::Eq
                };
                Exit::Branch(self.block.compare(test, value, zero), dest, next)
            }
            _ => return self.control(i, pc, next),
        };
        self.block.exit(exit);
        Some(())
    }

    fn link(&mut self, next: u64) {
        let lr = self.block.constant(Type::I64, next);
        self.write(30, lr);
    }

    fn control(&mut self, i: Insn, pc: u64, next: u64) -> Option<()> {
        match i.0 & !0x3e0 {
            0xd61f_0000 | 0xd63f_0000 | 0xd65f_0000 => {
                let target = self.read(Type::I64, i.rn());
                if i.bit(21) {
                    self.link(next);
                }
                self.block.exit(Exit::Computed(target));
                return Some(());
            }
            _ => {}
        }
        match i.0 {
            system::READ_MDCCSR => self.block.exit(Exit::Stop(MDCCSR, pc)),
            0xd500_401f => {
                let mut flags = self.flags();
                flags[2] = self.imm(Binary::Xor, flags[2], 1);
                self.set_flags(flags);
            }
            0xd500_403f => {
                let [_, z, c, _] = self.flags();
                let carry = self.block.binary(Binary::Or, c, z);
                let negative = self.imm(Binary::Xor, carry, 1);
                let equal = self.block.binary(Binary::And, c, z);
                // XAFLAG sets exactly one of N and V when the input carry is clear.
                let lt = self.imm(Binary::Xor, c, 1);
                self.set_flags([negative, equal, carry, lt]);
            }
            0xd500_405f => {
                let [n, z, c, lt] = self.flags();
                let v = self.block.binary(Binary::Xor, n, lt);
                let zero = self.block.constant(Type::I8, 0);
                let equal = self.block.binary(Binary::Or, z, v);
                let carry = self.block.compare(Condition::Ugt, c, v);
                self.set_flags([zero, equal, carry, zero]);
            }
            0xd503_207f if self.user() => return None,
            0xd503_207f => self.block.exit(Exit::Stop(WFI, next)),
            // Unimplemented HINT extensions (including PAC and BTI) are NOPs.
            word if word & !0xfe0 == 0xd503_201f => {}
            word if word & !0xf00 == 0xd503_305f => self.clrex(),
            0xd503_3fdf => self.block.exit(Exit::Jump(next)),
            word if matches!(word & !0xf00, 0xd503_309f | 0xd503_30bf) => self.block.fence(),
            word if matches!(word & !0x1f, 0xd53b_e020 | 0xd53b_e040)
                && self.mode & (u64::from(i.field(5, 2)) << 2) != 0 =>
            {
                let ticks = self.counter();
                self.write(i.rd(), ticks);
            }
            word if word & !0x1f == 0xd53b_4200 => {
                let mut packed = self.block.constant(Type::I64, 0);
                let [n, z, c, lt] = self.flags();
                let v = self.block.binary(Binary::Xor, n, lt);
                for (index, flag) in [n, z, c, v].into_iter().enumerate() {
                    let value = self.block.zext(Type::I64, flag);
                    let bit = self.shift(Binary::Shl, value, 31 - index as u32);
                    packed = self.block.binary(Binary::Or, packed, bit);
                }
                self.write(i.rd(), packed);
            }
            word if word & !0x1f == 0xd51b_4200 => {
                let packed = self.read(Type::I32, i.rd());
                self.write_nzcv(packed, 31, 15);
            }
            word if word & !0x20_001f == 0xd51b_d040 => {
                let at = offset_of!(State, tpidr_el0) as u32;
                if i.bit(21) {
                    let value = self.block.get(Type::I64, at);
                    self.write(i.rd(), value);
                } else {
                    let value = self.read(Type::I64, i.rd());
                    self.block.set(at, value);
                }
            }
            word => {
                let reason = match word & 0xffe0_001f {
                    0xd400_0002 if !self.user() => HVC,
                    0xd400_0003 if !self.user() => SMC,
                    0xd440_0000 if !self.user() => HLT,
                    _ => return None,
                };
                let imm = self.block.constant(Type::I16, i.field(5, 16).into());
                self.block.set(offset_of!(State, immediate) as u32, imm);
                let resume = if reason == HLT { pc } else { next };
                self.block.exit(Exit::Stop(reason, resume));
            }
        }
        Some(())
    }
}
