#include <metal_stdlib>
using namespace metal;

uint4 multisample_color_bits(uint4 value, uint format, bool writing)
{
    if (format == 1) {
        value.x |= 0xff000000u;
    }
    if (format == 4) {
        value.x |= 0x8000u;
    }
    if (format == 6) {
        value.x = writing ? ((value.x << 4) | (value.x >> 12)) & 65535u
                          : ((value.x >> 4) | (value.x << 12)) & 65535u;
    }
    return value;
}

kernel void multisample_color_read(texture2d_ms<uint, access::read> image
                                   [[texture(0)]],
                                   device uchar *output [[buffer(0)]],
                                   constant uint &code [[buffer(1)]],
                                   constant uint &firstRow [[buffer(2)]],
                                   uint2 pixel [[thread_position_in_grid]])
{
    uint row = pixel.y;
    pixel.y += firstRow;
    if (pixel.x >= image.get_width() || pixel.y >= image.get_height()) {
        return;
    }
    uint count = image.get_num_samples();
    uint format = code & 65535u, unit = code >> 16;
    for (uint sample = 0; sample < count; sample++) {
        uint4 value =
            multisample_color_bits(image.read(pixel, sample), format, false);
        uint index = (row * image.get_width() + pixel.x) * count + sample;
        if (unit == 1) {
            output[index] = uchar(value.x);
        } else if (unit == 2) {
            ((device ushort *)output)[index] = ushort(value.x);
        } else if (unit == 4) {
            ((device uint *)output)[index] = value.x;
        } else if (unit == 8) {
            ((device uint2 *)output)[index] = value.xy;
        } else {
            ((device uint4 *)output)[index] = value;
        }
    }
}

kernel void multisample_depth_read(depth2d_ms<float, access::read> image
                                   [[texture(0)]],
                                   device uint *output [[buffer(0)]],
                                   constant uint &format [[buffer(1)]],
                                   constant uint &firstRow [[buffer(2)]],
                                   uint2 pixel [[thread_position_in_grid]])
{
    uint row = pixel.y;
    pixel.y += firstRow;
    if (pixel.x >= image.get_width() || pixel.y >= image.get_height()) {
        return;
    }
    uint count = image.get_num_samples();
    for (uint sample = 0; sample < count; sample++) {
        float z = image.read(pixel, sample);
        uint index = (row * image.get_width() + pixel.x) * count + sample;
        if (format == 61) {
            ((device uint2 *)output)[index].x = as_type<uint>(z);
            continue;
        }
        if (format == 7 || format == 76) {
            output[index] = as_type<uint>(z);
            continue;
        }
        uint depth = min(uint(round(z * 16777216.0f)), 16777215u);
        uint value = format == 10   ? uint(round(z * 32768.0f)) << 1
                     : format == 8  ? uint(round(z * 65535.0f))
                     : format == 80 ? depth
                                    : depth << 8;
        output[index] = value;
    }
}

kernel void multisample_stencil_read(texture2d_ms<uint, access::read> image
                                     [[texture(0)]],
                                     device uint *output [[buffer(0)]],
                                     constant uint &format [[buffer(1)]],
                                     constant uint &firstRow [[buffer(2)]],
                                     uint2 pixel [[thread_position_in_grid]])
{
    uint row = pixel.y;
    pixel.y += firstRow;
    if (pixel.x >= image.get_width() || pixel.y >= image.get_height()) {
        return;
    }
    uint count = image.get_num_samples();
    for (uint sample = 0; sample < count; sample++) {
        uint index = (row * image.get_width() + pixel.x) * count + sample;
        uint value = image.read(pixel, sample).r & (format == 10 ? 1u : 255u);
        if (format == 61) {
            device uint2 *wide = (device uint2 *)output;
            wide[index].y = value;
        } else {
            output[index] |= format == 80 ? value << 24 : value;
        }
    }
}

vertex float4 multisample_vertex(uint id [[vertex_id]])
{
    const float2 positions[] = {float2(-1, -1), float2(3, -1), float2(-1, 3)};
    return float4(positions[id], 0, 1);
}
fragment float4 multisample_depth_sample(float4 position [[position]],
                                         uint sample [[sample_id]],
                                         depth2d_ms<float, access::read> depth
                                         [[texture(0)]],
                                         constant uint &format [[buffer(0)]])
{
    float value = depth.read(uint2(position.xy), sample);
    if (format == 9 || format == 80) {
        value = (value * 16777216.0f) / 16777215.0f;
    } else if (format == 10) {
        value = (value * 32768.0f) / 32767.0f;
    }
    return float4(value, 0.0f, 0.0f, 1.0f);
}

