// Lighting smoke test: physically based shading (metallic / roughness) and shadows of directional, spot and point lights.
#include <cmath>
#include <cstdio>
#include <filesystem>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"

using namespace prism;
namespace fs = std::filesystem;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

namespace {

// A camera looking along `fwd` at a wall 3 units away; everything is placed in the camera's frame:
// x to the right, y up, z along the view (the camera is at z = -8).
struct Rig {
    Vec3 fwd, up, right;
    Rig(Vec3 f, Vec3 u) : fwd(Normalize(f)), up(Normalize(u)), right(Cross(Normalize(u), Normalize(f))) {}
    Vec3 P(float x, float y, float z) const { return right * x + up * y + fwd * z; }
    Quat Rot() const { return Quat::LookRotation(fwd, up); }
};

constexpr int kSize = 64;

struct Harness {
    Renderer r;
    std::shared_ptr<RenderTarget> rt;
    bool ok = false;
    Harness() {
        AssetDatabase::Get().InvalidateCaches();
        if (!r.Init(nullptr, 0, 0)) return;
        rt = r.CreateRenderTarget(kSize, kSize);
        ok = true;
    }
    ~Harness() { r.Shutdown(); }

    // Renders `sc` from the rig's camera and returns the pixels.
    std::vector<uint8_t> Render(Scene& sc, const Rig& rig, bool shadows) {
        ViewParams vp;
        Vec3 cam = rig.P(0, 0, -8);
        vp.view = Mat4::LookAtLH(cam, cam + rig.fwd, rig.up);
        vp.proj = Mat4::OrthoLH(12, 12, 0.1f, 30);
        vp.cameraPos = cam;
        vp.clearColor = {0, 0, 0, 1};
        vp.useSkybox = false;
        vp.drawDebugLines = false;
        vp.shadows = shadows;
        r.RenderScene(sc, vp, *rt);
        std::vector<uint8_t> px;
        r.ReadbackRGBA(*rt, px);
        return px;
    }
};

// Red channel of the pixel showing the rig's (x, y) on the wall.
int At(const std::vector<uint8_t>& px, float x, float y, int channel = 0) {
    int col = (int)std::lround(kSize * 0.5f + x * kSize / 12.0f);
    int row = (int)std::lround(kSize * 0.5f - y * kSize / 12.0f);
    col = std::clamp(col, 0, kSize - 1);
    row = std::clamp(row, 0, kSize - 1);
    return px[((size_t)row * kSize + col) * 4 + (size_t)channel];
}

// A wall behind a small occluder and one light in front of both; the occluder's shadow falls to the right of it.
std::unique_ptr<Scene> ShadowScene(const Rig& rig, int lightType, bool shadows, bool wallReceives = true) {
    auto sc = std::make_unique<Scene>();
    sc->settings.ambient = {0, 0, 0, 1};
    GameObject* wall = sc->Create("Wall");
    auto* wr = static_cast<MeshRenderer*>(wall->AddComponent("MeshRenderer"));
    wr->mesh = "builtin:Quad";
    wr->receiveShadows = wallReceives;
    wall->transform->localPosition = rig.P(0, 0, 3);
    wall->transform->localRotation = rig.Rot();
    wall->transform->localScale = {12, 12, 1};
    GameObject* block = sc->Create("Block");
    auto* br = static_cast<MeshRenderer*>(block->AddComponent("MeshRenderer"));
    br->mesh = "builtin:Cube";
    block->transform->localPosition = rig.P(0.5f, 0, -1.5f);
    block->transform->localScale = {0.4f, 0.4f, 0.4f};
    GameObject* l = sc->Create("Light");
    auto* li = static_cast<Light*>(l->AddComponent("Light"));
    li->type = lightType;
    li->intensity = 1.0f;
    li->range = 30.0f;
    li->spotAngle = 80.0f;
    li->shadows = shadows;
    // A directional light is tilted so that the block's shadow falls beside it, where the camera sees the wall.
    l->transform->localRotation = lightType == 0 ? Quat::LookRotation(rig.fwd + rig.right * 0.25f, rig.up) : rig.Rot();
    l->transform->localPosition = lightType == 0 ? rig.P(0, 0, -6) : rig.P(0, 0, -3);
    return sc;
}

}  // namespace

