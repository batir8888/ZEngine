#include "prism/Navigation.h"

#include <algorithm>
#include <cfloat>
#include <chrono>
#include <climits>
#include <queue>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/Engine.h"

namespace prism {

namespace {
constexpr int kDX[8] = {1, 1, 0, -1, -1, -1, 0, 1};
constexpr int kDZ[8] = {0, 1, 1, 1, 0, -1, -1, -1};
constexpr float kNoCeiling = 1e9f;

int DirOf(int dx, int dz) {
    for (int d = 0; d < 8; ++d) if (kDX[d] == dx && kDZ[d] == dz) return d;
    return -1;
}

float LengthXZ(Vec3 v) { return std::sqrt(v.x * v.x + v.z * v.z); }
}  // namespace

// ============================================================================ data
void NavMeshData::BuildLinks() {
    const float step = settings.stepHeight, height = settings.agentHeight;
    size_t n = spans.size();
    links.assign(n * 8, -1);
    spanX.assign(n, 0);
    spanZ.assign(n, 0);
    for (int z = 0; z < depth; ++z)
        for (int x = 0; x < width; ++x) {
            int c = Column(x, z);
            for (uint32_t s = columns[c]; s < columns[c + 1]; ++s) { spanX[s] = x; spanZ[s] = z; }
        }
    auto connect = [&](uint32_t s, int nx, int nz) -> int {
        if (!InGrid(nx, nz)) return -1;
        int nc = Column(nx, nz);
        int best = -1;
        float bestDy = FLT_MAX;
        for (uint32_t t = columns[nc]; t < columns[nc + 1]; ++t) {
            float dy = std::fabs(spans[t].y - spans[s].y);
            if (dy > step) continue;
            float clearance = std::min(spans[t].top, spans[s].top) - std::max(spans[t].y, spans[s].y);
            if (clearance < height) continue;
            if (dy < bestDy) { bestDy = dy; best = (int)t; }
        }
        return best;
    };
    for (uint32_t s = 0; s < n; ++s)
        for (int d = 0; d < 8; d += 2) links[s * 8 + d] = connect(s, spanX[s] + kDX[d], spanZ[s] + kDZ[d]);
    // Diagonals only where both orthogonal neighbours exist (no squeezing past corners).
    for (uint32_t s = 0; s < n; ++s)
        for (int d = 1; d < 8; d += 2) {
            int a = links[s * 8 + (d - 1)], b = links[s * 8 + ((d + 1) & 7)];
            if (a < 0 || b < 0) continue;
            links[s * 8 + d] = connect(s, spanX[s] + kDX[d], spanZ[s] + kDZ[d]);
        }
}

int NavMeshData::SpanAt(Vec3 p, float vertical) const {
    if (width <= 0) return -1;
    int x = (int)std::floor((p.x - origin.x) / cell), z = (int)std::floor((p.z - origin.z) / cell);
    if (!InGrid(x, z)) return -1;
    int c = Column(x, z), best = -1;
    float bestDy = FLT_MAX;
    for (uint32_t s = columns[c]; s < columns[c + 1]; ++s) {
        float dy = std::fabs(p.y - spans[s].y);
        if (dy <= vertical && dy < bestDy) { bestDy = dy; best = (int)s; }
    }
    return best;
}

Vec3 NavMeshData::SpanPosition(int s) const {
    return {origin.x + (spanX[s] + 0.5f) * cell, spans[s].y, origin.z + (spanZ[s] + 0.5f) * cell};
}

AABB NavMeshData::Bounds() const {
    AABB b;
    if (spans.empty()) return b;
    float lo = FLT_MAX, hi = -FLT_MAX;
    for (auto& s : spans) { lo = std::min(lo, s.y); hi = std::max(hi, s.y); }
    b.Encapsulate({origin.x, lo, origin.z});
    b.Encapsulate({origin.x + width * cell, hi, origin.z + depth * cell});
    return b;
}

Json NavMeshData::ToJson() const {
    Json j = Json::object();
    j["format"] = "prism.navmesh";
    j["version"] = 1;
    j["settings"] = Json::object({{"agentRadius", settings.agentRadius}, {"agentHeight", settings.agentHeight}, {"maxSlope", settings.maxSlope},
                                  {"stepHeight", settings.stepHeight}, {"cellSize", settings.cellSize}, {"cellHeight", settings.cellHeight}});
    j["origin"] = Json::array({origin.x, origin.y, origin.z});
    j["width"] = width;
    j["depth"] = depth;
    j["cell"] = cell;
    j["columns"] = Base64Encode(reinterpret_cast<const uint8_t*>(columns.data()), columns.size() * sizeof(uint32_t));
    std::vector<uint8_t> packed(spans.size() * 9);
    for (size_t i = 0; i < spans.size(); ++i) {
        std::memcpy(&packed[i * 9], &spans[i].y, 4);
        std::memcpy(&packed[i * 9 + 4], &spans[i].top, 4);
        packed[i * 9 + 8] = spans[i].area;
    }
    j["spans"] = Base64Encode(packed.data(), packed.size());
    return j;
}

bool NavMeshData::FromJson(const Json& j, NavMeshData& d) {
    if (!j.is_object() || j.value("format", std::string()) != "prism.navmesh") return false;
    const Json& s = j.contains("settings") ? j["settings"] : Json::object();
    d.settings.agentRadius = s.value("agentRadius", 0.5f);
    d.settings.agentHeight = s.value("agentHeight", 2.0f);
    d.settings.maxSlope = s.value("maxSlope", 45.0f);
    d.settings.stepHeight = s.value("stepHeight", 0.4f);
    d.settings.cellSize = s.value("cellSize", 0.0f);
    d.settings.cellHeight = s.value("cellHeight", 0.05f);
    if (j.contains("origin") && j["origin"].size() == 3) d.origin = {j["origin"][0].get<float>(), j["origin"][1].get<float>(), j["origin"][2].get<float>()};
    d.width = j.value("width", 0);
    d.depth = j.value("depth", 0);
    d.cell = j.value("cell", 0.2f);
    std::vector<uint8_t> cols, packed;
    if (!Base64Decode(j.value("columns", std::string()), cols) || !Base64Decode(j.value("spans", std::string()), packed)) return false;
    if (cols.size() != (size_t)(d.width * d.depth + 1) * 4 || packed.size() % 9 != 0) return false;
    d.columns.resize(cols.size() / 4);
    std::memcpy(d.columns.data(), cols.data(), cols.size());
    d.spans.resize(packed.size() / 9);
    for (size_t i = 0; i < d.spans.size(); ++i) {
        std::memcpy(&d.spans[i].y, &packed[i * 9], 4);
        std::memcpy(&d.spans[i].top, &packed[i * 9 + 4], 4);
        d.spans[i].area = packed[i * 9 + 8];
    }
    if (d.columns.back() != d.spans.size()) return false;
    d.BuildLinks();
    return true;
}

// ============================================================================ components
void NavMeshSurface::Describe(IArchive& ar) {
    static const char* kCollect[] = {"All Objects", "Volume", "Current Object Hierarchy"};
    static const char* kGeometry[] = {"Render Meshes", "Physics Colliders"};
    ar.Float(PRange("agentRadius", 0.05f, 5), build.agentRadius);
    ar.Float(PRange("agentHeight", 0.1f, 10), build.agentHeight);
    ar.Float(PRange("maxSlope", 0, 60), build.maxSlope);
    ar.Float(PRange("stepHeight", 0, 2), build.stepHeight);
    ar.Float(PRange("cellSize", 0, 1), build.cellSize);
    ar.Choice(P("collectObjects"), collectObjects, kCollect, 3);
    ar.Vector(P("center"), center);
    ar.Vector(P("size"), size);
    ar.Choice(P("useGeometry"), useGeometry, kGeometry, 2);
    PropInfo lm = P("layerMask");
    lm.layerMask = true;
    ar.Int(lm, layerMask);
    ar.Int(PRange("defaultArea", 0, kNavMaxAreas - 1), defaultArea);
    PropInfo d = PAsset("navMeshData", "NavMesh");
    d.readOnly = true;
    ar.AssetRef(d, navMeshData);
}

void NavMeshModifier::Describe(IArchive& ar) {
    ar.Bool(P("overrideArea"), overrideArea);
    ar.Int(PRange("area", 0, kNavMaxAreas - 1), area);
    ar.Bool(P("ignoreFromBuild"), ignoreFromBuild);
    ar.Bool(P("applyToChildren"), applyToChildren);
}

void NavMeshModifierVolume::Describe(IArchive& ar) {
    ar.Vector(P("center"), center);
    ar.Vector(P("size"), size);
    ar.Int(PRange("area", 0, kNavMaxAreas - 1), area);
}

void OffMeshLink::Describe(IArchive& ar) {
    ar.ObjectRef(P("startTransform"), startTransform);
    ar.ObjectRef(P("endTransform"), endTransform);
    ar.Bool(P("biDirectional"), biDirectional);
    ar.Bool(P("activated"), activated);
    ar.Float(P("costOverride"), costOverride);
    ar.Int(PRange("area", 0, kNavMaxAreas - 1), area);
}

void OffMeshLink::RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) {
    startTransform = map(startTransform);
    endTransform = map(endTransform);
}

