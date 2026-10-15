#pragma once

#include "vk_core.h"

namespace prism::gpu {

// ID3D11Device + IDXGIDevice. Creation methods are in vk_resources.cpp.
class DeviceImpl final : public ID3D11Device, public IDXGIDevice {
public:
    DeviceImpl();
    // IUnknown
    HRESULT QueryInterface(REFIID iid, void** out) override;
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override;
    // IDXGIObject / IDXGIDevice
    HRESULT GetParent(REFIID iid, void** parent) override;
    HRESULT GetAdapter(IDXGIAdapter** adapter) override;
    // ID3D11Device
    HRESULT CreateBuffer(const D3D11_BUFFER_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Buffer** out) override;
    HRESULT CreateTexture2D(const D3D11_TEXTURE2D_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Texture2D** out) override;
    HRESULT CreateShaderResourceView(ID3D11Resource* resource, const D3D11_SHADER_RESOURCE_VIEW_DESC* desc, ID3D11ShaderResourceView** out) override;
    HRESULT CreateUnorderedAccessView(ID3D11Resource* resource, const D3D11_UNORDERED_ACCESS_VIEW_DESC* desc, ID3D11UnorderedAccessView** out) override;
    HRESULT CreateRenderTargetView(ID3D11Resource* resource, const D3D11_RENDER_TARGET_VIEW_DESC* desc, ID3D11RenderTargetView** out) override;
    HRESULT CreateDepthStencilView(ID3D11Resource* resource, const D3D11_DEPTH_STENCIL_VIEW_DESC* desc, ID3D11DepthStencilView** out) override;
    HRESULT CreateInputLayout(const D3D11_INPUT_ELEMENT_DESC* elements, UINT count, const void* bytecode, SIZE_T size, ID3D11InputLayout** out) override;
    HRESULT CreateVertexShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11VertexShader** out) override;
    HRESULT CreatePixelShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11PixelShader** out) override;
    HRESULT CreateComputeShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11ComputeShader** out) override;
    HRESULT CreateRasterizerState(const D3D11_RASTERIZER_DESC* desc, ID3D11RasterizerState** out) override;
    HRESULT CreateDepthStencilState(const D3D11_DEPTH_STENCIL_DESC* desc, ID3D11DepthStencilState** out) override;
    HRESULT CreateBlendState(const D3D11_BLEND_DESC* desc, ID3D11BlendState** out) override;
    HRESULT CreateSamplerState(const D3D11_SAMPLER_DESC* desc, ID3D11SamplerState** out) override;
    HRESULT CreateQuery(const D3D11_QUERY_DESC* desc, ID3D11Query** out) override;

private:
    ~DeviceImpl();
    std::atomic<int> refs_{1};
    HRESULT CreateShader(const void* bytecode, SIZE_T size, Stage expected, std::shared_ptr<ShaderCode>& out);
};

// The shared shader-code table of the pipeline layouts built from (vertex, pixel) pairs.
struct PipelineLayoutInfo {
    VkDescriptorSetLayout setLayout = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    struct Entry {
        uint32_t binding;
        VkDescriptorType type;
        Stage stage;
        const SpvBinding* info;
    };
    std::vector<Entry> entries;
};

// ID3D11DeviceContext + ID3DUserDefinedAnnotation.
class ContextImpl final : public ID3D11DeviceContext, public ID3DUserDefinedAnnotation {
public:
    ContextImpl();
    // IUnknown
    HRESULT QueryInterface(REFIID iid, void** out) override;
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override;
    void GetDevice(ID3D11Device** d) override;
    // ID3DUserDefinedAnnotation
    int BeginEvent(LPCWSTR) override { return 0; }
    int EndEvent() override { return 0; }

    // State.
    void VSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* b) override { SetCbs(0, start, count, b); }
    void PSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* b) override { SetCbs(1, start, count, b); }
    void CSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* b) override { SetCbs(2, start, count, b); }
    void VSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* v) override { SetSrvs(0, start, count, v); }
    void PSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* v) override { SetSrvs(1, start, count, v); }
    void CSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* v) override { SetSrvs(2, start, count, v); }
    void VSSetSamplers(UINT start, UINT count, ID3D11SamplerState* const* s) override { SetSamplers(0, start, count, s); }
    void PSSetSamplers(UINT start, UINT count, ID3D11SamplerState* const* s) override { SetSamplers(1, start, count, s); }
    void VSSetShader(ID3D11VertexShader* s, ID3D11ClassInstance* const*, UINT) override;
    void PSSetShader(ID3D11PixelShader* s, ID3D11ClassInstance* const*, UINT) override;
    void CSSetShader(ID3D11ComputeShader* s, ID3D11ClassInstance* const*, UINT) override;
    void CSSetUnorderedAccessViews(UINT start, UINT count, ID3D11UnorderedAccessView* const* views, const UINT*) override;
    void IASetInputLayout(ID3D11InputLayout* layout) override;
    void IASetVertexBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers, const UINT* strides, const UINT* offsets) override;
    void IASetIndexBuffer(ID3D11Buffer* buffer, DXGI_FORMAT format, UINT offset) override;
    void IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY topology) override { topology_ = topology; }
    void RSSetState(ID3D11RasterizerState* state) override;
    void RSSetViewports(UINT count, const D3D11_VIEWPORT* viewports) override;
    void RSSetScissorRects(UINT count, const D3D11_RECT* rects) override;
    void OMSetRenderTargets(UINT count, ID3D11RenderTargetView* const* rtvs, ID3D11DepthStencilView* dsv) override;
    void OMSetBlendState(ID3D11BlendState* state, const FLOAT blendFactor[4], UINT sampleMask) override;
    void OMSetDepthStencilState(ID3D11DepthStencilState* state, UINT) override;
    // Work.
    void ClearRenderTargetView(ID3D11RenderTargetView* rtv, const FLOAT color[4]) override;
    void ClearDepthStencilView(ID3D11DepthStencilView* dsv, UINT flags, FLOAT depth, UINT8 stencil) override;
    void Draw(UINT vertexCount, UINT startVertex) override;
    void DrawIndexed(UINT indexCount, UINT startIndex, INT baseVertex) override;
    void DrawIndexedInstanced(UINT indexCountPerInstance, UINT instanceCount, UINT startIndex, INT baseVertex, UINT startInstance) override;
    void Dispatch(UINT x, UINT y, UINT z) override;
    HRESULT Map(ID3D11Resource* resource, UINT subresource, D3D11_MAP type, UINT flags, D3D11_MAPPED_SUBRESOURCE* mapped) override;
    void Unmap(ID3D11Resource* resource, UINT subresource) override;
    void UpdateSubresource(ID3D11Resource* dst, UINT subresource, const D3D11_BOX* box, const void* data, UINT rowPitch, UINT depthPitch) override;
    void CopyResource(ID3D11Resource* dst, ID3D11Resource* src) override;
    void GenerateMips(ID3D11ShaderResourceView* srv) override;
    void Begin(ID3D11Asynchronous*) override {}
    void End(ID3D11Asynchronous* async) override;
    HRESULT GetData(ID3D11Asynchronous* async, void* data, UINT size, UINT flags) override;
    void ClearState() override;
    void Flush() override;

    // Device hooks.
    void BeforeSubmit();     // closes the open rendering
    void AfterNewSlot();     // the command buffer is new: everything must be bound again
    void EndRendering();

