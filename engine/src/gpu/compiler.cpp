// Prism Engine (Linux GPU backend) — D3DCompile / D3DReflect on top of DXC (HLSL -> SPIR-V).
//
// The HLSL stays the engine's single shader language. `dxc` (Microsoft's open-source compiler) is run as a
// process: it is looked up through PRISM_DXC, next to the executable (dxc/bin/dxc, dxc/dxc), then on PATH.
#include <atomic>
#include <fstream>
#include <mutex>

#include "d3d_shim.h"
#include "prism/Core.h"
#include "prism/Os.h"
#include "prism/Vcs.h"
#include "spirv.h"

namespace {

using prism::fs::path;

class Blob final : public ID3DBlob {
public:
    // `reported` is the size GetBufferSize returns when the allocation holds more (text blobs keep a NUL after it).
    explicit Blob(size_t size, size_t reported = ~size_t(0)) : data_(size), reported_(reported == ~size_t(0) ? size : reported) {}
    HRESULT QueryInterface(REFIID, void** out) override { *out = nullptr; return E_NOINTERFACE; }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    void* GetBufferPointer() override { return data_.data(); }
    SIZE_T GetBufferSize() override { return reported_; }
    std::vector<uint8_t>& Data() { return data_; }

private:
    ~Blob() = default;
    std::atomic<int> refs_{1};
    std::vector<uint8_t> data_;
    size_t reported_;
};

HRESULT MakeTextBlob(const std::string& text, ID3DBlob** out) {
    if (!out) return S_OK;
    auto* b = new Blob(text.size() + 1, text.size());
    std::memcpy(b->Data().data(), text.data(), text.size());
    b->Data()[text.size()] = 0;
    *out = b;
    return S_OK;
}

path FindDxc() {
    static const path found = [] {
        std::string env = prism::os::GetEnv("PRISM_DXC");
        std::error_code ec;
        if (!env.empty() && prism::fs::exists(env, ec)) return path(env);
        path exeDir = prism::os::ExecutablePath().parent_path();
        for (const path& p : {exeDir / "dxc" / "bin" / "dxc", exeDir / "dxc" / "dxc", exeDir / "dxc"})
            if (prism::fs::is_regular_file(p, ec)) return p;
        for (const char* p : {"/usr/bin/dxc", "/usr/local/bin/dxc", "/opt/dxc/bin/dxc"})
            if (prism::fs::is_regular_file(p, ec)) return path(p);
        return path("dxc");   // PATH lookup
    }();
    return found;
}

// Replaces #include "x" / <x> lines with the text the include handler returns (recursively), keeping line numbers
// meaningful with #line directives. The handler's `parent` argument is the buffer of the including file.
bool Expand(const std::string& text, const std::string& name, const void* parentData, ID3DInclude* inc, int depth, std::string& out,
            std::string& error) {
    if (depth > 24) { error = name + ": #include nested too deeply"; return false; }
    size_t pos = 0;
    int line = 1;
    while (pos <= text.size()) {
        size_t end = text.find('\n', pos);
        if (end == std::string::npos) end = text.size();
        std::string_view ln(text.data() + pos, end - pos);
        size_t i = 0;
        while (i < ln.size() && (ln[i] == ' ' || ln[i] == '\t')) ++i;
        bool handled = false;
        if (inc && ln.substr(i, 8) == "#include") {
            size_t j = i + 8;
            while (j < ln.size() && (ln[j] == ' ' || ln[j] == '\t')) ++j;
            if (j < ln.size() && (ln[j] == '"' || ln[j] == '<')) {
                char close = ln[j] == '"' ? '"' : '>';
                size_t k = ln.find(close, j + 1);
                if (k != std::string_view::npos) {
                    std::string incName(ln.substr(j + 1, k - j - 1));
                    LPCVOID data = nullptr;
                    UINT bytes = 0;
                    if (FAILED(inc->Open(ln[j] == '"' ? D3D_INCLUDE_LOCAL : D3D_INCLUDE_SYSTEM, incName.c_str(), parentData, &data, &bytes))) {
                        error = name + "(" + std::to_string(line) + "): cannot open include file '" + incName + "'";
                        return false;
                    }
                    std::string sub((const char*)data, bytes);
                    out += "#line 1 \"" + incName + "\"\n";
                    bool ok = Expand(sub, incName, data, inc, depth + 1, out, error);
                    inc->Close(data);
                    if (!ok) return false;
                    out += "\n#line " + std::to_string(line + 1) + " \"" + name + "\"\n";
                    handled = true;
                }
            }
        }
        if (!handled) { out.append(text, pos, end - pos); out += '\n'; }
        ++line;
        if (end >= text.size()) break;
        pos = end + 1;
    }
    return true;
}

bool ProfileFor(const std::string& target, std::string& profile) {
    // vs_5_0 -> vs_6_0: DXC does not take shader models below 6.0.
    if (target.size() < 4 || target[2] != '_') return false;
    std::string kind = target.substr(0, 2);
    if (kind != "vs" && kind != "ps" && kind != "cs") return false;
    profile = kind + "_6_0";
    return true;
}

}  // namespace

