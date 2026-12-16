float thufur_depth32_encode(uint word)
{
    uint rank = word;
    if (word >= 0x2000000u && word < 0x80000000u) {
        uint bin = 31u - clz(word), step = bin - 23u;
        rank = ((bin - 23u) << 24u) | (((word - (1u << bin)) >> step) << 1u) |
               uint((word & ((1u << step) - 1u)) != 0u);
    } else if (word > 0x80000000u) {
        bool endpoint = (word & 255u) == 255u;
        uint index = ((word - 0x80000000u) >> 8u) + uint(endpoint);
        rank = 0x8000000u + 2u * index + uint(!endpoint);
    } else if (word == 0x80000000u) {
        rank = 0x8000000u;
    }
    return as_type<float>(0x36800000u + rank);
}

// The original word preserves intervals between raster rounding endpoints.
uint thufur_depth32_word(float code, uint original)
{
    if (code == thufur_depth32_encode(original)) {
        return original;
    }
    uint rank = as_type<uint>(code) - 0x36800000u;
    if (rank <= 0x2000000u) {
        return rank;
    }
    if (rank <= 0x8000000u) {
        uint bin = (rank - 1u) >> 24u;
        uint index = (rank - (bin << 24u)) >> 1u;
        return (1u << (bin + 23u)) + (index << bin);
    }
    return (((rank - 0x8000000u) >> 1u) << 8u) + 0x80000000u - 1u;
}

float thufur_unorm32(uint word)
{
    if (word == 0u) {
        return 0.0f;
    }
    uint bin = 31u - clz(word);
    if (bin <= 23u) {
        return float(word) * 0x1p-32f;
    }
    uint shift = bin - 23u;
    // Division by UINT32_MAX puts exact halfway numerators above the tie.
    uint rounded = (word >> shift) +
                   uint((word & ((1u << shift) - 1u)) >= (1u << (shift - 1u)));
    return ldexp(float(rounded), int(bin) - 55);
}
