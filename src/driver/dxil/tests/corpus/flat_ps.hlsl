cbuffer C : register(b0) { float4 tint; };
Texture2D<float4> image : register(t0);
SamplerState s : register(s0);
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    return image.Sample(s, uv) * tint;
}
