//! Single-image YUV storage and limited-range BT.601 color conversion.
use super::{Layout, Stretch, block_extent};
use crate::pixels;
use std::{ffi::CStr, mem::MaybeUninit};

pub(super) fn is_video(format: u32) -> bool {
    matches!(format, 42..=44 | 121)
}

pub(super) fn is_planar(format: u32) -> bool {
    matches!(format, 44 | 121)
}

pub(super) fn validate(
    image: &Layout,
    b: &super::stretch::StretchBox,
) -> Result<(), &'static CStr> {
    let rows = if is_planar(image.format) { 2 } else { 1 };
    if !b.x.is_multiple_of(2)
        || !b.y.is_multiple_of(rows)
        || !block_extent(b.x, b.width, image.image_width, 2)
        || !block_extent(b.y, b.height, image.image_height, rows)
    {
        return Err(c"YUV STRETCHBLT box is not chroma aligned");
    }
    Ok(())
}

fn offsets(image: &Layout, x: usize, y: usize) -> [usize; 3] {
    let pairs = image.image_width.div_ceil(2) as usize;
    if is_planar(image.format) {
        let pitch = pairs * 2;
        let uv = pitch * image.image_height.div_ceil(2) as usize * 2 + y / 2 * pitch + x / 2 * 2;
        if image.format == 121 {
            let v = pitch * image.image_height.div_ceil(2) as usize * 2 + y / 2 * pairs + x / 2;
            let u = v + pairs * image.image_height.div_ceil(2) as usize;
            [y * pitch + x, u, v]
        } else {
            [y * pitch + x, uv, uv + 1]
        }
    } else {
        let start = (y * pairs + x / 2) * 4;
        if image.format == 42 {
            [start + 1 + x % 2 * 2, start, start + 2]
        } else {
            [start + x % 2 * 2, start + 1, start + 3]
        }
    }
}

pub(super) fn decode(source: &[u8], image: &Layout, x: usize, y: usize) -> [f64; 4] {
    let [y, u, v] = offsets(image, x, y).map(|i| f64::from(source[i]));
    let y = (y - 16.) / 219.;
    let u = (u - 128.) / 224.;
    let v = (v - 128.) / 224.;
    [
        y + 1.402 * v,
        y - 0.344136286 * u - 0.714136286 * v,
        y + 1.772 * u,
        1.,
    ]
    .map(|v| v.clamp(0., 1.))
}

fn encode(color: [f32; 4]) -> [f64; 3] {
    let [r, g, b, _] = color.map(|v| f64::from(v.clamp(0., 1.)));
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    [
        16. + 219. * y,
        128. + 224. * (b - y) / 1.772,
        128. + 224. * (r - y) / 1.402,
    ]
}

fn byte(value: f64) -> u8 {
    value.round().clamp(0., 255.) as u8
}

// Same-format scaling filters the original Y and UV grids independently;
// it must not round-trip through RGB or lose out-of-range YUV values.
pub(super) fn stretch(
    source: &[u8],
    output: &mut [MaybeUninit<u8>],
    from: &Layout,
    to: &Layout,
    b: &Stretch,
) {
    for channel in 0..3 {
        let dx = if channel == 0 { 1 } else { 2 };
        let dy = if channel != 0 && is_planar(from.format) {
            2
        } else {
            1
        };
        let target_dy = if channel != 0 && is_planar(to.format) {
            2
        } else {
            1
        };
        let width = b.dst.width.div_ceil(dx);
        let height = b.dst.height.div_ceil(target_dy);
        for y in 0..height {
            for x in 0..width {
                let value = pixels::sample_volume(
                    [
                        b.src.x / dx,
                        b.src.y / dy,
                        0,
                        b.src.width.div_ceil(dx),
                        b.src.height.div_ceil(dy),
                        1,
                    ]
                    .map(|v| v as usize),
                    [x, y, 0, width, height, 1],
                    b.filter == 1,
                    |x, y, _| {
                        [f64::from(
                            source[offsets(from, x * dx as usize, y * dy as usize)[channel]],
                        ); 4]
                    },
                )[0];
                let at = offsets(
                    to,
                    (b.dst.x + x * dx) as usize,
                    (b.dst.y + y * target_dy) as usize,
                )[channel];
                output[at].write(byte(value));
            }
        }
    }
    // The last partial packed pair includes its unused luma byte, as DMA/COPY do.
    if !is_planar(to.format) && !b.dst.width.is_multiple_of(2) {
        for y in 0..b.dst.height {
            let at = offsets(to, (b.dst.x + b.dst.width) as usize, (b.dst.y + y) as usize)[0];
            let sx = if !b.src.width.is_multiple_of(2)
                && b.src.width == b.dst.width
                && b.src.height == b.dst.height
            {
                b.src.x + b.src.width
            } else {
                b.src.x + b.src.width - 1
            } as usize;
            let sy = b.src.y + (2 * y + 1) * b.src.height / (2 * b.dst.height);
            output[at].write(source[offsets(from, sx, sy as usize)[0]]);
        }
    }
}

pub(super) fn write(
    output: &mut [MaybeUninit<u8>],
    to: &Layout,
    b: &Stretch,
    sample: impl Fn(u32, u32, u32) -> [f32; 4],
) {
    let rows = if is_planar(to.format) { 2 } else { 1 };
    for y in (0..b.dst.height).step_by(rows) {
        for x in (0..b.dst.width).step_by(2) {
            let mut chroma = [0.; 2];
            for j in 0..rows as u32 {
                for i in 0..2 {
                    let value = encode(sample(
                        (x + i).min(b.dst.width - 1),
                        (y + j).min(b.dst.height - 1),
                        0,
                    ));
                    let at = offsets(to, (b.dst.x + x + i) as usize, (b.dst.y + y + j) as usize);
                    output[at[0]].write(byte(value[0]));
                    chroma[0] += value[1];
                    chroma[1] += value[2];
                }
            }
            let at = offsets(to, (b.dst.x + x) as usize, (b.dst.y + y) as usize);
            for c in 0..2 {
                output[at[c + 1]].write(byte(chroma[c] / (rows * 2) as f64));
            }
        }
    }
}
