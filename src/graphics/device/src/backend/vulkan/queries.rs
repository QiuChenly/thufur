//! Queries: each draw under a selected context counts its samples and,
//! while the context counts them, its pipeline statistics into queries of
//! its own, whose results join the context's totals once the submission
//! that ran them completes. A snapshot takes a context's totals after the
//! work recorded so far; a timestamp is read once its submission completes.
use super::{Vulkan, context::Context, pipelines::Key, unsupported};
use crate::backend::{Queries, *};
use ash::vk::{self, QueryPipelineStatisticFlags as Counters};
use std::{cell::Cell, collections::HashMap, rc::Rc};
use thufur_svga::queries::StreamState;

/// The queries of each kind one submission may run.
const QUERIES: u32 = 4096;
const STATISTICS: usize = THUFUR_STAT_COUNT as usize;
/// D3D's statistics, in the order of their bits, which results follow.
const COUNTED: Counters = Counters::from_raw((1 << STATISTICS) - 1);

type Statistics = [u64; STATISTICS];

/// A pool each submission uses from its start, and what each query it
/// used counts for.
struct Pool<T> {
    pool: vk::QueryPool,
    pending: Vec<T>,
}

impl<T> Pool<T> {
    fn new(
        device: &ash::Device,
        kind: vk::QueryType,
        statistics: Counters,
    ) -> Result<Self, vk::Result> {
        let info = vk::QueryPoolCreateInfo::default()
            .query_type(kind)
            .pipeline_statistics(statistics)
            .query_count(QUERIES);
        // SAFETY: The device and the create info are live.
        let pool = unsafe { device.create_query_pool(&info, None) }?;
        Ok(Self {
            pool,
            pending: Vec::new(),
        })
    }

    fn destroy(&self, device: &ash::Device) {
        // SAFETY: The GPU is idle.
        unsafe { device.destroy_query_pool(self.pool, None) };
    }

    fn full(&self) -> bool {
        self.pending.len() as u32 == QUERIES
    }

    fn push(&mut self, owner: T) -> (vk::QueryPool, u32) {
        self.pending.push(owner);
        (self.pool, self.pending.len() as u32 - 1)
    }

    /// What the completed submission's queries counted, each with its
    /// owner, or with none if the submission or the read failed.
    fn drain<R: Copy + Default>(&mut self, device: &ash::Device, ran: bool) -> Vec<(T, Option<R>)> {
        let mut results = vec![R::default(); self.pending.len()];
        // SAFETY: The queries were reset and ended in the completed
        // submission, and each result is a run of 64-bit values.
        let read = ran
            && !results.is_empty()
            && unsafe {
                device.get_query_pool_results(
                    self.pool,
                    0,
                    &mut results,
                    vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
                )
            }
            .is_ok();
        (self.pending.drain(..))
            .zip(results)
            .map(|(owner, result)| (owner, read.then_some(result)))
            .collect()
    }
}

/// A timestamp's value in nanoseconds, once its submission completed.
#[derive(Clone, Copy)]
enum Stamp {
    Pending,
    Read(u64),
    Failed,
}

pub struct Counting {
    occlusion: Pool<u32>,
    /// The context counting samples.
    pub selected: Option<u32>,
    samples: HashMap<u32, u64>,
    failed: HashMap<u32, bool>,
    /// Pipeline statistics by context and counters visible to the guest.
    statistics: Option<Pool<(u32, Counters)>>,
    counting: Option<(u32, Counters)>,
    totals: HashMap<u32, Option<Statistics>>,
    timestamps: Option<Timestamps>,
}

/// Timestamps, if the device's queue writes them.
struct Timestamps {
    pool: Pool<Rc<Cell<Stamp>>>,
    /// Nanoseconds of a tick.
    period: f64,
    /// The bits of a tick the queue keeps.
    mask: u64,
}

impl Counting {
    pub fn new(context: &Context) -> Result<Self, vk::Result> {
        let device = &context.device;
        let none = Counters::empty();
        let occlusion = Pool::new(device, vk::QueryType::OCCLUSION, none)?;
        let statistics = context.features.statistics.then(|| {
            Pool::new(device, vk::QueryType::PIPELINE_STATISTICS, COUNTED)
                .inspect_err(|_| occlusion.destroy(device))
        });
        let statistics = statistics.transpose()?;
        let timestamps = (context.timestamp_bits != 0).then(|| {
            Pool::new(device, vk::QueryType::TIMESTAMP, none).inspect_err(|_| {
                occlusion.destroy(device);
                if let Some(pool) = &statistics {
                    pool.destroy(device);
                }
            })
        });
        let timestamps = timestamps.transpose()?.map(|pool| {
            let bits = context.timestamp_bits;
            let mask = if bits >= 64 {
                u64::MAX
            } else {
                (1 << bits) - 1
            };
            Timestamps {
                pool,
                period: f64::from(context.limits.timestamp_period),
                mask,
            }
        });
        Ok(Self {
            occlusion,
            selected: None,
            samples: HashMap::new(),
            failed: HashMap::new(),
            statistics,
            counting: None,
            totals: HashMap::new(),
            timestamps,
        })
    }

