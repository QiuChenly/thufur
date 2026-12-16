// Leave room for raster-depth interpolation in a full SM4.1 stage interface.
struct ThufurSpillWeights {
    float3 center, dx, dy;
};

ThufurSpillWeights thufur_spill_weights(device const float *vertices,
                                        constant MetalFragmentParams &params,
                                        uint primitive, float3 barycentric)
{
    float3 clip_w = float3(1.0f);
    uint first = params.spillLayout.y + primitive * params.spillLayout.z;
    for (uint i = 0u; i < params.spillLayout.z; ++i) {
        clip_w[i] =
            vertices[(first + i) * params.spillLayout.x + params.spillLayout.w];
    }
    // Compute derivatives before divergent shader control or input selection.
    float3 linear = barycentric * clip_w;
    linear /= linear.x + linear.y + linear.z;
    return {linear, dfdx(linear), dfdy(linear)};
}

float4 thufur_spill_offset(device const float *vertices,
                           constant MetalFragmentParams &params, uint primitive,
                           ThufurSpillWeights location, uint slot, bool flat,
                           bool perspective, float2 offset)
{
    float4 values[3] = {};
    float3 clip_w = float3(1.0f);
    uint width = params.spillLayout.z;
    uint first = params.spillLayout.y + primitive * width;
    for (uint i = 0u; i < width; ++i) {
        device const float *data =
            vertices + (first + i) * params.spillLayout.x;
        values[i] = float4(data[params.spillOffsets[slot].x],
                           data[params.spillOffsets[slot].y],
                           data[params.spillOffsets[slot].z],
                           data[params.spillOffsets[slot].w]);
        clip_w[i] = data[params.spillLayout.w];
    }
    if (flat) {
        return values[0];
    }
    float3 weights =
        location.center + location.dx * offset.x + location.dy * offset.y;
    if (perspective) {
        weights /= clip_w;
        weights /= weights.x + weights.y + weights.z;
    }
    return values[0] * weights.x + values[1] * weights.y +
           values[2] * weights.z;
}

float2 thufur_spill_location(constant MetalFragmentParams &params, uint sample,
                             uint coverage, bool centroid, bool at_sample,
                             bool explicit_location)
{
    float2 offset = float2(0.0f);
#if THUFUR_SUPERSAMPLE
    at_sample = at_sample || !explicit_location;
#endif
    if (at_sample) {
        offset = thufur_sample_position(params.coverage.x, sample,
                                        params.multisample.y == 0u)
                     .xy;
    } else if (centroid) {
        uint all = (1u << params.coverage.x) - 1u;
        uint mask = params.multisample.x & all;
        uint covered = coverage & mask;
        if (covered != all && (covered != 0u || mask != all)) {
            uint first_sample = ctz(covered != 0u ? covered : mask);
            offset = thufur_sample_position(params.coverage.x, first_sample,
                                            params.multisample.y == 0u)
                         .xy;
        }
    }
    return offset;
}

float4 thufur_spill(device const float *vertices,
                    constant MetalFragmentParams &params, uint primitive,
                    float3 barycentric, uint sample, uint coverage, uint slot,
                    bool flat, bool perspective, bool centroid, bool at_sample)
{
    return thufur_spill_offset(
        vertices, params, primitive,
        thufur_spill_weights(vertices, params, primitive, barycentric), slot,
        flat, perspective,
        thufur_spill_location(params, sample, coverage, centroid, at_sample,
                              false));
}
