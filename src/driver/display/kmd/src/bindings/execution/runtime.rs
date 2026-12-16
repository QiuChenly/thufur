//! Pinned runtime construction, with large templates kept off the kernel stack.
use super::*;

struct PreparedNode {
    payload: Memory,
    scratch: Memory,
    packets: [Option<PacketOwner>; SLOTS],
}

impl PreparedNode {
    fn new(adapter: &Adapter) -> Result<Self, NTSTATUS> {
        let scratch = adapter.memory(
            MAX_DMA_BYTES as usize + crate::mmu::TABLE_BYTES as usize * 2 + PAGE_BYTES as usize,
        )?;
        let mut payload = adapter.memory(4096 + PAGE_BYTES as usize)?;
        let mut bytes = [0; 160];
        let fill = Paging {
            command: PAGING_FILL,
            id: 0x1234abcd,
            bytes: PAGE_BYTES,
            ..Paging::default()
        };
        let n = fill.encode(&[], &mut bytes).ok_or(THUFUR_UNSUCCESSFUL)?;
        payload.write(0, &bytes[..n]);
        let pages = core::array::from_fn::<_, 16, _>(|i| payload.physical + 4096 + i as u64 * 4096);
        let transfer = Paging {
            command: PAGING_TRANSFER,
            flags: 1,
            bytes: PAGE_BYTES,
            ..Paging::default()
        };
        let n = transfer
            .encode(&pages, &mut bytes)
            .ok_or(THUFUR_UNSUCCESSFUL)?;
        payload.write(256, &bytes[..n]);
        payload.write(512, &u32::MAX.to_le_bytes());
        let mut packets = [const { None }; SLOTS];
        for packet in &mut packets {
            let memory = adapter.memory(MAX_DMA_BYTES as usize * 2)?;
            let p = super::super::allocate(Packet {
                memory: UnsafeCell::new(memory),
                metadata: UnsafeCell::new(Metadata::default()),
                paging_bytes: UnsafeCell::new(0),
                aperture_bytes: UnsafeCell::new(0),
            })?;
            *packet = Some(PacketOwner(NonNull::new(p).unwrap()));
        }
        Ok(Self {
            payload,
            scratch,
            packets,
        })
    }
}

