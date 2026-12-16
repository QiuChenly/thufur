//! HS phases and domain evaluation keep control points in device buffers.
use super::{Info, failure, instructions};
use crate::bytecode::*;
use crate::dx::tessellation::PhaseKind;
use crate::program::Program;
use std::fmt::Write;

fn address(p: &Program, a: Operand, stride: u32) -> Result<String, Error> {
    let base = a.index();
    if let Some(token) = a.relative {
        let relative = instructions::source(p, Operand::from(token), true)?;
        Ok(format!(
            "({base}u + as_type<uint4>({relative}).x * {stride}u)"
        ))
    } else {
        Ok(format!("{base}u"))
    }
}

pub(super) fn indexed_input(p: &Program, i: Instruction) -> Result<String, Error> {
    let t = &p.dx.as_ref().ok_or_else(failure)?.tessellation;
    let vertex = instructions::source(p, i.operands[1], true)?;
    let register = instructions::source(p, i.operands[2], true)?;
    let bases = instructions::source(p, i.operands[3], true)?;
    let vertex = format!("(as_type<uint4>({vertex}).x + as_type<uint4>({bases}).x)");
    let register = format!("(as_type<uint4>({register}).x + as_type<uint4>({bases}).y)");
    let (buffer, count) = if i.operands[4].kind() == CONTROL_POINT_INPUT {
        ("input_points", t.input_points)
    } else {
        ("control_points", t.output_points)
    };
    Ok(format!(
        "({vertex} < {count}u && {register} >= as_type<uint4>({bases}).z && {register} < as_type<uint4>({bases}).w ? {buffer}[{vertex} * 32u + {register}] : float4(0.0f))"
    ))
}

pub(super) fn source(p: &Program, a: Operand) -> Result<String, Error> {
    let t = &p.dx.as_ref().ok_or_else(failure)?.tessellation;
    if a.kind() == TESS_SYSTEM {
        return Ok(if a.index() == 3 {
            "float4(domain_point, 0.0f)".into()
        } else {
            "as_type<float4>(uint4(phase_instance))".into()
        });
    }
    let (buffer, count, stride) = match a.kind() {
        CONTROL_POINT_INPUT => ("input_points", t.input_points * 32, 32),
        CONTROL_POINT_OUTPUT => ("control_points", t.output_points * 32, 32),
        PATCH_CONSTANT => ("patch_values", 32, 1),
        _ => return Err(failure()),
    };
    let at = address(p, a, stride)?;
    let bounds = if a.kind() == PATCH_CONSTANT && a.relative.is_some() {
        let range = t.range(None, 27, a.index() as u32).ok_or_else(failure)?;
        format!("{at} >= {}u && {at} < {}u", range.start, range.end)
    } else {
        format!("{at} < {count}u")
    };
    Ok(format!("({bounds} ? {buffer}[{at}] : float4(0.0f))"))
}

pub(super) fn store(p: &Program, a: Operand, n: usize) -> Result<String, Error> {
    if p.stage != Stage::Hull {
        return Err(failure());
    }
    let at = address(p, a, 1)?;
    let lanes: String = (0..4)
        .filter(|&lane| a.mask() & (1 << lane) != 0)
        .map(|lane| b"xyzw"[lane] as char)
        .collect();
    let value = if a.token & (1 << 20) != 0 {
        format!("clamp(value{n}, 0.0f, 1.0f)")
    } else {
        format!("value{n}")
    };
    let bounds = if a.relative.is_some() {
        let range =
            p.dx.as_ref()
                .ok_or_else(failure)?
                .tessellation
                .range(None, 2, a.index() as u32)
                .ok_or_else(failure)?;
        format!("{at} >= {}u && {at} < {}u", range.start, range.end)
    } else {
        format!("{at} < 32u")
    };
    Ok(format!(
        "if ({bounds}) patch_values[{at}].{lanes} = ({value}).{lanes};\n"
    ))
}

/// Points and indices one patch can produce once factors are clamped to the
/// declared maximum. Fractional spacing may need one extra segment.
fn capacity(t: &crate::dx::tessellation::Tessellation) -> (u32, u32) {
    let segments = match t.maximum {
        Some(maximum) if t.domain != 1 => (maximum.ceil() as u32 + 1).min(64),
        _ => 64,
    };
    ((segments + 1) * (segments + 1), segments * segments * 6)
}

