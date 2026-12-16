use std::ffi::CStr;

/// The attachments a clear writes: flag bits 1, 2 and 4 select color, depth
/// and stencil, and `rectangles` follow the five command words.
pub struct ClearPlan {
    pub flags: u32,
    pub stencil: u32,
    pub depth: f32,
    pub rectangles: u32,
}

/// Validates a clear command against the `color` target's size and, for depth
/// or stencil, the `attachment`'s; an unbound one is `[0, 0]`.
pub fn clear(color: [u32; 2], attachment: [u32; 2], w: &[u32]) -> Result<ClearPlan, &'static CStr> {
    if !(5..=261).contains(&w.len()) || !(w.len() - 5).is_multiple_of(4) {
        return Err(c"invalid clear command length");
    }
    let flags = w[1] & 7;
    let colorfill = w[1] & 8 != 0;
    if flags == 0 || w[1] & !15 != 0 || colorfill && flags & 1 == 0 {
        return Err(c"invalid clear flags");
    }
    let depth = f32::from_bits(w[3]);
    let size = if flags & 6 != 0 {
        if attachment.contains(&0)
            || flags & 1 != 0
                && (color.contains(&0)
                    || color
                        .iter()
                        .zip(attachment)
                        .any(|(&color, attachment)| color > attachment))
        {
            return Err(c"invalid clear attachments");
        }
        if !depth.is_finite() || !(0.0..=1.0).contains(&depth) || w[4] > 255 {
            return Err(c"invalid depth or stencil clear value");
        }
        if flags & 1 != 0 { color } else { attachment }
    } else {
        if color.contains(&0) {
            return Err(c"color target missing");
        }
        color
    };
    let mut work = 0;
    for r in w[5..].as_chunks::<4>().0 {
        work += u64::from(r[2]) * u64::from(r[3]);
        if r[2] == 0
            || r[3] == 0
            || u64::from(r[0]) + u64::from(r[2]) > u64::from(size[0])
            || u64::from(r[1]) + u64::from(r[3]) > u64::from(size[1])
            || work > u64::from(crate::mips::DIMENSION).pow(2)
        {
            return Err(c"clear rectangle outside target");
        }
    }
    Ok(ClearPlan {
        flags,
        stencil: w[4],
        depth,
        rectangles: ((w.len() - 5) / 4) as u32,
    })
}
