//! PASSIVE preparation borrows initialized mappings and bounded scratch. The
//! storage lease pins prior PTE metadata and rejects stale publication epochs.
use super::*;
use crate::{
    mmu::{Error, TABLE_BYTES},
    paging::execute::{Environment, Images, Tables, compile},
};
use core::cell::Cell;

#[derive(Clone, Copy)]
enum Kind {
    Paging,
    Native,
    Present,
}

impl Owner {
    fn compile_dma(
        &self,
        preparation: &Preparation,
        root: Option<Root>,
        address: u64,
        length: usize,
        kind: Kind,
    ) -> Result<usize, NTSTATUS> {
        let node = preparation.node();
        let runtime = self.runtime();
        let mut batches = [Batch::EMPTY; SLOTS];
        let mut count = 0;
        for &slot in preparation.pending() {
            // SAFETY: The preparation pins these immutable prior snapshots,
            // even if retirement clears their serial while compilation runs.
            let packet = unsafe {
                runtime.nodes[node.ordinal() as usize].packets[slot]
                    .as_ref()
                    .unwrap()
                    .0
                    .as_ref()
            };
            // SAFETY: A queued/pinned slot is never modified by another lease
            // or DPC. Nonpaging internal packets have no PTE metadata snapshot.
            unsafe {
                let bytes = *packet.paging_bytes.get();
                if bytes != 0 {
                    batches[count] = Batch::new(
                        &(*packet.memory.get()).bytes()[..bytes],
                        &*packet.metadata.get(),
                        &(*packet.memory.get()).bytes()[MAX_DMA_BYTES as usize
                            ..MAX_DMA_BYTES as usize + *packet.aperture_bytes.get()],
                        runtime.segment.bytes,
                    )
                    .map_err(|_| THUFUR_INVALID)?;
                    count += 1;
                }
            }
        }
        if length > MAX_DMA_BYTES as usize || (length == 0 && matches!(kind, Kind::Paging)) {
            return Err(THUFUR_INVALID);
        }
        // SAFETY: Each node admits one preparer. It exclusively borrows its own
        // scratch and unpublished packet, separate from immutable pins.
        let (scratch, output, metadata, packet_bytes, aperture_bytes) = unsafe {
            let packet = runtime.nodes[node.ordinal() as usize].packets[preparation.slot()]
                .as_ref()
                .unwrap()
                .0
                .as_ref();
            (
                &mut *runtime.nodes[node.ordinal() as usize].scratch.get(),
                &mut *packet.memory.get(),
                &mut *packet.metadata.get(),
                &mut *packet.paging_bytes.get(),
                &mut *packet.aperture_bytes.get(),
            )
        };
        *packet_bytes = 0;
        *aperture_bytes = 0;
        *metadata = Metadata::default();
        if length == 0 {
            return Ok(0);
        }
        let root = root.ok_or(THUFUR_INVALID)?;
        let (input, scratch) = scratch.bytes_mut().split_at_mut(MAX_DMA_BYTES as usize);
        let (table_scratch, literal) = scratch.split_at_mut(TABLE_BYTES as usize * 2);
        let input = &mut input[..length];
        let read_status = Cell::new(THUFUR_SUCCESS);
        let read = |at, data: &mut [u8]| {
            runtime.segment.read(at, data).map_err(|e| {
                read_status.set(e);
                Error::Invalid
            })
        };
        let status = |error| {
            if read_status.get() == THUFUR_SUCCESS {
                if error == Error::Buffer {
                    THUFUR_NO_MEMORY
                } else {
                    THUFUR_INVALID
                }
            } else {
                read_status.get()
            }
        };
        let mut tables = Tables::new(
            read,
            &batches[..count],
            table_scratch,
            runtime.segment.bytes,
        )
        .map_err(status)?
        .with_aperture(runtime.aperture.get());
        tables
            .copy_dma(root, address, input, |at, data| {
                super::super::adapter::read_system(at, data).map_err(|e| {
                    read_status.set(e);
                    Error::Invalid
                })
            })
            .map_err(status)?;
        if matches!(kind, Kind::Native) {
            if !crate::protocol::svga::framing_valid(input) {
                return Err(THUFUR_INVALID);
            }
            output.write(0, input);
            return Ok(length);
        }
        if matches!(kind, Kind::Present) {
            return crate::present::compile(
                input,
                runtime.segment.bytes,
                output.bytes_mut(),
                &mut Images {
                    tables: &mut tables,
                    root,
                },
            )
            .map_err(status);
        }
        let (output, aperture) = output.bytes_mut().split_at_mut(MAX_DMA_BYTES as usize);
        let compiled = compile(
            input,
            Environment {
                root,
                segment: runtime.segment.bytes,
            },
            tables,
            output,
            metadata,
            literal,
            aperture,
        )
        .map_err(status)?;
        *packet_bytes = compiled.bytes;
        *aperture_bytes = compiled.aperture_bytes;
        Ok(compiled.bytes)
    }

