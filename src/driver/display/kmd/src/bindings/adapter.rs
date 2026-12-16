//! PASSIVE_LEVEL ownership of translated BAR mappings and completion channels.
use super::{raw::*, record};
use crate::{
    protocol::{completed_fence, node::Node, registers::*},
    queue::Channel,
    scheduler,
};
use core::{
    ffi::c_void,
    mem::{offset_of, size_of, zeroed},
    ptr::{self, NonNull},
    sync::atomic::{AtomicU64, Ordering, fence},
};

const RING_BYTES: usize = scheduler::CAPACITY * DESCRIPTOR_BYTES;
const RECORD_OFFSET: usize = RING_BYTES;
const FENCE_OFFSET: usize = RECORD_OFFSET + MAX_RING_ENTRIES as usize * RECORD_BYTES;
const CHANNEL_BYTES: usize = FENCE_OFFSET + 4096;
const SEGMENT_CHUNK: u64 = 1 << 30;

mod channel;
pub(super) use channel::{ChannelPort, command_status};
mod display;
pub(super) use display::DisplayPort;
mod framebuffer;
pub(super) use framebuffer::{Framebuffer, FramebufferPort, LegacyRegisters};
mod memory;
pub(super) use memory::MemoryPort;

struct Mapping {
    base: NonNull<u8>,
    device: HANDLE,
    unmap: unsafe extern "C" fn(HANDLE, *mut c_void) -> NTSTATUS,
}

#[derive(Clone, Copy)]
struct RegisterView(NonNull<u8>);

/// A sealed reset capability copied while the execution state is locked.
#[derive(Clone, Copy)]
pub(super) struct ResetPort(RegisterView);

/// Copied IRQ-only access, independent of the queue's mutable state.
#[derive(Clone, Copy)]
pub(super) struct InterruptPort(RegisterView);

impl InterruptPort {
    /// # Safety
    /// The owning adapter mapping must remain alive and outside adapter reset.
    pub unsafe fn status(self, node: Node) -> u32 {
        self.0.read(node.register(REG_IRQ_STATUS)) as u32
    }

    /// # Safety
    /// The mapping is live; ISR synchronization excludes other mask writers.
    pub unsafe fn set_mask(self, node: Node, mask: u32) {
        self.0.write(node.register(REG_IRQ_MASK), u64::from(mask));
    }

    /// # Safety
    /// The owning mapping is live; only the ISR acknowledges display status.
    pub unsafe fn acknowledge_vsync(self) {
        self.0.write(REG_IRQ_STATUS, u64::from(IRQ_VSYNC));
    }

    /// # Safety
    /// The mapping is pinned and only the ISR acknowledges display status.
    pub unsafe fn acknowledge_hotplug(self) {
        self.0.write(REG_IRQ_STATUS, u64::from(IRQ_HOTPLUG));
    }
}

#[derive(Clone, Copy)]
pub(super) struct InterruptCallbacks {
    pub device: HANDLE,
    pub synchronize: unsafe extern "C" fn(
        HANDLE,
        PKSYNCHRONIZE_ROUTINE,
        *mut c_void,
        ULONG,
        *mut BOOLEAN,
    ) -> NTSTATUS,
    pub queue_dpc: unsafe extern "C" fn(HANDLE) -> BOOLEAN,
    pub notify_interrupt: unsafe extern "C" fn(HANDLE, *mut DXGKARGCB_NOTIFY_INTERRUPT_DATA),
    pub notify_dpc: unsafe extern "C" fn(HANDLE),
}

