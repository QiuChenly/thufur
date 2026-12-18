//! Sessions on the in-house VMM: the manager describes the machine over
//! `thufur-vmm-protocol`, turns the session's actions into requests and
//! follows the machine's events.
use super::{
    Action, AssignedPort, Status, Usb,
    queue::Commands,
    state::{SessionState, UsbDevice},
};
use crate::{
    Resources,
    config::{Config, Protocol},
    display::Display,
    input::Event,
    logs::{Archive, Tail},
    peripherals, profile, ves,
};
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use thufur_guest::protocol::message::FirmwareSetting;
use thufur_vmm_protocol::{self as protocol, Envelope, Exit, Request, Severity};

/// What a request may take before the VMM is considered stuck; saving a
/// large machine is the slowest.
const ANSWER: Duration = Duration::from_secs(180);
/// How often a request that waits for its answer looks for a force stop.
const LOOK: Duration = Duration::from_millis(50);
/// What a request returns once the user forces a stop while it waits.
const FORCED: &str = "The machine was forced to stop.";

#[cfg(target_os = "macos")]
mod launcher;

pub(super) type Launch = extern "C" fn(i32, i32, i32, bool) -> i32;

/// The same decision governs both host device ownership and spawning.
pub(super) fn system_launcher(bridged: bool) -> Option<Launch> {
    #[cfg(target_os = "macos")]
    return launcher::selected(bridged);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bridged;
        None
    }
}

pub(super) enum Child {
    Local(std::process::Child),
    #[cfg(target_os = "macos")]
    System(launcher::Worker),
}

impl Child {
    /// Report the actual VMM pid to the window and USB lifecycle observers.
    pub(super) fn id(&self) -> u32 {
        match self {
            Self::Local(child) => child.id(),
            #[cfg(target_os = "macos")]
            Self::System(worker) => worker.pid,
        }
    }

    /// Give the console the capability of this particular worker.
    pub(super) fn system(&self) -> bool {
        match self {
            Self::Local(_) => false,
            #[cfg(target_os = "macos")]
            Self::System(_) => true,
        }
    }

    /// Observe termination without blocking the manager's command loop.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Local(child) => child.try_wait(),
            #[cfg(target_os = "macos")]
            Self::System(worker) => worker.status(false),
        }
    }

    /// Do not release machine storage while a worker is still exiting.
    fn wait(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.wait().map(drop),
            #[cfg(target_os = "macos")]
            Self::System(worker) => worker.status(true).map(drop),
        }
    }

    /// Force stop is scoped to this session's original process.
    fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.kill(),
            #[cfg(target_os = "macos")]
            Self::System(worker) => worker.stop(),
        }
    }
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(25));
    }
    child.kill().map_err(|e| e.to_string())?;
    child.wait().map_err(|e| e.to_string())?;
    Ok(())
}

/// The machine `config` and `hardware` describe, on the files given, its
/// network on `bridge` if any, else on the user network with `ports`.
pub(super) fn machine(
    config: &Config,
    hardware: &profile::Hardware,
    ports: &[AssignedPort],
    bridge: Option<protocol::NetworkBackend>,
    files: thufur_config::machine::Files,
) -> protocol::Machine {
    let backend = bridge.unwrap_or_else(|| protocol::NetworkBackend::User {
        forwards: ports
            .iter()
            .map(|port| protocol::Forward {
                protocol: match port.protocol {
                    Protocol::Tcp => protocol::Protocol::Tcp,
                    Protocol::Udp => protocol::Protocol::Udp,
                },
                host: port.host_port,
                guest: port.guest_port,
            })
            .collect(),
    });
    thufur_config::machine::machine(
        config,
        hardware.graphics.as_ref().map(|graphics| graphics.memory),
        // Older PC saves could carry an unused Thufur identity beside SVGA II.
        if hardware.svga3 {
            hardware.identity
        } else {
            protocol::Identity::Vmware
        },
        hardware.battery,
        backend,
        files,
    )
}

/// Starts the VMM on `start`, its control socket on standard input, on the
/// translator if `translate`.
pub(super) fn spawn(
    resources: &Resources,
    runtime: &Path,
    start: &protocol::Start,
    translate: bool,
    config: &Config,
    launch: Option<Launch>,
) -> Result<(Child, UnixStream, Tail), String> {
    let (socket, peer) = UnixStream::pair().map_err(|e| e.to_string())?;
    // No host interface name is encoded into a file path or a saved device.
    if launch.is_some() {
        let interface = (config.network.enabled
            && config.network.mode == crate::config::NetworkMode::Bridged)
            .then(|| config.network.interface.as_deref().unwrap_or_default());
        protocol::send(&socket, &(*config.id.as_bytes(), interface)).map_err(|e| e.to_string())?;
    }
    protocol::send(&socket, &protocol::VERSION).map_err(|e| e.to_string())?;
    protocol::send(&socket, start).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    if let Some(launch) = launch {
        let (worker, log) =
            launcher::Worker::start(launch, &peer, translate).map_err(|e| e.to_string())?;
        return Ok((Child::System(worker), socket, Tail::follow(log)));
    }
    let mut child = Command::new(&resources.vmm)
        .args(["vm", "--control", "0"])
        .args(translate.then_some("--translate"))
        .current_dir(runtime)
        .env("TMPDIR", runtime.join("tmp"))
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(peer)))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start the bundled VMM: {e}"))?;
    let log = Tail::follow(child.stderr.take().unwrap());
    Ok((Child::Local(child), socket, log))
}

