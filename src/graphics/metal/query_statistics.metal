struct StatisticsDraw {
    uint position, width, input_width, geometry;
    uint source_count, instances, index_offset, index_width;
    uint first, auto_offset, auto_stride, depth_clip, rasterize;
    uint distances[8];
    uint streams, raster_stream, indirect, tessellated, stride;
};
static_assert(sizeof(StatisticsDraw) == 104, "statistics draw layout");

uint statistics_clipped(device const float4 *vertices, uint first,
                        constant StatisticsDraw &draw)
{
    float4 position[3];
    for (uint i = 0u; i < draw.width; ++i) {
        position[i] = vertices[(first + i) * draw.stride + draw.position];
        if (!all(isfinite(position[i]))) {
            return 0u;
        }
    }
    device const float *values = (device const float *)vertices;
    for (uint distance : draw.distances) {
        if (distance == ~0u || (distance & 0x80000000u) == 0u) {
            continue;
        }
        bool culled = true;
        for (uint i = 0u; i < draw.width; ++i) {
            culled &=
                values[(first + i) * draw.stride * 4u + (distance & 127u)] <
                0.0f;
        }
        if (culled) {
            return 0u;
        }
    }
    // A convex triangle gains at most one vertex per clipping plane.
    float3 polygon[17], clipped[17];
    polygon[0] = float3(1, 0, 0);
    polygon[1] = float3(0, 1, 0);
    polygon[2] = float3(0, 0, 1);
    uint count = draw.width;
    float2 interval = float2(0, 1);
    for (uint plane = 0u; plane < 14u; ++plane) {
        if (!draw.depth_clip && (plane == 4u || plane == 5u)) {
            continue;
        }
        uint distance = plane < 6u ? ~0u : draw.distances[plane - 6u];
        if (plane >= 6u && (distance == ~0u || (distance & 0x80000000u))) {
            continue;
        }
        float3 d = float3(0);
        for (uint i = 0u; i < draw.width; ++i) {
            float4 p = position[i];
            d[i] = plane >= 6u
                       ? values[(first + i) * draw.stride * 4u + distance]
                   : plane == 4u ? p.z
                   : plane == 5u
                       ? p.w - p.z
                       : p.w + ((plane & 1u) ? -p[plane / 2u] : p[plane / 2u]);
        }
        if (draw.width == 1u) {
            if (d.x < 0.0f) {
                return 0u;
            }
        } else if (draw.width == 2u) {
            if (d.x < 0.0f && d.y < 0.0f) {
                return 0u;
            }
            if ((d.x < 0.0f) != (d.y < 0.0f)) {
                float t = d.x / (d.x - d.y);
                if (d.x < 0.0f) {
                    interval.x = max(interval.x, t);
                } else {
                    interval.y = min(interval.y, t);
                }
            }
            if (interval.x > interval.y) {
                return 0u;
            }
        } else {
            uint next = 0u;
            for (uint i = 0u; i < count; ++i) {
                float3 a = polygon[i], b = polygon[(i + 1u) % count];
                float da = dot(a, d), db = dot(b, d);
                if (da >= 0.0f) {
                    clipped[next++] = a;
                }
                if ((da < 0.0f && db > 0.0f) || (da > 0.0f && db < 0.0f)) {
                    clipped[next++] = mix(a, b, da / (da - db));
                }
            }
            count = next;
            if (count < 3u) {
                return 0u;
            }
            for (uint i = 0u; i < count; ++i) {
                polygon[i] = clipped[i];
            }
        }
    }
    return draw.width == 3u ? count - 2u : 1u;
}

kernel void
thufur_pipeline_statistics(device ThufurStatistics &statistics [[buffer(0)]],
                           device const float4 *vertices [[buffer(1)]],
                           device const uint4 &input [[buffer(2)]],
                           device const uint4 *output [[buffer(3)]],
                           device const uchar *indices [[buffer(4)]],
                           device const ulong &filled [[buffer(5)]],
                           constant StatisticsDraw &draw [[buffer(6)]],
                           device const IndirectHeader &indirect [[buffer(7)]],
                           device const uint *source [[buffer(8)]],
                           uint at [[thread_position_in_grid]])
{
    uint count = draw.source_count;
    if (draw.auto_stride != 0u) {
        ulong available =
            (filled - min(filled, ulong(draw.auto_offset))) / draw.auto_stride;
        count = uint(
            min(ulong(count), available - min(available, ulong(draw.first))));
    }
    uint referenced = draw.tessellated == 0u && at < count ? 1u : 0u;
    if (referenced && draw.index_width != 0u) {
        uint index = 0u;
        for (uint i = 0u; i < draw.index_width; ++i) {
            index |= uint(indices[ulong(draw.index_offset) +
                                  ulong(at) * draw.index_width + i])
                     << (i * 8u);
        }
        referenced = index != (draw.index_width == 2u ? 65535u : ~0u);
    }
    uint references = simd_sum(referenced);
    if (simd_is_first()) {
        thufur_statistics_add(statistics.ia_vertices,
                              ulong(references) * draw.instances);
    }
    uint4 raster = output[draw.raster_stream];
    uint primitives = raster.x / draw.width;
    if (at == 0u) {
        if (draw.tessellated == 0u && draw.indirect != 0u && draw.first == 0u) {
            thufur_statistics_add(statistics.ia_vertices,
                                  ulong(indirect.references) *
                                      indirect.arguments[1]);
        }
        if (draw.tessellated == 0u) {
            thufur_statistics_add(statistics.ia_primitives, input.y);
            thufur_statistics_add(statistics.vs_invocations,
                                  ulong(input.y) * draw.input_width);
        }
        if (draw.geometry) {
            thufur_statistics_add(statistics.gs_invocations,
                                  ulong(draw.tessellated != 0u
                                            ? source[0] / draw.input_width
                                            : input.y) *
                                      draw.geometry);
            uint total = 0u;
            for (uint stream = 0u; stream < 4u; ++stream) {
                if (draw.streams & (1u << stream)) {
                    total += output[stream].x / draw.width;
                }
            }
            thufur_statistics_add(statistics.gs_primitives, total);
        }
        if (draw.rasterize) {
            thufur_statistics_add(statistics.clip_invocations, primitives);
        }
    }
    if (draw.rasterize && at < primitives) {
        uint emitted =
            statistics_clipped(vertices, raster.z + at * draw.width, draw);
        thufur_statistics_add(statistics.clip_primitives, emitted);
    }
}

kernel void thufur_statistics_tessellation(device const uint2 *counts
                                           [[buffer(0)]],
                                           constant uint2 &input [[buffer(1)]],
                                           device ThufurStatistics &statistics
                                           [[buffer(2)]],
                                           uint at [[thread_position_in_grid]])
{
    if (at >= input.x) {
        return;
    }
    thufur_statistics_add(statistics.ds_invocations, counts[at].x);
    if (at == 0u) {
        thufur_statistics_add(statistics.hs_invocations, input.x);
        thufur_statistics_add(statistics.ia_primitives, input.x);
        thufur_statistics_add(statistics.ia_vertices, ulong(input.x) * input.y);
        thufur_statistics_add(statistics.vs_invocations,
                              ulong(input.x) * input.y);
    }
}

kernel void thufur_statistics_dispatch(device const uint *groups [[buffer(0)]],
                                       constant uint *threads [[buffer(1)]],
                                       device ThufurStatistics &statistics
                                       [[buffer(2)]])
{
    ulong count = 1ul;
    for (uint i = 0u; i < 3u; ++i) {
        count *= ulong(groups[i]) * threads[i];
    }
    thufur_statistics_add(statistics.cs_invocations, count);
}