impl ResetPort {
    /// # Safety
    /// A PASSIVE control/service lease excludes other argument/command users.
    pub unsafe fn power(self, on: bool) -> Result<(), NTSTATUS> {
        self.0.write(REG_ARG0, if on { 0 } else { 3 });
        self.0.write(REG_COMMAND, CMD_POWER);
        match self.0.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            RESULT_BUSY => Err(THUFUR_BUSY),
            _ => Err(THUFUR_UNSUCCESSFUL),
        }
    }
    /// # Safety
    /// The adapter and its mappings/channels must remain alive. Call only at
    /// PASSIVE_LEVEL, outside the state lock, with every other MMIO user gated.
    pub unsafe fn execute(self) -> Result<(), NTSTATUS> {
        self.0.write(REG_COMMAND, CMD_ADAPTER_RESET);
        match self.0.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            RESULT_BUSY => Err(THUFUR_BUSY),
            _ => Err(THUFUR_INVALID),
        }
    }
}

#[derive(Clone, Copy)]
struct Interface {
    device: HANDLE,
    map: DXGKCB_MAP_MEMORY,
    unmap: DXGKCB_UNMAP_MEMORY,
}

#[derive(Clone, Copy)]
pub(super) struct Segment {
    interface: Interface,
    base: PHYSICAL_ADDRESS,
    pub bytes: u64,
}

pub(super) struct SegmentMapping {
    mappings: NonNull<Mapping>,
    mapped: usize,
    pub bytes: u64,
}

impl SegmentMapping {
    pub fn read(&self, offset: u64, output: &mut [u8]) -> Result<(), NTSTATUS> {
        if offset
            .checked_add(output.len() as u64)
            .is_none_or(|end| end > self.bytes)
        {
            return Err(THUFUR_INVALID);
        }
        let mut address = offset;
        let mut output = output;
        while !output.is_empty() {
            let index = (address / SEGMENT_CHUNK) as usize;
            let within = (address % SEGMENT_CHUNK) as usize;
            let bytes = output.len().min(SEGMENT_CHUNK as usize - within);
            // SAFETY: The complete range was checked before copying. Every
            // selected mapping is initialized and owns this bounded span.
            // Callers acquire the required paging/completion dependency.
            unsafe {
                let mapping = &*self.mappings.as_ptr().add(index);
                ptr::copy_nonoverlapping(
                    mapping.base.as_ptr().add(within),
                    output.as_mut_ptr(),
                    bytes,
                );
            }
            address += bytes as u64;
            output = &mut output[bytes..];
        }
        Ok(())
    }
}

impl Drop for SegmentMapping {
    fn drop(&mut self) {
        // SAFETY: PASSIVE teardown has excluded all readers. The initialized
        // prefix owns its mappings, including when initialization failed.
        unsafe {
            for i in 0..self.mapped {
                ptr::drop_in_place(self.mappings.as_ptr().add(i));
            }
            ExFreePoolWithTag(self.mappings.as_ptr().cast(), super::TAG);
        }
    }
}

impl Segment {
    pub fn map(&self) -> Result<SegmentMapping, NTSTATUS> {
        // SAFETY: This segment retains the translated BAR's physical value.
        let base = unsafe { self.base.QuadPart };
        let bytes = i64::try_from(self.bytes).map_err(|_| THUFUR_INVALID)?;
        if bytes == 0
            || self.bytes & (PAGE_BYTES - 1) != 0
            || base < 0
            || base.checked_add(bytes).is_none()
        {
            return Err(THUFUR_INVALID);
        }
        let count =
            usize::try_from(self.bytes.div_ceil(SEGMENT_CHUNK)).map_err(|_| THUFUR_NO_MEMORY)?;
        let storage = count
            .checked_mul(size_of::<Mapping>())
            .ok_or(THUFUR_NO_MEMORY)?;
        // SAFETY: PASSIVE allocation of nonpaged mapping metadata. Only the
        // prefix constructed below is read or dropped; no large stack array.
        let p = unsafe { ExAllocatePool2(THUFUR_NONPAGED, storage as u64, super::TAG) };
        let mut mapped = SegmentMapping {
            mappings: NonNull::new(p.cast()).ok_or(THUFUR_NO_MEMORY)?,
            mapped: 0,
            bytes: self.bytes,
        };
        for index in 0..count {
            let offset = index as u64 * SEGMENT_CHUNK;
            let length = (self.bytes - offset).min(SEGMENT_CHUNK) as u32;
            let mapping = Mapping::new(
                &self.interface,
                PHYSICAL_ADDRESS {
                    QuadPart: base + offset as i64,
                },
                length,
                _MEMORY_CACHING_TYPE_MmCached,
            )?;
            // SAFETY: This unused slot belongs to the allocated array; the
            // initialized count advances only after ownership is transferred.
            unsafe {
                mapped.mappings.as_ptr().add(index).write(mapping);
            }
            mapped.mapped += 1;
        }
        Ok(mapped)
    }
}

