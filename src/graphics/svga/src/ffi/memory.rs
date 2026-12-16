use crate::memory::{self};

#[unsafe(no_mangle)]
pub extern "C" fn thufur_working_set_bytes() -> u64 {
    memory::WORKING_SET_BYTES
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_transient_bytes() -> u64 {
    memory::TRANSIENT_BYTES
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_resource_fits(
    budget: u64,
    resident: u64,
    replaced: u64,
    bytes: u64,
) -> bool {
    memory::resource_fits(budget, resident, replaced, bytes)
}
