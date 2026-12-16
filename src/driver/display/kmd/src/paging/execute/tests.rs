use super::*;
use crate::page_table::{Entries, Entry, Patch, Update};
use std::{cell::Cell, collections::BTreeMap};

const SEGMENT: u64 = PAGE_BYTES * 8;
const ENVIRONMENT: Environment = Environment {
    root: Root {
        address: 0,
        entries: 1,
    },
    segment: SEGMENT,
};
const A: u32 = 0x1234abcd;
const B: u32 = 0x98765432;
mod aperture;

struct Source(Vec<Entry>);
impl Entries for Source {
    fn entry(&self, i: u32) -> Result<Entry, Error> {
        self.0.get(i as usize).copied().ok_or(Error::Invalid)
    }
}

fn update(input: &mut Vec<u8>, entries: Vec<Entry>, target: u64, level: u32) {
    let count = entries.len() as u32;
    let mut patch = Patch::new(
        Source(entries),
        Update {
            target,
            first: 0,
            count,
            cursor: 0,
            level,
            pages64k: false,
        },
        SEGMENT,
    )
    .unwrap();
    let at = input.len();
    input.resize(at + 16384, 0);
    let n = patch.encode(0, &mut input[at..]).unwrap();
    assert_eq!(patch.cursor(), count);
    input.truncate(at + n);
}

fn directory(input: &mut Vec<u8>, table: u64) {
    update(
        input,
        vec![Entry {
            page: Pte::Local {
                address: table,
                writable: true,
            },
            pages64k: false,
        }],
        0,
        1,
    );
}

fn page_tables(readonly: bool) -> Vec<u8> {
    let mut input = Vec::new();
    directory(&mut input, PAGE_BYTES * 2);
    let mut entries = Vec::new();
    for page in 0..6 {
        for sub in 0..16 {
            let address = match page {
                0 => PAGE_BYTES * 4 + sub * 4096,
                1 => PAGE_BYTES * 5 + sub * 4096,
                2 | 3 => 0x10000000 + (page - 2) * PAGE_BYTES * 2 + sub * 8192,
                4 => PAGE_BYTES * 2 + sub * 4096,
                5 => PAGE_BYTES * 3 + sub * 4096,
                _ => unreachable!(),
            };
            entries.push(Entry {
                page: if page == 2 || page == 3 {
                    Pte::System {
                        address,
                        writable: true,
                    }
                } else {
                    Pte::Local {
                        address,
                        writable: !readonly,
                    }
                },
                pages64k: false,
            });
        }
    }
    update(&mut input, entries, PAGE_BYTES * 2, 0);
    input
}

fn instruction(input: &mut Vec<u8>, p: Instruction) {
    let start = input.len();
    input.resize(start + p.encoded_bytes().unwrap(), 0);
    p.encode(&mut input[start..]).unwrap();
}

