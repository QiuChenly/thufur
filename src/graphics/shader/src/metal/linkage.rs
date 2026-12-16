//! Packed class-instance bindings are constants, independent of pipelines.
use super::*;

pub(super) fn slots(p: &Program) -> u32 {
    p.dx.as_ref().map_or(0, |b| b.linkage.slots())
}

pub(super) fn declarations(p: &Program, text: &mut String) {
    let count = slots(p);
    if count == 0 {
        return;
    }
    writeln!(text, "struct MetalLinkage {{ uint2 instances[{count}]; }};\nfloat4 thufur_this(constant MetalLinkage &linkage, uint index) {{\nif (index >= {count}u) return float4(0.0f);\nuint data = linkage.instances[index].y;\nreturn as_type<float4>(uint4((data >> 12u) & 15u, data & 4095u, (data >> 20u) & 127u, (data >> 16u) & 15u));\n}}\nfloat4 thufur_interface(constant MetalLinkage &linkage, uint index) {{ return as_type<float4>(uint4(index < {count}u ? linkage.instances[index].x : 0xffffffffu)); }}").unwrap();
}

pub(super) fn arguments(
    p: &Program,
    plain: &mut String,
    bound: &mut String,
    arguments: &mut String,
) {
    if slots(p) == 0 {
        return;
    }
    plain.push_str(", constant MetalLinkage &thufur_linkage");
    bound.push_str(", constant MetalLinkage &thufur_linkage [[buffer(15)]]");
    arguments.push_str(", thufur_linkage");
}

pub(super) fn source(p: &Program, operand: Operand) -> Result<String, Error> {
    let first = operand.index();
    let index = if let Some(token) = operand.relative {
        let address = super::instructions::source(p, Operand::from(token), true)?;
        format!("({first}u + as_type<uint4>({address}).x)")
    } else {
        format!("{first}u")
    };
    let function = if operand.kind() == THIS {
        "thufur_this"
    } else {
        "thufur_interface"
    };
    Ok(format!("{function}(thufur_linkage, {index})"))
}
