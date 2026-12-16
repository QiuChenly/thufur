use crate::program::*;
use crate::{metal, validate::validate};

fn program() -> Vec<u32> {
    let mut code = vec![0xffff0300];
    let mut emit = |op, operands: &[u32]| {
        code.push(op | (operands.len() as u32) << 24);
        code.extend_from_slice(operands);
    };
    emit(31, &[0x90000000, 0xa00f080f]);
    emit(47, &[0xe00f0800, 0]);
    emit(48, &[0xf00f0000, 0, 0, 0, 0]);
    emit(81, &[0xa00f0001, 0, 0, 0, 0]);
    emit(1, &[0x800f0000, 0xa0e40000]);
    emit(40, &[0xe0e40800]);
    emit(25, &[0xa0e41000]);
    emit(42, &[]);
    emit(38, &[0xf0e40000]);
    emit(25, &[0xa0e41000]);
    emit(39, &[]);
    emit(43, &[]);
    emit(1, &[0x800f0800, 0x80e40000]);
    emit(28, &[]);
    emit(30, &[0xa0e41000]);
    emit(1, &[0x800f0002, 0xa0e40001]);
    emit(95, &[0x800f0001, 0x80e40002, 0xa0e4080f]);
    emit(1, &[0x800f0803, 0x80e40001]);
    emit(1, &[0x800f0001, 0xa0e400df]);
    emit(25, &[0xa0e41001]);
    emit(28, &[]);
    emit(30, &[0xa0e41001]);
    emit(1, &[0x800f0001, 0xa0e400de]);
    emit(28, &[]);
    code.push(0xffff);
    code
}

fn bytes(code: &[u32]) -> Vec<u8> {
    code.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn static_flow_rebuilds_usage_without_relaxing_original_validation() {
    let code = program();
    let input = bytes(&code);
    let p = Program::parse(&input, 1).unwrap();
    assert_eq!(p.code.len(), 4);
    validate(&input, 1).unwrap();
    assert_eq!(pixel_profile(&input).unwrap(), 1 << PIXEL_COLOR_MASK_SHIFT);
    let (metal_source, metal) = metal::translate(&input, 1).unwrap();
    assert_eq!((metal.sampler_mask, metal.uniform_count), (0, 1));
    assert_eq!(metal.boolean_mask | metal.integer_mask, 0);
    assert!(!metal_source.contains("thufur_call"));

    // These domain/metadata errors must reject even in the removed routines.
    for (old, new) in [(0xa0e400df, 0xa0e400e0), (0xa0e400de, 0x90e40009)] {
        let mut bad = code.clone();
        *bad.iter_mut().find(|v| **v == old).unwrap() = new;
        assert!(Program::parse(&bytes(&bad), 1).is_err());
    }
    // Bound values are not immutable; keep their code and resource dependencies.
    for (opcode, size, boolean, integer) in [(0x0200002f, 3, 1, 0), (0x05000030, 6, 0, 1)] {
        let mut dynamic = code.clone();
        let at = dynamic.iter().position(|&v| v == opcode).unwrap();
        dynamic.drain(at..at + size);
        let input = bytes(&dynamic);
        let (_, info) = metal::translate(&input, 1).unwrap();
        assert_eq!(info.sampler_mask, 1 << 15);
        assert_eq!((info.boolean_mask, info.integer_mask), (boolean, integer));
        assert_ne!(pixel_profile(&input).unwrap() & PIXEL_CONDITIONAL_COLOR, 0);
    }
}
