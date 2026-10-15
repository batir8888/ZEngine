// DXGI on Vulkan: factory, adapter, swap chain, and the D3D11CreateDevice entry point.
#include "vk_context.h"

#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>

#include <algorithm>
#include <cstring>
#include <cwchar>

namespace prism::gpu {

namespace {
bool Is(REFIID a, const GUID& b) { return a == b; }
}  // namespace

// ------------------------------------------------------------------------------------------------ adapter
class AdapterImpl final : public IDXGIAdapter3 {
public:
    HRESULT QueryInterface(REFIID iid, void** out) override {
        *out = nullptr;
        if (Is(iid, __uuidof(IUnknown)) || Is(iid, __uuidof(IDXGIAdapter)) || Is(iid, __uuidof(IDXGIAdapter1)) || Is(iid, __uuidof(IDXGIAdapter3)))
            *out = static_cast<IDXGIAdapter3*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    HRESULT GetParent(REFIID iid, void** parent) override;
    HRESULT GetDesc(DXGI_ADAPTER_DESC* desc) override {
        std::memset(desc, 0, sizeof(*desc));
        std::wstring name = Widen(Dev().gpuName);
        std::wcsncpy(desc->Description, name.c_str(), 127);
        desc->DedicatedVideoMemory = (SIZE_T)Dev().vramBytes;
        desc->VendorId = Dev().props.vendorID;
        desc->DeviceId = Dev().props.deviceID;
        return S_OK;
    }
    HRESULT QueryVideoMemoryInfo(UINT, DXGI_MEMORY_SEGMENT_GROUP group, DXGI_QUERY_VIDEO_MEMORY_INFO* info) override {
        std::memset(info, 0, sizeof(*info));
        if (group != DXGI_MEMORY_SEGMENT_GROUP_LOCAL) return S_OK;
        info->Budget = Dev().vramBytes;
        info->CurrentUsage = Dev().allocatedBytes.load();
        return S_OK;
    }

private:
    ~AdapterImpl() = default;
    std::atomic<int> refs_{1};
};

// ------------------------------------------------------------------------------------------------ swap chain
class SwapChainImpl final : public IDXGISwapChain1 {
public:
    SwapChainImpl(SDL_Window* window, UINT width, UINT height) : window_(window), width_(width), height_(height) {}

