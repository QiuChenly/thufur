//! Engine reset completes only after both GPU users and CPU preparers retire.
use super::*;

impl Owner {
    fn begin_engine_reset(&self, node: Node) -> Result<u64, NTSTATUS> {
        let mut service = self.service_exclusive()?;
        let result = self.with(node, |s| {
            if s.engine.recovery.is_some() || !s.running() {
                return Err(THUFUR_BUSY);
            }
            let resources = s.shared.resources.as_ref().ok_or(THUFUR_UNSUCCESSFUL)?;
            let context = resources.context(node);
            let space = s
                .shared
                .objects
                .context(context)
                .ok_or(THUFUR_UNSUCCESSFUL)?
                .space;
            let ticket = s
                .engine
                .control_ticket
                .checked_add(1)
                .ok_or(THUFUR_UNSUCCESSFUL)?;
            s.engine.control_ticket = ticket;
            s.engine.storage.suspend();
            s.engine.control = None;
            s.engine.preempt = None;
            s.engine.observed.preempt = None;
            let aborted = match s.engine.queue.reset() {
                Ok(aborted) => aborted,
                Err(_) => {
                    s.engine.queue.recover();
                    return Err(THUFUR_UNSUCCESSFUL);
                }
            };
            // Reset changes retirement bookkeeping without completing work.
            s.engine.status_progress = None;
            s.engine.recovery = Some(EngineReset {
                ticket,
                aborted,
                context,
                space,
                result: None,
            });
            Ok(ticket)
        });
        if result.is_ok() {
            service.cancel_node(node);
        }
        self.signal();
        result
    }

    fn finish_engine_reset(&self, node: Node, ticket: u64) -> Result<u32, NTSTATUS> {
        let result = self.wait_state(node, |s| {
            let Some(reset) = s.engine.recovery.filter(|r| r.ticket == ticket) else {
                return Some(Err(THUFUR_BUSY));
            };
            let result = reset.result?;
            if result.is_ok() {
                s.engine.observed.completed = reset.aborted;
            }
            s.engine.recovery = None;
            Some(result.map(|()| reset.aborted))
        });
        if result.is_err() {
            self.with(node, |s| {
                if s.engine.recovery.is_some_and(|r| r.ticket == ticket) {
                    s.engine.recovery = None;
                    s.engine.storage.suspend();
                    s.engine.queue.recover();
                }
            });
        }
        self.signal();
        result?
    }

    pub(in crate::bindings) fn engine_reset(&self, node: Node) -> Result<u32, NTSTATUS> {
        self.finish_engine_reset(node, self.begin_engine_reset(node)?)
    }

    pub(in crate::bindings) fn engine_responsive(&self, node: Node) -> bool {
        self.with(node, |s| {
            let retired = s.engine.queue.retired();
            let epoch = s.engine.queue.epoch();
            let progress = s
                .engine
                .status_progress
                .is_some_and(|(old_epoch, old_serial)| old_epoch == epoch && retired > old_serial);
            s.engine.status_progress = Some((epoch, retired));
            let idle = s.engine.queue.pending() == 0
                && !s.engine.queue.is_preempting()
                && s.engine.storage.accepted_pending() == 0
                && s.engine.storage.preparation_idle()
                && s.engine.control.is_none();
            s.running()
                && s.engine.recovery.is_none()
                && s.engine.preempt.is_none()
                && !s.engine.queue.is_recovering()
                && (idle || progress)
        })
    }
}

pub(super) fn poll(s: &mut State<'_>) -> bool {
    if !s.running() {
        return false;
    }
    let Some(reset) = s.engine.recovery.as_mut().filter(|r| r.result.is_none()) else {
        return false;
    };
    if !s.engine.storage.preparation_idle() {
        return false;
    }
    // An unchanged private root is an existing protocol idle barrier. The
    // device keeps returning BUSY while the host's aborted GPU work runs.
    match s.engine.queue.root(reset.context, reset.space, 0) {
        Ok(()) => {
            s.engine.storage.idle();
            reset.result = Some(Ok(()));
        }
        Err(crate::scheduler::Error::Full) => return false,
        Err(_) => {
            s.engine.queue.recover();
            reset.result = Some(Err(THUFUR_UNSUCCESSFUL));
        }
    }
    true
}
