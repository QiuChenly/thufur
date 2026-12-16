//! The TPM 2.0 engine: libtpms in process, its permanent state in a file the
//! machine names, written in full and atomically whenever the TPM changes
//! it. libtpms keeps one TPM per process, which is one per VM here; the
//! engine holds it until dropped.
use crate::{Error, Result};
use std::{
    ffi::{CStr, c_char, c_int, c_uchar, c_void},
    fs,
    path::PathBuf,
    ptr,
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
};

const SUCCESS: u32 = 0;
const FAIL: u32 = 9;
/// No state yet: libtpms manufactures a new TPM.
const RETRY: u32 = 0x800;
const VERSION_2: c_int = 1;
const VOLATILE: c_int = 1 << 1;

#[repr(C)]
struct Callbacks {
    size: c_int,
    nvram_init: Option<extern "C" fn() -> u32>,
    load: Option<extern "C" fn(*mut *mut c_uchar, *mut u32, u32, *const c_char) -> u32>,
    store: Option<extern "C" fn(*const c_uchar, u32, u32, *const c_char) -> u32>,
    delete: Option<extern "C" fn(u32, *const c_char, c_uchar) -> u32>,
    io_init: Option<extern "C" fn() -> u32>,
    locality: Option<extern "C" fn(*mut u32, u32) -> u32>,
    presence: Option<extern "C" fn(*mut c_uchar, u32) -> u32>,
}

