struct P { float4 p : SV_Position; float4 c : COLOR; };
[maxvertexcount(4)] void main(triangle P i[3], inout TriangleStream<P> o, uint id : SV_PrimitiveID) {
    for (uint k = 0; k < 3; k++) { P v = i[k]; v.c.r = id; o.Append(v); }
    o.RestartStrip();
}