struct Connection {
    socket: UnixStream,
    events: mpsc::Receiver<protocol::Event>,
    reader: Option<JoinHandle<()>>,
    next: u64,
    /// Events that arrived while a request waited for its answer.
    pending: Vec<protocol::Event>,
    log: Archive,
    /// The session's commands, whose force stop ends a request a stuck VMM
    /// never answers.
    commands: Arc<Commands>,
}

impl Connection {
    fn new(socket: UnixStream, log: Archive, commands: Arc<Commands>) -> Result<Self, String> {
        let reader = socket.try_clone().map_err(|e| e.to_string())?;
        let (sender, events) = mpsc::channel();
        // Each event, and the VMM's end, wakes the session's loop.
        let waker = Arc::clone(&commands);
        let reader = thread::spawn(move || {
            while let Ok(Some(event)) = protocol::receive(&reader) {
                if sender.send(event).is_err() {
                    break;
                }
                waker.wake();
            }
            waker.wake();
        });
        Ok(Self {
            socket,
            events,
            reader: Some(reader),
            next: 0,
            pending: Vec::new(),
            log,
            commands,
        })
    }

    /// Sends `request` without waiting; a rejection is logged. A VMM that
    /// has gone, as one whose guest powered off while the window still sent
    /// input, loses it: the session reads its exit next, which says how it
    /// ended, and a request waiting for an answer learns it stopped.
    fn send(&mut self, request: Request) -> Result<u64, String> {
        let id = self.next;
        self.next += 1;
        match protocol::send(&self.socket, &Envelope { id, request }) {
            Err(error)
                if !matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                ) =>
            {
                Err(format!("Cannot reach the VMM: {error}"))
            }
            _ => Ok(id),
        }
    }

    /// Sends `request` and waits for its answer, or for a force stop.
    fn request(&mut self, request: Request) -> Result<(), String> {
        self.request_for(request, ANSWER)
    }

    /// A console poll should never hold the session like a large state save.
    fn request_for(&mut self, request: Request, timeout: Duration) -> Result<(), String> {
        let id = self.send(request)?;
        let deadline = Instant::now() + timeout;
        loop {
            if self.commands.force_stop_pending() {
                return Err(FORCED.into());
            }
            let wait = deadline.saturating_duration_since(Instant::now()).min(LOOK);
            match self.events.recv_timeout(wait) {
                Ok(protocol::Event::Done { id: done, result }) if done == id => return result,
                Ok(event) => self.pending.push(event),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("The VMM did not answer in time.".into());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("The VMM stopped.".into());
                }
            }
        }
    }

    /// The VMM emits the ordered sample before acknowledging this request.
    fn network(&mut self, connected: Option<bool>) -> Result<super::NetworkStats, String> {
        let request = connected.map_or(Request::NetworkStats, Request::ConnectNetwork);
        self.request_for(request, Duration::from_secs(2))?;
        let index = self
            .pending
            .iter()
            .rposition(|event| matches!(event, protocol::Event::NetworkStats { .. }))
            .ok_or("The VMM did not return network status.")?;
        let protocol::Event::NetworkStats {
            received,
            sent,
            linked,
            connected,
        } = self.pending.remove(index)
        else {
            unreachable!("the sample was just located")
        };
        Ok(super::NetworkStats {
            received,
            sent,
            linked,
            connected,
        })
    }

    /// The events reported since the last call; rejected requests sent with
    /// [`Connection::send`] are logged instead.
    fn poll(&mut self) -> Vec<protocol::Event> {
        let mut events = std::mem::take(&mut self.pending);
        events.extend(self.events.try_iter());
        events.retain(|event| match event {
            protocol::Event::Done {
                result: Err(error), ..
            } => {
                // A request may cross the machine's end, which is no failure.
                if error != protocol::STOPPED {
                    let _ = self.log.record(Severity::Error, error, None);
                }
                false
            }
            protocol::Event::Done { .. } => false,
            _ => true,
        });
        events
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

mod supervise;
pub(super) use supervise::{Session, supervise};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_force_stop_ends_a_request_the_vmm_never_answers() {
        let root = std::env::temp_dir().join(format!("thufur-force-{}", std::process::id()));
        let log = crate::logs::Store::new(root.clone(), 1 << 20)
            .unwrap()
            .archive("test");
        let (ours, _vmm) = UnixStream::pair().unwrap();
        let commands = Arc::new(Commands::default());
        let mut connection = Connection::new(ours, log, Arc::clone(&commands)).unwrap();
        let stopper = {
            let commands = Arc::clone(&commands);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(100));
                commands.send(Action::ForceStop).unwrap();
            })
        };
        let started = Instant::now();
        assert_eq!(connection.request(Request::Reset), Err(FORCED.into()));
        assert!(started.elapsed() < Duration::from_secs(2));
        stopper.join().unwrap();
        commands.close();
        assert!(commands.force_stop_pending());
        drop(connection);
        let _ = fs::remove_dir_all(root);
    }
}
