// ID3D11DeviceContext on Vulkan: the immediate context's state machine, barriers, pipelines and draws.
#include <algorithm>
#include <cstring>

#include "vk_context.h"

namespace prism::gpu {

namespace {

template <class T>
T* As(ID3D11Resource* r) { return dynamic_cast<T*>(r); }

VkCompareOp ToCompare(D3D11_COMPARISON_FUNC f) {
    switch (f) {
        case D3D11_COMPARISON_NEVER: return VK_COMPARE_OP_NEVER;
        case D3D11_COMPARISON_LESS: return VK_COMPARE_OP_LESS;
        case D3D11_COMPARISON_EQUAL: return VK_COMPARE_OP_EQUAL;
        case D3D11_COMPARISON_LESS_EQUAL: return VK_COMPARE_OP_LESS_OR_EQUAL;
        case D3D11_COMPARISON_GREATER: return VK_COMPARE_OP_GREATER;
        case D3D11_COMPARISON_NOT_EQUAL: return VK_COMPARE_OP_NOT_EQUAL;
        case D3D11_COMPARISON_GREATER_EQUAL: return VK_COMPARE_OP_GREATER_OR_EQUAL;
        default: return VK_COMPARE_OP_ALWAYS;
    }
}

VkBlendFactor ToBlend(D3D11_BLEND b) {
    switch (b) {
        case D3D11_BLEND_ZERO: return VK_BLEND_FACTOR_ZERO;
        case D3D11_BLEND_ONE: return VK_BLEND_FACTOR_ONE;
        case D3D11_BLEND_SRC_COLOR: return VK_BLEND_FACTOR_SRC_COLOR;
        case D3D11_BLEND_INV_SRC_COLOR: return VK_BLEND_FACTOR_ONE_MINUS_SRC_COLOR;
        case D3D11_BLEND_SRC_ALPHA: return VK_BLEND_FACTOR_SRC_ALPHA;
        case D3D11_BLEND_INV_SRC_ALPHA: return VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
        case D3D11_BLEND_DEST_ALPHA: return VK_BLEND_FACTOR_DST_ALPHA;
        case D3D11_BLEND_INV_DEST_ALPHA: return VK_BLEND_FACTOR_ONE_MINUS_DST_ALPHA;
        case D3D11_BLEND_DEST_COLOR: return VK_BLEND_FACTOR_DST_COLOR;
        case D3D11_BLEND_INV_DEST_COLOR: return VK_BLEND_FACTOR_ONE_MINUS_DST_COLOR;
        case D3D11_BLEND_SRC_ALPHA_SAT: return VK_BLEND_FACTOR_SRC_ALPHA_SATURATE;
        default: return VK_BLEND_FACTOR_ONE;
    }
}

VkBlendOp ToBlendOp(D3D11_BLEND_OP o) {
    switch (o) {
        case D3D11_BLEND_OP_SUBTRACT: return VK_BLEND_OP_SUBTRACT;
        case D3D11_BLEND_OP_REV_SUBTRACT: return VK_BLEND_OP_REVERSE_SUBTRACT;
        case D3D11_BLEND_OP_MIN: return VK_BLEND_OP_MIN;
        case D3D11_BLEND_OP_MAX: return VK_BLEND_OP_MAX;
        default: return VK_BLEND_OP_ADD;
    }
}

VkPrimitiveTopology ToTopology(D3D11_PRIMITIVE_TOPOLOGY t) {
    switch (t) {
        case D3D11_PRIMITIVE_TOPOLOGY_POINTLIST: return VK_PRIMITIVE_TOPOLOGY_POINT_LIST;
        case D3D11_PRIMITIVE_TOPOLOGY_LINELIST: return VK_PRIMITIVE_TOPOLOGY_LINE_LIST;
        case D3D11_PRIMITIVE_TOPOLOGY_LINESTRIP: return VK_PRIMITIVE_TOPOLOGY_LINE_STRIP;
        case D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP: return VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP;
        default: return VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    }
}

const ShaderCode* CodeOf(ID3D11VertexShader* s) { return s ? static_cast<VertexShaderImpl*>(s)->code.get() : nullptr; }
const ShaderCode* CodeOf(ID3D11PixelShader* s) { return s ? static_cast<PixelShaderImpl*>(s)->code.get() : nullptr; }
const ShaderCode* CodeOf(ID3D11ComputeShader* s) { return s ? static_cast<ComputeShaderImpl*>(s)->code.get() : nullptr; }

std::string Lower(std::string s) {
    for (char& c : s) c = (char)std::tolower((unsigned char)c);
    return s;
}

VkImageLayout AttachmentLayout(const ViewData& v) {
    return v.aspect & VK_IMAGE_ASPECT_DEPTH_BIT ? VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL : VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
}

bool Overlaps(const ViewData& a, const ViewData& b) {
    if (a.tex != b.tex) return false;
    bool mips = a.baseMip < b.baseMip + b.mipCount && b.baseMip < a.baseMip + a.mipCount;
    bool layers = a.baseLayer < b.baseLayer + b.layerCount && b.baseLayer < a.baseLayer + a.layerCount;
    return mips && layers;
}

}  // namespace

struct ContextImpl::PipelineCache {
    std::unordered_map<std::string, VkPipeline> map;
};

ContextImpl::ContextImpl() : pipelines_(std::make_unique<PipelineCache>()) {
    Dev().context = this;
    viewport_ = {};
    scissor_ = {};
}

ContextImpl::~ContextImpl() {
    if (Dev().context == this) Dev().context = nullptr;
    Device& d = Dev();
    if (d.device) {
        d.WaitIdle();
        for (auto& [k, p] : pipelines_->map) vk.vkDestroyPipeline(d.device, p, nullptr);
        for (auto& [k, l] : layouts_) {
            vk.vkDestroyPipelineLayout(d.device, l.layout, nullptr);
            vk.vkDestroyDescriptorSetLayout(d.device, l.setLayout, nullptr);
        }
    }
}

ULONG ContextImpl::Release() {
    ULONG r = (ULONG)--refs_;
    if (r == 0) delete this;
    return r;
}

HRESULT ContextImpl::QueryInterface(REFIID iid, void** out) {
    *out = nullptr;
    if (iid == __uuidof(ID3D11DeviceContext) || iid == __uuidof(IUnknown)) *out = static_cast<ID3D11DeviceContext*>(this);
    else if (iid == __uuidof(ID3DUserDefinedAnnotation)) *out = static_cast<ID3DUserDefinedAnnotation*>(this);
    else return E_NOINTERFACE;
    AddRef();
    return S_OK;
}

void ContextImpl::GetDevice(ID3D11Device** d) {
    *d = GlobalD3DDevice();
    if (*d) (*d)->AddRef();
}

// ------------------------------------------------------------------------------------------------ state setters
void ContextImpl::SetCbs(int stage, UINT start, UINT count, ID3D11Buffer* const* b) {
    for (UINT i = 0; i < count && start + i < 16; ++i) cbs_[stage][start + i] = b ? b[i] : nullptr;
}
void ContextImpl::SetSrvs(int stage, UINT start, UINT count, ID3D11ShaderResourceView* const* v) {
    for (UINT i = 0; i < count && start + i < 48; ++i) srvs_[stage][start + i] = v ? v[i] : nullptr;
}
void ContextImpl::SetSamplers(int stage, UINT start, UINT count, ID3D11SamplerState* const* s) {
    for (UINT i = 0; i < count && start + i < 32; ++i) samplers_[stage][start + i] = s ? s[i] : nullptr;
}
void ContextImpl::VSSetShader(ID3D11VertexShader* s, ID3D11ClassInstance* const*, UINT) { vs_ = s; }
void ContextImpl::PSSetShader(ID3D11PixelShader* s, ID3D11ClassInstance* const*, UINT) { ps_ = s; }
void ContextImpl::CSSetShader(ID3D11ComputeShader* s, ID3D11ClassInstance* const*, UINT) { cs_ = s; }
void ContextImpl::CSSetUnorderedAccessViews(UINT start, UINT count, ID3D11UnorderedAccessView* const* views, const UINT*) {
    for (UINT i = 0; i < count && start + i < 32; ++i) uavs_[start + i] = views ? views[i] : nullptr;
}
void ContextImpl::IASetInputLayout(ID3D11InputLayout* layout) { layout_ = layout; }
void ContextImpl::IASetVertexBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers, const UINT* strides, const UINT* offsets) {
    for (UINT i = 0; i < count && start + i < 16; ++i) {
        vbs_[start + i].buffer = buffers ? buffers[i] : nullptr;
        vbs_[start + i].stride = strides ? strides[i] : 0;
        vbs_[start + i].offset = offsets ? offsets[i] : 0;
    }
}
void ContextImpl::IASetIndexBuffer(ID3D11Buffer* buffer, DXGI_FORMAT format, UINT offset) {
    ib_ = buffer;
    ibFormat_ = format;
    ibOffset_ = offset;
}
void ContextImpl::RSSetState(ID3D11RasterizerState* state) { rs_ = state; }
void ContextImpl::RSSetViewports(UINT count, const D3D11_VIEWPORT* viewports) {
    if (count > 0 && viewports) { viewport_ = viewports[0]; haveViewport_ = true; }
}
void ContextImpl::RSSetScissorRects(UINT count, const D3D11_RECT* rects) {
    if (count > 0 && rects) { scissor_ = rects[0]; haveScissor_ = true; }
}
void ContextImpl::OMSetBlendState(ID3D11BlendState* state, const FLOAT blendFactor[4], UINT) {
    bs_ = state;
    for (int i = 0; i < 4; ++i) blendFactor_[i] = blendFactor ? blendFactor[i] : 1.0f;
}
void ContextImpl::OMSetDepthStencilState(ID3D11DepthStencilState* state, UINT) { dss_ = state; }