/// Copy OS-owned RAM at PASSIVE_LEVEL into nonpaged staging storage.
/// A partial or failed copy must never be submitted to the device.
pub(super) fn read_system(address: u64, output: &mut [u8]) -> Result<(), NTSTATUS> {
    if address
        .checked_add(output.len() as u64)
        .is_none_or(|end| end > i64::MAX as u64)
    {
        return Err(THUFUR_INVALID);
    }
    if output.is_empty() {
        return Ok(());
    }
    // SAFETY: This WDK source is a plain integer/pointer union. Only its
    // physical-address view is selected by THUFUR_COPY_PHYSICAL below.
    let mut source: MM_COPY_ADDRESS = unsafe { zeroed() };
    source.__bindgen_anon_1.PhysicalAddress = PHYSICAL_ADDRESS {
        QuadPart: address as i64,
    };
    let mut copied = 0;
    // SAFETY: PASSIVE callers provide a live nonpaged destination. The kernel
    // validates physical RAM and reports inaccessible or partial input.
    let status = unsafe {
        MmCopyMemory(
            output.as_mut_ptr().cast(),
            source,
            output.len() as u64,
            THUFUR_COPY_PHYSICAL,
            &mut copied,
        )
    };
    if status != THUFUR_SUCCESS {
        Err(status)
    } else if copied != output.len() as u64 {
        Err(THUFUR_UNSUCCESSFUL)
    } else {
        Ok(())
    }
}

impl Mapping {
    fn new(
        interface: &Interface,
        address: PHYSICAL_ADDRESS,
        bytes: u32,
        cache: MEMORY_CACHING_TYPE,
    ) -> Result<Self, NTSTATUS> {
        let map = interface.map.ok_or(THUFUR_UNSUCCESSFUL)?;
        let unmap = interface.unmap.ok_or(THUFUR_UNSUCCESSFUL)?;
        let mut base = ptr::null_mut();
        // SAFETY: The OS translated resource authorizes this physical range.
        // The synchronous callback returns a kernel mapping owned until Drop.
        let status = unsafe { map(interface.device, address, bytes, 0, 0, cache, &mut base) };
        if status < 0 {
            return Err(status);
        }
        Ok(Self {
            base: NonNull::new(base.cast()).ok_or(THUFUR_NO_MEMORY)?,
            device: interface.device,
            unmap,
        })
    }

    fn read(&self, offset: u64) -> u64 {
        RegisterView(self.base).read(offset)
    }

    fn write(&self, offset: u64, value: u64) {
        RegisterView(self.base).write(offset, value);
    }

    fn command(&self, command: u64, arg: u64) -> Result<(), NTSTATUS> {
        self.write(REG_ARG0, arg);
        self.write(REG_COMMAND, command);
        match self.read(REG_RESULT) {
            RESULT_OK => Ok(()),
            RESULT_BUSY => Err(THUFUR_BUSY),
            _ => Err(THUFUR_INVALID),
        }
    }
}

impl RegisterView {
    fn read(self, offset: u64) -> u64 {
        assert!(offset < 4096 && offset & 7 == 0);
        // SAFETY: This is an aligned word wholly inside the owned 4 KiB BAR.
        let value = unsafe {
            self.0
                .as_ptr()
                .add(offset as usize)
                .cast::<u64>()
                .read_volatile()
        };
        fence(Ordering::Acquire);
        u64::from_le(value)
    }

