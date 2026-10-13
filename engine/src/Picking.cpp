#include "prism/Picking.h"

#include "prism/Assets.h"
#include "prism/Components.h"

namespace prism {

// Size of a sprite quad in object space (world units before the object's scale).
static void SpriteLocalSize(SpriteRenderer& sp, float& w, float& h) {
    w = h = 1.0f;
    if (sp.sprite.empty()) return;
    if (auto tex = AssetDatabase::Get().LoadTexture(sp.sprite)) {
        float ppu = std::max(sp.pixelsPerUnit, 0.001f);
        w = (float)tex->width / (float)std::max(sp.columns, 1) / ppu;
        h = (float)tex->height / (float)std::max(sp.rows, 1) / ppu;
    }
}

bool GetObjectBounds(GameObject& go, AABB& out) {
    if (auto* sm = go.GetComponent<SkinnedMeshRenderer>()) {
        // Deformed vertices are not tracked on the CPU: use the bone positions padded by the mesh size.
        auto mesh = AssetDatabase::Get().LoadMesh(sm->mesh);
        if (!mesh || !mesh->bounds.IsValid() || !sm->bones.is_array()) return false;
        AABB b;
        for (const Json& j : sm->bones) {
            ObjectId id = j.is_object() && j.contains("$ref") ? j["$ref"].get<ObjectId>() : 0;
            if (GameObject* bone = id ? go.scene->Find(id) : nullptr) b.Encapsulate(bone->transform->Position());
        }
        if (!b.IsValid()) return false;
        float pad = std::max(Length(mesh->bounds.Extents()) * 0.35f, 0.05f);
        b.Encapsulate(b.min - Vec3{pad, pad, pad});
        b.Encapsulate(b.max + Vec3{pad, pad, pad});
        out = b;
        return true;
    }
    if (auto* sp = go.GetComponent<SpriteRenderer>()) {
        float w, h;
        SpriteLocalSize(*sp, w, h);
        AABB local;
        local.Encapsulate({-w * 0.5f, -h * 0.5f, -0.01f});
        local.Encapsulate({w * 0.5f, h * 0.5f, 0.01f});
        out = local.Transformed(go.transform->LocalToWorld());
        return true;
    }
    if (auto* tr = go.GetComponent<Terrain>()) {
        auto m = tr->GetMesh();
        if (!m || !m->bounds.IsValid()) return false;
        out = m->bounds.Transformed(go.transform->LocalToWorld());
        return true;
    }
    auto* mr = go.GetComponent<MeshRenderer>();
    if (!mr) return false;
    auto mesh = AssetDatabase::Get().LoadMesh(mr->mesh);
    if (!mesh || !mesh->bounds.IsValid()) return false;
    out = mesh->bounds.Transformed(go.transform->LocalToWorld());
    return true;
}

bool GetHierarchyBounds(GameObject& go, AABB& out) {
    bool any = false;
    AABB b;
    if (GetObjectBounds(go, b)) { out.Encapsulate(b); any = true; }
    for (Transform* c : go.transform->Children())
        if (GetHierarchyBounds(*c->gameObject, out)) any = true;
    return any;
}

Ray ScreenRay(const Mat4& view, const Mat4& proj, float nx, float ny) {
    Mat4 inv = (view * proj).Inverse();
    Vec3 nearP = inv.Project({nx, ny, 0.0f});
    Vec3 farP = inv.Project({nx, ny, 1.0f});
    return {nearP, Normalize(farP - nearP)};
}

bool Raycast(Scene& scene, const Ray& ray, RaycastHit& hit, float maxDistance, const std::unordered_set<ObjectId>* ignore) {
    AssetDatabase& db = AssetDatabase::Get();
    float best = maxDistance > 0 ? maxDistance : 1e30f;
    bool found = false;
    for (GameObject* go : scene.Objects()) {
        if (ignore && ignore->count(go->id)) continue;
        if (auto* sm = go->GetComponent<SkinnedMeshRenderer>(); sm && sm->enabled && go->ActiveInHierarchy()) {
            // Skinned meshes are picked by their (padded) bone bounds.
            AABB wb;
            float tb;
            if (GetObjectBounds(*go, wb) && RayAABB(ray, wb, tb) && tb < best) {
                best = tb;
                hit.object = go;
                hit.distance = tb;
                hit.point = ray.At(tb);
                hit.normal = -ray.dir;
                found = true;
            }
            continue;
        }
        if (auto* sp = go->GetComponent<SpriteRenderer>(); sp && sp->enabled && go->ActiveInHierarchy()) {
            // Sprites are picked through their quad: intersect with the object's plane.
            const Mat4& w = go->transform->LocalToWorld();
            Vec3 pos = w.Translation(), normal = Normalize(w.TransformDir({0, 0, 1}));
            float t;
            if (RayPlane(ray, pos, normal, t) && t > 0 && t < best) {
                Vec3 p = ray.At(t);
                Vec3 local = w.Inverse().TransformPoint(p);
                float sw, sh;
                SpriteLocalSize(*sp, sw, sh);
                if (std::fabs(local.x) <= sw * 0.5f && std::fabs(local.y) <= sh * 0.5f) {
                    best = t;
                    hit.object = go;
                    hit.distance = t;
                    hit.point = p;
                    hit.normal = Dot(normal, ray.dir) > 0 ? -normal : normal;
                    found = true;
                }
            }
            continue;
        }
        auto* mr = go->GetComponent<MeshRenderer>();
        auto* terr = mr ? nullptr : go->GetComponent<Terrain>();
        if ((!mr || !mr->enabled) && (!terr || !terr->enabled)) continue;
        if (!go->ActiveInHierarchy()) continue;
        auto mesh = terr ? terr->GetMesh() : db.LoadMesh(mr->mesh);
        if (!mesh || mesh->indices.empty()) continue;

        const Mat4& world = go->transform->LocalToWorld();
        AABB wb = mesh->bounds.Transformed(world);
        float tb;
        if (!RayAABB(ray, wb, tb) || tb > best) continue;

        // Triangle test in object space.
        Mat4 inv = world.Inverse();
        Ray local{inv.TransformPoint(ray.origin), inv.TransformDir(ray.dir)};
        float scale = Length(local.dir);
        if (scale < 1e-12f) continue;
        local.dir = local.dir / scale;  // t is then in object-space units

        float bestLocal = 1e30f;
        Vec3 bestN;
        const auto& v = mesh->vertices;
        const auto& idx = mesh->indices;
        for (size_t i = 0; i + 2 < idx.size(); i += 3) {
            const Vec3 &a = v[idx[i]].position, &b = v[idx[i + 1]].position, &c = v[idx[i + 2]].position;
            float t;
            if (RayTriangle(local, a, b, c, t) && t < bestLocal) {
                bestLocal = t;
                bestN = Normalize(Cross(b - a, c - a));
            }
        }
        if (bestLocal >= 1e29f) continue;
        Vec3 localPoint = local.At(bestLocal);
        Vec3 worldPoint = world.TransformPoint(localPoint);
        float dist = Length(worldPoint - ray.origin);
        if (dist < best) {
            best = dist;
            hit.object = go;
            hit.distance = dist;
            hit.point = worldPoint;
            Vec3 wn = Normalize(inv.Transposed().TransformDir(bestN));
            if (Dot(wn, ray.dir) > 0) wn = -wn;  // face the ray origin
            hit.normal = wn;
            found = true;
        }
    }
    return found;
}

}  // namespace prism
