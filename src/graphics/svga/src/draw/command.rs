use super::{PRIMITIVES, RANGES, SAMPLERS, Sampler, VERTICES};
use crate::{state, vertex};
use std::ffi::CStr;
use thufur_shader::combiner::{self, FixedState};
use zerocopy::FromZeros;

/// What a draw command may know of a surface it names: `slot` is
/// `u32::MAX` for one that is not resident.
#[derive(Default, FromZeros)]
pub struct Surface {
    pub slot: u32,
    pub width: u32,
    pub levels: u32,
    pub buffer: bool,
    pub sampled: bool,
    pub mip_sampled: bool,
}
#[derive(FromZeros)]
pub struct CommandState {
    pub raster_set: u64,
    /// A DX context: its inputs are free of the traditional semantics.
    pub dx_inputs: bool,
    pub patches: bool,
    pub null_pixel: bool,
    pub bound: [u32; 2],
    pub vertex_major: u32,
    pub legacy_pixel: bool,
    pub legacy_defaults: bool,
    pub viewport_set: bool,
    pub viewport: [u32; 4],
    pub target: [u32; 2],
    pub depth_targets: bool,
    pub depth_range: [u32; 2],
    pub fixed: FixedState,
    pub stage_set: [u32; 8],
    pub lighting: bool,
    pub point_sprite: bool,
    pub polygon_points: bool,
    pub material_set: bool,
    pub transform_set: u32,
    pub vertex_blend: u32,
    pub indexed_blend: u32,
    pub alpha: [u32; 3],
    pub alpha_set: u32,
    pub scissor_enabled: bool,
    pub scissor_set: bool,
    pub blend: [u32; crate::state::BLEND_STATES],
    pub blend_set: u32,
    pub coordinate_generation: [u32; 8],
    pub matrix_set: [u32; 8],
    pub mag_filter: u32,
    pub texture: [u32; SAMPLERS],
    pub texture_set: [u32; SAMPLERS],
    pub samplers: [Sampler; SAMPLERS],
    pub surfaces: [Surface; SAMPLERS],
}
#[derive(Default)]
pub struct CommandPlan {
    pub required: u64,
    pub decls: u32,
    pub ranges: u32,
    pub words: u32,
    pub count: u32,
    pub used: u32,
    pub instances: u32,
    pub input_count: u32,
    pub fixed: bool,
    pub transformed: bool,
    pub lit: bool,
    pub sampled: bool,
    pub second: bool,
    pub texture_mask: u32,
    pub generated_normal: bool,
    pub points: bool,
    pub lines: bool,
    pub positiont: bool,
    pub positiont_fog: bool,
    pub shader_fog: bool,
    pub divisors: bool,
}

