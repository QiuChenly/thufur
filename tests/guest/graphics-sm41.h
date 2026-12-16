// FL10.1 admission and execution through the real runtime, with a WARP
// reference.
static const char sm41Triangle[] =
    "float4 vs(uint id:SV_VertexID):SV_Position{"
    "float2 p[3]={float2(-1,-1),float2(-1,3),float2(3,-1)};"
    "return float4(p[id],.25,1);}";

static ID3D11VertexShader *sm41_triangle(ID3D11Device *device,
                                         const char *profile)
{
    return vertex_shader(device, sm41Triangle, sizeof(sm41Triangle) - 1, "vs",
                         profile);
}

__declspec(noinline) static void sm41_wide(ID3D11Device *device,
                                           ID3D11DeviceContext *context,
                                           bool indexed = false)
{
    static char source[12288];
    lstrcpyA(source, "struct I{");
    char line[192];
    D3D11_INPUT_ELEMENT_DESC elements[32] = {};
    ID3D11Buffer *buffers[32] = {};
    UINT strides[32] = {}, offsets[32] = {};
    float expected = .25f / 16;
    for (UINT i = 0; i < 32; i++) {
        wsprintfA(line, "float4 a%u:ATTR%u;", i, i);
        lstrcatA(source, line);
        elements[i] = {"ATTR", i, DXGI_FORMAT_R32G32B32A32_FLOAT,
                       i,      0, D3D11_INPUT_PER_VERTEX_DATA,
                       0};
        float values[3][4] = {
            {-.5f, .5f, .25f, 1}, {.5f, -.5f, .25f, 1}, {-.5f, -.5f, .25f, 1}};
        if (i) {
            for (auto &value : values) {
                value[0] = i / 128.f;
                value[1] = i / 256.f;
                value[2] = i / 512.f;
                value[3] = 1 / 64.f;
            }
            expected += (i * 3 / 128.f + 1 / 8.f) / 32;
        }
        D3D11_BUFFER_DESC desc = {};
        desc.ByteWidth = sizeof(values);
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_VERTEX_BUFFER;
        D3D11_SUBRESOURCE_DATA data = {values, 0, 0};
        require(device->CreateBuffer(&desc, &data, &buffers[i]));
        strides[i] = sizeof(values[0]);
    }
    lstrcatA(source, "};struct V{float4 p:SV_Position;");
    for (UINT i = 1; i < 32; i++) {
        wsprintfA(line, "float4 a%u:TEXCOORD%u;", i, i);
        lstrcatA(source, line);
    }
    lstrcatA(source, "};V vs(I input){V v;v.p=input.a0;");
    for (UINT i = 1; i < 32; i++) {
        wsprintfA(line, "v.a%u=input.a%u;", i, i);
        lstrcatA(source, line);
    }
    lstrcatA(source, "return v;}float ps(V v):SV_Target{float4 sum=0;");
    for (UINT i = 1; i < 32; i++) {
        wsprintfA(line, "sum+=v.a%u;", i);
        lstrcatA(source, line);
    }
    lstrcatA(source, "return dot(sum,float4(1,2,4,8))/32+v.p.z/16;}"
                     "[maxvertexcount(3)]void gs(triangle V input[3],"
                     "inout TriangleStream<V> output){"
                     "for(uint i=0;i<3;i++)output.Append(input[i]);}");
    ID3D11Buffer *control = nullptr;
    if (indexed) {
        lstrcpyA(
            source,
            "cbuffer C:register(b0){uint4 indices;}"
            "struct I{float4 a[32]:ATTR0;};struct V{float4 p:SV_Position;float4 a[31]:TEXCOORD0;};"
            "V vs(I input){V v;v.p=input.a[0];"
            "[unroll]for(uint i=0;i<31;i++)v.a[i]=input.a[i+1];"
            "v.a[30]=input.a[indices.x+1];return v;}"
            "float ps(V v):SV_Target{float4 sum=0;[unroll]for(uint i=0;i<31;i++)sum+=v.a[i];"
            "return dot(sum,float4(1,2,4,8))/32+v.p.z/16;}"
            "[maxvertexcount(3)]void gs(triangle V input[3],inout TriangleStream<V> output){"
            "[loop]for(uint v=0;v<3;v++){V o;o.p=input[v].p;"
            "[unroll]for(uint i=0;i<31;i++)o.a[i]=input[v].a[i];"
            "o.a[30]=input[v].a[indices.x];output.Append(o);}}");
        const UINT values[4] = {30, 0, 0, 0};
        D3D11_BUFFER_DESC desc = {};
        desc.ByteWidth = sizeof(values);
        desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        D3D11_SUBRESOURCE_DATA data = {&values, 0, 0};
        require(device->CreateBuffer(&desc, &data, &control));
        context->VSSetConstantBuffers(0, 1, &control);
        context->GSSetConstantBuffers(0, 1, &control);
    }
    ID3DBlob *vs = compile_shader(source, lstrlenA(source), "vs",
                                  indexed ? "vs_5_0" : "vs_4_1"),
             *ps = compile_shader(source, lstrlenA(source), "ps",
                                  indexed ? "ps_5_0" : "ps_4_1"),
             *gs = compile_shader(source, lstrlenA(source), "gs",
                                  indexed ? "gs_5_0" : "gs_4_1");
    ID3D11VertexShader *vertex = nullptr;
    ID3D11PixelShader *pixel = nullptr;
    ID3D11GeometryShader *geometry = nullptr;
    ID3D11InputLayout *layout = nullptr;
    require(device->CreateVertexShader(vs->GetBufferPointer(),
                                       vs->GetBufferSize(), nullptr, &vertex));
    require(device->CreatePixelShader(ps->GetBufferPointer(),
                                      ps->GetBufferSize(), nullptr, &pixel));
    require(device->CreateGeometryShader(
        gs->GetBufferPointer(), gs->GetBufferSize(), nullptr, &geometry));
    require(device->CreateInputLayout(elements, 32, vs->GetBufferPointer(),
                                      vs->GetBufferSize(), &layout));
    vs->Release();
    ps->Release();
    gs->Release();
    D3D11_TEXTURE2D_DESC desc = {};
    desc.Width = desc.Height = 4;
    desc.MipLevels = desc.ArraySize = 1;
    desc.Format = DXGI_FORMAT_R32_FLOAT;
    desc.SampleDesc.Count = 4;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET;
    ID3D11Texture2D *target = nullptr, *resolved = nullptr, *staging = nullptr,
                    *depth = nullptr;
    require(device->CreateTexture2D(&desc, nullptr, &target));
    ID3D11RenderTargetView *output = nullptr;
    require(device->CreateRenderTargetView(target, nullptr, &output));
    desc.Format = DXGI_FORMAT_D24_UNORM_S8_UINT;
    desc.BindFlags = D3D11_BIND_DEPTH_STENCIL;
    require(device->CreateTexture2D(&desc, nullptr, &depth));
    ID3D11DepthStencilView *depthView = nullptr;
    require(device->CreateDepthStencilView(depth, nullptr, &depthView));
    desc.Format = DXGI_FORMAT_R32_FLOAT;
    desc.SampleDesc.Count = 1;
    desc.BindFlags = 0;
    require(device->CreateTexture2D(&desc, nullptr, &resolved));
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateTexture2D(&desc, nullptr, &staging));
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = raster.MultisampleEnable = TRUE;
    ID3D11RasterizerState *rasterizer = nullptr;
    require(device->CreateRasterizerState(&raster, &rasterizer));
    context->IASetInputLayout(layout);
    context->IASetVertexBuffers(0, 32, buffers, strides, offsets);
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetShader(pixel, nullptr, 0);
    context->RSSetState(rasterizer);
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->RSSetViewports(1, &viewport);
    context->OMSetRenderTargets(1, &output, depthView);
    const D3D11_PRIMITIVE_TOPOLOGY topologies[] = {
        D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
        D3D11_PRIMITIVE_TOPOLOGY_POINTLIST, D3D11_PRIMITIVE_TOPOLOGY_LINESTRIP};
    for (UINT mode = 0; mode < (indexed ? 2u : 4u); mode++) {
        record(indexed ? "sm5-indexed-start" : "sm41-wide-start", mode, 32, 4,
               S_OK);
        const float clear[4] = {};
        context->ClearRenderTargetView(output, clear);
        context->ClearDepthStencilView(depthView, D3D11_CLEAR_DEPTH, 1, 0);
        context->GSSetShader(mode == 1 ? geometry : nullptr, nullptr, 0);
        context->IASetPrimitiveTopology(topologies[mode]);
        context->Draw(3, 0);
        context->ResolveSubresource(resolved, 0, target, 0,
                                    DXGI_FORMAT_R32_FLOAT);
        context->CopyResource(staging, resolved);
        D3D11_MAPPED_SUBRESOURCE map = {};
        require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
        UINT covered = 0;
        for (UINT y = 0; y < 4; y++) {
            auto *row = reinterpret_cast<const float *>(
                static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
            for (UINT x = 0; x < 4; x++) {
                if (row[x] == 0) {
                    continue;
                }
                bool valid = false;
                for (UINT samples = 1; samples <= 4; samples++) {
                    float difference = row[x] - expected * samples / 4;
                    valid |= difference >= -.0001f && difference <= .0001f;
                }
                if (!valid) {
                    UINT bits;
                    memcpy(&bits, &row[x], 4);
                    record("sm41-wide-pixel", mode, y * 4 + x, bits, E_FAIL);
                    require(E_FAIL);
                }
                covered++;
            }
        }
        context->Unmap(staging, 0);
        require(covered ? S_OK : E_FAIL);
        record(indexed ? "sm5-indexed" : "sm41-wide", mode, covered, 32, S_OK);
    }
    context->ClearState();
    if (control) {
        control->Release();
    }
    for (auto *buffer : buffers) {
        buffer->Release();
    }
    rasterizer->Release();
    depthView->Release();
    output->Release();
    depth->Release();
    staging->Release();
    resolved->Release();
    target->Release();
    layout->Release();
    geometry->Release();
    pixel->Release();
    vertex->Release();
}

static void sm41_texture_pixels(ID3D11Device *device,
                                ID3D11DeviceContext *context,
                                ID3D11Texture2D *target,
                                ID3D11Texture2D *staging, const char *source,
                                ID3D11ShaderResourceView **views, UINT count,
                                ID3D11SamplerState *sampler,
                                const float expected[4])
{
    ID3D11PixelShader *pixel =
        pixel_shader(device, source, lstrlenA(source), "ps", "ps_4_1");
    context->PSSetShader(pixel, nullptr, 0);
    context->PSSetShaderResources(0, count, views);
    context->PSSetSamplers(0, 1, &sampler);
    context->Draw(3, 0);
    multisample_pixels(context, target, staging, expected);
    ID3D11ShaderResourceView *empty[2] = {};
    context->PSSetShaderResources(0, count, empty);
    pixel->Release();
}

