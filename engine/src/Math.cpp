#include "prism/Math.h"

namespace prism {

Quat Quat::FromBasis(const Vec3& xa, const Vec3& ya, const Vec3& za) {
    // Rotation matrix R with columns xa, ya, za (column-vector convention).
    float m00 = xa.x, m10 = xa.y, m20 = xa.z;
    float m01 = ya.x, m11 = ya.y, m21 = ya.z;
    float m02 = za.x, m12 = za.y, m22 = za.z;
    float tr = m00 + m11 + m22;
    Quat q;
    if (tr > 0.0f) {
        float s = std::sqrt(tr + 1.0f) * 2.0f;
        q.w = 0.25f * s;
        q.x = (m21 - m12) / s;
        q.y = (m02 - m20) / s;
        q.z = (m10 - m01) / s;
    } else if (m00 > m11 && m00 > m22) {
        float s = std::sqrt(1.0f + m00 - m11 - m22) * 2.0f;
        q.w = (m21 - m12) / s;
        q.x = 0.25f * s;
        q.y = (m01 + m10) / s;
        q.z = (m02 + m20) / s;
    } else if (m11 > m22) {
        float s = std::sqrt(1.0f + m11 - m00 - m22) * 2.0f;
        q.w = (m02 - m20) / s;
        q.x = (m01 + m10) / s;
        q.y = 0.25f * s;
        q.z = (m12 + m21) / s;
    } else {
        float s = std::sqrt(1.0f + m22 - m00 - m11) * 2.0f;
        q.w = (m10 - m01) / s;
        q.x = (m02 + m20) / s;
        q.y = (m12 + m21) / s;
        q.z = 0.25f * s;
    }
    return q.Normalized();
}

Quat Quat::LookRotation(const Vec3& forward, const Vec3& up) {
    Vec3 z = Normalize(forward);
    if (Length(z) < 1e-6f) return Identity();
    Vec3 x = Cross(up, z);
    if (Length(x) < 1e-6f) x = Cross(Vec3{1, 0, 0}, z);
    x = Normalize(x);
    Vec3 y = Cross(z, x);
    return FromBasis(x, y, z);
}

Quat Quat::Slerp(Quat a, Quat b, float t) {
    float d = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
    if (d < 0) { b = {-b.x, -b.y, -b.z, -b.w}; d = -d; }
    if (d > 0.9995f) {
        Quat r{Lerp(a.x, b.x, t), Lerp(a.y, b.y, t), Lerp(a.z, b.z, t), Lerp(a.w, b.w, t)};
        return r.Normalized();
    }
    float th = std::acos(d), s = std::sin(th);
    float wa = std::sin((1 - t) * th) / s, wb = std::sin(t * th) / s;
    return Quat{a.x * wa + b.x * wb, a.y * wa + b.y * wb, a.z * wa + b.z * wb, a.w * wa + b.w * wb}.Normalized();
}

Vec3 Quat::ToEuler() const {
    // Build the column-vector rotation matrix entries we need.
    Quat q = Normalized();
    float xx = q.x * q.x, yy = q.y * q.y, zz = q.z * q.z;
    float xy = q.x * q.y, xz = q.x * q.z, yz = q.y * q.z;
    float wx = q.w * q.x, wy = q.w * q.y, wz = q.w * q.z;
    float r00 = 1 - 2 * (yy + zz), r02 = 2 * (xz + wy);
    float r10 = 2 * (xy + wz), r11 = 1 - 2 * (xx + zz), r12 = 2 * (yz - wx);
    float r20 = 2 * (xz - wy), r22 = 1 - 2 * (xx + yy);
    float sx = Clamp(-r12, -1.0f, 1.0f);
    Vec3 e;
    e.x = std::asin(sx);
    if (std::fabs(sx) < 0.9999f) {
        e.y = std::atan2(r02, r22);
        e.z = std::atan2(r10, r11);
    } else {
        e.y = std::atan2(-r20, r00);
        e.z = 0;
    }
    // "+ 0.0f" turns negative zero into zero.
    return {e.x * kRad2Deg + 0.0f, e.y * kRad2Deg + 0.0f, e.z * kRad2Deg + 0.0f};
}

Mat4 Mat4::Rotation(const Quat& qin) {
    Quat q = qin.Normalized();
    float xx = q.x * q.x, yy = q.y * q.y, zz = q.z * q.z;
    float xy = q.x * q.y, xz = q.x * q.z, yz = q.y * q.z;
    float wx = q.w * q.x, wy = q.w * q.y, wz = q.w * q.z;
    // Column-vector rotation matrix Rc.
    float rc[3][3] = {
        {1 - 2 * (yy + zz), 2 * (xy - wz), 2 * (xz + wy)},
        {2 * (xy + wz), 1 - 2 * (xx + zz), 2 * (yz - wx)},
        {2 * (xz - wy), 2 * (yz + wx), 1 - 2 * (xx + yy)}};
    Mat4 r;
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) r.m[i][j] = rc[j][i];  // transpose for row vectors
    return r;
}

Mat4 Mat4::TRS(const Vec3& t, const Quat& q, const Vec3& s) {
    Mat4 r = Rotation(q);
    for (int j = 0; j < 3; ++j) {
        r.m[0][j] *= s.x;
        r.m[1][j] *= s.y;
        r.m[2][j] *= s.z;
    }
    r.m[3][0] = t.x; r.m[3][1] = t.y; r.m[3][2] = t.z;
    return r;
}

