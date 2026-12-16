#![forbid(unsafe_code)]
use std::ffi::CStr;
use zerocopy::{FromBytes, Immutable, IntoBytes};

pub const SCREENS: usize = 8;
pub const DIMENSION: u32 = 8192;

pub fn framebuffer_bytes(width: u32, height: u32, stride: u32) -> Option<u64> {
    if !(1..=DIMENSION).contains(&width)
        || !(1..=DIMENSION).contains(&height)
        || u64::from(stride) < u64::from(width) * 4
    {
        return None;
    }
    Some(u64::from(stride) * u64::from(height))
}

pub fn resident_bytes(definitions: &[Definition]) -> Option<u64> {
    if definitions.len() > SCREENS {
        return None;
    }
    let mut bytes = 0;
    let mut backing = [[0u64; 2]; SCREENS];
    let mut count = 0;
    for d in definitions.iter().filter(|d| d.width != 0) {
        let base = framebuffer_bytes(d.width, d.height, d.width.checked_mul(4)?)?;
        bytes += base * if d.flags & (8 | 16) != 0 { 2 } else { 1 };
        if d.size >= 40 && d.flags & 8 == 0 {
            backing[count] = [
                u64::from(d.offset),
                u64::from(d.offset)
                    + (u64::from(d.pitch) * u64::from(d.height)).next_multiple_of(4096),
            ];
            count += 1;
        }
    }
    backing[..count].sort_unstable();
    let mut end = 0;
    for [first, last] in &backing[..count] {
        bytes += last.saturating_sub(end.max(*first));
        end = end.max(*last);
    }
    Some(bytes)
}

#[repr(C)]
#[derive(Clone, Copy, Default, FromBytes, IntoBytes, Immutable)]
pub struct Definition {
    pub size: u32,
    pub id: u32,
    pub flags: u32,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub gmr: u32,
    pub offset: u32,
    pub pitch: u32,
    pub clones: u32,
}

impl Definition {
    pub fn validate(&self, vram: u64) -> Result<(), &'static CStr> {
        if !matches!(self.size, 28 | 40 | 44)
            || self.id >= SCREENS as u32
            || self.flags & 1 == 0
            || self.flags & !31 != 0
            || !(1..=DIMENSION).contains(&self.width)
            || !(1..=DIMENSION).contains(&self.height)
        {
            return Err(c"invalid Screen Object size, ID, flags or dimensions");
        }
        if self.flags & 8 == 0 && self.size >= 40 {
            let bytes = u64::from(self.pitch) * u64::from(self.height);
            let rounded = bytes.div_ceil(4096) * 4096;
            if self.gmr != 0xffff_fffe
                || !self.offset.is_multiple_of(4096)
                || u64::from(self.pitch) < u64::from(self.width) * 4
                || u64::from(self.offset) > vram
                || rounded > vram - u64::from(self.offset)
            {
                return Err(c"Screen Object backing store exceeds aligned GFB allocation");
            }
        }
        Ok(())
    }
}

pub fn decode(w: &[u32], vram: u64) -> Result<Definition, &'static CStr> {
    if !matches!(w.len(), 7 | 10 | 11) || w[0] as usize != w.len() * 4 {
        return Err(c"invalid Screen Object payload length");
    }
    let mut d = Definition {
        size: w[0],
        id: w[1],
        flags: w[2],
        width: w[3],
        height: w[4],
        x: w[5] as i32,
        y: w[6] as i32,
        ..Definition::default()
    };
    if w.len() >= 10 {
        d.gmr = w[7];
        d.offset = w[8];
        d.pitch = w[9];
    }
    if w.len() == 11 {
        d.clones = w[10];
    }
    d.validate(vram)?;
    Ok(d)
}

#[repr(C)]
pub struct Update {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Update {
    pub fn clipped(self, width: u32, height: u32) -> Self {
        let x = self.x.min(width);
        let y = self.y.min(height);
        Self {
            x,
            y,
            width: self.width.min(width - x),
            height: self.height.min(height - y),
        }
    }
}
