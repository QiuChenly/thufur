//! Count frames at the adapter boundary for every kind of host network.
use super::{Adapter, Backend};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
pub struct Traffic {
    received: AtomicU64,
    sent: AtomicU64,
}

impl Traffic {
    /// Sample both directions without holding a lock on the data path.
    pub fn totals(&self) -> (u64, u64) {
        (
            self.received.load(Ordering::Relaxed),
            self.sent.load(Ordering::Relaxed),
        )
    }

    /// Connect the host network to a counted guest endpoint.
    pub fn incoming(self: &Arc<Self>, adapter: Weak<dyn Adapter>) -> Arc<dyn Adapter> {
        Arc::new(Incoming {
            adapter,
            traffic: Arc::clone(self),
        })
    }

    /// Keep the receiving endpoint alive while the guest can send frames.
    pub fn outgoing(
        self: &Arc<Self>,
        backend: Arc<dyn Backend>,
        incoming: Arc<dyn Adapter>,
    ) -> Arc<dyn Backend> {
        Arc::new(Outgoing {
            backend,
            _incoming: incoming,
            traffic: Arc::clone(self),
        })
    }
}

struct Incoming {
    adapter: Weak<dyn Adapter>,
    traffic: Arc<Traffic>,
}

impl Adapter for Incoming {
    /// Frames arriving after a guest reset has retired the endpoint do not count.
    fn receive(&self, frame: &[u8]) {
        if let Some(adapter) = self.adapter.upgrade() {
            self.traffic
                .received
                .fetch_add(frame.len() as u64, Ordering::Relaxed);
            adapter.receive(frame);
        }
    }
}

struct Outgoing {
    backend: Arc<dyn Backend>,
    _incoming: Arc<dyn Adapter>,
    traffic: Arc<Traffic>,
}

impl Backend for Outgoing {
    /// Account for the guest's frame before handing its existing buffer to the backend.
    fn send(&self, frame: Vec<u8>) {
        self.traffic
            .sent
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        self.backend.send(frame);
    }
}
