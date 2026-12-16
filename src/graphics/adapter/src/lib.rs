//! The VMware SVGA3 and SVGA II adapters: the SVGA device library behind a
//! PCI function of Thufur's VMM, which a front end registers with
//! [`Adapters`]. On SVGA3 BAR0 holds its registers and BAR2 the VRAM the
//! guest maps directly, with the GART's RAM pages in place of its own where
//! VMware's drivers map them; with the native extension BAR1 holds the
//! extension's registers and the 64-bit BAR4 the shared segment, mapped once
//! the guest negotiates it, with its writes logged for the display. SVGA II
//! has I/O ports in BAR0, the VRAM in BAR1 and the FIFO in BAR2 as memory,
//! and the VMM's [VGA core](thufur_vmm::device::vga) scans out until the
//! guest enables SVGA. The library runs under one lock, on the vCPU that
//! touches its registers, which goes ahead of the next slice, and on its own
//! device thread, which decodes SVGA II's FIFO, serves its timers, refreshes
//! its display and sends each head's changed picture to the manager as a
//! [`display`] lease; the adapter's [`Host`](host::Host) answers its callbacks. The
//! extension's interrupt path, and SVGA II's doorbell and BUSY, answer
//! without the lock. Saved state is the library's stream and FIFO, with the
//! VRAM and segment written beside it.
use std::{path::PathBuf, sync::Arc};
use thufur_svga_device as library;
use thufur_vmm::{
    Error, Result,
    device::{
        display::{self as seam, Board, Guest, Native, Request},
        pci::{Identity, PciBus, Rom, VMWARE},
    },
    host::display::Sender,
    report::{self, Source},
    tree::Tree,
};
use thufur_vmm_protocol as protocol;

mod adapter;
mod extension;
mod fifo;
mod host;
mod lock;
mod pages;
mod vram;

pub use adapter::{State, Svga};
pub use fifo::Fifo;
pub use pages::Pages;
pub use vram::Vram;

/// Thufur's own vendor, since Chromium's software rendering list disables
/// every GPU feature for VMware's on Windows.
pub const IDENTITY: Identity = Identity {
    vendor: 0x5448,
    device: 0x0406,
    revision: 0,
    class: 0x03_0000,
    subsystem_vendor: 0x5448,
    subsystem: 0x0406,
};
pub const IDENTITY_VMWARE: Identity = Identity {
    vendor: VMWARE,
    subsystem_vendor: VMWARE,
    ..IDENTITY
};
pub const IDENTITY_II: Identity = Identity {
    device: 0x0405,
    subsystem: 0x0405,
    ..IDENTITY_VMWARE
};
/// One 8192×8192 screen of 32-bit pixels.
const VRAM_SIZE: u64 = 8192 * 8192 * 4;
/// The GART's page, as SVGA's.
const GART_PAGE: u64 = 4096;

fn forward_report(device: library::Report) {
    let source = match device.origin {
        library::Origin::Device => Source::Graphics,
        library::Origin::Backend => Source::Backend,
    };
    let severity = match device.severity {
        library::Severity::Warning => report::Severity::Warning,
        library::Severity::Error => report::Severity::Error,
    };
    report::report(source, severity, device.message, device.detail);
}

/// Enables the device library's trace points that a comma-separated list
/// names; a trailing `*` matches a prefix. Each prints to standard error.
pub fn trace(patterns: &str) -> Result<()> {
    library::trace(patterns, true).map_err(Error::Config)
}

/// An SVGA card as a machine names it: its model and the library's options.
#[derive(Clone)]
pub struct Card {
    pub model: Model,
    pub backend: PathBuf,
    /// Graphics memory in MiB.
    pub memory_mb: u32,
    pub auto_resize: bool,
    /// Where the heads' pictures go, if anywhere.
    pub leases: Option<Arc<Sender>>,
    /// Told whenever the native driver's display starts or stops.
    pub native: Option<Native>,
}

#[derive(Clone)]
pub enum Model {
    /// With VMware's PCI identity, for VMware's drivers, or Thufur's.
    Svga3 { vmware: bool },
    /// VMware SVGA II with its VGA BIOS, and whether it offers guest-backed
    /// objects, command buffers and DX.
    Svga2 { rom: Arc<Rom>, objects: bool },
}

impl Model {
    fn identity(&self) -> Identity {
        match self {
            Self::Svga3 { vmware: false } => IDENTITY,
            Self::Svga3 { vmware: true } => IDENTITY_VMWARE,
            Self::Svga2 { .. } => IDENTITY_II,
        }
    }
}

/// The SVGA adapters a front end registers, with or without legacy VGA.
pub struct Adapters;

impl seam::Adapters for Adapters {
    fn card(&self, request: Request) -> Result<Arc<dyn seam::Card>> {
        let model = match request.board {
            Board::Mmio { identity } => Model::Svga3 {
                vmware: identity == protocol::Identity::Vmware,
            },
            // VMware's own Windows drivers take guest-backed objects once
            // offered, and the device serves those for Thufur's driver and
            // Mesa alone: XP's display stays black and 8.1's driver stops the
            // boot. BlackBerry 10 keeps the device it was made for too.
            Board::Vga { vga_bios } => Model::Svga2 {
                rom: vga_bios,
                objects: request.guest == protocol::Guest::Other,
            },
        };
        Ok(Arc::new(Card {
            model,
            backend: request.options.backend.clone(),
            memory_mb: request.options.graphics_memory_mib,
            auto_resize: request.options.auto_resize,
            leases: request.leases,
            native: Some(request.native),
        }))
    }
}

impl seam::Card for Card {
    fn identity(&self) -> Identity {
        self.model.identity()
    }

    fn attach(
        &self,
        pci: &mut PciBus,
        tree: &mut Tree,
        slot: u8,
        guest: &Arc<dyn Guest>,
    ) -> Result<Arc<dyn seam::Adapter>> {
        let options = Options {
            guest: Arc::clone(guest),
            card: self.clone(),
        };
        Ok(pci.attach::<Svga>(tree, slot, options)?)
    }
}

pub struct Options {
    pub guest: Arc<dyn Guest>,
    pub card: Card,
}
