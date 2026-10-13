// Model import smoke test: a procedurally generated skinned glTF (embedded buffers) is imported, instantiated,
// animated and rendered; skinning is verified from the rendered image.
#include <cstdio>

#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Model.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 1e-3f) { return std::fabs(a - b) < eps; }

static std::string Base64(const std::vector<uint8_t>& d) {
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

static std::string BuildGltf() {
    std::vector<uint8_t> buf;
    auto putF = [&](float f) { uint8_t b[4]; std::memcpy(b, &f, 4); buf.insert(buf.end(), b, b + 4); };
    auto putU16 = [&](uint16_t v) { buf.push_back((uint8_t)(v & 0xFF)); buf.push_back((uint8_t)(v >> 8)); };
    auto align4 = [&] { while (buf.size() % 4) buf.push_back(0); };
    struct View { size_t off, len; };
    std::vector<View> views;
    auto beginView = [&] { align4(); return buf.size(); };

    // 0: positions (vertical strip, 4 vertices)
    size_t o = beginView();
    const float pos[4][3] = {{-0.5f, 0, 0}, {0.5f, 0, 0}, {-0.5f, 2, 0}, {0.5f, 2, 0}};
    for (auto& p : pos) for (float c : p) putF(c);
    views.push_back({o, buf.size() - o});
    // 1: normals
    o = beginView();
    for (int i = 0; i < 4; ++i) { putF(0); putF(0); putF(-1); }
    views.push_back({o, buf.size() - o});
    // 2: indices (uint16)
    o = beginView();
    for (uint16_t i : {0, 1, 2, 2, 1, 3}) putU16(i);
    views.push_back({o, buf.size() - o});
    // 3: joints (ubyte x4)
    o = beginView();
    const uint8_t joints[4][4] = {{0, 0, 0, 0}, {0, 0, 0, 0}, {1, 0, 0, 0}, {1, 0, 0, 0}};
    for (auto& j : joints) for (uint8_t c : j) buf.push_back(c);
    views.push_back({o, buf.size() - o});
    // 4: weights
    o = beginView();
    for (int i = 0; i < 4; ++i) { putF(1); putF(0); putF(0); putF(0); }
    views.push_back({o, buf.size() - o});
    // 5: inverse bind matrices (column-major): identity, translate(0,-1,0)
    o = beginView();
    const float ibm[2][16] = {{1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1}, {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, -1, 0, 1}};
    for (auto& m : ibm) for (float f : m) putF(f);
    views.push_back({o, buf.size() - o});
    // 6: animation times, 7: animation rotations
    o = beginView();
    putF(0); putF(1);
    views.push_back({o, buf.size() - o});
    o = beginView();
    const float s = 0.70710678f;
    putF(0); putF(0); putF(0); putF(1);
    putF(0); putF(0); putF(s); putF(s);
    views.push_back({o, buf.size() - o});

    Json j = Json::object();
    j["asset"] = Json::object({{"version", "2.0"}});
    j["buffers"] = Json::array({Json::object({{"byteLength", buf.size()}, {"uri", "data:application/octet-stream;base64," + Base64(buf)}})});
    Json bv = Json::array();
    for (auto& v : views) bv.push_back(Json::object({{"buffer", 0}, {"byteOffset", v.off}, {"byteLength", v.len}}));
    j["bufferViews"] = bv;
    auto acc = [](int view, int comp, int count, const char* type, bool norm = false) {
        Json a = Json::object({{"bufferView", view}, {"componentType", comp}, {"count", count}, {"type", type}});
        if (norm) a["normalized"] = true;
        return a;
    };
    j["accessors"] = Json::array({acc(0, 5126, 4, "VEC3"), acc(1, 5126, 4, "VEC3"), acc(2, 5123, 6, "SCALAR"), acc(3, 5121, 4, "VEC4"),
                                  acc(4, 5126, 4, "VEC4"), acc(5, 5126, 2, "MAT4"), acc(6, 5126, 2, "SCALAR"), acc(7, 5126, 2, "VEC4")});
    j["materials"] = Json::array({Json::object({{"name", "Red"}, {"pbrMetallicRoughness", Json::object({{"baseColorFactor", Json::array({1, 0.1, 0.1, 1})}})},
                                                {"doubleSided", true}})});
    Json prim = Json::object({{"attributes", Json::object({{"POSITION", 0}, {"NORMAL", 1}, {"JOINTS_0", 3}, {"WEIGHTS_0", 4}})},
                              {"indices", 2}, {"material", 0}});
    j["meshes"] = Json::array({Json::object({{"name", "Strip"}, {"primitives", Json::array({prim})}})});
    j["skins"] = Json::array({Json::object({{"joints", Json::array({1, 2})}, {"inverseBindMatrices", 5}})});
    Json nodes = Json::array();
    nodes.push_back(Json::object({{"name", "Armature"}, {"children", Json::array({1, 3})}}));
    nodes.push_back(Json::object({{"name", "Bone0"}, {"children", Json::array({2})}}));
    nodes.push_back(Json::object({{"name", "Bone1"}, {"translation", Json::array({0, 1, 0})}}));
    nodes.push_back(Json::object({{"name", "Body"}, {"mesh", 0}, {"skin", 0}}));
    j["nodes"] = nodes;
    j["scenes"] = Json::array({Json::object({{"nodes", Json::array({0})}})});
    j["scene"] = 0;
    Json anim = Json::object();
    anim["name"] = "Bend";
    anim["samplers"] = Json::array({Json::object({{"input", 6}, {"output", 7}, {"interpolation", "LINEAR"}})});
    anim["channels"] = Json::array({Json::object({{"sampler", 0}, {"target", Json::object({{"node", 2}, {"path", "rotation"}})}})});
    j["animations"] = Json::array({anim});
    return j.dump();
}

int main(int argc, char** argv) {
    if (argc >= 3 && std::string(argv[1]) == "--write") {   // export the generated sample for manual editor tests
        WriteTextFile(argv[2], BuildGltf());
        return 0;
    }
    RegisterBuiltinComponents();
    fs::path project = fs::current_path() / "model_smoke_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    WriteTextFile(project / "Assets" / "strip.gltf", BuildGltf());
    db.Refresh();
    const AssetRecord* rec = db.FindByPath("Assets/strip.gltf");
    CHECK(rec && rec->type == AssetType::Model);
    if (!rec) return 1;
    std::string ref = rec->guid.ToString();

    auto model = db.LoadModel(ref);
    CHECK(model != nullptr);
    if (!model) return 1;
    CHECK(model->nodes.size() == 4 && model->roots.size() == 1);
    CHECK(model->meshes.size() == 1 && model->meshes[0].primitives.size() == 1);
    CHECK(model->skins.size() == 1 && model->skins[0].joints.size() == 2);
    CHECK(model->materials.size() == 1 && model->clips.size() == 1);
    auto mesh = db.LoadMesh(ref + "#m0.0");
    CHECK(mesh && mesh->IsSkinned() && mesh->vertices.size() == 4 && mesh->indices.size() == 6 && mesh->bindPoses.size() == 2);
    // Handedness: +X in the file becomes -X in the engine.
    CHECK(mesh && std::fabs(mesh->vertices[1].position.x + 0.5f) < 1e-4f);
    CHECK(db.LoadMaterial(ref + "#mat0") != nullptr && db.LoadMaterial(ref + "#mat0")->doubleSided);
    auto clip = db.LoadAnimationClip(ref + "#anim0");
    CHECK(clip && Near(clip->length, 1.0f, 1e-3f) && clip->bindings.size() == 4);
    CHECK(clip && clip->bindings[0].path == "Armature/Bone0/Bone1");

    // ---- instantiate and animate ----------------------------------------------------------------
    Scene scene;
    GameObject* root = InstantiateModel(scene, ref, nullptr);
    CHECK(root != nullptr);
    if (!root) return 1;
    CHECK(root->GetComponent<Animator>() != nullptr);
    GameObject* body = nullptr;
    for (GameObject* g : scene.Objects()) if (g->name == "Body") body = g;
    CHECK(body && body->GetComponent<SkinnedMeshRenderer>() != nullptr);
    auto* smr = body ? body->GetComponent<SkinnedMeshRenderer>() : nullptr;
    CHECK(smr && smr->bones.is_array() && smr->bones.size() == 2);
    GameObject* bone1 = ResolveAnimationPath(*root->transform, "Armature/Bone0/Bone1");
    CHECK(bone1 != nullptr);

    // Rendering setup: orthographic camera looking down +Z at the strip.
    Renderer r;
    if (!r.Init(nullptr, 0, 0)) {
        std::printf("renderer unavailable; skipping render checks\n");
    } else {
        auto rt = r.CreateRenderTarget(240, 240);
        ViewParams vp;
        vp.view = Mat4::LookAtLH({0, 1, -6}, {0, 1, 0}, {0, 1, 0});
        vp.proj = Mat4::OrthoLH(6, 6, 0.1f, 20);
        vp.cameraPos = {0, 1, -6};
        vp.clearColor = {0, 0, 0, 1};
        vp.useSkybox = false;
        vp.drawDebugLines = false;
        vp.shadows = false;
        auto lit = [&](float wx, float wy) {
            // world -> pixel (ortho 6x6 centred at (0,1))
            int px = (int)((wx + 3.0f) / 6.0f * 240.0f), py = (int)((1.0f - (wy - 1.0f + 3.0f) / 6.0f) * 240.0f);
            std::vector<uint8_t> pix;
            r.ReadbackRGBA(*rt, pix);
            const uint8_t* p = &pix[((size_t)py * 240 + (size_t)px) * 4];
            return (int)p[0] + p[1] + p[2];
        };

        // Bind pose: a vertical bar, nothing to the side of the bend.
        AnimationSystem::Sample(*root->transform, *clip, 0.0f);
        r.RenderScene(scene, vp, *rt);
        CHECK(lit(0.0f, 1.8f) > 30);
        CHECK(lit(0.0f, 0.3f) > 30);
        CHECK(lit(1.0f, 1.0f) < 10 && lit(-1.0f, 1.0f) < 10);

        // Bent by 90 degrees at the elbow (y = 1): the upper half lies sideways.
        AnimationSystem::Sample(*root->transform, *clip, 0.999f);   // looping clip: exactly 1.0 would wrap to 0
        r.RenderScene(scene, vp, *rt);
        CHECK(lit(0.0f, 0.3f) > 30);                          // lower half unchanged
        CHECK(lit(0.0f, 1.8f) < 10);                          // upper half left the vertical bar
        CHECK(lit(0.7f, 1.0f) > 30 || lit(-0.7f, 1.0f) > 30); // ...and now points sideways

        // ---- LOD groups, cross-fade and frustum culling (FR-GFX-10) ------------------------------------
        {
            Scene ls;
            GameObject* grp = ls.Create("Rock");
            auto* lg = static_cast<LODGroup*>(grp->AddComponent("LODGroup"));
            GameObject* l0 = ls.Create("Rock_LOD0", grp->transform);
            static_cast<MeshRenderer*>(l0->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
            GameObject* l1 = ls.Create("Rock_LOD1", grp->transform);
            static_cast<MeshRenderer*>(l1->AddComponent("MeshRenderer"))->mesh = "builtin:Sphere";
            lg->lods = Json::array({Json::object({{"height", 0.5f}, {"renderers", Json::array({Json::object({{"$ref", l0->id}})})}}),
                                    Json::object({{"height", 0.1f}, {"renderers", Json::array({Json::object({{"$ref", l1->id}})})}})});
            lg->crossFade = false;
            ViewParams lv;
            lv.proj = Mat4::PerspectiveFovLH(60 * kDeg2Rad, 1.0f, 0.1f, 500.0f);
            lv.shadows = false;
            lv.useSkybox = false;
            auto at = [&](float d) {
                lv.cameraPos = {0, 0, -d};
                lv.view = Mat4::LookAtLH(lv.cameraPos, {0, 0, 0}, {0, 1, 0});
                r.RenderScene(ls, lv, *rt);
                return r.Stats().drawCalls;
            };
            CHECK(at(1.2f) == 1 && lg->lastLevel == 0);    // 0.72 of the view height
            CHECK(at(4.0f) == 1 && lg->lastLevel == 1);    // 0.22
            CHECK(at(20.0f) == 0 && lg->lastLevel == -1);  // below 10%: culled
            lg->crossFade = true;
            lg->fadeWidth = 0.5f;
            CHECK(at(1.5f) == 2 && lg->lastLevel == 0);    // 0.58: inside the transition zone, both levels draw
            CHECK(at(1.0f) == 1);                          // 0.87: LOD0 only
            // Frustum culling: an object behind the camera is skipped.
            GameObject* behind = ls.Create("Behind");
            static_cast<MeshRenderer*>(behind->AddComponent("MeshRenderer"))->mesh = "builtin:Cube";
            behind->transform->localPosition = {0, 0, -10};
            behind->transform->MarkDirty();
            at(1.0f);
            CHECK(r.Stats().culled == 1 && r.Stats().drawCalls == 1);
        }
        r.Shutdown();
    }

    // ---- import settings (FR-AST-05) -----------------------------------------------------------------
    {
        const std::string path = "Assets/strip.gltf";
        AABB b1 = db.LoadMesh(ref + "#m0.0")->bounds;
        Vec3 nodeT = db.LoadModel(ref)->nodes[1].translation;
        ModelImportSettings s;
        s.scale = 2.0f;
        s.normals = 1;
        s.smoothingAngle = 30.0f;
        s.clips.push_back({db.LoadAnimationClip(ref + "#anim0")->name, "Bend", true, false});
        CHECK(db.SetModelImportSettings(path, s));
        CHECK(db.GetModelImportSettings(path) == s);   // round trip through the .meta
        auto m2 = db.LoadMesh(ref + "#m0.0");
        CHECK(m2 && Near(m2->bounds.max.y, b1.max.y * 2.0f) && Near(m2->bounds.min.x, b1.min.x * 2.0f) && m2->IsSkinned());
        CHECK(Near(Length(db.LoadModel(ref)->nodes[1].translation), Length(nodeT) * 2.0f));
        bool unit = true;
        for (auto& v : m2->vertices) unit = unit && Near(Length(v.normal), 1.0f, 1e-3f);
        CHECK(unit);
        auto c2 = db.LoadAnimationClip(ref + "#anim0");
        CHECK(c2 && c2->name == "Bend" && !c2->loop);

        // No rig, no animation, no materials, colliders.
        s = {};
        s.rig = 0;
        s.importAnimation = false;
        s.materials = 1;
        s.generateColliders = true;
        CHECK(db.SetModelImportSettings(path, s));
        CHECK(!db.LoadMesh(ref + "#m0.0")->IsSkinned());
        CHECK(db.LoadAnimationClip(ref + "#anim0") == nullptr);
        CHECK(db.LoadMaterial(ref + "#mat0") && db.LoadMaterial(ref + "#mat0")->name == "Default");
        Scene s2;
        GameObject* r2 = InstantiateModel(s2, ref, nullptr);
        GameObject* body2 = nullptr;
        for (GameObject* g : s2.Objects()) if (g->name == "Body") body2 = g;
        CHECK(r2 && !r2->GetComponent<Animator>());
        CHECK(body2 && body2->GetComponent<MeshRenderer>() && body2->GetComponent<MeshCollider>() && !body2->GetComponent<SkinnedMeshRenderer>());

        // Extracted materials: .mat files next to the model, remapped.
        CHECK(db.SetModelImportSettings(path, ModelImportSettings{}));
        CHECK(db.ExtractModelMaterials(path) == 1);
        ModelImportSettings ex = db.GetModelImportSettings(path);
        CHECK(ex.remap.size() == 1);
        std::string extPath = ex.remap.empty() ? std::string() : db.PathFromRef(ex.remap.begin()->second);
        CHECK(extPath.rfind("Assets/strip Materials/", 0) == 0 && fs::exists(db.AbsolutePath(extPath)));
        auto extMat = db.LoadMaterial(ref + "#mat0");
        CHECK(extMat && extMat == db.LoadMaterial(ex.remap.begin()->second) && extMat->doubleSided);

        // ---- references, dependencies, duplicate, packages (FR-AST-10/12) ---------------------------------
        WriteTextFile(project / "Assets" / "Holder.prefab", "{\"objects\":[{\"mesh\":\"" + ref + "#m0.0\"}]}");
        db.Refresh();
        auto refs = db.FindReferences(path);
        CHECK(refs.size() == 1 && refs[0] == "Assets/Holder.prefab");
        auto deps = db.GetDependencies("Assets/Holder.prefab", true);   // the model, and through its remap the material
        CHECK(deps.size() == 2 && std::find(deps.begin(), deps.end(), path) != deps.end() &&
              std::find(deps.begin(), deps.end(), extPath) != deps.end());
        CHECK(db.GetDependencies("Assets/Holder.prefab", false).size() == 1);
        std::string copy = db.DuplicateAsset("Assets/Holder.prefab");
        CHECK(!copy.empty() && copy != "Assets/Holder.prefab" && db.FindByPath(copy) &&
              db.FindByPath(copy)->guid != db.FindByPath("Assets/Holder.prefab")->guid);
        CHECK(db.FindReferences(path).size() == 2);

        std::string holderGuid = db.FindByPath("Assets/Holder.prefab")->guid.ToString();
        std::vector<std::string> pack = {"Assets/Holder.prefab"};
        for (auto& d : deps) pack.push_back(d);
        fs::path pkg = project / "test.prismpackage";
        std::string err;
        CHECK(db.ExportPackage(pack, pkg, err));
        fs::remove(db.AbsolutePath("Assets/Holder.prefab"), ec);
        fs::remove(db.AbsolutePath("Assets/Holder.prefab.meta"), ec);
        db.Refresh();
        CHECK(!db.FindByPath("Assets/Holder.prefab"));
        std::vector<PackageItem> items;
        CHECK(db.ReadPackage(pkg, items, err) && items.size() == 3);
        int fresh = 0, replace = 0;
        for (auto& it : items) { if (it.status == 0) ++fresh; if (it.status == 1) ++replace; }
        CHECK(fresh == 1 && replace == 2);
        CHECK(db.ImportPackage(items) == 3);
        const AssetRecord* back = db.FindByPath("Assets/Holder.prefab");
        CHECK(back && back->guid.ToString() == holderGuid);   // GUIDs survive the round trip
        CHECK(db.LoadModel(ref) != nullptr);
    }

    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("model smoke test: OK\n");
    else std::printf("model smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
