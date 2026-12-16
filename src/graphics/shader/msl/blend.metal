float4 thufur_blend_factor(uint factor, float4 source, float4 destination,
                           float4 color, float4 secondary)
{
    switch (factor) {
    case 1:
        return float4(0.0f);
    case 2:
        return float4(1.0f);
    case 3:
        return source;
    case 4:
        return 1.0f - source;
    case 5:
        return float4(source.a);
    case 6:
        return float4(1.0f - source.a);
    case 7:
        return float4(destination.a);
    case 8:
        return float4(1.0f - destination.a);
    case 9:
        return destination;
    case 10:
        return 1.0f - destination;
    case 11:
        return float4(float3(min(source.a, 1.0f - destination.a)), 1.0f);
    case 12:
        return color;
    case 13:
        return 1.0f - color;
    case 14:
        return secondary;
    case 15:
        return 1.0f - secondary;
    case 16:
        return float4(secondary.a);
    case 17:
        return float4(1.0f - secondary.a);
    case 18:
        return float4(color.a);
    case 19:
        return float4(1.0f - color.a);
    }
    return float4(0.0f);
}

float4 thufur_blend_equation(uint3 state, float4 source, float4 destination,
                             float4 color, float4 secondary)
{
    if (state.z == 4) {
        return min(source, destination);
    }
    if (state.z == 5) {
        return max(source, destination);
    }
    float4 a = source * thufur_blend_factor(state.x, source, destination, color,
                                            secondary);
    float4 b = destination * thufur_blend_factor(state.y, source, destination,
                                                 color, secondary);
    return state.z == 2 ? a - b : state.z == 3 ? b - a : a + b;
}

float4 thufur_quantize_color(float4 color, bool srgb, float2 scale,
                             float4 position)
{
    if (srgb) {
        float3 value = clamp(color.rgb, 0.0f, 1.0f);
        color.rgb = select(1.055f * pow(value, float3(1.0f / 2.4f)) - 0.055f,
                           12.92f * value, value <= 0.0031308f);
    }
    if (scale.x > 0.5f) {
        const float bayer[16] = {0, 8,  2, 10, 12, 4, 14, 6,
                                 3, 11, 1, 9,  15, 7, 13, 5};
        uint2 xy = uint2(position.xy);
        float threshold =
            (bayer[(xy.y & 3u) * 4u + (xy.x & 3u)] + 0.5f) / 16.0f;
        float3 factors(scale.x, scale.y, scale.x);
        color.rgb =
            floor(clamp(color.rgb, 0.0f, 1.0f) * factors + threshold) / factors;
    }
    return color;
}
