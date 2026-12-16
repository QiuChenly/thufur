//! Reciprocal estimates use the same eight fraction bits on every host.
use super::*;
use thufur_translator::{DENORMAL, DIVIDE, INEXACT, INVALID, OVERFLOW, UNDERFLOW};

// The reciprocal uses the midpoint of each of 256 bins. The square root
// uses 128 bins in each of two adjacent exponents. Round to nine bits.
const ESTIMATES: [[u16; 256]; 2] = {
    let mut table = [[0; 256]; 2];
    let mut index = 0;
    while index < 256 {
        let n = index as u32 + 256;
        table[0][index] = (((1 << 18) + n) / (2 * n + 1)) as u16;
        let midpoint = (n | 1) << 1;
        table[1][index / 2] = (((1u32 << 28) - 1) / midpoint).isqrt().div_ceil(2) as u16;
        table[1][128 + index / 2] =
            (((1u32 << 28) - 1) / (midpoint / 2)).isqrt().div_ceil(2) as u16;
        index += 1;
    }
    table
};

fn estimate<const FRAC: u32>(input: u64, root: bool, fpcr: u32, fpsr: &mut u32) -> u64 {
    let bias = if FRAC == 52 { 1023 } else { 127 };
    let inf = (2 * bias as u64 + 1) << FRAC;
    let sign_bit = inf + (1 << FRAC);
    let sign = input & sign_bit;
    let magnitude = input & (sign_bit - 1);
    if magnitude == 0 {
        *fpsr |= DIVIDE;
        return sign | inf;
    }
    if root && sign != 0 {
        *fpsr |= INVALID;
        return inf | (1 << (FRAC - 1));
    }
    if magnitude == inf {
        return sign;
    }
    let shift = (magnitude.leading_zeros() + FRAC).saturating_sub(63);
    let exponent = if shift == 0 {
        (magnitude >> FRAC) as i32
    } else {
        1 - shift as i32
    };
    let top = ((magnitude << shift) >> (FRAC - 8)) as u8;
    let (exp, index) = if root {
        (
            (3 * bias - 1 - exponent) / 2,
            (exponent as u8 & 1) << 7 | (top >> 1),
        )
    } else {
        (2 * bias - 1 - exponent, top)
    };
    if exp > 2 * bias {
        *fpsr |= OVERFLOW | INEXACT;
        let infinity = match fpcr >> 22 & 3 {
            0 => true,
            1 => sign == 0,
            2 => sign != 0,
            _ => false,
        };
        return sign | (inf - u64::from(!infinity));
    }
    let mantissa = u64::from(ESTIMATES[root as usize][index as usize]) << (FRAC - 8);
    if exp > 0 {
        sign | ((((exp - 1) as u64) << FRAC) + mantissa)
    } else if fpcr & (1 << 24) != 0 {
        *fpsr |= UNDERFLOW;
        sign
    } else {
        sign | (mantissa >> (1 - exp))
    }
}

fn round_away<const FRAC: u32>(value: u64) -> u64 {
    let bias = if FRAC == 52 { 1023 } else { 127 };
    let sign = (2 * u64::from(bias) + 2) << FRAC;
    let exponent = ((value & (sign - 1)) >> FRAC) as u32;
    if exponent >= bias + FRAC {
        return value;
    }
    if exponent < bias {
        return (value & sign)
            | if exponent + 1 == bias {
                u64::from(bias) << FRAC
            } else {
                0
            };
    }
    let unit = 1 << (bias + FRAC - exponent);
    (value + unit / 2) & !(unit - 1)
}

fn step<const FRAC: u32>(mut a: u64, mut b: u64, root: bool) -> u64 {
    // Halve the larger factor exactly, before the fused operation can overflow.
    // If both are tiny the product only affects the direction of rounding.
    if root {
        let unit = 1 << FRAC;
        let mask = if FRAC == 52 {
            i64::MAX as u64
        } else {
            i32::MAX as u64
        };
        let larger = if a & mask > b & mask { &mut a } else { &mut b };
        let magnitude = *larger & mask;
        if (2 * unit..=mask - unit).contains(&magnitude) {
            *larger -= unit;
        }
    }
    if FRAC == 52 {
        let (x, y) = (f64::from_bits(a), f64::from_bits(b));
        x.mul_add(y, if root { 1.5 } else { 2.0 }).to_bits()
    } else {
        let (x, y) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
        u64::from(x.mul_add(y, if root { 1.5 } else { 2.0 }).to_bits())
    }
}

