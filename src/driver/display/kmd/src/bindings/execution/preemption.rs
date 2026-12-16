//! A GPU preemption record does not acknowledge outstanding CPU input reads.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Pending {
    request: u32,
    pub(super) issued: bool,
    pub completed: Option<u32>,
}

impl Owner {
    pub(in crate::bindings) fn preempt(&self, node: Node, request: u32) -> Result<(), NTSTATUS> {
        self.with(node, |s| {
            if !s.running() || s.engine.recovery.is_some() || s.engine.preempt.is_some() {
                return Err(THUFUR_BUSY);
            }
            let issued = !s.passive_command();
            if issued {
                s.engine
                    .queue
                    .preempt(request)
                    .map_err(|_| THUFUR_UNSUCCESSFUL)?;
            }
            s.engine.storage.suspend();
            s.engine.observed.preempt = None;
            s.engine.preempt = Some(Pending {
                request,
                issued,
                completed: None,
            });
            Ok(())
        })
    }
}

pub(super) fn received(s: &mut State<'_>, request: u32, completed: u32) -> bool {
    if let Some(preempt) = s.engine.preempt.as_mut().filter(|p| p.request == request) {
        preempt.completed = Some(completed);
        true
    } else {
        s.engine.storage.suspend();
        s.engine.queue.recover();
        false
    }
}

pub(super) fn poll(s: &mut State<'_>) -> bool {
    if !s.running() || s.engine.recovery.is_some() || !s.engine.storage.preparation_idle() {
        return false;
    }
    if let Some(preempt) = s.engine.preempt.as_mut().filter(|p| !p.issued) {
        match s.engine.queue.preempt(preempt.request) {
            Ok(()) => {}
            Err(crate::scheduler::Error::Full) => return false,
            Err(_) => s.engine.queue.recover(),
        }
        preempt.issued = true;
        return true;
    }
    let Some(preempt) = s.engine.preempt.filter(|p| p.completed.is_some()) else {
        return false;
    };
    if s.engine.storage.preempt() {
        s.engine.observed.preempt = Some((preempt.request, preempt.completed.unwrap()));
    } else {
        s.engine.storage.suspend();
        s.engine.queue.recover();
    }
    s.engine.preempt = None;
    true
}
