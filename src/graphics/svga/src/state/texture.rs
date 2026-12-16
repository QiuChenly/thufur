use super::*;
use crate::draw::{SAMPLERS as SAMPLER_COUNT, VERTEX_SAMPLER};
use thufur_shader::combiner;
/// The surface a texture state names: its slot, or `u32::MAX` when it is not
/// defined, and whether it can be sampled.
pub struct Binding {
    pub slot: u32,
    pub sampleable: bool,
}
#[repr(C)]
pub struct Texture {
    pub texture: [u32; SAMPLER_COUNT],
    pub mask: [u32; SAMPLER_COUNT],
    pub fixed_set: [u32; 8],
    pub combiner: [[u32; 6]; 8],
    pub sampler: [[u32; 5]; SAMPLER_COUNT],
    pub lod_bias: [u32; SAMPLER_COUNT],
    pub mip_base: [u32; SAMPLER_COUNT],
    pub anisotropy: [u32; SAMPLER_COUNT],
    pub border: [u32; SAMPLER_COUNT],
    pub gamma: [u32; SAMPLER_COUNT],
    pub address_w: [u32; SAMPLER_COUNT],
    pub bump: [[u32; 6]; SAMPLER_COUNT],
    pub arg0: [[u32; 2]; 8],
    pub constant: [u32; 8],
    pub transform: [u32; 8],
    pub coordinate: [u32; 8],
    pub generation: [u32; 8],
    pub legacy_defaults: u32,
}

pub fn defaults() -> Texture {
    Texture {
        texture: [0; SAMPLER_COUNT],
        mask: [31; SAMPLER_COUNT],
        fixed_set: [0x1ff; 8],
        combiner: std::array::from_fn(|i| {
            if i == 0 {
                [4, 4, 2, 2, 4, 2]
            } else {
                [1, 4, 2, 1, 4, 2]
            }
        }),
        sampler: [[1, 1, 0, 1, 1]; SAMPLER_COUNT],
        lod_bias: [0; SAMPLER_COUNT],
        mip_base: [0; SAMPLER_COUNT],
        anisotropy: [1; SAMPLER_COUNT],
        border: [0; SAMPLER_COUNT],
        gamma: [1f32.to_bits(); SAMPLER_COUNT],
        address_w: [1; SAMPLER_COUNT],
        bump: [[0; 6]; SAMPLER_COUNT],
        arg0: [[2; 2]; 8],
        constant: [u32::MAX; 8],
        transform: [0; 8],
        coordinate: std::array::from_fn(|i| i as u32),
        generation: [0; 8],
        legacy_defaults: 0,
    }
}
/// Whether a fixed-function state of a unit past the eight combiner stages
/// holds D3D's default, as a driver that sends every state leaves it.
fn unused_stage_default(stage: u32, id: u32, value: u32) -> bool {
    match id {
        2 | 5 => value == 1,
        3 | 6 => value == 4,
        4 | 7 | 28 | 29 => matches!(value, 2 | 4),
        14 => value == 0 || stage < 16 && value == stage,
        15 | 16 => value == 0,
        _ => false,
    }
}

