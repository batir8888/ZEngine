// Benchmark project generator: writes a Prism project with stress scenes for the player and editor benchmarks.
//
//   prism_bench_gen <projectDir>
//
// Scenes (Assets/Scenes):
//   Meshes5k   5000 mesh renderers, 20 materials (standard, transparent, custom shader, shader graph), 1 directional
//              and 8 point lights with shadows
//   Scripts2k  1000 objects moved by a C# Update + 1000 objects with an empty Update
//   Skinned50  50 animated skinned characters (16-bone chain each)
//   Physics500 500 dynamic rigidbodies falling onto a ground box
//   TwoD       256x256 tilemap, 2000 sprites in 4 sorting layers, 10 particle systems
//   UIHeavy    a canvas with 500 UI elements
//   BigWorld   20000 static meshes over 2 km (32 mesh/material pairs), a directional light with shadows
//   Textures100  100 cubes, each with its own 1024x1024 PNG (texture loading, first frame, memory)
//   Anim200    200 animators: transform and non-transform curves, an animation event per cycle
//   Physics2D500  500 dynamic 2D bodies falling onto a ground
//   EditorScripts 300 [ExecuteAlways] scripts with OnDrawGizmos and a custom editor, one logging every frame
//                 (editor benchmark)
// The project is deterministic: the same scenes (and object ids) are generated on every run.
#include <cstdio>
#include <cstring>

#include "prism/Os.h"

#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Engine.h"
#include "prism/ImageIO.h"
#include "prism/Model.h"
#include "prism/Physics2D.h"
#include "prism/SceneSerializer.h"
#include "prism/ShaderGraph.h"
#include "prism/Tilemap.h"
#include "prism/UI.h"

using namespace prism;

namespace {

fs::path g_root;

std::string Ref(const std::string& path) { return AssetDatabase::Get().RefFromPath(path); }

bool SaveScene(Scene& scene, const std::string& name) {
    scene.name = name;
    std::string rel = "Assets/Scenes/" + name + ".scene";
    scene.path = rel;
    bool ok = WriteTextFile(g_root / fs::path(rel), SceneSerializer::Save(scene).dump(1) + "\n");
    std::printf("  %-12s %6zu objects%s\n", name.c_str(), scene.Objects().size(), ok ? "" : "  (write failed)");
    return ok;
}

Camera* AddCamera(Scene& scene, Vec3 pos, Vec3 target) {
    GameObject* go = scene.Create("Main Camera");
    go->tag = "MainCamera";
    go->transform->localPosition = pos;
    Vec3 d = Normalize(target - pos);
    float yaw = std::atan2(d.x, d.z) * kRad2Deg;
    float pitch = -std::asin(std::clamp(d.y, -1.0f, 1.0f)) * kRad2Deg;
    go->transform->localRotation = Quat::Euler({pitch, yaw, 0});
    auto* cam = static_cast<Camera*>(go->AddComponent("Camera"));
    cam->farClip = 500;
    go->AddComponent("AudioListener");
    return cam;
}

void AddSun(Scene& scene, bool shadows = true) {
    GameObject* go = scene.Create("Directional Light");
    go->transform->localRotation = Quat::Euler({50, -30, 0});
    auto* l = static_cast<Light*>(go->AddComponent("Light"));
    l->type = (int)LightType::Directional;
    l->shadows = shadows;
}

// ---- assets -----------------------------------------------------------------------------------------------------
const char* kGlowShader = R"(Shader "Bench/Glow"
Properties {
    _Color ("Tint", Color) = (0.2, 0.5, 0.9, 1)
    _Boost ("Boost", Range(0, 4)) = 1.5
    _Mask ("Mask", 2D) = "black" {}
}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile _ GLOW_ON
#include "Prism.hlsl"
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
    c *= 2.0;
#endif
    return float4(c, 1);
}
ENDHLSL
)";

const char* kMoverCs = R"(using PrismEngine;

public class BenchMover : MonoBehaviour
{
    public float speed = 45f;
    Vector3 start;

    void Start() { start = transform.position; }

    void Update()
    {
        transform.Rotate(0, speed * Time.deltaTime, 0);
        var p = start;
        p.y += Mathf.Sin(Time.time * 2f + start.x * 0.3f) * 0.5f;
        transform.position = p;
    }
}
)";

const char* kEmptyCs = R"(using PrismEngine;

public class BenchEmpty : MonoBehaviour
{
    void Update() { }
}
)";

// Animation events land here (Anim200).
const char* kStepCs = R"(using PrismEngine;

public class BenchStep : MonoBehaviour
{
    public int steps;
    void OnStep(float strength) { steps++; }
}
)";

// Edit-mode script with gizmos (EditorScripts) and its custom inspector.
const char* kGizmoCs = R"(using PrismEngine;