    pub fn destroy(&mut self, device: &ash::Device) {
        self.occlusion.destroy(device);
        if let Some(pool) = &self.statistics {
            pool.destroy(device);
        }
        if let Some(timestamps) = &self.timestamps {
            timestamps.pool.destroy(device);
        }
    }

    /// Adds the results of the submission that just completed, or marks
    /// its contexts failed.
    pub fn collect(&mut self, device: &ash::Device, ran: bool) {
        for (context, samples) in self.occlusion.drain::<u64>(device, ran) {
            match samples {
                Some(samples) => *self.samples.entry(context).or_default() += samples,
                None => _ = self.failed.insert(context, true),
            }
        }
        if let Some(pool) = &mut self.statistics {
            for ((context, counters), counted) in pool.drain::<Statistics>(device, ran) {
                let total = self.totals.entry(context).or_insert(Some([0; STATISTICS]));
                match (total.as_mut(), counted) {
                    (Some(total), Some(counted)) => {
                        for (i, (total, counted)) in total.iter_mut().zip(counted).enumerate() {
                            if counters.as_raw() & 1 << i != 0 {
                                *total = total.wrapping_add(counted);
                            }
                        }
                    }
                    _ => *total = None,
                }
            }
        }
        if let Some(Timestamps { pool, period, mask }) = &mut self.timestamps {
            for (stamp, ticks) in pool.drain::<u64>(device, ran) {
                stamp.set(match ticks {
                    Some(ticks) => Stamp::Read(((ticks & *mask) as f64 * *period) as u64),
                    None => Stamp::Failed,
                });
            }
        }
    }
}

/// The queries one draw or dispatch counts into.
#[derive(Clone, Copy, Default)]
pub struct Counted {
    occlusion: Option<(vk::QueryPool, u32)>,
    statistics: Option<(vk::QueryPool, u32)>,
    precise: vk::QueryControlFlags,
}

impl Counted {
    fn each(&self) -> impl Iterator<Item = ((vk::QueryPool, u32), vk::QueryControlFlags)> {
        let occlusion = self.occlusion.map(|query| (query, self.precise));
        let statistics = (self.statistics).map(|query| (query, vk::QueryControlFlags::empty()));
        occlusion.into_iter().chain(statistics)
    }

    /// # Safety
    /// `commands` must be recording outside a render pass.
    pub unsafe fn reset(&self, device: &ash::Device, commands: vk::CommandBuffer) {
        for ((pool, index), _) in self.each() {
            // SAFETY: As the caller says; the query is this command's.
            unsafe { device.cmd_reset_query_pool(commands, pool, index, 1) };
        }
    }

    /// # Safety
    /// `commands` must be recording, after `reset`.
    pub unsafe fn begin(&self, device: &ash::Device, commands: vk::CommandBuffer) {
        for ((pool, index), flags) in self.each() {
            // SAFETY: As the caller says.
            unsafe { device.cmd_begin_query(commands, pool, index, flags) };
        }
    }

    /// # Safety
    /// `commands` must be recording, after `begin`, in the same render pass.
    pub unsafe fn end(&self, device: &ash::Device, commands: vk::CommandBuffer) {
        for ((pool, index), _) in self.each() {
            // SAFETY: As the caller says.
            unsafe { device.cmd_end_query(commands, pool, index) };
        }
    }
}

impl Vulkan {
    /// A dispatch has no draw pipeline and counts no samples.
    pub(super) fn next_queries(&self, draw: Option<&Key>) -> Counted {
        let full = {
            let queries = self.queries.borrow();
            queries.occlusion.full() || queries.statistics.as_ref().is_some_and(Pool::full)
        };
        if full {
            self.flush();
        }
        let mut queries = self.queries.borrow_mut();
        let mut counted = Counted {
            precise: if self.context.features.precise_occlusion {
                vk::QueryControlFlags::PRECISE
            } else {
                vk::QueryControlFlags::empty()
            },
            ..Counted::default()
        };
        if let Some(context) = queries.selected.filter(|_| draw.is_some()) {
            counted.occlusion = Some(queries.occlusion.push(context));
        }
        if let Some((context, mut counters)) = queries.counting {
            // The geometry shader that expands the coverage of a forced
            // draw has no counterpart in the guest's pipeline.
            if draw.is_some_and(|key| key.forced > 1) {
                counters &=
                    !(Counters::GEOMETRY_SHADER_INVOCATIONS | Counters::GEOMETRY_SHADER_PRIMITIVES);
            }
            counted.statistics = queries
                .statistics
                .as_mut()
                .map(|pool| pool.push((context, counters)));
        }
        counted
    }