pub(super) fn translate(p: &Program, text: &mut String, info: &mut Info) -> Result<(), Error> {
    let t = &p.dx.as_ref().ok_or_else(failure)?.tessellation;
    let (patch_points, patch_indices) = capacity(t);
    info.tessellation = crate::reflection::TessellationInfo {
        input_points: t.input_points,
        output_points: t.output_points,
        domain: t.domain,
        partitioning: t.partitioning,
        output: t.output,
        phases: t.phases.len() as u32,
        control_phase: u32::from(
            t.phases
                .first()
                .is_some_and(|p| p.kind == PhaseKind::ControlPoint),
        ),
        patch_points,
        patch_indices,
    };
    let mut plain="device const float4 *input_points, device float4 *control_points, device float4 *patch_values, uint thufur_primitive, uint phase_instance, float3 domain_point, uint raster_samples, bool raster_antialias".to_owned();
    let mut arguments="input_points, control_points, patch_values, thufur_primitive, phase_instance, domain_point, raster_samples, raster_antialias".to_owned();
    let mut bound="device const float4 *input_buffer [[buffer(1)]], device float4 *control_buffer [[buffer(2)]], device float4 *patch_buffer [[buffer(3)]], constant uint4 &layout [[buffer(8)]]".to_owned();
    super::table_arguments(p, &mut plain, &mut bound, &mut arguments);
    let calls = instructions::subroutines(p, text, &plain, &arguments)?;
    let setup = |text: &mut String, patch: &str| {
        let control_points = if p.stage == Stage::Hull {
            t.output_points
        } else {
            t.input_points
        };
        writeln!(text,"uint patch_index = {patch};\nuint thufur_primitive = patch_index % layout.x + layout.w;\nuint raster_samples = layout.y;\nbool raster_antialias = layout.z != 0u;\ndevice const float4 *input_points = input_buffer + patch_index * {}u;\ndevice float4 *control_points = control_buffer + patch_index * {}u;\ndevice float4 *patch_values = patch_buffer + patch_index * 32u;",t.input_points*32,control_points*32).unwrap();
    };
    if p.stage == Stage::Hull {
        for (index, phase) in t.phases.iter().enumerate() {
            let instances = if phase.kind == PhaseKind::ControlPoint {
                t.output_points
            } else {
                phase.instances
            };
            writeln!(text,"kernel void thufur_hull_{index}({bound}, uint invocation [[thread_position_in_grid]]) {{\nuint phase_instance = invocation % {instances}u;\nfloat3 domain_point = float3(0.0f);").unwrap();
            setup(text, &format!("invocation / {instances}u"));
            text.push_str(&instructions::body(p, &[], true, &calls)?);
            writeln!(text, "thufur_call{}({calls});", phase.label).unwrap();
            if phase.kind == PhaseKind::ControlPoint {
                for register in p.outputs.keys() {
                    writeln!(
                        text,
                        "control_points[phase_instance * 32u + {register}u] = o{register};"
                    )
                    .unwrap();
                }
            }
            text.push_str("}\n");
        }
        if t.phases
            .iter()
            .all(|phase| phase.kind != PhaseKind::ControlPoint)
        {
            writeln!(text,"kernel void thufur_hull_copy(device const float4 *input_buffer [[buffer(1)]], device float4 *control_buffer [[buffer(2)]], uint at [[thread_position_in_grid]]) {{ control_buffer[at] = input_buffer[at]; }}").unwrap();
        }
        fixed(p, text)?;
    } else {
        let mut parameters = plain.clone();
        for (kind, name) in instructions::registers(p) {
            write!(parameters, ", thread {kind} &{name}").unwrap();
        }
        writeln!(text, "void thufur_domain_body({parameters}) {{").unwrap();
        text.push_str(&instructions::body(
            p,
            &p.code[p.routines.main.clone()],
            false,
            &calls,
        )?);
        text.push_str("}\n");
        writeln!(text,"kernel void thufur_domain({bound}, device const float2 *domain_points [[buffer(4)]], device float4 *vertices [[buffer(5)]], device const uint2 *patch_counts [[buffer(6)]], device const uint2 *patch_offsets [[buffer(7)]], constant uint2 &capacity [[buffer(16)]], uint2 invocation [[thread_position_in_grid]]) {{\nuint patch = invocation.y;\nuint point = invocation.x;\nif (point >= patch_counts[patch].x) return;\nuint phase_instance = 0u;\nfloat2 uv = domain_points[patch * capacity.x + point];\nfloat3 domain_point = float3(uv, {});",if t.domain==2 {"1.0f - uv.x - uv.y"}else{"0.0f"}).unwrap();
        setup(text, "patch");
        text.push_str(&instructions::body(p, &[], true, &calls)?);
        writeln!(text, "thufur_domain_body({calls});").unwrap();
        let stride = super::vertex::stride(p);
        for register in p.outputs.keys() {
            writeln!(
                text,
                "vertices[(patch_offsets[patch].y + point) * {stride}u + {register}u] = o{register};"
            )
            .unwrap();
        }
        text.push_str("}\n");
        // Reuse the generated primitive varying to carry patch IDs to PS.
        info.primitive_output = 1;
        super::vertex::geometry_outputs(p, text, info, &p.outputs)?;
        if p.outputs
            .values()
            .flatten()
            .any(|d| d.semantic == crate::program::Semantic::Position)
        {
            for width in 1..=3 {
                super::geometry::rasterize(
                    p,
                    text,
                    info,
                    width,
                    &format!("thufur_domain{width}"),
                    &p.outputs,
                )?;
            }
        }
        compact(p, text)?;
    }
    Ok(())
}

