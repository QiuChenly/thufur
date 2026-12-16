pub(crate) const VERTEX_ID: u32 = 0x200;

pub fn size(format: u32) -> u32 {
    match format {
        0..=3 => (format + 1) * 4,
        4..=6 | 8 | 9 | 11 | 13..=15 => 4,
        7 | 10 | 12 | 16 => 8,
        // X8R8G8B8 has three channels in a four-byte element.
        0x101 => 4,
        VERTEX_ID => 4,
        0x100..=0x1ff
            if crate::pixels::texel_type(format & 255) != 0
                || matches!(
                    format & 255,
                    33 | 66 | 84 | 88 | 90 | 93 | 95 | 126 | 127 | 132
                ) =>
        {
            crate::pixels::texel_unit(format & 255)
        }
        _ => 0,
    }
}

pub(crate) fn half(bits: u16) -> f32 {
    let bits = u32::from(bits);
    let exponent = (bits >> 10) & 31;
    let mantissa = bits & 1023;
    let magnitude = if exponent == 0 {
        (mantissa as f32 / 16777216.).to_bits()
    } else if exponent == 31 {
        0x7f800000 | (mantissa << 13)
    } else {
        ((exponent + 112) << 23) | (mantissa << 13)
    };
    f32::from_bits(((bits & 0x8000) << 16) | magnitude)
}

fn decode(data: &[u8], format: u32) -> Result<([f32; 4], usize), i32> {
    let bytes = size(format) as usize;
    if bytes == 0 || data.len() != bytes {
        return Err(0);
    }
    let mut value = [0.; 4];
    let count = match format {
        0..=3 => {
            for (i, component) in data.as_chunks::<4>().0.iter().enumerate() {
                let bits = u32::from_le_bytes(*component);
                value[i] = f32::from_bits(bits);
            }
            format as usize + 1
        }
        4 => {
            for (i, j) in [2, 1, 0, 3].into_iter().enumerate() {
                value[i] = f32::from(data[j]) / 255.;
            }
            4
        }
        5 | 8 => {
            for i in 0..4 {
                value[i] = f32::from(data[i]) / if format == 8 { 255. } else { 1. };
            }
            4
        }
        6 | 7 | 9..=12 => {
            for (i, component) in data.as_chunks::<2>().0.iter().enumerate() {
                let bits = u16::from_le_bytes(*component);
                value[i] = match format {
                    11 | 12 => f32::from(bits) / 65535.,
                    9 | 10 => (f32::from(bits as i16) / 32767.).max(-1.),
                    _ => f32::from(bits as i16),
                };
            }
            bytes / 2
        }
        13 | 14 => {
            let bits = u32::from_le_bytes(data.try_into().unwrap());
            for (i, component) in value[..3].iter_mut().enumerate() {
                *component = if format == 13 {
                    ((bits >> (10 * i)) & 1023) as f32
                } else {
                    (((bits << (22 - 10 * i)) as i32 >> 22) as f32 / 511.).max(-1.)
                };
            }
            3
        }
        15 | 16 => {
            for (i, component) in data.as_chunks::<2>().0.iter().enumerate() {
                value[i] = half(u16::from_le_bytes(*component));
            }
            bytes / 2
        }
        0x100..=0x1ff => {
            let format = format & 255;
            value = if crate::pixels::texel_type(format) != 0 {
                crate::pixels::integer::decode(data, format).map(f32::from_bits)
            } else {
                crate::pixels::color_decode(data, format)
            };
            let count = if let Some((n, _, _)) = crate::pixels::integer::layout(format) {
                n
            } else {
                match format {
                    33 | 88 | 90 | 93 | 95 => 1,
                    84 | 132 => 2,
                    1 | 66 => 3,
                    _ => 4,
                }
            };
            value[count..].fill(0.);
            count
        }
        _ => return Err(0),
    };
    Ok((value, count))
}

pub(crate) fn fetch(
    buffer: &[u8],
    format: u32,
    offset: u32,
    stride: u32,
    index: i64,
) -> Result<([f32; 4], usize), i32> {
    if format == VERTEX_ID && offset == 0 && stride == 0 {
        return u32::try_from(index)
            .map(|value| ([f32::from_bits(value), 0., 0., 0.], 1))
            .map_err(|_| 0);
    }
    if index < 0 {
        return Err(0);
    }
    // Zero stride selects a constant attribute, even for a large index.
    let start = if stride == 0 {
        offset as usize
    } else {
        usize::try_from(index)
            .ok()
            .and_then(|i| i.checked_mul(stride as usize))
            .and_then(|i| i.checked_add(offset as usize))
            .ok_or(0)?
    };
    let end = start.checked_add(size(format) as usize).ok_or(0)?;
    decode(buffer.get(start..end).ok_or(0)?, format)
}

/// D3D IA addressing wraps at 32 bits. An unbound input returns all zeroes;
/// a bound out-of-range element retains defaults for absent format channels.
pub(crate) fn fetch_dx(
    buffer: &[u8],
    format: u32,
    offset: u32,
    stride: u32,
    index: i64,
) -> Result<([f32; 4], usize), i32> {
    if format == VERTEX_ID {
        return fetch(buffer, format, offset, stride, i64::from(index as u32));
    }
    let bytes = size(format) as usize;
    if bytes == 0 {
        return Err(0);
    }
    if buffer.is_empty() {
        return Ok(([0.; 4], 4));
    }
    let start = offset.wrapping_add(stride.wrapping_mul(index as u32));
    let data = (start >= offset)
        .then(|| buffer.get(start as usize..start as usize + bytes))
        .flatten();
    // The existing decoder defines the channel count and integer defaults.
    decode(data.unwrap_or(&[0; 16][..bytes]), format)
}
