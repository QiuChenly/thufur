//! Quiescent adapter power preserves allocations, contexts and fence identity.
use super::*;

impl Owner {
    pub(in crate::bindings) fn power(&self, on: bool) -> Result<(), NTSTATUS> {
        let result = if on {
            self.power_on()
        } else {
            self.power_off()
        };
        if result.is_err() {
            self.fail_global_objects();
        }
        self.signal();
        result
    }

    fn power_on(&self) -> Result<(), NTSTATUS> {
        let service = self.service_exclusive()?;
        let off = self.with(Node::Render, |s| match s.shared.phase {
            AdapterPhase::PoweredOff => Ok(true),
            AdapterPhase::Running => Ok(false),
            _ => Err(THUFUR_BUSY),
        })?;
        if !off {
            return Ok(());
        }
        let baselines = self.with_nodes(|_, engines| {
            if engines
                .iter()
                .any(|s| s.queue.pending() != 0 || s.storage.accepted_pending() != 0)
            {
                return Err(THUFUR_BUSY);
            }
            Ok(core::array::from_fn(|i| engines[i].queue.retired()))
        })?;
        // SAFETY: PoweredOff gates DDIs/DPCs and synchronized IRQs remain
        // paused. This service token excludes all argument-register users.
        let cold = unsafe { self.adapter().reconnect(baselines)? };
        if cold {
            self.with_nodes(|shared, engines| {
                for engine in engines {
                    engine.queue.reconnect().map_err(|_| THUFUR_UNSUCCESSFUL)?;
                }
                shared.phase = AdapterPhase::Restarting;
                Ok::<_, NTSTATUS>(())
            })?;
            drop(service);
            self.restore_channels()?;
            self.bind_object_tables(true, true)?;
            // SAFETY: WDDM serializes the power callback; intake remains closed.
            unsafe {
                super::super::allocations::restore_permissions(self)?;
            }
            let memory = self.with(Node::Render, |s| {
                &s.shared.resources.as_ref().unwrap().display_state as *const Memory
            });
            // SAFETY: The retained resource owner pins the snapshot through D0.
            unsafe {
                self.runtime().display_port().restore(&*memory)?;
                self.runtime().display_state().restore()?;
            }
            record("PowerColdReconstructed", 1);
        } else {
            // SAFETY: The retained device and both idle channels remain owned.
            unsafe {
                self.adapter().reset_port().power(true)?;
            }
            drop(service);
        }
        self.with(Node::Render, |s| s.shared.phase = AdapterPhase::Running);
        self.runtime().interrupts.resume()
    }

    fn power_off(&self) -> Result<(), NTSTATUS> {
        if self.with(Node::Render, |s| s.shared.phase == AdapterPhase::PoweredOff) {
            return Ok(());
        }
        self.display_control(|port| {
            self.with(Node::Render, |s| {
                if let Some(resources) = &mut s.shared.resources {
                    // SAFETY: The display barrier drained both nodes and gates
                    // display updates until this snapshot is captured.
                    unsafe {
                        port.capture(&mut resources.display_state);
                    }
                }
                s.shared.phase = AdapterPhase::PowerSaving;
            });
            Ok(())
        })?;
        if self.with(Node::Render, |s| s.shared.resources.is_some()) {
            self.save_dx_states()?;
        }
        let _service = self.service_exclusive()?;
        self.runtime().interrupts.pause()?;
        // SAFETY: Only private readbacks were admitted after the barrier; all
        // their tickets completed before this PASSIVE hardware drain.
        unsafe {
            self.adapter().reset_port().power(false)?;
        }
        self.with(Node::Render, |s| s.shared.phase = AdapterPhase::PoweredOff);
        Ok(())
    }
}
