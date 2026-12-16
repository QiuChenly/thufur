//! Accepted storage stays owned while the device is busy. Only the FIFO head
//! can acquire a serial, in a bounded timer step under the execution lock.
use super::*;
use crate::scheduler::Error;

pub(super) fn publish(s: &mut State<'_>) -> bool {
    if s.engine.recovery.is_some() || s.engine.preempt.is_some() {
        return false;
    }
    let through = s.engine.control.map_or(u64::MAX, |c| c.through);
    if let Some(rejected) = s
        .engine
        .storage
        .next_rejected_through(through)
        .filter(|_| s.running())
    {
        match s.engine.queue.rejected(rejected.os_id) {
            Ok(()) => {
                s.engine.storage.retire_rejected(rejected.receipt);
                s.engine.observed.completed = rejected.os_id;
            }
            Err(Error::Full) => return false,
            Err(_) => {
                s.engine.storage.suspend();
                s.engine.queue.recover();
            }
        }
        return true;
    }
    let Some(ready) = s.engine.storage.next_through(through) else {
        return false;
    };
    if !s.running()
        && !(matches!(
            s.shared.phase,
            AdapterPhase::Restarting | AdapterPhase::PowerSaving
        ) && ready.internal)
    {
        return false;
    }
    let result = if ready.internal {
        s.engine.queue.submit_internal(ready.descriptor)
    } else {
        s.engine.queue.submit(ready.descriptor, ready.process)
    };
    match result {
        Ok(serial) => {
            s.engine.storage.published(ready.ticket, serial);
            if ready.internal {
                let pending = s
                    .engine
                    .housekeeping
                    .as_mut()
                    .expect("owned internal payload");
                assert_eq!(pending.active_order, ready.ticket);
                pending.serial = Some(serial);
            }
        }
        Err(Error::Full) => return false,
        Err(_) => {
            s.engine.storage.suspend();
            s.engine.queue.recover();
        }
    }
    true
}

impl Owner {}