    fn write(self, offset: u64, value: u64) {
        assert!(offset < 4096 && offset & 7 == 0);
        fence(Ordering::Release);
        // SAFETY: This is an aligned word wholly inside the owned 4 KiB BAR.
        unsafe {
            self.0
                .as_ptr()
                .add(offset as usize)
                .cast::<u64>()
                .write_volatile(value.to_le())
        };
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: PASSIVE_LEVEL teardown passes this callback its own mapping
        // exactly once, after all hardware/CPU users have been quiesced.
        unsafe {
            (self.unmap)(self.device, self.base.as_ptr().cast());
        }
    }
}

pub(super) struct Memory {
    base: NonNull<u8>,
    pub physical: u64,
    bytes: usize,
}

impl Memory {
    pub(super) fn new(bytes: usize, highest: PHYSICAL_ADDRESS) -> Result<Self, NTSTATUS> {
        let zero = PHYSICAL_ADDRESS { QuadPart: 0 };
        // SAFETY: PASSIVE_LEVEL allocation with no boundary constraint; the
        // returned nonpaged, page-aligned contiguous RAM belongs to this owner.
        let base = unsafe {
            MmAllocateContiguousMemorySpecifyCache(
                bytes as u64,
                zero,
                highest,
                zero,
                _MEMORY_CACHING_TYPE_MmCached,
            )
        };
        let base = NonNull::new(base.cast::<u8>()).ok_or_else(|| {
            super::record("ContiguousAllocationFailureBytes", bytes as u32);
            THUFUR_NO_MEMORY
        })?;
        // SAFETY: The entire allocation is writable and is not published yet.
        unsafe { ptr::write_bytes(base.as_ptr(), 0, bytes) };
        // SAFETY: This live nonpaged allocation has a stable physical address.
        let address = unsafe { MmGetPhysicalAddress(base.as_ptr().cast()) };
        // SAFETY: The WDK physical address's initialized 64-bit integer view.
        let physical = unsafe { address.QuadPart } as u64;
        Ok(Self {
            base,
            physical,
            bytes,
        })
    }

    pub fn write(&mut self, offset: usize, data: &[u8]) {
        assert!(offset <= self.bytes && data.len() <= self.bytes - offset);
        // SAFETY: The owner writes its bounded, currently unpublished payload.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), self.base.as_ptr().add(offset), data.len())
        };
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: Callers borrow staging bytes only before publication or
        // after retirement, while this owner retains the nonpaged allocation.
        unsafe { core::slice::from_raw_parts(self.base.as_ptr(), self.bytes) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: An exclusive owner prepares only unpublished DMA storage.
        unsafe { core::slice::from_raw_parts_mut(self.base.as_ptr(), self.bytes) }
    }

    pub fn word(&self, offset: usize) -> u32 {
        assert!(offset & 3 == 0 && offset <= self.bytes - 4);
        // SAFETY: This aligned word belongs to the live allocation; callers
        // read DMA results only after an acquire completion or a D3 drain.
        u32::from_le(unsafe { self.base.as_ptr().add(offset).cast::<u32>().read_volatile() })
    }

    fn completed(&self) -> u64 {
        // SAFETY: The zero-initialized fence word is 4 KiB aligned, live for
        // this owner, and shared with the production atomic host publisher.
        let word = unsafe { &*self.base.as_ptr().add(FENCE_OFFSET).cast::<AtomicU64>() };
        completed_fence(word)
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: Adapter teardown releases hardware ownership before this
        // unique contiguous RAM allocation is returned to the kernel.
        unsafe { MmFreeContiguousMemory(self.base.as_ptr().cast()) };
    }
}

