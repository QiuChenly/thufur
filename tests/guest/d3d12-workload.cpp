// Native D3D12 API workloads through SM5.1 root signatures, on every adapter:
// each line must read the same on the adapter and on WARP. With `sm6`, every
// shader is DXIL from dxcompiler.dll beside the program instead, and wave
// operations and 64-bit integers run too.
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <d3dcompiler.h>
#include <dxcapi.h>
#include <stdio.h>
#include <stdlib.h>
#include "d3d12-opengl.h"

static ID3D12Device *device;
static ID3D12CommandQueue *queue;
static ID3D12CommandAllocator *pool;
static ID3D12GraphicsCommandList *list;
static ID3D12Fence *fence;
static UINT64 fence_value;
static HANDLE event;

static void fail(const char *what, HRESULT result)
{
    if (FAILED(result)) {
        printf("%s,%08lx,removed=%08lx\n", what, (unsigned long)result,
               device ? (unsigned long)device->GetDeviceRemovedReason() : 0ul);
        ExitProcess(1);
    }
}

#define T(call) fail(#call, call)

static LONG WINAPI crash(EXCEPTION_POINTERS *e)
{
    DWORD code = e->ExceptionRecord->ExceptionCode;
    if (code == 0x40010006 || code == 0x4001000a) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if (code == 0xe06d7363) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    HMODULE module = nullptr;
    char name[260] = "?";
    void *at = e->ExceptionRecord->ExceptionAddress;
    GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                           GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                       (LPCSTR)at, &module);
    if (module) {
        GetModuleFileNameA(module, name, 260);
    }
    printf("exception,%08lx,%s+%llx", code, name,
           (unsigned long long)((char *)at - (char *)module));
#ifdef _ARM64_
    HMODULE lm = nullptr;
    char lname[260] = "?";
    GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                           GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                       (LPCSTR)e->ContextRecord->Lr, &lm);
    if (lm) {
        GetModuleFileNameA(lm, lname, 260);
    }
    printf(",lr=%s+%llx", lname,
           (unsigned long long)(e->ContextRecord->Lr - (unsigned long long)lm));
#endif
    putchar('\n');
    return EXCEPTION_CONTINUE_SEARCH;
}

static IDxcCompiler3 *dxc;
/// The highest shader model the device runs, as D3D_SHADER_MODEL has it, up
/// to the newest the workload uses.
static D3D_SHADER_MODEL model = D3D_SHADER_MODEL_6_0;
/// DXC compiles with shader model 6.2's native 16-bit types.
static bool sixteen;

/// DXC and D3D return different blob interfaces. Keep either one alive
/// while pipeline descriptors borrow its bytecode.
class Shader
{
    IUnknown *blob;

  public:
    const D3D12_SHADER_BYTECODE bytes;

    template <class Blob>
    explicit Shader(Blob *code)
        : blob(code), bytes{code->GetBufferPointer(), code->GetBufferSize()}
    {
    }
    Shader(const Shader &) = delete;
    Shader &operator=(const Shader &) = delete;
    ~Shader()
    {
        blob->Release();
    }
};

static Shader compile_dxil(const char *source, const char *target)
{
    wchar_t profile[8] = {};
    for (int i = 0; i < 3; i++) {
        profile[i] = target[i];
    }
    swprintf(profile + 3, 5, L"6_%d", model & 15);
    const wchar_t *arguments[] = {L"-E", L"main", L"-T", profile,
                                  L"-enable-16bit-types"};
    DxcBuffer buffer = {source, strlen(source), DXC_CP_UTF8};
    IDxcResult *result = nullptr;
    T(dxc->Compile(&buffer, arguments, sixteen ? 5 : 4, nullptr,
                   IID_PPV_ARGS(&result)));
    IDxcBlobUtf8 *errors = nullptr;
    result->GetOutput(DXC_OUT_ERRORS, IID_PPV_ARGS(&errors), nullptr);
    if (errors) {
        if (errors->GetStringLength()) {
            printf("%s\n", errors->GetStringPointer());
        }
        errors->Release();
    }
    HRESULT status = E_FAIL;
    result->GetStatus(&status);
    fail("compile", status);
    IDxcBlob *code = nullptr;
    T(result->GetOutput(DXC_OUT_OBJECT, IID_PPV_ARGS(&code), nullptr));
    result->Release();
    return Shader(code);
}

static Shader compile(const char *source, const char *target)
{
    if (dxc) {
        return compile_dxil(source, target);
    }
    ID3DBlob *code = nullptr, *errors = nullptr;
    HRESULT result = D3DCompile(source, strlen(source), nullptr, nullptr,
                                nullptr, "main", target, 0, 0, &code, &errors);
    if (errors) {
        printf("%s\n", (const char *)errors->GetBufferPointer());
        errors->Release();
    }
    fail("compile", result);
    return Shader(code);
}

static void create_list(ID3D12CommandAllocator *&allocator,
                        ID3D12GraphicsCommandList *&commands)
{
    T(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,
                                     IID_PPV_ARGS(&allocator)));
    T(device->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, allocator,
                                nullptr, IID_PPV_ARGS(&commands)));
}

static void wait_for_fence(UINT64 value, UINT frame = 0)
{
    T(fence->SetEventOnCompletion(value, event));
    DWORD waited = WaitForSingleObject(event, 5000);
    if (waited == WAIT_TIMEOUT && frame) {
        printf("rate-timeout,%u\n", frame);
    }
    fail("WaitForSingleObject",
         HRESULT_FROM_WIN32(waited == WAIT_FAILED ? GetLastError() : waited));
}

static void submit()
{
    T(list->Close());
    ID3D12CommandList *lists[] = {list};
    queue->ExecuteCommandLists(1, lists);
    T(queue->Signal(fence, ++fence_value));
    wait_for_fence(fence_value);
    T(pool->Reset());
    T(list->Reset(pool, nullptr));
}

static ID3D12DescriptorHeap *
descriptor_heap(const D3D12_DESCRIPTOR_HEAP_DESC &desc)
{
    ID3D12DescriptorHeap *heap = nullptr;
    T(device->CreateDescriptorHeap(&desc, IID_PPV_ARGS(&heap)));
    return heap;
}

static ID3D12Resource *
buffer(D3D12_HEAP_TYPE type, UINT64 bytes, D3D12_RESOURCE_STATES state,
       D3D12_RESOURCE_FLAGS flags = D3D12_RESOURCE_FLAG_NONE)
{
    D3D12_HEAP_PROPERTIES heap = {type};
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    desc.Width = bytes;
    desc.Height = 1;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = 1;
    desc.SampleDesc.Count = 1;
    desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    desc.Flags = flags;
    ID3D12Resource *out = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state,
                                      nullptr, IID_PPV_ARGS(&out)));
    return out;
}

static ID3D12Resource *texture(DXGI_FORMAT format, UINT size,
                               D3D12_RESOURCE_FLAGS flags,
                               D3D12_RESOURCE_STATES state, UINT samples = 1)
{
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Width = size;
    desc.Height = size;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = 1;
    desc.Format = format;
    desc.SampleDesc.Count = samples;
    desc.Flags = flags;
    ID3D12Resource *out = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state,
                                      nullptr, IID_PPV_ARGS(&out)));
    return out;
}

static void transition(ID3D12Resource *resource, D3D12_RESOURCE_STATES before,
                       D3D12_RESOURCE_STATES after)
{
    D3D12_RESOURCE_BARRIER barrier = {};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    barrier.Transition.pResource = resource;
    barrier.Transition.StateBefore = before;
    barrier.Transition.StateAfter = after;
    list->ResourceBarrier(1, &barrier);
}