[ExecuteAlways]
public class BenchGizmo : MonoBehaviour
{
    public float size = 1f;
    public Color tint = Color.cyan;
    void Update() { transform.Rotate(0, 30f * Time.deltaTime, 0); }
    void OnDrawGizmos() { Gizmos.color = tint; Gizmos.DrawWireCube(transform.position, Vector3.one * size); }
    void OnDrawGizmosSelected() { Gizmos.DrawWireSphere(transform.position, size); }
}
)";

const char* kLoggerCs = R"(using PrismEngine;

[ExecuteAlways]
public class BenchLogEveryFrame : MonoBehaviour
{
    int n;
    void Update() { Debug.Log("frame " + n++); }
}
)";

const char* kGizmoEditorCs = R"(using PrismEngine;
using PrismEditor;

[CustomEditor(typeof(BenchGizmo))]
public class BenchGizmoEditor : Editor
{
    public override void OnInspectorGUI()
    {
        serializedObject.Update();
        EditorGUILayout.LabelField("Bench gizmo");
        DrawDefaultInspector();
        serializedObject.ApplyModifiedProperties();
    }
}
)";

void WriteTexture(const std::string& rel, int w, int h, int cells) {
    std::vector<uint8_t> px((size_t)w * h * 4);
    for (int y = 0; y < h; ++y)
        for (int x = 0; x < w; ++x) {
            int cell = x * cells / w;
            bool check = ((x / 4) + (y / 4)) & 1;
            uint8_t* p = &px[((size_t)y * w + x) * 4];
            p[0] = (uint8_t)(60 + cell * 50 + (check ? 30 : 0));
            p[1] = (uint8_t)(120 + (check ? 40 : 0));
            p[2] = (uint8_t)(200 - cell * 40);
            p[3] = 255;
        }
    SavePng(g_root / fs::path(rel), w, h, px.data());
}

// A distinct, smoothly varying 1024x1024 image per index (photo-like enough that PNG does not shrink it to nothing).
void WriteNoiseTexture(const std::string& rel, int index, int size) {
    std::vector<uint8_t> px((size_t)size * size * 4);
    uint32_t seed = 2166136261u ^ (uint32_t)index * 16777619u;
    for (int y = 0; y < size; ++y)
        for (int x = 0; x < size; ++x) {
            uint32_t hsh = (uint32_t)(x * 73856093) ^ (uint32_t)(y * 19349663) ^ seed;
            hsh = (hsh ^ (hsh >> 13)) * 1274126177u;
            int n = (int)(hsh >> 28);   // 0..15 grain
            float fx = (float)x / size, fy = (float)y / size;
            uint8_t* p = &px[((size_t)y * size + x) * 4];
            p[0] = (uint8_t)std::clamp((int)(128 + 100 * std::sin(fx * 9.0f + index)) + n, 0, 255);
            p[1] = (uint8_t)std::clamp((int)(128 + 100 * std::sin(fy * 7.0f + index * 0.7f)) + n, 0, 255);
            p[2] = (uint8_t)std::clamp((int)(128 + 100 * std::cos((fx + fy) * 5.0f + index * 1.3f)) + n, 0, 255);
            p[3] = 255;
        }
    SavePng(g_root / fs::path(rel), size, size, px.data());
}

struct Assets {
    std::vector<std::string> materials;   // 20
    std::string skinnedModel;
    std::vector<std::string> tiles;
    std::string sprite;
    std::vector<std::string> texturedMaterials;   // Textures100: one material per texture
    std::string bobController;                    // Anim200
};

constexpr int kTextureCount = 100, kTextureSize = 1024;

std::string Base64(const std::vector<uint8_t>& d) {
    static const char* t = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    for (size_t i = 0; i < d.size(); i += 3) {
        uint32_t v = (uint32_t)d[i] << 16;
        if (i + 1 < d.size()) v |= (uint32_t)d[i + 1] << 8;
        if (i + 2 < d.size()) v |= d[i + 2];
        out += t[(v >> 18) & 63];
        out += t[(v >> 12) & 63];
        out += i + 1 < d.size() ? t[(v >> 6) & 63] : '=';
        out += i + 2 < d.size() ? t[v & 63] : '=';
    }
    return out;
}

