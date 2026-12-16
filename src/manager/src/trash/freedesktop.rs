//! The freedesktop.org Trash: the home Trash takes what lies on its own
//! volume, and another volume keeps a `.Trash-$uid` at its top, since a
//! Trash never copies across volumes. Each item's `.trashinfo` is created
//! first, exclusively, which reserves its name, and the item is renamed
//! into `files` under that name.
use std::{
    fmt::Write as _,
    fs::{self, DirBuilder, OpenOptions},
    io::Write as _,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

pub(super) fn trash(path: &Path) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let path = std::path::absolute(path).map_err(text)?;
    let device = fs::symlink_metadata(&path).map_err(text)?.dev();
    let home = home()?;
    create(&home)?;
    let (trash, recorded) = if fs::metadata(&home).map_err(text)?.dev() == device {
        (home, path.clone())
    } else {
        let top = top(&path, device);
        let trash = top.join(format!(".Trash-{}", rustix::process::getuid().as_raw()));
        create(&trash).map_err(|_| "This volume has no Trash.".to_owned())?;
        let recorded = path.strip_prefix(&top).map_err(|e| e.to_string())?;
        (trash, recorded.to_owned())
    };
    let name = path.file_name().ok_or("The path has no name.")?;
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encoded(&recorded),
        now()?
    );
    for attempt in 1u32.. {
        let mut entry = name.to_owned();
        if attempt > 1 {
            entry.push(format!(".{attempt}"));
        }
        let mut record = trash.join("info").join(&entry);
        record.as_mut_os_string().push(".trashinfo");
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&record)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        };
        let moved = file
            .write_all(info.as_bytes())
            .and_then(|()| fs::rename(&path, trash.join("files").join(&entry)));
        return moved.map_err(|error| {
            let _ = fs::remove_file(&record);
            error.to_string()
        });
    }
    unreachable!()
}

/// `$XDG_DATA_HOME/Trash`, by default under `~/.local/share`.
fn home() -> Result<PathBuf, String> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("Trash"))
        .ok_or_else(|| "The home folder is unknown.".into())
}

/// Creates `trash` with its `files` and `info`, private to the user.
fn create(trash: &Path) -> Result<(), String> {
    let mut builder = DirBuilder::new();
    builder.recursive(true).mode(0o700);
    for part in ["files", "info"] {
        builder
            .create(trash.join(part))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The topmost folder above `path` still on `device`: its volume's top.
fn top(path: &Path, device: u64) -> PathBuf {
    let mut top = path.parent().unwrap_or(path);
    while let Some(parent) = top.parent()
        && fs::metadata(parent).is_ok_and(|metadata| metadata.dev() == device)
    {
        top = parent;
    }
    top.to_owned()
}

/// `path` percent-encoded as a URI path, as the specification asks.
fn encoded(path: &Path) -> String {
    let mut encoded = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// The local time as `YYYY-MM-DDThh:mm:ss`.
fn now() -> Result<String, String> {
    let fields = crate::config::host::local_time().ok_or("The local time is unknown.")?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        fields.tm_year + 1900,
        fields.tm_mon + 1,
        fields.tm_mday,
        fields.tm_hour,
        fields.tm_min,
        fields.tm_sec
    ))
}
