//! Batches and the engines' completion timelines. Both engines record on
//! the one queue, in the order the device submits their work, and the
//! backend runs it to completion whenever a batch or a host submission
//! ends, so a sealed token is complete at once and nothing wakes the device
//! later.
use super::{INVALID, RENDERER, Vulkan};
use crate::backend::*;
use std::ffi::c_void;

/// An engine's timeline. The copy engine's lends the staging its
/// readbacks land in and keeps the outcome of the one it started.
pub(super) struct Node {
    pub engine: u32,
    pub pixels: Vec<u8>,
    pub read: Option<i32>,
}

/// What a sealed submission came to: zero, or the backend's error.
struct Token(i32);

impl Vulkan {
    /// Runs what was recorded, latching a failure until recovery.
    pub(super) fn complete(&self) -> i32 {
        if self.failed.get() || !self.flush() {
            self.failed.set(true);
            return RENDERER;
        }
        0
    }
}

impl Completion for Vulkan {
    fn destroy(&self, node: Handle) {
        if !node.is_null() {
            // SAFETY: `node` made the node, which the device destroys once.
            drop(unsafe { Box::from_raw(node.cast::<Node>()) });
        }
    }

    fn begin(&self, node: Handle, _serial: u64) -> bool {
        !node.is_null()
    }

    fn poll(&self, token: Handle) -> i32 {
        // SAFETY: `seal` made the token, which lives until `release`.
        unsafe { token.cast::<Token>().as_ref() }.map_or(INVALID, |token| token.0)
    }

    fn release(&self, token: Handle) {
        if !token.is_null() {
            // SAFETY: `seal` made the token, which the device releases once.
            drop(unsafe { Box::from_raw(token.cast::<Token>()) });
        }
    }

    fn node(&self, node: u32, _serial: u64) -> Handle {
        if node > THUFUR_COPY_ENGINE {
            return std::ptr::null_mut();
        }
        let node = Node {
            engine: node,
            pixels: Vec::new(),
            read: None,
        };
        Box::into_raw(Box::new(node)).cast()
    }

    fn seal(
        &self,
        node: Handle,
        token: &mut Handle,
        _wake: Option<Wake>,
        _data: *mut c_void,
    ) -> bool {
        if node.is_null() {
            return false;
        }
        *token = Box::into_raw(Box::new(Token(self.complete()))).cast();
        true
    }
}

impl Batch for Vulkan {
    fn begin(&self) -> i32 {
        if self.failed.get() { RENDERER } else { 0 }
    }

    fn finish(&self) -> i32 {
        self.complete()
    }
}

impl AsyncBatch for Vulkan {
    fn submit(&self) -> i32 {
        self.complete()
    }

    fn poll(&self) -> i32 {
        if self.failed.get() { RENDERER } else { 0 }
    }

    fn pause(&self) -> i32 {
        self.complete()
    }
}

impl Recovery for Vulkan {
    fn recover(&self) -> i32 {
        self.flush();
        i32::from(self.failed.replace(false))
    }
}
