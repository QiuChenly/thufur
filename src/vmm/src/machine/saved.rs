//! The machine's saved state: one Zstd stream holding a magic, the format
//! version and the postcard-encoded header (the clock, the vCPUs and the backend's
//! interrupt controller, and every device's section by its path in the
//! machine tree), then RAM and the memory devices save after it. RAM
//! layout, vCPU count and the tree must match the machine restoring it.
use crate::{
    Error, Result,
    memory::{self, Memory},
    snapshot,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufReader, Read, Write},
    path::Path,
};

const MAGIC: &[u8; 8] = b"THUFURVM";
/// The version of the format this build writes and reads: the stream's
/// layout and every section's encoding. A later version adds a migration
/// from every released one beside it.
pub const FORMAT: u32 = 1;

/// What the vCPU threads resume from: their states and the VM's, each
/// encoded by the backend's own type, captured while they existed.
#[derive(Deserialize, Serialize)]
pub(super) struct Resume<V = Vec<u8>> {
    pub vcpus: Vec<Vec<u8>>,
    pub vm: V,
}

/// A saved machine apart from its RAM; written from a borrowed [`Resume`].
#[derive(Deserialize, Serialize)]
pub(super) struct Saved<R = Resume> {
    pub ram: u64,
    pub clock: u64,
    pub resume: R,
    pub sections: Vec<(String, Vec<u8>)>,
}

/// Writes the machine, with `memory` after its RAM.
pub(super) fn write(
    path: &Path,
    saved: &Saved<&Resume>,
    ram: &Memory,
    memory: &[Memory],
) -> Result<()> {
    let failed = |e: std::io::Error| Error::State(format!("writing {}: {e}", path.display()));
    let header = snapshot::encode(saved)?;
    let file = File::create(path).map_err(failed)?;
    let mut stream = zstd::stream::Encoder::new(file, 0).map_err(failed)?;
    stream.include_checksum(true).map_err(failed)?;
    stream.write_all(MAGIC).map_err(failed)?;
    stream.write_all(&FORMAT.to_le_bytes()).map_err(failed)?;
    stream
        .write_all(&(header.len() as u64).to_le_bytes())
        .map_err(failed)?;
    stream.write_all(&header).map_err(failed)?;
    for memory in std::iter::once(ram).chain(memory) {
        memory::save(memory, &mut stream)?;
    }
    stream.finish().map_err(failed)?.sync_all().map_err(failed)
}

/// Opens a saved machine and decodes its header, leaving its RAM next.
pub(super) fn header(path: &Path) -> Result<(Saved, Tail)> {
    let failed = |e: std::io::Error| Error::State(format!("reading {}: {e}", path.display()));
    let mut stream =
        zstd::stream::Decoder::new(File::open(path).map_err(failed)?).map_err(failed)?;
    let mut prefix = [0; 20];
    stream.read_exact(&mut prefix).map_err(failed)?;
    if &prefix[..8] != MAGIC {
        return Err(Error::State(format!(
            "{} is not a saved machine",
            path.display()
        )));
    }
    let format = u32::from_le_bytes(prefix[8..12].try_into().unwrap());
    if format != FORMAT {
        return Err(Error::State(match format > FORMAT {
            true => format!("the machine was saved by a newer version of Thufur (format {format})"),
            false => format!("the saved machine has an unknown format, {format}"),
        }));
    }
    let len = u64::from_le_bytes(prefix[12..].try_into().unwrap());
    let mut header = vec![0; len as usize];
    stream.read_exact(&mut header).map_err(failed)?;
    Ok((snapshot::decode(&header)?, Tail { stream }))
}

impl Saved {
    /// Only the translator saves `()` for the VM. Hardware backends encode
    /// interrupt controller state even when the controller is absent.
    pub(super) fn translated(&self) -> bool {
        self.resume.vm.is_empty()
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) fn translated(path: &Path) -> Result<bool> {
    Ok(header(path)?.0.translated())
}

/// The memory a saved machine holds after its RAM, read in the order it
/// was written.
pub(super) struct Tail {
    stream: zstd::stream::read::Decoder<'static, BufReader<File>>,
}

impl Tail {
    pub fn fill(&mut self, memory: &Memory) -> Result<()> {
        memory::restore(memory, &mut self.stream)
    }

    /// Consumes the checksum and rejects any memory left after the devices.
    pub fn finish(mut self) -> Result<()> {
        if self
            .stream
            .read(&mut [0])
            .map_err(|e| Error::State(format!("reading saved memory: {e}")))?
            != 0
        {
            return Err(Error::State("saved machine has extra memory".into()));
        }
        Ok(())
    }
}