void NavMeshObstacle::Describe(IArchive& ar) {
    static const char* kShapes[] = {"Capsule", "Box"};
    ar.Choice(P("shape"), shape, kShapes, 2);
    ar.Vector(P("center"), center);
    ar.Vector(P("size"), size);
    ar.Bool(P("carve"), carve);
    ar.Float(PRange("moveThreshold", 0, 2), moveThreshold);
}

void NavMeshAgent::Describe(IArchive& ar) {
    ar.Float(PRange("speed", 0, 50), speed);
    ar.Float(PRange("angularSpeed", 0, 1000), angularSpeed);
    ar.Float(PRange("acceleration", 0, 100), acceleration);
    ar.Float(PRange("stoppingDistance", 0, 10), stoppingDistance);
    ar.Bool(P("autoBraking"), autoBraking);
    ar.Float(PRange("radius", 0.05f, 5), radius);
    ar.Float(PRange("height", 0.1f, 10), height);
    ar.Float(P("baseOffset"), baseOffset);
    ar.Int(PRange("avoidancePriority", 0, 99), avoidancePriority);
    ar.Int(P("areaMask"), areaMask);
    ar.Bool(P("updatePosition"), updatePosition);
    ar.Bool(P("updateRotation"), updateRotation);
    ar.Bool(P("autoTraverseOffMeshLink"), autoTraverseOffMeshLink);
    ar.Bool(P("autoRepath"), autoRepath);
}

void RegisterNavigationComponents() {
    ComponentRegistry::Register<NavMeshSurface>("NavMeshSurface");
    ComponentRegistry::Register<NavMeshModifier>("NavMeshModifier");
    ComponentRegistry::Register<NavMeshModifierVolume>("NavMeshModifierVolume");
    ComponentRegistry::Register<OffMeshLink>("OffMeshLink");
    ComponentRegistry::Register<NavMeshObstacle>("NavMeshObstacle");
    ComponentRegistry::Register<NavMeshAgent>("NavMeshAgent");
}

