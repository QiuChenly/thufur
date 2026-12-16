//! The one command buffer the backend records into, submitted and waited
//! for whenever the CPU needs its results, and the staging it uses.
use super::{context::Context, images::Image};
use ash::vk;
use std::{cell::RefCell, rc::Rc};

/// An object recorded commands use, kept until they ran.
pub enum Retired {
    Staging(Staging),
    View(vk::ImageView),
    Pipeline(vk::Pipeline),
    Layout(vk::PipelineLayout),
    SetLayout(vk::DescriptorSetLayout),
    BufferView(vk::BufferView),
    Pool(vk::DescriptorPool),
    Image(Image),
    /// A dropped SM5 shader's definition, whose pipelines the backend
    /// evicts when it retires what the device released.
    Definition(u64),
}

/// What objects the device holds release, for the backend to retire at
/// its next chance.
pub type Released = Rc<RefCell<Vec<Retired>>>;

impl From<Image> for Retired {
    fn from(image: Image) -> Self {
        Self::Image(image)
    }
}

impl From<Staging> for Retired {
    fn from(staging: Staging) -> Self {
        Self::Staging(staging)
    }
}

impl From<vk::ImageView> for Retired {
    fn from(view: vk::ImageView) -> Self {
        Self::View(view)
    }
}

impl From<vk::Pipeline> for Retired {
    fn from(pipeline: vk::Pipeline) -> Self {
        Self::Pipeline(pipeline)
    }
}

impl From<vk::PipelineLayout> for Retired {
    fn from(layout: vk::PipelineLayout) -> Self {
        Self::Layout(layout)
    }
}

impl From<vk::DescriptorSetLayout> for Retired {
    fn from(layout: vk::DescriptorSetLayout) -> Self {
        Self::SetLayout(layout)
    }
}

impl From<vk::DescriptorPool> for Retired {
    fn from(pool: vk::DescriptorPool) -> Self {
        Self::Pool(pool)
    }
}

impl From<vk::BufferView> for Retired {
    fn from(view: vk::BufferView) -> Self {
        Self::BufferView(view)
    }
}

impl Retired {
    fn free(self, device: &ash::Device) {
        match self {
            Self::Staging(staging) => staging.free(device),
            // SAFETY: The commands that used the view ran.
            Self::View(view) => unsafe { device.destroy_image_view(view, None) },
            // SAFETY: The commands that used the pipeline ran.
            Self::Pipeline(pipeline) => unsafe { device.destroy_pipeline(pipeline, None) },
            // SAFETY: The commands that used the layout ran.
            Self::Layout(layout) => unsafe { device.destroy_pipeline_layout(layout, None) },
            // SAFETY: The commands that used the layout ran.
            Self::SetLayout(layout) => unsafe {
                device.destroy_descriptor_set_layout(layout, None)
            },
            // SAFETY: The commands that used the view ran.
            Self::BufferView(view) => unsafe { device.destroy_buffer_view(view, None) },
            // SAFETY: The commands that used the pool's sets ran.
            Self::Pool(pool) => unsafe { device.destroy_descriptor_pool(pool, None) },
            Self::Image(image) => image.free(device),
            Self::Definition(_) => {}
        }
    }
}

/// Draw data, written by the host or the pass before an indirect
/// dispatch and read by the commands of one submission: chunks kept across submissions, filled from the start
/// again once one completes.
const CHUNK: usize = 4 << 20;
const STREAM: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::VERTEX_BUFFER.as_raw()
        | vk::BufferUsageFlags::UNIFORM_BUFFER.as_raw()
        | vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
        | vk::BufferUsageFlags::INDIRECT_BUFFER.as_raw(),
);

/// The descriptor sets one pool holds, and its descriptors of each kind.
const SETS: u32 = 512;
const POOL_SIZES: [vk::DescriptorPoolSize; 8] = [
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::UNIFORM_BUFFER,
        descriptor_count: SETS * 2,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
        descriptor_count: SETS * 8,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::SAMPLED_IMAGE,
        descriptor_count: SETS * 4,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::UNIFORM_TEXEL_BUFFER,
        descriptor_count: SETS,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::SAMPLER,
        descriptor_count: SETS * 2,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::STORAGE_BUFFER,
        descriptor_count: SETS * 4,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::STORAGE_IMAGE,
        descriptor_count: SETS,
    },
    vk::DescriptorPoolSize {
        ty: vk::DescriptorType::STORAGE_TEXEL_BUFFER,
        descriptor_count: SETS,
    },
];

