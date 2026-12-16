use clap::Subcommand;
use std::path::PathBuf;
use thufur_vmm::block::{
    self, Format, image,
    qcow2::{Layout, Qcow2},
};

#[derive(Subcommand)]
pub enum Command {
    /// Creates a qcow2 image.
    Create {
        path: PathBuf,
        /// Bytes, or K, M, G or T, rounded up to whole 512-byte sectors.
        #[arg(value_parser = size)]
        size: u64,
    },
    /// Grows a qcow2 image.
    Resize {
        path: PathBuf,
        /// Bytes, or K, M, G or T, rounded up to whole 512-byte sectors.
        #[arg(value_parser = size)]
        size: u64,
    },
    /// Prints a qcow2 image's virtual size and allocated bytes as JSON.
    Info { path: PathBuf },
    /// Imports a qcow2, raw, VMDK, VHDX, VHD or VDI image into a new qcow2
    /// image, or exports it raw.
    Convert {
        /// Stores every cluster that deflating shrinks deflated.
        #[arg(long, conflicts_with = "raw")]
        compress: bool,
        /// Writes a raw image.
        #[arg(long)]
        raw: bool,
        /// Prints the source's bytes done and its size, a line each time
        /// another hundredth is done.
        #[arg(long)]
        progress: bool,
        source: PathBuf,
        destination: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum Snapshot {
    /// Lists the snapshots of a bundle's disks.
    List { bundle: PathBuf },
    /// Takes a snapshot of every disk of a stopped bundle.
    Create { bundle: PathBuf, name: String },
    /// Returns every disk of a stopped bundle to a snapshot.
    Apply { bundle: PathBuf, name: String },
    /// Deletes a snapshot from every disk of a stopped bundle.
    Delete { bundle: PathBuf, name: String },
}

/// A disk's size in bytes, with an optional K, M, G or T suffix of powers
/// of 1024, rounded up to whole 512-byte sectors.
pub fn size(text: &str) -> Result<u64, String> {
    let (digits, shift) = match text.char_indices().last() {
        Some((at, 'K' | 'k')) => (&text[..at], 10),
        Some((at, 'M' | 'm')) => (&text[..at], 20),
        Some((at, 'G' | 'g')) => (&text[..at], 30),
        Some((at, 'T' | 't')) => (&text[..at], 40),
        _ => (text, 0),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(1 << shift)?.checked_next_multiple_of(512))
        .filter(|&size| size > 0)
        .ok_or_else(|| format!("not a disk size: {text}"))
}

pub fn disk(command: Command) -> Result<(), String> {
    let result = match command {
        Command::Create { path, size } => Qcow2::create(&path, size, Layout::default()),
        Command::Resize { path, size } => {
            Qcow2::open(&path, false).and_then(|image| image.resize(size))
        }
        Command::Info { path } => {
            Qcow2::open(&path, true)
                .and_then(|image| image.info())
                .map(|info| {
                    println!(
                        "{{\"size\":{},\"allocated\":{}}}",
                        info.size, info.allocated
                    )
                })
        }
        Command::Convert {
            compress,
            raw,
            progress,
            source,
            destination,
        } => {
            let format = match (compress, raw) {
                (true, _) => Format::CompressedQcow2,
                (_, true) => Format::Raw,
                _ => Format::Qcow2,
            };
            image::open(&source).and_then(|source| {
                let size = source.size();
                let mut shown = None;
                block::convert(&*source, &destination, format, |done| {
                    let hundredth = done * 100 / size.max(1);
                    if progress && shown.replace(hundredth) != Some(hundredth) {
                        println!("{done} {size}");
                    }
                })
            })
        }
    };
    result.map_err(|e| e.to_string())
}

pub fn snapshot(command: Snapshot) -> Result<(), String> {
    let bundle = match &command {
        Snapshot::List { bundle }
        | Snapshot::Create { bundle, .. }
        | Snapshot::Apply { bundle, .. }
        | Snapshot::Delete { bundle, .. } => bundle,
    };
    let _lock = thufur_config::bundle::lock(bundle)?;
    let config = thufur_config::bundle::read_config(bundle)?;
    let read_only = matches!(command, Snapshot::List { .. });
    let images = thufur_config::bundle::disks(bundle, &config)?
        .iter()
        .map(|disk| Qcow2::open(disk, read_only))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    // Every disk has the snapshot before any returns to it or loses it.
    if let Snapshot::Apply { name, .. } | Snapshot::Delete { name, .. } = &command {
        for image in &images {
            let snapshots = image.info().map_err(|e| e.to_string())?.snapshots;
            if !snapshots.iter().any(|snapshot| &snapshot.name == name) {
                return Err(format!("not every disk has the snapshot {name}"));
            }
        }
    }
    let result = match &command {
        // The data disks take the same snapshots as the system disk.
        Snapshot::List { .. } => images[0].info().map(|info| {
            for snapshot in info.snapshots {
                println!("{}\t{}", snapshot.id, snapshot.name);
            }
        }),
        Snapshot::Create { name, .. } => {
            let mut taken = 0;
            let result = images.iter().try_for_each(|image| {
                image.create_snapshot(name)?;
                taken += 1;
                Ok(())
            });
            if result.is_err() {
                for image in &images[..taken] {
                    let _ = image.delete_snapshot(name);
                }
            }
            result
        }
        Snapshot::Apply { name, .. } => images
            .iter()
            .try_for_each(|image| image.apply_snapshot(name)),
        Snapshot::Delete { name, .. } => images
            .iter()
            .try_for_each(|image| image.delete_snapshot(name)),
    };
    result.map_err(|e| e.to_string())
}
