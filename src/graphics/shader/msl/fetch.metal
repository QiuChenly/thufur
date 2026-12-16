struct FetchSpan {
    uint first, count, instance, index_offset, index_width, base_vertex;
    uint step, width, assembled, auto_offset, auto_stride, instances,
        index_bytes, index_base;
};
uint thufur_fetch_index(device const uchar *indices, constant FetchSpan &span,
                        uint at)
{
    if (span.index_width == 0u) {
        return span.first + at;
    }
    uint offset = span.index_offset + at * span.index_width;
    if (offset < span.index_base ||
        ulong(offset) + span.index_width > span.index_bytes) {
        return 0u;
    }
    uint result = 0u;
    for (uint i = 0u; i < span.index_width; ++i) {
        result |= uint(indices[ulong(offset) + i]) << (i * 8u);
    }
    return result;
}
kernel void thufur_fetch(constant PullLayout &layout [[buffer(0)]],
                         device float4 *attributes [[buffer(2)]],
                         device const uint4 &params [[buffer(3)]],
                         device uint4 &arguments [[buffer(4)]],
                         constant FetchSpan &span [[buffer(5)]],
                         device const uchar *indices [[buffer(6)]],
                         uint vertex_index [[thread_position_in_grid]])
{
    if (vertex_index == 0u) {
        arguments = uint4(params.y * span.width, 1u, 0u, 0u);
    }
    if (vertex_index >= params.x) {
        return;
    }
    uint per_instance = params.z * span.step;
    uint instance = span.instance + vertex_index / per_instance;
    uint at = vertex_index % per_instance;
    uint source = thufur_pull_index(layout.topology, at, span.step, params.z);
    uint fetched_vertex;
    if (span.assembled != 0u) {
        uint input_width = thufur_pull_width(layout.topology);
        source = at / span.step * input_width +
                 min(at % span.step, input_width - 1u);
        fetched_vertex = ((device const uint *)indices)[source];
    } else {
        fetched_vertex = thufur_fetch_index(indices, span, source);
    }
    fetched_vertex += span.base_vertex;
    for (uint i = 0u; i < layout.count; ++i) {
        attributes[vertex_index * layout.count + i] =
            thufur_pull_value(layout.elements[i], fetched_vertex, instance);
    }
}

kernel void thufur_fetch_count(constant FetchSpan &span [[buffer(0)]],
                               device const ulong &filled [[buffer(1)]],
                               device uint4 &params [[buffer(2)]],
                               constant uint &topology [[buffer(3)]])
{
    uint available = uint((filled - min(filled, ulong(span.auto_offset))) /
                          span.auto_stride);
    uint count = min(span.count, available - min(available, span.first));
    uint primitives = thufur_pull_primitives(topology, count);
    params = uint4(primitives * span.step, primitives, primitives, params.w);
}
