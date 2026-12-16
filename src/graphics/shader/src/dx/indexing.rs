//! A uniformly selected view keeps the instruction's type, not the base slot's.
use super::storage::ResourceExtension;
use super::*;

pub(super) fn declared_shape(ty: u8, one: bool) -> Option<ResourceShape> {
    let dimension = match ty & 15 {
        2 => {
            if one {
                2
            } else {
                3
            }
        }
        3 => 6,
        4 => 5,
        5 => {
            if one {
                7
            } else {
                8
            }
        }
        6 => 1,
        TEXTURE_2D_MS => 4,
        TEXTURE_2D_MS_ARRAY => 9,
        TEXTURE_CUBE_ARRAY => 10,
        _ => return None,
    };
    Some(ResourceShape {
        dimension,
        returns: ty >> 4,
    })
}

impl Parser<'_> {
    pub(super) fn normalize_indexed_buffers(&mut self) {
        if !self.indexed_buffers {
            return;
        }
        for slot in 0..128 {
            self.bindings.buffers.insert(
                slot,
                Buffer {
                    indexed: true,
                    ..Buffer::default()
                },
            );
        }
    }

    pub(super) fn resource_index(
        &mut self,
        base: u32,
        mut value: Operand,
    ) -> Result<(u32, Operand), Error> {
        if base < 128 {
            return Ok((base, value));
        }
        // A constant element of a D3D12 range array.
        let Some(token) = value.relative else {
            if self.bindings.root.is_none() {
                return Err(self.error(ErrorKind::Domain));
            }
            let address = self.scratch_register(1)?;
            let base = self.literal([base; 4])?;
            self.emit(instruction(
                Opcode::Mov,
                &[address, operand(IMMEDIATE, base, 0)],
                self.at * 4,
            ))?;
            value = value.with_index(0);
            value.relative = Some(operand(0, address.index(), 0).token);
            return Ok((0, value));
        };
        let mask = (1 << super::root::ELEMENT_BITS) - 1;
        let element = self.range_element(token, base & mask)?;
        let range = self.literal([base & !mask; 4])?;
        self.emit(instruction(
            Opcode::Or,
            &[
                element,
                operand(0, element.index(), 0),
                operand(IMMEDIATE, range, 0),
            ],
            self.at * 4,
        ))?;
        value = value.with_index(0);
        value.relative = Some(operand(0, element.index(), 0).token);
        Ok((0, value))
    }

    /// A scratch register holding the element of a range array that a
    /// register selects. The rewriter keeps the element's constant part as
    /// `register - lower` modulo 2^ELEMENT_BITS, so the sum wraps there: a
    /// range declared above its constant part, as Godot's start at binding *
    /// 100000, would otherwise carry into the range ID.
    pub(super) fn range_element(&mut self, relative: u32, element: u32) -> Result<Operand, Error> {
        let address = self.scratch_register(1)?;
        let first = self.literal([element; 4])?;
        let mask = self.literal([(1 << super::root::ELEMENT_BITS) - 1; 4])?;
        self.emit(instruction(
            Opcode::IAdd,
            &[
                address,
                Operand::from(relative),
                operand(IMMEDIATE, first, 0),
            ],
            self.at * 4,
        ))?;
        self.emit(instruction(
            Opcode::And,
            &[
                address,
                operand(0, address.index(), 0),
                operand(IMMEDIATE, mask, 0),
            ],
            self.at * 4,
        ))?;
        Ok(address)
    }

    pub(super) fn normalize_indexed_resources(&mut self) -> Result<(), Error> {
        if !self.indexed_resources {
            return Ok(());
        }
        let old = std::mem::take(&mut self.bindings.resources);
        let declared: Vec<_> = old
            .iter()
            .map(|r| declared_shape(self.resources[usize::from(r.index)], r.one_dimensional))
            .collect();
        let mut prototypes = BTreeMap::new();
        self.declarations.retain(|i| {
            if i.op == Opcode::Dcl && i.operands[1].kind() == 10 {
                prototypes.insert(i.operands[1].index(), i.operands[0]);
                false
            } else {
                true
            }
        });
        let mask = old
            .iter()
            .filter(|r| r.index < 128)
            .fold(0, |mask, r| mask | r.samplers);
        for slot in 0..128 {
            self.bindings.resources.push(Resource {
                index: slot,
                samplers: mask,
                one_dimensional: self.one_dimensional[usize::from(slot)],
                access: 0,
            });
        }
        let mut mapping = Vec::with_capacity(old.len());
        for r in &old {
            let slot = if r.index < 128 {
                usize::from(r.index)
            } else {
                let slot = self.bindings.resources.len();
                self.bindings.resources.push(*r);
                slot
            };
            self.bindings.resources[slot].access |= r.access;
            mapping.push(slot);
        }
        let prototypes: BTreeMap<_, _> = mapping
            .iter()
            .enumerate()
            .filter(|(slot, _)| old[*slot].index >= 128)
            .filter_map(|(old, &new)| prototypes.get(&old).copied().map(|value| (new, value)))
            .collect();
        for slot in 0..self.bindings.resources.len() {
            let prototype = prototypes
                .get(&slot)
                .copied()
                .unwrap_or(Operand::from(2 << 27));
            self.declarations.push(instruction(
                Opcode::Dcl,
                &[prototype, operand(10, slot, 15)],
                self.at * 4,
            ));
        }
        for i in &mut self.code {
            let Some(index) = i.resource_operand() else {
                continue;
            };
            let old_slot = i.operands[index].index();
            let new_slot = mapping[old_slot];
            let query = matches!(i.op, Opcode::SampleInfo | Opcode::SamplePos);
            if i.resource_shape.is_none() && !query {
                i.resource_shape = declared[old_slot];
            }
            if old[old_slot].index < 128 {
                if query {
                    self.bindings.indexed_shapes |= INDEXED_SAMPLE_QUERY;
                } else if let Some(shape) = i.resource_shape {
                    self.bindings.indexed_shapes |= 1 << shape.index();
                }
            }
            i.operands[index] = i.operands[index].with_index(new_slot);
        }
        Ok(())
    }

    pub(super) fn resource_shape(
        &mut self,
        index: u32,
        value: Operand,
        extension: ResourceExtension,
    ) -> Result<ResourceShape, Error> {
        let packed = index >= 1 << super::root::ELEMENT_BITS;
        if extension.shape.is_none() && (packed || value.relative.is_some()) {
            // SM5.1 leaves an array's shape to its declaration.
            let id = if packed {
                (index >> super::root::ELEMENT_BITS) - 1
            } else {
                index
            } as usize;
            let shape = declared_shape(
                *self
                    .resources
                    .get(id)
                    .ok_or(self.error(ErrorKind::Domain))?,
                self.one_dimensional[id],
            )
            .ok_or(self.error(ErrorKind::Domain))?;
            self.indexed_resources = true;
            return Ok(shape);
        }
        if packed || value.relative.is_some() {
            let [dimension, stride] = extension.shape.ok_or(self.error(ErrorKind::Domain))?;
            let returns = extension.returns.ok_or(self.error(ErrorKind::Domain))?;
            if !(1..=10).contains(&dimension) || stride != 0 {
                return Err(self.error(ErrorKind::Domain));
            }
            self.indexed_resources = true;
            return Ok(ResourceShape {
                dimension: dimension as u8,
                returns: match returns & 15 {
                    3 => 2,
                    4 => 1,
                    _ => 0,
                },
            });
        }
        self.image_extension(extension, index)?;
        declared_shape(
            self.resources[index as usize],
            self.one_dimensional[index as usize],
        )
        .ok_or(self.error(ErrorKind::Domain))
    }
}
