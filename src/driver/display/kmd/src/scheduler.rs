//! Bounded submission identities. Callers serialize access with the ISR;
//! these transitions neither allocate nor wait and never order OS fence IDs.
#![forbid(unsafe_code)]
use crate::protocol::{Descriptor, Record, registers::*};

pub const CAPACITY: usize = MAX_RING_ENTRIES as usize / 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub serial: u64,
    pub os_id: u32,
    pub context: u32,
    /// Retained Dxgkrnl handle, never a process identity supplied by a DMA.
    pub process: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    pub packet: Option<Identity>,
    pub reason: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Full,
    Invalid,
    Recovering,
    Exhausted,
}

pub struct Scheduler {
    pending: [Option<Pending>; CAPACITY],
    head: usize,
    count: usize,
    submitted: u64,
    retired: u64,
    completed_os: u32,
    completed_internal: u64,
    epoch: u64,
    recovering: bool,
}

#[derive(Clone, Copy)]
struct Pending {
    identity: Identity,
    internal: bool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub const fn new() -> Self {
        Self::at(0)
    }

    /// A stopped/reloaded driver continues the VM's accepted serial sequence.
    pub const fn at(serial: u64) -> Self {
        Self {
            pending: [None; CAPACITY],
            head: 0,
            count: 0,
            submitted: serial,
            retired: serial,
            completed_os: 0,
            completed_internal: 0,
            epoch: 0,
            recovering: false,
        }
    }

    /// Commit only after a descriptor slot and record credit are available.
    /// The caller owns the DMA storage through its retirement or reset.
    pub fn submit(&mut self, dma: Descriptor, process: usize) -> Result<Descriptor, Error> {
        self.insert(dma, process, false)
    }

    /// Driver housekeeping has a serial and storage lifetime, but no OS fence.
    /// Zero on the wire is opaque; only this trusted ledger marks it internal.
    pub fn submit_internal(&mut self, mut dma: Descriptor) -> Result<Descriptor, Error> {
        dma.os_id = 0;
        self.insert(dma, 0, true)
    }

    fn insert(
        &mut self,
        mut dma: Descriptor,
        process: usize,
        internal: bool,
    ) -> Result<Descriptor, Error> {
        if self.recovering {
            return Err(Error::Recovering);
        }
        if self.count == CAPACITY {
            return Err(Error::Full);
        }
        dma.serial = self.submitted.checked_add(1).ok_or(Error::Exhausted)?;
        if dma.context >= MAX_CONTEXTS
            || Descriptor::validate(&dma.encode(), self.submitted).is_err()
        {
            return Err(Error::Invalid);
        }
        self.pending[(self.head + self.count) % CAPACITY] = Some(Pending {
            identity: Identity {
                serial: dma.serial,
                os_id: dma.os_id,
                context: dma.context,
                process,
            },
            internal,
        });
        self.count += 1;
        self.submitted = dma.serial;
        Ok(dma)
    }

    /// A busy doorbell accepted none of this publication. Only its newest,
    /// still unpublished identity may be returned; accepted serials stay used.
    pub(crate) fn unpublished(&mut self, serial: u64) {
        assert!(self.count != 0 && serial == self.submitted);
        let last = (self.head + self.count - 1) % CAPACITY;
        assert!(self.pending[last].is_some_and(|p| p.identity.serial == serial));
        self.pending[last] = None;
        self.count -= 1;
        self.submitted -= 1;
    }

    fn find(&self, serial: u64) -> Option<(usize, Pending)> {
        (0..self.count).find_map(|i| {
            self.pending[(self.head + i) % CAPACITY]
                .filter(|p| p.identity.serial == serial)
                .map(|p| (i, p))
        })
    }

