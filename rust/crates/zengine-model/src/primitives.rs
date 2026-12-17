//! Artist-friendly polygonal base primitives with clean quad topology, valid UVs, and ZEngine LH outward winding.

use serde::{Deserialize, Serialize};
use zengine_math::{PI, Vec2, Vec3};

use crate::bmesh::{BMesh, FaceId, LoopData, VertId};
use crate::{ModelError, Result};

/// How circular ends (cylinder, cone, circle) are capped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CapMode {
    /// Quad-only strip / grid cap (safe under Catmull-Clark Subdivision when segment count is even).
    #[default]
    Strip,
    /// Single n-gon face.
    Ngon,
    /// Triangle fan around a center vertex.
    Fan,
    /// Leave the end open (boundary loop).
    Open,
}

/// Declarative specification for creating a base primitive mesh.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrimitiveSpec {
    Sweep {
        #[serde(flatten)]
        path: crate::sweep::Sweep,
    },
    Volume {
        #[serde(flatten)]
        field: crate::volume::Volume,
    },
    Cube {
        #[serde(default = "default_one3")]
        size: [f32; 3],
        #[serde(default)]
        center: [f32; 3],
        #[serde(default = "default_one_u32")]
        subdivisions: u32,
    },
    Quadsphere {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_two")]
        subdivisions: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    UvSphere {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default = "default_8")]
        rings: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Cylinder {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default)]
        radius_top: Option<f32>,
        #[serde(default = "default_one")]
        height: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default = "default_one_u32")]
        height_segments: u32,
        #[serde(default)]
        cap_bottom: CapMode,
        #[serde(default)]
        cap_top: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Cone {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_one")]
        height: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default)]
        cap_bottom: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Plane {
        #[serde(default = "default_one")]
        width: f32,
        #[serde(default = "default_one")]
        depth: f32,
        #[serde(default = "default_one_u32")]
        segs_x: u32,
        #[serde(default = "default_one_u32")]
        segs_z: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Torus {
        #[serde(default = "default_half")]
        major_radius: f32,
        #[serde(default = "default_quarter")]
        minor_radius: f32,
        #[serde(default = "default_16")]
        major_segments: u32,
        #[serde(default = "default_8")]
        minor_segments: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Circle {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default)]
        cap: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Profile {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        closed: bool,
    },
}

fn default_one() -> f32 {
    1.0
}
fn default_half() -> f32 {
    0.5
}
fn default_quarter() -> f32 {
    0.25
}
fn default_one3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_one_u32() -> u32 {
    1
}
fn default_two() -> u32 {
    2
}
fn default_8() -> u32 {
    8
}
fn default_16() -> u32 {
    16
}

