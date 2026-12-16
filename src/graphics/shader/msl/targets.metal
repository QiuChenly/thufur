#if THUFUR_PROGRAMMABLE_BLEND
constant bool thufur_target0 = THUFUR_CONSTANT_0;
constant bool thufur_target1 = THUFUR_CONSTANT_1;
constant bool thufur_target2 = THUFUR_CONSTANT_2;
constant bool thufur_target3 = THUFUR_CONSTANT_3;
constant bool thufur_target4 = THUFUR_CONSTANT_4;
constant bool thufur_target5 = THUFUR_CONSTANT_5;
constant bool thufur_target6 = THUFUR_CONSTANT_6;
constant bool thufur_target7 = THUFUR_CONSTANT_7;
#define THUFUR_TARGET_COLORS                                                   \
    float4 color0 [[color(0), raster_order_group(0)]];                         \
    float4 color1 [[color(1), raster_order_group(0)]];                         \
    float4 color2 [[color(2), raster_order_group(0)]];                         \
    float4 color3 [[color(3), raster_order_group(0)]];                         \
    float4 color4 [[color(4), raster_order_group(0)]];                         \
    float4 color5 [[color(5), raster_order_group(0)]];                         \
    float4 color6 [[color(6), raster_order_group(0)]];                         \
    float4 color7 [[color(7), raster_order_group(0)]];
struct MetalTargetOutput {
    THUFUR_TARGET_COLORS
};
struct MetalTargetDepthOutput {
    THUFUR_TARGET_COLORS
    float depth [[depth(any)]];
};

MetalOutput thufur_targets(MetalOutput output, thread float4 *destination,
                           constant MetalFragmentParams &params,
                           float4 position)
{
    float4 colors[8] = {output.oC0, output.oC1, output.oC2, output.oC3,
                        output.oC4, output.oC5, output.oC6, output.oC7};
    for (uint i = 0; i < 8; i++) {
        if ((output.colorMask & (1u << i)) == 0u) {
            colors[i] = destination[i];
            continue;
        }
        float4 state = params.targets[i];
        // Negative RGB scale identifies an unclamped floating-point target,
        // which also keeps the blend factor unclamped.
        bool normalized = state.y >= 0.0f;
        float4 source = normalized ? clamp(colors[i], 0.0f, 1.0f) : colors[i];
        float4 factor = normalized ? clamp(params.blendColor, 0.0f, 1.0f)
                                   : params.blendColor;
        float4 value = source;
        if (state.w != 0.0f) {
            float4 d = destination[i];
            if (state.x != 0.0f) {
                d.rgb = select(pow((d.rgb + 0.055f) / 1.055f, float3(2.4f)),
                               d.rgb / 12.92f, d.rgb <= 0.04045f);
            }
            value = thufur_blend_equation(params.targetBlend[i].xyz, source, d,
                                          factor, float4(0.0f));
            value.a = thufur_blend_equation(params.targetAlphaBlend[i].xyz,
                                            source, d, factor, float4(0.0f))
                          .a;
        }
        if (state.x != 0.0f) {
            float3 rgb = clamp(value.rgb, 0.0f, 1.0f);
            value.rgb = select(1.055f * pow(rgb, float3(1.0f / 2.4f)) - 0.055f,
                               12.92f * rgb, rgb <= 0.0031308f);
        }
        if (state.y > 0.0f) {
            const float bayer[16] = {0, 8,  2, 10, 12, 4, 14, 6,
                                     3, 11, 1, 9,  15, 7, 13, 5};
            uint2 xy = uint2(position.xy);
            float threshold =
                (bayer[(xy.y & 3u) * 4u + (xy.x & 3u)] + 0.5f) / 16.0f;
            float3 scale(state.y, state.z, state.y);
            value.rgb =
                floor(clamp(value.rgb, 0.0f, 1.0f) * scale + threshold) / scale;
        }
        colors[i] = value;
    }
    output.oC0 = colors[0];
    output.oC1 = colors[1];
    output.oC2 = colors[2];
    output.oC3 = colors[3];
    output.oC4 = colors[4];
    output.oC5 = colors[5];
    output.oC6 = colors[6];
    output.oC7 = colors[7];
    return output;
}
#endif