    HRESULT QueryInterface(REFIID iid, void** out) override {
        *out = nullptr;
        if (Is(iid, __uuidof(IUnknown)) || Is(iid, __uuidof(IDXGISwapChain1))) *out = static_cast<IDXGISwapChain1*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    HRESULT GetParent(REFIID, void** p) override { *p = nullptr; return E_NOINTERFACE; }

    bool Init() {
        Device& dev = Dev();
        if (!SDL_Vulkan_CreateSurface(window_, dev.instance, nullptr, &surface_)) {
            Log::Error("Vulkan: cannot create a surface: {}", SDL_GetError());
            return false;
        }
        VkBool32 supported = VK_FALSE;
        vk.vkGetPhysicalDeviceSurfaceSupportKHR(dev.physical, dev.queueFamily, surface_, &supported);
        if (!supported) { Log::Error("Vulkan: the graphics queue cannot present to this window"); return false; }
        VkSemaphoreCreateInfo si{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        for (auto& s : acquire_) vk.vkCreateSemaphore(dev.device, &si, nullptr, &s);
        return CreateBackbuffer();
    }

    HRESULT GetBuffer(UINT, REFIID, void** surface) override {
        if (!back_) return E_FAIL;
        back_->AddRef();
        *surface = static_cast<ID3D11Texture2D*>(back_);
        return S_OK;
    }

    HRESULT ResizeBuffers(UINT, UINT width, UINT height, DXGI_FORMAT, UINT) override {
        if (width == 0 || height == 0) return E_INVALIDARG;
        width_ = width;
        height_ = height;
        if (back_) { back_->Release(); back_ = nullptr; }
        return CreateBackbuffer() ? S_OK : E_FAIL;
    }

    HRESULT Present(UINT syncInterval, UINT flags) override {
        Device& dev = Dev();
        if (!dev.context || !back_) return E_FAIL;
        dev.context->EndRendering();
        const bool immediate = syncInterval == 0;
        if (!EnsureSwapchain(immediate)) { dev.Submit(); return S_OK; }

        uint32_t index = 0;
        VkSemaphore acquire = acquire_[dev.current];
        VkResult r = vk.vkAcquireNextImageKHR(dev.device, swap_, UINT64_MAX, acquire, VK_NULL_HANDLE, &index);
        if (r == VK_ERROR_OUT_OF_DATE_KHR) {
            dirty_ = true;
            if (!EnsureSwapchain(immediate)) { dev.Submit(); return S_OK; }
            r = vk.vkAcquireNextImageKHR(dev.device, swap_, UINT64_MAX, acquire, VK_NULL_HANDLE, &index);
        }
        if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) { dev.Submit(); return S_OK; }

        VkCommandBuffer cmd = dev.cmd;
        TransitionImage(cmd, back_->state, 0, 1, 0, 1, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
        VkImage image = images_[index];
        auto barrier = [&](VkImageLayout from, VkImageLayout to) {
            VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
            b.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
            b.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
            b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
            b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
            b.oldLayout = from;
            b.newLayout = to;
            b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
            b.image = image;
            b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
            dep.imageMemoryBarrierCount = 1;
            dep.pImageMemoryBarriers = &b;
            vk.vkCmdPipelineBarrier2(cmd, &dep);
        };
        barrier(VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
        VkImageBlit blit{};
        blit.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.srcOffsets[1] = {(int32_t)back_->state.width, (int32_t)back_->state.height, 1};
        blit.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        blit.dstOffsets[1] = {(int32_t)extent_.width, (int32_t)extent_.height, 1};
        const bool same = extent_.width == back_->state.width && extent_.height == back_->state.height;
        vk.vkCmdBlitImage(cmd, back_->state.image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &blit,
                          same ? VK_FILTER_NEAREST : VK_FILTER_LINEAR);
        barrier(VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);

        VkSemaphore render = renderDone_[index];
        dev.Submit(acquire, render);
        VkPresentInfoKHR pi{VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
        pi.waitSemaphoreCount = 1;
        pi.pWaitSemaphores = &render;
        pi.swapchainCount = 1;
        pi.pSwapchains = &swap_;
        pi.pImageIndices = &index;
        VkResult pr = vk.vkQueuePresentKHR(dev.queue, &pi);
        if (pr == VK_ERROR_OUT_OF_DATE_KHR || pr == VK_SUBOPTIMAL_KHR) dirty_ = true;
        (void)flags;
        return S_OK;
    }

private:
    ~SwapChainImpl() {
        Device& dev = Dev();
        if (back_) back_->Release();
        if (dev.device) {
            dev.WaitIdle();
            for (auto s : acquire_) if (s) vk.vkDestroySemaphore(dev.device, s, nullptr);
            for (auto s : renderDone_) vk.vkDestroySemaphore(dev.device, s, nullptr);
            if (swap_) vk.vkDestroySwapchainKHR(dev.device, swap_, nullptr);
            if (surface_) vk.vkDestroySurfaceKHR(dev.instance, surface_, nullptr);
        }
    }

    bool CreateBackbuffer() {
        D3D11_TEXTURE2D_DESC td{};
        td.Width = width_;
        td.Height = height_;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = DXGI_FORMAT_R8G8B8A8_TYPELESS;   // UNORM and sRGB views, like a flip-model swap chain's buffer
        td.SampleDesc.Count = 1;
        td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        ID3D11Texture2D* t = nullptr;
        if (FAILED(GlobalD3DDevice()->CreateTexture2D(&td, nullptr, &t))) return false;
        back_ = static_cast<TextureImpl*>(t);
        return true;
    }

    bool EnsureSwapchain(bool immediate) {
        Device& dev = Dev();
        if (swap_ && !dirty_ && immediate == immediate_) return true;
        VkSurfaceCapabilitiesKHR caps{};
        vk.vkGetPhysicalDeviceSurfaceCapabilitiesKHR(dev.physical, surface_, &caps);
        VkExtent2D extent = caps.currentExtent;
        if (extent.width == 0xFFFFFFFFu) extent = {std::clamp(width_, caps.minImageExtent.width, caps.maxImageExtent.width),
                                                   std::clamp(height_, caps.minImageExtent.height, caps.maxImageExtent.height)};
        if (extent.width == 0 || extent.height == 0) return false;   // minimized

        uint32_t n = 0;
        vk.vkGetPhysicalDeviceSurfaceFormatsKHR(dev.physical, surface_, &n, nullptr);
        std::vector<VkSurfaceFormatKHR> formats(n);
        vk.vkGetPhysicalDeviceSurfaceFormatsKHR(dev.physical, surface_, &n, formats.data());
        VkSurfaceFormatKHR chosen = formats.empty() ? VkSurfaceFormatKHR{VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR} : formats[0];
        for (auto& f : formats)
            if (f.format == VK_FORMAT_B8G8R8A8_UNORM || f.format == VK_FORMAT_R8G8B8A8_UNORM) { chosen = f; break; }

        vk.vkGetPhysicalDeviceSurfacePresentModesKHR(dev.physical, surface_, &n, nullptr);
        std::vector<VkPresentModeKHR> modes(n);
        vk.vkGetPhysicalDeviceSurfacePresentModesKHR(dev.physical, surface_, &n, modes.data());
        auto has = [&](VkPresentModeKHR m) { return std::find(modes.begin(), modes.end(), m) != modes.end(); };
        VkPresentModeKHR mode = VK_PRESENT_MODE_FIFO_KHR;
        if (immediate) mode = has(VK_PRESENT_MODE_IMMEDIATE_KHR) ? VK_PRESENT_MODE_IMMEDIATE_KHR : has(VK_PRESENT_MODE_MAILBOX_KHR) ? VK_PRESENT_MODE_MAILBOX_KHR : mode;

        uint32_t count = std::max(caps.minImageCount + 1, 3u);
        if (caps.maxImageCount) count = std::min(count, caps.maxImageCount);

        VkSwapchainKHR old = swap_;
        if (old) dev.WaitIdle();
        VkSwapchainCreateInfoKHR ci{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
        ci.surface = surface_;
        ci.minImageCount = count;
        ci.imageFormat = chosen.format;
        ci.imageColorSpace = chosen.colorSpace;
        ci.imageExtent = extent;
        ci.imageArrayLayers = 1;
        ci.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        ci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ci.preTransform = caps.currentTransform;
        ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
        ci.presentMode = mode;
        ci.clipped = VK_TRUE;
        ci.oldSwapchain = old;
        VkSwapchainKHR created = VK_NULL_HANDLE;
        if (vk.vkCreateSwapchainKHR(dev.device, &ci, nullptr, &created) != VK_SUCCESS) return false;
        if (old) vk.vkDestroySwapchainKHR(dev.device, old, nullptr);
        swap_ = created;
        extent_ = extent;
        uint32_t imageCount = 0;
        vk.vkGetSwapchainImagesKHR(dev.device, swap_, &imageCount, nullptr);
        images_.resize(imageCount);
        vk.vkGetSwapchainImagesKHR(dev.device, swap_, &imageCount, images_.data());
        for (auto s : renderDone_) vk.vkDestroySemaphore(dev.device, s, nullptr);
        renderDone_.assign(imageCount, VK_NULL_HANDLE);
        VkSemaphoreCreateInfo si{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        for (auto& s : renderDone_) vk.vkCreateSemaphore(dev.device, &si, nullptr, &s);
        dirty_ = false;
        immediate_ = immediate;
        return true;
    }

    std::atomic<int> refs_{1};
    SDL_Window* window_;
    UINT width_, height_;
    VkSurfaceKHR surface_ = VK_NULL_HANDLE;
    VkSwapchainKHR swap_ = VK_NULL_HANDLE;
    std::vector<VkImage> images_;
    VkExtent2D extent_{0, 0};
    VkSemaphore acquire_[kFrameSlots] = {};
    std::vector<VkSemaphore> renderDone_;
    TextureImpl* back_ = nullptr;
    bool dirty_ = true;
    bool immediate_ = false;
};

// ------------------------------------------------------------------------------------------------ factory
class FactoryImpl final : public IDXGIFactory6 {
public:
    HRESULT QueryInterface(REFIID iid, void** out) override {
        *out = nullptr;
        if (Is(iid, __uuidof(IUnknown)) || Is(iid, __uuidof(IDXGIFactory)) || Is(iid, __uuidof(IDXGIFactory1)) || Is(iid, __uuidof(IDXGIFactory2)) ||
            Is(iid, __uuidof(IDXGIFactory5)) || Is(iid, __uuidof(IDXGIFactory6)))
            *out = static_cast<IDXGIFactory6*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    HRESULT GetParent(REFIID, void** p) override { *p = nullptr; return E_NOINTERFACE; }
    HRESULT MakeWindowAssociation(HWND, UINT) override { return S_OK; }
    HRESULT CreateSwapChainForHwnd(IUnknown*, HWND window, const DXGI_SWAP_CHAIN_DESC1* desc, const void*, void*, IDXGISwapChain1** out) override {
        if (!window || !desc || !out || !Dev().ready) return E_INVALIDARG;
        if (!Dev().presentation) { Log::Error("Vulkan: the device was created without presentation support"); return E_FAIL; }
        auto* sc = new SwapChainImpl(reinterpret_cast<SDL_Window*>(window), desc->Width, desc->Height);
        if (!sc->Init()) { sc->Release(); return E_FAIL; }
        *out = sc;
        return S_OK;
    }
    HRESULT CheckFeatureSupport(DXGI_FEATURE feature, void* data, UINT size) override {
        if (feature == DXGI_FEATURE_PRESENT_ALLOW_TEARING && data && size >= sizeof(BOOL)) {
            *static_cast<BOOL*>(data) = TRUE;   // an immediate present mode tears; the swap chain falls back when it is missing
            return S_OK;
        }
        return E_INVALIDARG;
    }
    HRESULT EnumAdapterByGpuPreference(UINT index, DXGI_GPU_PREFERENCE, REFIID iid, void** out) override {
        if (index != 0) return E_INVALIDARG;
        auto* a = new AdapterImpl();
        HRESULT hr = a->QueryInterface(iid, out);
        a->Release();
        return hr;
    }

private:
    ~FactoryImpl() = default;
    std::atomic<int> refs_{1};
};

HRESULT AdapterImpl::GetParent(REFIID iid, void** parent) {
    auto* f = new FactoryImpl();
    HRESULT hr = f->QueryInterface(iid, parent);
    f->Release();
    return hr;
}

HRESULT DeviceImpl::GetAdapter(IDXGIAdapter** adapter) {
    auto* a = new AdapterImpl();
    *adapter = a;
    return S_OK;
}

}  // namespace prism::gpu

// ------------------------------------------------------------------------------------------------ entry points
using namespace prism::gpu;

HRESULT CreateDXGIFactory1(REFIID iid, void** factory) {
    auto* f = new FactoryImpl();
    HRESULT hr = f->QueryInterface(iid, factory);
    f->Release();
    return hr;
}

HRESULT D3D11CreateDevice(IDXGIAdapter*, D3D_DRIVER_TYPE driverType, void*, UINT, const D3D_FEATURE_LEVEL*, UINT, UINT, ID3D11Device** device,
                          D3D_FEATURE_LEVEL* featureLevel, ID3D11DeviceContext** context) {
    if (driverType == D3D_DRIVER_TYPE_WARP || driverType == D3D_DRIVER_TYPE_SOFTWARE || driverType == D3D_DRIVER_TYPE_REFERENCE) return E_FAIL;
    Device& dev = Dev();
    if (!dev.ready) {
        std::string error;
        // Window-system surface extensions are only enabled when a window system is up (headless runs have none).
        bool presentation = SDL_WasInit(SDL_INIT_VIDEO) != 0;
        if (!dev.Create(presentation, error)) {
            prism::Log::Error("Vulkan: {}", error);
            return E_FAIL;
        }
        prism::Log::Info("Vulkan device: {}", dev.gpuName);
    }
    auto* d = new DeviceImpl();
    auto* c = new ContextImpl();
    if (device) *device = d; else d->Release();
    if (context) *context = c; else c->Release();
    if (featureLevel) *featureLevel = D3D_FEATURE_LEVEL_11_0;
    return S_OK;
}
