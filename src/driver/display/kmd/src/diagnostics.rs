//! Opt-in bounded nonpaged tracing, with no allocation, wait or disk output.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Event {
    Note,
    Submit,
    Submitted,
    Report,
    Reported,
    Preempt,
    Preempted,
    Query,
    Queried,
    Root,
    Rooted,
    Dpc,
    DpcDone,
}

#[repr(C)]
struct Entry {
    stamp: AtomicU64,
    first: AtomicU64,
    second: AtomicU64,
    writing: AtomicBool,
}

impl Entry {
    const fn new() -> Self {
        Self {
            stamp: AtomicU64::new(0),
            first: AtomicU64::new(0),
            second: AtomicU64::new(0),
            writing: AtomicBool::new(false),
        }
    }
}

#[repr(C)]
struct Ring {
    next: AtomicU64,
    entries: [Entry; 256],
    frozen: AtomicBool,
}

impl Ring {
    const fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
            entries: [const { Entry::new() }; 256],
            frozen: AtomicBool::new(false),
        }
    }

    fn push(&self, event: Event, first: u64, second: u64) {
        if self.frozen.load(Ordering::Acquire) {
            return;
        }
        let serial = self.next.fetch_add(1, Ordering::Relaxed);
        let entry = &self.entries[serial as usize % self.entries.len()];
        // A preempted writer may outlive a full wrap. Skip its slot instead of
        // waiting at DIRQL or publishing another writer's mixed payload.
        if entry
            .writing
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        entry.stamp.store(0, Ordering::Relaxed);
        core::sync::atomic::fence(Ordering::Release);
        entry.first.store(first, Ordering::Relaxed);
        entry.second.store(second, Ordering::Relaxed);
        entry
            .stamp
            .store(serial << 8 | event as u64, Ordering::Release);
        entry.writing.store(false, Ordering::Release);
    }

    fn freeze(&self) {
        // Writers already in flight may finish; later timer/VSync traffic must
        // not overwrite the events that made global objects unusable.
        self.frozen.store(true, Ordering::Release);
    }
}

const _: () = assert!(core::mem::size_of::<Entry>() == 32);

static TRACE: Ring = Ring::new();

pub const QUERY_ID: u64 = u32::from_le_bytes(*b"ThTr") as u64;
pub const QUERY_BYTES: usize = (2 + 256 * 4) * 8;

fn name_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

/// Copies complete records; notes contain name hashes rather than pointers.
pub fn snapshot(output: &mut [u8]) {
    snapshot_ring(&TRACE, output);
}

fn snapshot_ring(ring: &Ring, output: &mut [u8]) {
    assert_eq!(output.len(), QUERY_BYTES);
    output.fill(0);
    output[..8].copy_from_slice(&ring.next.load(Ordering::Acquire).to_le_bytes());
    output[8..16].copy_from_slice(&u64::from(ring.frozen.load(Ordering::Acquire)).to_le_bytes());
    for (entry, destination) in ring
        .entries
        .iter()
        .zip(output[16..].as_chunks_mut::<32>().0)
    {
        let stamp = entry.stamp.load(Ordering::Acquire);
        let first = entry.first.load(Ordering::Relaxed);
        let second = entry.second.load(Ordering::Relaxed);
        core::sync::atomic::fence(Ordering::Acquire);
        if stamp == 0 || entry.stamp.load(Ordering::Acquire) != stamp {
            continue;
        }
        for (value, bytes) in [stamp, first, second, 0]
            .iter()
            .zip(destination.as_chunks_mut::<8>().0)
        {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }
}

pub fn note(name: &str, value: u32) {
    TRACE.push(Event::Note, name_hash(name.as_bytes()), u64::from(value));
}

pub fn record(event: Event, first: u64, second: u64) {
    // Routine VSync/DPC traffic otherwise erases the stalled DMA before the
    // scheduler's timeout expires. Keep scheduling and DMA notifications.
    if matches!(event, Event::Dpc | Event::DpcDone)
        || (matches!(event, Event::Report | Event::Reported) && second >> 32 == 3)
    {
        return;
    }
    TRACE.push(event, first, second);
}

pub fn freeze() {
    TRACE.freeze();
}
