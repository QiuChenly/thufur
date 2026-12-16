float thufur_offset_coordinate(float value, uint mode, uint extent)
{
    float limit = 2.0f + 32.0f / float(extent);
    return mode == 1u   ? fract(value)
           : mode == 2u ? 2.0f * fract(value * 0.5f)
                        : clamp(value, -limit, limit);
}

template <typename Image>
float4 thufur_offset_texels(Image image, float3 uv, uint4 state, float4 border,
                            bool linear, int3 offset, uint addressW)
{
    uint2 extent(image.get_width(state.x), image.get_height(state.x));
    uv.xy = float2(thufur_offset_coordinate(uv.x, state.z, extent.x),
                   thufur_offset_coordinate(uv.y, state.w, extent.y));
    float2 at = uv.xy * float2(extent) - (linear ? 0.5f : 0.0f);
    int2 start = int2(floor(at)) + offset.xy;
    float2 weight = fract(at);
    float4 colors[4];
    for (uint i = 0; i < (linear ? 4u : 1u); i++) {
        colors[i] = thufur_texture_read(image, start + int2(i & 1, i >> 1),
                                        extent, state, border, uint(uv.z));
    }
    return linear ? mix(mix(colors[0], colors[1], weight.x),
                        mix(colors[2], colors[3], weight.x), weight.y)
                  : colors[0];
}

float4 thufur_offset_texels(texture3d<float> image, float3 uv, uint4 state,
                            float4 border, bool linear, int3 offset,
                            uint addressW)
{
    uint3 extent(image.get_width(state.x), image.get_height(state.x),
                 image.get_depth(state.x));
    uint3 address(state.zw, addressW);
    for (uint axis = 0; axis < 3; axis++) {
        uv[axis] =
            thufur_offset_coordinate(uv[axis], address[axis], extent[axis]);
    }
    float3 at = uv * float3(extent) - (linear ? 0.5f : 0.0f);
    int3 start = int3(floor(at)) + offset;
    float3 weight = fract(at);
    float4 result(0.0f);
    for (uint i = 0; i < (linear ? 8u : 1u); i++) {
        int3 delta(i & 1, (i >> 1) & 1, i >> 2), position = start + delta;
        bool outside = any((address == 4u) &
                           ((position < 0) | (position >= int3(extent))));
        for (uint axis = 0; axis < 3; axis++) {
            position[axis] = thufur_texture_address(
                position[axis], int(extent[axis]), address[axis]);
        }
        float4 value = outside ? border : image.read(uint3(position), state.x);
        float3 factor = select(1.0f - weight, weight, delta != 0);
        result += value * (linear ? factor.x * factor.y * factor.z : 1.0f);
    }
    return result;
}

// Mirror-once is folded after the offset at each selected mip, before
// filtering.
template <typename Image>
float4 thufur_offset_level(Image image, float3 uv, float lod, uint4 state,
                           float4 border, uint filter, float2 lodClamp,
                           int3 offset, uint addressW)
{
    lod = max(lodClamp.x, min(lodClamp.y, lod));
    bool linear = (lod > 0.0f ? filter & 255u : state.y) != 1u;
    uint mip = (filter >> 17u) & 3u;
    float selected =
        mip ? clamp(lod, 0.0f, float(image.get_num_mip_levels() - 1u)) : 0.0f;
    state.x = uint(floor(selected + (mip == 1u ? 0.5f : 0.0f)));
    float4 lower = thufur_offset_texels(image, uv, state, border, linear,
                                        offset, addressW);
    if (mip != 2u || fract(selected) == 0.0f) {
        return lower;
    }
    state.x++;
    return mix(lower,
               thufur_offset_texels(image, uv, state, border, linear, offset,
                                    addressW),
               fract(selected));
}

template <int X, int Y, int Z>
float4 thufur_sample_level_offset(texture2d<float> image, sampler sampling,
                                  texture2d<float> coverage, float2 uv,
                                  float lod, uint4 state, float4 border,
                                  uint filter, float2 lodClamp, uint addressW)
{
    if (state.z == 5u || state.w == 5u) {
        return thufur_offset_level(image, float3(uv, 0.0f), lod, state, border,
                                   filter, lodClamp, int3(X, Y, 0), addressW);
    }
    float4 value = image.sample(sampling, uv, level(lod), int2(X, Y));
    if (thufur_border_enabled(state, border)) {
        value +=
            border *
            (1.0f - coverage.sample(sampling, uv, level(lod), int2(X, Y)).r);
    }
    return value;
}

template <int X, int Y, int Z>
float4 thufur_sample_level_offset(texture2d_array<float> image,
                                  sampler sampling,
                                  texture2d_array<float> coverage, float3 uv,
                                  float lod, uint4 state, float4 border,
                                  uint filter, float2 lodClamp, uint addressW)
{
    uv.z = clamp(isnan(uv.z) ? 0.0f : rint(uv.z), 0.0f,
                 float(image.get_array_size() - 1u));
    if (state.z == 5u || state.w == 5u) {
        return thufur_offset_level(image, uv, lod, state, border, filter,
                                   lodClamp, int3(X, Y, 0), addressW);
    }
    float4 value =
        image.sample(sampling, uv.xy, uint(uv.z), level(lod), int2(X, Y));
    if (thufur_border_enabled(state, border)) {
        value += border * (1.0f - coverage
                                      .sample(sampling, uv.xy, uint(uv.z),
                                              level(lod), int2(X, Y))
                                      .r);
    }
    return value;
}

template <int X, int Y, int Z>
float4 thufur_sample_level_offset(texture3d<float> image, sampler sampling,
                                  texture3d<float> coverage, float3 uv,
                                  float lod, uint4 state, float4 border,
                                  uint filter, float2 lodClamp, uint addressW)
{
    if (state.z == 5u || state.w == 5u || addressW == 5u) {
        return thufur_offset_level(image, uv, lod, state, border, filter,
                                   lodClamp, int3(X, Y, Z), addressW);
    }
    float4 value = image.sample(sampling, uv, level(lod), int3(X, Y, Z));
    if (thufur_nd_border(image, state, addressW) && any(border != 0.0f)) {
        value +=
            border *
            (1.0f - coverage.sample(sampling, uv, level(lod), int3(X, Y, Z)).r);
    }
    return value;
}
