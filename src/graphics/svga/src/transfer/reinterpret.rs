//! D3D10.1 conversions preserve encoded bits, with texel/block coordinates per side.
use super::{BYTE_BUDGET, Layout, Plan, RECTS, Rect, block_extent};
use std::ffi::CStr;
use thufur_driver_protocol::allocation::resource;

pub fn convert_plan(
    w: &[u32; 16],
    source: &Layout,
    target: &Layout,
) -> Result<Plan, &'static CStr> {
    let blocks = resource::conversion_blocks(source.format, target.format)
        .ok_or(c"CONVERT requires a supported integer/encoded format pair")?;
    let layouts = [source, target];
    let boxes = [&w[10..16], &w[2..8]];
    let mut extents = [[0; 3]; 2];
    let mut strides = [0; 2];
    let mut slices = [0; 2];
    let mut offsets = [0; 2];
    for i in 0..2 {
        let (layout, b, block) = (layouts[i], boxes[i], blocks[i]);
        if layout.image_width == 0
            || layout.image_width > crate::mips::DIMENSION
            || layout.image_height == 0
            || layout.image_height > crate::mips::DIMENSION
            || !(1..=crate::mips::VOLUME_EXTENT).contains(&layout.image_depth)
            || resource::compressed_bytes(layout.format)
                .or_else(|| resource::texel_bytes(layout.format))
                != Some(layout.unit)
        {
            return Err(c"invalid CONVERT image layout");
        }
        let dimensions = [layout.image_width, layout.image_height, layout.image_depth];
        if (0..3).any(|axis| {
            b[axis + 3] == 0
                || u64::from(b[axis]) + u64::from(b[axis + 3]) > u64::from(dimensions[axis])
        }) || (0..2).any(|axis| {
            !b[axis].is_multiple_of(block)
                || !block_extent(b[axis], b[axis + 3], dimensions[axis], block)
        }) {
            return Err(c"CONVERT box exceeds its image or compression blocks");
        }
        strides[i] = layout.image_width.div_ceil(block) * layout.unit;
        slices[i] = u64::from(strides[i]) * u64::from(layout.image_height.div_ceil(block));
        if slices[i] * u64::from(layout.image_depth) > BYTE_BUDGET {
            return Err(c"CONVERT image byte budget exceeded");
        }
        offsets[i] = u64::from(b[2]) * slices[i]
            + u64::from(b[1] / block) * u64::from(strides[i])
            + u64::from(b[0] / block) * u64::from(layout.unit);
        extents[i] = [b[3].div_ceil(block), b[4].div_ceil(block), b[5]];
    }
    if source.unit != target.unit || extents[0] != extents[1] {
        return Err(c"CONVERT boxes must contain the same encoded elements");
    }
    let [width, rows, depth] = extents[0];
    let mut rects = [Rect::default(); RECTS];
    rects[0] = Rect {
        surface_offset: offsets[0],
        peer_offset: offsets[1],
        row_bytes: width * source.unit,
        rows,
        depth,
    };
    Ok(Plan {
        total: u64::from(width) * u64::from(rows) * u64::from(depth) * u64::from(source.unit),
        surface_stride: strides[0],
        peer_stride: strides[1],
        surface_slice: slices[0],
        peer_slice: slices[1],
        rects,
    })
}