    pub(in crate::bindings) fn submit_virtual(
        &self,
        node: Node,
        identity: Option<super::super::objects::SubmissionIdentity>,
        os: u32,
        request: Result<super::super::scheduling::Request, NTSTATUS>,
    ) -> NTSTATUS {
        let reserved = self.with(node, |s| {
            s.engine.storage.observe_submission(os);
            if !s.running()
                || s.engine.preempt.is_some()
                || s.engine.recovery.is_some()
                || s.engine.queue.is_recovering()
            {
                return Ok(None);
            }
            let (context, process) = identity.map_or(
                (s.shared.resources.as_ref().unwrap().context(node), 0),
                |i| (i.context, i.process),
            );
            s.engine
                .storage
                .reserve(os, context, process)
                .map(|receipt| Some((receipt, context, process)))
        });
        let (receipt, context, process) = match reserved {
            Ok(Some(reserved)) => reserved,
            Ok(None) => return THUFUR_SUCCESS, // Existing preemption/reset owns cancellation.
            Err(_) => return self.submission_recovery(node, None),
        };
        let _reservation = Reservation {
            owner: self,
            receipt,
        };
        let result = (|| {
            let request = request?;
            loop {
                let lease = self.prepare_reserved(receipt)?;
                let preparation = lease.preparation.as_ref().unwrap();
                // Later intake waits behind the root cutoff before acquiring
                // its lease. Earlier intake keeps a pending root from changing.
                let root = self.with(node, |s| {
                    s.shared.objects.context(context).and_then(|c| c.root)
                });
                let kind = if request.flags & FLAG_PAGING != 0 && request.bytes != 0 {
                    Kind::Paging
                } else if request.flags & (FLAG_KERNEL | FLAG_PRESENT) == FLAG_KERNEL | FLAG_PRESENT
                {
                    Kind::Present
                } else {
                    Kind::Native
                };
                let bytes =
                    self.compile_dma(preparation, root, request.address, request.bytes, kind)?;
                // SAFETY: The CPU lease exclusively owns this initialized
                // packet; its immutable physical allocation outlives retirement.
                let address = unsafe {
                    let packet = self.runtime().nodes[node.ordinal() as usize].packets
                        [preparation.slot()]
                    .as_ref()
                    .unwrap()
                    .0
                    .as_ref();
                    (*packet.memory.get()).physical
                };
                let result = self.enqueue(
                    preparation,
                    Descriptor {
                        address,
                        bytes: bytes as u32,
                        flags: request.flags,
                        ..Descriptor::default()
                    },
                    process,
                    false,
                );
                drop(lease);
                match result {
                    Ok(_) => return Ok(()),
                    Err(THUFUR_BUSY)
                        if self.with(node, |s| s.engine.storage.check(receipt).is_ok()) =>
                    {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        })();
        if let Err(error) = result {
            record("PreparationStatus", error as u32);
        }
        match result {
            Ok(()) => THUFUR_SUCCESS,
            Err(_)
                if self.with(node, |s| {
                    s.engine.storage.check(receipt) == Err(IntakeError::Canceled)
                }) =>
            {
                THUFUR_SUCCESS
            }
            Err(THUFUR_INVALID) => {
                match self.with(node, |s| s.engine.storage.reject(receipt)) {
                    Ok(()) => {}
                    Err(IntakeError::Canceled | IntakeError::Suspended) => return THUFUR_SUCCESS,
                    Err(_) => return self.submission_recovery(node, Some(receipt)),
                }
                match self.finish_rejection(receipt) {
                    Ok(super::rejection::Outcome::Rejected) => THUFUR_INVALID,
                    Ok(super::rejection::Outcome::Canceled) => THUFUR_SUCCESS,
                    Err(_) => self.submission_recovery(node, Some(receipt)),
                }
            }
            Err(_) => self.submission_recovery(node, Some(receipt)),
        }
    }

    /// Infrastructure failures request supported engine recovery; they must
    /// not escape Submit/Preempt as resource, busy or timeout return statuses.
    pub(in crate::bindings) fn submission_recovery(
        &self,
        node: Node,
        receipt: Option<Receipt>,
    ) -> NTSTATUS {
        let rejected = self.with(node, |s| {
            let rejected = receipt.is_some_and(|r| {
                s.engine.storage.rejection(r) == Ok(crate::submission::Rejection::Retired)
            });
            if rejected {
                s.engine.storage.acknowledge_rejected(receipt.unwrap());
            }
            if !rejected
                && receipt.is_some_and(|r| s.engine.storage.check(r) == Err(IntakeError::Canceled))
            {
                return false;
            }
            s.engine.storage.suspend();
            s.engine.queue.recover();
            rejected
        });
        self.signal();
        if rejected {
            THUFUR_INVALID
        } else {
            THUFUR_SUCCESS
        }
    }
}
