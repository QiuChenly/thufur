#[cfg(target_os = "macos")]
mod mdns;
#[cfg(not(target_os = "macos"))]
mod stub;

#[cfg(target_os = "macos")]
pub use mdns::Lookup;
#[cfg(not(target_os = "macos"))]
pub use stub::Lookup;

/// A record the resolver gave, its name in the resolver's escaped form and
/// its data in wire form.
pub struct Record {
    pub name: String,
    pub kind: u16,
    pub class: u16,
    pub ttl: u32,
    pub data: Vec<u8>,
}

/// What the resolver has said so far.
#[derive(Default)]
pub struct Results {
    /// The records, CNAMEs first as it follows them.
    pub records: Vec<Record>,
    /// The batch it is sending is not over.
    pub more: bool,
    /// A negative answer and whether the resolver reported a cache hit.
    pub negative: Option<bool>,
    pub failed: bool,
}
