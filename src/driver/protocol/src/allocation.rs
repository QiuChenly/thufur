//! Driver-private allocation metadata; not a v1 device packet or register.
use crate::{registers::PAGE_BYTES, wide, word};
pub mod resource;

pub const BYTES: usize = 36;
pub const CPU_VISIBLE: u32 = 1;
pub const PRIMARY: u32 = 2;
/// Only the GPU touches it, so it may live in the device's own layout.
pub const PLACEABLE: u32 = 4;
/// Only the CPU and Present touch it, so it lives in cached aperture pages.
pub const SYSTEM: u32 = 8;
pub const RESOURCE_BYTES: u32 = 1 << 31;

pub fn resource_limit(graphics: u64) -> u32 {
    (graphics / 4).clamp(128 << 20, u64::from(RESOURCE_BYTES)) as u32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Description {
    pub flags: u32,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub pitch: u32,
    pub refresh_numerator: u32,
    pub refresh_denominator: u32,
}

pub fn pixel_bytes(format: u32) -> Option<u32> {
    match format {
        21 | 22 | 31 | 32 | 33 | 34 | 35 => Some(4),
        23 | 24 | 25 | 26 | 30 | 40 | 51 => Some(2),
        28 | 41 | 50 | 52 => Some(1),
        _ => None,
    }
}

impl Description {
    pub fn surface(width: u32, height: u32, format: u32, flags: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let row = width.checked_mul(pixel_bytes(format)?)?;
        let alignment = if flags & PRIMARY != 0 { 256 } else { 4 };
        let pitch = row.checked_add(alignment - 1)? & !(alignment - 1);
        Some(Self {
            flags,
            bytes: u64::from(pitch) * u64::from(height),
            width,
            height,
            format,
            pitch,
            ..Self::default()
        })
    }

    pub fn size(self, segment: u64) -> Option<u64> {
        if self.flags & !(CPU_VISIBLE | PRIMARY | PLACEABLE | SYSTEM) != 0
            || self.flags & SYSTEM != 0
                && self.flags & (CPU_VISIBLE | PRIMARY | PLACEABLE) != CPU_VISIBLE
            || self.bytes == 0
            || self.bytes > u64::from(resource_limit(segment))
            || self.flags & PRIMARY == 0 && (self.refresh_numerator | self.refresh_denominator) != 0
            || self.flags & PRIMARY != 0 && self.flags & CPU_VISIBLE == 0
            || self.flags & PRIMARY != 0
                && (self.pitch & 255 != 0 || ![21, 22, 32].contains(&self.format))
            || self.refresh_numerator != 0 && self.refresh_denominator == 0
        {
            return None;
        }
        if self.width == 0 {
            if self.height | self.format | self.pitch != 0 || self.flags & PRIMARY != 0 {
                return None;
            }
        } else {
            let row = self.width.checked_mul(pixel_bytes(self.format)?)?;
            if self.height == 0
                || self.pitch < row
                || self.pitch & 3 != 0
                || self.bytes != u64::from(self.pitch) * u64::from(self.height)
            {
                return None;
            }
        }
        self.bytes
            .checked_add(PAGE_BYTES - 1)
            .map(|bytes| bytes & !(PAGE_BYTES - 1))
            .filter(|&bytes| bytes <= segment)
    }

    pub fn encode(self) -> [u8; BYTES] {
        let mut output = [0; BYTES];
        output[..4].copy_from_slice(&self.flags.to_le_bytes());
        output[4..12].copy_from_slice(&self.bytes.to_le_bytes());
        for (at, value) in [
            self.width,
            self.height,
            self.format,
            self.pitch,
            self.refresh_numerator,
            self.refresh_denominator,
        ]
        .into_iter()
        .enumerate()
        {
            output[12 + at * 4..16 + at * 4].copy_from_slice(&value.to_le_bytes());
        }
        output
    }

    pub fn decode(input: &[u8], segment: u64) -> Option<Self> {
        if input.len() != BYTES {
            return None;
        }
        let value = Self {
            flags: word(input, 0),
            bytes: wide(input, 4),
            width: word(input, 12),
            height: word(input, 16),
            format: word(input, 20),
            pitch: word(input, 24),
            refresh_numerator: word(input, 28),
            refresh_denominator: word(input, 32),
        };
        value.size(segment)?;
        Some(value)
    }
}
