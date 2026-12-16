//! The guest driver's DXIL lowering, over DXC's output in its corpus, gives
//! tokens this crate validates and translates.
use thufur_dxil::container;

#[path = "../../../driver/dxil/tests/corpus/shaders.rs"]
mod shaders;

/// A root layout with one table per class over space 0, and the heaps
/// shader model 6.6 indexes, as the driver appends it.
const ROOT: [u32; 58] = {
    use thufur_driver_protocol::dx12::{HEAP_SPACE, ROOT_LAYOUT_MAGIC, source};
    let mut words = [0; 58];
    words[0] = ROOT_LAYOUT_MAGIC;
    words[1] = 8;
    let mut kind = 0;
    while kind < 4 {
        let table = [kind, 0, 0, 1 << 20, source::TABLE, kind, 0];
        let heap = [
            kind,
            HEAP_SPACE,
            0,
            u32::MAX,
            source::HEAP,
            (kind == 3) as u32,
            0,
        ];
        let mut at = 0;
        while at < 7 {
            words[2 + kind as usize * 7 + at] = table[at];
            words[30 + kind as usize * 7 + at] = heap[at];
            at += 1;
        }
        kind += 1;
    }
    words
};

#[test]
fn lowered_dxil_translates() {
    let mut failures = Vec::new();
    for (name, bytes) in shaders::CORPUS {
        let part = container::part(bytes, b"DXIL").unwrap().unwrap();
        // The device numbers stages with vertex first.
        let stage = match container::program(part).unwrap().kind {
            0 => 1,
            1 => 0,
            kind => kind,
        };
        let translated = thufur_dxil::lower(part)
            .map_err(|e| format!("{e:?}"))
            .and_then(|mut words| {
                words.extend(ROOT);
                let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                thufur_shader::metal::translate(&code, stage).map_err(|e| format!("{e:?}"))
            });
        if let Err(error) = translated {
            failures.push(format!("{name}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
