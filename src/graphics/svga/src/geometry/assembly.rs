//! GS input order, including the exterior edges of adjacency strips (D3D §13.10).
#![forbid(unsafe_code)]

pub(crate) fn adjacent(topology: u32, primitive: usize, count: usize) -> [usize; 6] {
    match topology {
        7 => {
            let b = primitive * 4;
            [b, b + 1, b + 2, b + 3, b + 3, b + 3]
        }
        8 => {
            let b = primitive;
            [b, b + 1, b + 2, b + 3, b + 3, b + 3]
        }
        9 => std::array::from_fn(|i| primitive * 6 + i),
        10 => {
            let b = primitive * 2;
            let previous = if primitive == 0 { 1 } else { b - 2 };
            let next = if primitive + 1 == count { b + 5 } else { b + 6 };
            if primitive.is_multiple_of(2) {
                [b, previous, b + 2, next, b + 4, b + 3]
            } else {
                [b, b + 3, b + 4, next, b + 2, previous]
            }
        }
        _ => unreachable!(),
    }
}
