struct I { float4 p : SV_Position; float3 n : NORMAL; float2 uv : TEXCOORD0; nointerpolation uint m : MATERIAL; };
struct O { float4 c : SV_Target0; float4 d : SV_Target1; float depth : SV_Depth; };
Texture2D<float4> t[4] : register(t0, space1);
SamplerState s : register(s0);
SamplerComparisonState cmp : register(s1);
Texture2D<float> shadow : register(t8);
StructuredBuffer<float4x4> mats : register(t9);
O main(I i, bool front : SV_IsFrontFace) {
    O o; float l = saturate(dot(normalize(i.n), float3(0, 1, 0)));
    float4 b = t[NonUniformResourceIndex(i.m & 3)].SampleBias(s, i.uv, 0.5);
    float v = shadow.SampleCmpLevelZero(cmp, i.uv, 0.5);
    float3 w = front ? mul(mats[i.m], float4(i.n, 0)).xyz : -i.n;
    uint dims, lv; t[0].GetDimensions(0, dims, dims, lv);
    o.c = float4(b.rgb * l * v + w * 0.1, ddx(i.uv.x) + lv);
    o.d = t[1].Load(int3(i.p.xy, 0)) + t[2].GatherRed(s, i.uv);
    o.depth = i.p.z * 0.5; return o;
}