// A tube skinned to a chain of `kJoints` bones that waves back and forth (rigid skinning, one ring per bone).
std::string BuildSkinnedGltf() {
    constexpr int kJoints = 16, kRing = 8;
    constexpr float kSeg = 0.25f, kRadius = 0.15f;
    std::vector<uint8_t> buf;
    auto putF = [&](float f) { uint8_t b[4]; std::memcpy(b, &f, 4); buf.insert(buf.end(), b, b + 4); };
    auto putU16 = [&](uint16_t v) { buf.push_back((uint8_t)(v & 0xFF)); buf.push_back((uint8_t)(v >> 8)); };
    auto align4 = [&] { while (buf.size() % 4) buf.push_back(0); };
    struct View { size_t off, len; };
    std::vector<View> views;
    auto begin = [&] { align4(); return buf.size(); };
    auto end = [&](size_t o) { views.push_back({o, buf.size() - o}); };
    const int rings = kJoints + 1, verts = rings * kRing;

    size_t o = begin();   // 0 positions
    for (int r = 0; r < rings; ++r)
        for (int k = 0; k < kRing; ++k) {
            float a = (float)k / kRing * 2.0f * kPi;
            putF(std::cos(a) * kRadius); putF(r * kSeg); putF(std::sin(a) * kRadius);
        }
    end(o);
    o = begin();          // 1 normals
    for (int r = 0; r < rings; ++r)
        for (int k = 0; k < kRing; ++k) {
            float a = (float)k / kRing * 2.0f * kPi;
            putF(std::cos(a)); putF(0); putF(std::sin(a));
        }
    end(o);
    o = begin();          // 2 indices
    int indexCount = 0;
    for (int r = 0; r < kJoints; ++r)
        for (int k = 0; k < kRing; ++k) {
            uint16_t a = (uint16_t)(r * kRing + k), b = (uint16_t)(r * kRing + (k + 1) % kRing);
            uint16_t c = (uint16_t)(a + kRing), d = (uint16_t)(b + kRing);
            for (uint16_t i : {a, c, b, b, c, d}) putU16(i);
            indexCount += 6;
        }
    end(o);
    o = begin();          // 3 joints
    for (int r = 0; r < rings; ++r)
        for (int k = 0; k < kRing; ++k) { buf.push_back((uint8_t)std::min(r, kJoints - 1)); buf.push_back(0); buf.push_back(0); buf.push_back(0); }
    end(o);
    o = begin();          // 4 weights
    for (int i = 0; i < verts; ++i) { putF(1); putF(0); putF(0); putF(0); }
    end(o);
    o = begin();          // 5 inverse bind matrices (column-major translate(0, -j*seg, 0))
    for (int j = 0; j < kJoints; ++j) {
        const float m[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, -j * kSeg, 0, 1};
        for (float f : m) putF(f);
    }
    end(o);
    o = begin();          // 6 times
    putF(0); putF(1); putF(2);
    end(o);
    o = begin();          // 7 rotations about Z: 0, +12 deg, 0... wave
    const float s = std::sin(6.0f * kDeg2Rad), c = std::cos(6.0f * kDeg2Rad);
    putF(0); putF(0); putF(-s); putF(c);
    putF(0); putF(0); putF(s); putF(c);
    putF(0); putF(0); putF(-s); putF(c);
    end(o);

    Json j = Json::object();
    j["asset"] = Json::object({{"version", "2.0"}});
    j["buffers"] = Json::array({Json::object({{"byteLength", buf.size()}, {"uri", "data:application/octet-stream;base64," + Base64(buf)}})});
    Json bv = Json::array();
    for (auto& v : views) bv.push_back(Json::object({{"buffer", 0}, {"byteOffset", v.off}, {"byteLength", v.len}}));
    j["bufferViews"] = bv;
    auto acc = [](int view, int comp, int count, const char* type) {
        return Json::object({{"bufferView", view}, {"componentType", comp}, {"count", count}, {"type", type}});
    };
    Json posAcc = acc(0, 5126, verts, "VEC3");
    posAcc["min"] = Json::array({-kRadius, 0, -kRadius});
    posAcc["max"] = Json::array({kRadius, kJoints * kSeg, kRadius});
    j["accessors"] = Json::array({posAcc, acc(1, 5126, verts, "VEC3"), acc(2, 5123, indexCount, "SCALAR"), acc(3, 5121, verts, "VEC4"),
                                  acc(4, 5126, verts, "VEC4"), acc(5, 5126, kJoints, "MAT4"), acc(6, 5126, 3, "SCALAR"), acc(7, 5126, 3, "VEC4")});
    j["materials"] = Json::array({Json::object({{"name", "Skin"}, {"pbrMetallicRoughness", Json::object({{"baseColorFactor", Json::array({0.9, 0.6, 0.4, 1})}})}})});
    Json prim = Json::object({{"attributes", Json::object({{"POSITION", 0}, {"NORMAL", 1}, {"JOINTS_0", 3}, {"WEIGHTS_0", 4}})},
                              {"indices", 2}, {"material", 0}});
    j["meshes"] = Json::array({Json::object({{"name", "Tube"}, {"primitives", Json::array({prim})}})});
    Json joints = Json::array();
    for (int b = 0; b < kJoints; ++b) joints.push_back(1 + b);
    j["skins"] = Json::array({Json::object({{"joints", joints}, {"inverseBindMatrices", 5}})});
    Json nodes = Json::array();
    nodes.push_back(Json::object({{"name", "Armature"}, {"children", Json::array({1, kJoints + 1})}}));
    for (int b = 0; b < kJoints; ++b) {
        Json n = Json::object({{"name", "Bone" + std::to_string(b)}});
        if (b > 0) n["translation"] = Json::array({0, kSeg, 0});
        if (b + 1 < kJoints) n["children"] = Json::array({b + 2});
        nodes.push_back(n);
    }
    nodes.push_back(Json::object({{"name", "Body"}, {"mesh", 0}, {"skin", 0}}));
    j["nodes"] = nodes;
    j["scenes"] = Json::array({Json::object({{"nodes", Json::array({0})}})});
    j["scene"] = 0;
    Json anim = Json::object({{"name", "Wave"}});
    anim["samplers"] = Json::array({Json::object({{"input", 6}, {"output", 7}, {"interpolation", "LINEAR"}})});
    Json channels = Json::array();
    for (int b = 1; b < kJoints; ++b) channels.push_back(Json::object({{"sampler", 0}, {"target", Json::object({{"node", 1 + b}, {"path", "rotation"}})}}));
    anim["channels"] = channels;
    j["animations"] = Json::array({anim});
    return j.dump();
}