pub struct Adapter {
    /// Dropped first: its thread uses the registers until it has stopped.
    reclaim: Option<super::reclaim::Reclaim>,
    registers: Mapping,
    framebuffer: Framebuffer,
    channels: [Memory; NODE_COUNT as usize],
    segment: PHYSICAL_ADDRESS,
    bytes: u64,
    negotiated: bool,
    highest: PHYSICAL_ADDRESS,
    map: DXGKCB_MAP_MEMORY,
    acquire_handle: DXGKCB_ACQUIREHANDLEDATA,
    release_handle: DXGKCB_RELEASEHANDLEDATA,
    interrupts: InterruptCallbacks,
    display_callbacks: super::display::Callbacks,
}

impl Adapter {
    pub(super) fn device_fences(&self) -> Result<u32, NTSTATUS> {
        u32::try_from(self.registers.read(REG_DEVICE_FENCES))
            .ok()
            .filter(|&value| value <= 1)
            .ok_or(THUFUR_INVALID)
    }

    pub(super) fn fl11_formats(&self) -> Result<u32, NTSTATUS> {
        u32::try_from(self.registers.read(REG_FL11_FORMATS))
            .ok()
            .filter(|&value| value <= 1)
            .ok_or(THUFUR_INVALID)
    }

    pub(super) fn gpu_clock(&self) -> u64 {
        self.registers.read(REG_GPU_CLOCK)
    }

    pub(super) fn window_bits(&self) -> u32 {
        self.registers.read(REG_WINDOW_BITS) as u32
    }

    pub(super) fn binding_tier(&self) -> u32 {
        self.registers.read(REG_BINDING_TIER) as u32
    }

    pub(super) fn d3d12_features(&self) -> u32 {
        self.registers.read(REG_D3D12_FEATURES) as u32
    }

    /// The traditional capability record. The caller holds the state lock,
    /// so each index and its value are one access.
    pub(super) fn capabilities(&self) -> [u32; crate::protocol::TRADITIONAL_CAPABILITIES] {
        core::array::from_fn(|index| {
            self.registers.write(REG_CAPABILITY_QUERY, index as u64);
            self.registers.read(REG_CAPABILITY) as u32
        })
    }

    /// The D3D12 features of each SVGA3D format. The caller holds the state
    /// lock, so each format and its features are one access.
    pub(super) fn d3d12_formats(&self) -> [u8; crate::protocol::D3D12_FORMATS] {
        core::array::from_fn(|format| {
            self.registers.write(REG_FORMAT_QUERY, format as u64);
            self.registers.read(REG_FORMAT_FEATURES) as u8
        })
    }

    /// The bytes a D3D12 texture takes in the segment; zero if it cannot be
    /// placed. The caller holds the state lock, so the two accesses are one.
    pub(super) fn placed_bytes(&self, query: u64) -> u64 {
        self.registers.write(REG_PLACED_QUERY, query);
        self.registers.read(REG_PLACED_BYTES)
    }

    pub(super) fn pipelines_building(&self) -> u64 {
        self.registers.read(REG_PIPELINES_BUILDING)
    }

    pub(super) fn display_callbacks(&self) -> super::display::Callbacks {
        self.display_callbacks
    }
    pub(super) fn reset_port(&self) -> ResetPort {
        ResetPort(RegisterView(self.registers.base))
    }

    pub(super) fn interrupts(&self) -> (InterruptPort, InterruptCallbacks) {
        (
            InterruptPort(RegisterView(self.registers.base)),
            self.interrupts,
        )
    }