int main() {
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    RegisterBuiltinComponents();

    // ---- material data: round trip and conversion of old Blinn-Phong materials -------------------------------
    {
        Material m;
        m.metallic = 0.75f;
        m.roughness = 0.2f;
        m.metallicRoughnessMap = "mr-ref";
        m.occlusionMap = "ao-ref";
        m.occlusionStrength = 0.5f;
        auto back = Material::FromJson(m.ToJson(), "m");
        CHECK(std::fabs(back->metallic - 0.75f) < 1e-5f && std::fabs(back->roughness - 0.2f) < 1e-5f);
        CHECK(back->metallicRoughnessMap == "mr-ref" && back->occlusionMap == "ao-ref" && std::fabs(back->occlusionStrength - 0.5f) < 1e-5f);

        Json legacy = Json::object();
        legacy["shininess"] = 32.0f;   // a material saved before physically based shading
        auto old = Material::FromJson(legacy, "old");
        CHECK(old->metallic == 0.0f && old->roughness > 0.45f && old->roughness < 0.55f);
        legacy["shininess"] = 256.0f;
        CHECK(Material::FromJson(legacy, "sharp")->roughness < old->roughness - 0.15f);
    }

    fs::path project = fs::current_path() / "lighting_smoke_project";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets", ec);
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    std::string matRef = db.RefFromPath(db.CreateMaterialAsset("Assets", "Pbr"));

    // ---- PBR: metals have no diffuse, roughness widens the highlight -------------------------------------
    {
        Harness h;
        if (h.ok) {
            Rig rig({0, 0, 1}, {0, 1, 0});
            auto lit = [&](float metallic, float roughness, Vec3 lightTravel) {
                Material m;
                m.color = {0.8f, 0.8f, 0.8f, 1};
                m.metallic = metallic;
                m.roughness = roughness;
                db.InvalidateCaches();
                db.SaveMaterial(matRef, m);
                Scene sc;
                sc.settings.ambient = {0, 0, 0, 1};
                GameObject* q = sc.Create("Quad");
                auto* mr = static_cast<MeshRenderer*>(q->AddComponent("MeshRenderer"));
                mr->mesh = "builtin:Quad";
                mr->material = matRef;
                q->transform->localScale = {12, 12, 1};
                GameObject* l = sc.Create("Light");
                auto* li = static_cast<Light*>(l->AddComponent("Light"));
                li->type = 0;
                li->shadows = false;
                l->transform->localRotation = Quat::LookRotation(Normalize(lightTravel));
                return At(h.Render(sc, rig, false), 0, 0);
            };
            // Light from the upper right: the half vector is 30 degrees away from the normal.
            int dielectric = lit(0.0f, 0.9f, {-0.866f, 0, 0.5f});
            int metal = lit(1.0f, 0.9f, {-0.866f, 0, 0.5f});
            std::printf("rough surface under a tilted light: dielectric %d, metal %d\n", dielectric, metal);
            CHECK(dielectric > metal + 30);

            // Light straight along the view: the highlight is at its strongest; a smooth metal is much brighter than a rough one.
            int smooth = lit(1.0f, 0.1f, {0, 0, 1});
            int rough = lit(1.0f, 0.9f, {0, 0, 1});
            std::printf("highlight: smooth %d, rough %d\n", smooth, rough);
            CHECK(smooth > rough + 30);

            // A smooth metal reflects the sky even where no light shines: ambient only.
            Material m;
            m.color = {1, 1, 1, 1};
            m.metallic = 1.0f;
            m.roughness = 0.3f;
            db.InvalidateCaches();
            db.SaveMaterial(matRef, m);
            Scene sc;
            sc.settings.ambient = {0, 0, 0, 1};
            sc.settings.skyTop = sc.settings.skyHorizon = sc.settings.skyGround = {0.8f, 0.8f, 0.8f, 1};
            GameObject* q = sc.Create("Quad");
            auto* mr = static_cast<MeshRenderer*>(q->AddComponent("MeshRenderer"));
            mr->mesh = "builtin:Quad";
            mr->material = matRef;
            q->transform->localScale = {12, 12, 1};
            int reflected = At(h.Render(sc, rig, false), 0, 0);
            std::printf("metal under a bright sky, no lights: %d\n", reflected);
            CHECK(reflected > 100);
            mr->material = "builtin:Default";
            m.metallic = 0.0f;
            db.InvalidateCaches();
            db.SaveMaterial(matRef, m);
            mr->material = matRef;
            int plastic = At(h.Render(sc, rig, false), 0, 0);
            std::printf("dielectric under the same sky: %d\n", plastic);
            CHECK(plastic < reflected - 40);
        }
    }

    // ---- shadows: directional, spot and point lights -------------------------------------------------------
    {
        Harness h;
        if (h.ok) {
            Rig rig({0, 0, 1}, {0, 1, 0});
            const float kShadowX = 1.6f, kLitX = -2.0f;
            const char* names[] = {"directional", "point", "spot"};
            // The block (x 0.3..0.7) shades the wall around x = 1.6 for all three light types.
            for (int type : {0, 1, 2}) {
                auto off = h.Render(*ShadowScene(rig, type, false), rig, false);
                auto on = h.Render(*ShadowScene(rig, type, true), rig, true);
                int litOff = At(off, kShadowX, 0), litOn = At(on, kShadowX, 0);
                int farOff = At(off, kLitX, 0), farOn = At(on, kLitX, 0);
                std::printf("%s shadow at x=1.6: off %d, on %d; unshadowed side: off %d, on %d\n", names[type], litOff, litOn, farOff, farOn);
                CHECK(litOff > 80);
                CHECK(litOn < litOff - 50);               // the block shades the wall
                CHECK(std::abs(farOn - farOff) <= 3);     // the rest of the wall is unchanged
                // A wall that does not receive shadows stays lit; a light with zero strength casts none.
                auto noRecv = h.Render(*ShadowScene(rig, type, true, false), rig, true);
                CHECK(At(noRecv, kShadowX, 0) > litOff - 6);
                auto sc = ShadowScene(rig, type, true);
                static_cast<Light*>(sc->FindByName("Light")->GetComponent<Light>())->shadowStrength = 0.0f;
                CHECK(At(h.Render(*sc, rig, true), kShadowX, 0) > litOff - 6);
            }
            // Point light: the six cube faces. The same arrangement seen along every axis must shade the wall.
            struct Axis { Vec3 f, u; const char* name; };
            const Axis axes[] = {{{0, 0, 1}, {0, 1, 0}, "+Z"}, {{0, 0, -1}, {0, 1, 0}, "-Z"}, {{1, 0, 0}, {0, 1, 0}, "+X"},
                                 {{-1, 0, 0}, {0, 1, 0}, "-X"}, {{0, 1, 0}, {0, 0, 1}, "+Y"}, {{0, -1, 0}, {0, 0, 1}, "-Y"}};
            for (const Axis& ax : axes) {
                Rig rg(ax.f, ax.u);
                auto off = h.Render(*ShadowScene(rg, 1, false), rg, false);
                auto on = h.Render(*ShadowScene(rg, 1, true), rg, true);
                int a = At(off, kShadowX, 0), b = At(on, kShadowX, 0);
                std::printf("point light towards %s: off %d, on %d\n", ax.name, a, b);
                CHECK(a > 80 && b < a - 50);
            }
        }
    }

    fs::remove_all(project, ec);
    if (g_failures == 0) std::printf("lighting smoke test: OK\n");
    else std::printf("lighting smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