extern "C" fn compute<const FRAC: u32>(ptr: *mut u8, word: u64, extrema: u64) -> u64 {
    // SAFETY: The generated call supplies the current vCPU's live State.
    let state = unsafe { &mut *ptr.cast::<State>() };
    let i = Insn(word as u32);
    let width = if FRAC == 52 { 64 } else { 32 };
    let lanes = if i.bit(28) {
        1
    } else {
        (64 << i.field(30, 1)) / width
    };
    let sign = 1u64 << (width - 1);
    let mask = sign - 1;
    let inf = mask << FRAC & mask;
    let quiet = 1 << (FRAC - 1);
    let extrema = extrema != 0;
    let scalar = i.0 >> 24 == 0x1e;
    let minimum = if scalar { i.bit(12) } else { i.bit(23) };
    let number = if scalar { i.bit(13) } else { !i.bit(12) };
    let binary = i.bit(10) || extrema;
    let round = i.0 & 0xffbf_fc00 == 0x1e26_4000 || !binary && !i.bit(23);
    let lane = |reg: u32, n: u32| (state.v[reg as usize] >> (n * width)) as u64 & (sign | mask);
    let mut apply = |a: u64, b: u64| {
        if !binary && i.field(12, 4) == 12 {
            // Unsigned fixed-point input uses the same midpoint tables.
            let root = i.bit(29);
            let top = (a >> 23) as usize;
            let index = match (root, top) {
                (true, 128..=255) => top,
                (true, 256..) => (top - 256) / 2,
                (false, 256..) => top - 256,
                _ => return u64::from(u32::MAX),
            };
            return u64::from(ESTIMATES[root as usize][index]) << 23;
        }
        let mut input = |value: u64| {
            if state.fpcr & (1 << 24) != 0 && (1..1 << FRAC).contains(&(value & mask)) {
                state.fpsr |= DENORMAL;
                value & sign
            } else {
                value
            }
        };
        let mut a = input(a);
        let b = input(b);
        if binary && !extrema {
            a ^= sign;
        }
        let (x, y) = (a & mask, b & mask);
        if x > inf || y > inf {
            let signaling = |v: u64| v > inf && v & quiet == 0;
            if signaling(x) || signaling(y) {
                state.fpsr |= INVALID;
            }
            if extrema && number && x <= inf && y >= inf + quiet {
                a
            } else if extrema && number && y <= inf && x >= inf + quiet {
                b
            } else if state.fpcr & (1 << 25) != 0 {
                inf | quiet
            } else if signaling(x) || (x > inf && !signaling(y)) {
                a | quiet
            } else {
                b | quiet
            }
        } else if extrema {
            // This ordering also selects -0 for minimum and +0 for maximum.
            let key = |v: u64| if v & sign == 0 { v | sign } else { !v & mask };
            if (key(a) < key(b)) == minimum { a } else { b }
        } else if round {
            round_away::<FRAC>(a)
        } else if !binary && i.bit(13) {
            (a & sign) | (inf ^ (a & inf).max(1 << FRAC))
        } else if !binary {
            estimate::<FRAC>(a, i.bit(29), state.fpcr, &mut state.fpsr)
        } else if (x == inf && y == 0) || (y == inf && x == 0) {
            let two = sign >> 1;
            if i.bit(23) { two - quiet } else { two }
        } else {
            step::<FRAC>(a, b, i.bit(23))
        }
    };
    let paired = extrema && i.bit(29);
    let output = if paired && !i.bit(10) {
        // The reduction tree matters when a signaling NaN becomes quiet.
        let lo = apply(lane(i.rn(), 0), lane(i.rn(), 1));
        u128::from(if lanes == 1 {
            lo
        } else {
            let hi = apply(lane(i.rn(), 2), lane(i.rn(), 3));
            apply(lo, hi)
        })
    } else {
        let mut output = 0;
        for n in 0..lanes {
            let result = if paired {
                let reg = if n < lanes / 2 { i.rn() } else { i.rm() };
                let at = n * 2 % lanes;
                apply(lane(reg, at), lane(reg, at + 1))
            } else {
                apply(lane(i.rn(), n), if binary { lane(i.rm(), n) } else { 0 })
            };
            output |= u128::from(result) << (n * width);
        }
        output
    };
    state.v[i.rd() as usize] = output;
    0
}

pub(super) fn lower(block: &mut Block, i: Insn, extrema: bool) {
    let helper = if i.bit(22) {
        compute::<52>
    } else {
        compute::<23>
    };
    let word = block.constant(Type::I64, u64::from(i.0));
    let extrema = block.constant(Type::I64, u64::from(extrema));
    block.call(helper, word, extrema);
}