    fn retire(&mut self, through: usize, serial: u64) -> Option<u32> {
        let mut completed = None;
        for _ in 0..=through {
            let p = self.pending[self.head].unwrap();
            if p.internal {
                self.completed_internal = p.identity.serial;
            } else {
                self.completed_os = p.identity.os_id;
                completed = Some(self.completed_os);
            }
            self.pending[self.head] = None;
            self.head = (self.head + 1) % CAPACITY;
            self.count -= 1;
        }
        self.retired = serial;
        completed
    }

    /// Duplicate/older fence words are expected after a fault advances the
    /// OS fence while the device word still holds its last successful serial.
    pub fn complete(&mut self, serial: u64) -> Result<Option<u32>, Error> {
        if self.recovering {
            return Err(Error::Recovering);
        }
        if serial <= self.retired {
            return Ok(None);
        }
        let (at, packet) = self.find(serial).ok_or(Error::Invalid)?;
        Ok(self.retire(at, packet.identity.serial))
    }

    pub fn fault(&mut self, record: Option<Record>) -> Fault {
        let known_reason = record.filter(|r| {
            r.kind == RECORD_FAULT && (FAULT_DESCRIPTOR..=FAULT_GPU).contains(&r.reason)
        });
        let packet = known_reason
            .filter(|r| r.reason != FAULT_SERIAL && r.request == 0)
            .and_then(|r| {
                self.find(r.serial)
                    .filter(|(_, p)| !p.internal && p.identity.context == r.context)
            });
        let trusted = packet.filter(|_| !self.recovering);
        if let Some((at, packet)) = trusted {
            self.retire(at, packet.identity.serial);
        } else {
            self.recovering = true;
        }
        Fault {
            packet: trusted.map(|(_, p)| p.identity),
            reason: known_reason.map_or(FAULT_DESCRIPTOR, |r| r.reason),
        }
    }

    /// The preemption record follows every admitted packet's completion/fault.
    /// It discards all remaining (unadmitted) identities, not just ring slots.
    pub fn preempt(&mut self, completed: u64) -> Result<u32, Error> {
        self.complete(completed)?;
        self.clear()?;
        self.retired = self.submitted;
        Ok(self.completed_os)
    }

    /// A malformed SubmitCommandVirtual becomes completed only after all
    /// previous work retires. It never creates a successful device fence.
    pub fn rejected(&mut self, os: u32) -> Result<(), Error> {
        if self.recovering {
            return Err(Error::Recovering);
        }
        if self.count != 0 {
            return Err(Error::Full);
        }
        self.completed_os = os;
        Ok(())
    }

    /// Reset returns the host's aborted serial and accepted watermark. Only
    /// accepted serials are consumed: a corrupted serial never advances it.
    /// WDDM resubmissions get fresh identities after the accepted watermark.
    pub fn reset(&mut self, aborted: u64, accepted: u64) -> Result<u32, Error> {
        if accepted > self.submitted || aborted > accepted || accepted < self.retired {
            return Err(Error::Invalid);
        }
        let last_aborted = if aborted <= self.retired {
            self.completed_os
        } else {
            let (at, _) = self.find(aborted).ok_or(Error::Invalid)?;
            (0..=at)
                .rev()
                .find_map(|i| {
                    self.pending[(self.head + i) % CAPACITY]
                        .filter(|p| !p.internal)
                        .map(|p| p.identity.os_id)
                })
                .unwrap_or(self.completed_os)
        };
        self.reset_serials(accepted)?;
        // WDDM advances its preemption baseline through the aborted packet.
        // This neither publishes a device fence nor completes internal work.
        self.completed_os = last_aborted;
        Ok(last_aborted)
    }

    /// Adapter recovery advances Windows through every accepted OS request,
    /// including Raw intake that never acquired a device serial.
    pub fn adapter_reset(&mut self, accepted: u64, last_os: u32) -> Result<(), Error> {
        if accepted > self.submitted || accepted < self.retired {
            return Err(Error::Invalid);
        }
        self.reset_serials(accepted)?;
        self.completed_os = last_os;
        Ok(())
    }