// ============================================================================ baking
namespace {

struct Tri {
    Vec3 v[3];
    int area;
};

void AddMesh(const Mesh& mesh, const Mat4& m, int area, std::vector<Tri>& out) {
    for (size_t i = 0; i + 2 < mesh.indices.size(); i += 3) {
        Tri t;
        for (int k = 0; k < 3; ++k) t.v[k] = m.TransformPoint(mesh.vertices[mesh.indices[i + k]].position);
        t.area = area;
        out.push_back(t);
    }
}

void AddBox(Vec3 c, Vec3 s, const Mat4& m, int area, std::vector<Tri>& out) {
    Vec3 h = s * 0.5f;
    Vec3 p[8];
    for (int i = 0; i < 8; ++i) p[i] = m.TransformPoint({c.x + ((i & 1) ? h.x : -h.x), c.y + ((i & 2) ? h.y : -h.y), c.z + ((i & 4) ? h.z : -h.z)});
    static const int f[12][3] = {{0, 1, 3}, {0, 3, 2}, {4, 6, 7}, {4, 7, 5}, {0, 4, 5}, {0, 5, 1},
                                 {2, 3, 7}, {2, 7, 6}, {0, 2, 6}, {0, 6, 4}, {1, 5, 7}, {1, 7, 3}};
    for (auto& t : f) out.push_back({{p[t[0]], p[t[1]], p[t[2]]}, area});
}

// Sphere (stretch = 0) or capsule (the halves move apart by `stretch`).
void AddRound(Vec3 c, float r, float stretch, const Mat4& m, int area, std::vector<Tri>& out) {
    const int seg = 12, rings = 8;
    auto pt = [&](int ring, int s) {
        float th = (float)ring / rings * 3.14159265f, ph = (float)s / seg * 6.2831853f;
        Vec3 p{std::sin(th) * std::cos(ph) * r, std::cos(th) * r, std::sin(th) * std::sin(ph) * r};
        p.y += ring <= rings / 2 ? stretch : -stretch;
        return m.TransformPoint(p + c);
    };
    for (int ring = 0; ring < rings; ++ring)
        for (int s = 0; s < seg; ++s) {
            Vec3 a = pt(ring, s), b = pt(ring + 1, s), cc = pt(ring + 1, s + 1), d = pt(ring, s + 1);
            out.push_back({{a, b, cc}, area});
            out.push_back({{a, cc, d}, area});
        }
}

bool IsUnder(GameObject* go, GameObject* root) {
    for (Transform* t = go->transform; t; t = t->Parent())
        if (t->gameObject == root) return true;
    return false;
}

void CollectGeometry(Scene& scene, NavMeshSurface& surface, std::vector<Tri>& out, AABB* volumeOut) {
    auto& db = AssetDatabase::Get();
    GameObject* root = surface.gameObject;
    AABB volume;
    if (surface.collectObjects == 1) {
        Mat4 m = root->transform->LocalToWorld();
        Vec3 h = surface.size * 0.5f;
        for (int i = 0; i < 8; ++i)
            volume.Encapsulate(m.TransformPoint({surface.center.x + ((i & 1) ? h.x : -h.x), surface.center.y + ((i & 2) ? h.y : -h.y),
                                                 surface.center.z + ((i & 4) ? h.z : -h.z)}));
        if (volumeOut) *volumeOut = volume;
    }
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy()) continue;
        if (!((uint32_t)surface.layerMask & (1u << (go->layer & 31)))) continue;
        if (surface.collectObjects == 2 && !IsUnder(go, root)) continue;
        if (go->GetComponent<NavMeshAgent>()) continue;   // agents move; they are not walkable geometry
        int area = surface.defaultArea;
        bool ignore = false;
        for (Transform* t = go->transform; t; t = t->Parent()) {
            auto* mod = t->gameObject->GetComponent<NavMeshModifier>();
            if (!mod || !mod->enabled || (t->gameObject != go && !mod->applyToChildren)) continue;
            if (mod->ignoreFromBuild) ignore = true;
            if (mod->overrideArea) area = mod->area;
            break;
        }
        if (ignore) continue;
        size_t before = out.size();
        Mat4 m = go->transform->LocalToWorld();
        if (surface.useGeometry == 0) {
            if (auto* mr = go->GetComponent<MeshRenderer>(); mr && mr->enabled)
                if (auto mesh = db.LoadMesh(mr->mesh)) AddMesh(*mesh, m, area, out);
        } else {
            if (auto* c = go->GetComponent<BoxCollider>(); c && c->enabled && !c->isTrigger) AddBox(c->center, c->size, m, area, out);
            if (auto* c = go->GetComponent<SphereCollider>(); c && c->enabled && !c->isTrigger) AddRound(c->center, c->radius, 0, m, area, out);
            if (auto* c = go->GetComponent<CapsuleCollider>(); c && c->enabled && !c->isTrigger)
                AddRound(c->center, c->radius, std::max(0.0f, c->height * 0.5f - c->radius), m, area, out);
            if (auto* c = go->GetComponent<MeshCollider>(); c && c->enabled && !c->isTrigger) {
                std::string ref = c->mesh;
                if (ref.empty())
                    if (auto* mr = go->GetComponent<MeshRenderer>()) ref = mr->mesh;
                if (auto mesh = db.LoadMesh(ref)) AddMesh(*mesh, m, area, out);
            }
        }
        if (auto* terrain = go->GetComponent<Terrain>(); terrain && terrain->enabled)
            if (auto mesh = terrain->GetMesh()) AddMesh(*mesh, m, area, out);
        if (surface.collectObjects == 1) {
            // Keep triangles touching the volume.
            out.erase(std::remove_if(out.begin() + (ptrdiff_t)before, out.end(), [&](const Tri& t) {
                          AABB b;
                          for (auto& v : t.v) b.Encapsulate(v);
                          return b.max.x < volume.min.x || b.min.x > volume.max.x || b.max.y < volume.min.y || b.min.y > volume.max.y ||
                                 b.max.z < volume.min.z || b.min.z > volume.max.z;
                      }),
                      out.end());
        }
    }
}

// Splits a convex polygon by the plane coord[axis] = d into the part below and the part above.
void DividePoly(const std::vector<Vec3>& in, std::vector<Vec3>& below, std::vector<Vec3>& above, float d, int axis) {
    below.clear();
    above.clear();
    auto coord = [axis](const Vec3& v) { return axis == 0 ? v.x : v.z; };
    size_t n = in.size();
    for (size_t i = 0, j = n - 1; i < n; j = i, ++i) {
        float di = d - coord(in[i]), dj = d - coord(in[j]);
        bool ina = dj >= 0, inb = di >= 0;
        if (ina != inb) {
            float s = dj / (dj - di);
            Vec3 p = in[j] + (in[i] - in[j]) * s;
            below.push_back(p);
            above.push_back(p);
            if (di > 0) below.push_back(in[i]);
            else if (di < 0) above.push_back(in[i]);
        } else {
            if (di >= 0) {
                below.push_back(in[i]);
                if (di != 0) continue;
            }
            above.push_back(in[i]);
        }
    }
}

struct Solid {
    int smin, smax;
    uint8_t area;   // 0 = not walkable, else area id + 1
};

void AddSolid(std::vector<Solid>& col, Solid n, int mergeThreshold) {
    std::vector<Solid> out;
    out.reserve(col.size() + 1);
    bool placed = false;
    for (const Solid& s : col) {
        if (s.smax < n.smin) { out.push_back(s); continue; }
        if (s.smin > n.smax) {
            if (!placed) { out.push_back(n); placed = true; }
            out.push_back(s);
            continue;
        }
        // Overlap: merge, keeping the walkable flag of the higher top (both when the tops are close).
        if (std::abs(s.smax - n.smax) <= mergeThreshold) n.area = std::max(n.area, s.area);
        else if (s.smax > n.smax) n.area = s.area;
        n.smin = std::min(n.smin, s.smin);
        n.smax = std::max(n.smax, s.smax);
    }
    if (!placed) out.push_back(n);
    col.swap(out);
}

}  // namespace