    /// # Safety
    /// Dxgkrnl supplies a live WDDM 2.0 interface at PASSIVE_LEVEL.
    pub unsafe fn start(
        interface: *mut DXGKRNL_INTERFACE,
        required: u32,
    ) -> Result<Self, NTSTATUS> {
        // SAFETY: Read only the WDDM 2.0 prefix supplied by StartDevice. The
        // size check covers the last callback used here, before any mapping.
        // GetDeviceInformation supplies a live kernel CM list; its counts and
        // type tags identify the descriptor array and initialized union views.
        unsafe {
            let prefix = (offset_of!(DXGKRNL_INTERFACE, DxgkCbReleaseHandleData)
                + size_of::<DXGKCB_RELEASEHANDLEDATA>())
            .max(
                offset_of!(DXGKRNL_INTERFACE, DxgkCbSynchronizeExecution)
                    + size_of::<DXGKCB_SYNCHRONIZE_EXECUTION>(),
            )
            .max(offset_of!(DXGKRNL_INTERFACE, DxgkCbQueueDpc) + size_of::<DXGKCB_QUEUE_DPC>())
            .max(
                offset_of!(DXGKRNL_INTERFACE, DxgkCbNotifyInterrupt)
                    + size_of::<DXGKCB_NOTIFY_INTERRUPT>(),
            )
            .max(offset_of!(DXGKRNL_INTERFACE, DxgkCbNotifyDpc) + size_of::<DXGKCB_NOTIFY_DPC>())
            .max(
                offset_of!(DXGKRNL_INTERFACE, DxgkCbQueryVidPnInterface)
                    + size_of::<DXGKCB_QUERYVIDPNINTERFACE>(),
            );
            if ((*interface).Size as usize) < prefix {
                return Err(THUFUR_UNSUCCESSFUL);
            }
            let interrupts = InterruptCallbacks {
                device: (*interface).DeviceHandle,
                synchronize: (*interface)
                    .DxgkCbSynchronizeExecution
                    .ok_or(THUFUR_UNSUCCESSFUL)?,
                queue_dpc: (*interface).DxgkCbQueueDpc.ok_or(THUFUR_UNSUCCESSFUL)?,
                notify_interrupt: (*interface)
                    .DxgkCbNotifyInterrupt
                    .ok_or(THUFUR_UNSUCCESSFUL)?,
                notify_dpc: (*interface).DxgkCbNotifyDpc.ok_or(THUFUR_UNSUCCESSFUL)?,
            };
            if required as usize > crate::submission::QUEUED {
                return Err(THUFUR_NO_MEMORY);
            }
            let get = (*interface)
                .DxgkCbGetDeviceInformation
                .ok_or(THUFUR_UNSUCCESSFUL)?;
            let callbacks = Interface {
                device: (*interface).DeviceHandle,
                map: (*interface).DxgkCbMapMemory,
                unmap: (*interface).DxgkCbUnmapMemory,
            };
            let mut info: DXGK_DEVICE_INFO = zeroed();
            let status = get((*interface).DeviceHandle, &mut info);
            if status < 0 {
                return Err(status);
            }
            let list = info.TranslatedResourceList;
            if list.is_null() || (*list).Count != 1 {
                return Err(THUFUR_UNSUCCESSFUL);
            }
            let parts = &(*list).List[0].PartialResourceList;
            if parts.Count > 64 {
                return Err(THUFUR_UNSUCCESSFUL);
            }
            let parts = core::slice::from_raw_parts(
                parts.PartialDescriptors.as_ptr(),
                parts.Count as usize,
            );
            let memory = |r: &CM_PARTIAL_RESOURCE_DESCRIPTOR| -> Option<(PHYSICAL_ADDRESS, u64)> {
                match r.Type {
                    THUFUR_MEMORY => Some((r.u.Memory.Start, u64::from(r.u.Memory.Length))),
                    THUFUR_LARGE_MEMORY => {
                        let (start, bytes, shift) = if r.Flags & THUFUR_LARGE_40 != 0 {
                            (r.u.Memory40.Start, r.u.Memory40.Length40, 8)
                        } else if r.Flags & THUFUR_LARGE_48 != 0 {
                            (r.u.Memory48.Start, r.u.Memory48.Length48, 16)
                        } else if r.Flags & THUFUR_LARGE_64 != 0 {
                            (r.u.Memory64.Start, r.u.Memory64.Length64, 32)
                        } else {
                            return None;
                        };
                        Some((start, u64::from(bytes) << shift))
                    }
                    _ => None,
                }
            };
            let mut registers = None;
            let mut legacy = None;
            // The extension's registers fill a page, and the stock ones a
            // page or, with the palette's, two; no other BAR is that small.
            for r in parts {
                if let Some((address, 4096 | 8192)) = memory(r) {
                    let map =
                        Mapping::new(&callbacks, address, 4096, _MEMORY_CACHING_TYPE_MmNonCached)?;
                    if map.read(REG_MAGIC) == MAGIC {
                        registers = Some(map);
                    } else if LegacyRegisters::new(map.base).id_valid() {
                        legacy = Some(map);
                    }
                }
            }
            let registers = registers.ok_or(THUFUR_UNSUCCESSFUL)?;
            let legacy = legacy.ok_or(THUFUR_UNSUCCESSFUL)?;
            let view = LegacyRegisters::new(legacy.base);
            let address = u64::from(view.framebuffer_address());
            let vram = u64::from(view.framebuffer_bytes());
            let (framebuffer, length) = parts
                .iter()
                .filter_map(memory)
                .find(|(base, length)| {
                    base.QuadPart >= 0 && base.QuadPart as u64 == address && *length >= vram
                })
                .ok_or(THUFUR_UNSUCCESSFUL)?;
            let framebuffer = Framebuffer::new(
                legacy,
                Mapping::new(
                    &callbacks,
                    framebuffer,
                    u32::try_from(length).map_err(|_| THUFUR_INVALID)?,
                    _MEMORY_CACHING_TYPE_MmNonCached,
                )?,
                address,
                vram,
            )?;
            if registers.read(REG_VERSION) != VERSION
                || registers.read(REG_PAGE_BYTES) != PAGE_BYTES
                || registers.read(REG_NODE_COUNT) != u64::from(NODE_COUNT)
                || registers.read(REG_NEGOTIATED) != 0
            {
                return Err(THUFUR_UNSUCCESSFUL);
            }
            let bytes = registers.read(REG_SEGMENT_BYTES);
            if bytes == 0 || bytes & (PAGE_BYTES - 1) != 0 {
                return Err(THUFUR_UNSUCCESSFUL);
            }
            let aperture = bytes
                .checked_next_power_of_two()
                .ok_or(THUFUR_UNSUCCESSFUL)?;
            let (segment, _) = parts
                .iter()
                .filter_map(memory)
                .find(|(_, length)| *length == aperture)
                .ok_or(THUFUR_UNSUCCESSFUL)?;
            let channels = [
                Memory::new(CHANNEL_BYTES, info.HighestPhysicalAddress)?,
                Memory::new(CHANNEL_BYTES, info.HighestPhysicalAddress)?,
            ];
            let mut adapter = Self {
                reclaim: None,
                registers,
                framebuffer,
                channels,
                segment,
                bytes,
                negotiated: false,
                highest: info.HighestPhysicalAddress,
                map: callbacks.map,
                acquire_handle: (*interface).DxgkCbAcquireHandleData,
                release_handle: (*interface).DxgkCbReleaseHandleData,
                interrupts,
                display_callbacks: super::display::Callbacks {
                    device: (*interface).DeviceHandle,
                    query: (*interface)
                        .DxgkCbQueryVidPnInterface
                        .ok_or(THUFUR_UNSUCCESSFUL)?,
                    child: (*interface)
                        .DxgkCbIndicateChildStatus
                        .ok_or(THUFUR_UNSUCCESSFUL)?,
                },
            };
            let baselines =
                Node::ALL.map(|node| adapter.registers.read(node.register(REG_ACCEPTED)));
            adapter.negotiate(baselines)?;
            adapter.negotiated = true;
            adapter.verify_channels(baselines)?;
            // Confirm the actual OS mapping with normal WB attributes; the
            // complete segment remains owned by VidMm, outside these channels.
            let _segment = Mapping::new(
                &callbacks,
                adapter.segment,
                PAGE_BYTES as u32,
                _MEMORY_CACHING_TYPE_MmCached,
            )?;
            record("SegmentMiB", (adapter.bytes >> 20) as u32);
            record("RequiredDmaQueueEntry", required);
            record("ChannelsNegotiated", 1);
            adapter.reclaim = super::reclaim::Reclaim::start(&adapter);
            Ok(adapter)
        }
    }

