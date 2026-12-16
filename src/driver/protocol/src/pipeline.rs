//! Pipelines a DX context needs, prepared before the batch that names them
//! runs.
//!
//! A driver marks a draw or dispatch whose pipeline the device may not have
//! with PIPELINE_NEEDED. Before a render batch starts, the device follows its
//! state commands up to each mark on a copy of the context's bindings and
//! starts every build the marks need, side by side; the batch starts once
//! they are built. Until then a preemption returns it to its driver and other
//! contexts run, so a long compile never meets Windows' GPU timeout. The scan stops at the first
//! command that is neither state nor work, since a definition may change what
//! a later binding names; a mark past it is prepared where it stands, so a
//! driver ends its batch before marking after such a command.
//!
//! A build can take seconds, and a batch waiting for one at the head of the
//! render node holds every packet behind it: Windows resubmits a preempted
//! batch first again, finds no progress and resets the engine. A driver
//! that knows it adds pipelines therefore sends them ahead in a batch that
//! begins with PIPELINE_SCAN, whose payload is a stream of state commands
//! and marks. The device prepares those marks from a copy of the context's
//! bindings and lets the batch complete without waiting for the builds,
//! which the driver then waits for on the CPU (REG_PIPELINES_BUILDING), as a
//! native driver compiles in its own thread, before it submits the work.
use crate::{registers::*, word};

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Draw = PIPELINE_DRAW,
    DrawIndirect = PIPELINE_DRAW_INDIRECT,
    DrawAuto = PIPELINE_DRAW_AUTO,
    Dispatch = PIPELINE_DISPATCH,
    DispatchIndirect = PIPELINE_DISPATCH_INDIRECT,
}

impl Kind {
    fn decode(value: u32) -> Option<Self> {
        Some(match value {
            PIPELINE_DRAW => Self::Draw,
            PIPELINE_DRAW_INDIRECT => Self::DrawIndirect,
            PIPELINE_DRAW_AUTO => Self::DrawAuto,
            PIPELINE_DISPATCH => Self::Dispatch,
            PIPELINE_DISPATCH_INDIRECT => Self::DispatchIndirect,
            _ => return None,
        })
    }
}

/// PIPELINE_NEEDED's payload: the slot that takes the pipeline the context's
/// bound state describes, and what will use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needed {
    pub slot: u32,
    pub kind: Kind,
}

impl Needed {
    pub const BYTES: usize = 8;

    pub fn words(self) -> [u32; 2] {
        [self.slot, self.kind as u32]
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        (data.len() == Self::BYTES && word(data, 0) < PIPELINE_SLOTS).then_some(())?;
        Some(Self {
            slot: word(data, 0),
            kind: Kind::decode(word(data, 4))?,
        })
    }
}

/// What a command is to the scan ahead of a batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Changes only the context's bound state; the scan applies it.
    State,
    /// Changes neither bindings nor what they name; the scan passes it.
    Work,
    /// Ends the scan.
    Stop,
}

pub fn class(opcode: u32) -> Class {
    match opcode {
        // Shader stages, constant buffers and their offsets, resources,
        // samplers, input layout, vertex and index buffers, topology,
        // targets, blend, depth, rasterizer, viewports, scissors, stream
        // output and UAVs.
        1148..=1151
        | 1157..=1164
        | 1174
        | 1175
        | 1206
        | 1220..=1225
        | 1250
        | 1268
        | 1284..=1287 => Class::State,
        // Draws, dispatches, clears, copies, transfers, updates, mipmap
        // generation, queries, predication, fences, structure counts, and
        // the pipeline commands themselves.
        1101
        | 1102
        | 1152..=1156
        | 1169..=1172
        | 1176..=1179
        | 1181
        | 1182
        | 1209
        | 1210
        | 1215
        | 1216
        | 1238
        | 1240..=1244
        | 1247..=1249
        | 1251..=1254
        | 1258 => Class::Work,
        CLEAR_VIEW | SET_PIPELINE | PIPELINE_NEEDED | PIPELINE_SCAN => Class::Work,
        // A D3D12 list's vertex and index buffers, and the stencil, depth
        // bias and strip cut state its pipeline and list set.
        D12_VERTEX_BUFFERS | D12_INDEX_BUFFER | D12_DYNAMIC => Class::State,
        // Root arguments and descriptor heaps are data the shaders read at
        // run time, not part of a pipeline; barriers, copies, fills,
        // indirect work, resolves and predication change no bindings. A
        // D3D12 list sets its root arguments before nearly every draw, so a
        // scan that stopped there prepared one pipeline a batch, and the
        // queue's new pipelines compiled one after another.
        D12_ROOT | D12_HEAPS | D12_COPY_BUFFER | D12_COPY_IMAGE | D12_BARRIER | D12_FILL
        | D12_INDIRECT | D12_RESOLVE | D12_PREDICATE => Class::Work,
        _ => Class::Stop,
    }
}
