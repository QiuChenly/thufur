use std::ffi::CStr;
use zerocopy::FromZeros;

#[derive(Clone, Copy, FromZeros)]
#[repr(C)]
pub struct State {
    pub enabled: u32,
    pub mode: u32,
    pub color: u32,
    pub start: f32,
    pub end: f32,
    pub density: f32,
    pub range: u32,
}

#[derive(Clone, Copy, Default, FromZeros)]
#[repr(C)]
pub struct Draw {
    pub mode: u32,
    pub start: f32,
    pub end: f32,
    pub density: f32,
    pub matrix: [[f32; 4]; 4],
}
impl Draw {
    pub fn valid(&self) -> bool {
        self.mode & !127 == 0
            && self.mode & 7 <= 3
            && self.mode & 24 != 24
            && (self.mode & 64 == 0 || self.mode & 56 == 8)
            && (self.mode & 7 != 0 || self.mode == 0)
            && self.start.is_finite()
            && self.end.is_finite()
            && self.density.is_finite()
            && self.density >= 0.
            && (self.mode & 7 != 3 || self.density > 0.)
            && self.matrix.iter().flatten().all(|value| value.is_finite())
    }
}

pub(crate) fn value_valid(id: u32, value: u32) -> bool {
    match id {
        6 | 46 => value <= 1,
        16..=18 => f32::from_bits(value).is_finite() && (id != 18 || f32::from_bits(value) >= 0.),
        25 => true,
        28 => {
            (1..=4).contains(&(value & 0xffff))
                && (1..=2).contains(&((value >> 16) & 255))
                && (1..=2).contains(&(value >> 24))
        }
        _ => false,
    }
}

impl State {
    pub(crate) fn vertex(&self) -> bool {
        self.mode & 0xffff == 4 || (self.mode >> 16) & 255 == 1
    }

    pub fn valid(&self) -> bool {
        self.enabled <= 1
            && self.range <= 1
            && value_valid(28, self.mode)
            && self.start.is_finite()
            && self.end.is_finite()
            && self.density.is_finite()
            && self.density >= 0.
    }

    pub fn plan(&self, projection: &[u32; 16], flags: u32) -> Result<Draw, &'static CStr> {
        if !self.valid() {
            return Err(c"invalid fog state");
        }
        let mut draw = Draw {
            start: self.start,
            end: self.end,
            density: self.density,
            ..Draw::default()
        };
        if !self.vertex() {
            draw.mode = self.mode & 0xffff;
            if draw.mode == 3 {
                draw.density = self.start.abs().max(self.end.abs()).max(f32::MIN_POSITIVE);
                draw.start /= draw.density;
                draw.end /= draw.density;
            }
            if flags & 1 != 0 {
                draw.mode |= 32;
            }
            if self.mode >> 24 == 2 {
                draw.mode |= 8;
                if flags & 2 != 0 {
                    draw.mode |= 64;
                } else if draw.mode & 7 == 3 || self.density != 0. {
                    draw.matrix = inverse(projection)
                        .ok_or(c"range fog requires an invertible projection")?;
                }
            } else if [3, 7, 11].iter().all(|&i| projection[i] & 0x7fffffff == 0)
                && projection[15] == 1f32.to_bits()
            {
                draw.mode |= 16;
            }
        }
        Ok(draw)
    }

    pub(crate) fn coordinate(
        &self,
        eye: [f32; 4],
        clip: [f32; 4],
        alpha: f32,
        transformed: bool,
    ) -> [f32; 4] {
        if !self.vertex() {
            return if self.mode >> 24 == 2 && !transformed {
                eye
            } else {
                clip
            };
        }
        let factor = if transformed || self.mode & 0xffff == 4 {
            f64::from(alpha)
        } else {
            let distance = if self.range != 0 || self.mode >> 24 == 2 {
                eye[..3]
                    .iter()
                    .map(|&v| f64::from(v).powi(2))
                    .sum::<f64>()
                    .sqrt()
            } else {
                f64::from(eye[2]).abs()
            };
            match self.mode & 0xffff {
                1 => (-f64::from(self.density) * distance).exp(),
                2 => (-(f64::from(self.density) * distance).powi(2)).exp(),
                3 if self.end == self.start => f64::from(u8::from(distance < f64::from(self.end))),
                3 => {
                    (f64::from(self.end) - distance) / (f64::from(self.end) - f64::from(self.start))
                }
                _ => unreachable!(),
            }
        };
        [factor.clamp(0., 1.) as f32, 0., 0., 0.]
    }
}

pub(crate) fn inverse(words: &[u32; 16]) -> Option<[[f32; 4]; 4]> {
    let mut rows = [[0.; 8]; 4];
    for (r, row) in rows.iter_mut().enumerate() {
        for c in 0..4 {
            row[c] = f64::from(f32::from_bits(words[r * 4 + c]));
        }
        row[r + 4] = 1.;
    }
    for c in 0..4 {
        let pivot = (c..4).max_by(|&a, &b| rows[a][c].abs().total_cmp(&rows[b][c].abs()))?;
        rows.swap(c, pivot);
        let divisor = rows[c][c];
        if divisor == 0. || !divisor.is_finite() {
            return None;
        }
        for v in &mut rows[c] {
            *v /= divisor;
        }
        let pivot = rows[c];
        for (r, row) in rows.iter_mut().enumerate() {
            if r == c {
                continue;
            }
            let scale = row[c];
            for (v, p) in row.iter_mut().zip(pivot) {
                *v -= scale * p;
            }
        }
    }
    let mut columns = [[0.; 4]; 4];
    for (c, column) in columns.iter_mut().enumerate() {
        for r in 0..4 {
            column[r] = rows[r][c + 4] as f32;
            if !column[r].is_finite() {
                return None;
            }
        }
    }
    Some(columns)
}
