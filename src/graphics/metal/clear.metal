#include <metal_stdlib>
using namespace metal;

vertex float4 clear_vertex(uint id [[vertex_id]],
                           constant float &z [[buffer(0)]])
{
    float2 positions[3] = {float2(-1, -1), float2(3, -1), float2(-1, 3)};
    return float4(positions[id], z, 1);
}

fragment float4 clear_fragment(constant float4 &color [[buffer(0)]])
{
    return color;
}

/* Repeat exact encoded texels, including packed and integer color formats. */
kernel void fill_color(device uint *output [[buffer(0)]],
                       constant uint4 &pattern [[buffer(1)]],
                       constant uint &words [[buffer(2)]],
                       uint index [[thread_position_in_grid]])
{
    if (index < words) {
        output[index] = pattern[index & 3];
    }
}

/* Byte addressing preserves unaligned R8/R16 view boundaries. */
kernel void buffer_copy(const device uchar *source [[buffer(0)]],
                        device uchar *target [[buffer(1)]],
                        constant uint2 &offsets [[buffer(2)]],
                        uint index [[thread_position_in_grid]])
{
    target[offsets.y + index] = source[offsets.x + index];
}

kernel void buffer_fill(device uchar *target [[buffer(0)]],
                        constant uchar *pixel [[buffer(1)]],
                        constant uint2 &range [[buffer(2)]],
                        uint index [[thread_position_in_grid]])
{
    target[range.x + index] = pixel[index % range.y];
}

/* B4G4R4A4 as Metal's ABGR4 holds it: each texel of a copy's rows turns by a
 * nibble, left into the image and right out of it. The layout is the first
 * texel, the row and image pitches in texels, and whether to turn left. */
kernel void packed16_turn(device ushort *texels [[buffer(0)]],
                          constant uint4 &layout [[buffer(1)]],
                          uint3 at [[thread_position_in_grid]])
{
    uint index = layout.x + at.z * layout.z + at.y * layout.y + at.x;
    ushort texel = texels[index];
    texels[index] = layout.w ? ushort(texel << 4 | texel >> 12)
                             : ushort(texel >> 4 | texel << 12);
}