pub fn texture(
    s: &mut Texture,
    words: &[u32],
    mut resolve: impl FnMut(u32) -> Binding,
) -> Result<(), Error> {
    if words.len() < 4 || !(words.len() - 1).is_multiple_of(3) {
        return Err(Error::new(c"invalid raster command length", 0, 0, 0));
    }
    for entry in words[1..].as_chunks::<3>().0 {
        let (stage, id, mut value) = (entry[0] as usize, entry[1], entry[2]);
        let fail = |reason, value, trace| Error {
            stage: stage as u32,
            ..Error::new(reason, id, value, trace)
        };
        let sampler = stage < SAMPLER_COUNT;
        // Bump coefficients are valid state even with bump mapping disabled.
        if sampler && matches!(id, 17..=20 | 26 | 27) {
            if !f32::from_bits(value).is_finite() {
                return Err(fail(c"nonfinite bump mapping coefficient", value, 0));
            }
            s.bump[stage][if id <= 20 {
                (id - 17) as usize
            } else {
                (id - 22) as usize
            }] = value;
            continue;
        }
        if sampler {
            match id {
                24 => {
                    if !(1..=6).contains(&value) {
                        return Err(fail(c"unsupported sampler W address", value, 0));
                    }
                    s.address_w[stage] = value;
                    continue;
                }
                13 => {
                    s.border[stage] = value;
                    continue;
                }
                25 => {
                    if !draw::gamma_valid(f32::from_bits(value)) {
                        return Err(fail(c"unsupported sampler gamma", value, 0));
                    }
                    s.gamma[stage] = value;
                    continue;
                }
                21 => {
                    s.mip_base[stage] = value;
                    continue;
                }
                23 => {
                    // Zero is inert until anisotropic filtering is selected.
                    if value > 16 {
                        return Err(fail(c"invalid sampler anisotropy", value, 0));
                    }
                    s.anisotropy[stage] = value;
                    continue;
                }
                22 => {
                    if !f32::from_bits(value).is_finite() {
                        return Err(fail(c"nonfinite sampler LOD bias", value, 0));
                    }
                    s.lod_bias[stage] = value;
                    continue;
                }
                _ => (),
            }
        }
        if stage < 8 && id == 30 {
            s.constant[stage] = value;
            s.fixed_set[stage] |= 1 << 8;
            continue;
        }
        if stage < 8 && matches!(id, 2..=7 | 28 | 29) {
            let valid = if matches!(id, 2 | 5) {
                combiner::operation(value).channels & if id == 2 { 1 } else { 2 } != 0
            } else {
                value & !0x3f == 0 && (1..=6).contains(&(value & 15))
            };
            if !valid {
                return Err(fail(c"unsupported fixed texture combiner", value, 2));
            }
            if id < 28 {
                s.combiner[stage][(id - 2) as usize] = value;
            } else {
                s.arg0[stage][(id - 28) as usize] = value;
            }
            s.fixed_set[stage] |= 1 << if id < 28 { id - 2 } else { id - 22 };
            continue;
        }
        // Each unit's sampler state: addresses, mip filter, then filters.
        if sampler && (8..=12).contains(&id) {
            let valid = match id {
                8 | 9 => (1..=6).contains(&value),
                10 => value <= 2,
                // Vertex samplers take no anisotropic filter.
                _ => {
                    (value != 0 || id == 12) && value <= if stage < VERTEX_SAMPLER { 3 } else { 2 }
                }
            };
            if !valid {
                return Err(fail(c"unsupported sampler state", value, 0));
            }
            s.sampler[stage][(id - 8) as usize] = value;
            s.mask[stage] |= 1 << (id - 8);
            continue;
        }
        if stage < 8 && (14..=16).contains(&id) {
            let valid = match id {
                14 => value <= 7,
                16 => value <= 4,
                _ => {
                    value & !0x800f == 0
                        && (value & 0x8000 == 0 || matches!(value & 15, 0 | 3 | 7 | 15))
                }
            };
            if !valid {
                return Err(fail(c"invalid fixed texture coordinates", value, 0));
            }
            match id {
                14 => s.coordinate[stage] = value,
                16 => s.generation[stage] = value,
                _ => s.transform[stage] = value,
            };
            continue;
        }
        if id == 1 {
            let mut sampleable = sampler;
            if value != u32::MAX {
                let resource = resolve(value);
                value = resource.slot;
                if value == u32::MAX {
                    return Err(fail(c"texture surface is not defined", value, 0));
                }
                sampleable &= resource.sampleable;
            }
            if !sampleable {
                return Err(fail(c"unsupported texture state", value, 1));
            }
            s.texture[stage] = value.wrapping_add(1);
            continue;
        }
        if !(sampler && unused_stage_default(stage as u32, id, value)) {
            return Err(fail(c"unsupported texture state", value, 1));
        }
        s.legacy_defaults = 1;
    }
    Ok(())
}
