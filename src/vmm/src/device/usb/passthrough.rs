//! A host's USB device on a guest port. Each transfer the guest starts goes
//! to the host device and stays pending until the host answers, so no
//! doorbell or vCPU waits for the device; the answer wakes the controller,
//! which asks for it again. The standard requests that change what the
//! host has opened, the configuration, an interface's alternate setting
//! and an endpoint's halt, go through the host's own calls for them;
//! SET_ADDRESS and the test modes never reach the device. The
//! device keeps nothing of its own to save: a save carries the port empty,
//! so the guest sees the device leave and arrive again with its next plug.
use super::{IN, Ports, Reply, Setup, Speed, UsbDevice, Wake};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, Weak},
};

const CLEAR_FEATURE: u8 = 0x01;
const SET_FEATURE: u8 = 0x03;
const SET_ADDRESS: u8 = 0x05;
const SET_CONFIGURATION: u8 = 0x09;
const SET_INTERFACE: u8 = 0x0b;
const ENDPOINT_HALT: u16 = 0;
const TEST_MODE: u16 = 2;

/// Why a host transfer failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The device halted the endpoint.
    Stall,
    /// The transfer failed on the host's bus, or the host refused it.
    Error,
    /// The device left the host.
    Gone,
}

/// The bytes a host transfer moved: what arrived for IN, what went for OUT.
pub type Answer = Result<Vec<u8>, Failure>;

/// Takes a host transfer's answer. It runs later on the host's own thread,
/// never inside the call that starts the transfer.
pub type Done = Box<dyn FnOnce(Answer) + Send>;

/// A USB device of the host's, as the passthrough device drives it.
pub trait Host: Send + Sync {
    fn speed(&self) -> Speed;

    /// Starts a request on the default pipe whose data stage is `data`: the
    /// bytes to send, or room for the reply.
    fn control(&self, setup: Setup, data: Vec<u8>, done: Done);

    /// Starts a transfer on the interrupt or bulk endpoint at `address`.
    fn transfer(&self, address: u8, data: Vec<u8>, done: Done);

    /// Selects configuration `value`, or none for 0.
    fn configure(&self, value: u8, done: Done);

    fn select(&self, interface: u8, alternate: u8, done: Done);

    /// Clears the halt of the endpoint at `address`, at the device too.
    fn clear_halt(&self, address: u8, done: Done);

    /// Aborts the transfers on the endpoint at `address`, 0 for the default
    /// pipe; their `done` still runs.
    fn abort(&self, address: u8);

    /// Says whom to tell, on the host's own thread, when the device leaves
    /// the host, whether or not a transfer is moving.
    fn watch(&self, gone: Gone);
}

/// A transfer the guest started on an endpoint.
enum Transfer {
    /// The host moves it, under a number its answer must carry.
    Moving(u64),
    Answered(Answer),
}

#[derive(Default)]
struct State {
    /// By endpoint address, 0 for the default pipe.
    transfers: BTreeMap<u8, Transfer>,
    next: u64,
}

/// Called once when the device left the host.
pub type Gone = Box<dyn FnOnce() + Send>;

/// Whom to tell when the device leaves the host, or that it left before
/// anyone asked.
#[derive(Default)]
struct Leaving {
    gone: Option<Gone>,
    left: bool,
}

pub struct Passthrough {
    host: Arc<dyn Host>,
    this: Weak<Passthrough>,
    state: Mutex<State>,
    wake: Mutex<Option<Wake>>,
    leaving: Mutex<Leaving>,
}

impl Passthrough {
    pub fn new(host: Arc<dyn Host>) -> Arc<Self> {
        let device = Arc::new_cyclic(|this| Self {
            host,
            this: this.clone(),
            state: Mutex::default(),
            wake: Mutex::default(),
            leaving: Mutex::default(),
        });
        let this = Arc::downgrade(&device);
        device.host.watch(Box::new(move || {
            if let Some(this) = this.upgrade() {
                this.left();
            }
        }));
        device
    }

    /// Says whom to tell when the device leaves the host, at once if it left
    /// already.
    pub fn on_gone(&self, gone: Gone) {
        let mut leaving = self.leaving.lock().unwrap();
        if leaving.left {
            drop(leaving);
            gone();
        } else {
            leaving.gone = Some(gone);
        }
    }

