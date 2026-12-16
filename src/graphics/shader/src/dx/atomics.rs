//! Atomic memory operations normalize to one returned scalar, including discarded results.
use super::*;

impl Parser<'_> {
    fn atomic_result(&mut self) -> Result<Operand, Error> {
        if self.words.get(self.at) == Some(&0x0000d000) {
            self.read()?;
            return self.scratch_register(1);
        }
        let encoded = *self
            .words
            .get(self.at)
            .ok_or(self.error(ErrorKind::Framing))?;
        let RawOperand {
            kind,
            value: result,
            ..
        } = self.raw_operand()?;
        if !matches!(kind, 0 | 3)
            || encoded & 15 != 2
            || result.mask().count_ones() != 1
            || result.token & 0x0f00_0000 != 0
        {
            return Err(self.error(ErrorKind::Operands));
        }
        Ok(result)
    }

    pub(super) fn counter_instruction(&mut self, opcode: u32, token: u32) -> Result<(), Error> {
        if self.bindings.model != 0x50 || token & 0x00ff_f800 != 0 {
            return Err(self.error(ErrorKind::Domain));
        }
        let result = self.atomic_result()?;
        let encoded = *self
            .words
            .get(self.at)
            .ok_or(self.error(ErrorKind::Framing))?;
        let RawOperand {
            kind,
            value: resource,
            ..
        } = self.raw_operand()?;
        if kind != 30
            || encoded & 0xfff != 0
            || resource.token & 0x0f00_0000 != 0
            || resource.relative.is_some()
        {
            return Err(self.error(ErrorKind::Operands));
        }
        let operation = if opcode == 178 {
            CounterOperation::Allocate
        } else {
            CounterOperation::Consume
        };
        let error = self.error(ErrorKind::Domain);
        let buffer = self
            .bindings
            .buffers
            .get_mut(&(resource.index() as u32))
            .ok_or(error)?;
        if buffer.stride == 0 || buffer.counter_operation.is_some_and(|old| old != operation) {
            return Err(error);
        }
        buffer.counter_operation = Some(operation);
        if buffer.counter == Counter::None {
            buffer.counter = Counter::Append;
        }
        let op = if opcode == 178 {
            Opcode::CounterAllocate
        } else {
            Opcode::CounterConsume
        };
        self.emit(instruction(op, &[result, resource], self.at * 4))
    }

    pub(super) fn atomic_instruction(&mut self, opcode: u32, token: u32) -> Result<(), Error> {
        use Opcode::*;
        if self.bindings.model != 0x50 || token & 0x00ff_f800 != 0 {
            return Err(self.error(ErrorKind::Domain));
        }
        let result = if opcode >= 180 {
            self.atomic_result()?
        } else {
            self.scratch_register(1)?
        };
        let encoded = *self
            .words
            .get(self.at)
            .ok_or(self.error(ErrorKind::Framing))?;
        let RawOperand {
            kind,
            value: resource,
            ..
        } = self.raw_operand()?;
        if !matches!(kind, 30 | 31) || encoded & 0xfff != 0 || resource.token & 0x0f00_0000 != 0 {
            return Err(self.error(ErrorKind::Operands));
        }
        let op = match opcode {
            169 | 181 => AtomicAnd,
            170 | 182 => AtomicOr,
            171 | 183 => AtomicXor,
            172 | 185 => AtomicCompareExchange,
            173 | 180 => AtomicAdd,
            174 | 186 => AtomicIMax,
            175 | 187 => AtomicIMin,
            176 | 188 => AtomicUMax,
            177 | 189 => AtomicUMin,
            184 => AtomicExchange,
            _ => unreachable!(),
        };
        let key = resource.index() as u32;
        let (resource, lanes, typed) = if let Some(image) = self.uav_images.get(&key) {
            let lanes = match image.dimension {
                2 => 1,
                3 | 7 => 3,
                _ => 7,
            };
            let typed = Some(image.returns);
            let physical = self.texture(key, u8::MAX, None)?;
            self.bindings.resources[physical].access |= RESOURCE_READ | RESOURCE_ATOMIC;
            if resource.relative.is_some() {
                self.bindings.resources[physical].access |= RESOURCE_INDEXED;
            }
            let mut texture = operand(10, physical, 0);
            texture.relative = resource.relative;
            (texture, lanes, typed)
        } else {
            if resource.relative.is_some() {
                let error = self.error(ErrorKind::Domain);
                self.bindings.buffers.get_mut(&key).ok_or(error)?.element = true;
            }
            let (stride, typed) = if resource.kind() == SHARED {
                self.bindings
                    .compute
                    .shared
                    .get(&key)
                    .map(|b| (b.stride, None))
            } else {
                self.bindings.buffers.get(&key).map(|b| (b.stride, b.typed))
            }
            .ok_or(self.error(ErrorKind::Domain))?;
            (resource, if stride == 0 { 1 } else { 3 }, typed)
        };
        if typed == Some(5) && op != AtomicExchange {
            return Err(self.error(ErrorKind::Domain));
        }
        if resource.kind() == STORAGE && typed.is_some() {
            self.bindings.buffers.get_mut(&key).unwrap().typed_read = true;
        }
        let mut args = vec![result, resource, self.source()?];
        while args.len() < op.operands() {
            let encoded = *self
                .words
                .get(self.at)
                .ok_or(self.error(ErrorKind::Framing))?;
            if encoded & 3 != 1 && !(encoded & 3 == 2 && (encoded >> 2) & 3 == 2) {
                return Err(self.error(ErrorKind::Operands));
            }
            args.push(self.source()?);
        }
        let mut i = instruction(op, &args, self.at * 4);
        i.token |= lanes << 16;
        self.emit(i)
    }
}

