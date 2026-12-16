#include <metal_stdlib>
using namespace metal;
struct StreamComponent {
    uint source, slot, offset;
};
struct StreamPlan {
    uint count, targets, strides[4];
    StreamComponent components[128];
};
struct StreamTargets {
    uint mask, lengths[4], offsets[4];
};
struct StreamCount {
    ulong written, needed;
};
struct StreamState {
    ulong cursor[4], written, needed;
    StreamCount additional[3];
};
struct StreamDraw {
    ulong begin[4];
    uint vertices, first;
};

kernel void thufur_stream_bind(constant StreamTargets &targets [[buffer(0)]],
                               device StreamState &state [[buffer(1)]],
                               device ulong &filled0 [[buffer(10)]],
                               device ulong &filled1 [[buffer(11)]],
                               device ulong &filled2 [[buffer(12)]],
                               device ulong &filled3 [[buffer(13)]])
{
    device ulong *filled[] = {&filled0, &filled1, &filled2, &filled3};
    for (uint slot = 0; slot < 4; ++slot) {
        if (!(targets.mask & (1u << slot))) {
            continue;
        }
        if (targets.offsets[slot] != ~0u) {
            *filled[slot] = targets.offsets[slot];
        }
        state.cursor[slot] = *filled[slot];
    }
}

kernel void thufur_stream_count(constant StreamPlan &plan [[buffer(0)]],
                                device StreamState &state [[buffer(1)]],
                                constant StreamTargets &targets [[buffer(2)]],
                                device const uint *arguments [[buffer(3)]],
                                device StreamDraw &draw [[buffer(4)]],
                                constant uint2 &params [[buffer(5)]],
                                device ulong &filled0 [[buffer(10)]],
                                device ulong &filled1 [[buffer(11)]],
                                device ulong &filled2 [[buffer(12)]],
                                device ulong &filled3 [[buffer(13)]])
{
    device ulong *filled[] = {&filled0, &filled1, &filled2, &filled3};
    uint width = params.x;
    uint needed = arguments[0] / width, written = plan.targets ? needed : 0;
    draw.first = arguments[2];
    for (uint slot = 0; slot < 4; ++slot) {
        draw.begin[slot] = state.cursor[slot];
        if (!(plan.targets & (1u << slot))) {
            continue;
        }
        if (!(targets.mask & (1u << slot))) {
            written = 0;
            continue;
        }
        ulong remaining = targets.lengths[slot] -
                          min(ulong(targets.lengths[slot]), state.cursor[slot]);
        written = min(ulong(written),
                      remaining / (ulong(plan.strides[slot]) * 4u * width));
    }
    draw.vertices = written * width;
    if (params.y == 0u) {
        state.written += written;
        state.needed += plan.targets ? needed : 0;
    } else {
        state.additional[params.y - 1u].written += written;
        state.additional[params.y - 1u].needed += plan.targets ? needed : 0;
    }
    for (uint slot = 0; slot < 4; ++slot) {
        if (!(plan.targets & targets.mask & (1u << slot))) {
            continue;
        }
        state.cursor[slot] += ulong(draw.vertices) * plan.strides[slot] * 4u;
        *filled[slot] = state.cursor[slot];
    }
}

kernel void thufur_stream_capture(constant StreamPlan &plan [[buffer(0)]],
                                  device const uint *vertices [[buffer(1)]],
                                  device const StreamDraw &draw [[buffer(4)]],
                                  constant uint4 &params [[buffer(5)]],
                                  device uint *output0 [[buffer(10)]],
                                  device uint *output1 [[buffer(11)]],
                                  device uint *output2 [[buffer(12)]],
                                  device uint *output3 [[buffer(13)]],
                                  uint vertex_index [[thread_position_in_grid]])
{
    if (vertex_index >= draw.vertices) {
        return;
    }
    device uint *outputs[] = {output0, output1, output2, output3};
    for (uint i = 0; i < plan.count; ++i) {
        StreamComponent c = plan.components[i];
        ulong at = draw.begin[c.slot] / 4u +
                   ulong(vertex_index) * plan.strides[c.slot] + c.offset;
        uint words = params.z * 4u;
        outputs[c.slot][at] =
            c.source < words
                ? vertices[(ulong(draw.first) + vertex_index) * words +
                           c.source]
                : 0u;
    }
}
