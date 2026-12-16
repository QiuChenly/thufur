#include <metal_stdlib>
using namespace metal;

kernel void depth_samples(depth2d<float> depth [[texture(0)]],
                          texture2d<float, access::write> sampled
                          [[texture(1)]],
                          constant uint4 &layout [[buffer(0)]],
                          device const uint *original [[buffer(1)]],
                          uint2 xy [[thread_position_in_grid]])
{
    float value = depth.read(xy);
    float raw = value;
    if (layout.x & 256u) {
        uint word = thufur_depth32_word(
            value, original[layout.z + xy.y * depth.get_width() + xy.x]);
        raw = thufur_unorm32(word);
        if (layout.y == 0u) {
            value = raw;
        }
    }
    sampled.write(float4(value, layout.y == 2u ? 0.0f : raw,
                         layout.y == 2u ? 0.0f : raw, 1.0f),
                  xy);
}
