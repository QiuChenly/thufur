use std::{io, ptr};

/// A mapping generated code runs from, unmapped when dropped.
pub struct Code {
    base: *mut u8,
    size: usize,
}

impl Code {
    pub fn new(size: usize) -> io::Result<Self> {
        // SAFETY: An anonymous mapping takes no pointers.
        let base = unsafe {
            libc::mmap(
                ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                super::CODE_FLAGS,
                -1,
                0,
            )
        };
        if base == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            base: base.cast(),
            size,
        })
    }

    pub fn base(&self) -> *mut u8 {
        self.base
    }
}

impl Drop for Code {
    fn drop(&mut self) {
        // SAFETY: The mapping is this one's, and nothing runs from it once
        // it is dropped.
        unsafe { libc::munmap(self.base.cast(), self.size) };
    }
}
