/* A fan's triangles share the first vertex of their run, which the
 * history may have dropped, so the run keeps it as its center. */
struct FetchStrip {
    uint history[16], run, primitives, center;
};
void thufur_strip_emit(thread FetchStrip &state, device uint *indices,
                       uint topology, uint base, uint next,
                       thread uint &written, uint first = 0u)
{
    uint at[6];
    uint width = thufur_pull_width(topology);
    for (uint i = 0u; i < width; ++i) {
        at[i] = base + i;
    }
    if (topology == 6u) {
        at[0] = base + 1u;
        at[1] = base + 2u;
    }
    if (topology == 5u && (base & 1u) != 0u) {
        at[1] = base + 2u;
        at[2] = base + 1u;
    }
    if (topology == 10u) {
        uint previous = base == 0u ? 1u : base - 2u;
        uint even[] = {base, previous, base + 2u, next, base + 4u, base + 3u};
        uint odd[] = {base, base + 3u, base + 4u, next, base + 2u, previous};
        for (uint i = 0u; i < 6u; ++i) {
            at[i] = (base & 2u) == 0u ? even[i] : odd[i];
        }
    }
    if (state.primitives >= first) {
        for (uint i = 0u; i < width; ++i) {
            indices[written * width + i] = state.history[at[i] & 15u];
        }
        if (topology == 6u) {
            indices[written * width + 2u] = state.center;
        }
        ++written;
    }
    ++state.primitives;
}
void thufur_strip_end(thread FetchStrip &state, device uint *indices,
                      uint topology, thread uint &written, uint first = 0u)
{
    if (topology == 10u && state.run >= 6u) {
        uint base = (state.run / 2u) * 2u - 6u;
        thufur_strip_emit(state, indices, topology, base, base + 5u, written,
                          first);
    }
    state.run = 0u;
}
uint thufur_assemble_count(uint run, bool cut, uint topology, thread uint &next)
{
    uint written = 0u;
    if (cut) {
        written = topology == 10u && run >= 6u ? 1u : 0u;
        next = 0u;
        return written;
    }
    next = run + 1u;
    uint minimum = topology == 10u ? 8u : thufur_pull_width(topology);
    if (next >= minimum && (topology != 10u || (next & 1u) == 0u)) {
        written = 1u;
        if (topology == 1u || topology == 2u || topology == 3u ||
            topology == 7u || topology == 9u) {
            next = 0u;
        }
    }
    return written;
}

/* One group handles a bounded slice. Prefix maxima locate the preceding cut;
 * prefix sums give each lane a disjoint output range. Histories remain private
 * until every lane has consumed the previous slice's tail. */
kernel void thufur_assemble(constant FetchSpan &span [[buffer(0)]],
                            constant uint4 &control [[buffer(1)]],
                            device const uchar *source [[buffer(2)]],
                            device FetchStrip &state [[buffer(3)]],
                            device uint *indices [[buffer(4)]],
                            device uint4 &params [[buffer(5)]],
                            device uint *arguments [[buffer(6)]],
                            device const ulong &filled [[buffer(7)]],
                            uint lane [[thread_index_in_threadgroup]],
                            uint3 size [[threads_per_threadgroup]])
{
    threadgroup int cuts[256];
    threadgroup uint counts[256];
    uint topology = control.x;
    uint old_run = control.y != 0u ? 0u : state.run;
    uint offset = control.y != 0u ? 0u : state.primitives;
    uint count = span.count;
    bool last = control.z != 0u;
    if (span.auto_stride != 0u) {
        uint available = uint((filled - min(filled, ulong(span.auto_offset))) /
                              span.auto_stride);
        count = min(count, available - min(available, span.first));
        last |= ulong(span.first) + count >= available;
    }
    uint cut = span.index_width == 2u ? 65535u : ~0u;
    uint chunk = (count + size.x - 1u) / size.x;
    uint begin = min(lane * chunk, count), end = min(begin + chunk, count);
    int previous = -1;
    for (uint i = begin; i < end; ++i) {
        if (control.w != 0u && thufur_fetch_index(source, span, i) == cut) {
            previous = int(i);
        }
    }
    cuts[lane] = previous;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint distance = 1u; distance < size.x; distance *= 2u) {
        int prefix = lane >= distance ? cuts[lane - distance] : -1;
        threadgroup_barrier(mem_flags::mem_threadgroup);
        cuts[lane] = max(cuts[lane], prefix);
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    previous = lane == 0u ? -1 : cuts[lane - 1u];
    FetchStrip local;
    local.run = previous < 0 ? old_run + begin : begin - uint(previous) - 1u;
    local.primitives = 0u;
    uint start = previous < 0 ? 0u : uint(previous) + 1u;
    local.center =
        previous < 0 && old_run != 0u
            ? state.center
            : thufur_fetch_index(source, span, min(start, count - 1u));
    bool list = topology == 1u || topology == 2u || topology == 3u ||
                topology == 7u || topology == 9u;
    if (list) {
        local.run %= thufur_pull_width(topology);
    }
    for (uint back = 1u; back <= min(local.run, 16u); ++back) {
        int at = int(begin) - int(back);
        local.history[(local.run - back) & 15u] =
            at < 0 ? state.history[(old_run + uint(at)) & 15u]
                   : thufur_fetch_index(source, span, uint(at));
    }
    uint run = local.run, total = 0u;
    for (uint i = begin; i < end; ++i) {
        uint index = thufur_fetch_index(source, span, i);
        total += thufur_assemble_count(run, control.w != 0u && index == cut,
                                       topology, run);
    }
    bool final_lane = end == count && (begin < end || lane == 0u);
    if (final_lane && last && topology == 10u && run >= 6u) {
        ++total;
    }
    counts[lane] = total;
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint distance = 1u; distance < size.x; distance *= 2u) {
        uint prefix = lane >= distance ? counts[lane - distance] : 0u;
        threadgroup_barrier(mem_flags::mem_threadgroup);
        counts[lane] += prefix;
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    uint written = lane == 0u ? 0u : counts[lane - 1u];
    for (uint i = begin; i < end; ++i) {
        uint index = thufur_fetch_index(source, span, i);
        if (control.w != 0u && index == cut) {
            thufur_strip_end(local, indices, topology, written);
            continue;
        }
        if (local.run == 0u) {
            local.center = index;
        }
        local.history[local.run & 15u] = index;
        ++local.run;
        uint minimum = topology == 10u ? 8u : thufur_pull_width(topology);
        if (local.run >= minimum &&
            (topology != 10u || (local.run & 1u) == 0u)) {
            uint base = local.run - minimum;
            thufur_strip_emit(local, indices, topology, base, base + 6u,
                              written);
            if (list) {
                local.run = 0u;
            }
        }
    }
    if (final_lane && last) {
        thufur_strip_end(local, indices, topology, written);
    }
    threadgroup_barrier(mem_flags::mem_device | mem_flags::mem_threadgroup);
    if (final_lane) {
        state.run = local.run;
        state.center = local.center;
        for (uint back = 1u; back <= min(local.run, 16u); ++back) {
            uint at = (local.run - back) & 15u;
            state.history[at] = local.history[at];
        }
    }
    if (lane == 0u) {
        uint primitives = counts[size.x - 1u];
        state.primitives = offset + primitives;
        params = uint4(primitives * span.step * span.instances,
                       primitives * span.instances, primitives, offset);
        arguments[0] = primitives * thufur_pull_width(topology);
        arguments[1] = span.instances;
        arguments[2] = 0u;
        arguments[3] = span.base_vertex;
        arguments[4] = span.instance;
    }
}
