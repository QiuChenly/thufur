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
    sync::OnceLock,
    time::Duration,
};

type Launch = extern "C" fn(i32, i32, i32, bool) -> i32;
static LAUNCH: OnceLock<(Launch, bool)> = OnceLock::new();

/// Only the local app registers its callback, after its service accepts the signed client.
#[unsafe(no_mangle)]
pub extern "C" fn thufur_register_launcher(launch: Launch, usb: bool) {
    let _ = LAUNCH.set((launch, usb));
}

/// Keep the normal process and bridge paths intact for an unregistered app.
pub(super) fn enabled(bridged: bool) -> bool {
    LAUNCH.get().is_some_and(|(_, usb)| bridged || *usb)
}

pub(in crate::session) struct Worker {
    pub(super) pid: u32,
    lifetime: UnixStream,
    exit: Option<ExitStatus>,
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
    pub(super) fn start(control: &UnixStream, translate: bool) -> io::Result<(Self, UnixStream)> {
        let (launch, _) = LAUNCH
            .get()
            .ok_or_else(|| io::Error::other("Missing VMM launcher"))?;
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
