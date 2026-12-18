//! The local app can register a verified, system-managed worker launcher.
//! Only lifecycle notifications use this channel. The control socket goes
//! straight to the VMM, just as it does for a child of the app.
use std::{
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::ExitStatusExt},
    },
    process::ExitStatus,
    sync::Mutex,
    time::Duration,
};

use super::Launch;

static LAUNCH: Mutex<(Option<Launch>, bool)> = Mutex::new((None, false));

/// Apply an authorization or USB preference change to future sessions.
#[unsafe(no_mangle)]
pub extern "C" fn thufur_register_launcher(launch: Option<Launch>, usb: bool) {
    *LAUNCH.lock().unwrap() = (launch, usb);
}

/// Snapshot the callback before preparing the session's network backend.
pub(super) fn selected(bridged: bool) -> Option<Launch> {
    let (launch, usb) = *LAUNCH.lock().unwrap();
    launch.filter(|_| bridged || usb)
}

pub(in crate::session) struct Worker {
    pub(super) pid: u32,
    lifetime: UnixStream,
    exit: Option<ExitStatus>,
}

/// Authorization and USB settings affect new sessions in the same app process.
#[test]
fn launcher_policy_changes_in_process() {
    /// The callback only marks the policy selected by this test.
    extern "C" fn launch(_: i32, _: i32, _: i32, _: bool) -> i32 {
        42
    }
    assert!(selected(true).is_none());
    thufur_register_launcher(Some(launch), false);
    assert!(selected(false).is_none());
    let bridged = selected(true).unwrap();
    thufur_register_launcher(Some(launch), true);
    assert!(selected(false).is_some());
    thufur_register_launcher(None, false);
    assert!(selected(true).is_none());
    assert!(selected(false).is_none());
    assert_eq!(bridged(0, 0, 0, false), 42);
}

/// An empty status channel means running only until the service closes it.
#[test]
fn system_worker_exit_and_cancellation_are_session_scoped() {
    let (lifetime, mut remote) = UnixStream::pair().unwrap();
    let mut worker = Worker {
        pid: 42,
        lifetime,
        exit: None,
    };
    assert!(worker.status(false).unwrap().is_none());
    worker.stop().unwrap();
    let mut byte = [0u8];
    remote.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [1]);
    remote.write_all(&[7]).unwrap();
    assert_eq!(worker.status(true).unwrap().unwrap().code(), Some(7));
    assert_eq!(worker.status(false).unwrap().unwrap().code(), Some(7));
    let (lifetime, remote) = UnixStream::pair().unwrap();
    let mut lost = Worker {
        pid: 43,
        lifetime,
        exit: None,
    };
    drop(remote);
    assert!(lost.status(false).is_err());
}

impl Worker {
    /// A dedicated endpoint per VM limits cancellation to the caller's own instance.
    pub(super) fn start(
        launch: Launch,
        control: &UnixStream,
        translate: bool,
    ) -> io::Result<(Self, UnixStream)> {
        let (lifetime, remote) = UnixStream::pair()?;
        let (log, stderr) = UnixStream::pair()?;
        let pid = launch(
            control.as_raw_fd(),
            stderr.as_raw_fd(),
            remote.as_raw_fd(),
            translate,
        );
        if pid <= 0 {
            return Err(io::Error::other(format!(
                "The system VMM launcher rejected the request ({pid})."
            )));
        }
        Ok((
            Self {
                pid: pid as u32,
                lifetime,
                exit: None,
            },
            log,
        ))
    }

    /// The service owns waitpid. A lost service must not look like a clean shutdown.
    pub(super) fn status(&mut self, wait: bool) -> io::Result<Option<ExitStatus>> {
        if self.exit.is_none() {
            self.lifetime.set_nonblocking(!wait)?;
            if wait {
                self.lifetime
                    .set_read_timeout(Some(Duration::from_secs(6)))?;
            }
            let mut code = [0u8];
            match self.lifetime.read_exact(&mut code) {
                Ok(()) => self.exit = Some(ExitStatus::from_raw(i32::from(code[0]) << 8)),
                Err(e) if !wait && e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        Ok(self.exit)
    }

    /// Only the service can signal its root child. No PID is accepted from the caller.
    pub(super) fn stop(&mut self) -> io::Result<()> {
        self.lifetime.write_all(&[1])
    }
}
