//! Streams share the output register file while retaining separate interfaces.
use super::*;
use crate::program::Declaration;

#[derive(Default)]
pub(crate) struct Geometry {
    pub input: u32,
    pub output: u32,
    pub vertices: u32,
    pub instances: Option<u32>,
    pub instance_input: bool,
    pub declared_streams: u32,
    pub current_stream: u32,
    pub topologies: [u32; 4],
    pub outputs: [Vec<Instruction>; 4],
}

impl Geometry {
    pub fn instances(&self) -> u32 {
        self.instances.unwrap_or(1)
    }
    pub fn streams(&self) -> u32 {
        if self.declared_streams == 0 {
            1
        } else {
            self.declared_streams
        }
    }
    pub fn input_vertices(&self) -> u32 {
        match self.input {
            1 => 1,
            2 => 2,
            3 => 3,
            6 => 4,
            7 => 6,
            _ => 0,
        }
    }
    pub fn raster_outputs(
        &self,
        major: u8,
        stream: u32,
    ) -> Result<BTreeMap<u8, Vec<Declaration>>, Error> {
        let mut p = Program::from_code(
            Stage::Geometry,
            major,
            self.outputs
                .get(stream as usize)
                .ok_or(Error {
                    offset: 0,
                    kind: ErrorKind::Domain,
                })?
                .clone(),
        )?;
        for d in p.outputs.values_mut().flatten() {
            if !d.semantic.system() {
                d.mask = 15;
            }
        }
        Ok(p.outputs)
    }
    pub fn masks(&self, stream: u32) -> [u8; 32] {
        let mut masks = [0; 32];
        for i in &self.outputs[stream as usize] {
            masks[i.operands[1].index()] |= i.operands[1].mask();
        }
        masks
    }
}

impl Parser<'_> {
    pub(super) fn geometry_stream(&mut self, token: u32) -> Result<(), Error> {
        if self.stage != Stage::Geometry || self.bindings.model != 0x50 || token & 0x00fff800 != 0 {
            return Err(self.error(ErrorKind::Domain));
        }
        let stream = self.stream_index()?;
        let g = &mut self.bindings.geometry;
        if g.declared_streams & (1 << stream) != 0
            || g.declared_streams == 0 && (g.output != 0 || !g.outputs[0].is_empty())
        {
            return Err(self.error(ErrorKind::Domain));
        }
        g.declared_streams |= 1 << stream;
        g.current_stream = stream;
        self.stream_declared = true;
        Ok(())
    }

    pub(super) fn geometry_declaration(&mut self, opcode: u32, token: u32) -> Result<(), Error> {
        if self.stage != Stage::Geometry {
            return Err(self.error(ErrorKind::Domain));
        }
        let value = if opcode == 94 {
            self.read()?
        } else {
            (token >> 11) & 63
        };
        let valid = match opcode {
            92 => matches!(value, 1 | 3 | 5),
            93 => matches!(value, 1 | 2 | 3 | 6 | 7),
            _ => (1..=1024).contains(&value),
        };
        let g = &mut self.bindings.geometry;
        let field = match opcode {
            92 => &mut g.topologies[g.current_stream as usize],
            93 => &mut g.input,
            _ => &mut g.vertices,
        };
        if !valid
            || *field != 0
            || token & 0x00fff800 & if opcode == 94 { u32::MAX } else { !0x1f800 } != 0
        {
            return Err(self.error(ErrorKind::Domain));
        }
        *field = value;
        if opcode == 92 && g.output == 0 {
            g.output = value;
        }
        Ok(())
    }

    pub(super) fn geometry_output(&mut self, usage: u32, a: Operand) -> Result<(), Error> {
        let declarations =
            &mut self.bindings.geometry.outputs[self.bindings.geometry.current_stream as usize];
        if declarations
            .iter()
            .any(|i| i.operands[1].index() == a.index() && i.operands[1].mask() & a.mask() != 0)
        {
            return Err(self.error(ErrorKind::Domain));
        }
        // Compilers pack varyings, declaring a register's lanes one group at a time.
        if let Some(previous) = declarations
            .iter_mut()
            .find(|i| i.operands[0].token == usage && i.operands[1].index() == a.index())
        {
            previous.operands[1].token |= a.token & 0x000f0000;
        } else {
            declarations.push(instruction(
                Opcode::Dcl,
                &[Operand::from(usage), a],
                self.at * 4,
            ));
        }
        // The executable register file is the union, independent of stream semantics.
        if let Some(old) = self.declarations.iter_mut().find(|i| {
            i.op == Opcode::Dcl && i.operands[1].kind() == 6 && i.operands[1].index() == a.index()
        }) {
            old.operands[1].token |= a.token & 0x000f0000;
        } else {
            self.declarations.push(instruction(
                Opcode::Dcl,
                &[Operand::from(5 | (a.index() as u32) << 16), a],
                self.at * 4,
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stream_interfaces_and_topology_validation() {
        let mut words = vec![0x00020050, 0, 0x0100185d, 0x0200005e, 1];
        for stream in 0..4 {
            words.extend([
                0x0300008f, 0x00110000, stream, 0x0100085c, 0x04000067, 0x001020f2, stream, 1,
            ]);
        }
        words.extend([0x03000075, 0x00110000, 2, 0x0100003e]);
        words[1] = words.len() as u32;
        let bytes = |words: &[u32]| {
            words
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let (_, info) = crate::metal::translate_stream(&bytes(&words), 2, 2).unwrap();
        assert_eq!((info.geometry_streams, info.position_register), (15, 2));
        // Multiple streams are point-only; each stream declaration is unique.
        words[8] = 0x0100185c;
        assert!(crate::dx::parse(&bytes(&words), 2).is_err());
        words[8] = 0x0100085c;
        words[15] = 0;
        assert!(crate::dx::parse(&bytes(&words), 2).is_err());
    }
}
