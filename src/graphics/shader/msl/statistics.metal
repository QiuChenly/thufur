// Two 32-bit atomics form a counter read only after GPU completion.
struct ThufurStatistics {
    atomic_uint ia_vertices[2], ia_primitives[2], vs_invocations[2];
    atomic_uint gs_invocations[2], gs_primitives[2];
    atomic_uint clip_invocations[2], clip_primitives[2], ps_invocations[2];
    atomic_uint hs_invocations[2], ds_invocations[2], cs_invocations[2];
};
static_assert(sizeof(ThufurStatistics) == 88, "statistics wire layout");

inline void thufur_statistics_add(device atomic_uint *counter, ulong value)
{
    uint low = uint(value);
    uint before = atomic_fetch_add_explicit(counter, low, memory_order_relaxed);
    uint high = uint(value >> 32) + uint(before > 0xffffffffu - low);
    if (high != 0u) {
        atomic_fetch_add_explicit(counter + 1, high, memory_order_relaxed);
    }
}

inline void thufur_statistics_pixel(device ThufurStatistics &statistics,
                                    ushort lane, bool active)
{
    uint bit = !active || simd_is_helper_thread() ? 0u : (1u << lane);
    uint mask = quad_shuffle(bit, 0) | quad_shuffle(bit, 1) |
                quad_shuffle(bit, 2) | quad_shuffle(bit, 3);
    // Only the first non-helper lane counts the four actual quad invocations.
    if (bit != 0u && (mask & (bit - 1u)) == 0u) {
        thufur_statistics_add(statistics.ps_invocations, 4u);
    }
}
