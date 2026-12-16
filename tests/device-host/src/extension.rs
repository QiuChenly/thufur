//! The native extension as the Windows kernel driver drives it: negotiated
//! channels, submission rings with fences and fault records, paging packets
//! and the segment.
use crate::guest::{Guest, Rejected, bytes, wait};

/// Where the suites map the extension's registers and its segment.
const BAR: u64 = 0xf200_0000;
pub const SEGMENT: u64 = 0x1_0000_0000;
const MAGIC: u64 = 0x0031_5255_4655_4854;
const VERSION: u64 = 1;
/// Packets the kernel driver submits.
const KERNEL: u32 = 16;
/// The registers of each channel.
const NODE_STRIDE: u64 = 2048;
const RING_ENTRIES: u32 = 16;
const RECORD_ENTRIES: u32 = 32;
/// A packet's payload slot.
const SLOT: u64 = 0x8_0000;

/// Channel registers.
const OPERATION: u64 = 56;
const STATUS: u64 = 64;
const ARGUMENTS: u64 = 72;
const RING: u64 = 128;
const TAIL: u64 = 152;
const RECORD_HEAD: u64 = 184;
const RECORD_TAIL: u64 = 192;
const COMPLETED: u64 = 216;
const SUBMITTED: u64 = 224;

/// Guest memory of a channel: its ring, fence word and records.
struct Node {
    ring: u64,
    fence: u64,
    records: u64,
}

/// The payload slots of node 0's ring, in the top eighth of RAM, clear of
/// the memory the suites lay their objects in.
const PAYLOADS: u64 = 0x380_0000;

const NODES: [Node; 2] = [
    Node {
        ring: 0x30_0000,
        fence: 0x31_0000,
        records: 0x32_0000,
    },
    Node {
        ring: 0xc0_0000,
        fence: 0xc1_0000,
        records: 0xc2_0000,
    },
];

/// A paging packet over `size` bytes, with any guest pages.
pub fn paging(op: u32, ident: u32, flags: u32, offset: u64, size: u64, pages: &[u64]) -> Vec<u8> {
    let mut packet = bytes(&[op, 32 + pages.len() as u32 * 8, ident, flags]);
    for value in [offset, size].iter().chain(pages) {
        packet.extend(value.to_le_bytes());
    }
    packet
}

/// A fault record: serial, context and five words saying why.
#[derive(Debug, PartialEq)]
pub struct Record {
    pub serial: u64,
    pub words: [u32; 6],
}

/// What the guest has submitted on node 0.
pub struct Channel {
    serial: u64,
    tail: u32,
}

impl Channel {
    fn of(guest: &Guest) -> Self {
        Self {
            serial: register(guest, SUBMITTED),
            tail: register(guest, TAIL) as u32,
        }
    }

    /// Queues `payload` for context `cid` and publishes it.
    pub fn submit(&mut self, guest: &Guest, payload: &[u8], cid: u32, flags: u32) -> u64 {
        let node = &NODES[0];
        let at = PAYLOADS + u64::from(self.tail % RING_ENTRIES) * SLOT;
        guest.write(at, payload);
        self.serial += 1;
        let mut entry = self.serial.to_le_bytes().to_vec();
        entry.extend(bytes(&[1, cid, flags, 0]));
        entry.extend(at.to_le_bytes());
        entry.extend((payload.len() as u32).to_le_bytes());
        entry.resize(64, 0);
        guest.write(node.ring + u64::from(self.tail % RING_ENTRIES) * 64, &entry);
        self.tail = self.tail.wrapping_add(1);
        set(guest, TAIL, u64::from(self.tail));
        self.serial
    }

    /// Runs `commands` for context `cid` to completion; a fault resets the
    /// context.
    pub fn run(&mut self, guest: &Guest, commands: &[u32], cid: u32) -> Result<(), Rejected> {
        let serial = self.submit(guest, &bytes(commands), cid, KERNEL);
        let faulted = || register(guest, RECORD_HEAD) != register(guest, RECORD_TAIL);
        wait(|| guest.read64(NODES[0].fence) >= serial || faulted());
        if !faulted() {
            return Ok(());
        }
        let records = records(guest);
        command(guest, 6, &[u64::from(cid)]);
        // The reset leaves its own record.
        self::records(guest);
        Err(Rejected([records[0].words[2], records[0].words[3]]))
    }
}

fn register(guest: &Guest, register: u64) -> u64 {
    guest.read64(BAR + register)
}

fn set(guest: &Guest, register: u64, value: u64) {
    guest.write64(BAR + register, value);
}

fn command(guest: &Guest, op: u64, arguments: &[u64]) -> u64 {
    for (register, &value) in (ARGUMENTS..).step_by(8).zip(arguments) {
        set(guest, register, value);
    }
    set(guest, OPERATION, op);
    assert_eq!(register(guest, STATUS), 0, "operation {op} failed");
    register(guest, ARGUMENTS)
}

