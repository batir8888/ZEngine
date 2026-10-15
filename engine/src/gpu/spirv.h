// Prism Engine (Linux GPU backend) — SPIR-V module reflection and the resource binding convention.
//
// Shaders are HLSL written for D3D11 (separate register spaces b#, t#, s#, u# per stage). They are compiled to
// SPIR-V with DXC using register shifts so every stage/class/register lands on its own Vulkan binding of set 0:
//
//     binding = stage * 128 + classBase + register      (stage: 0 vertex, 1 pixel, 2 compute)
//
// This header holds that arithmetic and a small parser that extracts what the backend needs from a module.
#pragma once

#include <cstdint>
#include <string>
#include <vector>

namespace prism::gpu {

constexpr uint32_t kStageStride = 128;
constexpr uint32_t kCbBase = 0, kSrvBase = 16, kSamplerBase = 64, kUavBase = 96;
constexpr uint32_t kMaxCbSlots = 16, kMaxSrvSlots = 48, kMaxSamplerSlots = 32, kMaxUavSlots = 32;

enum class Stage : uint32_t { Vertex = 0, Pixel = 1, Compute = 2 };
enum class SlotClass : uint32_t { ConstantBuffer, ShaderResource, Sampler, UnorderedAccess };

inline uint32_t BindingFor(Stage stage, SlotClass cls, uint32_t reg) {
    uint32_t base = cls == SlotClass::ConstantBuffer ? kCbBase : cls == SlotClass::ShaderResource ? kSrvBase
                  : cls == SlotClass::Sampler ? kSamplerBase : kUavBase;
    return (uint32_t)stage * kStageStride + base + reg;
}

enum class SpvResource : uint32_t { UniformBuffer, StorageBuffer, SampledImage, StorageImage, Sampler };

struct SpvMember {
    std::string name;
    uint32_t offset = 0;
    uint32_t size = 0;
};

struct SpvBinding {
    uint32_t binding = 0;          // Vulkan binding (set 0)
    SpvResource kind = SpvResource::UniformBuffer;
    SlotClass cls = SlotClass::ConstantBuffer;   // decoded from `binding`
    uint32_t reg = 0;                            // the D3D register index
    std::string name;                            // variable name (the cbuffer / resource name in HLSL)
    uint32_t imageDim = 1;                       // SPIR-V Dim: 0 1D, 1 2D, 2 3D, 3 Cube, 5 Buffer
    bool arrayed = false;
    bool structured = false;                     // storage buffer holding an array of structures
    bool readOnly = false;
    uint32_t blockSize = 0;                      // uniform/storage block: size in bytes of the declared structure
    std::vector<SpvMember> members;
};

struct SpvInput {
    uint32_t location = 0;
    std::string name;       // as declared: "in.var.TEXCOORD0"
    std::string semantic;   // "TEXCOORD"
    uint32_t index = 0;     // 0
};

struct SpvModule {
    Stage stage = Stage::Vertex;
    std::string entry;
    uint32_t localSize[3] = {1, 1, 1};
    std::vector<SpvBinding> bindings;
    std::vector<SpvInput> inputs;       // vertex stage: user inputs (built-ins excluded)
    uint32_t colorOutputs = 0;          // pixel stage: number of SV_Target outputs
};

// Parses `words` (a SPIR-V module). False with `error` set when the module is malformed or not a shader.
bool ParseSpirv(const uint32_t* words, size_t count, SpvModule& out, std::string& error);

}  // namespace prism::gpu