struct MultisampleRegion {
    uint width, samples, format, unit, firstRow;
};
uint multisample_index(float4 position, uint sample,
                       constant MultisampleRegion &extent)
{
    return ((uint(position.y) - extent.firstRow) * extent.width +
            uint(position.x)) *
               extent.samples +
           sample;
}
uint multisample_word(float4 position, uint sample,
                      constant MultisampleRegion &extent,
                      const device uint *pixels)
{
    uint index = multisample_index(position, sample, extent);
    return pixels[index * (extent.format == 61 ? 2 : 1)];
}
fragment uint4 multisample_color_write(float4 position [[position]],
                                       uint sample [[sample_id]],
                                       constant MultisampleRegion &extent
                                       [[buffer(0)]],
                                       const device uchar *pixels [[buffer(1)]])
{
    uint index = multisample_index(position, sample, extent);
    uint4 value = 0;
    if (extent.unit == 1) {
        value.x = pixels[index];
    } else if (extent.unit == 2) {
        value.x = ((const device ushort *)pixels)[index];
    } else if (extent.unit == 4) {
        value.x = ((const device uint *)pixels)[index];
    } else if (extent.unit == 8) {
        value.xy = ((const device uint2 *)pixels)[index];
    } else {
        value = ((const device uint4 *)pixels)[index];
    }
    return multisample_color_bits(value, extent.format, true);
}
struct MultisampleDepth {
    float depth [[depth(any)]];
};
float multisample_float_depth(uint word)
{
    // Native depth stores [0,1], including subnormals. Canonicalize imports
    // outside that domain, including negative zero and NaNs, to positive zero.
    return as_type<float>(word <= 0x3f800000u ? word : 0u);
}
fragment uint4 multisample_color_clear(constant uint4 &pixel [[buffer(0)]])
{
    return pixel;
}
fragment uint4 multisample_plane_color(float4 position [[position]],
                                       uint sample [[sample_id]],
                                       depth2d_ms<float, access::read> source
                                       [[texture(0)]],
                                       constant uint &format [[buffer(0)]])
{
    float value = source.read(uint2(position.xy), sample);
    uint word =
        format == 8 ? uint(round(value * 65535.0f)) : as_type<uint>(value);
    return uint4(word, 0, 0, 1);
}
fragment MultisampleDepth
multisample_plane_depth(float4 position [[position]], uint sample [[sample_id]],
                        texture2d_ms<uint, access::read> source [[texture(0)]],
                        constant uint &format [[buffer(0)]])
{
    uint word = source.read(uint2(position.xy), sample).r;
    return {format == 8 ? float(word) / 65535.0f
                        : multisample_float_depth(word)};
}
struct MultisampleStencil {
    float depth [[depth(any)]];
    uint stencil [[stencil]];
};
fragment MultisampleDepth multisample_depth16_write(
    float4 position [[position]], uint sample [[sample_id]],
    constant MultisampleRegion &extent [[buffer(0)]],
    const device uint *pixels [[buffer(1)]])
{
    return {float(multisample_word(position, sample, extent, pixels)) /
            65535.0f};
}
fragment MultisampleDepth multisample_depth32_write(
    float4 position [[position]], uint sample [[sample_id]],
    constant MultisampleRegion &extent [[buffer(0)]],
    const device uint *pixels [[buffer(1)]])
{
    uint word = multisample_word(position, sample, extent, pixels);
    return {extent.format == 76 ? multisample_float_depth(word)
                                : as_type<float>(word)};
}
fragment MultisampleDepth multisample_depth24_write(
    float4 position [[position]], uint sample [[sample_id]],
    constant MultisampleRegion &extent [[buffer(0)]],
    const device uint *pixels [[buffer(1)]])
{
    return {float(multisample_word(position, sample, extent, pixels) >> 8) /
            16777216.0f};
}
fragment MultisampleStencil multisample_stencil_write(
    float4 position [[position]], uint sample [[sample_id]],
    constant MultisampleRegion &extent [[buffer(0)]],
    const device uint *pixels [[buffer(1)]])
{
    uint v = multisample_word(position, sample, extent, pixels);
    if (extent.format == 61) {
        uint index = multisample_index(position, sample, extent);
        return {multisample_float_depth(v), pixels[index * 2 + 1] & 255u};
    }
    if (extent.format == 80) {
        return {float(v & 0xffffffu) / 16777216.0f, v >> 24};
    }
    return extent.format == 10
               ? MultisampleStencil{float(v >> 1) / 32768.0f, v & 1u}
               : MultisampleStencil{float(v >> 8) / 16777216.0f, v & 255u};
}