fn fixed(p: &Program, text: &mut String) -> Result<(), Error> {
    let t = &p.dx.as_ref().ok_or_else(failure)?.tessellation;
    let (patch_points, patch_indices) = capacity(t);
    text.push_str(include_str!("../../msl/tessellator.metal"));
    writeln!(text, "kernel void thufur_tessellate(device const float4 *patch_values [[buffer(3)]], device thufur_tess::DOMAIN_POINT *points [[buffer(4)]], device int *indices [[buffer(5)]], device uint2 *counts [[buffer(6)]], uint patch [[thread_position_in_grid]]) {{\nthufur_tess::CHWTessellator tess(points + patch * {patch_points}u, indices + patch * {patch_indices}u);").unwrap();
    writeln!(text,"tess.Init(thufur_tess::D3D11_TESSELLATOR_PARTITIONING({}u), thufur_tess::D3D11_TESSELLATOR_OUTPUT_PRIMITIVE({}u));",t.partitioning-1,t.output-1).unwrap();
    let semantics: &[u8] = match t.domain {
        1 => &[22, 21],
        2 => &[17, 18, 19, 20],
        _ => &[11, 12, 13, 14, 15, 16],
    };
    let mut factors = Vec::new();
    for semantic in semantics {
        let d = t
            .patch_outputs
            .iter()
            .find(|d| d.semantic == *semantic)
            .ok_or_else(failure)?;
        let lane = b"xyzw"[d.mask.trailing_zeros() as usize] as char;
        let value = format!("patch_values[patch * 32u + {}u].{lane}", d.register);
        // Comparison keeps NaN factors, which cull the patch.
        factors.push(match t.maximum {
            Some(maximum) => format!("({value} > {maximum:?}f ? {maximum:?}f : {value})"),
            None => value,
        });
    }
    writeln!(text,"tess.Tessellate{}Domain({});\ncounts[patch] = uint2(tess.GetPointCount(), tess.GetIndexCount());\n}}",match t.domain{1=>"IsoLine",2=>"Tri",_=>"Quad"},factors.join(", ")).unwrap();
    writeln!(text,"kernel void thufur_hull_gather(device const float4 *source [[buffer(1)]], device float4 *points [[buffer(2)]], constant uint2 &step [[buffer(8)]], uint at [[thread_position_in_grid]]) {{\nuint patch = at / {}u, point = at % {}u;\nfor (uint r=0u;r<32u;++r) points[at*32u+r]=r<step.y?source[(patch*step.x+point)*step.y+r]:float4(0.0f);\n}}",t.input_points,t.input_points).unwrap();
    text.push_str(
        r#"
kernel void thufur_tess_prefix(device uint2 *counts [[buffer(6)]],
                               device uint2 *offsets [[buffer(7)]],
                               device uint *arguments [[buffer(5)]],
                               constant uint4 &grid [[buffer(8)]],
                               uint lane [[thread_position_in_threadgroup]],
                               uint threads [[threads_per_threadgroup]]) {
    // Each lane sums a contiguous run of patches; lane zero then scans the
    // lane totals, so offsets stay in patch order.
    threadgroup uint4 partial[1024];
    uint per = (grid.x + threads - 1u) / threads;
    uint begin = min(grid.x, lane * per), end = min(grid.x, begin + per);
    uint4 sum = uint4(0u);
    for (uint patch = begin; patch < end; ++patch) {
        uint2 count = counts[patch];
        sum += uint4(count.y, count.x, 0u, 0u);
        sum.zw = max(sum.zw, uint2(count.x, count.y));
    }
    partial[lane] = sum;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    if (lane == 0u) {
        uint4 run = uint4(0u);
        for (uint i = 0u; i < threads; ++i) {
            uint4 value = partial[i];
            partial[i] = uint4(run.xy, 0u, 0u);
            run.xy += value.xy;
            run.zw = max(run.zw, value.zw);
        }
        arguments[0] = run.x;
        arguments[1] = 1u;
        arguments[2] = arguments[3] = arguments[4] = 0u;
        arguments[8] = max(1u, (run.z + grid.y - 1u) / grid.y);
        arguments[9] = grid.x;
        arguments[10] = 1u;
        arguments[12] = max(1u, (run.w + grid.z - 1u) / grid.z);
        arguments[13] = arguments[9];
        arguments[14] = 1u;
        arguments[16] = max(1u, (run.x + grid.z - 1u) / grid.z);
        arguments[17] = arguments[18] = 1u;
    }
    threadgroup_barrier(mem_flags::mem_threadgroup);
    uint2 base = partial[lane].xy;
    for (uint patch = begin; patch < end; ++patch) {
        offsets[patch] = base;
        base += uint2(counts[patch].y, counts[patch].x);
    }
}
"#,
    );
    Ok(())
}

