use crate::lighting::{self, Prepared};

pub(crate) fn transform(mut value: [f32; 4], matrices: &[[u32; 16]; 3]) -> ([f32; 4], [f32; 4]) {
    let mut eye = [0.; 4];
    for (i, matrix) in matrices.iter().enumerate() {
        value = matrix_transform(value, matrix);
        if i == 1 {
            eye = value;
        }
    }
    (value, eye)
}

pub(super) fn matrix_transform(value: [f32; 4], matrix: &[u32; 16]) -> [f32; 4] {
    std::array::from_fn(|c| {
        // Binary32 rounding between world, view and projection.
        (0..4).fold(0., |sum, k| {
            f64::from(value[k]).mul_add(f64::from(f32::from_bits(matrix[k * 4 + c])), sum)
        }) as f32
    })
}

pub(crate) fn positiont(
    mut value: [f32; 4],
    viewport: &[u32; 4],
    unit: bool,
) -> Result<[f32; 4], &'static std::ffi::CStr> {
    if value[3] == 0. {
        value[3] = 1.;
    }
    if unit && value[3] != 1. || !unit && value[3] < 0. {
        return Err(if unit {
            c"POSITIONT requires unit RHW"
        } else {
            c"POSITIONT requires nonnegative RHW"
        });
    }
    // An empty viewport has no inverse window mapping and produces no pixels.
    if viewport[2] == 0 || viewport[3] == 0 {
        return Ok(value);
    }
    let rhw = f64::from(value[3]);
    let clip = [
        (2. * (f64::from(value[0]) - f64::from(viewport[0])) / f64::from(viewport[2]) - 1.) / rhw,
        (1. - 2. * (f64::from(value[1]) - f64::from(viewport[1])) / f64::from(viewport[3])) / rhw,
        f64::from(value[2]) / rhw,
        1. / rhw,
    ];
    for (output, clip) in value.iter_mut().zip(clip) {
        *output = clip as f32;
    }
    Ok(value)
}

pub(crate) fn texture(input: [f32; 4], matrix: &[u32; 16]) -> [f32; 4] {
    let matrix = matrix.map(f32::from_bits);
    let mut next = input;
    for c in 0..2 {
        let sum = f64::from(input[0]).mul_add(
            f64::from(matrix[c]),
            f64::from(input[1]) * f64::from(matrix[4 + c]),
        ) + f64::from(matrix[8 + c]);
        next[c] = sum as f32;
    }
    next
}

pub(super) fn texture_coordinates(
    input: [f32; 4],
    dimension: usize,
    matrix: &[u32; 16],
    flags: u32,
) -> Option<[f32; 4]> {
    if !(1..=4).contains(&dimension) || flags & !0x800f != 0 {
        return None;
    }
    if dimension == 2 && flags == 3 {
        return Some(texture(input, matrix));
    }
    let matrix = matrix.map(f32::from_bits);
    let mut next = input;
    for c in 0..4 {
        if flags & (1 << c) == 0 {
            continue;
        }
        let mut value = 0.;
        for k in 0..dimension {
            value = f64::from(input[k]).mul_add(f64::from(matrix[k * 4 + c]), value);
        }
        if dimension < 4 {
            value += f64::from(matrix[dimension * 4 + c]);
        }
        next[c] = value as f32;
    }
    if flags & 0x8000 != 0 {
        // Project in the pixel shader, after perspective interpolation. Keep
        // the divisor in W so fog can independently use the Z component.
        let last = if flags & 15 == 0 {
            dimension - 1
        } else {
            (31 - (flags & 15).leading_zeros()) as usize
        };
        if last == 0 {
            return None;
        }
        next[3] = next[last];
        if last == 1 {
            next[1] = 0.;
        }
    }
    Some(next)
}

pub(super) fn generate(
    kind: u32,
    position: &[f32; 4],
    normal: &[f32; 4],
    draw: &Prepared,
    normalize: bool,
) -> Option<[f32; 4]> {
    let n = lighting::normal(draw, normal, normalize)?;
    let mut value = n;
    if kind >= 3 {
        let mut direction = std::array::from_fn::<_, 3, _>(|i| f64::from(position[i]));
        let length = direction[0].hypot(direction[1]).hypot(direction[2]);
        if length != 0. {
            for v in &mut direction {
                *v /= length;
            }
        }
        let dot = (0..3).fold(0., |dot, i| direction[i].mul_add(n[i], dot));
        value = std::array::from_fn(|i| (-2. * dot).mul_add(n[i], direction[i]));
        if kind == 4 {
            let denominator = 2. * value[0].hypot(value[1]).hypot(value[2] + 1.);
            value = if denominator == 0. {
                [0.5, 0.5, 0.]
            } else {
                [
                    value[0] / denominator + 0.5,
                    value[1] / denominator + 0.5,
                    0.,
                ]
            };
        }
    }
    Some([value[0] as f32, value[1] as f32, value[2] as f32, 1.])
}
