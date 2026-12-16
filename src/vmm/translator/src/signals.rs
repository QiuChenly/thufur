//! What reaches a vCPU from outside its thread.
use crate::codegen;
use std::{
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst},
    },
    time::Duration,
};

/// What other threads ask of a vCPU: a stop, and the interrupt lines its
/// frontend defines, as bits; and its alarm, which raises lines at a time
/// of the host's counter.
#[repr(C)]
#[derive(Default)]
pub struct Signals {
    /// Nonzero makes generated code leave at its next block: [`STOP`] while
    /// a stop is requested, [`HOLD`] while another vCPU holds the others,
    /// and the rest until the dispatcher looks.
    pub(crate) exit: AtomicU32,
    pending: AtomicU64,
    alarm: Arc<Alarm>,
    /// The signals themselves, which the alarm's thread raises lines of.
    this: Weak<Signals>,
    /// Whether the vCPU's thread waits in [`Signals::sleep`], and what it
    /// waits on.
    sleeping: AtomicBool,
    sleep: Mutex<()>,
    woken: Condvar,
}

/// A vCPU's alarm, whose thread starts when it is first set and ends with
/// its signals.
#[derive(Default)]
struct Alarm {
    set: Mutex<Setting>,
    changed: Condvar,
    /// The setting's counter value, `u64::MAX` for none, and its lines, for
    /// a vCPU that sets the same alarm again not to disturb the thread: an
    /// APIC sets it at every write to one of its registers.
    at: AtomicU64,
    lines: AtomicU64,
}

#[derive(Default)]
struct Setting {
    /// The counter value to raise `lines` at, if any.
    at: Option<u64>,
    lines: u64,
    running: bool,
    closed: bool,
}

impl Alarm {
    /// Raises the lines of each setting on `signals` once the counter
    /// reaches it, until the signals are gone.
    fn wait(&self, signals: &Weak<Signals>) {
        let frequency = codegen::counter_frequency();
        let mut set = self.set.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if set.closed {
                return;
            }
            let Some(at) = set.at else {
                set = self.changed.wait(set).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            let now = codegen::counter();
            if now < at {
                let nanos = u128::from(at - now) * 1_000_000_000 / u128::from(frequency);
                let wait = Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64);
                set = self
                    .changed
                    .wait_timeout(set, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                continue;
            }
            set.at = None;
            self.at.store(u64::MAX, SeqCst);
            let lines = set.lines;
            drop(set);
            let Some(signals) = signals.upgrade() else {
                return;
            };
            signals.set(lines, true);
            drop(signals);
            set = self.set.lock().unwrap_or_else(|e| e.into_inner());
        }
    }
}

pub(crate) const STOP: u32 = 1;
/// A line was raised.
pub(crate) const KICK: u32 = 2;
/// Another vCPU holds this one at a block boundary.
pub(crate) const HOLD: u32 = 1 << 2;
/// A translation the jump cache may name was dropped.
pub(crate) const JUMPS: u32 = 1 << 3;
/// The memory map changed.
pub(crate) const MAP: u32 = 1 << 4;
/// The guest invalidated address translations on other vCPUs.
pub(crate) const FLUSH: u32 = 1 << 5;

impl Signals {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            exit: AtomicU32::new(0),
            pending: AtomicU64::new(0),
            alarm: Arc::default(),
            this: this.clone(),
            sleeping: AtomicBool::new(false),
            sleep: Mutex::new(()),
            woken: Condvar::new(),
        })
    }

    /// Stops the vCPU at its next block: [`Translator::run`](crate::Translator::run)
    /// returns [`EXIT_REQUESTED`](crate::EXIT_REQUESTED) until [`Signals::resume`].
    pub fn stop(&self) {
        self.request(STOP);
    }

    pub fn resume(&self) {
        self.exit.fetch_and(!STOP, SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.exit.load(SeqCst) & STOP != 0
    }

    /// Asks the vCPU to act on `bits` before its next block.
    pub(crate) fn request(&self, bits: u32) {
        self.exit.fetch_or(bits, SeqCst);
        if bits & (STOP | KICK) != 0 && self.sleeping.load(SeqCst) {
            let _sleep = self.sleep.lock().unwrap_or_else(|e| e.into_inner());
            self.woken.notify_all();
        }
    }

    /// Waits until the raised lines differ from `seen`, a line is kicked or
    /// a stop is requested: a halted vCPU's wait, which the frontend decides
    /// ends.
    pub fn sleep(&self, seen: u64) {
        let mut sleep = self.sleep.lock().unwrap_or_else(|e| e.into_inner());
        self.sleeping.store(true, SeqCst);
        while self.pending() == seen && self.exit.load(SeqCst) & (STOP | KICK) == 0 {
            sleep = self.woken.wait(sleep).unwrap_or_else(|e| e.into_inner());
        }
        self.sleeping.store(false, SeqCst);
        self.exit.fetch_and(!KICK, SeqCst);
    }

    /// Raises or lowers interrupt `lines`. A raised line stays raised until
    /// it is lowered, normally by the interrupt controller it comes from,
    /// and leaves the vCPU's generated code for the dispatcher.
    pub fn set(&self, lines: u64, raised: bool) {
        if !raised {
            self.pending.fetch_and(!lines, SeqCst);
        } else if self.pending.fetch_or(lines, SeqCst) & lines != lines {
            self.request(KICK);
        }
    }

    pub fn pending(&self) -> u64 {
        self.pending.load(SeqCst)
    }

    /// Makes generated code leave at its next block for the dispatcher,
    /// which offers the raised lines to the frontend again.
    pub fn kick(&self) {
        self.request(KICK);
    }

    /// Raises `lines` once the host's counter reaches `at`, replacing any
    /// earlier setting; `None` cancels it.
    pub fn alarm(&self, at: Option<u64>, lines: u64) {
        let word = at.unwrap_or(u64::MAX);
        if self.alarm.at.load(SeqCst) == word && self.alarm.lines.load(SeqCst) == lines {
            return;
        }
        let mut set = self.alarm.set.lock().unwrap_or_else(|e| e.into_inner());
        (set.at, set.lines) = (at, lines);
        self.alarm.at.store(word, SeqCst);
        self.alarm.lines.store(lines, SeqCst);
        if at.is_some() && !set.running {
            set.running = true;
            let (alarm, signals) = (self.alarm.clone(), self.this.clone());
            std::thread::spawn(move || alarm.wait(&signals));
        }
        self.alarm.changed.notify_one();
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        let mut set = self.alarm.set.lock().unwrap_or_else(|e| e.into_inner());
        set.closed = true;
        self.alarm.changed.notify_one();
    }
}
