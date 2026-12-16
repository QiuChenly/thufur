//! How the PC boards' interrupts travel: the ISA requests, held by their
//! sources, to the PICs and the I/O APIC; a PCI function's pin to the
//! chipset's router; and message-signaled interrupts to the local APICs.
use crate::{
    Result,
    device::system::{ioapic::Ioapic, pic::Pic},
    exec::x86::{Interrupts, Message},
    irq::{Line, Msi},
};
use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, Ordering},
};

/// The sources of an ISA request: the ISA bus's own, PCI's and the SCI.
const ISA_SOURCE: u32 = 0;
const SCI_SOURCE: u32 = 2;
const SCI_IRQ: u8 = 9;
/// FERR#'s request.
const FERR_IRQ: u8 = 13;

/// The requests of the ISA bus, which reach the PICs and the I/O APIC, each
/// held by its sources.
pub(super) struct Irqs {
    pic: Arc<Pic>,
    ioapic: Arc<Ioapic>,
    levels: Mutex<[u32; 16]>,
}

impl Irqs {
    pub(super) fn new(pic: Arc<Pic>, ioapic: Arc<Ioapic>) -> Arc<Self> {
        Arc::new(Self {
            pic,
            ioapic,
            levels: Mutex::default(),
        })
    }

    pub(super) fn set(&self, irq: u8, source: u32, level: bool) {
        let level = self.hold(irq, source, level);
        self.pic.set(irq, level);
        // IRQ 0 reaches pin 2, which the cascade leaves free.
        self.ioapic
            .set(if irq == 0 { 2 } else { irq.into() }, level);
    }

    /// Drives the PICs alone, for a source with I/O APIC pins of its own.
    pub(super) fn set_pic(&self, irq: u8, source: u32, level: bool) {
        let level = self.hold(irq, source, level);
        self.pic.set(irq, level);
    }

    /// FERR#, which the processor raises and port 0xf0 clears.
    pub(super) fn ferr(&self, level: bool) {
        self.set(FERR_IRQ, ISA_SOURCE, level);
    }

    fn hold(&self, irq: u8, source: u32, level: bool) -> bool {
        let mut levels = self.levels.lock().unwrap();
        let held = &mut levels[usize::from(irq)];
        let bit = 1 << source;
        *held = if level { *held | bit } else { *held & !bit };
        *held != 0
    }
}

/// An ISA request as a device's line.
struct IsaLine {
    irqs: Arc<Irqs>,
    irq: u8,
    source: u32,
    /// A switch that keeps the line low, for the HPET's legacy mode.
    gate: Option<Arc<AtomicBool>>,
}

impl Line for IsaLine {
    fn set(&self, level: bool) {
        let shut = self
            .gate
            .as_ref()
            .is_some_and(|gate| gate.load(Ordering::Acquire));
        self.irqs.set(self.irq, self.source, level && !shut);
    }
}

impl IsaLine {
    fn boxed(
        irqs: &Arc<Irqs>,
        irq: u8,
        source: u32,
        gate: Option<&Arc<AtomicBool>>,
    ) -> Box<dyn Line> {
        Box::new(Self {
            irqs: Arc::clone(irqs),
            irq,
            source,
            gate: gate.cloned(),
        })
    }
}

pub(super) fn isa(irqs: &Arc<Irqs>, irq: u8) -> Box<dyn Line> {
    IsaLine::boxed(irqs, irq, ISA_SOURCE, None)
}

/// An ISA request that `gate` keeps low while it is set.
pub(super) fn gated(irqs: &Arc<Irqs>, irq: u8, gate: &Arc<AtomicBool>) -> Box<dyn Line> {
    IsaLine::boxed(irqs, irq, ISA_SOURCE, Some(gate))
}

/// The SCI, which shares its request with ISA devices.
pub(super) fn sci(irqs: &Arc<Irqs>) -> Box<dyn Line> {
    IsaLine::boxed(irqs, SCI_IRQ, SCI_SOURCE, None)
}

/// How a function's interrupt reaches the chipset's router, which exists
/// only once attached.
pub(super) type Route = Box<dyn Fn(u8, u8, u32) -> Box<dyn Line> + Send + Sync>;

/// The lines of the functions on a bus, through `route`.
pub(super) fn lines(
    route: &Arc<OnceLock<Route>>,
) -> impl Fn(u8, u8) -> Result<Box<dyn Line>> + use<> {
    let route = Arc::clone(route);
    let source = Mutex::new(16u32);
    move |slot: u8, pin: u8| -> Result<Box<dyn Line>> {
        let mut next = source.lock().unwrap();
        *next = 3 + (*next - 2) % 28;
        Ok(Box::new(LateLine {
            route: Arc::clone(&route),
            slot,
            pin,
            source: *next,
            line: OnceLock::new(),
        }))
    }
}

/// A function's interrupt line, routed once the chipset's router exists.
struct LateLine {
    route: Arc<OnceLock<Route>>,
    slot: u8,
    pin: u8,
    source: u32,
    line: OnceLock<Box<dyn Line>>,
}

impl Line for LateLine {
    fn set(&self, level: bool) {
        if let Some(route) = self.route.get() {
            let line = self
                .line
                .get_or_init(|| route(self.slot, self.pin, self.source));
            line.set(level);
        }
    }
}

/// Message-signaled interrupts: a write to the local APICs' window names
/// the destination in the address and the vector and delivery mode in the
/// data, as the I/O APIC's redirection entries do.
pub(super) struct Messages<V>(pub(super) Weak<V>);

impl<V: Interrupts> Msi for Messages<V> {
    fn send(&self, address: u64, data: u32) {
        let mode = data >> 8 & 7;
        if address >> 20 != 0xfee || !matches!(mode, 0 | 1 | 4 | 5) {
            return;
        }
        if let Some(vm) = self.0.upgrade() {
            vm.message(Message {
                destination: (address >> 12 & 0xff) as u32,
                logical: address & 1 << 2 != 0,
                mode,
                vector: data as u8,
                level: false,
            });
        }
    }
}