void ContextImpl::OMSetRenderTargets(UINT count, ID3D11RenderTargetView* const* rtvs, ID3D11DepthStencilView* dsv) {
    // Clears recorded for the old targets must land before they are replaced.
    bool pending = clears_.depth;
    for (bool c : clears_.color) pending = pending || c;
    ActiveTargets want{};
    want.rtvCount = std::min(count, 8u);
    for (UINT i = 0; i < want.rtvCount; ++i) want.rtv[i] = rtvs ? rtvs[i] : nullptr;
    want.dsv = dsv;
    ActiveTargets have{};
    have.rtvCount = rtvCount_;
    for (UINT i = 0; i < rtvCount_; ++i) have.rtv[i] = rtvs_[i].Get();
    have.dsv = dsv_.Get();
    if (pending && !(want == have)) {
        BeginRenderingIfNeeded();
        EndRendering();
    }
    for (auto& r : rtvs_) r = nullptr;
    rtvCount_ = want.rtvCount;
    for (UINT i = 0; i < rtvCount_; ++i) rtvs_[i] = rtvs ? rtvs[i] : nullptr;
    dsv_ = dsv;
}

// ------------------------------------------------------------------------------------------------ rendering
void ContextImpl::EndRendering() {
    if (!rendering_) return;
    vk.vkCmdEndRendering(Dev().cmd);
    rendering_ = false;
}

void ContextImpl::BeforeSubmit() {
    // Pending clears are real work: give them a pass.
    bool pending = clears_.depth;
    for (bool c : clears_.color) pending = pending || c;
    if (pending) BeginRenderingIfNeeded();
    EndRendering();
}

void ContextImpl::AfterNewSlot() {
    boundPipeline_ = VK_NULL_HANDLE;
    descriptorSet_ = VK_NULL_HANDLE;
    lastPipeline_ = 0;
    dynamicStateDirty_ = true;
    rendering_ = false;
}

