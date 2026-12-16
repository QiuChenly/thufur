RWStructuredBuffer<uint> out_buffer : register(u0);
RWByteAddressBuffer raw : register(u1);
Buffer<float4> typed : register(t0);
cbuffer C : register(b0) { uint width; uint height; };
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex) {
    uint total = 0;
    for (uint y = 0; y < height; y++) {
        for (uint x = 0; x < width; x++) {
            if ((x ^ y) & 1) continue;
            uint v = uint(typed[x + y * width].r * 255);
            do { total += v & 1; v >>= 1; } while (v != 0);
            if (total > 1000) break;
        }
        if (total > 1000) break;
    }
    InterlockedAdd(out_buffer[id.x], total);
    raw.Store(id.y * 4, total + index);
    uint old; raw.InterlockedMax(0, total, old);
    GroupMemoryBarrierWithGroupSync();
}
