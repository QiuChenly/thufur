//! Ordered control commands, with slow display MMIO kept at PASSIVE_LEVEL.
use super::*;

impl State<'_> {
    fn begin_control(&mut self, operation: ControlOperation) -> Option<Result<u64, NTSTATUS>> {
        if !self.running() {
            return Some(Err(THUFUR_UNSUCCESSFUL));
        }
        if self.engine.control.is_some()
            || self.engine.recovery.is_some()
            || self.engine.preempt.is_some()
        {
            return None;
        }
        if !self.engine.storage.invalidate() {
            return Some(Err(THUFUR_UNSUCCESSFUL));
        }
        let Some(ticket) = self.engine.control_ticket.checked_add(1) else {
            return Some(Err(THUFUR_UNSUCCESSFUL));
        };
        self.engine.control_ticket = ticket;
        self.engine.control = Some(ControlCommand {
            ticket,
            through: self.engine.storage.last_order(),
            operation,
            executing: false,
            result: None,
        });
        Some(Ok(ticket))
    }
}

impl Owner {
    pub(in crate::bindings) fn bind_root(
        &self,
        node: Node,
        context: u32,
        space: u32,
        root: Root,
    ) -> Result<(), NTSTATUS> {
        let segment = self.adapter().segment().1;
        if !root.valid(segment) {
            return Err(THUFUR_INVALID);
        }
        let ticket = self.wait_state(node, |s| {
            if !s.running() {
                return Some(Err(THUFUR_UNSUCCESSFUL));
            }
            match s.shared.objects.context(context) {
                Some(c) if c.space != space || c.node != node => return Some(Err(THUFUR_INVALID)),
                None => return Some(Err(THUFUR_INVALID)),
                _ => {}
            }
            s.begin_control(ControlOperation::Root {
                context,
                space,
                root,
            })
        })??;
        self.wait_control(node, ticket)
    }

    pub(in crate::bindings) fn remove_context(
        &self,
        node: Node,
        context: u32,
    ) -> Result<(), NTSTATUS> {
        let ticket = self.wait_state(node, |s| {
            s.begin_control(ControlOperation::RemoveContext(context))
        })??;
        self.wait_control(node, ticket)
    }

    fn wait_control(&self, node: Node, ticket: u64) -> Result<(), NTSTATUS> {
        self.signal();
        let result = self.wait_state(node, |s| result(s, ticket));
        if result.is_err() {
            self.with(node, |s| {
                if s.engine.control.is_some_and(|c| c.ticket == ticket) {
                    s.engine.control = None;
                    s.engine.storage.suspend();
                    s.engine.queue.recover();
                }
            });
        }
        self.signal();
        result?
    }

    pub(in crate::bindings) fn display_control<T>(
        &self,
        action: impl FnOnce(super::super::adapter::DisplayPort) -> Result<T, NTSTATUS>,
    ) -> Result<T, NTSTATUS> {
        // Capture both cutoffs atomically, before waiting for either engine.
        // Later submissions cannot starve display control or power-off.
        let tickets = self.wait_nodes(Node::Render, |shared, engines| {
            if shared.phase != AdapterPhase::Running {
                return Some(Err(THUFUR_UNSUCCESSFUL));
            }
            if engines
                .iter()
                .any(|s| s.control.is_some() || s.recovery.is_some() || s.preempt.is_some())
            {
                return None;
            }
            let mut tickets = [0; NODE_COUNT as usize];
            for (i, engine) in engines.iter().enumerate() {
                tickets[i] = match engine.control_ticket.checked_add(1) {
                    Some(ticket) => ticket,
                    None => return Some(Err(THUFUR_UNSUCCESSFUL)),
                };
            }
            let mut engines = engines;
            for engine in &mut engines {
                if !engine.storage.invalidate() {
                    return Some(Err(THUFUR_UNSUCCESSFUL));
                }
            }
            for (engine, &ticket) in engines.into_iter().zip(&tickets) {
                engine.control_ticket = ticket;
                engine.control = Some(ControlCommand {
                    ticket,
                    through: engine.storage.last_order(),
                    operation: ControlOperation::Display,
                    executing: false,
                    result: None,
                });
            }
            Some(Ok(tickets))
        })??;
        self.signal();
        let result = (|| {
            let service = loop {
                self.wait_nodes(Node::Render, |shared, engines| {
                    match display_ready(shared, &engines, &tickets) {
                        Ok(false) => None,
                        result => Some(result.map(|_| ())),
                    }
                })??;
                let service = self.service_exclusive()?;
                let ready = self.with_nodes(|shared, engines| {
                    if !display_ready(shared, &engines, &tickets)? {
                        return Ok(false);
                    }
                    for engine in engines {
                        engine.control.as_mut().unwrap().executing = true;
                    }
                    Ok::<_, NTSTATUS>(true)
                })?;
                if ready {
                    break service;
                }
            };
            // Reset and DPC command issuers require this service token. Both
            // cutoffs are drained; no lock or state borrow crosses slow MMIO.
            let result = action(self.runtime().display_port());
            self.with_nodes(|_, engines| {
                for (engine, &ticket) in engines.into_iter().zip(&tickets) {
                    if engine.control.is_some_and(|c| c.ticket == ticket) {
                        engine.control = None;
                        engine.storage.idle();
                    }
                }
            });
            drop(service);
            result
        })();
        if result.is_err() {
            self.with_nodes(|_, engines| {
                for (engine, &ticket) in engines.into_iter().zip(&tickets) {
                    if engine.control.is_some_and(|c| c.ticket == ticket) {
                        engine.control = None;
                    }
                }
            });
        }
        self.signal();
        result
    }

