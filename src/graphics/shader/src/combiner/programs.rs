use super::constants::ONE;
use super::{FixedPrograms, FixedState, Program, fixed_profile, operation, premodulate, program};
use crate::bytecode::Opcode;

fn fixed_vertex(
    sampled: u32,
    positiont: bool,
    programmable: bool,
    point_size: bool,
    fog: bool,
    specular: bool,
) -> Program<160> {
    let mut tokens = Program::new();
    if positiont && !programmable {
        tokens.append(&[0xfffe0300]);
        for (register, input, output) in [(0, 0x80000000, 0x80000000), (1, 0x80000005, 0x8000000a)]
        {
            tokens.emit(Opcode::Dcl, input, &[0x900f0000 | register]);
            tokens.emit(Opcode::Dcl, output, &[0xe00f0000 | register]);
            tokens.emit(Opcode::Mov, 0xe00f0000 | register, &[0x90e40000 | register]);
        }
    } else if programmable {
        tokens.append(&[0xfffe0200]);
        let mut outputs = vec![(0, 0x80000000, 0xc00f0000)];
        for register in 1..=12 {
            if register == 11 && !point_size || register == 12 && !fog {
                continue;
            }
            let (semantic, output) = match register {
                1..=8 => (
                    0x80000005 | ((register - 1) << 16),
                    0xe00f0000 | (register - 1),
                ),
                9..=10 => (
                    0x8000000a | ((register - 9) << 16),
                    0xd00f0000 | (register - 9),
                ),
                11 => (0x80000004, 0xc00f0002),
                _ => (0x8000000b, 0xc00f0001),
            };
            outputs.push((register, semantic, output));
        }
        for &(register, semantic, _) in &outputs {
            tokens.emit(Opcode::Dcl, semantic, &[0x900f0000 | register]);
        }
        for &(register, _, output) in &outputs {
            tokens.emit(Opcode::Mov, output, &[0x90e40000 | register]);
        }
    } else {
        let mut outputs = vec![(0, 0x80000000), (2, 0x8000000a)];
        if specular {
            outputs.push((4, 0x8001000a));
        }
        for stage in 0..8 {
            if sampled & (1 << stage) != 0 {
                outputs.push((
                    super::coordinate_slot(stage) as u32,
                    0x80000005 | ((stage as u32) << 16),
                ));
            }
        }
        if point_size {
            outputs.push((6, 0x80000004));
        }
        if fog {
            outputs.push((5, 0x8000000b));
        }
        // VS2 names position, colors, eight coordinates, size and fog separately.
        // The native fixed draw mode retains their original float values.
        let named = outputs.len() > 11 + usize::from(point_size);
        tokens.append(&[if named { 0xfffe0200 } else { 0xfffe0300 }]);
        for (output, &(register, semantic)) in outputs.iter().enumerate() {
            let input = if register == 0 {
                0x80000000
            } else if register == 5 {
                0x8000000b
            } else {
                0x80000005 | ((register - 1) << 16)
            };
            tokens.emit(Opcode::Dcl, input, &[0x900f0000 | register]);
            if !named {
                tokens.emit(Opcode::Dcl, semantic, &[0xe00f0000 | output as u32]);
            }
        }
        for (output, &(register, semantic)) in outputs.iter().enumerate() {
            tokens.emit(
                Opcode::Mov,
                if named {
                    match semantic & 31 {
                        0 => 0xc00f0000,
                        4 => 0xc00f0002,
                        5 => 0xe00f0000 | ((semantic >> 16) & 15),
                        10 => 0xd00f0000 | ((semantic >> 16) & 15),
                        _ => 0xc00f0001,
                    }
                } else {
                    0xe00f0000 | output as u32
                },
                &[0x90e40000 | register],
            );
        }
    }
    tokens.append(&[0xffff]);
    tokens
}

