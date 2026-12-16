use super::{FixedState, disabled, operation};

pub(super) const ONE: u32 = 33;
pub(super) fn coefficients(stage: u32) -> [u32; 4] {
    std::array::from_fn(|i| 1 + 4 * stage + i as u32)
}

fn color(value: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|shift| ((value >> shift) & 255) as f32 / 255.)
}

pub fn constants(state: &FixedState, factor: u32, colors: &[u32; 8], output: &mut [[f32; 4]; 58]) {
    let state = &state.effective();
    output[0] = color(factor);
    output[ONE as usize] = [0., 0., 1., 0.];
    for stage in 0..8 {
        output[34 + stage] = color(colors[stage]);
        output[42 + 2 * stage] = std::array::from_fn(|i| f32::from_bits(state.bump[stage][i]));
        output[43 + 2 * stage] = [
            f32::from_bits(state.bump[stage][4]),
            f32::from_bits(state.bump[stage][5]),
            0.,
            0.,
        ];
        let values = state.stages[stage];
        for (i, id) in [values[0], values[0], values[0], values[3]]
            .into_iter()
            .enumerate()
        {
            let op = operation(if stage == 0 && disabled(state, 0) {
                2
            } else {
                id
            });
            for (register, value) in coefficients(stage as u32).into_iter().zip(op.coefficients) {
                output[register as usize][i] = value;
            }
        }
    }
}
