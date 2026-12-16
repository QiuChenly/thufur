//! Serial-owned housekeeping and global object tables. No OS fence is invented
//! for these packets; their private slot cannot consume Windows queue capacity.
use super::object_table::ObjectTable;
use super::*;
use crate::{
    allocation::Ids,
    objects::Device,
    protocol::svga::{Command, MOB_IDS, OTABLE_MAX_BYTES, SURFACE_IDS, Table},
};

pub(super) struct Resources {
    // Queue/adapter teardown runs first, releasing device references to RAM.
    table: ObjectTable,
    bits: Memory,
    ids: Ids,
    surface_table: ObjectTable,
    surface_bits: Memory,
    surfaces: Ids,
    dx_table: Memory,
    pub(super) dx_state: super::context_state::Contexts,
    pub(super) display_state: Memory,
    _device: Device,
    contexts: [u32; NODE_COUNT as usize],
}

impl Resources {
    pub(super) fn context(&self, node: Node) -> u32 {
        self.contexts[node.ordinal() as usize]
    }
}

impl Owner {
    pub(in crate::bindings) fn kernel_process_tag(&self) -> u32 {
        self.with(Node::Render, |s| {
            let id = s.shared.resources.as_ref().unwrap().context(Node::Render);
            s.shared
                .objects
                .process_tag(s.shared.objects.context(id).unwrap().space)
                .unwrap()
        })
    }
    pub(in crate::bindings) fn initialize_resources(&self) -> Result<(), NTSTATUS> {
        let table = ObjectTable::new(self)?;
        let bits = self.memory(MOB_IDS / 8)?;
        let surface_table = ObjectTable::new(self)?;
        let surface_bits = self.memory(SURFACE_IDS / 8)?;
        let dx_table = self.memory(4096)?;
        let dx_state = super::context_state::Contexts::new(self)?;
        let display_state = self.memory(4096)?;
        self.with_nodes(|shared, engines| -> Result<(), NTSTATUS> {
            if shared.resources.is_some() {
                return Err(THUFUR_INVALID);
            }
            let process = shared
                .objects
                .create_process()
                .map_err(|_| THUFUR_NO_MEMORY)?;
            let mut device = shared
                .objects
                .create_device(process)
                .map_err(|_| THUFUR_NO_MEMORY)?;
            let mut contexts = [0; NODE_COUNT as usize];
            for (node, engine) in Node::ALL.into_iter().zip(engines) {
                let context = shared
                    .objects
                    .create_context(&mut device, node)
                    .map_err(|_| THUFUR_NO_MEMORY)?;
                let tag = shared.objects.process_tag(process).unwrap();
                engine
                    .queue
                    .context(context, Some((process, tag)))
                    .map_err(command_status)?;
                contexts[node.ordinal() as usize] = context;
            }
            shared.resources = Some(Resources {
                table,
                bits,
                ids: Ids::default(),
                surface_table,
                surface_bits,
                surfaces: Ids::default(),
                dx_table,
                dx_state,
                display_state,
                _device: device,
                contexts,
            });
            Ok(())
        })?;
        self.define_object_tables(false)?;
        self.restore_dx_contexts(false)?;
        record("MobTableInitialized", 1);
        Ok(())
    }

    pub(in crate::bindings) fn mob_id(&self) -> Result<u32, NTSTATUS> {
        self.with(Node::Render, |s| {
            let r = s.shared.resources.as_mut().ok_or(THUFUR_UNSUCCESSFUL)?;
            r.ids.take(r.bits.bytes_mut()).map_err(|_| THUFUR_NO_MEMORY)
        })
    }

    pub(in crate::bindings) fn release_mob_id(&self, id: u32) {
        self.with(Node::Render, |s| {
            let r = s.shared.resources.as_mut().expect("live MOB owner");
            r.ids.release(r.bits.bytes_mut(), id).expect("owned MOB ID");
        });
    }

    pub(in crate::bindings) fn surface_id(&self) -> Result<u32, NTSTATUS> {
        self.with(Node::Render, |s| {
            let r = s.shared.resources.as_mut().ok_or(THUFUR_UNSUCCESSFUL)?;
            r.surfaces
                .take(r.surface_bits.bytes_mut())
                .map_err(|_| THUFUR_NO_MEMORY)
        })
    }

    pub(in crate::bindings) fn release_surface_id(&self, id: u32) {
        self.with(Node::Render, |s| {
            let r = s.shared.resources.as_mut().expect("live surface owner");
            r.surfaces
                .release(r.surface_bits.bytes_mut(), id)
                .expect("owned surface ID");
        });
    }