    fn reset_serials(&mut self, accepted: u64) -> Result<(), Error> {
        self.clear()?;
        self.submitted = accepted;
        self.retired = accepted;
        self.recovering = false;
        Ok(())
    }

    fn clear(&mut self) -> Result<(), Error> {
        self.epoch = self.epoch.checked_add(1).ok_or(Error::Exhausted)?;
        self.pending.fill(None);
        self.head = 0;
        self.count = 0;
        Ok(())
    }

    pub fn last_completed(&self) -> u32 {
        self.completed_os
    }

    pub fn retired(&self) -> u64 {
        self.retired
    }

    pub fn internal_completed(&self) -> u64 {
        self.completed_internal
    }

    /// A completion watermark only proves success within the same recovery
    /// epoch. Later success cannot complete work discarded by preemption.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn pending(&self) -> usize {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(q: &mut Scheduler, context: u32, os_id: u32) -> Descriptor {
        q.submit(
            Descriptor {
                context,
                os_id,
                address: 4096,
                bytes: 4,
                ..Descriptor::default()
            },
            context as usize + 100,
        )
        .unwrap()
    }
    fn fault(d: Descriptor, reason: u32) -> Record {
        Record {
            serial: d.serial,
            context: d.context,
            reason,
            kind: RECORD_FAULT,
            ..Record::default()
        }
    }

    #[test]
    fn failed_packet_is_retired_once_and_healthy_work_continues() {
        let mut q = Scheduler::new();
        let a = submit(&mut q, 1, u32::MAX - 1);
        let b = submit(&mut q, 2, u32::MAX);
        let c = submit(&mut q, 1, 1);
        assert_eq!(q.complete(a.serial), Ok(Some(a.os_id)));
        let failed = q.fault(Some(fault(b, FAULT_COMMAND)));
        assert_eq!(failed.packet.unwrap().process, 102);
        assert_eq!(q.last_completed(), b.os_id);
        assert_eq!(q.complete(a.serial), Ok(None));
        assert_eq!(q.complete(b.serial), Ok(None));
        assert_eq!(q.pending(), 1);
        assert_eq!(q.complete(c.serial), Ok(Some(1)));
        let d = submit(&mut q, 1, 1);
        assert_eq!(q.complete(d.serial), Ok(Some(1)));
    }

    #[test]
    fn adapter_reset_uses_the_trusted_last_os_even_without_a_device_serial() {
        let mut q = Scheduler::new();
        let completed = submit(&mut q, 0, u32::MAX - 1);
        assert_eq!(q.complete(completed.serial), Ok(Some(completed.os_id)));
        let pending = submit(&mut q, 0, u32::MAX);
        let internal = q.submit_internal(pending).unwrap();
        q.fault(Some(fault(internal, FAULT_COMMAND)));
        let epoch = q.epoch();
        for accepted in [completed.serial - 1, internal.serial + 1] {
            assert_eq!(q.adapter_reset(accepted, 0), Err(Error::Invalid));
            assert_eq!(
                (q.pending(), q.epoch(), q.last_completed()),
                (2, epoch, completed.os_id)
            );
        }
        // OS ID zero belongs to later Raw intake, absent from this ledger.
        assert_eq!(q.adapter_reset(internal.serial, 0), Ok(()));
        assert_eq!(
            (q.pending(), q.retired(), q.last_completed()),
            (0, internal.serial, 0)
        );
        assert_eq!(q.internal_completed(), 0);
        assert_eq!(q.epoch(), epoch + 1);
        assert_eq!(q.complete(internal.serial), Ok(None));
        let next = submit(&mut q, 0, 0);
        assert_eq!(next.serial, internal.serial + 1);
        assert_eq!(q.complete(next.serial), Ok(Some(0)));
        assert_eq!(q.adapter_reset(next.serial, 1), Ok(()));
        assert_eq!(q.last_completed(), 1);
    }
}