fn run(
    input: &[u8],
    memory: &[u8],
    pending: &[Batch<'_>],
    reads: &Cell<usize>,
) -> Result<(Vec<u8>, Metadata), Error> {
    let mut scratch = vec![0; TABLE_BYTES as usize * 2];
    let read = |at: u64, data: &mut [u8]| {
        reads.set(reads.get() + 1);
        data.copy_from_slice(&memory[at as usize..at as usize + data.len()]);
        Ok(())
    };
    let tables = Tables::new(read, pending, &mut scratch, SEGMENT)?;
    let mut output = vec![0; input.len()];
    let mut metadata = Metadata::default();
    let n = compile(
        input,
        ENVIRONMENT,
        tables,
        &mut output,
        &mut metadata,
        &mut vec![0; PAGE_BYTES as usize],
        &mut [],
    )?;
    output.truncate(n.bytes);
    Ok((output, metadata))
}

fn execute(data: &[u8], local: &mut [u8], system: &mut BTreeMap<u64, Vec<u8>>) {
    let wide = |at| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let mut at = 0;
    while at < data.len() {
        let p = Paging::decode(&data[at..], SEGMENT).unwrap();
        match p.command {
            PAGING_FILL => {
                for word in local[p.offset as usize..(p.offset + p.bytes) as usize]
                    .as_chunks_mut::<4>()
                    .0
                {
                    word.copy_from_slice(&p.id.to_le_bytes());
                }
            }
            PAGING_TRANSFER => {
                for i in 0..16 {
                    let address = u64::from_le_bytes(
                        data[at + 32 + i * 8..at + 40 + i * 8].try_into().unwrap(),
                    );
                    let page = system.entry(address).or_insert_with(|| vec![0; 4096]);
                    let offset = p.offset as usize + i * 4096;
                    if p.flags == 0 {
                        local[offset..offset + 4096].copy_from_slice(page);
                    } else {
                        page.copy_from_slice(&local[offset..offset + 4096]);
                    }
                }
            }
            PAGING_UPDATE_PAGE_TABLE => {}
            PAGING_COPY if p.flags == 0 => {
                let source = wide(at + 32) as usize;
                local.copy_within(source..source + p.bytes as usize, p.offset as usize);
            }
            PAGING_COPY => {
                let count = p.pages as usize / 2;
                for i in 0..count {
                    let source = wide(at + 32 + i * 8);
                    let target = wide(at + 32 + (count + i) * 8);
                    let page = system
                        .get(&source)
                        .cloned()
                        .unwrap_or_else(|| vec![0; 4096]);
                    system.insert(target, page);
                }
            }
            _ => panic!("unexpected packet"),
        }
        at += p.packet_bytes as usize;
    }
}

#[test]
fn ordered_stores_all_transfer_directions_and_table_copy_share_one_dma() {
    let mut input = page_tables(false);
    instruction(
        &mut input,
        Instruction::Fill {
            destination: 0,
            bytes: PAGE_BYTES,
            pattern: A,
        },
    );
    for (source, destination, direction) in [
        (0, PAGE_BYTES * 2, 0),
        (PAGE_BYTES * 2, PAGE_BYTES, 1),
        (PAGE_BYTES, 0, 2),
        (PAGE_BYTES * 2, PAGE_BYTES * 3, 3),
    ] {
        instruction(
            &mut input,
            Instruction::Transfer {
                source,
                destination,
                bytes: PAGE_BYTES,
                direction,
            },
        );
    }
    instruction(
        &mut input,
        Instruction::CopyTable {
            source: PAGE_BYTES * 4,
            destination: PAGE_BYTES * 5,
            bytes: 6 * 16 * 8,
        },
    );
    directory(&mut input, PAGE_BYTES * 3);
    instruction(
        &mut input,
        Instruction::Fill {
            destination: 4,
            bytes: PAGE_BYTES - 8,
            pattern: B,
        },
    );
    let memory = vec![0; SEGMENT as usize];
    let reads = Cell::new(0);
    let (output, metadata) = run(&input, &memory, &[], &reads).unwrap();
    assert!(output.len() <= input.len());
    let mut at = 0;
    let mut copies = Vec::new();
    while at < output.len() {
        let p = Paging::decode(&output[at..], SEGMENT).unwrap();
        if p.command == PAGING_COPY {
            copies.push((p.flags, p.packet_bytes));
        }
        at += p.packet_bytes as usize;
    }
    assert_eq!(copies, [(0, 40), (1, 288)]);
    assert_eq!(reads.get(), 2);
    // CPU preparation left authoritative segment bytes untouched, and data
    // fills do not become PTE overlays for later unpublished submissions.
    assert!(memory.iter().all(|b| *b == 0));
    let mut projected = memory.clone();
    Batch::new(&output, &metadata, &[], SEGMENT)
        .unwrap()
        .apply(0, &mut projected, SEGMENT)
        .unwrap();
    assert!(
        projected[(PAGE_BYTES * 4) as usize..]
            .iter()
            .all(|b| *b == 0)
    );
    let mut local = memory;
    let mut system = BTreeMap::new();
    execute(&output, &mut local, &mut system);
    for offset in [PAGE_BYTES * 4, PAGE_BYTES * 5] {
        for at in (0..PAGE_BYTES).step_by(4) {
            let word = u32::from_le_bytes(
                local[(offset + at) as usize..(offset + at + 4) as usize]
                    .try_into()
                    .unwrap(),
            );
            assert_eq!(
                word,
                if offset == PAGE_BYTES * 4 && at != 0 && at != PAGE_BYTES - 4 {
                    B
                } else {
                    A
                }
            );
        }
    }
    for page in system.values() {
        assert!(
            page.as_chunks::<4>()
                .0
                .iter()
                .all(|w| u32::from_le_bytes(*w) == A)
        );
    }
    assert_eq!(
        &local[(PAGE_BYTES * 2) as usize..(PAGE_BYTES * 2 + 768) as usize],
        &local[(PAGE_BYTES * 3) as usize..(PAGE_BYTES * 3 + 768) as usize]
    );
}

#[test]
fn dma_reads_64k_pages_and_rejects_invalid_extents_before_reading() {
    let mut memory = vec![0; SEGMENT as usize];
    for (at, entry) in [
        (
            0,
            Entry {
                page: Pte::Local {
                    address: PAGE_BYTES * 2,
                    writable: false,
                },
                pages64k: true,
            },
        ),
        (
            PAGE_BYTES * 2,
            Entry {
                page: Pte::Local {
                    address: PAGE_BYTES * 4,
                    writable: false,
                },
                pages64k: false,
            },
        ),
        (
            PAGE_BYTES * 2 + 8,
            Entry {
                page: Pte::System {
                    address: 0x10000000,
                    writable: false,
                },
                pages64k: false,
            },
        ),
        (
            PAGE_BYTES * 2 + 16,
            Entry {
                page: Pte::System {
                    address: 0x10020000,
                    writable: false,
                },
                pages64k: false,
            },
        ),
    ] {
        memory[at as usize..at as usize + 8].copy_from_slice(&entry.word().unwrap().to_le_bytes());
    }
    let tail = (PAGE_BYTES * 5) as usize;
    memory[tail - 2..tail].copy_from_slice(&[0x12, 0x34]);
    let mut scratch = vec![0; TABLE_BYTES as usize * 2];
    let reads = Cell::new(0);
    let read = |at: u64, data: &mut [u8]| {
        reads.set(reads.get() + 1);
        data.copy_from_slice(&memory[at as usize..at as usize + data.len()]);
        Ok(())
    };
    let mut tables = Tables::new(read, &[], &mut scratch, SEGMENT).unwrap();
    let root = Root {
        address: 0,
        entries: 1,
    };
    let mut output = vec![0; MAX_DMA_BYTES as usize + 1];
    for (address, bytes) in [(0, output.len()), ((1 << VA_BITS) - 1, 2), (0, 0)] {
        assert_eq!(
            tables.copy_dma(root, address, &mut output[..bytes], |_, _| {
                panic!("invalid extent")
            }),
            Err(Error::Invalid)
        );
    }
    assert_eq!(reads.get(), 0);
    let mut calls = Vec::new();
    let output = &mut output[..PAGE_BYTES as usize + 4];
    tables
        .copy_dma(root, PAGE_BYTES - 2, output, |at, data| {
            calls.push((at, data.len()));
            data.fill(if at == 0x10000000 { 0x56 } else { 0x78 });
            Ok(())
        })
        .unwrap();
    assert_eq!(&output[..2], &[0x12, 0x34]);
    assert!(output[2..output.len() - 2].iter().all(|b| *b == 0x56));
    assert_eq!(&output[output.len() - 2..], &[0x78; 2]);
    assert_eq!(calls, [(0x10000000, PAGE_BYTES as usize), (0x10020000, 2)]);
}
