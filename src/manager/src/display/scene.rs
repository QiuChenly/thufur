//! A bounded set of independent display leases; desktop bounds never allocate pixels.
#![forbid(unsafe_code)]
use super::{Frame, Pointer};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub(super) struct Scene {
    frames: BTreeMap<u32, Arc<Frame>>,
    pointers: BTreeMap<u32, Arc<Pointer>>,
    sequence: u64,
}

/// The first head that shows one guest window rather than a display.
const FIRST_WINDOW_HEAD: u32 = 8;

pub struct Snapshot {
    pub frames: Vec<Arc<Frame>>,
    /// The guest windows' own heads, which are no part of its desktop.
    pub windows: Vec<Arc<Frame>>,
    /// The guest's pointer: the one a display shows, else the last one
    /// hidden.
    pub pointer: Option<Arc<Pointer>>,
    pub sequence: u64,
    pub x: i64,
    pub y: i64,
    pub width: u64,
    pub height: u64,
}

fn bounds(heads: impl Iterator<Item = ([i32; 2], [u32; 2])>) -> (i64, i64, u64, u64) {
    let mut rectangle: Option<[i64; 4]> = None;
    for ([x, y], [width, height]) in heads {
        let next = [
            i64::from(x),
            i64::from(y),
            i64::from(x) + i64::from(width),
            i64::from(y) + i64::from(height),
        ];
        rectangle = Some(rectangle.map_or(next, |r| {
            [
                r[0].min(next[0]),
                r[1].min(next[1]),
                r[2].max(next[2]),
                r[3].max(next[3]),
            ]
        }));
    }
    rectangle.map_or((0, 0, 0, 0), |r| {
        (r[0], r[1], (r[2] - r[0]) as u64, (r[3] - r[1]) as u64)
    })
}

impl Scene {
    pub fn update(&mut self, frame: Arc<Frame>, removed: bool) {
        self.sequence = frame.sequence();
        if removed {
            self.frames.remove(&frame.head());
            self.pointers.remove(&frame.head());
        } else {
            self.frames.insert(frame.head(), frame);
        }
    }
    pub fn pointer(&mut self, pointer: Arc<Pointer>) {
        self.sequence = pointer.sequence();
        self.pointers.insert(pointer.head(), pointer);
    }
    pub fn snapshot(&self, after: u64) -> Option<Arc<Snapshot>> {
        if self.sequence == after {
            return None;
        }
        let (x, y, width, height) = bounds(
            self.desktop()
                .map(|f| (f.origin(), [f.width(), f.height()])),
        );
        Some(Arc::new(Snapshot {
            frames: self.desktop().cloned().collect(),
            windows: self
                .frames
                .range(FIRST_WINDOW_HEAD..)
                .map(|(_, f)| Arc::clone(f))
                .collect(),
            pointer: self
                .pointers
                .values()
                .max_by_key(|p| (p.visible(), p.sequence()))
                .cloned(),
            sequence: self.sequence,
            x,
            y,
            width,
            height,
        }))
    }
    fn desktop(&self) -> impl Iterator<Item = &Arc<Frame>> {
        self.frames.range(..FIRST_WINDOW_HEAD).map(|(_, f)| f)
    }
    pub fn primary(&self) -> Option<Arc<Frame>> {
        self.desktop()
            .find(|f| f.primary())
            .or_else(|| self.desktop().next())
            .cloned()
    }
    pub fn pool_bytes(&self) -> u64 {
        self.frames.values().map(|f| f.pool_bytes()).sum()
    }
}
