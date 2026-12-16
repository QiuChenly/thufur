//! Half-precision conversions and FCVTXN round directly from the source
//! significand. Going through an intermediate f32 can round twice.
use super::*;
use thufur_translator::{DENORMAL, INEXACT, INVALID, OVERFLOW, UNDERFLOW};

fn format(width: u32) -> (u32, i32) {
    match width {
        16 => (10, 15),
        32 => (23, 127),
        64 => (52, 1023),
        _ => unreachable!(),
    }
}

fn lane<const FROM: u32, const TO: u32>(raw: u64, fpcr: u32, fpsr: &mut u32) -> u64 {
    let (src, bias) = format(FROM);
    let (dst, target) = format(TO);
    let sign = (raw >> (FROM - 1)) << (TO - 1);
    let magnitude = raw & ((1 << (FROM - 1)) - 1);
    let frac = magnitude & ((1 << src) - 1);
    let exp = (magnitude >> src) as i32;
    let inf = ((2 * target + 1) as u64) << dst;
    let alternate = fpcr & (1 << 26) != 0;
    let flush = fpcr & (1 << 24) != 0;
    if magnitude == 0 {
        return sign;
    }
    if exp == 2 * bias + 1 && !(FROM == 16 && alternate) {
        if TO == 16 && alternate {
            *fpsr |= INVALID;
            return sign | if frac == 0 { 0x7fff } else { 0 };
        }
        if frac == 0 {
            return sign | inf;
        }
        if frac & (1 << (src - 1)) == 0 {
            *fpsr |= INVALID;
        }
        let quiet = inf | (1 << (dst - 1));
        return if fpcr & (1 << 25) != 0 {
            quiet
        } else {
            sign | quiet | ((frac << (63 - src)) >> (63 - dst))
        };
    }
    if FROM == 16 {
        // FZ only applies to the single- or double-precision operand.
        let shift = if exp == 0 { src - frac.ilog2() } else { 0 };
        let exponent = exp.max(1) - bias + target - shift as i32;
        let fraction = (frac << shift) & ((1 << src) - 1);
        return sign | ((exponent as u64) << dst) | (fraction << (dst - src));
    }
    if flush && exp == 0 {
        *fpsr |= DENORMAL;
        return sign;
    }
    let exponent = exp.max(1) - bias + target;
    let odd = TO == 32;
    if odd && flush && exponent <= 0 {
        *fpsr |= UNDERFLOW;
        return sign;
    }
    let significand = frac | (u64::from(exp != 0) << src);
    let shift = (src - dst + (1 - exponent).max(0) as u32).min(63);
    let mut bits = (((exponent - 1).max(0) as u64) << dst) + (significand >> shift);
    let lost = significand & ((1 << shift) - 1);
    let halfway = 1 << (shift - 1);
    let nearest = !odd && fpcr >> 22 & 3 == 0;
    let away = !odd && fpcr >> 22 & 3 == 1 + u32::from(sign != 0);
    if lost != 0 {
        if odd {
            bits |= 1;
        } else if away || (nearest && (lost > halfway || (lost == halfway && bits & 1 != 0))) {
            bits += 1;
        }
    }
    if TO == 16 && alternate {
        if bits > 0x7fff {
            *fpsr |= INVALID;
            return sign | 0x7fff;
        }
    } else if bits >= inf {
        *fpsr |= OVERFLOW | INEXACT;
        return sign | (inf - u64::from(!(nearest || away)));
    }
    if lost != 0 {
        *fpsr |= INEXACT;
        if exponent <= 0 {
            *fpsr |= UNDERFLOW;
        }
    }
    sign | bits
}

extern "C" fn convert<const FROM: u32, const TO: u32>(ptr: *mut u8, word: u64, _: u64) -> u64 {
    // SAFETY: The generated call supplies the current vCPU's live State.
    let state = unsafe { &mut *ptr.cast::<State>() };
    let i = Insn(word as u32);
    let high = i.bit(30) && !i.bit(28);
    let count = if i.bit(28) { 1 } else { 128 / FROM.max(TO) };
    let mut input = state.v[i.rn() as usize];
    if high && FROM < TO {
        input >>= 64;
    }
    let mut out = 0;
    for n in 0..count {
        let raw = (input >> (n * FROM)) as u64 & (u64::MAX >> (64 - FROM));
        let result = lane::<FROM, TO>(raw, state.fpcr, &mut state.fpsr);
        out |= u128::from(result) << (n * TO);
    }
    let dst = &mut state.v[i.rd() as usize];
    *dst = if high && FROM > TO {
        (out << 64) | (*dst & u128::from(u64::MAX))
    } else {
        out
    };
    0
}

pub(super) fn lower(block: &mut Block, i: Insn) -> bool {
    let helper = match i.0 & !0x3ff {
        0x1ee2_4000 | 0x0e21_7800 | 0x4e21_7800 => convert::<16, 32>,
        0x1ee2_c000 => convert::<16, 64>,
        0x1e23_c000 | 0x0e21_6800 | 0x4e21_6800 => convert::<32, 16>,
        0x1e63_c000 => convert::<64, 16>,
        0x7e61_6800 | 0x2e61_6800 | 0x6e61_6800 => convert::<64, 32>,
        _ => return false,
    };
    let word = block.constant(Type::I64, u64::from(i.0));
    let zero = block.constant(Type::I64, 0);
    block.call(helper, word, zero);
    true
}
