//! Thufur's virtual machine monitor. The framework is execution backends
//! (`exec`), guest memory, device dispatch (`bus`), interrupt lines, the
//! virtual clock, the machine tree and saved state; `machine` runs boards
//! built from `device`, over disk images (`block`) and host services
//! (`host`); `control` serves the control protocol.
use std::fmt;

#[forbid(unsafe_code)]
pub mod block;
#[forbid(unsafe_code)]
pub mod bus;
pub mod clock;
#[forbid(unsafe_code)]
pub mod control;
pub mod device;
pub mod exec;
pub mod host;
#[forbid(unsafe_code)]
pub mod irq;
#[forbid(unsafe_code)]
pub mod machine;
#[forbid(unsafe_code)]
pub mod memory;
#[forbid(unsafe_code)]
pub mod reclaim;
#[forbid(unsafe_code)]
pub mod report;
#[forbid(unsafe_code)]
pub mod snapshot;
#[forbid(unsafe_code)]
pub mod timer;
#[forbid(unsafe_code)]
pub mod tree;

#[derive(Debug)]
pub enum Error {
    /// A hypervisor call failed with its return code.
    Hypervisor { call: &'static str, code: i32 },
    /// The machine was assembled inconsistently.
    Config(String),
    /// The guest used behavior the VMM does not implement.
    Guest(String),
    /// Saved state or guest memory could not be written or read back.
    State(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hypervisor { call, code } => write!(f, "{call} failed with {code:#x}"),
            Self::Config(message) | Self::Guest(message) | Self::State(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for Error {}
