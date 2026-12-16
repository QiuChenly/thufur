//! What the user removes goes to the Trash, where they can still recover it.
//! A host's module moves a path there: on macOS through the file manager,
//! elsewhere by the freedesktop.org Trash specification.
#[cfg(not(target_os = "macos"))]
mod freedesktop;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(not(target_os = "macos"))]
use freedesktop::trash;
#[cfg(target_os = "macos")]
use macos::trash;
use std::path::Path;

/// Moves `path` to the Trash, or deletes it when the manager keeps no Trash.
pub(crate) fn discard(resources: &crate::Resources, path: &Path) -> Result<(), String> {
    if !resources.trash {
        return if path.is_dir() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        }
        .map_err(|e| e.to_string());
    }
    trash(path)
}
