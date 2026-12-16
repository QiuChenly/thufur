//! Linux: the C library's stub resolver, `res_query`, on a thread of its
//! own per lookup, which signals a socket the caller polls once it has the
//! whole answer. With systemd-resolved behind `/etc/resolv.conf`, that
//! carries split DNS, VPN resolvers and `/etc/hosts`.
use super::{Record, Results};
use std::{
    ffi::{CString, c_char, c_int},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::net::UnixStream,
    },
    sync::mpsc::{self, Receiver},
    thread,
};

const HOST_NOT_FOUND: c_int = 1;
const NO_DATA: c_int = 4;

unsafe extern "C" {
    fn res_query(
        name: *const c_char,
        class: c_int,
        kind: c_int,
        answer: *mut u8,
        length: c_int,
    ) -> c_int;
    fn __h_errno_location() -> *mut c_int;
}

pub struct Lookup {
    signal: UnixStream,
    answer: Receiver<Results>,
    results: Results,
}

impl Lookup {
    /// Asks for the `kind` records of class `class` at `name`, escaped as
    /// the resolver writes names.
    pub fn start(name: &str, kind: u16, class: u16) -> io::Result<Self> {
        let name = CString::new(name).map_err(|_| io::ErrorKind::InvalidInput)?;
        let (signal, done) = UnixStream::pair()?;
        signal.set_nonblocking(true)?;
        let (send, answer) = mpsc::channel();
        thread::Builder::new()
            .name("resolver".into())
            .spawn(move || {
                let _ = send.send(query(&name, kind, class));
                let _ = (&done).write_all(&[0]);
            })?;
        Ok(Self {
            signal,
            answer,
            results: Results::default(),
        })
    }

    /// The socket that becomes readable as the resolver answers.
    pub fn fd(&self) -> RawFd {
        self.signal.as_raw_fd()
    }

    /// Takes the answer if it came, without blocking.
    pub fn read(&mut self) -> &Results {
        if let Ok(results) = self.answer.try_recv() {
            self.results = results;
            let _ = (&self.signal).read(&mut [0]);
        }
        &self.results
    }
}

fn query(name: &CString, kind: u16, class: u16) -> Results {
    let mut answer = vec![0u8; usize::from(u16::MAX)];
    // SAFETY: The name is NUL-terminated and the buffer holds `length`
    // bytes; glibc and musl keep the resolver's state per thread.
    let length = unsafe {
        res_query(
            name.as_ptr(),
            class.into(),
            kind.into(),
            answer.as_mut_ptr(),
            answer.len() as c_int,
        )
    };
    let Ok(length) = usize::try_from(length) else {
        // SAFETY: The location is this thread's.
        let error = unsafe { *__h_errno_location() };
        return match error {
            HOST_NOT_FOUND | NO_DATA => Results {
                negative: Some(false),
                ..Results::default()
            },
            _ => Results {
                failed: true,
                ..Results::default()
            },
        };
    };
    match records(&answer[..length.min(answer.len())]) {
        Some(records) if records.is_empty() => Results {
            negative: Some(false),
            ..Results::default()
        },
        Some(records) => Results {
            records,
            ..Results::default()
        },
        None => Results {
            failed: true,
            ..Results::default()
        },
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]))
}

/// The answer section of a response.
fn records(message: &[u8]) -> Option<Vec<Record>> {
    let questions = word(message, 4)?;
    let answers = word(message, 6)?;
    let mut at = 12;
    for _ in 0..questions {
        at = name(message, at, &mut Vec::new())? + 4;
    }
    let mut records = Vec::new();
    for _ in 0..answers {
        let mut wire = Vec::new();
        at = name(message, at, &mut wire)?;
        let kind = word(message, at)?;
        let class = word(message, at + 2)?;
        let ttl = u32::from(word(message, at + 4)?) << 16 | u32::from(word(message, at + 6)?);
        let length = usize::from(word(message, at + 8)?);
        let start = at + 10;
        at = start + length;
        let data = message.get(start..at)?;
        records.push(Record {
            name: escaped(&wire),
            kind,
            class,
            ttl,
            data: expanded(message, kind, start, data)?,
        });
    }
    Some(records)
}

/// Reads the name at `at`, appending it uncompressed in wire form to `wire`,
/// and returns where the record goes on.
fn name(message: &[u8], mut at: usize, wire: &mut Vec<u8>) -> Option<usize> {
    let mut after = None;
    // Each pointer must lead back, so a message cannot loop.
    let mut limit = at;
    loop {
        let length = *message.get(at)?;
        match length {
            0 => {
                wire.push(0);
                return Some(after.unwrap_or(at + 1));
            }
            0xc0.. => {
                let target = usize::from(word(message, at)? & 0x3fff);
                if target >= limit {
                    return None;
                }
                after.get_or_insert(at + 2);
                (at, limit) = (target, target);
            }
            64.. => return None,
            _ => {
                let label = message.get(at..at + 1 + usize::from(length))?;
                wire.extend_from_slice(label);
                if wire.len() > 255 {
                    return None;
                }
                at += label.len();
            }
        }
    }
}

/// The record's data with the names RFC 1035's types may compress written
/// out, as the guest cannot follow pointers into a message it never sees.
fn expanded(message: &[u8], kind: u16, start: usize, data: &[u8]) -> Option<Vec<u8>> {
    // The names lead the data, after a fixed part, and the rest is copied.
    let (lead, names) = match kind {
        2 | 5 | 7 | 8 | 9 | 12 => (0, 1),
        6 | 14 => (0, 2),
        15 => (2, 1),
        _ => return Some(data.to_vec()),
    };
    let end = start + data.len();
    let mut out = data.get(..lead)?.to_vec();
    let mut at = start + lead;
    for _ in 0..names {
        at = name(message, at, &mut out)?;
    }
    out.extend_from_slice(message.get(at..end)?);
    Some(out)
}

/// A wire-form name in the resolver's escaped presentation form.
fn escaped(wire: &[u8]) -> String {
    let mut name = String::new();
    let mut at = 0;
    while let Some(&length) = wire.get(at).filter(|&&length| length != 0) {
        for &byte in &wire[at + 1..at + 1 + usize::from(length)] {
            match byte {
                b'.' | b'\\' => {
                    name.push('\\');
                    name.push(byte.into());
                }
                0x21..0x7f => name.push(byte.into()),
                _ => name.push_str(&format!("\\{byte:03}")),
            }
        }
        name.push('.');
        at += 1 + usize::from(length);
    }
    if name.is_empty() {
        name.push('.');
    }
    name
}
