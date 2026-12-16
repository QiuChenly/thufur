use crate::guest::PointState;
use std::mem::MaybeUninit;

pub(super) fn point_size(
    input_size: f32,
    eye: [f32; 4],
    viewport: &[f32; 4],
    state: &PointState,
    transformed: bool,
) -> f64 {
    let [_, scale, _, minimum, maximum, a, b, c] = state.values;
    let maximum = f64::from(f32::from_bits(maximum)).min(64.);
    let minimum = f64::from(f32::from_bits(minimum)).min(maximum);
    let mut size = f64::from(input_size);
    if scale != 0 && !transformed && size > 0. {
        let distance = eye[..3]
            .iter()
            .map(|&v| f64::from(v).powi(2))
            .sum::<f64>()
            .sqrt();
        let denominator = f64::from(f32::from_bits(a))
            + f64::from(f32::from_bits(b)) * distance
            + f64::from(f32::from_bits(c)) * distance * distance;
        size *= f64::from(viewport[3]) / denominator.sqrt();
    }
    size.max(minimum).min(maximum)
}

pub(super) fn point_quad(
    position: [f32; 4],
    input_size: f32,
    eye: [f32; 4],
    viewport: &[f32; 4],
    state: &PointState,
    transformed: bool,
    clip: bool,
) -> ([[f32; 4]; 6], [f32; 4]) {
    let size = point_size(input_size, eye, viewport, state, transformed);
    let [x, y, z, w] = position.map(f64::from);
    if viewport[2] == 0. || viewport[3] == 0. || w <= 0. || clip && (z < 0. || z > w) || size == 0.
    {
        return ([[0., 0., -1., 1.]; 6], [0.; 4]);
    }
    let x = x / w;
    let y = y / w;
    let dx = size / f64::from(viewport[2]);
    let dy = size / f64::from(viewport[3]);
    if x.abs() > 1. + dx || y.abs() > 1. + dy {
        return ([[0., 0., -1., 1.]; 6], [0.; 4]);
    }
    // Equal W at every corner preserves constant point attributes while
    // normalization keeps legal extreme homogeneous coordinates finite.
    let vertices = [
        [-1., 1.],
        [1., 1.],
        [1., -1.],
        [-1., 1.],
        [1., -1.],
        [-1., -1.],
    ]
    .map(|[u, v]| [(x + u * dx) as f32, (y + v * dy) as f32, (z / w) as f32, 1.]);
    let coordinates = [
        ((x + 1.) * f64::from(viewport[2]) / 2. + f64::from(viewport[0]) - size / 2. + 0.5) as f32,
        ((1. - y) * f64::from(viewport[3]) / 2. + f64::from(viewport[1]) - size / 2. + 0.5) as f32,
        size as f32,
        1.,
    ];
    (vertices, coordinates)
}

#[repr(C)]
pub(crate) struct PointLayout {
    pub count: u32,
    pub stride: u32,
    pub position: u32,
    pub native_position: u32,
    pub point_size: u32,
    pub viewport: [f32; 4],
    pub clip: [f32; 4],
    pub yflip: f32,
    pub clip_disabled: u32,
    pub viewport_index: u32,
    pub viewport_count: u32,
    pub viewports: [[f32; 6]; 16],
}

impl PointLayout {
    pub(super) fn viewport(&self, data: &[f32]) -> Option<[f32; 4]> {
        let viewport = if self.viewport_index == 0 {
            self.viewport
        } else {
            if self.viewport_count > 16 {
                return None;
            }
            let index = data.get(self.viewport_index as usize - 1)?.to_bits();
            let index = if index < 16 { index as usize } else { 0 };
            self.viewports[index][..4].try_into().unwrap()
        };
        (viewport.iter().all(|v| v.is_finite())
            && viewport[2..].iter().all(|v| (0. ..=65535.).contains(v)))
        .then_some(viewport)
    }
}

pub(crate) fn expand_points(
    layout: &PointLayout,
    state: &PointState,
    markers: &[u8],
    output: &mut [f32],
    positions: &mut [MaybeUninit<[f32; 4]>],
    coordinates: &mut [MaybeUninit<[f32; 4]>],
) -> bool {
    let stride = layout.stride as usize;
    let count = layout.count as usize;
    if !state.valid()
        || positions.len() != count
        || markers.len() != count / 3
        || output.len() != count * stride
        || layout.position as usize + 4 > stride
        || layout.native_position as usize + 4 > stride
        || (layout.point_size != u32::MAX && layout.point_size as usize >= stride)
        || layout.clip.iter().any(|v| !v.is_finite())
        || !matches!(layout.yflip, -1. | 1.)
        || layout.clip_disabled > 1
        || (state.values[0] != 0 && coordinates.len() != markers.len())
    {
        return false;
    }
    coordinates.fill(MaybeUninit::new([0.; 4]));
    let mut triangle = 0;
    while triangle < markers.len() {
        match markers[triangle] {
            0 | 2 | 3 => triangle += 1,
            1 if markers.get(triangle + 1) == Some(&1) => {
                let vertex = triangle * 3;
                let at = vertex * stride;
                let raw = at + layout.position as usize;
                let position: [f32; 4] = output[raw..raw + 4].try_into().unwrap();
                let size = if layout.point_size == u32::MAX {
                    f32::from_bits(state.values[2])
                } else {
                    output[at + layout.point_size as usize]
                };
                if !size.is_finite() || position.iter().any(|v| !v.is_finite()) {
                    return false;
                }
                let Some(viewport) = layout.viewport(&output[at..at + stride]) else {
                    return false;
                };
                let (quad, coordinate) = point_quad(
                    position,
                    size,
                    [0.; 4],
                    &viewport,
                    state,
                    true,
                    layout.clip_disabled == 0,
                );
                for (corner, mut value) in quad.into_iter().enumerate() {
                    let target = (vertex + corner) * stride;
                    if corner != 0 {
                        output.copy_within(at..at + stride, target);
                    }
                    value[0] += layout.clip[0] * value[3];
                    value[1] = (value[1] + layout.clip[1] * value[3]) * layout.yflip;
                    value[2] = value[2] * layout.clip[2] + layout.clip[3] * value[3];
                    let native = target + layout.native_position as usize;
                    output[native..native + 4].copy_from_slice(&value);
                }
                if state.values[0] != 0 {
                    coordinates[triangle..triangle + 2].fill(MaybeUninit::new(coordinate));
                }
                triangle += 2;
            }
            _ => return false,
        }
    }
    for (vertex, position) in positions.iter_mut().enumerate() {
        let at = vertex * stride + layout.native_position as usize;
        position.write(output[at..at + 4].try_into().unwrap());
    }
    true
}