std::shared_ptr<NavMeshData> NavigationSystem::Bake(Scene& scene, NavMeshSurface& surface, std::string* report) {
    auto t0 = std::chrono::steady_clock::now();
    std::vector<Tri> tris;
    AABB volume;
    CollectGeometry(scene, surface, tris, &volume);
    if (tris.empty()) {
        if (report) *report = "No geometry to bake";
        return nullptr;
    }
    NavBuildSettings bs = surface.build;
    bs.agentRadius = std::max(bs.agentRadius, 0.01f);
    auto data = std::make_shared<NavMeshData>();
    data->settings = bs;
    float cs = bs.cellSize > 0 ? bs.cellSize : std::max(bs.agentRadius / 3.0f, 0.05f);
    const float ch = std::max(bs.cellHeight, 0.01f);
    AABB b;
    for (auto& t : tris) for (auto& v : t.v) b.Encapsulate(v);
    if (surface.collectObjects == 1) {
        b.min = Max(b.min, volume.min);
        b.max = Min(b.max, volume.max);
    }
    b.min = b.min - Vec3{cs, ch, cs};
    b.max = b.max + Vec3{cs, ch, cs};
    // Keep grids reasonable: coarser cells for huge levels.
    while ((b.max.x - b.min.x) / cs * (b.max.z - b.min.z) / cs > 4.0e6f) cs *= 1.5f;
    int w = std::max(1, (int)std::ceil((b.max.x - b.min.x) / cs)), d = std::max(1, (int)std::ceil((b.max.z - b.min.z) / cs));
    int hmax = std::max(1, (int)std::ceil((b.max.y - b.min.y) / ch));
    std::vector<std::vector<Solid>> cols((size_t)w * d);
    const float walkableY = std::cos(bs.maxSlope * kDeg2Rad);
    const int merge = std::max(1, (int)std::floor(bs.stepHeight / ch));

    std::vector<Vec3> poly, row, rest, cellPoly, rowRest;
    for (const Tri& t : tris) {
        Vec3 n = Cross(t.v[1] - t.v[0], t.v[2] - t.v[0]);
        float len = Length(n);
        if (len < 1e-12f) continue;
        bool walkable = std::fabs(n.y / len) >= walkableY && t.area != kNavAreaNotWalkable;
        uint8_t area = walkable ? (uint8_t)(t.area + 1) : 0;
        float minX = std::min({t.v[0].x, t.v[1].x, t.v[2].x}), maxX = std::max({t.v[0].x, t.v[1].x, t.v[2].x});
        float minZ = std::min({t.v[0].z, t.v[1].z, t.v[2].z}), maxZ = std::max({t.v[0].z, t.v[1].z, t.v[2].z});
        int z0 = std::clamp((int)std::floor((minZ - b.min.z) / cs), 0, d - 1), z1 = std::clamp((int)std::floor((maxZ - b.min.z) / cs), 0, d - 1);
        poly.assign(t.v, t.v + 3);
        for (int z = z0; z <= z1 && poly.size() >= 3; ++z) {
            DividePoly(poly, row, rest, b.min.z + (z + 1) * cs, 2);
            poly.swap(rest);
            if (row.size() < 3) continue;
            float rminX = FLT_MAX, rmaxX = -FLT_MAX;
            for (auto& v : row) { rminX = std::min(rminX, v.x); rmaxX = std::max(rmaxX, v.x); }
            int x0 = std::clamp((int)std::floor((rminX - b.min.x) / cs), 0, w - 1), x1 = std::clamp((int)std::floor((rmaxX - b.min.x) / cs), 0, w - 1);
            for (int x = x0; x <= x1 && row.size() >= 3; ++x) {
                DividePoly(row, cellPoly, rowRest, b.min.x + (x + 1) * cs, 0);
                row.swap(rowRest);
                if (cellPoly.size() < 3) continue;
                float ymin = FLT_MAX, ymax = -FLT_MAX;
                for (auto& v : cellPoly) { ymin = std::min(ymin, v.y); ymax = std::max(ymax, v.y); }
                int smin = std::clamp((int)std::floor((ymin - b.min.y) / ch), 0, hmax), smax = std::clamp((int)std::ceil((ymax - b.min.y) / ch), smin + 1, hmax + 1);
                AddSolid(cols[(size_t)z * w + x], {smin, smax, area}, merge);
            }
        }
    }

    // Floors with enough head room.
    data->origin = b.min;
    data->width = w;
    data->depth = d;
    data->cell = cs;
    data->columns.assign((size_t)w * d + 1, 0);
    for (int c = 0; c < w * d; ++c) {
        const auto& v = cols[c];
        data->columns[c] = (uint32_t)data->spans.size();
        for (size_t i = 0; i < v.size(); ++i) {
            if (v[i].area == 0) continue;
            float y = b.min.y + v[i].smax * ch;
            float top = i + 1 < v.size() ? b.min.y + v[i + 1].smin * ch : kNoCeiling;
            if (top - y < bs.agentHeight) continue;
            data->spans.push_back({y, top, (uint8_t)(v[i].area - 1)});
        }
    }
    data->columns[(size_t)w * d] = (uint32_t)data->spans.size();

    // Modifier volumes paint areas (Not Walkable removes the cells).
    std::vector<bool> keep(data->spans.size(), true);
    data->BuildLinks();
    for (GameObject* go : scene.Objects()) {
        auto* mv = go->GetComponent<NavMeshModifierVolume>();
        if (!mv || !mv->enabled || !go->ActiveInHierarchy()) continue;
        Mat4 inv = go->transform->LocalToWorld().Inverse();
        Vec3 h = mv->size * 0.5f;
        for (size_t s = 0; s < data->spans.size(); ++s) {
            Vec3 p = inv.TransformPoint(data->SpanPosition((int)s));
            if (std::fabs(p.x - mv->center.x) > h.x || std::fabs(p.y - mv->center.y) > h.y || std::fabs(p.z - mv->center.z) > h.z) continue;
            if (mv->area == kNavAreaNotWalkable) keep[s] = false;
            else data->spans[s].area = (uint8_t)mv->area;
        }
    }
    // Erode by the agent radius: cells closer than the radius to an edge are removed.
    {
        size_t n = data->spans.size();
        std::vector<int> dist(n, INT_MAX);
        std::queue<int> q;
        for (size_t s = 0; s < n; ++s) {
            if (!keep[s]) continue;
            bool boundary = false;
            for (int dd = 0; dd < 8; dd += 2) {
                int t = data->links[s * 8 + dd];
                if (t < 0 || !keep[t]) boundary = true;
            }
            if (boundary) { dist[s] = 0; q.push((int)s); }
        }
        while (!q.empty()) {
            int s = q.front();
            q.pop();
            for (int dd = 0; dd < 8; dd += 2) {
                int t = data->links[(size_t)s * 8 + dd];
                if (t < 0 || !keep[t] || dist[t] <= dist[s] + 1) continue;
                dist[t] = dist[s] + 1;
                q.push(t);
            }
        }
        for (size_t s = 0; s < n; ++s)
            if (keep[s] && (dist[s] + 0.5f) * cs < bs.agentRadius) keep[s] = false;
    }
    // Compact.
    {
        std::vector<NavMeshData::Span> spans;
        std::vector<uint32_t> columns((size_t)w * d + 1, 0);
        for (int c = 0; c < w * d; ++c) {
            columns[c] = (uint32_t)spans.size();
            for (uint32_t s = data->columns[c]; s < data->columns[c + 1]; ++s)
                if (keep[s]) spans.push_back(data->spans[s]);
        }
        columns[(size_t)w * d] = (uint32_t)spans.size();
        data->spans.swap(spans);
        data->columns.swap(columns);
        data->BuildLinks();
    }
    data->surface = surface.gameObject->id;
    double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    if (report) {
        char buf[256];
        std::snprintf(buf, sizeof(buf), "%zu triangles -> %zu walkable cells (%dx%d grid, %.2f m cells) in %.0f ms", tris.size(), data->spans.size(), w, d,
                      cs, ms);
        *report = buf;
    }
    if (data->spans.empty()) {
        if (report) *report += " - nothing walkable";
        return nullptr;
    }
    return data;
}

