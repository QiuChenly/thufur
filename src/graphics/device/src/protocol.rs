// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! The SVGA protocol the guest speaks: registers, capabilities, FIFO
//! commands and SVGA3D formats, with the SVGA3D command numbers from
//! `thufur-driver-protocol`.
//!
//! The numbers follow the headers VMware publishes with the vmwgfx driver in
//! Linux (svga_reg.h and the svga3d_*.h family), under their MIT option:
//!
//! Copyright 1998-2021 VMware, Inc.
//!
//! Permission is hereby granted, free of charge, to any person
//! obtaining a copy of this software and associated documentation
//! files (the "Software"), to deal in the Software without
//! restriction, including without limitation the rights to use, copy,
//! modify, merge, publish, distribute, sublicense, and/or sell copies
//! of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be
//! included in all copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
//! EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
//! MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//! NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS
//! BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN
//! ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
//! CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

pub use thufur_driver_protocol::svga3d::*;

pub const SVGA3D_A8R8G8B8: u32 = 2;
pub const SVGA3D_ALPHA8: u32 = 32;
pub const SVGA3D_BUFFER: u32 = 37;
pub const SVGA3D_HWVERSION_WS65_B1: u32 = 131072;
pub const SVGA3D_HWVERSION_WS8_B1: u32 = 131073;
pub const SVGA3D_LUMINANCE8: u32 = 11;
pub const SVGA3D_NV12: u32 = 44;
pub const SVGA3D_R8_UNORM: u32 = 93;
pub const SVGA3D_R8G8_UNORM: u32 = 84;
pub const SVGA3D_R8G8B8A8_UNORM: u32 = 68;
pub const SVGA3D_SURFACE_AUTOGENMIPMAPS: u32 = 1024;
pub const SVGA3D_SURFACE_HINT_DEPTHSTENCIL: u32 = 128;
pub const SVGA3D_SURFACE_HINT_DYNAMIC: u32 = 4;
pub const SVGA3D_SURFACE_HINT_RENDERTARGET: u32 = 64;
pub const SVGA3D_SURFACE_HINT_STATIC: u32 = 2;
pub const SVGA3D_SURFACE_HINT_TEXTURE: u32 = 32;
pub const SVGA3D_UYVY: u32 = 42;
pub const SVGA3D_X8R8G8B8: u32 = 1;
pub const SVGA3D_YUY2: u32 = 43;
pub const SVGA3D_YV12: u32 = 121;
pub const SVGA3D_Z_D15S1: u32 = 10;
pub const SVGA3D_Z_D16: u32 = 8;
pub const SVGA3D_Z_D32: u32 = 7;
pub const SVGA_BIOS_PORT: u32 = 2;
pub const SVGA_CAP_3D: u32 = 16384;
pub const SVGA_CAP_ALPHA_CURSOR: u32 = 512;
pub const SVGA_CAP_CAP2_REGISTER: u32 = 1 << 31;
pub const SVGA_CAP2_INTRA_SURFACE_COPY: u32 = 1 << 1;
pub const SVGA_CAP2_DX2: u32 = 1 << 2;
pub const SVGA_CAP2_DX3: u32 = 1 << 10;
pub const SVGA_CAP2_FRAME_TYPE: u32 = 1 << 11;
pub const SVGA_CAP2_CURSOR_MOB: u32 = 1 << 7;
pub const SVGA_CAP2_EXTRA_REGS: u32 = 1 << 14;
pub const SVGA_REG_CURSOR_MOBID: u32 = 65;
pub const SVGA_REG_CURSOR_MAX_BYTE_SIZE: u32 = 66;
pub const SVGA_REG_CURSOR_MAX_DIMENSION: u32 = 67;
/// CURSOR4_ON, X, Y and SCREEN_ID follow in turn.
pub const SVGA_REG_CURSOR4_ON: u32 = 70;
pub const SVGA_REG_CURSOR4_SCREEN_ID: u32 = 73;
pub const SVGA_REG_CURSOR4_SUBMIT: u32 = 74;
pub const SVGA_CAP_CMD_BUFFERS_2: u32 = 67108864;
pub const SVGA_CAP_COMMAND_BUFFERS: u32 = 16777216;
pub const SVGA_CAP_CURSOR: u32 = 32;
pub const SVGA_CAP_CURSOR_BYPASS: u32 = 64;
pub const SVGA_CAP_CURSOR_BYPASS_2: u32 = 128;
pub const SVGA_CAP_DX: u32 = 268435456;
pub const SVGA_CAP_EXTENDED_FIFO: u32 = 32768;
pub const SVGA_CAP_GBOBJECTS: u32 = 134217728;
pub const SVGA_CAP_GMR: u32 = 1048576;
pub const SVGA_CAP_GMR2: u32 = 4194304;
pub const SVGA_CAP_IRQMASK: u32 = 262144;
pub const SVGA_CAP_PITCHLOCK: u32 = 131072;
pub const SVGA_CAP_RECT_COPY: u32 = 2;
pub const SVGA_CAP_SCREEN_OBJECT_2: u32 = 8388608;
pub const SVGA_CMD_ANNOTATION_COPY: u32 = 40;
pub const SVGA_CMD_ANNOTATION_FILL: u32 = 39;
pub const SVGA_CMD_BLIT_GMRFB_TO_SCREEN: u32 = 37;
pub const SVGA_CMD_BLIT_SCREEN_TO_GMRFB: u32 = 38;
pub const SVGA_CMD_DEFINE_ALPHA_CURSOR: u32 = 22;
pub const SVGA_CMD_DEFINE_CURSOR: u32 = 19;
pub const SVGA_CMD_DEFINE_GMR2: u32 = 41;
pub const SVGA_CMD_DEFINE_GMRFB: u32 = 36;
pub const SVGA_CMD_DEFINE_SCREEN: u32 = 34;
pub const SVGA_CMD_DESTROY_SCREEN: u32 = 35;
pub const SVGA_CMD_FENCE: u32 = 30;
pub const SVGA_CMD_FRONT_ROP_FILL: u32 = 29;
pub const SVGA_CMD_INVALID_CMD: u32 = 0;
pub const SVGA_CMD_RECT_COPY: u32 = 3;
pub const SVGA_CMD_RECT_ROP_COPY: u32 = 14;
pub const SVGA_CMD_REMAP_GMR2: u32 = 42;
pub const SVGA_CMD_UPDATE: u32 = 1;
pub const SVGA_CMD_UPDATE_VERBOSE: u32 = 25;
pub const SVGA_CURSOR_ON_HIDE: u32 = 0;
pub const SVGA_CURSOR_ON_SHOW: u32 = 1;
pub const SVGA_FIFO_3D_CAPS: u32 = 32;
pub const SVGA_FIFO_3D_CAPS_LAST: u32 = 287;
pub const SVGA_FIFO_3D_HWVERSION: u32 = 7;
pub const SVGA_FIFO_3D_HWVERSION_REVISED: u32 = 17;
pub const SVGA_FIFO_BUSY: u32 = 290;
pub const SVGA_FIFO_CAPABILITIES: u32 = 4;
pub const SVGA_FIFO_CAP_CURSOR_BYPASS_3: u32 = 16;
pub const SVGA_FIFO_CAP_FENCE: u32 = 1;
pub const SVGA_FIFO_CAP_GMR2: u32 = 256;
pub const SVGA_FIFO_CAP_SCREEN_OBJECT: u32 = 128;
pub const SVGA_FIFO_CAP_SCREEN_OBJECT_2: u32 = 512;
pub const SVGA_FIFO_CURSOR_COUNT: u32 = 12;
pub const SVGA_FIFO_CURSOR_LAST_UPDATED: u32 = 13;
pub const SVGA_FIFO_CURSOR_ON: u32 = 9;
pub const SVGA_FIFO_CURSOR_SCREEN_ID: u32 = 15;
pub const SVGA_FIFO_CURSOR_X: u32 = 10;
pub const SVGA_FIFO_CURSOR_Y: u32 = 11;
pub const SVGA_FIFO_FENCE: u32 = 6;
pub const SVGA_FIFO_FENCE_GOAL: u32 = 289;
pub const SVGA_FIFO_FLAGS: u32 = 5;
pub const SVGA_FIFO_FLAG_NONE: u32 = 0;
pub const SVGA_FIFO_MAX: u32 = 1;
pub const SVGA_FIFO_MIN: u32 = 0;
pub const SVGA_FIFO_STOP: u32 = 3;
pub const SVGA_INDEX_PORT: u32 = 0;
pub const SVGA_IRQFLAG_ANY_FENCE: u32 = 1;
pub const SVGA_IRQFLAG_COMMAND_BUFFER: u32 = 8;
pub const SVGA_IRQFLAG_ERROR: u32 = 16;
pub const SVGA_IRQFLAG_FENCE_GOAL: u32 = 4;
pub const SVGA_IRQFLAG_FIFO_PROGRESS: u32 = 2;
pub const SVGA_IRQFLAG_REG_FENCE_GOAL: u32 = 32;
pub const SVGA_IRQSTATUS_PORT: u32 = 8;
pub const SVGA_PALETTE_BASE: u32 = 1024;
pub const SVGA_REG_BITS_PER_PIXEL: u32 = 7;
pub const SVGA_REG_BLUE_MASK: u32 = 11;
pub const SVGA_REG_BUSY: u32 = 22;
pub const SVGA_REG_BYTES_PER_LINE: u32 = 12;
pub const SVGA_REG_CAP2: u32 = 59;
pub const SVGA_REG_CAPABILITIES: u32 = 17;
pub const SVGA_REG_CMD_PREPEND_HIGH: u32 = 54;
pub const SVGA_REG_CMD_PREPEND_LOW: u32 = 53;
pub const SVGA_REG_COMMAND_HIGH: u32 = 49;
pub const SVGA_REG_COMMAND_LOW: u32 = 48;
pub const SVGA_REG_CONFIG_DONE: u32 = 20;
pub const SVGA_REG_CURSOR_ID: u32 = 24;
pub const SVGA_REG_CURSOR_ON: u32 = 27;
pub const SVGA_REG_CURSOR_X: u32 = 25;
pub const SVGA_REG_CURSOR_Y: u32 = 26;
pub const SVGA_REG_DEPTH: u32 = 6;
pub const SVGA_REG_DEV_CAP: u32 = 52;
pub const SVGA_REG_ENABLE: u32 = 1;
pub const SVGA_REG_FB_OFFSET: u32 = 14;
pub const SVGA_REG_FB_SIZE: u32 = 16;
pub const SVGA_REG_FB_START: u32 = 13;
pub const SVGA_REG_FENCE: u32 = 69;
pub const SVGA_REG_FENCE_GOAL: u32 = 84;
pub const SVGA_REG_FIFO_CAPS: u32 = 68;
pub const SVGA_REG_GMRS_MAX_PAGES: u32 = 46;
pub const SVGA_REG_GMR_DESCRIPTOR: u32 = 42;
pub const SVGA_REG_GMR_ID: u32 = 41;
pub const SVGA_REG_GMR_MAX_DESCRIPTOR_LENGTH: u32 = 44;
pub const SVGA_REG_GMR_MAX_IDS: u32 = 43;
pub const SVGA_REG_GREEN_MASK: u32 = 10;
pub const SVGA_REG_GUEST_DRIVER_ID: u32 = 61;
pub const SVGA_REG_GUEST_DRIVER_VERSION1: u32 = 62;
pub const SVGA_REG_GUEST_DRIVER_VERSION2: u32 = 63;
pub const SVGA_REG_GUEST_DRIVER_VERSION3: u32 = 64;
pub const SVGA_REG_GUEST_ID: u32 = 23;
pub const SVGA_REG_HEIGHT: u32 = 3;
pub const SVGA_REG_HOST_BITS_PER_PIXEL: u32 = 28;
pub const SVGA_REG_ID: u32 = 0;
pub const SVGA_REG_IRQMASK: u32 = 33;
pub const SVGA_REG_IRQ_STATUS: u32 = 82;
pub const SVGA_REG_MAX_HEIGHT: u32 = 5;
pub const SVGA_REG_MAX_PRIMARY_MEM: u32 = 50;
pub const SVGA_REG_MAX_WIDTH: u32 = 4;
pub const SVGA_REG_MEMORY_SIZE: u32 = 47;
pub const SVGA_REG_MEM_REGS: u32 = 30;
pub const SVGA_REG_MEM_SIZE: u32 = 19;
pub const SVGA_REG_MEM_START: u32 = 18;
pub const SVGA_REG_MOB_MAX_SIZE: u32 = 57;
pub const SVGA_REG_NUM_DISPLAYS: u32 = 31;
pub const SVGA_REG_PITCHLOCK: u32 = 32;
pub const SVGA_REG_PSEUDOCOLOR: u32 = 8;
pub const SVGA_REG_RED_MASK: u32 = 9;
pub const SVGA_REG_SCRATCH_SIZE: u32 = 29;
pub const SVGA_REG_SCREENTARGET_MAX_HEIGHT: u32 = 56;
pub const SVGA_REG_SCREENTARGET_MAX_WIDTH: u32 = 55;
pub const SVGA_REG_SUGGESTED_GBOBJECT_MEM_SIZE_KB: u32 = 51;
pub const SVGA_REG_SYNC: u32 = 21;
pub const SVGA_REG_TRACES: u32 = 45;
pub const SVGA_REG_VRAM_SIZE: u32 = 15;
pub const SVGA_REG_WIDTH: u32 = 2;
pub const SVGA_REMAP_GMR2_PPN64: u32 = 2;
pub const SVGA_REMAP_GMR2_SINGLE_PPN: u32 = 4;
pub const SVGA_REMAP_GMR2_VIA_GMR: u32 = 1;
pub const SVGA_SCRATCH_BASE: u32 = 1792;
pub const SVGA_VALUE_PORT: u32 = 1;

