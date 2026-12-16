//! A PCI device behind its endpoint, as the device tests build it.
#![allow(dead_code)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use thufur_vmm::{
    bus::Bus,
    clock::Clock,
    device::pci::{Bar, Context, Dma, Endpoint, Extra, Function, Link, PciDevice},
    irq::Line,
    memory::Memory,
};

/// An interrupt line whose level a test reads.
pub struct Level(pub Arc<AtomicBool>);

impl Line for Level {
    fn set(&self, level: bool) {
        self.0.store(level, Ordering::SeqCst);
    }
}

/// A device, the buses its BARs decode onto, the level of its interrupt
/// line and its endpoint.
pub struct Attached<D> {
    pub device: Arc<D>,
    pub mmio: Arc<Bus>,
    pub pio: Arc<Bus>,
    pub level: Arc<AtomicBool>,
    pub endpoint: Arc<Endpoint>,
    bars: Vec<(usize, Bar)>,
}

/// A device on guest RAM `ram` behind an endpoint whose BARs decode nowhere
/// yet.
pub fn attach<D: PciDevice>(ram: &Memory, clock: &Arc<Clock>, options: D::Options) -> Attached<D> {
    let (mmio, pio) = (Arc::new(Bus::default()), Arc::new(Bus::default()));
    let level = Arc::new(AtomicBool::default());
    let link = Link::new(Box::new(Level(Arc::clone(&level))), None);
    let context = Context {
        dma: Dma::new(ram.clone(), Arc::clone(&link)),
        link: Arc::clone(&link),
        clock: Arc::clone(clock),
        ram: None,
    };
    let device = D::build(context, options).unwrap();
    let windows = device.bars();
    let bars = windows
        .iter()
        .enumerate()
        .filter_map(|(index, bar)| Some((index, bar.as_ref()?.0)))
        .collect();
    let endpoint = Endpoint::new(D::IDENTITY, windows, Extra::default(), &mmio, &pio, link);
    Attached {
        device,
        mmio,
        pio,
        level,
        endpoint,
        bars,
    }
}

impl<D> Attached<D> {
    /// Decodes each I/O BAR at `port` of its index and the memory BARs at
    /// `memory`, and masters the bus.
    pub fn decode(self, port: impl Fn(usize) -> u64, memory: u64) -> Self {
        for &(index, bar) in &self.bars {
            let base = match bar {
                Bar::Io(_) => port(index),
                _ => memory,
            };
            let register = 0x10 + 4 * index as u16;
            self.endpoint
                .write_config(register, &(base as u32).to_le_bytes());
        }
        // I/O and memory decoding and bus mastering.
        self.endpoint.write_config(0x04, &7u16.to_le_bytes());
        self
    }
}
