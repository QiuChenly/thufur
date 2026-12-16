use super::{Batch, FIXED, INDEXED_BLEND, TRANSFORMED, coordinates};
use crate::lighting::{self, Prepared};
use std::ffi::CStr;

pub(crate) const TWEENING: u32 = 255;
pub(crate) const ZERO_WEIGHTS: u32 = 256;
pub(crate) fn valid(mode: u32) -> bool {
    matches!(mode, 0..=3 | TWEENING | ZERO_WEIGHTS)
}

pub(super) struct Blend {
    count: usize,
    indexed: bool,
    tween: Option<f64>,
    matrices: [Option<([f64; 16], [f64; 9])>; 4],
}
impl Blend {
    pub fn new(batch: &Batch<'_>) -> Result<Self, &'static CStr> {
        if !valid(batch.blend)
            || batch.blend != 0 && batch.flags & (FIXED | TRANSFORMED) != FIXED
            || batch.blend == TWEENING && !batch.tween_factor.is_finite()
        {
            return Err(c"invalid vertex blending layout");
        }
        let mut blend = Self {
            count: if batch.blend <= 3 {
                batch.blend as usize
            } else {
                0
            },
            indexed: batch.flags & INDEXED_BLEND != 0
                && matches!(batch.blend, 1..=3 | ZERO_WEIGHTS),
            tween: (batch.blend == TWEENING).then_some(f64::from(batch.tween_factor)),
            matrices: [None; 4],
        };
        if let Some((state, _)) = batch.lighting
            && (blend.count != 0 || blend.indexed)
        {
            let mut state = *state;
            state.active = 0;
            for i in if blend.indexed {
                0..4
            } else {
                0..blend.count + 1
            } {
                let matrices = [
                    batch.transforms[if i == 0 { 0 } else { i + 2 }],
                    batch.transforms[1],
                    batch.transforms[2],
                ];
                blend.matrices[i] =
                    lighting::prepare(&state, &matrices).map(|p| (p.world_view, p.normal));
            }
        }
        Ok(blend)
    }
    pub fn tween(&self, first: [f32; 4], second: Option<[f32; 4]>) -> [f32; 4] {
        if let (Some(t), Some(second)) = (self.tween, second) {
            std::array::from_fn(|i| {
                t.mul_add(
                    f64::from(second[i]) - f64::from(first[i]),
                    f64::from(first[i]),
                ) as f32
            })
        } else {
            first
        }
    }
    pub fn weights(&self, input: Option<([f32; 4], usize)>) -> Result<[f64; 4], &'static CStr> {
        let mut weights = [0.; 4];
        weights[self.count] = 1.;
        if self.count != 0 {
            let (input, components) = input.ok_or(c"vertex blending requires blend weights")?;
            if components < self.count || input[..self.count].iter().any(|v| !v.is_finite()) {
                return Err(c"vertex blending requires enough finite weights");
            }
            for i in 0..self.count {
                weights[i] = f64::from(input[i]);
                weights[self.count] -= weights[i];
            }
        }
        Ok(weights)
    }
    pub fn indices(&self, input: Option<[f32; 4]>) -> Result<[usize; 4], &'static CStr> {
        let mut indices = [0, 1, 2, 3];
        if self.indexed {
            let input = input.ok_or(c"indexed vertex blending requires blend indices")?;
            for i in 0..=self.count {
                if !input[i].is_finite()
                    || !(0. ..=3.).contains(&input[i])
                    || input[i].fract() != 0.
                {
                    return Err(c"vertex blend index exceeds WORLD0..3");
                }
                indices[i] = input[i] as usize;
            }
        }
        Ok(indices)
    }
    pub fn position(
        &self,
        input: [f32; 4],
        weights: &[f64; 4],
        indices: &[usize; 4],
        matrices: &[[u32; 16]; 6],
    ) -> ([f32; 4], [f32; 4]) {
        if self.count == 0 && !self.indexed {
            return coordinates::transform(input, matrices[..3].try_into().unwrap());
        }
        let mut world = [0.; 4];
        for (i, &weight) in weights[..=self.count].iter().enumerate() {
            if weight == 0. {
                continue;
            }
            let index = indices[i];
            let value = coordinates::matrix_transform(
                input,
                &matrices[if index == 0 { 0 } else { index + 2 }],
            );
            for c in 0..4 {
                world[c] = weight.mul_add(f64::from(value[c]), world[c]);
            }
        }
        let eye = coordinates::matrix_transform(world.map(|v| v as f32), &matrices[1]);
        (coordinates::matrix_transform(eye, &matrices[2]), eye)
    }
    pub fn lighting(
        &self,
        weights: &[f64; 4],
        indices: &[usize; 4],
        draw: &mut Prepared,
    ) -> Result<(), &'static CStr> {
        if self.count == 0 && !self.indexed {
            return Ok(());
        }
        draw.world_view = [0.; 16];
        draw.normal = [0.; 9];
        for i in 0..=self.count {
            if weights[i] == 0. {
                continue;
            }
            let (eye, normal) = self.matrices[indices[i]]
                .ok_or(c"vertex blending needs invertible affine world matrices")?;
            for (out, value) in draw.world_view.iter_mut().zip(eye) {
                *out = weights[i].mul_add(value, *out);
            }
            for (out, value) in draw.normal.iter_mut().zip(normal) {
                *out = weights[i].mul_add(value, *out);
            }
        }
        Ok(())
    }
}
