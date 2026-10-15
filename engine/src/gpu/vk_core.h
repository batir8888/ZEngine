// Prism Engine (Linux GPU backend) — internal declarations of the Vulkan implementation of the D3D11 subset.
//
//   vk_core.cpp       loader, instance and device, memory allocator, frame slots and submission
//   vk_resources.cpp  ID3D11Device: buffers, textures, views, states, shaders, queries
//   vk_context.cpp    ID3D11DeviceContext: state tracking, barriers, pipelines, descriptors, draws
//   vk_dxgi.cpp       the DXGI objects (factory, adapter, swap chain) and the D3D11CreateDevice entry point
//   compiler.cpp      D3DCompile / D3DReflect through DXC;  spirv.cpp: SPIR-V reflection
//
// The renderer drives an immediate context exactly as it does on D3D11. Differences handled here:
//  * rendering passes are begun lazily at the first draw after the render targets are set (dynamic rendering);
//  * image layouts are tracked per subresource and transitioned on demand;
//  * dynamic buffers rename on Map(WRITE_DISCARD) into a per-frame upload ring;
//  * the "back buffer" is an ordinary image that Present() blits to the acquired swap chain image.
#pragma once

#include <vulkan/vulkan.h>

#include <array>
#include <atomic>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "d3d_shim.h"
#include "prism/Core.h"
#include "spirv.h"

struct SDL_Window;