/// Copies a 16x16 RGBA8 target's subresource out and prints two texels.
static void read_target(const char *name, ID3D12Resource *target,
                        D3D12_RESOURCE_STATES state, UINT subresource = 0)
{
    ID3D12Resource *staging = buffer(D3D12_HEAP_TYPE_READBACK, 256 * 16,
                                     D3D12_RESOURCE_STATE_COPY_DEST);
    transition(target, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION from = {
        target, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    from.SubresourceIndex = subresource;
    D3D12_TEXTURE_COPY_LOCATION to = {staging,
                                      D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    to.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, 16, 16, 1, 256};
    list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    transition(target, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
    submit();
    unsigned *pixels = nullptr;
    T(staging->Map(0, nullptr, (void **)&pixels));
    printf("%s,%08x,%08x\n", name, pixels[64 * 8 + 8], pixels[64 + 3]);
    staging->Unmap(0, nullptr);
    staging->Release();
}

static const char *const FULL_VS = R"(
struct Out { float4 position : SV_Position; float2 uv : TEXCOORD; };
Out main(uint id : SV_VertexID) {
    Out o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.position = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
)";

static void clear_and_copy()
{
    ID3D12Resource *target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    FLOAT green[4] = {0, 1, 0, 1};
    list->ClearRenderTargetView(handle, green, 0, nullptr);
    read_target("clear", target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    rtv->Release();
    target->Release();
}

static ID3D12RootSignature *create_root(ID3DBlob *blob)
{
    ID3D12RootSignature *root = nullptr;
    T(device->CreateRootSignature(0, blob->GetBufferPointer(),
                                  blob->GetBufferSize(), IID_PPV_ARGS(&root)));
    blob->Release();
    return root;
}

static ID3D12RootSignature *make_root(const D3D12_ROOT_SIGNATURE_DESC &desc)
{
    ID3DBlob *blob = nullptr;
    T(D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &blob,
                                  nullptr));
    return create_root(blob);
}

static ID3D12RootSignature *
make_versioned_root(const D3D12_VERSIONED_ROOT_SIGNATURE_DESC &desc)
{
    // The import library predates the versioned serializer.
    auto serialize =
        (PFN_D3D12_SERIALIZE_VERSIONED_ROOT_SIGNATURE)GetProcAddress(
            GetModuleHandleA("d3d12.dll"),
            "D3D12SerializeVersionedRootSignature");
    fail("serializer", serialize ? S_OK : E_NOINTERFACE);
    ID3DBlob *blob = nullptr;
    T(serialize(&desc, &blob, nullptr));
    return create_root(blob);
}

static D3D12_GRAPHICS_PIPELINE_STATE_DESC
pipeline_desc(ID3D12RootSignature *root, const Shader &vs, const Shader &ps,
              UINT samples = 1)
{
    D3D12_GRAPHICS_PIPELINE_STATE_DESC desc = {};
    desc.pRootSignature = root;
    desc.VS = vs.bytes;
    desc.PS = ps.bytes;
    desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 15;
    desc.SampleMask = UINT_MAX;
    desc.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    desc.NumRenderTargets = 1;
    desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = samples;
    return desc;
}

static ID3D12PipelineState *
graphics_pipeline(const D3D12_GRAPHICS_PIPELINE_STATE_DESC &desc)
{
    ID3D12PipelineState *pipeline = nullptr;
    T(device->CreateGraphicsPipelineState(&desc, IID_PPV_ARGS(&pipeline)));
    return pipeline;
}

/// SM5.1: a root CBV, root constants and a table holding a texture array and a
/// static sampler, read at a dynamic index.
static void root_signature_draw(DWORD hold_ms)
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 2, 0, 1,
                                    0};
    D3D12_ROOT_PARAMETER parameters[3] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_CBV;
    parameters[0].Descriptor = {0, 0};
    parameters[0].ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[1].Constants = {1, 0, 2};
    parameters[1].ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    parameters[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[2].DescriptorTable = {1, &range};
    parameters[2].ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_STATIC_SAMPLER_DESC sampler = {};
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    sampler.AddressU = sampler.AddressV = sampler.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.MaxLOD = D3D12_FLOAT32_MAX;
    sampler.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {3, parameters, 1, &sampler,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);

    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
cbuffer Tint : register(b0) { float4 tint; };
cbuffer Pick : register(b1) { uint pick; float gain; };
Texture2D<float4> images[2] : register(t0, space1);
SamplerState point_sampler : register(s0);
float4 main(float4 position : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    return images[pick].Sample(point_sampler, uv) * gain + tint;
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    desc.RasterizerState.DepthClipEnable = TRUE;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);

    // Two 2x2 textures, the second all (64, 128, 0, 255), uploaded through a
    // buffer.
    ID3D12Resource *upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 65536,
                                    D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned char *bytes = nullptr;
    T(upload->Map(0, nullptr, (void **)&bytes));
    memset(bytes, 0, 65536);
    for (int i = 0; i < 4; i++) {
        ((unsigned *)(bytes + 512 * (i / 2)))[i % 2] = 0xff000040;
    }
    for (int i = 0; i < 4; i++) {
        ((unsigned *)(bytes + 1024 + 512 * (i / 2)))[i % 2] = 0xff008040;
    }
    float *constants = (float *)(bytes + 4096);
    constants[0] = 0.25f;
    constants[1] = constants[2] = 0;
    constants[3] = 1;
    upload->Unmap(0, nullptr);
    ID3D12Resource *images[2];
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_CPU_DESCRIPTOR_HANDLE srv =
        heap->GetCPUDescriptorHandleForHeapStart();
    srv.ptr += step;
    for (int i = 0; i < 2; i++) {
        images[i] =
            texture(DXGI_FORMAT_R8G8B8A8_UNORM, 2, D3D12_RESOURCE_FLAG_NONE,
                    D3D12_RESOURCE_STATE_COPY_DEST);
        D3D12_TEXTURE_COPY_LOCATION to = {
            images[i], D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        D3D12_TEXTURE_COPY_LOCATION from = {
            upload, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        from.PlacedFootprint.Offset = i * 1024;
        from.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, 2, 2, 1,
                                          512};
        list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
        transition(images[i], D3D12_RESOURCE_STATE_COPY_DEST,
                   D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        device->CreateShaderResourceView(images[i], nullptr, srv);
        srv.ptr += step;
    }

    ID3D12Resource *target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    auto draw = [&](const char *name) {
        FLOAT black[4] = {0, 0, 0, 1};
        list->ClearRenderTargetView(handle, black, 0, nullptr);
        list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
        D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
        D3D12_RECT scissor = {0, 0, 16, 16};
        list->RSSetViewports(1, &viewport);
        list->RSSetScissorRects(1, &scissor);
        list->SetDescriptorHeaps(1, &heap);
        list->SetGraphicsRootSignature(root);
        list->SetPipelineState(pipeline);
        list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list->SetGraphicsRootConstantBufferView(
            0, upload->GetGPUVirtualAddress() + 4096);
        UINT pick[2] = {1, 0x3f000000};
        list->SetGraphicsRoot32BitConstants(1, 2, pick, 0);
        D3D12_GPU_DESCRIPTOR_HANDLE table =
            heap->GetGPUDescriptorHandleForHeapStart();
        table.ptr += step;
        list->SetGraphicsRootDescriptorTable(2, table);
        list->DrawInstanced(3, 1, 0, 0);
        read_target(name, target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    };
    draw("root-draw");
    if (hold_ms != 0) {
        // Every object above outlives a suspension the host runs meanwhile.
        printf("holding\n");
        Sleep(hold_ms);
        draw("root-draw");
    }
}

static ID3D12PipelineState *compute_pipeline(ID3D12RootSignature *root,
                                             const Shader &cs)
{
    D3D12_COMPUTE_PIPELINE_STATE_DESC desc = {};
    desc.pRootSignature = root;
    desc.CS = cs.bytes;
    ID3D12PipelineState *pipeline = nullptr;
    T(device->CreateComputePipelineState(&desc, IID_PPV_ARGS(&pipeline)));
    return pipeline;
}

/// Prints the first words a buffer holds after the work so far.
static void read_buffer(const char *name, ID3D12Resource *from,
                        D3D12_RESOURCE_STATES state, UINT words)
{
    ID3D12Resource *staging =
        buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_STATE_COPY_DEST);
    transition(from, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    list->CopyBufferRegion(staging, 0, from, 0, words * 4);
    transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
    submit();
    unsigned *data = nullptr;
    T(staging->Map(0, nullptr, (void **)&data));
    printf("%s", name);
    for (UINT i = 0; i < words; i++) {
        printf(",%08x", data[i]);
    }
    printf("\n");
    staging->Unmap(0, nullptr);
    staging->Release();
}

/// A barrier orders work on either side of a write, whichever list it opens,
/// between a compute writer and a draw that reads what it writes: a slow
/// writer in one list and the draw behind a barrier that starts the next list
/// of the same submission, then a slow draw and the writer behind a
/// read-to-write transition. Each line counts the pixels that saw the wrong
/// write, which overlapping work leaves behind, and names one such value; the
/// software adapter spins less.
static void barrier_order(bool hardware)
{
    D3D12_ROOT_PARAMETER parameters[3] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
    parameters[1].Descriptor = {0, 0};
    parameters[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[2].Constants = {0, 0, 2};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {3, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer data : register(u0);
cbuffer C : register(b0) { uint value; uint spin; };
[numthreads(64, 1, 1)] void main(uint3 id : SV_DispatchThreadID) {
    uint x = id.x;
    [loop] for (uint i = 0; i < spin; i++) x = x * 1664525u + 1013904223u;
    data.Store(id.x * 4, value + (x == 0xffffffffu ? 1u : 0u));
}
)",
                      "cs_5_1");
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
ByteAddressBuffer source : register(t0);
cbuffer C : register(b0) { uint value; uint spin; };
uint main(float4 position : SV_Position) : SV_Target {
    uint2 at = uint2(position.xy);
    uint x = at.x;
    [loop] for (uint i = 0; i < spin; i++) x = x * 1664525u + 1013904223u;
    return source.Load((at.y * 64 + at.x) * 4) + (x == 0xffffffffu ? 1u : 0u);
}
)",
                      "ps_5_1");
    ID3D12PipelineState *writer = compute_pipeline(root, cs);
    auto desc = pipeline_desc(root, vs, ps);
    desc.RasterizerState.DepthClipEnable = TRUE;
    desc.RTVFormats[0] = DXGI_FORMAT_R32_UINT;
    ID3D12PipelineState *reader = graphics_pipeline(desc);
    const UINT size = 64, words = size * size;
    ID3D12Resource *data = buffer(D3D12_HEAP_TYPE_DEFAULT, words * 4,
                                  D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                  D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12Resource *target = texture(DXGI_FORMAT_R32_UINT, size,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    ID3D12CommandAllocator *second_pool = nullptr;
    ID3D12GraphicsCommandList *second = nullptr;
    create_list(second_pool, second);
    auto write = [&](ID3D12GraphicsCommandList *in, UINT value, UINT spin) {
        in->SetComputeRootSignature(root);
        in->SetPipelineState(writer);
        in->SetComputeRootUnorderedAccessView(0, data->GetGPUVirtualAddress());
        const UINT constants[2] = {value, spin};
        in->SetComputeRoot32BitConstants(2, 2, constants, 0);
        in->Dispatch(words / 64, 1, 1);
    };
    auto read = [&](ID3D12GraphicsCommandList *in, UINT spin) {
        in->SetGraphicsRootSignature(root);
        in->SetPipelineState(reader);
        in->SetGraphicsRootShaderResourceView(1, data->GetGPUVirtualAddress());
        const UINT constants[2] = {0, spin};
        in->SetGraphicsRoot32BitConstants(2, 2, constants, 0);
        in->OMSetRenderTargets(1, &handle, FALSE, nullptr);
        D3D12_VIEWPORT viewport = {0, 0, (float)size, (float)size, 0, 1};
        D3D12_RECT scissor = {0, 0, (LONG)size, (LONG)size};
        in->RSSetViewports(1, &viewport);
        in->RSSetScissorRects(1, &scissor);
        in->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        in->DrawInstanced(3, 1, 0, 0);
    };
    auto between = [&](ID3D12GraphicsCommandList *in, bool reading) {
        D3D12_RESOURCE_BARRIER barrier = {};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
        barrier.Transition.pResource = data;
        barrier.Transition.StateBefore =
            reading ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                    : D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        barrier.Transition.StateAfter =
            reading ? D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE
                    : D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        in->ResourceBarrier(1, &barrier);
    };
    auto wrong = [&](const char *name, UINT expected) {
        ID3D12Resource *staging = buffer(D3D12_HEAP_TYPE_READBACK, words * 4,
                                         D3D12_RESOURCE_STATE_COPY_DEST);
        transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET,
                   D3D12_RESOURCE_STATE_COPY_SOURCE);
        D3D12_TEXTURE_COPY_LOCATION from = {
            target, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        D3D12_TEXTURE_COPY_LOCATION to = {
            staging, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        to.PlacedFootprint.Footprint = {DXGI_FORMAT_R32_UINT, size, size, 1,
                                        size * 4};
        list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
        transition(target, D3D12_RESOURCE_STATE_COPY_SOURCE,
                   D3D12_RESOURCE_STATE_RENDER_TARGET);
        submit();
        unsigned *pixels = nullptr;
        T(staging->Map(0, nullptr, (void **)&pixels));
        UINT count = 0, seen = expected;
        for (UINT i = 0; i < words; i++) {
            if (pixels[i] != expected) {
                count++;
                seen = pixels[i];
            }
        }
        printf("%s,%u,%u\n", name, count, seen);
        staging->Unmap(0, nullptr);
        staging->Release();
    };
    const UINT slow = hardware ? 200000 : 2000;
    // The host leaves out draws whose pipeline still builds; both pipelines
    // build here, before the cases depend on them.
    read(list, 0);
    write(list, 0, 0);
    submit();
    // Read after write in one list. A draw left out leaves the cleared 7.
    const FLOAT seven[4] = {7, 7, 7, 7};
    list->ClearRenderTargetView(handle, seven, 0, nullptr);
    write(list, 3, slow);
    between(list, true);
    read(list, 0);
    between(list, false);
    wrong("barrier-same-list", 3);
    // Read after write: the draw's list opens with the barrier.
    list->ClearRenderTargetView(handle, seven, 0, nullptr);
    write(list, 1, slow);
    T(list->Close());
    between(second, true);
    read(second, 0);
    between(second, false);
    T(second->Close());
    ID3D12CommandList *both[] = {list, second};
    queue->ExecuteCommandLists(2, both);
    T(list->Reset(pool, nullptr));
    submit();
    wrong("barrier-next-list", 1);
    // Write after read: the writer must wait for the slow draw.
    between(list, true);
    read(list, slow);
    between(list, false);
    write(list, 2, 0);
    wrong("barrier-read-then-write", 1);
    second->Release();
    second_pool->Release();
    rtv->Release();
    target->Release();
    data->Release();
    reader->Release();
    writer->Release();
    root->Release();
}

/// Indexed geometry from a vertex and an index buffer, depth tested over a
/// nearer quad, with blending and a stencil reference in the pipeline.
static void geometry()
{
    D3D12_ROOT_SIGNATURE_DESC root_desc = {
        0, nullptr, 0, nullptr,
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(R"(
struct Out { float4 position : SV_Position; float4 color : COLOR; };
Out main(float3 position : POSITION, float4 color : COLOR) {
    Out o;
    o.position = float4(position, 1);
    o.color = color;
    return o;
}
)",
                      "vs_5_1");
    auto ps = compile(
        "float4 main(float4 p : SV_Position, float4 c : COLOR) : SV_Target { return c; }",
        "ps_5_1");
    D3D12_INPUT_ELEMENT_DESC layout[] = {
        {"POSITION", 0, DXGI_FORMAT_R32G32B32_FLOAT, 0, 0,
         D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, 0},
        {"COLOR", 0, DXGI_FORMAT_R8G8B8A8_UNORM, 0, 12,
         D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, 0},
    };
    auto desc = pipeline_desc(root, vs, ps);
    desc.InputLayout = {layout, 2};
    desc.RasterizerState.DepthClipEnable = TRUE;
    desc.DepthStencilState.DepthEnable = TRUE;
    desc.DepthStencilState.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
    desc.DepthStencilState.DepthFunc = D3D12_COMPARISON_FUNC_LESS;
    desc.DSVFormat = DXGI_FORMAT_D32_FLOAT;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);

    struct Vertex {
        float x, y, z;
        unsigned color;
    };
    const Vertex vertices[] = {
        {-1, -1, 0.5f, 0xff0000ff},  {-1, 1, 0.5f, 0xff0000ff},
        {1, 1, 0.5f, 0xff0000ff},    {1, -1, 0.5f, 0xff0000ff},
        {-1, -1, 0.75f, 0xff00ff00}, {-1, 1, 0.75f, 0xff00ff00},
        {1, 1, 0.25f, 0xff00ff00},   {1, -1, 0.25f, 0xff00ff00},
    };
    const unsigned short indices[] = {0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7};
    ID3D12Resource *upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 65536,
                                    D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned char *bytes = nullptr;
    T(upload->Map(0, nullptr, (void **)&bytes));
    memcpy(bytes, vertices, sizeof vertices);
    memcpy(bytes + 1024, indices, sizeof indices);
    upload->Unmap(0, nullptr);

    ID3D12Resource *target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12Resource *depth = texture(DXGI_FORMAT_D32_FLOAT, 16,
                                    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                                    D3D12_RESOURCE_STATE_DEPTH_WRITE);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    ID3D12DescriptorHeap *dsv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE color =
        rtv->GetCPUDescriptorHandleForHeapStart();
    D3D12_CPU_DESCRIPTOR_HANDLE depth_view =
        dsv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, color);
    device->CreateDepthStencilView(depth, nullptr, depth_view);
    FLOAT black[4] = {0, 0, 0, 1};
    list->ClearRenderTargetView(color, black, 0, nullptr);
    list->ClearDepthStencilView(depth_view, D3D12_CLEAR_FLAG_DEPTH, 1.0f, 0, 0,
                                nullptr);
    list->OMSetRenderTargets(1, &color, FALSE, &depth_view);
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    D3D12_VERTEX_BUFFER_VIEW vb = {upload->GetGPUVirtualAddress(),
                                   sizeof vertices, sizeof(Vertex)};
    D3D12_INDEX_BUFFER_VIEW ib = {upload->GetGPUVirtualAddress() + 1024,
                                  sizeof indices, DXGI_FORMAT_R16_UINT};
    list->IASetVertexBuffers(0, 1, &vb);
    list->IASetIndexBuffer(&ib);
    list->DrawIndexedInstanced(12, 1, 0, 0, 0);
    read_target("indexed-depth", target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// Compute through a root UAV, a typed texture UAV in a table and root
/// constants, then a copy out of each. The buffer's words pass through group
/// shared memory, a multiply's low word in each.
static void compute()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 1, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[3] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[1].DescriptorTable = {1, &range};
    parameters[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[2].Constants = {0, 0, 1};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {3, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer words : register(u0);
RWTexture2D<float4> image : register(u1);
cbuffer C : register(b0) { uint base; };
groupshared uint shared_words[64];
[numthreads(4, 4, 1)]
void main(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex) {
    // Alone, so that no multiply-add takes the product.
    uint scaled = 7 * index;
    for (uint i = 0; i < 4; i++) {
        shared_words[4 * index + i] = scaled ^ (base + i);
    }
    GroupMemoryBarrierWithGroupSync();
    uint other = 4 * (15 - index);
    words.Store(4 * (id.x + 4 * id.y),
                shared_words[other] + 2 * shared_words[other + 1] +
                    4 * shared_words[other + 2] + 8 * shared_words[other + 3]);
    image[id.xy] = float4(id.x / 3.0, id.y / 3.0, 0.5, 1);
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *words = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12Resource *image = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_UNORDERED_ACCESS_VIEW_DESC uav = {};
    uav.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    uav.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    device->CreateUnorderedAccessView(
        image, nullptr, &uav, heap->GetCPUDescriptorHandleForHeapStart());
    list->SetDescriptorHeaps(1, &heap);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootUnorderedAccessView(0, words->GetGPUVirtualAddress());
    list->SetComputeRootDescriptorTable(
        1, heap->GetGPUDescriptorHandleForHeapStart());
    list->SetComputeRoot32BitConstant(2, 0x100, 0);
    list->Dispatch(1, 1, 1);
    D3D12_RESOURCE_BARRIER barrier = {};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
    barrier.UAV.pResource = nullptr;
    list->ResourceBarrier(1, &barrier);
    read_buffer("compute-buffer", words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                6);
    read_target("compute-image", image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
}

static ID3D12Resource *make_volume(DXGI_FORMAT format,
                                   D3D12_RESOURCE_FLAGS flags,
                                   D3D12_RESOURCE_STATES state)
{
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    desc.Width = desc.Height = desc.DepthOrArraySize = 4;
    desc.MipLevels = 1;
    desc.Format = format;
    desc.SampleDesc.Count = 1;
    desc.Flags = flags;
    ID3D12Resource *volume = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state,
                                      nullptr, IID_PPV_ARGS(&volume)));
    return volume;
}

template <size_t N>
static void read_volume(const char *name, ID3D12Resource *volume,
                        DXGI_FORMAT format, D3D12_RESOURCE_STATES state,
                        const UINT (&points)[N][3])
{
    ID3D12Resource *staging =
        buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_STATE_COPY_DEST);
    transition(volume, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION from = {
        volume, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    D3D12_TEXTURE_COPY_LOCATION to = {staging,
                                      D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    to.PlacedFootprint.Footprint = {format, 4, 4, 4, 256};
    list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    submit();
    unsigned *texels = nullptr;
    T(staging->Map(0, nullptr, (void **)&texels));
    printf("%s", name);
    // The footprint has 64 words per row and 256 per slice.
    for (const auto &[x, y, z] : points) {
        printf(",%08x", texels[z * 256 + y * 64 + x]);
    }
    printf("\n");
    staging->Unmap(0, nullptr);
    staging->Release();
}

/// A clear of a volume render target, whole and then by a rectangle, reaches
/// every W slice: a texel inside the rectangle and one outside, on two slices.
static void volume_clear()
{
    ID3D12Resource *volume = make_volume(
        DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    D3D12_RENDER_TARGET_VIEW_DESC view = {DXGI_FORMAT_R8G8B8A8_UNORM,
                                          D3D12_RTV_DIMENSION_TEXTURE3D};
    view.Texture3D = {0, 0, UINT(-1)};
    device->CreateRenderTargetView(volume, &view, handle);
    const FLOAT blue[4] = {0, 0, 1, 1}, red[4] = {1, 0, 0, 1};
    const D3D12_RECT middle = {1, 1, 3, 3};
    list->ClearRenderTargetView(handle, blue, 0, nullptr);
    list->ClearRenderTargetView(handle, red, 1, &middle);
    read_volume("volume-clear", volume, DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                {{0, 0, 0}, {2, 2, 0}, {3, 3, 3}, {1, 1, 3}});
}

/// A volume's UAV that starts past its first W slice, written by a shader and
/// cleared, leaves the slices outside its window as they were.
static void volume_window()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWTexture3D<uint> volume : register(u0);
[numthreads(4, 4, 2)]
void main(uint3 id : SV_DispatchThreadID) {
    volume[id] = 0x100 * id.z + 4 * id.y + id.x + 1;
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *volume = make_volume(
        DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *cpu =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2});
    ID3D12DescriptorHeap *visible =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    // Slices 1 and 2 for the shader, slice 3 for the clear.
    D3D12_UNORDERED_ACCESS_VIEW_DESC window = {};
    window.Format = DXGI_FORMAT_R32_UINT;
    window.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE3D;
    window.Texture3D = {0, 1, 2};
    D3D12_CPU_DESCRIPTOR_HANDLE written =
        cpu->GetCPUDescriptorHandleForHeapStart();
    device->CreateUnorderedAccessView(volume, nullptr, &window, written);
    window.Texture3D = {0, 3, UINT_MAX};
    D3D12_CPU_DESCRIPTOR_HANDLE cleared = written;
    cleared.ptr += step;
    device->CreateUnorderedAccessView(volume, nullptr, &window, cleared);
    device->CopyDescriptorsSimple(
        2, visible->GetCPUDescriptorHandleForHeapStart(), written,
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_GPU_DESCRIPTOR_HANDLE gpu =
        visible->GetGPUDescriptorHandleForHeapStart();
    list->SetDescriptorHeaps(1, &visible);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootDescriptorTable(0, gpu);
    list->Dispatch(1, 1, 1);
    D3D12_RESOURCE_BARRIER barrier = {};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
    list->ResourceBarrier(1, &barrier);
    gpu.ptr += step;
    UINT pattern[4] = {0x77, 0, 0, 0};
    list->ClearUnorderedAccessViewUint(gpu, cleared, volume, pattern, 0,
                                       nullptr);
    read_volume("volume-window", volume, DXGI_FORMAT_R32_UINT,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                {{1, 2, 0}, {1, 2, 1}, {1, 2, 2}, {1, 2, 3}});
}

/// Runs a compute shader of one group over a buffer at u0, with two root
/// constants at b0, and prints the words it leaves.
static void dispatch_words(const char *name, const char *source, UINT words,
                           const UINT constants[2])
{
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[1].Constants = {0, 0, 2};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(source, "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                 D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                 D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootUnorderedAccessView(0, out->GetGPUVirtualAddress());
    list->SetComputeRoot32BitConstants(1, 2, constants, 0);
    list->Dispatch(1, 1, 1);
    read_buffer(name, out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, words);
}

/// Shader model 6.6's sampling in compute: a 16x16 texture of five levels,
/// sampled four texels a thread apart, takes level 2, and a sample reads the
/// zeros it was created with.
static void compute_sampling()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[1].DescriptorTable = {1, &range};
    D3D12_STATIC_SAMPLER_DESC sampler = {};
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_LINEAR;
    sampler.AddressU = sampler.AddressV = sampler.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.MaxLOD = D3D12_FLOAT32_MAX;
    sampler.ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 1, &sampler,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer words : register(u0);
Texture2D<float4> image : register(t0);
SamplerState linear_sampler : register(s0);
[numthreads(4, 4, 1)]
void main(uint3 id : SV_GroupThreadID, uint index : SV_GroupIndex) {
    float2 uv = (float2(id.xy) + 0.5f) * 0.25f;
    float lod = image.CalculateLevelOfDetail(linear_sampler, uv);
    float4 sampled = image.Sample(linear_sampler, uv)
        + image.SampleBias(linear_sampler, uv, 1.0f);
    words.Store(4 * index, (abs(lod - 2.0f) < 0.05f ? 1u : 0u)
                | (all(sampled == 0.0f) ? 2u : 0u));
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    D3D12_HEAP_PROPERTIES local = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC shape = {};
    shape.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    shape.Width = 16;
    shape.Height = 16;
    shape.DepthOrArraySize = 1;
    shape.MipLevels = 5;
    shape.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    shape.SampleDesc.Count = 1;
    ID3D12Resource *image = nullptr;
    T(device->CreateCommittedResource(
        &local, D3D12_HEAP_FLAG_NONE, &shape,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, nullptr,
        IID_PPV_ARGS(&image)));
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    device->CreateShaderResourceView(
        image, nullptr, heap->GetCPUDescriptorHandleForHeapStart());
    ID3D12Resource *out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                 D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                 D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    list->SetDescriptorHeaps(1, &heap);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootUnorderedAccessView(0, out->GetGPUVirtualAddress());
    list->SetComputeRootDescriptorTable(
        1, heap->GetGPUDescriptorHandleForHeapStart());
    list->Dispatch(1, 1, 1);
    read_buffer("compute-sampling", out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                16);
}

/// Shader model 6.6's 64-bit atomics on typed resources, an R32G32 texture
/// and buffer bound through a descriptor table, and on groupshared memory.
/// Every thread of a group adds to the same words, whose low words carry, and
/// marks the original it saw in a groupshared mask, which ends full when the
/// originals all differ; atomics that change nothing read the results back.
static void typed_atomics()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS9 options = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS9, &options,
                                  sizeof(options)));
    D3D12_FEATURE_DATA_D3D12_OPTIONS11 heaps = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS11, &heaps,
                                  sizeof(heaps)));
    printf("sm66-atomic-caps,%d,%d,%d\n",
           options.AtomicInt64OnTypedResourceSupported,
           options.AtomicInt64OnGroupSharedSupported,
           heaps.AtomicInt64OnDescriptorHeapResourceSupported);
    if (!options.AtomicInt64OnTypedResourceSupported ||
        !options.AtomicInt64OnGroupSharedSupported ||
        !heaps.AtomicInt64OnDescriptorHeapResourceSupported) {
        return;
    }
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 2, 1, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[1].DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer words : register(u0);
RWTexture2D<uint64_t> image : register(u1);
RWBuffer<uint64_t> elements : register(u2);
groupshared uint64_t values[2];
groupshared uint64_t seen[3];
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
[numthreads(8, 8, 1)]
void main(uint index : SV_GroupIndex) {
    const uint64_t step = 0x180000001ull, all = ~0ull;
    if (index < 3) {
        seen[index] = 0;
    }
    if (index < 2) {
        values[index] = 0;
    }
    GroupMemoryBarrierWithGroupSync();
    uint64_t texel, element, shared_original, ignored;
    InterlockedAdd(image[uint2(1, 2)], step, texel);
    InterlockedMax(image[uint2(3, 3)], (uint64_t(index) << 32) | index, ignored);
    InterlockedAdd(elements[5], step, element);
    InterlockedCompareExchange(elements[6], 0ull, (0xabcull << 32) | (index + 1), ignored);
    InterlockedAdd(values[0], step, shared_original);
    InterlockedCompareExchange(values[1], 0ull, (0xdefull << 32) | (index + 1), ignored);
    uint ok = BIT(texel % step == 0 && element % step == 0 && shared_original % step == 0, 0);
    InterlockedOr(seen[0], 1ull << (texel / step % 64), ignored);
    InterlockedOr(seen[1], 1ull << (element / step % 64), ignored);
    InterlockedOr(seen[2], 1ull << (shared_original / step % 64), ignored);
    AllMemoryBarrierWithGroupSync();
    uint64_t sum, maximum, total, claimed, shared_sum, shared_claimed;
    InterlockedOr(image[uint2(1, 2)], 0ull, sum);
    InterlockedOr(image[uint2(3, 3)], 0ull, maximum);
    InterlockedOr(elements[5], 0ull, total);
    InterlockedOr(elements[6], 0ull, claimed);
    InterlockedOr(values[0], 0ull, shared_sum);
    InterlockedOr(values[1], 0ull, shared_claimed);
    uint passed = ok
        | BIT(sum == 64 * step && seen[0] == all, 1)
        | BIT(maximum == ((63ull << 32) | 63), 2)
        | BIT(total == 64 * step && seen[1] == all, 3)
        | BIT(claimed >> 32 == 0xabc && uint(claimed) - 1 < 64, 4)
        | BIT(shared_sum == 64 * step && seen[2] == all, 5)
        | BIT(shared_claimed >> 32 == 0xdef && uint(shared_claimed) - 1 < 64, 6);
    words.Store(4 * index, passed);
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *image = texture(DXGI_FORMAT_R32G32_UINT, 8,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12Resource *pairs = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_UNORDERED_ACCESS_VIEW_DESC texels = {};
    texels.Format = DXGI_FORMAT_R32G32_UINT;
    texels.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        heap->GetCPUDescriptorHandleForHeapStart();
    device->CreateUnorderedAccessView(image, nullptr, &texels, cpu);
    D3D12_UNORDERED_ACCESS_VIEW_DESC typed = {};
    typed.Format = DXGI_FORMAT_R32G32_UINT;
    typed.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
    typed.Buffer.NumElements = 16;
    cpu.ptr += device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    device->CreateUnorderedAccessView(pairs, nullptr, &typed, cpu);
    ID3D12Resource *out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                 D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                 D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    list->SetDescriptorHeaps(1, &heap);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootUnorderedAccessView(0, out->GetGPUVirtualAddress());
    list->SetComputeRootDescriptorTable(
        1, heap->GetGPUDescriptorHandleForHeapStart());
    list->Dispatch(1, 1, 1);
    read_buffer("sm66-typed-atomics", out,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 64);
}

/// Shader model 6.6's dynamic resources: every kind of view, and samplers,
/// read through the heaps by an index the shader computes from a root
/// constant. Each thread sets a bit for each check it passes, after the UAV
/// stores of all four threads.
static void heap_indexing()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS options = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, &options,
                                  sizeof(options)));
    printf("sm66-heap-caps,%d\n",
           options.ResourceBindingTier >= D3D12_RESOURCE_BINDING_TIER_3);
    if (options.ResourceBindingTier < D3D12_RESOURCE_BINDING_TIER_3) {
        return;
    }
    D3D12_ROOT_PARAMETER1 parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[1].Constants = {0, 0, 1};
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC root_desc = {};
    root_desc.Version = D3D_ROOT_SIGNATURE_VERSION_1_1;
    root_desc.Desc_1_1 = {
        2, parameters, 0, nullptr,
        D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED |
            D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED};
    ID3D12RootSignature *root = make_versioned_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer words : register(u0);
cbuffer C : register(b0) { uint base; };
struct Data { uint4 v; };
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
[numthreads(4, 1, 1)]
void main(uint index : SV_GroupIndex) {
    ConstantBuffer<Data> constants = ResourceDescriptorHeap[base];
    ByteAddressBuffer raw = ResourceDescriptorHeap[base + 1];
    StructuredBuffer<uint2> pairs = ResourceDescriptorHeap[base + 2];
    Buffer<uint> typed = ResourceDescriptorHeap[base + 3];
    RWByteAddressBuffer raw_out = ResourceDescriptorHeap[base + 4];
    RWStructuredBuffer<uint> pairs_out = ResourceDescriptorHeap[base + 5];
    RWBuffer<uint> typed_out = ResourceDescriptorHeap[base + 6];
    RWTexture2D<uint> image = ResourceDescriptorHeap[base + 7];
    Texture2D<float4> texels = ResourceDescriptorHeap[NonUniformResourceIndex(base + 8 + index / 8)];
    SamplerState nearest = SamplerDescriptorHeap[base + 1];
    raw_out.Store(index * 4, 100 + index);
    pairs_out[index] = 200 + index;
    typed_out[index] = 300 + index;
    image[uint2(index, 0)] = 400 + index;
    uint ignored;
    InterlockedAdd(image[uint2(0, 1)], 1, ignored);
    DeviceMemoryBarrierWithGroupSync();
    uint next = (index + 1) & 3, size;
    raw.GetDimensions(size);
    uint passed = BIT(constants.v.y == 22, 0)
        | BIT(raw.Load(8) == 7, 1)
        | BIT(all(pairs[1] == uint2(7, 8)), 2)
        | BIT(typed[3] == 8, 3)
        | BIT(raw_out.Load(next * 4) == 100 + next, 4)
        | BIT(pairs_out[next] == 200 + next, 5)
        | BIT(typed_out[next] == 300 + next, 6)
        | BIT(image[uint2(next, 0)] == 400 + next, 7)
        | BIT(image[uint2(0, 1)] == 4, 8)
        | BIT(all(texels.SampleLevel(nearest, float2(0.5, 0.5), 0) == float4(0, 0, 0, 0)), 9)
        | BIT(size == 16, 10);
    words.Store(4 * index, passed);
}
)",
                      "cs_6_6");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *source =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 4096, D3D12_RESOURCE_STATE_GENERIC_READ);
    UINT *words = nullptr;
    T(source->Map(0, nullptr, (void **)&words));
    const UINT values[] = {5, 6, 7, 8};
    memcpy(words, values, sizeof(values));
    const UINT constant[] = {11, 22, 33, 44};
    memcpy(words + 64, constant, sizeof(constant));
    source->Unmap(0, nullptr);
    ID3D12Resource *target = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12Resource *image = texture(DXGI_FORMAT_R32_UINT, 4,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12Resource *texels =
        texture(DXGI_FORMAT_R8G8B8A8_UNORM, 4, D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    ID3D12Resource *out = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                 D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                 D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    // Views from the third descriptor on, which the root constant names.
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 12,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_CPU_DESCRIPTOR_HANDLE start =
        heap->GetCPUDescriptorHandleForHeapStart();
    auto at = [&](UINT n) {
        D3D12_CPU_DESCRIPTOR_HANDLE cpu = start;
        cpu.ptr += (2 + n) * step;
        return cpu;
    };
    D3D12_CONSTANT_BUFFER_VIEW_DESC cbv = {source->GetGPUVirtualAddress() + 256,
                                           256};
    device->CreateConstantBufferView(&cbv, at(0));
    D3D12_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    srv.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
    srv.Format = DXGI_FORMAT_R32_TYPELESS;
    srv.Buffer = {0, 4, 0, D3D12_BUFFER_SRV_FLAG_RAW};
    device->CreateShaderResourceView(source, &srv, at(1));
    srv.Format = DXGI_FORMAT_UNKNOWN;
    srv.Buffer = {0, 2, 8, D3D12_BUFFER_SRV_FLAG_NONE};
    device->CreateShaderResourceView(source, &srv, at(2));
    srv.Format = DXGI_FORMAT_R32_UINT;
    srv.Buffer = {0, 4, 0, D3D12_BUFFER_SRV_FLAG_NONE};
    device->CreateShaderResourceView(source, &srv, at(3));
    D3D12_UNORDERED_ACCESS_VIEW_DESC uav = {};
    uav.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
    uav.Format = DXGI_FORMAT_R32_TYPELESS;
    uav.Buffer = {0, 4, 0, 0, D3D12_BUFFER_UAV_FLAG_RAW};
    device->CreateUnorderedAccessView(target, nullptr, &uav, at(4));
    uav.Format = DXGI_FORMAT_UNKNOWN;
    uav.Buffer = {16, 4, 4, 0, D3D12_BUFFER_UAV_FLAG_NONE};
    device->CreateUnorderedAccessView(target, nullptr, &uav, at(5));
    uav.Format = DXGI_FORMAT_R32_UINT;
    uav.Buffer = {32, 4, 0, 0, D3D12_BUFFER_UAV_FLAG_NONE};
    device->CreateUnorderedAccessView(target, nullptr, &uav, at(6));
    uav.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    uav.Texture2D = {};
    device->CreateUnorderedAccessView(image, nullptr, &uav, at(7));
    srv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    srv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    srv.Texture2D = {0, 1, 0, 0.0f};
    device->CreateShaderResourceView(texels, &srv, at(8));
    ID3D12DescriptorHeap *samplers =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 4,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_SAMPLER_DESC point = {};
    point.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    point.AddressU = point.AddressV = point.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    point.MaxLOD = D3D12_FLOAT32_MAX;
    D3D12_CPU_DESCRIPTOR_HANDLE sampler =
        samplers->GetCPUDescriptorHandleForHeapStart();
    sampler.ptr += 3 * device->GetDescriptorHandleIncrementSize(
                           D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER);
    device->CreateSampler(&point, sampler);
    ID3D12DescriptorHeap *both[] = {heap, samplers};
    list->SetDescriptorHeaps(2, both);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootUnorderedAccessView(0, out->GetGPUVirtualAddress());
    list->SetComputeRoot32BitConstant(1, 2, 0);
    list->Dispatch(1, 1, 1);
    read_buffer("sm66-heap", out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 4);
}

/// Shader model 6's 64-bit integers and wave operations, which need DXIL.
/// The 64-bit words are the values themselves; the wave checks give the same
/// bits at any wave size, each lane setting one for each check it passes.
static void shader_model_6()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS1 options = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, &options,
                                  sizeof(options)));
    printf("sm6-caps,%d,%d\n", options.WaveOps, options.Int64ShaderOps);
    D3D12_FEATURE_DATA_D3D12_OPTIONS4 options4 = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, &options4,
                                  sizeof(options4)));
    if (options4.Native16BitShaderOpsSupported &&
        model >= D3D_SHADER_MODEL_6_2) {
        // Native 16-bit values from a constant buffer row of halves and of
        // shorts: f16 rounding, overflow to infinity and denormals, i16
        // wraparound and signed shifts, bit casts, and 16-bit stores of
        // neighbouring threads into shared words, read back by others.
        const UINT halves[2] = {0x40003c00, 0x0003fff0};
        sixteen = true;
        dispatch_words("native16", R"(
RWByteAddressBuffer words : register(u0);
cbuffer C : register(b0) { float16_t2 pair; int16_t2 shorts; };
[numthreads(8, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    float16_t a = float16_t(i) * pair.x + pair.y;
    float16_t big = float16_t(2048.0) + pair.x * float16_t(i & 1);
    float16_t over = float16_t(60000.0) * pair.y;
    float16_t tiny = float16_t(6.1e-5) * (pair.x / float16_t(4.0));
    int16_t wrapped = int16_t(i) * int16_t(9000);
    int16_t shifted = shorts.x >> int16_t(2);
    uint16_t logical = uint16_t(shorts.x) >> uint16_t(3);
    words.Store<float16_t>(256 + 2 * i, a + tiny);
    words.Store<int16_t>(272 + 2 * i, wrapped);
    DeviceMemoryBarrierWithGroupSync();
    uint at = 32 * i;
    words.Store(at + 0, asuint16(a) | uint(asuint16(big)) << 16);
    words.Store(at + 4, asuint16(over) | uint(asuint16(tiny)) << 16);
    words.Store(at + 8, uint(int(wrapped)));
    words.Store(at + 12, uint(int(shifted)));
    words.Store(at + 16, uint(logical) | uint(shorts.y < int16_t(0)) << 31);
    words.Store(at + 20, asuint16(words.Load<float16_t>(256 + 2 * (7 - i))));
    words.Store(at + 24, uint(int(words.Load<int16_t>(272 + 2 * (7 - i)))));
    words.Store(at + 28, uint(max(shorts.x, wrapped)) & 0xffff);
}
)",
                       64, halves);
        sixteen = false;
    }
    const UINT key[2] = {0x89abcdef, 0x01234567};
    dispatch_words("int64", R"(
RWByteAddressBuffer words : register(u0);
cbuffer C : register(b0) { uint64_t key; };
groupshared uint64_t shared_values[32];
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
void put(uint at, uint64_t v) { words.Store2(at, uint2(uint(v), uint(v >> 32))); }
[numthreads(32, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    uint64_t a = (uint64_t(i + 1) << 37) ^ (key * (i + 3));
    uint64_t b = (key >> (i & 7)) + uint64_t(i) * 0x9e3779b9u + 1;
    int64_t s = int64_t(a) - int64_t(0x7000000000000000ull) * int64_t(i & 3);
    int64_t d = int64_t(int(i) - 31 | 1);
    shared_values[i] = a;
    GroupMemoryBarrierWithGroupSync();
    uint64_t neighbour = shared_values[31 - i];
    uint at = 96 * i;
    put(at + 0, a * b);
    put(at + 8, a / b);
    put(at + 16, a % b);
    put(at + 24, a >> i);
    put(at + 32, a << (i + 20));
    put(at + 40, uint64_t(s >> (i + 17)));
    put(at + 48, uint64_t(s / d));
    put(at + 56, uint64_t(s % d));
    put(at + 64, neighbour + min(a, b) - uint64_t(max(s, int64_t(b))));
    words.Store(at + 72, asuint(float(a)));
    words.Store(at + 76, asuint(float(s)));
    put(at + 80, uint64_t(float(i) * 1.0e17f) + uint64_t(int64_t(-float(i) * 3.0e12f)));
    words.Store(at + 88, countbits(a) | firstbithigh(b) << 8 | firstbitlow(a) << 16
                | BIT(a < b, 24) | BIT(s < int64_t(b), 25) | BIT(a == neighbour, 26));
    uint n = WaveGetLaneCount();
    uint lane = WaveGetLaneIndex();
    uint64_t wide = (uint64_t(lane) << 32) | lane;
    uint64_t last = (uint64_t(n - 1) << 32) | (n - 1);
    uint total = n * (n - 1) / 2;
    uint below = lane * (lane - 1) / 2;
    uint passed = BIT(WaveActiveSum(wide) == ((uint64_t(total) << 32) | total), 0)
        | BIT(WavePrefixSum(wide) == ((uint64_t(below) << 32) | below), 1)
        | BIT(WaveActiveMax(int64_t(wide) - int64_t(1ull << 40))
              == int64_t(last) - int64_t(1ull << 40), 2)
        | BIT(WaveActiveMin(wide) == 0, 3)
        | BIT(WaveReadLaneFirst(wide) == 0 && WaveReadLaneAt(wide, n - 1) == last, 4)
        | BIT(WaveActiveBitXor(wide) == uint64_t(WaveActiveBitXor(lane)) * 0x100000001ull, 5)
        | BIT(WaveActiveAllEqual(key), 6)
        | BIT(WaveActiveProduct(lane == 1 ? 1ull << 33 : 1ull) == 1ull << 33, 7);
    words.Store(at + 92, passed);
}
)",
                   768, key);
    dispatch_words("waves", R"(
RWByteAddressBuffer words : register(u0);
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint n = WaveGetLaneCount();
    uint lane = WaveGetLaneIndex();
    uint all = n >= 32 ? 0xffffffffu : (1u << n) - 1;
    uint passed = BIT(WaveActiveSum(1u) == n, 0)
        | BIT(WaveReadLaneAt(lane, n - 1) == n - 1, 1)
        | BIT(WavePrefixCountBits(true) == lane, 2)
        | BIT(WaveActiveCountBits(true) == n, 3)
        | BIT(WaveActiveMax(lane) == n - 1 && WaveActiveMin(lane) == 0, 4)
        | BIT(WaveActiveBallot(lane < 3).x == 7, 5)
        | BIT(WaveReadLaneFirst(lane) == 0 && WaveIsFirstLane() == (lane == 0), 6)
        | BIT(WaveActiveAllEqual(5u) && WaveActiveAnyTrue(lane == 1)
              && !WaveActiveAllTrue(lane == 1), 7)
        | BIT(WavePrefixSum(1u) == lane
              && WavePrefixProduct(lane == 2 ? 3u : 1u) == (lane > 2 ? 3u : 1u), 8)
        | BIT(WaveActiveBitOr(1u << (lane & 31)) == all
              && WaveActiveBitAnd(~(1u << (lane & 31))) == ~all
              && WaveActiveBitXor(lane == 1 ? 6u : 0u) == 6u, 9)
        | BIT(WaveActiveSum(1.5f) == 1.5f * n
              && WaveActiveMin(-float(lane)) == 1.0f - n, 10)
        | BIT(WaveActiveMin(int(lane) - 2) == -2
              && WaveActiveMax(int(lane) - 100) == int(n) - 101, 11);
    if (lane & 1) {
        passed |= BIT(WaveActiveSum(1u) == n / 2 && WaveGetLaneIndex() == lane
                      && WavePrefixCountBits(true) == lane / 2, 12);
    } else {
        passed |= 1u << 12;
    }
    words.Store(4 * id.x, passed);
}
)",
                   64, key);
    if (model < D3D_SHADER_MODEL_6_5) {
        return;
    }
    // Shader model 6.4's packed dot products, 6.5's partitioned wave
    // operations and 6.2's 64-bit buffer access.
    dispatch_words("sm65", R"(
RWByteAddressBuffer words : register(u0);
cbuffer C : register(b0) { uint2 key; };
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
int signed_byte(uint word, uint k) { return int(word << (24 - 8 * k)) >> 24; }
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint n = WaveGetLaneCount();
    uint lane = WaveGetLaneIndex();
    uint a = key.x * (lane + 1), b = key.y ^ (lane * 0x01010101u);
    int signed_dot = int(lane);
    uint unsigned_dot = lane;
    for (uint k = 0; k < 4; k++) {
        signed_dot += signed_byte(a, k) * signed_byte(b, k);
        unsigned_dot += ((a >> 8 * k) & 255) * ((b >> 8 * k) & 255);
    }
    uint group = lane % 3;
    uint4 mask = WaveMatch(group);
    uint expected = 0, below = 0, sum = 0, ors = 0, evens = 0;
    for (uint j = 0; j < n; j++) {
        if (j % 3 == group) {
            expected |= 1u << j;
            if (j < lane) {
                sum += j + 1;
                ors |= 1u << j;
                below++;
                evens += (j & 1) == 0 ? 1 : 0;
            }
        }
    }
    uint64_t wide = (uint64_t(lane + 1) << 32) | 1;
    uint passed = BIT(dot4add_i8packed(a, b, int(lane)) == signed_dot, 0)
        | BIT(dot4add_u8packed(a, b, lane) == unsigned_dot, 1)
        | BIT(all(mask == uint4(expected, 0, 0, 0)), 2)
        | BIT(WaveMatch(uint64_t(group) << 40).x == expected
              && WaveMatch(float(group) * 0.5f).x == expected, 3)
        | BIT(WaveMultiPrefixSum(lane + 1, mask) == sum, 4)
        | BIT(WaveMultiPrefixBitOr(1u << lane, mask) == ors
              && WaveMultiPrefixBitAnd(~(1u << lane), mask) == ~ors
              && WaveMultiPrefixBitXor(1u << lane, mask) == ors, 5)
        | BIT(WaveMultiPrefixProduct(2u, mask) == 1u << below, 6)
        | BIT(WaveMultiPrefixCountBits((lane & 1) == 0, mask) == evens, 7)
        | BIT(WaveMultiPrefixSum(1.5f, mask) == 1.5f * below
              && WaveMultiPrefixProduct(2.0f, mask) == float(1u << below), 8)
        | BIT(WaveMultiPrefixSum(wide, mask) == ((uint64_t(sum) << 32) | below), 9);
    uint at = 256 + 32 * id.x;
    uint64_t4 values = uint64_t4(wide, wide << 3, ~wide, wide * wide);
    words.Store<uint64_t4>(at, values);
    passed |= BIT(all(words.Load<uint64_t4>(at) == values), 10);
    words.Store(4 * id.x, passed);
}
)",
                   64, key);
    if (model < D3D_SHADER_MODEL_6_6) {
        return;
    }
    // Shader model 6.6: 64-bit atomics on a root UAV, whose originals must
    // all differ; float compare-exchange; derivatives and quads of 2x2
    // threads in compute; helper lanes; and packing bytes.
    dispatch_words("sm66", R"(
RWByteAddressBuffer words : register(u0);
cbuffer C : register(b0) { uint2 key; };
#define BIT(c, k) ((c) ? 1u << (k) : 0u)
[numthreads(8, 8, 1)]
void main(uint3 id : SV_GroupThreadID, uint index : SV_GroupIndex) {
    const uint64_t step = 0x180000001ull;
    uint64_t original, ignored;
    words.InterlockedAdd64(256, step, original);
    words.InterlockedMax64(264, (uint64_t(index) << 32) | index, ignored);
    words.InterlockedCompareExchange64(272, 0ull, (0xabcull << 32) | (index + 1), ignored);
    float swapped;
    words.InterlockedCompareExchangeFloatBitwise(280, 0.0f, 1.5f, swapped);
    words.Store<uint64_t>(288 + 8 * index, original);
    DeviceMemoryBarrierWithGroupSync();
    uint same = 0;
    for (uint other = 0; other < 64; other++) {
        same += words.Load<uint64_t>(288 + 8 * other) == original ? 1 : 0;
    }
    float x = float(id.x) * 2.0f + float(id.y) * 10.0f;
    int zero = int(key.y >> 31);
    uint passed = BIT(same == 1 && original % step == 0 && original / step < 64, 0)
        | BIT(words.Load<uint64_t>(256) == 64 * step, 1)
        | BIT(words.Load<uint64_t>(264) == ((63ull << 32) | 63), 2)
        | BIT(words.Load<uint64_t>(272) >> 32 == 0xabc, 3)
        | BIT(asfloat(words.Load(280)) == 1.5f, 4)
        | BIT(ddx(x) == 2.0f && ddy(x) == 10.0f && ddx_coarse(x) == 2.0f
              && ddy_fine(x) == 10.0f, 5)
        | BIT(QuadReadAcrossX(id.x) == (id.x ^ 1) && QuadReadAcrossY(id.y) == (id.y ^ 1), 6)
        | BIT(!IsHelperLane(), 7)
        | BIT(all(unpack_s8s32(pack_clamp_s8(int4(-200, 5, 300, -7) + zero))
                  == int4(-128, 5, 127, -7))
              && (uint)pack_u8(uint4(0x1ff, 2, 3, 4) + zero) == 0x040302ffu
              && all(unpack_u8u32((uint8_t4_packed)(0x80ff0102u + zero))
                     == uint4(2, 1, 0xff, 0x80))
              && (uint)pack_clamp_u8(int4(-3, 300, 7, 255) + zero) == 0xff07ff00u, 8);
    words.Store(4 * index, passed);
}
)",
                   64, key);
    compute_sampling();
    typed_atomics();
    heap_indexing();
}

