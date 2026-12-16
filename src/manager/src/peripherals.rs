use crate::{profile::Hardware, storage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Optical {
    pub image: Option<PathBuf>,
}

#[derive(Serialize)]
pub struct Peripherals {
    disks: Vec<Disk>,
    images: Vec<PathBuf>,
    floppies: Vec<PathBuf>,
}

#[derive(Serialize)]
struct Disk {
    device: String,
    image: Option<PathBuf>,
    removable: bool,
}

pub enum Operation {
    Query,
    Media {
        device: String,
        image: Option<PathBuf>,
    },
}

/// What a session's removable drives hold and offer.
pub(crate) struct Removable {
    /// The optical images the menu offers, the machine's and those
    /// inserted since.
    pub images: Vec<PathBuf>,
    pub optical: Option<PathBuf>,
    /// The floppy drive, which a machine has while its storage lists
    /// floppy images; the images the menu offers, the machine's and those
    /// inserted since; and the one in the drive.
    pub floppy_drive: Option<thufur_vmm_protocol::FloppyDrive>,
    pub floppies: Vec<PathBuf>,
    pub floppy: Option<PathBuf>,
    pub disk_ejected: bool,
    /// The Thufur Tools image the optical drive takes once automatic setup's
    /// disk ejects, whose installer the guest's first sign-in starts.
    pub tools_after_setup: Option<PathBuf>,
}

/// Records the media a saved state needs, each of the machine's own images
/// relative to the package.
pub(crate) fn record(
    hardware: &mut Hardware,
    package: &Path,
    removable: &Removable,
) -> Result<(), String> {
    let config = storage::read_config(package)?;
    let relative = |image: PathBuf, directory: &str, registered: Vec<&str>| {
        if let Ok(relative) = image.strip_prefix(package)
            && relative.parent() == Some(Path::new(directory))
            && relative
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| registered.contains(&name))
        {
            relative.to_path_buf()
        } else {
            image
        }
    };
    let optical = removable.optical.clone();
    let image =
        optical.map(|image| relative(image, "Images", config.storage.optical_images().collect()));
    hardware.optical = Some(Optical { image });
    hardware.removable_ejected = removable.disk_ejected;
    hardware.floppy = removable
        .floppy
        .clone()
        .map(|image| relative(image, "Floppies", config.storage.floppy_images().collect()));
    Ok(())
}

/// The hard disks in boot order and the removable drives of a machine on
/// the in-house VMM.
pub(crate) fn listed(disks: &[PathBuf], removable: &Removable) -> Peripherals {
    let drive = |device: String, image: Option<&Path>, removable| Disk {
        device,
        image: image.map(Path::to_path_buf),
        removable,
    };
    let disks = disks
        .iter()
        .enumerate()
        .map(|(index, disk)| drive(format!("disk{index}"), Some(disk), false));
    let floppy = removable
        .floppy_drive
        .map(|_| drive(FLOPPY.into(), removable.floppy.as_deref(), true));
    Peripherals {
        disks: disks
            .chain([drive(OPTICAL.into(), removable.optical.as_deref(), true)])
            .chain(floppy)
            .collect(),
        images: removable.images.clone(),
        floppies: removable.floppies.clone(),
    }
}

pub(crate) const OPTICAL: &str = "optical";
pub(crate) const FLOPPY: &str = "floppy";

/// Checks an image the manager is about to insert and returns its canonical path.
pub(crate) fn insertable(image: &Path) -> Result<PathBuf, String> {
    let image = std::fs::canonicalize(image).map_err(|e| e.to_string())?;
    storage::images::validate(&image)?;
    Ok(image)
}

/// Checks a floppy image the manager is about to put in `drive` and returns
/// its canonical path.
pub(crate) fn insertable_floppy(
    image: &Path,
    drive: thufur_vmm_protocol::FloppyDrive,
) -> Result<PathBuf, String> {
    let image = std::fs::canonicalize(image).map_err(|e| e.to_string())?;
    if !drive.takes(thufur_config::bundle::floppy_media(&image)?) {
        return Err("This floppy drive cannot read a disk of this size.".into());
    }
    Ok(image)
}