pub fn build_primitive(spec: &PrimitiveSpec) -> Result<BMesh> {
    match *spec {
        PrimitiveSpec::Sweep { ref path } => path.build(),
        PrimitiveSpec::Volume { ref field } => field.build(),
        PrimitiveSpec::Cube { size, center, subdivisions } => {
            Ok(cube(Vec3::new(size[0], size[1], size[2]), Vec3::new(center[0], center[1], center[2]), subdivisions))
        }
        PrimitiveSpec::Quadsphere { radius, subdivisions, center } => {
            Ok(quadsphere(radius, subdivisions, Vec3::new(center[0], center[1], center[2])))
        }
        PrimitiveSpec::UvSphere { radius, segments, rings, center } => {
            uv_sphere(radius, segments, rings, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Cylinder {
            radius,
            radius_top,
            height,
            segments,
            height_segments,
            cap_bottom,
            cap_top,
            center,
        } => cylinder(
            radius,
            radius_top.unwrap_or(radius),
            height,
            segments,
            height_segments,
            cap_bottom,
            cap_top,
            Vec3::new(center[0], center[1], center[2]),
        ),
        PrimitiveSpec::Cone { radius, height, segments, cap_bottom, center } => {
            cone(radius, height, segments, cap_bottom, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Plane { width, depth, segs_x, segs_z, center } => {
            Ok(plane(width, depth, segs_x, segs_z, Vec3::new(center[0], center[1], center[2])))
        }
        PrimitiveSpec::Torus { major_radius, minor_radius, major_segments, minor_segments, center } => torus(
            major_radius,
            minor_radius,
            major_segments,
            minor_segments,
            Vec3::new(center[0], center[1], center[2]),
        ),
        PrimitiveSpec::Circle { radius, segments, cap, center } => {
            circle(radius, segments, cap, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Profile { ref points, closed } => {
            let pts: Vec<Vec3> = points.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();
            profile(&pts, closed)
        }
    }
}

/// Adds a face oriented so that `(p1 - p0).cross(p2 - p0)` agrees with `outward`.
pub fn add_oriented_face(
    mesh: &mut BMesh,
    verts: &[VertId],
    loops: &[LoopData],
    outward: Vec3,
    material: u16,
    smooth: bool,
) -> Result<FaceId> {
    let mut vs = verts.to_vec();
    let mut ls = loops.to_vec();
    if vs.len() >= 3 {
        let p0 = mesh.pos(vs[0]);
        let mut n = Vec3::ZERO;
        for i in 1..vs.len() - 1 {
            n += (mesh.pos(vs[i]) - p0).cross(mesh.pos(vs[i + 1]) - p0);
        }
        if n.dot(outward) < 0.0 {
            vs.reverse();
            ls.reverse();
        }
    }
    mesh.add_face(&vs, Some(&ls), material, smooth)
}

/// Creates an axis-aligned box with `subdivisions` segments per axis (1 = 6 quads, 8 verts).
pub fn cube(size: Vec3, center: Vec3, subdivisions: u32) -> BMesh {
    let n = subdivisions.max(1);
    let mut m = BMesh::new();
    let half = size * 0.5;

    // Weld vertices on the surface grid of the box by integer grid coordinates (ix, iy, iz) in 0..=n.
    let mut grid_verts = rustc_hash::FxHashMap::default();
    let mut get_vert = |m: &mut BMesh, ix: u32, iy: u32, iz: u32| -> VertId {
        *grid_verts.entry((ix, iy, iz)).or_insert_with(|| {
            let fx = (ix as f32 / n as f32) * 2.0 - 1.0;
            let fy = (iy as f32 / n as f32) * 2.0 - 1.0;
            let fz = (iz as f32 / n as f32) * 2.0 - 1.0;
            m.add_vert(center + Vec3::new(fx * half.x, fy * half.y, fz * half.z))
        })
    };

    // 6 faces: (fixed_axis, fixed_val, u_axis, v_axis, outward)
    let faces_spec = [
        (2, n, 0, 1, Vec3::new(0.0, 0.0, 1.0)),  // +Z
        (2, 0, 0, 1, Vec3::new(0.0, 0.0, -1.0)), // -Z
        (0, n, 2, 1, Vec3::new(1.0, 0.0, 0.0)),  // +X
        (0, 0, 2, 1, Vec3::new(-1.0, 0.0, 0.0)), // -X
        (1, n, 0, 2, Vec3::new(0.0, 1.0, 0.0)),  // +Y
        (1, 0, 0, 2, Vec3::new(0.0, -1.0, 0.0)), // -Y
    ];

    for (fa, fv, ua, va, outward) in faces_spec {
        for u in 0..n {
            for v in 0..n {
                let coords = [(u, v), (u + 1, v), (u + 1, v + 1), (u, v + 1)];
                let mut vs = [VertId(0); 4];
                let mut ls = [LoopData::default(); 4];
                for (k, &(cu, cv)) in coords.iter().enumerate() {
                    let mut c = [0u32; 3];
                    c[fa] = fv;
                    c[ua] = cu;
                    c[va] = cv;
                    vs[k] = get_vert(&mut m, c[0], c[1], c[2]);
                    ls[k] =
                        LoopData { uv: Vec2::new(cu as f32 / n as f32, cv as f32 / n as f32), uv1: Vec2::default() };
                }
                let _ = add_oriented_face(&mut m, &vs, &ls, outward, 0, false);
            }
        }
    }
    m
}

/// All-quad sphere made by spherifying a subdivided cube (no triangular poles; ideal for Subdivision and sculpting).
pub fn quadsphere(radius: f32, subdivisions: u32, center: Vec3) -> BMesh {
    let segs = 1u32 << subdivisions.clamp(1, 6);
    let mut m = cube(Vec3::new(2.0, 2.0, 2.0), Vec3::ZERO, segs);
    for vid in m.vert_ids().collect::<Vec<_>>() {
        let p = m.pos(vid);
        // Analytical cube-to-sphere mapping gives more uniform quad areas than naive normalization.
        let (x2, y2, z2) = (p.x * p.x, p.y * p.y, p.z * p.z);
        let sx = p.x * (1.0 - y2 * 0.5 - z2 * 0.5 + y2 * z2 / 3.0).max(0.0).sqrt();
        let sy = p.y * (1.0 - z2 * 0.5 - x2 * 0.5 + z2 * x2 / 3.0).max(0.0).sqrt();
        let sz = p.z * (1.0 - x2 * 0.5 - y2 * 0.5 + x2 * y2 / 3.0).max(0.0).sqrt();
        let sp = Vec3::new(sx, sy, sz).normalize() * radius + center;
        m.vert_mut(vid).unwrap().pos = sp;
    }
    for fid in m.face_ids().collect::<Vec<_>>() {
        m.face_mut(fid).unwrap().smooth = true;
    }
    m
}

pub fn uv_sphere(radius: f32, segments: u32, rings: u32, center: Vec3) -> Result<BMesh> {
    if segments < 3 || rings < 2 {
        return Err(ModelError::invalid("uv_sphere requires segments >= 3 and rings >= 2"));
    }
    let mut m = BMesh::new();
    let top = m.add_vert(center + Vec3::new(0.0, radius, 0.0));
    let bottom = m.add_vert(center + Vec3::new(0.0, -radius, 0.0));

    let mut ring_verts = Vec::new();
    for r in 1..rings {
        let v_frac = r as f32 / rings as f32;
        let phi = v_frac * PI;
        let y = phi.cos() * radius;
        let rad = phi.sin() * radius;
        let mut row = Vec::with_capacity(segments as usize);
        for s in 0..segments {
            let th = (s as f32 / segments as f32) * 2.0 * PI;
            row.push(m.add_vert(center + Vec3::new(rad * th.cos(), y, rad * th.sin())));
        }
        ring_verts.push(row);
    }

    let uv_of = |s: u32, r: u32| LoopData {
        uv: Vec2::new(s as f32 / segments as f32, r as f32 / rings as f32),
        uv1: Vec2::default(),
    };

    // Top cap triangles
    for s in 0..segments {
        let sn = (s + 1) % segments;
        let a = top;
        let b = ring_verts[0][s as usize];
        let c = ring_verts[0][sn as usize];
        let out = (m.pos(a) + m.pos(b) + m.pos(c)) / 3.0 - center;
        let _ = add_oriented_face(&mut m, &[a, b, c], &[uv_of(s, 0), uv_of(s, 1), uv_of(s + 1, 1)], out, 0, true);
    }
    // Middle quad bands
    for r in 0..ring_verts.len() - 1 {
        for s in 0..segments {
            let sn = (s + 1) % segments;
            let a = ring_verts[r][s as usize];
            let b = ring_verts[r + 1][s as usize];
            let c = ring_verts[r + 1][sn as usize];
            let d = ring_verts[r][sn as usize];
            let out = (m.pos(a) + m.pos(b) + m.pos(c) + m.pos(d)) * 0.25 - center;
            let _ = add_oriented_face(
                &mut m,
                &[a, b, c, d],
                &[
                    uv_of(s, r as u32 + 1),
                    uv_of(s, r as u32 + 2),
                    uv_of(s + 1, r as u32 + 2),
                    uv_of(s + 1, r as u32 + 1),
                ],
                out,
                0,
                true,
            );
        }
    }
    // Bottom cap triangles
    let last = ring_verts.len() - 1;
    for s in 0..segments {
        let sn = (s + 1) % segments;
        let a = ring_verts[last][s as usize];
        let b = bottom;
        let c = ring_verts[last][sn as usize];
        let out = (m.pos(a) + m.pos(b) + m.pos(c)) / 3.0 - center;
        let _ = add_oriented_face(
            &mut m,
            &[a, b, c],
            &[uv_of(s, rings - 1), uv_of(s, rings), uv_of(s + 1, rings - 1)],
            out,
            0,
            true,
        );
    }
    Ok(m)
}

#[allow(clippy::too_many_arguments)]
pub fn cylinder(
    radius_bottom: f32,
    radius_top: f32,
    height: f32,
    segments: u32,
    height_segments: u32,
    cap_bottom: CapMode,
    cap_top: CapMode,
    center: Vec3,
) -> Result<BMesh> {
    if segments < 3 {
        return Err(ModelError::invalid("cylinder requires segments >= 3"));
    }
    let hsegs = height_segments.max(1);
    let mut m = BMesh::new();
    let mut rings = Vec::with_capacity(hsegs as usize + 1);
    for h in 0..=hsegs {
        let t = h as f32 / hsegs as f32;
        let y = (t - 0.5) * height;
        let r = radius_bottom + (radius_top - radius_bottom) * t;
        let mut row = Vec::with_capacity(segments as usize);
        for s in 0..segments {
            let th = (s as f32 / segments as f32) * 2.0 * PI;
            row.push(m.add_vert(center + Vec3::new(r * th.cos(), y, r * th.sin())));
        }
        rings.push(row);
    }

    for h in 0..hsegs as usize {
        let v0 = h as f32 / hsegs as f32;
        let v1 = (h + 1) as f32 / hsegs as f32;
        for s in 0..segments as usize {
            let sn = (s + 1) % segments as usize;
            let a = rings[h][s];
            let b = rings[h + 1][s];
            let c = rings[h + 1][sn];
            let d = rings[h][sn];
            let mid = (m.pos(a) + m.pos(b) + m.pos(c) + m.pos(d)) * 0.25 - center;
            let out = Vec3::new(mid.x, 0.0, mid.z).normalize();
            let u0 = s as f32 / segments as f32;
            let u1 = (s + 1) as f32 / segments as f32;
            let ls = [
                LoopData { uv: Vec2::new(u0, v0), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u0, v1), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v1), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(u1, v0), uv1: Vec2::default() },
            ];
            let _ = add_oriented_face(&mut m, &[a, b, c, d], &ls, out, 0, true);
        }
    }

    for pair in rings.windows(2) {
        let edge = m.edge_between(pair[0][0], pair[1][0]).unwrap();
        m.edge_mut(edge).unwrap().seam = true;
    }
    if cap_bottom != CapMode::Open || cap_top != CapMode::Open {
        for id in m.face_ids().collect::<Vec<_>>() {
            for l in &mut m.face_mut(id).unwrap().loops {
                l.uv.y = 0.02 + 0.69 * l.uv.y;
            }
        }
        // Keep both caps out of the side chart, independent of world radius.
        for (ring, cap, dir, x, r) in
            [(&rings[0], cap_bottom, -1., 0.25, radius_bottom), (rings.last().unwrap(), cap_top, 1., 0.75, radius_top)]
        {
            if cap == CapMode::Open {
                continue;
            }
            let caps = cap_ring(&mut m, ring, cap, Vec3::UP * dir, center + Vec3::UP * (dir * height * 0.5))?;
            for face in caps {
                for l in &mut m.face_mut(face).unwrap().loops {
                    l.uv = (l.uv - Vec2::new(0.5, 0.5)) * (0.115 / r.abs().max(1e-8)) + Vec2::new(x, 0.86);
                }
            }
            for i in 0..ring.len() {
                let edge = m.edge_between(ring[i], ring[(i + 1) % ring.len()]).unwrap();
                m.edge_mut(edge).unwrap().seam = true;
            }
        }
    }
    Ok(m)
}

pub fn cone(radius: f32, height: f32, segments: u32, cap_bottom: CapMode, center: Vec3) -> Result<BMesh> {
    if segments < 3 {
        return Err(ModelError::invalid("cone requires segments >= 3"));
    }
    let mut m = BMesh::new();
    let apex = m.add_vert(center + Vec3::new(0.0, height * 0.5, 0.0));
    let mut base = Vec::with_capacity(segments as usize);
    for s in 0..segments {
        let th = (s as f32 / segments as f32) * 2.0 * PI;
        base.push(m.add_vert(center + Vec3::new(radius * th.cos(), -height * 0.5, radius * th.sin())));
    }
    for s in 0..segments as usize {
        let sn = (s + 1) % segments as usize;
        let a = base[s];
        let b = apex;
        let c = base[sn];
        let mid = (m.pos(a) + m.pos(c)) * 0.5 - center;
        let out = Vec3::new(mid.x, radius * 0.5, mid.z).normalize();
        let ls = [
            LoopData { uv: Vec2::new(s as f32 / segments as f32, 0.0), uv1: Vec2::default() },
            LoopData { uv: Vec2::new((s as f32 + 0.5) / segments as f32, 1.0), uv1: Vec2::default() },
            LoopData { uv: Vec2::new((s + 1) as f32 / segments as f32, 0.0), uv1: Vec2::default() },
        ];
        let _ = add_oriented_face(&mut m, &[a, b, c], &ls, out, 0, true);
    }
    cap_ring(&mut m, &base, cap_bottom, Vec3::new(0.0, -1.0, 0.0), center + Vec3::new(0.0, -height * 0.5, 0.0))?;
    Ok(m)
}

pub fn plane(width: f32, depth: f32, segs_x: u32, segs_z: u32, center: Vec3) -> BMesh {
    let sx = segs_x.max(1);
    let sz = segs_z.max(1);
    let mut m = BMesh::new();
    let mut grid = Vec::with_capacity((sz + 1) as usize);
    for z in 0..=sz {
        let fz = z as f32 / sz as f32;
        let mut row = Vec::with_capacity((sx + 1) as usize);
        for x in 0..=sx {
            let fx = x as f32 / sx as f32;
            row.push(m.add_vert(center + Vec3::new((fx - 0.5) * width, 0.0, (fz - 0.5) * depth)));
        }
        grid.push(row);
    }
    for z in 0..sz as usize {
        for x in 0..sx as usize {
            let a = grid[z][x];
            let b = grid[z + 1][x];
            let c = grid[z + 1][x + 1];
            let d = grid[z][x + 1];
            let ls = [
                LoopData { uv: Vec2::new(x as f32 / sx as f32, z as f32 / sz as f32), uv1: Vec2::default() },
                LoopData { uv: Vec2::new(x as f32 / sx as f32, (z + 1) as f32 / sz as f32), uv1: Vec2::default() },
                LoopData {
                    uv: Vec2::new((x + 1) as f32 / sx as f32, (z + 1) as f32 / sz as f32),
                    uv1: Vec2::default(),
                },
                LoopData { uv: Vec2::new((x + 1) as f32 / sx as f32, z as f32 / sz as f32), uv1: Vec2::default() },
            ];
            let _ = add_oriented_face(&mut m, &[a, b, c, d], &ls, Vec3::UP, 0, false);
        }
    }
    m
}

pub fn torus(major_radius: f32, minor_radius: f32, major_segs: u32, minor_segs: u32, center: Vec3) -> Result<BMesh> {
    if major_segs < 3 || minor_segs < 3 {
        return Err(ModelError::invalid("torus requires major_segments >= 3 and minor_segments >= 3"));
    }
    let mut m = BMesh::new();
    let mut rings = Vec::with_capacity(major_segs as usize);
    for i in 0..major_segs {
        let u = (i as f32 / major_segs as f32) * 2.0 * PI;
        let radial = Vec3::new(u.cos(), 0.0, u.sin());
        let ring_center = center + radial * major_radius;
        let mut ring = Vec::with_capacity(minor_segs as usize);
        for j in 0..minor_segs {
            let v = (j as f32 / minor_segs as f32) * 2.0 * PI;
            let p = ring_center + radial * (minor_radius * v.cos()) + Vec3::UP * (minor_radius * v.sin());
            ring.push(m.add_vert(p));
        }
        rings.push((ring_center, ring));
    }
    for i in 0..major_segs as usize {
        let in_ = (i + 1) % major_segs as usize;
        let rc = (rings[i].0 + rings[in_].0) * 0.5;
        for j in 0..minor_segs as usize {
            let jn = (j + 1) % minor_segs as usize;
            let a = rings[i].1[j];
            let b = rings[in_].1[j];
            let c = rings[in_].1[jn];
            let d = rings[i].1[jn];
            let out = (m.pos(a) + m.pos(b) + m.pos(c) + m.pos(d)) * 0.25 - rc;
            let ls = [
                LoopData {
                    uv: Vec2::new(i as f32 / major_segs as f32, j as f32 / minor_segs as f32),
                    uv1: Vec2::default(),
                },
                LoopData {
                    uv: Vec2::new((i + 1) as f32 / major_segs as f32, j as f32 / minor_segs as f32),
                    uv1: Vec2::default(),
                },
                LoopData {
                    uv: Vec2::new((i + 1) as f32 / major_segs as f32, (j + 1) as f32 / minor_segs as f32),
                    uv1: Vec2::default(),
                },
                LoopData {
                    uv: Vec2::new(i as f32 / major_segs as f32, (j + 1) as f32 / minor_segs as f32),
                    uv1: Vec2::default(),
                },
            ];
            let _ = add_oriented_face(&mut m, &[a, b, c, d], &ls, out, 0, true);
        }
    }
    Ok(m)
}

pub fn circle(radius: f32, segments: u32, cap: CapMode, center: Vec3) -> Result<BMesh> {
    if segments < 3 {
        return Err(ModelError::invalid("circle requires segments >= 3"));
    }
    let mut m = BMesh::new();
    let mut ring = Vec::with_capacity(segments as usize);
    for s in 0..segments {
        let th = (s as f32 / segments as f32) * 2.0 * PI;
        ring.push(m.add_vert(center + Vec3::new(radius * th.cos(), 0.0, radius * th.sin())));
    }
    for s in 0..segments as usize {
        m.ensure_edge(ring[s], ring[(s + 1) % segments as usize]);
    }
    cap_ring(&mut m, &ring, cap, Vec3::UP, center)?;
    Ok(m)
}

/// Builds a wire profile (vertices + edges, no faces) suitable for `spin` or `extrude_edges`.
pub fn profile(points: &[Vec3], closed: bool) -> Result<BMesh> {
    if points.len() < 2 {
        return Err(ModelError::invalid("profile requires at least 2 points"));
    }
    let mut m = BMesh::new();
    let vs: Vec<VertId> = points.iter().map(|&p| m.add_vert(p)).collect();
    for i in 0..vs.len() - 1 {
        m.ensure_edge(vs[i], vs[i + 1]);
    }
    if closed && vs.len() >= 3 {
        m.ensure_edge(*vs.last().unwrap(), vs[0]);
    }
    Ok(m)
}

/// Caps an ordered ring of vertices using `Strip` (quad strips when even), `Ngon`, `Fan`, or `Open`.
pub fn cap_ring(mesh: &mut BMesh, ring: &[VertId], mode: CapMode, outward: Vec3, center: Vec3) -> Result<Vec<FaceId>> {
    let n = ring.len();
    if n < 3 || mode == CapMode::Open {
        return Ok(Vec::new());
    }
    let mut created = Vec::new();
    let planar_uv = |p: Vec3| -> LoopData {
        let d = p - center;
        let ref_v = if outward.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
        let u = ref_v.cross(outward).normalize();
        let v = outward.cross(u).normalize();
        LoopData { uv: Vec2::new(d.dot(u) + 0.5, d.dot(v) + 0.5), uv1: Vec2::default() }
    };

    match mode {
        CapMode::Open => {}
        CapMode::Ngon => {
            let ls: Vec<LoopData> = ring.iter().map(|&vid| planar_uv(mesh.pos(vid))).collect();
            created.push(add_oriented_face(mesh, ring, &ls, outward, 0, false)?);
        }
        CapMode::Fan => {
            let c = mesh.add_vert(center);
            let cu = planar_uv(center);
            for i in 0..n {
                let a = ring[i];
                let b = ring[(i + 1) % n];
                let ls = [planar_uv(mesh.pos(a)), planar_uv(mesh.pos(b)), cu];
                created.push(add_oriented_face(mesh, &[a, b, c], &ls, outward, 0, false)?);
            }
        }
        CapMode::Strip => {
            if n == 3 || n == 4 {
                let ls: Vec<LoopData> = ring.iter().map(|&vid| planar_uv(mesh.pos(vid))).collect();
                created.push(add_oriented_face(mesh, ring, &ls, outward, 0, false)?);
            } else if n.is_multiple_of(2) {
                // Parallel quad strips bridging opposite arcs: (0,1,n-1), then quads (i, i+1, n-1-i, n-i), etc.
                // Better for circles with n >= 6: pure quad strip pairs (i, i+1, n-2-i, n-1-i) using 0..half.
                // Specifically: for n = 2k, connect left side 0..=k and right side going backwards.
                // End caps are quads when we offset by 1: (0,1,2,n-1) etc., or clean parallel strips:
                // Use vertex 0 as left end and vertex k as right end -> triangles at ends? No:
                // With n = 2k (k >= 3): strips between top arc (0..=k) and bottom arc (n-1 down to k):
                // Face 0: [0, 1, n-2, n-1] is a quad! Wait: 0->1->n-2->n-1 uses 4 distinct verts when n >= 4!
                // Let's trace n=8:
                //   i=0: [0, 1, 2, 7]? No: 0-1, 1-2, 2-7, 7-0 -> chord 2-7; then [2,3,6,7], then [3,4,5,6]!
                // General for even n >= 6:
                //   First quad: [n-1, 0, 1, 2] (uses 4 consecutive boundary verts -> chord 2 <-> n-1)
                //   Middle quads for j in 0..(n/2 - 3): [n-1-j, 2+j, 3+j, n-2-j]
                //   Last quad: [n/2 + 2, n/2 - 1, n/2, n/2 + 1]
                // Wait: verify n=6:
                //   First: [5, 0, 1, 2] -> chord 2-5
                //   Last:  [5, 2, 3, 4] -> uses 5-2-3-4! 2 quads, ZERO triangles!
                // Verify n=8:
                //   [7, 0, 1, 2] (chord 2-7)
                //   [7, 2, 3, 6] (chord 3-6)
                //   [6, 3, 4, 5] (end) -> 3 quads, ZERO triangles!
                // Verify n=16: 7 quads, ZERO triangles!
                let mut left = n - 1;
                let mut right = 2;
                let first = [ring[n - 1], ring[0], ring[1], ring[2]];
                let ls: Vec<LoopData> = first.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                created.push(add_oriented_face(mesh, &first, &ls, outward, 0, false)?);
                while right + 2 < left {
                    let q = [ring[left], ring[right], ring[right + 1], ring[left - 1]];
                    let ls: Vec<LoopData> = q.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                    created.push(add_oriented_face(mesh, &q, &ls, outward, 0, false)?);
                    right += 1;
                    left -= 1;
                }
                if right + 2 == left {
                    let last = [ring[left], ring[right], ring[right + 1], ring[left - 1]];
                    let ls: Vec<LoopData> = last.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                    created.push(add_oriented_face(mesh, &last, &ls, outward, 0, false)?);
                }
            } else {
                // Odd n >= 5: strip of quads ending in one triangle.
                let mut left = n - 1;
                let mut right = 2;
                let first = [ring[n - 1], ring[0], ring[1], ring[2]];
                let ls: Vec<LoopData> = first.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                created.push(add_oriented_face(mesh, &first, &ls, outward, 0, false)?);
                while right + 2 < left {
                    let q = [ring[left], ring[right], ring[right + 1], ring[left - 1]];
                    let ls: Vec<LoopData> = q.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                    created.push(add_oriented_face(mesh, &q, &ls, outward, 0, false)?);
                    right += 1;
                    left -= 1;
                }
                let tri = [ring[left], ring[right], ring[right + 1]];
                let ls: Vec<LoopData> = tri.iter().map(|&v| planar_uv(mesh.pos(v))).collect();
                created.push(add_oriented_face(mesh, &tri, &ls, outward, 0, false)?);
            }
        }
    }
    Ok(created)
}