namespace prism::gpu {

using Microsoft::WRL::ComPtr;

// ------------------------------------------------------------------------------------------------ Vulkan loader
#define PRISM_VK_GLOBAL_FNS(X) \
    X(vkCreateInstance) X(vkEnumerateInstanceExtensionProperties) X(vkEnumerateInstanceLayerProperties)

#define PRISM_VK_INSTANCE_FNS(X)                                                                                                    \
    X(vkDestroyInstance) X(vkEnumeratePhysicalDevices) X(vkGetPhysicalDeviceProperties) X(vkGetPhysicalDeviceFeatures2)             \
    X(vkGetPhysicalDeviceMemoryProperties) X(vkGetPhysicalDeviceQueueFamilyProperties) X(vkGetPhysicalDeviceFormatProperties)       \
    X(vkCreateDevice) X(vkGetDeviceProcAddr) X(vkEnumerateDeviceExtensionProperties) X(vkGetPhysicalDeviceSurfaceSupportKHR)        \
    X(vkGetPhysicalDeviceSurfaceCapabilitiesKHR) X(vkGetPhysicalDeviceSurfaceFormatsKHR) X(vkGetPhysicalDeviceSurfacePresentModesKHR) \
    X(vkDestroySurfaceKHR)

#define PRISM_VK_DEVICE_FNS(X)                                                                                                      \
    X(vkDestroyDevice) X(vkGetDeviceQueue) X(vkDeviceWaitIdle) X(vkQueueSubmit) X(vkQueueWaitIdle) X(vkQueuePresentKHR)             \
    X(vkAcquireNextImageKHR) X(vkCreateSwapchainKHR) X(vkDestroySwapchainKHR) X(vkGetSwapchainImagesKHR)                            \
    X(vkCreateBuffer) X(vkDestroyBuffer) X(vkGetBufferMemoryRequirements) X(vkBindBufferMemory)                                     \
    X(vkCreateImage) X(vkDestroyImage) X(vkGetImageMemoryRequirements) X(vkBindImageMemory)                                         \
    X(vkCreateImageView) X(vkDestroyImageView) X(vkCreateSampler) X(vkDestroySampler)                                               \
    X(vkAllocateMemory) X(vkFreeMemory) X(vkMapMemory) X(vkUnmapMemory) X(vkFlushMappedMemoryRanges) X(vkInvalidateMappedMemoryRanges) \
    X(vkCreateShaderModule) X(vkDestroyShaderModule) X(vkCreateDescriptorSetLayout) X(vkDestroyDescriptorSetLayout)                 \
    X(vkCreatePipelineLayout) X(vkDestroyPipelineLayout) X(vkCreateGraphicsPipelines) X(vkCreateComputePipelines)                  \
    X(vkDestroyPipeline) X(vkCreateDescriptorPool) X(vkDestroyDescriptorPool) X(vkResetDescriptorPool) X(vkAllocateDescriptorSets) \
    X(vkUpdateDescriptorSets) X(vkCreateCommandPool) X(vkDestroyCommandPool) X(vkResetCommandPool) X(vkAllocateCommandBuffers)     \
    X(vkBeginCommandBuffer) X(vkEndCommandBuffer) X(vkCreateFence) X(vkDestroyFence) X(vkWaitForFences) X(vkResetFences)           \
    X(vkGetFenceStatus) X(vkCreateSemaphore) X(vkDestroySemaphore) X(vkCreateQueryPool) X(vkDestroyQueryPool)                      \
    X(vkGetQueryPoolResults) X(vkResetQueryPool) X(vkCmdBeginRendering) X(vkCmdEndRendering) X(vkCmdBindPipeline)                  \
    X(vkCmdBindDescriptorSets) X(vkCmdBindVertexBuffers) X(vkCmdBindIndexBuffer) X(vkCmdSetViewport) X(vkCmdSetScissor)            \
    X(vkCmdSetBlendConstants) X(vkCmdDraw) X(vkCmdDrawIndexed) X(vkCmdDispatch) X(vkCmdPipelineBarrier2) X(vkCmdCopyBuffer)        \
    X(vkCmdCopyBufferToImage) X(vkCmdCopyImageToBuffer) X(vkCmdCopyImage) X(vkCmdBlitImage) X(vkCmdClearAttachments)               \
    X(vkCmdFillBuffer) X(vkCmdWriteTimestamp) X(vkCreatePipelineCache) X(vkDestroyPipelineCache)

struct VkFns {
#define X(n) PFN_##n n = nullptr;
    PRISM_VK_GLOBAL_FNS(X)
    PRISM_VK_INSTANCE_FNS(X)
    PRISM_VK_DEVICE_FNS(X)
#undef X
    PFN_vkGetInstanceProcAddr vkGetInstanceProcAddr = nullptr;
};
extern VkFns vk;

// ------------------------------------------------------------------------------------------------ memory
struct MemBlock {
    VkDeviceMemory memory = VK_NULL_HANDLE;
    VkDeviceSize offset = 0, size = 0;
    uint8_t* mapped = nullptr;     // host-visible allocations: pointer at `offset`
    uint32_t type = 0;             // memory type index
    int32_t block = -1;            // allocator block index (-1: dedicated allocation)
    explicit operator bool() const { return memory != VK_NULL_HANDLE; }
};
enum class MemUse { DeviceLocal, HostUpload, HostReadback };

// A sub-allocation of an upload ring chunk: host-visible, coherent, valid until that frame slot is reused.
struct RingAlloc {
    VkBuffer buffer = VK_NULL_HANDLE;
    VkDeviceSize offset = 0;
    uint8_t* ptr = nullptr;
    uint32_t slot = 0;             // the frame slot it belongs to
};

// ------------------------------------------------------------------------------------------------ COM scaffolding
template <class I>
class Obj : public I {
public:
    HRESULT QueryInterface(REFIID iid, void** out) override {
        *out = nullptr;
        if (iid == __uuidof(IUnknown)) { *out = static_cast<IUnknown*>(static_cast<I*>(this)); AddRef(); return S_OK; }
        return E_NOINTERFACE;
    }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    virtual ~Obj() = default;

private:
    std::atomic<int> refs_{1};
};

ID3D11Device* GlobalD3DDevice();   // the (single) device object; null before D3D11CreateDevice

// Objects created by the device (ID3D11DeviceChild).
template <class I>
class Child : public Obj<I> {
public:
    void GetDevice(ID3D11Device** d) override {
        *d = GlobalD3DDevice();
        if (*d) (*d)->AddRef();
    }
};

// ------------------------------------------------------------------------------------------------ resources
struct ImageState {
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkImageAspectFlags aspect = VK_IMAGE_ASPECT_COLOR_BIT;
    uint32_t width = 0, height = 0, mips = 1, layers = 1;
    std::vector<VkImageLayout> layouts;   // layers * mips
    VkImageLayout& At(uint32_t mip, uint32_t layer) { return layouts[layer * mips + mip]; }
};

struct BufferImpl final : Child<ID3D11Buffer> {
    D3D11_BUFFER_DESC desc{};
    // Static (DEFAULT / IMMUTABLE) and STAGING buffers own a VkBuffer; DYNAMIC ones live in the upload ring.
    VkBuffer buffer = VK_NULL_HANDLE;
    MemBlock mem;
    RingAlloc ring;                    // current backing of a dynamic buffer
    bool hasRing = false;
    bool staging = false;