    fn left(&self) {
        let gone = {
            let mut leaving = self.leaving.lock().unwrap();
            leaving.left = true;
            leaving.gone.take()
        };
        if let Some(gone) = gone {
            gone();
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Answers a transfer on the endpoint at `address`: the host's answer
    /// once it came, pending while the host moves it, or pending after
    /// `start` gave it to the host with a copy of `data`.
    fn ask(
        &self,
        address: u8,
        data: &mut [u8],
        input: bool,
        start: impl FnOnce(Vec<u8>, Done),
    ) -> Reply {
        let mut state = self.lock();
        let id = match state.transfers.remove(&address) {
            Some(Transfer::Answered(answer)) => return reply(answer, data, input),
            Some(moving @ Transfer::Moving(_)) => {
                state.transfers.insert(address, moving);
                return Reply::Pending;
            }
            None => {
                state.next += 1;
                state.next
            }
        };
        state.transfers.insert(address, Transfer::Moving(id));
        drop(state);
        let this = self.this.clone();
        start(
            data.to_vec(),
            Box::new(move |answer| {
                if let Some(this) = this.upgrade() {
                    this.answered(address, id, answer);
                }
            }),
        );
        Reply::Pending
    }

    /// Keeps the host's answer to transfer `id`, unless the guest gave it up,
    /// and wakes the controller.
    fn answered(&self, address: u8, id: u64, answer: Answer) {
        if answer == Err(Failure::Gone) {
            self.left();
        }
        let mut state = self.lock();
        let Some(Transfer::Moving(moving)) = state.transfers.get(&address) else {
            return;
        };
        if *moving != id {
            return;
        }
        state.transfers.insert(address, Transfer::Answered(answer));
        drop(state);
        let wake = self.wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// The reply for a host's answer, an IN transfer's bytes copied to `data`.
fn reply(answer: Answer, data: &mut [u8], input: bool) -> Reply {
    match answer {
        Ok(moved) if input => {
            let length = moved.len().min(data.len());
            data[..length].copy_from_slice(&moved[..length]);
            Reply::Done(length)
        }
        Ok(moved) => Reply::Done(moved.len().min(data.len())),
        Err(Failure::Stall) => Reply::Stall,
        Err(Failure::Error | Failure::Gone) => Reply::Error,
    }
}

impl UsbDevice for Passthrough {
    fn speed(&self) -> Speed {
        self.host.speed()
    }

    fn control(&self, setup: &Setup, data: &mut [u8]) -> Reply {
        match (setup.request_type, setup.request, setup.value) {
            // The host gave the device its address on its own bus, and the
            // controller keeps the guest's, as QEMU's usb-host does.
            (0x00, SET_ADDRESS, _) => return Reply::Done(0),
            // A device in a test mode answers no one until it is powered
            // off, the host included.
            (0x00, SET_FEATURE, TEST_MODE) => return Reply::Stall,
            _ => {}
        }
        let setup = *setup;
        let host = &self.host;
        self.ask(0, data, setup.is_in(), |sent, done| {
            match (setup.request_type, setup.request) {
                (0x00, SET_CONFIGURATION) => host.configure(setup.value as u8, done),
                (0x01, SET_INTERFACE) => {
                    host.select(setup.index as u8, setup.value as u8, done);
                }
                // The default pipe has no pipe of the host's to clear.
                (0x02, CLEAR_FEATURE)
                    if setup.value == ENDPOINT_HALT && setup.index & 0x7f != 0 =>
                {
                    host.clear_halt(setup.index as u8, done);
                }
                _ => host.control(setup, sent, done),
            }
        })
    }

    fn transfer(&self, address: u8, data: &mut [u8]) -> Reply {
        self.ask(address, data, address & IN != 0, |sent, done| {
            self.host.transfer(address, sent, done);
        })
    }

    fn cancel(&self, address: u8) {
        let removed = self.lock().transfers.remove(&address);
        if let Some(Transfer::Moving(_)) = removed {
            self.host.abort(address);
        }
    }

    /// The host device keeps its configuration, which the guest sets again
    /// after the reset.
    fn reset(&self) {
        let transfers = std::mem::take(&mut self.lock().transfers);
        for (address, transfer) in transfers {
            if let Transfer::Moving(_) = transfer {
                self.host.abort(address);
            }
        }
    }

    fn set_wake(&self, wake: Wake) {
        *self.wake.lock().unwrap() = Some(wake);
    }
}

/// The ports that take host devices, on one controller or several, each
/// with the speeds it serves, and the devices on them by the names the host
/// gave them.
#[derive(Default)]
pub struct Hub {
    controllers: Vec<Box<dyn Ports>>,
    /// The controller's index, its port and the speeds it serves.
    ports: Vec<(usize, usize, &'static [Speed])>,
    /// By index in `ports`.
    plugged: Mutex<BTreeMap<usize, u64>>,
}

/// The speeds a USB 2 port serves on its own, and those that need a USB 1
/// controller beside a USB 2 one.
pub const USB2: &[Speed] = &[Speed::Low, Speed::Full, Speed::High];
pub const USB1: &[Speed] = &[Speed::Low, Speed::Full];
pub const HIGH: &[Speed] = &[Speed::High];
pub const SUPER: &[Speed] = &[Speed::Super];

impl Hub {
    pub fn ports(
        mut self,
        controller: impl Ports + 'static,
        ports: impl IntoIterator<Item = usize>,
        speeds: &'static [Speed],
    ) -> Self {
        let index = self.controllers.len();
        self.controllers.push(Box::new(controller));
        self.ports
            .extend(ports.into_iter().map(|port| (index, port, speeds)));
        self
    }

    /// Plugs `device` as `id` into the first free port that serves its
    /// speed.
    pub fn plug(&self, id: u64, device: Arc<Passthrough>) -> Result<usize, String> {
        let mut plugged = self.plugged.lock().unwrap();
        if plugged.values().any(|&held| held == id) {
            return Err("The device is already connected to the virtual machine.".into());
        }
        let speed = device.speed();
        let serving = |index: &usize| self.ports[*index].2.contains(&speed);
        if !(0..self.ports.len()).any(|index| serving(&index)) {
            return Err("The virtual machine has no USB port for a device of this speed.".into());
        }
        let index = (0..self.ports.len())
            .find(|index| !plugged.contains_key(index) && serving(index))
            .ok_or("The virtual machine has no free USB port for the device.")?;
        let (controller, port, _) = self.ports[index];
        plugged.insert(index, id);
        self.controllers[controller].plug(port, Some(device));
        Ok(port)
    }

    /// Takes device `id` off its port; false if it was on none.
    pub fn unplug(&self, id: u64) -> bool {
        let mut plugged = self.plugged.lock().unwrap();
        let Some(index) = plugged
            .iter()
            .find_map(|(&index, &held)| (held == id).then_some(index))
        else {
            return false;
        };
        plugged.remove(&index);
        let (controller, port, _) = self.ports[index];
        self.controllers[controller].plug(port, None);
        true
    }
}