static void sm41_textures(ID3D11Device *device, ID3D11DeviceContext *context)
{
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_4_1");
    context->VSSetShader(vertex, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    auto [target, output, staging] =
        readback_target(device, 4, 4, DXGI_FORMAT_R32G32B32A32_FLOAT);
    context->OMSetRenderTargets(1, &output, nullptr);
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->RSSetViewports(1, &viewport);
    D3D11_SAMPLER_DESC sampling = {};
    sampling.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    sampling.AddressU = sampling.AddressV = sampling.AddressW =
        D3D11_TEXTURE_ADDRESS_CLAMP;
    sampling.MaxAnisotropy = 1;
    sampling.ComparisonFunc = D3D11_COMPARISON_NEVER;
    sampling.MaxLOD = D3D11_FLOAT32_MAX;
    ID3D11SamplerState *sampler = nullptr;
    require(device->CreateSamplerState(&sampling, &sampler));
    D3D11_TEXTURE2D_DESC desc = {};
    desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
    // Gather's ordering is lower-left, lower-right, upper-right, upper-left.
    const DXGI_FORMAT formats[] = {DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R16_FLOAT,
                                   DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16_SNORM,
                                   DXGI_FORMAT_R8_UNORM,  DXGI_FORMAT_R8_SNORM};
    for (UINT i = 0; i < 6; i++) {
        UINT support = 0;
        require(device->CheckFormatSupport(formats[i], &support));
        require(support & D3D11_FORMAT_SUPPORT_SHADER_GATHER ? S_OK : E_FAIL);
        float floats[] = {.25f, .5f, .75f, 1};
        const USHORT halves[] = {0x3400, 0x3800, 0x3a00, 0x3c00};
        USHORT words[4];
        BYTE bytes[4];
        UINT maximum = i == 2 ? 65535 : i == 3 ? 32767 : i == 4 ? 255 : 127;
        float expected[4];
        const UINT order[] = {2, 3, 1, 0};
        for (UINT n = 0; n < 4; n++) {
            UINT value = maximum * (n + 1) / 4;
            words[n] = static_cast<USHORT>(value);
            bytes[n] = static_cast<BYTE>(value);
            expected[n] = i < 2 ? floats[order[n]]
                                : float(maximum * (order[n] + 1) / 4) / maximum;
        }
        const void *data = i == 0   ? static_cast<void *>(floats)
                           : i == 1 ? static_cast<const void *>(halves)
                           : i < 4  ? static_cast<void *>(words)
                                    : static_cast<void *>(bytes);
        UINT unit = i == 0 ? 4 : i < 4 ? 2 : 1;
        desc.Width = desc.Height = 2;
        desc.Format = formats[i];
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        D3D11_SUBRESOURCE_DATA initial = {data, 2 * unit, 0};
        ID3D11Texture2D *image = nullptr;
        ID3D11ShaderResourceView *view = nullptr;
        require(device->CreateTexture2D(&desc, &initial, &image));
        require(device->CreateShaderResourceView(image, nullptr, &view));
        sm41_texture_pixels(
            device, context, target, staging,
            "Texture2D<float> t:register(t0);SamplerState s:register(s0);"
            "float4 ps():SV_Target{return t.Gather(s,float2(.5,.5));}",
            &view, 1, sampler, expected);
        if (!i) {
            const float lodExpected[] = {0, -1, 0, 1};
            sm41_texture_pixels(
                device, context, target, staging,
                "Texture2D<float> t:register(t0);SamplerState s:register(s0);"
                "float4 ps(float4 p:SV_Position):SV_Target{float2 uv=p.xy/4;"
                "return float4(t.CalculateLevelOfDetail(s,uv),"
                "t.CalculateLevelOfDetailUnclamped(s,uv),0,1);}",
                &view, 1, sampler, lodExpected);
        }
        view->Release();
        image->Release();
        record("sm41-gather", i, formats[i], support, S_OK);
    }
    float faces[12][4];
    D3D11_SUBRESOURCE_DATA initial[12] = {};
    for (UINT i = 0; i < 12; i++) {
        for (float &value : faces[i]) {
            value = (i + 1) / 16.f;
        }
        initial[i] = {faces[i], 2 * sizeof(float), 0};
    }
    desc.Format = DXGI_FORMAT_R32_FLOAT;
    desc.ArraySize = 12;
    desc.MiscFlags = D3D11_RESOURCE_MISC_TEXTURECUBE;
    ID3D11Texture2D *cube = nullptr;
    ID3D11ShaderResourceView *cubeView = nullptr;
    require(device->CreateTexture2D(&desc, initial, &cube));
    D3D11_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Format = desc.Format;
    srv.ViewDimension = D3D11_SRV_DIMENSION_TEXTURECUBEARRAY;
    srv.TextureCubeArray = {0, 1, 6, 1};
    require(device->CreateShaderResourceView(cube, &srv, &cubeView));
    const float cubeExpected[] = {7 / 16.f, 8 / 16.f, 2, 1};
    sm41_texture_pixels(
        device, context, target, staging,
        "TextureCubeArray<float> t:register(t0);SamplerState s:register(s0);"
        "float4 ps():SV_Target{uint w,h,n,l;t.GetDimensions(0,w,h,n,l);"
        "return float4(t.SampleLevel(s,float4(1,0,0,0),0),"
        "t.SampleLevel(s,float4(-1,0,0,0),0),w,n);}",
        &cubeView, 1, sampler, cubeExpected);
    cubeView->Release();
    cube->Release();
    record("sm41-cube-array", 0, 12, 6, S_OK);
    ID3D11Resource *arrays[2] = {};
    ID3D11ShaderResourceView *arrayViews[2] = {};
    const float values[] = {.25f, .75f};
    D3D11_SUBRESOURCE_DATA arrayData[] = {{values, 4, 0}, {values + 1, 4, 0}};
    D3D11_TEXTURE1D_DESC one = {1,
                                1,
                                2,
                                DXGI_FORMAT_R32_FLOAT,
                                D3D11_USAGE_IMMUTABLE,
                                D3D11_BIND_SHADER_RESOURCE,
                                0,
                                0};
    ID3D11Texture1D *oneImage = nullptr;
    require(device->CreateTexture1D(&one, arrayData, &oneImage));
    arrays[0] = oneImage;
    desc.Width = desc.Height = 1;
    desc.ArraySize = 2;
    desc.MiscFlags = 0;
    ID3D11Texture2D *twoImage = nullptr;
    require(device->CreateTexture2D(&desc, arrayData, &twoImage));
    arrays[1] = twoImage;
    for (UINT i = 0; i < 2; i++) {
        require(device->CreateShaderResourceView(arrays[i], nullptr,
                                                 &arrayViews[i]));
    }
    sampling.Filter = D3D11_FILTER_COMPARISON_MIN_MAG_MIP_POINT;
    sampling.ComparisonFunc = D3D11_COMPARISON_LESS_EQUAL;
    ID3D11SamplerState *comparison = nullptr;
    require(device->CreateSamplerState(&sampling, &comparison));
    const float compareExpected[] = {1, 0, 1, 0};
    sm41_texture_pixels(
        device, context, target, staging,
        "Texture1DArray<float> a:register(t0);Texture2DArray<float> b:register(t1);"
        "SamplerComparisonState s:register(s0);float4 ps():SV_Target{"
        "return float4(a.SampleCmp(s,float2(.5,1),.5),"
        "a.SampleCmpLevelZero(s,float2(.5,0),.5),"
        "b.SampleCmp(s,float3(.5,.5,1),.5),"
        "b.SampleCmpLevelZero(s,float3(.5,.5,0),.5));}",
        arrayViews, 2, comparison, compareExpected);
    for (UINT i = 0; i < 2; i++) {
        arrayViews[i]->Release();
        arrays[i]->Release();
    }
    comparison->Release();
    sampler->Release();
    context->ClearState();
    output->Release();
    staging->Release();
    target->Release();
    vertex->Release();
    record("sm41-array-comparison", 0, 1, 2, S_OK);
}

static void sm41_sample_queries(ID3D11Device *device,
                                ID3D11DeviceContext *context)
{
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_4_1");
    context->VSSetShader(vertex, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->RSSetViewports(1, &viewport);
    D3D11_TEXTURE2D_DESC desc = {};
    desc.Width = desc.Height = 4;
    desc.MipLevels = desc.ArraySize = 1;
    desc.SampleDesc.Count = 4;
    desc.Format = DXGI_FORMAT_R32_FLOAT;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    ID3D11Texture2D *image = nullptr, *target = nullptr, *staging = nullptr;
    ID3D11RenderTargetView *multisample = nullptr, *output = nullptr;
    ID3D11ShaderResourceView *view = nullptr;
    require(device->CreateTexture2D(&desc, nullptr, &image));
    require(device->CreateRenderTargetView(image, nullptr, &multisample));
    require(device->CreateShaderResourceView(image, nullptr, &view));
    context->OMSetRenderTargets(1, &multisample, nullptr);
    const float clear[4] = {};
    context->ClearRenderTargetView(multisample, clear);
    const char write[] =
        "struct O{float value:SV_Target;uint mask:SV_Coverage;};"
        "O ps(uint id:SV_SampleIndex){O o;o.value=float(id+1)/4;o.mask=11;return o;}";
    ID3D11PixelShader *pixel =
        pixel_shader(device, write, sizeof(write) - 1, "ps", "ps_4_1");
    context->PSSetShader(pixel, nullptr, 0);
    context->Draw(3, 0);
    desc.SampleDesc.Count = 1;
    desc.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET;
    require(device->CreateTexture2D(&desc, nullptr, &target));
    require(device->CreateRenderTargetView(target, nullptr, &output));
    context->OMSetRenderTargets(1, &output, nullptr);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateTexture2D(&desc, nullptr, &staging));
    const float expected[][4] = {{4, .25f, .5f, 0},
                                 {.375f, .125f, .875f, .375f},
                                 {.125f, .625f, .625f, .875f}};
    const char *queries[] = {
        "Texture2DMS<float> t:register(t0);float4 ps(float4 p:SV_Position):SV_Target{"
        "uint w,h,n;t.GetDimensions(w,h,n);int2 xy=int2(p.xy);"
        "return float4(n,t.Load(xy,0),t.Load(xy,1),t.Load(xy,2));}",
        "Texture2DMS<float> t:register(t0);float4 ps():SV_Target{"
        "return float4(t.GetSamplePosition(0)+.5,t.GetSamplePosition(1)+.5);}",
        "Texture2DMS<float> t:register(t0);float4 ps():SV_Target{"
        "return float4(t.GetSamplePosition(2)+.5,t.GetSamplePosition(3)+.5);}"};
    for (UINT i = 0; i < 3; i++) {
        sm41_texture_pixels(device, context, target, staging, queries[i], &view,
                            1, nullptr, expected[i]);
        record("sm41-sample-query", i, 4, 11, S_OK);
    }
    context->ClearState();
    staging->Release();
    target->Release();
    image->Release();
    output->Release();
    multisample->Release();
    view->Release();
    pixel->Release();
    vertex->Release();
}

static void sm41_conversion(ID3D11Device *device, ID3D11DeviceContext *context)
{
    struct Pair {
        DXGI_FORMAT integer, encoded;
        UINT words, block;
    };
    const Pair pairs[] = {
        {DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R9G9B9E5_SHAREDEXP, 1, 1},
        {DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_BC1_UNORM, 2, 4},
        {DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_BC2_UNORM, 4, 4},
        {DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_BC3_UNORM, 4, 4},
        {DXGI_FORMAT_R32G32_UINT, DXGI_FORMAT_BC4_SNORM, 2, 4},
        {DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_BC5_UNORM, 4, 4}};
    for (UINT i = 0; i < 6; i++) {
        const auto &pair = pairs[i];
        UINT values[16];
        for (UINT n = 0; n < 16; n++) {
            values[n] = 0x12345678u + n * 0x10203u;
        }
        D3D11_TEXTURE2D_DESC desc = {};
        desc.Width = desc.Height = 2;
        desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
        desc.Format = pair.integer;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        D3D11_SUBRESOURCE_DATA initial = {values, 2 * pair.words * 4, 0};
        ID3D11Texture2D *source = nullptr, *encoded = nullptr,
                        *result = nullptr;
        require(device->CreateTexture2D(&desc, &initial, &source));
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(device->CreateTexture2D(&desc, nullptr, &result));
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.CPUAccessFlags = 0;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        desc.Format = pair.encoded;
        desc.Width = desc.Height = 2 * pair.block;
        require(device->CreateTexture2D(&desc, nullptr, &encoded));
        context->CopyResource(encoded, source);
        context->CopyResource(result, encoded);
        // Exercise the region DDI as well as whole-resource conversion.
        D3D11_BOX box = {0, 0, 0, 2, 1, 1};
        context->CopySubresourceRegion(encoded, 0, 0, pair.block, 0, source, 0,
                                       &box);
        box = {0, pair.block, 0, 2 * pair.block, 2 * pair.block, 1};
        context->CopySubresourceRegion(result, 0, 0, 1, 0, encoded, 0, &box);
        D3D11_MAPPED_SUBRESOURCE map = {};
        require(context->Map(result, 0, D3D11_MAP_READ, 0, &map));
        for (UINT y = 0; y < 2; y++) {
            auto *row = reinterpret_cast<const UINT *>(
                static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
            for (UINT x = 0; x < 2 * pair.words; x++) {
                if (row[x] != values[x]) {
                    record("sm41-conversion-bits", i, row[x], values[x],
                           E_FAIL);
                    require(E_FAIL);
                }
            }
        }
        context->Unmap(result, 0);
        result->Release();
        encoded->Release();
        source->Release();
        record("sm41-conversion", i, pair.integer, pair.encoded, S_OK);
    }
}

static void sm41_workload(bool warp, bool samplesOnly)
{
    ID3D11Device *device = nullptr;
    ID3D11DeviceContext *context = nullptr;
    D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_10_1, actual;
    require(create_device11(warp, level, &device, &context, &actual));
    record("sm41-device", warp, actual, 0, S_OK);
    require(actual == level ? S_OK : E_FAIL);
    if (!samplesOnly) {
        sm41_textures(device, context);
    }
    sm41_sample_queries(device, context);
    if (!samplesOnly) {
        sm41_conversion(device, context);
        sm41_wide(device, context);
    }
    require(device->GetDeviceRemovedReason());
    context->Release();
    device->Release();
    if (!samplesOnly) {
        d3d10_workload(warp, true);
    }
    record(samplesOnly ? "sm41-samples-complete" : "sm41-api-complete", warp,
           32, 6, S_OK);
}

static void sm5_layered(bool warp)
{
    ID3D11Device *device = nullptr;
    ID3D11DeviceContext *context = nullptr;
    D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0, actual;
    require(create_device11(warp, level, &device, &context, &actual));
    require(actual == level ? S_OK : E_FAIL);
    static const char source[] =
        "struct V{float4 p:SV_Position;uint layer:SV_RenderTargetArrayIndex;};"
        "float4 vs(uint id:SV_VertexID):SV_Position{return float4(id,0,0,1);}"
        "[maxvertexcount(4)]void gs(triangle float4 input[3]:SV_Position,inout TriangleStream<V> output){"
        "[unroll]for(uint i=0;i<4;i++){V v;v.p=float4(i<2?-1:1,(i&1)?-1:1,.5,1);"
        "v.layer=i==0?1:i==1?9:0;output.Append(v);}}"
        "float4 ps(V v):SV_Target{return float4(v.layer,.25,.5,1);}";
    ID3DBlob *vs = compile_shader(source, sizeof(source) - 1, "vs", "vs_5_0"),
             *gs = compile_shader(source, sizeof(source) - 1, "gs", "gs_5_0"),
             *ps = compile_shader(source, sizeof(source) - 1, "ps", "ps_5_0");
    ID3D11VertexShader *vertex = nullptr;
    ID3D11GeometryShader *geometry = nullptr;
    ID3D11PixelShader *pixel = nullptr;
    require(device->CreateVertexShader(vs->GetBufferPointer(),
                                       vs->GetBufferSize(), nullptr, &vertex));
    require(device->CreateGeometryShader(
        gs->GetBufferPointer(), gs->GetBufferSize(), nullptr, &geometry));
    require(device->CreatePixelShader(ps->GetBufferPointer(),
                                      ps->GetBufferSize(), nullptr, &pixel));
    D3D11_TEXTURE2D_DESC desc = {8,
                                 8,
                                 2,
                                 4,
                                 DXGI_FORMAT_R32G32B32A32_FLOAT,
                                 {1, 0},
                                 D3D11_USAGE_DEFAULT,
                                 D3D11_BIND_RENDER_TARGET,
                                 0,
                                 0};
    ID3D11Texture2D *color = nullptr, *depth = nullptr, *readColor = nullptr,
                    *readDepth = nullptr;
    require(device->CreateTexture2D(&desc, nullptr, &color));
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateTexture2D(&desc, nullptr, &readColor));
    desc.Format = DXGI_FORMAT_R32_TYPELESS;
    require(device->CreateTexture2D(&desc, nullptr, &readDepth));
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.BindFlags = D3D11_BIND_DEPTH_STENCIL;
    desc.CPUAccessFlags = 0;
    require(device->CreateTexture2D(&desc, nullptr, &depth));
    D3D11_RENDER_TARGET_VIEW_DESC rtv = {};
    rtv.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    rtv.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2DARRAY;
    rtv.Texture2DArray = {1, 0, 4};
    D3D11_DEPTH_STENCIL_VIEW_DESC dsv = {};
    dsv.Format = DXGI_FORMAT_D32_FLOAT;
    dsv.ViewDimension = D3D11_DSV_DIMENSION_TEXTURE2DARRAY;
    dsv.Texture2DArray = {1, 0, 4};
    ID3D11RenderTargetView *allColor = nullptr, *target = nullptr;
    ID3D11DepthStencilView *allDepth = nullptr, *z = nullptr;
    require(device->CreateRenderTargetView(color, &rtv, &allColor));
    require(device->CreateDepthStencilView(depth, &dsv, &allDepth));
    const float clear[4] = {};
    context->ClearRenderTargetView(allColor, clear);
    context->ClearDepthStencilView(allDepth, D3D11_CLEAR_DEPTH, 1, 0);
    rtv.Texture2DArray = {1, 1, 2};
    dsv.Texture2DArray = {1, 1, 2};
    require(device->CreateRenderTargetView(color, &rtv, &target));
    require(device->CreateDepthStencilView(depth, &dsv, &z));
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = TRUE;
    ID3D11RasterizerState *state = nullptr;
    require(device->CreateRasterizerState(&raster, &state));
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->RSSetState(state);
    context->RSSetViewports(1, &viewport);
    context->OMSetRenderTargets(1, &target, z);
    context->VSSetShader(vertex, nullptr, 0);
    context->GSSetShader(geometry, nullptr, 0);
    context->PSSetShader(pixel, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->Draw(3, 0);
    context->CopyResource(readColor, color);
    context->CopyResource(readDepth, depth);
    UINT total = 0;
    for (UINT layer = 0; layer < 4; layer++) {
        D3D11_MAPPED_SUBRESOURCE c = {}, d = {};
        UINT sub = D3D11CalcSubresource(1, layer, 2), written = 0;
        require(context->Map(readColor, sub, D3D11_MAP_READ, 0, &c));
        require(context->Map(readDepth, sub, D3D11_MAP_READ, 0, &d));
        for (UINT y = 0; y < 4; y++) {
            const float *row = reinterpret_cast<const float *>(
                static_cast<const BYTE *>(c.pData) + y * c.RowPitch);
            const float *depthRow = reinterpret_cast<const float *>(
                static_cast<const BYTE *>(d.pData) + y * d.RowPitch);
            for (UINT x = 0; x < 4; x++) {
                bool colored = row[x * 4 + 3] == 1;
                require(depthRow[x] == (colored ? .5f : 1.f) ? S_OK : E_FAIL);
                if (colored) {
                    require((layer == 1 || layer == 2) &&
                                    row[x * 4] == (layer == 1 ? 9.f : 1.f) &&
                                    row[x * 4 + 1] == .25f &&
                                    row[x * 4 + 2] == .5f
                                ? S_OK
                                : E_FAIL);
                    written++;
                } else {
                    require(row[x * 4] == 0 && row[x * 4 + 1] == 0 &&
                                    row[x * 4 + 2] == 0 && row[x * 4 + 3] == 0
                                ? S_OK
                                : E_FAIL);
                }
            }
        }
        require(((layer == 1 || layer == 2) ? written > 0 : written == 0)
                    ? S_OK
                    : E_FAIL);
        total += written;
        context->Unmap(readColor, sub);
        context->Unmap(readDepth, sub);
    }
    require(total == 16 ? S_OK : E_FAIL);
    require(device->GetDeviceRemovedReason());
    context->ClearState();
    state->Release();
    allColor->Release();
    target->Release();
    allDepth->Release();
    z->Release();
    color->Release();
    depth->Release();
    readColor->Release();
    readDepth->Release();
    vertex->Release();
    geometry->Release();
    pixel->Release();
    vs->Release();
    gs->Release();
    ps->Release();
    context->Release();
    device->Release();
    record("sm5-layered", warp, total, 4, S_OK);
}

static void sm5_disassemble(ID3DBlob *code)
{
    if (!code) {
        return;
    }
    ID3DBlob *assembly = nullptr;
    auto disassemble =
        reinterpret_cast<decltype(&D3DDisassemble)>(GetProcAddress(
            GetModuleHandleW(L"d3dcompiler_47.dll"), "D3DDisassemble"));
    if (disassemble &&
        SUCCEEDED(disassemble(code->GetBufferPointer(), code->GetBufferSize(),
                              0x20, nullptr, &assembly))) {
        DWORD written;
        WriteFile(GetStdHandle(STD_ERROR_HANDLE), assembly->GetBufferPointer(),
                  static_cast<DWORD>(assembly->GetBufferSize()), &written,
                  nullptr);
        assembly->Release();
    }
}

static void sm5_workload(bool warp)
{
    ID3D11Device *device = nullptr;
    ID3D11DeviceContext *context = nullptr;
    D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0, actual;
    require(create_device11(warp, level, &device, &context, &actual));
    require(actual == level ? S_OK : E_FAIL);
    record("sm5-device", warp, actual, 0, S_OK);
    const DXGI_FORMAT integerFormats[] = {
        DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT,
        DXGI_FORMAT_R32G32B32A32_UINT, DXGI_FORMAT_R32G32B32A32_SINT};
    for (DXGI_FORMAT format : integerFormats) {
        UINT support = 0;
        require(device->CheckFormatSupport(format, &support));
        require(support & (D3D11_FORMAT_SUPPORT_SHADER_SAMPLE |
                           D3D11_FORMAT_SUPPORT_SHADER_GATHER |
                           D3D11_FORMAT_SUPPORT_SHADER_GATHER_COMPARISON)
                    ? E_FAIL
                    : S_OK);
        record("sm5-integer-format", warp, format, support, S_OK);
    }
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_5_0");
    D3D11_BUFFER_DESC buffer = {};
    buffer.ByteWidth = 32;
    buffer.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *constants = nullptr;
    require(device->CreateBuffer(&buffer, nullptr, &constants));
    auto target = readback_target(device, 4, 4, DXGI_FORMAT_R32G32B32A32_UINT);
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetConstantBuffers(0, 1, &constants);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->RSSetViewports(1, &viewport);
    context->OMSetRenderTargets(1, &target.view, nullptr);
    auto read_pixels = [&](const UINT *expected, const char *label, UINT index,
                           ID3DBlob *diagnostic = nullptr,
                           float tolerance = 0) {
        context->CopyResource(target.staging, target.texture);
        D3D11_MAPPED_SUBRESOURCE map = {};
        HRESULT result =
            context->Map(target.staging, 0, D3D11_MAP_READ, 0, &map);
        if (FAILED(result)) {
            sm5_disassemble(diagnostic);
        }
        require(result);
        for (UINT y = 0; y < 4; y++) {
            const UINT *row = reinterpret_cast<const UINT *>(
                static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
            for (UINT x = 0; x < 16; x++) {
                bool correct = row[x] == expected[x % 4];
                if (!correct && tolerance > 0) {
                    float actual, reference;
                    memcpy(&actual, row + x, sizeof(actual));
                    memcpy(&reference, expected + x % 4, sizeof(reference));
                    float error = actual - reference;
                    if (error < 0) {
                        error = -error;
                    }
                    correct = error <= tolerance;
                }
                if (!correct) {
                    record(label, index, row[x], expected[x % 4], E_FAIL);
                    sm5_disassemble(diagnostic);
                    require(E_FAIL);
                }
            }
        }
        context->Unmap(target.staging, 0);
    };
    struct Case {
        const char *body;
        UINT input[4], expected[4];
    };
    const Case cases[] = {
        {"return uint4(countbits(b.x),reversebits(b.y),firstbithigh(b.z),"
         "firstbitlow(b.w));",
         {0xf0f0f0, 0x01234567, 0x10000000, 0x80000000},
         {12, 0xe6a2c480, 28, 31}},
        {"return f32tof16(f);", {}, {0x3c00, 0x7bff, 0x8000, 1}},
        {"return asuint(f16tof32(b));",
         {0xffff3c00, 0x7c00, 0x8000, 1},
         {0x3f800000, 0x7f800000, 0x80000000, 0x33800000}},
        {"return asuint(saturate(f16tof32(b)));",
         {0xffff3c00, 0xbc00, 0x8000, 1},
         {0x3f800000, 0, 0, 0x33800000}},
        {"return asuint(-f16tof32(b));",
         {0xffff3c00, 0xbc00, 0x8000, 1},
         {0xbf800000, 0x3f800000, 0, 0xb3800000}},
        {"return uint4(firstbithigh(asint(b.x)),firstbithigh(b.y),"
         "firstbitlow(b.z),countbits(b.w));",
         {0xfffffffe, 0, 0, 0xffffffff},
         {0, 0xffffffff, 0xffffffff, 32}},
    };
    for (UINT index = 0; index < sizeof(cases) / sizeof(cases[0]); index++) {
        char source[512];
        lstrcpyA(source,
                 "cbuffer Values{uint4 b;float4 f;}uint4 ps():SV_Target{");
        lstrcatA(source, cases[index].body);
        lstrcatA(source, "}");
        ID3D11PixelShader *pixel =
            pixel_shader(device, source, lstrlenA(source), "ps", "ps_5_0");
        struct Values {
            UINT bits[4];
            float values[4];
        } values = {};
        memcpy(values.bits, cases[index].input, sizeof(values.bits));
        const float floats[] = {1, 65504, -0.f, 0.000000059604644775390625f};
        memcpy(values.values, floats, sizeof(floats));
        context->UpdateSubresource(constants, 0, nullptr, &values, 0, 0);
        context->PSSetShader(pixel, nullptr, 0);
        context->Draw(3, 0);
        read_pixels(cases[index].expected, "sm5-bits", index);
        context->PSSetShader(nullptr, nullptr, 0);
        pixel->Release();
        record("sm5-arithmetic", index, 16, 4, S_OK);
    }
    ID3D11Texture2D *images[2] = {};
    ID3D11ShaderResourceView *views[2] = {};
    ID3D11SamplerState *samplers[2] = {};
    float colors[16][4] = {}, depths[16] = {};
    for (UINT y = 0; y < 4; y++) {
        for (UINT x = 0; x < 4; x++) {
            UINT at = y * 4 + x;
            colors[at][0] = x / 4.f;
            colors[at][1] = y / 4.f;
            colors[at][2] = (x + y) / 8.f;
            colors[at][3] = 1;
            depths[at] = at / 16.f;
        }
    }
    for (UINT i = 0; i < 2; i++) {
        D3D11_TEXTURE2D_DESC desc = {};
        desc.Width = desc.Height = 4;
        desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
        desc.Usage = D3D11_USAGE_IMMUTABLE;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        desc.Format =
            i ? DXGI_FORMAT_R32_FLOAT : DXGI_FORMAT_R32G32B32A32_FLOAT;
        D3D11_SUBRESOURCE_DATA data = {i ? static_cast<const void *>(depths)
                                         : static_cast<const void *>(colors),
                                       i ? 16u : 64u, 0};
        require(device->CreateTexture2D(&desc, &data, &images[i]));
        require(
            device->CreateShaderResourceView(images[i], nullptr, &views[i]));
        D3D11_SAMPLER_DESC sampler = {};
        sampler.Filter = i ? D3D11_FILTER_COMPARISON_MIN_MAG_MIP_POINT
                           : D3D11_FILTER_MIN_MAG_MIP_POINT;
        sampler.AddressU = sampler.AddressV = sampler.AddressW =
            D3D11_TEXTURE_ADDRESS_CLAMP;
        sampler.ComparisonFunc = D3D11_COMPARISON_LESS_EQUAL;
        sampler.MaxLOD = D3D11_FLOAT32_MAX;
        require(device->CreateSamplerState(&sampler, &samplers[i]));
    }
    D3D11_SAMPLER_DESC borderDesc = {};
    borderDesc.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    borderDesc.AddressU = borderDesc.AddressV = borderDesc.AddressW =
        D3D11_TEXTURE_ADDRESS_BORDER;
    borderDesc.MaxAnisotropy = 1;
    borderDesc.ComparisonFunc = D3D11_COMPARISON_NEVER;
    borderDesc.MaxLOD = D3D11_FLOAT32_MAX;
    const float fullBorder[] = {-0.25f, 0.125f, 1.5f, 2.0f};
    memcpy(borderDesc.BorderColor, fullBorder, sizeof(fullBorder));
    ID3D11SamplerState *borderSampler = nullptr;
    require(device->CreateSamplerState(&borderDesc, &borderSampler));
    UINT offsets[8] = {65, static_cast<UINT>(-65)};
    context->UpdateSubresource(constants, 0, nullptr, offsets, 0, 0);
    const Case gathers[] = {
        {"return asuint(t.GatherGreen(s,float2(.5,.5)));",
         {},
         {0x3f000000, 0x3f000000, 0x3e800000, 0x3e800000}},
        {"return asuint(t.GatherBlue(s,float2(.5,.5),int2(b.xy)));",
         {},
         {0x3ec00000, 0x3f000000, 0x3ec00000, 0x3e800000}},
        {"return asuint(t.GatherCmp(s,float2(.5,.5),.5));",
         {},
         {0x3f800000, 0x3f800000, 0, 0}},
        {"return asuint(t.GatherCmp(s,float2(.5,.5),.1875,int2(b.xy)));",
         {},
         {0x3f800000, 0x3f800000, 0x3f800000, 0}},
        {"return asuint(t.SampleLevel(s,float2(-4,-4),0));",
         {},
         {0xbe800000, 0x3e000000, 0x3fc00000, 0x40000000}},
        {"return asuint(t.GatherBlue(s,float2(-4,-4)));",
         {},
         {0x3fc00000, 0x3fc00000, 0x3fc00000, 0x3fc00000}},
    };
    for (UINT index = 0; index < ARRAYSIZE(gathers); index++) {
        bool comparison = index >= 2 && index < 4;
        char source[512];
        lstrcpyA(source, "cbuffer Values{uint4 b;}");
        lstrcatA(source, comparison
                             ? "Texture2D<float> t;SamplerComparisonState s;"
                             : "Texture2D<float4> t;SamplerState s;");
        lstrcatA(source, "uint4 ps():SV_Target{");
        lstrcatA(source, gathers[index].body);
        lstrcatA(source, "}");
        ID3DBlob *code =
            compile_shader(source, lstrlenA(source), "ps", "ps_5_0");
        ID3D11PixelShader *pixel = nullptr;
        HRESULT result = device->CreatePixelShader(
            code->GetBufferPointer(), code->GetBufferSize(), nullptr, &pixel);
        if (FAILED(result)) {
            sm5_disassemble(code);
        }
        require(result);
        code->Release();
        context->PSSetShaderResources(0, 1, &views[comparison]);
        ID3D11SamplerState *sampling =
            index >= 4 ? borderSampler : samplers[comparison];
        context->PSSetSamplers(0, 1, &sampling);
        context->PSSetShader(pixel, nullptr, 0);
        context->Draw(3, 0);
        read_pixels(gathers[index].expected, "sm5-gather-bits", index);
        context->PSSetShader(nullptr, nullptr, 0);
        pixel->Release();
        record("sm5-gather", index, warp, 16, S_OK);
    }
    struct BorderFormat {
        DXGI_FORMAT format;
        float expected[4], tolerance;
    };
    // Fixed point filters may quantize the border to their format precision.
    const BorderFormat borderFormats[] = {
        {DXGI_FORMAT_R32G32B32A32_FLOAT, {-2, 0.125f, 2, 70000}, 0},
        {DXGI_FORMAT_R16G16B16A16_FLOAT, {-2, 0.125f, 2, 70000}, 0},
        {DXGI_FORMAT_R8G8B8A8_UNORM, {0, 0.125f, 1, 1}, 1.0f / 255},
        {DXGI_FORMAT_R8G8B8A8_SNORM, {-1, 0.125f, 1, 1}, 1.0f / 127},
        {DXGI_FORMAT_R32_FLOAT, {-2, 0, 0, 1}, 0},
    };
    const float formatBorder[] = {-2, 0.125f, 2, 70000};
    memcpy(borderDesc.BorderColor, formatBorder, sizeof(formatBorder));
    borderSampler->Release();
    require(device->CreateSamplerState(&borderDesc, &borderSampler));
    static const char borderSource[] =
        "Texture2D<float4> t;SamplerState s;uint4 ps():SV_Target{"
        "return asuint(t.SampleLevel(s,float2(-4,-4),0));}";
    ID3DBlob *code =
        compile_shader(borderSource, lstrlenA(borderSource), "ps", "ps_5_0");
    ID3D11PixelShader *borderPixel = nullptr;
    require(device->CreatePixelShader(code->GetBufferPointer(),
                                      code->GetBufferSize(), nullptr,
                                      &borderPixel));
    context->PSSetShader(borderPixel, nullptr, 0);
    context->PSSetSamplers(0, 1, &borderSampler);
    for (UINT index = 0; index < ARRAYSIZE(borderFormats); index++) {
        D3D11_TEXTURE2D_DESC formatDesc = {};
        formatDesc.Width = formatDesc.Height = formatDesc.MipLevels =
            formatDesc.ArraySize = formatDesc.SampleDesc.Count = 1;
        formatDesc.Format = borderFormats[index].format;
        formatDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        formatDesc.Usage = D3D11_USAGE_IMMUTABLE;
        const UINT zero[4] = {};
        D3D11_SUBRESOURCE_DATA data = {zero, 16, 16};
        ID3D11Texture2D *image = nullptr;
        ID3D11ShaderResourceView *view = nullptr;
        require(device->CreateTexture2D(&formatDesc, &data, &image));
        require(device->CreateShaderResourceView(image, nullptr, &view));
        context->PSSetShaderResources(0, 1, &view);
        const float clear[4] = {};
        context->ClearRenderTargetView(target.view, clear);
        context->Draw(3, 0);
        UINT expected[4];
        memcpy(expected, borderFormats[index].expected, sizeof(expected));
        read_pixels(expected, "sm5-border-format-bits", index, code,
                    borderFormats[index].tolerance);
        record("sm5-border-format", index, warp, borderFormats[index].format,
               S_OK);
        ID3D11ShaderResourceView *unbound = nullptr;
        context->PSSetShaderResources(0, 1, &unbound);
        view->Release();
        image->Release();
    }
    context->PSSetShader(nullptr, nullptr, 0);
    borderPixel->Release();
    code->Release();
    borderSampler->Release();
    const char *pixelSources[] = {
        "uint4 ps(uint c:SV_Coverage):SV_Target{return uint4(c,c,c,c);}",
        "struct O{uint4 c:SV_Target;float d:SV_DepthGreaterEqual;};"
        "O ps(){O o;o.c=uint4(11,12,13,14);o.d=.75;return o;}",
        "struct O{uint4 c:SV_Target;float d:SV_DepthLessEqual;};"
        "O ps(){O o;o.c=uint4(21,22,23,24);o.d=.25;return o;}",
    };
    const UINT pixelExpected[][4] = {
        {1, 1, 1, 1}, {11, 12, 13, 14}, {21, 22, 23, 24}};
    D3D11_TEXTURE2D_DESC depthDesc = {};
    depthDesc.Width = depthDesc.Height = 4;
    depthDesc.ArraySize = depthDesc.MipLevels = depthDesc.SampleDesc.Count = 1;
    depthDesc.Format = DXGI_FORMAT_R32_TYPELESS;
    depthDesc.BindFlags = D3D11_BIND_DEPTH_STENCIL | D3D11_BIND_SHADER_RESOURCE;
    ID3D11Texture2D *depthTarget = nullptr, *depthRead = nullptr;
    ID3D11DepthStencilView *depthView = nullptr;
    require(device->CreateTexture2D(&depthDesc, nullptr, &depthTarget));
    D3D11_DEPTH_STENCIL_VIEW_DESC depthViewDesc = {};
    depthViewDesc.Format = DXGI_FORMAT_D32_FLOAT;
    depthViewDesc.ViewDimension = D3D11_DSV_DIMENSION_TEXTURE2D;
    require(device->CreateDepthStencilView(depthTarget, &depthViewDesc,
                                           &depthView));
    depthDesc.Format = DXGI_FORMAT_R32_TYPELESS;
    depthDesc.BindFlags = 0;
    depthDesc.Usage = D3D11_USAGE_STAGING;
    depthDesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateTexture2D(&depthDesc, nullptr, &depthRead));
    D3D11_DEPTH_STENCIL_DESC depthStateDesc = {};
    depthStateDesc.DepthEnable = TRUE;
    depthStateDesc.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ALL;
    depthStateDesc.DepthFunc = D3D11_COMPARISON_ALWAYS;
    ID3D11DepthStencilState *depthState = nullptr;
    require(device->CreateDepthStencilState(&depthStateDesc, &depthState));
    for (UINT index = 0; index < ARRAYSIZE(pixelSources); index++) {
        context->OMSetRenderTargets(1, &target.view,
                                    index ? depthView : nullptr);
        context->OMSetDepthStencilState(depthState, 0);
        context->ClearDepthStencilView(depthView, D3D11_CLEAR_DEPTH, 1, 0);
        ID3D11PixelShader *pixel =
            pixel_shader(device, pixelSources[index],
                         lstrlenA(pixelSources[index]), "ps", "ps_5_0");
        context->PSSetShader(pixel, nullptr, 0);
        context->Draw(3, 0);
        read_pixels(pixelExpected[index], "sm5-pixel-bits", index);
        if (index) {
            context->CopyResource(depthRead, depthTarget);
            D3D11_MAPPED_SUBRESOURCE map = {};
            require(context->Map(depthRead, 0, D3D11_MAP_READ, 0, &map));
            float expected = index == 1 ? .75f : .25f;
            for (UINT y = 0; y < 4; y++) {
                const float *row = reinterpret_cast<const float *>(
                    static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
                for (UINT x = 0; x < 4; x++) {
                    require(row[x] == expected ? S_OK : E_FAIL);
                }
            }
            context->Unmap(depthRead, 0);
        }
        context->PSSetShader(nullptr, nullptr, 0);
        pixel->Release();
        record("sm5-pixel", index, warp, 16, S_OK);
    }
    depthViewDesc.Flags = D3D11_DSV_READ_ONLY_DEPTH;
    ID3D11DepthStencilView *readOnlyDepth = nullptr;
    require(device->CreateDepthStencilView(depthTarget, &depthViewDesc,
                                           &readOnlyDepth));
    D3D11_SHADER_RESOURCE_VIEW_DESC depthResourceDesc = {};
    depthResourceDesc.Format = DXGI_FORMAT_R32_FLOAT;
    depthResourceDesc.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
    depthResourceDesc.Texture2D.MipLevels = 1;
    ID3D11ShaderResourceView *depthResource = nullptr;
    require(device->CreateShaderResourceView(depthTarget, &depthResourceDesc,
                                             &depthResource));
    const char readOnlySource[] =
        "Texture2D<float> t:register(t122);struct O{uint4 c:SV_Target;float d:SV_Depth;};"
        "O ps(){O o;o.c=uint4(asuint(t.Load(int3(0,0,0))),0,0,1);o.d=.25;return o;}";
    code = compile_shader(readOnlySource, sizeof(readOnlySource) - 1, "ps",
                          "ps_5_0");
    ID3D11PixelShader *readOnlyPixel = nullptr;
    require(device->CreatePixelShader(code->GetBufferPointer(),
                                      code->GetBufferSize(), nullptr,
                                      &readOnlyPixel));
    context->ClearDepthStencilView(depthView, D3D11_CLEAR_DEPTH, .75f, 0);
    context->OMSetRenderTargets(1, &target.view, readOnlyDepth);
    context->PSSetShaderResources(122, 1, &depthResource);
    ID3D11ShaderResourceView *retained = nullptr;
    context->PSGetShaderResources(122, 1, &retained);
    require(retained == depthResource ? S_OK : E_FAIL);
    retained->Release();
    context->PSSetShader(readOnlyPixel, nullptr, 0);
    context->Draw(3, 0);
    const UINT readOnlyExpected[] = {0x3f400000, 0, 0, 1};
    read_pixels(readOnlyExpected, "sm5-readonly-depth", warp, code);
    context->CopyResource(depthRead, depthTarget);
    depth_bytes(context, depthRead, 0, 4, DXGI_FORMAT_D32_FLOAT, 0x3f400000, 0);
    context->OMSetRenderTargets(1, &target.view, depthView);
    context->PSSetShaderResources(122, 1, &depthResource);
    retained = nullptr;
    context->PSGetShaderResources(122, 1, &retained);
    require(!retained ? S_OK : E_FAIL);
    context->OMSetRenderTargets(1, &target.view, nullptr);
    context->OMSetDepthStencilState(nullptr, 0);
    context->PSSetShader(nullptr, nullptr, 0);
    readOnlyPixel->Release();
    code->Release();
    depthResource->Release();
    readOnlyDepth->Release();
    record("sm5-readonly-depth", warp, 16, 0, S_OK);
    const char *memoryDeclarations[] = {
        "ByteAddressBuffer b:register(t127);"
        "uint4 value(){uint n;b.GetDimensions(n);return n==32?b.Load4(0):0;}",
        "StructuredBuffer<uint4> b:register(t127);"
        "uint4 value(){uint n,s;b.GetDimensions(n,s);return n==3&&s==16?b[0]:0;}",
    };
    static const char varying[] =
        "struct O{float4 p:SV_Position;nointerpolation uint4 c:COLOR;};";
    static const char passPixel[] =
        "struct O{float4 p:SV_Position;nointerpolation uint4 c:COLOR;};"
        "uint4 ps(O i):SV_Target{return i.c;}";
    const UINT memoryExpected[] = {104, 105, 106, 107};
    for (UINT kind = 0; kind < 2; kind++) {
        UINT data[24];
        for (UINT i = 0; i < ARRAYSIZE(data); i++) {
            data[i] = 100 + i;
        }
        D3D11_BUFFER_DESC memoryDesc = {};
        memoryDesc.ByteWidth = sizeof(data);
        memoryDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        memoryDesc.MiscFlags = kind
                                   ? D3D11_RESOURCE_MISC_BUFFER_STRUCTURED
                                   : D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
        memoryDesc.StructureByteStride = kind ? 16 : 0;
        D3D11_SUBRESOURCE_DATA initial = {data, 0, 0};
        ID3D11Buffer *memory = nullptr;
        require(device->CreateBuffer(&memoryDesc, &initial, &memory));
        D3D11_SHADER_RESOURCE_VIEW_DESC viewDesc = {};
        viewDesc.Format = kind ? DXGI_FORMAT_UNKNOWN : DXGI_FORMAT_R32_TYPELESS;
        viewDesc.ViewDimension =
            kind ? D3D11_SRV_DIMENSION_BUFFER : D3D11_SRV_DIMENSION_BUFFEREX;
        viewDesc.BufferEx.FirstElement = kind ? 1 : 4;
        viewDesc.BufferEx.NumElements = kind ? 3 : 8;
        viewDesc.BufferEx.Flags = kind ? 0 : D3D11_BUFFEREX_SRV_FLAG_RAW;
        ID3D11ShaderResourceView *memoryView = nullptr;
        require(
            device->CreateShaderResourceView(memory, &viewDesc, &memoryView));
        for (UINT stage = 0; stage < 3; stage++) {
            const float zero[4] = {};
            context->ClearRenderTargetView(target.view, zero);
            char source[1024];
            lstrcpyA(source, memoryDeclarations[kind]);
            lstrcatA(source, varying);
            lstrcatA(
                source,
                stage == 0
                    ? "O vs(uint id:SV_VertexID){O o;"
                      "float2 p[3]={float2(-1,-1),float2(-1,3),float2(3,-1)};"
                      "o.p=float4(p[id],.25,1);o.c=value();return o;}"
                : stage == 1
                    ? "uint4 ps():SV_Target{return value();}"
                    : "[maxvertexcount(3)]void gs(triangle float4 p[3]:SV_Position,"
                      "inout TriangleStream<O> output){O o;o.c=value();"
                      "[unroll]for(uint i=0;i<3;i++){o.p=p[i];output.Append(o);}}");
            ID3D11VertexShader *vs = nullptr;
            ID3D11GeometryShader *gs = nullptr;
            ID3D11PixelShader *ps = nullptr;
            code = compile_shader(source, lstrlenA(source),
                                  stage == 0   ? "vs"
                                  : stage == 1 ? "ps"
                                               : "gs",
                                  stage == 0   ? "vs_5_0"
                                  : stage == 1 ? "ps_5_0"
                                               : "gs_5_0");
            if (stage == 0) {
                require(device->CreateVertexShader(code->GetBufferPointer(),
                                                   code->GetBufferSize(),
                                                   nullptr, &vs));
            } else if (stage == 1) {
                require(device->CreatePixelShader(code->GetBufferPointer(),
                                                  code->GetBufferSize(),
                                                  nullptr, &ps));
            } else {
                require(device->CreateGeometryShader(code->GetBufferPointer(),
                                                     code->GetBufferSize(),
                                                     nullptr, &gs));
            }
            ID3DBlob *storageCode = code;
            if (stage != 1) {
                ps = pixel_shader(device, passPixel, sizeof(passPixel) - 1,
                                  "ps", "ps_5_0");
            }
            context->VSSetShader(vs ? vs : vertex, nullptr, 0);
            context->PSSetShader(ps, nullptr, 0);
            context->GSSetShader(gs, nullptr, 0);
            if (stage == 0) {
                context->VSSetShaderResources(127, 1, &memoryView);
            } else if (stage == 1) {
                context->PSSetShaderResources(127, 1, &memoryView);
            } else {
                context->GSSetShaderResources(127, 1, &memoryView);
            }
            context->Draw(3, 0);
            read_pixels(memoryExpected, "sm5-storage-bits", kind * 3 + stage,
                        storageCode);
            storageCode->Release();
            context->ClearState();
            context->IASetPrimitiveTopology(
                D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context->RSSetViewports(1, &viewport);
            context->OMSetRenderTargets(1, &target.view, nullptr);
            if (vs) {
                vs->Release();
            }
            if (gs) {
                gs->Release();
            }
            ps->Release();
            record("sm5-storage", kind, stage, warp, S_OK);
        }
        memoryView->Release();
        memory->Release();
    }
    context->ClearState();
    depthState->Release();
    depthView->Release();
    depthRead->Release();
    depthTarget->Release();
    for (UINT i = 0; i < 2; i++) {
        samplers[i]->Release();
        views[i]->Release();
        images[i]->Release();
    }
    target.view->Release();
    target.staging->Release();
    target.texture->Release();
    constants->Release();
    vertex->Release();
    context->Release();
    device->Release();
    record("sm5-api-complete", warp, ARRAYSIZE(cases), ARRAYSIZE(gathers),
           S_OK);
}

static void sm5_counters(ID3D11Device *device, ID3D11DeviceContext *context)
{
    ID3D11DeviceContext1 *context1 = nullptr;
    require(context->QueryInterface(__uuidof(ID3D11DeviceContext1),
                                    reinterpret_cast<void **>(&context1)));
    const char *append[] = {
        "RWStructuredBuffer<uint4> output:register(u0);[numthreads(4,1,1)]void cs(){"
        "uint n=output.IncrementCounter();output[n]=uint4(n,100+n,200+n,300+n);}",
        "AppendStructuredBuffer<uint4> output:register(u0);[numthreads(4,1,1)]void cs(uint n:SV_DispatchThreadID){"
        "output.Append(uint4(n,100+n,200+n,300+n));}",
    };
    const char *consume[] = {
        "RWStructuredBuffer<uint4> input:register(u0);RWStructuredBuffer<uint4> output:register(u1);"
        "[numthreads(4,1,1)]void cs(uint n:SV_DispatchThreadID){uint at=input.DecrementCounter();output[n]=input[at];}",
        "ConsumeStructuredBuffer<uint4> input:register(u0);RWStructuredBuffer<uint4> output:register(u1);"
        "[numthreads(4,1,1)]void cs(uint n:SV_DispatchThreadID){output[n]=input.Consume();}",
    };
    for (UINT index = 0; index < 2; index++) {
        UINT initial[72];
        for (UINT &value : initial) {
            value = 0xdeadbeef;
        }
        D3D11_SUBRESOURCE_DATA data = {initial, 0, 0};
        D3D11_BUFFER_DESC desc = {};
        desc.ByteWidth = sizeof(initial);
        desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
        desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
        desc.StructureByteStride = 16;
        ID3D11Buffer *source = nullptr, *target = nullptr, *staging = nullptr,
                     *counts = nullptr, *countStaging = nullptr,
                     *readSource = nullptr;
        require(device->CreateBuffer(&desc, &data, &source));
        desc.ByteWidth = 160;
        require(device->CreateBuffer(&desc, &data, &target));
        desc.BindFlags = desc.MiscFlags = desc.StructureByteStride = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(device->CreateBuffer(&desc, nullptr, &staging));
        desc.ByteWidth = sizeof(initial);
        require(device->CreateBuffer(&desc, nullptr, &readSource));
        desc.ByteWidth = 16;
        require(device->CreateBuffer(&desc, nullptr, &countStaging));
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.CPUAccessFlags = 0;
        require(device->CreateBuffer(&desc, &data, &counts));
        D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
        view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        view.Buffer.FirstElement = 1;
        view.Buffer.NumElements = 16;
        view.Buffer.Flags = index ? D3D11_BUFFER_UAV_FLAG_APPEND
                                  : D3D11_BUFFER_UAV_FLAG_COUNTER;
        ID3D11UnorderedAccessView *views[2] = {};
        require(device->CreateUnorderedAccessView(source, &view, &views[0]));
        view.Buffer.NumElements = 8;
        view.Buffer.Flags = 0;
        require(device->CreateUnorderedAccessView(target, &view, &views[1]));
        ID3DBlob *code = compile_shader(append[index], lstrlenA(append[index]),
                                        "cs", "cs_5_0");
        ID3D11ComputeShader *allocate = nullptr, *release = nullptr;
        require(device->CreateComputeShader(code->GetBufferPointer(),
                                            code->GetBufferSize(), nullptr,
                                            &allocate));
        code->Release();
        code = compile_shader(consume[index], lstrlenA(consume[index]), "cs",
                              "cs_5_0");
        require(device->CreateComputeShader(code->GetBufferPointer(),
                                            code->GetBufferSize(), nullptr,
                                            &release));
        code->Release();
        UINT start = index ? 0 : 3, keep[] = {~0u, ~0u};
        context->CSSetShader(allocate, nullptr, 0);
        context->CSSetUnorderedAccessViews(0, 1, views, &start);
        const UINT clear[4] = {0x12345678, 1, 2, 3};
        context->ClearUnorderedAccessViewUint(views[0], clear);
        context->ClearUnorderedAccessViewUint(views[1], clear);
        const FLOAT numeric[4] = {7.75f, 99, 100, 101};
        const D3D11_RECT rectangle = {61, 0, 64, 1};
        for (UINT pass = 0; pass < 2; pass++) {
            context1->ClearView(views[0], numeric, pass ? nullptr : &rectangle,
                                pass ? 0 : 1);
            context->CopyResource(readSource, source);
            D3D11_MAPPED_SUBRESOURCE mapped = {};
            require(context->Map(readSource, 0, D3D11_MAP_READ, 0, &mapped));
            const auto *actual = static_cast<const UINT *>(mapped.pData);
            for (UINT i = 0; i < 72; i++) {
                UINT expected = i < 4 || i >= 68  ? 0xdeadbeef
                                : pass || i >= 65 ? 7
                                                  : clear[0];
                require(actual[i] == expected ? S_OK : E_FAIL);
            }
            context->Unmap(readSource, 0);
        }
        context->CopyStructureCount(counts, 4, views[0]);
        context->CopyResource(countStaging, counts);
        D3D11_MAPPED_SUBRESOURCE counter = {};
        require(context->Map(countStaging, 0, D3D11_MAP_READ, 0, &counter));
        require(static_cast<const UINT *>(counter.pData)[1] == start ? S_OK
                                                                     : E_FAIL);
        context->Unmap(countStaging, 0);
        context->ClearUnorderedAccessViewUint(views[0], clear);
        context->Dispatch(1, 1, 1);
        context->CopyStructureCount(counts, 4, views[0]);
        context->CSSetUnorderedAccessViews(0, 1, views, keep);
        context->Dispatch(1, 1, 1);
        context->CopyStructureCount(counts, 8, views[0]);
        UINT reset = start + 8;
        context->CSSetUnorderedAccessViews(0, 1, views, &reset);
        context->CSSetShader(release, nullptr, 0);
        context->CSSetUnorderedAccessViews(0, 2, views, keep);
        context->Dispatch(2, 1, 1);
        context->CopyStructureCount(counts, 12, views[0]);
        context->CopyResource(staging, target);
        context->CopyResource(countStaging, counts);
        D3D11_MAPPED_SUBRESOURCE mapped = {};
        require(context->Map(countStaging, 0, D3D11_MAP_READ, 0, &mapped));
        const UINT *actual = static_cast<const UINT *>(mapped.pData);
        require(actual[0] == 0xdeadbeef && actual[1] == start + 4 &&
                        actual[2] == start + 8 && actual[3] == start
                    ? S_OK
                    : E_FAIL);
        context->Unmap(countStaging, 0);
        require(context->Map(staging, 0, D3D11_MAP_READ, 0, &mapped));
        actual = static_cast<const UINT *>(mapped.pData);
        UINT seen[11] = {};
        for (UINT i = 0; i < 40; i++) {
            if (i < 4 || i >= 36) {
                require(actual[i] == 0xdeadbeef ? S_OK : E_FAIL);
            }
        }
        for (UINT i = 0; i < 8; i++) {
            const UINT *record = actual + 4 + i * 4;
            require(record[0] < (index ? 4u : 11u) && (index || record[0] >= 3)
                        ? S_OK
                        : E_FAIL);
            seen[record[0]]++;
            for (UINT lane = 1; lane < 4; lane++) {
                require(record[lane] == record[0] + lane * 100 ? S_OK : E_FAIL);
            }
        }
        for (UINT n = start; n < (index ? 4u : 11u); n++) {
            require(seen[n] == (index ? 2u : 1u) ? S_OK : E_FAIL);
        }
        context->Unmap(staging, 0);
        context->ClearState();
        release->Release();
        allocate->Release();
        for (auto *bound : views) {
            bound->Release();
        }
        countStaging->Release();
        readSource->Release();
        counts->Release();
        staging->Release();
        target->Release();
        source->Release();
        record("sm5-counter", index, start, start + 8, S_OK);
    }
    context1->Release();
}

static void sm5_typed_buffers(ID3D11Device *device,
                              ID3D11DeviceContext *context, bool warp)
{
    ID3D11DeviceContext1 *context1 = nullptr;
    require(context->QueryInterface(__uuidof(ID3D11DeviceContext1),
                                    reinterpret_cast<void **>(&context1)));
    const DXGI_FORMAT formats[] = {DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT,
                                   DXGI_FORMAT_R32_FLOAT};
    const char *types[] = {"uint", "int", "float"};
    for (UINT kind = 0; kind < ARRAYSIZE(formats); kind++) {
        auto checked = [kind](HRESULT result, UINT step) {
            if (FAILED(result)) {
                record("sm5-typed-buffer-api", kind, step, 0, result);
            }
            require(result);
        };
        UINT initial[16], canary[32];
        for (auto &value : initial) {
            value = 0xdeadbeef;
        }
        for (auto &value : canary) {
            value = 0xdeadbeef;
        }
        const UINT inputs[][4] = {
            {0xf0000000, 0x80000000, 1, 0xffffffff},
            {0x80000000, 0xffffffff, 2, 0x7fffffff},
            {0x3e800000, 0x3f000000, 0x3f400000, 0x3f800000}};
        memcpy(initial + 2, inputs[kind], sizeof(inputs[0]));
        D3D11_BUFFER_DESC desc = {};
        desc.ByteWidth = sizeof(initial);
        desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
        D3D11_SUBRESOURCE_DATA data = {initial, 0, 0};
        ID3D11Buffer *source = nullptr, *output = nullptr,
                     *readSource = nullptr, *readOutput = nullptr;
        checked(device->CreateBuffer(&desc, &data, &source), 0);
        desc.ByteWidth = sizeof(canary);
        desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
        data.pSysMem = canary;
        checked(device->CreateBuffer(&desc, &data, &output), 1);
        desc.MiscFlags = desc.BindFlags = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        checked(device->CreateBuffer(&desc, nullptr, &readOutput), 2);
        desc.ByteWidth = sizeof(initial);
        checked(device->CreateBuffer(&desc, nullptr, &readSource), 3);
        ID3D11UnorderedAccessView *views[2] = {};
        D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
        view.Format = formats[kind];
        view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        view.Buffer.FirstElement = 2;
        view.Buffer.NumElements = 4;
        checked(device->CreateUnorderedAccessView(source, &view, &views[0]), 4);
        view.Format = DXGI_FORMAT_R32_TYPELESS;
        view.Buffer.FirstElement = 4;
        view.Buffer.NumElements = 24;
        view.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
        checked(device->CreateUnorderedAccessView(output, &view, &views[1]), 5);
        const UINT clearBits[4] = {0x7fc12345, 1, 2, 3};
        const float clearFloat[4] = {-0.0f, 2, 3, 4};
        for (UINT pass = 0; pass < (kind == 2 ? 2u : 1u); pass++) {
            if (pass) {
                context->ClearUnorderedAccessViewFloat(views[0], clearFloat);
            } else {
                context->ClearUnorderedAccessViewUint(views[0], clearBits);
            }
            context->CopyResource(readSource, source);
            D3D11_MAPPED_SUBRESOURCE clearMap = {};
            checked(context->Map(readSource, 0, D3D11_MAP_READ, 0, &clearMap),
                    9);
            const auto *cleared = static_cast<const UINT *>(clearMap.pData);
            for (UINT i = 0; i < 16; i++) {
                UINT expected = i >= 2 && i < 6
                                    ? (pass ? 0x80000000 : clearBits[0])
                                    : initial[i];
                if (cleared[i] != expected) {
                    record("sm5-clear-buffer-bits", kind, i, cleared[i],
                           E_FAIL);
                    require(E_FAIL);
                }
            }
            context->Unmap(readSource, 0);
        }
        context->UpdateSubresource(source, 0, nullptr, initial, 0, 0);
        context->ClearUnorderedAccessViewUint(views[1], clearBits);
        context->CopyResource(readOutput, output);
        D3D11_MAPPED_SUBRESOURCE rawClearMap = {};
        checked(context->Map(readOutput, 0, D3D11_MAP_READ, 0, &rawClearMap),
                10);
        const auto *rawClear = static_cast<const UINT *>(rawClearMap.pData);
        for (UINT i = 0; i < 32; i++) {
            UINT expected = i >= 4 && i < 28 ? clearBits[0] : canary[i];
            require(rawClear[i] == expected ? S_OK : E_FAIL);
        }
        context->Unmap(readOutput, 0);
        if (kind == 0) {
            const FLOAT numeric[4] = {7.75f, 99, 100, 101};
            const D3D11_RECT rectangle = {21, 0, 24, 1};
            for (UINT pass = 0; pass < 2; pass++) {
                context1->ClearView(views[1], numeric,
                                    pass ? nullptr : &rectangle, pass ? 0 : 1);
                context->CopyResource(readOutput, output);
                D3D11_MAPPED_SUBRESOURCE mapped = {};
                require(
                    context->Map(readOutput, 0, D3D11_MAP_READ, 0, &mapped));
                const auto *actual = static_cast<const UINT *>(mapped.pData);
                for (UINT i = 0; i < 32; i++) {
                    UINT expected = i < 4 || i >= 28  ? canary[i]
                                    : pass || i >= 25 ? 7
                                                      : clearBits[0];
                    require(actual[i] == expected ? S_OK : E_FAIL);
                }
                context->Unmap(readOutput, 0);
            }
        }
        context->UpdateSubresource(output, 0, nullptr, canary, 0, 0);
        char shaderSource[768];
        int length = wsprintfA(
            shaderSource,
            "RWBuffer<%s> b:register(u0);RWByteAddressBuffer o:register(u1);"
            "[numthreads(6,1,1)]void cs(uint n:SV_DispatchThreadID){uint count;b.GetDimensions(count);"
            "o.Store4(n*16,uint4(asuint(b[n]),count,0,%s));b[n]=%s(%s);}",
            types[kind], kind == 2 ? "0x3f800000" : "1", types[kind],
            kind == 2 ? "float(n)+2" : "n+100");
        ID3DBlob *code = compile_shader(shaderSource, length, "cs", "cs_5_0");
        ID3D11ComputeShader *shader = nullptr;
        HRESULT shaderResult = device->CreateComputeShader(
            code->GetBufferPointer(), code->GetBufferSize(), nullptr, &shader);
        if (FAILED(shaderResult)) {
            sm5_disassemble(code);
        }
        checked(shaderResult, 6);
        context->CSSetShader(shader, nullptr, 0);
        context->CSSetUnorderedAccessViews(0, 2, views, nullptr);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readSource, source);
        context->CopyResource(readOutput, output);
        D3D11_MAPPED_SUBRESOURCE map = {};
        checked(context->Map(readSource, 0, D3D11_MAP_READ, 0, &map), 7);
        const UINT *words = static_cast<const UINT *>(map.pData);
        for (UINT i = 0; i < 16; i++) {
            UINT expected = 0xdeadbeef;
            if (i >= 2 && i < 6) {
                float number = static_cast<float>(i);
                if (kind == 2) {
                    memcpy(&expected, &number, sizeof(expected));
                } else {
                    expected = 100 + i - 2;
                }
            }
            if (words[i] != expected) {
                record("sm5-typed-source-bits", kind, i, words[i], E_FAIL);
                sm5_disassemble(code);
                require(E_FAIL);
            }
        }
        context->Unmap(readSource, 0);
        checked(context->Map(readOutput, 0, D3D11_MAP_READ, 0, &map), 8);
        words = static_cast<const UINT *>(map.pData);
        for (UINT i = 0; i < 32; i++) {
            UINT expected = 0xdeadbeef;
            if (i >= 4 && i < 28) {
                UINT n = (i - 4) / 4, lane = i % 4;
                expected = lane == 0   ? (n < 4 ? inputs[kind][n] : 0)
                           : lane == 1 ? 4
                           : lane == 2 ? 0
                           : kind == 2 ? 0x3f800000
                                       : 1;
            }
            if (words[i] != expected) {
                record("sm5-typed-buffer-bits", kind, i, words[i], E_FAIL);
                sm5_disassemble(code);
                require(E_FAIL);
            }
        }
        context->Unmap(readOutput, 0);
        context->ClearState();
        shader->Release();
        code->Release();
        for (auto *bound : views) {
            bound->Release();
        }
        readOutput->Release();
        readSource->Release();
        output->Release();
        source->Release();
        record("sm5-typed-buffer", kind, warp, formats[kind], S_OK);
    }
    context1->Release();
}

static void sm5_typed_images(ID3D11Device *device, ID3D11DeviceContext *context,
                             bool warp)
{
    const DXGI_FORMAT formats[] = {DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT,
                                   DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT,
                                   DXGI_FORMAT_R32_FLOAT};
    const char *resources[] = {"RWTexture1D", "RWTexture1DArray", "RWTexture2D",
                               "RWTexture2DArray",
                               "globallycoherent RWTexture3D"};
    const char *coordinates[] = {
        "uint q=n%3;", "uint2 q=uint2(n%3,n/3);", "uint2 q=uint2(n%3,n/3);",
        "uint3 q=uint3(n%3,1,n/3);", "uint3 q=uint3(n%3,1,n/3);"};
    const char *dimensions[] = {"size.x", "size.x,size.y", "size.x,size.y",
                                "size.x,size.y,size.z", "size.x,size.y,size.z"};
    for (UINT kind = 0; kind < ARRAYSIZE(formats); kind++) {
        auto checked = [kind](HRESULT result, UINT step) {
            if (FAILED(result)) {
                record("sm5-typed-image-api", kind, step, 0, result);
            }
            require(result);
        };
        bool one = kind < 2, array = kind == 1 || kind == 3, volume = kind == 4,
             floating = formats[kind] == DXGI_FORMAT_R32_FLOAT;
        UINT height = one ? 1 : 4, depth = volume ? 8 : 1,
             layers = array ? 3 : 1, threads = kind == 0 ? 3 : 6;
        UINT initial[6][128], canary[36];
        D3D11_SUBRESOURCE_DATA data[6] = {};
        UINT offset = 0;
        for (UINT layer = 0; layer < layers; layer++) {
            for (UINT level = 0; level < 2; level++) {
                UINT sub = layer * 2 + level, w = 4 >> level,
                     h = (height >> level) ? height >> level : 1,
                     z = (depth >> level) ? depth >> level : 1;
                for (UINT i = 0; i < w * h * z; i++) {
                    UINT value = 1000 + offset + i;
                    if (floating) {
                        float number = static_cast<float>(value) / 16;
                        memcpy(&value, &number, sizeof(value));
                    }
                    initial[sub][i] = value;
                }
                offset += w * h * z;
                data[sub] = {initial[sub], w * 4, w * h * 4};
            }
        }
        for (auto &value : canary) {
            value = 0xdeadbeef;
        }
        ID3D11Resource *source = nullptr, *readSource = nullptr;
        if (one) {
            D3D11_TEXTURE1D_DESC desc = {4,
                                         2,
                                         layers,
                                         formats[kind],
                                         D3D11_USAGE_DEFAULT,
                                         D3D11_BIND_UNORDERED_ACCESS,
                                         0,
                                         0};
            checked(
                device->CreateTexture1D(
                    &desc, data, reinterpret_cast<ID3D11Texture1D **>(&source)),
                0);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            checked(device->CreateTexture1D(
                        &desc, nullptr,
                        reinterpret_cast<ID3D11Texture1D **>(&readSource)),
                    1);
        } else if (volume) {
            D3D11_TEXTURE3D_DESC desc = {4,
                                         height,
                                         depth,
                                         2,
                                         formats[kind],
                                         D3D11_USAGE_DEFAULT,
                                         D3D11_BIND_UNORDERED_ACCESS,
                                         0,
                                         0};
            checked(
                device->CreateTexture3D(
                    &desc, data, reinterpret_cast<ID3D11Texture3D **>(&source)),
                0);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            checked(device->CreateTexture3D(
                        &desc, nullptr,
                        reinterpret_cast<ID3D11Texture3D **>(&readSource)),
                    1);
        } else {
            D3D11_TEXTURE2D_DESC desc = {4,
                                         height,
                                         2,
                                         layers,
                                         formats[kind],
                                         {1, 0},
                                         D3D11_USAGE_DEFAULT,
                                         D3D11_BIND_UNORDERED_ACCESS,
                                         0,
                                         0};
            checked(
                device->CreateTexture2D(
                    &desc, data, reinterpret_cast<ID3D11Texture2D **>(&source)),
                0);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            checked(device->CreateTexture2D(
                        &desc, nullptr,
                        reinterpret_cast<ID3D11Texture2D **>(&readSource)),
                    1);
        }
        D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
        view.Format = formats[kind];
        view.ViewDimension = one ? (array ? D3D11_UAV_DIMENSION_TEXTURE1DARRAY
                                          : D3D11_UAV_DIMENSION_TEXTURE1D)
                             : volume ? D3D11_UAV_DIMENSION_TEXTURE3D
                             : array  ? D3D11_UAV_DIMENSION_TEXTURE2DARRAY
                                      : D3D11_UAV_DIMENSION_TEXTURE2D;
        view.Texture1DArray.MipSlice = 1;
        if (array || volume) {
            view.Texture1DArray.FirstArraySlice = 1;
            view.Texture1DArray.ArraySize = 2;
        }
        ID3D11UnorderedAccessView *views[2] = {};
        checked(device->CreateUnorderedAccessView(source, &view, &views[0]), 2);
        const UINT clearBits[4] = {0x7fc12345, 1, 2, 3};
        const float clearFloat[4] = {-0.0f, 2, 3, 4};
        for (UINT pass = 0; pass < (floating ? 2u : 1u); pass++) {
            if (pass) {
                context->ClearUnorderedAccessViewFloat(views[0], clearFloat);
            } else {
                context->ClearUnorderedAccessViewUint(views[0], clearBits);
            }
            context->CopyResource(readSource, source);
            for (UINT layer = 0; layer < layers; layer++) {
                for (UINT level = 0; level < 2; level++) {
                    UINT sub = layer * 2 + level, w = 4 >> level,
                         h = (height >> level) ? height >> level : 1,
                         zCount = (depth >> level) ? depth >> level : 1;
                    D3D11_MAPPED_SUBRESOURCE clearMap = {};
                    checked(context->Map(readSource, sub, D3D11_MAP_READ, 0,
                                         &clearMap),
                            9);
                    for (UINT z = 0; z < zCount; z++) {
                        for (UINT y = 0; y < h; y++) {
                            const auto *row = reinterpret_cast<const UINT *>(
                                static_cast<const BYTE *>(clearMap.pData) +
                                z * clearMap.DepthPitch +
                                y * clearMap.RowPitch);
                            bool selected =
                                level == 1 && (volume ? z >= 1 && z < 3
                                                      : !array || layer >= 1);
                            for (UINT x = 0; x < w; x++) {
                                UINT index = (z * h + y) * w + x;
                                UINT expected = selected ? (pass ? 0x80000000
                                                                 : clearBits[0])
                                                         : initial[sub][index];
                                if (row[x] != expected) {
                                    record("sm5-clear-image-bits", kind,
                                           sub * 128 + index, row[x], E_FAIL);
                                    require(E_FAIL);
                                }
                            }
                        }
                    }
                    context->Unmap(readSource, sub);
                }
            }
        }
        for (UINT sub = 0; sub < layers * 2; sub++) {
            context->UpdateSubresource(source, sub, nullptr, data[sub].pSysMem,
                                       data[sub].SysMemPitch,
                                       data[sub].SysMemSlicePitch);
        }
        D3D11_BUFFER_DESC buffer = {};
        buffer.ByteWidth = sizeof(canary);
        buffer.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
        buffer.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
        D3D11_SUBRESOURCE_DATA outputData = {canary, 0, 0};
        ID3D11Buffer *output = nullptr, *readOutput = nullptr;
        checked(device->CreateBuffer(&buffer, &outputData, &output), 3);
        buffer.Usage = D3D11_USAGE_STAGING;
        buffer.BindFlags = buffer.MiscFlags = 0;
        buffer.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        checked(device->CreateBuffer(&buffer, nullptr, &readOutput), 4);
        view = {};
        view.Format = DXGI_FORMAT_R32_TYPELESS;
        view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        view.Buffer = {4, 28, D3D11_BUFFER_UAV_FLAG_RAW};
        checked(device->CreateUnorderedAccessView(output, &view, &views[1]), 5);
        char shaderSource[2048];
        const char *type = floating ? "float" : kind == 1 ? "int" : "uint";
        int length = wsprintfA(
            shaderSource,
            "%s<%s> b:register(u0);RWByteAddressBuffer o:register(u1);"
            "[numthreads(%u,1,1)]void cs(uint n:SV_DispatchThreadID){%s"
            "o.Store4(n*16,uint4(asuint(b[q]),0,0,%s));"
            "if(n==0){uint4 size=uint4(0,0,0,1);b.GetDimensions(%s);o.Store4(96,size);}"
            "b[q]=%s(%s);}",
            resources[kind], type, threads, coordinates[kind],
            floating ? "0x3f800000" : "1", dimensions[kind], type,
            floating ? "float(n)+2" : "n+100");
        ID3DBlob *code = compile_shader(shaderSource, length, "cs", "cs_5_0");
        ID3D11ComputeShader *shader = nullptr;
        checked(device->CreateComputeShader(code->GetBufferPointer(),
                                            code->GetBufferSize(), nullptr,
                                            &shader),
                6);
        context->CSSetShader(shader, nullptr, 0);
        context->CSSetUnorderedAccessViews(0, 2, views, nullptr);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readOutput, output);
        D3D11_MAPPED_SUBRESOURCE map = {};
        checked(context->Map(readOutput, 0, D3D11_MAP_READ, 0, &map), 7);
        const UINT *words = static_cast<const UINT *>(map.pData);
        for (UINT i = 0; i < ARRAYSIZE(canary); i++) {
            UINT expected = 0xdeadbeef;
            if (i >= 4 && i < 4 + threads * 4) {
                UINT n = (i - 4) / 4, lane = i % 4, x = n % 3, row = n / 3;
                UINT layer = array ? row + 1 : 0, z = volume ? row + 1 : 0,
                     y = one               ? 0
                         : array || volume ? 1
                                           : row;
                expected =
                    lane == 0
                        ? (x < 2 ? initial[layer * 2 + 1]
                                          [(z * (one ? 1 : 2) + y) * 2 + x]
                                 : 0)
                    : lane == 3 ? (floating ? 0x3f800000 : 1)
                                : 0;
            } else if (i >= 28 && i < 32) {
                const UINT size[] = {2, one ? (array ? 2u : 0u) : 2u,
                                     volume          ? 4u
                                     : !one && array ? 2u
                                                     : 0u,
                                     1};
                expected = size[i - 28];
            }
            if (words[i] != expected) {
                record("sm5-typed-image-bits", kind, i, words[i], E_FAIL);
                sm5_disassemble(code);
                require(E_FAIL);
            }
        }
        context->Unmap(readOutput, 0);
        const char *point = one ? (array ? "uint2 q=uint2(0,0);" : "uint q=0;")
                            : array || volume ? "uint3 q=uint3(0,1,0);"
                                              : "uint2 q=uint2(0,0);";
        // Exchange carries uint bits even for an R32_FLOAT UAV.
        length = wsprintfA(
            shaderSource,
            "%s<%s> b:register(u0);RWByteAddressBuffer o:register(u1);"
            "[numthreads(16,1,1)]void cs(uint n:SV_DispatchThreadID){%s%s r;"
            "%s(b[q],%s,r);o.Store(n*4,asuint(r));DeviceMemoryBarrierWithGroupSync();"
            "if(n==0)o.Store4(64,uint4(asuint(b[q]),0,0,%s));}",
            resources[kind], type, point, floating ? "uint" : type,
            floating ? "InterlockedExchange" : "InterlockedAdd",
            floating ? "0x80000000u" : "1", floating ? "0x3f800000" : "1");
        ID3DBlob *atomicCode =
            compile_shader(shaderSource, length, "cs", "cs_5_0");
        ID3D11ComputeShader *atomicShader = nullptr;
        checked(device->CreateComputeShader(atomicCode->GetBufferPointer(),
                                            atomicCode->GetBufferSize(),
                                            nullptr, &atomicShader),
                9);
        context->UpdateSubresource(output, 0, nullptr, canary, 0, 0);
        context->CSSetShader(atomicShader, nullptr, 0);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readOutput, output);
        checked(context->Map(readOutput, 0, D3D11_MAP_READ, 0, &map), 10);
        words = static_cast<const UINT *>(map.pData);
        UINT seen = 0, original = 0;
        for (UINT i = 0; i < 36; i++) {
            UINT expected = 0xdeadbeef;
            if (i >= 4 && i < 20) {
                if (floating) {
                    if (words[i] != 0x40000000 && words[i] != 0x80000000) {
                        record("sm5-texture-atomic-return", kind, i, words[i],
                               E_FAIL);
                        sm5_disassemble(atomicCode);
                        require(E_FAIL);
                    }
                    original += words[i] == 0x40000000;
                } else {
                    require(words[i] >= 100 && words[i] < 116 ? S_OK : E_FAIL);
                    seen |= 1u << (words[i] - 100);
                }
                continue;
            }
            if (i >= 20 && i < 24) {
                const UINT loaded[] = {floating ? 0x80000000u : 116u, 0, 0,
                                       floating ? 0x3f800000u : 1u};
                expected = loaded[i - 20];
            }
            if (words[i] != expected) {
                record("sm5-texture-atomic-bits", kind, i, words[i], E_FAIL);
                sm5_disassemble(atomicCode);
                require(E_FAIL);
            }
        }
        require(floating         ? (original == 1 ? S_OK : E_FAIL)
                : seen == 0xffff ? S_OK
                                 : E_FAIL);
        context->Unmap(readOutput, 0);
        if (!floating) {
            length = wsprintfA(
                shaderSource,
                "%s<%s> b:register(u0);RWByteAddressBuffer o:register(u1);"
                "[numthreads(1,1,1)]void cs(){%s%s r;"
                "InterlockedExchange(b[q],%s,r);o.Store(0,asuint(r));"
                "InterlockedMin(b[q],%s,r);o.Store(4,asuint(r));"
                "InterlockedMin(b[q],1,r);o.Store(8,asuint(r));"
                "InterlockedMax(b[q],17,r);o.Store(12,asuint(r));"
                "InterlockedAnd(b[q],31,r);o.Store(16,asuint(r));"
                "InterlockedOr(b[q],85,r);o.Store(20,asuint(r));"
                "InterlockedXor(b[q],15,r);o.Store(24,asuint(r));"
                "InterlockedCompareExchange(b[q],90,123,r);o.Store(28,asuint(r));"
                "InterlockedCompareExchange(b[q],90,987,r);o.Store(32,asuint(r));}",
                resources[kind], type, point, type,
                kind == 1 ? "asint(0xf0000000)" : "0xf0000000u",
                kind == 1 ? "asint(0x80000000)" : "0x80000000u");
            ID3DBlob *sequenceCode =
                compile_shader(shaderSource, length, "cs", "cs_5_0");
            ID3D11ComputeShader *sequence = nullptr;
            checked(device->CreateComputeShader(
                        sequenceCode->GetBufferPointer(),
                        sequenceCode->GetBufferSize(), nullptr, &sequence),
                    11);
            context->UpdateSubresource(output, 0, nullptr, canary, 0, 0);
            context->CSSetShader(sequence, nullptr, 0);
            context->Dispatch(1, 1, 1);
            context->CopyResource(readOutput, output);
            checked(context->Map(readOutput, 0, D3D11_MAP_READ, 0, &map), 12);
            words = static_cast<const UINT *>(map.pData);
            const UINT expected[] = {
                116, 0xf0000000, 0x80000000, kind == 1 ? 0x80000000u : 1u,
                17,  17,         85,         90,
                123};
            for (UINT i = 0; i < 36; i++) {
                UINT value = i >= 4 && i < 4 + ARRAYSIZE(expected)
                                 ? expected[i - 4]
                                 : 0xdeadbeef;
                if (words[i] != value) {
                    record("sm5-texture-atomic-sequence", kind, i, words[i],
                           E_FAIL);
                    sm5_disassemble(sequenceCode);
                    require(E_FAIL);
                }
            }
            context->Unmap(readOutput, 0);
            sequence->Release();
            sequenceCode->Release();
        }
        atomicShader->Release();
        atomicCode->Release();
        context->CopyResource(readSource, source);
        for (UINT layer = 0; layer < layers; layer++) {
            for (UINT level = 0; level < 2; level++) {
                UINT sub = layer * 2 + level, w = 4 >> level,
                     h = (height >> level) ? height >> level : 1,
                     zs = (depth >> level) ? depth >> level : 1;
                checked(context->Map(readSource, sub, D3D11_MAP_READ, 0, &map),
                        8);
                for (UINT z = 0; z < zs; z++) {
                    for (UINT y = 0; y < h; y++) {
                        words = reinterpret_cast<const UINT *>(
                            static_cast<const BYTE *>(map.pData) +
                            z * map.DepthPitch + y * map.RowPitch);
                        for (UINT x = 0; x < w; x++) {
                            UINT expected = initial[sub][(z * h + y) * w + x];
                            bool selected =
                                level == 1 && (!array || layer >= 1) &&
                                (!volume || (z >= 1 && z < 3)) &&
                                (one || (!array && !volume) || y == 1);
                            if (selected) {
                                UINT row = array    ? layer - 1
                                           : volume ? z - 1
                                           : one    ? 0
                                                    : y,
                                     n = row * 3 + x;
                                expected = n + 100;
                                if (floating) {
                                    float value = static_cast<float>(n + 2);
                                    memcpy(&expected, &value, sizeof(expected));
                                }
                                if (n == 0) {
                                    expected = floating ? 0x80000000 : 123;
                                }
                            }
                            if (words[x] != expected) {
                                record("sm5-typed-image-source", kind, sub,
                                       (z * h + y) * w + x, E_FAIL);
                                require(E_FAIL);
                            }
                        }
                    }
                }
                context->Unmap(readSource, sub);
            }
        }
        context->ClearState();
        shader->Release();
        code->Release();
        for (auto *bound : views) {
            bound->Release();
        }
        readOutput->Release();
        output->Release();
        readSource->Release();
        source->Release();
        record("sm5-typed-image", kind, warp, formats[kind], S_OK);
    }
}

static void sm5_typed_formats(ID3D11Device *device,
                              ID3D11DeviceContext *context, bool warp,
                              bool buffer = false)
{
    context->ClearState();
    ID3D11DeviceContext1 *context1 = nullptr;
    require(context->QueryInterface(__uuidof(ID3D11DeviceContext1),
                                    reinterpret_cast<void **>(&context1)));
    ID3D11ComputeShader *shaders[3] = {};
    const char *types[] = {"float", "uint", "int"};
    for (UINT type = 0; type < 3; type++) {
        char source[384];
        wsprintfA(source,
                  "cbuffer C:register(b0){float4 v;}"
                  "%s<%s4> a:register(u0);"
                  "[numthreads(1,1,1)]void main(){a[%s]=%s4(v);%s}",
                  buffer ? "RWBuffer" : "RWTexture2DArray", types[type],
                  buffer ? "0" : "uint3(0,0,0)", types[type],
                  buffer ? "a[4]=0; a[0xffffffff]=0;" : "");
        ID3DBlob *code =
            compile_shader(source, lstrlenA(source), "main", "cs_5_0");
        require(device->CreateComputeShader(code->GetBufferPointer(),
                                            code->GetBufferSize(), nullptr,
                                            &shaders[type]));
        code->Release();
    }
    D3D11_BUFFER_DESC controlDesc = {};
    controlDesc.ByteWidth = 16;
    controlDesc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *control = nullptr;
    require(device->CreateBuffer(&controlDesc, nullptr, &control));
    context->CSSetConstantBuffers(0, 1, &control);
    char pixelSource[256];
    wsprintfA(pixelSource,
              "cbuffer C:register(b0){float4 v;}"
              "%s<uint4> a:register(u0);"
              "void ps(){a[%s]=uint4(v);}",
              buffer ? "RWBuffer" : "RWTexture2DArray",
              buffer ? "0" : "uint3(0,0,0)");
    ID3D11PixelShader *pixelShader = pixel_shader(
        device, pixelSource, lstrlenA(pixelSource), "ps", "ps_5_0");
    ID3D11VertexShader *vertexShader = sm41_triangle(device, "vs_5_0");
    D3D11_DEPTH_STENCIL_DESC depth = {};
    depth.DepthFunc = D3D11_COMPARISON_ALWAYS;
    ID3D11DepthStencilState *disabled = nullptr;
    require(device->CreateDepthStencilState(&depth, &disabled));
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = TRUE;
    ID3D11RasterizerState *rasterizer = nullptr;
    require(device->CreateRasterizerState(&raster, &rasterizer));
    using graphics_formats::ColorFormat;
    static const ColorFormat rgba = {DXGI_FORMAT_R8G8B8A8_UNORM,
                                     DXGI_FORMAT_R8G8B8A8_UNORM, 4, 0x80bf8040,
                                     0};
    auto run = [&](const ColorFormat &format) {
        BYTE expected[4][256];
        memset(expected, 0xa5, sizeof(expected));
        D3D11_SUBRESOURCE_DATA data[4] = {};
        for (UINT sub = 0; sub < 4; sub++) {
            UINT w = 4 >> (sub % 2);
            data[sub] = {expected[sub], w * format.unit, w * w * format.unit};
        }
        if (buffer && format.view == DXGI_FORMAT_A8_UNORM) {
            return;
        }
        ID3D11Resource *image = nullptr, *staging = nullptr;
        D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
        view.Format = format.view;
        if (buffer) {
            D3D11_BUFFER_DESC desc = {};
            desc.ByteWidth = 8 * format.unit;
            desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
            ID3D11Buffer *resource = nullptr, *readback = nullptr;
            require(device->CreateBuffer(&desc, &data[0], &resource));
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            require(device->CreateBuffer(&desc, nullptr, &readback));
            image = resource;
            staging = readback;
            view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
            view.Buffer.FirstElement = 1;
            view.Buffer.NumElements = 4;
        } else {
            D3D11_TEXTURE2D_DESC desc = {};
            desc.Width = desc.Height = 4;
            desc.MipLevels = desc.ArraySize = 2;
            desc.Format = format.resource;
            desc.SampleDesc.Count = 1;
            desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
            ID3D11Texture2D *resource = nullptr, *readback = nullptr;
            require(device->CreateTexture2D(&desc, data, &resource));
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            require(device->CreateTexture2D(&desc, nullptr, &readback));
            image = resource;
            staging = readback;
            view.ViewDimension = D3D11_UAV_DIMENSION_TEXTURE2DARRAY;
            view.Texture2DArray.MipSlice = view.Texture2DArray.FirstArraySlice =
                1;
            view.Texture2DArray.ArraySize = 1;
        }
        BYTE *selected = expected[buffer ? 0 : 3] + (buffer ? format.unit : 0);
        ID3D11UnorderedAccessView *output = nullptr;
        require(device->CreateUnorderedAccessView(image, &view, &output));
        auto check = [&](const char *label) {
            context->CopyResource(staging, image);
            for (UINT sub = 0; sub < (buffer ? 1u : 4u); sub++) {
                UINT w = buffer ? 8 : 4 >> (sub % 2);
                UINT h = buffer ? 1 : w;
                D3D11_MAPPED_SUBRESOURCE mapped = {};
                require(context->Map(staging, sub, D3D11_MAP_READ, 0, &mapped));
                for (UINT y = 0; y < h; y++) {
                    const BYTE *row = static_cast<const BYTE *>(mapped.pData) +
                                      y * mapped.RowPitch;
                    for (UINT x = 0; x < w * format.unit; x++) {
                        BYTE value = expected[sub][y * w * format.unit + x];
                        if (row[x] != value) {
                            record(label, format.view,
                                   sub * 256 + y * w * format.unit + x,
                                   (UINT(row[x]) << 8) | value, E_FAIL);
                            require(E_FAIL);
                        }
                    }
                }
                context->Unmap(staging, sub);
            }
        };
        const UINT ones[4] = {UINT_MAX, UINT_MAX, UINT_MAX, UINT_MAX};
        context->ClearUnorderedAccessViewUint(output, ones);
        memset(selected, 0xff, 4 * format.unit);
        check("sm5-format-uint-clear");
        UINT64 pixel[] = {format.packed, format.high};
        const D3D11_RECT rectangle = {-1, buffer ? 0 : -1, 1, 1};
        context1->ClearView(output, format.color, &rectangle, 1);
        memcpy(selected, pixel, format.unit);
        check("sm5-format-clear-view-rectangle");
        if (format.view == DXGI_FORMAT_R16G16B16A16_UINT) {
            context1->ClearView(output, format.color, nullptr, 0);
            for (UINT i = 0; i < 4; i++) {
                memcpy(selected + i * format.unit, pixel, format.unit);
            }
            check("sm5-format-clear-view-whole");
        }
        context->ClearUnorderedAccessViewUint(output, ones);
        memset(selected, 0xff, 4 * format.unit);
        if (!format.integer) {
            context->ClearUnorderedAccessViewFloat(output, format.color);
            for (UINT i = 0; i < 4; i++) {
                memcpy(selected + i * format.unit, pixel, format.unit);
            }
            check("sm5-format-float-clear");
            context->ClearUnorderedAccessViewUint(output, ones);
            memset(selected, 0xff, 4 * format.unit);
        }
        context->UpdateSubresource(control, 0, nullptr, format.color, 0, 0);
        context->CSSetShader(shaders[format.integer], nullptr, 0);
        context->CSSetUnorderedAccessViews(0, 1, &output, nullptr);
        context->Dispatch(1, 1, 1);
        memcpy(selected, pixel, format.unit);
        check("sm5-format-store");
        ID3D11UnorderedAccessView *unbound = nullptr;
        context->CSSetUnorderedAccessViews(0, 1, &unbound, nullptr);
        if (format.view == DXGI_FORMAT_R16G16B16A16_UINT) {
            context->ClearUnorderedAccessViewUint(output, ones);
            memset(selected, 0xff, 4 * format.unit);
            memcpy(selected, pixel, format.unit);
            context->OMSetRenderTargetsAndUnorderedAccessViews(
                0, nullptr, nullptr, 0, 1, &output, nullptr);
            context->OMSetDepthStencilState(disabled, 0);
            context->OMSetBlendState(nullptr, nullptr, UINT_MAX);
            context->RSSetState(rasterizer);
            D3D11_VIEWPORT viewport = {0, 0, 1, 1, 0, 1};
            context->RSSetViewports(1, &viewport);
            context->IASetPrimitiveTopology(
                D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context->VSSetShader(vertexShader, nullptr, 0);
            context->PSSetShader(pixelShader, nullptr, 0);
            context->PSSetConstantBuffers(0, 1, &control);
            context->Draw(3, 0);
            check("sm5-format-pixel-store");
            context->OMSetRenderTargetsAndUnorderedAccessViews(
                0, nullptr, nullptr, 0, 1, &unbound, nullptr);
        }
        output->Release();
        staging->Release();
        image->Release();
        require(device->GetDeviceRemovedReason());
        record(buffer ? "sm5-typed-buffer-format" : "sm5-typed-format",
               format.view, warp, format.unit, S_OK);
    };
    static_assert(4 + ARRAYSIZE(graphics_formats::extendedColors) +
                          ARRAYSIZE(graphics_formats::integerColors) + 1 ==
                      40,
                  "Required FL11 typed UAV formats");
    for (UINT i = 0; i < 4; i++) {
        run(graphics_formats::baseColors[i]);
    }
    run(rgba);
    for (const auto &format : graphics_formats::extendedColors) {
        run(format);
    }
    for (const auto &format : graphics_formats::integerColors) {
        run(format);
    }
    context->ClearState();
    context1->Release();
    control->Release();
    pixelShader->Release();
    vertexShader->Release();
    disabled->Release();
    rasterizer->Release();
    for (auto *shader : shaders) {
        shader->Release();
    }
}

static void sm5_uav_only(ID3D11Device *device, ID3D11DeviceContext *context,
                         bool warp)
{
    context->ClearState();
    ID3D11Device1 *device1 = nullptr;
    require(device->QueryInterface(__uuidof(ID3D11Device1),
                                   reinterpret_cast<void **>(&device1)));
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = 512;
    desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
    ID3D11Buffer *buffer = nullptr, *staging = nullptr;
    require(device->CreateBuffer(&desc, nullptr, &buffer));
    desc.BindFlags = desc.MiscFlags = 0;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateBuffer(&desc, nullptr, &staging));
    D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
    view.Format = DXGI_FORMAT_R32_TYPELESS;
    view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    view.Buffer.NumElements = 128;
    view.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
    ID3D11UnorderedAccessView *output = nullptr;
    require(device->CreateUnorderedAccessView(buffer, &view, &output));
    static const char vertexSource[] =
        "float4 vs(uint id:SV_VertexID):SV_Position{"
        "float2 p[3]={float2(-1,1),float2(1,1),float2(-1,-1)};"
        "return float4(p[id],.5,1);}";
    static const char pixelSource[] =
        "RWByteAddressBuffer a:register(u0);"
        "void ps(float4 p:SV_Position,uint coverage:SV_Coverage){"
        "uint k=4*(uint(p.y)*8+uint(p.x));a.Store(k,coverage);"
        "uint old;a.InterlockedAdd(k+256,1,old);}";
    ID3D11VertexShader *vertex = vertex_shader(
        device, vertexSource, sizeof(vertexSource) - 1, "vs", "vs_5_0");
    ID3D11PixelShader *pixel = pixel_shader(
        device, pixelSource, sizeof(pixelSource) - 1, "ps", "ps_5_0");
    D3D11_DEPTH_STENCIL_DESC depth = {};
    depth.DepthFunc = D3D11_COMPARISON_ALWAYS;
    ID3D11DepthStencilState *disabled = nullptr;
    require(device->CreateDepthStencilState(&depth, &disabled));
    context->OMSetDepthStencilState(disabled, 0);
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetShader(pixel, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    D3D11_VIEWPORT viewport = {1, 1, 5.75f, 6, 0, 1};
    D3D11_RECT scissor = {2, 2, 6, 6};
    context->RSSetViewports(1, &viewport);
    context->RSSetScissorRects(1, &scissor);
    context->OMSetBlendState(nullptr, nullptr, 0);
    context->OMSetRenderTargetsAndUnorderedAccessViews(0, nullptr, nullptr, 0,
                                                       1, &output, nullptr);
    static const int positions[][2] = {
        {8, 8},  {6, 2}, {14, 6}, {2, 10}, {10, 14}, {9, 5}, {7, 11},
        {13, 9}, {5, 3}, {3, 13}, {1, 7},  {11, 15}, {15, 1}};
    const UINT counts[] = {0, 1, 4, 8};
    const UINT zero[4] = {};
    for (UINT samples : counts) {
        D3D11_RASTERIZER_DESC1 raster = {};
        raster.FillMode = D3D11_FILL_SOLID;
        raster.CullMode = D3D11_CULL_NONE;
        raster.DepthClipEnable = raster.ScissorEnable = TRUE;
        raster.ForcedSampleCount = samples;
        ID3D11RasterizerState1 *state = nullptr;
        require(device1->CreateRasterizerState1(&raster, &state));
        context->RSSetState(state);
        const D3D11_VIEWPORT areas[] = {viewport, {2.25f, 2, .25f, 1, 0, 1}};
        for (const auto &area : areas) {
            context->RSSetViewports(1, &area);
            context->ClearUnorderedAccessViewUint(output, zero);
            context->Draw(3, 0);
            context->CopyResource(staging, buffer);
            require(device->GetDeviceRemovedReason());
            D3D11_MAPPED_SUBRESOURCE map = {};
            require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
            const UINT *words = static_cast<const UINT *>(map.pData);
            UINT base = samples == 8 ? 5 : samples == 4 ? 1 : 0;
            for (UINT y = 0; y < 8; y++) {
                for (UINT x = 0; x < 8; x++) {
                    UINT mask = 0;
                    for (UINT i = 0; i < (samples ? samples : 1); i++) {
                        float sx = positions[base + i][0] / 16.0f;
                        float sy = positions[base + i][1] / 16.0f;
                        if (x >= 2 && x < 6 && y >= 2 && y < 6 &&
                            x < UINT(area.TopLeftX + area.Width) &&
                            y < UINT(area.TopLeftY + area.Height) &&
                            float(x) + sx >= area.TopLeftX &&
                            float(y) + sy >= area.TopLeftY &&
                            (float(x) - area.TopLeftX + sx) * area.Height +
                                    (float(y) - area.TopLeftY + sy) *
                                        area.Width <
                                area.Width * area.Height) {
                            mask |= 1u << i;
                        }
                    }
                    UINT at = y * 8 + x;
                    if (words[at] != mask ||
                        words[64 + at] != (mask ? 1u : 0u)) {
                        record("sm5-uav-only-mask", samples * 64 + at,
                               words[at], mask, E_FAIL);
                        record("sm5-uav-only-invocations", at, words[64 + at],
                               mask ? 1 : 0, E_FAIL);
                        require(E_FAIL);
                    }
                }
            }
            context->Unmap(staging, 0);
        }
        state->Release();
        record("sm5-uav-only", samples, warp, 0, S_OK);
    }
    require(device->GetDeviceRemovedReason());
    context->ClearState();
    disabled->Release();
    pixel->Release();
    vertex->Release();
    output->Release();
    staging->Release();
    buffer->Release();
    device1->Release();
}

static void sm5_pixel_uavs(ID3D11Device *device, ID3D11DeviceContext *context,
                           bool warp)
{
    context->ClearState();
    UINT initial[32] = {};
    D3D11_SUBRESOURCE_DATA data = {initial, 4, 4};
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = 64;
    desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_SHADER_RESOURCE;
    desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
    ID3D11Buffer *raw = nullptr, *structured = nullptr, *staging = nullptr;
    require(device->CreateBuffer(&desc, &data, &raw));
    desc.ByteWidth = 128;
    desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    desc.StructureByteStride = 4;
    require(device->CreateBuffer(&desc, &data, &structured));
    desc.ByteWidth = 64;
    desc.MiscFlags = desc.BindFlags = desc.StructureByteStride = 0;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateBuffer(&desc, nullptr, &staging));
    D3D11_TEXTURE2D_DESC image = {};
    image.Width = image.Height = image.MipLevels = image.ArraySize =
        image.SampleDesc.Count = 1;
    image.Format = DXGI_FORMAT_R32_UINT;
    image.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    ID3D11Texture2D *texture = nullptr, *imageStaging = nullptr,
                    *target = nullptr, *targetStaging = nullptr;
    require(device->CreateTexture2D(&image, &data, &texture));
    image.BindFlags = 0;
    image.Usage = D3D11_USAGE_STAGING;
    image.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateTexture2D(&image, nullptr, &imageStaging));
    image.Width = image.Height = 4;
    image.Format = DXGI_FORMAT_R32G32B32A32_UINT;
    require(device->CreateTexture2D(&image, nullptr, &targetStaging));
    image.BindFlags = D3D11_BIND_RENDER_TARGET;
    image.Usage = D3D11_USAGE_DEFAULT;
    image.CPUAccessFlags = 0;
    require(device->CreateTexture2D(&image, nullptr, &target));
    ID3D11RenderTargetView *output = nullptr;
    require(device->CreateRenderTargetView(target, nullptr, &output));
    D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
    view.Format = DXGI_FORMAT_R32_TYPELESS;
    view.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    view.Buffer.NumElements = 16;
    view.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
    ID3D11UnorderedAccessView *views[3] = {};
    require(device->CreateUnorderedAccessView(raw, &view, &views[0]));
    view.Format = DXGI_FORMAT_UNKNOWN;
    view.Buffer.NumElements = 32;
    view.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_COUNTER;
    require(device->CreateUnorderedAccessView(structured, &view, &views[1]));
    require(device->CreateUnorderedAccessView(texture, nullptr, &views[2]));
    D3D11_SHADER_RESOURCE_VIEW_DESC sourceView = {};
    sourceView.Format = DXGI_FORMAT_R32_TYPELESS;
    sourceView.ViewDimension = D3D11_SRV_DIMENSION_BUFFEREX;
    sourceView.BufferEx.NumElements = 16;
    sourceView.BufferEx.Flags = D3D11_BUFFEREX_SRV_FLAG_RAW;
    ID3D11ShaderResourceView *source = nullptr;
    require(device->CreateShaderResourceView(raw, &sourceView, &source));
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_5_0");
    const char *sources[] = {
        "RWByteAddressBuffer a:register(u1);RWStructuredBuffer<uint> b:register(u2);"
        "RWTexture2D<uint> c:register(u3);uint4 ps(float4 p:SV_Position):SV_Target{"
        "a.Store(4*(uint(p.y)*4+uint(p.x)),7);uint slot=b.IncrementCounter();"
        "b[slot]=slot;uint old;InterlockedAdd(c[uint2(0,0)],1,old);return uint4(0,1,0,1);}",
        "uint4 ps():SV_Target{return uint4(0,1,0,1);}",
        "RWByteAddressBuffer a:register(u1);uint4 ps(float4 p:SV_Position):SV_Target{"
        "uint k=4*(uint(p.y)*4+uint(p.x));a.Store(k,a.Load(k)+1);return uint4(0,1,0,1);}",
        "ByteAddressBuffer a:register(t0);uint4 ps():SV_Target{return a.Load(0).xxxx;}"};
    ID3D11PixelShader *shaders[4] = {};
    for (UINT i = 0; i < ARRAYSIZE(sources); i++) {
        ID3DBlob *code =
            compile_shader(sources[i], lstrlenA(sources[i]), "ps", "ps_5_0");
        HRESULT result = device->CreatePixelShader(code->GetBufferPointer(),
                                                   code->GetBufferSize(),
                                                   nullptr, &shaders[i]);
        if (FAILED(result)) {
            sm5_disassemble(code);
        }
        require(result);
        code->Release();
    }
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->VSSetShader(vertex, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->RSSetViewports(1, &viewport);
    UINT counts[] = {UINT_MAX, 0, UINT_MAX};
    context->OMSetRenderTargetsAndUnorderedAccessViews(1, &output, nullptr, 1,
                                                       3, views, counts);
    context->PSSetShader(shaders[0], nullptr, 0);
    context->Draw(3, 0);
    context->PSSetShader(shaders[1], nullptr, 0);
    context->Draw(3, 0);
    counts[1] = UINT_MAX;
    context->OMSetRenderTargetsAndUnorderedAccessViews(
        D3D11_KEEP_RENDER_TARGETS_AND_DEPTH_STENCIL, nullptr, nullptr, 1, 3,
        views, counts);
    context->PSSetShader(shaders[0], nullptr, 0);
    context->Draw(3, 0);
    context->PSSetShader(shaders[2], nullptr, 0);
    context->Draw(3, 0);
    context->OMSetRenderTargets(1, &output, nullptr);
    context->PSSetShaderResources(0, 1, &source);
    context->PSSetShader(shaders[3], nullptr, 0);
    context->Draw(3, 0);
    context->CopyResource(targetStaging, target);
    D3D11_MAPPED_SUBRESOURCE map = {};
    require(context->Map(targetStaging, 0, D3D11_MAP_READ, 0, &map));
    for (UINT y = 0; y < 4; y++) {
        const UINT *row = reinterpret_cast<const UINT *>(
            static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
        for (UINT x = 0; x < 16; x++) {
            if (row[x] != 8) {
                record("sm5-pixel-uav-color", warp, row[x], 8, E_FAIL);
                require(E_FAIL);
            }
        }
    }
    context->Unmap(targetStaging, 0);
    context->CopyResource(staging, raw);
    require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
    for (UINT i = 0; i < 16; i++) {
        require(static_cast<const UINT *>(map.pData)[i] == 8 ? S_OK : E_FAIL);
    }
    context->Unmap(staging, 0);
    context->CopyStructureCount(raw, 0, views[1]);
    context->CopyResource(staging, raw);
    require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
    require(*static_cast<const UINT *>(map.pData) == 32 ? S_OK : E_FAIL);
    context->Unmap(staging, 0);
    context->CopyResource(imageStaging, texture);
    require(context->Map(imageStaging, 0, D3D11_MAP_READ, 0, &map));
    require(*static_cast<const UINT *>(map.pData) == 32 ? S_OK : E_FAIL);
    context->Unmap(imageStaging, 0);
    require(device->GetDeviceRemovedReason());
    context->ClearState();
    static const char earlyVertex[] =
        "float4 vs(uint id:SV_VertexID):SV_Position{"
        "if(id>=6)return float4(0,0,0,1);"
        "float2 p[3]={float2(-1,-1),float2(-1,3),float2(3,-1)};"
        "return float4(p[id%3],.5+.1*(id/3),1);}";
    ID3D11VertexShader *earlyVS = vertex_shader(
        device, earlyVertex, sizeof(earlyVertex) - 1, "vs", "vs_5_0");
    const char *earlySources[] = {
        "RWByteAddressBuffer b:register(u1);float4 ps(float4 p:SV_Position):SV_Target{b.InterlockedOr(4*(uint(p.y)*4+uint(p.x)),p.z>.55?2:1);return float4(0,1,0,1);}",
        "RWByteAddressBuffer b:register(u1);[earlydepthstencil]float4 ps(float4 p:SV_Position):SV_Target{b.InterlockedOr(4*(uint(p.y)*4+uint(p.x)),p.z>.55?2:1);return float4(0,1,0,1);}",
        "RWByteAddressBuffer b:register(u1);[earlydepthstencil]float4 ps(float4 p:SV_Position):SV_Target{discard;b.InterlockedOr(4*(uint(p.y)*4+uint(p.x)),p.z>.55?2:1);return float4(0,1,0,1);}",
        "RWByteAddressBuffer b:register(u1);struct O{float4 c:SV_Target;uint m:SV_Coverage;};"
        "[earlydepthstencil]O ps(float4 p:SV_Position){O o;b.InterlockedOr(4*(uint(p.y)*4+uint(p.x)),p.z>.55?2:1);o.c=float4(0,1,0,1);o.m=0;return o;}"};
    ID3D11PixelShader *earlyPS[4] = {};
    for (UINT i = 0; i < ARRAYSIZE(earlySources); i++) {
        earlyPS[i] = pixel_shader(device, earlySources[i],
                                  lstrlenA(earlySources[i]), "ps", "ps_5_0");
    }
    for (UINT kind = 0; kind < 2; kind++) {
        for (UINT samples = 1; samples <= 4; samples *= 4) {
            D3D11_TEXTURE2D_DESC depthDesc = {};
            depthDesc.Width = depthDesc.Height = 4;
            depthDesc.MipLevels = depthDesc.ArraySize = 1;
            depthDesc.SampleDesc.Count = samples;
            depthDesc.Format =
                kind ? DXGI_FORMAT_D24_UNORM_S8_UINT : DXGI_FORMAT_D32_FLOAT;
            depthDesc.BindFlags = D3D11_BIND_DEPTH_STENCIL;
            ID3D11Texture2D *depthTexture = nullptr, *colorTexture = nullptr;
            ID3D11DepthStencilView *depthView = nullptr;
            ID3D11RenderTargetView *colorView = nullptr;
            require(
                device->CreateTexture2D(&depthDesc, nullptr, &depthTexture));
            require(device->CreateDepthStencilView(depthTexture, nullptr,
                                                   &depthView));
            depthDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
            depthDesc.BindFlags = D3D11_BIND_RENDER_TARGET;
            require(
                device->CreateTexture2D(&depthDesc, nullptr, &colorTexture));
            require(device->CreateRenderTargetView(colorTexture, nullptr,
                                                   &colorView));
            D3D11_DEPTH_STENCIL_DESC depthTest = {};
            depthTest.DepthEnable = TRUE;
            depthTest.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ALL;
            depthTest.DepthFunc = D3D11_COMPARISON_LESS;
            depthTest.StencilEnable = kind != 0;
            depthTest.StencilReadMask = depthTest.StencilWriteMask = 255;
            depthTest.FrontFace = {D3D11_STENCIL_OP_KEEP, D3D11_STENCIL_OP_KEEP,
                                   D3D11_STENCIL_OP_REPLACE,
                                   D3D11_COMPARISON_ALWAYS};
            depthTest.BackFace = depthTest.FrontFace;
            ID3D11DepthStencilState *depthState = nullptr;
            require(device->CreateDepthStencilState(&depthTest, &depthState));
            D3D11_QUERY_DESC queryDesc = {D3D11_QUERY_OCCLUSION, 0};
            ID3D11Query *query = nullptr;
            require(device->CreateQuery(&queryDesc, &query));
            context->VSSetShader(earlyVS, nullptr, 0);
            context->IASetPrimitiveTopology(
                D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context->RSSetViewports(1, &viewport);
            context->OMSetDepthStencilState(depthState, 42);
            for (UINT test = 0; test < 5; test++) {
                context->UpdateSubresource(raw, 0, nullptr, initial, 0, 0);
                context->ClearDepthStencilView(
                    depthView,
                    D3D11_CLEAR_DEPTH | (kind ? D3D11_CLEAR_STENCIL : 0),
                    test < 2 ? .25f : .75f, 0);
                context->OMSetRenderTargetsAndUnorderedAccessViews(
                    1, &colorView, depthView, 1, 1, views, nullptr);
                context->PSSetShader(
                    earlyPS[test < 3 ? (test ? 1 : 0) : test - 1], nullptr, 0);
                context->Begin(query);
                context->Draw(6, 0);
                context->End(query);
                context->CopyResource(staging, raw);
                HRESULT mapped =
                    context->Map(staging, 0, D3D11_MAP_READ, 0, &map);
                if (FAILED(mapped)) {
                    record("sm5-early-device", kind * 10 + test, samples, 0,
                           device->GetDeviceRemovedReason());
                }
                require(mapped);
                UINT expected = test == 0 ? 3 : test == 2 || test == 4 ? 1 : 0;
                bool correct = true;
                UINT count = 0;
                for (UINT pixel = 0; pixel < 16; pixel++) {
                    count = static_cast<const UINT *>(map.pData)[pixel];
                    if (count != expected) {
                        correct = false;
                        break;
                    }
                }
                context->Unmap(staging, 0);
                if (!correct) {
                    record("sm5-early-uav", kind * 10 + test, count, expected,
                           E_FAIL);
                    require(E_FAIL);
                }
                UINT64 visible = 0;
                HRESULT result = S_FALSE;
                for (UINT attempt = 0; attempt < 1000 && result == S_FALSE;
                     attempt++) {
                    result =
                        context->GetData(query, &visible, sizeof(visible), 0);
                    if (result == S_FALSE) {
                        Sleep(1);
                    }
                }
                require(result == S_OK ? S_OK : E_FAIL);
                UINT expectedVisible = test < 2 ? 0 : 16 * samples;
                if (visible != expectedVisible) {
                    record("sm5-early-occlusion", kind * 10 + test,
                           static_cast<UINT>(visible), expectedVisible, E_FAIL);
                    require(E_FAIL);
                }
                record("sm5-early-depth", kind * 10 + test, samples, warp,
                       S_OK);
            }
            if (kind && samples == 1) {
                context->UpdateSubresource(raw, 0, nullptr, initial, 0, 0);
                context->ClearDepthStencilView(
                    depthView, D3D11_CLEAR_DEPTH | D3D11_CLEAR_STENCIL, .75f,
                    0);
                context->PSSetShader(earlyPS[1], nullptr, 0);
                context->Draw(101871, 0);
                context->CopyResource(staging, raw);
                require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
                for (UINT pixel = 0; pixel < 16; pixel++) {
                    require(static_cast<const UINT *>(map.pData)[pixel] == 1
                                ? S_OK
                                : E_FAIL);
                }
                context->Unmap(staging, 0);
                record("sm5-early-large", warp, 101871, 16, S_OK);

                const char readonlySource[] =
                    "float4 vs(uint id:SV_VertexID):SV_Position{"
                    "float2 p[3]={float2(-1,-1),float2(-1,3),float2(3,-1)};"
                    "float z[3]={.25,.5,.75};"
                    "return float4(p[id%3],z[id/3],1);}";
                ID3D11VertexShader *readonlyVS =
                    vertex_shader(device, readonlySource,
                                  sizeof(readonlySource) - 1, "vs", "vs_5_0");
                depthTest.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ZERO;
                depthTest.DepthFunc = D3D11_COMPARISON_LESS_EQUAL;
                depthTest.StencilWriteMask = 1;
                ID3D11DepthStencilState *readonlyState = nullptr;
                require(device->CreateDepthStencilState(&depthTest,
                                                        &readonlyState));
                context->VSSetShader(readonlyVS, nullptr, 0);
                context->OMSetDepthStencilState(readonlyState, 255);
                context->UpdateSubresource(raw, 0, nullptr, initial, 0, 0);
                context->ClearDepthStencilView(
                    depthView, D3D11_CLEAR_DEPTH | D3D11_CLEAR_STENCIL, .5f,
                    128);
                context->Begin(query);
                context->Draw(9, 0);
                context->End(query);
                context->CopyResource(staging, raw);
                require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
                for (UINT pixel = 0; pixel < 16; pixel++) {
                    require(static_cast<const UINT *>(map.pData)[pixel] == 1
                                ? S_OK
                                : E_FAIL);
                }
                context->Unmap(staging, 0);
                UINT64 visible = 0;
                execution_data(context, query, &visible, sizeof(visible));
                require(visible == 32 ? S_OK : E_FAIL);
                D3D11_TEXTURE2D_DESC readDesc = {};
                depthTexture->GetDesc(&readDesc);
                readDesc.BindFlags = 0;
                readDesc.Usage = D3D11_USAGE_STAGING;
                readDesc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
                ID3D11Texture2D *depthReadback = nullptr;
                require(device->CreateTexture2D(&readDesc, nullptr,
                                                &depthReadback));
                context->CopyResource(depthReadback, depthTexture);
                require(
                    context->Map(depthReadback, 0, D3D11_MAP_READ, 0, &map));
                for (UINT y = 0; y < 4; y++) {
                    const UINT *row = reinterpret_cast<const UINT *>(
                        static_cast<const BYTE *>(map.pData) +
                        y * map.RowPitch);
                    for (UINT x = 0; x < 4; x++) {
                        require(row[x] == 0x81800000 ? S_OK : E_FAIL);
                    }
                }
                context->Unmap(depthReadback, 0);
                depthReadback->Release();
                readonlyState->Release();
                readonlyVS->Release();
                record("sm5-early-readonly", warp, 9, 16, S_OK);
            }
            context->ClearState();
            query->Release();
            depthState->Release();
            depthView->Release();
            colorView->Release();
            depthTexture->Release();
            colorTexture->Release();
        }
    }
    earlyVS->Release();
    for (auto pixel : earlyPS) {
        pixel->Release();
    }
    for (auto shader : shaders) {
        shader->Release();
    }
    for (auto binding : views) {
        binding->Release();
    }
    vertex->Release();
    source->Release();
    output->Release();
    raw->Release();
    structured->Release();
    staging->Release();
    texture->Release();
    imageStaging->Release();
    target->Release();
    targetStaging->Release();
    require(device->GetDeviceRemovedReason());
    record("sm5-pixel-uav", warp, 32, 8, S_OK);
}

static void sm5_evaluation(ID3D11Device *device, ID3D11DeviceContext *context,
                           bool warp)
{
    context->ClearState();
    static const char vertexSource[] =
        "cbuffer C{int4 control;};struct V{float4 p:SV_Position;float4 q[2]:TEXCOORD0;};"
        "V vs(uint id:SV_VertexID){V v;float2 uv=float2((id<<1)&2,id&2);"
        "float w=1+uv.x*control.w;v.p=float4((uv*float2(2,-2)+float2(-1,1))*w,.5,w);"
        "v.q[0]=float4(uv,30,1);v.q[1]=float4(uv,31,1);return v;}";
    ID3D11VertexShader *vertex = vertex_shader(
        device, vertexSource, sizeof(vertexSource) - 1, "vs", "vs_5_0");
    D3D11_BUFFER_DESC buffer = {};
    buffer.ByteWidth = 16;
    buffer.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *constants = nullptr;
    require(device->CreateBuffer(&buffer, nullptr, &constants));
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = raster.MultisampleEnable = TRUE;
    ID3D11RasterizerState *rasterizer = nullptr;
    require(device->CreateRasterizerState(&raster, &rasterizer));
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetConstantBuffers(0, 1, &constants);
    context->VSSetConstantBuffers(0, 1, &constants);
    context->RSSetState(rasterizer);
    D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    context->RSSetViewports(1, &viewport);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    const char *qualifiers[] = {"centroid", "noperspective sample"};
    const char *operations[] = {
        "float4(EvaluateAttributeCentroid(v.q[index]).xy-v.q[index].xy,v.q[index].zw)",
        "EvaluateAttributeAtSample(v.q[index],control.x)",
        "EvaluateAttributeSnapped(v.q[index],control.yz)"};
    // WARP's pull evaluator disagrees with signed offsets, nonuniform W and
    // multisample locations; those use analytic native and diskless checks.
    for (UINT samples = 1; samples <= (warp ? 1u : 4u); samples *= 4) {
        D3D11_TEXTURE2D_DESC desc = {};
        desc.Width = desc.Height = 4;
        desc.MipLevels = desc.ArraySize = 1;
        desc.Format = DXGI_FORMAT_R32_FLOAT;
        desc.SampleDesc.Count = samples;
        desc.SampleDesc.Quality =
            samples > 1 ? D3D11_STANDARD_MULTISAMPLE_PATTERN : 0;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET;
        ID3D11Texture2D *target = nullptr, *resolved = nullptr,
                        *staging = nullptr;
        ID3D11RenderTargetView *output = nullptr;
        require(device->CreateTexture2D(&desc, nullptr, &target));
        require(device->CreateRenderTargetView(target, nullptr, &output));
        desc.SampleDesc.Count = 1;
        desc.SampleDesc.Quality = 0;
        desc.BindFlags = 0;
        require(device->CreateTexture2D(&desc, nullptr, &resolved));
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(device->CreateTexture2D(&desc, nullptr, &staging));
        context->OMSetRenderTargets(1, &output, nullptr);
        for (UINT mode = 0; mode < ARRAYSIZE(qualifiers); mode++) {
            for (UINT operation = 0; operation < ARRAYSIZE(operations);
                 operation++) {
                char source[1024];
                wsprintfA(
                    source,
                    "cbuffer C{int4 control;};struct V{float4 p:SV_Position;"
                    "%s float4 q[2]:TEXCOORD0;};"
                    "float ps(V v):SV_Target{uint index=uint(v.p.x)&1;return dot(%s,float4(1,2,4,8));}",
                    (mode == 1 && operation == 0) ? "noperspective centroid"
                                                  : qualifiers[mode],
                    operations[operation]);
                ID3DBlob *code =
                    compile_shader(source, lstrlenA(source), "ps", "ps_5_0");
                ID3D11PixelShader *pixel = nullptr;
                HRESULT result = device->CreatePixelShader(
                    code->GetBufferPointer(), code->GetBufferSize(), nullptr,
                    &pixel);
                if (FAILED(result)) {
                    sm5_disassemble(code);
                }
                require(result);
                context->PSSetShader(pixel, nullptr, 0);
                for (UINT sample = 0; sample < (operation == 1 ? samples : 1);
                     sample++) {
                    // WARP's snapped X offset uses unsigned low bits and center
                    // 1/w. Keep its comparison on the Y axis; native also
                    // checks negative X.
                    UINT controls[4] = {sample, warp ? 0u : UINT(-8), 7,
                                        warp ? 0u : 1u};
                    context->UpdateSubresource(constants, 0, nullptr, controls,
                                               0, 0);
                    context->Draw(3, 0);
                    if (samples > 1) {
                        context->ResolveSubresource(resolved, 0, target, 0,
                                                    desc.Format);
                        context->CopyResource(staging, resolved);
                    } else {
                        context->CopyResource(staging, target);
                    }
                    D3D11_MAPPED_SUBRESOURCE map = {};
                    require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
                    static const float positions[4][2] = {{-.125f, -.375f},
                                                          {.375f, -.125f},
                                                          {-.375f, .125f},
                                                          {.125f, .375f}};
                    for (UINT y = 0; y < 4; y++) {
                        auto *row = reinterpret_cast<const float *>(
                            static_cast<const BYTE *>(map.pData) +
                            y * map.RowPitch);
                        for (UINT x = 0; x < 4; x++) {
                            float dx = operation == 2 ? (warp ? 0.f : -.5f)
                                       : operation == 1 && samples == 4
                                           ? positions[sample][0]
                                           : 0;
                            float dy = operation == 2 ? .4375f
                                       : operation == 1 && samples == 4
                                           ? positions[sample][1]
                                           : 0;
                            float u = (x + .5f + dx) / 4,
                                  v = (y + .5f + dy) / 4;
                            float expected[4] = {
                                operation == 0       ? 0
                                : mode == 0 && !warp ? u / (3 - u)
                                                     : u,
                                operation == 0       ? 0
                                : mode == 0 && !warp ? 3 * v / (3 - u)
                                                     : v,
                                30.f + (x & 1), 1};
                            float expectedValue =
                                expected[0] + 2 * expected[1] +
                                4 * expected[2] + 8 * expected[3];
                            float difference = row[x] - expectedValue;
                            if (!(difference >= -.0001f &&
                                  difference <= .0001f)) {
                                UINT bits;
                                memcpy(&bits, &row[x], 4);
                                record("sm5-eval-pixel", mode * 10 + operation,
                                       y * 4 + x, bits, E_FAIL);
                                sm5_disassemble(code);
                                require(E_FAIL);
                            }
                        }
                    }
                    context->Unmap(staging, 0);
                }
                code->Release();
                pixel->Release();
                record("sm5-evaluation", mode * 10 + operation, samples, warp,
                       S_OK);
            }
        }
        context->OMSetRenderTargets(0, nullptr, nullptr);
        output->Release();
        target->Release();
        resolved->Release();
        staging->Release();
    }
    context->ClearState();
    rasterizer->Release();
    constants->Release();
    vertex->Release();
}

static void sm5_linkage_shaders(ID3D11Device *device, const char *source,
                                SIZE_T bytes, ID3D11ClassLinkage **linkage,
                                ID3D11PixelShader **pixel,
                                ID3D11ComputeShader **compute)
{
    require(device->CreateClassLinkage(linkage));
    ID3DBlob *code = compile_shader(source, bytes, "ps", "ps_5_0");
    HRESULT result = device->CreatePixelShader(
        code->GetBufferPointer(), code->GetBufferSize(), *linkage, pixel);
    if (FAILED(result)) {
        sm5_disassemble(code);
    }
    require(result);
    code->Release();
    code = compile_shader(source, bytes, "cs", "cs_5_0");
    result = device->CreateComputeShader(
        code->GetBufferPointer(), code->GetBufferSize(), *linkage, compute);
    if (FAILED(result)) {
        sm5_disassemble(code);
    }
    require(result);
    code->Release();
}

static void sm5_linkage(ID3D11Device *device, ID3D11DeviceContext *context,
                        bool warp, bool cube = false)
{
    context->ClearState();
    static const char body[] =
        "interface Choice{float Value();};"
        "class First:Choice{float4 data;FIRST_TEXTURE image;SamplerState sampling;float Value(){"
        "return data.x*image.SampleLevel(sampling,FIRST_COORD,0);}};"
        "class Second:Choice{float4 pad;float4 data;Texture2DArray<float> image;SamplerState sampling;float Value(){"
        "return data.y*image.SampleLevel(sampling,float3(data.z,0.5,1),0);}};"
        "Choice choice;float ps():SV_Target{return choice.Value();}"
        "RWByteAddressBuffer output:register(u0);[numthreads(1,1,1)]"
        "void cs(){output.Store(0,asuint(choice.Value()));}";
    static const char texturePrefix[] =
        "#define FIRST_TEXTURE Texture2D<float>\n#define FIRST_COORD float2(1.25,0.5)\n";
    static const char cubePrefix[] =
        "#define FIRST_TEXTURE TextureCube<float>\n#define FIRST_COORD float3(1,0,0)\n";
    char source[sizeof(body) + sizeof(texturePrefix) + sizeof(cubePrefix)];
    const size_t prefix =
        cube ? sizeof(cubePrefix) - 1 : sizeof(texturePrefix) - 1;
    memcpy(source, cube ? cubePrefix : texturePrefix, prefix);
    memcpy(source + prefix, body, sizeof(body));
    const size_t bytes = prefix + sizeof(body) - 1;
    ID3D11ClassLinkage *linkage = nullptr;
    ID3D11ClassInstance *instances[4] = {};
    ID3D11PixelShader *pixel = nullptr;
    ID3D11ComputeShader *compute = nullptr;
    sm5_linkage_shaders(device, source, bytes, &linkage, &pixel, &compute);
    require(linkage->CreateClassInstance("First", 1, 1, 5, cube ? 15 : 1,
                                         &instances[0]));
    require(
        linkage->CreateClassInstance("Second", 13, 2, 127, 15, &instances[1]));
    require(linkage->CreateClassInstance("First", 1, 1, 5, 0, &instances[2]));
    require(
        linkage->CreateClassInstance("Second", 1, 1, 127, 15, &instances[3]));
    ID3D11Buffer *constants[2] = {};
    D3D11_BUFFER_DESC constantDesc = {};
    constantDesc.ByteWidth = 64;
    constantDesc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    constantDesc.Usage = D3D11_USAGE_IMMUTABLE;
    const float values[2][16] = {
        {0, 0, 0, 0, 1, 0, 0, 0, 0, 2, 0.25f, 0},
        {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 1.25f, 0},
    };
    for (UINT i = 0; i < 2; i++) {
        D3D11_SUBRESOURCE_DATA initial = {values[i], 0, 0};
        require(device->CreateBuffer(&constantDesc, &initial, &constants[i]));
    }
    context->PSSetConstantBuffers(1, 1, &constants[0]);
    context->PSSetConstantBuffers(13, 1, &constants[1]);
    D3D11_TEXTURE2D_DESC imageDesc = {};
    imageDesc.Width = 2;
    imageDesc.Height = imageDesc.MipLevels = imageDesc.ArraySize =
        imageDesc.SampleDesc.Count = 1;
    imageDesc.Format = DXGI_FORMAT_R32_FLOAT;
    imageDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    imageDesc.Usage = D3D11_USAGE_IMMUTABLE;
    const float texels[2] = {1, 7};
    D3D11_SUBRESOURCE_DATA imageData = {texels, sizeof(texels), 0};
    ID3D11Texture2D *image = nullptr;
    ID3D11ShaderResourceView *resource = nullptr;
    const float cubeBase[4] = {99, 99, 99, 99}, cubeMip = 1;
    D3D11_SUBRESOURCE_DATA cubeData[12] = {};
    D3D11_SHADER_RESOURCE_VIEW_DESC cubeView = {};
    if (cube) {
        imageDesc.Height = imageDesc.MipLevels = 2;
        imageDesc.ArraySize = 6;
        imageDesc.MiscFlags = D3D11_RESOURCE_MISC_TEXTURECUBE;
        for (UINT face = 0; face < 6; face++) {
            cubeData[2 * face] = {cubeBase, 8, 0};
            cubeData[2 * face + 1] = {&cubeMip, 4, 0};
        }
        cubeView.Format = imageDesc.Format;
        cubeView.ViewDimension = D3D11_SRV_DIMENSION_TEXTURECUBE;
        cubeView.TextureCube.MostDetailedMip = cubeView.TextureCube.MipLevels =
            1;
    }
    require(device->CreateTexture2D(&imageDesc, cube ? cubeData : &imageData,
                                    &image));
    require(device->CreateShaderResourceView(image, cube ? &cubeView : nullptr,
                                             &resource));
    imageDesc.Height = imageDesc.MipLevels = 1;
    imageDesc.MiscFlags = 0;
    imageDesc.ArraySize = 2;
    const float arrayTexels[4] = {13, 17, 5, 11};
    D3D11_SUBRESOURCE_DATA arrayData[2] = {{arrayTexels, 8, 0},
                                           {arrayTexels + 2, 8, 0}};
    ID3D11Texture2D *arrayImage = nullptr;
    ID3D11ShaderResourceView *arrayResource = nullptr;
    require(device->CreateTexture2D(&imageDesc, arrayData, &arrayImage));
    require(
        device->CreateShaderResourceView(arrayImage, nullptr, &arrayResource));
    ID3D11SamplerState *samplers[2] = {};
    D3D11_SAMPLER_DESC sampling = {};
    sampling.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    sampling.AddressU = sampling.AddressV = sampling.AddressW =
        D3D11_TEXTURE_ADDRESS_WRAP;
    sampling.ComparisonFunc = D3D11_COMPARISON_ALWAYS;
    sampling.MaxAnisotropy = 1;
    sampling.MaxAnisotropy = 1;
    sampling.ComparisonFunc = D3D11_COMPARISON_NEVER;
    sampling.MaxLOD = D3D11_FLOAT32_MAX;
    require(device->CreateSamplerState(&sampling, &samplers[0]));
    sampling.AddressU = sampling.AddressV = sampling.AddressW =
        D3D11_TEXTURE_ADDRESS_BORDER;
    sampling.BorderColor[0] = 3;
    require(device->CreateSamplerState(&sampling, &samplers[1]));
    context->PSSetShaderResources(5, 1, &resource);
    context->PSSetShaderResources(127, 1, &arrayResource);
    context->PSSetSamplers(1, 1, &samplers[0]);
    context->PSSetSamplers(15, 1, &samplers[1]);
    const float expected[4] = {1, 6, cube ? 1.f : 7.f, 10};
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_5_0");
    auto [target, view, staging] =
        readback_target(device, 8, 4, DXGI_FORMAT_R32_FLOAT);
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = TRUE;
    ID3D11RasterizerState *rasterizer = nullptr;
    require(device->CreateRasterizerState(&raster, &rasterizer));
    context->RSSetState(rasterizer);
    context->VSSetShader(vertex, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->OMSetRenderTargets(1, &view, nullptr);
    const float zero[4] = {};
    context->ClearRenderTargetView(view, zero);
    for (UINT i = 0; i < 4; i++) {
        D3D11_VIEWPORT viewport = {float(i * 2), 0, 2, 4, 0, 1};
        context->RSSetViewports(1, &viewport);
        context->PSSetShader(pixel, &instances[i], 1);
        context->Draw(3, 0);
    }
    context->CopyResource(staging, target);
    D3D11_MAPPED_SUBRESOURCE map = {};
    require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
    for (UINT y = 0; y < 4; y++) {
        auto *row = reinterpret_cast<const float *>(
            static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
        for (UINT x = 0; x < 8; x++) {
            if (row[x] != expected[x / 2]) {
                UINT bits;
                memcpy(&bits, &row[x], 4);
                record("sm5-linkage-pixel", warp, y * 8 + x, bits, E_FAIL);
                require(E_FAIL);
            }
        }
    }
    context->Unmap(staging, 0);
    context->ClearState();
    D3D11_BUFFER_DESC buffer = {};
    buffer.ByteWidth = 16;
    buffer.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    buffer.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
    ID3D11Buffer *output = nullptr, *readback = nullptr;
    require(device->CreateBuffer(&buffer, nullptr, &output));
    buffer.BindFlags = buffer.MiscFlags = 0;
    buffer.Usage = D3D11_USAGE_STAGING;
    buffer.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateBuffer(&buffer, nullptr, &readback));
    D3D11_UNORDERED_ACCESS_VIEW_DESC raw = {};
    raw.Format = DXGI_FORMAT_R32_TYPELESS;
    raw.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    raw.Buffer.NumElements = 4;
    raw.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
    ID3D11UnorderedAccessView *uav = nullptr;
    require(device->CreateUnorderedAccessView(output, &raw, &uav));
    context->CSSetUnorderedAccessViews(0, 1, &uav, nullptr);
    context->CSSetConstantBuffers(1, 1, &constants[0]);
    context->CSSetConstantBuffers(13, 1, &constants[1]);
    context->CSSetShaderResources(5, 1, &resource);
    context->CSSetShaderResources(127, 1, &arrayResource);
    context->CSSetSamplers(1, 1, &samplers[0]);
    context->CSSetSamplers(15, 1, &samplers[1]);
    for (UINT i = 0; i < 4; i++) {
        context->CSSetShader(compute, &instances[i], 1);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readback, output);
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &map));
        require(*static_cast<const float *>(map.pData) == expected[i] ? S_OK
                                                                      : E_FAIL);
        context->Unmap(readback, 0);
    }
    context->ClearState();
    for (auto instance : instances) {
        instance->Release();
    }
    for (auto constant : constants) {
        constant->Release();
    }
    for (auto sampler : samplers) {
        sampler->Release();
    }
    resource->Release();
    image->Release();
    arrayResource->Release();
    arrayImage->Release();
    linkage->Release();
    pixel->Release();
    compute->Release();
    vertex->Release();
    view->Release();
    target->Release();
    staging->Release();
    rasterizer->Release();
    uav->Release();
    output->Release();
    readback->Release();
    record(cube ? "sm5-linkage-cube" : "sm5-linkage", warp, 4, 4, S_OK);
}

static void sm5_linkage_buffers(ID3D11Device *device,
                                ID3D11DeviceContext *context, bool warp)
{
    context->ClearState();
    // FXC rejects relative SAMPLE_INFO/POS. WARP faults on class buffer reads,
    // so its fixed-slot reads provide independent bytes for the native classes.
    static const char body[] =
        "interface Data{uint4 Value();};"
        "ByteAddressBuffer rawInfo:register(t1);"
        "StructuredBuffer<uint4> structuredInfo:register(t127);"
        "Buffer<uint4> typedInfo:register(t63);"
        "Texture2DMS<float> samples:register(t5);"
        "Texture2DMSArray<float> sampleArray:register(t126);"
        "class Raw:Data{ByteAddressBuffer b;uint4 Value(){uint n;VIEW(b,rawInfo).GetDimensions(n);"
        "return uint4(VIEW(b,rawInfo).Load3(16),n);}};"
        "class Structured:Data{StructuredBuffer<uint4> b;uint4 Value(){uint n,s;"
        "VIEW(b,structuredInfo).GetDimensions(n,s);return uint4(VIEW(b,structuredInfo)[1].xyz,n);}};"
        "class Typed:Data{Buffer<uint4> b;uint4 Value(){uint n;VIEW(b,typedInfo).GetDimensions(n);"
        "return uint4(VIEW(b,typedInfo).Load(1).xyz,n);}};"
        "class Samples:Data{Texture2DMS<float> b;uint4 Value(){uint w,h,n;"
        "samples.GetDimensions(w,h,n);float2 p=samples.GetSamplePosition(1);"
        "return uint4(uint(VIEW(b,samples).Load(int2(0,0),1)),asuint(p),n);}};"
        "class SampleArray:Data{Texture2DMSArray<float> b;uint4 Value(){uint w,h,a,n;"
        "sampleArray.GetDimensions(w,h,a,n);float2 p=sampleArray.GetSamplePosition(1);"
        "return uint4(uint(VIEW(b,sampleArray).Load(int3(0,0,1),1)),asuint(p),n);}};"
        "Data choice;uint4 ps():SV_Target{return choice.Value();}"
        "RWByteAddressBuffer output:register(u0);[numthreads(1,1,1)]"
        "void cs(){output.Store4(0,choice.Value());}";
    const char *prefix = warp ? "#define VIEW(member,fixed) fixed\n"
                              : "#define VIEW(member,fixed) member\n";
    const size_t prefixBytes = lstrlenA(prefix);
    char source[sizeof(body) + 64];
    memcpy(source, prefix, prefixBytes);
    memcpy(source + prefixBytes, body, sizeof(body));
    const size_t bytes = prefixBytes + sizeof(body) - 1;
    ID3D11ClassLinkage *linkage = nullptr;
    ID3D11PixelShader *pixel = nullptr;
    ID3D11ComputeShader *compute = nullptr;
    sm5_linkage_shaders(device, source, bytes, &linkage, &pixel, &compute);
    const char *names[] = {"Raw", "Structured", "Typed", "Samples",
                           "SampleArray"};
    const UINT slots[] = {1, 127, 63, 5, 126};
    const UINT expected[5][4] = {{7, 8, 9, 32},
                                 {7, 8, 9, 2},
                                 {7, 8, 9, 2},
                                 {7, 0x3ec00000, 0xbe000000, 4},
                                 {7, 0x3ec00000, 0xbe000000, 4}};
    ID3D11ClassInstance *instances[5] = {};
    ID3D11ShaderResourceView *resources[5] = {};
    for (UINT i = 0; i < 5; i++) {
        require(linkage->CreateClassInstance(names[i], 0, 0, slots[i], 0,
                                             &instances[i]));
        if (i < 3) {
            const UINT values[8] = {1, 2, 3, 4, 7, 8, 9, 10};
            D3D11_BUFFER_DESC desc = {};
            desc.ByteWidth = sizeof(values);
            desc.Usage = D3D11_USAGE_IMMUTABLE;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            desc.MiscFlags = i == 0 ? D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS
                             : i == 1 ? D3D11_RESOURCE_MISC_BUFFER_STRUCTURED
                                      : 0;
            desc.StructureByteStride = i == 1 ? 16 : 0;
            D3D11_SUBRESOURCE_DATA initial = {values, 0, 0};
            ID3D11Buffer *buffer = nullptr;
            require(device->CreateBuffer(&desc, &initial, &buffer));
            D3D11_SHADER_RESOURCE_VIEW_DESC view = {};
            view.Format = i == 0   ? DXGI_FORMAT_R32_TYPELESS
                          : i == 1 ? DXGI_FORMAT_UNKNOWN
                                   : DXGI_FORMAT_R32G32B32A32_UINT;
            view.ViewDimension = i == 0 ? D3D11_SRV_DIMENSION_BUFFEREX
                                        : D3D11_SRV_DIMENSION_BUFFER;
            view.BufferEx.NumElements = i == 0 ? 8 : 2;
            view.BufferEx.Flags = i == 0 ? D3D11_BUFFEREX_SRV_FLAG_RAW : 0;
            require(
                device->CreateShaderResourceView(buffer, &view, &resources[i]));
            buffer->Release();
        } else {
            D3D11_TEXTURE2D_DESC desc = {};
            desc.Width = desc.Height = desc.MipLevels = 1;
            desc.ArraySize = i == 3 ? 1 : 2;
            desc.Format = DXGI_FORMAT_R32_FLOAT;
            desc.SampleDesc.Count = 4;
            desc.SampleDesc.Quality = D3D11_STANDARD_MULTISAMPLE_PATTERN;
            desc.BindFlags =
                D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
            ID3D11Texture2D *image = nullptr;
            ID3D11RenderTargetView *view = nullptr;
            require(device->CreateTexture2D(&desc, nullptr, &image));
            require(device->CreateShaderResourceView(image, nullptr,
                                                     &resources[i]));
            require(device->CreateRenderTargetView(image, nullptr, &view));
            const float clear[4] = {7, 0, 0, 0};
            context->ClearRenderTargetView(view, clear);
            view->Release();
            image->Release();
        }
        context->PSSetShaderResources(slots[i], 1, &resources[i]);
    }
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_5_0");
    auto [target, view, staging] =
        readback_target(device, 5, 1, DXGI_FORMAT_R32G32B32A32_UINT);
    context->VSSetShader(vertex, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->OMSetRenderTargets(1, &view, nullptr);
    for (UINT i = 0; i < 5; i++) {
        D3D11_VIEWPORT viewport = {float(i), 0, 1, 1, 0, 1};
        context->RSSetViewports(1, &viewport);
        context->PSSetShader(pixel, &instances[i], 1);
        context->Draw(3, 0);
    }
    context->CopyResource(staging, target);
    D3D11_MAPPED_SUBRESOURCE map = {};
    require(context->Map(staging, 0, D3D11_MAP_READ, 0, &map));
    const auto *pixels = static_cast<const UINT *>(map.pData);
    for (UINT i = 0; i < 5; i++) {
        for (UINT lane = 0; lane < 4; lane++) {
            if (pixels[i * 4 + lane] != expected[i][lane]) {
                record("sm5-linkage-buffer-pixel", warp, i * 4 + lane,
                       pixels[i * 4 + lane], E_FAIL);
                require(E_FAIL);
            }
        }
    }
    context->Unmap(staging, 0);
    context->ClearState();
    D3D11_BUFFER_DESC buffer = {};
    buffer.ByteWidth = 16;
    buffer.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    buffer.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
    ID3D11Buffer *output = nullptr, *readback = nullptr;
    ID3D11UnorderedAccessView *uav = nullptr;
    require(device->CreateBuffer(&buffer, nullptr, &output));
    D3D11_UNORDERED_ACCESS_VIEW_DESC raw = {};
    raw.Format = DXGI_FORMAT_R32_TYPELESS;
    raw.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    raw.Buffer.NumElements = 4;
    raw.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
    require(device->CreateUnorderedAccessView(output, &raw, &uav));
    buffer.BindFlags = buffer.MiscFlags = 0;
    buffer.Usage = D3D11_USAGE_STAGING;
    buffer.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateBuffer(&buffer, nullptr, &readback));
    context->CSSetUnorderedAccessViews(0, 1, &uav, nullptr);
    for (UINT i = 0; i < 5; i++) {
        context->CSSetShaderResources(slots[i], 1, &resources[i]);
    }
    for (UINT i = 0; i < 5; i++) {
        context->CSSetShader(compute, &instances[i], 1);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readback, output);
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &map));
        const auto *words = static_cast<const UINT *>(map.pData);
        for (UINT lane = 0; lane < 4; lane++) {
            if (words[lane] != expected[i][lane]) {
                record("sm5-linkage-buffer-compute", warp, i * 4 + lane,
                       words[lane], E_FAIL);
                require(E_FAIL);
            }
        }
        context->Unmap(readback, 0);
    }
    context->ClearState();
    for (auto instance : instances) {
        instance->Release();
    }
    for (auto resource : resources) {
        resource->Release();
    }
    linkage->Release();
    pixel->Release();
    compute->Release();
    vertex->Release();
    view->Release();
    target->Release();
    staging->Release();
    output->Release();
    readback->Release();
    uav->Release();
    record("sm5-linkage-buffers", warp, 5, 5, S_OK);
}

