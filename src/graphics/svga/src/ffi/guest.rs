use crate::guest;

#[unsafe(no_mangle)]
pub extern "C" fn thufur_typed_uav_format(format: u32) -> u32 {
    thufur_driver_protocol::allocation::resource::typed_uav_format(format)
        .map_or(0, |f| f.shader_return())
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_surface_typeless(format: u32) -> bool {
    guest::typeless_format(format)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_surface_storage_format(format: u32) -> u32 {
    guest::device_storage_format(format)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_surface_gather_format(format: u32) -> bool {
    thufur_driver_protocol::allocation::resource::gather_format(format)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_uav_cast_storage(format: u32) -> bool {
    thufur_driver_protocol::allocation::resource::uav_cast_storage(format)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_surface_view_compatible(resource: u32, view: u32) -> bool {
    guest::view_compatible(resource, view)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_nv12_plane(view: u32) -> i32 {
    thufur_driver_protocol::allocation::resource::nv12_plane(view).map_or(-1, |plane| plane as i32)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_surface_copy_compatible(source: u32, target: u32) -> bool {
    thufur_driver_protocol::allocation::resource::copy_compatible(source, target)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_point_state_defaults() -> guest::PointState {
    guest::PointState::default()
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_line_state_valid(state: guest::LineState) -> bool {
    state.valid()
}
#[unsafe(no_mangle)]
pub extern "C" fn thufur_line_state_expanded(state: guest::LineState) -> bool {
    state.expanded()
}

/// # Safety
/// state borrows one complete initialized aligned PointState.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_point_state_valid(state: *const guest::PointState) -> bool {
    // SAFETY: One complete initialized point state as above, or null.
    unsafe { state.as_ref() }.is_some_and(guest::PointState::valid)
}
