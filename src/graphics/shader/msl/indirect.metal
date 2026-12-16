#include <metal_stdlib>
using namespace metal;

struct DispatchLimit {
    uint z, index, counted;
};
kernel void thufur_dispatch_arguments(device const uint *source [[buffer(0)]],
                                      device uint *arguments [[buffer(1)]],
                                      constant DispatchLimit &limit
                                      [[buffer(2)]],
                                      device const uint *count [[buffer(3)]])
{
    // Out-of-range group counts are undefined in D3D; they execute nothing,
    // as does an ExecuteIndirect command at or past its count.
    uint3 groups = uint3(source[0], source[1], source[2]);
    bool valid = all(groups <= uint3(65535u, 65535u, limit.z)) &&
                 (limit.counted == 0u || limit.index < count[0]);
    for (uint i = 0u; i < 3u; ++i) {
        arguments[i] = valid ? groups[i] : 0u;
    }
}

struct IndirectDrawInput {
    uint offset, index_width, index_bytes, indexed, bound, maximum;
};
struct IndirectDrawState {
    IndirectHeader header;
    FetchStrip strip;
    uint cursor;
};
uint thufur_indirect_index(device const uchar *source, uint at,
                           constant IndirectDrawInput &input)
{
    uint offset = input.offset + at * input.index_width;
    if (input.bound == 0u || offset < input.offset ||
        ulong(offset) + input.index_width > input.index_bytes) {
        return 0u;
    }
    uint result = 0u;
    for (uint i = 0u; i < input.index_width; ++i) {
        result |= uint(source[ulong(offset) + i]) << (i * 8u);
    }
    return result;
}

kernel void thufur_draw_arguments(device const uint *source [[buffer(0)]],
                                  device const uchar *indices [[buffer(1)]],
                                  device IndirectDrawState &state [[buffer(2)]],
                                  device uint *proof [[buffer(3)]],
                                  constant IndirectDrawInput &input
                                  [[buffer(4)]],
                                  constant uint &topology [[buffer(5)]],
                                  uint lane [[thread_index_in_threadgroup]],
                                  uint3 group_size [[threads_per_threadgroup]])
{
    threadgroup long cuts[256];
    threadgroup uint primitive_counts[256], reference_counts[256];
    if (lane == 0u) {
        proof[0] = proof[1] = proof[2] = proof[3] = 0u;
        state.header.arguments[0] = source[0];
        state.header.arguments[1] = source[1];
        state.header.arguments[2] = source[2];
        state.header.arguments[3] = input.indexed != 0u ? source[3] : 0u;
        state.header.arguments[4] = source[input.indexed != 0u ? 4u : 3u];
        state.header.primitives = 0u;
        state.header.topology = topology;
        uint width = thufur_pull_width(topology);
        state.header.width = width;
        state.header.references = 0u;
        for (uint i = 0u; i < 2u; ++i) {
            state.header.padding[i] = 0u;
        }
        state.header.indexed = input.indexed;
    }
    uint count = source[0], instances = source[1];
    if (count == 0u || instances == 0u) {
        return;
    }
    uint primitives = thufur_pull_primitives(topology, count),
         references = count;
    if (input.indexed != 0u && input.bound != 0u && topology < 11u) {
        uint chunk = uint((ulong(count) + group_size.x - 1u) / group_size.x);
        uint begin = uint(min(ulong(lane) * chunk, ulong(count)));
        uint end = uint(min(ulong(begin) + chunk, ulong(count)));
        uint cut = input.index_width == 2u ? 65535u : ~0u;
        long previous = -1;
        for (uint i = begin; i < end; ++i) {
            if (thufur_indirect_index(indices, source[2] + i, input) == cut) {
                previous = i;
            }
        }
        cuts[lane] = previous;
        threadgroup_barrier(mem_flags::mem_threadgroup);
        for (uint distance = 1u; distance < group_size.x; distance *= 2u) {
            long prefix = lane >= distance ? cuts[lane - distance] : -1;
            threadgroup_barrier(mem_flags::mem_threadgroup);
            cuts[lane] = max(cuts[lane], prefix);
            threadgroup_barrier(mem_flags::mem_threadgroup);
        }
        previous = lane == 0u ? -1 : cuts[lane - 1u];
        uint run = uint(long(begin) - previous - 1);
        if (topology == 1u || topology == 2u || topology == 3u ||
            topology == 7u || topology == 9u) {
            run %= thufur_pull_width(topology);
        }
        primitives = references = 0u;
        for (uint i = begin; i < end; ++i) {
            uint value = thufur_indirect_index(indices, source[2] + i, input);
            bool restart = value == cut;
            primitives += thufur_assemble_count(run, restart, topology, run);
            references += restart ? 0u : 1u;
        }
        if (end == count && begin < end && topology == 10u && run >= 6u) {
            ++primitives;
        }
        primitive_counts[lane] = primitives;
        reference_counts[lane] = references;
        threadgroup_barrier(mem_flags::mem_threadgroup);
        if (lane != 0u) {
            return;
        }
        primitives = references = 0u;
        for (uint i = 0u; i < group_size.x; ++i) {
            primitives += primitive_counts[i];
            references += reference_counts[i];
        }
    } else if (lane != 0u) {
        return;
    }
    ulong total = ulong(primitives) * instances;
    if (total > input.maximum) {
        proof[0] = 2u;
        return;
    }
    state.header.primitives = primitives;
    state.header.references = references;
    state.cursor = 0u;
    state.strip.run = state.strip.primitives = 0u;
    for (uint i = 0u; i < 16u; ++i) {
        state.strip.history[i] = 0u;
    }
    proof[1] = uint(total);
    proof[2] = primitives;
}

