//! The copy engine: copies and fills within the segment, and readbacks of
//! the surfaces it pages out, recorded on the render queue in the order the
//! device submits them.
use super::{INVALID, Vulkan, submission::Node};
use crate::backend::*;
use ash::vk;
use std::ptr::NonNull;
use thufur_svga::transfer;

/// The copy engine's node behind a handle `Completion::node` made.
fn copy_node<'a>(node: Handle) -> Option<&'a mut Node> {
    // SAFETY: The device passes a node it holds and uses no other reference
    // to it during the call.
    unsafe { node.cast::<Node>().as_mut() }.filter(|node| node.engine == THUFUR_COPY_ENGINE)
}

/// Whether `bytes` from `offset` are whole words inside `size` bytes.
fn words(offset: u64, bytes: u64, size: u64) -> bool {
    bytes != 0
        && (offset | bytes).is_multiple_of(4)
        && offset.checked_add(bytes).is_some_and(|end| end <= size)
}

/// Each engine keeps its readback until the device asks for the next.
pub(super) fn pixels(held: &mut Vec<u8>, bytes: usize) -> Option<NonNull<u8>> {
    if held.len() < bytes {
        held.try_reserve_exact(bytes - held.len()).ok()?;
        held.resize(bytes, 0);
    }
    NonNull::new(held.as_mut_ptr())
}

impl Copies for Vulkan {
    fn copy(&self, node: Handle, segment: Handle, source: u64, target: u64, bytes: u64) -> i32 {
        let Some((buffer, size)) = self.segment_buffer(segment) else {
            return INVALID;
        };
        if copy_node(node).is_none()
            || !words(source, bytes, size)
            || !words(target, bytes, size)
            || (source < target + bytes && target < source + bytes)
        {
            return INVALID;
        }
        let region = vk::BufferCopy {
            src_offset: source,
            dst_offset: target,
            size: bytes,
        };
        self.record(|device, commands| {
            // SAFETY: The buffer is recording and the segment outlives it.
            unsafe { device.cmd_copy_buffer(commands, buffer, buffer, &[region]) };
        });
        0
    }

    fn poll(&self, node: Handle) -> i32 {
        if copy_node(node).is_none() {
            return INVALID;
        }
        self.complete()
    }

    fn fill_segment(
        &self,
        node: Handle,
        segment: Handle,
        offset: u64,
        bytes: u64,
        value: u32,
    ) -> i32 {
        let Some((buffer, size)) = self.segment_buffer(segment) else {
            return INVALID;
        };
        if copy_node(node).is_none() || !words(offset, bytes, size) {
            return INVALID;
        }
        self.record(|device, commands| {
            // SAFETY: As in `copy`.
            unsafe { device.cmd_fill_buffer(commands, buffer, offset, bytes, value) };
        });
        0
    }

    fn fill(&self, buffer: Handle) -> Option<u64> {
        Stream::fill(self, buffer)
    }

    fn read_buffer(&self, completion: Handle, bytes: usize) -> Option<NonNull<u8>> {
        pixels(&mut copy_node(completion)?.pixels, bytes)
    }

    /// Reads at once, after the work recorded before, which includes the
    /// source's copy.
    fn read_begin(
        &self,
        completion: Handle,
        slot: u32,
        face: u32,
        level: u32,
        plans: &[transfer::Plan],
        count: u32,
        data: &mut [u8],
    ) -> Status {
        let Some(node) = copy_node(completion).filter(|node| node.read.is_none()) else {
            return Status::Failed(INVALID);
        };
        node.read = Some(Residency::read(self, slot, face, level, plans, count, data));
        Status::Done
    }

    fn read_poll(&self, completion: Handle) -> Status {
        match copy_node(completion).and_then(|node| node.read.take()) {
            Some(0) => Status::Done,
            Some(failure) => Status::Failed(failure),
            None => Status::Failed(INVALID),
        }
    }
}
