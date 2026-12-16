//! What passes between a virtio-fs device and the session serving the
//! shared folder it shows, each message as [`crate::send`] frames it. The
//! device keeps what FUSE keeps, node ids and handles, as paths below the
//! folder, and asks the session for each operation by path, one at a time;
//! every path is relative and `/`-separated, its first name an item's, and
//! `""` the folder's top, which only [`FileRequest::List`] names.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The shared folder's device and the session it asks; without one the
/// folder is empty.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SharedFolder {
    pub session: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FileRelay {
    Request {
        id: u32,
        request: FileRequest,
    },
    Answer {
        id: u32,
        answer: Result<FileReply, FileError>,
    },
}

/// The most bytes one read or write carries, well within a message.
pub const MAX_FILE_BYTES: u32 = 256 << 10;
/// The most entries one listing carries.
pub const MAX_ENTRIES: usize = 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FileRequest {
    Stat(String),
    /// A directory's entries, sorted by name, from the `from`th on.
    List {
        path: String,
        from: u32,
    },
    Read {
        path: String,
        offset: u64,
        length: u32,
    },
    /// Writes `bytes` at `offset` of an existing file, in place.
    Write {
        path: String,
        offset: u64,
        bytes: Vec<u8>,
    },
    /// Makes an empty file, or with `exclusive` false opens what is there.
    Create {
        path: String,
        exclusive: bool,
    },
    Resize {
        path: String,
        size: u64,
    },
    /// Sets the time a file or directory changed, in nanoseconds since the
    /// Unix epoch.
    Touch {
        path: String,
        modified: u64,
    },
    MakeDirectory(String),
    /// Removes a file.
    Remove(String),
    /// Removes an empty directory.
    RemoveDirectory(String),
    /// Renames within one item; `replace` lets it take the place of a file
    /// or empty directory at `to`, as POSIX renames do.
    Rename {
        from: String,
        to: String,
        replace: bool,
    },
    /// The volume holding `path`.
    Usage(String),
    /// Puts a file's bytes on the host's disk.
    Sync(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FileReply {
    Done,
    Entry(FileEntry),
    /// A listing's entries; `more` when entries follow them.
    Entries {
        entries: Vec<FileEntry>,
        more: bool,
    },
    Bytes(Vec<u8>),
    Usage(FileUsage),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FileEntry {
    /// Its last name.
    pub name: String,
    pub directory: bool,
    pub size: u64,
    /// Nanoseconds since the Unix epoch.
    pub modified: u64,
    /// The host's permission bits, without those for writing under a
    /// read-only item.
    pub mode: u16,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FileUsage {
    pub blocks: u64,
    pub free: u64,
    pub available: u64,
    pub block_size: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum FileError {
    NotFound,
    Exists,
    ReadOnly,
    NotEmpty,
    NotDirectory,
    IsDirectory,
    Invalid,
    NoSpace,
    Failed,
}
