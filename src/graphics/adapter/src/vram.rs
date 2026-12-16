use crate::{GART_PAGE, VRAM_SIZE, host::ram_host, pages::raw};
use std::sync::{Arc, Mutex, Weak};
use thufur_vmm::{
    Result,
    bus::Device,
    device::{display::Guest, pci::Placed},
    memory::{self, Bytes, GuestAddress, Memory},
};
use vm_memory::GuestMemoryBackend;

/// The VRAM, which the adapter owns, at BAR2: each host page shows its own
/// VRAM, or the guest RAM the GART maps there when that is one contiguous
/// run filling the page; a page holding anything else is left unmapped and
/// its accesses are trapped.
pub struct Vram {
    guest: Arc<dyn Guest>,
    ram: Memory,
    /// The VRAM at address zero.
    pub(crate) memory: Memory,
    trapped: Weak<Self>,
    state: Mutex<VramState>,
}

#[derive(Default)]
struct VramState {
    address: Option<u64>,
    /// The RAM page the GART shows in each VRAM page, while it has any.
    gart: Vec<Option<u64>>,
    placed: Vec<Memory>,
}

impl Vram {
    pub(crate) fn new(guest: Arc<dyn Guest>, ram: Memory) -> Result<Arc<Self>> {
        let memory = memory::new(&[(0, VRAM_SIZE as usize)])?;
        Ok(Arc::new_cyclic(|trapped| Self {
            guest,
            ram,
            memory,
            trapped: trapped.clone(),
            state: Mutex::default(),
        }))
    }

    pub(crate) fn host(&self) -> *mut u8 {
        self.memory
            .get_host_address(GuestAddress(0))
            .expect("the VRAM")
    }

    /// Shows the GART's pages, or only VRAM once it has none.
    pub(crate) fn set_gart(&self, gart: Vec<Option<u64>>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        state.gart = if gart.iter().any(Option::is_some) {
            gart
        } else {
            Vec::new()
        };
        let address = state.address;
        self.update(&mut state, address)
    }

    /// Where VRAM offset `offset` shows: guest RAM, or the VRAM itself.
    fn source<'a>(&'a self, state: &VramState, offset: u64) -> (&'a Memory, GuestAddress) {
        match state.gart.get((offset / GART_PAGE) as usize) {
            Some(Some(page)) => (&self.ram, GuestAddress(page + offset % GART_PAGE)),
            _ => (&self.memory, GuestAddress(offset)),
        }
    }

    /// The host pages each mapped run of the window shows: its offset, host
    /// address and length.
    fn runs(&self, state: &VramState) -> Vec<(u64, usize, u64)> {
        let page = self.guest.page();
        let mut runs: Vec<(u64, usize, u64)> = Vec::new();
        for offset in (0..VRAM_SIZE).step_by(page as usize) {
            let first = (offset / GART_PAGE) as usize;
            let entries = state.gart.get(first..first + (page / GART_PAGE) as usize);
            let host = match entries {
                Some(entries) if entries.iter().any(Option::is_some) => {
                    let Some(Some(start)) = entries.first().copied() else {
                        continue;
                    };
                    let contiguous = (0..)
                        .zip(entries)
                        .all(|(i, entry)| *entry == Some(start + i * GART_PAGE));
                    match ram_host(&self.ram, start, page) {
                        Some(host) if contiguous && start.is_multiple_of(page) => host as usize,
                        _ => continue,
                    }
                }
                // SAFETY: The offset lies within the VRAM.
                _ => unsafe { self.host().add(offset as usize) as usize },
            };
            match runs.last_mut() {
                Some((at, start, bytes))
                    if *at + *bytes == offset && *start + *bytes as usize == host =>
                {
                    *bytes += page;
                }
                _ => runs.push((offset, host, page)),
            }
        }
        runs
    }

    fn update(&self, state: &mut VramState, address: Option<u64>) -> Result<()> {
        for old in state.placed.drain(..) {
            self.guest.unmap(&old)?;
        }
        state.address = address;
        let Some(address) = address else {
            return Ok(());
        };
        for (offset, host, bytes) in self.runs(state) {
            // The VRAM outlives the window, whose `Drop` removes the mapping,
            // and RAM outlives the machine.
            let memory = raw(host, bytes, address + offset)?;
            self.guest.map(&memory, None)?;
            state.placed.push(memory);
        }
        Ok(())
    }
}

impl Placed for Vram {
    fn place(&self, address: Option<u64>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.update(&mut state, address)
    }

    fn trapped(&self) -> Option<Arc<dyn Device>> {
        self.trapped.upgrade().map(|vram| vram as _)
    }
}

/// The window's unmapped pages, byte by byte.
impl Device for Vram {
    fn read(&self, offset: u64, data: &mut [u8]) {
        let state = self.state.lock().unwrap();
        for (at, byte) in (offset..).zip(data) {
            let (memory, address) = self.source(&state, at);
            *byte = memory.read_obj(address).unwrap_or(0xff);
        }
    }

    fn write(&self, offset: u64, data: &[u8]) {
        let state = self.state.lock().unwrap();
        for (at, &byte) in (offset..).zip(data) {
            let (memory, address) = self.source(&state, at);
            let _ = memory.write_obj(byte, address);
        }
    }
}

impl Drop for Vram {
    fn drop(&mut self) {
        let _ = self.place(None);
    }
}
