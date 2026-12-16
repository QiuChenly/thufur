#include <metal_stdlib>
using namespace metal;

struct MetalColorParams {
    uint4 blend, alpha;
    float4 color, quantization;
    uint4 target; // coverage bit, normalized source, blend enable, dual source
    uint4 logic;  // one past the logic operation, or zero
    uint4 channels; // each channel's bits, which logic operations stay within
};

template <typename T>
vec<T, 4> color_logic(constant MetalColorParams &params, vec<T, 4> s,
                      vec<T, 4> d)
{
    vec<T, 4> r = s;
    switch (params.logic.x) {
    case 0:
        return s;
    case 1:
        r = vec<T, 4>(0);
        break;
    case 2:
        r = ~vec<T, 4>(0);
        break;
    case 3:
        r = s;
        break;
    case 4:
        r = ~s;
        break;
    case 5:
        r = d;
        break;
    case 6:
        r = ~d;
        break;
    case 7:
        r = s & d;
        break;
    case 8:
        r = ~(s & d);
        break;
    case 9:
        r = s | d;
        break;
    case 10:
        r = ~(s | d);
        break;
    case 11:
        r = s ^ d;
        break;
    case 12:
        r = ~(s ^ d);
        break;
    case 13:
        r = s & ~d;
        break;
    case 14:
        r = ~s & d;
        break;
    case 15:
        r = s | ~d;
        break;
    default:
        r = ~s | d;
        break;
    }
    uint4 mask = select(uint4(0xffffffffu), (uint4(1) << params.channels) - 1u,
                        params.channels < 32u);
    return r & vec<T, 4>(mask);
}

struct MetalColorVertex {
    float4 position [[position]];
    uint layer [[render_target_array_index]];
};

vertex MetalColorVertex color_vertex(uint id [[vertex_id]],
                                     uint layer [[instance_id]])
{
    float2 positions[3] = {float2(-1, -1), float2(3, -1), float2(-1, 3)};
    return {float4(positions[id], 0, 1), layer};
}

float4 color_value(float4 src, float4 dst, float4 secondary,
                   constant MetalColorParams &params, float4 position)
{
    if (params.target.y != 0u) {
        src = clamp(src, 0.0f, 1.0f);
        secondary = clamp(secondary, 0.0f, 1.0f);
    }
    if (params.blend.w & 1u) {
        dst.rgb = select(pow((dst.rgb + 0.055f) / 1.055f, float3(2.4f)),
                         dst.rgb / 12.92f, dst.rgb <= 0.04045f);
    }
    float4 color = src;
    if (params.target.z != 0u) {
        color = thufur_blend_equation(params.blend.xyz, src, dst, params.color,
                                      secondary);
        color.a = thufur_blend_equation(params.alpha.xyz, src, dst,
                                        params.color, secondary)
                      .a;
    }
    return thufur_quantize_color(color, (params.blend.w & 1u) != 0u,
                                 params.quantization.xy, position);
}
fragment float4 color_fragment(float4 position [[position]],
                               uint layer [[render_target_array_index]],
                               const device float4 *source [[buffer(1)]],
                               texture2d_array<uint, access::read> coverage
                               [[texture(1)]],
                               texture2d_array<float, access::read> destination
                               [[texture(2)]],
                               const device float4 *secondary [[buffer(2)]],
                               constant MetalColorParams &params [[buffer(0)]])
{
    uint2 pixel = uint2(position.xy);
    if ((coverage.read(pixel, layer).r & params.target.x) == 0u) {
        discard_fragment();
    }
    uint at = (layer * coverage.get_height() + pixel.y) * coverage.get_width() +
              pixel.x;
    return color_value(source[at], destination.read(pixel, layer),
                       params.target.w ? secondary[at] : float4(0.0f), params,
                       position);
}

fragment float4 color_fragment_ms(
    float4 position [[position]], uint layer [[render_target_array_index]],
    uint sample [[sample_id]], const device float4 *source [[buffer(1)]],
    texture2d_ms_array<uint, access::read> coverage [[texture(1)]],
    texture2d_ms_array<float, access::read> destination [[texture(2)]],
    const device float4 *secondary [[buffer(2)]],
    constant MetalColorParams &params [[buffer(0)]])
{
    uint2 pixel = uint2(position.xy);
    if ((coverage.read(pixel, layer, sample).r & params.target.x) == 0u) {
        discard_fragment();
    }
    uint at =
        ((layer * coverage.get_height() + pixel.y) * coverage.get_width() +
         pixel.x) *
            coverage.get_num_samples() +
        sample;
    return color_value(source[at], destination.read(pixel, layer, sample),
                       params.target.w ? secondary[at] : float4(0.0f), params,
                       position);
}

/* Integer targets never blend or convert their captured component bits. */
#define INTEGER_CAPTURE(scalar)                                                \
    fragment scalar##4 color_fragment_##scalar##_ms(                           \
        float4 position [[position]],                                          \
        uint layer [[render_target_array_index]], uint sample [[sample_id]],   \
        const device scalar##4 * source [[buffer(1)]],                         \
        texture2d_ms_array<uint, access::read> coverage [[texture(1)]],        \
        texture2d_ms_array<scalar, access::read> destination [[texture(2)]],   \
        constant MetalColorParams & params [[buffer(0)]])                      \
    {                                                                          \
        uint2 pixel = uint2(position.xy);                                      \
        if ((coverage.read(pixel, layer, sample).r & params.target.x) == 0u) { \
            discard_fragment();                                                \
        }                                                                      \
        uint at = ((layer * coverage.get_height() + pixel.y) *                 \
                       coverage.get_width() +                                  \
                   pixel.x) *                                                  \
                      coverage.get_num_samples() +                             \
                  sample;                                                      \
        return color_logic<scalar>(params, source[at],                         \
                                   destination.read(pixel, layer, sample));    \
    }
INTEGER_CAPTURE(uint)
INTEGER_CAPTURE(int)
#undef INTEGER_CAPTURE

#define INTEGER_CAPTURE_SINGLE(scalar)                                         \
    fragment scalar##4 color_fragment_##scalar(                                \
        float4 position [[position]],                                          \
        uint layer [[render_target_array_index]],                              \
        const device scalar##4 * source [[buffer(1)]],                         \
        texture2d_array<uint, access::read> coverage [[texture(1)]],           \
        texture2d_array<scalar, access::read> destination [[texture(2)]],      \
        constant MetalColorParams & params [[buffer(0)]])                      \
    {                                                                          \
        uint2 pixel = uint2(position.xy);                                      \
        if ((coverage.read(pixel, layer).r & params.target.x) == 0u)           \
            discard_fragment();                                                \
        return color_logic<scalar>(                                            \
            params,                                                            \
            source[(layer * coverage.get_height() + pixel.y) *                 \
                       coverage.get_width() +                                  \
                   pixel.x],                                                   \
            destination.read(pixel, layer));                                   \
    }
INTEGER_CAPTURE_SINGLE(uint)
INTEGER_CAPTURE_SINGLE(int)
#undef INTEGER_CAPTURE_SINGLE