/// Resources placed in heaps, one copied through a bundle's commands.
/// A pipeline subobject, aligned as a stream lays them out.
template <D3D12_PIPELINE_STATE_SUBOBJECT_TYPE Type, typename Value>
struct alignas(void *) Subobject {
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE type = Type;
    Value value;
};

/// Two views into the two layers of an array target: view 1's vertices
/// leave the left side and the color says which view drew it, with the mask
/// selecting both. Shader model 6.1 reads SV_ViewID.
static void view_instancing()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS3 options = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS3, &options,
                                  sizeof(options)));
    printf("view-instancing,%d\n", options.ViewInstancingTier > 0);
    if (options.ViewInstancingTier ==
        D3D12_VIEW_INSTANCING_TIER_NOT_SUPPORTED) {
        return;
    }
    D3D12_ROOT_SIGNATURE_DESC root_desc = {};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(R"(
float4 main(uint id : SV_VertexID, uint view : SV_ViewID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2) * float2(2, -2) + float2(-1, 1);
    return float4(view == 1 ? p.x + 1 : p.x, p.y, 0, 1);
}
)",
                      "vs_6_1");
    auto ps = compile(R"(
float4 main(float4 p : SV_Position, uint view : SV_ViewID) : SV_Target {
    return float4(view == 0 ? 1 : 0.25, view, 0.5, 1);
}
)",
                      "ps_6_1");
    D3D12_RASTERIZER_DESC raster = {D3D12_FILL_MODE_SOLID,
                                    D3D12_CULL_MODE_NONE};
    raster.DepthClipEnable = TRUE;
    D3D12_DEPTH_STENCIL_DESC depth = {};
    D3D12_RT_FORMAT_ARRAY formats = {{DXGI_FORMAT_R8G8B8A8_UNORM}, 1};
    D3D12_VIEW_INSTANCE_LOCATION locations[2] = {{0, 0}, {0, 1}};
    struct {
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
                  ID3D12RootSignature *>
            root;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, D3D12_SHADER_BYTECODE>
            vs;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, D3D12_SHADER_BYTECODE>
            ps;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
                  D3D12_RASTERIZER_DESC>
            raster;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
                  D3D12_DEPTH_STENCIL_DESC>
            depth;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                  D3D12_PRIMITIVE_TOPOLOGY_TYPE>
            topology;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                  D3D12_RT_FORMAT_ARRAY>
            formats;
        Subobject<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VIEW_INSTANCING,
                  D3D12_VIEW_INSTANCING_DESC>
            views;
    } stream = {
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, vs.bytes},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps.bytes},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, raster},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, depth},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
         D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, formats},
        {D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VIEW_INSTANCING,
         {2, locations,
          D3D12_VIEW_INSTANCING_FLAG_ENABLE_VIEW_INSTANCE_MASKING}},
    };
    D3D12_PIPELINE_STATE_STREAM_DESC stream_desc = {sizeof(stream), &stream};
    ID3D12Device2 *device2 = nullptr;
    T(device->QueryInterface(IID_PPV_ARGS(&device2)));
    ID3D12PipelineState *pipeline = nullptr;
    T(device2->CreatePipelineState(&stream_desc, IID_PPV_ARGS(&pipeline)));
    device2->Release();

    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Width = desc.Height = 16;
    desc.DepthOrArraySize = 2;
    desc.MipLevels = 1;
    desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    ID3D12Resource *target = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc,
                                      D3D12_RESOURCE_STATE_RENDER_TARGET,
                                      nullptr, IID_PPV_ARGS(&target)));
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_RENDER_TARGET_VIEW_DESC view = {};
    view.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2DARRAY;
    view.Texture2DArray.ArraySize = 2;
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, &view, handle);
    FLOAT black[4] = {0, 0, 0, 1};
    list->ClearRenderTargetView(handle, black, 0, nullptr);
    list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ID3D12GraphicsCommandList1 *list1 = nullptr;
    T(list->QueryInterface(IID_PPV_ARGS(&list1)));
    list1->SetViewInstanceMask(3);
    list->DrawInstanced(3, 1, 0, 0);
    // WARP keeps a list's mask across Reset and applies it to later
    // pipelines without view instancing too, drawing a view per bit: one
    // view, as a draw without view instancing has, is left behind.
    list1->SetViewInstanceMask(1);
    list1->Release();
    read_target("view-instancing-0", target, D3D12_RESOURCE_STATE_RENDER_TARGET,
                0);
    read_target("view-instancing-1", target, D3D12_RESOURCE_STATE_RENDER_TARGET,
                1);
    rtv->Release();
    target->Release();
    pipeline->Release();
}

