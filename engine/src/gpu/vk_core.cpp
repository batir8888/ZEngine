#include <algorithm>
#include <cstring>

#include "prism/Os.h"
#include "vk_context.h"
#include "vk_core.h"

namespace prism::gpu {

VkFns vk;

namespace {
Device g_device;

constexpr VkDeviceSize kBlockSize = 64ull << 20;       // pool block
constexpr VkDeviceSize kDedicatedAbove = 24ull << 20;  // larger requests get their own allocation
constexpr VkDeviceSize kRingChunk = 16ull << 20;

template <class T>
T Align(T v, T a) { return (v + a - 1) / a * a; }

bool LoadLoader() {
    if (vk.vkGetInstanceProcAddr) return true;
    void* lib = nullptr;
    for (const char* name : {"libvulkan.so.1", "libvulkan.so"}) {
        lib = os::LoadSharedLibrary(name);
        if (lib) break;
    }
    if (!lib) return false;
    g_device.library = lib;
    vk.vkGetInstanceProcAddr = (PFN_vkGetInstanceProcAddr)os::Symbol(lib, "vkGetInstanceProcAddr");
    if (!vk.vkGetInstanceProcAddr) return false;
#define X(n) vk.n = (PFN_##n)vk.vkGetInstanceProcAddr(nullptr, #n);
    PRISM_VK_GLOBAL_FNS(X)
#undef X
    return vk.vkCreateInstance != nullptr;
}

bool HasExtension(const std::vector<VkExtensionProperties>& list, const char* name) {
    for (auto& e : list)
        if (std::strcmp(e.extensionName, name) == 0) return true;
    return false;
}
}  // namespace

Device& Dev() { return g_device; }

// ------------------------------------------------------------------------------------------------ bring-up
bool Device::Create(bool wantPresentation, std::string& error) {
    if (ready) return true;
    if (!LoadLoader()) { error = "the Vulkan loader (libvulkan.so.1) was not found"; return false; }
    presentation = wantPresentation;

    // ---- instance
    std::vector<VkExtensionProperties> instExt;
    {
        uint32_t n = 0;
        vk.vkEnumerateInstanceExtensionProperties(nullptr, &n, nullptr);
        instExt.resize(n);
        vk.vkEnumerateInstanceExtensionProperties(nullptr, &n, instExt.data());
    }
    std::vector<const char*> exts;
    if (wantPresentation) {
        // Every window-system surface extension the loader offers; SDL picks the one its video driver needs.
        for (const char* e : {"VK_KHR_surface", "VK_KHR_xlib_surface", "VK_KHR_xcb_surface", "VK_KHR_wayland_surface"})
            if (HasExtension(instExt, e)) exts.push_back(e);
    }
    std::vector<const char*> layers;
    if (os::GetEnv("PRISM_VK_VALIDATION") == "1") {
        uint32_t n = 0;
        vk.vkEnumerateInstanceLayerProperties(&n, nullptr);
        std::vector<VkLayerProperties> all(n);
        vk.vkEnumerateInstanceLayerProperties(&n, all.data());
        for (auto& l : all)
            if (std::strcmp(l.layerName, "VK_LAYER_KHRONOS_validation") == 0) layers.push_back("VK_LAYER_KHRONOS_validation");
    }
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "PrismEngine";
    app.pEngineName = "PrismEngine";
    app.apiVersion = VK_API_VERSION_1_3;
    VkInstanceCreateInfo ici{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = (uint32_t)exts.size();
    ici.ppEnabledExtensionNames = exts.data();
    ici.enabledLayerCount = (uint32_t)layers.size();
    ici.ppEnabledLayerNames = layers.data();
    VkResult r = vk.vkCreateInstance(&ici, nullptr, &instance);
    if (r != VK_SUCCESS) { error = "vkCreateInstance failed (" + std::to_string((int)r) + "); Vulkan 1.3 is required"; return false; }
#define X(n) vk.n = (PFN_##n)vk.vkGetInstanceProcAddr(instance, #n);
    PRISM_VK_INSTANCE_FNS(X)
#undef X

    // ---- physical device: the most capable one that speaks Vulkan 1.3 and has a graphics + compute queue
    uint32_t count = 0;
    vk.vkEnumeratePhysicalDevices(instance, &count, nullptr);
    std::vector<VkPhysicalDevice> phys(count);
    vk.vkEnumeratePhysicalDevices(instance, &count, phys.data());
    int bestScore = -1;
    std::string wantName = os::GetEnv("PRISM_GPU");   // substring of a device name to force one
    for (VkPhysicalDevice p : phys) {
        VkPhysicalDeviceProperties pr{};
        vk.vkGetPhysicalDeviceProperties(p, &pr);
        if (pr.apiVersion < VK_API_VERSION_1_3) continue;
        uint32_t qn = 0;
        vk.vkGetPhysicalDeviceQueueFamilyProperties(p, &qn, nullptr);
        std::vector<VkQueueFamilyProperties> q(qn);
        vk.vkGetPhysicalDeviceQueueFamilyProperties(p, &qn, q.data());
        int family = -1;
        for (uint32_t i = 0; i < qn; ++i)
            if ((q[i].queueFlags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) == (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) { family = (int)i; break; }
        if (family < 0) continue;
        if (wantPresentation) {
            uint32_t en = 0;
            vk.vkEnumerateDeviceExtensionProperties(p, nullptr, &en, nullptr);
            std::vector<VkExtensionProperties> de(en);
            vk.vkEnumerateDeviceExtensionProperties(p, nullptr, &en, de.data());
            if (!HasExtension(de, "VK_KHR_swapchain")) continue;
        }
        int score = pr.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? 1000 : pr.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? 500
                  : pr.deviceType == VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU ? 100 : 10;
        if (!wantName.empty() && std::string(pr.deviceName).find(wantName) != std::string::npos) score += 10000;
        if (score > bestScore) { bestScore = score; physical = p; queueFamily = (uint32_t)family; }
    }
    if (!physical) { error = "no Vulkan 1.3 device with graphics and compute queues was found"; return false; }
    vk.vkGetPhysicalDeviceProperties(physical, &props);
    vk.vkGetPhysicalDeviceMemoryProperties(physical, &memProps);
    gpuName = props.deviceName;
    for (uint32_t i = 0; i < memProps.memoryHeapCount; ++i)
        if (memProps.memoryHeaps[i].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) vramBytes = std::max<uint64_t>(vramBytes, memProps.memoryHeaps[i].size);
    timestampPeriodNs = props.limits.timestampPeriod;

    // ---- device
    VkPhysicalDeviceVulkan13Features f13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
    f12.pNext = &f13;
    VkPhysicalDeviceFeatures2 have{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    have.pNext = &f12;
    vk.vkGetPhysicalDeviceFeatures2(physical, &have);
    if (!f13.dynamicRendering || !f13.synchronization2) { error = "the device lacks dynamic rendering / synchronization2"; return false; }

    VkPhysicalDeviceVulkan13Features want13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    want13.dynamicRendering = VK_TRUE;
    want13.synchronization2 = VK_TRUE;
    VkPhysicalDeviceVulkan12Features want12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
    want12.hostQueryReset = f12.hostQueryReset;
    want12.pNext = &want13;
    VkPhysicalDeviceFeatures2 want{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    want.pNext = &want12;
    const VkPhysicalDeviceFeatures& hf = have.features;
    want.features.samplerAnisotropy = hf.samplerAnisotropy;
    want.features.fillModeNonSolid = hf.fillModeNonSolid;
    want.features.depthBiasClamp = hf.depthBiasClamp;
    want.features.depthClamp = hf.depthClamp;
    want.features.textureCompressionBC = hf.textureCompressionBC;
    want.features.independentBlend = hf.independentBlend;
    want.features.shaderStorageImageWriteWithoutFormat = hf.shaderStorageImageWriteWithoutFormat;
    want.features.shaderStorageImageReadWithoutFormat = hf.shaderStorageImageReadWithoutFormat;
    want.features.vertexPipelineStoresAndAtomics = hf.vertexPipelineStoresAndAtomics;
    want.features.fragmentStoresAndAtomics = hf.fragmentStoresAndAtomics;

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qci.queueFamilyIndex = queueFamily;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;
    std::vector<const char*> devExt;
    if (wantPresentation) devExt.push_back("VK_KHR_swapchain");
    VkDeviceCreateInfo dci{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    dci.pNext = &want;
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = (uint32_t)devExt.size();
    dci.ppEnabledExtensionNames = devExt.data();
    r = vk.vkCreateDevice(physical, &dci, nullptr, &device);
    if (r != VK_SUCCESS) { error = "vkCreateDevice failed (" + std::to_string((int)r) + ")"; return false; }
#define X(n) vk.n = (PFN_##n)vk.vkGetDeviceProcAddr(device, #n);
    PRISM_VK_DEVICE_FNS(X)
#undef X
    vk.vkGetDeviceQueue(device, queueFamily, 0, &queue);

    pools_.resize(memProps.memoryTypeCount * 2);

    // ---- frame slots
    for (Slot& s : slots) {
        VkCommandPoolCreateInfo pci{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
        pci.queueFamilyIndex = queueFamily;
        vk.vkCreateCommandPool(device, &pci, nullptr, &s.pool);
        VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
        ai.commandPool = s.pool;
        ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        ai.commandBufferCount = 1;
        vk.vkAllocateCommandBuffers(device, &ai, &s.cmd);
        vk.vkAllocateCommandBuffers(device, &ai, &s.upload);
        VkFenceCreateInfo fi{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        vk.vkCreateFence(device, &fi, nullptr, &s.fence);
    }
    {
        VkQueryPoolCreateInfo qp{VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO};
        qp.queryType = VK_QUERY_TYPE_TIMESTAMP;
        qp.queryCount = kMaxQuerySlots;
        vk.vkCreateQueryPool(device, &qp, nullptr, &queryPool);
        if (vk.vkResetQueryPool) vk.vkResetQueryPool(device, queryPool, 0, kMaxQuerySlots);
    }
    {
        VkPipelineCacheCreateInfo pc{VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO};
        vk.vkCreatePipelineCache(device, &pc, nullptr, &pipelineCache);
    }
    current = 0;
    BeginSlot();
    CreateDummies();
    ready = true;
    return true;
}

void Device::BeginSlot() {
    Slot& s = slots[current];
    if (s.serial) {
        vk.vkWaitForFences(device, 1, &s.fence, VK_TRUE, UINT64_MAX);
        completedSerial = std::max(completedSerial, s.serial);
        s.serial = 0;
        vk.vkResetFences(device, 1, &s.fence);
    }
    // Dynamic buffers backed by this slot's ring keep their contents: copy them out, reset the ring, copy them back.
    std::vector<std::pair<BufferImpl*, std::vector<uint8_t>>> keep;
    for (BufferImpl* b : ringBuffers_)
        if (b->hasRing && b->ring.slot == current) {
            std::vector<uint8_t> data(b->desc.ByteWidth);
            std::memcpy(data.data(), b->ring.ptr, data.size());
            keep.push_back({b, std::move(data)});
        }
    vk.vkResetCommandPool(device, s.pool, 0);
    for (uint32_t i = 0; i < s.poolsUsed; ++i) vk.vkResetDescriptorPool(device, s.pools[i], 0);
    s.poolsUsed = 0;
    s.chunk = 0;
    for (auto& c : s.chunks) c.used = 0;
    for (auto& [b, data] : keep) {
        b->ring = Ring(data.size());
        b->ring.slot = current;
        std::memcpy(b->ring.ptr, data.data(), data.size());
    }
    cmd = s.cmd;
    uploadCmd = s.upload;
    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    vk.vkBeginCommandBuffer(cmd, &bi);
    vk.vkBeginCommandBuffer(uploadCmd, &bi);
    PollCompleted();
}

void Device::Submit(VkSemaphore waitSem, VkSemaphore signalSem) {
    if (context) context->BeforeSubmit();
    vk.vkEndCommandBuffer(uploadCmd);
    vk.vkEndCommandBuffer(cmd);
    Slot& s = slots[current];
    VkCommandBuffer cbs[2] = {uploadCmd, cmd};
    VkPipelineStageFlags waitStage = VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
    si.waitSemaphoreCount = waitSem ? 1 : 0;
    si.pWaitSemaphores = &waitSem;
    si.pWaitDstStageMask = &waitStage;
    si.commandBufferCount = 2;
    si.pCommandBuffers = cbs;
    si.signalSemaphoreCount = signalSem ? 1 : 0;
    si.pSignalSemaphores = &signalSem;
    vk.vkQueueSubmit(queue, 1, &si, s.fence);
    s.serial = recordSerial++;
    current = (current + 1) % kFrameSlots;
    BeginSlot();
    ProcessDeferred();
    if (context) context->AfterNewSlot();
}

void Device::PollCompleted() {
    for (Slot& s : slots)
        if (s.serial && vk.vkGetFenceStatus(device, s.fence) == VK_SUCCESS) completedSerial = std::max(completedSerial, s.serial);
}

void Device::WaitForSerial(uint64_t serial) {
    if (serial <= completedSerial) return;
    if (serial >= recordSerial) Submit();   // not even submitted yet
    for (Slot& s : slots)
        if (s.serial == serial) {
            vk.vkWaitForFences(device, 1, &s.fence, VK_TRUE, UINT64_MAX);
            completedSerial = std::max(completedSerial, s.serial);
        }
    ProcessDeferred();
}

void Device::WaitIdle() {
    Submit();
    vk.vkQueueWaitIdle(queue);
    completedSerial = recordSerial - 1;
    ProcessDeferred();
}

void Device::Defer(std::function<void()> fn) {
    if (!device) return;   // already shut down: the objects died with the device
    std::lock_guard<std::mutex> lock(graveMutex_);
    graveyard_.push_back({recordSerial, std::move(fn)});
}

void Device::ProcessDeferred() {
    std::vector<std::function<void()>> run;
    {
        std::lock_guard<std::mutex> lock(graveMutex_);
        auto it = std::stable_partition(graveyard_.begin(), graveyard_.end(), [&](const Deferred& d) { return d.serial > completedSerial; });
        for (auto j = it; j != graveyard_.end(); ++j) run.push_back(std::move(j->fn));
        graveyard_.erase(it, graveyard_.end());
    }
    for (auto& f : run) f();
}

RingAlloc Device::Ring(VkDeviceSize size, VkDeviceSize align) {
    Slot& s = slots[current];
    size = std::max<VkDeviceSize>(size, 16);
    for (;; ++s.chunk) {
        if (s.chunk >= s.chunks.size()) {
            Slot::Chunk c{};
            c.size = std::max(kRingChunk, Align<VkDeviceSize>(size + align, 65536));
            VkBufferUsageFlags usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT |
                                       VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
            if (!CreateBuffer(c.size, usage, MemUse::HostUpload, c.buffer, c.mem)) return {};
            s.chunks.push_back(c);
        }
        Slot::Chunk& c = s.chunks[s.chunk];
        VkDeviceSize at = Align<VkDeviceSize>(c.used, align);
        if (at + size <= c.size) {
            c.used = at + size;
            RingAlloc a;
            a.buffer = c.buffer;
            a.offset = at;
            a.ptr = c.mem.mapped + at;
            a.slot = current;
            return a;
        }
    }
}

void Device::RegisterRingBuffer(BufferImpl* b) { ringBuffers_.insert(b); }
void Device::UnregisterRingBuffer(BufferImpl* b) { ringBuffers_.erase(b); }

VkDescriptorSet Device::AllocateDescriptorSet(VkDescriptorSetLayout layout) {
    Slot& s = slots[current];
    for (;;) {
        if (s.poolsUsed >= s.pools.size()) {
            const VkDescriptorPoolSize sizes[] = {{VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 4096}, {VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 8192},
                                                  {VK_DESCRIPTOR_TYPE_SAMPLER, 4096}, {VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1024},
                                                  {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 512}};
            VkDescriptorPoolCreateInfo ci{VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
            ci.maxSets = 1024;
            ci.poolSizeCount = 5;
            ci.pPoolSizes = sizes;
            VkDescriptorPool p = VK_NULL_HANDLE;
            if (vk.vkCreateDescriptorPool(device, &ci, nullptr, &p) != VK_SUCCESS) return VK_NULL_HANDLE;
            s.pools.push_back(p);
        }
        VkDescriptorSetAllocateInfo ai{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
        ai.descriptorPool = s.pools[s.poolsUsed];
        ai.descriptorSetCount = 1;
        ai.pSetLayouts = &layout;
        VkDescriptorSet set = VK_NULL_HANDLE;
        VkResult r = vk.vkAllocateDescriptorSets(device, &ai, &set);
        if (r == VK_SUCCESS) return set;
        ++s.poolsUsed;   // this pool is exhausted: move on (the next one is reset with the slot)
        if (s.poolsUsed > 64) return VK_NULL_HANDLE;
    }
}

// ------------------------------------------------------------------------------------------------ memory
uint32_t Device::FindMemoryType(uint32_t bits, VkMemoryPropertyFlags required, VkMemoryPropertyFlags preferred) const {
    uint32_t any = ~0u;
    for (uint32_t i = 0; i < memProps.memoryTypeCount; ++i) {
        if (!(bits & (1u << i))) continue;
        VkMemoryPropertyFlags f = memProps.memoryTypes[i].propertyFlags;
        if ((f & required) != required) continue;
        if ((f & preferred) == preferred) return i;
        if (any == ~0u) any = i;
    }
    return any;
}

MemBlock Device::AllocMemory(const VkMemoryRequirements& req, MemUse use, bool optimalImage) {
    VkMemoryPropertyFlags required = 0, preferred = 0;
    switch (use) {
        case MemUse::DeviceLocal: required = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT; break;
        case MemUse::HostUpload: required = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT; break;
        case MemUse::HostReadback:
            required = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
            preferred = VK_MEMORY_PROPERTY_HOST_CACHED_BIT;
            break;
    }
    uint32_t type = FindMemoryType(req.memoryTypeBits, required, preferred);
    if (type == ~0u && use == MemUse::DeviceLocal) type = FindMemoryType(req.memoryTypeBits, 0, 0);   // integrated GPUs
    if (type == ~0u) return {};
    const bool host = (memProps.memoryTypes[type].propertyFlags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) != 0;
    const uint32_t poolIndex = type * 2 + (optimalImage ? 1u : 0u);
    VkDeviceSize granularity = std::max<VkDeviceSize>(props.limits.bufferImageGranularity, 1);
    VkDeviceSize align = std::max(req.alignment, optimalImage ? granularity : (VkDeviceSize)1);
    VkDeviceSize size = Align(req.size, std::max(align, optimalImage ? granularity : (VkDeviceSize)1));

    std::lock_guard<std::mutex> lock(memMutex_);
    MemBlock m;
    m.type = poolIndex;
    m.size = size;
    if (size > kDedicatedAbove) {
        VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
        ai.allocationSize = size;
        ai.memoryTypeIndex = type;
        if (vk.vkAllocateMemory(device, &ai, nullptr, &m.memory) != VK_SUCCESS) return {};
        allocatedBytes += size;
        if (host) {
            void* p = nullptr;
            vk.vkMapMemory(device, m.memory, 0, VK_WHOLE_SIZE, 0, &p);
            m.mapped = (uint8_t*)p;
        }
        m.block = -1;
        return m;
    }
    Pool& pool = pools_[poolIndex];
    for (size_t bi = 0; bi < pool.blocks.size(); ++bi) {
        Pool::Block& b = pool.blocks[bi];
        for (auto it = b.free.begin(); it != b.free.end(); ++it) {
            VkDeviceSize start = Align(it->first, align);
            if (start + size > it->first + it->second) continue;
            VkDeviceSize blockStart = it->first, blockLen = it->second;
            b.free.erase(it);
            if (start > blockStart) b.free[blockStart] = start - blockStart;
            if (start + size < blockStart + blockLen) b.free[start + size] = blockStart + blockLen - (start + size);
            m.memory = b.memory;
            m.offset = start;
            m.block = (int32_t)bi;
            m.mapped = b.mapped ? b.mapped + start : nullptr;
            return m;
        }
    }
    // A new block.
    Pool::Block nb;
    nb.size = kBlockSize;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.allocationSize = nb.size;
    ai.memoryTypeIndex = type;
    if (vk.vkAllocateMemory(device, &ai, nullptr, &nb.memory) != VK_SUCCESS) return {};
    allocatedBytes += nb.size;
    if (host) {
        void* p = nullptr;
        vk.vkMapMemory(device, nb.memory, 0, VK_WHOLE_SIZE, 0, &p);
        nb.mapped = (uint8_t*)p;
    }
    nb.free[size] = nb.size - size;
    pool.blocks.push_back(std::move(nb));
    Pool::Block& b = pool.blocks.back();
    m.memory = b.memory;
    m.offset = 0;
    m.block = (int32_t)pool.blocks.size() - 1;
    m.mapped = b.mapped;
    m.size = size;
    return m;
}

void Device::FreeMemory(MemBlock& m) {
    if (!m.memory) return;
    std::lock_guard<std::mutex> lock(memMutex_);
    if (m.block < 0) {
        vk.vkFreeMemory(device, m.memory, nullptr);
        allocatedBytes -= m.size;
    } else {
        Pool& pool = pools_[m.type];   // m.type is the pool index (type * 2 + image) for pooled blocks
        Pool::Block& b = pool.blocks[(size_t)m.block];
        VkDeviceSize start = m.offset, len = m.size;
        auto next = b.free.lower_bound(start);
        if (next != b.free.begin()) {
            auto prev = std::prev(next);
            if (prev->first + prev->second == start) { start = prev->first; len += prev->second; b.free.erase(prev); }
        }
        if (next != b.free.end() && start + len == next->first) { len += next->second; b.free.erase(next); }
        b.free[start] = len;
    }
    m = {};
}

bool Device::CreateBuffer(VkDeviceSize size, VkBufferUsageFlags usage, MemUse use, VkBuffer& buffer, MemBlock& mem) {
    VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bi.size = std::max<VkDeviceSize>(size, 4);
    bi.usage = usage;
    bi.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    if (vk.vkCreateBuffer(device, &bi, nullptr, &buffer) != VK_SUCCESS) return false;
    VkMemoryRequirements req{};
    vk.vkGetBufferMemoryRequirements(device, buffer, &req);
    mem = AllocMemory(req, use, false);
    if (!mem) { vk.vkDestroyBuffer(device, buffer, nullptr); buffer = VK_NULL_HANDLE; return false; }
    vk.vkBindBufferMemory(device, buffer, mem.memory, mem.offset);
    return true;
}

// ------------------------------------------------------------------------------------------------ misc
void Device::CreateDummies() {
    auto makeImage = [&](VkImageViewType viewType, uint32_t layers, VkFormat fmt, VkImageUsageFlags usage, VkImageLayout layout) {
        VkImage img = VK_NULL_HANDLE;
        VkImageCreateInfo ii{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
        ii.imageType = VK_IMAGE_TYPE_2D;
        ii.format = fmt;
        ii.extent = {1, 1, 1};
        ii.mipLevels = 1;
        ii.arrayLayers = layers;
        ii.samples = VK_SAMPLE_COUNT_1_BIT;
        ii.tiling = VK_IMAGE_TILING_OPTIMAL;
        ii.usage = usage | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
        ii.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        vk.vkCreateImage(device, &ii, nullptr, &img);
        VkMemoryRequirements req{};
        vk.vkGetImageMemoryRequirements(device, img, &req);
        static std::vector<MemBlock> keep;
        MemBlock mem = AllocMemory(req, MemUse::DeviceLocal, true);
        vk.vkBindImageMemory(device, img, mem.memory, mem.offset);
        keep.push_back(mem);
        VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        vi.image = img;
        vi.viewType = viewType;
        vi.format = fmt;
        vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, layers};
        VkImageView view = VK_NULL_HANDLE;
        vk.vkCreateImageView(device, &vi, nullptr, &view);
        // Opaque white; transitioned once, never written again.
        VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
        b.srcStageMask = VK_PIPELINE_STAGE_2_NONE;
        b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
        b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
        b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        b.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        b.image = img;
        b.subresourceRange = vi.subresourceRange;
        VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
        dep.imageMemoryBarrierCount = 1;
        dep.pImageMemoryBarriers = &b;
        vk.vkCmdPipelineBarrier2(uploadCmd, &dep);
        // Clear through a buffer copy from the dummy buffer (all 0xFF bytes would need a second buffer): use a fill of
        // the ring and copy it in.
        RingAlloc ring = Ring(16 * layers, 16);
        std::memset(ring.ptr, 0xFF, 16 * layers);
        VkBufferImageCopy region{};
        region.bufferOffset = ring.offset;
        region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, layers};
        region.imageExtent = {1, 1, 1};
        if (fmt == VK_FORMAT_R8G8B8A8_UNORM) {
            // Layers are tightly packed: 1 texel (4 bytes) per layer.
            vk.vkCmdCopyBufferToImage(uploadCmd, ring.buffer, img, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);
        }
        b.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
        b.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
        b.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        b.newLayout = layout;
        vk.vkCmdPipelineBarrier2(uploadCmd, &dep);
        return view;
    };
    dummyImage2D = makeImage(VK_IMAGE_VIEW_TYPE_2D, 1, VK_FORMAT_R8G8B8A8_UNORM, VK_IMAGE_USAGE_SAMPLED_BIT, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    dummyImage2DArray = makeImage(VK_IMAGE_VIEW_TYPE_2D_ARRAY, 1, VK_FORMAT_R8G8B8A8_UNORM, VK_IMAGE_USAGE_SAMPLED_BIT, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    dummyStorageImage = makeImage(VK_IMAGE_VIEW_TYPE_2D, 1, VK_FORMAT_R8G8B8A8_UNORM, VK_IMAGE_USAGE_STORAGE_BIT, VK_IMAGE_LAYOUT_GENERAL);

    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    si.maxLod = 1.0f;
    vk.vkCreateSampler(device, &si, nullptr, &dummySampler);

    static MemBlock bufMem;
    CreateBuffer(65536, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                 MemUse::DeviceLocal, dummyBuffer, bufMem);
    vk.vkCmdFillBuffer(uploadCmd, dummyBuffer, 0, 65536, 0);
}

VkSampler Device::Sampler(const D3D11_SAMPLER_DESC& d) {
    static std::unordered_map<std::string, VkSampler> cache;
    static std::mutex mutex;
    std::string key((const char*)&d, sizeof(d));
    std::lock_guard<std::mutex> lock(mutex);
    auto it = cache.find(key);
    if (it != cache.end()) return it->second;

    auto address = [](D3D11_TEXTURE_ADDRESS_MODE m) {
        switch (m) {
            case D3D11_TEXTURE_ADDRESS_MIRROR: return VK_SAMPLER_ADDRESS_MODE_MIRRORED_REPEAT;
            case D3D11_TEXTURE_ADDRESS_CLAMP: return VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
            case D3D11_TEXTURE_ADDRESS_BORDER: return VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
            case D3D11_TEXTURE_ADDRESS_MIRROR_ONCE: return VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
            default: return VK_SAMPLER_ADDRESS_MODE_REPEAT;
        }
    };
    auto compare = [](D3D11_COMPARISON_FUNC f) {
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
    };
    const unsigned f = (unsigned)d.Filter;
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.minFilter = (f & 0x10) ? VK_FILTER_LINEAR : VK_FILTER_NEAREST;
    si.magFilter = (f & 0x04) ? VK_FILTER_LINEAR : VK_FILTER_NEAREST;
    si.mipmapMode = (f & 0x01) ? VK_SAMPLER_MIPMAP_MODE_LINEAR : VK_SAMPLER_MIPMAP_MODE_NEAREST;
    si.addressModeU = address(d.AddressU);
    si.addressModeV = address(d.AddressV);
    si.addressModeW = address(d.AddressW);
    si.mipLodBias = d.MipLODBias;
    const bool aniso = (f & 0x40) != 0 && props.limits.maxSamplerAnisotropy > 1.0f;
    si.anisotropyEnable = aniso ? VK_TRUE : VK_FALSE;
    si.maxAnisotropy = std::min<float>((float)std::max<UINT>(d.MaxAnisotropy, 1), props.limits.maxSamplerAnisotropy);
    si.compareEnable = (f & 0x80) ? VK_TRUE : VK_FALSE;
    si.compareOp = compare(d.ComparisonFunc);
    si.minLod = d.MinLOD;
    si.maxLod = d.MaxLOD > 1000.0f ? VK_LOD_CLAMP_NONE : d.MaxLOD;
    const float* bc = d.BorderColor;
    si.borderColor = (bc[0] + bc[1] + bc[2] > 1.5f) ? VK_BORDER_COLOR_FLOAT_OPAQUE_WHITE
                   : bc[3] > 0.5f                   ? VK_BORDER_COLOR_FLOAT_OPAQUE_BLACK
                                                    : VK_BORDER_COLOR_FLOAT_TRANSPARENT_BLACK;
    VkSampler s = VK_NULL_HANDLE;
    vk.vkCreateSampler(device, &si, nullptr, &s);
    cache[key] = s;
    return s;
}

void Device::Shutdown() {
    if (!device) return;
    vk.vkDeviceWaitIdle(device);
    completedSerial = recordSerial;
    {
        std::lock_guard<std::mutex> lock(graveMutex_);
        for (auto& d : graveyard_) d.fn();
        graveyard_.clear();
    }
    for (Slot& s : slots) {
        for (auto& c : s.chunks) { vk.vkDestroyBuffer(device, c.buffer, nullptr); FreeMemory(c.mem); }
        for (VkDescriptorPool p : s.pools) vk.vkDestroyDescriptorPool(device, p, nullptr);
        vk.vkDestroyFence(device, s.fence, nullptr);
        vk.vkDestroyCommandPool(device, s.pool, nullptr);
    }
    if (queryPool) vk.vkDestroyQueryPool(device, queryPool, nullptr);
    if (pipelineCache) vk.vkDestroyPipelineCache(device, pipelineCache, nullptr);
    for (Pool& p : pools_)
        for (auto& b : p.blocks) vk.vkFreeMemory(device, b.memory, nullptr);
    vk.vkDestroyDevice(device, nullptr);
    device = VK_NULL_HANDLE;
    if (instance) vk.vkDestroyInstance(instance, nullptr);
    instance = VK_NULL_HANDLE;
    ready = false;
}

// ------------------------------------------------------------------------------------------------ formats
VkFormat ToVkFormat(DXGI_FORMAT f, bool depthBind) {
    switch (f) {
        case DXGI_FORMAT_R32G32B32A32_FLOAT: return VK_FORMAT_R32G32B32A32_SFLOAT;
        case DXGI_FORMAT_R32G32B32_FLOAT: return VK_FORMAT_R32G32B32_SFLOAT;
        case DXGI_FORMAT_R16G16B16A16_FLOAT: return VK_FORMAT_R16G16B16A16_SFLOAT;
        case DXGI_FORMAT_R32G32_FLOAT: return VK_FORMAT_R32G32_SFLOAT;
        case DXGI_FORMAT_R8G8B8A8_TYPELESS:
        case DXGI_FORMAT_R8G8B8A8_UNORM: return VK_FORMAT_R8G8B8A8_UNORM;
        case DXGI_FORMAT_R8G8B8A8_UNORM_SRGB: return VK_FORMAT_R8G8B8A8_SRGB;
        case DXGI_FORMAT_R8G8B8A8_UINT: return VK_FORMAT_R8G8B8A8_UINT;
        case DXGI_FORMAT_R32_TYPELESS: return depthBind ? VK_FORMAT_D32_SFLOAT : VK_FORMAT_R32_SFLOAT;
        case DXGI_FORMAT_D32_FLOAT: return VK_FORMAT_D32_SFLOAT;
        case DXGI_FORMAT_R32_FLOAT: return VK_FORMAT_R32_SFLOAT;
        case DXGI_FORMAT_R32_UINT: return VK_FORMAT_R32_UINT;
        case DXGI_FORMAT_BC1_TYPELESS:
        case DXGI_FORMAT_BC1_UNORM: return VK_FORMAT_BC1_RGBA_UNORM_BLOCK;
        case DXGI_FORMAT_BC1_UNORM_SRGB: return VK_FORMAT_BC1_RGBA_SRGB_BLOCK;
        case DXGI_FORMAT_BC3_TYPELESS:
        case DXGI_FORMAT_BC3_UNORM: return VK_FORMAT_BC3_UNORM_BLOCK;
        case DXGI_FORMAT_BC3_UNORM_SRGB: return VK_FORMAT_BC3_SRGB_BLOCK;
        case DXGI_FORMAT_B8G8R8A8_UNORM: return VK_FORMAT_B8G8R8A8_UNORM;
        case DXGI_FORMAT_B8G8R8A8_UNORM_SRGB: return VK_FORMAT_B8G8R8A8_SRGB;
        default: return VK_FORMAT_UNDEFINED;
    }
}

bool IsDepthFormat(VkFormat f) { return f == VK_FORMAT_D32_SFLOAT || f == VK_FORMAT_D16_UNORM || f == VK_FORMAT_D24_UNORM_S8_UINT || f == VK_FORMAT_D32_SFLOAT_S8_UINT; }

bool IsBlockFormat(VkFormat f) {
    return f == VK_FORMAT_BC1_RGBA_UNORM_BLOCK || f == VK_FORMAT_BC1_RGBA_SRGB_BLOCK || f == VK_FORMAT_BC3_UNORM_BLOCK || f == VK_FORMAT_BC3_SRGB_BLOCK;
}

uint32_t FormatBytes(VkFormat f) {
    switch (f) {
        case VK_FORMAT_R32G32B32A32_SFLOAT: return 16;
        case VK_FORMAT_R32G32B32_SFLOAT: return 12;
        case VK_FORMAT_R16G16B16A16_SFLOAT:
        case VK_FORMAT_R32G32_SFLOAT:
        case VK_FORMAT_BC1_RGBA_UNORM_BLOCK:
        case VK_FORMAT_BC1_RGBA_SRGB_BLOCK: return 8;
        case VK_FORMAT_BC3_UNORM_BLOCK:
        case VK_FORMAT_BC3_SRGB_BLOCK: return 16;
        default: return 4;
    }
}

void FormatBlockDim(VkFormat f, uint32_t& w, uint32_t& h) {
    w = h = IsBlockFormat(f) ? 4 : 1;
}

uint32_t RowBytes(VkFormat f, uint32_t width) {
    uint32_t bw, bh;
    FormatBlockDim(f, bw, bh);
    return (width + bw - 1) / bw * FormatBytes(f);
}

// ------------------------------------------------------------------------------------------------ barriers
void TransitionImage(VkCommandBuffer cmd, ImageState& img, uint32_t baseMip, uint32_t mipCount, uint32_t baseLayer, uint32_t layerCount,
                     VkImageLayout layout) {
    std::vector<VkImageMemoryBarrier2> barriers;
    for (uint32_t l = baseLayer; l < baseLayer + layerCount && l < img.layers; ++l) {
        uint32_t m = baseMip;
        const uint32_t mEnd = std::min(baseMip + mipCount, img.mips);
        while (m < mEnd) {
            VkImageLayout old = img.At(m, l);
            uint32_t run = 1;
            while (m + run < mEnd && img.At(m + run, l) == old) ++run;
            if (old != layout) {
                VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
                b.srcStageMask = old == VK_IMAGE_LAYOUT_UNDEFINED ? VK_PIPELINE_STAGE_2_NONE : VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
                b.srcAccessMask = old == VK_IMAGE_LAYOUT_UNDEFINED ? 0 : VK_ACCESS_2_MEMORY_WRITE_BIT;
                b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
                b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
                b.oldLayout = old;
                b.newLayout = layout;
                b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
                b.image = img.image;
                b.subresourceRange = {img.aspect, m, run, l, 1};
                barriers.push_back(b);
                for (uint32_t k = 0; k < run; ++k) img.At(m + k, l) = layout;
            }
            m += run;
        }
    }
    if (barriers.empty()) return;
    VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    dep.imageMemoryBarrierCount = (uint32_t)barriers.size();
    dep.pImageMemoryBarriers = barriers.data();
    vk.vkCmdPipelineBarrier2(cmd, &dep);
}

void GlobalBarrier(VkCommandBuffer cmd) {
    VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
    mb.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    mb.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
    mb.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    mb.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    dep.memoryBarrierCount = 1;
    dep.pMemoryBarriers = &mb;
    vk.vkCmdPipelineBarrier2(cmd, &dep);
}

}  // namespace prism::gpu
