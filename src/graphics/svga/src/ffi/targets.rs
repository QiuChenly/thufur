use crate::targets::{self, COLOR_TARGETS, ColorTarget};

/// # Safety
/// colors points to one readable, aligned array of views.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_color_targets_valid(
    colors: *const [ColorTarget; COLOR_TARGETS],
) -> bool {
    // SAFETY: The caller lends one initialized array; null is refused.
    unsafe { colors.as_ref() }.is_some_and(targets::valid)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_color_write_mask(format: u32, mask: u32) -> u32 {
    targets::write_mask(format, mask)
}