bool NavigationSystem::Save(const NavMeshData& data, const fs::path& file) {
    std::error_code ec;
    fs::create_directories(file.parent_path(), ec);
    return WriteTextFile(file, data.ToJson().dump() + "\n");
}

std::shared_ptr<NavMeshData> NavigationSystem::Load(const fs::path& file) {
    std::string text;
    if (!ReadTextFile(file, text)) return nullptr;
    auto d = std::make_shared<NavMeshData>();
    if (!NavMeshData::FromJson(Json::parse(text, nullptr, false), *d)) return nullptr;
    return d;
}

// ============================================================================ runtime
void NavigationSystem::Attach(Scene& scene) {
    meshes_.clear();
    links_.clear();
    auto& db = AssetDatabase::Get();
    for (NavMeshSurface* s : scene.FindAll<NavMeshSurface>()) {
        if (!s->enabled || !s->gameObject->ActiveInHierarchy()) continue;
        if (!s->data && !s->navMeshData.empty()) {
            std::string path = db.PathFromRef(s->navMeshData);
            if (!path.empty()) s->data = Load(db.AbsolutePath(path));
        }
        if (!s->data) continue;
        s->data->surface = s->gameObject->id;
        meshes_.push_back({s->data, std::vector<uint8_t>(s->data->spans.size(), 0)});
    }
    for (NavMeshObstacle* o : scene.FindAll<NavMeshObstacle>()) o->carved = false;
    ++carveVersion_;
}

void NavigationSystem::Clear() {
    meshes_.clear();
    links_.clear();
    costOverride_.clear();
}

std::vector<std::shared_ptr<NavMeshData>> NavigationSystem::Meshes() const {
    std::vector<std::shared_ptr<NavMeshData>> v;
    for (auto& m : meshes_) v.push_back(m.data);
    return v;
}

float NavigationSystem::AreaCost(int area, const ProjectSettings& settings) const {
    auto it = costOverride_.find(area);
    if (it != costOverride_.end()) return it->second;
    return area >= 0 && area < (int)settings.navAreas.size() ? std::max(settings.navAreas[area].cost, 0.01f) : 1.0f;
}

int NavigationSystem::MeshAt(Vec3 p, float vertical, int* span) const {
    int best = -1, bestSpan = -1;
    float bestDy = FLT_MAX;
    for (size_t i = 0; i < meshes_.size(); ++i) {
        int s = meshes_[i].data->SpanAt(p, vertical);
        if (s < 0) continue;
        float dy = std::fabs(meshes_[i].data->spans[s].y - p.y);
        if (dy < bestDy) { bestDy = dy; best = (int)i; bestSpan = s; }
    }
    if (span) *span = bestSpan;
    return best;
}

bool NavigationSystem::Walkable(const MeshState& m, int s, int areaMask) const {
    return s >= 0 && !m.blocked[s] && ((uint32_t)areaMask & (1u << m.data->spans[s].area));
}

// Walks the grid cells crossed by a -> b (supercover). False when the way leaves the mesh, is carved, changes area
// or the end cell is not the cell under b.
bool NavigationSystem::LineOfSight(const MeshState& m, int fromSpan, Vec3 a, Vec3 b, int areaMask, int* lastSpan) const {
    const NavMeshData& d = *m.data;
    int s = fromSpan;
    if (!Walkable(m, s, areaMask)) return false;
    int area = d.spans[s].area;
    float ax = (a.x - d.origin.x) / d.cell, az = (a.z - d.origin.z) / d.cell, bx = (b.x - d.origin.x) / d.cell, bz = (b.z - d.origin.z) / d.cell;
    int x = d.spanX[s], z = d.spanZ[s];
    int tx = (int)std::floor(bx), tz = (int)std::floor(bz);
    float dx = bx - ax, dz = bz - az;
    int stepX = dx > 0 ? 1 : dx < 0 ? -1 : 0, stepZ = dz > 0 ? 1 : dz < 0 ? -1 : 0;
    float tMaxX = stepX != 0 ? ((stepX > 0 ? std::floor(ax) + 1 - ax : ax - std::floor(ax)) / std::fabs(dx)) : FLT_MAX;
    float tMaxZ = stepZ != 0 ? ((stepZ > 0 ? std::floor(az) + 1 - az : az - std::floor(az)) / std::fabs(dz)) : FLT_MAX;
    float tDX = stepX != 0 ? 1.0f / std::fabs(dx) : FLT_MAX, tDZ = stepZ != 0 ? 1.0f / std::fabs(dz) : FLT_MAX;
    int guard = 0, maxSteps = std::abs(tx - x) + std::abs(tz - z) + 2;
    while ((x != tx || z != tz) && guard++ < maxSteps) {
        int mx = 0, mz = 0;
        if (std::fabs(tMaxX - tMaxZ) < 1e-6f) { mx = stepX; mz = stepZ; tMaxX += tDX; tMaxZ += tDZ; }
        else if (tMaxX < tMaxZ) { mx = stepX; tMaxX += tDX; }
        else { mz = stepZ; tMaxZ += tDZ; }
        int dir = DirOf(mx, mz);
        if (dir < 0) break;
        int n = d.links[(size_t)s * 8 + dir];
        if (!Walkable(m, n, areaMask) || d.spans[n].area != area) return false;
        s = n;
        x += mx;
        z += mz;
    }
    if (x != tx || z != tz) return false;
    if (lastSpan) *lastSpan = s;
    return true;
}

bool NavigationSystem::SamplePosition(Vec3 p, float maxDistance, int areaMask, NavHit& out) const {
    out = {};
    float best = maxDistance;
    for (const MeshState& m : meshes_) {
        const NavMeshData& d = *m.data;
        int r = (int)std::ceil(maxDistance / d.cell);
        int cx = (int)std::floor((p.x - d.origin.x) / d.cell), cz = (int)std::floor((p.z - d.origin.z) / d.cell);
        for (int z = cz - r; z <= cz + r; ++z)
            for (int x = cx - r; x <= cx + r; ++x) {
                if (!d.InGrid(x, z)) continue;
                int c = d.Column(x, z);
                for (uint32_t s = d.columns[c]; s < d.columns[c + 1]; ++s) {
                    if (!Walkable(m, (int)s, areaMask)) continue;
                    Vec3 q = d.SpanPosition((int)s);
                    // Inside the cell the exact x/z of the query is kept.
                    if (x == cx && z == cz) { q.x = p.x; q.z = p.z; }
                    float dist = Length(q - p);
                    if (dist <= best) { best = dist; out.hit = true; out.position = q; out.distance = dist; out.area = d.spans[s].area; }
                }
            }
    }
    return out.hit;
}