static void sm5_tessellation(ID3D11Device *device, ID3D11DeviceContext *context,
                             bool warp, bool indirect = false)
{
    ExecutionArguments arguments;
    if (indirect) {
        arguments.create(device);
    }
    const char vertexSource[] =
        "struct C{float4 p:POSITION;};"
        "C vs(uint id:SV_VertexID){C c;c.p=float4(id,0,0,1);return c;}";
    ID3DBlob *vsCode =
        compile_shader(vertexSource, sizeof(vertexSource) - 1, "vs", "vs_5_0");
    ID3D11VertexShader *vertex = nullptr;
    require(device->CreateVertexShader(
        vsCode->GetBufferPointer(), vsCode->GetBufferSize(), nullptr, &vertex));
    vsCode->Release();
    context->VSSetShader(vertex, nullptr, 0);
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = 16;
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *constants = nullptr, *coefficients = nullptr;
    require(device->CreateBuffer(&desc, nullptr, &constants));
    context->HSSetConstantBuffers(0, 1, &constants);
    context->DSSetConstantBuffers(0, 1, &constants);
    desc.ByteWidth = 4;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    const float coefficient = .25f;
    D3D11_SUBRESOURCE_DATA data = {&coefficient, 0, 0};
    require(device->CreateBuffer(&desc, &data, &coefficients));
    D3D11_SHADER_RESOURCE_VIEW_DESC bufferView = {};
    bufferView.Format = DXGI_FORMAT_R32_FLOAT;
    bufferView.ViewDimension = D3D11_SRV_DIMENSION_BUFFER;
    bufferView.Buffer.NumElements = 1;
    ID3D11ShaderResourceView *inputs[4] = {};
    require(device->CreateShaderResourceView(coefficients, &bufferView,
                                             &inputs[0]));
    ID3D11Buffer *storage[2] = {};
    const float storageValues[4] = {.125f, 0, 0, 0};
    for (UINT kind = 0; kind < 2; kind++) {
        desc.ByteWidth = kind ? 4 : 16;
        desc.MiscFlags = kind ? D3D11_RESOURCE_MISC_BUFFER_STRUCTURED
                              : D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
        desc.StructureByteStride = kind ? 4 : 0;
        data = {storageValues, 0, 0};
        require(device->CreateBuffer(&desc, &data, &storage[kind]));
        bufferView = {};
        bufferView.Format =
            kind ? DXGI_FORMAT_UNKNOWN : DXGI_FORMAT_R32_TYPELESS;
        bufferView.ViewDimension =
            kind ? D3D11_SRV_DIMENSION_BUFFER : D3D11_SRV_DIMENSION_BUFFEREX;
        bufferView.BufferEx.NumElements = kind ? 1 : 4;
        bufferView.BufferEx.Flags = kind ? 0 : D3D11_BUFFEREX_SRV_FLAG_RAW;
        require(device->CreateShaderResourceView(storage[kind], &bufferView,
                                                 &inputs[kind + 2]));
    }
    D3D11_TEXTURE2D_DESC textureDesc = {};
    textureDesc.Width = textureDesc.Height = textureDesc.MipLevels =
        textureDesc.ArraySize = textureDesc.SampleDesc.Count = 1;
    textureDesc.Format = DXGI_FORMAT_R32_FLOAT;
    textureDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    const float texel = .125f;
    data = {&texel, 4, 4};
    ID3D11Texture2D *texture = nullptr;
    require(device->CreateTexture2D(&textureDesc, &data, &texture));
    require(device->CreateShaderResourceView(texture, nullptr, &inputs[1]));
    context->HSSetShaderResources(0, 4, inputs);
    context->DSSetShaderResources(0, 4, inputs);
    D3D11_SAMPLER_DESC samplerDesc = {};
    samplerDesc.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    samplerDesc.AddressU = samplerDesc.AddressV = samplerDesc.AddressW =
        D3D11_TEXTURE_ADDRESS_CLAMP;
    samplerDesc.MaxLOD = D3D11_FLOAT32_MAX;
    ID3D11SamplerState *sampler = nullptr;
    require(device->CreateSamplerState(&samplerDesc, &sampler));
    context->HSSetSamplers(0, 1, &sampler);
    context->DSSetSamplers(0, 1, &sampler);
    const UINT stride = 32, capacity = 2 * 24576;
    desc = {};
    desc.ByteWidth = stride * capacity;
    desc.BindFlags = D3D11_BIND_STREAM_OUTPUT;
    ID3D11Buffer *stream = nullptr, *readback = nullptr;
    require(device->CreateBuffer(&desc, nullptr, &stream));
    desc.BindFlags = 0;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(device->CreateBuffer(&desc, nullptr, &readback));
    D3D11_QUERY_DESC queryDesc = {D3D11_QUERY_SO_STATISTICS, 0};
    ID3D11Query *query = nullptr, *pipeline = nullptr;
    require(device->CreateQuery(&queryDesc, &query));
    queryDesc.Query = D3D11_QUERY_PIPELINE_STATISTICS;
    require(device->CreateQuery(&queryDesc, &pipeline));
    ID3D11ClassLinkage *linkage = nullptr;
    ID3D11ClassInstance *instances[2] = {};
    require(device->CreateClassLinkage(&linkage));
    const float classValues[4] = {.125f, .25f, 0, 0};
    desc = {};
    desc.ByteWidth = sizeof(classValues);
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    desc.Usage = D3D11_USAGE_IMMUTABLE;
    data = {classValues, 0, 0};
    ID3D11Buffer *classConstants = nullptr;
    require(device->CreateBuffer(&desc, &data, &classConstants));
    context->HSSetConstantBuffers(1, 1, &classConstants);
    context->DSSetConstantBuffers(1, 1, &classConstants);
    const char *domains[] = {"tri", "quad", "isoline"};
    const char *partitions[] = {"integer", "pow2", "fractional_odd",
                                "fractional_even"};
    UINT index = 0;
    for (UINT domain = 0; domain < 3; domain++) {
        ULONGLONG integerHash = 0;
        for (UINT variant = 0; variant < (domain == 2 ? 5u : 6u); variant++) {
            bool dynamic = domain == 0 && variant == 5;
            const char *coefficientExpression =
                domain == 1 && variant == 5
                    ? "asfloat(rawCoefficients.Load(0))+structuredCoefficients[0]"
                    : "coefficients[0]";
            UINT partition = variant < 4 ? variant : 0;
            bool point = variant == 4;
            const char *topology = point          ? "point"
                                   : domain == 2  ? "line"
                                   : variant == 5 ? "triangle_ccw"
                                                  : "triangle_cw";
            UINT points = variant == 5  ? 32
                          : domain == 0 ? 3
                          : domain == 1 ? 4
                                        : 2;
            UINT inputPoints = domain == 1 && variant == 5 ? 3 : points;
            UINT outputPoints = domain == 0 && variant == 5 ? 3 : points;
            UINT edges = domain == 0 ? 3 : domain == 1 ? 4 : 2;
            UINT inside = domain == 0 ? 1 : domain == 1 ? 2 : 0;
            char source[8192], line[1024];
            wsprintfA(
                source,
                "interface Choice{float Value();};"
                "class First:Choice{float4 values;float Value(){return values.x;}};"
                "class Second:Choice{float4 values;float Value(){return values.y;}};"
                "Choice choice;"
                "cbuffer B:register(b0){float4 controls;}"
                "Buffer<float> coefficients:register(t0);"
                "ByteAddressBuffer rawCoefficients:register(t2);"
                "StructuredBuffer<float> structuredCoefficients:register(t3);"
                "Texture2D<float> image:register(t1);SamplerState filtering:register(s0);"
                "struct C{float4 p:POSITION;};"
                "struct P{float e[%u]:SV_TessFactor;",
                edges);
            if (inside) {
                wsprintfA(line, "float i[%u]:SV_InsideTessFactor;", inside);
                lstrcatA(source, line);
            }
            wsprintfA(line,
                      "float tag:TEXCOORD0;};"
                      "P patch(InputPatch<C,%u> ip,OutputPatch<C,%u> cp){P p;",
                      inputPoints, outputPoints);
            lstrcatA(source, line);
            for (UINT edge = 0; edge < edges; edge++) {
                wsprintfA(line, "p.e[%u]=controls.x+%u.0*controls.z;", edge,
                          edge);
                lstrcatA(source, line);
            }
            for (UINT inner = 0; inner < inside; inner++) {
                wsprintfA(line, "p.i[%u]=controls.x+controls.w;", inner);
                lstrcatA(source, line);
            }
            wsprintfA(
                line,
                "p.tag=cp[%u].p.w+controls.y;return p;}"
                "[domain(\"%s\")][partitioning(\"%s\")]"
                "[outputtopology(\"%s\")][outputcontrolpoints(%u)]"
                "[patchconstantfunc(\"patch\")][maxtessfactor(64)]"
                "C hs(InputPatch<C,%u> p,uint i:SV_OutputControlPointID){"
                "C c=p[i%%%u];c.p.w=%s+image.SampleLevel(filtering,.5,0)+%s;return c;}"
                "struct V{float4 p:SV_Position;float4 uv:TEXCOORD0;float4 meta:TEXCOORD1;};"
                "[domain(\"%s\")]V ds(P pc,float%u uv:SV_DomainLocation,"
                "const OutputPatch<C,%u> cp,uint id:SV_PrimitiveID){V v;"
                "v.p=float4(uv.xy*2-1,.5,1);v.uv=float4(uv.xy,%s,id);"
                "v.meta=float4(cp[%u].p.x,pc.tag+%s+"
                "image.SampleLevel(filtering,.5,0)+%s,cp[%u].p.w,1);return v;}",
                outputPoints - 1, domains[domain], partitions[partition],
                topology, outputPoints, inputPoints, inputPoints,
                coefficientExpression, dynamic ? "choice.Value()" : "0",
                domains[domain], domain == 0 ? 3 : 2, outputPoints,
                domain == 0 ? "uv.z" : "0", outputPoints - 1,
                coefficientExpression, dynamic ? "choice.Value()" : "0",
                outputPoints - 1);
            lstrcatA(source, line);
            ID3DBlob *hsCode = compile_shader(source, lstrlenA(source), "hs",
                                              "hs_5_0"),
                     *dsCode = compile_shader(source, lstrlenA(source), "ds",
                                              "ds_5_0");
            ID3D11HullShader *hull = nullptr;
            ID3D11DomainShader *evaluation = nullptr;
            HRESULT result = device->CreateHullShader(
                hsCode->GetBufferPointer(), hsCode->GetBufferSize(),
                dynamic ? linkage : nullptr, &hull);
            if (FAILED(result)) {
                sm5_disassemble(hsCode);
            }
            require(result);
            result = device->CreateDomainShader(
                dsCode->GetBufferPointer(), dsCode->GetBufferSize(),
                dynamic ? linkage : nullptr, &evaluation);
            if (FAILED(result)) {
                sm5_disassemble(dsCode);
            }
            require(result);
            const D3D11_SO_DECLARATION_ENTRY entries[] = {
                {0, "TEXCOORD", 0, 0, 4, 0}, {0, "TEXCOORD", 1, 0, 4, 0}};
            ID3D11GeometryShader *capture = nullptr;
            require(device->CreateGeometryShaderWithStreamOutput(
                dsCode->GetBufferPointer(), dsCode->GetBufferSize(), entries,
                ARRAYSIZE(entries), &stride, 1, D3D11_SO_NO_RASTERIZED_STREAM,
                nullptr, &capture));
            if (dynamic) {
                require(linkage->CreateClassInstance("First", 1, 0, 0, 0,
                                                     &instances[0]));
                require(linkage->CreateClassInstance("Second", 1, 0, 0, 0,
                                                     &instances[1]));
            }
            context->HSSetShader(hull, dynamic ? &instances[0] : nullptr,
                                 dynamic ? 1 : 0);
            context->DSSetShader(evaluation, dynamic ? &instances[0] : nullptr,
                                 dynamic ? 1 : 0);
            context->GSSetShader(capture, nullptr, 0);
            context->IASetPrimitiveTopology(
                static_cast<D3D11_PRIMITIVE_TOPOLOGY>(
                    D3D11_PRIMITIVE_TOPOLOGY_1_CONTROL_POINT_PATCHLIST +
                    inputPoints - 1));
            UINT width = point ? 1 : domain == 2 ? 2 : 3;
            const float factors[] = {1, 2.5f, 64, 0, -1};
            UINT tests = domain == 0 && variant == 0 ? ARRAYSIZE(factors) : 3;
            for (UINT test = 0; test < tests; test++, index++) {
                record("tessellation-begin", index, domain * 10 + variant, test,
                       S_OK);
                float values[4] = {factors[test], .5f, test == 1 ? .75f : 0,
                                   test == 1 ? 1.25f : 0};
                if (dynamic) {
                    context->HSSetShader(hull, &instances[test == 1 ? 1 : 0],
                                         1);
                    context->DSSetShader(evaluation,
                                         &instances[test == 1 ? 1 : 0], 1);
                }
                float classValue = dynamic ? classValues[test == 1 ? 1 : 0] : 0;
                context->UpdateSubresource(constants, 0, nullptr, values, 0, 0);
                UINT offset = 0;
                context->SOSetTargets(1, &stream, &offset);
                context->Begin(pipeline);
                context->Begin(query);
                if (indirect) {
                    arguments.write(context, inputPoints * 2, 1, 0);
                    context->DrawInstancedIndirect(arguments.buffer, 16);
                } else {
                    context->Draw(inputPoints * 2, 0);
                }
                context->End(query);
                context->End(pipeline);
                D3D11_QUERY_DATA_SO_STATISTICS counts = {};
                context->Flush();
                ULONGLONG deadline = GetTickCount64() + 5000;
                do {
                    result = context->GetData(query, &counts, sizeof(counts),
                                              D3D11_ASYNC_GETDATA_DONOTFLUSH);
                    if (result == S_FALSE) {
                        Sleep(1);
                    }
                } while (result == S_FALSE && GetTickCount64() < deadline);
                if (result != S_OK) {
                    sm5_disassemble(hsCode);
                    sm5_disassemble(dsCode);
                }
                require(result == S_OK   ? S_OK
                        : FAILED(result) ? result
                                         : E_FAIL);
                UINT count =
                    static_cast<UINT>(counts.NumPrimitivesWritten) * width;
                D3D11_QUERY_DATA_PIPELINE_STATISTICS stages = {};
                execution_data(context, pipeline, &stages, sizeof(stages));
                require(
                    stages.IAVertices == inputPoints * 2 &&
                            stages.IAPrimitives == 2 &&
                            stages.HSInvocations == 2 &&
                            stages.CSInvocations == (indirect ? 1 : 0) &&
                            (width == 1
                                 ? stages.DSInvocations == count
                                 : (count ? stages.DSInvocations > 0 &&
                                                stages.DSInvocations <= count
                                          : stages.DSInvocations == 0))
                        ? S_OK
                        : E_FAIL);
                record("tessellation-pipeline", index, stages.HSInvocations,
                       stages.DSInvocations, S_OK);
                require(counts.PrimitivesStorageNeeded ==
                                    counts.NumPrimitivesWritten &&
                                count <= capacity &&
                                ((test < 3) == (count != 0))
                            ? S_OK
                            : E_FAIL);
                context->SOSetTargets(0, nullptr, nullptr);
                context->CopyResource(readback, stream);
                D3D11_MAPPED_SUBRESOURCE mapped = {};
                result = context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped);
                if (FAILED(result)) {
                    sm5_disassemble(hsCode);
                    sm5_disassemble(dsCode);
                }
                require(result);
                const float *vertices =
                    static_cast<const float *>(mapped.pData);
                ULONGLONG hash = 0;
                UINT perPatch[2] = {};
                for (UINT v = 0; v < count; v++) {
                    const float *value = vertices + v * 8;
                    UINT patch = static_cast<UINT>(value[3]);
                    require(patch < 2 && value[3] == patch ? S_OK : E_FAIL);
                    perPatch[patch]++;
                    for (UINT axis = 0; axis < 3; axis++) {
                        require(value[axis] >= 0 && value[axis] <= 1 ? S_OK
                                                                     : E_FAIL);
                    }
                    require((domain != 0 ||
                             (value[0] + value[1] + value[2] > .99999f &&
                              value[0] + value[1] + value[2] < 1.00001f)) &&
                                    value[4] ==
                                        inputPoints * patch +
                                            (outputPoints - 1) % inputPoints &&
                                    value[5] == 1.25f + classValue * 2 &&
                                    value[6] == .375f + classValue &&
                                    value[7] == 1
                                ? S_OK
                                : E_FAIL);
                    // The fixed tessellator uses 16-bit fractional domain
                    // coordinates.
                    ULONGLONG key = static_cast<UINT>(value[0] * 65536 + .5f) |
                                    (static_cast<ULONGLONG>(static_cast<UINT>(
                                         value[1] * 65536 + .5f))
                                     << 17) |
                                    (static_cast<ULONGLONG>(patch) << 34);
                    key = (key ^ (key >> 30)) * 0xbf58476d1ce4e5b9ULL;
                    key = (key ^ (key >> 27)) * 0x94d049bb133111ebULL;
                    hash += key ^ (key >> 31);
                }
                if (width == 3) {
                    for (UINT v = 0; v < count; v += 3) {
                        const float *a = vertices + v * 8, *b = a + 8,
                                    *c = b + 8;
                        float area = (b[0] - a[0]) * (c[1] - a[1]) -
                                     (b[1] - a[1]) * (c[0] - a[0]);
                        require(area == 0 || (area > 0) == (variant != 5)
                                    ? S_OK
                                    : E_FAIL);
                    }
                }
                context->Unmap(readback, 0);
                require(perPatch[0] == perPatch[1] ? S_OK : E_FAIL);
                // The hull shader passes the fractional factors through.
                // Integer and pow2 must therefore produce the same points.
                if (test == 1 && variant == 0) {
                    integerHash = hash;
                } else if (test == 1 && variant == 1) {
                    require(hash == integerHash ? S_OK : E_FAIL);
                }
                record("tessellation-data", index, count,
                       static_cast<long long>(hash), S_OK);
            }
            context->HSSetShader(nullptr, nullptr, 0);
            context->DSSetShader(nullptr, nullptr, 0);
            context->GSSetShader(nullptr, nullptr, 0);
            if (dynamic) {
                instances[0]->Release();
                instances[1]->Release();
            }
            capture->Release();
            evaluation->Release();
            hull->Release();
            dsCode->Release();
            hsCode->Release();
        }
    }
    context->ClearState();
    if (indirect) {
        arguments.release();
    }
    query->Release();
    pipeline->Release();
    readback->Release();
    stream->Release();
    sampler->Release();
    inputs[1]->Release();
    inputs[0]->Release();
    texture->Release();
    coefficients->Release();
    constants->Release();
    vertex->Release();
    for (UINT i = 0; i < 2; i++) {
        inputs[i + 2]->Release();
        storage[i]->Release();
    }
    classConstants->Release();
    linkage->Release();
    record("tessellation-complete", warp, index, 0, S_OK);
}

