//! The packet level UHCI and EHCI share: a device's address, the stages of
//! a control transfer on its default pipe, and the transfers the device left
//! pending. xHCI hands whole transfers to devices, and stopping an endpoint
//! cancels them, so it needs none of this.
//!
//! Neither controller tells the device when the guest gives a transfer up,
//! so the pipe notes the descriptor that asked for each pending transfer, as
//! QEMU does, and cancels it at the device when the guest asks with another
//! descriptor, when an asynchronous queue goes unasked for 32 walks of the
//! schedule or through the walk that answers the guest's doorbell, or when
//! a periodic one goes unasked for a whole frame list. A late answer then
//! never lands in memory the guest reused.
use super::{IN, Reply, Setup, UsbDevice};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const SET_ADDRESS: u8 = 0x05;
/// Walks of the schedule after which a transfer nobody asked for again is
/// given up: an asynchronous queue's, which every walk visits, as QEMU's
/// `QH_VALID`, and a periodic one's, which a walk visits at its interval,
/// after a frame list's length.
const STALE_ASYNCHRONOUS: u64 = 32;
const STALE_PERIODIC: u64 = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Done(usize),
    Nak,
    Stall,
    /// The transfer failed on the bus.
    Error,
}

/// Where the guest asked for a transfer: its descriptor's address, and
/// whether that sits in the asynchronous schedule, which the guest leaves
/// through the doorbell.
#[derive(Clone, Copy, Debug)]
pub struct Visit {
    pub descriptor: u32,
    pub asynchronous: bool,
}

/// A transfer the device left pending, and the walk that last asked for it.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    visit: Visit,
    seen: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
enum Stage {
    #[default]
    Idle,
    /// A device-to-host request, which runs at the first IN token.
    Asked {
        setup: [u8; 8],
    },
    /// The reply, going to the host from `sent`.
    Reply {
        data: Vec<u8>,
        sent: usize,
    },
    /// Collecting the data of a request, which runs at the status stage.
    Request {
        setup: [u8; 8],
        data: Vec<u8>,
    },
    Stalled,
}

/// A device on a port, seen through its packets.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Pipe {
    address: u8,
    stage: Stage,
    /// By endpoint address. A save carries none: no device that leaves a
    /// transfer pending stays through a restore.
    #[serde(skip)]
    waiting: BTreeMap<u8, Waiting>,
    #[serde(skip)]
    walks: u64,
}

/// The packet's answer to a transfer: a pending one is NAKed until the
/// device has its answer.
fn outcome(reply: Reply) -> Outcome {
    match reply {
        Reply::Done(moved) => Outcome::Done(moved),
        Reply::Pending => Outcome::Nak,
        Reply::Stall => Outcome::Stall,
        Reply::Error => Outcome::Error,
    }
}

impl Pipe {
    pub fn address(&self) -> u8 {
        self.address
    }

    /// Forgets the address and any transfer, as a port reset does.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Takes a SETUP packet, which begins a control transfer.
    pub fn setup(&mut self, device: &dyn UsbDevice, bytes: [u8; 8]) {
        // A new SETUP abandons a request the device may still be answering.
        if matches!(self.stage, Stage::Asked { .. } | Stage::Request { .. }) {
            self.waiting.remove(&0);
            device.cancel(0);
        }
        let setup = Setup::from_bytes(bytes);
        self.stage = if setup.is_in() {
            Stage::Asked { setup: bytes }
        } else {
            Stage::Request {
                setup: bytes,
                data: Vec::with_capacity(setup.length.into()),
            }
        };
    }

    /// Runs a device-to-host request at the first token after its SETUP:
    /// `None` once the reply is ready, or the packet's answer until then.
    fn ask(&mut self, device: &dyn UsbDevice, visit: Visit) -> Option<Outcome> {
        let Stage::Asked { setup: bytes } = self.stage else {
            return None;
        };
        let setup = Setup::from_bytes(bytes);
        let mut data = vec![0; setup.length.into()];
        match self.track(device, 0, visit, |device| device.control(&setup, &mut data)) {
            Reply::Done(length) => {
                data.truncate(length);
                self.stage = Stage::Reply { data, sent: 0 };
                None
            }
            Reply::Pending => Some(Outcome::Nak),
            reply => {
                self.stage = Stage::Stalled;
                Some(outcome(reply))
            }
        }
    }

