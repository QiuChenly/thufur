//! One immutable constant buffer belongs to the complete shader, including HS phases.
use super::*;

impl Parser<'_> {
    pub(super) fn immediate_declaration(&mut self, token: u32) -> Result<(), Error> {
        let words = self.end - self.at;
        if token != 53 | 3 << 11
            || !words.is_multiple_of(4)
            || words > 4096 * 4
            || self.bindings.immediate_buffer.is_some()
            || self.code.len() != self.phase_start
            || self.stage == Stage::Hull && !self.bindings.tessellation.phases.is_empty()
        {
            return Err(self.error(ErrorKind::Domain));
        }
        self.bindings.immediate_buffer =
            Some(self.words[self.at..self.end].as_chunks::<4>().0.to_vec());
        self.at = self.end;
        Ok(())
    }

    pub(super) fn immediate_source(
        &mut self,
        base: u32,
        mut value: Operand,
    ) -> Result<Operand, Error> {
        let count = self.bindings.immediate_buffer.as_ref().unwrap().len();
        if count == 0 || value.relative.is_none() && base as usize >= count {
            let zero = self.literal([0; 4])?;
            value = value.with_index(zero);
            value.token =
                (value.token & !0x70001900) | ((IMMEDIATE & 7) << 28) | ((IMMEDIATE & 24) << 8);
            value.relative = None;
        } else if base < 4096 {
            value = value.with_index(base as usize);
        } else {
            let address = self.scratch_register(1)?;
            let base = self.literal([base; 4])?;
            self.emit(instruction(
                Opcode::IAdd,
                &[
                    address,
                    Operand::from(value.relative.unwrap()),
                    operand(IMMEDIATE, base, 0),
                ],
                self.at * 4,
            ))?;
            value.relative = Some(operand(0, address.index(), 0).token);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn indexed_data_uses_full_framing_and_rejects_malformed_blocks() {
        let mut words = vec![
            0x00000050,
            0,
            0x1835,
            10,
            1f32.to_bits(),
            2f32.to_bits(),
            3f32.to_bits(),
            4f32.to_bits(),
            5f32.to_bits(),
            6f32.to_bits(),
            7f32.to_bits(),
            8f32.to_bits(),
            0x03000065,
            0x001020f2,
            0,
            0x02000068,
            1,
            0x05000036,
            0x00100012,
            0,
            0x00004001,
            1,
            0x07000036,
            0x001020f2,
            0,
            0x00d09e46,
            0,
            0x0010000a,
            0,
            0x0100003e,
        ];
        words[1] = words.len() as u32;
        let bytes = |words: &[u32]| {
            words
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let (msl, info) = crate::metal::translate(&bytes(&words), 1).unwrap();
        assert!(msl.contains("thufur_immediate_buffer[2]"));
        assert!(msl.contains("< 2u ? as_type<float4>(thufur_immediate_buffer["));
        assert_eq!(info.uniform_count, 0);
        words[3] = 9;
        assert!(crate::dx::parse(&bytes(&words), 1).is_err());
    }
    #[test]
    fn dx_literals_and_code_are_not_limited_by_legacy_storage() {
        let mut words = vec![
            0x50, 0, 0x04000059, 0x00208e46, 0, 0, 0x03000065, 0x001020f2, 0, 0x02000068, 1,
            0x06000036, 0x001000f2, 0, 0x00208e46, 0, 0,
        ];
        for value in 0..16385 {
            words.extend([0x0700001e, 0x001000f2, 0, 0x00100e46, 0, 0x00004001, value]);
        }
        words.extend([0x05000036, 0x001020f2, 0, 0x00100e46, 0, 0x0100003e]);
        words[1] = words.len() as u32;
        let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        assert!(bytes.len() > crate::bytecode::INPUT_BYTES);
        let p = crate::dx::parse(&bytes, 1).unwrap();
        assert!(p.code.len() > 4096);
        assert_eq!(p.immediates.values().filter(|v| v[0] == 4096).count(), 1);
        let (source, info) = crate::metal::translate(&bytes, 1).unwrap();
        assert!(source.contains("4096u, 4096u, 4096u, 4096u"));
        assert_eq!(info.storage_count, 1);
    }
}
