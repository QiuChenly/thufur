//! The host, reached from a one-off agent of the installing process, which
//! restarts the machine with a firmware setting changed.
use super::super::{carrier::Carrier, power, system};
use crate::{
    Agent, Desktop,
    protocol::{
        AGENT_VERSION,
        message::{Capability, Feature, FirmwareSetting, Item, Offer, Outcome, Power},
    },
    runtime::Shared,
};
use std::{
    io::Read,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

/// How long the host has to connect and allow the request, and then to
/// answer it.
const HOST: Duration = Duration::from_secs(30);

/// The host, connected over the carrier from a one-off agent of this
/// process, which allows the firmware restart.
pub(super) struct Host {
    shared: Arc<Shared<Request>>,
    carrier: Arc<Carrier>,
    events: mpsc::Receiver<Heard>,
}

impl Host {
    /// Connects to the host and hears what it allows; none when no host that
    /// can change the firmware answers in time. A host still holding the
    /// agent this process replaced takes the new Hello for a second one and
    /// replugs the carrier, so it connects again until the host answers.
    pub(super) fn connect() -> Option<Self> {
        let deadline = Instant::now() + HOST;
        while Instant::now() < deadline {
            let Some(carrier) = Carrier::open() else {
                thread::sleep(Duration::from_millis(250));
                continue;
            };
            let (sender, events) = mpsc::channel();
            let capabilities = [Feature::POWER, Feature::FIRMWARE]
                .map(|feature| Capability {
                    feature,
                    version: 1,
                })
                .to_vec();
            let agent = Agent::new(
                Request(sender.clone()),
                &system::product(),
                AGENT_VERSION,
                capabilities,
            );
            let host = Self {
                shared: Shared::new(agent),
                carrier: Arc::new(carrier),
                events,
            };
            {
                let (shared, carrier) = (Arc::clone(&host.shared), Arc::clone(&host.carrier));
                thread::spawn(move || {
                    shared.epoch(carrier);
                    let _ = sender.send(Heard::Gone);
                });
            }
            let wait = deadline.saturating_duration_since(Instant::now());
            if let Ok(Heard::Allowed(allowed)) = host.events.recv_timeout(wait) {
                return allowed.then_some(host);
            }
        }
        None
    }

    /// Asks the host to shut the machine down and start it again with
    /// `setting`, and shuts Windows down when it answers.
    pub(super) fn restart(self, setting: FirmwareSetting) -> bool {
        let answered = self.shared.with(|agent| agent.firmware_restart(setting))
            && self.events.recv_timeout(HOST) == Ok(Heard::PowerOff);
        if answered {
            power::shut_down(false);
        }
        answered
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        crate::runtime::Carrier::close(&*self.carrier);
    }
}

#[derive(Debug, Eq, PartialEq)]
enum Heard {
    /// The host allowed the features, the request among them or not.
    Allowed(bool),
    PowerOff,
    /// The carrier left.
    Gone,
}

/// The desktop of [`Host::connect`]'s one-off agent, which hears only what
/// the request needs.
struct Request(mpsc::Sender<Heard>);

impl Desktop for Request {
    fn allowed(&mut self, allowed: &[Capability]) {
        let allows = |feature| allowed.iter().any(|c| c.feature == feature);
        let _ = self.0.send(Heard::Allowed(
            allows(Feature::FIRMWARE) && allows(Feature::POWER),
        ));
    }

    fn disconnected(&mut self) {}

    fn host_offer(&mut self, _offer: &Offer) {}

    fn open(&mut self, _offer: u32, _item: Item) -> Option<Box<dyn Read + Send>> {
        None
    }

    fn power(&mut self, power: Power) {
        if power == Power::Off {
            let _ = self.0.send(Heard::PowerOff);
        }
    }

    fn fetched(&mut self, _stream: crate::protocol::StreamId, _outcome: Outcome) {}
}
