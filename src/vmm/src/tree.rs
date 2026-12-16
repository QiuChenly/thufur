//! The machine as a tree of buses. The root holds the system address space
//! and the port space; every other bus belongs to the device that provides
//! it, and each device attaches to its parent bus at an address in that bus's
//! own terms, which names its path. Each device's saved state is one section
//! under its path, so a new device adds no field to the machine's saved
//! state, and a restore requires the same tree. Devices on the system bus
//! also describe themselves to the firmware at their place.
use crate::{
    Error, Result,
    memory::Memory,
    snapshot::{self, Snapshot},
};
use std::sync::Arc;
use vm_fdt::FdtWriter;

/// Anything that keeps a device still while its memory is written.
pub trait Keep {}

impl<T> Keep for T {}

/// One device's saved state.
pub struct Saved<'a> {
    pub state: Vec<u8>,
    /// Memory written after RAM, in this order.
    pub memory: Vec<Memory>,
    /// Holds the device until the memory is written.
    pub hold: Option<Box<dyn Keep + 'a>>,
}

impl Saved<'_> {
    pub fn state(state: Vec<u8>) -> Self {
        Self {
            state,
            memory: Vec::new(),
            hold: None,
        }
    }
}

/// A device's section of the machine's saved state.
pub trait Section: Send + Sync {
    fn save(&self) -> Result<Saved<'_>>;
    /// Restores the state `save` encoded; `memory` fills the memory it
    /// saved, in the same order.
    fn restore(&self, state: &[u8], memory: &mut dyn FnMut(&Memory) -> Result<()>) -> Result<()>;
}

/// The section of a device whose state is its [`Snapshot`].
pub struct Snap<T>(pub Arc<T>);

impl<T: Snapshot + Send + Sync> Section for Snap<T> {
    fn save(&self) -> Result<Saved<'_>> {
        Ok(Saved::state(snapshot::encode(&self.0.save())?))
    }

    fn restore(&self, state: &[u8], _: &mut dyn FnMut(&Memory) -> Result<()>) -> Result<()> {
        self.0.restore(snapshot::decode(state)?)
    }
}

/// What a board's device tree gives the nodes devices add to it.
pub struct DeviceTree {
    /// The phandle of the clock PrimeCells take.
    pub clock: u32,
}

/// What a board's DSDT gives the devices describing themselves in it.
pub struct Dsdt {
    /// The global system interrupt of each interrupt line, by line.
    pub gsi: fn(u32) -> u32,
}

/// A system-bus device's description at its place: its device-tree node and
/// its DSDT fragment, inside `\_SB`.
pub trait Describe: Send + Sync {
    fn device_tree(
        &self,
        _fdt: &mut FdtWriter,
        _tree: &DeviceTree,
    ) -> std::result::Result<(), vm_fdt::Error> {
        Ok(())
    }

    fn dsdt(&self, _aml: &mut Vec<u8>, _dsdt: &Dsdt) {}
}

/// Every device's section in the order a restore applies them: a device
/// after the bus that carries it, and an interrupt controller before the
/// devices that drive it.
#[derive(Default)]
pub struct Tree {
    sections: Vec<(String, Arc<dyn Section>)>,
    descriptions: Vec<Arc<dyn Describe>>,
}

/// The saved state of every device, held until written.
pub struct Saving<'a> {
    pub sections: Vec<(String, Vec<u8>)>,
    pub memory: Vec<Memory>,
    _holds: Vec<Box<dyn Keep + 'a>>,
}

impl Tree {
    pub fn add(&mut self, path: String, section: Arc<dyn Section>) -> Result<()> {
        if self.sections.iter().any(|(other, _)| *other == path) {
            return Err(Error::Config(format!("two devices at {path}")));
        }
        self.sections.push((path, section));
        Ok(())
    }

    pub fn describe(&mut self, description: Arc<dyn Describe>) {
        self.descriptions.push(description);
    }

    pub fn descriptions(&self) -> &[Arc<dyn Describe>] {
        &self.descriptions
    }

    pub fn save(&self) -> Result<Saving<'_>> {
        let mut saving = Saving {
            sections: Vec::new(),
            memory: Vec::new(),
            _holds: Vec::new(),
        };
        for (path, section) in &self.sections {
            let saved = section
                .save()
                .map_err(|e| Error::State(format!("saving {path}: {e}")))?;
            saving.sections.push((path.clone(), saved.state));
            saving.memory.extend(saved.memory);
            saving._holds.extend(saved.hold);
        }
        Ok(saving)
    }

    /// Restores `sections`, which must name this tree's devices in its order.
    pub fn restore(
        &self,
        sections: Vec<(String, Vec<u8>)>,
        memory: &mut dyn FnMut(&Memory) -> Result<()>,
    ) -> Result<()> {
        let same = sections.len() == self.sections.len()
            && sections
                .iter()
                .zip(&self.sections)
                .all(|((saved, _), (path, _))| saved == path);
        if !same {
            return Err(Error::State("saved with another device set".into()));
        }
        for ((path, state), (_, section)) in sections.into_iter().zip(&self.sections) {
            section
                .restore(&state, memory)
                .map_err(|e| Error::State(format!("restoring {path}: {e}")))?;
        }
        Ok(())
    }
}
