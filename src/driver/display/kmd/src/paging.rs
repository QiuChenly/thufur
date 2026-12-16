//! Driver-private paging instructions. Virtual operands are resolved at
//! execution, after older ordered PTE stores, before producing v1 packets.
#![forbid(unsafe_code)]
use crate::{
    mmu::{Error, VA_BITS},
    protocol::{paging::Paging, registers::*},
};

pub mod execute;

pub const HEADER_BYTES: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instruction {
    Transfer {
        source: u64,
        destination: u64,
        bytes: u64,
        direction: u32,
    },
    Fill {
        destination: u64,
        bytes: u64,
        pattern: u32,
    },
    CopyTable {
        source: u64,
        destination: u64,
        bytes: u64,
    },
}

#[repr(u32)]
enum Kind {
    Transfer = 0x80000001,
    Fill = 0x80000002,
    CopyTable = 0x80000003,
}

fn range(address: u64, bytes: u64, alignment: u64) -> bool {
    bytes != 0
        && (address | bytes) & (alignment - 1) == 0
        && address
            .checked_add(bytes)
            .is_some_and(|end| end <= 1 << VA_BITS)
}

impl Instruction {
    fn fields(self) -> Result<(Kind, u32, u64, u64, u64), Error> {
        Ok(match self {
            Self::Transfer {
                source,
                destination,
                bytes,
                direction,
            } if direction <= 3
                && bytes & (PAGE_BYTES - 1) == 0
                && (direction == 1 || direction == 3 || source & (PAGE_BYTES - 1) == 0)
                && (direction == 0 || direction == 3 || destination & (PAGE_BYTES - 1) == 0)
                && range(source, bytes, 4096)
                && range(destination, bytes, 4096)
                && (direction < 2
                    || source + bytes <= destination
                    || destination + bytes <= source) =>
            {
                (Kind::Transfer, direction, source, destination, bytes)
            }
            Self::Fill {
                destination,
                bytes,
                pattern,
            } if range(destination, bytes, 4) => (Kind::Fill, pattern, 0, destination, bytes),
            Self::CopyTable {
                source,
                destination,
                bytes,
            } if bytes <= u64::from(crate::mmu::TABLE_BYTES)
                && range(source, bytes, 8)
                && range(destination, bytes, 8) =>
            {
                (Kind::CopyTable, 0, source, destination, bytes)
            }
            _ => return Err(Error::Invalid),
        })
    }

    /// Reserve worst-case v1 expansion so an OS DMA remains one descriptor.
    pub fn encoded_bytes(self) -> Result<usize, Error> {
        self.fields()?;
        let bound = match self {
            Self::Transfer {
                bytes, direction, ..
            } => match direction {
                0 | 1 => bytes / PAGE_BYTES * 160,
                2 => 40,
                _ => 32 + bytes / 4096 * 16,
            },
            Self::Fill {
                destination, bytes, ..
            } => ((destination & 4095) + bytes).div_ceil(4096) * 32,
            Self::CopyTable { bytes, .. } => bytes * 8,
        };
        let bytes = bound.max(HEADER_BYTES as u64).div_ceil(32) * 32;
        if bytes > u64::from(MAX_DMA_BYTES) {
            return Err(Error::Buffer);
        }
        Ok(bytes as usize)
    }

    /// Cursor units are 64 KiB for transfer, 4 KiB for fill, and one table
    /// entry for copy. A nonzero returned cursor requests a fresh OS buffer.
    pub fn portion(self, cursor: u32, budget: usize) -> Result<(Self, u32), Error> {
        let (_, _, source, destination, bytes) = self.fields()?;
        let budget = budget.min(MAX_DMA_BYTES as usize) / 32 * 32;
        if budget < 64 {
            return Err(Error::Buffer);
        }
        let (unit, capacity) = match self {
            Self::Transfer { direction, .. } => (
                PAGE_BYTES,
                match direction {
                    0 | 1 => (budget / 160) as u64,
                    2 => bytes / PAGE_BYTES,
                    _ => ((budget - 32) / 256) as u64,
                },
            ),
            Self::Fill { .. } => (
                4096,
                (budget / 32) as u64 - u64::from(destination & 4095 != 0),
            ),
            Self::CopyTable { .. } => (8, (budget / 64) as u64),
        };
        let done = u64::from(cursor) * unit;
        if done >= bytes {
            return Err(Error::Invalid);
        }
        let count = (bytes - done).min(capacity * unit);
        if count == 0 {
            return Err(Error::Buffer);
        }
        let next = if done + count == bytes {
            0
        } else {
            u32::try_from((done + count) / unit).map_err(|_| Error::Invalid)?
        };
        let part = match self {
            Self::Transfer { direction, .. } => Self::Transfer {
                source: source + done,
                destination: destination + done,
                bytes: count,
                direction,
            },
            Self::Fill { pattern, .. } => Self::Fill {
                destination: destination + done,
                bytes: count,
                pattern,
            },
            Self::CopyTable { .. } => Self::CopyTable {
                source: source + done,
                destination: destination + done,
                bytes: count,
            },
        };
        Ok((part, next))
    }

