//! Packs a function's temporaries: lowering gives every SSA value a fresh lane,
//! so a large program names far more registers than SM5.1 allows. Each
//! register lives from its first to its last reference in program order, and
//! one that lives across a loop's boundary lives through the whole loop. One
//! that reads a lane before writing it, as a loop's phi or a lane that is
//! never written, lives from the start so that it still reads zero first.
//! Registers whose lives do not overlap then share one.
use crate::tokens::{kind, op};
use crate::{Error, Result};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Copy)]
struct Life {
    start: usize,
    end: usize,
    /// Some lane's first reference reads it.
    reads_first: bool,
}

/// Renumbers the temporaries in `code` and returns how many it now uses.
pub(crate) fn pack(code: &mut [u32], registers: u32) -> Result<u32> {
    // The words holding a temporary's index.
    let mut references = Vec::new();
    let mut lives: Vec<Option<Life>> = vec![None; registers as usize];
    let mut touched = vec![0u8; registers as usize];
    let mut loops = Vec::new();
    let mut open = Vec::new();
    let mut at = 0;
    let mut instruction = 0;
    while at < code.len() {
        let token = code[at];
        let opcode = token & 0x7ff;
        let length = (token >> 24 & 0x7f) as usize;
        if length == 0 || at + length > code.len() {
            return Err(Error::Malformed("temporaries"));
        }
        match opcode {
            op::LOOP => open.push(instruction),
            op::END_LOOP => {
                let start = open.pop().ok_or(Error::Malformed("temporaries"))?;
                loops.push((start, instruction));
            }
            _ => {}
        }
        let mut word = at + 1;
        if token >> 31 != 0 {
            while code.get(word).ok_or(Error::Malformed("temporaries"))? >> 31 != 0 {
                word += 1;
            }
            word += 1;
        }
        let mut found = Vec::new();
        while word < at + length {
            word = operand(code, word, true, &mut found)?;
        }
        if word != at + length {
            return Err(Error::Malformed("temporaries"));
        }
        // An instruction reads its sources before it writes.
        found.sort_by_key(|&(_, _, write)| write);
        for (index, lanes, write) in found {
            let register = code[index] as usize;
            let life = lives
                .get_mut(register)
                .ok_or(Error::Malformed("temporaries"))?;
            let life = life.get_or_insert(Life {
                start: instruction,
                end: instruction,
                reads_first: false,
            });
            life.end = instruction;
            let first = lanes & !touched[register];
            touched[register] |= lanes;
            life.reads_first |= !write && first != 0;
            references.push(index);
        }
        at += length;
        instruction += 1;
    }
    if !open.is_empty() {
        return Err(Error::Malformed("temporaries"));
    }
    // Inner loops first, so a life an inner loop widens is checked against
    // the loops around it.
    loops.sort_by_key(|&(start, end)| end - start);
    for life in lives.iter_mut().flatten() {
        if life.reads_first {
            life.start = 0;
        }
        for &(start, end) in &loops {
            let overlaps = life.start <= end && life.end >= start;
            let inside = life.start >= start && life.end <= end;
            if overlaps && !inside {
                life.start = life.start.min(start);
                life.end = life.end.max(end);
            }
        }
    }
    let mut order: Vec<usize> = (0..lives.len()).filter(|&r| lives[r].is_some()).collect();
    order.sort_by_key(|&r| lives[r].map(|life| life.start));
    let mut renamed = vec![0u32; lives.len()];
    let mut active = BinaryHeap::new();
    let mut free = BinaryHeap::new();
    let mut used = 0;
    for register in order {
        let Some(life) = lives[register] else {
            continue;
        };
        while let Some(&Reverse((end, physical))) = active.peek()
            && end < life.start
        {
            active.pop();
            free.push(Reverse(physical));
        }
        let physical = free.pop().map_or_else(
            || {
                used += 1;
                used - 1
            },
            |Reverse(physical)| physical,
        );
        renamed[register] = physical;
        active.push(Reverse((life.end, physical)));
    }
    for word in references {
        code[word] = renamed[code[word] as usize];
    }
    Ok(used)
}

/// Reads the operand at `at`, noting each temporary it names as its index
/// word, the lanes it touches and whether it writes them; returns where the
/// next operand starts.
fn operand(
    code: &[u32],
    mut at: usize,
    top: bool,
    found: &mut Vec<(usize, u8, bool)>,
) -> Result<usize> {
    let token = *code.get(at).ok_or(Error::Malformed("temporaries"))?;
    at += 1;
    if token >> 31 != 0 {
        while code.get(at).ok_or(Error::Malformed("temporaries"))? >> 31 != 0 {
            at += 1;
        }
        at += 1;
    }
    let components = token & 3;
    let file = token >> 12 & 0xff;
    let dimensions = token >> 20 & 3;
    for dimension in 0..dimensions {
        let representation = token >> (22 + dimension * 3) & 7;
        if file == kind::TEMP && dimensions == 1 && representation == 0 {
            let selection = token >> 2 & 3;
            let bits = token >> 4 & 0xff;
            let (lanes, write) = match (components, selection) {
                (2, 0) => (bits as u8 & 15, top),
                (2, 1) => (
                    (0..4).fold(0, |l, i| l | 1 << (bits >> (2 * i) & 3)) as u8,
                    false,
                ),
                (2, 2) => (1 << (bits & 3), false),
                _ => (15, false),
            };
            found.push((at, lanes, write));
        }
        match representation {
            0 => at += 1,
            1 => at += 2,
            2 => at = operand(code, at, false, found)?,
            3 => at = operand(code, at + 1, false, found)?,
            4 => at = operand(code, at + 2, false, found)?,
            _ => return Err(Error::Malformed("temporaries")),
        }
    }
    if file == kind::IMMEDIATE {
        at += if components == 1 { 1 } else { 4 };
    } else if file == kind::IMMEDIATE + 1 {
        at += if components == 1 { 2 } else { 8 };
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Operand, Writer};

    /// Each instruction's temporaries, in operand order.
    fn temporaries(code: &[u32]) -> Vec<Vec<u32>> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < code.len() {
            let length = (code[at] >> 24 & 0x7f) as usize;
            let (mut word, mut found) = (at + 1, Vec::new());
            while word < at + length {
                word = operand(code, word, true, &mut found).unwrap();
            }
            out.push(found.iter().map(|&(index, ..)| code[index]).collect());
            at += length;
        }
        out
    }

    #[test]
    fn lives_a_loop_carries_keep_their_registers() {
        let write = |register| Operand::temp_write(register, 1);
        let read = |register| Operand::temp_lane(register, 0);
        let mut out = Writer::default();
        out.emit(op::MOV, &[&write(0), &Operand::literal(1)]);
        out.emit(op::LOOP, &[]);
        out.emit(op::MOV, &[&write(1), &read(0)]);
        // r3 is read before this iteration writes it.
        out.emit(op::MOV, &[&write(2), &read(3)]);
        out.emit(op::ADD, &[&write(0), &read(1), &read(1)]);
        out.emit(op::MOV, &[&write(3), &read(2)]);
        out.emit(op::END_LOOP, &[]);
        out.emit(op::MOV, &[&write(4), &read(0)]);
        out.emit(op::MOV, &[&write(5), &read(4)]);
        assert_eq!(pack(&mut out.words, 6), Ok(4));
        let t = temporaries(&out.words);
        let mut inside = vec![t[0][0], t[2][0], t[3][0], t[3][1]];
        inside.sort_unstable();
        inside.dedup();
        assert_eq!(inside.len(), 4, "{t:?}");
        assert_eq!(t[7][1], t[0][0], "{t:?}");
    }
}