    ~BufferImpl() override;
    void GetDesc(D3D11_BUFFER_DESC* d) override { *d = desc; }
    bool Dynamic() const { return desc.Usage == D3D11_USAGE_DYNAMIC; }
    // The VkBuffer and offset a draw or descriptor should use now (a dynamic buffer never written gets zeroed storage).
    void Backing(VkBuffer& b, VkDeviceSize& offset);
    uint8_t* HostPtr();                // staging buffers: the mapped memory
};

struct TextureImpl final : Child<ID3D11Texture2D> {
    D3D11_TEXTURE2D_DESC desc{};
    ImageState state;
    MemBlock mem;
    // STAGING textures are a host buffer with a tight pitch instead of an image.
    VkBuffer stagingBuffer = VK_NULL_HANDLE;
    std::vector<uint32_t> stagingOffsets;   // per subresource (layer * mips + mip)
    std::vector<uint32_t> stagingPitch;     // per subresource: row bytes
    bool isStaging = false;
    bool depthFormat = false;
    VkFormat baseFormat = VK_FORMAT_UNDEFINED;

    ~TextureImpl() override;
    void GetDesc(D3D11_TEXTURE2D_DESC* d) override { *d = desc; }
    uint8_t* HostPtr();
};

// What the four view kinds have in common.
struct ViewData {
    ComPtr<ID3D11Resource> resource;   // keeps the resource alive
    TextureImpl* tex = nullptr;
    BufferImpl* buf = nullptr;
    VkImageView view = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkImageViewType type = VK_IMAGE_VIEW_TYPE_2D;
    VkImageAspectFlags aspect = VK_IMAGE_ASPECT_COLOR_BIT;
    uint32_t baseMip = 0, mipCount = 1, baseLayer = 0, layerCount = 1;
    uint32_t width = 0, height = 0;    // of the viewed mip
    uint32_t stride = 0;               // structured buffers: element size
    bool structured = false;
};

template <class I>
class ViewObj final : public Child<I> {
public:
    ViewData d;
    ~ViewObj() override;
    void GetResource(ID3D11Resource** out) override {
        *out = d.resource.Get();
        if (*out) (*out)->AddRef();
    }
};
using SrvImpl = ViewObj<ID3D11ShaderResourceView>;
using RtvImpl = ViewObj<ID3D11RenderTargetView>;
using DsvImpl = ViewObj<ID3D11DepthStencilView>;
using UavImpl = ViewObj<ID3D11UnorderedAccessView>;

struct ShaderCode {
    std::vector<uint32_t> words;
    SpvModule refl;
    VkShaderModule module = VK_NULL_HANDLE;
    VkPipeline computePipeline = VK_NULL_HANDLE;   // compute shaders: created on first dispatch
    VkPipelineLayout computeLayout = VK_NULL_HANDLE;
    uint64_t id = 0;
    ~ShaderCode();
};

template <class I>
class ShaderObj final : public Child<I> {
public:
    std::shared_ptr<ShaderCode> code;
};
using VertexShaderImpl = ShaderObj<ID3D11VertexShader>;
using PixelShaderImpl = ShaderObj<ID3D11PixelShader>;
using ComputeShaderImpl = ShaderObj<ID3D11ComputeShader>;

struct InputLayoutImpl final : Child<ID3D11InputLayout> {
    struct Element {
        std::string semantic;
        UINT index = 0;
        DXGI_FORMAT format = DXGI_FORMAT_UNKNOWN;
        UINT slot = 0, offset = 0;
        bool perInstance = false;
    };
    std::vector<Element> elements;
    uint64_t id = 0;
};

struct RasterizerImpl final : Child<ID3D11RasterizerState> { D3D11_RASTERIZER_DESC desc{}; uint64_t id = 0; };
struct DepthStencilImpl final : Child<ID3D11DepthStencilState> { D3D11_DEPTH_STENCIL_DESC desc{}; uint64_t id = 0; };
struct BlendImpl final : Child<ID3D11BlendState> { D3D11_BLEND_DESC desc{}; uint64_t id = 0; };
struct SamplerImpl final : Child<ID3D11SamplerState> {
    D3D11_SAMPLER_DESC desc{};
    VkSampler sampler = VK_NULL_HANDLE;   // owned by the device's sampler cache
};
struct QueryImpl final : Child<ID3D11Query> {
    D3D11_QUERY type = D3D11_QUERY_EVENT;
    uint32_t slot = ~0u;       // timestamp: index in the device query pool
    uint64_t serial = 0;       // the submission that contains the End() of this query
    bool ended = false;
};

// ------------------------------------------------------------------------------------------------ device
constexpr uint32_t kFrameSlots = 3;
constexpr uint32_t kMaxQuerySlots = 4096;

class ContextImpl;

struct Device {
    // ---- bring-up
    bool Create(bool presentation, std::string& error);
    void Shutdown();
    bool ready = false;
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physical = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    uint32_t queueFamily = 0;
    VkPhysicalDeviceProperties props{};
    VkPhysicalDeviceMemoryProperties memProps{};
    std::string gpuName;
    uint64_t vramBytes = 0;
    std::atomic<uint64_t> allocatedBytes{0};   // device memory currently allocated by this process
    bool presentation = false;
    void* library = nullptr;