impl Parser<'_> {
    /// The private 64-bit atomic instruction (`atomic::OPCODE`) on a UAV or
    /// groupshared memory: its result is a register's first two lanes, and its
    /// values are read from the first two lanes of theirs. A typed resource
    /// holds each value as an integer format's two 32-bit channels.
    pub(super) fn wide_atomic_instruction(&mut self, token: u32) -> Result<(), Error> {
        use thufur_driver_protocol::dx12::atomic::{CONTROLS, Operation};
        if self.bindings.model != 0x50 || token & 0x00ff_f800 & !CONTROLS != 0 {
            return Err(self.error(ErrorKind::Domain));
        }
        let operation = Operation::of(token).ok_or(self.error(ErrorKind::Opcode))?;
        let encoded = *self
            .words
            .get(self.at)
            .ok_or(self.error(ErrorKind::Framing))?;
        let RawOperand {
            kind,
            value: result,
            ..
        } = self.raw_operand()?;
        if kind != 0 || encoded & 15 != 2 || result.mask() != 3 || result.token & 0x0f00_0000 != 0 {
            return Err(self.error(ErrorKind::Operands));
        }
        let encoded = *self
            .words
            .get(self.at)
            .ok_or(self.error(ErrorKind::Framing))?;
        let RawOperand {
            kind,
            value: resource,
            ..
        } = self.raw_operand()?;
        if !matches!(kind, 30 | 31)
            || encoded & 0xfff != 0
            || resource.token & 0x0f00_0000 != 0
            || resource.relative.is_some()
        {
            return Err(self.error(ErrorKind::Operands));
        }
        let key = resource.index() as u32;
        let integer = |returns: Option<u32>| matches!(returns, None | Some(3 | 4));
        let (resource, lanes) = if let Some(image) = self.uav_images.get(&key) {
            if !integer(Some(image.returns)) {
                return Err(self.error(ErrorKind::Domain));
            }
            let lanes = match image.dimension {
                2 => 1,
                3 | 7 => 3,
                _ => 7,
            };
            // Metal reads and writes the texels in place, under a lock.
            let physical = self.texture(key, u8::MAX, None)?;
            self.bindings.resources[physical].access |= RESOURCE_READ | RESOURCE_WRITE;
            (operand(10, physical, 0), lanes)
        } else {
            let stride = if resource.kind() == SHARED {
                self.bindings.compute.shared.get(&key).map(|b| b.stride)
            } else {
                self.bindings
                    .buffers
                    .get(&key)
                    .filter(|b| integer(b.typed))
                    .map(|b| b.stride)
            }
            .ok_or(self.error(ErrorKind::Domain))?;
            (resource, if stride == 0 { 1 } else { 3 })
        };
        let op = if operation == Operation::CompareExchange {
            Opcode::WideAtomicCompareExchange
        } else {
            Opcode::WideAtomic
        };
        let mut args = vec![result, resource, self.source()?];
        while args.len() < op.operands() {
            args.push(self.source()?);
        }
        let mut i = instruction(op, &args, self.at * 4);
        i.token |= lanes << 16 | (operation as u32) << 20;
        self.emit(i)
    }
}