/// A host-visible buffer, mapped while it lives.
pub struct Staging {
    pub buffer: vk::Buffer,
    /// Null for a buffer placed in memory it does not own.
    memory: vk::DeviceMemory,
    pub data: *mut u8,
    pub bytes: usize,
}

impl Staging {
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: The mapping covers `bytes` bytes while the buffer lives,
        // and the GPU is done with it whenever the backend reads.
        unsafe { std::slice::from_raw_parts(self.data, self.bytes) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: As in `bytes`; the backend writes before submitting.
        unsafe { std::slice::from_raw_parts_mut(self.data, self.bytes) }
    }
}

pub struct Commands {
    pool: vk::CommandPool,
    buffer: vk::CommandBuffer,
    fence: vk::Fence,
    recording: bool,
    /// What the recorded commands use, freed once they ran.
    retired: Vec<Retired>,
    chunks: Vec<Staging>,
    /// The chunk being filled and the bytes of it used.
    cursor: (usize, usize),
    pools: Vec<vk::DescriptorPool>,
    /// The descriptor pool being allocated from.
    filling: usize,
}

impl Commands {
    pub fn new(context: &Context) -> Result<Self, vk::Result> {
        let device = &context.device;
        let info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
            .queue_family_index(context.family);
        // SAFETY: The device is live, and so are the create infos.
        unsafe {
            let pool = device.create_command_pool(&info, None)?;
            let allocate = vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let made = device
                .allocate_command_buffers(&allocate)
                .and_then(|buffers| {
                    let fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
                    Ok((buffers[0], fence))
                });
            let (buffer, fence) = made.inspect_err(|_| device.destroy_command_pool(pool, None))?;
            Ok(Self {
                pool,
                buffer,
                fence,
                recording: false,
                retired: Vec::new(),
                chunks: Vec::new(),
                cursor: (0, 0),
                pools: Vec::new(),
                filling: 0,
            })
        }
    }

    /// The command buffer, recording.
    pub fn record(&mut self, device: &ash::Device) -> vk::CommandBuffer {
        if !self.recording {
            let info = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            // SAFETY: The buffer is not recording or pending: `flush` waited.
            unsafe { device.begin_command_buffer(self.buffer, &info) }
                .expect("a reset command buffer begins");
            self.recording = true;
        }
        self.buffer
    }

    /// Orders everything recorded before against everything after.
    pub fn barrier(&mut self, device: &ash::Device) {
        let buffer = self.record(device);
        // SAFETY: The buffer is recording.
        unsafe { order(device, buffer) };
    }

    /// Keeps `staging` until the commands recorded so far have run.
    pub fn retire(&mut self, retired: impl Into<Retired>) {
        self.retired.push(retired.into());
    }

    /// Runs what was recorded and waits for it.
    pub fn flush(&mut self, context: &Context) -> Result<(), vk::Result> {
        if !self.recording {
            return Ok(());
        }
        let device = &context.device;
        self.recording = false;
        let buffers = [self.buffer];
        let submit = [vk::SubmitInfo::default().command_buffers(&buffers)];
        // SAFETY: The buffer was recording and nothing else uses the queue
        // or the fence.
        let result = unsafe {
            device.end_command_buffer(self.buffer).and_then(|()| {
                device.queue_submit(context.queue, &submit, self.fence)?;
                device.wait_for_fences(&[self.fence], true, u64::MAX)?;
                device.reset_fences(&[self.fence])
            })
        };
        // SAFETY: The submission completed or never started.
        unsafe {
            let _ = device.reset_command_buffer(self.buffer, vk::CommandBufferResetFlags::empty());
        }
        for retired in self.retired.drain(..) {
            retired.free(device);
        }
        self.cursor = (0, 0);
        for &pool in &self.pools[..self.pools.len().min(self.filling + 1)] {
            // SAFETY: The sets allocated from the pool are no longer in use.
            let _ = unsafe {
                device.reset_descriptor_pool(pool, vk::DescriptorPoolResetFlags::empty())
            };
        }
        self.filling = 0;
        result
    }

