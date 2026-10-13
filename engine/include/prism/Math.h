// Prism Engine — math. Left-handed, Y-up, row-vector matrices (v * M), like D3D.
// Quaternion Euler order matches the common "ZXY" convention (Z first, then X, then Y).
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace prism {

constexpr float kPi = 3.14159265358979323846f;
constexpr float kDeg2Rad = kPi / 180.0f;
constexpr float kRad2Deg = 180.0f / kPi;

inline float Clamp(float v, float a, float b) { return v < a ? a : (v > b ? b : v); }
inline float Lerp(float a, float b, float t) { return a + (b - a) * t; }

struct Vec2 {
    float x = 0, y = 0;
    Vec2() = default;
    Vec2(float x_, float y_) : x(x_), y(y_) {}
    Vec2 operator+(Vec2 o) const { return {x + o.x, y + o.y}; }
    Vec2 operator-(Vec2 o) const { return {x - o.x, y - o.y}; }
    Vec2 operator*(float s) const { return {x * s, y * s}; }
};

struct Vec3 {
    float x = 0, y = 0, z = 0;
    Vec3() = default;
    constexpr Vec3(float x_, float y_, float z_) : x(x_), y(y_), z(z_) {}
    Vec3 operator+(const Vec3& o) const { return {x + o.x, y + o.y, z + o.z}; }
    Vec3 operator-(const Vec3& o) const { return {x - o.x, y - o.y, z - o.z}; }
    Vec3 operator-() const { return {-x, -y, -z}; }
    Vec3 operator*(float s) const { return {x * s, y * s, z * s}; }
    Vec3 operator/(float s) const { return {x / s, y / s, z / s}; }
    Vec3& operator+=(const Vec3& o) { x += o.x; y += o.y; z += o.z; return *this; }
    Vec3& operator-=(const Vec3& o) { x -= o.x; y -= o.y; z -= o.z; return *this; }
    Vec3& operator*=(float s) { x *= s; y *= s; z *= s; return *this; }
    bool operator==(const Vec3& o) const { return x == o.x && y == o.y && z == o.z; }
    float& operator[](int i) { return (&x)[i]; }
    float operator[](int i) const { return (&x)[i]; }
    static constexpr Vec3 Zero() { return {0, 0, 0}; }
    static constexpr Vec3 One() { return {1, 1, 1}; }
    static constexpr Vec3 Up() { return {0, 1, 0}; }
    static constexpr Vec3 Right() { return {1, 0, 0}; }
    static constexpr Vec3 Forward() { return {0, 0, 1}; }
};
inline Vec3 operator*(float s, const Vec3& v) { return v * s; }
inline float Dot(const Vec3& a, const Vec3& b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
inline Vec3 Cross(const Vec3& a, const Vec3& b) { return {a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x}; }
inline float Length(const Vec3& v) { return std::sqrt(Dot(v, v)); }
inline Vec3 Normalize(const Vec3& v) { float l = Length(v); return l > 1e-8f ? v / l : Vec3{0, 0, 0}; }
inline Vec3 Lerp(const Vec3& a, const Vec3& b, float t) { return a + (b - a) * t; }
inline Vec3 Min(const Vec3& a, const Vec3& b) { return {std::min(a.x, b.x), std::min(a.y, b.y), std::min(a.z, b.z)}; }
inline Vec3 Max(const Vec3& a, const Vec3& b) { return {std::max(a.x, b.x), std::max(a.y, b.y), std::max(a.z, b.z)}; }
inline Vec3 Mul(const Vec3& a, const Vec3& b) { return {a.x * b.x, a.y * b.y, a.z * b.z}; }

struct Vec4 {
    float x = 0, y = 0, z = 0, w = 0;
    Vec4() = default;
    Vec4(float x_, float y_, float z_, float w_) : x(x_), y(y_), z(z_), w(w_) {}
};

struct Color {
    float r = 1, g = 1, b = 1, a = 1;
    Color() = default;
    Color(float r_, float g_, float b_, float a_ = 1) : r(r_), g(g_), b(b_), a(a_) {}
    bool operator==(const Color& o) const { return r == o.r && g == o.g && b == o.b && a == o.a; }
    static Color White() { return {1, 1, 1, 1}; }
    static Color Black() { return {0, 0, 0, 1}; }
};

struct Quat {
    float x = 0, y = 0, z = 0, w = 1;
    Quat() = default;
    Quat(float x_, float y_, float z_, float w_) : x(x_), y(y_), z(z_), w(w_) {}
    static Quat Identity() { return {0, 0, 0, 1}; }
    bool operator==(const Quat& o) const { return x == o.x && y == o.y && z == o.z && w == o.w; }

    // (a * b) applies b first, then a.
    Quat operator*(const Quat& b) const {
        return {w * b.x + x * b.w + y * b.z - z * b.y,
                w * b.y - x * b.z + y * b.w + z * b.x,
                w * b.z + x * b.y - y * b.x + z * b.w,
                w * b.w - x * b.x - y * b.y - z * b.z};
    }
    Vec3 Rotate(const Vec3& v) const {
        Vec3 u{x, y, z};
        Vec3 t = Cross(u, v) * 2.0f;
        return v + t * w + Cross(u, t);
    }
    Quat Inverse() const { float n = x * x + y * y + z * z + w * w; return n > 0 ? Quat{-x / n, -y / n, -z / n, w / n} : Identity(); }
    Quat Normalized() const {
        float n = std::sqrt(x * x + y * y + z * z + w * w);
        return n > 1e-8f ? Quat{x / n, y / n, z / n, w / n} : Identity();
    }
    static Quat AngleAxis(float degrees, const Vec3& axis) {
        Vec3 a = Normalize(axis);
        float h = degrees * kDeg2Rad * 0.5f, s = std::sin(h);
        return {a.x * s, a.y * s, a.z * s, std::cos(h)};
    }
    // Euler angles in degrees; rotation order Z, X, Y.
    static Quat Euler(const Vec3& deg) {
        Quat qx = AngleAxis(deg.x, {1, 0, 0}), qy = AngleAxis(deg.y, {0, 1, 0}), qz = AngleAxis(deg.z, {0, 0, 1});
        return qy * qx * qz;
    }
    static Quat FromBasis(const Vec3& xa, const Vec3& ya, const Vec3& za);  // columns of a rotation matrix
    static Quat LookRotation(const Vec3& forward, const Vec3& up = {0, 1, 0});
    static Quat Slerp(Quat a, Quat b, float t);
    Vec3 ToEuler() const;
};

struct Mat4 {
    float m[4][4];
    Mat4() {
        for (int i = 0; i < 4; ++i) for (int j = 0; j < 4; ++j) m[i][j] = (i == j) ? 1.0f : 0.0f;
    }
    static Mat4 Identity() { return Mat4(); }
    // C = A * B: apply A first, then B (row-vector convention).
    Mat4 operator*(const Mat4& b) const {
        Mat4 r;
        for (int i = 0; i < 4; ++i)
            for (int j = 0; j < 4; ++j) {
                float s = 0;
                for (int k = 0; k < 4; ++k) s += m[i][k] * b.m[k][j];
                r.m[i][j] = s;
            }
        return r;
    }
    Vec3 TransformPoint(const Vec3& v) const {
        return {v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0] + m[3][0],
                v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1] + m[3][1],
                v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2] + m[3][2]};
    }
    Vec3 TransformDir(const Vec3& v) const {
        return {v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0],
                v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1],
                v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2]};
    }
    // Projects a point and performs the perspective divide.
    Vec3 Project(const Vec3& v) const {
        float x = v.x * m[0][0] + v.y * m[1][0] + v.z * m[2][0] + m[3][0];
        float y = v.x * m[0][1] + v.y * m[1][1] + v.z * m[2][1] + m[3][1];
        float z = v.x * m[0][2] + v.y * m[1][2] + v.z * m[2][2] + m[3][2];
        float w = v.x * m[0][3] + v.y * m[1][3] + v.z * m[2][3] + m[3][3];
        float iw = std::fabs(w) > 1e-8f ? 1.0f / w : 0.0f;
        return {x * iw, y * iw, z * iw};
    }
    Mat4 Transposed() const {
        Mat4 r;
        for (int i = 0; i < 4; ++i) for (int j = 0; j < 4; ++j) r.m[i][j] = m[j][i];
        return r;
    }
    Mat4 Inverse() const;
    Vec3 Translation() const { return {m[3][0], m[3][1], m[3][2]}; }

    static Mat4 Translation(const Vec3& t) { Mat4 r; r.m[3][0] = t.x; r.m[3][1] = t.y; r.m[3][2] = t.z; return r; }
    static Mat4 Scale(const Vec3& s) { Mat4 r; r.m[0][0] = s.x; r.m[1][1] = s.y; r.m[2][2] = s.z; return r; }
    static Mat4 Rotation(const Quat& q);
    static Mat4 TRS(const Vec3& t, const Quat& q, const Vec3& s);
    static Mat4 LookAtLH(const Vec3& eye, const Vec3& at, const Vec3& up);
    static Mat4 PerspectiveFovLH(float fovYRadians, float aspect, float zn, float zf);
    static Mat4 OrthoLH(float width, float height, float zn, float zf);

    // Decompose a TRS matrix (no shear).
    void Decompose(Vec3& t, Quat& q, Vec3& s) const;
};

struct AABB {
    Vec3 min{1e30f, 1e30f, 1e30f}, max{-1e30f, -1e30f, -1e30f};
    bool IsValid() const { return min.x <= max.x; }
    void Encapsulate(const Vec3& p) { min = Min(min, p); max = Max(max, p); }
    void Encapsulate(const AABB& b) { if (b.IsValid()) { Encapsulate(b.min); Encapsulate(b.max); } }
    Vec3 Center() const { return (min + max) * 0.5f; }
    Vec3 Extents() const { return (max - min) * 0.5f; }
    AABB Transformed(const Mat4& m) const;
};

struct Ray {
    Vec3 origin, dir;
    Vec3 At(float t) const { return origin + dir * t; }
};

bool RayAABB(const Ray& r, const AABB& b, float& tNear);
bool RayTriangle(const Ray& r, const Vec3& a, const Vec3& b, const Vec3& c, float& t);
// Closest points between a ray and an infinite line; returns parameter along the line.
float RayLineClosestParam(const Ray& ray, const Vec3& linePoint, const Vec3& lineDir);
bool RayPlane(const Ray& r, const Vec3& point, const Vec3& normal, float& t);

}  // namespace prism
