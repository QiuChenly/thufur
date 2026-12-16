use std::slice;
use thufur_shader::structure::Structure;

/// # Safety
/// The structure is live and immutable; instances borrows count aligned uint2s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_shader_structure_linkage(
    structure: *const Structure,
    instances: *const [u32; 2],
    count: u32,
) -> bool {
    if structure.is_null()
        || count as usize > thufur_shader::bytecode::CLASS_INSTANCES
        || count != 0 && instances.is_null()
    {
        return false;
    }
    // SAFETY: The decoder lends the bounded records and the live structure.
    unsafe {
        (*structure).linkage_valid(if count == 0 {
            &[]
        } else {
            slice::from_raw_parts(instances, count as usize)
        })
    }
}

/// # Safety
/// data borrows bytes readable shader bytes. Release the returned handle once
/// through thufur_shader_structure_destroy; do not access it concurrently.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_shader_structure_create(
    data: *const u8,
    bytes: usize,
    stage: u32,
) -> *mut Structure {
    let Some(input) = super::shader::input(data, bytes) else {
        return std::ptr::null_mut();
    };
    // SAFETY: The caller supplies the checked borrowed input extent.
    match Structure::new(unsafe { &*input }, stage) {
        Ok(structure) => Box::into_raw(Box::new(structure)),
        // The backend reports the rejection.
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// structure is null or an unreleased handle from thufur_shader_structure_create.
/// No call may still borrow it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_shader_structure_destroy(structure: *mut Structure) {
    if !structure.is_null() {
        // SAFETY: Consume the unique allocation returned by create.
        drop(unsafe { Box::from_raw(structure) });
    }
}

/// # Safety
/// The structure is a live immutable structure throughout the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_shader_tessellation_phase(
    structure: *const Structure,
    index: u32,
) -> u32 {
    // SAFETY: The caller lends the live, immutable structure.
    unsafe { structure.as_ref() }.map_or(0, |structure| structure.tessellation_phase(index))
}
