//! KMD-owned software table format in VidMm's implicit segment allocations.
//! Ordered FILL packets store entries; flat VA updates remain device authority.
#![forbid(unsafe_code)]
use crate::{
    mmu::{Error, LEAF_BITS, Pte, VA_BITS, root_bytes},
    protocol::{paging::Paging, registers::*},
};

const VALID: u64 = 1;
const WRITE: u64 = 2;
const SYSTEM: u64 = 4;
const PAGES64K: u64 = 8;
const APERTURE: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub page: Pte,
    pub pages64k: bool,
}

impl Entry {
    pub fn word(self) -> Result<u64, Error> {
        let (address, writable, kind) = match self.page {
            Pte::Invalid => return Ok(0),
            Pte::Local { address, writable } => (address, writable, 0),
            Pte::System { address, writable } => (address, writable, SYSTEM),
            Pte::Aperture { address, writable } => (address, writable, APERTURE),
        };
        if address & 4095 != 0 || address.checked_add(4096).is_none() {
            return Err(Error::Invalid);
        }
        Ok(address
            | VALID
            | if writable { WRITE } else { 0 }
            | kind
            | if self.pages64k { PAGES64K } else { 0 })
    }

    fn decode(word: u64) -> Result<Self, Error> {
        if word == 0 {
            return Ok(Self {
                page: Pte::Invalid,
                pages64k: false,
            });
        }
        if word & VALID == 0
            || word & (4095 & !(VALID | WRITE | SYSTEM | PAGES64K | APERTURE)) != 0
            || word & (SYSTEM | APERTURE) == (SYSTEM | APERTURE)
        {
            return Err(Error::Invalid);
        }
        let address = word & !4095;
        let writable = word & WRITE != 0;
        Ok(Self {
            page: if word & APERTURE != 0 {
                Pte::Aperture { address, writable }
            } else if word & SYSTEM != 0 {
                Pte::System { address, writable }
            } else {
                Pte::Local { address, writable }
            },
            pages64k: word & PAGES64K != 0,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Root {
    pub address: u64,
    pub entries: u32,
}

impl Root {
    pub fn valid(self, segment: u64) -> bool {
        self.address & (PAGE_BYTES - 1) == 0
            && root_bytes(self.entries)
                .and_then(|bytes| self.address.checked_add(bytes))
                .is_some_and(|end| end <= segment)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translation {
    pub page: Pte,
    pub bytes: u64,
}

/// Read only committed entries. VidMm holds submissions behind paging fences.
pub fn translate(
    root: Root,
    va: u64,
    write: bool,
    segment: u64,
    mut read: impl FnMut(u64) -> Option<u64>,
) -> Result<Translation, Error> {
    if va >= 1 << VA_BITS || !root.valid(segment) {
        return Err(Error::Invalid);
    }
    let root_index = va >> (LEAF_BITS + 12);
    if root_index >= u64::from(root.entries) {
        return Err(Error::Invalid);
    }
    let directory = Entry::decode(read(root.address + root_index * 8).ok_or(Error::Invalid)?)?;
    let Pte::Local {
        address: table,
        writable,
    } = directory.page
    else {
        return Err(Error::Invalid);
    };
    if table & (PAGE_BYTES - 1) != 0 || write && !writable {
        return Err(Error::Invalid);
    }
    let shift = if directory.pages64k { 16 } else { 12 };
    let index = (va >> shift) & ((1 << (LEAF_BITS + 12 - shift)) - 1);
    let slot = table
        .checked_add(index * 8)
        .filter(|address| address.checked_add(8).is_some_and(|end| end <= segment))
        .ok_or(Error::Invalid)?;
    let entry = Entry::decode(read(slot).ok_or(Error::Invalid)?)?;
    let offset = va & ((1 << shift) - 1);
    let page = match entry.page {
        Pte::Local { address, writable } if !write || writable => {
            if address & ((1 << shift) - 1) != 0
                || !address
                    .checked_add(1 << shift)
                    .is_some_and(|end| end <= segment)
            {
                return Err(Error::Invalid);
            }
            Pte::Local {
                address: address + offset,
                writable,
            }
        }
        Pte::System { address, writable } if !write || writable => Pte::System {
            address: address.checked_add(offset).ok_or(Error::Invalid)?,
            writable,
        },
        Pte::Aperture { address, writable } if !write || writable => {
            if address & ((1 << shift) - 1) != 0
                || address
                    .checked_add(1 << shift)
                    .is_none_or(|end| end > crate::aperture::MAX_BYTES)
            {
                return Err(Error::Invalid);
            }
            Pte::Aperture {
                address: address + offset,
                writable,
            }
        }
        _ => return Err(Error::Invalid),
    };
    Ok(Translation {
        page,
        bytes: (1 << shift) - offset,
    })
}

pub trait Entries {
    fn entry(&self, index: u32) -> Result<Entry, Error>;
}

#[derive(Clone, Copy)]
pub struct Update {
    pub target: u64,
    pub first: u64,
    pub count: u32,
    pub cursor: u32,
    pub level: u32,
    pub pages64k: bool,
}

pub struct Patch<S> {
    source: S,
    target: u64,
    first: u64,
    count: u32,
    cursor: u32,
    level: u32,
    shift: u32,
}

impl<S: Entries> Patch<S> {
    /// Sources may repeat a single WDK PTE without allocating an expanded list.
    pub fn new(source: S, update: Update, segment: u64) -> Result<Self, Error> {
        let Update {
            target,
            first,
            count,
            cursor,
            level,
            pages64k,
        } = update;
        let shift = if level == 1 {
            LEAF_BITS + 12
        } else if pages64k {
            16
        } else {
            12
        };
        if level > 1
            || count == 0
            || cursor > count
            || first & ((1 << shift) - 1) != 0
            || first.checked_add(u64::from(count) << shift).is_none()
            || target & 7 != 0
            || target
                .checked_add(u64::from(count) * 8)
                .is_none_or(|end| end > segment)
        {
            return Err(Error::Invalid);
        }
        // VidMm clears a root page it no longer uses, which may lie past the VA
        // size whose translations it holds.
        let past = first + (u64::from(count) << shift) > 1 << VA_BITS;
        for i in 0..count {
            let e = source.entry(i)?;
            e.word()?;
            if past && e.page != Pte::Invalid {
                return Err(Error::Invalid);
            }
            match e.page {
                Pte::Local { address, .. } => {
                    let extent = if level == 1 {
                        if e.pages64k {
                            PAGE_BYTES
                        } else {
                            u64::from(crate::mmu::TABLE_BYTES)
                        }
                    } else {
                        1 << shift
                    };
                    if address.checked_add(extent).is_none_or(|end| end > segment)
                        || (level == 1 && address & (PAGE_BYTES - 1) != 0)
                        || (level == 0
                            && (first + (u64::from(i) << shift)) & (PAGE_BYTES - 1) == 0
                            && address & (PAGE_BYTES - 1) != 0)
                    {
                        return Err(Error::Invalid);
                    }
                    if level == 0 && !pages64k {
                        // The flat device map cannot grant a whole segment
                        // page from a partial or inconsistently protected group.
                        let before = ((first >> 12) + u64::from(i)) & 15;
                        let start = i.checked_sub(before as u32).ok_or(Error::Invalid)?;
                        let Pte::Local {
                            address: base,
                            writable,
                        } = source.entry(start)?.page
                        else {
                            return Err(Error::Invalid);
                        };
                        if start.checked_add(16).is_none_or(|end| end > count)
                            || base.checked_add(PAGE_BYTES).is_none_or(|end| end > segment)
                        {
                            return Err(Error::Invalid);
                        }
                        if before == 0 {
                            for j in 0..16 {
                                if source.entry(start + j)?.page
                                    != (Pte::Local {
                                        address: base + u64::from(j) * 4096,
                                        writable,
                                    })
                                {
                                    return Err(Error::Invalid);
                                }
                            }
                        }
                    }
                }
                Pte::System { .. } | Pte::Aperture { .. } if level == 1 => {
                    return Err(Error::Invalid);
                }
                Pte::Aperture { address, .. }
                    if address & ((1 << shift) - 1) != 0
                        || address
                            .checked_add(1 << shift)
                            .is_none_or(|end| end > crate::aperture::MAX_BYTES) =>
                {
                    return Err(Error::Invalid);
                }
                _ => {}
            }
        }
        Ok(Self {
            source,
            target,
            first,
            count,
            cursor,
            level,
            shift,
        })
    }

    pub fn cursor(&self) -> u32 {
        self.cursor
    }

    /// An entry's store and translation are emitted together or not at all.
    pub fn encode(&mut self, space: u32, output: &mut [u8]) -> Result<usize, Error> {
        if space >= MAX_CONTEXTS {
            return Err(Error::Invalid);
        }
        let mut used = 0;
        while self.cursor < self.count {
            let entry = self.source.entry(self.cursor)?;
            let word = entry.word()?;
            let mut count = 1;
            if word == 0 {
                let limit = if self.level == 1 { 64 } else { self.count };
                while count < limit
                    && self.cursor + count < self.count
                    && self.source.entry(self.cursor + count)?.word()? == 0
                {
                    count += 1;
                }
            }
            let va = self.first + (u64::from(self.cursor) << self.shift);
            let end = va + (u64::from(count) << self.shift);
            let flat_first = va & !(PAGE_BYTES - 1);
            let flat_end = end.div_ceil(PAGE_BYTES) * PAGE_BYTES;
            let flat = if self.level == 1 {
                word == 0
            } else {
                !matches!(entry.page, Pte::Local { .. }) || va & (PAGE_BYTES - 1) == 0
            };
            let local = flat && matches!(entry.page, Pte::Local { .. });
            let same = word as u32 == (word >> 32) as u32;
            let required = if same { 32 } else { 64 }
                + if local {
                    40
                } else if flat {
                    32
                } else {
                    0
                };
            if output.len() - used < required {
                if used == 0 {
                    return Err(Error::Buffer);
                }
                break;
            }
            let offset = self.target + u64::from(self.cursor) * 8;
            let low = Paging {
                command: PAGING_FILL,
                id: word as u32,
                offset,
                bytes: if same { u64::from(count) * 8 } else { 4 },
                ..Paging::default()
            };
            used += low.encode(&[], &mut output[used..]).ok_or(Error::Buffer)?;
            if !same {
                used += Paging {
                    command: PAGING_FILL,
                    id: (word >> 32) as u32,
                    offset: offset + 4,
                    bytes: 4,
                    ..Paging::default()
                }
                .encode(&[], &mut output[used..])
                .ok_or(Error::Buffer)?;
            }
            if flat {
                let (flags, address) = match entry.page {
                    Pte::Local { address, writable } => {
                        (MAP_READ | if writable { MAP_WRITE } else { 0 }, address)
                    }
                    _ => (0, 0),
                };
                let update = Paging {
                    command: PAGING_UPDATE_PAGE_TABLE,
                    id: space,
                    flags,
                    offset: flat_first,
                    bytes: if local {
                        PAGE_BYTES
                    } else {
                        flat_end - flat_first
                    },
                    ..Paging::default()
                };
                used += update
                    .encode(
                        if local {
                            core::slice::from_ref(&address)
                        } else {
                            &[]
                        },
                        &mut output[used..],
                    )
                    .ok_or(Error::Buffer)?;
            }
            self.cursor += count;
        }
        Ok(used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Source(Vec<Entry>);
    impl Entries for Source {
        fn entry(&self, i: u32) -> Result<Entry, Error> {
            self.0.get(i as usize).copied().ok_or(Error::Invalid)
        }
    }
    #[test]
    fn ordered_patch_builds_tables_before_a_read_only_translation() {
        let mut memory = vec![0u8; (PAGE_BYTES * 3) as usize];
        let root = Root {
            address: 0,
            entries: 1,
        };
        let entries = Source(vec![Entry {
            page: Pte::Local {
                address: PAGE_BYTES,
                writable: true,
            },
            pages64k: true,
        }]);
        let mut directory = Patch::new(
            entries,
            Update {
                target: 0,
                first: 0,
                count: 1,
                cursor: 0,
                level: 1,
                pages64k: false,
            },
            PAGE_BYTES * 3,
        )
        .unwrap();
        let leaf = Source(vec![Entry {
            page: Pte::Local {
                address: PAGE_BYTES * 2,
                writable: false,
            },
            pages64k: false,
        }]);
        let mut leaf = Patch::new(
            leaf,
            Update {
                target: PAGE_BYTES,
                first: 0,
                count: 1,
                cursor: 0,
                level: 0,
                pages64k: true,
            },
            PAGE_BYTES * 3,
        )
        .unwrap();
        let mut bytes = [0; 128];
        for patch in [&mut directory, &mut leaf] {
            let n = patch.encode(1, &mut bytes).unwrap();
            let mut cursor = 0;
            while cursor < n {
                let p = Paging::decode(&bytes[cursor..n], PAGE_BYTES * 3).unwrap();
                if p.command == PAGING_FILL {
                    for word in memory[p.offset as usize..(p.offset + p.bytes) as usize]
                        .as_chunks_mut::<4>()
                        .0
                    {
                        word.copy_from_slice(&p.id.to_le_bytes());
                    }
                } else {
                    assert_eq!(p.command, PAGING_UPDATE_PAGE_TABLE);
                }
                cursor += p.packet_bytes as usize;
            }
            assert_eq!(patch.encode(1, &mut bytes), Ok(0));
        }
        let mut read = |at: u64| {
            Some(u64::from_le_bytes(
                memory[at as usize..at as usize + 8].try_into().unwrap(),
            ))
        };
        assert_eq!(
            translate(root, 123, false, PAGE_BYTES * 3, &mut read)
                .unwrap()
                .page,
            Pte::Local {
                address: PAGE_BYTES * 2 + 123,
                writable: false
            }
        );
        assert_eq!(
            translate(root, 123, true, PAGE_BYTES * 3, &mut read),
            Err(Error::Invalid)
        );
    }
}