    // ---- memory
    MemBlock AllocMemory(const VkMemoryRequirements& req, MemUse use, bool optimalImage = false);
    void FreeMemory(MemBlock& m);
    bool CreateBuffer(VkDeviceSize size, VkBufferUsageFlags usage, MemUse use, VkBuffer& buffer, MemBlock& mem);
    uint32_t FindMemoryType(uint32_t bits, VkMemoryPropertyFlags required, VkMemoryPropertyFlags preferred) const;

    // ---- frame slots and submission
    struct Slot {
        VkCommandPool pool = VK_NULL_HANDLE;
        VkCommandBuffer cmd = VK_NULL_HANDLE, upload = VK_NULL_HANDLE;
        VkFence fence = VK_NULL_HANDLE;
        uint64_t serial = 0;                       // serial of the submission made from this slot (0: none in flight)
        std::vector<VkDescriptorPool> pools;       // descriptor pools used this frame
        uint32_t poolsUsed = 0;
        struct Chunk { VkBuffer buffer; MemBlock mem; VkDeviceSize size; VkDeviceSize used; };
        std::vector<Chunk> chunks;
        uint32_t chunk = 0;
    };
    Slot slots[kFrameSlots];
    uint32_t current = 0;
    uint64_t recordSerial = 1;                     // serial of the submission being recorded
    uint64_t completedSerial = 0;
    VkCommandBuffer cmd = VK_NULL_HANDLE;          // = slots[current].cmd (main stream)
    VkCommandBuffer uploadCmd = VK_NULL_HANDLE;    // creation-time uploads, executed before `cmd`
    ContextImpl* context = nullptr;                // told before a submit and after the next slot begins

