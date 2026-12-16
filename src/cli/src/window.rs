//! The window `thufur run` shows a machine in: the
//! primary head's picture, and the keyboard, pointer and wheel as the guest's
//! USB keyboard and tablet. Each host has its own implementation; macOS has
//! Cocoa's, the others winit's.
#[cfg(target_os = "macos")]
mod cocoa;
#[cfg(not(target_os = "macos"))]
mod winit;

#[cfg(not(target_os = "macos"))]
pub use self::winit::{pointer, refresh, run, show, stop};
#[cfg(target_os = "macos")]
pub use cocoa::{pointer, refresh, run, show, stop};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering},
    mpsc::Sender,
};
use thufur_vmm_protocol::{Envelope, Request};

/// Request identities the window uses, apart from the monitor's.
const IDENTITY: u64 = 1 << 63;

pub struct Input {
    requests: Mutex<Sender<Envelope>>,
    next: AtomicU64,
    closes: AtomicU32,
    /// Where the window's focus goes: the Thufur Tools session.
    pub focused: OnceLock<Box<dyn Fn(bool) + Send + Sync>>,
}

impl Input {
    pub fn new(requests: Sender<Envelope>) -> Self {
        Self {
            requests: Mutex::new(requests),
            next: AtomicU64::new(IDENTITY),
            closes: AtomicU32::new(0),
            focused: OnceLock::new(),
        }
    }

    fn send(&self, request: Request) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let _ = self.requests.lock().unwrap().send(Envelope { id, request });
    }

    /// Sends a macOS key code's key.
    #[cfg(target_os = "macos")]
    fn key(&self, code: u16, down: bool) {
        if let Some(usage) = thufur_config::keys::usage(code) {
            self.usage(usage, down);
        }
    }

    /// Sends the key of a USB HID keyboard usage.
    fn usage(&self, usage: u8, down: bool) {
        self.send(Request::Key { usage, down });
    }

    fn pointer(&self, x: u16, y: u16, buttons: u8) {
        self.send(Request::Pointer { x, y, buttons });
    }

    fn scroll(&self, vertical: i8, horizontal: i8) {
        self.send(Request::Scroll {
            vertical,
            horizontal,
        });
    }

    /// Gives the guest its initial display size in pixels, at the main
    /// screen's refresh.
    pub fn viewport(&self, width: u32, height: u32) {
        self.send(Request::Viewport {
            head: 0,
            width,
            height,
            refresh_mhz: refresh(),
        });
    }

    /// Leaves the guest's pointer out of the pictures, since the window
    /// shows it as the host's.
    pub fn takes_pointer(&self) {
        self.send(Request::HostPointer(true));
    }

    fn focus(&self, focused: bool) {
        if let Some(focus) = self.focused.get() {
            focus(focused);
        }
    }

    /// Presses the power button the first time and ends the machine after.
    fn close(&self) {
        match self.closes.fetch_add(1, Ordering::Relaxed) {
            0 => self.send(Request::PowerButton),
            _ => self.send(Request::Quit),
        }
    }
}

pub fn owns(id: u64) -> bool {
    id & IDENTITY != 0
}
