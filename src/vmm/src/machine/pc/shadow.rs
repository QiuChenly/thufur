//! The PAM registers' effect on the translator's memory map: each region
//! below 1 MiB from 0xc0000 shows RAM, the BIOS's alias or nothing, and a
//! write the map does not take reaches RAM only where the region allows it.
use super::HIGH_MEMORY;
use crate::report::{self, Source};
use crate::{
    bus::Device,
    device::system::piix::{PAM_REGIONS, Shadow},
    exec::x86::X86Vm,
    memory::{Bytes, GuestAddress, Memory},
};
use std::sync::{Arc, Mutex};

/// The window the PAM registers govern.
pub(super) const SHADOW: u64 = 0xc_0000;
pub(super) const SHADOW_SIZE: u64 = 0x4_0000;
/// How much of the BIOS shows below 1 MiB.
const ROM_ALIAS: u64 = 0xe_0000;
pub(super) const ROM_ALIAS_SIZE: u64 = 0x2_0000;

pub(super) struct Shadows<V> {
    vm: Arc<V>,
    ram: Memory,
    /// The firmware image, which ends at 4 GiB.
    rom: Memory,
    regions: Mutex<[Region; PAM_REGIONS]>,
}

#[derive(Clone, Copy, Default)]
struct Region {
    mapped: bool,
    read: Option<bool>,
    write: bool,
}

fn region(index: usize) -> (u64, u64) {
    match index {
        0 => (0xf_0000, 0x1_0000),
        index => (SHADOW + (index as u64 - 1) * 0x4000, 0x4000),
    }
}

impl<V: X86Vm> Shadows<V> {
    /// The window as reset leaves it: the BIOS's alias, read-only, and
    /// nothing below it.
    pub(super) fn new(vm: Arc<V>, ram: Memory, rom: Memory) -> Arc<Self> {
        let shadows = Arc::new(Self {
            vm,
            ram,
            rom,
            regions: Mutex::default(),
        });
        for index in 0..PAM_REGIONS {
            shadows.set(index, false, false);
        }
        shadows
    }
}

impl<V: X86Vm> Shadow for Shadows<V> {
    fn set(&self, index: usize, read: bool, write: bool) {
        let mut regions = self.regions.lock().unwrap();
        let state = &mut regions[index];
        let (base, size) = region(index);
        if state.read == Some(read) && state.write == write {
            return;
        }
        if state.mapped {
            let _ = self.vm.unmap_part(base);
            state.mapped = false;
        }
        (state.read, state.write) = (Some(read), write);
        let mapped = if read {
            Some(self.vm.map_part(&self.ram, base, size, base, write))
        } else if base >= ROM_ALIAS {
            let source = HIGH_MEMORY - ROM_ALIAS_SIZE + (base - ROM_ALIAS);
            Some(self.vm.map_part(&self.rom, source, size, base, false))
        } else {
            None
        };
        if let Some(result) = mapped {
            state.mapped = result.is_ok();
            if let Err(error) = result {
                report::error(
                    Source::Vmm,
                    format!("Mapping BIOS shadow memory failed: {error}"),
                );
            }
        }
    }
}

/// Writes below 1 MiB that the map does not take: to RAM where the region's
/// write enable asks for that, and otherwise lost.
impl<V: X86Vm> Device for Shadows<V> {
    fn read(&self, _: u64, data: &mut [u8]) {
        data.fill(0xff);
    }

    fn write(&self, offset: u64, data: &[u8]) {
        let address = SHADOW + offset;
        let index = match address {
            0xf_0000.. => 0,
            address => 1 + ((address - SHADOW) / 0x4000) as usize,
        };
        if self.regions.lock().unwrap()[index].write {
            let _ = self.ram.write_slice(data, GuestAddress(address));
        }
    }
}