    /// Copies `pieces` into stream memory, each at a multiple of `align`,
    /// returning the buffer and each piece's offset in it.
    pub fn upload(
        &mut self,
        context: &Context,
        pieces: &[&[u8]],
        align: usize,
    ) -> Result<(vk::Buffer, Vec<u64>), vk::Result> {
        let bytes = pieces.iter().fold(0, |end: usize, piece| {
            end.next_multiple_of(align) + piece.len()
        });
        let (index, start) = if bytes > CHUNK {
            let staging = Staging::with_usage(context, bytes, STREAM)?;
            self.chunks.push(staging);
            (self.chunks.len() - 1, 0)
        } else {
            let (mut index, mut start) = self.cursor;
            while self
                .chunks
                .get(index)
                .is_some_and(|chunk| chunk.bytes < start.next_multiple_of(align) + bytes)
            {
                (index, start) = (index + 1, 0);
            }
            if index == self.chunks.len() {
                let chunk = Staging::with_usage(context, CHUNK, STREAM)?;
                self.chunks.push(chunk);
            }
            (index, start)
        };
        let chunk = &mut self.chunks[index];
        let mut offsets = Vec::with_capacity(pieces.len());
        let mut at = start;
        for piece in pieces {
            at = at.next_multiple_of(align);
            chunk.bytes_mut()[at..at + piece.len()].copy_from_slice(piece);
            offsets.push(at as u64);
            at += piece.len();
        }
        let buffer = chunk.buffer;
        if bytes > CHUNK {
            let chunk = self.chunks.remove(index);
            self.retire(chunk);
        } else {
            self.cursor = (index, at);
        }
        Ok((buffer, offsets))
    }

