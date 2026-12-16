#include <metal_stdlib>
using namespace metal;

float4 srgb_linear(float4 value, uint packing)
{
    value.rgb = select(pow((value.rgb + 0.055f) / 1.055f, float3(2.4f)),
                       value.rgb / 12.92f, value.rgb <= 0.04045f);
    return packing == 1   ? float4(value.a, 0, 0, 1)
           : packing == 2 ? float4(value.r, value.a, 0, 1)
                          : value;
}

kernel void srgb_2d(texture2d<float, access::read> source [[texture(0)]],
                    texture2d<float, access::write> target [[texture(1)]],
                    constant uint &level [[buffer(0)]],
                    constant uint &packing [[buffer(1)]],
                    uint2 xy [[thread_position_in_grid]])
{
    target.write(srgb_linear(source.read(xy, level), packing), xy);
}

kernel void srgb_array(texture2d_array<float, access::read> source
                       [[texture(0)]],
                       texture2d_array<float, access::write> target
                       [[texture(1)]],
                       constant uint &level [[buffer(0)]],
                       constant uint &packing [[buffer(1)]],
                       uint3 xyz [[thread_position_in_grid]])
{
    target.write(srgb_linear(source.read(xyz.xy, xyz.z, level), packing),
                 xyz.xy, xyz.z);
}

kernel void srgb_3d(texture3d<float, access::read> source [[texture(0)]],
                    texture3d<float, access::write> target [[texture(1)]],
                    constant uint &level [[buffer(0)]],
                    constant uint &packing [[buffer(1)]],
                    uint3 xyz [[thread_position_in_grid]])
{
    target.write(srgb_linear(source.read(xyz, level), packing), xyz);
}