bool NavigationSystem::Raycast(Vec3 from, Vec3 to, int areaMask, NavHit& out) const {
    out = {};
    int s = -1;
    int mi = MeshAt(from, 2.0f, &s);
    if (mi < 0) { out.hit = true; out.position = from; return true; }
    const MeshState& m = meshes_[mi];
    const NavMeshData& d = *m.data;
    // March in half-cell steps and stop at the first step that cannot be taken.
    Vec3 a = from;
    a.y = d.spans[s].y;
    Vec3 delta = to - from;
    float len = LengthXZ(delta);
    int steps = std::max(1, (int)std::ceil(len / (d.cell * 0.5f)));
    Vec3 prev = a;
    for (int i = 1; i <= steps; ++i) {
        Vec3 p = from + delta * ((float)i / steps);
        int ns = -1;
        if (!LineOfSight(m, s, prev, p, areaMask, &ns)) {
            out.hit = true;
            out.position = prev;
            out.distance = LengthXZ(prev - from);
            out.area = d.spans[s].area;
            return true;
        }
        s = ns;
        prev = {p.x, d.spans[s].y, p.z};
    }
    out.position = prev;
    out.distance = len;
    return false;
}

bool NavigationSystem::CalculatePath(Vec3 from, Vec3 to, int areaMask, NavPath& out, const ProjectSettings& settings) {
    out = {};
    int s0 = -1, s1 = -1;
    int mi = MeshAt(from, 2.0f, &s0);
    if (mi < 0) return false;
    MeshState& m = meshes_[mi];
    const NavMeshData& d = *m.data;
    s1 = d.SpanAt(to, 2.0f);
    if (s1 < 0) {
        NavHit h;
        if (SamplePosition(to, 3.0f, areaMask, h)) { to = h.position; s1 = d.SpanAt(to, 0.5f); }
    }
    if (!Walkable(m, s0, areaMask)) return false;
    size_t n = d.spans.size();
    std::vector<float> g(n, FLT_MAX);
    std::vector<int> parent(n, -1), parentLink(n, -1);
    std::vector<uint8_t> closed(n, 0);
    float minCost = FLT_MAX;
    for (int a = 0; a < kNavMaxAreas; ++a) if ((uint32_t)areaMask & (1u << a)) minCost = std::min(minCost, AreaCost(a, settings));
    if (minCost == FLT_MAX) return false;
    Vec3 goal = s1 >= 0 ? Vec3{to.x, d.spans[s1].y, to.z} : to;
    auto h = [&](int s) { return Length(d.SpanPosition(s) - goal) * minCost; };
    // Off-mesh links that start on this mesh.
    std::multimap<int, int> linkFrom;
    for (size_t i = 0; i < links_.size(); ++i) {
        const Link& l = links_[i];
        if (l.mesh != mi) continue;
        linkFrom.emplace(l.startSpan, (int)i);
        if (l.bidirectional) linkFrom.emplace(l.endSpan, (int)i);
    }
    using QE = std::pair<float, int>;
    std::priority_queue<QE, std::vector<QE>, std::greater<QE>> open;
    g[s0] = 0;
    open.push({h(s0), s0});
    int best = s0;
    float bestH = h(s0);
    while (!open.empty()) {
        auto [f, s] = open.top();
        open.pop();
        if (closed[s]) continue;
        closed[s] = 1;
        float hs = h(s);
        if (hs < bestH) { bestH = hs; best = s; }
        if (s == s1) break;
        Vec3 ps = d.SpanPosition(s);
        for (int dir = 0; dir < 8; ++dir) {
            int t = d.links[(size_t)s * 8 + dir];
            if (t < 0 || closed[t] || !Walkable(m, t, areaMask)) continue;
            float cost = g[s] + Length(d.SpanPosition(t) - ps) * AreaCost(d.spans[t].area, settings);
            if (cost < g[t]) { g[t] = cost; parent[t] = s; parentLink[t] = -1; open.push({cost + h(t), t}); }
        }
        auto range = linkFrom.equal_range(s);
        for (auto it = range.first; it != range.second; ++it) {
            const Link& l = links_[it->second];
            if (!((uint32_t)areaMask & (1u << l.area))) continue;
            int t = l.startSpan == s ? l.endSpan : l.startSpan;
            if (t < 0 || closed[t] || !Walkable(m, t, areaMask)) continue;
            float lc = l.costOverride >= 0 ? l.costOverride : Length(l.end - l.start) * AreaCost(l.area, settings);
            float cost = g[s] + lc;
            if (cost < g[t]) { g[t] = cost; parent[t] = s; parentLink[t] = it->second; open.push({cost + h(t), t}); }
        }
    }
    int end = closed[s1 >= 0 ? s1 : 0] && s1 >= 0 ? s1 : best;
    out.status = end == s1 ? NavPathStatus::Complete : NavPathStatus::Partial;
    std::vector<int> seq, seqLink;
    for (int s = end; s >= 0; s = parent[s]) { seq.push_back(s); seqLink.push_back(parentLink[s]); }
    std::reverse(seq.begin(), seq.end());
    std::reverse(seqLink.begin(), seqLink.end());   // seqLink[i]: link used to arrive at seq[i]
    Vec3 start{from.x, d.spans[s0].y, from.z};
    Vec3 finish = out.status == NavPathStatus::Complete ? goal : d.SpanPosition(end);
    // Straighten each run between off-mesh links with line-of-sight checks.
    out.corners.push_back(start);
    out.linkAt.push_back(-1);
    size_t i = 0;
    Vec3 cur = start;
    int curSpan = s0;
    while (i + 1 < seq.size()) {
        // Furthest reachable span of this run.
        size_t j = i + 1, lastGood = i;
        while (j < seq.size() && seqLink[j] < 0) {
            Vec3 target = j + 1 == seq.size() ? finish : d.SpanPosition(seq[j]);
            if (LineOfSight(m, curSpan, cur, target, areaMask)) lastGood = j;
            else if (lastGood > i) break;
            ++j;
        }
        if (lastGood == i) lastGood = i + 1;   // neighbours are always reachable
        if (seqLink[lastGood] >= 0) {
            // Take the link: corner at its start, then at its end.
            const Link& l = links_[seqLink[lastGood]];
            bool forward = l.startSpan == seq[lastGood - 1];
            Vec3 a = forward ? l.start : l.end, b = forward ? l.end : l.start;
            if (Length(a - out.corners.back()) > 1e-3f) { out.corners.push_back(a); out.linkAt.push_back(-1); }
            out.linkAt.back() = seqLink[lastGood];
            out.corners.push_back(b);
            out.linkAt.push_back(-1);
            cur = b;
        } else {
            Vec3 p = lastGood + 1 == seq.size() ? finish : d.SpanPosition(seq[lastGood]);
            out.corners.push_back(p);
            out.linkAt.push_back(-1);
            cur = p;
        }
        curSpan = seq[lastGood];
        i = lastGood;
    }
    if (out.corners.size() == 1) { out.corners.push_back(finish); out.linkAt.push_back(-1); }
    else if (Length(out.corners.back() - finish) > 1e-3f) { out.corners.push_back(finish); out.linkAt.push_back(-1); }
    return true;
}