fn compact(p: &Program, text: &mut String) -> Result<(), Error> {
    text.push_str("kernel void thufur_domain_compact(device const float4 *domain_values [[buffer(1)]], device float4 *vertices [[buffer(2)]], device const uint *indices [[buffer(3)]], device const uint2 *counts [[buffer(4)]], device const uint2 *offsets [[buffer(5)]], device uint *primitive_ids [[buffer(6)]], constant uint4 &layout [[buffer(8)]], constant uint2 &capacity [[buffer(16)]], uint2 invocation [[thread_position_in_grid]]) {\nuint patch = invocation.y, index = invocation.x;\nif (index >= counts[patch].y) return;\nuint point = indices[patch * capacity.y + index];\nuint destination = offsets[patch].x + index;\nprimitive_ids[destination] = patch % layout.x + layout.w;\n");
    let stride = super::vertex::stride(p);
    for register in p.outputs.keys() {
        writeln!(text,"vertices[destination * {stride}u + {register}u] = domain_values[(offsets[patch].y + point) * {stride}u + {register}u];").unwrap();
    }
    text.push_str("}\n");
    text.push_str(
        r#"
kernel void thufur_domain_pack(device const float4 *values [[buffer(1)]],
                               device MetalOutput *outputs [[buffer(2)]],
                               device const uint2 *counts [[buffer(4)]],
                               device const uint2 *offsets [[buffer(5)]],
                               constant uint4 &layout [[buffer(8)]],
                               constant MetalVertexParams &params [[buffer(10)]],
                               uint2 invocation [[thread_position_in_grid]]) {
    uint patch = invocation.y, point = invocation.x;
    if (point >= counts[patch].x) return;
    uint at = offsets[patch].y + point;
    MetalOutput output = thufur_adapt(thufur_body(values, at, params.fixed,
        params.rasterSamples, params.rasterAntialias != 0u), params.clip);
    output.thufur_gs_primitive = patch % layout.x + layout.w;
    outputs[at] = output;
}
kernel void thufur_domain_indices(device uint *indices [[buffer(2)]],
                                  device const uint *local [[buffer(3)]],
                                  device const uint2 *counts [[buffer(4)]],
                                  device const uint2 *offsets [[buffer(5)]],
                                  constant uint2 &capacity [[buffer(16)]],
                                  uint2 invocation [[thread_position_in_grid]]) {
    uint patch = invocation.y, index = invocation.x;
    if (index >= counts[patch].y) return;
    indices[offsets[patch].x + index] = offsets[patch].y + local[patch * capacity.y + index];
}
"#,
    );
    Ok(())
}