private:
    ~ContextImpl();
    std::atomic<int> refs_{1};

    // ---- bound state (the context owns a reference to everything bound, like D3D11)
    ComPtr<ID3D11VertexShader> vs_;
    ComPtr<ID3D11PixelShader> ps_;
    ComPtr<ID3D11ComputeShader> cs_;
    ComPtr<ID3D11InputLayout> layout_;
    D3D11_PRIMITIVE_TOPOLOGY topology_ = D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
    struct VertexBuffer { ComPtr<ID3D11Buffer> buffer; UINT stride = 0, offset = 0; };
    VertexBuffer vbs_[16];
    ComPtr<ID3D11Buffer> ib_;
    DXGI_FORMAT ibFormat_ = DXGI_FORMAT_R32_UINT;
    UINT ibOffset_ = 0;
    ComPtr<ID3D11Buffer> cbs_[3][16];
    ComPtr<ID3D11ShaderResourceView> srvs_[3][48];
    ComPtr<ID3D11SamplerState> samplers_[3][32];
    ComPtr<ID3D11UnorderedAccessView> uavs_[32];
    ComPtr<ID3D11RenderTargetView> rtvs_[8];
    UINT rtvCount_ = 0;
    ComPtr<ID3D11DepthStencilView> dsv_;
    ComPtr<ID3D11RasterizerState> rs_;
    ComPtr<ID3D11DepthStencilState> dss_;
    ComPtr<ID3D11BlendState> bs_;
    float blendFactor_[4] = {1, 1, 1, 1};
    D3D11_VIEWPORT viewport_{};
    bool haveViewport_ = false;
    D3D11_RECT scissor_{};
    bool haveScissor_ = false;

    void SetCbs(int stage, UINT start, UINT count, ID3D11Buffer* const* b);
    void SetSrvs(int stage, UINT start, UINT count, ID3D11ShaderResourceView* const* v);
    void SetSamplers(int stage, UINT start, UINT count, ID3D11SamplerState* const* s);

    // ---- recording state
    bool rendering_ = false;
    struct ActiveTargets {
        const void* rtv[8] = {};
        uint32_t rtvCount = 0;
        const void* dsv = nullptr;
        bool operator==(const ActiveTargets& o) const {
            return rtvCount == o.rtvCount && dsv == o.dsv && std::equal(std::begin(rtv), std::end(rtv), std::begin(o.rtv));
        }
    } active_;
    VkExtent2D area_{0, 0};
    // Clears recorded before the rendering began become load operations.
    struct PendingClear { bool color[8] = {}; float rgba[8][4] = {}; bool depth = false; float depthValue = 1.0f; } clears_;

    uint64_t lastPipeline_ = 0;        // pipeline bound in the current command buffer
    VkPipeline boundPipeline_ = VK_NULL_HANDLE;
    VkDescriptorSet descriptorSet_ = VK_NULL_HANDLE;
    bool dynamicStateDirty_ = true;
    bool vertexDirty_ = true;
    bool indexDirty_ = true;
    VkViewport boundViewport_{};
    VkRect2D boundScissor_{};
    float boundBlend_[4] = {};

    bool BeginRenderingIfNeeded();
    bool PrepareGraphics(bool indexed);
    bool PrepareCompute();
    bool BindDescriptors(const PipelineLayoutInfo& layout, VkPipelineBindPoint bind, const ShaderCode* stages[3]);
    VkPipeline GetGraphicsPipeline(const PipelineLayoutInfo& layout);
    const PipelineLayoutInfo* GetLayout(const ShaderCode* vs, const ShaderCode* ps, const ShaderCode* cs);
    void EnsureStateForTransfers();
    void ClearViewStandalone(ViewData& v, const float* rgba, bool depth, float depthValue);
    bool ImageConflictsWithTargets(const ViewData& v) const;
    void TransitionBoundResources(const ShaderCode* stages[3]);

    struct PipelineKey;
    struct PipelineCache;
    std::unique_ptr<PipelineCache> pipelines_;
    std::unordered_map<uint64_t, PipelineLayoutInfo> layouts_;
};

}  // namespace prism::gpu