    /// Runs a host-to-device request at its status stage.
    fn finish(
        &mut self,
        device: &dyn UsbDevice,
        bytes: [u8; 8],
        data: Vec<u8>,
        visit: Visit,
    ) -> Outcome {
        let setup = Setup::from_bytes(bytes);
        if setup.request_type == 0 && setup.request == SET_ADDRESS {
            self.address = setup.value as u8 & 0x7f;
            return Outcome::Done(0);
        }
        let mut sent = data.clone();
        sent.resize(setup.length.into(), 0);
        let reply = self.track(device, 0, visit, |device| device.control(&setup, &mut sent));
        match outcome(reply) {
            Outcome::Done(_) => Outcome::Done(0),
            Outcome::Nak => {
                self.stage = Stage::Request { setup: bytes, data };
                Outcome::Nak
            }
            failed => {
                self.stage = Stage::Stalled;
                failed
            }
        }
    }

    /// Answers an IN token on `endpoint` with up to `data.len()` bytes.
    pub fn input(
        &mut self,
        device: &dyn UsbDevice,
        endpoint: u8,
        data: &mut [u8],
        visit: Visit,
    ) -> Outcome {
        if endpoint != 0 {
            let address = IN | endpoint;
            return outcome(self.track(device, address, visit, |device| {
                device.transfer(address, data)
            }));
        }
        if let Some(outcome) = self.ask(device, visit) {
            return outcome;
        }
        match std::mem::take(&mut self.stage) {
            Stage::Reply { data: reply, sent } => {
                let length = (reply.len() - sent).min(data.len());
                data[..length].copy_from_slice(&reply[sent..sent + length]);
                let sent = sent + length;
                self.stage = Stage::Reply { data: reply, sent };
                Outcome::Done(length)
            }
            Stage::Request { setup, data } => self.finish(device, setup, data, visit),
            Stage::Idle | Stage::Stalled | Stage::Asked { .. } => {
                self.stage = Stage::Stalled;
                Outcome::Stall
            }
        }
    }

    pub fn output(
        &mut self,
        device: &dyn UsbDevice,
        endpoint: u8,
        data: &[u8],
        visit: Visit,
    ) -> Outcome {
        if endpoint != 0 {
            return outcome(self.track(device, endpoint, visit, |device| {
                device.transfer(endpoint, &mut data.to_vec())
            }));
        }
        // A request with no data stage, whose status stage this is.
        if let Some(outcome) = self.ask(device, visit) {
            return outcome;
        }
        match &mut self.stage {
            // The device takes no more than the setup packet's length, and
            // a guest could otherwise send without end.
            Stage::Request {
                setup,
                data: received,
            } => {
                let length = Setup::from_bytes(*setup).length;
                let taken = data
                    .len()
                    .min(usize::from(length).saturating_sub(received.len()));
                received.extend(&data[..taken]);
                Outcome::Done(taken)
            }
            // The status stage of a reply, which may end it early.
            Stage::Reply { .. } => {
                self.stage = Stage::Idle;
                Outcome::Done(0)
            }
            Stage::Idle | Stage::Stalled | Stage::Asked { .. } => {
                self.stage = Stage::Stalled;
                Outcome::Stall
            }
        }
    }

    /// Asks the device for a transfer on the endpoint at `address` that
    /// `visit` describes, first cancelling the one it left pending for
    /// another descriptor, which the guest gave up.
    fn track(
        &mut self,
        device: &dyn UsbDevice,
        address: u8,
        visit: Visit,
        transfer: impl FnOnce(&dyn UsbDevice) -> Reply,
    ) -> Reply {
        if self
            .waiting
            .get(&address)
            .is_some_and(|waiting| waiting.visit.descriptor != visit.descriptor)
        {
            self.waiting.remove(&address);
            device.cancel(address);
        }
        let reply = transfer(device);
        if reply == Reply::Pending {
            let seen = self.walks;
            self.waiting.insert(address, Waiting { visit, seen });
        } else {
            self.waiting.remove(&address);
        }
        reply
    }

    /// Ends a walk of the schedule: cancels at `device` the pending
    /// transfers nobody asked for in the last walks, and, when the walk
    /// answers the doorbell, those of the asynchronous schedule it did not
    /// ask for.
    pub fn sweep(&mut self, device: Option<&dyn UsbDevice>, doorbell: bool) {
        let walks = self.walks;
        self.waiting.retain(|&address, waiting| {
            let unseen = walks - waiting.seen;
            let stale = match waiting.visit.asynchronous {
                true => unseen >= STALE_ASYNCHRONOUS || doorbell && unseen != 0,
                false => unseen >= STALE_PERIODIC,
            };
            if stale && let Some(device) = device {
                device.cancel(address);
            }
            !stale
        });
        self.walks += 1;
    }
}
