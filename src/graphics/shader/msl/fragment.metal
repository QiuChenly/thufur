#ifndef THUFUR_SHADER_COVERAGE
#define THUFUR_SHADER_COVERAGE 0
#endif
// Set for a draw whose state can discard a fragment or mask its samples after
// the program ran: an alpha test, alpha to coverage, a sample mask, a stippled
// or smooth line, or a scissor the rasterizer does not apply. Any other draw
// compiles without those tests and without a sample mask output, which lets
// the GPU reject a hidden fragment before it shades it.
#if THUFUR_SHADER_COVERAGE
constant bool thufur_masked = true;
#define THUFUR_SAMPLE_MASK [[sample_mask]]
#else
constant bool thufur_masked = THUFUR_CONSTANT_33;
#define THUFUR_SAMPLE_MASK [[sample_mask, function_constant(thufur_masked)]]
#endif
#ifndef THUFUR_LINE_CENTER_OFFSET
#define THUFUR_LINE_CENTER_OFFSET 0.5f
#endif
struct MetalFragmentParams {
    float4 scissor;
    float4 control;
    float4 sampling; // Spare, RGB and green dither scale, normal-map units.
    float4 point;
    uint4 blend;
    uint4 alphaBlend;
    float4 blendColor;
    float4 lodBias[4];
    uint4 samplerState[16];
    uint4 addressW[4];
    float4 borderColor[16];
    float4 fogColor;
    float4 fogParams;
    float4 fogMatrix[4];
    float4 depthBias;
    float4 line, lineState, lineSegment;
    uint4 bound;
    uint4 shadow[4]; // min filter | anisotropy << 8 | D32 << 16 | mip filter <<
                     // 17
    float2 lodClamp[16];
    uint bufferElements[16];
    float4 targets[8];
    uint2 multisample;
    float2 sampleDepth;
    float4 depthClamp;
    uint4 coverage;
    uint4 primitive; // Call's first slot, slots per primitive, per instance.
    uint4 spillOffsets[2], spillLayout;
    uint4 targetBlend[8];      // Per-view RGB source, destination, equation.
    uint4 targetAlphaBlend[8]; // Per-view alpha source, destination, equation.
};
struct MetalOutput {
    float4 oC0;
    float4 oC1, oC2, oC3, oC4, oC5, oC6, oC7;
    float4 oDepth, oCoverage;
    bool colorWritten;
    uint colorMask;
    uint samples;
};
struct MetalColorOutput {
    float4 oC0 [[color(0)]];
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalCoverageOutput {
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalDepthOnlyOutput {
    float depth [[depth(any)]];
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalDepthOutput {
    float4 oC0 [[color(0)]];
    float depth [[depth(any)]];
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalCaptureOutput {
    uint coverage [[color(0)]];
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalCaptureDepthOutput {
    uint coverage [[color(0)]];
    float depth [[depth(any)]];
    uint samples THUFUR_SAMPLE_MASK;
};

struct MetalCaptureLayout {
    uint4 extent;  // Width, height, samples, layers.
    uint4 targets; // Captured target mask.
};

void thufur_capture(MetalOutput color, device float4 *output,
                    constant MetalCaptureLayout &layout, uint2 pixel,
                    uint layer, uint first, uint count)
{
    float4 colors[] = {color.oC0, color.oC1, color.oC2, color.oC3,
                       color.oC4, color.oC5, color.oC6, color.oC7};
    uint stride =
        layout.extent.x * layout.extent.y * layout.extent.z * layout.extent.w;
    uint at =
        ((layer * layout.extent.y + pixel.y) * layout.extent.x + pixel.x) *
            layout.extent.z +
        first;
    uint plane = 0;
    for (uint i = 0; i < 8; i++) {
        if ((layout.targets.x & (1u << i)) == 0u) {
            continue;
        }
        for (uint sample = 0; sample < count; sample++) {
            output[plane * stride + at + sample] = colors[i];
        }
        plane++;
    }
}

float thufur_bias_depth(float value, constant MetalFragmentParams &params)
{
    if (params.depthBias.z != 0.0f) {
        float slope =
            params.depthBias.x != 0.0f
                ? params.depthBias.x * max(abs(dfdx(value)), abs(dfdy(value)))
                : 0.0f;
        // A nonzero DX clamp bounds the bias magnitude in its own direction.
        float bias = slope + params.depthBias.y;
        float limit = params.depthClamp.z;
        value += limit > 0.0f   ? min(bias, limit)
                 : limit < 0.0f ? max(bias, limit)
                                : bias;
    }
    return clamp(value, params.depthClamp.x, params.depthClamp.y);
}

float4 thufur_apply_fog(float4 color, float4 coordinate, float4 position,
                        float4 window, constant MetalFragmentParams &params)
{
    if (params.fogColor.a == 0.0f) {
        return color;
    }
    uint mode = uint(params.fogParams.x);
    float factor = coordinate.x;
    if (mode & 32u) {
        coordinate = position;
    }
    float distance = coordinate.w;
    if (mode & 16u) {
        distance = window.z;
    }
    if (mode & 8u) {
        float4 eye = mode & 64u ? coordinate
                                : float4(dot(coordinate, params.fogMatrix[0]),
                                         dot(coordinate, params.fogMatrix[1]),
                                         dot(coordinate, params.fogMatrix[2]),
                                         dot(coordinate, params.fogMatrix[3]));
        distance = length(eye.xyz / eye.w);
    }
    mode &= 7u;
    if (mode == 1u) {
        factor = params.fogParams.w == 0.0f
                     ? 1.0f
                     : exp(-params.fogParams.w * distance);
    } else if (mode == 2u) {
        float d = params.fogParams.w * distance;
        factor = params.fogParams.w == 0.0f ? 1.0f : exp(-d * d);
    } else if (mode == 3u) {
        distance /= params.fogParams.w;
        float start = params.fogParams.y, end = params.fogParams.z;
        if (end == start) {
            factor = distance < end ? 1.0f : 0.0f;
        } else if (distance <= min(start, end)) {
            factor = end > start ? 1.0f : 0.0f;
        } else if (distance >= max(start, end)) {
            factor = end > start ? 0.0f : 1.0f;
        } else {
            factor = (end - distance) / (end - start);
        }
    }
    color.rgb = mix(params.fogColor.rgb, color.rgb, clamp(factor, 0.0f, 1.0f));
    return color;
}

float thufur_line_coverage(float4 segment, float halfWidth, float2 center)
{
    float2 delta = segment.zw - segment.xy;
    float scale = max(abs(delta.x), abs(delta.y));
    if (scale == 0.0f) {
        return 0.0f;
    }
    float2 direction = delta.x == 0.0f   ? float2(0.0f, sign(delta.y))
                       : delta.y == 0.0f ? float2(sign(delta.x), 0.0f)
                                         : normalize(delta / scale);
    float2 normal = float2(-direction.y, direction.x) * halfWidth;
    float2 points[8], clipped[8];
    points[0] = segment.xy - center - normal;
    points[1] = segment.zw - center - normal;
    points[2] = segment.zw - center + normal;
    points[3] = segment.xy - center + normal;
    uint count = 4;
    for (uint edge = 0; edge < 4 && count; edge++) {
        uint axis = edge / 2, next = 0;
        float sign = edge % 2 ? 1.0f : -1.0f;
        float2 previous = points[count - 1];
        float a = previous[axis] * sign - 0.5f;
        for (uint i = 0; i < count; i++) {
            float2 point = points[i];
            float b = point[axis] * sign - 0.5f;
            if ((a < 0.0f && b > 0.0f) || (a > 0.0f && b < 0.0f)) {
                float2 intersection = mix(previous, point, a / (a - b));
                intersection[axis] = sign * 0.5f;
                clipped[next++] = intersection;
            }
            if (b <= 0.0f) {
                clipped[next++] = point;
            }
            previous = point;
            a = b;
        }
        count = next;
        for (uint i = 0; i < count; i++) {
            points[i] = clipped[i];
        }
    }
    float area = 0.0f;
    for (uint i = 0; i < count; i++) {
        float2 a = points[i], b = points[(i + 1) % count];
        area += a.x * b.y - a.y * b.x;
    }
    return clamp(abs(area) * 0.5f, 0.0f, 1.0f);
}

MetalOutput thufur_finish(MetalOutput output,
                          constant MetalFragmentParams &params, float4 position)
{
    if (params.blend.w & 2u) {
        output.oC0 = clamp(output.oC0, 0.0f, 1.0f);
    }
    output.samples = 0xffffffffu;
    if (thufur_masked) {
        if (params.lineState.w > 0.0f) {
            float coverage =
                thufur_line_coverage(params.lineSegment, params.lineState.w,
                                     position.xy - THUFUR_LINE_CENTER_OFFSET);
            if (coverage <= 0.0f) {
                discard_fragment();
            }
            output.oC0.a *= coverage;
        }
        if (params.control.x > 0.5f &&
            (position.x < params.scissor.x || position.y < params.scissor.y ||
             position.x >= params.scissor.z ||
             position.y >= params.scissor.w)) {
            discard_fragment();
        }
        if (params.control.y > 0.5f) {
            float alpha = output.oC0.a, reference = params.control.w;
            uint function = uint(params.control.z);
            bool keep = function == 8 || (function == 2 && alpha < reference) ||
                        (function == 3 && alpha == reference) ||
                        (function == 4 && alpha <= reference) ||
                        (function == 5 && alpha > reference) ||
                        (function == 6 && alpha != reference) ||
                        (function == 7 && alpha >= reference);
            if (!keep) {
                discard_fragment();
            }
        }
        output.samples =
            params.multisample.x & as_type<uint>(output.oCoverage.x);
        if (!THUFUR_SHADER_COVERAGE && params.coverage.y &&
            (params.coverage.x > 1u || params.coverage.z) &&
            (output.colorMask & 1u)) {
            // Coverage uses source alpha before blending, for every output
            // path. Rotate a proportional mask across pixels to distribute
            // sample IDs. NaN and non-positive alpha cover nothing.
            uint samples = params.coverage.x;
            float alpha = output.oC0.a;
            uint count =
                alpha > 0.0f
                    ? uint(floor(min(alpha, 1.0f) * float(samples) + 0.5f))
                    : 0u;
            uint mask = (1u << count) - 1u;
            uint shift =
                (uint(position.x) + 3u * uint(position.y)) & (samples - 1u);
            mask = ((mask << shift) | (mask >> (samples - shift))) &
                   ((1u << samples) - 1u);
            output.samples &= mask;
        }
    }
    return output;
}

MetalOutput thufur_quantize(MetalOutput output,
                            constant MetalFragmentParams &params,
                            float4 position)
{
    output.oC0 = thufur_quantize_color(output.oC0, (params.blend.w & 1u) != 0u,
                                       params.sampling.yz, position);
    return output;
}

#if THUFUR_PROGRAMMABLE_BLEND
struct MetalBlendOutput {
    float4 oC0 [[color(0), raster_order_group(0)]];
    uint samples THUFUR_SAMPLE_MASK;
};
struct MetalBlendDepthOutput {
    float4 oC0 [[color(0), raster_order_group(0)]];
    float depth [[depth(any)]];
    uint samples THUFUR_SAMPLE_MASK;
};

/* A logic operation, one past D3D's number, whose result ignores order,
 * applied atomically to one channel of `bits` at byte `at` of a target's
 * copy, so primitives that share a pixel need no order between them. */
static inline void thufur_logic(device atomic_uint *words, uint at, uint op,
                                uint s, uint bits)
{
    uint shift = (at & 3u) * 8u;
    uint field = bits << shift;
    device atomic_uint *word = words + at / 4u;
    switch (op) {
    case 1:
        atomic_fetch_and_explicit(word, ~field, memory_order_relaxed);
        break;
    case 2:
        atomic_fetch_or_explicit(word, field, memory_order_relaxed);
        break;
    case 6:
        atomic_fetch_xor_explicit(word, field, memory_order_relaxed);
        break;
    case 7:
        atomic_fetch_and_explicit(word, (s & bits) << shift | ~field,
                                  memory_order_relaxed);
        break;
    case 9:
        atomic_fetch_or_explicit(word, (s & bits) << shift,
                                 memory_order_relaxed);
        break;
    case 11:
        atomic_fetch_xor_explicit(word, (s & bits) << shift,
                                  memory_order_relaxed);
        break;
    case 12:
        atomic_fetch_xor_explicit(word, (~s & bits) << shift,
                                  memory_order_relaxed);
        break;
    case 14:
        atomic_fetch_and_explicit(word, (~s & bits) << shift | ~field,
                                  memory_order_relaxed);
        break;
    case 16:
        atomic_fetch_or_explicit(word, (~s & bits) << shift,
                                 memory_order_relaxed);
        break;
    default:
        break;
    }
}

#endif

MetalOutput thufur_blend(MetalOutput output, float4 destination,
                         constant MetalFragmentParams &params, float4 position)
{
    float4 source = clamp(output.oC0, 0.0f, 1.0f);
    if (params.blend.w & 1u) {
        destination.rgb =
            select(pow((destination.rgb + 0.055f) / 1.055f, float3(2.4f)),
                   destination.rgb / 12.92f, destination.rgb <= 0.04045f);
    }
    output.oC0 =
        thufur_blend_equation(params.blend.xyz, source, destination,
                              params.blendColor, clamp(output.oC1, 0.0f, 1.0f));
    output.oC0.a =
        thufur_blend_equation(params.alphaBlend.xyz, source, destination,
                              params.blendColor, clamp(output.oC1, 0.0f, 1.0f))
            .a;
    return thufur_quantize(output, params, position);
}