    fn negotiate(&self, baselines: [u64; NODE_COUNT as usize]) -> Result<(), NTSTATUS> {
        let r = &self.registers;
        for node in Node::ALL {
            let channels = &self.channels[node.ordinal() as usize];
            r.write(node.register(REG_RING_BASE), channels.physical);
            r.write(node.register(REG_RING_ENTRIES), scheduler::CAPACITY as u64);
            r.write(
                node.register(REG_RECORD_BASE),
                channels.physical + RECORD_OFFSET as u64,
            );
            r.write(node.register(REG_RECORD_ENTRIES), MAX_RING_ENTRIES as u64);
            r.write(
                node.register(REG_FENCE_BASE),
                channels.physical + FENCE_OFFSET as u64,
            );
        }
        r.write(REG_ARG1, baselines[0]);
        r.write(REG_ARG2, baselines[1]);
        r.write(REG_ARG3, 0);
        r.command(CMD_NEGOTIATE, VERSION)?;
        Ok(())
    }

    fn verify_channels(&self, baselines: [u64; NODE_COUNT as usize]) -> Result<(), NTSTATUS> {
        if self.registers.read(REG_NEGOTIATED) != 1
            || Node::ALL.into_iter().any(|node| {
                let baseline = baselines[node.ordinal() as usize];
                self.channels[node.ordinal() as usize].completed() != baseline
                    || self.registers.read(node.register(REG_ACCEPTED)) != baseline
            })
        {
            return Err(THUFUR_UNSUCCESSFUL);
        }
        Ok(())
    }