Assets WriteAssets() {
    Assets a;
    auto& db = AssetDatabase::Get();
    std::error_code ec;
    for (const char* d : {"Materials", "Shaders", "Models", "Sprites", "Tiles"}) fs::create_directories(g_root / "Assets" / d, ec);
    WriteTextFile(g_root / "Assets" / "Shaders" / "Glow.shader", kGlowShader);
    {
        ShaderGraph g = ShaderGraph::NewGraph(false);
        g.target = "Unlit";
        g.properties.push_back({"_Tint", "Tint", ShaderProperty::Color, {0.8f, 0.3f, 0.2f, 1}});
        int master = g.nodes[0].id;
        int tint = g.AddNode("Property", 0, 0);
        g.Find(tint)->params["property"] = "_Tint";
        int noise = g.AddNode("Simple Noise", 0, 100);
        int mul = g.AddNode("Multiply", 200, 0);
        g.Connect(tint, 0, mul, 0);
        g.Connect(noise, 0, mul, 1);
        g.Connect(mul, 0, master, 0);
        WriteTextFile(g_root / "Assets" / "Shaders" / "Noise.shadergraph", g.ToJson().dump(2));
    }
    WriteTextFile(g_root / "Assets" / "Scripts" / "BenchMover.cs", kMoverCs);
    WriteTextFile(g_root / "Assets" / "Scripts" / "BenchEmpty.cs", kEmptyCs);
    WriteTextFile(g_root / "Assets" / "Scripts" / "BenchStep.cs", kStepCs);
    WriteTextFile(g_root / "Assets" / "Scripts" / "BenchGizmo.cs", kGizmoCs);
    WriteTextFile(g_root / "Assets" / "Scripts" / "BenchLogEveryFrame.cs", kLoggerCs);
    WriteTextFile(g_root / "Assets" / "Scripts" / "Editor" / "BenchGizmoEditor.cs", kGizmoEditorCs);
    WriteTextFile(g_root / "Assets" / "Models" / "Tube.gltf", BuildSkinnedGltf());
    WriteTexture("Assets/Sprites/Sheet.png", 64, 16, 4);
    WriteTexture("Assets/Sprites/Character.png", 32, 32, 1);
    fs::create_directories(g_root / "Assets" / "Textures", ec);
    for (int i = 0; i < kTextureCount; ++i) WriteNoiseTexture("Assets/Textures/Noise" + std::to_string(i) + ".png", i, kTextureSize);
    db.Refresh();

    // 20 materials: 14 standard (two textured), 2 transparent, 2 custom shader (one with a keyword), 2 shader graph.
    for (int i = 0; i < 20; ++i) {
        Material m;
        float h = (float)i / 20.0f;
        m.color = {0.3f + 0.7f * h, 0.8f - 0.5f * h, 0.4f + 0.3f * std::sin(h * 6.0f), 1};
        m.roughness = 0.2f + 0.6f * h;
        if (i == 3 || i == 9) m.albedoMap = "builtin:Checker";
        if (i == 14 || i == 15) { m.blendMode = 2; m.color.a = 0.5f; }
        if (i == 16 || i == 17) {
            m.shader = Ref("Assets/Shaders/Glow.shader");
            m.shaderProperties = Json::object({{"_Boost", 1.0 + i * 0.1}});
            if (i == 17) m.keywords.push_back("GLOW_ON");
        }
        if (i == 18 || i == 19) m.shader = Ref("Assets/Shaders/Noise.shadergraph");
        std::string rel = "Assets/Materials/Bench" + std::to_string(i) + ".mat";
        WriteTextFile(g_root / fs::path(rel), m.ToJson().dump(2));
    }
    // Tiles: four cells of the sprite sheet.
    for (int i = 0; i < 4; ++i) {
        TileAsset t;
        t.sprite = Ref("Assets/Sprites/Sheet.png");
        t.columns = 4;
        t.rows = 1;
        t.frames = {i};
        t.collider = TileAsset::NoCollider;
        WriteTextFile(g_root / "Assets" / "Tiles" / ("T" + std::to_string(i) + ".tile"), t.ToJson().dump(2));
    }
    for (int i = 0; i < kTextureCount; ++i) {
        Material m;
        m.albedoMap = Ref("Assets/Textures/Noise" + std::to_string(i) + ".png");
        WriteTextFile(g_root / "Assets" / "Materials" / ("Tex" + std::to_string(i) + ".mat"), m.ToJson().dump(2));
    }
    {
        // Bob: transform curves, a non-transform property (AudioSource.volume) and one event per second.
        AnimationClip clip;
        clip.name = "Bob";
        auto curve = [](std::initializer_list<std::pair<float, float>> keys) {
            AnimationCurve c;
            for (auto [t, v] : keys) c.SetKey(t, v);
            return c;
        };
        clip.GetOrAdd("", "Transform", "localPosition.y").curve = curve({{0, 0}, {0.5f, 1.5f}, {1, 0}});
        clip.GetOrAdd("", "Transform", "localEulerAngles.y").curve = curve({{0, 0}, {1, 360}});
        clip.GetOrAdd("", "Transform", "localScale.x").curve = curve({{0, 1}, {0.5f, 1.3f}, {1, 1}});
        clip.GetOrAdd("", "Transform", "localScale.z").curve = curve({{0, 1}, {0.5f, 0.7f}, {1, 1}});
        clip.GetOrAdd("", "AudioSource", "volume").curve = curve({{0, 0.2f}, {0.5f, 1}, {1, 0.2f}});
        AnimationEvent ev;
        ev.time = 0.5f;
        ev.function = "OnStep";
        ev.floatParameter = 1;
        clip.events.push_back(ev);
        clip.RecalculateLength();
        fs::create_directories(g_root / "Assets" / "Animation", ec);
        WriteTextFile(g_root / "Assets" / "Animation" / "Bob.anim", clip.ToJson().dump(2));
    }
    db.Refresh();
    {
        AnimatorController ctrl;
        ctrl.name = "Bob";
        AnimState st;
        st.name = "Bob";
        st.clip = Ref("Assets/Animation/Bob.anim");
        ctrl.states.push_back(st);
        ctrl.defaultState = "Bob";
        WriteTextFile(g_root / "Assets" / "Animation" / "Bob.controller", ctrl.ToJson().dump(2));
    }
    db.Refresh();
    for (int i = 0; i < kTextureCount; ++i) a.texturedMaterials.push_back(Ref("Assets/Materials/Tex" + std::to_string(i) + ".mat"));
    a.bobController = Ref("Assets/Animation/Bob.controller");
    for (int i = 0; i < 20; ++i) a.materials.push_back(Ref("Assets/Materials/Bench" + std::to_string(i) + ".mat"));
    for (int i = 0; i < 4; ++i) a.tiles.push_back(Ref("Assets/Tiles/T" + std::to_string(i) + ".tile"));
    a.skinnedModel = Ref("Assets/Models/Tube.gltf");
    a.sprite = Ref("Assets/Sprites/Character.png");
    return a;
}

