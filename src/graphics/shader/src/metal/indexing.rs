//! Indexed SRVs share one typed array per view shape in the stage argument table.
use super::instructions::source;
use crate::{bytecode::*, program::Program};
use std::fmt::Write;

pub(super) fn shapes(p: &Program) -> impl Iterator<Item = ResourceShape> {
    let mask = p.dx.as_ref().map_or(0, |b| b.indexed_shapes);
    (0..30)
        .filter(move |bit| mask & (1 << bit) != 0)
        .map(|bit| ResourceShape {
            dimension: bit / 3 + 1,
            returns: bit % 3,
        })
}

pub(super) fn scalar(shape: ResourceShape) -> &'static str {
    ["float", "uint", "int"][usize::from(shape.returns)]
}

pub(super) fn texture_type(shape: ResourceShape) -> String {
    let (kind, access) = match shape.kind() {
        3 | 5 | TEXTURE_CUBE_ARRAY => ("2d_array", ""),
        4 => ("3d", ""),
        TEXTURE_2D_MS => ("2d_ms", ", access::read"),
        TEXTURE_2D_MS_ARRAY => ("2d_ms_array", ", access::read"),
        _ => ("2d", ""),
    };
    format!("texture{kind}<{}{access}>", scalar(shape))
}

pub(super) fn sampled(p: &Program, shape: ResourceShape) -> bool {
    shape.returns == 0
        && !matches!(shape.dimension, 1 | 4 | 9)
        && p.dx
            .as_ref()
            .is_some_and(|b| b.resources[..128].iter().any(|r| r.samplers != 0))
}

pub(super) fn declarations(p: &Program, text: &mut String, next: &mut u32) {
    for shape in shapes(p) {
        let id = shape.index();
        writeln!(
            text,
            "array<{}, 128> indexed{id} [[id({next})]];",
            texture_type(shape)
        )
        .unwrap();
        *next += 128;
        if sampled(p, shape) {
            let kind = match shape.kind() {
                3 | 5 | TEXTURE_CUBE_ARRAY => "2d_array",
                4 => "3d",
                _ => "2d",
            };
            writeln!(
                text,
                "array<texture{kind}<float>, 128> indexed_coverage{id} [[id({next})]];"
            )
            .unwrap();
            *next += 128;
        }
    }
}

pub(super) struct Resource {
    pub index: String,
    pub texture: String,
    pub coverage: String,
    pub params: String,
    pub bound: String,
    pub helper: usize,
    pub kind: u8,
    pub one_dimensional: bool,
    pub indexed: bool,
}

pub(super) struct Prototype {
    pub id: usize,
    pub kind: u8,
    pub scalar: &'static str,
    pub texture: String,
    pub one_dimensional: bool,
    pub buffer: bool,
    pub writable: bool,
    shape: Option<ResourceShape>,
}

impl Prototype {
    pub fn uses(&self, p: &Program, i: Instruction) -> bool {
        let Some(index) = i.resource_operand() else {
            return false;
        };
        let slot = i.operands[index].index();
        if let Some(shape) = self.shape {
            p.dx.as_ref().unwrap().resources[slot].index < 128 && i.resource_shape == Some(shape)
        } else {
            slot == self.id
        }
    }
}

pub(super) fn prototypes(p: &Program) -> Vec<Prototype> {
    let indexed = p.dx.as_ref().is_some_and(|b| b.indexed_shapes != 0);
    shapes(p)
        .map(|shape| Prototype {
            id: crate::dx::RESOURCE_BINDINGS + usize::from(shape.index()),
            kind: shape.kind(),
            scalar: scalar(shape),
            texture: texture_type(shape),
            one_dimensional: shape.one_dimensional(),
            buffer: shape.dimension == 1,
            writable: false,
            shape: Some(shape),
        })
        .chain(
            p.samplers
                .iter()
                .filter(|&&slot| {
                    !indexed || p.dx.as_ref().unwrap().resources[usize::from(slot)].index >= 128
                })
                .map(|&slot| Prototype {
                    id: usize::from(slot),
                    kind: p.sampler_types[usize::from(slot)],
                    scalar: super::textures::scalar(p, slot),
                    texture: super::textures::texture_type(p, slot),
                    one_dimensional: p
                        .dx
                        .as_ref()
                        .and_then(|b| b.resources.get(usize::from(slot)))
                        .is_some_and(|r| r.one_dimensional),
                    buffer: p.code.iter().any(|i| {
                        i.op == Opcode::BufferLoad && i.operands[2].index() == usize::from(slot)
                    }),
                    writable: p.dx.as_ref().is_some_and(|b| {
                        b.resources[usize::from(slot)].access & crate::dx::RESOURCE_WRITE != 0
                    }),
                    shape: None,
                }),
        )
        .collect()
}