HRESULT D3DCreateBlob(SIZE_T size, ID3DBlob** blob) {
    if (!blob) return E_INVALIDARG;
    *blob = new Blob(size);
    return S_OK;
}

HRESULT D3DPreprocess(LPCVOID source, SIZE_T size, LPCSTR sourceName, const D3D_SHADER_MACRO* defines, ID3DInclude* include, ID3DBlob** code,
                      ID3DBlob** errors) {
    std::string src((const char*)source, size), out, error;
    std::string name = sourceName ? sourceName : "shader.hlsl";
    if (!Expand(src, name, nullptr, include, 0, out, error)) {
        if (errors) MakeTextBlob(error, errors);
        return E_FAIL;
    }
    // The macro set is part of the preprocessed identity (it feeds the shader cache key).
    for (const D3D_SHADER_MACRO* m = defines; m && m->Name; ++m) out += std::string("\n// define ") + m->Name + "=" + (m->Definition ? m->Definition : "") + "\n";
    return MakeTextBlob(out, code);
}

HRESULT D3DCompile(LPCVOID source, SIZE_T size, LPCSTR sourceName, const D3D_SHADER_MACRO* defines, ID3DInclude* include, LPCSTR entry, LPCSTR target,
                   UINT flags1, UINT, ID3DBlob** code, ID3DBlob** errors) {
    using namespace prism;
    std::string profile;
    if (!ProfileFor(target ? target : "", profile)) {
        if (errors) MakeTextBlob(std::string("unsupported shader target '") + (target ? target : "") + "'", errors);
        return E_FAIL;
    }
    std::string src((const char*)source, size), expanded, error;
    std::string name = sourceName ? sourceName : "shader.hlsl";
    expanded = "#line 1 \"" + name + "\"\n";
    if (!Expand(src, name, nullptr, include, 0, expanded, error)) {
        if (errors) MakeTextBlob(error, errors);
        return E_FAIL;
    }

    static std::atomic<int> counter{0};
    std::error_code ec;
    path dir = fs::temp_directory_path(ec) / ("prism-dxc-" + std::to_string(os::ProcessId()));
    fs::create_directories(dir, ec);
    path hlsl = dir / ("s" + std::to_string(counter++) + ".hlsl");
    path spv = hlsl;
    spv.replace_extension(".spv");
    {
        std::ofstream f(hlsl, std::ios::binary);
        f.write(expanded.data(), (std::streamsize)expanded.size());
    }

    const uint32_t stage = profile[0] == 'v' ? 0u : profile[0] == 'p' ? 1u : 2u;
    const uint32_t base = stage * gpu::kStageStride;
    std::vector<std::string> args = {
        "-spirv", "-T", profile, "-E", entry ? entry : "main",
        "-fspv-target-env=vulkan1.1", "-fvk-use-dx-layout", "-HV", "2018",
        "-fvk-b-shift", std::to_string(base + gpu::kCbBase), "0",
        "-fvk-t-shift", std::to_string(base + gpu::kSrvBase), "0",
        "-fvk-s-shift", std::to_string(base + gpu::kSamplerBase), "0",
        "-fvk-u-shift", std::to_string(base + gpu::kUavBase), "0",
        "-fvk-bind-globals", std::to_string(base + gpu::kCbBase + gpu::kMaxCbSlots - 1), "0",
        (flags1 & D3DCOMPILE_OPTIMIZATION_LEVEL3) ? "-O3" : "-O1",
        "-Wno-conversion", "-no-warnings",
        "-Fo", spv.string(),
    };
    for (const D3D_SHADER_MACRO* m = defines; m && m->Name; ++m) args.push_back(std::string("-D") + m->Name + "=" + (m->Definition ? m->Definition : "1"));
    args.push_back(hlsl.string());

    VcsResult r = RunProcess(FindDxc().string(), args, {}, 120000);
    std::vector<uint8_t> bytes;
    bool ok = r.ok && ReadBinaryFile(spv, bytes) && bytes.size() >= 20;
    fs::remove(hlsl, ec);
    fs::remove(spv, ec);
    if (!ok) {
        std::string msg = r.output.empty() ? "dxc failed (is the DirectX Shader Compiler installed? set PRISM_DXC)" : r.output;
        if (errors) MakeTextBlob(msg, errors);
        return E_FAIL;
    }
    auto* b = new Blob(bytes.size());
    std::memcpy(b->Data().data(), bytes.data(), bytes.size());
    if (code) *code = b; else b->Release();
    return S_OK;
}

