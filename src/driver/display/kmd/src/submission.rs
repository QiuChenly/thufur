//! Bounded DMA storage ownership, separate from OS fence identity. Callers
//! serialize transitions; preparation pins snapshots across DPC retirement.
#![forbid(unsafe_code)]
use crate::protocol::{Descriptor, node::Node};

pub const QUEUED: usize = 32;
const PENDING: usize = QUEUED + 1;
pub const SLOTS: usize = PENDING + 1;

#[derive(Clone, Copy, Default)]
struct Slot {
    ticket: Option<u64>,
    serial: Option<u64>,
    ready: Option<Ready>,
    pins: u16,
    quarantine: bool,
}

/// A local intake identity remains valid independently of payload storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub ticket: u64,
    node: Node,
    recovery: u64,
}

impl Receipt {
    pub fn node(self) -> Node {
        self.node
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntakeError {
    Full,
    Suspended,
    Canceled,
    Exhausted,
}

#[derive(Clone, Copy)]
struct Identity {
    os_id: u32,
    context: u32,
    process: usize,
}

#[derive(Clone, Copy)]
struct Intake {
    receipt: Receipt,
    identity: Option<Identity>,
    internal: bool,
    slot: Option<usize>,
    rejection: Option<Rejection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    Pending,
    Retired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejected {
    pub receipt: Receipt,
    pub os_id: u32,
}

/// Accepted by the KMD but not yet published to the device. The local ticket
/// orders payload ownership only; the transport assigns its own serial later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub slot: usize,
    pub ticket: u64,
    pub descriptor: Descriptor,
    pub process: usize,
    pub internal: bool,
}

pub struct Preparation {
    slot: usize,
    epoch: u64,
    receipt: Receipt,
    legacy: bool,
    pins: [usize; PENDING],
    count: usize,
}

impl Preparation {
    pub fn node(&self) -> Node {
        self.receipt.node
    }

    pub fn order(&self) -> u64 {
        self.receipt.ticket
    }

    pub fn slot(&self) -> usize {
        self.slot
    }
    pub fn pending(&self) -> &[usize] {
        &self.pins[..self.count]
    }
}

pub struct Storage {
    node: Node,
    slots: [Slot; SLOTS],
    intake: [Option<Intake>; PENDING],
    preparing: Option<usize>,
    preparing_context: Option<u32>,
    order: u64,
    completed: u64,
    last_submitted_os: u32,
    epoch: u64,
    recovery: u64,
    suspended: bool,
}

impl Storage {
    /// Retain an immutable internal payload across retirement/cancellation.
    pub fn hold(&mut self, slot: usize) {
        self.slots[slot].pins += 1;
    }

    pub fn release(&mut self, slot: usize) {
        self.slots[slot].pins -= 1;
    }

    pub const fn new(node: Node) -> Self {
        Self {
            node,
            slots: [Slot {
                ticket: None,
                serial: None,
                ready: None,
                pins: 0,
                quarantine: false,
            }; SLOTS],
            intake: [None; PENDING],
            preparing: None,
            preparing_context: None,
            order: 0,
            completed: 0,
            last_submitted_os: 0,
            epoch: 0,
            recovery: 0,
            suspended: false,
        }
    }

    pub fn begin(&mut self) -> Option<Preparation> {
        self.begin_legacy(false)
    }

    pub fn begin_internal(&mut self) -> Option<Preparation> {
        self.begin_legacy(true)
    }

    /// Retain trusted WDDM identity before waiting for the shared preparer.
    /// Recovery may be suspended: intake remains possible, but preparation waits.
    pub fn reserve(
        &mut self,
        os_id: u32,
        context: u32,
        process: usize,
    ) -> Result<Receipt, IntakeError> {
        self.reserve_identity(
            Some(Identity {
                os_id,
                context,
                process,
            }),
            false,
        )
    }

    fn reserve_identity(
        &mut self,
        identity: Option<Identity>,
        internal: bool,
    ) -> Result<Receipt, IntakeError> {
        if self.epoch == u64::MAX || self.recovery == u64::MAX {
            return Err(IntakeError::Exhausted);
        }
        let ticket = self.order.checked_add(1).ok_or(IntakeError::Exhausted)?;
        let queued = self
            .intake
            .iter()
            .flatten()
            .filter(|i| i.internal == internal)
            .count();
        if queued >= if internal { 1 } else { QUEUED } {
            return Err(IntakeError::Full);
        }
        let entry = self.intake.iter_mut().find(|i| i.is_none()).unwrap();
        let receipt = Receipt {
            ticket,
            node: self.node,
            recovery: self.recovery,
        };
        *entry = Some(Intake {
            receipt,
            identity,
            internal,
            slot: None,
            rejection: None,
        });
        self.order = ticket;
        if !internal && let Some(identity) = identity {
            self.last_submitted_os = identity.os_id;
        }
        Ok(receipt)
    }

    /// Root invalidation does not cancel intake; recovery does. Check the epoch
    /// even after retirement so a later watermark cannot complete canceled work.
    pub fn check(&self, receipt: Receipt) -> Result<(), IntakeError> {
        if receipt.node != self.node || receipt.recovery != self.recovery {
            Err(IntakeError::Canceled)
        } else if self.suspended {
            Err(IntakeError::Suspended)
        } else {
            Ok(())
        }
    }

    /// Private validation may withdraw Raw intake after releasing its lease.
    /// Published/ready OS rejection fences must instead retire in node order.
    pub fn withdraw(&mut self, receipt: Receipt) -> bool {
        let Some(entry) = self.intake.iter_mut().find(|i| {
            i.is_some_and(|i| i.receipt == receipt && i.slot.is_none() && i.rejection.is_none())
        }) else {
            return false;
        };
        *entry = None;
        true
    }

    /// A public malformed buffer keeps its ordered identity after the CPU
    /// lease ends. It owns no device serial or DMA payload.
    pub fn reject(&mut self, receipt: Receipt) -> Result<(), IntakeError> {
        self.check(receipt)?;
        let intake = self
            .intake
            .iter_mut()
            .flatten()
            .find(|i| {
                i.receipt == receipt
                    && i.slot.is_none()
                    && !i.internal
                    && i.identity.is_some()
                    && i.rejection.is_none()
            })
            .ok_or(IntakeError::Canceled)?;
        intake.rejection = Some(Rejection::Pending);
        Ok(())
    }

    /// Include published predecessors: they must actually retire before a
    /// rejected fence can become the node's last completed OS identity.
    pub fn next_rejected_through(&self, cutoff: u64) -> Option<Rejected> {
        if self.suspended {
            return None;
        }
        let intake = self
            .intake
            .iter()
            .flatten()
            .filter(|i| i.rejection != Some(Rejection::Retired))
            .min_by_key(|i| i.receipt.ticket)?;
        if intake.rejection != Some(Rejection::Pending) || intake.receipt.ticket > cutoff {
            return None;
        }
        Some(Rejected {
            receipt: intake.receipt,
            os_id: intake.identity.unwrap().os_id,
        })
    }

    pub fn retire_rejected(&mut self, receipt: Receipt) {
        assert!(
            self.next_rejected_through(u64::MAX)
                .is_some_and(|r| r.receipt == receipt)
        );
        let intake = self
            .intake
            .iter_mut()
            .flatten()
            .find(|i| i.receipt == receipt)
            .unwrap();
        intake.rejection = Some(Rejection::Retired);
        self.completed = self.completed.max(receipt.ticket);
    }

    /// A committed rejection result survives recovery until its PASSIVE
    /// caller consumes it. A later epoch must never turn it into false success.
    pub fn rejection(&self, receipt: Receipt) -> Result<Rejection, IntakeError> {
        self.intake
            .iter()
            .flatten()
            .find(|i| i.receipt == receipt)
            .and_then(|i| i.rejection)
            .ok_or(IntakeError::Canceled)
    }

    pub fn acknowledge_rejected(&mut self, receipt: Receipt) {
        let intake = self
            .intake
            .iter_mut()
            .find(|i| {
                i.is_some_and(|i| i.receipt == receipt && i.rejection == Some(Rejection::Retired))
            })
            .unwrap();
        *intake = None;
    }

    fn free_slot(&self) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.ticket.is_none() && s.pins == 0 && !s.quarantine)
    }