// ---- scenes -----------------------------------------------------------------------------------------------------
void SceneMeshes(const Assets& a) {
    Scene scene;
    AddCamera(scene, {0, 30, -70}, {0, 0, 20});
    AddSun(scene);
    const char* meshes[] = {"builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"};
    int n = 0;
    for (int z = 0; z < 50; ++z)
        for (int x = 0; x < 100; ++x, ++n) {
            GameObject* go = scene.Create("Mesh" + std::to_string(n));
            go->transform->localPosition = {(x - 50) * 2.0f, 0.5f + (float)((x * 7 + z * 3) % 5) * 0.3f, z * 2.0f};
            go->transform->localRotation = Quat::Euler({0, (float)((x * 37 + z * 11) % 360), 0});
            auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
            mr->mesh = meshes[(x + z) % 4];
            mr->material = a.materials[(size_t)((x * 3 + z * 7) % 20)];
        }
    GameObject* ground = scene.Create("Ground");
    ground->transform->localPosition = {0, 0, 50};
    ground->transform->localScale = {22, 1, 12};
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
    for (int i = 0; i < 8; ++i) {
        GameObject* go = scene.Create("Point Light " + std::to_string(i));
        go->transform->localPosition = {(i % 4 - 1.5f) * 25.0f, 4.0f, 15.0f + (i / 4) * 40.0f};
        auto* l = static_cast<Light*>(go->AddComponent("Light"));
        l->type = (int)LightType::Point;
        l->range = 18.0f;
        l->intensity = 2.0f;
        l->color = {(i & 1) ? 1.0f : 0.6f, (i & 2) ? 1.0f : 0.7f, (i & 4) ? 1.0f : 0.6f, 1};
        l->shadows = true;
    }
    SaveScene(scene, "Meshes5k");
}