unsafe extern "C" {
    fn TPMLIB_ChooseTPMVersion(version: c_int) -> u32;
    fn TPMLIB_RegisterCallbacks(callbacks: *mut Callbacks) -> u32;
    fn TPMLIB_MainInit() -> u32;
    fn TPMLIB_Terminate();
    fn TPMLIB_Process(
        response: *mut *mut c_uchar,
        size: *mut u32,
        capacity: *mut u32,
        command: *mut c_uchar,
        len: u32,
    ) -> u32;
    fn TPMLIB_GetState(kind: c_int, buffer: *mut *mut c_uchar, len: *mut u32) -> u32;
    fn TPMLIB_SetState(kind: c_int, buffer: *const c_uchar, len: u32) -> u32;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

/// Where the running engine keeps its permanent state, which the callbacks
/// need; set while an engine exists.
static STATE: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The locality of the command being executed.
static LOCALITY: AtomicU8 = AtomicU8::new(0);

fn path(name: *const c_char) -> Option<PathBuf> {
    // SAFETY: libtpms passes a NUL-terminated name.
    let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?;
    // Only the permanent state is stored; libtpms names no other blob for a
    // TPM 2.0.
    let state = STATE.lock().unwrap().clone()?;
    (name == "permall").then_some(state)
}

extern "C" fn success() -> u32 {
    SUCCESS
}

extern "C" fn load(data: *mut *mut c_uchar, length: *mut u32, _: u32, name: *const c_char) -> u32 {
    let Some(path) = path(name) else { return FAIL };
    let Ok(contents) = fs::read(&path) else {
        return RETRY;
    };
    // SAFETY: libtpms frees the buffer with free; both outputs are valid.
    unsafe {
        let buffer = malloc(contents.len().max(1)).cast::<c_uchar>();
        if buffer.is_null() {
            return FAIL;
        }
        ptr::copy_nonoverlapping(contents.as_ptr(), buffer, contents.len());
        *data = buffer;
        *length = contents.len() as u32;
    }
    SUCCESS
}

extern "C" fn store(data: *const c_uchar, length: u32, _: u32, name: *const c_char) -> u32 {
    let Some(path) = path(name) else { return FAIL };
    // SAFETY: libtpms passes `length` readable bytes.
    let contents = unsafe { std::slice::from_raw_parts(data, length as usize) };
    let temporary = path.with_extension("new");
    let written = fs::File::create(&temporary).and_then(|mut file| {
        std::io::Write::write_all(&mut file, contents)?;
        file.sync_all()
    });
    // The folder holds the new name, which must survive a power loss too.
    let renamed = written
        .and_then(|()| fs::rename(&temporary, &path))
        .and_then(|()| {
            fs::File::open(path.parent().unwrap_or(std::path::Path::new(".")))?.sync_all()
        });
    match renamed {
        Ok(()) => SUCCESS,
        Err(_) => FAIL,
    }
}

extern "C" fn delete(_: u32, name: *const c_char, must_exist: c_uchar) -> u32 {
    let Some(path) = path(name) else { return FAIL };
    match fs::remove_file(path) {
        Ok(()) => SUCCESS,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && must_exist == 0 => SUCCESS,
        Err(_) => FAIL,
    }
}

extern "C" fn locality(modifier: *mut u32, _: u32) -> u32 {
    // SAFETY: libtpms passes a valid output.
    unsafe { *modifier = LOCALITY.load(Ordering::Relaxed).into() };
    SUCCESS
}

extern "C" fn presence(present: *mut c_uchar, _: u32) -> u32 {
    // SAFETY: libtpms passes a valid output.
    unsafe { *present = 0 };
    SUCCESS
}

fn check(call: &str, code: u32) -> Result<()> {
    if code == SUCCESS {
        Ok(())
    } else {
        Err(Error::Config(format!("{call} failed with {code:#x}")))
    }
}

pub struct Engine(());

impl Engine {
    /// Starts the TPM with its permanent state in `state`, manufacturing a
    /// new TPM when the file does not exist.
    pub fn start(state: PathBuf) -> Result<Self> {
        {
            let mut slot = STATE.lock().unwrap();
            if slot.is_some() {
                return Err(Error::Config(
                    "a TPM is already running in this process".into(),
                ));
            }
            *slot = Some(state);
        }
        let mut callbacks = Callbacks {
            size: size_of::<Callbacks>() as c_int,
            nvram_init: Some(success),
            load: Some(load),
            store: Some(store),
            delete: Some(delete),
            io_init: Some(success),
            locality: Some(locality),
            presence: Some(presence),
        };
        let engine = Self(());
        // SAFETY: libtpms copies the callbacks, which are valid for the
        // whole process.
        unsafe {
            check(
                "TPMLIB_ChooseTPMVersion",
                TPMLIB_ChooseTPMVersion(VERSION_2),
            )?;
            check(
                "TPMLIB_RegisterCallbacks",
                TPMLIB_RegisterCallbacks(&mut callbacks),
            )?;
            check("TPMLIB_MainInit", TPMLIB_MainInit())?;
        }
        Ok(engine)
    }

    pub fn execute(&self, locality: u8, command: &[u8]) -> Vec<u8> {
        LOCALITY.store(locality, Ordering::Relaxed);
        let mut command = command.to_vec();
        let (mut response, mut size, mut capacity) = (ptr::null_mut(), 0u32, 0u32);
        // SAFETY: libtpms allocates the response with malloc and reads
        // `command.len()` bytes of the command.
        unsafe {
            let code = TPMLIB_Process(
                &mut response,
                &mut size,
                &mut capacity,
                command.as_mut_ptr(),
                command.len() as u32,
            );
            if response.is_null() {
                return failure(code);
            }
            let bytes = std::slice::from_raw_parts(response, size as usize).to_vec();
            free(response.cast());
            if code == SUCCESS {
                bytes
            } else {
                failure(code)
            }
        }
    }

    /// The volatile state, for a saved VM.
    pub fn save(&self) -> Result<Vec<u8>> {
        let (mut buffer, mut len) = (ptr::null_mut(), 0u32);
        // SAFETY: libtpms allocates the buffer with malloc.
        unsafe {
            check(
                "TPMLIB_GetState",
                TPMLIB_GetState(VOLATILE, &mut buffer, &mut len),
            )?;
            let state = std::slice::from_raw_parts(buffer, len as usize).to_vec();
            free(buffer.cast());
            Ok(state)
        }
    }

    pub fn restore(&self, state: &[u8]) -> Result<()> {
        // SAFETY: libtpms reads `state.len()` bytes.
        unsafe {
            TPMLIB_Terminate();
            check(
                "TPMLIB_SetState",
                TPMLIB_SetState(VOLATILE, state.as_ptr(), state.len() as u32),
            )?;
            check("TPMLIB_MainInit", TPMLIB_MainInit())
        }
    }
}

/// A response header carrying only `code`, for a command the library
/// could not answer.
fn failure(code: u32) -> Vec<u8> {
    let mut response = vec![0x80, 0x01, 0, 0, 0, 10];
    response.extend(code.max(FAIL).to_be_bytes());
    response
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: The engine started the library, and nothing else uses it.
        unsafe { TPMLIB_Terminate() };
        *STATE.lock().unwrap() = None;
    }
}
