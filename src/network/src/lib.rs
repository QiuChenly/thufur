//! The host's own networks a guest's adapter can join, which the app and the
//! command line both start: a bridge to one of the host's interfaces, as
//! [`Bridged`] says. Each relays Ethernet frames as datagrams to the VMM's
//! socket, the VMM's `Bridge` backend. Thufur's user network is not here: it
//! is the VMM's own, and needs nothing from the host's system. A host's
//! module gives its `Bridge`, the interfaces it can bridge to and the one an
//! automatic bridge starts on: on macOS, through vmnet; on Linux, a TAP
//! device on one of the host's bridges; other hosts cannot bridge yet.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unavailable;

#[cfg(target_os = "linux")]
pub use linux::{Bridge, automatic, interfaces};
#[cfg(target_os = "macos")]
pub use macos::{Bridge, automatic, interfaces};
use std::path::Path;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use unavailable::{Bridge, automatic, interfaces};
use uuid::Uuid;

/// A guest's adapter bridged to one of the host's interfaces until dropped.
pub trait Bridged: Sized {
    /// Bridges the machine `id` to `interface`, or to the interface the
    /// host's network services lead to and after it as they change,
    /// exchanging frames between the socket it binds at `local` and the
    /// VMM's at `peer`.
    fn start(interface: Option<&str>, id: &Uuid, local: &Path, peer: &Path)
    -> Result<Self, String>;
    /// The address the guest's adapter must use.
    fn mac(&self) -> [u8; 6];
    /// Tells `report` whether the guest's cable is in from now on, as an
    /// automatic bridge's link goes and comes back; a cable out now is
    /// reported at once.
    fn on_link(&self, report: impl Fn(bool) + Send + 'static);
}