void SceneScripts() {
    Scene scene;
    AddCamera(scene, {0, 25, -60}, {0, 0, 10});
    AddSun(scene, false);
    for (int i = 0; i < 2000; ++i) {
        bool mover = i < 1000;
        GameObject* go = scene.Create((mover ? "Mover" : "Idle") + std::to_string(i));
        int k = i % 1000;
        go->transform->localPosition = {(k % 40 - 20) * 1.5f, mover ? 1.0f : -2.0f, (float)(k / 40) * 1.5f};
        if (mover) static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
        auto* sc = static_cast<ScriptComponent*>(go->AddComponent("Script"));
        sc->scriptType = mover ? "BenchMover" : "BenchEmpty";
    }
    SaveScene(scene, "Scripts2k");
}

void SceneSkinned(const Assets& a) {
    Scene scene;
    AddCamera(scene, {0, 6, -22}, {0, 2, 0});
    AddSun(scene);
    for (int i = 0; i < 50; ++i) {
        GameObject* root = InstantiateModel(scene, a.skinnedModel, nullptr);
        if (!root) { std::printf("  skinned model failed to instantiate\n"); return; }
        root->name = "Tube" + std::to_string(i);
        root->transform->localPosition = {(i % 10 - 4.5f) * 2.0f, 0, (float)(i / 10) * 2.0f};
    }
    GameObject* ground = scene.Create("Ground");
    ground->transform->localScale = {4, 1, 4};
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
    SaveScene(scene, "Skinned50");
}

void ScenePhysics() {
    Scene scene;
    AddCamera(scene, {0, 18, -35}, {0, 4, 0});
    AddSun(scene);
    GameObject* ground = scene.Create("Ground");
    ground->transform->localPosition = {0, -0.5f, 0};
    ground->transform->localScale = {60, 1, 60};
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
    AddPrimitiveCollider(*ground, "Cube");
    for (int i = 0; i < 500; ++i) {
        GameObject* go = scene.Create("Body" + std::to_string(i));
        go->transform->localPosition = {(i % 10 - 4.5f) * 1.6f, 2.0f + (float)(i / 100) * 2.5f, (float)((i / 10) % 10 - 4.5f) * 1.6f};
        go->transform->localRotation = Quat::Euler({(float)(i * 13 % 40), (float)(i * 29 % 360), 0});
        bool sphere = i % 3 == 0;
        static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"))->mesh = sphere ? "builtin:Sphere" : "builtin:Cube";
        AddPrimitiveCollider(*go, sphere ? "Sphere" : "Cube");
        go->AddComponent("Rigidbody");
    }
    SaveScene(scene, "Physics500");
}

void SceneTwoD(const Assets& a) {
    Scene scene;
    Camera* cam = AddCamera(scene, {0, 0, -10}, {0, 0, 0});
    cam->orthographic = true;
    cam->orthoSize = 20;
    cam->useSkybox = false;
    GameObject* grid = scene.Create("Grid");
    grid->AddComponent("Grid");
    GameObject* layer = scene.Create("Ground", grid->transform);
    layer->transform->localPosition = {-128, -128, 0};
    auto* tm = static_cast<Tilemap*>(layer->AddComponent("Tilemap"));
    auto* tr = static_cast<TilemapRenderer*>(layer->AddComponent("TilemapRenderer"));
    tr->sortingLayer = "Background";
    for (int y = 0; y < 256; ++y)
        for (int x = 0; x < 256; ++x) tm->SetTile(x, y, a.tiles[(size_t)(((x / 3) + (y / 5)) % 4)]);
    const char* layers[] = {"Background", "Default", "Characters", "FX"};
    for (int i = 0; i < 2000; ++i) {
        GameObject* go = scene.Create("Sprite" + std::to_string(i));
        go->transform->localPosition = {(float)(i % 50 - 25) * 1.4f, (float)(i / 50 - 20) * 1.0f, 0};
        auto* sr = static_cast<SpriteRenderer*>(go->AddComponent("SpriteRenderer"));
        sr->sprite = a.sprite;
        sr->pixelsPerUnit = 32;
        sr->sortingLayer = layers[i % 4];
        sr->sortingOrder = i % 7;
    }
    for (int i = 0; i < 10; ++i) {
        GameObject* go = scene.Create("Particles" + std::to_string(i));
        go->transform->localPosition = {(i - 4.5f) * 7.0f, -10, 0};
        go->transform->localRotation = Quat::Euler({-90, 0, 0});
        auto* ps = static_cast<ParticleSystem*>(go->AddComponent("ParticleSystem"));
        ps->rate = 300;
        ps->maxParticles = 1000;
    }
    SaveScene(scene, "TwoD");
}

