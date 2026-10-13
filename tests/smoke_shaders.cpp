// Custom shader smoke test (FR-GFX-04): .shader assets with properties, includes and keyword variants drawn
// offscreen, property blocks, compile errors with file/line, and compute shaders (buffers, constants, dispatch).
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"
#include "prism/Shader.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static const char* kGlow = R"(Shader "Test/Glow"
Properties {
    _Color ("Tint", Color) = (0.1, 0.1, 0.6, 1)
    _Boost ("Boost", Range(0, 4)) = 1
    _Mask ("Mask", 2D) = "black" {}
}
Cull Off
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#include "Prism.hlsl"
#include "Common.hlsl"
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(PrismAttributes v) {
    V2F o;
    o.pos = PrismObjectToClip(v.positionOS);
    o.uv = TRANSFORM_TEX(v.uv, _Mask);
    return o;
}
float4 frag(V2F i) : SV_Target {
    float3 c = _Color.rgb * _Boost + _Mask.Sample(sampler_Mask, i.uv).rgb;
#ifdef GLOW_ON
    c *= GLOW_FACTOR;
#endif
    return float4(c, 1);
}
ENDHLSL
)";

static const char* kCommon = "#define GLOW_FACTOR 2.0\n#define SCALE_BIAS 1.0\n";

static const char* kCompute = R"(#pragma kernel Scale
#pragma kernel Fill
#include "Common.hlsl"
RWStructuredBuffer<float> data;
StructuredBuffer<float> source;
float scale;
int count;
[numthreads(64, 1, 1)]
void Scale(uint3 id : SV_DispatchThreadID) {
    if ((int)id.x < count) data[id.x] = source[id.x] * scale + SCALE_BIAS;
}
[numthreads(32, 2, 1)]
void Fill(uint3 id : SV_DispatchThreadID) { data[id.y * 32 + id.x] = 7; }
)";