pub fn command(
    w: &mut [u32],
    first: u32,
    s: &CommandState,
    mut resolve: impl FnMut(u32) -> Surface,
) -> Result<CommandPlan, &'static CStr> {
    if w.len() < 3 {
        return Err(c"invalid raster command length");
    }
    let (decls, ranges) = (w[1] as usize, w[2] as usize);
    if !(1..=super::ATTRIBUTES).contains(&decls) || !(1..=RANGES).contains(&ranges) {
        return Err(c"invalid raster command length");
    }
    let base = 3 + decls * 9 + ranges * 7;
    let mut words = w.len();
    let mut divisors = first != 0;
    let mut instances = 1;
    let mut indexed = false;
    if words == base + decls {
        for value in &mut w[base..] {
            // WDDM zero denotes an ordinary stream; flagged zero is invalid.
            if *value == 0 {
                *value = 1;
            }
            let n = vertex::divisor_instances(*value);
            if n == 0 {
                return Err(c"invalid vertex divisor");
            }
            divisors |= *value != 1;
            if *value >> 30 == 1 {
                if indexed && n != instances {
                    return Err(c"inconsistent vertex instance counts");
                }
                indexed = true;
                instances = n;
            }
        }
        if !divisors {
            words -= decls;
        }
    }
    if words != base + usize::from(divisors) * decls {
        return Err(c"invalid raster command length");
    }
    let mut points = false;
    let mut lines = false;
    let mut other_primitives = false;
    for r in w[3 + decls * 9..base].as_chunks::<7>().0 {
        points |= r[0] == 2;
        lines |= matches!(r[0], 3 | 4);
        other_primitives |= r[0] != 2;
    }
    let sprites_only = points && !other_primitives && s.point_sprite;
    let fixed = s.bound == [0, 0];
    let transformed = w[3..3 + decls * 9]
        .as_chunks::<9>()
        .0
        .iter()
        .any(|d| d[2] == 9);
    if !transformed
        && s.depth_range
            .iter()
            .any(|&v| !f32::from_bits(v).is_finite())
    {
        return Err(c"draw requires finite depth range");
    }
    // Only the fixed-function pipeline reads its stages' profile.
    let profile = if fixed {
        combiner::fixed_profile(&s.fixed, transformed)
    } else {
        combiner::FixedProfile::new_zeroed()
    };
    let lit = fixed && !transformed && s.lighting;
    let sampled = fixed && profile.sampled & 1 != 0;
    let second = fixed && profile.stages > 1;
    if fixed
        && profile.stages != 0
        && matches!(s.fixed.stages[profile.stages as usize - 1][0], 14 | 24)
    {
        return Err(c"bump mapping requires a following supported texture stage");
    }
    let positiont = transformed && !fixed && s.bound[1] != 0;
    let positiont_fog = s.fixed.fog_enabled != 0 && positiont && s.legacy_pixel;
    let shader_fog = s.fixed.fog_enabled != 0
        && !fixed
        && s.legacy_pixel
        && s.bound[0] != 0
        && matches!(s.vertex_major, 1 | 2);
    let generated_normal = fixed
        && !transformed
        && !sprites_only
        && (0..8).any(|stage| {
            profile.sampled & (1 << stage) != 0 && s.coordinate_generation[stage] >= 2
        });
    let mut required = if fixed {
        (1 << 1) | (1 << 2) | (1 << 5) | (1 << 9) | (1 << 35)
    } else {
        (1 << 1)
            | (1 << 2)
            | (1 << 3)
            | (1 << 5)
            | (1 << 8)
            | (1 << 29)
            | (1 << 35)
            | (1 << 47)
            | (1 << 55)
    };
    if fixed && s.legacy_defaults {
        required &= !(1 << 5);
        if !s.depth_targets {
            required &= !(1 << 1);
        }
    }
    if fixed && transformed {
        required &= !(1 << 9);
    }
    if s.legacy_defaults && !positiont && (s.bound[0] == 0 || s.bound[1] == 0) && !fixed {
        return Err(c"legacy defaults require supported fixed-function state");
    }
    if s.raster_set & required != required
        || (!fixed && ((!positiont && s.bound[0] == 0) || s.bound[1] == 0 && !s.null_pixel))
        || !s.viewport_set
        || u64::from(s.viewport[0]) + u64::from(s.viewport[2]) > u64::from(crate::mips::DIMENSION)
        || u64::from(s.viewport[1]) + u64::from(s.viewport[3]) > u64::from(crate::mips::DIMENSION)
    {
        return Err(c"draw requires explicit supported state and shaders");
    }
    if s.alpha[0] != 0 && s.alpha_set != 7 {
        return Err(c"draw requires explicit alpha test state");
    }
    if s.scissor_enabled && !s.scissor_set {
        return Err(c"draw requires explicit scissor rectangle");
    }
    if !state::blend_ready(&s.blend, s.blend_set) {
        return Err(c"draw requires explicit blend state");
    }
    let stage_required =
        |stage: usize| combiner::stage_required(s.fixed.stages[stage][0], s.fixed.stages[stage][3]);
    if fixed
        && ((!transformed && (!s.material_set || s.transform_set & 7 != 7))
            || s.stage_set[0] & stage_required(0) != stage_required(0)
            || sampled && (s.texture[0] == 0 || s.mag_filter == 0))
    {
        return Err(c"fixed draw requires material, matrices and stage");
    }
    if fixed
        && (0..profile.stages as usize).any(|stage| {
            s.stage_set[stage] & stage_required(stage) != stage_required(stage)
                || profile.sampled & (1 << stage) != 0 && s.texture[stage] == 0
        })
    {
        return Err(c"fixed stage requires its used arguments and texture");
    }
    if fixed
        && !transformed
        && !sprites_only
        && (0..8).any(|stage| {
            profile.sampled & (1 << stage) != 0
                && s.fixed.transform[stage] & 15 != 0
                && s.matrix_set[stage] == 0
        })
    {
        return Err(c"texture transform requires a defined matrix");
    }
    let mut texture_mask = 0;
    for unit in 0..SAMPLERS {
        if (unit >= super::VERTEX_SAMPLER && s.vertex_major < 3)
            || s.texture[unit] == 0
            || fixed && (unit >= 8 || profile.sampled & (1 << unit) == 0)
        {
            continue;
        }
        texture_mask |= 1 << unit;
        let mask = if fixed && unit == 0 { 27 } else { 31 };
        if s.texture_set[unit] & mask != mask || !s.surfaces[unit].sampled {
            return Err(c"draw requires explicit supported texture state");
        }
        let sample = &s.surfaces[unit];
        if s.samplers[unit].effective().mip != 0 && sample.levels > 1 && !sample.mip_sampled {
            return Err(c"linear mip filtering requires one stored level");
        }
    }
    let mut used = 0;
    for i in 0..decls {
        let d = &w[3 + i * 9..3 + (i + 1) * 9];
        let (usage, index) = (d[2], d[3]);
        let vertex_id = d[0] == vertex::VERTEX_ID
            && s.vertex_major >= 4
            && usage == 14
            && index <= 1
            && d[4] == u32::MAX
            && d[5] == 0
            && d[6] == 0;
        let invalid = if fixed {
            (if usage == 5 {
                index > 7
            } else if usage == 10 || matches!(usage, 0 | 3) && !transformed {
                index > 1
            } else {
                index != 0
            }) || (if usage == 9 {
                !transformed || d[0] != 3
            } else if usage == 11 {
                !transformed
            } else if usage == 3 {
                transformed
            } else {
                !matches!(usage, 0 | 1 | 2 | 4 | 5 | 10) || matches!(usage, 1 | 2) && transformed
            })
        } else if !positiont {
            (usage >= 13 && !vertex_id)
                || usage == 9
                || index >= if s.dx_inputs && usage == 5 { 32 } else { 16 }
        } else {
            match usage {
                9 => d[0] != 3 || index != 0,
                0 | 3 | 4 | 11 => index != 0,
                10 => index > 1,
                _ => usage != 5 || index >= 15,
            }
        };
        if vertex::size(d[0]) == 0
            || d[0] > 16 && s.vertex_major < 4
            || d[0] == vertex::VERTEX_ID && !vertex_id
            || d[1] != 0
            || invalid
        {
            return Err(c"unsupported vertex declaration semantic");
        }
        if w[3..3 + i * 9]
            .as_chunks::<9>()
            .0
            .iter()
            .any(|p| p[2] == usage && p[3] == index)
        {
            return Err(c"duplicate vertex declaration semantic");
        }
        let slot = if !fixed && !positiont {
            0
        } else {
            match usage {
                0 if fixed && index == 1 => 20,
                0 | 9 => 0,
                3 if fixed => {
                    if index == 0 {
                        11
                    } else {
                        21
                    }
                }
                4 if fixed => 12,
                1 if fixed => 17,
                2 if fixed => 19,
                11 if fixed => 18,
                4 if positiont => 16,
                11 if positiont => 17,
                3 => 13,
                10 if fixed => 9 + index,
                10 => 14 + index,
                _ => 1 + index,
            }
        };
        if (fixed || positiont) && used & (1 << slot) != 0 {
            return Err(c"unsupported or duplicate vertex declaration");
        }
        used |= 1 << slot;
        if vertex_id {
            continue;
        }
        if s.dx_inputs && d[4] == u32::MAX {
            continue;
        }
        let buffer = resolve(d[4]);
        if buffer.slot == u32::MAX || !buffer.buffer {
            return Err(c"vertex buffer surface is not defined");
        }
        w[3 + i * 9 + 4] = buffer.slot;
    }
    if ((fixed || positiont) && used & 1 == 0)
        || (fixed && generated_normal && used & (1 << 11) == 0)
    {
        return Err(c"position declaration missing");
    }
    if fixed && !transformed && matches!(s.vertex_blend, 1..=3) && used & (1 << 17) == 0 {
        return Err(c"vertex blending requires blend weights");
    }
    if fixed
        && !transformed
        && matches!(s.vertex_blend, 1..=3 | vertex::ZERO_WEIGHTS)
        && s.indexed_blend != 0
        && used & (1 << 19) == 0
    {
        return Err(c"indexed vertex blending requires blend indices");
    }
    if fixed
        && !transformed
        && s.vertex_blend == vertex::TWEENING
        && used & ((1 << 20) | (1 << 21)) == 0
    {
        return Err(c"vertex tweening requires POSITION1 or NORMAL1");
    }
    if positiont && used & !((1 << 0) | (255 << 1) | (3 << 14) | (3 << 16)) != 0 {
        return Err(c"POSITIONT pixel shaders support COLOR0/1, TEXCOORD0..7, PSIZE and FOG");
    }
    if fixed {
        for stage in 0..8 {
            let index = s.fixed.coordinate_index[stage];
            if index > 7 || s.coordinate_generation[stage] > 4 {
                return Err(c"invalid texture coordinate state");
            }
            let samples = profile.sampled & (1 << stage) != 0;
            let generated = !transformed && s.coordinate_generation[stage] != 0;
            if samples && !generated && !sprites_only && used & (1 << (1 + index)) == 0 {
                return Err(c"texture coordinate declaration missing");
            }
        }
    }
    let mut count = 0;
    for r in w[3 + decls * 9..base].as_chunks_mut::<7>().0 {
        let patch = crate::geometry::tessellation::patch(r[0]);
        let per = if patch.points != 0 {
            patch.step
        } else if r[0] == 2 || r[0] >= 7 {
            6
        } else {
            3
        };
        if !(1..=if s.patches && s.dx_inputs {
            42
        } else if s.dx_inputs {
            10
        } else {
            6
        })
            .contains(&r[0])
            || !(1..=PRIMITIVES).contains(&r[1])
            || r[1] > (VERTICES - count) / per / instances
        {
            return Err(c"invalid or unsupported primitive range");
        }
        let source_count = match r[0] {
            1 => r[1] * 3,
            2 => r[1],
            3 => r[1] * 2,
            4 => r[1] + 1,
            7 => r[1] * 4,
            8 => r[1] + 3,
            9 => r[1] * 6,
            10 => r[1] * 2 + 4,
            11..=42 => r[1] * patch.points,
            _ => r[1] + 2,
        };
        count += r[1] * per * instances;
        if r[2] != u32::MAX {
            let buffer = resolve(r[2]);
            if buffer.slot == u32::MAX {
                return Err(c"index buffer surface is not defined");
            }
            if !buffer.buffer
                || !matches!(r[5], 1 | 2 | 4)
                || r[4] != r[5]
                || (!s.dx_inputs
                    && u64::from(r[3]) + u64::from(source_count) * u64::from(r[5])
                        > u64::from(buffer.width))
            {
                return Err(c"index buffer layout or range invalid");
            }
            r[2] = buffer.slot;
        }
    }
    let input_count = if fixed {
        let count = if s.polygon_points {
            7
        } else if s.fixed.fog_enabled != 0 {
            6
        } else if profile.specular != 0 {
            5
        } else if profile.sampled & 2 != 0 {
            4
        } else {
            3
        };
        (0..8)
            .filter(|&stage| profile.sampled & (1 << stage) != 0)
            .map(|stage| combiner::coordinate_slot(stage) as u32 + 1)
            .fold(count, u32::max)
    } else {
        decls as u32 + u32::from(positiont_fog && used & (1 << 17) == 0)
    };
    if input_count > super::ATTRIBUTES as u32 {
        return Err(c"derived vertex input count exceeds attribute storage");
    }
    Ok(CommandPlan {
        required,
        decls: decls as u32,
        ranges: ranges as u32,
        words: words as u32,
        count,
        used,
        instances,
        input_count,
        fixed,
        transformed,
        lit,
        sampled,
        second,
        texture_mask,
        generated_normal,
        points,
        lines,
        positiont,
        positiont_fog,
        shader_fog,
        divisors,
    })
}
