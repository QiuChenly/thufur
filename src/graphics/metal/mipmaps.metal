#include <metal_stdlib>
using namespace metal;

struct MipTile {
    uint sourceWidth, sourceHeight, targetWidth, targetHeight;
    uint sourceY, targetY, rows, sourceRows;
    uint sourceStride, sourceSliceStride, targetStride, outputOffset, bytes,
        unit;
};

kernel void mip_point(device const uchar *source [[buffer(0)]],
                      device uchar *target [[buffer(1)]],
                      constant MipTile &tile [[buffer(2)]],
                      uint2 xy [[thread_position_in_grid]])
{
    if (xy.x >= tile.targetWidth || xy.y >= tile.rows) {
        return;
    }
    uint x = (2 * xy.x + 1) * tile.sourceWidth / (2 * tile.targetWidth);
    uint y = (2 * (xy.y + tile.targetY) + 1) * tile.sourceHeight /
                 (2 * tile.targetHeight) -
             tile.sourceY;
    uint from = y * tile.sourceStride + x * tile.unit;
    uint to = xy.y * tile.targetStride + xy.x * tile.unit;
    for (uint c = 0; c < tile.unit; c++) {
        target[to + c] = source[from + c];
    }
}

static uint word(device const uchar *p, uint bytes)
{
    uint value = 0;
    for (uint c = 0; c < bytes; c++) {
        value |= uint(p[c]) << (c * 8);
    }
    return value;
}

static float4 decode(device const uchar *p, uint format, uint unit)
{
    if (format == 98) {
        uint bits = word(p, 4);
        return float4(
            float3(bits & 511, (bits >> 9) & 511, (bits >> 18) & 511) *
                exp2(float(int(bits >> 27) - 24)),
            1);
    }
    float4 value = 0;
    uint bytes = format == 13 || format == 39 ? 2 : 1;
    for (uint c = 0; c < unit / bytes; c++) {
        uint bits = word(p + c * bytes, bytes);
        value[c] = format == 13   ? float(bits) / 65535.0f
                   : format == 14 ? float(bits) / 255.0f
                   : bytes == 2   ? max(float(short(bits)) / 32767.0f, -1.0f)
                                  : max(float(char(bits)) / 127.0f, -1.0f);
    }
    return value;
}

static void encode(device uchar *p, float4 value, uint format, uint unit)
{
    if (format == 98) {
        float3 rgb = clamp(value.xyz, 0.0f, 65408.0f);
        uint exponent =
            (as_type<uint>(max(max(rgb.x, rgb.y), max(rgb.z, exp2(-16.0f)))) +
             0x4000) >>
            23;
        float scale = as_type<float>(0x83000000u - (exponent << 23));
        uint3 mantissa = uint3(rint(rgb * scale));
        uint bits = ((exponent - 111) << 27) | mantissa.x | (mantissa.y << 9) |
                    (mantissa.z << 18);
        for (uint c = 0; c < 4; c++) {
            p[c] = uchar(bits >> (c * 8));
        }
        return;
    }
    uint bytes = format == 13 || format == 39 ? 2 : 1;
    float maximum = format == 13   ? 65535.0f
                    : format == 14 ? 255.0f
                    : bytes == 2   ? 32767.0f
                                   : 127.0f;
    for (uint c = 0; c < unit / bytes; c++) {
        int bits = int(round(value[c] * maximum));
        for (uint b = 0; b < bytes; b++) {
            p[c * bytes + b] = uchar(uint(bits) >> (b * 8));
        }
    }
}

struct Filter {
    uint format;
    float z;
};

kernel void mip_linear(device const uchar *source [[buffer(0)]],
                       device uchar *target [[buffer(1)]],
                       constant MipTile &tile [[buffer(2)]],
                       constant Filter &filter [[buffer(3)]],
                       uint2 xy [[thread_position_in_grid]])
{
    if (xy.x >= tile.targetWidth || xy.y >= tile.rows) {
        return;
    }
    uint2 extent(tile.sourceWidth, tile.sourceHeight),
        size(tile.targetWidth, tile.targetHeight);
    uint2 numerator =
        (2 * uint2(xy.x, xy.y + tile.targetY) + 1) * extent - size;
    uint2 low = numerator / (2 * size), high = min(low + 1, extent - 1);
    float2 weight = float2(numerator % (2 * size)) / float2(2 * size);
    low.y -= tile.sourceY;
    high.y -= tile.sourceY;
    float4 layers[2];
    for (uint z = 0; z < (filter.z > 0 ? 2u : 1u); z++) {
        device const uchar *p = source + z * tile.sourceSliceStride;
        float4 a = decode(p + low.y * tile.sourceStride + low.x * tile.unit,
                          filter.format, tile.unit);
        float4 b = decode(p + low.y * tile.sourceStride + high.x * tile.unit,
                          filter.format, tile.unit);
        float4 c = decode(p + high.y * tile.sourceStride + low.x * tile.unit,
                          filter.format, tile.unit);
        float4 d = decode(p + high.y * tile.sourceStride + high.x * tile.unit,
                          filter.format, tile.unit);
        layers[z] = mix(mix(a, b, weight.x), mix(c, d, weight.x), weight.y);
    }
    encode(target + xy.y * tile.targetStride + xy.x * tile.unit,
           filter.z > 0 ? mix(layers[0], layers[1], filter.z) : layers[0],
           filter.format, tile.unit);
}
