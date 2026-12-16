//! What the translator takes from the host's operating system: memory that
//! generated code runs from, and the processor features that code may use.
//! Each OS answers in a module of its own; on a host without one, no code
//! memory can be made and no feature is reported.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod mapping;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use mapping::Code;

/// Runs `write`, which changes `len` bytes at `start`, then makes them
/// visible to instruction fetch on every processor.
///
/// # Safety
/// `start..start + len` lies in a [`Code`] mapping, and `write` writes
/// only there.
#[cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "macos")))]
pub unsafe fn write(_: *mut u8, _: usize, write: impl FnOnce()) {
    // Block links are data pointers. Published instructions never change.
    write();
}

/// An optional Arm processor feature generated code may use.
#[cfg(target_arch = "aarch64")]
#[derive(Clone, Copy, Debug)]
pub enum Feature {
    /// FPCR's alternate floating-point handling.
    Afp,
    /// LDAPR.
    Lrcpc,
    /// The large-system atomics.
    Lse,
    /// Unaligned LDAPR and STLR within 16 bytes.
    Lse2,
}

#[cfg(target_arch = "aarch64")]
impl Feature {
    pub fn name(self) -> &'static str {
        match self {
            Self::Afp => "FEAT_AFP",
            Self::Lrcpc => "FEAT_LRCPC",
            Self::Lse => "FEAT_LSE",
            Self::Lse2 => "FEAT_LSE2",
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use unsupported::*;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unsupported {
    #[cfg(target_arch = "aarch64")]
    use super::Feature;
    use std::io;

    /// No code memory exists on this host.
    pub enum Code {}

    impl Code {
        pub fn new(_size: usize) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the translator has no code memory on this host",
            ))
        }

        pub fn base(&self) -> *mut u8 {
            match *self {}
        }
    }

    #[cfg(target_arch = "aarch64")]
    pub fn has(_feature: Feature) -> bool {
        false
    }

    #[cfg(target_arch = "x86_64")]
    pub extern "C" fn counter() -> u64 {
        unreachable!("the translator has no code memory on this host")
    }

    /// # Safety
    /// Never called: without [`Code`] there is nothing to write.
    pub unsafe fn write(_start: *mut u8, _len: usize, _write: impl FnOnce()) {
        unreachable!("the translator has no code memory on this host")
    }
}
