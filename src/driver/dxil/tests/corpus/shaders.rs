pub const CORPUS: &[(&str, &[u8])] = &[
    ("triangle_vs", include_bytes!("triangle_vs.dxil")),
    ("flat_ps", include_bytes!("flat_ps.dxil")),
    ("branch_ps", include_bytes!("branch_ps.dxil")),
    ("nested_cs", include_bytes!("nested_cs.dxil")),
    ("wave_cs", include_bytes!("wave_cs.dxil")),
    ("phi_ps", include_bytes!("phi_ps.dxil")),
    ("tess_hs", include_bytes!("tess_hs.dxil")),
    ("geo_gs", include_bytes!("geo_gs.dxil")),
    ("atomics_cs", include_bytes!("atomics_cs.dxil")),
    ("heap_cs", include_bytes!("heap_cs.dxil")),
];
