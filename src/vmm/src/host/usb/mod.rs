//! A Mac's USB device given to a machine through AccessoryAccess, on macOS
//! 27 and later: the user assigns the device to the app, which hands this
//! process the accessory's XPC representation. The process opens the
//! accessory to an `IOUSBHostDevice`, which carries the default pipe and
//! the configuration, and opens the configuration's interfaces through the
//! legacy IOUSBLib, whose user client the app sandbox's USB rule allows.
//!
//! One thread per device runs the interfaces' run loop: it starts every
//! transfer and takes the interfaces' completions, so a guest's transfer
//! never waits on a vCPU, and the slow calls, selecting a configuration or
//! an alternate setting, run there too. The default pipe completes on the
//! device's own queue.
mod accessory;
mod iokit;
mod iousblib;
mod removal;
mod worker;

pub use accessory::Accessory;

use crate::device::usb::passthrough::Failure;
use iokit::IOReturn;

const SUCCESS: IOReturn = 0;
const NO_DEVICE: IOReturn = 0xe000_02c0_u32 as i32;
const NOT_READY: IOReturn = 0xe000_02d8_u32 as i32;
const NOT_ATTACHED: IOReturn = 0xe000_02d9_u32 as i32;
const UNDERRUN: IOReturn = 0xe000_02e7_u32 as i32;
const PIPE_STALLED: IOReturn = 0xe000_404f_u32 as i32;

/// What an IOKit failure means for the transfer.
fn failure(status: IOReturn) -> Failure {
    match status {
        PIPE_STALLED => Failure::Stall,
        NO_DEVICE | NOT_ATTACHED => Failure::Gone,
        _ => Failure::Error,
    }
}
