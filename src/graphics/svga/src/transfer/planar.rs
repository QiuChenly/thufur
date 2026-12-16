use super::{BYTE_BUDGET, Layout, Plan, RECTS, Rect, Stretch, block_extent, copy_plan, plan};
use std::ffi::CStr;

pub fn transfer_planes(boxes: &[u32], layout: &Layout) -> Result<[Plan; 3], &'static CStr> {
    if !super::video::is_planar(layout.format) {
        let plan = plan(boxes, layout)?;
        return Ok([plan; 3]);
    }
    if layout.dma != 1
        || layout.unit != 1
        || layout.image_depth != 1
        || !(1..=crate::mips::DIMENSION).contains(&layout.image_width)
        || !(1..=crate::mips::DIMENSION).contains(&layout.image_height)
    {
        return Err(c"invalid planar YUV transfer layout");
    }
    if boxes.is_empty() || boxes.len() > RECTS * 9 || !boxes.len().is_multiple_of(9) {
        return Err(c"invalid transfer command length");
    }
    let stride = layout.image_width.div_ceil(2) * 2;
    let height = layout.image_height.div_ceil(2) * 2;
    let pitch = if layout.pitch == 0 {
        stride
    } else {
        layout.pitch
    };
    if layout.format == 121 && pitch % 2 != 0 {
        return Err(c"YV12 requires an even luma pitch");
    }
    let count = if layout.format == 121 { 3 } else { 2 };
    let mut planes = [Plan {
        total: 0,
        surface_stride: stride,
        peer_stride: pitch,
        surface_slice: 0,
        peer_slice: 0,
        rects: [Rect::default(); RECTS],
    }; 3];
    for (i, b) in boxes.as_chunks::<9>().0.iter().enumerate() {
        if b[2] != 0
            || b[5] != 1
            || b[8] != 0
            || b[3] == 0
            || b[4] == 0
            || u64::from(b[0]) + u64::from(b[3]) > u64::from(layout.image_width)
            || u64::from(b[1]) + u64::from(b[4]) > u64::from(layout.image_height)
        {
            return Err(c"planar YUV DMA box exceeds surface dimensions");
        }
        if [b[0], b[1], b[6], b[7]].iter().any(|v| v % 2 != 0)
            || !block_extent(b[0], b[3], layout.image_width, 2)
            || !block_extent(b[1], b[4], layout.image_height, 2)
        {
            return Err(c"planar YUV DMA box is not chroma aligned");
        }
        let columns = b[3].div_ceil(2) * 2;
        let rows = b[4].div_ceil(2) * 2;
        if pitch < stride
            || u64::from(b[6]) + u64::from(columns) > u64::from(pitch)
            || u64::from(b[7]) + u64::from(rows) > u64::from(height)
        {
            return Err(c"planar YUV DMA box exceeds guest pitch or plane height");
        }
        // Padded Y rows precede interleaved UV (NV12) or half-pitch V/U (YV12).
        // A box at an odd image edge includes the rest of its 2x2 block.
        for (plane, output) in planes[..count].iter_mut().enumerate() {
            let divisor = if plane == 0 { 1 } else { 2 };
            let horizontal = if plane != 0 && layout.format == 121 {
                2
            } else {
                1
            };
            let surface_pitch = stride / horizontal;
            let peer_pitch = pitch / horizontal;
            let base = |pitch: u32| {
                if plane == 0 {
                    0
                } else {
                    u64::from(pitch) * u64::from(height)
                        + if plane == 2 {
                            u64::from(pitch / 2) * u64::from(height / 2)
                        } else {
                            0
                        }
                }
            };
            let peer_offset = base(pitch)
                + u64::from(b[7] / divisor) * u64::from(peer_pitch)
                + u64::from(b[6] / horizontal);
            let rows = rows / divisor;
            let columns = columns / horizontal;
            if peer_offset + u64::from(rows - 1) * u64::from(peer_pitch) + u64::from(columns)
                > u64::from(layout.limit)
            {
                return Err(c"planar DMA exceeds maximumOffset");
            }
            output.surface_stride = surface_pitch;
            output.peer_stride = peer_pitch;
            output.rects[i] = Rect {
                surface_offset: base(stride)
                    + u64::from(b[1] / divisor) * u64::from(surface_pitch)
                    + u64::from(b[0] / horizontal),
                peer_offset: u64::from(layout.guest_offset) + peer_offset,
                row_bytes: columns,
                rows,
                depth: 1,
            };
            output.total += u64::from(columns) * u64::from(rows);
        }
        if planes.iter().map(|p| p.total).sum::<u64>() > BYTE_BUDGET {
            return Err(c"invalid transfer dimensions or byte budget");
        }
    }
    Ok(planes)
}

pub(super) struct StretchPlane {
    pub source: Layout,
    pub target: Layout,
    pub blit: Stretch,
    pub offset: [usize; 2],
}

