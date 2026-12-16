use crate::lighting::Light;
use std::ffi::CStr;

pub fn clip_planes(
    planes: &[[u32; 4]; 6],
    mask: u32,
    transforms: &[[u32; 16]; 2],
    fixed: u32,
) -> Option<[[f32; 4]; 6]> {
    if mask > 63 || fixed > 1 {
        return None;
    }
    let matrices = if mask != 0 && fixed != 0 {
        Some([
            crate::fog::inverse(&transforms[0])?,
            crate::fog::inverse(&transforms[1])?,
        ])
    } else {
        None
    };
    let mut output = [[0.; 4]; 6];
    for (i, plane) in planes.iter().enumerate() {
        if mask & (1 << i) == 0 {
            continue;
        }
        let mut plane = plane.map(f32::from_bits);
        if let Some(matrices) = matrices {
            // World-space planes become homogeneous clip-space planes.
            for columns in matrices {
                plane = std::array::from_fn(|r| {
                    (0..4)
                        .map(|c| f64::from(columns[c][r]) * f64::from(plane[c]))
                        .sum::<f64>() as f32
                });
            }
        }
        if !plane.iter().all(|v| v.is_finite()) {
            return None;
        }
        output[i] = plane;
    }
    Some(output)
}

#[repr(C)]
#[derive(Default)]
pub struct Raster {
    pub command: u32,
    pub index: u32,
    pub mask: u32,
    pub data: [u32; 29],
}

pub fn raster(command: u32, w: &[u32]) -> Result<Raster, &'static CStr> {
    let expected = match command {
        1047 => 18,
        1048 | 1054 => 3,
        1052 => 19,
        1053 => 31,
        1055 | 1064 => 5,
        1056 => 6,
        _ => return Err(c"unsupported raster state command"),
    };
    if w.len() != expected {
        return Err(if matches!(command, 1053 | 1054) {
            c"invalid light length or index"
        } else if matches!(command, 1047 | 1052) {
            c"unsupported fixed material or transform layout"
        } else {
            c"invalid raster command length"
        });
    }
    let mut plan = Raster {
        command,
        index: w[1],
        ..Raster::default()
    };
    let data = &w[2..];
    match command {
        1053 | 1054 => {
            if w[1] >= 8 {
                return Err(c"invalid light length or index");
            }
            plan.mask = 1 << w[1];
            if command == 1053 {
                let light = Light::from_words(data.try_into().unwrap());
                if !light.valid() {
                    return Err(c"unsupported or invalid light data");
                }
            } else if w[2] > 1 {
                return Err(c"invalid light enable value");
            }
        }
        1047 | 1052 => {
            let material = command == 1052;
            if !(1..=if material { 4 } else { 14 }).contains(&w[1]) {
                return Err(c"unsupported fixed material or transform layout");
            }
            if data.iter().any(|&v| !f32::from_bits(v).is_finite()) {
                return Err(c"nonfinite fixed material or transform");
            }
            if material && f32::from_bits(w[18]) < 0. {
                return Err(c"invalid material power");
            }
            if material {
                plan.mask = match w[1] {
                    2 => 1,
                    3 => 2,
                    _ => 3,
                };
            } else {
                let (texture, world) = ((4..=11).contains(&w[1]), w[1] >= 12);
                plan.index = if world { w[1] - 9 } else { w[1] - 1 };
                plan.mask = if texture { 0 } else { 1 << plan.index };
            }
        }
        1048 => {
            // POSITIONT bypasses this state; validate when a draw consumes it.
            plan.data[..2].copy_from_slice(&w[1..]);
            return Ok(plan);
        }
        1056 => {
            if w[1] >= 6 {
                return Err(c"clip plane index exceeds local limit");
            }
            if data.iter().any(|&v| !f32::from_bits(v).is_finite()) {
                return Err(c"nonfinite clip plane coefficient");
            }
        }
        1055 => {
            if u64::from(w[1]) + u64::from(w[3]) > u64::from(crate::mips::DIMENSION)
                || u64::from(w[2]) + u64::from(w[4]) > u64::from(crate::mips::DIMENSION)
            {
                return Err(c"unsupported viewport bounds");
            }
            plan.data[..4].copy_from_slice(&w[1..]);
            return Ok(plan);
        }
        1064 => {
            plan.data[..4].copy_from_slice(&w[1..]);
            return Ok(plan);
        }
        _ => unreachable!(),
    }
    plan.data[..data.len()].copy_from_slice(data);
    Ok(plan)
}
