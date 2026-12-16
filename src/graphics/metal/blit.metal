#include <metal_stdlib>
using namespace metal;

struct BlitRectangles {
    float4 source, target;
    float2 options;
};

vertex float4 blit_vertex(uint id [[vertex_id]])
{
    float2 positions[3] = {float2(-1, -1), float2(3, -1), float2(-1, 3)};
    return float4(positions[id], 0, 1);
}

fragment float4 blit_fragment(float4 position [[position]],
                              texture2d<float> texture [[texture(0)]],
                              constant BlitRectangles &rectangles [[buffer(0)]])
{
    float4 source = rectangles.source, target = rectangles.target;
    float2 xy = source.xy + (position.xy - target.xy) * source.zw / target.zw;
    xy = clamp(xy, source.xy + 0.5f, source.xy + source.zw - 0.5f);
    float4 color = texture.read(uint2(xy));
    if (rectangles.options.x > 0.5f) {
        float2 position = xy - 0.5f;
        uint2 lo = uint2(position),
              hi = min(lo + 1, uint2(source.xy + source.zw) - 1);
        float2 weight = fract(position);
        color = mix(
            mix(texture.read(lo), texture.read(uint2(hi.x, lo.y)), weight.x),
            mix(texture.read(uint2(lo.x, hi.y)), texture.read(hi), weight.x),
            weight.y);
    }
    if (rectangles.options.y < 0.5f) {
        color.a = 1;
    }
    return color;
}
