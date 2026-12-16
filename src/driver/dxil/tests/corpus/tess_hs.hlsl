struct C { float4 p : POSITION; };
struct F { float e[3] : SV_TessFactor; float i : SV_InsideTessFactor; };
F patch(InputPatch<C, 3> c) { F f; f.e[0] = f.e[1] = f.e[2] = f.i = 2; return f; }
[domain("tri")] [partitioning("integer")] [outputtopology("triangle_cw")] [outputcontrolpoints(3)] [patchconstantfunc("patch")] [maxtessfactor(8)]
C main(InputPatch<C, 3> c, uint i : SV_OutputControlPointID) { return c[i]; }