pub(super) fn resource(
    p: &Program,
    i: Instruction,
    at: usize,
    text: &mut String,
) -> Result<Resource, Error> {
    let value = i.operands[i.resource_operand().ok_or_else(super::failure)?];
    let slot = value.index();
    let b = p.dx.as_ref().ok_or_else(super::failure)?;
    if b.indexed_shapes != 0 && b.resources[slot].index < 128 {
        let shape = i.resource_shape.ok_or_else(super::failure)?;
        let id = shape.index();
        let (raw, index) = address(p, value, at, text)?;
        if super::heap::root(p).is_some() {
            let params = format!("thufur_dx.indexed_resource{id}({raw})");
            return Ok(Resource {
                texture: format!("thufur_dx.indexed{id}({raw})"),
                coverage: format!("thufur_dx.indexed{id}({raw})"),
                bound: format!("({params}.flags & 1u) != 0u"),
                params,
                index: raw,
                helper: crate::dx::RESOURCE_BINDINGS + usize::from(id),
                kind: shape.kind(),
                one_dimensional: shape.one_dimensional(),
                indexed: true,
            });
        }
        let params = format!("thufur_dx.params->resources[{index}]");
        Ok(Resource {
            texture: format!("thufur_dx.indexed{id}[{index}]"),
            coverage: format!("thufur_dx.indexed_coverage{id}[{index}]"),
            bound: format!(
                "({raw} < 128u && ({params}.flags & 1u) != 0u && ({params}.reserved & {}u) != 0u)",
                1u32 << id
            ),
            params,
            index,
            helper: crate::dx::RESOURCE_BINDINGS + usize::from(id),
            kind: shape.kind(),
            one_dimensional: shape.one_dimensional(),
            indexed: true,
        })
    } else {
        let element = super::uav::element(p, value, at, text)?;
        let params = super::uav::params(p, slot, &element);
        Ok(Resource {
            index: slot.to_string(),
            texture: super::uav::member(p, &format!("t{slot}"), &element),
            coverage: super::uav::member(p, &format!("coverage{slot}"), &element),
            bound: format!("({params}.flags & 1u) != 0u"),
            params,
            helper: slot,
            kind: p.sampler_types[slot],
            one_dimensional: b.resources[slot].one_dimensional,
            indexed: false,
        })
    }
}

fn address(
    p: &Program,
    value: Operand,
    at: usize,
    text: &mut String,
) -> Result<(String, String), Error> {
    let slot = value.index();
    let address = if let Some(token) = value.relative {
        format!(
            "{slot}u + as_type<uint4>({}).x",
            source(
                p,
                Operand {
                    index: None,
                    token,
                    relative: None
                },
                true
            )?
        )
    } else {
        format!("{slot}u")
    };
    let raw = format!("resource{at}");
    let index = format!("resource_index{at}");
    writeln!(
        text,
        "uint {raw} = {address};\nuint {index} = min({raw}, 127u);"
    )
    .unwrap();
    Ok((raw, index))
}

pub(super) fn sample_query(
    p: &Program,
    i: Instruction,
    at: usize,
    text: &mut String,
) -> Result<(String, String), Error> {
    let value = i.operands[1];
    if p.dx.as_ref().is_some_and(|b| b.indexed_shapes != 0) {
        let (raw, index) = address(p, value, at, text)?;
        let params = if super::heap::root(p).is_some() {
            let shape = i.resource_shape.ok_or_else(super::failure)?;
            let id = shape.index();
            let params = format!("thufur_dx.indexed_resource{id}({raw})");
            return Ok((
                format!("(({params}.flags & 17u) == 17u ? {params}.elements : 0u)"),
                format!("({params}.flags & 8u) != 0u"),
            ));
        } else {
            format!("thufur_dx.params->resources[{index}]")
        };
        Ok((
            format!("({raw} < 128u && ({params}.flags & 17u) == 17u ? {params}.elements : 0u)"),
            format!("({params}.flags & 8u) != 0u"),
        ))
    } else {
        let resource = resource(p, i, at, text)?;
        Ok((
            format!(
                "({} ? {}.get_num_samples() : 0u)",
                resource.bound, resource.texture
            ),
            format!("({}.flags & 8u) != 0u", resource.params),
        ))
    }
}