static void placed()
{
    D3D12_HEAP_DESC heap_desc = {};
    heap_desc.SizeInBytes = 1 << 20;
    heap_desc.Properties.Type = D3D12_HEAP_TYPE_DEFAULT;
    heap_desc.Flags = D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES;
    ID3D12Heap *heap = nullptr;
    T(device->CreateHeap(&heap_desc, IID_PPV_ARGS(&heap)));
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Width = 16;
    desc.Height = 16;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = 1;
    desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    ID3D12Resource *target = nullptr;
    T(device->CreatePlacedResource(heap, 65536, &desc,
                                   D3D12_RESOURCE_STATE_RENDER_TARGET, nullptr,
                                   IID_PPV_ARGS(&target)));
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    FLOAT color[4] = {0, 0, 1, 1};
    list->ClearRenderTargetView(handle, color, 0, nullptr);
    D3D12_RECT part = {0, 0, 4, 4};
    FLOAT other[4] = {1, 0, 0, 1};
    list->ClearRenderTargetView(handle, other, 1, &part);
    read_target("placed", target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// ExecuteIndirect, plain and changing root constants, with a count buffer,
/// and clears of a buffer and an image through their UAV descriptors.
static void indirect()
{
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameter.Constants = {0, 0, 1};
    parameter.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
cbuffer C : register(b0) { float red; };
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target { return float4(red, 0.5, 0, 1); }
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);

    D3D12_INDIRECT_ARGUMENT_DESC plain = {D3D12_INDIRECT_ARGUMENT_TYPE_DRAW};
    D3D12_COMMAND_SIGNATURE_DESC plain_desc = {16, 1, &plain, 0};
    ID3D12CommandSignature *draws = nullptr;
    T(device->CreateCommandSignature(&plain_desc, nullptr,
                                     IID_PPV_ARGS(&draws)));
    D3D12_INDIRECT_ARGUMENT_DESC changing[2] = {};
    changing[0].Type = D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT;
    changing[0].Constant = {0, 0, 1};
    changing[1].Type = D3D12_INDIRECT_ARGUMENT_TYPE_DRAW;
    D3D12_COMMAND_SIGNATURE_DESC changing_desc = {20, 2, changing, 0};
    ID3D12CommandSignature *constants = nullptr;
    T(device->CreateCommandSignature(&changing_desc, root,
                                     IID_PPV_ARGS(&constants)));

    ID3D12Resource *upload =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 4096, D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned *data = nullptr;
    T(upload->Map(0, nullptr, (void **)&data));
    unsigned arguments[] = {3, 1, 0, 0};
    memcpy(data, arguments, sizeof arguments);
    unsigned half = 0x3f000000, three_quarters = 0x3f400000;
    unsigned more[] = {half, 3, 1, 0, 0, three_quarters, 3, 1, 0, 0,
                       half, 3, 1, 0, 0};
    memcpy(data + 64, more, sizeof more);
    data[128] = 2;
    upload->Unmap(0, nullptr);

    ID3D12Resource *target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    FLOAT black[4] = {0, 0, 0, 1};
    list->ClearRenderTargetView(handle, black, 0, nullptr);
    list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    list->SetGraphicsRoot32BitConstant(0, 0x3e800000, 0);
    list->ExecuteIndirect(draws, 1, upload, 0, nullptr, 0);
    read_target("indirect-plain", target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    list->ExecuteIndirect(constants, 3, upload, 256, upload, 512);
    read_target("indirect-constants", target,
                D3D12_RESOURCE_STATE_RENDER_TARGET);

    ID3D12Resource *words = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12Resource *image = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *visible =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *hidden =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_UNORDERED_ACCESS_VIEW_DESC raw = {};
    raw.Format = DXGI_FORMAT_R32_TYPELESS;
    raw.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
    raw.Buffer.NumElements = 16;
    raw.Buffer.Flags = D3D12_BUFFER_UAV_FLAG_RAW;
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        hidden->GetCPUDescriptorHandleForHeapStart();
    device->CreateUnorderedAccessView(words, nullptr, &raw, cpu);
    D3D12_UNORDERED_ACCESS_VIEW_DESC typed = {};
    typed.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    typed.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    D3D12_CPU_DESCRIPTOR_HANDLE second = cpu;
    second.ptr += step;
    device->CreateUnorderedAccessView(image, nullptr, &typed, second);
    ID3D12Resource *texels = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    D3D12_UNORDERED_ACCESS_VIEW_DESC elements = {};
    elements.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    elements.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
    elements.Buffer.NumElements = 8;
    D3D12_CPU_DESCRIPTOR_HANDLE third = second;
    third.ptr += step;
    device->CreateUnorderedAccessView(texels, nullptr, &elements, third);
    ID3D12Resource *volume = make_volume(
        DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    D3D12_UNORDERED_ACCESS_VIEW_DESC slices = {};
    slices.Format = DXGI_FORMAT_R32_UINT;
    slices.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE3D;
    slices.Texture3D.WSize = UINT_MAX;
    D3D12_CPU_DESCRIPTOR_HANDLE fourth = third;
    fourth.ptr += step;
    device->CreateUnorderedAccessView(volume, nullptr, &slices, fourth);
    device->CopyDescriptorsSimple(4,
                                  visible->GetCPUDescriptorHandleForHeapStart(),
                                  cpu, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    list->SetDescriptorHeaps(1, &visible);
    D3D12_GPU_DESCRIPTOR_HANDLE gpu =
        visible->GetGPUDescriptorHandleForHeapStart();
    UINT values[4] = {0x12345678, 0, 0, 0};
    list->ClearUnorderedAccessViewUint(gpu, cpu, words, values, 0, nullptr);
    gpu.ptr += step;
    FLOAT color[4] = {0, 1, 1, 1};
    list->ClearUnorderedAccessViewFloat(gpu, second, image, color, 0, nullptr);
    read_buffer("clear-uav-buffer", words,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 2);
    read_target("clear-uav-image", image,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS);

    // The same clears by rectangle, and through a typed buffer view.
    D3D12_GPU_DESCRIPTOR_HANDLE first =
        visible->GetGPUDescriptorHandleForHeapStart();
    D3D12_RECT run = {2, 0, 5, 1};
    UINT other[4] = {0xabcd0123, 0, 0, 0};
    list->ClearUnorderedAccessViewUint(first, cpu, words, other, 1, &run);
    D3D12_RECT corner = {0, 0, 4, 4};
    FLOAT red[4] = {1, 0, 0, 1};
    list->ClearUnorderedAccessViewFloat(gpu, second, image, red, 1, &corner);
    gpu.ptr += step;
    FLOAT gray[4] = {0.25f, 0.5f, 0.75f, 1};
    list->ClearUnorderedAccessViewFloat(gpu, third, texels, gray, 0, nullptr);
    D3D12_RECT part = {1, 0, 3, 1};
    FLOAT blue[4] = {0, 0, 1, 1};
    list->ClearUnorderedAccessViewFloat(gpu, third, texels, blue, 1, &part);
    read_buffer("rect-uav-buffer", words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                6);
    read_target("rect-uav-image", image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    read_buffer("typed-uav-clear", texels,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 5);

    // A volume's clear reaches every W slice.
    gpu.ptr += step;
    UINT pattern[4] = {0x5a5a1234, 0, 0, 0};
    list->ClearUnorderedAccessViewUint(gpu, fourth, volume, pattern, 0,
                                       nullptr);
    read_volume("clear-uav-volume", volume, DXGI_FORMAT_R32_UINT,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS, {{0, 0, 0}, {3, 3, 3}});
    volume->Release();
}

struct Stage {
    ID3D12DescriptorHeap *rtv;
    D3D12_CPU_DESCRIPTOR_HANDLE handle;
    ID3D12Resource *target;
};

static Stage stage_begin(
    ID3D12RootSignature *root, ID3D12PipelineState *pipeline, UINT samples = 1,
    D3D_PRIMITIVE_TOPOLOGY topology = D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST)
{
    Stage s;
    s.target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16,
                       D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                       D3D12_RESOURCE_STATE_RENDER_TARGET, samples);
    s.rtv = descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    s.handle = s.rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(s.target, nullptr, s.handle);
    FLOAT black[4] = {0, 0, 0, 1};
    list->ClearRenderTargetView(s.handle, black, 0, nullptr);
    list->OMSetRenderTargets(1, &s.handle, FALSE, nullptr);
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(topology);
    return s;
}

/// Raw, structured and typed buffer views in one table.
static void buffer_views()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 3, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
ByteAddressBuffer raw : register(t0);
StructuredBuffer<float2> structured : register(t1);
Buffer<float4> typed : register(t2);
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    return float4(asfloat(raw.Load(4)), structured[1].y, typed[1].z, 1);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12Resource *upload =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 4096, D3D12_RESOURCE_STATE_GENERIC_READ);
    float *data = nullptr;
    T(upload->Map(0, nullptr, (void **)&data));
    for (int i = 0; i < 64; i++) {
        data[i] = (i % 4 + 1) * 0.125f;
    }
    upload->Unmap(0, nullptr);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 3,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        heap->GetCPUDescriptorHandleForHeapStart();
    D3D12_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    srv.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
    srv.Format = DXGI_FORMAT_R32_TYPELESS;
    srv.Buffer.NumElements = 16;
    srv.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_RAW;
    device->CreateShaderResourceView(upload, &srv, cpu);
    cpu.ptr += step;
    srv.Format = DXGI_FORMAT_UNKNOWN;
    srv.Buffer.StructureByteStride = 8;
    srv.Buffer.Flags = D3D12_BUFFER_SRV_FLAG_NONE;
    device->CreateShaderResourceView(upload, &srv, cpu);
    cpu.ptr += step;
    srv.Format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    srv.Buffer.StructureByteStride = 0;
    device->CreateShaderResourceView(upload, &srv, cpu);
    Stage s = stage_begin(root, pipeline);
    list->SetDescriptorHeaps(1, &heap);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("buffer-views", s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// The same direction in a cube and the second cube of an array must
/// read faces six slices apart.
static void image_views()
{
    D3D12_DESCRIPTOR_RANGE ranges[2] = {
        {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 4, 0, 0, 0},
        {D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, 1, 0, 0, 0},
    };
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {1, &ranges[0]};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[1].DescriptorTable = {1, &ranges[1]};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
Texture2D chain : register(t0);
Texture2DArray layers : register(t1);
TextureCube cube : register(t2);
TextureCubeArray cubes : register(t3);
SamplerState nearest : register(s0);
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    float r = chain.SampleLevel(nearest, uv, 1).r;
    float g = layers.SampleLevel(nearest, float3(uv, 1), 0).g;
    float b = cube.SampleLevel(nearest, float3(0, 1, 0), 0).b;
    float a = cubes.SampleLevel(nearest, float4(0, 1, 0, 1), 0).a;
    return float4(r, g, b, a);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);

    // Each subresource holds its index in every channel, in sixteenths.
    ID3D12Resource *upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 1 << 20,
                                    D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned char *bytes = nullptr;
    T(upload->Map(0, nullptr, (void **)&bytes));
    UINT64 at = 0;
    auto make = [&](UINT layers_count, UINT mips) {
        D3D12_RESOURCE_DESC d = {};
        d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        d.Width = d.Height = 4;
        d.DepthOrArraySize = (UINT16)layers_count;
        d.MipLevels = (UINT16)mips;
        d.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        d.SampleDesc.Count = 1;
        D3D12_HEAP_PROPERTIES hp = {D3D12_HEAP_TYPE_DEFAULT};
        ID3D12Resource *out = nullptr;
        T(device->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &d,
                                          D3D12_RESOURCE_STATE_COPY_DEST,
                                          nullptr, IID_PPV_ARGS(&out)));
        for (UINT s = 0; s < layers_count * mips; s++) {
            UINT mip = s % mips;
            UINT size = 4 >> mip;
            for (UINT y = 0; y < size; y++) {
                memset(bytes + at + 256 * y, (s + 1) * 16, size * 4);
            }
            D3D12_TEXTURE_COPY_LOCATION to = {
                out, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
            to.SubresourceIndex = s;
            D3D12_TEXTURE_COPY_LOCATION from = {
                upload, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
            from.PlacedFootprint.Offset = at;
            from.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, size,
                                              size, 1, 256};
            list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
            at += 1024 + 512;
        }
        transition(out, D3D12_RESOURCE_STATE_COPY_DEST,
                   D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        return out;
    };
    ID3D12Resource *chain = make(1, 3), *layers = make(2, 1),
                   *cube = make(12, 1);
    upload->Unmap(0, nullptr);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *samplers =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        heap->GetCPUDescriptorHandleForHeapStart();
    device->CreateShaderResourceView(chain, nullptr, cpu);
    cpu.ptr += step;
    device->CreateShaderResourceView(layers, nullptr, cpu);
    cpu.ptr += step;
    D3D12_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    srv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    srv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBE;
    srv.TextureCube.MipLevels = 1;
    device->CreateShaderResourceView(cube, &srv, cpu);
    cpu.ptr += step;
    srv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBEARRAY;
    srv.TextureCubeArray = {0, 1, 0, 2, 0};
    device->CreateShaderResourceView(cube, &srv, cpu);
    D3D12_SAMPLER_DESC sampler = {};
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    sampler.AddressU = sampler.AddressV = sampler.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_WRAP;
    sampler.MaxLOD = D3D12_FLOAT32_MAX;
    device->CreateSampler(&sampler,
                          samplers->GetCPUDescriptorHandleForHeapStart());
    Stage s = stage_begin(root, pipeline);
    ID3D12DescriptorHeap *both[] = {heap, samplers};
    list->SetDescriptorHeaps(2, both);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->SetGraphicsRootDescriptorTable(
        1, samplers->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("image-views", s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// A 4x target resolved, and depth read back through its own view.
static void multisample()
{
    D3D12_ROOT_SIGNATURE_DESC root_desc = {0, nullptr, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(
        "float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target { return float4(0.5, 0.25, 1, 1); }",
        "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps, 4);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    Stage s = stage_begin(root, pipeline, 4);
    list->DrawInstanced(3, 1, 0, 0);
    ID3D12Resource *single =
        texture(DXGI_FORMAT_R8G8B8A8_UNORM, 16, D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_RESOLVE_DEST);
    transition(s.target, D3D12_RESOURCE_STATE_RENDER_TARGET,
               D3D12_RESOURCE_STATE_RESOLVE_SOURCE);
    list->ResolveSubresource(single, 0, s.target, 0,
                             DXGI_FORMAT_R8G8B8A8_UNORM);
    read_target("resolve", single, D3D12_RESOURCE_STATE_RESOLVE_DEST);
}

/// Geometry and tessellation stages, reading a root CBV.
static void stages()
{
    // Through a table, as games bind constants to hull and domain shaders.
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_CBV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(R"(
cbuffer C : register(b0) { float4 shift; };
float4 main(uint id : SV_VertexID) : POSITION { return float4(float2((id << 1) & 2, id & 2) * float2(2, -2) + float2(-1, 1) + shift.xy, 0, 1); }
)",
                      "vs_5_1");
    auto ps = compile(R"(
cbuffer C : register(b0) { float4 shift; };
float4 main(float4 p : SV_Position) : SV_Target { return float4(shift.zw, 0.5, 1); }
)",
                      "ps_5_1");
    auto gs = compile(R"(
cbuffer C : register(b0) { float4 shift; };
struct V { float4 p : SV_Position; };
[maxvertexcount(3)]
void main(triangle float4 input[3] : POSITION, inout TriangleStream<V> out_stream) {
    for (int i = 0; i < 3; i++) { V v; v.p = input[i] + float4(shift.x * 0, 0, 0, 0); out_stream.Append(v); }
}
)",
                      "gs_5_1");
    auto hs = compile(R"(
cbuffer C : register(b0) { float4 shift; };
struct Patch { float edges[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
struct V { float4 p : POSITION; };
Patch constants(InputPatch<V, 3> p) { Patch o; o.edges[0] = o.edges[1] = o.edges[2] = 2 + shift.x; o.inside = 2; return o; }
[domain("tri")] [partitioning("integer")] [outputtopology("triangle_cw")] [outputcontrolpoints(3)] [patchconstantfunc("constants")]
V main(InputPatch<V, 3> p, uint i : SV_OutputControlPointID) { return p[i]; }
)",
                      "hs_5_1");
    auto ds = compile(R"(
cbuffer C : register(b0) { float4 shift; };
struct Patch { float edges[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
struct V { float4 p : POSITION; };
[domain("tri")]
float4 main(Patch patch_data, float3 at : SV_DomainLocation, const OutputPatch<V, 3> p) : SV_Position {
    return p[0].p * at.x + p[1].p * at.y + p[2].p * at.z + float4(shift.x, 0, 0, 0);
}
)",
                      "ds_5_1");
    ID3D12Resource *upload =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 4096, D3D12_RESOURCE_STATE_GENERIC_READ);
    float *data = nullptr;
    T(upload->Map(0, nullptr, (void **)&data));
    data[0] = data[1] = 0;
    data[2] = 0.25f;
    data[3] = 0.75f;
    upload->Unmap(0, nullptr);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_CONSTANT_BUFFER_VIEW_DESC constants = {upload->GetGPUVirtualAddress(),
                                                 256};
    device->CreateConstantBufferView(
        &constants, heap->GetCPUDescriptorHandleForHeapStart());
    auto geometry_desc = pipeline_desc(root, vs, ps);
    geometry_desc.GS = gs.bytes;
    ID3D12PipelineState *geometry_pipeline = graphics_pipeline(geometry_desc);
    Stage s = stage_begin(root, geometry_pipeline);
    list->SetDescriptorHeaps(1, &heap);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("geometry", s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    auto patch_desc = pipeline_desc(root, vs, ps);
    patch_desc.HS = hs.bytes;
    patch_desc.DS = ds.bytes;
    patch_desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_PATCH;
    ID3D12PipelineState *patch_pipeline = graphics_pipeline(patch_desc);
    Stage p = stage_begin(root, patch_pipeline, 1,
                          D3D_PRIMITIVE_TOPOLOGY_3_CONTROL_POINT_PATCHLIST);
    list->SetDescriptorHeaps(1, &heap);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("tessellation", p.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// Typed buffer UAVs, written and read back through R32_UINT, with a counter.
static void typed_unordered()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 3, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWBuffer<float4> colors : register(u0);
RWBuffer<uint> numbers : register(u1);
RWStructuredBuffer<uint2> counted : register(u2);
[numthreads(1, 1, 1)]
void main() {
    colors[1] = float4(0.25, 0.5, 0.75, 1);
    numbers[1] = numbers[1] + 7;
    uint at = counted.IncrementCounter();
    counted[at] = uint2(at + 1, 0xabc);
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    ID3D12Resource *memory = buffer(D3D12_HEAP_TYPE_DEFAULT, 8192,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 3,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        heap->GetCPUDescriptorHandleForHeapStart();
    D3D12_UNORDERED_ACCESS_VIEW_DESC uav = {};
    uav.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
    uav.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    uav.Buffer.NumElements = 4;
    device->CreateUnorderedAccessView(memory, nullptr, &uav, cpu);
    cpu.ptr += step;
    uav.Format = DXGI_FORMAT_R32_UINT;
    uav.Buffer.FirstElement = 4;
    device->CreateUnorderedAccessView(memory, nullptr, &uav, cpu);
    cpu.ptr += step;
    uav.Format = DXGI_FORMAT_UNKNOWN;
    uav.Buffer.FirstElement = 4;
    uav.Buffer.StructureByteStride = 8;
    uav.Buffer.CounterOffsetInBytes = 4096;
    device->CreateUnorderedAccessView(memory, memory, &uav, cpu);
    list->SetDescriptorHeaps(1, &heap);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->Dispatch(1, 1, 1);
    read_buffer("typed-uav", memory, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 12);
}

/// Occlusion counted and reduced to a boolean, a timestamp's order, and a
/// predicate read from a resolved result.
static void queries()
{
    D3D12_ROOT_SIGNATURE_DESC root_desc = {0, nullptr, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(
        "float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target { return float4(0, 0, 1, 1); }",
        "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    D3D12_QUERY_HEAP_DESC occlusion_desc = {D3D12_QUERY_HEAP_TYPE_OCCLUSION, 3};
    D3D12_QUERY_HEAP_DESC time_desc = {D3D12_QUERY_HEAP_TYPE_TIMESTAMP, 2};
    ID3D12QueryHeap *occlusion = nullptr, *times = nullptr;
    T(device->CreateQueryHeap(&occlusion_desc, IID_PPV_ARGS(&occlusion)));
    T(device->CreateQueryHeap(&time_desc, IID_PPV_ARGS(&times)));
    ID3D12Resource *results =
        buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_STATE_COPY_DEST);
    ID3D12Resource *predicate =
        buffer(D3D12_HEAP_TYPE_DEFAULT, 4096, D3D12_RESOURCE_STATE_COPY_DEST);
    Stage s = stage_begin(root, pipeline);
    list->EndQuery(times, D3D12_QUERY_TYPE_TIMESTAMP, 0);
    list->BeginQuery(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 0);
    list->DrawInstanced(3, 1, 0, 0);
    list->EndQuery(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 0);
    list->BeginQuery(occlusion, D3D12_QUERY_TYPE_BINARY_OCCLUSION, 1);
    list->DrawInstanced(3, 1, 0, 0);
    list->EndQuery(occlusion, D3D12_QUERY_TYPE_BINARY_OCCLUSION, 1);
    list->BeginQuery(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 2);
    list->EndQuery(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 2);
    list->EndQuery(times, D3D12_QUERY_TYPE_TIMESTAMP, 1);
    list->ResolveQueryData(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 0, 1, results,
                           0);
    list->ResolveQueryData(occlusion, D3D12_QUERY_TYPE_BINARY_OCCLUSION, 1, 1,
                           results, 8);
    list->ResolveQueryData(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 2, 1, results,
                           16);
    list->ResolveQueryData(times, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, results,
                           64);
    list->ResolveQueryData(occlusion, D3D12_QUERY_TYPE_OCCLUSION, 0, 1,
                           predicate, 0);
    transition(predicate, D3D12_RESOURCE_STATE_COPY_DEST,
               D3D12_RESOURCE_STATE_PREDICATION);
    // Samples passed, so a draw predicated on nonzero is hidden: only the clear
    // shows.
    FLOAT green[4] = {0, 1, 0, 1};
    list->ClearRenderTargetView(s.handle, green, 0, nullptr);
    list->SetPredication(predicate, 0, D3D12_PREDICATION_OP_NOT_EQUAL_ZERO);
    list->DrawInstanced(3, 1, 0, 0);
    list->SetPredication(nullptr, 0, D3D12_PREDICATION_OP_EQUAL_ZERO);
    read_target("query-predicate", s.target,
                D3D12_RESOURCE_STATE_RENDER_TARGET);
    unsigned long long *data = nullptr;
    T(results->Map(0, nullptr, (void **)&data));
    printf("query-occlusion,%llu,%llu,%llu\n", data[0], data[1], data[2]);
    printf("query-time,%d\n", data[9] >= data[8] && data[8] != 0 ? 1 : 0);
    UINT64 hertz = 0;
    T(queue->GetTimestampFrequency(&hertz));
    printf("query-frequency,%d\n", hertz != 0);
    results->Unmap(0, nullptr);
}

/// A flip-model swap chain shows a solid colour, read by the host's capture.
/// A depth clear by rectangle keeps the draw off half of the target, and a
/// view's component mapping rearranges what it reads.
/// Depth in a typeless resource of the given format, through a typed view.
static void depth_and_mapping(DXGI_FORMAT storage, DXGI_FORMAT format,
                              const char *name)
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
Texture2D<float4> image : register(t0);
float4 main(float4 position : SV_Position) : SV_Target {
    return image.Load(int3(0, 0, 0));
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    desc.DepthStencilState.DepthEnable = TRUE;
    desc.DepthStencilState.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
    desc.DepthStencilState.DepthFunc = D3D12_COMPARISON_FUNC_LESS;
    desc.DSVFormat = format;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);

    ID3D12Resource *image = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 4,
                                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                    D3D12_RESOURCE_STATE_RENDER_TARGET);
    // A displayable target's heap starts resident like any other, so the
    // app can evict it and bring it back.
    ID3D12Pageable *pageable = image;
    T(device->Evict(1, &pageable));
    T(device->MakeResident(1, &pageable));
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    device->CreateRenderTargetView(image, nullptr,
                                   rtv->GetCPUDescriptorHandleForHeapStart());
    FLOAT color[4] = {0.25f, 0.5f, 0.75f, 0.125f};
    list->ClearRenderTargetView(rtv->GetCPUDescriptorHandleForHeapStart(),
                                color, 0, nullptr);
    transition(image, D3D12_RESOURCE_STATE_RENDER_TARGET,
               D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_SHADER_RESOURCE_VIEW_DESC srv = {};
    srv.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    srv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    srv.Shader4ComponentMapping = D3D12_ENCODE_SHADER_4_COMPONENT_MAPPING(
        2, 1, D3D12_SHADER_COMPONENT_MAPPING_FORCE_VALUE_0,
        D3D12_SHADER_COMPONENT_MAPPING_FORCE_VALUE_1);
    srv.Texture2D.MipLevels = 1;
    device->CreateShaderResourceView(
        image, &srv, heap->GetCPUDescriptorHandleForHeapStart());

    // Typeless, as games make depth they also sample.
    ID3D12Resource *depth =
        texture(storage, 16, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                D3D12_RESOURCE_STATE_DEPTH_WRITE);
    ID3D12DescriptorHeap *dsv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE depth_view =
        dsv->GetCPUDescriptorHandleForHeapStart();
    D3D12_DEPTH_STENCIL_VIEW_DESC typed = {format,
                                           D3D12_DSV_DIMENSION_TEXTURE2D};
    device->CreateDepthStencilView(depth, &typed, depth_view);
    Stage s = stage_begin(root, pipeline);
    list->ClearDepthStencilView(depth_view, D3D12_CLEAR_FLAG_DEPTH, 1, 0, 0,
                                nullptr);
    D3D12_RECT half = {0, 0, 8, 16};
    list->ClearDepthStencilView(depth_view, D3D12_CLEAR_FLAG_DEPTH, 0, 0, 1,
                                &half);
    // The draw tests against a copy, made a plane at a time as OpenGL
    // through the Compatibility Pack copies depth and stencil.
    ID3D12Resource *copy =
        texture(storage, 16, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                D3D12_RESOURCE_STATE_COPY_DEST);
    transition(depth, D3D12_RESOURCE_STATE_DEPTH_WRITE,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    UINT planes = format == DXGI_FORMAT_D24_UNORM_S8_UINT ? 2 : 1;
    for (UINT plane = 0; plane < planes; plane++) {
        D3D12_TEXTURE_COPY_LOCATION to = {copy};
        D3D12_TEXTURE_COPY_LOCATION from = {depth};
        to.SubresourceIndex = from.SubresourceIndex = plane;
        list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    }
    transition(copy, D3D12_RESOURCE_STATE_COPY_DEST,
               D3D12_RESOURCE_STATE_DEPTH_WRITE);
    device->CreateDepthStencilView(copy, &typed, depth_view);
    list->OMSetRenderTargets(1, &s.handle, FALSE, &depth_view);
    list->SetDescriptorHeaps(1, &heap);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target(name, s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// A texture uploaded by a copy and read through a view of another format,
/// loaded and sampled: an alpha-only glyph cache, or sRGB colors.
static void texture_reads(DXGI_FORMAT storage, DXGI_FORMAT copied,
                          DXGI_FORMAT format, const char *name)
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_STATIC_SAMPLER_DESC point = {};
    point.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    point.AddressU = point.AddressV = point.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    point.MaxLOD = D3D12_FLOAT32_MAX;
    point.ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;
    ID3D12RootSignature *root =
        make_root({1, &parameter, 1, &point, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
Texture2D<float4> glyphs : register(t0);
SamplerState nearest : register(s0);
float4 main(float4 position : SV_Position) : SV_Target {
    float4 a = glyphs.Load(int3(1, 0, 0));
    float4 b = glyphs.Sample(nearest, float2(0.625, 0.875));
    return float4(a.a, b.a, a.r, b.g + 0.5);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12Resource *upload =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 1024, D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned char *bytes = nullptr;
    T(upload->Map(0, nullptr, (void **)&bytes));
    for (int i = 0; i < 1024; i++) {
        bytes[i] = (unsigned char)(i * 37 + 11);
    }
    upload->Unmap(0, nullptr);
    ID3D12Resource *glyphs = texture(storage, 4, D3D12_RESOURCE_FLAG_NONE,
                                     D3D12_RESOURCE_STATE_COPY_DEST);
    D3D12_TEXTURE_COPY_LOCATION to = {
        glyphs, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    D3D12_TEXTURE_COPY_LOCATION from = {
        upload, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    from.PlacedFootprint.Footprint = {copied, 4, 4, 1, 256};
    list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    transition(glyphs, D3D12_RESOURCE_STATE_COPY_DEST,
               D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_SHADER_RESOURCE_VIEW_DESC view = {};
    view.Format = format;
    view.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
    view.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    view.Texture2D.MipLevels = 1;
    device->CreateShaderResourceView(
        glyphs, &view, heap->GetCPUDescriptorHandleForHeapStart());
    Stage s = stage_begin(root, pipeline);
    list->SetDescriptorHeaps(1, &heap);
    list->SetGraphicsRootDescriptorTable(
        0, heap->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target(name, s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// A vertex shader reading no input at all, with no input layout, still
/// draws: one point at the center of a pixel.
static void inputless_vertices()
{
    ID3D12RootSignature *root =
        make_root({0, nullptr, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(R"(
float4 main() : SV_Position { return float4(0.0625, -0.0625, 0, 1); }
)",
                      "vs_5_1");
    auto ps = compile(R"(
float4 main() : SV_Target { return float4(0.25, 0.5, 0.75, 1); }
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    Stage s = stage_begin(root, pipeline, 1, D3D_PRIMITIVE_TOPOLOGY_POINTLIST);
    list->DrawInstanced(1, 1, 0, 0);
    read_target("inputless-vertices", s.target,
                D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// A pixel shader returning early from one branch writes only what that
/// branch wrote.
static void early_return()
{
    ID3D12RootSignature *root =
        make_root({0, nullptr, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
float4 main(float4 p : SV_Position) : SV_Target {
    float4 color = float4(0, 0.5, 0, 1);
    [branch] if (p.x < 8) { return float4(1, 0, 0.25, 1); }
    color.b = p.y / 16;
    return color;
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    Stage s = stage_begin(root, pipeline);
    list->DrawInstanced(3, 1, 0, 0);
    read_target("early-return", s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// Logic operations on an integer target, keeping to its channels' bits.
static void logic_ops()
{
    ID3D12RootSignature *root =
        make_root({0, nullptr, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
uint4 main(float4 position : SV_Position) : SV_Target {
    return uint4(0xf0, 0x33, 0xaa, 0x0f);
}
)",
                      "ps_5_1");
    const D3D12_LOGIC_OP ops[] = {D3D12_LOGIC_OP_XOR,
                                  D3D12_LOGIC_OP_COPY_INVERTED,
                                  D3D12_LOGIC_OP_NAND, D3D12_LOGIC_OP_SET};
    for (D3D12_LOGIC_OP op : ops) {
        auto desc = pipeline_desc(root, vs, ps);
        desc.BlendState.RenderTarget[0].LogicOpEnable = TRUE;
        desc.BlendState.RenderTarget[0].LogicOp = op;
        desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UINT;
        ID3D12PipelineState *pipeline = graphics_pipeline(desc);
        ID3D12Resource *target =
            texture(DXGI_FORMAT_R8G8B8A8_UINT, 16,
                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_RENDER_TARGET);
        ID3D12DescriptorHeap *rtv =
            descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
        D3D12_CPU_DESCRIPTOR_HANDLE handle =
            rtv->GetCPUDescriptorHandleForHeapStart();
        device->CreateRenderTargetView(target, nullptr, handle);
        FLOAT start[4] = {0xcc, 0x55, 0xff, 0x01};
        list->ClearRenderTargetView(handle, start, 0, nullptr);
        list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
        D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
        D3D12_RECT scissor = {0, 0, 16, 16};
        list->RSSetViewports(1, &viewport);
        list->RSSetScissorRects(1, &scissor);
        list->SetGraphicsRootSignature(root);
        list->SetPipelineState(pipeline);
        list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list->DrawInstanced(3, 1, 0, 0);
        read_target("logic", target, D3D12_RESOURCE_STATE_RENDER_TARGET);
    }
}

/// Relaxed format casting: an RGBA8 texture listing R32_UINT and
/// R8G8B8A8_UINT, written as each by a UAV and by a render target, reads back
/// the bytes written through an RGBA8 view.
static void relaxed_casting()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS12 options = {};
    ID3D12Device10 *device10 = nullptr;
    if (FAILED(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12,
                                           &options, sizeof(options))) ||
        !options.RelaxedFormatCastingSupported ||
        FAILED(device->QueryInterface(IID_PPV_ARGS(&device10)))) {
        printf("relaxed-casting,0\n");
        return;
    }
    const DXGI_FORMAT formats[3] = {DXGI_FORMAT_R8G8B8A8_UNORM,
                                    DXGI_FORMAT_R32_UINT,
                                    DXGI_FORMAT_R8G8B8A8_UINT};
    D3D12_HEAP_PROPERTIES heap_type = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC1 texture_desc = {};
    texture_desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    texture_desc.Width = texture_desc.Height = 4;
    texture_desc.DepthOrArraySize = texture_desc.MipLevels = 1;
    texture_desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    texture_desc.SampleDesc.Count = 1;
    texture_desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS |
                         D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    ID3D12Resource *colors[2] = {};
    for (ID3D12Resource *&color : colors) {
        T(device10->CreateCommittedResource3(
            &heap_type, D3D12_HEAP_FLAG_NONE, &texture_desc,
            D3D12_BARRIER_LAYOUT_COMMON, nullptr, nullptr, 3, formats,
            IID_PPV_ARGS(&color)));
    }
    D3D12_DESCRIPTOR_RANGE ranges[2] = {
        {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 0, 0, 0},
        {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0, 1}};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {2, ranges};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {1, 0};
    ID3D12RootSignature *root =
        make_root({2, parameters, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    static const char *const sources[2] = {
        R"(RWTexture2D<uint> image : register(u0);
[numthreads(1, 1, 1)] void main() { image[uint2(1, 1)] = 0x80402010u; })",
        R"(Texture2D<float4> image : register(t0);
RWByteAddressBuffer output : register(u1);
[numthreads(1, 1, 1)] void main() {
    uint4 c = uint4(round(image.Load(int3(1, 1, 0)) * 255.0f));
    output.Store(0, c.r | c.g << 8 | c.b << 16 | c.a << 24);
})"};
    ID3D12PipelineState *pipelines[2] = {};
    for (int i = 0; i < 2; i++) {
        auto cs = compile(sources[i], "cs_5_1");
        pipelines[i] = compute_pipeline(root, cs);
    }
    ID3D12DescriptorHeap *heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    D3D12_CPU_DESCRIPTOR_HANDLE uav =
        heap->GetCPUDescriptorHandleForHeapStart();
    D3D12_CPU_DESCRIPTOR_HANDLE srv = {
        uav.ptr + device->GetDescriptorHandleIncrementSize(
                      D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)};
    ID3D12Resource *out = buffer(D3D12_HEAP_TYPE_DEFAULT, 256,
                                 D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                 D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto run = [&](int pipeline) {
        list->SetDescriptorHeaps(1, &heap);
        list->SetComputeRootSignature(root);
        list->SetPipelineState(pipelines[pipeline]);
        list->SetComputeRootDescriptorTable(
            0, heap->GetGPUDescriptorHandleForHeapStart());
        list->SetComputeRootUnorderedAccessView(1, out->GetGPUVirtualAddress());
        list->Dispatch(1, 1, 1);
    };
    auto read = [&](ID3D12Resource *color, D3D12_RESOURCE_STATES state,
                    const char *name) {
        D3D12_SHADER_RESOURCE_VIEW_DESC view = {};
        view.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        view.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
        view.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.Texture2D.MipLevels = 1;
        device->CreateShaderResourceView(color, &view, srv);
        transition(color, state,
                   D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        run(1);
        read_buffer(name, out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 1);
    };

    // A UAV writes the texel as R32_UINT.
    D3D12_UNORDERED_ACCESS_VIEW_DESC word = {};
    word.Format = DXGI_FORMAT_R32_UINT;
    word.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    device->CreateUnorderedAccessView(colors[0], nullptr, &word, uav);
    transition(colors[0], D3D12_RESOURCE_STATE_COMMON,
               D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    run(0);
    read(colors[0], D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "cast-uav");

    // A render target writes it as R8G8B8A8_UINT.
    ID3D12RootSignature *plain =
        make_root({0, nullptr, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
uint4 main(float4 position : SV_Position) : SV_Target {
    return uint4(0x10, 0x20, 0x40, 0x80);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(plain, vs, ps);
    desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UINT;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    D3D12_RENDER_TARGET_VIEW_DESC target = {DXGI_FORMAT_R8G8B8A8_UINT,
                                            D3D12_RTV_DIMENSION_TEXTURE2D};
    device->CreateRenderTargetView(colors[1], &target, handle);
    transition(colors[1], D3D12_RESOURCE_STATE_COMMON,
               D3D12_RESOURCE_STATE_RENDER_TARGET);
    list->OMSetRenderTargets(1, &handle, FALSE, nullptr);
    D3D12_VIEWPORT viewport = {0, 0, 4, 4, 0, 1};
    D3D12_RECT scissor = {0, 0, 4, 4};
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(plain);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    list->DrawInstanced(3, 1, 0, 0);
    read(colors[1], D3D12_RESOURCE_STATE_RENDER_TARGET, "cast-target");
    // An R16_UNORM depth image listing D16_UNORM, as Dozen makes them: a
    // depth view clears it, and its texels copy out as R16.
    const DXGI_FORMAT depth_formats[2] = {DXGI_FORMAT_R16_UNORM,
                                          DXGI_FORMAT_D16_UNORM};
    D3D12_RESOURCE_DESC1 depth_desc = texture_desc;
    depth_desc.Format = DXGI_FORMAT_R16_UNORM;
    depth_desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
    ID3D12Resource *depth = nullptr;
    T(device10->CreateCommittedResource3(
        &heap_type, D3D12_HEAP_FLAG_NONE, &depth_desc,
        D3D12_BARRIER_LAYOUT_COMMON, nullptr, nullptr, 2, depth_formats,
        IID_PPV_ARGS(&depth)));
    ID3D12DescriptorHeap *dsv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE ds = dsv->GetCPUDescriptorHandleForHeapStart();
    D3D12_DEPTH_STENCIL_VIEW_DESC depth_view = {DXGI_FORMAT_D16_UNORM,
                                                D3D12_DSV_DIMENSION_TEXTURE2D};
    device->CreateDepthStencilView(depth, &depth_view, ds);
    transition(depth, D3D12_RESOURCE_STATE_COMMON,
               D3D12_RESOURCE_STATE_DEPTH_WRITE);
    D3D12_RECT corner = {2, 2, 4, 4};
    list->ClearDepthStencilView(ds, D3D12_CLEAR_FLAG_DEPTH, 0.5f, 0, 1,
                                &corner);
    ID3D12Resource *staging =
        buffer(D3D12_HEAP_TYPE_READBACK, 1024, D3D12_RESOURCE_STATE_COPY_DEST);
    transition(depth, D3D12_RESOURCE_STATE_DEPTH_WRITE,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION from = {
        depth, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    D3D12_TEXTURE_COPY_LOCATION to = {staging,
                                      D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    to.PlacedFootprint.Footprint = {DXGI_FORMAT_R16_UNORM, 4, 4, 1, 256};
    list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    submit();
    unsigned short *texels = nullptr;
    T(staging->Map(0, nullptr, (void **)&texels));
    printf("cast-depth,%04x\n", texels[128 * 3 + 3]);
    staging->Unmap(0, nullptr);
}

/// Target-independent rasterization: one shading per pixel at the forced
/// count, its coverage read into a single-sample target. The edge runs through
/// the pixel read first, so the standard sample positions cover two of four and
/// three of eight. WARP shades such a pixel with one bit set, so only hardware
/// checks the edge.
static void independent_rasterization(bool hardware)
{
    ID3D12RootSignature *root =
        make_root({0, nullptr, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 corner[3] = {float2(-1, 1), float2(1.125, 1), float2(-1, -1.125)};
    return float4(corner[id], 0, 1);
}
)",
                      "vs_5_1");
    auto ps = compile(R"(
float4 main(float4 position : SV_Position, uint mask : SV_Coverage) : SV_Target {
    return float4(countbits(mask) / 8.0, 0.5, 0.25, 1);
}
)",
                      "ps_5_1");
    const UINT counts[] = {4, 8};
    for (UINT samples : counts) {
        auto desc = pipeline_desc(root, vs, ps);
        desc.RasterizerState.ForcedSampleCount = samples;
        ID3D12PipelineState *pipeline = graphics_pipeline(desc);
        Stage s = stage_begin(root, pipeline);
        list->DrawInstanced(3, 1, 0, 0);
        ID3D12Resource *staging = buffer(D3D12_HEAP_TYPE_READBACK, 256 * 16,
                                         D3D12_RESOURCE_STATE_COPY_DEST);
        transition(s.target, D3D12_RESOURCE_STATE_RENDER_TARGET,
                   D3D12_RESOURCE_STATE_COPY_SOURCE);
        D3D12_TEXTURE_COPY_LOCATION from = {
            s.target, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        D3D12_TEXTURE_COPY_LOCATION to = {
            staging, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        to.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, 16, 16, 1,
                                        256};
        list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
        submit();
        unsigned *pixels = nullptr;
        T(staging->Map(0, nullptr, (void **)&pixels));
        printf("independent,%08x\n", pixels[64 + 3]);
        unsigned edge = pixels[64 * 8 + 8] & 255;
        staging->Unmap(0, nullptr);
        if (hardware && edge != (samples == 4 ? 0x40u : 0x60u)) {
            printf("independent-edge,%u,%02x\n", samples, edge);
            fail("independent-edge", E_FAIL);
        }
    }
}

/// Sixteen forced samples with no target: each pixel shades once with the whole
/// mask. An edge runs through one pixel, whose mask the standard positions
/// give.
static void forced_sixteen(bool hardware)
{
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 corner[3] = {float2(-1, 1), float2(1.125, 1), float2(-1, -1.125)};
    return float4(corner[id], 0, 1);
}
)",
                      "vs_5_1");
    auto ps = compile(R"(
RWByteAddressBuffer output : register(u0);
void main(float4 position : SV_Position, uint mask : SV_Coverage) {
    uint at = (uint(position.y) * 16 + uint(position.x)) * 8;
    output.Store(at, mask);
    output.InterlockedAdd(at + 4, 1);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    desc.NumRenderTargets = 0;
    desc.RTVFormats[0] = DXGI_FORMAT_UNKNOWN;
    desc.RasterizerState.ForcedSampleCount = 16;
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12Resource *words = buffer(D3D12_HEAP_TYPE_DEFAULT, 65536,
                                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};
    list->OMSetRenderTargets(0, nullptr, FALSE, nullptr);
    list->RSSetViewports(1, &viewport);
    list->RSSetScissorRects(1, &scissor);
    list->SetGraphicsRootSignature(root);
    list->SetPipelineState(pipeline);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    list->SetGraphicsRootUnorderedAccessView(0, words->GetGPUVirtualAddress());
    list->DrawInstanced(3, 1, 0, 0);
    ID3D12Resource *staging =
        buffer(D3D12_HEAP_TYPE_READBACK, 4096, D3D12_RESOURCE_STATE_COPY_DEST);
    transition(words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    list->CopyBufferRegion(staging, 0, words, 0, 4096);
    submit();
    unsigned *data = nullptr;
    T(staging->Map(0, nullptr, (void **)&data));
    const unsigned *whole = data + (1 * 16 + 3) * 2,
                   *edge = data + (8 * 16 + 8) * 2;
    printf("forced-sixteen,%08x,%u\n", whole[0], whole[1]);
    unsigned mask = edge[0], count = edge[1];
    staging->Unmap(0, nullptr);
    if (hardware && (mask != 0x9e96 || count != 1)) {
        printf("forced-sixteen-edge,%08x,%u\n", mask, count);
        fail("forced-sixteen-edge", E_FAIL);
    }
}

/// A vertex shader writing a UAV, in the slot FL11_1 adds past eight.
static void vertex_writes()
{
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameter.Descriptor.ShaderRegister = 40;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(R"(
RWByteAddressBuffer output : register(u40);
float4 main(uint id : SV_VertexID) : SV_Position {
    output.Store(id * 4, 0x100 + id);
    float2 corner[3] = {float2(-1, 3), float2(3, 3), float2(-1, -1)};
    return float4(corner[id], 0, 1);
}
)",
                      "vs_5_1");
    auto ps = compile(R"(
float4 main() : SV_Target { return float4(0.25, 0.5, 0.75, 1); }
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12Resource *words = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    Stage s = stage_begin(root, pipeline);
    list->SetGraphicsRootUnorderedAccessView(0, words->GetGPUVirtualAddress());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("vertex-writes-target", s.target,
                D3D12_RESOURCE_STATE_RENDER_TARGET);
    read_buffer("vertex-writes", words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                3);
}

/// The 18 typed UAV load formats, through buffer and texture views, with a
/// write read back in the same thread.
static void typed_loads()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 2, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {1, &range};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {2, 0};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    ID3D12PipelineState *pipelines[3] = {};
    static const char *const types[3] = {"float4", "uint4", "int4"};
    for (int i = 0; i < 3; i++) {
        char source[640];
        snprintf(source, sizeof(source), R"(
RWBuffer<%s> elements : register(u0);
RWTexture2D<%s> image : register(u1);
RWByteAddressBuffer output : register(u2);
[numthreads(1, 1, 1)] void main() {
    %s a = elements[1];
    %s b = image[uint2(1, 1)];
    output.Store4(0, asuint(a));
    output.Store4(16, asuint(b));
    elements[2] = a;
    image[uint2(2, 2)] = b;
    output.Store4(32, asuint(elements[2]));
    output.Store4(48, asuint(image[uint2(2, 2)]));
}
)",
                 types[i], types[i], types[i], types[i]);
        auto cs = compile(source, "cs_5_1");
        pipelines[i] = compute_pipeline(root, cs);
    }
    static const struct {
        const char *name;
        DXGI_FORMAT format;
        int type;
    } rows[] = {
        {"r32g32b32a32f", DXGI_FORMAT_R32G32B32A32_FLOAT, 0},
        {"r32g32b32a32u", DXGI_FORMAT_R32G32B32A32_UINT, 1},
        {"r32g32b32a32s", DXGI_FORMAT_R32G32B32A32_SINT, 2},
        {"r16g16b16a16f", DXGI_FORMAT_R16G16B16A16_FLOAT, 0},
        {"r16g16b16a16u", DXGI_FORMAT_R16G16B16A16_UINT, 1},
        {"r16g16b16a16s", DXGI_FORMAT_R16G16B16A16_SINT, 2},
        {"r8g8b8a8", DXGI_FORMAT_R8G8B8A8_UNORM, 0},
        {"r8g8b8a8u", DXGI_FORMAT_R8G8B8A8_UINT, 1},
        {"r8g8b8a8s", DXGI_FORMAT_R8G8B8A8_SINT, 2},
        {"r32f", DXGI_FORMAT_R32_FLOAT, 0},
        {"r32u", DXGI_FORMAT_R32_UINT, 1},
        {"r32s", DXGI_FORMAT_R32_SINT, 2},
        {"r16f", DXGI_FORMAT_R16_FLOAT, 0},
        {"r16u", DXGI_FORMAT_R16_UINT, 1},
        {"r16s", DXGI_FORMAT_R16_SINT, 2},
        {"r8", DXGI_FORMAT_R8_UNORM, 0},
        {"r8u", DXGI_FORMAT_R8_UINT, 1},
        {"r8s", DXGI_FORMAT_R8_SINT, 2},
    };
    ID3D12DescriptorHeap *visible =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *cpu_heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    for (const auto &row : rows) {
        char name[48];
        D3D12_FEATURE_DATA_FORMAT_SUPPORT support = {row.format};
        T(device->CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, &support,
                                      sizeof(support)));
        snprintf(name, sizeof(name), "typed-load-support-%s", row.name);
        printf("%s,%d\n", name,
               (support.Support2 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD) != 0);
        ID3D12Resource *elements =
            buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        ID3D12Resource *output =
            buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                   D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                   D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        ID3D12Resource *image =
            texture(row.format, 8, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        D3D12_UNORDERED_ACCESS_VIEW_DESC view = {};
        view.Format = row.format;
        view.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
        view.Buffer.NumElements = 16;
        D3D12_CPU_DESCRIPTOR_HANDLE cpu =
            cpu_heap->GetCPUDescriptorHandleForHeapStart();
        device->CreateUnorderedAccessView(elements, nullptr, &view, cpu);
        view = {};
        view.Format = row.format;
        view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
        D3D12_CPU_DESCRIPTOR_HANDLE second = cpu;
        second.ptr += step;
        device->CreateUnorderedAccessView(image, nullptr, &view, second);
        device->CopyDescriptorsSimple(
            2, visible->GetCPUDescriptorHandleForHeapStart(), cpu,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        list->SetDescriptorHeaps(1, &visible);
        D3D12_GPU_DESCRIPTOR_HANDLE gpu =
            visible->GetGPUDescriptorHandleForHeapStart();
        D3D12_GPU_DESCRIPTOR_HANDLE gpu_image = gpu;
        gpu_image.ptr += step;
        if (row.type == 0) {
            FLOAT values[4] = {0.25f, 0.5f, 0.75f, 1};
            list->ClearUnorderedAccessViewFloat(gpu, cpu, elements, values, 0,
                                                nullptr);
            list->ClearUnorderedAccessViewFloat(gpu_image, second, image,
                                                values, 0, nullptr);
        } else {
            UINT values[4] = {1, 2, 3, 4};
            if (row.type == 2) {
                values[0] = (UINT)-1;
                values[2] = (UINT)-3;
            }
            list->ClearUnorderedAccessViewUint(gpu, cpu, elements, values, 0,
                                               nullptr);
            list->ClearUnorderedAccessViewUint(gpu_image, second, image, values,
                                               0, nullptr);
        }
        D3D12_RESOURCE_BARRIER barrier = {};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        list->ResourceBarrier(1, &barrier);
        list->SetComputeRootSignature(root);
        list->SetPipelineState(pipelines[row.type]);
        list->SetComputeRootDescriptorTable(0, gpu);
        list->SetComputeRootUnorderedAccessView(1,
                                                output->GetGPUVirtualAddress());
        list->Dispatch(1, 1, 1);
        list->ResourceBarrier(1, &barrier);
        snprintf(name, sizeof(name), "typed-load-%s", row.name);
        read_buffer(name, output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 16);
        image->Release();
        output->Release();
        elements->Release();
    }
}

/// Minimum and maximum reduction, across texels and across mips, with the
/// filter combinations Metal treats differently.
static void min_max_filtering()
{
    static const D3D12_FILTER filters[] = {
        D3D12_FILTER_MINIMUM_MIN_MAG_MIP_LINEAR,
        D3D12_FILTER_MAXIMUM_MIN_MAG_MIP_LINEAR,
        D3D12_FILTER_MINIMUM_MIN_MAG_MIP_POINT,
        D3D12_FILTER_MAXIMUM_MIN_MAG_MIP_POINT,
        D3D12_FILTER_MINIMUM_MIN_MAG_LINEAR_MIP_POINT,
        D3D12_FILTER_MAXIMUM_MIN_MAG_LINEAR_MIP_POINT,
        D3D12_FILTER_MINIMUM_MIN_MAG_POINT_MIP_LINEAR,
        D3D12_FILTER_MAXIMUM_MIN_MAG_POINT_MIP_LINEAR,
    };
    const UINT count = sizeof(filters) / sizeof(filters[0]);
    D3D12_STATIC_SAMPLER_DESC samplers[8] = {};
    for (UINT i = 0; i < count; i++) {
        samplers[i].Filter = filters[i];
        samplers[i].AddressU = samplers[i].AddressV = samplers[i].AddressW =
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
        samplers[i].MaxLOD = D3D12_FLOAT32_MAX;
        samplers[i].ShaderRegister = i;
    }
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {1, &range};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {0, 0};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, count, samplers,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
Texture2D<float4> image : register(t0);
SamplerState s0 : register(s0);
SamplerState s1 : register(s1);
SamplerState s2 : register(s2);
SamplerState s3 : register(s3);
SamplerState s4 : register(s4);
SamplerState s5 : register(s5);
SamplerState s6 : register(s6);
SamplerState s7 : register(s7);
RWByteAddressBuffer output : register(u0);
// Four texels of the top level, then towards a level of one color, either
// side of the rounding a point mip filter does.
void put(uint at, SamplerState s) {
    static const float levels[4] = {0, 0.25, 0.75, 1};
    for (uint l = 0; l < 4; l++) {
        uint value = uint(image.SampleLevel(s, float2(0.5, 0.5), levels[l]).r * 255 + 0.5);
        output.Store((at * 4 + l) * 4, value);
    }
}
[numthreads(1, 1, 1)] void main() {
    put(0, s0);
    put(1, s1);
    put(2, s2);
    put(3, s3);
    put(4, s4);
    put(5, s5);
    put(6, s6);
    put(7, s7);
    // What the clears left, unfiltered.
    for (uint t = 0; t < 4; t++) {
        output.Store((32 + t) * 4, uint(image.Load(int3(t % 2, t / 2, 0)).r * 255 + 0.5));
    }
    output.Store(36 * 4, uint(image.Load(int3(0, 0, 1)).r * 255 + 0.5));
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC image_desc = {};
    image_desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    image_desc.Width = image_desc.Height = 2;
    image_desc.DepthOrArraySize = 1;
    image_desc.MipLevels = 2;
    image_desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    image_desc.SampleDesc.Count = 1;
    image_desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    ID3D12Resource *image = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &image_desc,
                                      D3D12_RESOURCE_STATE_RENDER_TARGET,
                                      nullptr, IID_PPV_ARGS(&image)));
    ID3D12DescriptorHeap *targets =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2});
    UINT target_step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    D3D12_CPU_DESCRIPTOR_HANDLE target =
        targets->GetCPUDescriptorHandleForHeapStart();
    D3D12_RENDER_TARGET_VIEW_DESC view = {};
    view.Format = image_desc.Format;
    view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
    device->CreateRenderTargetView(image, &view, target);
    // The top level: 0x20, 0x40 over 0x60, 0x80.
    static const FLOAT reds[4] = {32 / 255.f, 64 / 255.f, 96 / 255.f,
                                  128 / 255.f};
    for (LONG i = 0; i < 4; i++) {
        D3D12_RECT rectangle = {i % 2, i / 2, i % 2 + 1, i / 2 + 1};
        FLOAT color[4] = {reds[i], 0, 0, 1};
        list->ClearRenderTargetView(target, color, 1, &rectangle);
    }
    view.Texture2D.MipSlice = 1;
    target.ptr += target_step;
    device->CreateRenderTargetView(image, &view, target);
    FLOAT low[4] = {200 / 255.f, 0, 0, 1};
    list->ClearRenderTargetView(target, low, 0, nullptr);
    transition(image, D3D12_RESOURCE_STATE_RENDER_TARGET,
               D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    ID3D12Resource *output = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *views =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    device->CreateShaderResourceView(
        image, nullptr, views->GetCPUDescriptorHandleForHeapStart());
    list->SetDescriptorHeaps(1, &views);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootDescriptorTable(
        0, views->GetGPUDescriptorHandleForHeapStart());
    list->SetComputeRootUnorderedAccessView(1, output->GetGPUVirtualAddress());
    list->Dispatch(1, 1, 1);
    read_buffer("min-max", output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                count * 4 + 5);
}

static ID3D12Resource *reserved(const D3D12_RESOURCE_DESC &desc,
                                D3D12_RESOURCE_STATES state)
{
    ID3D12Resource *out = nullptr;
    T(device->CreateReservedResource(&desc, state, nullptr,
                                     IID_PPV_ARGS(&out)));
    return out;
}

static ID3D12Heap *tile_pool(D3D12_HEAP_FLAGS flags, UINT tiles)
{
    D3D12_HEAP_DESC desc = {};
    desc.SizeInBytes = tiles * D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES;
    desc.Properties.Type = D3D12_HEAP_TYPE_DEFAULT;
    desc.Flags = flags;
    ID3D12Heap *heap = nullptr;
    T(device->CreateHeap(&desc, IID_PPV_ARGS(&heap)));
    return heap;
}

/// Maps `count` tiles from a coordinate to a heap's tiles; a flag of NULL or
/// REUSE_SINGLE_TILE acts as in D3D12.
static void map_tiles(ID3D12Resource *resource,
                      D3D12_TILED_RESOURCE_COORDINATE start, UINT count,
                      ID3D12Heap *heap, UINT offset,
                      D3D12_TILE_RANGE_FLAGS flag = D3D12_TILE_RANGE_FLAG_NONE)
{
    D3D12_TILE_REGION_SIZE size = {};
    size.NumTiles = count;
    queue->UpdateTileMappings(resource, 1, &start, &size, heap, 1, &flag,
                              &offset, &count, D3D12_TILE_MAPPING_FLAG_NONE);
}

/// Tier 2's rules on a reserved buffer: unmapped tiles read zero and drop
/// writes, tiles can alias, and a single tile can back a run.
static void tiled_buffer()
{
    D3D12_ROOT_PARAMETER parameters[3] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[0].Descriptor = {0, 0};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {1, 0};
    parameters[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameters[2].Constants = {0, 0, 1};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {3, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWByteAddressBuffer tiles : register(u0);
RWByteAddressBuffer output : register(u1);
cbuffer C : register(b0) { uint value; };
[numthreads(1, 1, 1)] void main() {
    if (value != 0) {
        for (uint t = 0; t < 4; t++) tiles.Store(t * 65536 + 16, value & 1 ? value : value + t);
    } else {
        for (uint t = 0; t < 4; t++) output.Store(t * 4, tiles.Load(t * 65536 + 16));
    }
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    D3D12_RESOURCE_DESC resource = {};
    resource.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    resource.Width = 4 * D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES;
    resource.Height = 1;
    resource.DepthOrArraySize = 1;
    resource.MipLevels = 1;
    resource.SampleDesc.Count = 1;
    resource.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    resource.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    ID3D12Resource *tiles =
        reserved(resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12Resource *other =
        reserved(resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12Heap *heap = tile_pool(D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, 8);
    ID3D12Resource *output = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto run = [&](const char *name, ID3D12Resource *which, UINT value) {
        list->SetComputeRootSignature(root);
        list->SetPipelineState(pipeline);
        list->SetComputeRootUnorderedAccessView(0,
                                                which->GetGPUVirtualAddress());
        list->SetComputeRootUnorderedAccessView(1,
                                                output->GetGPUVirtualAddress());
        D3D12_RESOURCE_BARRIER barrier = {};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        if (value != 0) {
            list->SetComputeRoot32BitConstant(2, value, 0);
            list->Dispatch(1, 1, 1);
            list->ResourceBarrier(1, &barrier);
            submit();
            list->SetComputeRootSignature(root);
            list->SetPipelineState(pipeline);
            list->SetComputeRootUnorderedAccessView(
                0, which->GetGPUVirtualAddress());
            list->SetComputeRootUnorderedAccessView(
                1, output->GetGPUVirtualAddress());
        }
        list->SetComputeRoot32BitConstant(2, 0, 0);
        list->Dispatch(1, 1, 1);
        list->ResourceBarrier(1, &barrier);
        read_buffer(name, output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 4);
    };
    // Tiles 1 and 2 are mapped; 0 and 3 stay unmapped through a write.
    map_tiles(tiles, {1, 0, 0, 0}, 2, heap, 3);
    run("tiled-buffer-partly-mapped", tiles, 0x100);
    // Tile 0 aliases what tile 1 holds, with no new write.
    map_tiles(tiles, {0, 0, 0, 0}, 1, heap, 3);
    run("tiled-buffer-alias", tiles, 0);
    // Tile 1 is unmapped after use: it reads zero and drops a write that the
    // heap would otherwise show through tile 0.
    map_tiles(tiles, {1, 0, 0, 0}, 1, nullptr, 0, D3D12_TILE_RANGE_FLAG_NULL);
    run("tiled-buffer-unmapped", tiles, 0);
    run("tiled-buffer-unmapped-write", tiles, 0x200);
    // One tile behind two.
    map_tiles(tiles, {2, 0, 0, 0}, 2, heap, 5,
              D3D12_TILE_RANGE_FLAG_REUSE_SINGLE_TILE);
    run("tiled-buffer-repeated", tiles, 0x301);
    // Another resource takes the same tiles.
    D3D12_TILED_RESOURCE_COORDINATE from = {0, 0, 0, 0}, to = {0, 0, 0, 0};
    D3D12_TILE_REGION_SIZE four = {};
    four.NumTiles = 4;
    queue->CopyTileMappings(other, &to, tiles, &from, &four,
                            D3D12_TILE_MAPPING_FLAG_NONE);
    run("tiled-buffer-copied-mappings", other, 0);
}

static D3D12_RESOURCE_DESC tiled_image_desc(UINT16 levels)
{
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Width = desc.Height = 512;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = levels;
    desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
    desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    return desc;
}

/// The same on a reserved texture, whose tiles lie in levels, with a packed
/// tail and copies through a buffer.
static void tiled_texture()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 2, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {1, &range};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {2, 0};
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 0, nullptr,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
RWTexture2D<float4> top : register(u0);
RWTexture2D<float4> packed : register(u1);
RWByteAddressBuffer output : register(u2);
[numthreads(1, 1, 1)] void main() {
    // A pixel in each of tiles (0,0), (1,1) and (2,2), then the packed level.
    output.Store4(0, asuint(top[uint2(5, 5)]));
    output.Store4(16, asuint(top[uint2(133, 133)]));
    output.Store4(32, asuint(top[uint2(261, 261)]));
    output.Store4(48, asuint(packed[uint2(0, 0)]));
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    D3D12_RESOURCE_DESC desc = tiled_image_desc(10);
    ID3D12Resource *image =
        reserved(desc, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    UINT total = 0, subresources = desc.MipLevels;
    D3D12_PACKED_MIP_INFO packed = {};
    D3D12_TILE_SHAPE shape = {};
    D3D12_SUBRESOURCE_TILING tilings[10] = {};
    device->GetResourceTiling(image, &total, &packed, &shape, &subresources, 0,
                              tilings);
    printf("debug,tiling,%u,%u,%u,%u,%u,%u\n", total, packed.NumStandardMips,
           packed.NumPackedMips, packed.NumTilesForPackedMips,
           shape.WidthInTexels, shape.HeightInTexels);
    ID3D12Heap *heap =
        tile_pool(D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, 8);
    ID3D12DescriptorHeap *visible =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *cpu_heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_UNORDERED_ACCESS_VIEW_DESC view = {};
    view.Format = desc.Format;
    view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        cpu_heap->GetCPUDescriptorHandleForHeapStart();
    device->CreateUnorderedAccessView(image, nullptr, &view, cpu);
    D3D12_CPU_DESCRIPTOR_HANDLE cpu_packed = cpu;
    cpu_packed.ptr += step;
    const UINT smallest = packed.NumPackedMips ? packed.NumStandardMips : 9;
    view.Texture2D.MipSlice = smallest;
    device->CreateUnorderedAccessView(image, nullptr, &view, cpu_packed);
    device->CopyDescriptorsSimple(2,
                                  visible->GetCPUDescriptorHandleForHeapStart(),
                                  cpu, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_GPU_DESCRIPTOR_HANDLE gpu =
        visible->GetGPUDescriptorHandleForHeapStart();
    D3D12_GPU_DESCRIPTOR_HANDLE gpu_packed = gpu;
    gpu_packed.ptr += step;
    ID3D12Resource *output = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto run = [&](const char *name) {
        list->SetDescriptorHeaps(1, &visible);
        list->SetComputeRootSignature(root);
        list->SetPipelineState(pipeline);
        list->SetComputeRootDescriptorTable(0, gpu);
        list->SetComputeRootUnorderedAccessView(1,
                                                output->GetGPUVirtualAddress());
        list->Dispatch(1, 1, 1);
        D3D12_RESOURCE_BARRIER barrier = {};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        list->ResourceBarrier(1, &barrier);
        read_buffer(name, output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 16);
    };
    // Tile (1,1) and tile (2,2) of the top level, and the smallest level.
    map_tiles(image, {1, 1, 0, 0}, 1, heap, 0);
    map_tiles(image, {2, 2, 0, 0}, 1, heap, 1);
    map_tiles(image, {0, 0, 0, smallest}, 1, heap, 2);
    list->SetDescriptorHeaps(1, &visible);
    FLOAT red[4] = {1, 0, 0, 1}, green[4] = {0, 1, 0, 1};
    list->ClearUnorderedAccessViewFloat(gpu, cpu, image, red, 0, nullptr);
    list->ClearUnorderedAccessViewFloat(gpu_packed, cpu_packed, image, green, 0,
                                        nullptr);
    D3D12_RESOURCE_BARRIER barrier = {};
    barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
    list->ResourceBarrier(1, &barrier);
    run("tiled-texture-mapped");
    // Unmapped after use.
    map_tiles(image, {1, 1, 0, 0}, 1, nullptr, 0, D3D12_TILE_RANGE_FLAG_NULL);
    run("tiled-texture-unmapped");
    list->SetDescriptorHeaps(1, &visible);
    list->ClearUnorderedAccessViewFloat(gpu, cpu, image, green, 0, nullptr);
    list->ResourceBarrier(1, &barrier);
    submit();
    // That clear reached tile (2,2) only, and the heap tile behind (1,1) kept
    // its red.
    map_tiles(image, {1, 1, 0, 0}, 1, heap, 0);
    run("tiled-texture-remapped");
    // Tile (1,1) now shows what tile (2,2) holds.
    map_tiles(image, {1, 1, 0, 0}, 1, heap, 1);
    run("tiled-texture-alias");
    // A tile through a buffer and back.
    ID3D12Resource *upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 65536,
                                    D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned *words = nullptr;
    T(upload->Map(0, nullptr, (void **)&words));
    for (UINT i = 0; i < 16384; i++) {
        words[i] = 0xff000000 | i;
    }
    upload->Unmap(0, nullptr);
    D3D12_TILED_RESOURCE_COORDINATE tile = {1, 1, 0, 0};
    D3D12_TILE_REGION_SIZE one = {};
    one.NumTiles = 1;
    transition(image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
               D3D12_RESOURCE_STATE_COPY_DEST);
    list->CopyTiles(
        image, &tile, &one, upload, 0,
        D3D12_TILE_COPY_FLAG_LINEAR_BUFFER_TO_SWIZZLED_TILED_RESOURCE);
    transition(image, D3D12_RESOURCE_STATE_COPY_DEST,
               D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    run("tiled-texture-copied-in");
    ID3D12Resource *back =
        buffer(D3D12_HEAP_TYPE_DEFAULT, 65536, D3D12_RESOURCE_STATE_COPY_DEST);
    transition(image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    list->CopyTiles(
        image, &tile, &one, back, 0,
        D3D12_TILE_COPY_FLAG_SWIZZLED_TILED_RESOURCE_TO_LINEAR_BUFFER);
    transition(image, D3D12_RESOURCE_STATE_COPY_SOURCE,
               D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    read_buffer("tiled-texture-copied-out", back,
                D3D12_RESOURCE_STATE_COPY_DEST, 4);
}

/// Tiled resource feedback and level of detail clamps on a reserved texture,
/// with a tile mapped in the top level and in a level below it.
static void tiled_feedback(DWORD hold_ms)
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameters[2] = {};
    parameters[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameters[0].DescriptorTable = {1, &range};
    parameters[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    parameters[1].Descriptor = {0, 0};
    D3D12_STATIC_SAMPLER_DESC sampler = {};
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    sampler.AddressU = sampler.AddressV = sampler.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.MaxLOD = D3D12_FLOAT32_MAX;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {2, parameters, 1, &sampler,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto cs = compile(R"(
Texture2D<float4> image : register(t0);
SamplerState point_sampler : register(s0);
RWByteAddressBuffer output : register(u0);
[numthreads(1, 1, 1)] void main() {
    uint at = 0;
    uint status;
    // A pixel of each mapped tile, of an unmapped one, and of the next level.
    const float2 places[3] = {float2(133, 133) / 512, float2(5, 5) / 512, float2(70, 70) / 512};
    for (uint n = 0; n < 3; n++) {
        float4 color = image.SampleLevel(point_sampler, places[n], n == 2 ? 1 : 0, int2(0, 0), status);
        output.Store(at, asuint(color.r));
        output.Store(at + 4, CheckAccessFullyMapped(status) ? 1 : 0);
        at += 8;
        color = image.Load(int3(places[n] * 512 / (n == 2 ? 2 : 1), n == 2 ? 1 : 0), int2(0, 0), status);
        output.Store(at, asuint(color.r));
        output.Store(at + 4, CheckAccessFullyMapped(status) ? 1 : 0);
        at += 8;
    }
}
)",
                      "cs_5_1");
    ID3D12PipelineState *pipeline = compute_pipeline(root, cs);
    D3D12_RESOURCE_DESC desc = tiled_image_desc(2);
    ID3D12Resource *image =
        reserved(desc, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12Heap *heap =
        tile_pool(D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, 4);
    map_tiles(image, {1, 1, 0, 0}, 1, heap, 0);
    map_tiles(image, {0, 0, 0, 1}, 1, heap, 1);
    ID3D12DescriptorHeap *visible =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 3,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *cpu_heap =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    D3D12_UNORDERED_ACCESS_VIEW_DESC view = {};
    view.Format = desc.Format;
    view.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    D3D12_CPU_DESCRIPTOR_HANDLE cpu =
        cpu_heap->GetCPUDescriptorHandleForHeapStart();
    device->CreateUnorderedAccessView(image, nullptr, &view, cpu);
    D3D12_CPU_DESCRIPTOR_HANDLE cpu_second = cpu;
    cpu_second.ptr += step;
    view.Texture2D.MipSlice = 1;
    device->CreateUnorderedAccessView(image, nullptr, &view, cpu_second);
    D3D12_CPU_DESCRIPTOR_HANDLE to =
        visible->GetCPUDescriptorHandleForHeapStart();
    device->CopyDescriptorsSimple(2, to, cpu,
                                  D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    to.ptr += 2 * step;
    device->CreateShaderResourceView(image, nullptr, to);
    D3D12_GPU_DESCRIPTOR_HANDLE gpu =
        visible->GetGPUDescriptorHandleForHeapStart();
    D3D12_GPU_DESCRIPTOR_HANDLE gpu_second = gpu;
    gpu_second.ptr += step;
    D3D12_GPU_DESCRIPTOR_HANDLE gpu_view = gpu;
    gpu_view.ptr += 2 * step;
    list->SetDescriptorHeaps(1, &visible);
    FLOAT red[4] = {1, 0, 0, 1}, half[4] = {0.5f, 0, 0, 1};
    list->ClearUnorderedAccessViewFloat(gpu, cpu, image, red, 0, nullptr);
    list->ClearUnorderedAccessViewFloat(gpu_second, cpu_second, image, half, 0,
                                        nullptr);
    transition(image, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
               D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    ID3D12Resource *output = buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(pipeline);
    list->SetComputeRootDescriptorTable(0, gpu_view);
    list->SetComputeRootUnorderedAccessView(1, output->GetGPUVirtualAddress());
    list->Dispatch(1, 1, 1);
    read_buffer("tiled-feedback", output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                12);
    if (hold_ms != 0) {
        // A saved state keeps the mapped tiles and what they hold.
        printf("holding\n");
        Sleep(hold_ms);
        list->SetDescriptorHeaps(1, &visible);
        list->SetComputeRootSignature(root);
        list->SetPipelineState(pipeline);
        list->SetComputeRootDescriptorTable(0, gpu_view);
        list->SetComputeRootUnorderedAccessView(1,
                                                output->GetGPUVirtualAddress());
        list->Dispatch(1, 1, 1);
        read_buffer("tiled-feedback-held", output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 12);
    }
}

/// Level of detail clamps in a pixel shader, through every level of a texture
/// whose levels each hold their own color.
static void lod_clamps()
{
    D3D12_DESCRIPTOR_RANGE range = {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 0, 0,
                                    0};
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    parameter.DescriptorTable = {1, &range};
    D3D12_STATIC_SAMPLER_DESC sampler = {};
    sampler.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    sampler.AddressU = sampler.AddressV = sampler.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    sampler.MaxLOD = D3D12_FLOAT32_MAX;
    D3D12_ROOT_SIGNATURE_DESC root_desc = {1, &parameter, 1, &sampler,
                                           D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_root(root_desc);
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
Texture2D<float4> image : register(t0);
SamplerState point_sampler : register(s0);
float4 main(float4 p : SV_Position, float2 uv : TEXCOORD) : SV_Target {
    uint status;
    float a = image.Sample(point_sampler, uv, int2(0, 0), 2.0, status).r;
    float b = image.SampleBias(point_sampler, uv, 0.0, int2(0, 0), 1.0, status).r;
    float c = image.SampleGrad(point_sampler, uv, float2(0, 0), float2(0, 0), int2(0, 0), 3.0, status).r;
    return float4(a, b, c, CheckAccessFullyMapped(status) ? 1 : 0);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC image_desc = {};
    image_desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    image_desc.Width = image_desc.Height = 16;
    image_desc.DepthOrArraySize = 1;
    image_desc.MipLevels = 5;
    image_desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    image_desc.SampleDesc.Count = 1;
    image_desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    ID3D12Resource *image = nullptr;
    T(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &image_desc,
                                      D3D12_RESOURCE_STATE_RENDER_TARGET,
                                      nullptr, IID_PPV_ARGS(&image)));
    ID3D12DescriptorHeap *targets =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 5});
    D3D12_CPU_DESCRIPTOR_HANDLE target =
        targets->GetCPUDescriptorHandleForHeapStart();
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    for (UINT level = 0; level < 5; level++) {
        D3D12_RENDER_TARGET_VIEW_DESC view = {};
        view.Format = image_desc.Format;
        view.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
        view.Texture2D.MipSlice = level;
        device->CreateRenderTargetView(image, &view, target);
        FLOAT color[4] = {(level + 1) * 40 / 255.f, 0, 0, 1};
        list->ClearRenderTargetView(target, color, 0, nullptr);
        target.ptr += step;
    }
    transition(image, D3D12_RESOURCE_STATE_RENDER_TARGET,
               D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    ID3D12DescriptorHeap *views =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    device->CreateShaderResourceView(
        image, nullptr, views->GetCPUDescriptorHandleForHeapStart());
    Stage s = stage_begin(root, pipeline);
    list->SetDescriptorHeaps(1, &views);
    list->SetGraphicsRootDescriptorTable(
        0, views->GetGPUDescriptorHandleForHeapStart());
    list->DrawInstanced(3, 1, 0, 0);
    read_target("lod-clamps", s.target, D3D12_RESOURCE_STATE_RENDER_TARGET);
}

/// Stream output with and without a geometry shader, appending across draws,
/// with its fill counters in a buffer.
static void stream_output()
{
    ID3D12RootSignature *root =
        make_root({0, nullptr, 0, nullptr,
                   D3D12_ROOT_SIGNATURE_FLAG_ALLOW_STREAM_OUTPUT});
    auto vs = compile(R"(
struct V { float4 position : SV_Position; float4 color : COLOR; };
V main(uint id : SV_VertexID) {
    V v;
    v.position = float4(id, id + 10, id + 20, 1);
    v.color = float4(id * 2, 0, 0, 1);
    return v;
}
)",
                      "vs_5_1");
    auto gs = compile(R"(
struct V { float4 position : SV_Position; float4 color : COLOR; };
[maxvertexcount(6)]
void main(triangle V input[3], inout TriangleStream<V> out_stream) {
    for (int twice = 0; twice < 2; twice++) {
        for (int i = 0; i < 3; i++) {
            V v = input[i];
            v.color.y = twice + 1;
            out_stream.Append(v);
        }
        out_stream.RestartStrip();
    }
}
)",
                      "gs_5_1");
    D3D12_SO_DECLARATION_ENTRY entries[2] = {
        {0, "SV_Position", 0, 0, 4, 0},
        {0, "COLOR", 0, 0, 2, 1},
    };
    UINT strides[2] = {16, 8};
    D3D12_GRAPHICS_PIPELINE_STATE_DESC desc = {};
    desc.pRootSignature = root;
    desc.VS = vs.bytes;
    desc.StreamOutput = {entries, 1, strides, 1, D3D12_SO_NO_RASTERIZED_STREAM};
    desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 15;
    desc.SampleMask = UINT_MAX;
    desc.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
    desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
    desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    desc.SampleDesc.Count = 1;
    ID3D12PipelineState *plain = graphics_pipeline(desc);
    desc.GS = gs.bytes;
    desc.StreamOutput = {entries, 2, strides, 2, D3D12_SO_NO_RASTERIZED_STREAM};
    ID3D12PipelineState *amplified = graphics_pipeline(desc);

    ID3D12Resource *upload =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_STATE_GENERIC_READ);
    void *bytes = nullptr;
    T(upload->Map(0, nullptr, &bytes));
    memset(bytes, 0, 256);
    upload->Unmap(0, nullptr);
    ID3D12Resource *counters =
        buffer(D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_STATE_COPY_DEST);
    list->CopyBufferRegion(counters, 0, upload, 0, 256);
    transition(counters, D3D12_RESOURCE_STATE_COPY_DEST,
               D3D12_RESOURCE_STATE_STREAM_OUT);
    ID3D12Resource *first =
        buffer(D3D12_HEAP_TYPE_DEFAULT, 512, D3D12_RESOURCE_STATE_STREAM_OUT);
    ID3D12Resource *second =
        buffer(D3D12_HEAP_TYPE_DEFAULT, 128, D3D12_RESOURCE_STATE_STREAM_OUT);
    D3D12_STREAM_OUTPUT_BUFFER_VIEW views[2] = {
        {first->GetGPUVirtualAddress(), 512, counters->GetGPUVirtualAddress()},
        {second->GetGPUVirtualAddress(), 128,
         counters->GetGPUVirtualAddress() + 16},
    };
    list->SetGraphicsRootSignature(root);
    list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    list->SOSetTargets(0, 1, views);
    list->SetPipelineState(plain);
    list->DrawInstanced(3, 1, 0, 0);
    list->DrawInstanced(3, 1, 0, 0);
    list->SOSetTargets(0, 2, views);
    list->SetPipelineState(amplified);
    list->DrawInstanced(3, 1, 0, 0);
    list->SOSetTargets(0, 2, nullptr);
    read_buffer("stream-counters", counters, D3D12_RESOURCE_STATE_STREAM_OUT,
                8);
    read_buffer("stream-first", first, D3D12_RESOURCE_STATE_STREAM_OUT, 48);
    read_buffer("stream-second", second, D3D12_RESOURCE_STATE_STREAM_OUT, 12);
}

/// A pipeline state stream, its subobjects aligned as d3dx12 lays them out.
struct Stream {
    alignas(8) unsigned char bytes[1024] = {};
    size_t used = 0;
    template <class T>
    void add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE type, T value)
    {
        used = (used + 7) & ~size_t(7);
        memcpy(bytes + used, &type, sizeof(type));
        size_t at = (used + sizeof(type) + alignof(T) - 1) & ~(alignof(T) - 1);
        memcpy(bytes + at, &value, sizeof(T));
        used = at + sizeof(T);
    }
    ID3D12PipelineState *create()
    {
        ID3D12Device2 *device2 = nullptr;
        T(device->QueryInterface(IID_PPV_ARGS(&device2)));
        D3D12_PIPELINE_STATE_STREAM_DESC desc = {(used + 7) & ~size_t(7),
                                                 bytes};
        ID3D12PipelineState *out = nullptr;
        T(device2->CreatePipelineState(&desc, IID_PPV_ARGS(&out)));
        device2->Release();
        return out;
    }
};

/// Counts the pixels of a 16x16 RGBA8 target the work so far changed from
/// opaque black, within its `width` by `width` corner.
static unsigned covered(ID3D12Resource *target, UINT width = 16)
{
    ID3D12Resource *staging = buffer(D3D12_HEAP_TYPE_READBACK, 256 * 16,
                                     D3D12_RESOURCE_STATE_COPY_DEST);
    transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION from = {
        target, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    D3D12_TEXTURE_COPY_LOCATION to = {staging,
                                      D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    to.PlacedFootprint.Footprint = {DXGI_FORMAT_R8G8B8A8_UNORM, width, width, 1,
                                    256};
    list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
    transition(target, D3D12_RESOURCE_STATE_COPY_SOURCE,
               D3D12_RESOURCE_STATE_RENDER_TARGET);
    submit();
    unsigned *pixels = nullptr, count = 0;
    T(staging->Map(0, nullptr, (void **)&pixels));
    for (UINT y = 0; y < width; y++) {
        for (UINT x = 0; x < width; x++) {
            count += pixels[64 * y + x] != 0xff000000;
        }
    }
    staging->Unmap(0, nullptr);
    staging->Release();
    return count;
}

/// Positions by vertex ID, which a draw's start vertex does not offset: a
/// quad's fan over the left half, two strips about a cut, and vertex 65535,
/// which only a strip without cuts reaches.
static const char *const PLACED_VS = R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 at[10] = {float2(-1, -1), float2(-1, 1), float2(0, 1),
                     float2(0, -1), float2(-1, -1), float2(-1, 1),
                     float2(-0.5, -1), float2(0.5, -1), float2(0.5, 1),
                     float2(1, -1)};
    return float4(id == 65535 ? float2(0, 1) : at[min(id, 9u)], 0.5, 1);
}
)";

/// DDI 0102's Vulkan-compatibility features, where the runtime reports
/// them: options, sample-frequency shading without targets, fans, strip cuts
/// set by the pipeline and the list, independent stencil faces, float and
/// dynamic depth bias, non-normalized and integer-border samplers in a heap
/// of 4000, A4B4G4R4, anisotropic filtering with a point mip, targets of
/// different sizes and narrow quadrilateral lines.
static void vulkan_compat()
{
    D3D12_FEATURE_DATA_D3D12_OPTIONS19 o19 = {};
    if (FAILED(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS19, &o19,
                                           sizeof(o19))) ||
        o19.SupportedSampleCountsWithNoOutputs <= 1) {
        printf("vulkan-compat,none\n");
        return;
    }
    D3D12_FEATURE_DATA_D3D12_OPTIONS14 o14 = {};
    D3D12_FEATURE_DATA_D3D12_OPTIONS15 o15 = {};
    D3D12_FEATURE_DATA_D3D12_OPTIONS16 o16 = {};
    D3D12_FEATURE_DATA_D3D12_OPTIONS17 o17 = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS14, &o14,
                                  sizeof(o14)));
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS15, &o15,
                                  sizeof(o15)));
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, &o16,
                                  sizeof(o16)));
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS17, &o17,
                                  sizeof(o17)));
    printf("vulkan-options,%d,%d,%d,%d,%d,%d,%x,%d,%d,%d,%d,%u,%u,%u\n",
           o14.IndependentFrontAndBackStencilRefMaskSupported,
           o15.TriangleFanSupported, o15.DynamicIndexBufferStripCutSupported,
           o16.DynamicDepthBiasSupported,
           o17.NonNormalizedCoordinateSamplersSupported,
           o19.MismatchingOutputDimensionsSupported,
           o19.SupportedSampleCountsWithNoOutputs,
           o19.PointSamplingAddressesNeverRoundUp, o19.RasterizerDesc2Supported,
           o19.NarrowQuadrilateralLinesSupported,
           o19.AnisoFilterWithPointMipSupported,
           o19.MaxSamplerDescriptorHeapSize,
           o19.MaxSamplerDescriptorHeapSizeWithStaticSamplers,
           o19.MaxViewDescriptorHeapSize);
    ID3D12GraphicsCommandList9 *list9 = nullptr;
    T(list->QueryInterface(IID_PPV_ARGS(&list9)));
    D3D12_VIEWPORT viewport = {0, 0, 16, 16, 0, 1};
    D3D12_RECT scissor = {0, 0, 16, 16};

    // Sample-frequency shading at every count with no outputs, and a
    // pixel-frequency shader once a pixel at four, each pixel's samples and
    // invocations counted in a UAV.
    D3D12_ROOT_PARAMETER uav = {};
    uav.ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    ID3D12RootSignature *uav_root =
        make_root({1, &uav, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto full = compile(FULL_VS, "vs_5_1");
    auto per_sample = compile(R"(
RWByteAddressBuffer o : register(u0);
void main(float4 p : SV_Position, uint s : SV_SampleIndex) {
    uint at = (uint(p.y) * 16 + uint(p.x)) * 8, old;
    o.InterlockedOr(at, 1u << s, old);
    o.InterlockedAdd(at + 4, 1, old);
}
)",
                              "ps_5_1");
    auto per_pixel = compile(R"(
RWByteAddressBuffer o : register(u0);
void main(float4 p : SV_Position, uint mask : SV_Coverage) {
    uint at = (uint(p.y) * 16 + uint(p.x)) * 8, old;
    o.InterlockedOr(at, mask, old);
    o.InterlockedAdd(at + 4, 1, old);
}
)",
                             "ps_5_1");
    for (UINT samples = 2; samples <= 16; samples *= 2) {
        if (!(o19.SupportedSampleCountsWithNoOutputs & samples)) {
            continue;
        }
        UINT count = 1u << (samples == 2   ? 1
                            : samples == 4 ? 2
                            : samples == 8 ? 3
                                           : 4);
        const Shader *shaders[] = {&per_sample, &per_pixel};
        for (const Shader *ps : shaders) {
            auto desc = pipeline_desc(uav_root, full, *ps, count);
            desc.NumRenderTargets = 0;
            desc.RTVFormats[0] = DXGI_FORMAT_UNKNOWN;
            ID3D12PipelineState *pipeline = graphics_pipeline(desc);
            ID3D12Resource *words =
                buffer(D3D12_HEAP_TYPE_DEFAULT, 4096,
                       D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                       D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            list->OMSetRenderTargets(0, nullptr, FALSE, nullptr);
            list->RSSetViewports(1, &viewport);
            list->RSSetScissorRects(1, &scissor);
            list->SetGraphicsRootSignature(uav_root);
            list->SetPipelineState(pipeline);
            list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list->SetGraphicsRootUnorderedAccessView(
                0, words->GetGPUVirtualAddress());
            list->DrawInstanced(3, 1, 0, 0);
            char name[64];
            snprintf(name, sizeof(name), "no-output-%s-%u",
                     ps == &per_sample ? "samples" : "pixels", count);
            // Pixel (5, 5): its mask and invocation count.
            ID3D12Resource *staging = buffer(D3D12_HEAP_TYPE_READBACK, 4096,
                                             D3D12_RESOURCE_STATE_COPY_DEST);
            transition(words, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                       D3D12_RESOURCE_STATE_COPY_SOURCE);
            list->CopyBufferRegion(staging, 0, words, 0, 4096);
            submit();
            unsigned *data = nullptr;
            T(staging->Map(0, nullptr, (void **)&data));
            printf("%s,%x,%u\n", name, data[(5 * 16 + 5) * 2],
                   data[(5 * 16 + 5) * 2 + 1]);
            staging->Unmap(0, nullptr);
        }
    }

    // A fan over the left half; strips about index 65535 cut by the
    // pipeline, by the list, and not at all.
    D3D12_ROOT_SIGNATURE_DESC empty_desc = {
        0, nullptr, 0, nullptr,
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT};
    ID3D12RootSignature *empty = make_root(empty_desc);
    auto placed_vs = compile(PLACED_VS, "vs_5_1");
    auto white = compile(R"(
float4 main() : SV_Target { return float4(1, 1, 1, 1); }
)",
                         "ps_5_1");
    auto plain = pipeline_desc(empty, placed_vs, white);
    ID3D12PipelineState *fan = graphics_pipeline(plain);
    Stage s = stage_begin(empty, fan, 1, D3D_PRIMITIVE_TOPOLOGY_TRIANGLEFAN);
    list->DrawInstanced(4, 1, 0, 0);
    printf("triangle-fan,%u\n", covered(s.target));
    ID3D12Resource *indices =
        buffer(D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned short *index = nullptr;
    T(indices->Map(0, nullptr, (void **)&index));
    const unsigned short strip[] = {4, 5, 6, 65535, 7, 8, 9};
    memcpy(index, strip, sizeof(strip));
    indices->Unmap(0, nullptr);
    D3D12_INDEX_BUFFER_VIEW ib = {indices->GetGPUVirtualAddress(),
                                  sizeof(strip), DXGI_FORMAT_R16_UINT};
    auto cut_desc = plain;
    cut_desc.IBStripCutValue = D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_0xFFFF;
    auto dynamic_desc = plain;
    dynamic_desc.Flags =
        D3D12_PIPELINE_STATE_FLAG_DYNAMIC_INDEX_BUFFER_STRIP_CUT;
    ID3D12PipelineState *cut = graphics_pipeline(cut_desc);
    ID3D12PipelineState *dynamic = graphics_pipeline(dynamic_desc);
    unsigned strips[3];
    for (int way = 0; way < 3; way++) {
        Stage t = stage_begin(empty, way == 0 ? cut : dynamic, 1,
                              D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        list->IASetIndexBuffer(&ib);
        if (way == 1) {
            list9->IASetIndexBufferStripCutValue(
                D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_0xFFFF);
        }
        list->DrawIndexedInstanced(7, 1, 0, 0, 0);
        strips[way] = covered(t.target);
    }
    printf("strip-cut,%u,%u,%u\n", strips[0], strips[1], strips[2]);

    // Front faces keep the low nibble of their reference, back faces the
    // high one, by their own write masks.
    auto faces_vs = compile(R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 at[6] = {float2(-1, -1), float2(-1, 1), float2(0, -1),
                    float2(0, -1), float2(1, 1), float2(1, -1)};
    return float4(at[id].x, at[id].y * (id < 3 ? 1 : -1), 0.5, 1);
}
)",
                            "vs_5_1");
    D3D12_DEPTH_STENCIL_DESC2 faces = {};
    faces.StencilEnable = TRUE;
    faces.FrontFace = {D3D12_STENCIL_OP_KEEP,
                       D3D12_STENCIL_OP_KEEP,
                       D3D12_STENCIL_OP_REPLACE,
                       D3D12_COMPARISON_FUNC_ALWAYS,
                       0xff,
                       0x0f};
    faces.BackFace = faces.FrontFace;
    faces.BackFace.StencilWriteMask = 0xf0;
    D3D12_RASTERIZER_DESC raster = plain.RasterizerState;
    D3D12_RT_FORMAT_ARRAY formats = {{DXGI_FORMAT_R8G8B8A8_UNORM}, 1};
    DXGI_SAMPLE_DESC one = {1, 0};
    Stream stencil;
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, empty);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, faces_vs.bytes);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, white.bytes);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, raster);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, plain.BlendState);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, UINT_MAX);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL2, faces);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                DXGI_FORMAT_D24_UNORM_S8_UINT);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                formats);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE);
    stencil.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, one);
    ID3D12PipelineState *stencil_pipeline = stencil.create();
    ID3D12Resource *depth = texture(DXGI_FORMAT_D24_UNORM_S8_UINT, 16,
                                    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                                    D3D12_RESOURCE_STATE_DEPTH_WRITE);
    ID3D12DescriptorHeap *dsv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE ds = dsv->GetCPUDescriptorHandleForHeapStart();
    device->CreateDepthStencilView(depth, nullptr, ds);
    Stage f = stage_begin(empty, stencil_pipeline);
    list->ClearDepthStencilView(ds, D3D12_CLEAR_FLAG_STENCIL, 1, 0, 0, nullptr);
    list->OMSetRenderTargets(1, &f.handle, FALSE, &ds);
    list9->OMSetFrontAndBackStencilRef(0x5a, 0xa5);
    list->DrawInstanced(6, 1, 0, 0);
    ID3D12Resource *planes = buffer(D3D12_HEAP_TYPE_READBACK, 256 * 16,
                                    D3D12_RESOURCE_STATE_COPY_DEST);
    transition(depth, D3D12_RESOURCE_STATE_DEPTH_WRITE,
               D3D12_RESOURCE_STATE_COPY_SOURCE);
    D3D12_TEXTURE_COPY_LOCATION plane = {
        depth, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
    plane.SubresourceIndex = 1;
    D3D12_TEXTURE_COPY_LOCATION bytes_at = {
        planes, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
    bytes_at.PlacedFootprint.Footprint = {DXGI_FORMAT_R8_TYPELESS, 16, 16, 1,
                                          256};
    list->CopyTextureRegion(&bytes_at, 0, 0, 0, &plane, nullptr);
    submit();
    unsigned char *stencil_bytes = nullptr;
    T(planes->Map(0, nullptr, (void **)&stencil_bytes));
    printf("stencil-faces,%02x,%02x\n", stencil_bytes[256 * 8 + 3],
           stencil_bytes[256 * 8 + 12]);
    planes->Unmap(0, nullptr);

    // A fractional depth bias, from the pipeline and from the list.
    auto mid_vs = compile(R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0.5, 1);
}
)",
                          "vs_5_1");
    D3D12_DEPTH_STENCIL_DESC1 always = {};
    always.DepthEnable = TRUE;
    always.DepthWriteMask = D3D12_DEPTH_WRITE_MASK_ALL;
    always.DepthFunc = D3D12_COMPARISON_FUNC_ALWAYS;
    unsigned biased[2];
    for (int way = 0; way < 2; way++) {
        D3D12_RASTERIZER_DESC1 biasing = {};
        biasing.FillMode = D3D12_FILL_MODE_SOLID;
        biasing.CullMode = D3D12_CULL_MODE_NONE;
        biasing.DepthClipEnable = TRUE;
        biasing.DepthBias = way == 0 ? 1000.5f : 0.0f;
        Stream bias;
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, empty);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, mid_vs.bytes);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER1, biasing);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, always);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                 DXGI_FORMAT_D32_FLOAT);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                 D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, one);
        bias.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS,
                 way == 0 ? D3D12_PIPELINE_STATE_FLAG_NONE
                          : D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS);
        ID3D12PipelineState *pipeline = bias.create();
        ID3D12Resource *target = texture(
            DXGI_FORMAT_D32_FLOAT, 16, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            D3D12_RESOURCE_STATE_DEPTH_WRITE);
        device->CreateDepthStencilView(target, nullptr, ds);
        list->ClearDepthStencilView(ds, D3D12_CLEAR_FLAG_DEPTH, 1, 0, 0,
                                    nullptr);
        list->OMSetRenderTargets(0, nullptr, FALSE, &ds);
        list->RSSetViewports(1, &viewport);
        list->RSSetScissorRects(1, &scissor);
        list->SetGraphicsRootSignature(empty);
        list->SetPipelineState(pipeline);
        if (way == 1) {
            list9->RSSetDepthBias(1000.5f, 0, 0);
        }
        list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list->DrawInstanced(3, 1, 0, 0);
        transition(target, D3D12_RESOURCE_STATE_DEPTH_WRITE,
                   D3D12_RESOURCE_STATE_COPY_SOURCE);
        D3D12_TEXTURE_COPY_LOCATION from = {
            target, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        bytes_at.PlacedFootprint.Footprint = {DXGI_FORMAT_R32_TYPELESS, 16, 16,
                                              1, 256};
        list->CopyTextureRegion(&bytes_at, 0, 0, 0, &from, nullptr);
        submit();
        unsigned *values = nullptr;
        T(planes->Map(0, nullptr, (void **)&values));
        biased[way] = values[64 * 8 + 8];
        planes->Unmap(0, nullptr);
    }
    printf("depth-bias,%08x,%08x\n", biased[0], biased[1]);
    // The last depth target, whole, to a buffer at an offset and a pitch
    // only its texels align, as Dozen copies depth where the runtime allows.
    D3D12_FEATURE_DATA_D3D12_OPTIONS13 o13 = {};
    T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS13, &o13,
                                  sizeof(o13)));
    if (o13.UnrestrictedBufferTextureCopyPitchSupported) {
        ID3D12Resource *depth_last = texture(
            DXGI_FORMAT_D32_FLOAT, 16, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            D3D12_RESOURCE_STATE_DEPTH_WRITE);
        device->CreateDepthStencilView(depth_last, nullptr, ds);
        list->ClearDepthStencilView(ds, D3D12_CLEAR_FLAG_DEPTH, 0.25f, 0, 0,
                                    nullptr);
        transition(depth_last, D3D12_RESOURCE_STATE_DEPTH_WRITE,
                   D3D12_RESOURCE_STATE_COPY_SOURCE);
        D3D12_TEXTURE_COPY_LOCATION from = {
            depth_last, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        D3D12_TEXTURE_COPY_LOCATION packed_at = {
            planes, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        packed_at.PlacedFootprint.Offset = 4;
        packed_at.PlacedFootprint.Footprint = {DXGI_FORMAT_R32_TYPELESS, 16, 16,
                                               1, 64};
        list->CopyTextureRegion(&packed_at, 0, 0, 0, &from, nullptr);
        submit();
        unsigned *values = nullptr;
        T(planes->Map(0, nullptr, (void **)&values));
        printf("unrestricted-copy,%08x,%08x\n", values[1],
               values[1 + 16 * 15 + 15]);
        planes->Unmap(0, nullptr);
    }

    // Samplers: non-normalized at the last slot of a heap of 4000 and as a
    // static sampler of root signature 1.2, an integer border, A4B4G4R4
    // loaded and gathered, and an anisotropic filter with a point mip. The
    // runtime takes sampler flags only from shader model 6.7 on; below it
    // the same samplers run without them.
    const bool flagged = model >= D3D_SHADER_MODEL_6_7;
    ID3D12Device11 *device11 = nullptr;
    T(device->QueryInterface(IID_PPV_ARGS(&device11)));
    ID3D12Resource *upload = buffer(D3D12_HEAP_TYPE_UPLOAD, 65536,
                                    D3D12_RESOURCE_STATE_GENERIC_READ);
    unsigned char *staged = nullptr;
    T(upload->Map(0, nullptr, (void **)&staged));
    UINT64 at = 0;
    auto make = [&](DXGI_FORMAT format, UINT width, UINT height, UINT mips,
                    const void *data, UINT bytes) {
        D3D12_RESOURCE_DESC d = {};
        d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        d.Width = width;
        d.Height = height;
        d.DepthOrArraySize = 1;
        d.MipLevels = (UINT16)mips;
        d.Format = format;
        d.SampleDesc.Count = 1;
        D3D12_HEAP_PROPERTIES hp = {D3D12_HEAP_TYPE_DEFAULT};
        ID3D12Resource *out = nullptr;
        T(device->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &d,
                                          D3D12_RESOURCE_STATE_COPY_DEST,
                                          nullptr, IID_PPV_ARGS(&out)));
        const char *texels = (const char *)data;
        for (UINT mip = 0; mip < mips; mip++) {
            UINT w = max(width >> mip, 1u), h = max(height >> mip, 1u);
            for (UINT y = 0; y < h; y++, texels += w * bytes) {
                memcpy(staged + at + 256 * y, texels, w * bytes);
            }
            D3D12_TEXTURE_COPY_LOCATION to = {
                out, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
            to.SubresourceIndex = mip;
            D3D12_TEXTURE_COPY_LOCATION from = {
                upload, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
            from.PlacedFootprint.Offset = at;
            from.PlacedFootprint.Footprint = {format, w, h, 1, 256};
            list->CopyTextureRegion(&to, 0, 0, 0, &from, nullptr);
            at += 4096;
        }
        transition(out, D3D12_RESOURCE_STATE_COPY_DEST,
                   D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        return out;
    };
    const unsigned char ramp_texels[] = {10, 20, 30, 40};
    const unsigned ints_texels[] = {1, 2, 3, 4};
    const unsigned short packed_texels[] = {0x1234, 0xabcd};
    const unsigned char mip_texels[] = {0, 0, 0, 0, 255};
    ID3D12Resource *textures[] = {
        make(DXGI_FORMAT_R8_UNORM, 4, 1, 1, ramp_texels, 1),
        make(DXGI_FORMAT_R32_UINT, 2, 2, 1, ints_texels, 4),
        make(DXGI_FORMAT_A4B4G4R4_UNORM, 2, 1, 1, packed_texels, 2),
        make(DXGI_FORMAT_R8_UNORM, 2, 2, 2, mip_texels, 1),
    };
    upload->Unmap(0, nullptr);
    ID3D12DescriptorHeap *views =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 4,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    ID3D12DescriptorHeap *samplers =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 4000,
                         D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE});
    UINT view_step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    UINT sampler_step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER);
    for (UINT i = 0; i < 4; i++) {
        D3D12_CPU_DESCRIPTOR_HANDLE h =
            views->GetCPUDescriptorHandleForHeapStart();
        h.ptr += i * view_step;
        device->CreateShaderResourceView(textures[i], nullptr, h);
    }
    auto sampler_at = [&](UINT slot) {
        D3D12_CPU_DESCRIPTOR_HANDLE h =
            samplers->GetCPUDescriptorHandleForHeapStart();
        h.ptr += slot * sampler_step;
        return h;
    };
    D3D12_SAMPLER_DESC2 texels = {};
    texels.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    texels.AddressU = texels.AddressV = texels.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    texels.Flags = flagged ? D3D12_SAMPLER_FLAG_NON_NORMALIZED_COORDINATES
                           : D3D12_SAMPLER_FLAG_NONE;
    device11->CreateSampler2(&texels, sampler_at(3999));
    D3D12_SAMPLER_DESC2 border = {};
    border.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    border.AddressU = border.AddressV = border.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_BORDER;
    border.UintBorderColor[0] = 7;
    border.UintBorderColor[1] = 8;
    border.UintBorderColor[2] = 9;
    border.UintBorderColor[3] = 10;
    border.MaxLOD = D3D12_FLOAT32_MAX;
    border.Flags = flagged ? D3D12_SAMPLER_FLAG_UINT_BORDER_COLOR
                           : D3D12_SAMPLER_FLAG_NONE;
    device11->CreateSampler2(&border, sampler_at(1));
    D3D12_SAMPLER_DESC2 aniso = {};
    aniso.Filter = D3D12_FILTER_MIN_MAG_ANISOTROPIC_MIP_POINT;
    aniso.AddressU = aniso.AddressV = aniso.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    aniso.MaxAnisotropy = 4;
    aniso.MaxLOD = D3D12_FLOAT32_MAX;
    device11->CreateSampler2(&aniso, sampler_at(2));
    D3D12_DESCRIPTOR_RANGE1 ranges[4] = {
        {D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 4, 0, 0},
        {D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, 1, 0, 0},
        {D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, 1, 1, 0},
        {D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, 1, 2, 0},
    };
    D3D12_ROOT_PARAMETER1 parameters[5] = {};
    for (int i = 0; i < 4; i++) {
        parameters[i].ParameterType =
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
        parameters[i].DescriptorTable = {1, &ranges[i]};
    }
    parameters[4].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    D3D12_STATIC_SAMPLER_DESC1 statics = {};
    statics.Filter = D3D12_FILTER_MIN_MAG_MIP_POINT;
    statics.AddressU = statics.AddressV = statics.AddressW =
        D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    statics.ShaderRegister = 3;
    statics.Flags = flagged ? D3D12_SAMPLER_FLAG_NON_NORMALIZED_COORDINATES
                            : D3D12_SAMPLER_FLAG_NONE;
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC root_desc = {};
    root_desc.Version = D3D_ROOT_SIGNATURE_VERSION_1_2;
    root_desc.Desc_1_2 = {5, parameters, 1, &statics,
                          D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ID3D12RootSignature *root = make_versioned_root(root_desc);
    auto cs = compile(R"(
Texture2D<float> ramp : register(t0);
Texture2D<uint> ints : register(t1);
Texture2D<float4> packed : register(t2);
Texture2D<float> mips : register(t3);
SamplerState texels : register(s0);
SamplerState border : register(s1);
SamplerState aniso : register(s2);
SamplerState statics : register(s3);
RWByteAddressBuffer o : register(u0);
[numthreads(1, 1, 1)] void main() {
    const float u[4] = {0.5, 2.0, 3.99, 2.5};
    [unroll] for (uint i = 0; i < 4; i++) {
        float2 at = float2(u[i], 0.5);
        o.Store(i * 4, uint(round(ramp.SampleLevel(texels, at, 0) * 255)));
        o.Store(16 + i * 4,
                uint(round(ramp.SampleLevel(statics, at, 0) * 255)));
    }
    o.Store4(32, ints.GatherRed(border, float2(-1, -1)));
    o.Store4(48, uint4(round(packed.Load(int3(0, 0, 0)) * 15)));
    o.Store4(64, uint4(round(packed.GatherRed(border, float2(0.5, 0.5)) * 15)));
    o.Store(80, uint(round(mips.SampleGrad(aniso, float2(0.5, 0.5),
                                           float2(0.75, 0), float2(0, 0.75)) * 255)));
}
)",
                      "cs_5_1");
    ID3D12PipelineState *sampling = compute_pipeline(root, cs);
    ID3D12Resource *results = buffer(
        D3D12_HEAP_TYPE_DEFAULT, 4096, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    ID3D12DescriptorHeap *both[] = {views, samplers};
    list->SetDescriptorHeaps(2, both);
    list->SetComputeRootSignature(root);
    list->SetPipelineState(sampling);
    list->SetComputeRootDescriptorTable(
        0, views->GetGPUDescriptorHandleForHeapStart());
    for (UINT i = 0; i < 3; i++) {
        D3D12_GPU_DESCRIPTOR_HANDLE h =
            samplers->GetGPUDescriptorHandleForHeapStart();
        h.ptr += (i == 0 ? 3999 : i) * sampler_step;
        list->SetComputeRootDescriptorTable(1 + i, h);
    }
    list->SetComputeRootUnorderedAccessView(4, results->GetGPUVirtualAddress());
    list->Dispatch(1, 1, 1);
    read_buffer(flagged ? "vulkan-sampling" : "vulkan-sampling-unflagged",
                results, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, 21);

    // Two targets of different sizes, drawn within the smaller.
    auto two = compile(R"(
struct Out { float4 a : SV_Target0; float4 b : SV_Target1; };
Out main() { Out o = {float4(1, 0, 0, 1), float4(0, 1, 0, 1)}; return o; }
)",
                       "ps_5_1");
    auto two_desc = pipeline_desc(empty, full, two);
    two_desc.NumRenderTargets = 2;
    two_desc.RTVFormats[1] = DXGI_FORMAT_R8G8B8A8_UNORM;
    two_desc.BlendState.RenderTarget[1].RenderTargetWriteMask = 15;
    ID3D12PipelineState *two_pipeline = graphics_pipeline(two_desc);
    Stage big = stage_begin(empty, two_pipeline);
    ID3D12Resource *quarter = texture(DXGI_FORMAT_R8G8B8A8_UNORM, 8,
                                      D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                      D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE targets[2] = {
        big.handle, rtv->GetCPUDescriptorHandleForHeapStart()};
    device->CreateRenderTargetView(quarter, nullptr, targets[1]);
    FLOAT black[4] = {0, 0, 0, 1};
    list->ClearRenderTargetView(targets[1], black, 0, nullptr);
    list->OMSetRenderTargets(2, targets, FALSE, nullptr);
    D3D12_VIEWPORT eight = {0, 0, 8, 8, 0, 1};
    D3D12_RECT eight_scissor = {0, 0, 8, 8};
    list->RSSetViewports(1, &eight);
    list->RSSetScissorRects(1, &eight_scissor);
    list->DrawInstanced(3, 1, 0, 0);
    unsigned first = covered(big.target);
    printf("mismatched-targets,%u,%u\n", first, covered(quarter, 8));

    // A narrow quadrilateral line across row 7.
    auto line_vs = compile(R"(
float4 main(uint id : SV_VertexID) : SV_Position {
    return float4(id == 0 ? -0.8125 : 0.8125, 0.0625, 0.5, 1);
}
)",
                           "vs_5_1");
    D3D12_RASTERIZER_DESC2 narrow = {};
    narrow.FillMode = D3D12_FILL_MODE_SOLID;
    narrow.CullMode = D3D12_CULL_MODE_NONE;
    narrow.DepthClipEnable = TRUE;
    narrow.LineRasterizationMode =
        o19.NarrowQuadrilateralLinesSupported
            ? D3D12_LINE_RASTERIZATION_MODE_QUADRILATERAL_NARROW
            : D3D12_LINE_RASTERIZATION_MODE_ALIASED;
    Stream lines;
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, empty);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, line_vs.bytes);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, white.bytes);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER2, narrow);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, plain.BlendState);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, UINT_MAX);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
              formats);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
              D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE);
    lines.add(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, one);
    Stage l =
        stage_begin(empty, lines.create(), 1, D3D_PRIMITIVE_TOPOLOGY_LINELIST);
    list->DrawInstanced(2, 1, 0, 0);
    printf("narrow-line,%u\n", covered(l.target));
    list9->Release();
    device11->Release();
}

static void open_device(IDXGIAdapter1 *adapter)
{
    T(D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0,
                        IID_PPV_ARGS(&device)));
    D3D12_COMMAND_QUEUE_DESC q = {};
    T(device->CreateCommandQueue(&q, IID_PPV_ARGS(&queue)));
    T(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    fence_value = 0;
    event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    fail("CreateEventW", event ? S_OK : HRESULT_FROM_WIN32(GetLastError()));
    create_list(pool, list);
}

static void close_device()
{
    list->Release();
    pool->Release();
    fence->Release();
    CloseHandle(event);
    queue->Release();
    device->Release();
    device = nullptr;
}

/// Submission throughput: frames of `lists` command lists, each submitted on
/// its own so each is its own DMA buffer, `draws` draws in all of a
/// triangle over a size x size target with a root constant of its own, and
/// two frames in flight. Prints milliseconds per frame after warmup.
static void rate(int count, char **arguments)
{
    constexpr UINT warmup = 10;
    char *tail;
    const auto frames = strtoll(count > 5 ? arguments[5] : "", &tail, 10);
    if (*tail || frames <= warmup || frames > UINT_MAX) {
        printf("rate LISTS DRAWS SIZE FRAMES requires FRAMES > %u\n", warmup);
        ExitProcess(1);
    }
    UINT lists = atoi(arguments[2]), draws = atoi(arguments[3]),
         size = atoi(arguments[4]);
    D3D12_ROOT_PARAMETER parameter = {};
    parameter.ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    parameter.Constants = {0, 0, 1};
    parameter.ShaderVisibility = D3D12_SHADER_VISIBILITY_PIXEL;
    ID3D12RootSignature *root =
        make_root({1, &parameter, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE});
    auto vs = compile(FULL_VS, "vs_5_1");
    auto ps = compile(R"(
cbuffer c : register(b0) { uint k; };
float4 main(float4 p : SV_Position) : SV_Target {
    return float4((k & 255) / 255.0, 0, 0, 1);
}
)",
                      "ps_5_1");
    auto desc = pipeline_desc(root, vs, ps);
    ID3D12PipelineState *pipeline = graphics_pipeline(desc);
    ID3D12Resource *target = texture(DXGI_FORMAT_R8G8B8A8_UNORM, size,
                                     D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                                     D3D12_RESOURCE_STATE_RENDER_TARGET);
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1});
    D3D12_CPU_DESCRIPTOR_HANDLE handle =
        rtv->GetCPUDescriptorHandleForHeapStart();
    device->CreateRenderTargetView(target, nullptr, handle);
    // Two sets, one a frame in flight.
    ID3D12CommandAllocator *allocators[2][64] = {};
    ID3D12GraphicsCommandList *recorded[2][64] = {};
    lists = lists < 1 ? 1 : lists > 64 ? 64 : lists;
    for (UINT set = 0; set < 2; set++) {
        for (UINT l = 0; l < lists; l++) {
            create_list(allocators[set][l], recorded[set][l]);
            T(recorded[set][l]->Close());
        }
    }
    D3D12_VIEWPORT viewport = {0, 0, (float)size, (float)size, 0, 1};
    D3D12_RECT scissor = {0, 0, (LONG)size, (LONG)size};
    LARGE_INTEGER frequency, begin = {}, end;
    QueryPerformanceFrequency(&frequency);
    for (UINT frame = 0; frame < frames; frame++) {
        if (frame == warmup) {
            QueryPerformanceCounter(&begin);
        }
        if (frame >= 2) {
            wait_for_fence(fence_value - 1, frame);
        }
        UINT set = frame & 1;
        for (UINT l = 0; l < lists; l++) {
            ID3D12GraphicsCommandList *c = recorded[set][l];
            T(allocators[set][l]->Reset());
            T(c->Reset(allocators[set][l], pipeline));
            c->OMSetRenderTargets(1, &handle, FALSE, nullptr);
            c->RSSetViewports(1, &viewport);
            c->RSSetScissorRects(1, &scissor);
            c->SetGraphicsRootSignature(root);
            c->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            for (UINT d = l; d < draws; d += lists) {
                c->SetGraphicsRoot32BitConstant(0, d, 0);
                c->DrawInstanced(3, 1, 0, 0);
            }
            T(c->Close());
            ID3D12CommandList *one[] = {c};
            queue->ExecuteCommandLists(1, one);
        }
        T(queue->Signal(fence, ++fence_value));
    }
    wait_for_fence(fence_value, static_cast<UINT>(frames));
    QueryPerformanceCounter(&end);
    T(device->GetDeviceRemovedReason());
    double ms = (end.QuadPart - begin.QuadPart) * 1000.0 / frequency.QuadPart /
                (frames - warmup);
    printf("rate,%u,%u,%u,%.3f\n", lists, draws, size, ms);
    for (UINT set = 0; set < 2; set++) {
        for (UINT l = 0; l < lists; l++) {
            recorded[set][l]->Release();
            allocators[set][l]->Release();
        }
    }
    rtv->Release();
    target->Release();
    pipeline->Release();
    root->Release();
}

/// A removed device rejects new work, and once all of it is gone the adapter
/// opens a working one.
static void removal(IDXGIAdapter1 *adapter)
{
    ID3D12Device5 *removing = nullptr;
    T(device->QueryInterface(IID_PPV_ARGS(&removing)));
    removing->RemoveDevice();
    HRESULT reason = device->GetDeviceRemovedReason();
    ID3D12Resource *late = nullptr;
    D3D12_HEAP_PROPERTIES heap = {D3D12_HEAP_TYPE_DEFAULT};
    D3D12_RESOURCE_DESC desc = {};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    desc.Width = 65536;
    desc.Height = desc.DepthOrArraySize = desc.MipLevels = 1;
    desc.SampleDesc.Count = 1;
    desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    HRESULT creation = device->CreateCommittedResource(
        &heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON,
        nullptr, IID_PPV_ARGS(&late));
    printf("removal,%08lx,%08lx\n", (unsigned long)reason,
           (unsigned long)creation);
    if (late) {
        late->Release();
    }
    removing->Release();
    close_device();
    open_device(adapter);
    clear_and_copy();
    printf("removal-replacement,%08lx\n",
           (unsigned long)device->GetDeviceRemovedReason());
}

static void present(IDXGIFactory4 *factory)
{
    WNDCLASSW type = {};
    type.lpfnWndProc = DefWindowProcW;
    type.hInstance = GetModuleHandleW(nullptr);
    type.lpszClassName = L"d3d12-workload";
    RegisterClassW(&type);
    HWND window =
        CreateWindowW(type.lpszClassName, L"D3D12", WS_POPUP | WS_VISIBLE, 100,
                      100, 256, 256, nullptr, nullptr, type.hInstance, nullptr);
    ShowWindow(window, SW_SHOWNORMAL);
    ShowWindow(window, SW_SHOWNORMAL);
    SetWindowPos(window, HWND_TOPMOST, 100, 100, 256, 256, SWP_SHOWWINDOW);
    DXGI_SWAP_CHAIN_DESC1 desc = {};
    desc.Width = 256;
    desc.Height = 256;
    desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    IDXGISwapChain1 *one = nullptr;
    T(factory->CreateSwapChainForHwnd(queue, window, &desc, nullptr, nullptr,
                                      &one));
    IDXGISwapChain3 *chain = nullptr;
    T(one->QueryInterface(IID_PPV_ARGS(&chain)));
    one->Release();
    ID3D12DescriptorHeap *rtv =
        descriptor_heap({D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2});
    UINT step = device->GetDescriptorHandleIncrementSize(
        D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    ID3D12Resource *buffers[2];
    D3D12_CPU_DESCRIPTOR_HANDLE handles[2];
    for (UINT i = 0; i < 2; i++) {
        T(chain->GetBuffer(i, IID_PPV_ARGS(&buffers[i])));
        handles[i] = rtv->GetCPUDescriptorHandleForHeapStart();
        handles[i].ptr += i * step;
        device->CreateRenderTargetView(buffers[i], nullptr, handles[i]);
    }
    for (int frame = 0; frame < 60; frame++) {
        MSG message;
        while (PeekMessageW(&message, nullptr, 0, 0, PM_REMOVE)) {
            DispatchMessageW(&message);
        }
        UINT at = chain->GetCurrentBackBufferIndex();
        transition(buffers[at], D3D12_RESOURCE_STATE_PRESENT,
                   D3D12_RESOURCE_STATE_RENDER_TARGET);
        FLOAT color[4] = {1, 0, 1, 1};
        list->ClearRenderTargetView(handles[at], color, 0, nullptr);
        transition(buffers[at], D3D12_RESOURCE_STATE_RENDER_TARGET,
                   D3D12_RESOURCE_STATE_PRESENT);
        submit();
        fail("present", chain->Present(1, 0));
        Sleep(16);
    }
    printf("present,done\n");
    Sleep(15000);
    for (auto *buffer : buffers) {
        buffer->Release();
    }
    rtv->Release();
    chain->Release();
    DestroyWindow(window);
}

int main(int count, char **arguments)
{
    setvbuf(stdout, nullptr, _IONBF, 0);
    AddVectoredExceptionHandler(1, crash);
    const char *mode = count > 1 ? arguments[1] : "";
    if (!strcmp(mode, "opengl")) {
        opengl();
    }
    const DWORD hold_ms =
        count > 2 && !strcmp(mode, "hold") ? atoi(arguments[2]) : 0;
    const DWORD hold_tiled_ms =
        count > 2 && !strcmp(mode, "hold-tiled") ? atoi(arguments[2]) : 0;
    if (!strcmp(mode, "sm6")) {
        HMODULE library = LoadLibraryA("dxcompiler.dll");
        auto create = library ? (DxcCreateInstanceProc)GetProcAddress(
                                    library, "DxcCreateInstance")
                              : nullptr;
        fail("dxcompiler", create ? S_OK : E_NOINTERFACE);
        T(create(CLSID_DxcCompiler, IID_PPV_ARGS(&dxc)));
    }
    const bool benchmark = !strcmp(mode, "rate");
    const bool remove = !strcmp(mode, "removal");
    bool eleven_one = false;
    IDXGIFactory4 *factory = nullptr;
    T(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)));
    IDXGIAdapter1 *adapter = nullptr;
    for (UINT i = 0; factory->EnumAdapters1(i, &adapter) == S_OK; i++) {
        DXGI_ADAPTER_DESC1 desc;
        adapter->GetDesc1(&desc);
        printf("adapter,%u,%ls,%llu\n", i, desc.Description,
               (unsigned long long)desc.DedicatedVideoMemory);
        if (benchmark || remove) {
            if (i == 0) {
                open_device(adapter);
                if (remove) {
                    removal(adapter);
                } else {
                    rate(count, arguments);
                }
                close_device();
            }
            adapter->Release();
            continue;
        }
        open_device(adapter);
        D3D12_FEATURE_DATA_SHADER_MODEL highest = {D3D_SHADER_MODEL_6_6};
        T(device->CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, &highest,
                                      sizeof(highest)));
        model = highest.HighestShaderModel;
        printf("shader-model,%x\n", model);
        // Sixteen forced samples take FL11_1, which the first adapter decides.
        const D3D_FEATURE_LEVEL levels[] = {D3D_FEATURE_LEVEL_11_0,
                                            D3D_FEATURE_LEVEL_11_1,
                                            D3D_FEATURE_LEVEL_12_0};
        D3D12_FEATURE_DATA_FEATURE_LEVELS query = {3, levels};
        T(device->CheckFeatureSupport(D3D12_FEATURE_FEATURE_LEVELS, &query,
                                      sizeof(query)));
        if (i == 0) {
            eleven_one =
                query.MaxSupportedFeatureLevel >= D3D_FEATURE_LEVEL_11_1;
        }
        clear_and_copy();
        root_signature_draw(hold_ms);
        geometry();
        compute();
        volume_window();
        volume_clear();
        if (dxc && model >= D3D_SHADER_MODEL_6_0) {
            shader_model_6();
            view_instancing();
        }
        barrier_order(i == 0);
        placed();
        indirect();
        typed_unordered();
        buffer_views();
        image_views();
        multisample();
        stages();
        queries();
        stream_output();
        depth_and_mapping(DXGI_FORMAT_R24G8_TYPELESS,
                          DXGI_FORMAT_D24_UNORM_S8_UINT, "depth-and-mapping");
        depth_and_mapping(DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_D32_FLOAT,
                          "depth-and-mapping-d32");
        texture_reads(DXGI_FORMAT_A8_UNORM, DXGI_FORMAT_A8_UNORM,
                      DXGI_FORMAT_A8_UNORM, "alpha-only");
        texture_reads(DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM,
                      DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, "srgb-view");
        inputless_vertices();
        early_return();
        logic_ops();
        relaxed_casting();
        independent_rasterization(i == 0);
        vulkan_compat();
        if (eleven_one) {
            forced_sixteen(i == 0);
            vertex_writes();
            typed_loads();
            min_max_filtering();
            D3D12_FEATURE_DATA_D3D12_OPTIONS options = {};
            T(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, &options,
                                          sizeof(options)));
            printf("tiled-tier,%d\n", options.TiledResourcesTier >= 2);
            printf("feature-level-12-0,%d\n",
                   query.MaxSupportedFeatureLevel >= D3D_FEATURE_LEVEL_12_0);
            if (options.TiledResourcesTier >= 2) {
                tiled_buffer();
                tiled_texture();
                tiled_feedback(i == 0 ? hold_tiled_ms : 0);
                lod_clamps();
            }
        }
        if (i == 0 && !strcmp(mode, "present")) {
            present(factory);
        }
        close_device();
        adapter->Release();
    }
    factory->Release();
    if (dxc) {
        dxc->Release();
    }
    return 0;
}