static void sm5_format_support(ID3D11Device *device, bool warp)
{
    bool valid = true;
    for (const auto &expected : graphics_formats::fl11Formats) {
        UINT support = 0;
        HRESULT result = device->CheckFormatSupport(expected.format, &support);
        if (!expected.mandatory && (FAILED(result) || !support)) {
            continue;
        }
        D3D11_FEATURE_DATA_FORMAT_SUPPORT2 support2 = {expected.format, 0};
        HRESULT result2 = device->CheckFeatureSupport(
            D3D11_FEATURE_FORMAT_SUPPORT2, &support2, sizeof(support2));
        UINT missing = expected.required & ~support,
             forbidden = expected.disallowed & support;
        // SHAREABLE was added in D3D11.2; this driver uses the D3D11.1 DDI.
        // The table describes hardware support, including newer API queries.
        UINT required2 = expected.required2 & ~D3D11_FORMAT_SUPPORT2_SHAREABLE;
        UINT missing2 = required2 & ~support2.OutFormatSupport2,
             forbidden2 = expected.disallowed2 & support2.OutFormatSupport2;
        record("fl11-format", expected.format, support,
               support2.OutFormatSupport2, result);
        if (FAILED(result) || (FAILED(result2) && required2) || missing ||
            forbidden || missing2 || forbidden2) {
            record("fl11-format-missing", expected.format, missing, missing2,
                   E_FAIL);
            record("fl11-format-disallowed", expected.format, forbidden,
                   forbidden2, E_FAIL);
            valid = false;
        }
        for (UINT samples = 4; samples <= 8; samples *= 2) {
            if (!(expected.samples & (1u << samples))) {
                continue;
            }
            UINT quality = 0;
            HRESULT status = device->CheckMultisampleQualityLevels(
                expected.format, samples, &quality);
            record("fl11-format-samples", expected.format, samples, quality,
                   status);
            valid &= SUCCEEDED(status) && quality != 0;
        }
    }
    record("fl11-format-complete", warp,
           ARRAYSIZE(graphics_formats::fl11Formats), valid,
           valid ? S_OK : E_FAIL);
    require(valid ? S_OK : E_FAIL);
}

