//! The display adapter's user-mode driver: its D3D9, D3D10/11 and D3D12 DDIs.
pub use thufur_driver_protocol as protocol;
#[cfg(any(target_os = "windows", test))]
mod batch;
#[cfg(target_os = "windows")]
mod bindings;