impl Owner {
    pub(in crate::bindings) fn new(adapter: Adapter) -> Result<Self, NTSTATUS> {
        let (irq_port, irq_callbacks) = adapter.interrupts();
        let display = adapter.display_port()?;
        let display_callbacks = adapter.display_callbacks();
        let framebuffer = adapter.framebuffer_port();
        let segment = adapter.segment_access().map()?;
        let aperture = super::super::paging::aperture::Table::new(display.sources())?;
        let nodes = [PreparedNode::new(&adapter)?, PreparedNode::new(&adapter)?];
        let cursor = Memory::new(
            CURSOR_HEADER_BYTES + (CURSOR_DIMENSION * CURSOR_DIMENSION * 4) as usize,
            PHYSICAL_ADDRESS { QuadPart: i64::MAX },
        )?;
        // These templates own no resources. Copy their valid representations
        // directly into pool memory; constructing the tables on the kernel
        // stack would exceed its budget before the first submission.
        static EMPTY_OBJECTS: Objects = Objects::new();
        static EMPTY_STORAGE: [Storage; NODE_COUNT as usize] =
            [Storage::new(Node::Render), Storage::new(Node::Copy)];
        // SAFETY: PASSIVE_LEVEL creates a stable nonpaged callback context.
        // Raw field pointers do not form references to uninitialized storage.
        // Every field is initialized before a reference or callback can use it;
        // the WDK objects remain plain storage until their initialization calls.
        unsafe {
            let base = NonNull::new(
                ExAllocatePool2(THUFUR_NONPAGED, size_of::<Runtime>() as u64, TAG)
                    .cast::<Runtime>(),
            )
            .ok_or(THUFUR_NO_MEMORY)?;
            let mut frequency = zeroed();
            KeQueryPerformanceCounter(&mut frequency);
            let raw = base.as_ptr();
            let shared = UnsafeCell::raw_get(ptr::addr_of!((*raw).state));
            ptr::copy_nonoverlapping(&EMPTY_OBJECTS, ptr::addr_of_mut!((*shared).objects), 1);
            ptr::addr_of_mut!((*shared).next_node).write(Node::Render);
            ptr::addr_of_mut!((*shared).phase).write(AdapterPhase::Running);
            ptr::addr_of_mut!((*shared).resources).write(None);
            ptr::addr_of_mut!((*shared).allocations).write(ptr::null_mut());
            let outputs = ptr::addr_of_mut!((*raw).nodes).cast::<ExecutionNode>();
            for (node, prepared) in Node::ALL.into_iter().zip(nodes) {
                let output = outputs.add(node.ordinal() as usize);
                let state = UnsafeCell::raw_get(ptr::addr_of!((*output).state));
                // Runtime pins the mapping owner until both queue ports drop.
                ptr::addr_of_mut!((*state).queue).write(Queue::new(adapter.channel(node)));
                ptr::copy_nonoverlapping(
                    &EMPTY_STORAGE[node.ordinal() as usize],
                    ptr::addr_of_mut!((*state).storage),
                    1,
                );
                ptr::addr_of_mut!((*state).control).write(None);
                ptr::addr_of_mut!((*state).recovery).write(None);
                ptr::addr_of_mut!((*state).preempt).write(None);
                ptr::addr_of_mut!((*state).control_ticket).write(0);
                ptr::addr_of_mut!((*state).status_progress).write(None);
                ptr::addr_of_mut!((*state).observed).write(Observed::default());
                ptr::addr_of_mut!((*state).housekeeping).write(None);
                ptr::addr_of_mut!((*output).payload).write(UnsafeCell::new(prepared.payload));
                ptr::addr_of_mut!((*output).packets).write(prepared.packets);
                ptr::addr_of_mut!((*output).scratch).write(UnsafeCell::new(prepared.scratch));
                ptr::addr_of_mut!((*output).event).write(UnsafeCell::new(zeroed()));
                ptr::addr_of_mut!((*output).transaction).write(UnsafeCell::new(zeroed()));
                KeInitializeEvent((*output).event.get(), THUFUR_EVENT, 0);
                KeInitializeMutex((*output).transaction.get(), 0);
            }
            ptr::addr_of_mut!((*raw).adapter).write(adapter);
            ptr::addr_of_mut!((*raw).segment).write(segment);
            ptr::addr_of_mut!((*raw).aperture).write(aperture);
            ptr::addr_of_mut!((*raw).lock).write(UnsafeCell::new(0));
            ptr::addr_of_mut!((*raw).timer).write(UnsafeCell::new(zeroed()));
            ptr::addr_of_mut!((*raw).dpc).write(UnsafeCell::new(zeroed()));
            ptr::addr_of_mut!((*raw).ticks).write(AtomicU32::new(0));
            ptr::addr_of_mut!((*raw).interrupts).write(super::super::interrupts::State::new(
                irq_port,
                irq_callbacks,
            ));
            ptr::addr_of_mut!((*raw).display).write(super::super::display::State::new(
                display,
                display_callbacks,
                cursor,
            ));
            ptr::addr_of_mut!((*raw).system_display).write(
                super::super::display::SystemDisplay::new(display, framebuffer),
            );
            ptr::addr_of_mut!((*raw).irq_preempt).write(AtomicU32::new(0));
            ptr::addr_of_mut!((*raw).servicing).write(AtomicBool::new(false));
            ptr::addr_of_mut!((*raw).wake_pending).write(AtomicBool::new(false));
            ptr::addr_of_mut!((*raw).notices)
                .write(UnsafeCell::new(super::super::notifications::Batch::EMPTY));
            ptr::addr_of_mut!((*raw).budget).write((frequency.QuadPart / 10000).max(1));
            let runtime = base.as_ref();
            KeInitializeTimerEx(runtime.timer.get(), THUFUR_TIMER);
            KeInitializeDpc(runtime.dpc.get(), Some(timer), base.as_ptr().cast());
            KeSetTimerEx(
                runtime.timer.get(),
                LARGE_INTEGER { QuadPart: -10000 },
                1,
                runtime.dpc.get(),
            );
            Ok(Self(base))
        }
    }
}