bool ContextImpl::BeginRenderingIfNeeded() {
    Device& dev = Dev();
    ActiveTargets want{};
    want.rtvCount = rtvCount_;
    for (UINT i = 0; i < rtvCount_; ++i) want.rtv[i] = rtvs_[i].Get();
    want.dsv = dsv_.Get();
    if (rendering_ && want == active_) return true;
    EndRendering();

    VkRenderingAttachmentInfo colors[8] = {};
    uint32_t colorCount = 0;
    VkRenderingAttachmentInfo depth{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    bool haveDepth = false;
    uint32_t w = ~0u, h = ~0u;
    for (UINT i = 0; i < rtvCount_; ++i) {
        colors[i].sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO;
        auto* rtv = static_cast<RtvImpl*>(rtvs_[i].Get());
        if (!rtv) {
            colors[i].imageView = VK_NULL_HANDLE;
            colors[i].loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
            colors[i].storeOp = VK_ATTACHMENT_STORE_OP_NONE;
            colorCount = i + 1;
            continue;
        }
        ViewData& v = rtv->d;
        TransitionImage(dev.cmd, v.tex->state, v.baseMip, 1, v.baseLayer, 1, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
        colors[i].imageView = v.view;
        colors[i].imageLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
        colors[i].loadOp = clears_.color[i] ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD;
        colors[i].storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        std::memcpy(colors[i].clearValue.color.float32, clears_.rgba[i], sizeof(float) * 4);
        colorCount = i + 1;
        w = std::min(w, v.width);
        h = std::min(h, v.height);
    }
    if (auto* dsv = static_cast<DsvImpl*>(dsv_.Get())) {
        ViewData& v = dsv->d;
        TransitionImage(dev.cmd, v.tex->state, v.baseMip, 1, v.baseLayer, 1, VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL);
        depth.imageView = v.view;
        depth.imageLayout = VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL;
        depth.loadOp = clears_.depth ? VK_ATTACHMENT_LOAD_OP_CLEAR : VK_ATTACHMENT_LOAD_OP_LOAD;
        depth.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        depth.clearValue.depthStencil = {clears_.depthValue, 0};
        haveDepth = true;
        w = std::min(w, v.width);
        h = std::min(h, v.height);
    }
    if (w == ~0u) return false;   // nothing to render to
    area_ = {w, h};
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, area_};
    ri.layerCount = 1;
    ri.colorAttachmentCount = colorCount;
    ri.pColorAttachments = colors;
    ri.pDepthAttachment = haveDepth ? &depth : nullptr;
    vk.vkCmdBeginRendering(dev.cmd, &ri);
    rendering_ = true;
    active_ = want;
    clears_ = PendingClear{};
    dynamicStateDirty_ = true;
    return true;
}

void ContextImpl::ClearViewStandalone(ViewData& v, const float* rgba, bool depth, float depthValue) {
    Device& dev = Dev();
    EndRendering();
    VkImageLayout layout = depth ? VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL : VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    TransitionImage(dev.cmd, v.tex->state, v.baseMip, 1, v.baseLayer, 1, layout);
    VkRenderingAttachmentInfo att{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    att.imageView = v.view;
    att.imageLayout = layout;
    att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    if (depth) att.clearValue.depthStencil = {depthValue, 0};
    else std::memcpy(att.clearValue.color.float32, rgba, sizeof(float) * 4);
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {v.width, v.height}};
    ri.layerCount = 1;
    if (depth) { ri.pDepthAttachment = &att; }
    else { ri.colorAttachmentCount = 1; ri.pColorAttachments = &att; }
    vk.vkCmdBeginRendering(dev.cmd, &ri);
    vk.vkCmdEndRendering(dev.cmd);
}

void ContextImpl::ClearRenderTargetView(ID3D11RenderTargetView* rtv, const FLOAT color[4]) {
    if (!rtv) return;
    int index = -1;
    for (UINT i = 0; i < rtvCount_; ++i)
        if (rtvs_[i].Get() == rtv) { index = (int)i; break; }
    if (index < 0) { ClearViewStandalone(static_cast<RtvImpl*>(rtv)->d, color, false, 0); return; }
    if (rendering_) {
        ActiveTargets cur{};
        cur.rtvCount = rtvCount_;
        for (UINT i = 0; i < rtvCount_; ++i) cur.rtv[i] = rtvs_[i].Get();
        cur.dsv = dsv_.Get();
        if (!(cur == active_)) EndRendering();
    }
    if (!rendering_) {
        clears_.color[index] = true;
        std::memcpy(clears_.rgba[index], color, sizeof(float) * 4);
        return;
    }
    VkClearAttachment ca{};
    ca.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    ca.colorAttachment = (uint32_t)index;
    std::memcpy(ca.clearValue.color.float32, color, sizeof(float) * 4);
    VkClearRect cr{{{0, 0}, area_}, 0, 1};
    vk.vkCmdClearAttachments(Dev().cmd, 1, &ca, 1, &cr);
}

void ContextImpl::ClearDepthStencilView(ID3D11DepthStencilView* dsv, UINT flags, FLOAT depth, UINT8) {
    if (!dsv || !(flags & D3D11_CLEAR_DEPTH)) return;
    if (dsv_.Get() != dsv) { ClearViewStandalone(static_cast<DsvImpl*>(dsv)->d, nullptr, true, depth); return; }
    if (rendering_) {
        ActiveTargets cur{};
        cur.rtvCount = rtvCount_;
        for (UINT i = 0; i < rtvCount_; ++i) cur.rtv[i] = rtvs_[i].Get();
        cur.dsv = dsv_.Get();
        if (!(cur == active_)) EndRendering();
    }
    if (!rendering_) {
        clears_.depth = true;
        clears_.depthValue = depth;
        return;
    }
    VkClearAttachment ca{};
    ca.aspectMask = VK_IMAGE_ASPECT_DEPTH_BIT;
    ca.clearValue.depthStencil = {depth, 0};
    VkClearRect cr{{{0, 0}, area_}, 0, 1};
    vk.vkCmdClearAttachments(Dev().cmd, 1, &ca, 1, &cr);
}

// ------------------------------------------------------------------------------------------------ pipelines
const PipelineLayoutInfo* ContextImpl::GetLayout(const ShaderCode* vs, const ShaderCode* ps, const ShaderCode* cs) {
    uint64_t a = vs ? vs->id : 0, b = ps ? ps->id : 0, c = cs ? cs->id : 0;
    uint64_t key = a * 0x9E3779B97F4A7C15ull ^ (b + 0x7F4A7C15ull) * 0xC2B2AE3D27D4EB4Full ^ c * 0x165667B19E3779F9ull;
    auto it = layouts_.find(key);
    if (it != layouts_.end()) return &it->second;

    PipelineLayoutInfo li;
    std::vector<VkDescriptorSetLayoutBinding> binds;
    const ShaderCode* codes[3] = {vs, ps, cs};
    const VkShaderStageFlags stageFlags[3] = {VK_SHADER_STAGE_VERTEX_BIT, VK_SHADER_STAGE_FRAGMENT_BIT, VK_SHADER_STAGE_COMPUTE_BIT};
    for (int s = 0; s < 3; ++s) {
        if (!codes[s]) continue;
        for (const SpvBinding& sb : codes[s]->refl.bindings) {
            VkDescriptorType type = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
            switch (sb.kind) {
                case SpvResource::UniformBuffer: type = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER; break;
                case SpvResource::StorageBuffer: type = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER; break;
                case SpvResource::SampledImage: type = VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE; break;
                case SpvResource::StorageImage: type = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE; break;
                case SpvResource::Sampler: type = VK_DESCRIPTOR_TYPE_SAMPLER; break;
            }
            VkDescriptorSetLayoutBinding lb{};
            lb.binding = sb.binding;
            lb.descriptorType = type;
            lb.descriptorCount = 1;
            lb.stageFlags = stageFlags[s];
            binds.push_back(lb);
            li.entries.push_back({sb.binding, type, (Stage)s, &sb});
        }
    }
    Device& dev = Dev();
    VkDescriptorSetLayoutCreateInfo dl{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    dl.bindingCount = (uint32_t)binds.size();
    dl.pBindings = binds.data();
    if (vk.vkCreateDescriptorSetLayout(dev.device, &dl, nullptr, &li.setLayout) != VK_SUCCESS) return nullptr;
    VkPipelineLayoutCreateInfo pl{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pl.setLayoutCount = 1;
    pl.pSetLayouts = &li.setLayout;
    if (vk.vkCreatePipelineLayout(dev.device, &pl, nullptr, &li.layout) != VK_SUCCESS) return nullptr;
    // The shader codes are kept alive by the bound shader objects while a pipeline using them can be drawn; entries
    // point into their reflection, which only changes with the shader object.
    return &layouts_.emplace(key, std::move(li)).first->second;
}

VkPipeline ContextImpl::GetGraphicsPipeline(const PipelineLayoutInfo& layout) {
    Device& dev = Dev();
    const ShaderCode* vs = CodeOf(vs_.Get());
    const ShaderCode* ps = CodeOf(ps_.Get());
    auto* il = static_cast<InputLayoutImpl*>(layout_.Get());
    auto* rs = static_cast<RasterizerImpl*>(rs_.Get());
    auto* ds = static_cast<DepthStencilImpl*>(dss_.Get());
    auto* bs = static_cast<BlendImpl*>(bs_.Get());

    // Attachment formats come from the bound views.
    VkFormat colorFormats[8] = {};
    uint32_t colorCount = rtvCount_;
    for (uint32_t i = 0; i < colorCount; ++i) {
        auto* rtv = static_cast<RtvImpl*>(rtvs_[i].Get());
        colorFormats[i] = rtv ? rtv->d.format : VK_FORMAT_UNDEFINED;
    }
    VkFormat depthFormat = dsv_ ? static_cast<DsvImpl*>(dsv_.Get())->d.format : VK_FORMAT_UNDEFINED;

    struct Key {
        uint64_t vs, ps, il, rs, ds, bs, layout;
        uint32_t topology, colorCount, depthFormat;
        uint32_t strides[16];
        uint32_t formats[8];
    } key;
    std::memset(&key, 0, sizeof(key));
    key.vs = vs->id;
    key.ps = ps ? ps->id : 0;
    key.il = il ? il->id : 0;
    key.rs = rs ? rs->id : 0;
    key.ds = ds ? ds->id : 0;
    key.bs = bs ? bs->id : 0;
    key.layout = (uint64_t)(uintptr_t)layout.layout;
    key.topology = (uint32_t)topology_;
    key.colorCount = colorCount;
    key.depthFormat = (uint32_t)depthFormat;
    for (int i = 0; i < 16; ++i) key.strides[i] = vbs_[i].stride;
    for (uint32_t i = 0; i < colorCount; ++i) key.formats[i] = (uint32_t)colorFormats[i];
    std::string k((const char*)&key, sizeof(key));
    auto it = pipelines_->map.find(k);
    if (it != pipelines_->map.end()) return it->second;

    // ---- vertex input
    std::vector<VkVertexInputBindingDescription> vbinds;
    std::vector<VkVertexInputAttributeDescription> attrs;
    for (const SpvInput& in : vs->refl.inputs) {
        const InputLayoutImpl::Element* found = nullptr;
        if (il)
            for (auto& e : il->elements)
                if (e.index == in.index && e.semantic == Lower(in.semantic)) { found = &e; break; }
        if (!found) return VK_NULL_HANDLE;
        VkVertexInputAttributeDescription a{};
        a.location = in.location;
        a.binding = found->slot;
        a.format = ToVkFormat(found->format);
        a.offset = found->offset;
        attrs.push_back(a);
        bool have = false;
        for (auto& b : vbinds) have = have || b.binding == found->slot;
        if (!have) {
            VkVertexInputBindingDescription b{};
            b.binding = found->slot;
            b.stride = vbs_[found->slot].stride;
            b.inputRate = found->perInstance ? VK_VERTEX_INPUT_RATE_INSTANCE : VK_VERTEX_INPUT_RATE_VERTEX;
            vbinds.push_back(b);
        }
    }
    VkPipelineVertexInputStateCreateInfo vi{VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    vi.vertexBindingDescriptionCount = (uint32_t)vbinds.size();
    vi.pVertexBindingDescriptions = vbinds.data();
    vi.vertexAttributeDescriptionCount = (uint32_t)attrs.size();
    vi.pVertexAttributeDescriptions = attrs.data();

    VkPipelineInputAssemblyStateCreateInfo ia{VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    ia.topology = ToTopology(topology_);

    VkPipelineViewportStateCreateInfo vp{VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    vp.viewportCount = 1;
    vp.scissorCount = 1;

    D3D11_RASTERIZER_DESC rd{};
    rd.FillMode = D3D11_FILL_SOLID;
    rd.CullMode = D3D11_CULL_BACK;
    rd.DepthClipEnable = TRUE;
    if (rs) rd = rs->desc;
    VkPipelineRasterizationStateCreateInfo ra{VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    ra.polygonMode = rd.FillMode == D3D11_FILL_WIREFRAME ? VK_POLYGON_MODE_LINE : VK_POLYGON_MODE_FILL;
    ra.cullMode = rd.CullMode == D3D11_CULL_NONE ? VK_CULL_MODE_NONE : rd.CullMode == D3D11_CULL_FRONT ? VK_CULL_MODE_FRONT_BIT : VK_CULL_MODE_BACK_BIT;
    // The viewport is flipped (negative height) to keep D3D's clip space, which keeps D3D's winding meaning.
    ra.frontFace = rd.FrontCounterClockwise ? VK_FRONT_FACE_COUNTER_CLOCKWISE : VK_FRONT_FACE_CLOCKWISE;
    ra.depthClampEnable = rd.DepthClipEnable ? VK_FALSE : VK_TRUE;
    ra.depthBiasEnable = (rd.DepthBias != 0 || rd.SlopeScaledDepthBias != 0.0f) ? VK_TRUE : VK_FALSE;
    ra.depthBiasConstantFactor = (float)rd.DepthBias;
    ra.depthBiasClamp = rd.DepthBiasClamp;
    ra.depthBiasSlopeFactor = rd.SlopeScaledDepthBias;
    ra.lineWidth = 1.0f;

    VkPipelineMultisampleStateCreateInfo ms{VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;

    D3D11_DEPTH_STENCIL_DESC dd{};
    dd.DepthEnable = TRUE;
    dd.DepthWriteMask = D3D11_DEPTH_WRITE_MASK_ALL;
    dd.DepthFunc = D3D11_COMPARISON_LESS;
    if (ds) dd = ds->desc;
    VkPipelineDepthStencilStateCreateInfo dsci{VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO};
    dsci.depthTestEnable = dd.DepthEnable ? VK_TRUE : VK_FALSE;
    dsci.depthWriteEnable = dd.DepthEnable && dd.DepthWriteMask == D3D11_DEPTH_WRITE_MASK_ALL ? VK_TRUE : VK_FALSE;
    dsci.depthCompareOp = ToCompare(dd.DepthFunc);
    dsci.maxDepthBounds = 1.0f;

    D3D11_BLEND_DESC bd{};
    bd.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    if (bs) bd = bs->desc;
    std::vector<VkPipelineColorBlendAttachmentState> blends(colorCount);
    for (uint32_t i = 0; i < colorCount; ++i) {
        const D3D11_RENDER_TARGET_BLEND_DESC& rt = bd.RenderTarget[bd.IndependentBlendEnable ? i : 0];
        VkPipelineColorBlendAttachmentState& a = blends[i];
        a.blendEnable = rt.BlendEnable ? VK_TRUE : VK_FALSE;
        a.srcColorBlendFactor = ToBlend(rt.SrcBlend);
        a.dstColorBlendFactor = ToBlend(rt.DestBlend);
        a.colorBlendOp = ToBlendOp(rt.BlendOp);
        a.srcAlphaBlendFactor = ToBlend(rt.SrcBlendAlpha);
        a.dstAlphaBlendFactor = ToBlend(rt.DestBlendAlpha);
        a.alphaBlendOp = ToBlendOp(rt.BlendOpAlpha);
        a.colorWriteMask = rt.RenderTargetWriteMask & 0xF;
    }
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = colorCount;
    cb.pAttachments = blends.data();

    const VkDynamicState dyn[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR, VK_DYNAMIC_STATE_BLEND_CONSTANTS};
    VkPipelineDynamicStateCreateInfo dsi{VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
    dsi.dynamicStateCount = 3;
    dsi.pDynamicStates = dyn;

    VkPipelineShaderStageCreateInfo stages[2] = {};
    uint32_t stageCount = 0;
    stages[stageCount].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
    stages[stageCount].stage = VK_SHADER_STAGE_VERTEX_BIT;
    stages[stageCount].module = vs->module;
    stages[stageCount].pName = vs->refl.entry.c_str();
    ++stageCount;
    if (ps) {
        stages[stageCount].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        stages[stageCount].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
        stages[stageCount].module = ps->module;
        stages[stageCount].pName = ps->refl.entry.c_str();
        ++stageCount;
    }

    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = colorCount;
    ri.pColorAttachmentFormats = colorFormats;
    ri.depthAttachmentFormat = depthFormat;

    VkGraphicsPipelineCreateInfo pi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    pi.pNext = &ri;
    pi.stageCount = stageCount;
    pi.pStages = stages;
    pi.pVertexInputState = &vi;
    pi.pInputAssemblyState = &ia;
    pi.pViewportState = &vp;
    pi.pRasterizationState = &ra;
    pi.pMultisampleState = &ms;
    pi.pDepthStencilState = &dsci;
    pi.pColorBlendState = &cb;
    pi.pDynamicState = &dsi;
    pi.layout = layout.layout;
    VkPipeline p = VK_NULL_HANDLE;
    if (vk.vkCreateGraphicsPipelines(dev.device, dev.pipelineCache, 1, &pi, nullptr, &p) != VK_SUCCESS) {
        Log::Error("Vulkan: pipeline creation failed");
        p = VK_NULL_HANDLE;
    }
    pipelines_->map[k] = p;
    return p;
}

// ------------------------------------------------------------------------------------------------ resource barriers
bool ContextImpl::ImageConflictsWithTargets(const ViewData& v) const {
    if (!v.tex) return false;
    for (UINT i = 0; i < rtvCount_; ++i)
        if (auto* r = static_cast<RtvImpl*>(rtvs_[i].Get()))
            if (Overlaps(v, r->d)) return true;
    if (auto* d = static_cast<DsvImpl*>(dsv_.Get()))
        if (Overlaps(v, d->d)) return true;
    return false;
}

void ContextImpl::TransitionBoundResources(const ShaderCode* stages[3]) {
    Device& dev = Dev();
    for (int s = 0; s < 3; ++s) {
        if (!stages[s]) continue;
        for (const SpvBinding& b : stages[s]->refl.bindings) {
            ViewData* v = nullptr;
            VkImageLayout want = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            if (b.kind == SpvResource::SampledImage && b.cls == SlotClass::ShaderResource && b.reg < 48) {
                if (auto* srv = static_cast<SrvImpl*>(srvs_[s][b.reg].Get())) v = &srv->d;
            } else if (b.kind == SpvResource::StorageImage && b.cls == SlotClass::UnorderedAccess && b.reg < 32) {
                if (auto* uav = static_cast<UavImpl*>(uavs_[b.reg].Get())) v = &uav->d;
                want = VK_IMAGE_LAYOUT_GENERAL;
            }
            if (!v || !v->tex || v->tex->isStaging) continue;
            if (want == VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL && ImageConflictsWithTargets(*v)) continue;   // reads as unbound
            bool need = false;
            for (uint32_t l = v->baseLayer; l < v->baseLayer + v->layerCount && !need; ++l)
                for (uint32_t m = v->baseMip; m < v->baseMip + v->mipCount; ++m)
                    if (v->tex->state.At(m, l) != want) { need = true; break; }
            if (!need) continue;
            EndRendering();   // barriers cannot be recorded inside a rendering instance
            TransitionImage(dev.cmd, v->tex->state, v->baseMip, v->mipCount, v->baseLayer, v->layerCount, want);
        }
    }
}

// ------------------------------------------------------------------------------------------------ descriptors
bool ContextImpl::BindDescriptors(const PipelineLayoutInfo& layout, VkPipelineBindPoint bind, const ShaderCode* stages[3]) {
    Device& dev = Dev();
    std::vector<VkDescriptorBufferInfo> bufs;
    std::vector<VkDescriptorImageInfo> imgs;
    bufs.reserve(layout.entries.size());
    imgs.reserve(layout.entries.size());
    std::vector<VkWriteDescriptorSet> writes;
    writes.reserve(layout.entries.size());
    uint64_t hash = 1469598103934665603ull;
    auto mix = [&](uint64_t v) { hash = (hash ^ v) * 1099511628211ull; };

    for (const auto& e : layout.entries) {
        const SpvBinding& b = *e.info;
        const int s = (int)e.stage;
        VkWriteDescriptorSet w{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        w.dstBinding = e.binding;
        w.descriptorCount = 1;
        w.descriptorType = e.type;
        switch (b.kind) {
            case SpvResource::UniformBuffer: {
                VkDescriptorBufferInfo bi{dev.dummyBuffer, 0, 65536};
                if (b.reg < 16)
                    if (auto* buf = static_cast<BufferImpl*>(cbs_[s][b.reg].Get())) {
                        VkBuffer h;
                        VkDeviceSize off;
                        buf->Backing(h, off);
                        bi = {h, off, std::min<VkDeviceSize>(buf->desc.ByteWidth, dev.props.limits.maxUniformBufferRange)};
                    }
                mix((uint64_t)(uintptr_t)bi.buffer); mix(bi.offset); mix(bi.range);
                bufs.push_back(bi);
                w.pBufferInfo = &bufs.back();
                break;
            }
            case SpvResource::StorageBuffer: {
                VkDescriptorBufferInfo bi{dev.dummyBuffer, 0, 65536};
                BufferImpl* buf = nullptr;
                if (b.cls == SlotClass::UnorderedAccess && b.reg < 32) {
                    if (auto* u = static_cast<UavImpl*>(uavs_[b.reg].Get())) buf = u->d.buf;
                } else if (b.reg < 48) {
                    if (auto* sv = static_cast<SrvImpl*>(srvs_[s][b.reg].Get())) buf = sv->d.buf;
                }
                if (buf && !buf->Dynamic()) bi = {buf->buffer, 0, buf->desc.ByteWidth};
                else if (buf) { VkBuffer h; VkDeviceSize off; buf->Backing(h, off); bi = {h, off, buf->desc.ByteWidth}; }
                mix((uint64_t)(uintptr_t)bi.buffer); mix(bi.offset);
                bufs.push_back(bi);
                w.pBufferInfo = &bufs.back();
                break;
            }
            case SpvResource::SampledImage: {
                VkDescriptorImageInfo ii{VK_NULL_HANDLE, b.arrayed ? dev.dummyImage2DArray : dev.dummyImage2D, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
                if (b.reg < 48)
                    if (auto* sv = static_cast<SrvImpl*>(srvs_[s][b.reg].Get())) {
                        const ViewData& v = sv->d;
                        bool arrayView = v.type == VK_IMAGE_VIEW_TYPE_2D_ARRAY;
                        if (v.view && arrayView == b.arrayed && !ImageConflictsWithTargets(v)) ii.imageView = v.view;
                    }
                mix((uint64_t)(uintptr_t)ii.imageView);
                imgs.push_back(ii);
                w.pImageInfo = &imgs.back();
                break;
            }
            case SpvResource::StorageImage: {
                VkDescriptorImageInfo ii{VK_NULL_HANDLE, dev.dummyStorageImage, VK_IMAGE_LAYOUT_GENERAL};
                if (b.reg < 32)
                    if (auto* u = static_cast<UavImpl*>(uavs_[b.reg].Get()))
                        if (u->d.view) ii.imageView = u->d.view;
                mix((uint64_t)(uintptr_t)ii.imageView);
                imgs.push_back(ii);
                w.pImageInfo = &imgs.back();
                break;
            }
            case SpvResource::Sampler: {
                VkDescriptorImageInfo ii{dev.dummySampler, VK_NULL_HANDLE, VK_IMAGE_LAYOUT_UNDEFINED};
                if (b.reg < 32)
                    if (auto* sm = static_cast<SamplerImpl*>(samplers_[s][b.reg].Get())) ii.sampler = sm->sampler;
                mix((uint64_t)(uintptr_t)ii.sampler);
                imgs.push_back(ii);
                w.pImageInfo = &imgs.back();
                break;
            }
        }
        writes.push_back(w);
    }
    mix((uint64_t)(uintptr_t)layout.setLayout);
    if (descriptorSet_ == VK_NULL_HANDLE || hash != lastPipeline_) {
        VkDescriptorSet set = dev.AllocateDescriptorSet(layout.setLayout);
        if (!set) return false;
        for (auto& w : writes) w.dstSet = set;
        vk.vkUpdateDescriptorSets(dev.device, (uint32_t)writes.size(), writes.data(), 0, nullptr);
        descriptorSet_ = set;
        lastPipeline_ = hash;
    }
    (void)stages;
    vk.vkCmdBindDescriptorSets(dev.cmd, bind, layout.layout, 0, 1, &descriptorSet_, 0, nullptr);
    return true;
}

// ------------------------------------------------------------------------------------------------ draws
bool ContextImpl::PrepareGraphics(bool indexed) {
    Device& dev = Dev();
    const ShaderCode* vs = CodeOf(vs_.Get());
    const ShaderCode* ps = CodeOf(ps_.Get());
    // A vertex shader without inputs (SV_VertexID) draws without an input layout.
    if (!vs || (!layout_ && !vs->refl.inputs.empty())) return false;
    const PipelineLayoutInfo* li = GetLayout(vs, ps, nullptr);
    if (!li) return false;
    const ShaderCode* stages[3] = {vs, ps, nullptr};

    TransitionBoundResources(stages);
    if (!BeginRenderingIfNeeded()) return false;
    VkPipeline p = GetGraphicsPipeline(*li);
    if (!p) return false;
    if (p != boundPipeline_) {
        vk.vkCmdBindPipeline(dev.cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, p);
        boundPipeline_ = p;
    }
    if (!BindDescriptors(*li, VK_PIPELINE_BIND_POINT_GRAPHICS, stages)) return false;

    // Dynamic state: the viewport is flipped to keep D3D's coordinate conventions.
    VkViewport vp{};
    if (haveViewport_) {
        vp = {viewport_.TopLeftX, viewport_.TopLeftY + viewport_.Height, viewport_.Width, -viewport_.Height, viewport_.MinDepth, viewport_.MaxDepth};
    } else {
        vp = {0, (float)area_.height, (float)area_.width, -(float)area_.height, 0, 1};
    }
    vk.vkCmdSetViewport(dev.cmd, 0, 1, &vp);
    VkRect2D sc{{0, 0}, area_};
    auto* rs = static_cast<RasterizerImpl*>(rs_.Get());
    if (rs && rs->desc.ScissorEnable && haveScissor_) {
        int32_t x = std::max(0, (int32_t)scissor_.left), y = std::max(0, (int32_t)scissor_.top);
        int32_t r = std::min((int32_t)area_.width, (int32_t)scissor_.right), b = std::min((int32_t)area_.height, (int32_t)scissor_.bottom);
        sc = {{x, y}, {(uint32_t)std::max(0, r - x), (uint32_t)std::max(0, b - y)}};
    }
    vk.vkCmdSetScissor(dev.cmd, 0, 1, &sc);
    vk.vkCmdSetBlendConstants(dev.cmd, blendFactor_);

    // Vertex and index buffers are resolved every draw: dynamic buffers rename on Map(WRITE_DISCARD).
    VkBuffer vbufs[16];
    VkDeviceSize voffs[16];
    uint32_t maxSlot = 0;
    for (uint32_t i = 0; i < 16; ++i)
        if (vbs_[i].buffer) maxSlot = i + 1;
    for (uint32_t i = 0; i < maxSlot; ++i) {
        vbufs[i] = dev.dummyBuffer;
        voffs[i] = 0;
        if (auto* b = static_cast<BufferImpl*>(vbs_[i].buffer.Get())) {
            VkDeviceSize off;
            b->Backing(vbufs[i], off);
            voffs[i] = off + vbs_[i].offset;
        }
    }
    if (maxSlot) vk.vkCmdBindVertexBuffers(dev.cmd, 0, maxSlot, vbufs, voffs);
    if (indexed) {
        auto* ib = static_cast<BufferImpl*>(ib_.Get());
        if (!ib) return false;
        VkBuffer h;
        VkDeviceSize off;
        ib->Backing(h, off);
        vk.vkCmdBindIndexBuffer(dev.cmd, h, off + ibOffset_, ibFormat_ == DXGI_FORMAT_R16_UINT ? VK_INDEX_TYPE_UINT16 : VK_INDEX_TYPE_UINT32);
    }
    return true;
}

void ContextImpl::Draw(UINT vertexCount, UINT startVertex) {
    if (!PrepareGraphics(false)) return;
    vk.vkCmdDraw(Dev().cmd, vertexCount, 1, startVertex, 0);
}

void ContextImpl::DrawIndexed(UINT indexCount, UINT startIndex, INT baseVertex) {
    if (!PrepareGraphics(true)) return;
    vk.vkCmdDrawIndexed(Dev().cmd, indexCount, 1, startIndex, baseVertex, 0);
}

void ContextImpl::DrawIndexedInstanced(UINT indexCountPerInstance, UINT instanceCount, UINT startIndex, INT baseVertex, UINT startInstance) {
    if (!PrepareGraphics(true)) return;
    vk.vkCmdDrawIndexed(Dev().cmd, indexCountPerInstance, instanceCount, startIndex, baseVertex, startInstance);
}

bool ContextImpl::PrepareCompute() {
    Device& dev = Dev();
    const ShaderCode* cs = CodeOf(cs_.Get());
    if (!cs) return false;
    EndRendering();
    const ShaderCode* stages[3] = {nullptr, nullptr, cs};
    TransitionBoundResources(stages);
    const PipelineLayoutInfo* li = GetLayout(nullptr, nullptr, cs);
    if (!li) return false;
    auto* code = const_cast<ShaderCode*>(cs);
    if (!code->computePipeline) {
        VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        ci.stage.module = code->module;
        ci.stage.pName = code->refl.entry.c_str();
        ci.layout = li->layout;
        if (vk.vkCreateComputePipelines(dev.device, dev.pipelineCache, 1, &ci, nullptr, &code->computePipeline) != VK_SUCCESS) return false;
    }
    vk.vkCmdBindPipeline(dev.cmd, VK_PIPELINE_BIND_POINT_COMPUTE, code->computePipeline);
    boundPipeline_ = VK_NULL_HANDLE;   // the graphics binding is separate, but keep the cache simple
    descriptorSet_ = VK_NULL_HANDLE;
    return BindDescriptors(*li, VK_PIPELINE_BIND_POINT_COMPUTE, stages);
}

void ContextImpl::Dispatch(UINT x, UINT y, UINT z) {
    if (!PrepareCompute()) return;
    GlobalBarrier(Dev().cmd);
    vk.vkCmdDispatch(Dev().cmd, x, y, z);
    GlobalBarrier(Dev().cmd);
    descriptorSet_ = VK_NULL_HANDLE;
}

// ------------------------------------------------------------------------------------------------ data movement
HRESULT ContextImpl::Map(ID3D11Resource* res, UINT sub, D3D11_MAP type, UINT, D3D11_MAPPED_SUBRESOURCE* mapped) {
    if (!res || !mapped) return E_INVALIDARG;
    Device& dev = Dev();
    if (auto* b = As<BufferImpl>(res)) {
        if (b->Dynamic()) {
            if (type == D3D11_MAP_WRITE_DISCARD || !b->hasRing) {
                b->ring = dev.Ring(b->desc.ByteWidth);
                if (!b->ring.ptr) return E_OUTOFMEMORY;
                if (!b->hasRing) { b->hasRing = true; dev.RegisterRingBuffer(b); }
            }
            mapped->pData = b->ring.ptr;
            mapped->RowPitch = mapped->DepthPitch = b->desc.ByteWidth;
            return S_OK;
        }
        if (b->staging) {
            if (type == D3D11_MAP_READ || type == D3D11_MAP_READ_WRITE) dev.WaitIdle();   // the copy into it must have run
            mapped->pData = b->mem.mapped;
            mapped->RowPitch = mapped->DepthPitch = b->desc.ByteWidth;
            return S_OK;
        }
        return E_FAIL;   // DEFAULT / IMMUTABLE buffers cannot be mapped
    }
    if (auto* t = As<TextureImpl>(res)) {
        if (!t->isStaging || sub >= t->stagingOffsets.size()) return E_FAIL;
        if (type == D3D11_MAP_READ || type == D3D11_MAP_READ_WRITE) dev.WaitIdle();
        mapped->pData = t->mem.mapped + t->stagingOffsets[sub];
        mapped->RowPitch = t->stagingPitch[sub];
        mapped->DepthPitch = 0;
        return S_OK;
    }
    return E_INVALIDARG;
}

void ContextImpl::Unmap(ID3D11Resource*, UINT) {}

void ContextImpl::UpdateSubresource(ID3D11Resource* dst, UINT sub, const D3D11_BOX* box, const void* data, UINT rowPitch, UINT) {
    Device& dev = Dev();
    if (!dst || !data) return;
    if (auto* b = As<BufferImpl>(dst)) {
        uint32_t offset = box ? box->left : 0, size = box ? box->right - box->left : b->desc.ByteWidth;
        if (b->Dynamic()) {
            VkBuffer h;
            VkDeviceSize off;
            b->Backing(h, off);
            std::memcpy(b->ring.ptr + offset, data, size);
            return;
        }
        if (!b->buffer) return;
        EndRendering();
        RingAlloc stage = dev.Ring(size, 16);
        std::memcpy(stage.ptr, data, size);
        GlobalBarrier(dev.cmd);
        VkBufferCopy copy{stage.offset, offset, size};
        vk.vkCmdCopyBuffer(dev.cmd, stage.buffer, b->buffer, 1, &copy);
        GlobalBarrier(dev.cmd);
        return;
    }
    auto* t = As<TextureImpl>(dst);
    if (!t || t->isStaging) return;
    const uint32_t mips = t->state.mips;
    const uint32_t mip = sub % mips, layer = sub / mips;
    if (layer >= t->state.layers) return;
    uint32_t w = std::max(1u, t->state.width >> mip), h = std::max(1u, t->state.height >> mip);
    uint32_t x = 0, y = 0;
    if (box) { x = box->left; y = box->top; w = box->right - box->left; h = box->bottom - box->top; }
    uint32_t bw, bh;
    FormatBlockDim(t->state.format, bw, bh);
    uint32_t rowBytes = RowBytes(t->state.format, w), rows = (h + bh - 1) / bh;
    EndRendering();
    RingAlloc stage = dev.Ring((VkDeviceSize)rowBytes * rows, 16);
    for (uint32_t r = 0; r < rows; ++r) std::memcpy(stage.ptr + (size_t)r * rowBytes, (const uint8_t*)data + (size_t)r * rowPitch, rowBytes);
    TransitionImage(dev.cmd, t->state, mip, 1, layer, 1, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    VkBufferImageCopy region{};
    region.bufferOffset = stage.offset;
    region.imageSubresource = {t->state.aspect, mip, layer, 1};
    region.imageOffset = {(int32_t)x, (int32_t)y, 0};
    region.imageExtent = {w, h, 1};
    vk.vkCmdCopyBufferToImage(dev.cmd, stage.buffer, t->state.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);
}

void ContextImpl::CopyResource(ID3D11Resource* dst, ID3D11Resource* src) {
    Device& dev = Dev();
    if (!dst || !src) return;
    EndRendering();
    if (auto* sb = As<BufferImpl>(src)) {
        auto* db = As<BufferImpl>(dst);
        if (!db || !db->buffer) return;
        VkBuffer h;
        VkDeviceSize off;
        sb->Backing(h, off);
        GlobalBarrier(dev.cmd);
        VkBufferCopy copy{off, 0, std::min(sb->desc.ByteWidth, db->desc.ByteWidth)};
        vk.vkCmdCopyBuffer(dev.cmd, h, db->buffer, 1, &copy);
        GlobalBarrier(dev.cmd);
        return;
    }
    auto* st = As<TextureImpl>(src);
    auto* dt = As<TextureImpl>(dst);
    if (!st || !dt || st->isStaging) return;
    const uint32_t mips = std::min(st->state.mips, dt->state.mips), layers = std::min(st->state.layers, dt->state.layers);
    TransitionImage(dev.cmd, st->state, 0, st->state.mips, 0, st->state.layers, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    if (dt->isStaging) {
        std::vector<VkBufferImageCopy> regions;
        for (uint32_t l = 0; l < layers; ++l)
            for (uint32_t m = 0; m < mips; ++m) {
                VkBufferImageCopy r{};
                r.bufferOffset = dt->stagingOffsets[l * dt->state.mips + m];
                r.imageSubresource = {st->state.aspect, m, l, 1};
                r.imageExtent = {std::max(1u, st->state.width >> m), std::max(1u, st->state.height >> m), 1};
                regions.push_back(r);
            }
        vk.vkCmdCopyImageToBuffer(dev.cmd, st->state.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dt->stagingBuffer, (uint32_t)regions.size(), regions.data());
        GlobalBarrier(dev.cmd);
        return;
    }
    TransitionImage(dev.cmd, dt->state, 0, dt->state.mips, 0, dt->state.layers, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    std::vector<VkImageCopy> regions;
    for (uint32_t m = 0; m < mips; ++m) {
        VkImageCopy r{};
        r.srcSubresource = {st->state.aspect, m, 0, layers};
        r.dstSubresource = {dt->state.aspect, m, 0, layers};
        r.extent = {std::max(1u, st->state.width >> m), std::max(1u, st->state.height >> m), 1};
        regions.push_back(r);
    }
    vk.vkCmdCopyImage(dev.cmd, st->state.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dt->state.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                      (uint32_t)regions.size(), regions.data());
}

void ContextImpl::GenerateMips(ID3D11ShaderResourceView* srv) {
    Device& dev = Dev();
    auto* v = static_cast<SrvImpl*>(srv);
    if (!v || !v->d.tex || v->d.tex->isStaging) return;
    TextureImpl* t = v->d.tex;
    EndRendering();
    for (uint32_t layer = 0; layer < t->state.layers; ++layer) {
        for (uint32_t m = 1; m < t->state.mips; ++m) {
            TransitionImage(dev.cmd, t->state, m - 1, 1, layer, 1, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
            TransitionImage(dev.cmd, t->state, m, 1, layer, 1, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
            VkImageBlit blit{};
            blit.srcSubresource = {t->state.aspect, m - 1, layer, 1};
            blit.srcOffsets[1] = {(int32_t)std::max(1u, t->state.width >> (m - 1)), (int32_t)std::max(1u, t->state.height >> (m - 1)), 1};
            blit.dstSubresource = {t->state.aspect, m, layer, 1};
            blit.dstOffsets[1] = {(int32_t)std::max(1u, t->state.width >> m), (int32_t)std::max(1u, t->state.height >> m), 1};
            vk.vkCmdBlitImage(dev.cmd, t->state.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, t->state.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1,
                              &blit, VK_FILTER_LINEAR);
        }
    }
}

// ------------------------------------------------------------------------------------------------ queries, state
void ContextImpl::End(ID3D11Asynchronous* async) {
    auto* q = static_cast<QueryImpl*>(static_cast<ID3D11Query*>(async));
    if (!q) return;
    Device& dev = Dev();
    q->serial = dev.recordSerial;
    q->ended = true;
    if (q->type == D3D11_QUERY_TIMESTAMP) {
        q->slot = dev.nextQuery++ % kMaxQuerySlots;
        if (vk.vkResetQueryPool) vk.vkResetQueryPool(dev.device, dev.queryPool, q->slot, 1);
        vk.vkCmdWriteTimestamp(dev.cmd, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, dev.queryPool, q->slot);
    }
}

HRESULT ContextImpl::GetData(ID3D11Asynchronous* async, void* data, UINT size, UINT) {
    auto* q = static_cast<QueryImpl*>(static_cast<ID3D11Query*>(async));
    if (!q || !data) return E_INVALIDARG;
    Device& dev = Dev();
    switch (q->type) {
        case D3D11_QUERY_TIMESTAMP_DISJOINT: {
            if (size < sizeof(D3D11_QUERY_DATA_TIMESTAMP_DISJOINT)) return E_INVALIDARG;
            auto* d = static_cast<D3D11_QUERY_DATA_TIMESTAMP_DISJOINT*>(data);
            d->Frequency = 1000000000ull;   // timestamps are returned in nanoseconds
            d->Disjoint = FALSE;
            return S_OK;
        }
        case D3D11_QUERY_TIMESTAMP: {
            if (!q->ended) return S_FALSE;
            dev.PollCompleted();
            if (q->serial > dev.completedSerial) return S_FALSE;
            uint64_t ticks = 0;
            if (vk.vkGetQueryPoolResults(dev.device, dev.queryPool, q->slot, 1, sizeof(ticks), &ticks, sizeof(ticks), VK_QUERY_RESULT_64_BIT) != VK_SUCCESS)
                return S_FALSE;
            if (size >= sizeof(UINT64)) *static_cast<UINT64*>(data) = (UINT64)((double)ticks * dev.timestampPeriodNs);
            return S_OK;
        }
        case D3D11_QUERY_EVENT:
        default: {
            if (!q->ended) return S_FALSE;
            dev.PollCompleted();
            bool done = q->serial <= dev.completedSerial;
            if (size >= sizeof(BOOL)) *static_cast<BOOL*>(data) = done ? TRUE : FALSE;
            return done ? S_OK : S_FALSE;
        }
    }
}

void ContextImpl::ClearState() {
    EndRendering();
    vs_ = nullptr; ps_ = nullptr; cs_ = nullptr; layout_ = nullptr;
    for (auto& v : vbs_) v = {};
    ib_ = nullptr;
    for (auto& st : cbs_) for (auto& c : st) c = nullptr;
    for (auto& st : srvs_) for (auto& c : st) c = nullptr;
    for (auto& st : samplers_) for (auto& c : st) c = nullptr;
    for (auto& u : uavs_) u = nullptr;
    for (auto& r : rtvs_) r = nullptr;
    rtvCount_ = 0;
    dsv_ = nullptr; rs_ = nullptr; dss_ = nullptr; bs_ = nullptr;
    clears_ = PendingClear{};
}

void ContextImpl::Flush() { Dev().Submit(); }

}  // namespace prism::gpu
