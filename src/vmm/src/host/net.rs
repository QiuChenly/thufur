//! Networks the guest's adapter connects to. An adapter exchanges only
//! Ethernet frames with a [`Backend`], so backends are interchangeable: the
//! user network, or a socket to the app's bridge.
pub mod capture;
mod dns;
mod names;
pub mod packet;
pub mod socket;
pub mod traffic;
pub mod user;

/// Takes the frames an adapter sends.
pub trait Backend: Send + Sync {
    fn send(&self, frame: Vec<u8>);
}

/// A session-owned link whose guest endpoint changes on every reset.
pub trait Direct: Backend {
    /// The host assigns this MAC before the guest probes its PCI adapter.
    fn mac(&self) -> [u8; 6];
    /// Only a weak reference may cross back from the backend to the adapter.
    fn connect(&self, adapter: std::sync::Weak<dyn Adapter>);
    /// Register the guest's link state handler for automatic interface changes.
    fn on_link(&self, report: Box<dyn Fn(bool) + Send>);
}

/// Takes frames for the guest; it may drop them when the guest supplies no
/// buffers, as a full receive ring on hardware does.
pub trait Adapter: Send + Sync {
    fn receive(&self, frame: &[u8]);
}
