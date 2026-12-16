//! The display's leases on Linux: BGRA pictures in memfds the VMM maps. The
//! graphics device in the VMM's process names a lease by the address of its
//! [`Image`].

/// A lease's picture: `height` rows of `stride` bytes at `pixels`, mapped
/// from the memfd `fd`, which both stay open while the lease exists.
#[repr(C)]
pub struct Image {
    pub pixels: *mut u8,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
    pub fd: i32,
}

/// A head's picture, its memfd in the message's `SCM_RIGHTS`.
pub const FRAME_MESSAGE: u32 = 0x4452_5046;
/// A head the guest removed, with no memfd.
pub const HEAD_REMOVED: u32 = 0x4452_5052;
/// A head's pointer image in its memfd, its hot spot in `x` and `y` and
/// whether the guest shows it in `primary`.
pub const POINTER_MESSAGE: u32 = 0x4452_5043;

/// A message on the display's `SOCK_SEQPACKET` socket, which the VMM
/// connects to the manager's path, in [`Message::SIZE`] little-endian bytes.
/// Each frame comes back as its `sequence` alone, eight bytes, once the
/// manager's last reader lets it go; the manager keeps pointer images.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub sequence: u64,
    pub head: u32,
    pub x: i32,
    pub y: i32,
    pub primary: bool,
    pub off: bool,
}

impl Message {
    pub const SIZE: usize = 40;

    pub fn encode(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        let words = [
            self.kind,
            self.width,
            self.height,
            self.stride,
            self.sequence as u32,
            (self.sequence >> 32) as u32,
            self.head,
            self.x as u32,
            self.y as u32,
            u32::from(self.primary) | u32::from(self.off) << 1,
        ];
        for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *chunk = word.to_le_bytes();
        }
        bytes
    }

    /// The message in `bytes`, or `None` for a malformed one.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::SIZE {
            return None;
        }
        let words = bytes.as_chunks::<4>().0;
        let word = |at: usize| u32::from_le_bytes(words[at]);
        let flags = word(9);
        (flags < 4).then(|| Self {
            kind: word(0),
            width: word(1),
            height: word(2),
            stride: word(3),
            sequence: u64::from(word(4)) | u64::from(word(5)) << 32,
            head: word(6),
            x: word(7) as i32,
            y: word(8) as i32,
            primary: flags & 1 != 0,
            off: flags & 2 != 0,
        })
    }
}