static void sm5_bptc(ID3D11Device *device, ID3D11DeviceContext *context,
                     bool warp)
{
    const char source[] =
        "Texture2D<float4> t:register(t0);SamplerState s:register(s0);"
        "float4 ps(float4 p:SV_Position):SV_Target{uint w,h;t.GetDimensions(w,h);"
        "uint op=(uint)p.x%3;if(op==0)return t.Load(int3(p.xy,0));"
        "if(op==1)return t.SampleLevel(s,p.xy/float2(w,h),0);return t.Gather(s,p.xy/float2(w,h));}";
    ID3D11PixelShader *pixel =
        pixel_shader(device, source, sizeof(source) - 1, "ps", "ps_5_0");
    ID3D11VertexShader *vertex = sm41_triangle(device, "vs_5_0");
    D3D11_SAMPLER_DESC samplerDesc = {};
    samplerDesc.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    samplerDesc.AddressU = samplerDesc.AddressV = samplerDesc.AddressW =
        D3D11_TEXTURE_ADDRESS_CLAMP;
    samplerDesc.MaxLOD = D3D11_FLOAT32_MAX;
    ID3D11SamplerState *sampler = nullptr;
    require(device->CreateSamplerState(&samplerDesc, &sampler));
    const DXGI_FORMAT formats[] = {DXGI_FORMAT_BC6H_UF16, DXGI_FORMAT_BC6H_SF16,
                                   DXGI_FORMAT_BC7_UNORM,
                                   DXGI_FORMAT_BC7_UNORM_SRGB};
    const BYTE modes[] = {0, 1, 2, 6, 10, 14, 18, 22, 26, 30, 3, 7, 11, 15};
    for (UINT test = 0; test < ARRAYSIZE(formats); test++) {
        UINT blocks = test < 2 ? ARRAYSIZE(modes) : 8, width = blocks * 4;
        BYTE data[14 * 16];
        for (UINT i = 0; i < blocks * 16; i++) {
            data[i] = static_cast<BYTE>(i * 73 + 19);
        }
        for (UINT block = 0; block < blocks; block++) {
            UINT mask =
                test < 2 ? (block < 2 ? 3 : 31) : ((1u << (block + 1)) - 1);
            data[block * 16] =
                static_cast<BYTE>((data[block * 16] & ~mask) |
                                  (test < 2 ? modes[block] : 1u << block));
        }
        D3D11_TEXTURE2D_DESC image = {};
        image.Width = width;
        image.Height = 4;
        image.MipLevels = image.ArraySize = image.SampleDesc.Count = 1;
        image.Format = formats[test];
        image.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        D3D11_SUBRESOURCE_DATA initial = {data, blocks * 16, blocks * 16};
        ID3D11Texture2D *input = nullptr;
        ID3D11ShaderResourceView *view = nullptr;
        require(device->CreateTexture2D(&image, &initial, &input));
        require(device->CreateShaderResourceView(input, nullptr, &view));
        auto [target, output, readback] =
            readback_target(device, width, 4, DXGI_FORMAT_R32G32B32A32_FLOAT);
        context->VSSetShader(vertex, nullptr, 0);
        context->PSSetShader(pixel, nullptr, 0);
        context->PSSetSamplers(0, 1, &sampler);
        context->PSSetShaderResources(0, 1, &view);
        context->OMSetRenderTargets(1, &output, nullptr);
        context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        D3D11_VIEWPORT viewport = {0, 0, static_cast<float>(width), 4, 0, 1};
        context->RSSetViewports(1, &viewport);
        context->Draw(3, 0);
        context->CopyResource(readback, target);
        D3D11_MAPPED_SUBRESOURCE mapped = {};
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
        for (UINT y = 0; y < 4; y++) {
            for (UINT x = 0; x < width; x++) {
                UINT bits[4];
                memcpy(bits,
                       static_cast<const BYTE *>(mapped.pData) +
                           y * mapped.RowPitch + x * 16,
                       16);
                record("bptc-data", test * 224 + y * width + x,
                       static_cast<long long>(
                           static_cast<ULONGLONG>(bits[0]) |
                           (static_cast<ULONGLONG>(bits[1]) << 32)),
                       static_cast<long long>(
                           static_cast<ULONGLONG>(bits[2]) |
                           (static_cast<ULONGLONG>(bits[3]) << 32)),
                       S_OK);
            }
        }
        context->Unmap(readback, 0);
        context->ClearState();
        view->Release();
        input->Release();
        output->Release();
        target->Release();
        readback->Release();
        record("bptc-format", test, warp, formats[test], S_OK);
    }
    sampler->Release();
    pixel->Release();
    vertex->Release();
    record("bptc-complete", warp, 4, 14, S_OK);
}

