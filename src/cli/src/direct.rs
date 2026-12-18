//! The installed local worker owns its host devices. No packet or USB data
//! travels through the process which launched it.
use std::{
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, Weak},
};
use thufur_network::{Bridge, Bridged};
use thufur_vmm::host::{
    file,
    net::{Adapter, Backend, Direct},
};
use thufur_vmm_protocol::{self as protocol, Device, NetworkBackend, Start};

const METAL: &str =
    "/Library/PrivilegedHelperTools/moe.zhs.thufur.local/libthufur_render_metal.dylib";
type Receiver = Arc<Mutex<Option<Weak<dyn Adapter>>>>;

struct Link {
    bridge: Bridge,
    receiver: Receiver,
}

impl Backend for Link {
    /// vmnet_write consumes the bytes before returning.
    fn send(&self, mut frame: Vec<u8>) {
        self.bridge.transmit(&mut frame);
    }
}

impl Direct for Link {
    /// The adapter must use the address assigned by vmnet.
    fn mac(&self) -> [u8; 6] {
        self.bridge.mac()
    }

    /// A guest reboot replaces only the receiving endpoint.
    fn connect(&self, adapter: Weak<dyn Adapter>) {
        *self.receiver.lock().unwrap() = Some(adapter);
    }

    /// Follow link changes on the same session as the guest's NIC.
    fn on_link(&self, report: Box<dyn Fn(bool) + Send>) {
        self.bridge.on_link(report);
    }
}

/// The launcher supplies numeric credentials independently of the guest description.
pub(super) fn initialize(stream: &UnixStream) -> Result<Option<Arc<dyn Direct>>, String> {
    if std::env::var_os("THUFUR_LOCAL_WORKER").is_none() {
        return Ok(None);
    }
    let number = |key| {
        std::env::var(key)
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&v| v > 0 && v < i32::MAX as u32)
            .ok_or_else(|| format!("Invalid {key}"))
    };
    file::set_owner(number("THUFUR_OWNER_UID")?, number("THUFUR_OWNER_GID")?)?;
    // This private preamble is only sent over the launcher's connected socket.
    // It precedes the regular VMM protocol and never enters a saved machine.
    let (id, interface): ([u8; 16], Option<String>) = protocol::receive(stream)
        .map_err(|e| e.to_string())?
        .ok_or("Missing host device options")?;
    let link = if let Some(name) = interface {
        let receiver: Receiver = Arc::default();
        let sink = Arc::clone(&receiver);
        let bridge = Bridge::direct(
            (!name.is_empty()).then_some(name.as_str()),
            id,
            move |frame| {
                let guest = sink.lock().unwrap().as_ref().and_then(Weak::upgrade);
                if let Some(guest) = guest {
                    guest.receive(frame);
                }
            },
        )?;
        Some(Arc::new(Link { bridge, receiver }) as Arc<dyn Direct>)
    } else {
        None
    };
    // Machine construction opens virtual disks, firmware and the TPM store.
    file::assume_owner();
    Ok(link)
}

/// A privileged instance never loads code from a path supplied by its client.
pub(super) fn prepare(mut start: Start, bridged: bool) -> Result<Start, String> {
    if !file::has_owner() {
        return Ok(start);
    }
    let mut links = 0;
    for device in &mut start.machine.devices {
        match device {
            Device::Display(display) | Device::NativeDisplay(display) => {
                display.backend = METAL.into()
            }
            Device::Network(_, network) => {
                if matches!(network.backend, NetworkBackend::Bridge { .. }) {
                    links += 1;
                }
                if network.capture.is_some() {
                    return Err("A managed worker cannot record network traffic.".into());
                }
            }
            _ => {}
        }
    }
    if links != usize::from(bridged) {
        return Err("The bridge does not match the machine.".into());
    }
    Ok(start)
}
