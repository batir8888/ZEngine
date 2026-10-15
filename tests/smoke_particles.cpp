// Particle system smoke test: emission, lifetime, direction, gravity and rendering.
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/ImageIO.h"
#include "prism/Renderer.h"
#include "prism/Scene.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

int main() {
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    RegisterBuiltinComponents();
    Scene scene;
    GameObject* go = scene.Create("Fountain");
    go->transform->localRotation = Quat::Euler({-90, 0, 0});   // +Z (emission axis) points up
    auto* ps = static_cast<ParticleSystem*>(go->AddComponent("ParticleSystem"));
    ps->rate = 100;
    ps->lifetimeMin = ps->lifetimeMax = 1.0f;
    ps->speedMin = ps->speedMax = 4.0f;
    ps->angle = 5;
    ps->radius = 0.0f;
    ps->sizeMin = ps->sizeMax = 0.5f;
    ps->startColor = {1, 1, 1, 1};
    ps->endColor = {1, 1, 1, 1};
    ps->blend = 1;
    ps->Play();

    const Vec3 noGravity{0, 0, 0};
    for (int i = 0; i < 30; ++i) ps->Simulate(1.0f / 60.0f, noGravity);   // half a second
    CHECK(ps->particles.size() >= 40 && ps->particles.size() <= 60);
    float avgUp = 0;
    for (auto& p : ps->particles) {
        CHECK(p.velocity.y > 3.5f);   // narrow cone around +Y
        avgUp += p.position.y;
    }
    avgUp /= (float)ps->particles.size();
    CHECK(avgUp > 0.5f && avgUp < 2.0f);

    // Particles die after their lifetime once emission stops.
    ps->Stop(false);
    for (int i = 0; i < 90; ++i) ps->Simulate(1.0f / 60.0f, noGravity);
    CHECK(ps->particles.empty());

    // Gravity bends the trajectories downwards.
    ps->gravity = 1.0f;
    ps->Emit(1);
    CHECK(ps->particles.size() == 1);
    float vy0 = ps->particles[0].velocity.y;
    for (int i = 0; i < 30; ++i) ps->Simulate(1.0f / 60.0f, {0, -9.81f, 0});
    CHECK(ps->particles[0].velocity.y < vy0 - 3.0f);

    // Wind zones (FR-WLD-07): a directional zone pushes along its forward axis; externalForces scales it.
    {
        ps->gravity = 0.0f;
        ps->particles.clear();
        GameObject* wz = scene.Create("Wind");
        wz->transform->localRotation = Quat::Euler({0, 90, 0});   // forward = +X
        auto* zone = static_cast<WindZone*>(wz->AddComponent("WindZone"));
        zone->main = 5.0f;
        zone->turbulence = 0.0f;
        zone->pulseMagnitude = 0.0f;
        auto zones = WindZone::Collect(scene);
        CHECK(zones.size() == 1);
        Vec3 w = WindZone::WindAt(zones, {0, 0, 0}, 0);
        CHECK(w.x > 4.9f && std::fabs(w.y) < 1e-3f && std::fabs(w.z) < 1e-3f);
        ps->Emit(1);
        float vx0 = ps->particles[0].velocity.x;
        for (int i = 0; i < 30; ++i) ps->Simulate(1.0f / 60.0f, noGravity, &zones);
        CHECK(ps->particles[0].velocity.x > vx0 + 2.0f);
        ps->externalForces = 0.0f;
        float vx1 = ps->particles[0].velocity.x;
        for (int i = 0; i < 10; ++i) ps->Simulate(1.0f / 60.0f, noGravity, &zones);
        CHECK(std::fabs(ps->particles[0].velocity.x - vx1) < 1e-4f);
        ps->externalForces = 1.0f;
        // Spherical zones only act inside their radius and blow outwards.
        zone->mode = 1;
        zone->radius = 4.0f;
        wz->transform->localPosition = {10, 0, 0};
        wz->transform->MarkDirty();   // local values written directly need MarkDirty (world pose is cached)
        CHECK(Length(WindZone::WindAt(zones, {0, 0, 0}, 0)) < 1e-4f);
        Vec3 inside = WindZone::WindAt(zones, {12, 0, 0}, 0);
        CHECK(inside.x > 0.5f);
        scene.DestroyImmediate(wz);
        ps->particles.clear();
    }

    // Bursts and maxParticles.
    ps->particles.clear();
    ps->maxParticles = 25;
    ps->Emit(100);
    CHECK(ps->particles.size() == 25);

    // Rendering: additive white quads over a black background produce bright pixels above the emitter.
    Renderer r;
    if (r.Init(nullptr, 0, 0)) {
        ps->maxParticles = 1000;
        ps->particles.clear();
        ps->gravity = 0;
        ps->rate = 400;
        ps->sizeMin = ps->sizeMax = 0.4f;
        ps->lifetimeMin = ps->lifetimeMax = 5.0f;
        ps->speedMin = ps->speedMax = 1.0f;
        ps->Play();
        for (int i = 0; i < 30; ++i) ps->Simulate(1.0f / 60.0f, noGravity);
        auto rt = r.CreateRenderTarget(200, 200);
        ViewParams vp;
        vp.view = Mat4::LookAtLH({0, 1, -6}, {0, 1, 0}, {0, 1, 0});
        vp.proj = Mat4::OrthoLH(6, 6, 0.1f, 20);
        vp.cameraPos = {0, 1, -6};
        vp.clearColor = {0, 0, 0, 1};
        vp.useSkybox = false;
        vp.drawDebugLines = false;
        vp.shadows = false;
        r.RenderScene(scene, vp, *rt);
        std::vector<uint8_t> px;
        CHECK(r.ReadbackRGBA(*rt, px));
        int bright = 0, farBright = 0;
        for (int y = 0; y < 200; ++y)
            for (int x = 0; x < 200; ++x) {
                int v = px[((size_t)y * 200 + (size_t)x) * 4];
                if (v > 100) {
                    ++bright;
                    if (x < 20 || x > 180) ++farBright;
                }
            }
        std::printf("bright pixels: %d\n", bright);
        CHECK(bright > 200);
        CHECK(farBright == 0);
        r.Shutdown();
    }

    // ---- sprites: sorting order and sprite-sheet frames --------------------------------------------
    {
        fs::path project = fs::current_path() / "sprite_smoke_project";
        std::error_code ec;
        fs::remove_all(project, ec);
        fs::create_directories(project / "Assets", ec);
        auto& db = AssetDatabase::Get();
        db.SetProjectRoot(project);
        // 2x1 sheet: red | green
        const uint8_t sheet[8] = {255, 0, 0, 255, 0, 255, 0, 255};
        SavePng(project / "Assets" / "sheet.png", 2, 1, sheet);
        db.Refresh();
        std::string tex = db.RefFromPath("Assets/sheet.png");
        CHECK(!tex.empty());

        Scene s2;
        GameObject* a = s2.Create("A");
        auto* sa = static_cast<SpriteRenderer*>(a->AddComponent("SpriteRenderer"));
        sa->sprite = tex;
        sa->columns = 2;
        sa->frame = 0;                  // red
        sa->pixelsPerUnit = 1.0f;       // 1 px = 1 unit: the frame is 1x1 units
        sa->pointFilter = true;
        a->transform->localScale = {3, 3, 1};
        a->transform->localPosition = {-0.5f, 0, 0};
        GameObject* b = s2.Create("B");
        auto* sb = static_cast<SpriteRenderer*>(b->AddComponent("SpriteRenderer"));
        sb->sprite = tex;
        sb->columns = 2;
        sb->frame = 1;                  // green, on top
        sb->pixelsPerUnit = 1.0f;
        sb->pointFilter = true;
        sb->sortingOrder = 5;
        b->transform->localScale = {3, 3, 1};
        b->transform->localPosition = {0.5f, 0, 0};

        Renderer r2;
        if (r2.Init(nullptr, 0, 0)) {
            auto rt = r2.CreateRenderTarget(200, 200);
            ViewParams vp;
            vp.view = Mat4::LookAtLH({0, 0, -6}, {0, 0, 0}, {0, 1, 0});
            vp.proj = Mat4::OrthoLH(6, 6, 0.1f, 20);
            vp.cameraPos = {0, 0, -6};
            vp.clearColor = {0, 0, 0, 1};
            vp.useSkybox = false;
            vp.drawDebugLines = false;
            vp.shadows = false;
            r2.RenderScene(s2, vp, *rt);
            std::vector<uint8_t> px;
            CHECK(r2.ReadbackRGBA(*rt, px));
            auto at = [&](float wx, float wy, int c) {
                int x = (int)((wx + 3.0f) / 6.0f * 200.0f), y = (int)((3.0f - wy) / 6.0f * 200.0f);
                return (int)px[((size_t)y * 200 + (size_t)x) * 4 + (size_t)c];
            };
            // A covers x in [-2, 1], B covers x in [-1, 2]; B (green) is on top in the overlap.
            CHECK(at(-1.5f, 0, 0) > 200 && at(-1.5f, 0, 1) < 40);   // only A: red
            CHECK(at(1.5f, 0, 1) > 200 && at(1.5f, 0, 0) < 40);     // only B: green
            CHECK(at(0.0f, 0, 1) > 200 && at(0.0f, 0, 0) < 40);     // overlap: B wins
            // Swapping the sorting order flips the overlap.
            sa->sortingOrder = 10;
            r2.RenderScene(s2, vp, *rt);
            CHECK(r2.ReadbackRGBA(*rt, px));
            CHECK(at(0.0f, 0, 0) > 200 && at(0.0f, 0, 1) < 40);
            r2.Shutdown();
        }
        fs::remove_all(project, ec);
    }

    // ---- fog and normal maps -----------------------------------------------------------------------------
    {
        fs::path project = fs::current_path() / "fog_smoke_project";
        std::error_code ec;
        fs::remove_all(project, ec);
        fs::create_directories(project / "Assets", ec);
        auto& db = AssetDatabase::Get();
        db.SetProjectRoot(project);
        // Flat tangent-space normals tilted towards +X and towards +Y (OpenGL convention: +Y is up).
        const uint8_t tiltX[16] = {191, 128, 238, 255, 191, 128, 238, 255, 191, 128, 238, 255, 191, 128, 238, 255};
        const uint8_t tiltY[16] = {128, 191, 238, 255, 128, 191, 238, 255, 128, 191, 238, 255, 128, 191, 238, 255};
        SavePng(project / "Assets" / "nx.png", 2, 2, tiltX);
        SavePng(project / "Assets" / "ny.png", 2, 2, tiltY);
        db.Refresh();
        std::string nx = db.RefFromPath("Assets/nx.png"), ny = db.RefFromPath("Assets/ny.png");
        std::string matPath = db.CreateMaterialAsset("Assets", "Bumpy");
        std::string matRef = db.RefFromPath(matPath);
        Material mat;
        mat.color = {0.8f, 0.8f, 0.8f, 1};
        mat.specular = 0.0f;
        mat.normalMap = nx;
        db.SaveMaterial(matRef, mat);

        Renderer r4;
        if (r4.Init(nullptr, 0, 0)) {
            auto rt = r4.CreateRenderTarget(64, 64);
            ViewParams vp;
            vp.view = Mat4::LookAtLH({0, 0, -5}, {0, 0, 0}, {0, 1, 0});
            vp.proj = Mat4::OrthoLH(6, 6, 0.1f, 20);
            vp.cameraPos = {0, 0, -5};
            vp.clearColor = {0, 0, 0, 1};
            vp.useSkybox = false;
            vp.drawDebugLines = false;
            vp.shadows = false;
            auto centre = [&]() {
                std::vector<uint8_t> px;
                r4.ReadbackRGBA(*rt, px);
                return (int)px[((size_t)32 * 64 + 32) * 4];
            };
            auto render = [&](Scene& sc) { r4.RenderScene(sc, vp, *rt); return centre(); };
            auto lightedScene = [&](Vec3 lightTravel, const std::string& normalMap) {
                db.InvalidateCaches();
                Material m = mat;
                m.normalMap = normalMap;
                db.SaveMaterial(matRef, m);
                auto sc = std::make_unique<Scene>();
                sc->settings.ambient = {0, 0, 0, 1};
                GameObject* q = sc->Create("Quad");
                auto* mr = static_cast<MeshRenderer*>(q->AddComponent("MeshRenderer"));
                mr->mesh = "builtin:Quad";
                mr->material = matRef;
                q->transform->localScale = {4, 4, 1};
                GameObject* l = sc->Create("Light");
                auto* li = static_cast<Light*>(l->AddComponent("Light"));
                li->type = 0;
                li->intensity = 1.0f;
                li->shadows = false;
                l->transform->localRotation = Quat::LookRotation(Normalize(lightTravel));
                return sc;
            };
            // Light travelling towards -X comes from the +X side; towards -Y comes from above.
            int fromRight = render(*lightedScene({-1, 0, 0.6f}, nx));
            int fromLeft = render(*lightedScene({1, 0, 0.6f}, nx));
            std::printf("normal map +X: lit from right %d, from left %d\n", fromRight, fromLeft);
            CHECK(fromRight > fromLeft + 15);
            int fromTop = render(*lightedScene({0, -1, 0.6f}, ny));
            int fromBottom = render(*lightedScene({0, 1, 0.6f}, ny));
            std::printf("normal map +Y: lit from top %d, from bottom %d\n", fromTop, fromBottom);
            CHECK(fromTop > fromBottom + 15);

            // Linear fog blends towards the fog colour with distance.
            auto sc = lightedScene({0, 0, 1}, "");
            sc->FindByName("Quad")->GetComponent<MeshRenderer>()->material = "builtin:Unlit";
            sc->FindByName("Quad")->GetComponent<MeshRenderer>()->tint = {0.5f, 0.5f, 0.5f, 1};
            int clear = render(*sc);
            sc->settings.fogMode = 1;
            sc->settings.fogStart = 0;
            sc->settings.fogEnd = 10;
            sc->settings.fogColor = {1, 1, 1, 1};
            int fogged = render(*sc);
            std::printf("fog: %d -> %d\n", clear, fogged);
            CHECK(fogged > clear + 40);
            r4.Shutdown();
        }
        fs::remove_all(project, ec);
    }

    // ---- post processing: exposure scales the HDR image before tone mapping -------------------------------
    {
        Scene s3;
        GameObject* quad = s3.Create("Quad");
        auto* mr = static_cast<MeshRenderer*>(quad->AddComponent("MeshRenderer"));
        mr->mesh = "builtin:Quad";
        mr->material = "builtin:Unlit";
        mr->tint = {0.5f, 0.5f, 0.5f, 1};
        quad->transform->localScale = {4, 4, 1};

        // GPU resources are cached on the shared Mesh/Texture objects and belong to one device; start fresh.
        AssetDatabase::Get().InvalidateCaches();
        Renderer r3;
        if (r3.Init(nullptr, 0, 0)) {
            auto rt = r3.CreateRenderTarget(64, 64);
            ViewParams vp;
            vp.view = Mat4::LookAtLH({0, 0, -5}, {0, 0, 0}, {0, 1, 0});
            vp.proj = Mat4::OrthoLH(6, 6, 0.1f, 20);
            vp.cameraPos = {0, 0, -5};
            vp.clearColor = {0, 0, 0, 1};
            vp.useSkybox = false;
            vp.drawDebugLines = false;
            vp.shadows = false;
            auto centre = [&](int channel) {
                std::vector<uint8_t> px;
                r3.ReadbackRGBA(*rt, px);
                return (int)px[((size_t)32 * 64 + 32) * 4 + (size_t)channel];
            };
            r3.RenderScene(s3, vp, *rt);
            int plain = centre(0);                       // sRGB(0.5^2.2) round trip: ~128
            CHECK(plain > 120 && plain < 136);

            vp.post.enabled = true;
            vp.post.tonemap = 0;
            vp.post.bloom = false;
            vp.post.exposure = 1.0f;
            r3.RenderScene(s3, vp, *rt);
            CHECK(std::abs(centre(0) - plain) <= 3);     // HDR path with identity settings is faithful

            vp.post.exposure = 2.0f;
            r3.RenderScene(s3, vp, *rt);
            int bright = centre(0);                      // linear 0.2176 * 2 -> sRGB ~ 0.68
            std::printf("exposure 2: %d (plain %d)\n", bright, plain);
            CHECK(bright > 165 && bright < 185);

            vp.post.tonemap = 1;                         // ACES + bloom must run without trouble
            vp.post.bloom = true;
            vp.post.bloomThreshold = 0.1f;
            r3.RenderScene(s3, vp, *rt);
            CHECK(centre(0) > 60);
            r3.Shutdown();
        }
    }

    // ---- texture import settings (FR-AST-04) ----------------------------------------------------
    {
        fs::path project = fs::current_path() / "teximport_smoke_project";
        std::error_code ec;
        fs::remove_all(project, ec);
        fs::create_directories(project / "Assets", ec);
        auto& db = AssetDatabase::Get();
        db.SetProjectRoot(project);
        std::vector<uint8_t> big(64 * 32 * 4, 255);
        SavePng(project / "Assets" / "big.png", 64, 32, big.data());
        const uint8_t halves[8] = {0, 0, 0, 255, 255, 255, 255, 255};   // black | white
        SavePng(project / "Assets" / "halves.png", 2, 1, halves);
        db.Refresh();
        std::string bigRef = db.RefFromPath("Assets/big.png");

        auto t0 = db.LoadTexture(bigRef);
        CHECK(t0 && t0->width == 64 && t0->srgb && t0->mipmaps);
        TextureImportSettings s = db.GetTextureImportSettings("Assets/big.png");
        CHECK(s == TextureImportSettings{});   // no importer block yet: defaults
        s.type = TextureImportSettings::NormalMap;
        s.maxSize = 32;
        s.mipmaps = false;
        s.wrap = 1;
        s.filter = 0;
        CHECK(db.SetTextureImportSettings("Assets/big.png", s));
        CHECK(db.GetTextureImportSettings("Assets/big.png") == s);
        db.Refresh();   // rescans keep the importer block
        CHECK(db.GetTextureImportSettings("Assets/big.png") == s);
        auto t1 = db.LoadTexture(bigRef);
        CHECK(t1 && t1 != t0);
        if (t1) {
            CHECK(t1->width == 32 && t1->height == 16 && t1->sourceWidth == 64);
            CHECK(!t1->srgb && !t1->mipmaps && t1->wrapMode == 1 && t1->filterMode == 0);
        }

        // Point vs bilinear filtering of a 2x1 black|white texture stretched over the view.
        std::string halvesRef = db.RefFromPath("Assets/halves.png");
        std::string matPath = db.CreateMaterialAsset("Assets", "Halves");
        std::string matRef = db.RefFromPath(matPath);
        Material mat;
        mat.shader = "Unlit";
        mat.albedoMap = halvesRef;
        db.SaveMaterial(matRef, mat);
        Renderer r5;
        if (r5.Init(nullptr, 0, 0)) {
            auto rt = r5.CreateRenderTarget(64, 64);
            ViewParams vp;
            vp.view = Mat4::LookAtLH({0, 0, -5}, {0, 0, 0}, {0, 1, 0});
            vp.proj = Mat4::OrthoLH(2, 2, 0.1f, 20);
            vp.cameraPos = {0, 0, -5};
            vp.useSkybox = false;
            vp.shadows = false;
            Scene sc;
            GameObject* q = sc.Create("Quad");
            auto* mr = static_cast<MeshRenderer*>(q->AddComponent("MeshRenderer"));
            mr->mesh = "builtin:Quad";
            mr->material = matRef;
            q->transform->localScale = {2, 2, 1};
            auto sample = [&](int filter) {
                TextureImportSettings hs;
                hs.filter = filter;
                hs.mipmaps = false;
                hs.wrap = 1;
                db.SetTextureImportSettings("Assets/halves.png", hs);
                r5.RenderScene(sc, vp, *rt);
                std::vector<uint8_t> px;
                r5.ReadbackRGBA(*rt, px);
                return (int)px[((size_t)32 * 64 + 24) * 4];   // left half, near the middle
            };
            int point = sample(0), bilinear = sample(1);
            std::printf("texture filter at u=0.39: point %d, bilinear %d\n", point, bilinear);
            CHECK(point < 10 && bilinear > 60);
            r5.Shutdown();
        }
    }

    if (g_failures == 0) std::printf("particles smoke test: OK\n");
    else std::printf("particles smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
