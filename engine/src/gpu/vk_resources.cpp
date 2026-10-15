// ID3D11Device on Vulkan: resource, view, state and shader creation.
#include <algorithm>
#include <cstring>

#include "vk_context.h"

namespace prism::gpu {

namespace {
ID3D11Device* g_d3dDevice = nullptr;

template <class T>
T* As(ID3D11Resource* r) { return dynamic_cast<T*>(r); }

uint32_t MipCount(uint32_t w, uint32_t h) {
    uint32_t n = 1;
    while (w > 1 || h > 1) { w = std::max(1u, w >> 1); h = std::max(1u, h >> 1); ++n; }
    return n;
}
}  // namespace

ID3D11Device* GlobalD3DDevice() { return g_d3dDevice; }

// ------------------------------------------------------------------------------------------------ destructors
BufferImpl::~BufferImpl() {
    Device& d = Dev();
    if (hasRing) d.UnregisterRingBuffer(this);
    if (buffer) {
        VkBuffer b = buffer;
        MemBlock m = mem;
        d.Defer([b, m]() mutable {
            Device& dev = Dev();
            vk.vkDestroyBuffer(dev.device, b, nullptr);
            dev.FreeMemory(m);
        });
    }
}

void BufferImpl::Backing(VkBuffer& b, VkDeviceSize& offset) {
    if (buffer) { b = buffer; offset = 0; return; }
    if (!hasRing) {
        // Never written: zeroed storage, like a freshly created D3D11 buffer.
        ring = Dev().Ring(desc.ByteWidth);
        std::memset(ring.ptr, 0, desc.ByteWidth);
        hasRing = true;
        Dev().RegisterRingBuffer(this);
    }
    b = ring.buffer;
    offset = ring.offset;
}

uint8_t* BufferImpl::HostPtr() { return mem.mapped; }

TextureImpl::~TextureImpl() {
    VkImage img = state.image;
    VkBuffer sb = stagingBuffer;
    MemBlock m = mem;
    if (!img && !sb) return;
    Dev().Defer([img, sb, m]() mutable {
        Device& dev = Dev();
        if (img) vk.vkDestroyImage(dev.device, img, nullptr);
        if (sb) vk.vkDestroyBuffer(dev.device, sb, nullptr);
        dev.FreeMemory(m);
    });
}

uint8_t* TextureImpl::HostPtr() { return mem.mapped; }

ShaderCode::~ShaderCode() {
    VkShaderModule m = module;
    VkPipeline p = computePipeline;
    if (!m && !p) return;
    Dev().Defer([m, p]() {
        Device& dev = Dev();
        if (p) vk.vkDestroyPipeline(dev.device, p, nullptr);
        if (m) vk.vkDestroyShaderModule(dev.device, m, nullptr);
    });
}

template <class I>
ViewObj<I>::~ViewObj() {
    VkImageView v = d.view;
    if (!v) return;
    Dev().Defer([v]() { vk.vkDestroyImageView(Dev().device, v, nullptr); });
}
template class ViewObj<ID3D11ShaderResourceView>;
template class ViewObj<ID3D11RenderTargetView>;
template class ViewObj<ID3D11DepthStencilView>;
template class ViewObj<ID3D11UnorderedAccessView>;

// ------------------------------------------------------------------------------------------------ device object
DeviceImpl::DeviceImpl() { g_d3dDevice = this; }
DeviceImpl::~DeviceImpl() {
    if (g_d3dDevice == this) g_d3dDevice = nullptr;
}

ULONG DeviceImpl::Release() {
    ULONG r = (ULONG)--refs_;
    if (r == 0) delete this;
    return r;
}

HRESULT DeviceImpl::QueryInterface(REFIID iid, void** out) {
    *out = nullptr;
    if (iid == __uuidof(ID3D11Device) || iid == __uuidof(IUnknown)) *out = static_cast<ID3D11Device*>(this);
    else if (iid == __uuidof(IDXGIDevice)) *out = static_cast<IDXGIDevice*>(this);
    else return E_NOINTERFACE;
    AddRef();
    return S_OK;
}

HRESULT DeviceImpl::GetParent(REFIID, void** parent) {
    *parent = nullptr;
    return E_NOINTERFACE;
}

// ------------------------------------------------------------------------------------------------ buffers
HRESULT DeviceImpl::CreateBuffer(const D3D11_BUFFER_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Buffer** out) {
    if (!desc || !out || desc->ByteWidth == 0) return E_INVALIDARG;
    Device& dev = Dev();
    auto* b = new BufferImpl();
    b->desc = *desc;
    VkBufferUsageFlags usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    if (desc->BindFlags & D3D11_BIND_VERTEX_BUFFER) usage |= VK_BUFFER_USAGE_VERTEX_BUFFER_BIT;
    if (desc->BindFlags & D3D11_BIND_INDEX_BUFFER) usage |= VK_BUFFER_USAGE_INDEX_BUFFER_BIT;
    if (desc->BindFlags & D3D11_BIND_CONSTANT_BUFFER) usage |= VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT;
    if (desc->BindFlags & (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_UNORDERED_ACCESS)) usage |= VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;

    if (desc->Usage == D3D11_USAGE_STAGING) {
        b->staging = true;
        if (!dev.CreateBuffer(desc->ByteWidth, VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT, MemUse::HostReadback, b->buffer, b->mem)) {
            b->Release();
            return E_OUTOFMEMORY;
        }
        if (init && init->pSysMem) std::memcpy(b->mem.mapped, init->pSysMem, desc->ByteWidth);
    } else if (desc->Usage == D3D11_USAGE_DYNAMIC) {
        // Lives in the upload ring from the first Map (or the first use).
        if (init && init->pSysMem) {
            b->ring = dev.Ring(desc->ByteWidth);
            std::memcpy(b->ring.ptr, init->pSysMem, desc->ByteWidth);
            b->hasRing = true;
            dev.RegisterRingBuffer(b);
        }
    } else {
        if (!dev.CreateBuffer(desc->ByteWidth, usage, MemUse::DeviceLocal, b->buffer, b->mem)) {
            b->Release();
            return E_OUTOFMEMORY;
        }
        if (init && init->pSysMem) {
            RingAlloc stage = dev.Ring(desc->ByteWidth, 16);
            std::memcpy(stage.ptr, init->pSysMem, desc->ByteWidth);
            VkBufferCopy copy{stage.offset, 0, desc->ByteWidth};
            vk.vkCmdCopyBuffer(dev.uploadCmd, stage.buffer, b->buffer, 1, &copy);
            GlobalBarrier(dev.uploadCmd);
        }
    }
    *out = b;
    return S_OK;
}

// ------------------------------------------------------------------------------------------------ textures
HRESULT DeviceImpl::CreateTexture2D(const D3D11_TEXTURE2D_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Texture2D** out) {
    if (!desc || !out || desc->Width == 0 || desc->Height == 0) return E_INVALIDARG;
    Device& dev = Dev();
    const bool depthBind = (desc->BindFlags & D3D11_BIND_DEPTH_STENCIL) != 0;
    VkFormat format = ToVkFormat(desc->Format, depthBind);
    if (format == VK_FORMAT_UNDEFINED) return E_INVALIDARG;

    auto* t = new TextureImpl();
    t->desc = *desc;
    t->desc.MipLevels = desc->MipLevels ? desc->MipLevels : MipCount(desc->Width, desc->Height);
    t->desc.ArraySize = std::max(desc->ArraySize, 1u);
    t->baseFormat = format;
    t->depthFormat = IsDepthFormat(format);
    const uint32_t mips = t->desc.MipLevels, layers = t->desc.ArraySize;

    if (desc->Usage == D3D11_USAGE_STAGING) {
        // A tightly packed host copy of every subresource.
        t->isStaging = true;
        uint32_t total = 0;
        for (uint32_t l = 0; l < layers; ++l)
            for (uint32_t m = 0; m < mips; ++m) {
                uint32_t w = std::max(1u, desc->Width >> m), h = std::max(1u, desc->Height >> m);
                uint32_t bw, bh;
                FormatBlockDim(format, bw, bh);
                uint32_t pitch = RowBytes(format, w), rows = (h + bh - 1) / bh;
                t->stagingOffsets.push_back(total);
                t->stagingPitch.push_back(pitch);
                total += pitch * rows;
            }
        MemUse use = MemUse::HostReadback;
        if (!dev.CreateBuffer(total, VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT, use, t->stagingBuffer, t->mem)) {
            t->Release();
            return E_OUTOFMEMORY;
        }
        t->state.width = desc->Width;
        t->state.height = desc->Height;
        t->state.mips = mips;
        t->state.layers = layers;
        t->state.format = format;
        *out = t;
        return S_OK;
    }

    VkImageUsageFlags usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    if (desc->BindFlags & D3D11_BIND_SHADER_RESOURCE) usage |= VK_IMAGE_USAGE_SAMPLED_BIT;
    if (desc->BindFlags & D3D11_BIND_RENDER_TARGET) usage |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    if (depthBind) usage |= VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
    if (desc->BindFlags & D3D11_BIND_UNORDERED_ACCESS) usage |= VK_IMAGE_USAGE_STORAGE_BIT;
    // Mip generation blits between levels of the same image.
    VkImageCreateInfo ii{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ii.flags = (format == VK_FORMAT_R8G8B8A8_UNORM || IsBlockFormat(format) || format == VK_FORMAT_B8G8R8A8_UNORM) ? VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT : 0;
    ii.imageType = VK_IMAGE_TYPE_2D;
    ii.format = format;
    ii.extent = {desc->Width, desc->Height, 1};
    ii.mipLevels = mips;
    ii.arrayLayers = layers;
    ii.samples = VK_SAMPLE_COUNT_1_BIT;
    ii.tiling = VK_IMAGE_TILING_OPTIMAL;
    ii.usage = usage;
    ii.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    ii.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    if (vk.vkCreateImage(dev.device, &ii, nullptr, &t->state.image) != VK_SUCCESS) { t->Release(); return E_FAIL; }
    VkMemoryRequirements req{};
    vk.vkGetImageMemoryRequirements(dev.device, t->state.image, &req);
    t->mem = dev.AllocMemory(req, MemUse::DeviceLocal, true);
    if (!t->mem) { t->Release(); return E_OUTOFMEMORY; }
    vk.vkBindImageMemory(dev.device, t->state.image, t->mem.memory, t->mem.offset);
    t->state.format = format;
    t->state.aspect = t->depthFormat ? VK_IMAGE_ASPECT_DEPTH_BIT : VK_IMAGE_ASPECT_COLOR_BIT;
    t->state.width = desc->Width;
    t->state.height = desc->Height;
    t->state.mips = mips;
    t->state.layers = layers;
    t->state.layouts.assign((size_t)mips * layers, VK_IMAGE_LAYOUT_UNDEFINED);

    if (init) {
        // Creation-time data goes through the upload command buffer, which runs before the frame's commands.
        TransitionImage(dev.uploadCmd, t->state, 0, mips, 0, layers, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
        for (uint32_t l = 0; l < layers; ++l)
            for (uint32_t m = 0; m < mips; ++m) {
                const D3D11_SUBRESOURCE_DATA& sd = init[l * mips + m];
                if (!sd.pSysMem) continue;
                uint32_t w = std::max(1u, desc->Width >> m), h = std::max(1u, desc->Height >> m);
                uint32_t bw, bh;
                FormatBlockDim(format, bw, bh);
                uint32_t rowBytes = RowBytes(format, w), rows = (h + bh - 1) / bh;
                RingAlloc stage = dev.Ring((VkDeviceSize)rowBytes * rows, 16);
                for (uint32_t r = 0; r < rows; ++r)
                    std::memcpy(stage.ptr + (size_t)r * rowBytes, (const uint8_t*)sd.pSysMem + (size_t)r * sd.SysMemPitch, rowBytes);
                VkBufferImageCopy region{};
                region.bufferOffset = stage.offset;
                region.imageSubresource = {t->state.aspect, m, l, 1};
                region.imageExtent = {w, h, 1};
                vk.vkCmdCopyBufferToImage(dev.uploadCmd, stage.buffer, t->state.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);
            }
        if (desc->BindFlags & D3D11_BIND_SHADER_RESOURCE)
            TransitionImage(dev.uploadCmd, t->state, 0, mips, 0, layers, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    }
    *out = t;
    return S_OK;
}

// ------------------------------------------------------------------------------------------------ views
namespace {

// Fills the parts of a view that every kind needs from its texture.
VkFormat ViewFormat(const TextureImpl& tex, DXGI_FORMAT requested) {
    if (tex.depthFormat) return tex.baseFormat;   // R32_FLOAT / D32_FLOAT views of the depth image
    if (requested == DXGI_FORMAT_UNKNOWN) return tex.baseFormat;
    VkFormat f = ToVkFormat(requested, false);
    return f == VK_FORMAT_UNDEFINED ? tex.baseFormat : f;
}

HRESULT MakeImageView(ViewData& v, TextureImpl& tex, VkFormat format, VkImageViewType type, uint32_t baseMip, uint32_t mipCount,
                      uint32_t baseLayer, uint32_t layerCount, VkImageAspectFlags aspect) {
    Device& dev = Dev();
    VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vi.image = tex.state.image;
    vi.viewType = type;
    vi.format = format;
    vi.subresourceRange = {aspect, baseMip, mipCount, baseLayer, layerCount};
    if (vk.vkCreateImageView(dev.device, &vi, nullptr, &v.view) != VK_SUCCESS) return E_FAIL;
    v.tex = &tex;
    v.format = format;
    v.type = type;
    v.aspect = aspect;
    v.baseMip = baseMip;
    v.mipCount = mipCount;
    v.baseLayer = baseLayer;
    v.layerCount = layerCount;
    v.width = std::max(1u, tex.state.width >> baseMip);
    v.height = std::max(1u, tex.state.height >> baseMip);
    return S_OK;
}

}  // namespace

HRESULT DeviceImpl::CreateShaderResourceView(ID3D11Resource* res, const D3D11_SHADER_RESOURCE_VIEW_DESC* desc, ID3D11ShaderResourceView** out) {
    if (!res || !out) return E_INVALIDARG;
    auto* v = new SrvImpl();
    v->d.resource = res;
    if (auto* tex = As<TextureImpl>(res)) {
        if (tex->isStaging) { v->Release(); return E_INVALIDARG; }
        const uint32_t mips = tex->state.mips, layers = tex->state.layers;
        bool array = layers > 1;
        uint32_t baseMip = 0, mipCount = mips, baseLayer = 0, layerCount = layers;
        DXGI_FORMAT fmt = DXGI_FORMAT_UNKNOWN;
        if (desc) {
            fmt = desc->Format;
            if (desc->ViewDimension == D3D11_SRV_DIMENSION_TEXTURE2D) {
                array = false;
                baseMip = desc->Texture2D.MostDetailedMip;
                mipCount = desc->Texture2D.MipLevels == (UINT)-1 ? mips - baseMip : desc->Texture2D.MipLevels;
                baseLayer = 0;
                layerCount = 1;
            } else if (desc->ViewDimension == D3D11_SRV_DIMENSION_TEXTURE2DARRAY) {
                array = true;
                baseMip = desc->Texture2DArray.MostDetailedMip;
                mipCount = desc->Texture2DArray.MipLevels == (UINT)-1 ? mips - baseMip : desc->Texture2DArray.MipLevels;
                baseLayer = desc->Texture2DArray.FirstArraySlice;
                layerCount = desc->Texture2DArray.ArraySize;
            }
        }
        VkImageAspectFlags aspect = tex->depthFormat ? VK_IMAGE_ASPECT_DEPTH_BIT : VK_IMAGE_ASPECT_COLOR_BIT;
        if (FAILED(MakeImageView(v->d, *tex, ViewFormat(*tex, fmt), array ? VK_IMAGE_VIEW_TYPE_2D_ARRAY : VK_IMAGE_VIEW_TYPE_2D, baseMip,
                                 std::min(mipCount, mips - baseMip), baseLayer, layerCount, aspect))) {
            v->Release();
            return E_FAIL;
        }
    } else if (auto* buf = As<BufferImpl>(res)) {
        v->d.buf = buf;
        v->d.structured = (buf->desc.MiscFlags & D3D11_RESOURCE_MISC_BUFFER_STRUCTURED) != 0;
        v->d.stride = buf->desc.StructureByteStride;
    } else {
        v->Release();
        return E_INVALIDARG;
    }
    *out = v;
    return S_OK;
}

HRESULT DeviceImpl::CreateUnorderedAccessView(ID3D11Resource* res, const D3D11_UNORDERED_ACCESS_VIEW_DESC* desc, ID3D11UnorderedAccessView** out) {
    if (!res || !out) return E_INVALIDARG;
    auto* v = new UavImpl();
    v->d.resource = res;
    if (auto* buf = As<BufferImpl>(res)) {
        v->d.buf = buf;
        v->d.structured = (buf->desc.MiscFlags & D3D11_RESOURCE_MISC_BUFFER_STRUCTURED) != 0;
        v->d.stride = buf->desc.StructureByteStride;
    } else if (auto* tex = As<TextureImpl>(res)) {
        uint32_t mip = desc && desc->ViewDimension == D3D11_UAV_DIMENSION_TEXTURE2D ? desc->Texture2D.MipSlice : 0;
        if (FAILED(MakeImageView(v->d, *tex, ViewFormat(*tex, desc ? desc->Format : DXGI_FORMAT_UNKNOWN), VK_IMAGE_VIEW_TYPE_2D, mip, 1, 0, 1,
                                 VK_IMAGE_ASPECT_COLOR_BIT))) {
            v->Release();
            return E_FAIL;
        }
    } else {
        v->Release();
        return E_INVALIDARG;
    }
    *out = v;
    return S_OK;
}

HRESULT DeviceImpl::CreateRenderTargetView(ID3D11Resource* res, const D3D11_RENDER_TARGET_VIEW_DESC* desc, ID3D11RenderTargetView** out) {
    auto* tex = res ? As<TextureImpl>(res) : nullptr;
    if (!tex || !out || tex->isStaging) return E_INVALIDARG;
    auto* v = new RtvImpl();
    v->d.resource = res;
    uint32_t mip = 0, layer = 0;
    DXGI_FORMAT fmt = DXGI_FORMAT_UNKNOWN;
    if (desc) {
        fmt = desc->Format;
        if (desc->ViewDimension == D3D11_RTV_DIMENSION_TEXTURE2D) mip = desc->Texture2D.MipSlice;
        else if (desc->ViewDimension == D3D11_RTV_DIMENSION_TEXTURE2DARRAY) { mip = desc->Texture2DArray.MipSlice; layer = desc->Texture2DArray.FirstArraySlice; }
    }
    if (FAILED(MakeImageView(v->d, *tex, ViewFormat(*tex, fmt), VK_IMAGE_VIEW_TYPE_2D, mip, 1, layer, 1, VK_IMAGE_ASPECT_COLOR_BIT))) {
        v->Release();
        return E_FAIL;
    }
    *out = v;
    return S_OK;
}

HRESULT DeviceImpl::CreateDepthStencilView(ID3D11Resource* res, const D3D11_DEPTH_STENCIL_VIEW_DESC* desc, ID3D11DepthStencilView** out) {
    auto* tex = res ? As<TextureImpl>(res) : nullptr;
    if (!tex || !out || !tex->depthFormat) return E_INVALIDARG;
    auto* v = new DsvImpl();
    v->d.resource = res;
    uint32_t mip = 0, layer = 0;
    if (desc) {
        if (desc->ViewDimension == D3D11_DSV_DIMENSION_TEXTURE2D) mip = desc->Texture2D.MipSlice;
        else if (desc->ViewDimension == D3D11_DSV_DIMENSION_TEXTURE2DARRAY) { mip = desc->Texture2DArray.MipSlice; layer = desc->Texture2DArray.FirstArraySlice; }
    }
    if (FAILED(MakeImageView(v->d, *tex, tex->baseFormat, VK_IMAGE_VIEW_TYPE_2D, mip, 1, layer, 1, VK_IMAGE_ASPECT_DEPTH_BIT))) {
        v->Release();
        return E_FAIL;
    }
    *out = v;
    return S_OK;
}

// ------------------------------------------------------------------------------------------------ shaders, layouts
HRESULT DeviceImpl::CreateShader(const void* bytecode, SIZE_T size, Stage expected, std::shared_ptr<ShaderCode>& out) {
    if (!bytecode || size < 20 || size % 4) return E_INVALIDARG;
    auto code = std::make_shared<ShaderCode>();
    code->words.assign((const uint32_t*)bytecode, (const uint32_t*)bytecode + size / 4);
    std::string err;
    if (!ParseSpirv(code->words.data(), code->words.size(), code->refl, err)) { Log::Error("Shader: {}", err); return E_FAIL; }
    if (code->refl.stage != expected) return E_INVALIDARG;
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = size;
    mi.pCode = code->words.data();
    if (vk.vkCreateShaderModule(Dev().device, &mi, nullptr, &code->module) != VK_SUCCESS) return E_FAIL;
    code->id = Dev().nextObjectId++;
    out = std::move(code);
    return S_OK;
}

HRESULT DeviceImpl::CreateVertexShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11VertexShader** out) {
    std::shared_ptr<ShaderCode> code;
    HRESULT hr = CreateShader(bytecode, size, Stage::Vertex, code);
    if (FAILED(hr) || !out) return hr;
    auto* s = new VertexShaderImpl();
    s->code = std::move(code);
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreatePixelShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11PixelShader** out) {
    std::shared_ptr<ShaderCode> code;
    HRESULT hr = CreateShader(bytecode, size, Stage::Pixel, code);
    if (FAILED(hr) || !out) return hr;
    auto* s = new PixelShaderImpl();
    s->code = std::move(code);
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateComputeShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage*, ID3D11ComputeShader** out) {
    std::shared_ptr<ShaderCode> code;
    HRESULT hr = CreateShader(bytecode, size, Stage::Compute, code);
    if (FAILED(hr) || !out) return hr;
    auto* s = new ComputeShaderImpl();
    s->code = std::move(code);
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateInputLayout(const D3D11_INPUT_ELEMENT_DESC* elements, UINT count, const void* bytecode, SIZE_T size, ID3D11InputLayout** out) {
    if (!elements || !out) return E_INVALIDARG;
    SpvModule mod;
    std::string err;
    if (!bytecode || size < 20 || !ParseSpirv((const uint32_t*)bytecode, size / 4, mod, err) || mod.stage != Stage::Vertex) return E_INVALIDARG;
    auto lower = [](std::string s) {
        for (char& c : s) c = (char)std::tolower((unsigned char)c);
        return s;
    };
    // Every input the vertex shader declares must be fed by the layout (extra elements are fine, as in D3D11).
    for (const SpvInput& in : mod.inputs) {
        bool found = false;
        for (UINT i = 0; i < count; ++i)
            if (elements[i].SemanticIndex == in.index && lower(elements[i].SemanticName) == lower(in.semantic)) { found = true; break; }
        if (!found) return E_FAIL;
    }
    auto* l = new InputLayoutImpl();
    for (UINT i = 0; i < count; ++i) {
        InputLayoutImpl::Element e;
        e.semantic = lower(elements[i].SemanticName);
        e.index = elements[i].SemanticIndex;
        e.format = elements[i].Format;
        e.slot = elements[i].InputSlot;
        e.offset = elements[i].AlignedByteOffset;
        e.perInstance = elements[i].InputSlotClass == D3D11_INPUT_PER_INSTANCE_DATA;
        l->elements.push_back(std::move(e));
    }
    l->id = Dev().nextObjectId++;
    *out = l;
    return S_OK;
}

// ------------------------------------------------------------------------------------------------ states
HRESULT DeviceImpl::CreateRasterizerState(const D3D11_RASTERIZER_DESC* desc, ID3D11RasterizerState** out) {
    if (!desc || !out) return E_INVALIDARG;
    auto* s = new RasterizerImpl();
    s->desc = *desc;
    s->id = Dev().nextObjectId++;
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateDepthStencilState(const D3D11_DEPTH_STENCIL_DESC* desc, ID3D11DepthStencilState** out) {
    if (!desc || !out) return E_INVALIDARG;
    auto* s = new DepthStencilImpl();
    s->desc = *desc;
    s->id = Dev().nextObjectId++;
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateBlendState(const D3D11_BLEND_DESC* desc, ID3D11BlendState** out) {
    if (!desc || !out) return E_INVALIDARG;
    auto* s = new BlendImpl();
    s->desc = *desc;
    s->id = Dev().nextObjectId++;
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateSamplerState(const D3D11_SAMPLER_DESC* desc, ID3D11SamplerState** out) {
    if (!desc || !out) return E_INVALIDARG;
    auto* s = new SamplerImpl();
    s->desc = *desc;
    s->sampler = Dev().Sampler(*desc);
    *out = s;
    return S_OK;
}

HRESULT DeviceImpl::CreateQuery(const D3D11_QUERY_DESC* desc, ID3D11Query** out) {
    if (!desc || !out) return E_INVALIDARG;
    auto* q = new QueryImpl();
    q->type = desc->Query;
    *out = q;
    return S_OK;
}

}  // namespace prism::gpu
