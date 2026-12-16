//! The display's leases from the VMM's `host::display` sender to the
//! manager's `display::transport` receiver: each head's pictures in a pool
//! of shared BGRA surfaces, each frame returned by its sequence once the
//! manager's last reader lets it go, and each head's pointer image. A host
//! moves them in its own transport: on macOS, IOSurfaces over [Mach](mach);
//! on Linux the pictures are [memfds](memfd).

/// The heads the manager takes.
pub const HEADS: u32 = 16;
/// The surfaces each head rotates.
pub const BUFFERS: usize = 4;
pub const MAX_DIMENSION: u32 = 8192;
/// The largest pointer image a guest defines.
pub const MAX_POINTER: u32 = 256;
/// The surfaces' pixel format, `'BGRA'`.
pub const BGRA: u32 = 0x4247_5241;

#[cfg(target_os = "macos")]
pub mod mach;
#[cfg(target_os = "linux")]
pub mod memfd;