fn sample_coordinates(
    tokens: &mut Program<2048>,
    stage: u32,
    wrap: u32,
    projected: bool,
    bump: u32,
) {
    let mut input = 0x90e40000
        | match stage {
            0 => 0,
            1 => 2,
            _ => stage + 2,
        };
    let output = 0x80e40007;
    let destination = (output & !0x00ff0000) | 0x000f0000;
    if wrap != 0 {
        tokens.emit(Opcode::Mov, destination, &[input]);
        tokens.emit(
            Opcode::Frc,
            (output & !0x00ff0000) | (wrap << 16),
            &[output],
        );
        input = output;
    }
    // Project the base coordinate; bump displacement is already in texture space.
    if projected {
        tokens.emit(
            Opcode::Rcp,
            0x8001000d,
            &[(input & !0x00ff0000) | 0x00ff0000],
        );
        tokens.emit(Opcode::Mul, destination, &[input, 0x8000000d]);
        input = output;
    }
    if bump != 0 {
        tokens.emit(Opcode::Mov, destination, &[input]);
        tokens.emit(
            Opcode::Mul,
            0x8003000e,
            &[0x80000000, 0xa0440000 | (42 + 2 * (stage - 1))],
        );
        tokens.emit(
            Opcode::Mad,
            0x8003000e,
            &[0x80550000, 0xa0ee0000 | (42 + 2 * (stage - 1)), 0x80e4000e],
        );
        tokens.emit(
            Opcode::Add,
            (destination & !0x000f0000) | 0x00030000,
            &[output, 0x80e4000e],
        );
        if bump == 24 {
            tokens.emit(
                Opcode::Mad,
                0x8018000e,
                &[
                    0x80aa0000,
                    0xa0000000 | (43 + 2 * (stage - 1)),
                    0xa0550000 | (43 + 2 * (stage - 1)),
                ],
            );
        }
        input = output;
    }
    tokens.emit(Opcode::TexLd, destination, &[input, 0xa0e40800 | stage]);
    if bump == 24 {
        tokens.emit(
            Opcode::Mul,
            destination & !0x00080000,
            &[output, 0x80ff000e],
        );
    }
}

fn stage_arguments(
    tokens: &mut Program<2048>,
    values: &[u32; 8],
    stage: u32,
    disabled: bool,
    premod: bool,
) {
    for channel in 0..2 {
        if channel == 1 && !disabled && values[0] == 15 {
            break;
        }
        let op = operation(if disabled { 2 } else { values[channel * 3] });
        for arg in 0..3 {
            if op.arguments & (1 << arg) == 0 {
                continue;
            }
            let value = if disabled {
                3
            } else {
                values[if arg == 2 {
                    6 + channel
                } else {
                    channel * 3 + arg + 1
                }]
            };
            let destination = 0x800f0000
                | if arg == 2 {
                    9 + channel as u32
                } else {
                    1 + 2 * channel as u32 + arg as u32
                };
            let source = match value & 15 {
                1 => 0xa0e40000,
                2 if stage != 0 => 0x80e40000 | if premod { 12 } else { 5 },
                2 | 3 => 0x90e40001,
                4 => 0x80e40000,
                5 => 0x90e40003,
                _ => 0xa0e40000 | (34 + stage),
            };
            let source = if value & 16 != 0 {
                (source & !0x00ff0000) | 0x00ff0000
            } else {
                source
            };
            if value & 32 != 0 {
                tokens.emit(
                    Opcode::Add,
                    destination,
                    &[0xa0aa0000 | ONE, source | 0x01000000],
                );
            } else {
                tokens.emit(Opcode::Mov, destination, &[source]);
            }
        }
    }
}