static void sm5_tessellation_indexing(ID3D11Device *device,
                                      ID3D11DeviceContext *context, bool warp)
{
    const UINT members = warp ? 15 : 31;
    const char shaderSource[] =
        "cbuffer B:register(b0){uint4 index;}"
        "struct C{float4 p:SV_Position;float4 a[%u]:TEXCOORD0;};"
        "C vs(uint id:SV_VertexID){C c;c.p=float4(id,0,0,1);"
        "[unroll]for(uint j=0;j<%u;j++)c.a[j]=float4(j+1,j+2,j+3,64*id)/64;return c;}"
        "struct P{float e[3]:SV_TessFactor;float i:SV_InsideTessFactor;"
        "float4 a[2]:TEXCOORD0;};"
        "P patch(InputPatch<C,3> ip,OutputPatch<C,3> cp){P p;"
        "p.e[0]=p.e[1]=p.e[2]=p.i=1;"
        "p.a[0]=cp[index.y].a[index.x];p.a[1]=cp[(index.y+1)%%3].a[index.x];return p;}"
        "[domain(\"tri\")][partitioning(\"integer\")]"
        "[outputtopology(\"triangle_cw\")][outputcontrolpoints(3)]"
        "[patchconstantfunc(\"patch\")][maxtessfactor(64)]"
        "C hs(InputPatch<C,3> p,uint i:SV_OutputControlPointID){float4 a[%u];"
        "[loop]for(uint j=0;j<%u;j++)a[j]=p[i].a[j];C c;c.p=p[i].p;"
        "[unroll]for(uint j=0;j<%u;j++)c.a[j]=a[j];return c;}"
        "[domain(\"tri\")]C ds(P pc,float3 uv:SV_DomainLocation,const OutputPatch<C,3> cp){"
        "C c;c.p=float4(uv.xy*2-1,.5,1);"
        "float4 value=(cp[index.y].a[index.x]+pc.a[index.z])*.5;"
        "[unroll]for(uint j=0;j<%u;j++)c.a[j]=j==index.w?value:0;return c;}";
    char source[4096];
    wsprintfA(source, shaderSource, members, members, members, members, members,
              members);
    ID3DBlob *vsCode = compile_shader(source, lstrlenA(source), "vs", "vs_5_0"),
             *hsCode = compile_shader(source, lstrlenA(source), "hs", "hs_5_0"),
             *dsCode = compile_shader(source, lstrlenA(source), "ds", "ds_5_0");
    ID3D11VertexShader *vertex = nullptr;
    ID3D11HullShader *hull = nullptr;
    ID3D11DomainShader *domain = nullptr;
    ID3D11GeometryShader *capture = nullptr;
    require(device->CreateVertexShader(
        vsCode->GetBufferPointer(), vsCode->GetBufferSize(), nullptr, &vertex));
    require(device->CreateHullShader(hsCode->GetBufferPointer(),
                                     hsCode->GetBufferSize(), nullptr, &hull));
    require(device->CreateDomainShader(
        dsCode->GetBufferPointer(), dsCode->GetBufferSize(), nullptr, &domain));
    const D3D11_SO_DECLARATION_ENTRY entry = {0, "TEXCOORD", members - 1,
                                              0, 4,          0};
    const UINT stride = 16;
    require(device->CreateGeometryShaderWithStreamOutput(
        dsCode->GetBufferPointer(), dsCode->GetBufferSize(), &entry, 1, &stride,
        1, D3D11_SO_NO_RASTERIZED_STREAM, nullptr, &capture));
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = 16;
    desc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *constants = nullptr, *stream = nullptr, *readback = nullptr;
    require(device->CreateBuffer(&desc, nullptr, &constants));
    execution_buffer_pair(device, 48, D3D11_BIND_STREAM_OUTPUT, 0, nullptr,
                          &stream, &readback);
    D3D11_QUERY_DESC queryDesc = {D3D11_QUERY_SO_STATISTICS, 0};
    ID3D11Query *query = nullptr;
    require(device->CreateQuery(&queryDesc, &query));
    context->VSSetShader(vertex, nullptr, 0);
    context->HSSetShader(hull, nullptr, 0);
    context->DSSetShader(domain, nullptr, 0);
    context->GSSetShader(capture, nullptr, 0);
    context->HSSetConstantBuffers(0, 1, &constants);
    context->DSSetConstantBuffers(0, 1, &constants);
    context->IASetPrimitiveTopology(
        D3D11_PRIMITIVE_TOPOLOGY_3_CONTROL_POINT_PATCHLIST);
    for (UINT selected = 0; selected < 2; selected++) {
        const UINT indices[] = {members - 1, 1, selected, members - 1};
        context->UpdateSubresource(constants, 0, nullptr, indices, 0, 0);
        UINT offset = 0;
        context->SOSetTargets(1, &stream, &offset);
        context->Begin(query);
        context->Draw(3, 0);
        context->End(query);
        D3D11_QUERY_DATA_SO_STATISTICS counts = {};
        execution_data(context, query, &counts, sizeof(counts));
        require(counts.NumPrimitivesWritten == 1 &&
                        counts.PrimitivesStorageNeeded == 1
                    ? S_OK
                    : E_FAIL);
        context->SOSetTargets(0, nullptr, nullptr);
        context->CopyResource(readback, stream);
        D3D11_MAPPED_SUBRESOURCE mapped = {};
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
        const float *values = static_cast<const float *>(mapped.pData);
        for (UINT point = 0; point < 3; point++) {
            const float expected[] = {members / 64.f, (members + 1) / 64.f,
                                      (members + 2) / 64.f,
                                      selected ? 1.5f : 1.f};
            for (UINT lane = 0; lane < 4; lane++) {
                if (values[point * 4 + lane] != expected[lane]) {
                    record("sm5-tessellation-index-mismatch", point, lane,
                           selected, E_FAIL);
                    sm5_disassemble(hsCode);
                    sm5_disassemble(dsCode);
                }
                require(values[point * 4 + lane] == expected[lane] ? S_OK
                                                                   : E_FAIL);
            }
        }
        context->Unmap(readback, 0);
    }
    context->ClearState();
    query->Release();
    readback->Release();
    stream->Release();
    constants->Release();
    capture->Release();
    domain->Release();
    hull->Release();
    vertex->Release();
    dsCode->Release();
    hsCode->Release();
    vsCode->Release();
    record("sm5-tessellation-indexing", warp, members + 1, members, S_OK);
}