    pub fn encode(self, output: &mut [u8]) -> Result<usize, Error> {
        let (kind, aux, source, destination, bytes) = self.fields()?;
        let size = self.encoded_bytes()?;
        if output.len() < size {
            return Err(Error::Buffer);
        }
        output[..4].copy_from_slice(&(kind as u32).to_le_bytes());
        output[4..8].copy_from_slice(&(size as u32).to_le_bytes());
        output[8..12].copy_from_slice(&aux.to_le_bytes());
        output[12..16].fill(0);
        for (word, value) in
            output[16..40]
                .as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip([source, destination, bytes])
        {
            word.copy_from_slice(&value.to_le_bytes());
        }
        output[HEADER_BYTES..size].fill(0);
        Ok(size)
    }

    pub fn decode(data: &[u8]) -> Result<Self, Error> {
        if data.len() < HEADER_BYTES {
            return Err(Error::Invalid);
        }
        let word = |at| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let wide = |at| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        if word(12) != 0 {
            return Err(Error::Invalid);
        }
        let (source, destination, bytes) = (wide(16), wide(24), wide(32));
        let instruction = match word(0) {
            n if n == Kind::Transfer as u32 => Self::Transfer {
                source,
                destination,
                bytes,
                direction: word(8),
            },
            n if n == Kind::Fill as u32 && source == 0 => Self::Fill {
                destination,
                bytes,
                pattern: word(8),
            },
            n if n == Kind::CopyTable as u32 && word(8) == 0 => Self::CopyTable {
                source,
                destination,
                bytes,
            },
            _ => return Err(Error::Invalid),
        };
        let size = instruction.encoded_bytes()?;
        if word(4) as usize != size
            || data.len() < size
            || data[HEADER_BYTES..size].iter().any(|b| *b != 0)
        {
            return Err(Error::Invalid);
        }
        Ok(instruction)
    }
}

pub enum Packet<'a> {
    Native(&'a [u8]),
    Virtual(Instruction),
    Aperture(&'a [u8]),
}

/// The device never receives a private instruction; its decoder stays strict.
pub fn packet(data: &[u8], segment: u64) -> Result<(Packet<'_>, usize), Error> {
    let first = data.get(..4).ok_or(Error::Invalid)?;
    if u32::from_le_bytes(first.try_into().unwrap()) == crate::aperture::KIND {
        let (_, n) = crate::aperture::Change::decode(data)?;
        return Ok((Packet::Aperture(&data[..n]), n));
    }
    if u32::from_le_bytes(first.try_into().unwrap()) & 0x80000000 != 0 {
        Ok((
            Packet::Virtual(Instruction::decode(data)?),
            u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize,
        ))
    } else {
        let native = Paging::decode(data, segment).map_err(|_| Error::Invalid)?;
        Ok((
            Packet::Native(&data[..native.packet_bytes as usize]),
            native.packet_bytes as usize,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_instructions_cannot_be_mistaken_for_device_packets() {
        let instruction = Instruction::Transfer {
            source: 4096,
            destination: 1 << 32,
            bytes: PAGE_BYTES,
            direction: 1,
        };
        let mut bytes = [0xa5; 160];
        instruction.encode(&mut bytes).unwrap();
        assert_eq!(Instruction::decode(&bytes), Ok(instruction));
        assert!(Paging::decode(&bytes, PAGE_BYTES).is_err());
        assert!(matches!(
            packet(&bytes, PAGE_BYTES),
            Ok((Packet::Virtual(_), 160))
        ));
        bytes[12] = 1;
        assert!(packet(&bytes, PAGE_BYTES).is_err());
    }
}