    // Submits the recorded work and starts the next slot (waiting for its previous use). `waitSem` is waited on at
    // the transfer stage, `signalSem` signalled; both may be null.
    void Submit(VkSemaphore waitSem = VK_NULL_HANDLE, VkSemaphore signalSem = VK_NULL_HANDLE);
    void WaitForSerial(uint64_t serial);           // blocks until that submission finished
    void WaitIdle();                               // submits and waits for everything
    void PollCompleted();
    void ProcessDeferred();                        // runs the destruction callbacks of finished work

    void Defer(std::function<void()> fn);          // runs once the GPU finished everything recorded so far
    RingAlloc Ring(VkDeviceSize size, VkDeviceSize align = 256);
    // Dynamic buffers whose ring backing sits in the slot about to be recycled are moved to the new frame.
    void RegisterRingBuffer(BufferImpl* b);
    void UnregisterRingBuffer(BufferImpl* b);

    VkDescriptorSet AllocateDescriptorSet(VkDescriptorSetLayout layout);

    // ---- timestamps
    VkQueryPool queryPool = VK_NULL_HANDLE;
    uint32_t nextQuery = 0;
    double timestampPeriodNs = 1.0;

    // ---- stand-ins for unbound slots
    VkImageView dummyImage2D = VK_NULL_HANDLE, dummyImage2DArray = VK_NULL_HANDLE, dummyStorageImage = VK_NULL_HANDLE;
    VkSampler dummySampler = VK_NULL_HANDLE;
    VkBuffer dummyBuffer = VK_NULL_HANDLE;         // zeroed, 64 KB (uniform and storage)
    VkSampler Sampler(const D3D11_SAMPLER_DESC& d);

    // ---- pipeline cache (graphics pipelines are built at draw time)
    VkPipelineCache pipelineCache = VK_NULL_HANDLE;

    uint64_t nextObjectId = 1;

private:
    struct Deferred { uint64_t serial; std::function<void()> fn; };
    std::vector<Deferred> graveyard_;
    std::mutex graveMutex_;
    std::unordered_set<BufferImpl*> ringBuffers_;

    struct Pool {                                  // one memory type's blocks
        struct Block { VkDeviceMemory memory = VK_NULL_HANDLE; VkDeviceSize size = 0; uint8_t* mapped = nullptr; std::map<VkDeviceSize, VkDeviceSize> free; };
        std::vector<Block> blocks;
    };
    std::vector<Pool> pools_;                      // by memory type
    std::mutex memMutex_;

    void BeginSlot();
    void CreateDummies();
};

Device& Dev();

// ------------------------------------------------------------------------------------------------ helpers
VkFormat ToVkFormat(DXGI_FORMAT f, bool depthBind = false);
bool IsDepthFormat(VkFormat f);
bool IsBlockFormat(VkFormat f);
uint32_t FormatBytes(VkFormat f);           // bytes per texel, or per block for compressed formats
void FormatBlockDim(VkFormat f, uint32_t& w, uint32_t& h);
uint32_t RowBytes(VkFormat f, uint32_t width);

// Records transitions so every subresource in the range is in `layout`.
void TransitionImage(VkCommandBuffer cmd, ImageState& img, uint32_t baseMip, uint32_t mipCount, uint32_t baseLayer, uint32_t layerCount,
                     VkImageLayout layout);
void GlobalBarrier(VkCommandBuffer cmd);    // all writes visible to all later accesses

// The swap chain's present path, in vk_dxgi.cpp.
HRESULT PresentBackbuffer(TextureImpl* backbuffer, SDL_Window* window, UINT syncInterval, uint32_t width, uint32_t height);

}  // namespace prism::gpu
