//! Patch assembly keeps the primitive buffer's three-vertex alignment.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Patch {
    pub points: u32,
    pub step: u32,
}

pub fn patch(topology: u32) -> Patch {
    if !(11..=42).contains(&topology) {
        return Patch::default();
    }
    let points = topology - 10;
    Patch {
        points,
        step: points.next_multiple_of(3),
    }
}
