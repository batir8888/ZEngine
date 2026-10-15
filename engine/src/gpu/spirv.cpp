#include "spirv.h"

#include <algorithm>
#include <cstring>
#include <map>
#include <unordered_map>

namespace prism::gpu {

namespace {

enum Op : uint32_t {
    OpName = 5, OpMemberName = 6, OpEntryPoint = 15, OpExecutionMode = 16,
    OpTypeBool = 20, OpTypeInt = 21, OpTypeFloat = 22, OpTypeVector = 23, OpTypeMatrix = 24, OpTypeImage = 25, OpTypeSampler = 26,
    OpTypeSampledImage = 27, OpTypeArray = 28, OpTypeRuntimeArray = 29, OpTypeStruct = 30, OpTypePointer = 32,
    OpConstant = 43, OpVariable = 59, OpDecorate = 71, OpMemberDecorate = 72,
};
enum Deco : uint32_t {
    DecoBlock = 2, DecoBufferBlock = 3, DecoRowMajor = 4, DecoColMajor = 5, DecoArrayStride = 6, DecoMatrixStride = 7,
    DecoBuiltIn = 11, DecoNonWritable = 24, DecoLocation = 30, DecoBinding = 33, DecoDescriptorSet = 34, DecoOffset = 35,
};
enum StorageClass : uint32_t { ScUniformConstant = 0, ScInput = 1, ScUniform = 2, ScOutput = 3, ScStorageBuffer = 12 };

struct Type {
    uint32_t op = 0;
    uint32_t a = 0, b = 0, c = 0;      // operands by type: see below
    std::vector<uint32_t> members;     // struct member type ids
    // OpTypeInt/Float: a = width. Vector: a = component type, b = count. Matrix: a = column type, b = column count.
    // Array: a = element type, b = length id. RuntimeArray: a = element. Pointer: a = storage class, b = pointee.
    // Image: a = sampled type, b = dim, c = arrayed | sampled << 1.  SampledImage: a = image.
};

struct Var {
    uint32_t type = 0, storage = 0;
};

std::string ReadString(const uint32_t* w, size_t wordsLeft) {
    std::string s;
    for (size_t i = 0; i < wordsLeft; ++i)
        for (int b = 0; b < 4; ++b) {
            char c = (char)((w[i] >> (8 * b)) & 0xFF);
            if (!c) return s;
            s.push_back(c);
        }
    return s;
}

struct Parser {
    std::unordered_map<uint32_t, Type> types;
    std::unordered_map<uint32_t, Var> vars;
    std::unordered_map<uint32_t, uint32_t> constants;
    std::unordered_map<uint32_t, std::string> names;
    std::map<std::pair<uint32_t, uint32_t>, std::string> memberNames;
    std::unordered_map<uint32_t, uint32_t> location, binding, arrayStride;
    std::unordered_map<uint32_t, bool> builtIn, block, bufferBlock, nonWritable;
    std::map<std::pair<uint32_t, uint32_t>, uint32_t> memberOffset, memberMatrixStride;
    std::vector<uint32_t> varOrder;

    uint32_t Scalar(uint32_t id) const {
        auto it = types.find(id);
        return it == types.end() ? 4 : it->second.a / 8;
    }

