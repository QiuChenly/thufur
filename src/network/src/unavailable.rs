//! A host that cannot bridge yet: it offers no interface and starts no bridge.
use super::Bridged;
use std::path::Path;
use uuid::Uuid;

pub fn interfaces() -> Vec<String> {
    Vec::new()
}

pub fn automatic() -> Option<String> {
    None
}

pub enum Bridge {}

impl Bridged for Bridge {
    fn start(
        _interface: Option<&str>,
        _id: &Uuid,
        _local: &Path,
        _peer: &Path,
    ) -> Result<Self, String> {
        Err("This host cannot bridge a virtual machine's network.".into())
    }

    fn mac(&self) -> [u8; 6] {
        match *self {}
    }

    fn on_link(&self, _report: impl Fn(bool) + Send + 'static) {
        match *self {}
    }
}
