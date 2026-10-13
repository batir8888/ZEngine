// Procedural builtin meshes. Triangles are emitted so that the front face is clockwise
// when seen from outside (Direct3D default), in a left-handed coordinate system.
#include "prism/Assets.h"

namespace prism {

namespace {

struct Builder {
    std::shared_ptr<Mesh> mesh = std::make_shared<Mesh>();

    uint32_t Add(const Vec3& p, const Vec3& n, const Vec2& uv) {
        mesh->vertices.push_back({p, n, uv});
        return (uint32_t)mesh->vertices.size() - 1;
    }
    // Emits a triangle oriented so that its geometric normal agrees with `outward`.
    void Tri(uint32_t a, uint32_t b, uint32_t c, const Vec3& outward) {
        const auto& v = mesh->vertices;
        Vec3 n = Cross(v[b].position - v[a].position, v[c].position - v[a].position);
        if (Dot(n, outward) < 0) std::swap(b, c);
        mesh->indices.insert(mesh->indices.end(), {a, b, c});
    }
    void Quad(Vec3 p0, Vec3 p1, Vec3 p2, Vec3 p3, Vec3 n) {
        // p0..p3 around the quad; uv follows the corners.
        uint32_t a = Add(p0, n, {0, 1}), b = Add(p1, n, {0, 0}), c = Add(p2, n, {1, 0}), d = Add(p3, n, {1, 1});
        Tri(a, b, c, n);
        Tri(a, c, d, n);
    }
};

std::shared_ptr<Mesh> MakeCube() {
    Builder b;
    const float h = 0.5f;
    b.Quad({-h, -h, h}, {-h, h, h}, {h, h, h}, {h, -h, h}, {0, 0, 1});      // +Z
    b.Quad({h, -h, -h}, {h, h, -h}, {-h, h, -h}, {-h, -h, -h}, {0, 0, -1}); // -Z
    b.Quad({h, -h, h}, {h, h, h}, {h, h, -h}, {h, -h, -h}, {1, 0, 0});      // +X
    b.Quad({-h, -h, -h}, {-h, h, -h}, {-h, h, h}, {-h, -h, h}, {-1, 0, 0}); // -X
    b.Quad({-h, h, h}, {-h, h, -h}, {h, h, -h}, {h, h, h}, {0, 1, 0});      // +Y
    b.Quad({-h, -h, -h}, {-h, -h, h}, {h, -h, h}, {h, -h, -h}, {0, -1, 0}); // -Y
    return b.mesh;
}

std::shared_ptr<Mesh> MakePlane() {
    // 10x10 units, lying in XZ, facing +Y; UV tiled 10x.
    Builder b;
    const float h = 5.0f;
    uint32_t a = b.Add({-h, 0, h}, {0, 1, 0}, {0, 0}), c = b.Add({h, 0, h}, {0, 1, 0}, {10, 0});
    uint32_t d = b.Add({h, 0, -h}, {0, 1, 0}, {10, 10}), e = b.Add({-h, 0, -h}, {0, 1, 0}, {0, 10});
    b.Tri(a, c, d, {0, 1, 0});
    b.Tri(a, d, e, {0, 1, 0});
    return b.mesh;
}

std::shared_ptr<Mesh> MakeQuad() {
    Builder b;
    const float h = 0.5f;
    b.Quad({-h, -h, 0}, {-h, h, 0}, {h, h, 0}, {h, -h, 0}, {0, 0, -1});
    return b.mesh;
}

std::shared_ptr<Mesh> MakeSphere(int slices = 32, int stacks = 16, float radius = 0.5f) {
    Builder b;
    for (int y = 0; y <= stacks; ++y) {
        float v = (float)y / stacks;
        float phi = v * kPi;
        for (int x = 0; x <= slices; ++x) {
            float u = (float)x / slices;
            float th = u * 2 * kPi;
            Vec3 n{std::sin(phi) * std::cos(th), std::cos(phi), std::sin(phi) * std::sin(th)};
            b.Add(n * radius, n, {u, v});
        }
    }
    int stride = slices + 1;
    for (int y = 0; y < stacks; ++y)
        for (int x = 0; x < slices; ++x) {
            uint32_t i0 = y * stride + x, i1 = i0 + 1, i2 = i0 + stride, i3 = i2 + 1;
            Vec3 outward = b.mesh->vertices[i0].normal + b.mesh->vertices[i3].normal;
            if (y != 0) b.Tri(i0, i1, i2, outward);
            if (y != stacks - 1) b.Tri(i1, i3, i2, outward);
        }
    return b.mesh;
}

std::shared_ptr<Mesh> MakeCylinder(int slices = 32, float radius = 0.5f, float halfHeight = 1.0f) {
    Builder b;
    for (int x = 0; x <= slices; ++x) {
        float u = (float)x / slices, th = u * 2 * kPi;
        Vec3 n{std::cos(th), 0, std::sin(th)};
        b.Add({n.x * radius, -halfHeight, n.z * radius}, n, {u, 1});
        b.Add({n.x * radius, halfHeight, n.z * radius}, n, {u, 0});
    }
    for (int x = 0; x < slices; ++x) {
        uint32_t i = x * 2;
        Vec3 outward = b.mesh->vertices[i].normal;
        b.Tri(i, i + 1, i + 2, outward);
        b.Tri(i + 1, i + 3, i + 2, outward);
    }
    for (int cap = 0; cap < 2; ++cap) {
        float y = cap ? halfHeight : -halfHeight;
        Vec3 n{0, cap ? 1.0f : -1.0f, 0};
        uint32_t center = b.Add({0, y, 0}, n, {0.5f, 0.5f});
        uint32_t first = (uint32_t)b.mesh->vertices.size();
        for (int x = 0; x <= slices; ++x) {
            float th = (float)x / slices * 2 * kPi;
            b.Add({std::cos(th) * radius, y, std::sin(th) * radius}, n, {0.5f + std::cos(th) * 0.5f, 0.5f + std::sin(th) * 0.5f});
        }
        for (int x = 0; x < slices; ++x) b.Tri(center, first + x, first + x + 1, n);
    }
    return b.mesh;
}

std::shared_ptr<Mesh> MakeCapsule(int slices = 24, int stacks = 8, float radius = 0.5f, float cylHalf = 0.5f) {
    Builder b;
    // Rows 0..stacks: upper hemisphere (pole -> equator); rows stacks+1..: lower hemisphere.
    int rows = (stacks + 1) * 2;
    for (int r = 0; r < rows; ++r) {
        bool lower = r > stacks;
        int k = lower ? r - (stacks + 1) : r;
        float t = (float)k / stacks;
        float polar = lower ? (kPi * 0.5f + t * (kPi * 0.5f)) : (t * (kPi * 0.5f));
        float ring = std::sin(polar), yN = std::cos(polar);
        float yOffset = lower ? -cylHalf : cylHalf;
        for (int x = 0; x <= slices; ++x) {
            float th = (float)x / slices * 2 * kPi;
            Vec3 n{ring * std::cos(th), yN, ring * std::sin(th)};
            b.Add({n.x * radius, n.y * radius + yOffset, n.z * radius}, n, {(float)x / slices, (float)r / (rows - 1)});
        }
    }
    int stride = slices + 1;
    for (int r = 0; r + 1 < rows; ++r)
        for (int x = 0; x < slices; ++x) {
            uint32_t i0 = r * stride + x, i1 = i0 + 1, i2 = i0 + stride, i3 = i2 + 1;
            Vec3 outward = b.mesh->vertices[i0].normal + b.mesh->vertices[i3].normal;
            b.Tri(i0, i1, i2, outward);
            b.Tri(i1, i3, i2, outward);
        }
    return b.mesh;
}

}  // namespace

std::shared_ptr<Mesh> AssetDatabase::CreateBuiltinMesh(const std::string& name) {
    std::shared_ptr<Mesh> m;
    if (name == "Cube") m = MakeCube();
    else if (name == "Plane") m = MakePlane();
    else if (name == "Quad") m = MakeQuad();
    else if (name == "Sphere") m = MakeSphere();
    else if (name == "Cylinder") m = MakeCylinder();
    else if (name == "Capsule") m = MakeCapsule();
    if (m) {
        m->name = name;
        m->RecalculateBounds();
    }
    return m;
}

}  // namespace prism