int main() {
    RegisterBuiltinComponents();
    fs::path project = fs::current_path() / "shader_smoke";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets" / "Shaders", ec);
    WriteTextFile(project / "Assets" / "Shaders" / "Glow.shader", kGlow);
    WriteTextFile(project / "Assets" / "Shaders" / "Common.hlsl", kCommon);
    WriteTextFile(project / "Assets" / "Shaders" / "Broken.shader",
                  "Shader \"Test/Broken\"\nHLSLPROGRAM\n#pragma vertex vert\n#pragma fragment frag\n#include \"Prism.hlsl\"\n"
                  "float4 vert(PrismAttributes v) : SV_POSITION { return PrismObjectToClip(v.positionOS); }\n"
                  "float4 frag() : SV_Target { return undefinedThing; }\nENDHLSL\n");
    WriteTextFile(project / "Assets" / "Shaders" / "Math.compute", kCompute);
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    std::string glowRef = db.RefFromPath("Assets/Shaders/Glow.shader");
    CHECK(!glowRef.empty() && db.FindByPath("Assets/Shaders/Math.compute")->type == AssetType::ComputeShader);

    // ---- parsing ----
    auto glow = db.LoadShader(glowRef);
    CHECK(glow && glow->errors.empty());
    if (glow) {
        CHECK(glow->name == "Test/Glow" && glow->properties.size() == 3 && glow->cull == 0);
        CHECK(glow->properties[1].type == ShaderProperty::Range && glow->properties[1].max == 4.0f);
        CHECK(glow->properties[2].type == ShaderProperty::Texture && glow->properties[2].texture == "black");
        CHECK(glow->keywordSets.size() == 1 && glow->Keywords().count("GLOW_ON") == 1);
        CHECK(glow->ResolveKeywords({}).empty() && glow->ResolveKeywords({"GLOW_ON"}).size() == 1);
    }
    // Materials keep shader properties and keywords.
    Material m;
    m.shader = glowRef;
    m.shaderProperties["_Boost"] = 2.0f;
    m.keywords = {"GLOW_ON"};
    WriteTextFile(project / "Assets" / "Glow.mat", m.ToJson().dump(2));
    db.Refresh();
    auto loaded = db.LoadMaterial(db.RefFromPath("Assets/Glow.mat"));
    CHECK(loaded && loaded->shaderProperties.value("_Boost", 0.0f) == 2.0f && loaded->keywords.size() == 1);

    Renderer r;
    if (!r.Init(nullptr, 0, 0)) { std::printf("FAIL renderer init\n"); return 1; }
    CHECK(Renderer::Current() == &r);

    // ---- drawing with variants and property blocks ----
    Scene scene;
    GameObject* cube = scene.Create("Cube");
    auto* mr = static_cast<MeshRenderer*>(cube->AddComponent("MeshRenderer"));
    Material plain;
    plain.shader = glowRef;
    WriteTextFile(project / "Assets" / "Plain.mat", plain.ToJson().dump(2));
    db.Refresh();
    mr->material = db.RefFromPath("Assets/Plain.mat");
    auto rt = r.CreateRenderTarget(64, 64);
    ViewParams vp;
    vp.cameraPos = {0, 0, -3};
    vp.view = Mat4::LookAtLH(vp.cameraPos, {0, 0, 0}, {0, 1, 0});
    vp.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, 1.0f, 0.1f, 100.0f);
    vp.useSkybox = false;
    vp.clearColor = {0, 0, 0, 1};
    auto center = [&]() {
        r.RenderScene(scene, vp, *rt);
        std::vector<uint8_t> px;
        r.ReadbackRGBA(*rt, px);
        size_t i = (32 * 64 + 32) * 4;
        return std::array<int, 3>{px[i], px[i + 1], px[i + 2]};
    };
    auto base = center();
    CHECK(r.ShaderError("Assets/Shaders/Glow.shader").empty());
    CHECK(base[2] > base[0] + 40 && base[2] > 60);   // blue tint
    ShaderGlobals::Keywords().insert("GLOW_ON");      // global keyword: the GLOW_ON variant is brighter
    auto glowing = center();
    CHECK(glowing[2] > base[2] + 20);
    ShaderGlobals::Keywords().clear();
    mr->propertyBlock["_Color"] = Json::array({0.8f, 0.05f, 0.05f, 1.0f});   // per-renderer override
    auto red = center();
    CHECK(red[0] > red[2] + 60);
    mr->propertyBlock = Json::object();
    mr->keywords = {"GLOW_ON"};                       // per-renderer keyword
    auto glowing2 = center();
    CHECK(std::abs(glowing2[2] - glowing[2]) <= 2);
    std::printf("shader colors: base %d,%d,%d glow %d red %d\n", base[0], base[1], base[2], glowing[2], red[0]);

    // A broken shader reports the error with file and line, and the object still renders (with the built-in shader).
    Material broken;
    broken.shader = db.RefFromPath("Assets/Shaders/Broken.shader");
    WriteTextFile(project / "Assets" / "Broken.mat", broken.ToJson().dump(2));
    db.Refresh();
    mr->material = db.RefFromPath("Assets/Broken.mat");
    mr->keywords.clear();
    r.RenderScene(scene, vp, *rt);
    std::string err = r.ShaderError("Assets/Shaders/Broken.shader");
    CHECK(err.find("Broken.shader(7") != std::string::npos && err.find("undefinedThing") != std::string::npos);
    CHECK(r.Stats().drawCalls == 1);

    // ---- compute ----
    std::string cref = db.RefFromPath("Assets/Shaders/Math.compute");
    int scaleK = r.ComputeFindKernel(cref, "Scale"), fillK = r.ComputeFindKernel(cref, "Fill");
    CHECK(scaleK == 0 && fillK == 1 && r.ComputeFindKernel(cref, "Nope") == -1);
    int g[3];
    CHECK(r.ComputeThreadGroupSize(cref, fillK, g) && g[0] == 32 && g[1] == 2 && g[2] == 1);
    const int n = 200;
    int src = r.ComputeCreateBuffer(n, 4), dst = r.ComputeCreateBuffer(n, 4);
    CHECK(src > 0 && dst > 0);
    std::vector<float> in(n), out(n, 0);
    for (int i = 0; i < n; ++i) in[i] = (float)i;
    CHECK(r.ComputeSetData(src, in.data(), n * 4));
    CHECK(!r.ComputeSetData(src, in.data(), (n + 1) * 4));   // does not fit
    float scale = 3.0f;
    int count = n;
    r.ComputeSetValue(cref, "scale", &scale, 4);
    r.ComputeSetValue(cref, "count", &count, 4);
    r.ComputeSetBuffer(cref, scaleK, "source", src);
    r.ComputeSetBuffer(cref, scaleK, "data", dst);
    CHECK(r.ComputeDispatch(cref, scaleK, (n + 63) / 64, 1, 1));
    CHECK(r.ComputeGetData(dst, out.data(), n * 4));
    bool ok = true;
    for (int i = 0; i < n; ++i) if (out[i] != i * 3.0f + 1.0f) ok = false;
    CHECK(ok);
    r.ComputeSetBuffer(cref, fillK, "data", dst);
    CHECK(r.ComputeDispatch(cref, fillK, 1, 1, 1));
    CHECK(r.ComputeGetData(dst, out.data(), n * 4));
    CHECK(out[0] == 7 && out[63] == 7 && out[64] == 64 * 3.0f + 1.0f);
    r.ComputeReleaseBuffer(src);
    CHECK(!r.ComputeDispatch(cref, scaleK, 1, 1, 1));   // released buffer

    r.Shutdown();
    CHECK(Renderer::Current() == nullptr);
    db.SetProjectRoot({});
    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("shader smoke test: OK\n");
    else std::printf("shader smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
