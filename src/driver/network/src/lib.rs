//! Thufur's NDIS 6 miniport for vmxnet3. The device logic is portable and
//! runs in the VMM's regressions; the NDIS boundary exists only on Windows.
#![cfg_attr(target_os = "windows", no_std)]
#[cfg(target_os = "windows")]
mod bindings;
pub mod device;