void Mat4::Decompose(Vec3& t, Quat& q, Vec3& s) const {
    t = {m[3][0], m[3][1], m[3][2]};
    Vec3 r0{m[0][0], m[0][1], m[0][2]}, r1{m[1][0], m[1][1], m[1][2]}, r2{m[2][0], m[2][1], m[2][2]};
    s = {Length(r0), Length(r1), Length(r2)};
    // Negative determinant => mirrored; fold the sign into X scale.
    if (Dot(Cross(r0, r1), r2) < 0) s.x = -s.x;
    Vec3 n0 = r0 / (s.x != 0 ? s.x : 1), n1 = r1 / (s.y != 0 ? s.y : 1), n2 = r2 / (s.z != 0 ? s.z : 1);
    // Rows of the row-vector matrix are the transformed basis vectors == columns of Rc.
    q = Quat::FromBasis(n0, n1, n2);
}

Mat4 Mat4::LookAtLH(const Vec3& eye, const Vec3& at, const Vec3& up) {
    Vec3 z = Normalize(at - eye);
    Vec3 x = Normalize(Cross(up, z));
    if (Length(x) < 1e-6f) x = Normalize(Cross(Vec3{1, 0, 0}, z));
    Vec3 y = Cross(z, x);
    Mat4 r;
    r.m[0][0] = x.x; r.m[0][1] = y.x; r.m[0][2] = z.x; r.m[0][3] = 0;
    r.m[1][0] = x.y; r.m[1][1] = y.y; r.m[1][2] = z.y; r.m[1][3] = 0;
    r.m[2][0] = x.z; r.m[2][1] = y.z; r.m[2][2] = z.z; r.m[2][3] = 0;
    r.m[3][0] = -Dot(x, eye); r.m[3][1] = -Dot(y, eye); r.m[3][2] = -Dot(z, eye); r.m[3][3] = 1;
    return r;
}

Mat4 Mat4::PerspectiveFovLH(float fovY, float aspect, float zn, float zf) {
    float ys = 1.0f / std::tan(fovY * 0.5f);
    float xs = ys / aspect;
    Mat4 r;
    for (auto& row : r.m) for (float& v : row) v = 0;
    r.m[0][0] = xs;
    r.m[1][1] = ys;
    r.m[2][2] = zf / (zf - zn);
    r.m[2][3] = 1.0f;
    r.m[3][2] = -zn * zf / (zf - zn);
    return r;
}

Mat4 Mat4::OrthoLH(float w, float h, float zn, float zf) {
    Mat4 r;
    for (auto& row : r.m) for (float& v : row) v = 0;
    r.m[0][0] = 2.0f / w;
    r.m[1][1] = 2.0f / h;
    r.m[2][2] = 1.0f / (zf - zn);
    r.m[3][2] = -zn / (zf - zn);
    r.m[3][3] = 1.0f;
    return r;
}

Mat4 Mat4::Inverse() const {
    const float* a = &m[0][0];
    float inv[16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
    float det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    Mat4 r;
    if (std::fabs(det) < 1e-20f) return r;  // singular -> identity
    float id = 1.0f / det;
    for (int i = 0; i < 16; ++i) (&r.m[0][0])[i] = inv[i] * id;
    return r;
}

AABB AABB::Transformed(const Mat4& mat) const {
    AABB r;
    if (!IsValid()) return r;
    for (int i = 0; i < 8; ++i) {
        Vec3 c{(i & 1) ? max.x : min.x, (i & 2) ? max.y : min.y, (i & 4) ? max.z : min.z};
        r.Encapsulate(mat.TransformPoint(c));
    }
    return r;
}

bool RayAABB(const Ray& r, const AABB& b, float& tNear) {
    float t0 = 0.0f, t1 = 1e30f;
    for (int i = 0; i < 3; ++i) {
        float o = r.origin[i], d = r.dir[i];
        if (std::fabs(d) < 1e-9f) {
            if (o < b.min[i] || o > b.max[i]) return false;
        } else {
            float inv = 1.0f / d;
            float a = (b.min[i] - o) * inv, c = (b.max[i] - o) * inv;
            if (a > c) std::swap(a, c);
            t0 = std::max(t0, a);
            t1 = std::min(t1, c);
            if (t0 > t1) return false;
        }
    }
    tNear = t0;
    return true;
}

bool RayTriangle(const Ray& r, const Vec3& a, const Vec3& b, const Vec3& c, float& t) {
    // Moller-Trumbore, double-sided.
    Vec3 e1 = b - a, e2 = c - a;
    Vec3 p = Cross(r.dir, e2);
    float det = Dot(e1, p);
    if (std::fabs(det) < 1e-9f) return false;
    float inv = 1.0f / det;
    Vec3 s = r.origin - a;
    float u = Dot(s, p) * inv;
    if (u < 0 || u > 1) return false;
    Vec3 q = Cross(s, e1);
    float v = Dot(r.dir, q) * inv;
    if (v < 0 || u + v > 1) return false;
    float tt = Dot(e2, q) * inv;
    if (tt < 0) return false;
    t = tt;
    return true;
}

float RayLineClosestParam(const Ray& ray, const Vec3& p, const Vec3& d) {
    // Line L(s) = p + s*d, ray R(t) = o + t*r. Solve for s minimizing distance.
    // With w = p - o:  s = (b*e - c*dd) / (a*c - b*b).
    Vec3 w = p - ray.origin;
    float a = Dot(d, d), b = Dot(d, ray.dir), c = Dot(ray.dir, ray.dir);
    float dd = Dot(d, w), e = Dot(ray.dir, w);
    float den = a * c - b * b;
    if (std::fabs(den) < 1e-8f) return 0.0f;
    return (b * e - c * dd) / den;
}

bool RayPlane(const Ray& r, const Vec3& point, const Vec3& n, float& t) {
    float d = Dot(n, r.dir);
    if (std::fabs(d) < 1e-8f) return false;
    t = Dot(n, point - r.origin) / d;
    return t >= 0;
}

}  // namespace prism