void SceneUI() {
    Scene scene;
    AddCamera(scene, {0, 1, -10}, {0, 1, 0});
    AddSun(scene, false);
    GameObject* canvasGo = scene.Create("Canvas");
    canvasGo->layer = 5;
    auto* canvas = static_cast<Canvas*>(canvasGo->AddComponent("Canvas"));
    canvas->scaleMode = (int)CanvasScaleMode::ScaleWithScreenSize;
    auto* crt = static_cast<RectTransform*>(canvasGo->AddComponent("RectTransform"));
    crt->anchorMin = {0, 0};
    crt->anchorMax = {1, 1};
    for (int i = 0; i < 500; ++i) {
        int col = i % 25, row = i / 25;
        GameObject* go = scene.Create("Element" + std::to_string(i), canvasGo->transform);
        go->layer = 5;
        auto* rt = static_cast<RectTransform*>(go->AddComponent("RectTransform"));
        rt->anchorMin = rt->anchorMax = {0, 1};
        rt->pivot = {0, 1};
        rt->anchoredPosition = {10.0f + col * 76.0f, -10.0f - row * 52.0f};
        rt->sizeDelta = {70, 46};
        switch (i % 4) {
            case 0: static_cast<UIImage*>(go->AddComponent("UIImage"))->color = {0.2f, 0.4f, 0.8f, 0.9f}; break;
            case 1: {
                auto* t = static_cast<UIText*>(go->AddComponent("UIText"));
                t->text = "Label " + std::to_string(i);
                t->fontSize = 16;
                break;
            }
            case 2: go->AddComponent("UIImage"); go->AddComponent("UIButton"); break;
            default: go->AddComponent("UISlider"); break;
        }
    }
    SaveScene(scene, "UIHeavy");
}

void SceneBigWorld(const Assets& a) {
    Scene scene;
    Camera* cam = AddCamera(scene, {0, 25, -1000}, {0, 0, -600});
    cam->farClip = 1500;
    AddSun(scene);
    const char* meshes[] = {"builtin:Cube", "builtin:Sphere", "builtin:Cylinder", "builtin:Capsule"};
    // 4 meshes x 8 standard materials; a jittered 200 x 100 grid over 2 km x 2 km.
    for (int i = 0; i < 20000; ++i) {
        int gx = i % 200, gz = i / 200;
        uint32_t h = (uint32_t)i * 2654435761u;
        float jx = (float)((h >> 8) & 255) / 255.0f - 0.5f, jz = (float)((h >> 16) & 255) / 255.0f - 0.5f;
        float scale = 2.0f + (float)((h >> 24) & 7);
        GameObject* go = scene.Create("Prop" + std::to_string(i));
        go->staticFlags = kStaticAll;
        go->transform->localPosition = {(gx - 100 + jx) * 10.0f, scale * 0.5f, (gz - 50 + jz) * 20.0f};
        go->transform->localRotation = Quat::Euler({0, (float)(h % 360), 0});
        go->transform->localScale = {scale, scale, scale};
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = meshes[i % 4];
        mr->material = a.materials[(size_t)((i / 4) % 8)];
    }
    GameObject* ground = scene.Create("Ground");
    ground->staticFlags = kStaticAll;
    ground->transform->localScale = {220, 1, 220};
    static_cast<MeshRenderer*>(ground->AddComponent("MeshRenderer"))->mesh = "builtin:Plane";
    SaveScene(scene, "BigWorld");
}

void SceneTextures(const Assets& a) {
    Scene scene;
    AddCamera(scene, {0, 14, -26}, {0, 0, 4});
    AddSun(scene, false);
    for (int i = 0; i < kTextureCount; ++i) {
        GameObject* go = scene.Create("Textured" + std::to_string(i));
        go->transform->localPosition = {(i % 10 - 4.5f) * 2.4f, 0.5f, (float)(i / 10) * 2.4f - 6.0f};
        auto* mr = static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"));
        mr->mesh = "builtin:Cube";
        mr->material = a.texturedMaterials[(size_t)i];
    }
    SaveScene(scene, "Textures100");
}

void SceneAnim(const Assets& a) {
    Scene scene;
    AddCamera(scene, {0, 20, -40}, {0, 0, 10});
    AddSun(scene, false);
    for (int i = 0; i < 200; ++i) {
        GameObject* go = scene.Create("Bob" + std::to_string(i));
        go->transform->localPosition = {(i % 20 - 9.5f) * 2.0f, 0, (float)(i / 20) * 2.0f};
        static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
        go->AddComponent("AudioSource");
        static_cast<ScriptComponent*>(go->AddComponent("Script"))->scriptType = "BenchStep";
        auto* an = static_cast<Animator*>(go->AddComponent("Animator"));
        an->controller = a.bobController;
        an->speed = 0.8f + (float)(i % 5) * 0.1f;
    }
    SaveScene(scene, "Anim200");
}

