//! Procedural builtin meshes. Triangles are emitted so that the front face is clockwise when seen from
//! outside (Direct3D default), in a left-handed coordinate system.

use zengine_math::{PI, Vec2, Vec3};

use crate::types::{Mesh, Vertex};

pub const BUILTIN_MESHES: [&str; 6] = ["Cube", "Sphere", "Plane", "Cylinder", "Capsule", "Quad"];

#[derive(Default)]
struct Builder {
    mesh: Mesh,
}

impl Builder {
    fn add(&mut self, p: Vec3, n: Vec3, uv: Vec2) -> u32 {
        self.mesh.vertices.push(Vertex { position: p, normal: n, uv });
        self.mesh.vertices.len() as u32 - 1
    }
    /// Emits a triangle oriented so that its geometric normal agrees with `outward`.
    fn tri(&mut self, a: u32, mut b: u32, mut c: u32, outward: Vec3) {
        let v = &self.mesh.vertices;
        let n =
            (v[b as usize].position - v[a as usize].position).cross(v[c as usize].position - v[a as usize].position);
        if n.dot(outward) < 0.0 {
            std::mem::swap(&mut b, &mut c);
        }
        self.mesh.indices.extend([a, b, c]);
    }
    /// p0..p3 around the quad; uv follows the corners.
    fn quad(&mut self, p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, n: Vec3) {
        let a = self.add(p0, n, Vec2::new(0.0, 1.0));
        let b = self.add(p1, n, Vec2::new(0.0, 0.0));
        let c = self.add(p2, n, Vec2::new(1.0, 0.0));
        let d = self.add(p3, n, Vec2::new(1.0, 1.0));
        self.tri(a, b, c, n);
        self.tri(a, c, d, n);
    }
}

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn cube() -> Mesh {
    let mut b = Builder::default();
    let h = 0.5;
    b.quad(v(-h, -h, h), v(-h, h, h), v(h, h, h), v(h, -h, h), v(0.0, 0.0, 1.0)); // +Z
    b.quad(v(h, -h, -h), v(h, h, -h), v(-h, h, -h), v(-h, -h, -h), v(0.0, 0.0, -1.0)); // -Z
    b.quad(v(h, -h, h), v(h, h, h), v(h, h, -h), v(h, -h, -h), v(1.0, 0.0, 0.0)); // +X
    b.quad(v(-h, -h, -h), v(-h, h, -h), v(-h, h, h), v(-h, -h, h), v(-1.0, 0.0, 0.0)); // -X
    b.quad(v(-h, h, h), v(-h, h, -h), v(h, h, -h), v(h, h, h), v(0.0, 1.0, 0.0)); // +Y
    b.quad(v(-h, -h, -h), v(-h, -h, h), v(h, -h, h), v(h, -h, -h), v(0.0, -1.0, 0.0)); // -Y
    b.mesh
}

/// 10x10 units, lying in XZ, facing +Y; UV tiled 10x.
fn plane() -> Mesh {
    let mut b = Builder::default();
    let h = 5.0;
    let up = Vec3::UP;
    let a = b.add(v(-h, 0.0, h), up, Vec2::new(0.0, 0.0));
    let c = b.add(v(h, 0.0, h), up, Vec2::new(10.0, 0.0));
    let d = b.add(v(h, 0.0, -h), up, Vec2::new(10.0, 10.0));
    let e = b.add(v(-h, 0.0, -h), up, Vec2::new(0.0, 10.0));
    b.tri(a, c, d, up);
    b.tri(a, d, e, up);
    b.mesh
}

fn quad() -> Mesh {
    let mut b = Builder::default();
    let h = 0.5;
    b.quad(v(-h, -h, 0.0), v(-h, h, 0.0), v(h, h, 0.0), v(h, -h, 0.0), v(0.0, 0.0, -1.0));
    b.mesh
}

