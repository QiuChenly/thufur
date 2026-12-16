//! Fold only shader-local constants, after the original program is validated.
use super::Routines;
use crate::bytecode::{Instruction, Opcode};
use std::collections::BTreeSet;

impl Routines {
    pub(crate) fn simplify(&self, code: &[Instruction]) -> Option<Vec<Instruction>> {
        use Opcode::*;
        if self.labels.is_empty() && !code.iter().any(|i| matches!(i.op, Def | DefB | DefI)) {
            return None;
        }
        let mut booleans = [None; 16];
        let mut integers = [None; 16];
        let literals = crate::program::comparison_literals(code);
        for i in code {
            if i.op == DefB
                && let Some(value) = booleans.get_mut(i.operands[0].index())
            {
                *value = Some(i.operands[1].token != 0);
            }
            if i.op == DefI
                && let Some(value) = integers.get_mut(i.operands[0].index())
            {
                *value = Some(i.operands[1].token);
            }
        }
        let mut keep = vec![true; code.len()];
        for range in std::iter::once(&self.main).chain(self.labels.values()) {
            let mut active = true;
            let mut frames = Vec::new();
            for at in range.clone() {
                let i = code[at];
                let source = i.operands[usize::from(i.op == CallNz)];
                let condition = (source.kind() == 14)
                    .then(|| booleans.get(source.index()).copied().flatten())
                    .flatten()
                    .map(|value| value != ((source.token >> 24) & 15 == 13));
                match i.op {
                    If | IfC | Loop | Rep => {
                        let known = match i.op {
                            If => condition,
                            IfC => i.literal_comparison(|r| literals.get(&r).copied()),
                            Loop | Rep => (integers
                                .get(i.operands[usize::from(i.op == Loop)].index())
                                == Some(&Some(0)))
                            .then_some(false),
                            _ => None,
                        };
                        keep[at] = active && known.is_none();
                        frames.push((active, known));
                        active &= known.unwrap_or(true);
                    }
                    Else => {
                        let &(parent, known) = frames.last().unwrap();
                        keep[at] = parent && known.is_none();
                        active = parent && !known.unwrap_or(false);
                    }
                    EndIf | EndLoop | EndRep => {
                        let (parent, known) = frames.pop().unwrap();
                        keep[at] = parent && known.is_none();
                        active = parent;
                    }
                    _ => keep[at] = active && !(i.op == CallNz && condition == Some(false)),
                }
            }
        }
        let mut reachable = vec![false; code.len()];
        reachable[self.main.clone()].fill(true);
        let mut seen = BTreeSet::new();
        let mut pending = vec![self.main.clone()];
        while let Some(range) = pending.pop() {
            for at in range {
                let i = code[at];
                if keep[at] && matches!(i.op, Call | CallNz) && seen.insert(i.operands[0].index()) {
                    let range = self.labels[&i.operands[0].index()].clone();
                    reachable[range.start - 1..range.end].fill(true);
                    pending.push(range);
                }
            }
        }
        for (keep, reachable) in keep.iter_mut().zip(reachable) {
            *keep &= reachable;
        }
        let mut floats = [0u32; 8];
        let mut boolean_reads = 0u32;
        let mut integer_reads = 0u32;
        for (i, &kept) in code.iter().zip(&keep) {
            if !kept {
                continue;
            }
            if matches!(i.op, Loop | Rep)
                && let Some(bit) =
                    1u32.checked_shl(i.operands[usize::from(i.op == Loop)].index() as u32)
            {
                integer_reads |= bit;
            }
            for (at, operand) in i.operands[..i.count].iter().enumerate() {
                if !i.value_source(at) {
                    continue;
                }
                match operand.kind() {
                    2 if operand.relative.is_some() => floats.fill(u32::MAX),
                    2 if operand.index() < 256 => {
                        floats[operand.index() / 32] |= 1 << (operand.index() % 32);
                    }
                    14 if operand.index() < 16 => boolean_reads |= 1 << operand.index(),
                    _ => {}
                }
            }
        }
        // Unused Boolean/integer literals already need no native binding.
        // Avoid rebuilding metadata solely to remove their declarations.
        if keep.iter().all(|&kept| kept)
            && !code.iter().any(|i| {
                let index = i.operands[0].index();
                i.op == Def && index < 256 && floats[index / 32] & (1 << (index % 32)) == 0
            })
        {
            return None;
        }
        for (i, keep) in code.iter().zip(&mut keep) {
            let index = i.operands[0].index();
            *keep &= match i.op {
                Def if index < 256 => floats[index / 32] & (1 << (index % 32)) != 0,
                DefB if index < 16 => boolean_reads & (1 << index) != 0,
                DefI if index < 16 => integer_reads & (1 << index) != 0,
                _ => true,
            };
        }
        Some(
            code.iter()
                .zip(keep)
                .filter_map(|(&i, keep)| keep.then_some(i))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests;