    pub(in crate::bindings) fn internal(
        &self,
        flags: u32,
        encode: impl FnOnce(&mut [u8]) -> Result<usize, NTSTATUS>,
    ) -> Result<Ticket, NTSTATUS> {
        self.internal_mode(flags, false, encode)
    }

    pub(in crate::bindings) fn internal_mode(
        &self,
        flags: u32,
        restarting: bool,
        encode: impl FnOnce(&mut [u8]) -> Result<usize, NTSTATUS>,
    ) -> Result<Ticket, NTSTATUS> {
        let node = if flags & FLAG_PAGING != 0 {
            Node::Copy
        } else {
            Node::Render
        };
        let lease = self.prepare_internal(node, restarting)?;
        let preparation = lease.preparation.as_ref().unwrap();
        // SAFETY: The private preparation uniquely owns this slot's bytes.
        let packet = unsafe {
            self.runtime().nodes[node.ordinal() as usize].packets[preparation.slot()]
                .as_ref()
                .unwrap()
                .0
                .as_ref()
        };
        // SAFETY: The slot is unpublished; DPC retirement never mutates bytes.
        let (address, bytes) = unsafe {
            let memory = &mut *packet.memory.get();
            let bytes = encode(&mut memory.bytes_mut()[..MAX_DMA_BYTES as usize])?;
            if bytes == 0 || bytes > MAX_DMA_BYTES as usize {
                return Err(THUFUR_INVALID);
            }
            *packet.metadata.get() = Metadata::default();
            *packet.paging_bytes.get() = 0;
            *packet.aperture_bytes.get() = 0;
            (memory.physical, bytes as u32)
        };
        let context = self.with(node, |s| {
            s.shared
                .resources
                .as_ref()
                .map(|r| r.context(node))
                .ok_or(THUFUR_UNSUCCESSFUL)
        })?;
        self.enqueue(
            preparation,
            Descriptor {
                context,
                address,
                bytes,
                flags: flags | FLAG_KERNEL,
                ..Descriptor::default()
            },
            0,
            true,
        )
    }

    pub(in crate::bindings) fn internal_wait(&self, ticket: Ticket) -> Result<(), NTSTATUS> {
        self.wait_housekeeping(ticket)
    }

    pub(super) fn define_object_tables(&self, restarting: bool) -> Result<(), NTSTATUS> {
        self.bind_object_tables(restarting, false)
    }

    pub(super) fn bind_object_tables(&self, restarting: bool, saved: bool) -> Result<(), NTSTATUS> {
        let (physical, surface_physical, dx_physical) = self.with(Node::Render, |s| {
            s.shared
                .resources
                .as_ref()
                .map(|r| {
                    (
                        r.table.physical(),
                        r.surface_table.physical(),
                        r.dx_table.physical,
                    )
                })
                .ok_or(THUFUR_UNSUCCESSFUL)
        })?;
        let ticket = self.internal_mode(0, restarting, |out| {
            let mut used = 0;
            for (kind, address, bytes, paged) in [
                (Table::Mob, physical, OTABLE_MAX_BYTES as u32, true),
                (
                    Table::Surface,
                    surface_physical,
                    OTABLE_MAX_BYTES as u32,
                    true,
                ),
                (Table::DxContext, dx_physical, 4096, false),
            ] {
                used += Command::ObjectTable {
                    kind,
                    physical: address,
                    bytes,
                    paged,
                    valid: if saved { bytes } else { 0 },
                }
                .encode(&mut out[used..])
                .ok_or(THUFUR_INVALID)?;
            }
            Ok(used)
        })?;
        self.internal_wait(ticket)
    }

    pub(super) fn restore_dx_contexts(&self, restarting: bool) -> Result<(), NTSTATUS> {
        let mut next = 0;
        while let Some((id, context)) =
            self.with(Node::Render, |s| s.shared.objects.next_context(next))
        {
            next = id + 1;
            if context.node != Node::Render {
                continue;
            }
            self.define_dx_state(id, restarting)?;
            if self.with(Node::Render, |s| s.shared.objects.traditional(id)) {
                self.traditional_context(id, true, restarting)?;
            }
        }
        Ok(())
    }

    pub(in crate::bindings) fn fail_global_objects(&self) {
        let failed = self.with_nodes(|shared, engines| {
            if matches!(
                shared.phase,
                AdapterPhase::Running | AdapterPhase::Restarting | AdapterPhase::PowerSaving
            ) {
                shared.phase = AdapterPhase::Failed;
                for engine in engines {
                    engine.storage.suspend();
                    engine.queue.recover();
                }
                true
            } else {
                false
            }
        });
        if failed {
            record("GlobalObjectsFailed", 1);
            #[cfg(feature = "diagnostics")]
            crate::diagnostics::freeze();
        }
        self.signal();
    }
}
