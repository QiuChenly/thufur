//! An indexable temporary that a complete set of literals initializes, and
//! nothing else writes, is a constant table. Mesa's DXIL backend lowers a
//! shader's constant arrays to stack stores where the array is used, inside
//! loops too, rewriting the whole array on every iteration.
use super::*;

/// Turns each such array into a table the program reads in constant memory
/// and drops its writes. Reading it before its initializer ran was undefined
/// (D3D temporaries and DXIL allocas start undefined), so the table's value
/// serves. An array whose literals leave some element or lane unwritten is a
/// flag or a scratch that later writes fill, not a table.
pub(super) fn constant_tables(program: &mut Program) {
    let arrays: Vec<_> = program
        .code
        .iter()
        .filter(|i| i.op == Opcode::Dcl && i.operands[1].kind() == INDEXABLE)
        .map(|i| {
            (
                i.operands[1].index(),
                i.operands[0].token as usize,
                i.operands[1].mask(),
            )
        })
        .collect();
    let mut tables = BTreeMap::new();
    for (first, count, lanes) in arrays {
        let within =
            |a: &Operand| a.kind() == INDEXABLE && (first..first + count).contains(&a.index());
        let mut rows = vec![[0u32; 4]; count];
        let mut written = vec![0u8; count];
        let mut writes = Vec::new();
        let table = program.code.iter().enumerate().all(|(at, i)| {
            if i.status.is_some_and(|s| within(&s)) {
                return false;
            }
            let dest = i.operands[0];
            if i.op == Opcode::Dcl || !i.writes() || i.count == 0 || !within(&dest) {
                return true;
            }
            let source = i.operands[1];
            if i.op != Opcode::Mov
                || i.predicated()
                || dest.relative.is_some()
                || dest.token & 0x0010_0000 != 0
                || source.kind() != IMMEDIATE
                || (source.token >> 24) & 15 != 0
            {
                return false;
            }
            let Some(bits) = program.immediates.get(&source.index()) else {
                return false;
            };
            let element = dest.index() - first;
            for lane in (0..4).filter(|lane| dest.mask() & (1 << lane) != 0) {
                let value = bits[((source.swizzle() >> (lane * 2)) & 3) as usize];
                if written[element] & (1 << lane) != 0 && rows[element][lane] != value {
                    return false;
                }
                (rows[element][lane], written[element]) = (value, written[element] | 1 << lane);
            }
            writes.push(at);
            true
        });
        if table && written.iter().all(|&w| w == lanes) {
            for at in writes {
                let i = &mut program.code[at];
                (i.op, i.count) = (Opcode::Nop, 0);
            }
            tables.insert(first, rows);
        }
    }
    if let Some(bindings) = program.dx.as_mut() {
        bindings.tables = tables;
    }
}

#[cfg(test)]
mod tests {
    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// ps_5_0 initializing a one-lane x0[4] from literals, element 1 twice
    /// as Mesa writes a table in a loop, then reading x0[r0.x] into o0.
    fn program(writes: &[(u32, u32)]) -> Vec<u32> {
        let mut words = vec![
            0x00000050, 0, 0x03000065, 0x001020f2, 0, 0x02000068, 1, 0x04000069, 0, 4, 1,
        ];
        for &(element, value) in writes {
            words.extend([0x06000036, 0x00203012, 0, element, 0x00004001, value]);
        }
        words.extend([0x05000036, 0x00100012, 0, 0x00004001, 1]);
        words.extend([0x08000036, 0x001020f2, 0, 0x06203006, 0, 0, 0x0010000a, 0]);
        words.push(0x0100003e);
        words[1] = words.len() as u32;
        words
    }

    #[test]
    fn complete_literal_arrays_become_tables() {
        let table = [(0, 3), (1, 5), (2, 7), (3, 9), (1, 5)];
        let (msl, _) = crate::metal::translate(&bytes(&program(&table)), 1).unwrap();
        assert!(msl.contains("constant uint4 thufur_table0[4] = {"));
        assert!(msl.contains("uint4(5u, 0u, 0u, 0u),\nuint4(7u, 0u, 0u, 0u),"));
        assert!(msl.contains("< 4u ? as_type<float4>(thufur_table0["));
        assert!(!msl.contains("thufur_temps"));
        // A second value, or an element left unwritten, keeps the array.
        for writes in [&[(0, 3), (1, 5), (2, 7), (3, 9), (1, 6)][..], &table[..3]] {
            let (msl, _) = crate::metal::translate(&bytes(&program(writes)), 1).unwrap();
            assert!(!msl.contains("thufur_table"));
            assert!(msl.contains("thufur_temps.x0["));
        }
    }
}
