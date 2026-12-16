//! Bugcheck output uses pinned mappings and CPU stores, without kernel waits.
use super::*;
use crate::bindings::adapter::FramebufferPort;
use core::sync::atomic::AtomicU64;

pub(in crate::bindings) struct SystemDisplay {
    display: DisplayPort,
    framebuffer: FramebufferPort,
    mode: AtomicU64,
}

impl SystemDisplay {
    pub fn new(display: DisplayPort, framebuffer: FramebufferPort) -> Self {
        Self {
            display,
            framebuffer,
            mode: AtomicU64::new(0),
        }
    }

    /// # Safety
    /// Bugcheck excludes other command issuers. All mappings remain pinned.
    unsafe fn enable(&self, target: u32) -> Result<(u32, u32), NTSTATUS> {
        // SAFETY: The retained MMIO views are independent of execution state.
        unsafe {
            if self.display.preferred(target)?.is_none() {
                return Err(THUFUR_NOT_SUPPORTED);
            }
            let selected = self
                .display
                .mode(target)?
                .filter(|m| self.framebuffer.fits(m.width, m.height));
            let (width, height) = selected.map_or((640, 480), |m| (m.width, m.height));
            self.mode.store(0, Ordering::Release);
            self.framebuffer.mode(width, height);
            let result = self.display.system(target);
            let (width, height) = if result.is_ok() {
                (width, height)
            } else if (width, height) != (640, 480) {
                self.framebuffer.mode(640, 480);
                self.display.system(target)?;
                (640, 480)
            } else {
                return Err(THUFUR_UNSUCCESSFUL);
            };
            self.mode.store(
                u64::from(width) | u64::from(height) << 32,
                Ordering::Release,
            );
            Ok((width, height))
        }
    }

    /// The mode a POST display hand-off of `target` leaves on the legacy
    /// framebuffer. A released device shows it on source 0 alone, so that
    /// source's current mode stays, or its preferred one, or 1024x768.
    ///
    /// # Safety
    /// PnP serializes this PASSIVE call with every display DDI, and the
    /// display registers remain pinned.
    pub unsafe fn post(&self, target: u32) -> Result<(u32, u32), NTSTATUS> {
        // SAFETY: The retained MMIO views are independent of execution state.
        unsafe {
            if self.display.preferred(target)?.is_none() {
                return Err(THUFUR_NOT_SUPPORTED);
            }
            let Some(preferred) = self.display.preferred(0)? else {
                return Err(THUFUR_NOT_SUPPORTED);
            };
            [self.display.mode(0)?, Some(preferred)]
                .into_iter()
                .flatten()
                .map(|m| (m.width, m.height))
                .chain([(1024, 768)])
                .find(|&(width, height)| self.framebuffer.fits(width, height))
                .ok_or(THUFUR_NOT_SUPPORTED)
        }
    }
}

pub(in crate::bindings) unsafe extern "C" fn system_enable(
    adapter: PVOID,
    target: D3DDDI_VIDEO_PRESENT_TARGET_ID,
    flags: PDXGKARG_SYSTEM_DISPLAY_ENABLE_FLAGS,
    width: *mut UINT,
    height: *mut UINT,
    format: *mut D3DDDIFORMAT,
) -> NTSTATUS {
    // SAFETY: Windows supplies nonpaged inputs/outputs at any IRQL. The atomic
    // attachment retains only independent, startup-owned BAR mappings.
    unsafe {
        let result = (|| -> Result<(), NTSTATUS> {
            if flags.is_null()
                || width.is_null()
                || height.is_null()
                || format.is_null()
                || (*flags).__bindgen_anon_1.Value != 0
            {
                return Err(THUFUR_INVALID);
            }
            let (w, h) = runtime(adapter)?.system_display().enable(target)?;
            width.write(w);
            height.write(h);
            format.write(_D3DDDIFORMAT_D3DDDIFMT_X8R8G8B8);
            Ok(())
        })();
        result.err().unwrap_or(THUFUR_SUCCESS)
    }
}

pub(in crate::bindings) unsafe extern "C" fn system_write(
    adapter: PVOID,
    source: PVOID,
    width: UINT,
    height: UINT,
    stride: UINT,
    x: UINT,
    y: UINT,
) {
    // SAFETY: Windows retains this nonpaged source through the any-IRQL call.
    // The port validates the complete span and clips before touching VRAM.
    unsafe {
        let Ok(runtime) = runtime(adapter) else {
            return;
        };
        let system = runtime.system_display();
        let mode = system.mode.load(Ordering::Acquire);
        if mode == 0 {
            return;
        }
        system.framebuffer.write(
            (mode as u32, (mode >> 32) as u32),
            source.cast(),
            (width, height),
            stride,
            (x, y),
        );
    }
}