fn sphere(slices: u32, stacks: u32, radius: f32) -> Mesh {
    let mut b = Builder::default();
    for y in 0..=stacks {
        let vv = y as f32 / stacks as f32;
        let phi = vv * PI;
        for x in 0..=slices {
            let u = x as f32 / slices as f32;
            let th = u * 2.0 * PI;
            let n = v(phi.sin() * th.cos(), phi.cos(), phi.sin() * th.sin());
            b.add(n * radius, n, Vec2::new(u, vv));
        }
    }
    let stride = slices + 1;
    for y in 0..stacks {
        for x in 0..slices {
            let (i0, i1) = (y * stride + x, y * stride + x + 1);
            let (i2, i3) = (i0 + stride, i0 + stride + 1);
            let outward = b.mesh.vertices[i0 as usize].normal + b.mesh.vertices[i3 as usize].normal;
            if y != 0 {
                b.tri(i0, i1, i2, outward);
            }
            if y != stacks - 1 {
                b.tri(i1, i3, i2, outward);
            }
        }
    }
    b.mesh
}

fn cylinder(slices: u32, radius: f32, half_height: f32) -> Mesh {
    let mut b = Builder::default();
    for x in 0..=slices {
        let u = x as f32 / slices as f32;
        let th = u * 2.0 * PI;
        let n = v(th.cos(), 0.0, th.sin());
        b.add(v(n.x * radius, -half_height, n.z * radius), n, Vec2::new(u, 1.0));
        b.add(v(n.x * radius, half_height, n.z * radius), n, Vec2::new(u, 0.0));
    }
    for x in 0..slices {
        let i = x * 2;
        let outward = b.mesh.vertices[i as usize].normal;
        b.tri(i, i + 1, i + 2, outward);
        b.tri(i + 1, i + 3, i + 2, outward);
    }
    for cap in 0..2 {
        let y = if cap == 1 { half_height } else { -half_height };
        let n = v(0.0, if cap == 1 { 1.0 } else { -1.0 }, 0.0);
        let center = b.add(v(0.0, y, 0.0), n, Vec2::new(0.5, 0.5));
        let first = b.mesh.vertices.len() as u32;
        for x in 0..=slices {
            let th = x as f32 / slices as f32 * 2.0 * PI;
            b.add(v(th.cos() * radius, y, th.sin() * radius), n, Vec2::new(0.5 + th.cos() * 0.5, 0.5 + th.sin() * 0.5));
        }
        for x in 0..slices {
            b.tri(center, first + x, first + x + 1, n);
        }
    }
    b.mesh
}

fn capsule(slices: u32, stacks: u32, radius: f32, cyl_half: f32) -> Mesh {
    let mut b = Builder::default();
    // Rows 0..stacks: upper hemisphere (pole -> equator); rows stacks+1..: lower hemisphere.
    let rows = (stacks + 1) * 2;
    for r in 0..rows {
        let lower = r > stacks;
        let k = if lower { r - (stacks + 1) } else { r };
        let t = k as f32 / stacks as f32;
        let polar = if lower { PI * 0.5 + t * (PI * 0.5) } else { t * (PI * 0.5) };
        let (ring, yn) = (polar.sin(), polar.cos());
        let y_offset = if lower { -cyl_half } else { cyl_half };
        for x in 0..=slices {
            let th = x as f32 / slices as f32 * 2.0 * PI;
            let n = v(ring * th.cos(), yn, ring * th.sin());
            b.add(
                v(n.x * radius, n.y * radius + y_offset, n.z * radius),
                n,
                Vec2::new(x as f32 / slices as f32, r as f32 / (rows - 1) as f32),
            );
        }
    }
    let stride = slices + 1;
    for r in 0..rows - 1 {
        for x in 0..slices {
            let (i0, i1) = (r * stride + x, r * stride + x + 1);
            let (i2, i3) = (i0 + stride, i0 + stride + 1);
            let outward = b.mesh.vertices[i0 as usize].normal + b.mesh.vertices[i3 as usize].normal;
            b.tri(i0, i1, i2, outward);
            b.tri(i1, i3, i2, outward);
        }
    }
    b.mesh
}

/// "Cube", "Sphere", "Plane", "Cylinder", "Capsule" or "Quad"; `None` for other names.
pub fn create_builtin_mesh(name: &str) -> Option<Mesh> {
    let mut m = match name {
        "Cube" => cube(),
        "Plane" => plane(),
        "Quad" => quad(),
        "Sphere" => sphere(32, 16, 0.5),
        "Cylinder" => cylinder(32, 0.5, 1.0),
        "Capsule" => capsule(24, 8, 0.5, 0.5),
        _ => return None,
    };
    m.name = name.to_owned();
    m.recalculate_bounds();
    Some(m)
}