    fn first_raw(&self) -> Option<Intake> {
        self.intake
            .iter()
            .flatten()
            .filter(|i| i.slot.is_none() && i.rejection.is_none())
            .min_by_key(|i| i.receipt.ticket)
            .copied()
    }

    fn begin_legacy(&mut self, internal: bool) -> Option<Preparation> {
        // Existing private callers provide identity at enqueue. A failed begin
        // must neither reserve an invisible Raw item nor consume a local ticket.
        if self.suspended || self.preparing.is_some() || self.first_raw().is_some() {
            return None;
        }
        self.free_slot()?;
        let receipt = self.reserve_identity(None, internal).ok()?;
        let mut preparation = self.prepare_reserved(receipt).unwrap().unwrap();
        preparation.legacy = true;
        Some(preparation)
    }

    /// Only the earliest Raw intake may claim the shared scratch and a payload.
    /// None means wait, retaining the receipt and its queue credit.
    pub fn prepare_reserved(
        &mut self,
        receipt: Receipt,
    ) -> Result<Option<Preparation>, IntakeError> {
        self.check(receipt)?;
        let entry = self
            .intake
            .iter()
            .position(|i| i.is_some_and(|i| i.receipt == receipt))
            .ok_or(IntakeError::Canceled)?;
        if self.intake[entry].unwrap().rejection.is_some() {
            return Err(IntakeError::Canceled);
        }
        if self.preparing.is_some() || self.first_raw().is_none_or(|i| i.receipt != receipt) {
            return Ok(None);
        }
        let Some(slot) = self.free_slot() else {
            return Ok(None);
        };
        let mut preparation = Preparation {
            slot,
            epoch: self.epoch,
            receipt,
            legacy: false,
            pins: [0; PENDING],
            count: 0,
        };
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.ticket.is_some() {
                preparation.pins[preparation.count] = i;
                preparation.count += 1;
                s.pins += 1;
            }
        }
        preparation.pins[..preparation.count].sort_unstable_by_key(|i| self.slots[*i].ticket);
        self.preparing = Some(slot);
        let intake = self.intake[entry].as_mut().unwrap();
        self.preparing_context = intake.identity.map(|i| i.context);
        intake.slot = Some(slot);
        Ok(Some(preparation))
    }

    pub fn ready(&self, preparation: &Preparation) -> bool {
        self.preparing == Some(preparation.slot)
            && preparation.epoch == self.epoch
            && self.check(preparation.receipt).is_ok()
            && self.slots[preparation.slot].ticket.is_none()
    }

    fn accept_ticket(&mut self, preparation: &Preparation) -> u64 {
        assert!(self.ready(preparation));
        self.slots[preparation.slot].ticket = Some(preparation.receipt.ticket);
        preparation.receipt.ticket
    }

    /// Commit the immutable payload and its credit before returning to WDDM.
    /// Busy hardware leaves this item ready without consuming a device serial.
    pub fn enqueue(
        &mut self,
        preparation: &Preparation,
        mut descriptor: Descriptor,
        mut process: usize,
    ) -> u64 {
        let ticket = self.accept_ticket(preparation);
        let intake = self
            .intake
            .iter_mut()
            .flatten()
            .find(|i| i.receipt == preparation.receipt)
            .unwrap();
        if let Some(identity) = intake.identity {
            descriptor.os_id = identity.os_id;
            descriptor.context = identity.context;
            process = identity.process;
        } else {
            intake.identity = Some(Identity {
                os_id: descriptor.os_id,
                context: descriptor.context,
                process,
            });
            if !intake.internal {
                self.last_submitted_os = descriptor.os_id;
            }
        }
        self.preparing_context = Some(descriptor.context);
        let slot = &mut self.slots[preparation.slot];
        slot.ready = Some(Ready {
            slot: preparation.slot,
            ticket,
            descriptor,
            process,
            internal: intake.internal,
        });
        ticket
    }

    pub fn next(&self) -> Option<Ready> {
        self.next_through(u64::MAX)
    }

    /// Publication cannot pass an earlier Raw/preparing item or root barrier.
    pub fn next_through(&self, cutoff: u64) -> Option<Ready> {
        if self.suspended {
            return None;
        }
        let intake = self
            .intake
            .iter()
            .flatten()
            .filter(|i| i.rejection != Some(Rejection::Retired))
            .filter(|i| i.slot.is_none_or(|slot| self.slots[slot].serial.is_none()))
            .min_by_key(|i| i.receipt.ticket)?;
        if intake.receipt.ticket > cutoff {
            return None;
        }
        self.slots[intake.slot?].ready
    }

    fn check_serial(&self, serial: u64) {
        assert!(serial != 0);
        assert!(
            self.slots
                .iter()
                .all(|s| s.serial.is_none_or(|old| old < serial))
        );
    }

    /// Called under the publication lock only after the device accepts next().
    pub fn published(&mut self, ticket: u64, serial: u64) {
        let next = self.next().filter(|r| r.ticket == ticket).unwrap();
        self.check_serial(serial);
        let slot = &mut self.slots[next.slot];
        slot.ready = None;
        slot.serial = Some(serial);
    }

    pub fn finish(&mut self, preparation: Preparation) {
        assert_eq!(preparation.receipt.node, self.node);
        assert_eq!(self.preparing, Some(preparation.slot));
        for i in preparation.pending() {
            self.slots[*i].pins -= 1;
        }
        if self.slots[preparation.slot].ticket.is_none()
            && let Some(entry) = self
                .intake
                .iter_mut()
                .find(|i| i.is_some_and(|i| i.receipt == preparation.receipt))
        {
            if preparation.legacy {
                *entry = None;
            } else {
                entry.as_mut().unwrap().slot = None;
            }
        }
        self.preparing = None;
        self.preparing_context = None;
    }

    pub fn retire(&mut self, through: u64, mut retired: impl FnMut(usize, u64)) {
        // Slot reuse does not preserve order. Metadata must commit in serial
        // order, before releasing storage that a later preparer can overwrite.
        while let Some((index, serial)) = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.serial.filter(|&n| n <= through).map(|n| (i, n)))
            .min_by_key(|&(_, serial)| serial)
        {
            retired(index, serial);
            let s = &mut self.slots[index];
            if let Some(ticket) = s.ticket.take() {
                self.completed = self.completed.max(ticket);
                let entry = self
                    .intake
                    .iter_mut()
                    .find(|i| i.is_some_and(|i| i.receipt.ticket == ticket))
                    .unwrap();
                *entry = None;
            }
            s.serial = None;
        }
    }

    pub fn accepted_pending(&self) -> usize {
        self.accepted_through(u64::MAX)
    }

    /// Cancellation invalidates the lease but does not stop its CPU reads.
    pub fn preparation_idle(&self) -> bool {
        self.preparing.is_none()
    }

    /// Recovery may cancel intake while its CPU lease still reads context
    /// resources. That lease keeps the trusted identity until finish.
    pub fn context_pending(&self, context: u32) -> bool {
        self.preparing_context == Some(context)
            || self.intake.iter().flatten().any(|i| {
                i.identity
                    .is_some_and(|identity| identity.context == context)
            })
    }

    pub fn accepted_through(&self, cutoff: u64) -> usize {
        self.intake
            .iter()
            .flatten()
            .filter(|i| i.receipt.ticket <= cutoff)
            .count()
    }

    pub fn last_order(&self) -> u64 {
        self.order
    }

    /// Like the device completion watermark, valid only in the same recovery
    /// epoch. A later completed ticket cannot prove a canceled ticket succeeded.
    pub fn completed_order(&self) -> u64 {
        self.completed
    }

    pub fn last_submitted_os(&self) -> u32 {
        self.last_submitted_os
    }

    /// An OS callback is submitted even if recovery prevents local intake.
    /// Adapter reset must retain that newest opaque identity as its baseline.
    pub fn observe_submission(&mut self, os: u32) {
        self.last_submitted_os = os;
    }

    /// Root changes invalidate derived preparation without changing the node's
    /// accepted work. Exhaustion is terminal; epochs never wrap or alias.
    pub fn invalidate(&mut self) -> bool {
        if let Some(next) = self.epoch.checked_add(1) {
            self.epoch = next;
            true
        } else {
            self.suspended = true;
            false
        }
    }

    /// A real preemption record proves GPU retirement, but CPU preparation
    /// must also acknowledge cancellation before reopening storage admission.
    pub fn preempt(&mut self) -> bool {
        if !self.preparation_idle() {
            return false;
        }
        let valid = self.cancel();
        self.idle();
        valid
    }

    /// Reset/uncertain publication may leave GPU readers alive. Keep their
    /// slots quarantined until an actual device-idle barrier succeeds.
    pub fn suspend(&mut self) {
        self.cancel();
        self.suspended = true;
    }

    fn cancel(&mut self) -> bool {
        let valid = self.invalidate();
        let recovery = self.recovery.checked_add(1);
        if let Some(recovery) = recovery {
            self.recovery = recovery;
        }
        for intake in &mut self.intake {
            if intake.is_some_and(|i| i.rejection != Some(Rejection::Retired)) {
                *intake = None;
            }
        }
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.ticket.take().is_some() || self.preparing == Some(i) {
                s.quarantine = true;
            }
            // Keep the published serial while quarantined. GPU completions
            // may still arrive before preemption acknowledges cancellation;
            // their metadata must retire even though CPU receipts are gone.
            s.ready = None;
        }
        if recovery.is_none() {
            self.suspended = true;
        }
        valid && recovery.is_some()
    }

    pub fn idle(&mut self) {
        for s in &mut self.slots {
            s.quarantine = false;
            s.serial = None;
        }
        self.suspended = self.epoch == u64::MAX || self.recovery == u64::MAX;
    }
}

#[cfg(test)]
mod tests;
