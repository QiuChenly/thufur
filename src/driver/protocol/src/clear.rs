//! Native view clears use float color words and exclusive rectangle edges.
use crate::registers::{CLEAR_HEADER_WORDS, CLEAR_RECTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}
impl Rect {
    pub fn words(self) -> [u32; 4] {
        [self.left, self.top, self.right, self.bottom]
    }
    pub fn valid(self, width: u32, height: u32) -> bool {
        self.left < self.right
            && self.top < self.bottom
            && self.right <= width
            && self.bottom <= height
    }
    pub fn clipped(rect: [i32; 4], width: u32, height: u32) -> Option<Self> {
        let [left, top, right, bottom] = rect;
        let r = Self {
            left: (left.max(0) as u32).min(width),
            top: (top.max(0) as u32).min(height),
            right: (right.max(0) as u32).min(width),
            bottom: (bottom.max(0) as u32).min(height),
        };
        r.valid(width, height).then_some(r)
    }
}

pub fn valid(words: &[u32], width: u32, height: u32) -> bool {
    words.len() >= CLEAR_HEADER_WORDS
        && matches!(words[0], 1 | 2 | 4 | 5 | 6 | 7)
        && words[1] != u32::MAX
        && words[6] as usize <= CLEAR_RECTS
        && words.len() == CLEAR_HEADER_WORDS + words[6] as usize * 4
        && width != 0
        && height != 0
        && words[CLEAR_HEADER_WORDS..]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|r| {
                Rect {
                    left: r[0],
                    top: r[1],
                    right: r[2],
                    bottom: r[3],
                }
                .valid(width, height)
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rectangles_clip_without_turning_an_empty_list_into_a_whole_clear() {
        assert_eq!(
            Rect::clipped([-4, 2, 20, 6], 8, 8).unwrap().words(),
            [0, 2, 8, 6]
        );
        assert!(Rect::clipped([2, 2, 2, 6], 8, 8).is_none());
        assert!(Rect::clipped([9, 0, 20, 8], 8, 8).is_none());
        let mut words = [1, 0, 0, 0, 0, 0, 1, 0, 2, 8, 6];
        assert!(valid(&words, 8, 8));
        words[9] = 9;
        assert!(!valid(&words, 8, 8));
        words[6] = 0;
        assert!(!valid(&words, 8, 8));
        assert!(valid(&words[..7], 8, 8));
    }
}
