//! D32 keeps raw words alongside an ordered float encoding. Float32 fragment
//! depths reach only UNORM32 rounding endpoints; intervening words share a
//! comparison class, but retain their original bytes until a depth write.
// Normal floats in [2^-18, 1] hold every comparison class without denormals.
const BASE: u32 = 0x36800000;

pub mod planes;

pub(crate) fn quantize(value: f32, ceiling: bool) -> u32 {
    if value.is_nan() || value <= 0. {
        return 0;
    }
    if value >= 1. {
        return u32::MAX;
    }
    let bits = value.to_bits();
    let shift = 150 - ((bits >> 23) & 255);
    if shift >= 64 {
        return u32::from(ceiling);
    }
    // The 56-bit product can round incorrectly even in binary64.
    let product = u64::from((bits & 0x7fffff) | 0x800000) * u64::from(u32::MAX);
    let remainder = product & ((1u64 << shift) - 1);
    (product >> shift) as u32
        + u32::from(if ceiling {
            remainder != 0
        } else {
            remainder >= 1u64 << (shift - 1)
        })
}

pub(crate) fn encode(word: u32) -> f32 {
    // Small words have distinct classes. Higher bins alternate endpoints and
    // open intervals; above half, rounding endpoints end in 0xff.
    let rank = if word < 1 << 25 {
        word
    } else if word < 1 << 31 {
        let bin = 31 - word.leading_zeros();
        let shift = bin - 23;
        ((bin - 23) << 24)
            | (((word - (1 << bin)) >> shift) << 1)
            | u32::from(word & ((1 << shift) - 1) != 0)
    } else if word == 1 << 31 {
        0x8000000
    } else {
        let endpoint = word & 255 == 255;
        let index = ((word - (1 << 31)) >> 8) + u32::from(endpoint);
        0x8000000 + 2 * index + u32::from(!endpoint)
    };
    f32::from_bits(BASE + rank)
}

pub(crate) fn merge(code: u32, original: u32) -> Option<u32> {
    if code == encode(original).to_bits() {
        return Some(original);
    }
    let rank = code.checked_sub(BASE)?;
    if rank > 0x9000000 || rank > 1 << 25 && rank & 1 != 0 {
        return None;
    }
    Some(if rank <= 1 << 25 {
        rank
    } else if rank <= 0x8000000 {
        let bin = (rank - 1) >> 24;
        let index = (rank - (bin << 24)) >> 1;
        (1 << (bin + 23)) + (index << bin)
    } else {
        let index = (rank - 0x8000000) >> 1;
        (index << 8).wrapping_add(1 << 31).wrapping_sub(1)
    })
}