void NavigationSystem::UpdateLinks(Scene& scene) {
    links_.clear();
    for (OffMeshLink* l : scene.FindAll<OffMeshLink>()) {
        if (!l->enabled || !l->activated || !l->gameObject->ActiveInHierarchy()) continue;
        GameObject* a = l->startTransform ? scene.Find(l->startTransform) : l->gameObject;
        GameObject* b = l->endTransform ? scene.Find(l->endTransform) : nullptr;
        if (!a || !b) continue;
        Vec3 pa = a->transform->Position(), pb = b->transform->Position();
        int sa = -1, sb = -1;
        int ma = MeshAt(pa, 1.5f, &sa), mb = MeshAt(pb, 1.5f, &sb);
        if (ma < 0 || ma != mb) continue;
        Link link;
        link.mesh = ma;
        link.startSpan = sa;
        link.endSpan = sb;
        link.start = {pa.x, meshes_[ma].data->spans[sa].y, pa.z};
        link.end = {pb.x, meshes_[ma].data->spans[sb].y, pb.z};
        link.bidirectional = l->biDirectional;
        link.costOverride = l->costOverride;
        link.area = l->area;
        links_.push_back(link);
    }
}

void NavigationSystem::UpdateCarving(Scene& scene) {
    bool dirty = false;
    auto obstacles = scene.FindAll<NavMeshObstacle>();
    for (NavMeshObstacle* o : obstacles) {
        bool active = o->enabled && o->carve && o->gameObject->ActiveInHierarchy();
        Vec3 p = o->gameObject->transform->Position();
        Quat r = o->gameObject->transform->Rotation();
        if (active != o->carved) dirty = true;
        else if (active && (Length(p - o->carvedAt) > o->moveThreshold || std::fabs(r.x * o->carvedRot.x + r.y * o->carvedRot.y + r.z * o->carvedRot.z + r.w * o->carvedRot.w) < 0.9995f)) dirty = true;
    }
    if (!dirty) return;
    for (MeshState& m : meshes_) std::fill(m.blocked.begin(), m.blocked.end(), 0);
    for (NavMeshObstacle* o : obstacles) {
        o->carved = o->enabled && o->carve && o->gameObject->ActiveInHierarchy();
        o->carvedAt = o->gameObject->transform->Position();
        o->carvedRot = o->gameObject->transform->Rotation();
        if (!o->carved) continue;
        Mat4 mw = o->gameObject->transform->LocalToWorld();
        AABB box;
        Vec3 h = o->shape == 1 ? o->size * 0.5f : Vec3{o->size.x * 0.5f, o->size.y * 0.5f, o->size.x * 0.5f};
        for (int i = 0; i < 8; ++i) box.Encapsulate(mw.TransformPoint({o->center.x + ((i & 1) ? h.x : -h.x), o->center.y + ((i & 2) ? h.y : -h.y),
                                                                       o->center.z + ((i & 4) ? h.z : -h.z)}));
        for (MeshState& m : meshes_) {
            const NavMeshData& d = *m.data;
            float r = d.settings.agentRadius;
            int x0 = (int)std::floor((box.min.x - r - d.origin.x) / d.cell), x1 = (int)std::floor((box.max.x + r - d.origin.x) / d.cell);
            int z0 = (int)std::floor((box.min.z - r - d.origin.z) / d.cell), z1 = (int)std::floor((box.max.z + r - d.origin.z) / d.cell);
            for (int z = std::max(z0, 0); z <= std::min(z1, d.depth - 1); ++z)
                for (int x = std::max(x0, 0); x <= std::min(x1, d.width - 1); ++x) {
                    int c = d.Column(x, z);
                    for (uint32_t s = d.columns[c]; s < d.columns[c + 1]; ++s)
                        if (d.spans[s].y <= box.max.y && d.spans[s].y + d.settings.agentHeight >= box.min.y) m.blocked[s] = 1;
                }
        }
    }
    ++carveVersion_;
}

bool NavigationSystem::SetDestination(Scene& scene, NavMeshAgent& agent, Vec3 target, const ProjectSettings& settings) {
    (void)scene;
    Vec3 pos = agent.gameObject->transform->Position();
    pos.y -= agent.baseOffset;
    NavPath path;
    agent.destination = target;
    agent.hasDestination = true;
    if (!CalculatePath(pos, target, agent.areaMask, path, settings)) {
        agent.corners.clear();
        agent.linkAt.clear();
        agent.pathStatus = NavPathStatus::Invalid;
        return false;
    }
    agent.corners = path.corners;
    agent.linkAt = path.linkAt;
    agent.corner = 1;
    agent.pathStatus = path.status;
    agent.pathVersion = carveVersion_;
    agent.onLink = false;
    return true;
}

void NavigationSystem::Warp(NavMeshAgent& agent, Vec3 position) {
    int s = -1;
    int mi = MeshAt(position, 2.0f, &s);
    Vec3 p = position;
    if (mi >= 0) p.y = meshes_[mi].data->spans[s].y;
    agent.gameObject->transform->SetPosition({p.x, p.y + agent.baseOffset, p.z});
    agent.nextPosition = p;
    agent.velocity = {0, 0, 0};
    agent.corners.clear();
    agent.linkAt.clear();
    agent.hasDestination = false;
    agent.onLink = false;
}

