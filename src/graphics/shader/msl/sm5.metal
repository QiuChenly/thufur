uint thufur_ubfe(uint width, uint offset, uint value)
{
    width &= 31u;
    offset &= 31u;
    return (value >> offset) & ((1u << width) - 1u);
}

uint thufur_ibfe(uint width, uint offset, uint value)
{
    width &= 31u;
    offset &= 31u;
    if (width == 0u) {
        return 0u;
    }
    if (width + offset < 32u) {
        value <<= 32u - width - offset;
        return as_type<uint>(as_type<int>(value) >> (32u - width));
    }
    return as_type<uint>(as_type<int>(value) >> offset);
}

uint thufur_bfi(uint width, uint offset, uint insert, uint base)
{
    width &= 31u;
    offset &= 31u;
    uint mask = ((1u << width) - 1u) << offset;
    return (base & ~mask) | ((insert << offset) & mask);
}