static void sm5_resource_limits(ID3D11Device *device,
                                ID3D11DeviceContext *context, bool warp)
{
    struct LimitCase {
        UINT kind, width, height, depth, layers, levels;
        const char *type, *dimensions, *first, *last;
    };
    const LimitCase cases[] = {
        {0, 16384, 1, 1, 1, 15, "Texture1D", "w,m", "int2(w-1,0)",
         "int2(0,m-1)"},
        {1, 1, 16384, 1, 1, 15, "Texture2D", "w,h,m", "int3(w-1,h-1,0)",
         "int3(0,0,m-1)"},
        {0, 1, 1, 1, 2048, 1, "Texture1DArray", "w,d,m", "int3(w-1,d-1,0)",
         "int3(0,d-1,m-1)"},
        {1, 1, 1, 1, 2048, 1, "Texture2DArray", "w,h,d,m",
         "int4(w-1,h-1,d-1,0)", "int4(0,0,d-1,m-1)"},
        {2, 1, 1, 1, 2046, 1, "TextureCubeArray", "w,h,d,m", "", ""},
        {3, 2048, 1, 1, 1, 1, "Texture3D", "w,h,d,m", "int4(w-1,h-1,d-1,0)",
         "int4(0,0,0,m-1)"},
        {3, 1, 2048, 1, 1, 1, "Texture3D", "w,h,d,m", "int4(w-1,h-1,d-1,0)",
         "int4(0,0,0,m-1)"},
        {3, 1, 1, 2048, 1, 1, "Texture3D", "w,h,d,m", "int4(w-1,h-1,d-1,0)",
         "int4(0,0,0,m-1)"},
    };
    ID3D11Buffer *result = nullptr, *readback = nullptr;
    execution_buffer_pair(device, 32, D3D11_BIND_UNORDERED_ACCESS,
                          D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS, nullptr,
                          &result, &readback);
    D3D11_UNORDERED_ACCESS_VIEW_DESC raw = {};
    raw.Format = DXGI_FORMAT_R32_TYPELESS;
    raw.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
    raw.Buffer.NumElements = 8;
    raw.Buffer.Flags = D3D11_BUFFER_UAV_FLAG_RAW;
    ID3D11UnorderedAccessView *output = nullptr;
    require(device->CreateUnorderedAccessView(result, &raw, &output));
    D3D11_SAMPLER_DESC sampling = {};
    sampling.Filter = D3D11_FILTER_MIN_MAG_MIP_POINT;
    sampling.AddressU = sampling.AddressV = sampling.AddressW =
        D3D11_TEXTURE_ADDRESS_CLAMP;
    sampling.MaxAnisotropy = 1;
    sampling.ComparisonFunc = D3D11_COMPARISON_NEVER;
    sampling.MaxLOD = D3D11_FLOAT32_MAX;
    ID3D11SamplerState *sampler = nullptr;
    require(device->CreateSamplerState(&sampling, &sampler));
    for (UINT test = 0; test < ARRAYSIZE(cases); test++) {
        const auto &shape = cases[test];
        ID3D11Resource *image = nullptr;
        if (shape.kind == 0) {
            D3D11_TEXTURE1D_DESC desc = {};
            desc.Width = shape.width;
            desc.MipLevels = shape.levels;
            desc.ArraySize = shape.layers;
            desc.Format = DXGI_FORMAT_R32_FLOAT;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            ID3D11Texture1D *texture = nullptr;
            require(device->CreateTexture1D(&desc, nullptr, &texture));
            image = texture;
            if (test == 0) {
                desc.Width++;
                texture = nullptr;
                HRESULT rejected =
                    device->CreateTexture1D(&desc, nullptr, &texture);
                record("sm5-resource-invalid", test, desc.Width, desc.MipLevels,
                       rejected);
                require(rejected == E_INVALIDARG && !texture ? S_OK : E_FAIL);
                desc.Width--;
                desc.MipLevels++;
                rejected = device->CreateTexture1D(&desc, nullptr, &texture);
                record("sm5-resource-invalid", test, desc.Width, desc.MipLevels,
                       rejected);
                require(rejected == E_INVALIDARG && !texture ? S_OK : E_FAIL);
            }
        } else if (shape.kind < 3) {
            D3D11_TEXTURE2D_DESC desc = {};
            desc.Width = shape.width;
            desc.Height = shape.height;
            desc.MipLevels = shape.levels;
            desc.ArraySize = shape.layers;
            desc.SampleDesc.Count = 1;
            desc.Format = DXGI_FORMAT_R32_FLOAT;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            desc.MiscFlags =
                shape.kind == 2 ? D3D11_RESOURCE_MISC_TEXTURECUBE : 0;
            ID3D11Texture2D *texture = nullptr;
            require(device->CreateTexture2D(&desc, nullptr, &texture));
            image = texture;
            if (test == 3) {
                desc.ArraySize++;
                texture = nullptr;
                HRESULT rejected =
                    device->CreateTexture2D(&desc, nullptr, &texture);
                record("sm5-resource-invalid", test, desc.ArraySize, 0,
                       rejected);
                require(rejected == E_INVALIDARG && !texture ? S_OK : E_FAIL);
            }
        } else {
            D3D11_TEXTURE3D_DESC desc = {};
            desc.Width = shape.width;
            desc.Height = shape.height;
            desc.Depth = shape.depth;
            desc.MipLevels = shape.levels;
            desc.Format = DXGI_FORMAT_R32_FLOAT;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            ID3D11Texture3D *texture = nullptr;
            require(device->CreateTexture3D(&desc, nullptr, &texture));
            image = texture;
            desc.Width = 2049;
            texture = nullptr;
            HRESULT rejected =
                device->CreateTexture3D(&desc, nullptr, &texture);
            record("sm5-resource-invalid", test, desc.Width, 0, rejected);
            require(rejected == E_INVALIDARG && !texture ? S_OK : E_FAIL);
        }
        ID3D11ShaderResourceView *input = nullptr;
        require(device->CreateShaderResourceView(image, nullptr, &input));
        UINT base = (shape.layers - 1) * shape.levels;
        D3D11_BOX box = {shape.width - 1, shape.height - 1, shape.depth - 1,
                         shape.width,     shape.height,     shape.depth};
        float values[] = {.25f + test / 32.f, .75f};
        context->UpdateSubresource(image, base, &box, &values[0], 4, 4);
        if (shape.levels > 1) {
            box = {0, 0, 0, 1, 1, 1};
            context->UpdateSubresource(image, base + shape.levels - 1, &box,
                                       &values[1], 4, 4);
        }
        char loads[384], source[1536];
        if (shape.kind == 2) {
            lstrcpyA(
                loads,
                "float a=image.SampleLevel(s,float4(0,0,-1,d-1),0);float b=a;");
        } else {
            wsprintfA(loads,
                      "float a=image.Load(%s);float b=m==1?a:image.Load(%s);",
                      shape.first, shape.last);
        }
        int bytes = wsprintfA(
            source,
            "%s<float> image:register(t0);SamplerState s:register(s0);"
            "RWByteAddressBuffer output:register(u0);[numthreads(1,1,1)]void cs(){"
            "uint w=1,h=1,d=1,m=0;image.GetDimensions(0,%s);%s"
            "output.Store4(0,uint4(w,h,d,m));output.Store2(16,asuint(float2(a,b)));}",
            shape.type, shape.dimensions, loads);
        ID3DBlob *code = compile_shader(source, bytes, "cs", "cs_5_0");
        ID3D11ComputeShader *compute = nullptr;
        require(device->CreateComputeShader(code->GetBufferPointer(),
                                            code->GetBufferSize(), nullptr,
                                            &compute));
        code->Release();
        context->CSSetShader(compute, nullptr, 0);
        context->CSSetShaderResources(0, 1, &input);
        context->CSSetSamplers(0, 1, &sampler);
        context->CSSetUnorderedAccessViews(0, 1, &output, nullptr);
        context->Dispatch(1, 1, 1);
        context->CopyResource(readback, result);
        D3D11_MAPPED_SUBRESOURCE mapped = {};
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
        const auto *words = static_cast<const UINT *>(mapped.pData);
        UINT extent = shape.kind == 2    ? shape.layers / 6
                      : shape.layers > 1 ? shape.layers
                                         : shape.depth;
        UINT expected[6] = {
            shape.width, shape.height, extent, shape.levels, 0, 0};
        memcpy(expected + 4, &values[0], 4);
        memcpy(expected + 5, &values[shape.levels > 1], 4);
        for (UINT i = 0; i < ARRAYSIZE(expected); i++) {
            record("sm5-resource-limit", test * 6 + i, words[i], expected[i],
                   S_OK);
            require(words[i] == expected[i] ? S_OK : E_FAIL);
        }
        context->Unmap(readback, 0);
        context->ClearState();
        compute->Release();
        input->Release();
        image->Release();
    }
    ID3D11Buffer *rendered = nullptr, *unused = nullptr;
    execution_buffer_pair(device, D3D11_REQ_RENDER_TO_BUFFER_WINDOW_WIDTH * 4,
                          D3D11_BIND_RENDER_TARGET, 0, nullptr, &rendered,
                          &unused);
    unused->Release();
    D3D11_RENDER_TARGET_VIEW_DESC targetView = {};
    targetView.Format = DXGI_FORMAT_R32_UINT;
    targetView.ViewDimension = D3D11_RTV_DIMENSION_BUFFER;
    targetView.Buffer.NumElements = D3D11_REQ_RENDER_TO_BUFFER_WINDOW_WIDTH;
    ID3D11RenderTargetView *target = nullptr;
    require(device->CreateRenderTargetView(rendered, &targetView, &target));
    char source[512];
    lstrcpyA(source, sm41Triangle);
    lstrcatA(source, "uint ps():SV_Target{return 6789;}");
    ID3D11VertexShader *vertex =
        vertex_shader(device, source, lstrlenA(source), "vs", "vs_5_0");
    ID3D11PixelShader *pixel =
        pixel_shader(device, source, lstrlenA(source), "ps", "ps_5_0");
    D3D11_VIEWPORT viewport = {0, 0, D3D11_REQ_RENDER_TO_BUFFER_WINDOW_WIDTH,
                               1, 0, 1};
    context->RSSetViewports(1, &viewport);
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetShader(pixel, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->OMSetRenderTargets(1, &target, nullptr);
    D3D11_VIEWPORT outside = {32766, 0, 1, 1, 0, 1};
    context->RSSetViewports(1, &outside);
    context->Draw(3, 0);
    context->RSSetViewports(1, &viewport);
    context->Draw(3, 0);
    context->ClearState();
    D3D11_BOX last = {D3D11_REQ_RENDER_TO_BUFFER_WINDOW_WIDTH * 4 - 4, 0, 0,
                      D3D11_REQ_RENDER_TO_BUFFER_WINDOW_WIDTH * 4,     1, 1};
    context->CopySubresourceRegion(readback, 0, 0, 0, 0, rendered, 0, &last);
    D3D11_MAPPED_SUBRESOURCE mapped = {};
    require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
    UINT value = *static_cast<const UINT *>(mapped.pData);
    record("sm5-render-buffer-limit", warp, value, 6789, S_OK);
    require(value == 6789 ? S_OK : E_FAIL);
    context->Unmap(readback, 0);
    const char uavSource[] =
        "RWByteAddressBuffer result:register(u0);"
        "void ps(float4 p:SV_Position){result.Store2(0,(uint2)p.xy);"
        "result.InterlockedAdd(8,1);}";
    ID3D11PixelShader *unboundPixel =
        pixel_shader(device, uavSource, sizeof(uavSource) - 1, "ps", "ps_5_0");
    context->VSSetShader(vertex, nullptr, 0);
    context->PSSetShader(unboundPixel, nullptr, 0);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    const UINT edge = warp ? 16000 : 32766;
    const UINT positions[][2] = {
        {warp ? 16000u : 20000u, 0}, {0, edge}, {edge, edge}};
    const UINT zeros[4] = {};
    for (const auto &position : positions) {
        context->ClearUnorderedAccessViewUint(output, zeros);
        context->OMSetRenderTargetsAndUnorderedAccessViews(
            0, nullptr, nullptr, 0, 1, &output, nullptr);
        D3D11_VIEWPORT wide = {static_cast<float>(position[0]),
                               static_cast<float>(position[1]),
                               1,
                               1,
                               0,
                               1};
        context->RSSetViewports(1, &wide);
        context->Draw(3, 0);
        ID3D11UnorderedAccessView *empty = nullptr;
        context->OMSetRenderTargetsAndUnorderedAccessViews(
            0, nullptr, nullptr, 0, 1, &empty, nullptr);
        context->CopyResource(readback, result);
        require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
        const UINT *values = static_cast<const UINT *>(mapped.pData);
        record("sm5-uav-viewport-limit", warp, values[0], values[1], S_OK);
        require(values[0] == position[0] && values[1] == position[1] &&
                        values[2] == 1
                    ? S_OK
                    : E_FAIL);
        for (UINT i = 3; i < 8; i++) {
            require(values[i] == 0 ? S_OK : E_FAIL);
        }
        context->Unmap(readback, 0);
    }
    context->ClearState();
    unboundPixel->Release();
    pixel->Release();
    vertex->Release();
    target->Release();
    rendered->Release();
    sampler->Release();
    output->Release();
    readback->Release();
    result->Release();
    require(device->GetDeviceRemovedReason());
    record("sm5-resource-limits-complete", warp, ARRAYSIZE(cases), 0, S_OK);
}

static void sm5_staging_structured(ID3D11Device *device,
                                   ID3D11DeviceContext *context, bool warp)
{
    UINT values[6] = {0x12345678, 2, 3, 5, 8, 0xdeadbeef};
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = desc.StructureByteStride = sizeof(values);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    D3D11_SUBRESOURCE_DATA initial = {values, 0, 0};
    ID3D11Buffer *staging = nullptr, *source = nullptr;
    require(device->CreateBuffer(&desc, &initial, &staging));
    for (UINT pass = 0; pass < 2; pass++) {
        if (pass) {
            for (auto &value : values) {
                value ^= 0x87654321;
            }
            desc.Usage = D3D11_USAGE_DEFAULT;
            desc.CPUAccessFlags = 0;
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
            require(device->CreateBuffer(&desc, &initial, &source));
            context->CopyResource(staging, source);
        }
        D3D11_MAPPED_SUBRESOURCE mapped = {};
        require(context->Map(staging, 0, D3D11_MAP_READ, 0, &mapped));
        const auto *actual = static_cast<const UINT *>(mapped.pData);
        for (UINT i = 0; i < ARRAYSIZE(values); i++) {
            require(actual[i] == values[i] ? S_OK : E_FAIL);
        }
        context->Unmap(staging, 0);
    }
    source->Release();
    staging->Release();
    record("staging-structured-complete", warp, sizeof(values), sizeof(values),
           S_OK);
}

static void sm5_admission(ID3D11Device *device, ID3D11DeviceContext *context,
                          bool warp)
{
    const char source[] =
        "cbuffer C:register(b0){uint iterations;uint views;}"
        "Texture1D<float4> skipped:register(t0);"
        "struct V{float4 p:SV_Position;uint viewport:SV_ViewportArrayIndex;};"
        "float4 vs(uint id:SV_VertexID):SV_Position{"
        "return float4(id==1?3:-1,id==2?-3:1,0.5,1);}"
        "[maxvertexcount(6)]void gs(triangle float4 p[3]:SV_Position,"
        "inout TriangleStream<V> stream){"
        "[loop]for(uint n=0;n<views;n++){[unroll]for(uint i=0;i<3;i++){"
        "V v;v.p=p[i];[branch]if(iterations==0)v.p.x=skipped.Load(0).x;"
        "v.viewport=n==0?15:1;stream.Append(v);}stream.RestartStrip();}}"
        "struct P{float f:SV_Target0;uint u:SV_Target1;int s:SV_Target2;};"
        "P ps(V v){uint value=1;[loop]for(uint i=0;i<iterations;i++)"
        "value=(value+17)^(value>>1);P p;p.f=0.5;p.u=value+v.viewport;"
        "p.s=-7;[branch]if(views==0)p.f=skipped.Load(0).x;return p;}";
    ID3D11VertexShader *vs =
        vertex_shader(device, source, sizeof(source) - 1, "vs", "vs_5_0");
    // Keep the mismatched load inside its unexecuted branch in the bytecode.
    ID3DBlob *code = compile_shader(source, sizeof(source) - 1, "gs", "gs_5_0",
                                    D3DCOMPILE_SKIP_OPTIMIZATION);
    ID3D11GeometryShader *gs = nullptr;
    require(device->CreateGeometryShader(code->GetBufferPointer(),
                                         code->GetBufferSize(), nullptr, &gs));
    code->Release();
    ID3D11PixelShader *ps =
        pixel_shader(device, source, sizeof(source) - 1, "ps", "ps_5_0");
    const DXGI_FORMAT formats[] = {DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT,
                                   DXGI_FORMAT_R32_SINT};
    ID3D11Texture2D *targets[3] = {}, *staging[3] = {};
    ID3D11RenderTargetView *views[3] = {};
    for (UINT i = 0; i < 3; i++) {
        D3D11_TEXTURE2D_DESC desc = {};
        desc.Width = 8;
        desc.Height = 4;
        desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
        desc.Format = formats[i];
        desc.BindFlags = D3D11_BIND_RENDER_TARGET;
        require(device->CreateTexture2D(&desc, nullptr, &targets[i]));
        require(device->CreateRenderTargetView(targets[i], nullptr, &views[i]));
        desc.BindFlags = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(device->CreateTexture2D(&desc, nullptr, &staging[i]));
    }
    const UINT special[] = {0x7f800000, 0xff800000, 0x7fc00000, 0x3f800000};
    float color[4];
    memcpy(color, special, sizeof(color));
    context->ClearRenderTargetView(views[0], color);
    context->CopyResource(staging[0], targets[0]);
    D3D11_MAPPED_SUBRESOURCE map = {};
    require(context->Map(staging[0], 0, D3D11_MAP_READ, 0, &map));
    require(*static_cast<const UINT *>(map.pData) == special[0] ? S_OK
                                                                : E_FAIL);
    context->Unmap(staging[0], 0);
    context->OMSetBlendState(nullptr, color, ~0u);
    D3D11_BUFFER_DESC buffer = {};
    buffer.ByteWidth = 16;
    buffer.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    UINT values[4] = {70000, 2, 0, 0};
    D3D11_SUBRESOURCE_DATA initial = {values, 0, 0};
    ID3D11Buffer *constants = nullptr;
    require(device->CreateBuffer(&buffer, &initial, &constants));
    D3D11_TEXTURE2D_DESC unusedDesc = {};
    unusedDesc.Width = unusedDesc.Height = unusedDesc.MipLevels =
        unusedDesc.ArraySize = unusedDesc.SampleDesc.Count = 1;
    unusedDesc.Format = DXGI_FORMAT_R32_FLOAT;
    unusedDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    ID3D11Texture2D *unused = nullptr;
    ID3D11ShaderResourceView *unusedView = nullptr;
    require(device->CreateTexture2D(&unusedDesc, nullptr, &unused));
    require(device->CreateShaderResourceView(unused, nullptr, &unusedView));
    context->PSSetShaderResources(0, 1, &unusedView);
    context->GSSetShaderResources(0, 1, &unusedView);
    context->PSSetConstantBuffers(0, 1, &constants);
    context->GSSetConstantBuffers(0, 1, &constants);
    context->VSSetShader(vs, nullptr, 0);
    context->GSSetShader(gs, nullptr, 0);
    context->PSSetShader(ps, nullptr, 0);
    context->OMSetRenderTargets(3, views, nullptr);
    D3D11_VIEWPORT viewports[16] = {};
    viewports[15] = {0, 0, 4, 4, 0, 1};
    viewports[1] = {4, 0, 4, 4, 0, 1};
    context->RSSetViewports(16, viewports);
    D3D11_RECT scissors[16] = {};
    scissors[15] = {0, 0, 4, 4};
    scissors[1] = {4, 0, 8, 4};
    context->RSSetScissorRects(16, scissors);
    D3D11_RASTERIZER_DESC raster = {};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.DepthClipEnable = TRUE;
    raster.ScissorEnable = TRUE;
    ID3D11RasterizerState *state = nullptr;
    require(device->CreateRasterizerState(&raster, &state));
    context->RSSetState(state);
    context->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context->Draw(3, 0);
    UINT expected = 1;
    for (UINT i = 0; i < values[0]; i++) {
        expected = (expected + 17) ^ (expected >> 1);
    }
    for (UINT i = 0; i < 3; i++) {
        context->CopyResource(staging[i], targets[i]);
        require(context->Map(staging[i], 0, D3D11_MAP_READ, 0, &map));
        for (UINT y = 0; y < 4; y++) {
            const UINT *row = reinterpret_cast<const UINT *>(
                static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
            for (UINT x = 0; x < 8; x++) {
                UINT wanted = i == 0   ? 0x3f000000
                              : i == 1 ? expected + (x < 4 ? 15 : 1)
                                       : UINT(-7);
                if (row[x] != wanted) {
                    record("admission-pixel", i, row[x], wanted, E_FAIL);
                }
                require(row[x] == wanted ? S_OK : E_FAIL);
            }
        }
        context->Unmap(staging[i], 0);
    }
    // A short bound index buffer supplies zero for the missing third index.
    buffer.ByteWidth = 4;
    buffer.BindFlags = D3D11_BIND_INDEX_BUFFER;
    const USHORT indices[2] = {0, 1};
    initial.pSysMem = indices;
    ID3D11Buffer *index = nullptr;
    require(device->CreateBuffer(&buffer, &initial, &index));
    context->IASetIndexBuffer(index, DXGI_FORMAT_R16_UINT, 0);
    context->DrawIndexed(3, 0, 0);
    context->CopyResource(staging[0], targets[0]);
    require(context->Map(staging[0], 0, D3D11_MAP_READ, 0, &map));
    require(*static_cast<const UINT *>(map.pData) == 0x3f000000 ? S_OK
                                                                : E_FAIL);
    context->Unmap(staging[0], 0);
    context->ClearState();
    require(device->GetDeviceRemovedReason());
    // Fractional negative viewports use the same projected coordinates in
    // point and antialiased-line expansion; both retain original primitive IDs.
    const char primitives[] =
        "float4 line_vertex(uint id:SV_VertexID):SV_Position{"
        "return float4((id&1)?1:-1,id<2?2.0/3:-2.0/3,0.5,1);}"
        "float4 point_vertex(uint id:SV_VertexID):SV_Position{"
        "return float4(id?0.5:-0.5,0.2,0.5,1);}"
        "float ps(uint id:SV_PrimitiveID):SV_Target{return id+1;}";
    ID3D11VertexShader *lineVS = vertex_shader(
        device, primitives, sizeof(primitives) - 1, "line_vertex", "vs_5_0");
    ID3D11VertexShader *pointVS = vertex_shader(
        device, primitives, sizeof(primitives) - 1, "point_vertex", "vs_5_0");
    ID3D11PixelShader *primitivePS = pixel_shader(
        device, primitives, sizeof(primitives) - 1, "ps", "ps_5_0");
    raster.ScissorEnable = FALSE;
    raster.AntialiasedLineEnable = TRUE;
    ID3D11RasterizerState *lineState = nullptr;
    require(device->CreateRasterizerState(&raster, &lineState));
    D3D11_VIEWPORT fractional = {-.25f, -.25f, 8.5f, 4.5f, 0, 1};
    const float zero[4] = {};
    for (UINT points = 0; points < 2; points++) {
        context->ClearRenderTargetView(views[0], zero);
        context->OMSetRenderTargets(1, views, nullptr);
        context->RSSetState(lineState);
        context->RSSetViewports(1, &fractional);
        context->VSSetShader(points ? pointVS : lineVS, nullptr, 0);
        context->PSSetShader(primitivePS, nullptr, 0);
        context->IASetPrimitiveTopology(
            points ? D3D11_PRIMITIVE_TOPOLOGY_POINTLIST
                   : D3D11_PRIMITIVE_TOPOLOGY_LINELIST);
        context->Draw(points ? 2 : 4, 0);
        context->CopyResource(staging[0], targets[0]);
        require(context->Map(staging[0], 0, D3D11_MAP_READ, 0, &map));
        for (UINT primitive = 0; primitive < 2; primitive++) {
            UINT x = points ? (primitive ? 6 : 1) : 3,
                 y = points ? 1 : primitive * 3;
            const float *row = reinterpret_cast<const float *>(
                static_cast<const BYTE *>(map.pData) + y * map.RowPitch);
            if (row[x] != float(primitive + 1)) {
                record("admission-primitive", points, primitive,
                       *reinterpret_cast<const UINT *>(row + x), E_FAIL);
            }
            require(row[x] == float(primitive + 1) ? S_OK : E_FAIL);
        }
        context->Unmap(staging[0], 0);
        context->ClearState();
    }
    lineState->Release();
    primitivePS->Release();
    pointVS->Release();
    lineVS->Release();
    unusedView->Release();
    unused->Release();
    for (UINT i = 0; i < 3; i++) {
        views[i]->Release();
        targets[i]->Release();
        staging[i]->Release();
    }
    index->Release();
    constants->Release();
    state->Release();
    ps->Release();
    gs->Release();
    vs->Release();
    record("admission-raster-complete", warp, 70000, 16, S_OK);
}

enum class SM5Workload {
    All,
    Admission,
    Compute,
    Evaluation,
    Linkage,
    Clears,
    Raster,
    Formats,
    Tessellation,
    Execution,
    Limits,
    Staging
};

static void sm5_uav_casts(ID3D11Device *device, ID3D11DeviceContext *context,
                          bool warp)
{
    D3D11_TEXTURE2D_DESC unusedDesc = {};
    unusedDesc.Width = unusedDesc.Height = unusedDesc.MipLevels =
        unusedDesc.ArraySize = unusedDesc.SampleDesc.Count = 1;
    unusedDesc.Format = DXGI_FORMAT_R32_FLOAT;
    unusedDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    ID3D11Texture2D *unused = nullptr;
    ID3D11ShaderResourceView *unusedView = nullptr;
    require(device->CreateTexture2D(&unusedDesc, nullptr, &unused));
    require(device->CreateShaderResourceView(unused, nullptr, &unusedView));
    ID3D11ComputeShader *shaders[2][3] = {};
    const char *types[] = {"uint", "int", "float"};
    for (UINT volume = 0; volume < 2; volume++) {
        for (UINT type = 0; type < 3; type++) {
            char source[512];
            wsprintfA(
                source,
                "RWTexture%s<%s> image:register(u0);"
                "Texture1D<float> skipped:register(t0);"
                "[numthreads(1,1,1)]void cs(uint3 id:SV_DispatchThreadID){"
                "%s value=image[uint3(0,0,0)];%s"
                "[branch]if(id.x==17)value=skipped.Load(0);"
                "image[uint3(1,0,0)]=value;}",
                volume ? "3D" : "2DArray", types[type], types[type],
                type == 2 ? "image[uint3(0,0,0)]=asfloat(asuint(value)+1);"
                          : "InterlockedAdd(image[uint3(0,0,0)],1);");
            ID3DBlob *code =
                compile_shader(source, lstrlenA(source), "cs", "cs_5_0",
                               D3DCOMPILE_SKIP_OPTIMIZATION);
            require(device->CreateComputeShader(code->GetBufferPointer(),
                                                code->GetBufferSize(), nullptr,
                                                &shaders[volume][type]));
            code->Release();
        }
    }
    const DXGI_FORMAT formats[] = {
        DXGI_FORMAT_R10G10B10A2_TYPELESS, DXGI_FORMAT_R8G8B8A8_TYPELESS,
        DXGI_FORMAT_R16G16_TYPELESS,      DXGI_FORMAT_R32_TYPELESS,
        DXGI_FORMAT_B8G8R8A8_TYPELESS,    DXGI_FORMAT_B8G8R8X8_TYPELESS,
        DXGI_FORMAT_R16G16_TYPELESS};
    const DXGI_FORMAT views[] = {DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_SINT,
                                 DXGI_FORMAT_R32_FLOAT};
    const UINT seed = 0x3f000000;
    UINT data[128];
    for (auto &value : data) {
        value = seed;
    }
    for (UINT index = 0; index < ARRAYSIZE(formats); index++) {
        bool volume = index == ARRAYSIZE(formats) - 1;
        auto checked = [index](HRESULT result, UINT step) {
            if (FAILED(result)) {
                record("sm5-uav-cast-api", index, step, 0, result);
            }
            require(result);
        };
        ID3D11Resource *image = nullptr, *staging = nullptr;
        if (volume) {
            D3D11_TEXTURE3D_DESC desc = {};
            desc.Width = desc.Height = 4;
            desc.Depth = 8;
            desc.MipLevels = 2;
            desc.Format = formats[index];
            desc.BindFlags =
                D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_SHADER_RESOURCE;
            D3D11_SUBRESOURCE_DATA initial[] = {{data, 16, 64}, {data, 8, 16}};
            ID3D11Texture3D *texture = nullptr, *readback = nullptr;
            checked(device->CreateTexture3D(&desc, initial, &texture), 0);
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            checked(device->CreateTexture3D(&desc, nullptr, &readback), 1);
            image = texture;
            staging = readback;
        } else {
            D3D11_TEXTURE2D_DESC desc = {};
            desc.Width = desc.Height = 4;
            desc.MipLevels = desc.ArraySize = 2;
            desc.SampleDesc.Count = 1;
            desc.Format = formats[index];
            desc.BindFlags =
                D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_SHADER_RESOURCE;
            D3D11_SUBRESOURCE_DATA initial[] = {
                {data, 16, 0}, {data, 8, 0}, {data, 16, 0}, {data, 8, 0}};
            ID3D11Texture2D *texture = nullptr, *readback = nullptr;
            checked(device->CreateTexture2D(&desc, initial, &texture), 0);
            desc.BindFlags = 0;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            checked(device->CreateTexture2D(&desc, nullptr, &readback), 1);
            image = texture;
            staging = readback;
        }
        for (UINT type = 0; type < 3; type++) {
            D3D11_UNORDERED_ACCESS_VIEW_DESC view = {};
            view.Format = views[type];
            if (volume) {
                view.ViewDimension = D3D11_UAV_DIMENSION_TEXTURE3D;
                view.Texture3D.MipSlice = 1;
                view.Texture3D.FirstWSlice = 1;
                view.Texture3D.WSize = 1;
            } else {
                view.ViewDimension = D3D11_UAV_DIMENSION_TEXTURE2DARRAY;
                view.Texture2DArray.MipSlice = 1;
                view.Texture2DArray.FirstArraySlice = 1;
                view.Texture2DArray.ArraySize = 1;
            }
            ID3D11UnorderedAccessView *uav = nullptr;
            checked(device->CreateUnorderedAccessView(image, &view, &uav),
                    2 + type);
            context->CSSetShader(shaders[volume][type], nullptr, 0);
            context->CSSetShaderResources(0, 1, &unusedView);
            context->CSSetUnorderedAccessViews(0, 1, &uav, nullptr);
            context->Dispatch(1, 1, 1);
            context->ClearState();
            context->CopyResource(staging, image);
            for (UINT sub = 0; sub < (volume ? 2u : 4u); sub++) {
                D3D11_MAPPED_SUBRESOURCE mapped = {};
                checked(context->Map(staging, sub, D3D11_MAP_READ, 0, &mapped),
                        5);
                UINT mip = sub % 2, width = 4 >> mip,
                     depth = volume ? 8 >> mip : 1;
                for (UINT z = 0; z < depth; z++) {
                    for (UINT y = 0; y < width; y++) {
                        const UINT *row = reinterpret_cast<const UINT *>(
                            static_cast<const BYTE *>(mapped.pData) +
                            z * mapped.DepthPitch + y * mapped.RowPitch);
                        for (UINT x = 0; x < width; x++) {
                            bool selected =
                                volume ? (sub == 1 && z == 1) : sub == 3;
                            UINT expected = seed;
                            if (selected && y == 0) {
                                expected += x == 0 ? type + 1 : type;
                            }
                            if (row[x] != expected) {
                                record("sm5-uav-cast-word", index * 3 + type,
                                       row[x], expected, E_FAIL);
                            }
                            require(row[x] == expected ? S_OK : E_FAIL);
                        }
                    }
                }
                context->Unmap(staging, sub);
            }
            uav->Release();
        }
        staging->Release();
        image->Release();
        record("sm5-uav-cast", index, formats[index], warp, S_OK);
    }
    for (auto &dimension : shaders) {
        for (auto shader : dimension) {
            shader->Release();
        }
    }
    unusedView->Release();
    unused->Release();
}

static void sm5_compute(bool warp, SM5Workload workload = SM5Workload::All)
{
    ID3D11Device *device = nullptr;
    ID3D11DeviceContext *context = nullptr;
    D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0, actual;
    require(create_device11(warp, level, &device, &context, &actual));
    require(actual == level ? S_OK : E_FAIL);
    // The full run also checks native capabilities. The individual WARP
    // runs compare pixels and avoid the unsupported 32-slot IA interface.
    bool nativeChecks = !warp || workload == SM5Workload::All;
    auto limits = [&] {
        if (nativeChecks) {
            sm41_wide(device, context, true);
        }
        sm5_resource_limits(device, context, warp);
        sm5_tessellation_indexing(device, context, warp);
    };
    auto formats = [&] {
        multisample_workload(warp, 4, true);
        multisample_workload(warp, 8, true);
        if (nativeChecks) {
            sm5_format_support(device, warp);
        }
    };
    auto clears = [&] {
        sm5_counters(device, context);
        sm5_typed_buffers(device, context, warp);
        sm5_typed_images(device, context, warp);
    };
    auto raster = [&] {
        sm5_uav_only(device, context, warp);
        sm5_pixel_uavs(device, context, warp);
    };
    auto linkage = [&] {
        sm5_linkage(device, context, warp);
        sm5_linkage(device, context, warp, true);
        sm5_linkage_buffers(device, context, warp);
    };
    if (workload == SM5Workload::All || workload == SM5Workload::Compute) {
        sm5_uav_casts(device, context, warp);
    }
    if (workload != SM5Workload::All && workload != SM5Workload::Compute) {
        if (workload == SM5Workload::Admission) {
            sm5_admission(device, context, warp);
            sm5_uav_casts(device, context, warp);
            sm5_indirect_execution(device, context, warp);
            sm5_tessellation(device, context, warp);
        } else if (workload == SM5Workload::Staging) {
            sm5_staging_structured(device, context, warp);
        } else if (workload == SM5Workload::Limits) {
            limits();
        } else if (workload == SM5Workload::Execution) {
            sm5_stream_execution(device, context, warp);
            sm5_indirect_execution(device, context, warp);
            sm5_tessellation(device, context, warp, true);
        } else if (workload == SM5Workload::Tessellation) {
            sm5_tessellation(device, context, warp);
        } else if (workload == SM5Workload::Evaluation) {
            sm5_evaluation(device, context, warp);
        } else if (workload == SM5Workload::Formats) {
            sm5_bptc(device, context, warp);
            sm5_typed_formats(device, context, warp);
            sm5_typed_formats(device, context, warp, true);
            formats();
        } else if (workload == SM5Workload::Raster) {
            raster();
        } else if (workload == SM5Workload::Clears) {
            clears();
        } else {
            linkage();
        }
        require(device->GetDeviceRemovedReason());
        context->Release();
        device->Release();
        return;
    }
    UINT input[16];
    for (UINT i = 0; i < 16; i++) {
        input[i] = 100 + i;
    }
    D3D11_BUFFER_DESC desc = {};
    desc.ByteWidth = sizeof(input);
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    desc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
    D3D11_SUBRESOURCE_DATA initial = {input, 0, 0};
    ID3D11Buffer *source = nullptr;
    require(device->CreateBuffer(&desc, &initial, &source));
    D3D11_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Format = DXGI_FORMAT_R32_TYPELESS;
    srv.ViewDimension = D3D11_SRV_DIMENSION_BUFFEREX;
    srv.BufferEx.FirstElement = 4;
    srv.BufferEx.NumElements = 8;
    srv.BufferEx.Flags = D3D11_BUFFEREX_SRV_FLAG_RAW;
    ID3D11ShaderResourceView *inputView = nullptr;
    require(device->CreateShaderResourceView(source, &srv, &inputView));
    D3D11_BUFFER_DESC dynamicDesc = {};
    dynamicDesc.ByteWidth = 8 * 384;
    dynamicDesc.Usage = D3D11_USAGE_DYNAMIC;
    dynamicDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    dynamicDesc.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
    dynamicDesc.MiscFlags = D3D11_RESOURCE_MISC_BUFFER_STRUCTURED;
    dynamicDesc.StructureByteStride = 384;
    ID3D11Buffer *dynamicSource = nullptr;
    ID3D11ShaderResourceView *dynamicView = nullptr;
    require(device->CreateBuffer(&dynamicDesc, nullptr, &dynamicSource));
    require(
        device->CreateShaderResourceView(dynamicSource, nullptr, &dynamicView));
    D3D11_MAPPED_SUBRESOURCE dynamicMap = {};
    require(context->Map(dynamicSource, 0, D3D11_MAP_WRITE_DISCARD, 0,
                         &dynamicMap));
    memset(dynamicMap.pData, 0, dynamicDesc.ByteWidth);
    for (UINT i = 0; i < 8; i++) {
        static_cast<UINT *>(dynamicMap.pData)[i * 96] = 104 + i;
    }
    static_cast<UINT *>(dynamicMap.pData)[4] = 0x3f800001;
    static_cast<UINT *>(dynamicMap.pData)[5] = 0x3f7ffffe;
    context->Unmap(dynamicSource, 0);
    static UINT constantData[16384];
    const UINT last[] = {0x80000000, 0x7fc01234, 0xffffffff, 0x12345678};
    for (UINT lane = 0; lane < 4; lane++) {
        constantData[16380 + lane] = last[lane];
    }
    D3D11_BUFFER_DESC constantDesc = {};
    constantDesc.ByteWidth = sizeof(constantData);
    constantDesc.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    D3D11_SUBRESOURCE_DATA constantInitial = {constantData, 0, 0};
    ID3D11Buffer *constants = nullptr;
    require(device->CreateBuffer(&constantDesc, &constantInitial, &constants));
    float texels[16];
    for (UINT i = 0; i < ARRAYSIZE(texels); i++) {
        texels[i] = static_cast<float>(i + 1);
    }
    D3D11_TEXTURE2D_DESC textureDesc = {};
    textureDesc.Width = textureDesc.Height = 2;
    textureDesc.MipLevels = textureDesc.ArraySize =
        textureDesc.SampleDesc.Count = 1;
    textureDesc.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    textureDesc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    D3D11_SUBRESOURCE_DATA textureData = {texels, 32, 64};
    ID3D11Texture2D *texture = nullptr;
    ID3D11ShaderResourceView *textureView = nullptr;
    require(device->CreateTexture2D(&textureDesc, &textureData, &texture));
    require(device->CreateShaderResourceView(texture, nullptr, &textureView));
    D3D11_SAMPLER_DESC samplerDesc = {};
    samplerDesc.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    samplerDesc.AddressU = samplerDesc.AddressV = samplerDesc.AddressW =
        D3D11_TEXTURE_ADDRESS_BORDER;
    const float border[] = {-0.25f, 0.125f, 1.5f, 2.0f};
    memcpy(samplerDesc.BorderColor, border, sizeof(border));
    samplerDesc.MaxAnisotropy = 1;
    samplerDesc.ComparisonFunc = D3D11_COMPARISON_NEVER;
    samplerDesc.MaxLOD = D3D11_FLOAT32_MAX;
    ID3D11SamplerState *filtering = nullptr;
    require(device->CreateSamplerState(&samplerDesc, &filtering));
    static const char shared[] =
        "ByteAddressBuffer source:register(t0);RWStructuredBuffer<uint4> output:register(u0);"
        "struct Record{uint4 lanes[24];};StructuredBuffer<Record> records:register(t1);"
        "groupshared uint memory[8192];"
        "[numthreads(4,2,1)]void cs(uint3 global:SV_DispatchThreadID,uint3 group:SV_GroupID,"
        "uint3 local:SV_GroupThreadID,uint flat:SV_GroupIndex){"
        "uint bytes,count,stride;source.GetDimensions(bytes);output.GetDimensions(count,stride);"
        "uint recordsCount,recordsStride;records.GetDimensions(recordsCount,recordsStride);"
        "memory[flat]=records[flat].lanes[0].x;GroupMemoryBarrierWithGroupSync();"
        "uint value=memory[(flat+1)&7];memory[8184+flat]=value;"
        "GroupMemoryBarrierWithGroupSync();"
        "int3 delta=int3(local)-int3(global)+int3(group)*int3(4,2,1);"
        "output[global.y*8+global.x]=uint4(memory[8184+flat],group.x+(uint)(delta.x|delta.y|delta.z),flat,"
        "local.y+(bytes!=32||count!=16||stride!=16||recordsCount!=8||recordsStride!=384?1000:0));}";
    static const char raw[] =
        "ByteAddressBuffer source:register(t0);RWByteAddressBuffer output:register(u0);"
        "[numthreads(1,1,1)]void cs(){uint4 value=source.Load4(0);"
        "output.Store4(0,value.wzyx);output.Store(16,source.Load(64));DeviceMemoryBarrier();}";
    static const char atomic[] =
        "RWByteAddressBuffer output:register(u0);groupshared uint memory[8192];"
        "[numthreads(64,1,1)]void cs(uint global:SV_DispatchThreadID,uint group:SV_GroupID,uint flat:SV_GroupIndex){"
        "if(flat==0)memory[8191]=0;GroupMemoryBarrierWithGroupSync();"
        "uint before,local;output.InterlockedAdd(0,1,before);InterlockedAdd(memory[8191],1,local);"
        "output.Store2(16+global*8,uint2(before,local));GroupMemoryBarrierWithGroupSync();"
        "if(flat==0)output.Store(8+group*4,memory[8191]);}";
    static const char wideConstants[] =
        "cbuffer Values:register(b13){uint4 values[4096];}"
        "RWByteAddressBuffer output:register(u0);"
        "[numthreads(1,1,1)]void cs(uint id:SV_DispatchThreadID){"
        "int index=id==0?4095:id==1?-1:4096;output.Store4(id*16,values[index]);}";
    static const char imageReads[] =
        "Texture2D<float4> image:register(t126);SamplerState filtering:register(s15);"
        "struct Record{uint4 lanes[24];};StructuredBuffer<Record> records:register(t1);"
        "RWByteAddressBuffer output:register(u0);"
        "[numthreads(1,1,1)]void cs(){"
        "output.Store4(0,asuint(image.SampleLevel(filtering,float2(.25,.25),0,int2(1,0))));"
        "output.Store4(16,asuint(image.Load(int3(2,0,0))));"
        "output.Store4(32,asuint(image.SampleLevel(filtering,float2(.5,.5),0)));"
        "output.Store4(48,asuint(image.SampleLevel(filtering,float2(-4,-4),0)));"
        "float2 numbers=asfloat(records[0].lanes[1].xy);"
        "precise float product=numbers.x*numbers.y;"
        "precise float difference=product-1.0;"
        "precise float fused=mad(numbers.x,2.0,3.0);"
        "output.Store4(64,asuint(float4(difference*70368744177664.0,fused,.5,1)));}";
    const char *profiles[] = {"cs_5_0", "cs_4_0", "cs_4_1",
                              "cs_5_0", "cs_5_0", "cs_5_0"};
    for (UINT index = 0; index < ARRAYSIZE(profiles); index++) {
        bool structured = index == 0;
        bool atomics = index == 3;
        bool wide = index == 4;
        bool images = index == 5;
        const char *text = structured ? shared
                           : atomics  ? atomic
                           : wide     ? wideConstants
                           : images   ? imageReads
                                      : raw;
        ID3DBlob *code =
            compile_shader(text, lstrlenA(text), "cs", profiles[index]);
        ID3D11ComputeShader *shader = nullptr;
        require(device->CreateComputeShader(
            code->GetBufferPointer(), code->GetBufferSize(), nullptr, &shader));
        UINT expected[268];
        for (UINT i = 0; i < 268; i++) {
            expected[i] = 0xdeadbeef;
        }
        if (atomics) {
            expected[4] = 0;
        }
        desc = {};
        desc.ByteWidth = structured ? 288 : atomics ? sizeof(expected) : 512;
        desc.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
        desc.MiscFlags = structured
                             ? D3D11_RESOURCE_MISC_BUFFER_STRUCTURED
                             : D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS;
        desc.StructureByteStride = structured ? 16 : 0;
        initial.pSysMem = expected;
        ID3D11Buffer *target = nullptr, *staging = nullptr;
        require(device->CreateBuffer(&desc, &initial, &target));
        D3D11_UNORDERED_ACCESS_VIEW_DESC uav = {};
        uav.Format =
            structured ? DXGI_FORMAT_UNKNOWN : DXGI_FORMAT_R32_TYPELESS;
        uav.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
        uav.Buffer.FirstElement = structured ? 1 : atomics ? 4 : 64;
        uav.Buffer.NumElements = structured ? 16
                                 : atomics  ? 260
                                 : images   ? 20
                                 : wide     ? 12
                                            : 8;
        uav.Buffer.Flags = structured ? 0 : D3D11_BUFFER_UAV_FLAG_RAW;
        ID3D11UnorderedAccessView *outputView = nullptr;
        require(device->CreateUnorderedAccessView(target, &uav, &outputView));
        desc.BindFlags = desc.MiscFlags = desc.StructureByteStride = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(device->CreateBuffer(&desc, nullptr, &staging));
        context->CSSetShader(shader, nullptr, 0);
        context->CSSetShaderResources(0, 1, &inputView);
        context->CSSetShaderResources(1, 1, &dynamicView);
        context->CSSetUnorderedAccessViews(0, 1, &outputView, nullptr);
        if (wide) {
            context->CSSetConstantBuffers(13, 1, &constants);
        }
        if (images) {
            context->CSSetShaderResources(126, 1, &textureView);
            context->CSSetSamplers(15, 1, &filtering);
        }
        context->Dispatch(wide ? 3 : structured || atomics ? 2 : 1, 1, 1);
        context->Dispatch(0, 1, 1);
        context->CopyResource(staging, target);
        if (structured) {
            for (UINT y = 0; y < 2; y++) {
                for (UINT x = 0; x < 8; x++) {
                    UINT flat = y * 4 + x % 4;
                    UINT at = 4 + (y * 8 + x) * 4;
                    expected[at] = 104 + (flat + 1) % 8;
                    expected[at + 1] = x / 4;
                    expected[at + 2] = flat;
                    expected[at + 3] = y;
                }
            }
        } else if (atomics) {
            expected[4] = 128;
            expected[6] = expected[7] = 64;
        } else if (images) {
            const float values[] = {5,    6,    7, 8, 0,   0,      0,
                                    0,    7,    8, 9, 10,  -0.25f, 0.125f,
                                    1.5f, 2.0f, 0, 5, .5f, 1};
            memcpy(expected + 64, values, sizeof(values));
        } else if (wide) {
            for (UINT lane = 0; lane < 12; lane++) {
                expected[64 + lane] = lane < 4 ? last[lane] : 0;
            }
        } else {
            for (UINT lane = 0; lane < 4; lane++) {
                expected[64 + lane] = 107 - lane;
            }
            expected[68] = 0;
        }
        D3D11_MAPPED_SUBRESOURCE map = {};
        HRESULT mapped = context->Map(staging, 0, D3D11_MAP_READ, 0, &map);
        if (FAILED(mapped)) {
            sm5_disassemble(code);
        }
        require(mapped);
        const UINT *words = static_cast<const UINT *>(map.pData);
        UINT globalSeen[4] = {}, localSeen[2][2] = {};
        for (UINT i = 0; i < desc.ByteWidth / 4; i++) {
            bool correct = words[i] == expected[i];
            if (atomics && i >= 8 && i < 264) {
                UINT value = words[i];
                bool local = (i & 1) != 0;
                correct = value < (local ? 64u : 128u);
                if (correct) {
                    UINT *seen = local ? localSeen[(i - 8) / 128] : globalSeen;
                    UINT bit = 1u << (value % 32);
                    correct = (seen[value / 32] & bit) == 0;
                    seen[value / 32] |= bit;
                }
            }
            if (!correct) {
                record("sm5-compute-bits", index, i, words[i], E_FAIL);
                sm5_disassemble(code);
                require(E_FAIL);
            }
        }
        context->Unmap(staging, 0);
        ID3D11UnorderedAccessView *unbound = nullptr;
        context->CSSetUnorderedAccessViews(0, 1, &unbound, nullptr);
        context->CSSetShader(nullptr, nullptr, 0);
        outputView->Release();
        staging->Release();
        target->Release();
        shader->Release();
        code->Release();
        record("sm5-compute", index, warp, desc.ByteWidth, S_OK);
    }
    context->ClearState();
    if (workload == SM5Workload::All) {
        sm5_tessellation(device, context, warp);
        sm5_stream_execution(device, context, warp);
        sm5_indirect_execution(device, context, warp);
        clears();
        sm5_typed_formats(device, context, warp);
        sm5_bptc(device, context, warp);
        sm5_typed_formats(device, context, warp, true);
        raster();
        sm5_evaluation(device, context, warp);
        linkage();
        formats();
        limits();
    }
    require(device->GetDeviceRemovedReason());
    inputView->Release();
    dynamicView->Release();
    dynamicSource->Release();
    source->Release();
    constants->Release();
    filtering->Release();
    textureView->Release();
    texture->Release();
    context->Release();
    device->Release();
    record("sm5-compute-complete", warp, ARRAYSIZE(profiles), 0, S_OK);
}
