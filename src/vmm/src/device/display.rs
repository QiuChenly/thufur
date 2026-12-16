//! The display adapter's seam. The VMM carries no display adapter of its
//! own: the front end that runs it registers [`Adapters`], which the control
//! server asks, while it builds a machine, for the [`Card`] the machine's
//! description names, so a machine that names a display nobody registered
//! fails before it boots. A board places the card's PCI function, which maps
//! its memory through [`Guest`], and then its VGA core, if it has one, and
//! its share of the VMware backdoor; requests reach its heads through
//! [`Adapter`].
use crate::{
    Error, Result,
    device::{
        pci::{Identity, PciBus, Rom},
        vga::Vga,
    },
    exec::{Access, Log, Vm},
    host::display::Sender,
    memory::Memory,
    reclaim::Reclaim,
    tree::Tree,
};
use std::{path::Path, sync::Arc};
use thufur_vmm_protocol as protocol;

/// Builds the display cards machines name; the front end registers one.
pub trait Adapters: Send + Sync {
    fn card(&self, request: Request) -> Result<Arc<dyn Card>>;
}

/// What a machine says of its display adapter.
pub struct Request<'a> {
    pub options: &'a protocol::Display,
    pub board: Board,
    pub guest: protocol::Guest,
    /// Where the heads' pictures go, if anywhere.
    pub leases: Option<Arc<Sender>>,
    /// Told whenever the guest driver's native display starts or stops.
    pub native: Native,
}

/// The interface the board provides for a display card.
#[derive(Clone)]
pub enum Board {
    Mmio { identity: protocol::Identity },
    Vga { vga_bios: Arc<Rom> },
}

pub type Native = Arc<dyn Fn(bool) + Send + Sync>;

/// A display adapter a machine carries, ready to place.
pub trait Card: Send + Sync {
    fn identity(&self) -> Identity;
    /// Places a new adapter's function at `slot` of `pci`, its sections in
    /// `tree`, mapping its memory through `guest`.
    fn attach(
        &self,
        pci: &mut PciBus,
        tree: &mut Tree,
        slot: u8,
        guest: &Arc<dyn Guest>,
    ) -> Result<Arc<dyn Adapter>>;
}

/// What the board and requests need of a placed display adapter.
pub trait Adapter: Send + Sync {
    /// Its VGA core, whose ports and window a PC board places.
    fn vga(&self) -> Option<Arc<Vga>>;
    /// Answers a VMware backdoor call in x0–x7; false when they hold none.
    fn backdoor(&self, registers: &mut [u64; 8]) -> bool;
    /// Reports a host display's viewport to the guest for `head`: its size
    /// and nominal refresh in millihertz. A zero size disconnects the head.
    fn display_info(&self, head: u32, width: u32, height: u32, refresh_mhz: u32);
    /// Leaves the guest's cursor out of the pictures while the host shows
    /// its own pointer, or puts it back.
    fn host_pointer(&self, on: bool);
    /// Publishes the displays at a slow pace while the host shows none of
    /// their pictures, or at the guest's again.
    fn desktop_paced(&self, paced: bool);
    /// What `head` shows now; black when it shows no pixels, and nothing
    /// when it is off.
    fn frame(&self, head: u32) -> Option<Frame>;
    /// The memory the guest's driver returns to the host, on an adapter
    /// that carries that driver's registers.
    fn reclaim(&self) -> Option<Arc<Reclaim>>;
}

/// A copy of one head's picture: rows of x8r8g8b8 pixels.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Frame {
    pub fn write_png(&self, path: &Path) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::State("the display is off or shows no signal".into()));
        }
        let rgb: Vec<u8> = self
            .pixels
            .iter()
            .flat_map(|pixel| {
                let [b, g, r, _] = pixel.to_le_bytes();
                [r, g, b]
            })
            .collect();
        let image = protocol::png::from_rgb(&rgb, self.width, self.height);
        std::fs::write(path, image)
            .map_err(|e| Error::State(format!("writing {}: {e}", path.display())))
    }
}

/// What an adapter's memory windows need of the machine's VM.
pub trait Guest: Send + Sync {
    /// Maps memory read-write, logging the guest's writes in `log` if given.
    fn map(&self, memory: &Memory, log: Option<&Arc<Log>>) -> Result<()>;
    fn unmap(&self, memory: &Memory) -> Result<()>;
    fn protect(&self, memory: &Memory, offset: u64, bytes: u64, writable: bool) -> Result<()>;
    fn page(&self) -> u64;
    /// Maps `bytes` of host memory that need not start on a host page.
    ///
    /// # Safety
    /// The bytes outlive the mapping.
    unsafe fn map_host(&self, host: *mut u8, bytes: u64, at: u64) -> Result<()>;
    fn unmap_host(&self, at: u64) -> Result<()>;
}

impl<V: Vm + Send> Guest for V {
    fn map(&self, memory: &Memory, log: Option<&Arc<Log>>) -> Result<()> {
        match log {
            Some(log) => self.map_logged(memory, Arc::clone(log)),
            None => Vm::map(self, memory, Access::ReadWrite),
        }
    }

    fn unmap(&self, memory: &Memory) -> Result<()> {
        Vm::unmap(self, memory)
    }

    fn protect(&self, memory: &Memory, offset: u64, bytes: u64, writable: bool) -> Result<()> {
        Vm::protect(self, memory, offset, bytes, writable)
    }

    fn page(&self) -> u64 {
        Vm::page(self)
    }

    unsafe fn map_host(&self, host: *mut u8, bytes: u64, at: u64) -> Result<()> {
        // SAFETY: The caller keeps the bytes.
        unsafe { Vm::map_host(self, host, bytes, at) }
    }

    fn unmap_host(&self, at: u64) -> Result<()> {
        Vm::unmap_host(self, at)
    }
}