// Not in those headers: this device's own limits and values, some under names
// VMware gives other values, and older drawing commands and names.
pub const SVGA3D_BUFFER_HINTS: u32 = 382;
pub const SVGA3D_SURFACE_MASKABLE_ANTIALIAS: u32 = 512;
pub const SVGA_BACKDOOR_CAP_DEVICE: u32 = 0;
pub const SVGA_BACKDOOR_CAP_FIFO: u32 = 1;
pub const SVGA_BACKDOOR_CAP_HWVERSION: u32 = 2;
pub const SVGA_CAP_RECT_FILL: u32 = 1;
pub const SVGA_CMD_DRAW_GLYPH_CLIPPED: u32 = 24;
pub const SVGA_CMD_RECT_FILL: u32 = 2;
pub const SVGA_CMD_RECT_ROP_FILL: u32 = 13;
pub const SVGA_CMD_SURFACE_ALPHA_BLEND: u32 = 28;
pub const SVGA_CMD_SURFACE_COPY: u32 = 27;
pub const SVGA_CMD_SURFACE_FILL: u32 = 26;
pub const SVGA_CURSOR_MAX_DIMENSION: u32 = 512;
pub const SVGA_FIFO_NEXT: u32 = 2;
pub const SVGA_FIFO_NUM_REGS: u32 = 293;
pub const SVGA_FIFO_SIZE: u32 = 131072;
pub const SVGA_GMRS_MAX_PAGES: u32 = 262144;
pub const SVGA_GMR_MAX_DESCRIPTOR_LENGTH: u32 = 4096;
pub const SVGA_GMR_MAX_IDS: u32 = 64;
pub const SVGA_GMR_PAGE_SHIFT: u32 = 12;
pub const SVGA_GMR_PAGE_SIZE: u32 = 4096;
pub const SVGA_IO_MUL: u32 = 1;
pub const SVGA_IRQ_FLAGS: u32 = 63;
pub const SVGA_MAX_HEIGHT: u32 = 8192;
pub const SVGA_MAX_WIDTH: u32 = 8192;
pub const SVGA_PALETTE_END: u32 = 1791;
pub const SVGA_SCRATCH_SIZE: u32 = 32768;
