//! Holding the other vCPUs at block boundaries.
use crate::{Signals, signals::HOLD, vcpu::Shared};
use std::{
    ptr,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
/// How vCPUs are held at block boundaries. Every vCPU in a dispatcher counts
/// as inside; one that wants the others held asks them through their
/// signals and waits until it alone is inside, and they stay out until it
/// lets go. Only dispatchers take part, so no held vCPU is in generated
/// code, and one that is waiting to hold lets another go first. A hold
/// usually lasts one instruction and a vCPU in generated code leaves at its
/// next block, so a waiter spins a while before it sleeps: protected games
/// hold the others tens of thousands of times a second, and sleeping and
/// waking for each made a hold cost ten times as much.
#[derive(Default)]
pub(crate) struct Gate {
    /// Taken for each change of the state below, which waiters read without
    /// it while they spin.
    lock: Mutex<()>,
    changed: Condvar,
    inside: AtomicU32,
    held: AtomicBool,
    /// The waiters asleep on `changed`, the only ones a change must wake.
    sleepers: AtomicU32,
}

/// How long a waiter at the gate spins before it sleeps.
const SPIN: Duration = Duration::from_micros(50);

impl Gate {
    fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `ready`, spinning first, and returns with the lock held.
    fn wait_until(&self, ready: impl Fn() -> bool) -> MutexGuard<'_, ()> {
        let start = Instant::now();
        while !ready() && start.elapsed() < SPIN {
            std::hint::spin_loop();
        }
        let mut guard = self.lock();
        while !ready() {
            self.sleepers.fetch_add(1, SeqCst);
            guard = self.changed.wait(guard).unwrap_or_else(|e| e.into_inner());
            self.sleepers.fetch_sub(1, SeqCst);
        }
        guard
    }

    /// Wakes the waiters asleep, after a change made under the lock.
    fn notify(&self) {
        if self.sleepers.load(SeqCst) != 0 {
            self.changed.notify_all();
        }
    }

    /// Comes in, once nothing holds the vCPUs.
    pub(crate) fn enter(&self) {
        let _guard = self.wait_until(|| !self.held.load(SeqCst));
        self.inside.fetch_add(1, SeqCst);
    }

    pub(crate) fn leave(&self) {
        let guard = self.lock();
        self.inside.fetch_sub(1, SeqCst);
        drop(guard);
        self.notify();
    }

    /// No peer may still be using an old mapping when the guest reuses a
    /// page. Peers already outside will see the request when they enter.
    pub(crate) fn synchronize(&self, shared: &Shared, own: &Signals) {
        if self.inside.load(SeqCst) > 1 {
            self.hold(shared, own);
            self.release(shared);
        }
    }

    /// Holds every vCPU but the caller, whose signals are `own`, inside.
    pub(crate) fn hold(&self, shared: &Shared, own: &Signals) {
        let mut guard = self.lock();
        while self.held.load(SeqCst) {
            self.inside.fetch_sub(1, SeqCst);
            drop(guard);
            self.notify();
            guard = self.wait_until(|| !self.held.load(SeqCst));
            self.inside.fetch_add(1, SeqCst);
        }
        self.held.store(true, SeqCst);
        drop(guard);
        // A vCPU asleep in a halt is outside already and needs no waking.
        for peer in shared.peers.lock().unwrap().iter() {
            if !ptr::eq(Arc::as_ptr(&peer.signals), own) {
                peer.signals.exit.fetch_or(HOLD, SeqCst);
            }
        }
        drop(self.wait_until(|| self.inside.load(SeqCst) == 1));
    }

    pub(crate) fn release(&self, shared: &Shared) {
        for peer in shared.peers.lock().unwrap().iter() {
            peer.signals.exit.fetch_and(!HOLD, SeqCst);
        }
        let guard = self.lock();
        self.held.store(false, SeqCst);
        drop(guard);
        self.notify();
    }
}
