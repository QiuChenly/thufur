#![forbid(unsafe_code)]
const ROWS: u32 = 64;
const TRANSFER_BYTES: u32 = 8 * 1024 * 1024;

#[repr(C)]
#[derive(Default)]
pub struct TransferTile {
    pub region: [u32; 6],
    pub tiles: u32,
}

/// Paging yields between bounded raw transfers. Block/plane alignment applies
/// to tile origins; the final tile may end at an odd image edge.
pub fn transfer_tile(
    size: [u32; 3],
    unit: u32,
    alignment: u32,
    index: u32,
) -> Option<TransferTile> {
    let [width, height, depth] = size;
    let buffer = height == 1 && depth == 1 && unit == 1;
    let max_width = if buffer {
        crate::memory::RESOURCE_BYTES
    } else {
        crate::mips::DIMENSION
    };
    if width == 0
        || width > max_width
        || !(1..=crate::mips::DIMENSION).contains(&height)
        || !(1..=super::VOLUME_EXTENT).contains(&depth)
        || !matches!(unit, 1 | 2 | 4 | 8 | 12 | 16 | 32 | 64 | 128)
        || !matches!(alignment, 1 | 2 | 4)
    {
        return None;
    }
    let span = |extent: u32, maximum: u32| {
        if extent <= maximum {
            extent
        } else {
            maximum / alignment * alignment
        }
    };
    let w = span(width, TRANSFER_BYTES / unit);
    let h = span(height, TRANSFER_BYTES / unit / w);
    let d = depth.min(TRANSFER_BYTES / unit / w / h);
    let columns = width.div_ceil(w);
    let rows = height.div_ceil(h);
    let tiles = columns.checked_mul(rows)?.checked_mul(depth.div_ceil(d))?;
    if index >= tiles {
        return None;
    }
    let x = index % columns * w;
    let y = index / columns % rows * h;
    let z = index / columns / rows * d;
    Some(TransferTile {
        region: [
            x,
            y,
            z,
            w.min(width - x),
            h.min(height - y),
            d.min(depth - z),
        ],
        tiles,
    })
}

#[repr(C)]
pub struct Tile {
    pub source_width: u32,
    pub source_height: u32,
    pub target_width: u32,
    pub target_height: u32,
    pub source_y: u32,
    pub target_y: u32,
    pub rows: u32,
    pub source_rows: u32,
    pub source_stride: u32,
    pub source_slice_stride: u32,
    pub target_stride: u32,
    pub output_offset: u32,
    pub bytes: u32,
    pub unit: u32,
}

pub fn tile(width: u32, height: u32, unit: u32, filter: u32, y: u32) -> Option<Tile> {
    if !(1..=crate::mips::DIMENSION).contains(&width)
        || !(1..=crate::mips::DIMENSION).contains(&height)
        || !matches!(unit, 1 | 2 | 4 | 8 | 16)
        || !matches!(filter, 1 | 2)
    {
        return None;
    }
    let w = (width / 2).max(1);
    let h = (height / 2).max(1);
    if y >= h {
        return None;
    }
    let source_stride = (width * unit).next_multiple_of(256);
    let target_stride = (w * unit).next_multiple_of(256);
    let rows_per_tile = ((TRANSFER_BYTES - 2 * filter * source_stride)
        / (2 * filter * source_stride + target_stride))
        .clamp(1, ROWS);
    let rows = rows_per_tile.min(h - y);
    let center = |y| ((2 * y + 1) * height - if filter == 2 { h } else { 0 }) / (2 * h);
    let first = center(y);
    let last = (center(y + rows - 1) + u32::from(filter == 2)).min(height - 1);
    // Odd extents can make a later source span one row larger than the first.
    // Reserve the same bounded storage for every tile at this level.
    let source_slice_stride = source_stride * height.min(2 * rows_per_tile + 2);
    let output_offset = source_slice_stride * filter;
    Some(Tile {
        source_width: width,
        source_height: height,
        target_width: w,
        target_height: h,
        source_y: first,
        target_y: y,
        rows,
        source_rows: last - first + 1,
        source_stride,
        source_slice_stride,
        target_stride,
        output_offset,
        bytes: output_offset + target_stride * h.min(rows_per_tile),
        unit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_tiles_cover_large_buffers_odd_blocks_and_volume_slices() {
        for (size, unit, alignment) in [
            ([1 << 31, 1, 1], 1, 1),
            ([8191, 8191, 1], 16, 4),
            ([1024, 513, 3], 12, 1),
        ] {
            let first = transfer_tile(size, unit, alignment, 0).unwrap();
            let mut texels = 0;
            for index in 0..first.tiles {
                let t = transfer_tile(size, unit, alignment, index).unwrap();
                let [x, y, z, w, h, d] = t.region;
                assert_eq!(t.tiles, first.tiles);
                assert!(x + w <= size[0] && y + h <= size[1] && z + d <= size[2]);
                assert_eq!(x % alignment, 0);
                assert_eq!(y % alignment, 0);
                let n = u64::from(w) * u64::from(h) * u64::from(d);
                assert!(n * u64::from(unit) <= u64::from(TRANSFER_BYTES));
                texels += n;
            }
            assert_eq!(texels, size.map(u64::from).into_iter().product::<u64>());
            assert!(transfer_tile(size, unit, alignment, first.tiles).is_none());
        }
        assert!(transfer_tile([u32::MAX; 3], 16, 1, 0).is_none());
        assert!(transfer_tile([1, 0, 1], 4, 1, 0).is_none());
    }
}