pub fn fixed_programs(state: &FixedState, flags: u32, sampler_types: u32) -> FixedPrograms {
    let state = &state.effective();
    let mut result = FixedPrograms {
        slot: 0,
        bytes: [0; 2],
        vertex: [0; 160 * 4],
        pixel: [0; 2048 * 4],
    };
    if flags & !31 != 0
        || flags & 8 != 0 && flags & 6 != 6
        || flags & 16 != 0 && flags & 2 != 0 && flags & 14 != 14
    {
        return result;
    }
    let positiont = flags & 2 != 0;
    let transformed = flags & 4 != 0;
    let select = flags & 1 != 0;
    let profile = fixed_profile(state, transformed);
    let untextured = select && profile.sampled & 1 == 0;
    let second = !positiont && select && profile.stages > 1;
    if profile.stages != 0 && matches!(state.stages[profile.stages as usize - 1][0], 14 | 24) {
        return result;
    }
    let fog = u32::from(state.fog_enabled != 0);
    result.slot = u32::from(untextured) + 2 * fog + 6 * u32::from(second);
    let vertex = fixed_vertex(
        if select { profile.sampled } else { 1 },
        positiont,
        flags & 8 != 0,
        flags & 16 != 0,
        fog != 0,
        !select || profile.specular != 0,
    );
    let mut pixel = Program::<2048>::new();
    if positiont {
        pixel.append(&[
            0xffff0300, 0x0200001f, 0x8000000a, 0x900f0000, 0x02000001, 0x800f0800, 0x90e40000,
            0xffff,
        ]);
    } else if !select {
        pixel.append(&[
            0xffff0300, 0x0200001f, 0x80000005, 0x900f0000, 0x0200001f, 0x8000000a, 0x900f0001,
            0x0200001f, 0x90000000, 0xa00f0800, 0x0200001f, 0x8001000a, 0x900f0003, 0x03000042,
            0x800f0000, 0x90e40000, 0xa0e40800, 0x03000005, 0x80070005, 0x80e40000, 0x90e40001,
            0x02000001, 0x80080800, 0x90ff0001, 0x03000002, 0x80170800, 0x80e40005, 0x90e40003,
            0xffff,
        ]);
    } else {
        pixel.append(&[0xffff0300]);
        pixel.emit(Opcode::Dcl, 0x8000000a, &[0x900f0001]);
        if profile.specular != 0 {
            pixel.emit(Opcode::Dcl, 0x8001000a, &[0x900f0003]);
        }
        for stage in 0..8 {
            if profile.sampled & (1 << stage) != 0 {
                pixel.emit(
                    Opcode::Dcl,
                    0x80000005 | (stage << 16),
                    &[0x900f0000
                        | match stage {
                            0 => 0,
                            1 => 2,
                            _ => stage + 2,
                        }],
                );
                pixel.emit(
                    Opcode::Dcl,
                    0x90000000 | (((sampler_types >> (stage * 2)) & 3) << 27),
                    &[0xa00f0800 | stage],
                );
            }
        }
        for stage in 0..profile.stages.max(1) as usize {
            let disabled = profile.stages == 0;
            let previous = stage.checked_sub(1).map(|i| &state.stages[i]);
            let bump = previous
                .filter(|s| matches!(s[0], 14 | 24))
                .map_or(0, |s| s[0]);
            let premod = profile.sampled & (1 << stage) != 0 && previous.is_some_and(premodulate);
            if profile.sampled & (1 << stage) != 0 {
                sample_coordinates(
                    &mut pixel,
                    stage as u32,
                    profile.wrap[stage],
                    !transformed && state.transform[stage] & 0x8000 != 0,
                    bump,
                );
                // Retain the previous bump sample until displacement/luminance finish.
                pixel.emit(Opcode::Mov, 0x800f0000, &[0x80e40007]);
            }
            if premod {
                pixel.emit(Opcode::Mul, 0x800f000c, &[0x80e40005, 0x80e40000]);
            }
            if disabled || !matches!(state.stages[stage][0], 14 | 24) {
                stage_arguments(
                    &mut pixel,
                    &state.stages[stage],
                    stage as u32,
                    disabled,
                    premod,
                );
            }
            let combine = program(
                if disabled { 2 } else { state.stages[stage][0] },
                if disabled { 2 } else { state.stages[stage][3] },
                stage as u32,
            );
            if combine.length == 0 {
                return result;
            }
            pixel.append(combine.words());
        }
        if state.specular != 0 {
            pixel.emit(Opcode::Add, 0x80170005, &[0x80e40005, 0x90e40003]);
        }
        pixel.emit(Opcode::Mov, 0x800f0800, &[0x80e40005]);
        pixel.append(&[0xffff]);
    }
    for i in 0..pixel.length.saturating_sub(2) as usize {
        if pixel.tokens[i] == 0x0200001f
            && pixel.tokens[i + 1] == 0x90000000
            && pixel.tokens[i + 2] & 0xfffffff0 == 0xa00f0800
        {
            let unit = pixel.tokens[i + 2] & 15;
            pixel.tokens[i + 1] |= ((sampler_types >> (unit * 2)) & 3) << 27;
        }
    }
    if vertex.length as usize * 4 <= result.vertex.len()
        && pixel.length as usize * 4 <= result.pixel.len()
    {
        for (stage, (tokens, output)) in [
            (vertex.words(), result.vertex.as_mut_slice()),
            (pixel.words(), result.pixel.as_mut_slice()),
        ]
        .into_iter()
        .enumerate()
        {
            result.bytes[stage] = tokens.len() as u32 * 4;
            for (word, output) in tokens.iter().zip(output.as_chunks_mut::<4>().0.iter_mut()) {
                output.copy_from_slice(&word.to_le_bytes());
            }
        }
    }
    result
}
