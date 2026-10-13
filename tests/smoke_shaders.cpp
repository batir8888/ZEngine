// Custom shader smoke test (FR-GFX-04): .shader assets with properties, includes and keyword variants drawn
// offscreen, property blocks, compile errors with file/line, and compute shaders (buffers, constants, dispatch).
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"
#include "prism/Shader.h"
#include "prism/ShaderGraph.h"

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

    // ---- shader graphs (FR-GFX-06) ----
    {
        // Sub graph: Out = Amount * noise (noise is 0..1; Amount defaults to 0.5).
        ShaderGraph sub = ShaderGraph::NewGraph(true);
        sub.properties.push_back({"Amount", "Amount", ShaderProperty::Float, {0.5f, 0, 0, 0}});
        int outN = sub.nodes[0].id;
        sub.Find(outN)->params["outputs"] = Json::array({Json::object({{"name", "Out"}, {"dims", 1}})});
        int amt = sub.AddNode("Property", 0, 0);
        sub.Find(amt)->params["property"] = "Amount";
        int noise = sub.AddNode("Simple Noise", 0, 100);
        int smul = sub.AddNode("Multiply", 200, 0);
        CHECK(sub.Connect(amt, 0, smul, 0) && sub.Connect(noise, 0, smul, 1) && sub.Connect(smul, 0, outN, 0));
        WriteTextFile(project / "Assets" / "Shaders" / "Grain.shadersubgraph", sub.ToJson().dump(2));
        db.Refresh();
        std::string subRef = db.RefFromPath("Assets/Shaders/Grain.shadersubgraph");

        ShaderGraph g = ShaderGraph::NewGraph(false);
        g.target = "Unlit";
        g.properties.push_back({"_Tint", "Tint", ShaderProperty::Color, {0.1f, 0.1f, 0.7f, 1}});
        g.keywords.push_back({"BOOST_ON", false});
        int master = g.nodes[0].id;
        int tint = g.AddNode("Property", 0, 0);
        g.Find(tint)->params["property"] = "_Tint";
        int cf = g.AddNode("Custom Function", 100, 0);
        g.Find(cf)->params = Json::object({{"function", "PassThrough"}, {"body", "Out = In.xyz;"},
                                           {"inputs", Json::array({Json::object({{"name", "In"}, {"dims", 4}})})},
                                           {"outputs", Json::array({Json::object({{"name", "Out"}, {"dims", 3}})})}});
        int kw = g.AddNode("Keyword", 100, 100);
        g.Find(kw)->params = Json::object({{"keyword", "BOOST_ON"}, {"in.On", Json::array({2.0f})}, {"in.Off", Json::array({1.0f})}});
        int mul = g.AddNode("Multiply", 200, 0);
        int sg = g.AddNode("SubGraph", 200, 100);
        g.Find(sg)->params = Json::object({{"asset", subRef}, {"in.Amount", Json::array({0.0f})}});
        int add = g.AddNode("Add", 300, 0);
        CHECK(g.Connect(tint, 0, cf, 0));
        CHECK(g.Connect(cf, 0, mul, 0) && g.Connect(kw, 0, mul, 1));
        CHECK(g.Connect(mul, 0, add, 0) && g.Connect(sg, 0, add, 1));
        CHECK(g.Connect(add, 0, master, 0));
        CHECK(!g.Connect(master, 0, tint, 0));   // master has no outputs
        CHECK(!g.Connect(add, 0, mul, 0));       // would make a cycle
        int texProp = g.AddNode("Sample Texture 2D", 0, 300);
        CHECK(!g.Connect(tint, 0, texProp, 0));  // a color is not a texture
        g.RemoveNode(texProp);
        CHECK(g.Inputs(*g.Find(sg)).size() == 1 && g.Outputs(*g.Find(sg)).size() == 1);

        ShaderGraphOutput gen = GenerateShader(g, "Test/Graph", "Assets/Shaders/Graph.shadergraph");
        for (auto& e : gen.errors) std::printf("graph error: %s\n", e.c_str());
        CHECK(gen.errors.empty() && gen.shaderText.find("multi_compile _ BOOST_ON") != std::string::npos);
        WriteTextFile(project / "Assets" / "Shaders" / "Graph.shadergraph", g.ToJson().dump(2));
        db.Refresh();
        std::string graphRef = db.RefFromPath("Assets/Shaders/Graph.shadergraph");
        auto gs = db.LoadShader(graphRef);
        CHECK(gs && gs->errors.empty() && gs->properties.size() == 1 && gs->Keywords().count("BOOST_ON"));
        ShaderGraph back;
        CHECK(ShaderGraph::FromJson(g.ToJson(), back) && back.nodes.size() == g.nodes.size() && back.edges.size() == g.edges.size());

        Material gm;
        gm.shader = graphRef;
        WriteTextFile(project / "Assets" / "Graph.mat", gm.ToJson().dump(2));
        db.Refresh();
        mr->material = db.RefFromPath("Assets/Graph.mat");
        mr->keywords.clear();
        mr->propertyBlock = Json::object();
        auto plainG = center();
        std::string gerr = r.ShaderError("Assets/Shaders/Graph.shadergraph");
        if (!gerr.empty()) std::printf("%s\n%s\n", gerr.c_str(), gs ? gs->source.c_str() : "");
        CHECK(gerr.empty());
        CHECK(plainG[2] > plainG[0] + 40);
        mr->keywords = {"BOOST_ON"};
        auto boosted = center();
        CHECK(boosted[2] > plainG[2] + 20);
        mr->keywords.clear();
        std::printf("graph colors: %d,%d,%d boosted %d\n", plainG[0], plainG[1], plainG[2], boosted[2]);

        // The sub graph's own amount (0.5 x noise) brightens the result when the node no longer overrides it.
        g.Find(sg)->params.erase("in.Amount");
        WriteTextFile(project / "Assets" / "Shaders" / "Graph.shadergraph", g.ToJson().dump(2));
        auto noisy = center();
        CHECK(noisy[0] > plainG[0] + 10);

        // Lit target and node previews compile too.
        g.target = "Lit";
        g.Find(master)->params = Json::object();
        auto lit = GenerateShader(g, "Test/Lit", "Assets/Shaders/Lit.shadergraph");
        WriteTextFile(project / "Assets" / "Shaders" / "LitGen.shader", lit.shaderText);
        auto prev = GenerateShader(g, "Test/Preview", "Assets/Shaders/Graph.shadergraph", mul, 0);
        CHECK(prev.errors.empty());
        WriteTextFile(project / "Assets" / "Shaders" / "PreviewGen.shader", prev.shaderText);
        db.Refresh();
        for (const char* f : {"Assets/Shaders/LitGen.shader", "Assets/Shaders/PreviewGen.shader"}) {
            Material pm;
            pm.shader = db.RefFromPath(f);
            WriteTextFile(project / "Assets" / "P.mat", pm.ToJson().dump(2));
            db.Refresh();
            mr->material = db.RefFromPath("Assets/P.mat");
            center();
            std::string e = r.ShaderError(f);
            if (!e.empty()) std::printf("%s: %s\n", f, e.c_str());
            CHECK(e.empty());
        }
        CHECK(ShaderGraphNodeTypes().size() > 50);
    }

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
