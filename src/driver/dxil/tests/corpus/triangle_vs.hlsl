struct V { float4 p : SV_Position; float2 uv : TEXCOORD; };
V main(uint id : SV_VertexID) {
    V v; float2 c = float2((id << 1) & 2, id & 2);
    v.p = float4(c * float2(2, -2) + float2(-1, 1), 0, 1); v.uv = c; return v;
}