// ------------------------------------------------------------------------------------------------ reflection
namespace {

class Reflection final : public ID3D11ShaderReflection {
public:
    struct Var final : ID3D11ShaderReflectionVariable {
        std::string name;
        uint32_t offset = 0, size = 0;
        HRESULT GetDesc(D3D11_SHADER_VARIABLE_DESC* d) override {
            d->Name = name.c_str();
            d->StartOffset = offset;
            d->Size = size;
            return S_OK;
        }
    };
    struct Cb final : ID3D11ShaderReflectionConstantBuffer {
        std::string name;
        uint32_t size = 0;
        std::vector<Var> vars;
        HRESULT GetDesc(D3D11_SHADER_BUFFER_DESC* d) override {
            d->Name = name.c_str();
            d->Variables = (UINT)vars.size();
            d->Size = size;
            return S_OK;
        }
        ID3D11ShaderReflectionVariable* GetVariableByIndex(UINT i) override { return i < vars.size() ? &vars[i] : nullptr; }
    };

    explicit Reflection(prism::gpu::SpvModule m) : module_(std::move(m)) {
        for (auto& b : module_.bindings) {
            if (b.kind != prism::gpu::SpvResource::UniformBuffer) continue;
            Cb cb;
            cb.name = b.name;
            cb.size = b.blockSize;
            for (auto& mem : b.members) {
                Var v;
                v.name = mem.name;
                v.offset = mem.offset;
                v.size = mem.size;
                cb.vars.push_back(std::move(v));
            }
            cbs_.push_back(std::move(cb));
        }
    }
    HRESULT QueryInterface(REFIID, void** out) override { *out = nullptr; return E_NOINTERFACE; }
    ULONG AddRef() override { return (ULONG)++refs_; }
    ULONG Release() override {
        ULONG r = (ULONG)--refs_;
        if (r == 0) delete this;
        return r;
    }
    HRESULT GetDesc(D3D11_SHADER_DESC* d) override {
        d->ConstantBuffers = (UINT)cbs_.size();
        d->BoundResources = (UINT)module_.bindings.size();
        return S_OK;
    }
    HRESULT GetResourceBindingDesc(UINT index, D3D11_SHADER_INPUT_BIND_DESC* d) override {
        using namespace prism::gpu;
        if (index >= module_.bindings.size()) return E_INVALIDARG;
        const SpvBinding& b = module_.bindings[index];
        d->Name = b.name.c_str();
        d->BindPoint = b.reg;
        d->BindCount = 1;
        switch (b.kind) {
            case SpvResource::UniformBuffer: d->Type = D3D_SIT_CBUFFER; break;
            case SpvResource::Sampler: d->Type = D3D_SIT_SAMPLER; break;
            case SpvResource::SampledImage: d->Type = D3D_SIT_TEXTURE; break;
            case SpvResource::StorageImage: d->Type = D3D_SIT_UAV_RWTYPED; break;
            case SpvResource::StorageBuffer:
                if (b.cls == SlotClass::UnorderedAccess) d->Type = b.structured ? D3D_SIT_UAV_RWSTRUCTURED : D3D_SIT_UAV_RWBYTEADDRESS;
                else d->Type = b.structured ? D3D_SIT_STRUCTURED : D3D_SIT_BYTEADDRESS;
                break;
        }
        return S_OK;
    }
    ID3D11ShaderReflectionConstantBuffer* GetConstantBufferByName(LPCSTR name) override {
        for (auto& c : cbs_)
            if (c.name == name) return &c;
        return nullptr;
    }
    UINT GetThreadGroupSize(UINT* x, UINT* y, UINT* z) override {
        if (x) *x = module_.localSize[0];
        if (y) *y = module_.localSize[1];
        if (z) *z = module_.localSize[2];
        return module_.localSize[0] * module_.localSize[1] * module_.localSize[2];
    }

private:
    ~Reflection() = default;
    std::atomic<int> refs_{1};
    prism::gpu::SpvModule module_;
    std::vector<Cb> cbs_;
};

}  // namespace

HRESULT D3DReflect(LPCVOID bytecode, SIZE_T size, REFIID iid, void** reflector) {
    if (!reflector || iid != __uuidof(ID3D11ShaderReflection)) return E_INVALIDARG;
    prism::gpu::SpvModule m;
    std::string err;
    if (!prism::gpu::ParseSpirv((const uint32_t*)bytecode, size / 4, m, err)) return E_FAIL;
    *reflector = new Reflection(std::move(m));
    return S_OK;
}