void ScenePhysics2D(const Assets& a) {
    Scene scene;
    Camera* cam = AddCamera(scene, {0, 10, -10}, {0, 10, 0});
    cam->orthographic = true;
    cam->orthoSize = 14;
    cam->useSkybox = false;
    GameObject* ground = scene.Create("Ground");
    ground->transform->localPosition = {0, -1, 0};
    static_cast<BoxCollider2D*>(ground->AddComponent("BoxCollider2D"))->size = {60, 1};
    for (int i = 0; i < 500; ++i) {
        GameObject* go = scene.Create("Body" + std::to_string(i));
        go->transform->localPosition = {(float)(i % 25 - 12) * 1.1f + (i / 25 % 2) * 0.5f, 2.0f + (float)(i / 25) * 1.2f, 0};
        auto* sr = static_cast<SpriteRenderer*>(go->AddComponent("SpriteRenderer"));
        sr->sprite = a.sprite;
        sr->pixelsPerUnit = 32;
        go->AddComponent("Rigidbody2D");
        if (i % 3 == 0) go->AddComponent("CircleCollider2D");
        else go->AddComponent("BoxCollider2D");
    }
    SaveScene(scene, "Physics2D500");
}

void SceneEditorScripts() {
    Scene scene;
    AddCamera(scene, {0, 20, -40}, {0, 0, 10});
    AddSun(scene, false);
    for (int i = 0; i < 300; ++i) {
        GameObject* go = scene.Create("Gizmo" + std::to_string(i));
        go->transform->localPosition = {(i % 20 - 9.5f) * 2.0f, 0.5f, (float)(i / 20) * 2.0f};
        static_cast<MeshRenderer*>(go->AddComponent("MeshRenderer"))->mesh = "builtin:Sphere";
        auto* sc = static_cast<ScriptComponent*>(go->AddComponent("Script"));
        sc->scriptType = "BenchGizmo";
        sc->fields = Json::object({{"size", 1.0 + (i % 3) * 0.25}});
    }
    GameObject* logger = scene.Create("Logger");
    static_cast<ScriptComponent*>(logger->AddComponent("Script"))->scriptType = "BenchLogEveryFrame";
    SaveScene(scene, "EditorScripts");
}

}  // namespace

static int BenchGenMain(int argc, wchar_t** argv) {
    if (argc < 2) {
        std::printf("usage: prism_bench_gen <projectDir>\n");
        return 2;
    }
    g_root = fs::absolute(argv[1]);
    std::error_code ec;
    if (fs::exists(g_root, ec)) fs::remove_all(g_root, ec);
    if (!CreateProjectOnDisk(g_root, "PrismBench")) {
        std::printf("could not create the project at %s\n", Narrow(g_root.wstring()).c_str());
        return 1;
    }
    RegisterBuiltinComponents();
    AssetDatabase::Get().SetProjectRoot(g_root);
    std::printf("Generating benchmark project in %s\n", Narrow(g_root.wstring()).c_str());
    Assets a = WriteAssets();
    if (a.skinnedModel.empty() || a.materials.size() != 20) {
        std::printf("asset import failed\n");
        return 1;
    }

    SceneMeshes(a);
    SceneScripts();
    SceneSkinned(a);
    ScenePhysics();
    SceneTwoD(a);
    SceneUI();
    SceneBigWorld(a);
    SceneTextures(a);
    SceneAnim(a);
    ScenePhysics2D(a);
    SceneEditorScripts();

    // Project settings: sorting layers for the 2D scene, every scene in the build.
    std::string text;
    ReadTextFile(g_root / "ProjectSettings" / "ProjectSettings.json", text);
    ProjectSettings ps = ProjectSettings::FromJson(Json::parse(text));
    ps.productName = "PrismBench";
    ps.sortingLayers = {"Background", "Characters", "FX"};
    ps.startScene = "Assets/Scenes/Meshes5k.scene";
    ps.buildScenes.clear();
    for (const char* s : {"Meshes5k", "Scripts2k", "Skinned50", "Physics500", "TwoD", "UIHeavy", "BigWorld", "Textures100", "Anim200",
                          "Physics2D500"})
        ps.buildScenes.push_back({std::string("Assets/Scenes/") + s + ".scene", true});
    WriteTextFile(g_root / "ProjectSettings" / "ProjectSettings.json", ps.ToJson().dump(2) + "\n");
    AssetDatabase::Get().Refresh();
    std::printf("done\n");
    return 0;
}

#ifdef _WIN32
int wmain(int argc, wchar_t** argv) { return BenchGenMain(argc, argv); }
#else
int main(int argc, char** argv) { return prism::os::RunWideMain(argc, argv, BenchGenMain); }
#endif