    // Size in bytes of a type laid out with the decorations (std140-like with the D3D packing DXC applies).
    uint32_t SizeOf(uint32_t id, uint32_t matrixStride = 0) const {
        auto it = types.find(id);
        if (it == types.end()) return 0;
        const Type& t = it->second;
        switch (t.op) {
            case OpTypeInt: case OpTypeFloat: return t.a / 8;
            case OpTypeBool: return 4;
            case OpTypeVector: return Scalar(t.a) * t.b;
            case OpTypeMatrix: {
                uint32_t col = SizeOf(t.a);
                return matrixStride ? (t.b - 1) * matrixStride + col : t.b * col;
            }
            case OpTypeArray: {
                auto s = arrayStride.find(id);
                auto len = constants.find(t.b);
                uint32_t n = len == constants.end() ? 1 : len->second;
                uint32_t elem = SizeOf(t.a, matrixStride);
                if (s != arrayStride.end() && n > 0) return s->second * (n - 1) + elem;
                return elem * n;
            }
            case OpTypeStruct: {
                uint32_t end = 0;
                for (size_t m = 0; m < t.members.size(); ++m) {
                    auto off = memberOffset.find({id, (uint32_t)m});
                    uint32_t o = off == memberOffset.end() ? end : off->second;
                    auto ms = memberMatrixStride.find({id, (uint32_t)m});
                    end = o + SizeOf(t.members[m], ms == memberMatrixStride.end() ? 0 : ms->second);
                }
                return end;
            }
            default: return 0;
        }
    }
};

}  // namespace

bool ParseSpirv(const uint32_t* w, size_t count, SpvModule& out, std::string& error) {
    if (count < 5 || w[0] != 0x07230203u) { error = "not a SPIR-V module"; return false; }
    Parser p;
    bool haveEntry = false;
    uint32_t entryId = 0;
    for (size_t i = 5; i < count;) {
        uint32_t op = w[i] & 0xFFFF, n = w[i] >> 16;
        if (n == 0 || i + n > count) { error = "malformed SPIR-V"; return false; }
        const uint32_t* a = w + i + 1;   // operands
        switch (op) {
            case OpName: p.names[a[0]] = ReadString(a + 1, n - 2); break;
            case OpMemberName: p.memberNames[{a[0], a[1]}] = ReadString(a + 2, n - 3); break;
            case OpEntryPoint:
                if (!haveEntry) {
                    haveEntry = true;
                    uint32_t model = a[0];
                    entryId = a[1];
                    out.entry = ReadString(a + 2, n - 3);
                    out.stage = model == 0 ? Stage::Vertex : model == 4 ? Stage::Pixel : Stage::Compute;
                }
                break;
            case OpExecutionMode:
                if (a[1] == 17 && n >= 6) { out.localSize[0] = a[2]; out.localSize[1] = a[3]; out.localSize[2] = a[4]; }
                break;
            case OpTypeBool: p.types[a[0]] = {OpTypeBool, 4, 0, 0, {}}; break;
            case OpTypeInt: case OpTypeFloat: p.types[a[0]] = {op, a[1], 0, 0, {}}; break;
            case OpTypeVector: p.types[a[0]] = {op, a[1], a[2], 0, {}}; break;
            case OpTypeMatrix: p.types[a[0]] = {op, a[1], a[2], 0, {}}; break;
            case OpTypeImage: p.types[a[0]] = {op, a[1], a[2], (a[4] ? 1u : 0u) | (a[6] << 1), {}}; break;
            case OpTypeSampler: p.types[a[0]] = {op, 0, 0, 0, {}}; break;
            case OpTypeSampledImage: p.types[a[0]] = {op, a[1], 0, 0, {}}; break;
            case OpTypeArray: p.types[a[0]] = {op, a[1], a[2], 0, {}}; break;
            case OpTypeRuntimeArray: p.types[a[0]] = {op, a[1], 0, 0, {}}; break;
            case OpTypeStruct: {
                Type t{op, 0, 0, 0, {}};
                for (uint32_t k = 1; k + 1 <= n - 1; ++k) t.members.push_back(a[k]);
                p.types[a[0]] = std::move(t);
                break;
            }
            case OpTypePointer: p.types[a[0]] = {op, a[1], a[2], 0, {}}; break;
            case OpConstant: p.constants[a[1]] = a[2]; break;
            case OpVariable: p.vars[a[1]] = {a[0], a[2]}; p.varOrder.push_back(a[1]); break;
            case OpDecorate:
                switch (a[1]) {
                    case DecoLocation: p.location[a[0]] = a[2]; break;
                    case DecoBinding: p.binding[a[0]] = a[2]; break;
                    case DecoBuiltIn: p.builtIn[a[0]] = true; break;
                    case DecoBlock: p.block[a[0]] = true; break;
                    case DecoBufferBlock: p.bufferBlock[a[0]] = true; break;
                    case DecoNonWritable: p.nonWritable[a[0]] = true; break;
                    case DecoArrayStride: p.arrayStride[a[0]] = a[2]; break;
                    default: break;
                }
                break;
            case OpMemberDecorate:
                if (a[2] == DecoOffset) p.memberOffset[{a[0], a[1]}] = a[3];
                else if (a[2] == DecoMatrixStride) p.memberMatrixStride[{a[0], a[1]}] = a[3];
                break;
            default: break;
        }
        i += n;
    }
    if (!haveEntry) { error = "no entry point"; return false; }
    (void)entryId;

    auto pointee = [&](uint32_t varType) -> uint32_t {
        auto it = p.types.find(varType);
        return it != p.types.end() && it->second.op == OpTypePointer ? it->second.b : varType;
    };
    // Peels array wrappers (resource arrays are not used with D3D11 registers beyond one element).
    auto base = [&](uint32_t t) {
        for (;;) {
            auto it = p.types.find(t);
            if (it == p.types.end() || it->second.op != OpTypeArray) return t;
            t = it->second.a;
        }
    };

    for (uint32_t id : p.varOrder) {
        const Var& v = p.vars[id];
        if (v.storage == ScInput && out.stage == Stage::Vertex && !p.builtIn.count(id) && p.location.count(id)) {
            SpvInput in;
            in.location = p.location[id];
            auto nm = p.names.find(id);
            in.name = nm == p.names.end() ? "" : nm->second;
            std::string s = in.name;
            if (s.rfind("in.var.", 0) == 0) s = s.substr(7);
            size_t end = s.size();
            while (end > 0 && s[end - 1] >= '0' && s[end - 1] <= '9') --end;
            in.semantic = s.substr(0, end);
            in.index = end < s.size() ? (uint32_t)std::strtoul(s.c_str() + end, nullptr, 10) : 0;
            out.inputs.push_back(std::move(in));
            continue;
        }
        if (v.storage == ScOutput && out.stage == Stage::Pixel && !p.builtIn.count(id) && p.location.count(id)) {
            out.colorOutputs = std::max(out.colorOutputs, p.location[id] + 1);
            continue;
        }
        if (!p.binding.count(id)) continue;
        if (v.storage != ScUniformConstant && v.storage != ScUniform && v.storage != ScStorageBuffer) continue;
        SpvBinding b;
        b.binding = p.binding[id];
        auto nm = p.names.find(id);
        b.name = nm == p.names.end() ? "" : nm->second;
        uint32_t stageIndex = b.binding / kStageStride, within = b.binding % kStageStride;
        (void)stageIndex;
        if (within < kSrvBase) { b.cls = SlotClass::ConstantBuffer; b.reg = within - kCbBase; }
        else if (within < kSamplerBase) { b.cls = SlotClass::ShaderResource; b.reg = within - kSrvBase; }
        else if (within < kUavBase) { b.cls = SlotClass::Sampler; b.reg = within - kSamplerBase; }
        else { b.cls = SlotClass::UnorderedAccess; b.reg = within - kUavBase; }

        uint32_t tid = base(pointee(v.type));
        auto ti = p.types.find(tid);
        if (ti == p.types.end()) continue;
        const Type& t = ti->second;
        if (t.op == OpTypeSampler) {
            b.kind = SpvResource::Sampler;
        } else if (t.op == OpTypeImage) {
            b.imageDim = t.b;
            b.arrayed = (t.c & 1) != 0;
            uint32_t sampled = t.c >> 1;   // 1 sampled, 2 storage
            b.kind = t.b == 5 ? (sampled == 2 ? SpvResource::StorageBuffer : SpvResource::SampledImage)
                              : (sampled == 2 ? SpvResource::StorageImage : SpvResource::SampledImage);
        } else if (t.op == OpTypeStruct) {
            bool storage = v.storage == ScStorageBuffer || p.bufferBlock.count(tid);
            b.kind = storage ? SpvResource::StorageBuffer : SpvResource::UniformBuffer;
            b.readOnly = storage && p.nonWritable.count(tid) != 0;
            for (size_t m = 0; m < t.members.size(); ++m) {
                SpvMember mem;
                auto mn = p.memberNames.find({tid, (uint32_t)m});
                mem.name = mn == p.memberNames.end() ? "" : mn->second;
                auto off = p.memberOffset.find({tid, (uint32_t)m});
                mem.offset = off == p.memberOffset.end() ? 0 : off->second;
                auto ms = p.memberMatrixStride.find({tid, (uint32_t)m});
                mem.size = p.SizeOf(t.members[m], ms == p.memberMatrixStride.end() ? 0 : ms->second);
                // A runtime array has no size: a structured buffer's element is its stride.
                auto rt = p.types.find(t.members[m]);
                if (rt != p.types.end() && rt->second.op == OpTypeRuntimeArray) {
                    b.structured = true;
                    auto st = p.arrayStride.find(t.members[m]);
                    b.blockSize = st == p.arrayStride.end() ? p.SizeOf(rt->second.a) : st->second;
                }
                b.members.push_back(std::move(mem));
            }
            if (!b.structured) b.blockSize = (p.SizeOf(tid) + 15) & ~15u;
        } else {
            continue;
        }
        out.bindings.push_back(std::move(b));
    }
    return true;
}

}  // namespace prism::gpu
