// Whoever replaces the driver package signals the event named after this
// process once the new driver runs.
static void removal_workload()
{
    struct Device {
        ID3D11Device *device;
        ID3D11DeviceContext *context;
        ID3D11Texture2D *target, *readback;
        ID3D11RenderTargetView *output;
        ID3D11VertexShader *vertex;
        ID3D11PixelShader *pixel;
        ID3D11RasterizerState *raster;
        ID3D11Query *event;
    } devices[2] = {};
    const char *source =
        "float4 vs(uint id:SV_VertexID):SV_Position{"
        "float2 p[3]={float2(-1,-1),float2(-1,3),float2(3,-1)};"
        "return float4(p[id],0,1);}"
        "float4 ps():SV_Target{return float4(0,1,0,1);}";
    ID3DBlob *vs = compile_shader(source, lstrlenA(source), "vs", "vs_4_0");
    ID3DBlob *ps = compile_shader(source, lstrlenA(source), "ps", "ps_4_0");
    D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_10_0;
    for (auto &d : devices) {
        require(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
                                  &level, 1, D3D11_SDK_VERSION, &d.device,
                                  nullptr, &d.context));
        require(d.device->CreateVertexShader(
            vs->GetBufferPointer(), vs->GetBufferSize(), nullptr, &d.vertex));
        require(d.device->CreatePixelShader(
            ps->GetBufferPointer(), ps->GetBufferSize(), nullptr, &d.pixel));
        D3D11_TEXTURE2D_DESC image = {};
        image.Width = image.Height = 4;
        image.MipLevels = image.ArraySize = image.SampleDesc.Count = 1;
        image.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        image.BindFlags = D3D11_BIND_RENDER_TARGET;
        require(d.device->CreateTexture2D(&image, nullptr, &d.target));
        require(d.device->CreateRenderTargetView(d.target, nullptr, &d.output));
        image.Usage = D3D11_USAGE_STAGING;
        image.BindFlags = 0;
        image.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        require(d.device->CreateTexture2D(&image, nullptr, &d.readback));
        D3D11_RASTERIZER_DESC raster = {};
        raster.FillMode = D3D11_FILL_SOLID;
        raster.CullMode = D3D11_CULL_NONE;
        raster.DepthClipEnable = TRUE;
        require(d.device->CreateRasterizerState(&raster, &d.raster));
        d.context->RSSetState(d.raster);
        D3D11_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
        d.context->RSSetViewports(1, &viewport);
        d.context->VSSetShader(d.vertex, nullptr, 0);
        d.context->PSSetShader(d.pixel, nullptr, 0);
        d.context->IASetPrimitiveTopology(
            D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        d.context->OMSetRenderTargets(1, &d.output, nullptr);
        D3D11_QUERY_DESC query = {D3D11_QUERY_EVENT, 0};
        require(d.device->CreateQuery(&query, &d.event));
        d.context->Draw(3, 0);
        execution_pixels(d.context, d.target, d.readback, 0xff00ff00);
        require(d.device->GetDeviceRemovedReason());
    }
    vs->Release();
    ps->Release();
    wchar_t name[96];
    wsprintfW(name, L"Global\\ThufurGraphicsReplacement-%u",
              GetCurrentProcessId());
    HANDLE replaced = CreateEventW(nullptr, TRUE, FALSE, name);
    require(replaced ? S_OK : E_FAIL);
    record("replacement-ready", GetCurrentProcessId(), 2, 0, S_OK);
    wait_external_event(replaced);
    require(CloseHandle(replaced) ? S_OK : E_FAIL);
    auto &failed = devices[0];
    failed.context->End(failed.event);
    failed.context->Flush();
    HRESULT data = S_FALSE, reason = S_OK;
    ULONGLONG deadline = GetTickCount64() + 15000;
    while (SUCCEEDED(reason) && GetTickCount64() < deadline) {
        BOOL complete = FALSE;
        data = failed.context->GetData(failed.event, &complete,
                                       sizeof(complete), 0);
        reason = failed.device->GetDeviceRemovedReason();
        if (FAILED(data)) {
            break;
        }
        messages();
        Sleep(1);
    }
    record("removal-query", 0, 0, 0, data);
    record("removal-reason", 0, 0, 0, reason);
    require(reason == DXGI_ERROR_DEVICE_HUNG ||
                    reason == DXGI_ERROR_DEVICE_REMOVED ||
                    reason == DXGI_ERROR_DEVICE_RESET ||
                    reason == DXGI_ERROR_DRIVER_INTERNAL_ERROR
                ? S_OK
                : E_FAIL);
    // An event result does not establish that a removed device accepts work.
    D3D11_BUFFER_DESC bufferDescription = {};
    bufferDescription.ByteWidth = 16;
    bufferDescription.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    ID3D11Buffer *rejected = nullptr;
    HRESULT created =
        failed.device->CreateBuffer(&bufferDescription, nullptr, &rejected);
    record("removal-create", 0, rejected != nullptr, 0, created);
    require(created == DXGI_ERROR_DEVICE_REMOVED && rejected == nullptr
                ? S_OK
                : E_FAIL);
    auto &peer = devices[1];
    reason = peer.device->GetDeviceRemovedReason();
    record("replacement-peer-reason", 1, 0, 0, reason);
    require(reason == DXGI_ERROR_DEVICE_REMOVED ||
                    reason == DXGI_ERROR_DEVICE_RESET ||
                    reason == DXGI_ERROR_DEVICE_HUNG ||
                    reason == DXGI_ERROR_DRIVER_INTERNAL_ERROR
                ? S_OK
                : E_FAIL);
    rejected = nullptr;
    created = peer.device->CreateBuffer(&bufferDescription, nullptr, &rejected);
    require(created == DXGI_ERROR_DEVICE_REMOVED && rejected == nullptr
                ? S_OK
                : E_FAIL);
    for (auto &d : devices) {
        d.context->ClearState();
        d.event->Release();
        d.output->Release();
        d.target->Release();
        d.readback->Release();
        d.vertex->Release();
        d.pixel->Release();
        d.raster->Release();
        d.context->Release();
        d.device->Release();
    }
    ID3D11Device *replacement = nullptr;
    ID3D11DeviceContext *context = nullptr;
    require(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0,
                              &level, 1, D3D11_SDK_VERSION, &replacement,
                              nullptr, &context));
    const UINT expected[] = {0x12345678, 0x87654321, 0x10203040, 0xaabbccdd};
    D3D11_SUBRESOURCE_DATA initial = {expected, 0, 0};
    ID3D11Buffer *sourceBuffer = nullptr, *readback = nullptr;
    require(
        replacement->CreateBuffer(&bufferDescription, &initial, &sourceBuffer));
    bufferDescription.Usage = D3D11_USAGE_STAGING;
    bufferDescription.BindFlags = 0;
    bufferDescription.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    require(replacement->CreateBuffer(&bufferDescription, nullptr, &readback));
    context->CopyResource(readback, sourceBuffer);
    D3D11_MAPPED_SUBRESOURCE mapped = {};
    require(context->Map(readback, 0, D3D11_MAP_READ, 0, &mapped));
    for (UINT i = 0; i < ARRAYSIZE(expected); i++) {
        require(static_cast<const UINT *>(mapped.pData)[i] == expected[i]
                    ? S_OK
                    : E_FAIL);
    }
    context->Unmap(readback, 0);
    require(replacement->GetDeviceRemovedReason());
    readback->Release();
    sourceBuffer->Release();
    context->Release();
    replacement->Release();
    record("removal-recreated", 0, sizeof(expected), 0, S_OK);
    record("removal-complete", 0, 2, 0, S_OK);
}
