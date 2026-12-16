RWByteAddressBuffer words : register(u0);
RWTexture2D<uint64_t> image : register(u1);
RWBuffer<uint64_t> elements : register(u2);
groupshared uint64_t values[2];
groupshared uint64_t seen[3];
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
[numthreads(8, 8, 1)]
void main(uint index : SV_GroupIndex) {
    const uint64_t step = 0x180000001ull, all = ~0ull;
    if (index < 3) {
        seen[index] = 0;
    }
    if (index < 2) {
        values[index] = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    uint64_t texel, element, shared_original, ignored;
    InterlockedAdd(image[uint2(1, 2)], step, texel);
    InterlockedMax(image[uint2(3, 3)], (uint64_t(index) << 32) | index, ignored);
    InterlockedAdd(elements[5], step, element);
    InterlockedCompareExchange(elements[6], 0ull, (0xabcull << 32) | (index + 1), ignored);
    InterlockedAdd(values[0], step, shared_original);
    InterlockedCompareExchange(values[1], 0ull, (0xdefull << 32) | (index + 1), ignored);
    uint ok = BIT(texel % step == 0 && element % step == 0 && shared_original % step == 0, 0);
    InterlockedOr(seen[0], 1ull << (texel / step % 64), ignored);
    InterlockedOr(seen[1], 1ull << (element / step % 64), ignored);
    InterlockedOr(seen[2], 1ull << (shared_original / step % 64), ignored);
    AllMemoryBarrierWithGroupSync();
    uint64_t sum, maximum, total, claimed, shared_sum, shared_claimed;
    InterlockedOr(image[uint2(1, 2)], 0ull, sum);
    InterlockedOr(image[uint2(3, 3)], 0ull, maximum);
    InterlockedOr(elements[5], 0ull, total);
    InterlockedOr(elements[6], 0ull, claimed);
    InterlockedOr(values[0], 0ull, shared_sum);
    InterlockedOr(values[1], 0ull, shared_claimed);
    uint passed = ok
        | BIT(sum == 64 * step && seen[0] == all, 1)
        | BIT(maximum == ((63ull << 32) | 63), 2)
        | BIT(total == 64 * step && seen[1] == all, 3)
        | BIT(claimed >> 32 == 0xabc && uint(claimed) - 1 < 64, 4)
        | BIT(shared_sum == 64 * step && seen[2] == all, 5)
        | BIT(shared_claimed >> 32 == 0xdef && uint(shared_claimed) - 1 < 64, 6);
    words.Store(4 * index, passed);
}
