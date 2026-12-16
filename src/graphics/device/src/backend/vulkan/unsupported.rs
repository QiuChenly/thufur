//! The interfaces the Vulkan backend does not implement yet: each call
//! fails and is reported, so the device and its guest see the truth.
use super::{Vulkan, unsupported};
use crate::backend::*;
use std::ffi::c_void;
use thufur_svga::transfer;

const FAILED: i32 = -1;

impl Targets for Vulkan {
    fn clear_buffer(
        &self,
        buffer: Handle,
        first: u32,
        count: u32,
        pixel: &[u8],
        rectangles: &[ThufurClearRect],
    ) -> bool {
        self.clear_row(buffer, first, count, pixel, rectangles)
    }

    fn clear_group(&self, group: &ThufurTargetClear) -> bool {
        self.clear_targets(group)
    }

    fn maximum(&self) -> u32 {
        self.context
            .limits
            .max_color_attachments
            .min(THUFUR_COLOR_TARGETS)
    }

    /// Stipples would need a strip's records drawn as one strip, whose
    /// counter Vulkan keeps; guests draw them themselves.
    fn lines(&self) -> Lines {
        let features = &self.context.features;
        Lines {
            smooth: features.smooth_lines,
            stippled: false,
            widths: [features.line_width; 2],
        }
    }
}

impl AsyncOps for Vulkan {
    fn discard(&self) {}

    fn poll(&self) -> Status {
        Status::Done
    }

    fn queued(&self) -> Queue {
        Queue::Empty
    }

    fn shader_define(
        &self,
        slot: u32,
        stage: u32,
        tokens: &[u8],
        _wake: extern "C" fn(*mut c_void),
        _data: *mut c_void,
    ) -> Status {
        Shaders::define(self, slot, stage, tokens)
    }

    fn shader_prefetch(
        &self,
        _stage: u32,
        _tokens: &[u8],
        _wake: extern "C" fn(*mut c_void),
        _data: *mut c_void,
    ) -> Status {
        Status::Done
    }

    fn read_begin(
        &self,
        _slot: u32,
        _face: u32,
        _level: u32,
        _plan: &transfer::Plan,
        _count: u32,
        _bytes: usize,
        _wake: Wake,
        _data: *mut c_void,
    ) -> Status {
        unsupported("asynchronous reads", Status::Failed(FAILED))
    }

    fn read_poll(&self) -> (Status, *const u8) {
        unsupported(
            "asynchronous reads",
            (Status::Failed(FAILED), std::ptr::null()),
        )
    }

    fn draw(&self, draw: &ThufurDraw, _wake: Wake, _data: *mut c_void) -> Status {
        Renderer::draw(self, draw)
    }
}