// Mapping is bounded by the consuming draw slice; the source cursor and strip
// tail survive between slices. A replay (for example a smaller patch batch)
// restarts assembly without retaining an allocation for the complete draw.
kernel void thufur_draw_indices(device const uchar *source [[buffer(0)]],
                                device IndirectDrawState &state [[buffer(1)]],
                                device uint *indices [[buffer(2)]],
                                constant IndirectDrawInput &input [[buffer(3)]],
                                constant FetchSpan &span [[buffer(4)]],
                                uint lane [[thread_index_in_threadgroup]],
                                uint3 group_size [[threads_per_threadgroup]])
{
    uint width = state.header.width;
    uint first = (span.first / width) % state.header.primitives;
    uint count = span.count / width;
    uint topology = state.header.topology;
    bool assembled = input.indexed != 0u && input.bound != 0u && topology < 11u;
    if (!assembled) {
        for (uint at = lane; at < count * width; at += group_size.x) {
            uint source_index = thufur_pull_index(
                topology, first * width + at, width, state.header.primitives);
            indices[at] =
                input.indexed != 0u
                    ? thufur_indirect_index(
                          source, state.header.arguments[2] + source_index,
                          input)
                    : state.header.arguments[2] + source_index;
        }
        return;
    }
    if (lane != 0u) {
        return;
    }
    FetchStrip local = state.strip;
    uint cursor = state.cursor;
    if (first == 0u || local.primitives != first) {
        local = {};
        cursor = 0u;
    }
    uint cut = input.index_width == 2u ? 65535u : ~0u;
    bool list = topology == 1u || topology == 2u || topology == 3u ||
                topology == 7u || topology == 9u;
    uint written = 0u;
    while (local.primitives < first + count) {
        bool end = cursor == state.header.arguments[0];
        uint value =
            end ? cut
                : thufur_indirect_index(
                      source, state.header.arguments[2] + cursor++, input);
        if (end || value == cut) {
            thufur_strip_end(local, indices, topology, written, first);
            continue;
        }
        local.history[local.run & 15u] = value;
        ++local.run;
        uint minimum = topology == 10u ? 8u : width;
        if (local.run >= minimum &&
            (topology != 10u || (local.run & 1u) == 0u)) {
            uint base = local.run - minimum;
            thufur_strip_emit(local, indices, topology, base, base + 6u,
                              written, first);
            if (list) {
                local.run = 0u;
            }
        }
    }
    state.strip = local;
    state.cursor = cursor;
}

kernel void thufur_draw_fetch(constant PullLayout &layout [[buffer(0)]],
                              device float4 *attributes [[buffer(2)]],
                              device uint4 &params [[buffer(3)]],
                              device uint4 &arguments [[buffer(4)]],
                              constant FetchSpan &span [[buffer(5)]],
                              device const uint *indices [[buffer(6)]],
                              device const IndirectHeader &header [[buffer(7)]],
                              uint at [[thread_position_in_grid]])
{
    if (at == 0u) {
        params.z = header.primitives;
        arguments = uint4(params.y * span.width, 1u, 0u, 0u);
    }
    if (at >= params.x) {
        return;
    }
    uint input_width = thufur_pull_width(layout.topology);
    uint primitive = span.first / input_width + at / span.step;
    uint instance = primitive / header.primitives;
    uint source =
        (at / span.step) * input_width + min(at % span.step, input_width - 1u);
    uint fetched_vertex = indices[source] + header.arguments[3];
    for (uint i = 0u; i < layout.count; ++i) {
        PullElement element = layout.elements[i];
        if (element.format.kind == 9u && element.instance == 0u) {
            element.offset = header.indexed != 0u ? header.arguments[3]
                                                  : header.arguments[2];
        } else if (element.instance != 0u && element.format.kind != 9u) {
            element.offset += header.arguments[4] * element.stride;
        }
        attributes[at * layout.count + i] =
            thufur_pull_value(element, fetched_vertex, instance);
    }
}