    /// A descriptor set of `layout` for the commands of this submission.
    pub fn descriptors(
        &mut self,
        device: &ash::Device,
        layout: vk::DescriptorSetLayout,
    ) -> Result<vk::DescriptorSet, vk::Result> {
        loop {
            if self.filling == self.pools.len() {
                let info = vk::DescriptorPoolCreateInfo::default()
                    .max_sets(SETS)
                    .pool_sizes(&POOL_SIZES);
                // SAFETY: The device and the create info are live.
                self.pools
                    .push(unsafe { device.create_descriptor_pool(&info, None) }?);
            }
            let layouts = [layout];
            let info = vk::DescriptorSetAllocateInfo::default()
                .descriptor_pool(self.pools[self.filling])
                .set_layouts(&layouts);
            // SAFETY: The pool and the layout are live.
            match unsafe { device.allocate_descriptor_sets(&info) } {
                Ok(sets) => return Ok(sets[0]),
                Err(vk::Result::ERROR_OUT_OF_POOL_MEMORY | vk::Result::ERROR_FRAGMENTED_POOL) => {
                    self.filling += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub fn destroy(&mut self, context: &Context) {
        let _ = self.flush(context);
        // What was retired after the last submission waits for none.
        for retired in self.retired.drain(..) {
            retired.free(&context.device);
        }
        // SAFETY: The buffer finished; nothing else uses the pools, the
        // chunks or the fence.
        unsafe {
            for pool in self.pools.drain(..) {
                context.device.destroy_descriptor_pool(pool, None);
            }
            for chunk in self.chunks.drain(..) {
                chunk.free(&context.device);
            }
            context.device.destroy_fence(self.fence, None);
            context.device.destroy_command_pool(self.pool, None);
        }
    }
}

impl Staging {
    pub fn new(context: &Context, bytes: usize) -> Result<Self, vk::Result> {
        Self::with_usage(
            context,
            bytes,
            vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
        )
    }

    pub fn with_usage(
        context: &Context,
        bytes: usize,
        usage: vk::BufferUsageFlags,
    ) -> Result<Self, vk::Result> {
        let device = &context.device;
        let info = vk::BufferCreateInfo::default()
            .size(bytes.max(4) as u64)
            .usage(usage);
        // SAFETY: The device and the create info are live.
        let buffer = unsafe { device.create_buffer(&info, None) }?;
        let host = vk::MemoryPropertyFlags::HOST_VISIBLE
            | vk::MemoryPropertyFlags::HOST_COHERENT
            | vk::MemoryPropertyFlags::HOST_CACHED;
        // SAFETY: The buffer is live.
        let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
        let flags = if usage.contains(vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS) {
            vk::MemoryAllocateFlags::DEVICE_ADDRESS
        } else {
            vk::MemoryAllocateFlags::empty()
        };
        let made = context
            .bind_with(requirements, host, flags)
            .or_else(|_| {
                context.bind_with(
                    requirements,
                    host & !vk::MemoryPropertyFlags::HOST_CACHED,
                    flags,
                )
            })
            .and_then(|memory| {
                // SAFETY: The memory is new, host visible and unbound.
                unsafe {
                    device
                        .bind_buffer_memory(buffer, memory, 0)
                        .and_then(|()| {
                            device.map_memory(
                                memory,
                                0,
                                vk::WHOLE_SIZE,
                                vk::MemoryMapFlags::empty(),
                            )
                        })
                        .map(|data| (memory, data))
                        .inspect_err(|_| device.free_memory(memory, None))
                }
            });
        match made {
            Ok((memory, data)) => Ok(Self {
                buffer,
                memory,
                data: data.cast(),
                bytes,
            }),
            Err(error) => {
                // SAFETY: The buffer was never used.
                unsafe { device.destroy_buffer(buffer, None) };
                Err(error)
            }
        }
    }

    /// A buffer bound to memory it does not own, which `data` maps.
    pub fn over(buffer: vk::Buffer, data: *mut u8, bytes: usize) -> Self {
        Self {
            buffer,
            memory: vk::DeviceMemory::null(),
            data,
            bytes,
        }
    }

    /// A buffer over `bytes` of host-mapped memory at `offset`, which
    /// `data` maps and which outlives the buffer; imported memory names its
    /// `handles`.
    #[allow(clippy::too_many_arguments)]
    pub fn placed(
        context: &Context,
        memory: (vk::DeviceMemory, u32),
        offset: u64,
        data: *mut u8,
        bytes: usize,
        usage: vk::BufferUsageFlags,
        handles: Option<vk::ExternalMemoryHandleTypeFlags>,
    ) -> Result<Self, vk::Result> {
        let device = &context.device;
        let mut external = vk::ExternalMemoryBufferCreateInfo::default();
        let mut info = vk::BufferCreateInfo::default()
            .size(bytes as u64)
            .usage(usage);
        if let Some(handles) = handles {
            external = external.handle_types(handles);
            info = info.push_next(&mut external);
        }
        // SAFETY: The device and the create info are live.
        let buffer = unsafe { device.create_buffer(&info, None) }?;
        // SAFETY: The buffer is live.
        let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
        let bound = if requirements.memory_type_bits & 1 << memory.1 == 0
            || !offset.is_multiple_of(requirements.alignment)
        {
            Err(vk::Result::ERROR_FEATURE_NOT_PRESENT)
        } else {
            // SAFETY: The memory covers `offset` plus `bytes`.
            unsafe { device.bind_buffer_memory(buffer, memory.0, offset) }
        };
        match bound {
            Ok(()) => Ok(Self::over(buffer, data, bytes)),
            Err(error) => {
                // SAFETY: The buffer was never used.
                unsafe { device.destroy_buffer(buffer, None) };
                Err(error)
            }
        }
    }

    pub fn free(self, device: &ash::Device) {
        // SAFETY: The GPU is done with the buffer, which goes with its memory
        // if it owns any.
        unsafe {
            device.destroy_buffer(self.buffer, None);
            if self.memory != vk::DeviceMemory::null() {
                device.free_memory(self.memory, None);
            }
        }
    }
}

/// Orders what `buffer` recorded before against what it records after.
///
/// # Safety
///
/// `buffer` is recording.
pub unsafe fn order(device: &ash::Device, buffer: vk::CommandBuffer) {
    let barrier = [vk::MemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)];
    let dependency = vk::DependencyInfo::default().memory_barriers(&barrier);
    // SAFETY: The caller's buffer is recording.
    unsafe { device.cmd_pipeline_barrier2(buffer, &dependency) };
}
