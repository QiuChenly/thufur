use std::ffi::c_char;

#[unsafe(no_mangle)]
pub extern "C" fn thufur_stream_source() -> *const c_char {
    thufur_shader::metal::library::STREAM.as_ptr()
}
