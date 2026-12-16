cbuffer C : register(b0) { float4 tint; uint mode; };
Texture2D<float4> image : register(t0);
SamplerState s : register(s0);
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    float4 c = image.Sample(s, uv);
    if (c.a < 0.5) discard;
    if (mode == 1) { c.rgb *= tint.rgb; } else if (mode == 2) { c.rgb = c.bgr; if (c.r > 0.5) c.g = 0; }
    float sum = 0;
    for (uint i = 0; i < mode * 3; i++) { sum += c[i & 3]; if (sum > 2) break; if (i == 1) continue; sum *= 0.5; }
    switch (mode) { case 0: c.r = sum; break; case 3: c.g = sum; case 4: c.b = sum; break; default: c.a = 1; }
    return c;
}
