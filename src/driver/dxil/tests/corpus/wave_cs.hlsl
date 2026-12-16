RWBuffer<uint> o : register(u0);
[numthreads(32, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint a = WaveGetLaneIndex();
    uint b = WaveActiveSum(a);
    if (WaveIsFirstLane()) o[0] = b;
    o[id.x + 1] = WaveReadLaneFirst(a) + WaveGetLaneCount() + (WaveActiveAnyTrue(a > 3) ? 1 : 0);
    uint64_t wide = uint64_t(a) << 40; o[id.x + 40] = uint(wide >> 38);
}