    pub(in crate::bindings) fn command<T>(
        &self,
        node: Node,
        mut action: impl FnMut(&mut State<'_>) -> Result<T, NTSTATUS>,
    ) -> Result<T, NTSTATUS> {
        self.wait_state(node, |s| s.command_available().then(|| action(s)))?
    }
}

fn display_ready(
    shared: &SharedState,
    engines: &[&mut NodeState; NODE_COUNT as usize],
    tickets: &[u64; NODE_COUNT as usize],
) -> Result<bool, NTSTATUS> {
    if shared.phase != AdapterPhase::Running {
        return Err(THUFUR_UNSUCCESSFUL);
    }
    let mut ready = true;
    for (engine, &ticket) in engines.iter().zip(tickets) {
        let control = engine
            .control
            .filter(|c| c.ticket == ticket)
            .ok_or(THUFUR_BUSY)?;
        if engine.queue.is_recovering() {
            return Err(THUFUR_UNSUCCESSFUL);
        }
        ready &= engine.recovery.is_none()
            && engine.preempt.is_none()
            && engine.storage.accepted_through(control.through) == 0
            && engine.storage.preparation_idle()
            && engine.queue.pending() == 0;
    }
    Ok(ready)
}

pub(super) fn result(s: &mut State<'_>, ticket: u64) -> Option<Result<(), NTSTATUS>> {
    let Some(command) = s.engine.control.filter(|c| c.ticket == ticket) else {
        // Recovery owns the replacement state. A canceled waiter must not
        // poison its queue or cancel identities reserved after the reset.
        return Some(Err(THUFUR_BUSY));
    };
    let result = command.result?;
    s.engine.control = None;
    if result.is_err() {
        s.engine.storage.suspend();
        s.engine.queue.recover();
    }
    Some(result)
}

pub(super) fn poll(s: &mut State<'_>) -> bool {
    if !s.running() || s.engine.recovery.is_some() || s.engine.preempt.is_some() {
        return false;
    }
    let Some(control) = s.engine.control.as_mut().filter(|c| c.result.is_none()) else {
        return false;
    };
    if s.engine.storage.accepted_through(control.through) != 0 {
        return false;
    }
    let result = match control.operation {
        ControlOperation::Display => return false,
        ControlOperation::RemoveContext(context) => {
            // Context removal requires this node idle. Gate later intake
            // until its other contexts and CPU preparers have retired too.
            if s.engine.queue.pending() != 0 || !s.engine.storage.preparation_idle() {
                return false;
            }
            match s
                .engine
                .queue
                .context(context, None)
                .map_err(command_status)
            {
                Err(THUFUR_BUSY) => return false,
                result => result,
            }
        }
        ControlOperation::Root {
            context,
            space,
            root,
        } => match s.engine.queue.root(context, space, root.address) {
            Ok(()) => {
                if s.shared.objects.context(context).is_some() {
                    s.shared
                        .objects
                        .set_root(context, space, root)
                        .map_err(|_| THUFUR_INVALID)
                } else {
                    Ok(())
                }
            }
            Err(crate::scheduler::Error::Full) => return false,
            Err(_) => Err(THUFUR_UNSUCCESSFUL),
        },
    };
    if result.is_ok() {
        s.engine.storage.idle();
    }
    control.result = Some(result);
    true
}
