//! Shader slots: the tokens each holds, checked when defined, and the
//! programs they make: a legacy one for the image kinds a draw binds to its
//! samplers, a DX one as it is.
use super::{INVALID, Vulkan};
use crate::backend::*;
use ash::vk::ShaderStageFlags as Stages;
use std::{cell::LazyCell, collections::HashMap, rc::Rc};
use thufur_shader::{
    bytecode::{Opcode, Stage},
    program::{Program, Semantic},
    reflection::{StorageBinding, storage_bindings},
    spirv::{self, dx},
};

struct Defined {
    tokens: Rc<[u8]>,
    /// Which definition this is, for what is made from it.
    id: u64,
    /// The sampler types the program declares, two bits a sampler.
    declared: u32,
    dx: bool,
}

/// A program for one set of bound image kinds, with its packed constants.
pub struct Compiled {
    pub id: u64,
    /// The sampler types it was made for.
    pub types: u32,
    pub program: Program,
    pub constants: Vec<spirv::Constant>,
    /// A DX program's texture arguments and the sampler slots it samples
    /// with.
    pub resources: Vec<dx::Resource>,
    pub samplers: u16,
    /// The buffers a stage binds directly, in binding order.
    pub storage: Vec<StorageBinding>,
}

#[derive(Default)]
pub struct Programs {
    defined: HashMap<(u32, u32), Defined>,
    last: u64,
    compiled: HashMap<(u64, u32), Rc<Compiled>>,
}

fn compiled(id: u64, types: u32, program: Program) -> Result<Compiled, i32> {
    let (resources, samplers) = if program.dx.is_some() {
        dx::resources(&program).map_err(|_| INVALID)?
    } else {
        (Vec::new(), 0)
    };
    Ok(Compiled {
        id,
        types,
        constants: spirv::constants(&program),
        storage: match &program.dx {
            Some(b) if b.root.is_none() => storage_bindings(b).collect(),
            _ => Vec::new(),
        },
        program,
        resources,
        samplers,
    })
}

/// Two bits a sampler, of the types `legacy::sampling` takes.
fn types(p: &Program) -> u32 {
    p.samplers.iter().fold(0, |types, &s| {
        types | u32::from(p.sampler_types[usize::from(s)] - 2) << (2 * s)
    })
}

impl Vulkan {
    /// A stage's program in `slot`, its samplers typed as `bound` says
    /// where bit `s` of `mask` is set and as declared elsewhere.
    pub(super) fn program(
        &self,
        stage: u32,
        slot: u32,
        bound: u32,
        mask: u32,
    ) -> Result<Rc<Compiled>, i32> {
        let mut programs = self.programs.borrow_mut();
        let defined = programs.defined.get(&(stage, slot)).ok_or(INVALID)?;
        let pick = (0..16)
            .filter(|s| mask & 1 << s != 0)
            .fold(0, |bits, s| bits | 3 << (2 * s));
        let types = if defined.dx {
            0
        } else {
            defined.declared & !pick | bound & pick
        };
        let (id, tokens, is_dx) = (defined.id, defined.tokens.clone(), defined.dx);
        if let Some(compiled) = programs.compiled.get(&(id, types)) {
            return Ok(compiled.clone());
        }
        let program = if is_dx {
            Program::parse(&tokens, stage)
        } else {
            let tokens =
                thufur_shader::legacy::sampling(&tokens, stage, types).map_err(|_| INVALID)?;
            Program::parse(&tokens, stage)
        }
        .map_err(|_| INVALID)?;
        let compiled = Rc::new(compiled(id, types, program)?);
        programs.compiled.insert((id, types), compiled.clone());
        Ok(compiled)
    }