    /// # Safety
    /// A PASSIVE service lease gates all queues and synchronized interrupts.
    /// The caller retains the drained ledger and guest channel pages.
    pub(super) unsafe fn reconnect(
        &self,
        baselines: [u64; NODE_COUNT as usize],
    ) -> Result<bool, NTSTATUS> {
        if self.registers.read(REG_NEGOTIATED) == 1 {
            return Ok(false);
        }
        if self.registers.read(REG_VERSION) != VERSION || self.registers.read(REG_NEGOTIATED) != 0 {
            return Err(THUFUR_UNSUCCESSFUL);
        }
        self.negotiate(baselines)?;
        self.verify_channels(baselines)?;
        Ok(true)
    }

    pub(super) fn memory(&self, bytes: usize) -> Result<Memory, NTSTATUS> {
        Memory::new(bytes, self.highest)
    }

    pub(super) fn handle_lookup(&self) -> (DXGKCB_ACQUIREHANDLEDATA, DXGKCB_RELEASEHANDLEDATA) {
        (self.acquire_handle, self.release_handle)
    }

    pub(super) fn memory_limit(&self) -> PHYSICAL_ADDRESS {
        self.highest
    }

    pub(super) fn drain(&self) {
        // PASSIVE only: completion of POWER guarantees that no DMA remains.
        if self.registers.command(CMD_POWER, 3).is_err() {
            super::fail_fast(2);
        }
    }

    pub(super) fn segment(&self) -> (PHYSICAL_ADDRESS, u64) {
        (self.segment, self.bytes)
    }

    pub(super) fn segment_access(&self) -> Segment {
        Segment {
            interface: Interface {
                device: self.registers.device,
                map: self.map,
                unmap: Some(self.registers.unmap),
            },
            base: self.segment,
            bytes: self.bytes,
        }
    }
}

impl Adapter {
    pub(super) fn release(&mut self) {
        if self.negotiated {
            self.drain();
            if self.registers.command(CMD_RELEASE, 0).is_err() {
                super::fail_fast(2);
            }
            self.negotiated = false;
            record("ChannelsReleased", 1);
        }
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        self.release();
    }
}