fn records(guest: &Guest) -> Vec<Record> {
    let (mut head, tail) = (
        register(guest, RECORD_HEAD) as u32,
        register(guest, RECORD_TAIL) as u32,
    );
    let mut records = Vec::new();
    while head != tail {
        let at = NODES[0].records + u64::from(head % RECORD_ENTRIES) * 32;
        let data = guest.read(at, 32);
        let words = crate::guest::words(&data[8..]);
        records.push(Record {
            serial: u64::from_le_bytes(data[..8].try_into().unwrap()),
            words: words.try_into().unwrap(),
        });
        head = head.wrapping_add(1);
    }
    set(guest, RECORD_HEAD, u64::from(head));
    records
}

/// The negotiated extension; while it lives, the guest's commands go
/// through its first channel.
pub struct Extension<'a> {
    pub guest: &'a Guest,
}

impl Drop for Extension<'_> {
    fn drop(&mut self) {
        self.guest.ring.borrow_mut().take();
    }
}

impl<'a> Extension<'a> {
    /// Decodes the extension, installs both channels, negotiates and
    /// creates contexts 0 and 1, one on each node.
    pub fn negotiate(guest: &'a Guest) -> Self {
        let slot = guest.slot();
        for (offset, value) in [
            (0x14, BAR as u32),
            (0x20, 12),
            (0x24, (SEGMENT >> 32) as u32),
        ] {
            guest.pci_write(slot, offset, value);
        }
        assert_eq!(register(guest, 0), MAGIC);
        assert_eq!(register(guest, 24), NODES.len() as u64);
        for (bank, node) in (0..).step_by(NODE_STRIDE as usize).zip(&NODES) {
            for (register, value) in [
                (RING, node.ring),
                (RING + 8, u64::from(RING_ENTRIES)),
                (160, node.fence),
                (168, node.records),
                (176, u64::from(RECORD_ENTRIES)),
            ] {
                set(guest, bank + register, value);
            }
        }
        let baselines = [0, NODE_STRIDE].map(|bank| register(guest, bank + SUBMITTED));
        command(guest, 1, &[VERSION, baselines[0], baselines[1], 0]);
        assert_eq!(register(guest, 48), 1, "the extension is negotiated");
        command(guest, 2, &[0, 0, 0]);
        command(guest, 2, &[1, 1, 0]);
        Self::resume(guest)
    }

    /// Continues a restored extension.
    pub fn resume(guest: &'a Guest) -> Self {
        *guest.ring.borrow_mut() = Some(Channel::of(guest));
        Self { guest }
    }

    pub fn get(&self, register: u64) -> u64 {
        self::register(self.guest, register)
    }

    pub fn set(&self, register: u64, value: u64) {
        self::set(self.guest, register, value);
    }

    /// Runs an adapter or context operation and returns its result.
    pub fn command(&self, op: u64, arguments: &[u64]) -> u64 {
        command(self.guest, op, arguments)
    }

    /// Preempts node 0 with request `id`: the last serial completed, after
    /// which the packets it returned are resubmitted with new serials.
    pub fn preempt(&self, id: u64) -> u64 {
        self.command(5, &[id]);
        let mut completed = None;
        wait(|| {
            completed = self
                .records()
                .iter()
                .find(|r| r.words[3] == 2 && u64::from(r.words[4]) == id)
                .map(|r| r.serial);
            completed.is_some()
        });
        completed.unwrap()
    }

    /// Queues a kernel packet; flag 1 marks a paging packet.
    pub fn submit(&self, payload: &[u8], cid: u32, flags: u32) -> u64 {
        self.submit_as(payload, cid, flags | KERNEL)
    }

    /// Queues a packet from user mode.
    pub fn submit_user(&self, payload: &[u8], cid: u32) -> u64 {
        self.submit_as(payload, cid, 0)
    }

    fn submit_as(&self, payload: &[u8], cid: u32, flags: u32) -> u64 {
        let mut ring = self.guest.ring.borrow_mut();
        ring.as_mut()
            .unwrap()
            .submit(self.guest, payload, cid, flags)
    }

    /// Waits for `serial`'s fence.
    pub fn done(&self, serial: u64) {
        wait(|| self.fence() >= serial);
        assert_eq!(self.get(COMPLETED), self.fence());
    }

    /// Runs a kernel command buffer on context 0 and waits for its fence.
    pub fn execute(&self, commands: &[u32]) {
        self.done(self.submit(&bytes(commands), 0, 0));
    }

    /// Runs a paging packet to completion.
    pub fn page(&self, packet: &[u8]) {
        self.done(self.submit(packet, 0, 1));
    }

    /// The fence word in guest memory.
    pub fn fence(&self) -> u64 {
        self.guest.read64(NODES[0].fence)
    }

    /// The last serial submitted.
    pub fn serial(&self) -> u64 {
        self.guest.ring.borrow().as_ref().unwrap().serial
    }

    /// Takes the fault records.
    pub fn records(&self) -> Vec<Record> {
        records(self.guest)
    }

    /// Commits `mode` and `pitch` for display `source` alone.
    pub fn set_mode(&self, source: usize, mode: u64, pitch: u64) {
        const TABLE: u64 = 0x36_0000;
        let mut entries = [(0, 0); 16];
        entries[source] = (mode, pitch);
        let table: Vec<u8> = entries
            .iter()
            .flat_map(|&(mode, pitch)| [mode, pitch])
            .flat_map(u64::to_le_bytes)
            .collect();
        self.guest.write(TABLE, &table);
        self.command(13, &[TABLE, 1 << source, 0, 0]);
    }
}
