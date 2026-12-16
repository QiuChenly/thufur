//! Four-tap gathers keep component selection separate from result swizzling.
use crate::{bytecode::*, program::Program};

pub(super) fn expression(
    p: &Program,
    i: Instruction,
    sources: [&str; 3],
    at: usize,
    text: &mut String,
) -> Result<String, Error> {
    use Opcode::*;
    let [coordinate, third, fourth] = sources;
    let resource = super::indexing::resource(p, i, at, text)?;
    let selected = super::bindings::sampler(p, i, at, text, &resource)?;
    let unit = selected.unit;
    let component = (i.token >> GATHER_COMPONENT_SHIFT) & 3;
    let channel = b"xyzw"[component as usize] as char;
    let comparison = matches!(i.op, Gather4Compare | Gather4OffsetCompare);
    let programmable = matches!(i.op, Gather4Offset | Gather4OffsetCompare);
    let texture = &resource.texture;
    let sampling = selected.sampling;
    let params = super::bindings::sampler_state(p, &unit);
    let border = selected.border;
    let shadow = format!("({params}.shadow | {}.shadow)", resource.params);
    let reference = if programmable { fourth } else { third };
    let kind = resource.kind;
    let value = if matches!(kind, 3 | TEXTURE_CUBE_ARRAY) {
        let layer = if kind == TEXTURE_CUBE_ARRAY {
            format!("thufur_cube_base({coordinate}.w, {texture}.get_array_size())")
        } else {
            "0u".to_owned()
        };
        let compare = if comparison {
            format!(
                ", ({shadow} >> 20u) & 15u, thufur_shadow_reference({reference}.x, {shadow}), true"
            )
        } else {
            String::new()
        };
        format!(
            "thufur_gather_cube<{component}>({texture}, {sampling}, {coordinate}.xyz, {layer}{compare})"
        )
    } else {
        let offset = if programmable {
            format!("(as_type<int2>(as_type<uint4>({third}).xy << 26) >> 26)")
        } else {
            let [x, y, _] = i.texel_offset;
            format!("int2({x}, {y})")
        };
        let layer = if kind == 5 {
            format!(
                "uint(clamp(isnan({coordinate}.z) ? 0.0f : rint({coordinate}.z), 0.0f, float({texture}.get_array_size() - 1)))"
            )
        } else {
            "0u".to_owned()
        };
        let texels = format!(
            "thufur_gather_texels({texture}, {coordinate}.xy, {params}.state, {border}, {offset}, {layer}, {component}u)"
        );
        // An integer view has no filtering sampler, so its texels are read
        // as bits, the border a sampler holds as bits too.
        let integer = if resource.indexed {
            i.resource_shape.is_some_and(|shape| shape.returns != 0)
        } else {
            p.sampler_returns[i.operands[2].index()] != 0
        };
        let value = if programmable || integer {
            texels
        } else {
            let extra = if kind == 5 {
                format!(", {layer}")
            } else {
                String::new()
            };
            let native = format!(
                "{texture}.gather({sampling}, {coordinate}.xy{extra}, {offset}, component::{channel})"
            );
            let coverage = format!(
                "{}.gather({sampling}, {coordinate}.xy{extra}, {offset})",
                resource.coverage
            );
            let native = format!(
                "(thufur_border_enabled({params}.state, {border}) ? select({native}, float4({border}.{channel}), {coverage} == float4(0.0f)) : {native})"
            );
            format!("({params}.state.z == 5u || {params}.state.w == 5u ? {texels} : {native})")
        };
        if comparison {
            format!("thufur_gather_compare({value}, {reference}.x, {shadow})")
        } else {
            value
        }
    };
    let swizzle: String = (0..4)
        .map(|k| b"xyzw"[((i.operands[2].swizzle() >> (2 * k)) & 3) as usize] as char)
        .collect();
    Ok(format!(
        "({} ? {value} : float4(0.0f)).{swizzle}",
        resource.bound
    ))
}