    /// What a DX program needs that the device lacks.
    fn missing_feature(&self, program: &Program) -> Option<&'static str> {
        let bindings = program.dx.as_ref()?;
        let features = &self.context.features;
        let inputs = || program.inputs.values().flatten();
        let outputs = || program.outputs.values().flatten();
        let stores = match program.stage {
            Stage::Vertex | Stage::Hull | Stage::Domain | Stage::Geometry => features.vertex_stores,
            Stage::Fragment => features.fragment_stores,
            _ => true,
        };
        let writes = || {
            bindings
                .buffers
                .range(THUFUR_DX_RESOURCES..THUFUR_STORAGE_CONSTANT_BASE)
                .next()
                .is_some()
        };
        let resources =
            LazyCell::new(|| dx::resources(program).map_or(Vec::new(), |(resources, _)| resources));
        let cube_arrays = || resources.iter().any(|r| r.shape == dx::Shape::CubeArray);
        let images = || resources.iter().any(|r| r.access != dx::Access::View);
        let typed = || storage_bindings(bindings).any(|b| b.written_typed());
        if !features.clip_distance && outputs().any(|d| d.semantic.clip_distance()) {
            Some("clip distances")
        } else if !features.cull_distance
            && outputs().any(|d| matches!(d.semantic, Semantic::Usage(14, 6 | 7)))
        {
            Some("cull distances")
        } else if !features.geometry && inputs().any(|d| d.semantic == Semantic::Usage(14, 3)) {
            Some("primitive IDs in pixel shaders")
        } else if !features.viewports && inputs().any(|d| d.semantic == Semantic::Usage(14, 10)) {
            Some("viewport indices in pixel shaders")
        } else if !features.sample_shading
            && (inputs().any(|d| d.sample || d.semantic == Semantic::Usage(14, 8))
                || program.code.iter().any(|i| {
                    matches!(
                        i.op,
                        Opcode::EvalCentroid | Opcode::EvalSampleIndex | Opcode::EvalSnapped
                    )
                }))
        {
            Some("sample-rate shading")
        } else if !features.gather_offsets
            && (program.code.iter())
                .any(|i| matches!(i.op, Opcode::Gather4Offset | Opcode::Gather4OffsetCompare))
        {
            Some("gathers at computed offsets")
        } else if !features.cube_arrays && cube_arrays() {
            Some("cube array views")
        } else if !stores && (writes() || images()) {
            Some("UAVs in this stage")
        } else if !features.storage_images && (images() || typed()) {
            Some("typed UAVs")
        } else if !features.compute_derivatives && bindings.compute_derivatives() {
            Some("compute shader derivatives")
        } else if program.code.iter().any(|i| i.op.wave())
            && !features.waves.contains(match program.stage {
                Stage::Vertex => Stages::VERTEX,
                Stage::Fragment => Stages::FRAGMENT,
                Stage::Geometry => Stages::GEOMETRY,
                Stage::Hull => Stages::TESSELLATION_CONTROL,
                Stage::Domain => Stages::TESSELLATION_EVALUATION,
                Stage::Compute => Stages::COMPUTE,
            })
        {
            Some("32-lane waves")
        } else if !self.wide_views()
            && (program.code.iter()).any(|i| {
                matches!(i.op, Opcode::WideAtomic | Opcode::WideAtomicCompareExchange)
                    && i.operands[1].kind() == 10
            })
        {
            Some("64-bit image atomics")
        } else if !features.tiled
            && (program.code.iter()).any(|i| i.status.is_some() || i.lod_clamp.is_some())
        {
            Some("tiled resource feedback and level clamps")
        } else if !features.indexed_bindings
            && (dx::indexed_views(program)
                || dx::indexed_samplers(program)
                || (bindings.root.is_none()
                    && program
                        .code
                        .iter()
                        .any(|i| i.op == Opcode::ConstantLoadIndexed)))
        {
            Some("dynamically indexed shader bindings")
        } else {
            None
        }
    }

    /// An SM5-only stage's program, refused if the device lacks what it
    /// needs.
    pub(super) fn native_program(&self, stage: u32, tokens: &[u8]) -> Result<Compiled, i32> {
        let program = Program::parse(tokens, stage).map_err(|_| INVALID)?;
        if program.dx.is_none() {
            return Err(INVALID);
        }
        if let Some(what) = self.missing_feature(&program) {
            return Err(super::unsupported(what, INVALID));
        }
        let mut programs = self.programs.borrow_mut();
        programs.last += 1;
        compiled(programs.last, 0, program)
    }

    /// Forgets a slot's definition and what was made from it.
    fn forget(&self, stage: u32, slot: u32) {
        let Some(old) = self.programs.borrow_mut().defined.remove(&(stage, slot)) else {
            return;
        };
        self.programs
            .borrow_mut()
            .compiled
            .retain(|&(id, _), _| id != old.id);
        self.evict_pipelines(old.id);
    }
}

impl Shaders for Vulkan {
    fn define(&self, slot: u32, stage: u32, tokens: &[u8]) -> Status {
        if stage > 2 || stage == 2 && !self.context.features.geometry {
            return Status::Failed(super::unsupported("geometry shaders", INVALID));
        }
        let Ok(program) = Program::parse(tokens, stage) else {
            return Status::Failed(INVALID);
        };
        if let Some(what) = self.missing_feature(&program) {
            return Status::Failed(super::unsupported(what, INVALID));
        }
        // A program the emitter cannot translate fails here, not at a draw.
        let alone = spirv::Linkage {
            targets: program.color_mask,
            ..Default::default()
        };
        let translated = if program.dx.is_some() {
            dx::translate(&program, &alone, &dx::Interface::default()).is_ok()
        } else {
            spirv::translate(&program, &alone, 0).is_ok()
        };
        if !translated {
            return Status::Failed(INVALID);
        }
        self.forget(stage, slot);
        let mut programs = self.programs.borrow_mut();
        programs.last += 1;
        let defined = Defined {
            tokens: tokens.into(),
            id: programs.last,
            declared: if program.dx.is_some() {
                0
            } else {
                types(&program)
            },
            dx: program.dx.is_some(),
        };
        programs.defined.insert((stage, slot), defined);
        Status::Done
    }

    fn destroy(&self, slot: u32, stage: u32) -> i32 {
        self.forget(stage, slot);
        0
    }
}
