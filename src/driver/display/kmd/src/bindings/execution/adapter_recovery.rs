//! Adapter TDR excludes hardware access through reset and OS resource cleanup.
use super::*;

impl Owner {
    pub(in crate::bindings) fn adapter_reset(&self) -> Result<(), NTSTATUS> {
        let mut service = self.service_exclusive()?;
        let (port, last_os) = self.with_nodes(|shared, engines| {
            if matches!(
                shared.phase,
                AdapterPhase::Resetting | AdapterPhase::Restarting
            ) {
                return Err(THUFUR_BUSY);
            }
            shared.phase = AdapterPhase::Resetting;
            let mut last_os = [0; NODE_COUNT as usize];
            for (i, engine) in engines.into_iter().enumerate() {
                last_os[i] = engine.storage.last_submitted_os();
                engine.storage.suspend();
                engine.control = None;
                engine.recovery = None;
                engine.preempt = None;
                engine.status_progress = None;
            }
            Ok((self.adapter().reset_port(), last_os))
        })?;
        service.cancel();
        let paused = self.runtime().interrupts.pause();
        drop(service);
        self.signal();
        let result = (|| {
            // The synchronized mask also waits out any ISR that already
            // borrowed its IRQ-only mapping. Paused ISRs perform no MMIO.
            paused?;
            self.wait_nodes(Node::Render, |_, engines| {
                engines
                    .iter()
                    .all(|s| s.storage.preparation_idle())
                    .then_some(())
            })?;
            // SAFETY: Owner keeps the register mapping alive. WDDM excludes
            // normal DDI callers during adapter reset; the phase gate excludes
            // timer MMIO. This synchronous GPU drain runs at PASSIVE, outside
            // the state lock, through a copied view rather than a State borrow.
            unsafe { port.execute()? };
            self.with_nodes(|shared, engines| {
                for (engine, last_os) in engines.into_iter().zip(last_os) {
                    engine
                        .queue
                        .finish_adapter_reset(last_os)
                        .map_err(|_| THUFUR_UNSUCCESSFUL)?;
                    engine.storage.idle();
                    engine.observed.completed = last_os;
                    engine.observed.preempt = None;
                }
                shared.phase = AdapterPhase::Cleanup;
                Ok(())
            })
        })();
        if result.is_err() {
            self.with_nodes(|shared, engines| {
                shared.phase = AdapterPhase::Failed;
                for engine in engines {
                    engine.queue.recover();
                }
            });
        }
        self.signal();
        result
    }

    pub(in crate::bindings) fn adapter_restart(&self) -> Result<(), NTSTATUS> {
        self.with(Node::Render, |s| {
            if !s.host_state_lost() {
                return Err(THUFUR_INVALID);
            }
            s.shared.phase = AdapterPhase::Restarting;
            Ok(())
        })?;
        let result = (|| {
            self.restore_channels()?;
            self.define_object_tables(true)?;
            self.restore_dx_contexts(true)?;
            // SAFETY: WDDM Level Three excludes allocation and sharing DDIs;
            // the persistent registry owns every surviving handle and ID.
            unsafe { super::super::allocations::restore(self)? };
            self.with(Node::Render, |s| s.shared.phase = AdapterPhase::Running);
            self.runtime().interrupts.resume()?;
            Ok(())
        })();
        if result.is_err() {
            self.with_nodes(|shared, engines| {
                shared.phase = AdapterPhase::Failed;
                for engine in engines {
                    engine.storage.suspend();
                    engine.queue.recover();
                }
            });
        }
        self.signal();
        result
    }

    pub(super) fn restore_channels(&self) -> Result<(), NTSTATUS> {
        let mut next = 0;
        while let Some((id, context)) =
            self.with(Node::Render, |s| s.shared.objects.next_context(next))
        {
            // Each lock acquisition restores one context on its own node.
            // The completed adapter reset already proved both nodes idle.
            self.with(context.node, |s| -> Result<(), NTSTATUS> {
                let process = s.shared.objects.process_tag(context.space).unwrap();
                s.engine
                    .queue
                    .context(id, Some((context.space, process)))
                    .map_err(command_status)?;
                if let Some(root) = context.root {
                    s.engine
                        .queue
                        .root(id, context.space, root.address)
                        .map_err(|_| THUFUR_UNSUCCESSFUL)?;
                }
                Ok(())
            })?;
            next = id + 1;
        }
        Ok(())
    }
}