    /// Gives back the queries of a draw that recorded nothing.
    pub(super) fn drop_queries(&self, counted: Counted) {
        let mut queries = self.queries.borrow_mut();
        if counted.occlusion.is_some() {
            queries.occlusion.pending.pop();
        }
        if let (Some(_), Some(pool)) = (counted.statistics, &mut queries.statistics) {
            pool.pending.pop();
        }
    }
}

impl Queries for Vulkan {
    fn select(&self, context: u32) -> bool {
        if context != u32::MAX && context >= THUFUR_QUERY_CONTEXTS {
            return false;
        }
        if !self.context.features.precise_occlusion {
            return super::unsupported("occlusion queries without precise counts", false);
        }
        self.queries.borrow_mut().selected = (context != u32::MAX).then_some(context);
        true
    }

    fn read(&self, context: u32, samples: &mut u64) -> bool {
        if context >= THUFUR_QUERY_CONTEXTS {
            return false;
        }
        self.flush();
        let mut queries = self.queries.borrow_mut();
        *samples = queries.samples.remove(&context).unwrap_or(0);
        !queries.failed.remove(&context).unwrap_or(false)
    }
}

enum Snapshot {
    /// A context's samples, a stream-output cursor's state and the
    /// context's statistics, or none if counting them failed.
    Counts(Option<(u64, StreamState, Statistics)>),
    Timestamp(Rc<Cell<Stamp>>),
}

impl QuerySnapshots for Vulkan {
    fn take(&self, context: u32, stream: Handle, snapshot: &mut Handle) -> bool {
        let samples = if context == u32::MAX {
            Some(0)
        } else {
            let mut samples = 0;
            Queries::read(self, context, &mut samples).then_some(samples)
        };
        let state = if stream.is_null() {
            Some(StreamState::default())
        } else {
            self.cursor_state(stream)
        };
        let statistics = match self.queries.borrow().totals.get(&context) {
            Some(totals) => *totals,
            None => Some([0; STATISTICS]),
        };
        let counts = samples.zip(state).zip(statistics);
        let counts = counts.map(|((samples, state), statistics)| (samples, state, statistics));
        *snapshot = Box::into_raw(Box::new(Snapshot::Counts(counts))).cast();
        true
    }

    fn poll(&self, snapshot: Handle, samples: &mut u64, state: &mut StreamState) -> bool {
        // SAFETY: The handle is a snapshot `take` or `timestamp` made and
        // the device has not released.
        match unsafe { snapshot.cast::<Snapshot>().as_ref() } {
            Some(Snapshot::Counts(Some((counted, stream, _)))) => {
                (*samples, *state) = (*counted, *stream);
                true
            }
            Some(Snapshot::Timestamp(stamp)) => {
                if matches!(stamp.get(), Stamp::Pending) {
                    self.flush();
                }
                match stamp.get() {
                    Stamp::Read(nanoseconds) => {
                        *samples = nanoseconds;
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn release(&self, snapshot: Handle) {
        if !snapshot.is_null() {
            // SAFETY: As above; the device releases a snapshot once.
            drop(unsafe { Box::from_raw(snapshot.cast::<Snapshot>()) });
        }
    }

    fn timestamp(&self, snapshot: &mut Handle) -> bool {
        let full = match &self.queries.borrow().timestamps {
            Some(timestamps) => timestamps.pool.full(),
            None => return unsupported("timestamps", false),
        };
        if full {
            self.flush();
        }
        let stamp = Rc::new(Cell::new(Stamp::Pending));
        let (pool, index) = {
            let mut queries = self.queries.borrow_mut();
            let timestamps = queries.timestamps.as_mut().unwrap();
            timestamps.pool.push(stamp.clone())
        };
        self.record(|device, commands| {
            // SAFETY: The buffer is recording outside a render pass, and the
            // query is this timestamp's.
            unsafe {
                device.cmd_reset_query_pool(commands, pool, index, 1);
                device.cmd_write_timestamp2(
                    commands,
                    vk::PipelineStageFlags2::ALL_COMMANDS,
                    pool,
                    index,
                );
            }
        });
        *snapshot = Box::into_raw(Box::new(Snapshot::Timestamp(stamp))).cast();
        true
    }

    fn select_statistics(&self, context: u32, pixel: u32) -> bool {
        if context != u32::MAX && context >= THUFUR_QUERY_CONTEXTS {
            return false;
        }
        let mut queries = self.queries.borrow_mut();
        if queries.statistics.is_none() {
            return unsupported("pipeline statistics", false);
        }
        let counters = if pixel == 0 {
            COUNTED & !Counters::FRAGMENT_SHADER_INVOCATIONS
        } else {
            COUNTED
        };
        queries.counting = (context != u32::MAX).then_some((context, counters));
        true
    }

    fn statistics(&self, snapshot: Handle, statistics: &mut ThufurPipelineStatistics) -> bool {
        // SAFETY: As in `poll`.
        match unsafe { snapshot.cast::<Snapshot>().as_ref() } {
            Some(Snapshot::Counts(Some((.., counted)))) => {
                statistics.values = *counted;
                true
            }
            _ => false,
        }
    }
}