pub(super) fn stretch_images(
    source: &Layout,
    target: &Layout,
    blit: &Stretch,
) -> Result<[StretchPlane; 3], &'static CStr> {
    for (image, b) in [(source, &blit.src), (target, &blit.dst)] {
        if b.x % 2 != 0
            || b.y % 2 != 0
            || !block_extent(b.x, b.width, image.image_width, 2)
            || !block_extent(b.y, b.height, image.image_height, 2)
        {
            return Err(c"planar YUV STRETCHBLT box is not chroma aligned");
        }
    }
    Ok(std::array::from_fn(|plane| {
        let divisor = if plane == 0 { 1 } else { 2 };
        let layout = |image: &Layout| Layout {
            image_width: image.image_width.div_ceil(2) * 2 / divisor,
            image_height: image.image_height.div_ceil(2) * 2 / divisor,
            image_depth: 1,
            format: if plane != 0 && image.format == 44 {
                14
            } else {
                11
            },
            unit: if plane != 0 && image.format == 44 {
                2
            } else {
                1
            },
            ..Layout::default()
        };
        let region = |b: super::stretch::StretchBox| super::stretch::StretchBox {
            x: b.x / divisor,
            y: b.y / divisor,
            width: b.width.div_ceil(divisor),
            height: b.height.div_ceil(divisor),
            ..b
        };
        let offset = |image: &Layout| {
            if plane == 0 {
                0
            } else {
                (image.image_width.div_ceil(2)
                    * image.image_height.div_ceil(2)
                    * if plane == 2 { 5 } else { 4 }) as usize
            }
        };
        StretchPlane {
            source: layout(source),
            target: layout(target),
            blit: Stretch {
                src: region(blit.src),
                dst: region(blit.dst),
                ..*blit
            },
            offset: [offset(source), offset(target)],
        }
    }))
}

pub fn copy_planes(
    w: &[u32],
    source: &Layout,
    target: &Layout,
) -> Result<[Plan; 3], &'static CStr> {
    if !super::video::is_planar(source.format) && !super::video::is_planar(target.format) {
        let plan = copy_plan(w, source, target)?;
        return Ok([plan; 3]);
    }
    if source.format != target.format {
        return Err(c"COPY requires compatible planar formats");
    }
    if source.image_depth != 1 || target.image_depth != 1 || source.unit != 1 || target.unit != 1 {
        return Err(c"planar YUV COPY requires single-plane-depth byte storage");
    }
    let mut y = copy_plan(
        w,
        &Layout {
            format: 11,
            ..*source
        },
        &Layout {
            format: 11,
            ..*target
        },
    )?;
    y.surface_stride = source.image_width.div_ceil(2) * 2;
    y.peer_stride = target.image_width.div_ceil(2) * 2;
    y.surface_slice = u64::from(y.surface_stride) * u64::from(source.image_height.div_ceil(2) * 2);
    y.peer_slice = u64::from(y.peer_stride) * u64::from(target.image_height.div_ceil(2) * 2);
    let count = if source.format == 121 { 3 } else { 2 };
    let mut planes = [y; 3];
    for (plane, p) in planes.iter_mut().enumerate().skip(1) {
        p.total = 0;
        if plane < count && source.format == 121 {
            p.surface_stride /= 2;
            p.peer_stride /= 2;
        }
    }
    for (i, b) in w[6..].as_chunks::<9>().0.iter().enumerate() {
        if [b[0], b[1], b[6], b[7]].iter().any(|v| v % 2 != 0)
            || !block_extent(b[0], b[3], target.image_width, 2)
            || !block_extent(b[1], b[4], target.image_height, 2)
            || !block_extent(b[6], b[3], source.image_width, 2)
            || !block_extent(b[7], b[4], source.image_height, 2)
        {
            return Err(c"planar COPY box is not chroma aligned");
        }
        planes[0].rects[i].surface_offset =
            u64::from(b[7]) * u64::from(y.surface_stride) + u64::from(b[6]);
        planes[0].rects[i].peer_offset =
            u64::from(b[1]) * u64::from(y.peer_stride) + u64::from(b[0]);
        for (plane, p) in planes[1..count].iter_mut().enumerate() {
            let horizontal = if source.format == 121 { 2 } else { 1 };
            p.rects[i] = Rect {
                surface_offset: y.surface_slice
                    + if plane == 1 { y.surface_slice / 4 } else { 0 }
                    + u64::from(b[7] / 2) * u64::from(p.surface_stride)
                    + u64::from(b[6] / horizontal),
                peer_offset: y.peer_slice
                    + if plane == 1 { y.peer_slice / 4 } else { 0 }
                    + u64::from(b[1] / 2) * u64::from(p.peer_stride)
                    + u64::from(b[0] / horizontal),
                row_bytes: b[3].div_ceil(2) * 2 / horizontal,
                rows: b[4].div_ceil(2),
                depth: 1,
            };
            p.total += u64::from(p.rects[i].row_bytes) * u64::from(p.rects[i].rows);
        }
        if planes.iter().map(|p| p.total).sum::<u64>() > BYTE_BUDGET {
            return Err(c"COPY work byte budget exceeded");
        }
    }
    Ok(planes)
}
