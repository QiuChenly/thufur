use crate::validate::validate;
fn fragment(major: u32, body: &[u32]) -> Vec<u8> {
    let declarations = if major == 3 {
        [
            0x0200001f, 0x80000005, 0x900f0000, 0x0200001f, 0x80010005, 0x900f0001,
        ]
    } else {
        [
            0x0200001f, 0x80000000, 0x900f0000, 0x0200001f, 0x80000000, 0xb00f0000,
        ]
    };
    [0xffff0000 | major << 8]
        .into_iter()
        .chain(declarations)
        .chain(body.iter().copied())
        .chain([0x02000001, 0x800f0800, 0xa0e40000, 0xffff])
        .flat_map(u32::to_le_bytes)
        .collect()
}
#[test]
fn distinct_ports_and_repeat_counts() {
    let vs1: Vec<_> = [
        0xfffe0101u32,
        4,
        0xc00f0000,
        0xa0e40000,
        0xa0e40000,
        0xa0e40000,
        0xffff,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    assert!(validate(&vs1, 0).is_ok());
    for major in [2, 3] {
        for (body, accepted) in [
            (&[0x03000002, 0x800f0000, 0xa0000000, 0xa0550000][..], true),
            (&[0x03000002, 0x800f0000, 0xa0e40000, 0xa0e40001][..], false),
            (
                &[0x04000004, 0x800f0000, 0xa0e40000, 0xa0e40000, 0xa0e40000][..],
                major == 3,
            ),
            (&[0x03000002, 0x800f0000, 0x90e40000, 0x90e40001][..], false),
        ] {
            assert_eq!(validate(&fragment(major, body), 1).is_ok(), accepted);
        }
    }
    // PS2 colors and texture coordinates are separate banks; texture reads are single-use.
    assert!(
        validate(
            &fragment(2, &[0x03000002, 0x800f0000, 0x90e40000, 0xb0e40000]),
            1
        )
        .is_ok()
    );
    assert!(
        validate(
            &fragment(2, &[0x03000002, 0x800f0000, 0xb0e40000, 0xb0e40000]),
            1
        )
        .is_err()
    );
}