void NavigationSystem::MoveAgent(Scene& scene, NavMeshAgent& a, float dt, const std::vector<NavMeshAgent*>& all,
                                 const std::vector<NavMeshObstacle*>& obstacles, const ProjectSettings& settings) {
    Transform* tr = a.gameObject->transform;
    Vec3 pos = tr->Position();
    pos.y -= a.baseOffset;
    if (!a.initialized) { a.nextPosition = pos; a.initialized = true; }
    if (!a.updatePosition) pos = a.nextPosition;
    // Off-mesh link traversal.
    if (a.onLink) {
        if (!a.autoTraverseOffMeshLink) return;   // waits for CompleteOffMeshLink()
        float len = std::max(Length(a.linkEnd - a.linkStart), 0.01f);
        a.linkT = std::min(1.0f, a.linkT + a.speed * dt / len);
        Vec3 p = a.linkStart + (a.linkEnd - a.linkStart) * a.linkT;
        p.y += std::sin(a.linkT * 3.14159265f) * std::min(len * 0.25f, 1.0f);
        a.nextPosition = p;
        if (a.updatePosition) tr->SetPosition({p.x, p.y + a.baseOffset, p.z});
        if (a.linkT >= 1.0f) { a.onLink = false; a.corner = std::min(a.corner + 1, (int)a.corners.size() - 1); }
        return;
    }
    int span = -1;
    int mi = MeshAt(pos, std::max(a.height * 0.5f, 1.0f), &span);
    if (mi < 0) { a.velocity = {0, 0, 0}; return; }
    MeshState& m = meshes_[mi];
    const NavMeshData& d = *m.data;
    // Repath when carving changed the mesh.
    if (a.hasDestination && a.autoRepath && a.pathVersion != carveVersion_ && !a.corners.empty()) SetDestination(scene, a, a.destination, settings);

    Vec3 desired{0, 0, 0};
    bool moving = a.hasDestination && !a.isStopped && a.corner < (int)a.corners.size() && a.corners.size() >= 2;
    if (moving) {
        Vec3 target = a.corners[a.corner];
        Vec3 to = target - pos;
        float dist = LengthXZ(to);
        // Advance through corners we have reached.
        while (dist < std::max(0.05f, a.speed * dt) && a.corner + 1 < (int)a.corners.size()) {
            if (a.linkAt[a.corner] >= 0) {
                a.onLink = true;
                a.linkStart = a.corners[a.corner];
                a.linkEnd = a.corners[a.corner + 1];
                a.linkT = 0;
                a.velocity = {0, 0, 0};
                return;
            }
            ++a.corner;
            target = a.corners[a.corner];
            to = target - pos;
            dist = LengthXZ(to);
        }
        float remaining = dist;
        for (size_t i = (size_t)a.corner + 1; i < a.corners.size(); ++i) remaining += LengthXZ(a.corners[i] - a.corners[i - 1]);
        float wantSpeed = a.speed;
        if (remaining <= a.stoppingDistance + 1e-3f) wantSpeed = 0;
        else if (a.autoBraking && a.acceleration > 0) {
            float brake = a.speed * a.speed / (2.0f * a.acceleration);
            if (remaining < brake) wantSpeed = a.speed * std::sqrt(std::max(0.0f, (remaining - a.stoppingDistance) / brake));
        }
        if (dist > 1e-4f) desired = Vec3{to.x / dist, 0, to.z / dist} * wantSpeed;
        if (dist < 1e-3f && a.corner + 1 >= (int)a.corners.size()) desired = {0, 0, 0};
    }
    // Avoidance: push away from nearby agents and obstacles (more important agents push less).
    if (Length(desired) > 1e-4f) {
        Vec3 push{0, 0, 0};
        for (NavMeshAgent* o : all) {
            if (o == &a || !o->enabled) continue;
            Vec3 op = o->gameObject->transform->Position();
            Vec3 dv = pos - Vec3{op.x, pos.y, op.z};
            float dd = LengthXZ(dv), r = a.radius + o->radius + 0.2f;
            if (dd >= r || dd < 1e-4f || std::fabs(op.y - o->baseOffset - pos.y) > a.height) continue;
            float weight = o->avoidancePriority <= a.avoidancePriority ? 1.0f : 0.4f;
            push += dv * ((1.0f - dd / r) / dd * weight);
        }
        for (NavMeshObstacle* o : obstacles) {
            if (!o->enabled || o->carve || !o->gameObject->ActiveInHierarchy()) continue;
            Vec3 op = o->gameObject->transform->LocalToWorld().TransformPoint(o->center);
            Vec3 dv = pos - Vec3{op.x, pos.y, op.z};
            float dd = LengthXZ(dv), r = a.radius + std::max(o->size.x, o->size.z) * 0.5f + 0.2f;
            if (dd >= r || dd < 1e-4f) continue;
            push += dv * ((1.0f - dd / r) / dd * 1.5f);
        }
        desired += push * a.speed;
        float l = LengthXZ(desired);
        if (l > a.speed) desired = desired * (a.speed / l);
    }
    // Accelerate towards the desired velocity.
    Vec3 dv = desired - a.velocity;
    float maxDv = a.acceleration * dt;
    float dl = Length(dv);
    a.velocity = dl > maxDv && dl > 0 ? a.velocity + dv * (maxDv / dl) : desired;
    Vec3 step = a.velocity * dt;
    Vec3 next = pos;
    if (LengthXZ(step) > 1e-6f) {
        // Stay on the mesh: try the full move, then each axis (sliding along edges).
        Vec3 tries[3] = {pos + step, pos + Vec3{step.x, 0, 0}, pos + Vec3{0, 0, step.z}};
        bool moved = false;
        for (const Vec3& t : tries) {
            int ns = -1;
            if (LineOfSight(m, span, pos, t, a.areaMask, &ns)) {
                next = {t.x, d.spans[ns].y, t.z};
                span = ns;
                moved = true;
                break;
            }
        }
        if (!moved) a.velocity = {0, 0, 0};
    } else {
        next.y = d.spans[span].y;
    }
    a.nextPosition = next;
    if (a.updatePosition) tr->SetPosition({next.x, next.y + a.baseOffset, next.z});
    if (a.updateRotation && LengthXZ(a.velocity) > 0.05f) {
        float want = std::atan2(a.velocity.x, a.velocity.z) / kDeg2Rad;
        Vec3 fwd = tr->Rotation().Rotate({0, 0, 1});
        float cur = std::atan2(fwd.x, fwd.z) / kDeg2Rad;
        float diff = std::remainder(want - cur, 360.0f);
        float maxTurn = a.angularSpeed * dt;
        float yaw = cur + std::clamp(diff, -maxTurn, maxTurn);
        tr->SetRotation(Quat::Euler({0, yaw, 0}));
    }
}

void NavigationSystem::Update(Scene& scene, float dt, const ProjectSettings& settings) {
    if (meshes_.empty()) return;
    UpdateCarving(scene);
    UpdateLinks(scene);
    auto agents = scene.FindAll<NavMeshAgent>();
    auto obstacles = scene.FindAll<NavMeshObstacle>();
    std::vector<NavMeshAgent*> active;
    for (NavMeshAgent* a : agents)
        if (a->enabled && a->gameObject->ActiveInHierarchy()) active.push_back(a);
    for (NavMeshAgent* a : active) MoveAgent(scene, *a, dt, active, obstacles, settings);
}

}  // namespace prism
