use crate::transfer::{self, Plan};
use std::ffi::c_char;

/// # Safety
/// plan borrows one complete initialized, aligned host transfer plan.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_image_transfer_regions(
    plan: *const Plan,
    count: u32,
    width: u32,
    height: u32,
    depth: u32,
    unit: u32,
    bytes: usize,
) -> *const c_char {
    if plan.is_null() {
        return c"missing image transfer plan".as_ptr();
    }
    // SAFETY: The caller borrows one complete host-owned plan, without pixels.
    let plan = unsafe { &*plan };
    match transfer::image_transfer_regions(
        plan,
        count as usize,
        [width, height, depth],
        unit,
        bytes,
    ) {
        Ok(()) => std::ptr::null(),
        Err(reason) => reason.as_ptr(),
    }
}
