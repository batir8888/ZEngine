//! The rays of the real-time light probes (radiance cascades) on the GPU, through the two-level tree of a scene,
//! against every triangle on the CPU: mirrored and stretched objects, many of them, a large mesh and a fence.

use std::sync::Arc;

use zengine_assets::{Material, Mesh, Texture, Vertex};
use zengine_gi::realtime::RtObject;
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};
use zengine_render::Renderer;

/// A small generator of numbers in [0, 1) that the test repeats.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn vec(&mut self, lo: f32, hi: f32) -> Vec3 {
        Vec3::new(lo + (hi - lo) * self.next(), lo + (hi - lo) * self.next(), lo + (hi - lo) * self.next())
    }
}

fn mesh(vertices: Vec<Vertex>) -> Arc<Mesh> {
    let mut m = Mesh { indices: (0..vertices.len() as u32).collect(), vertices, ..Default::default() };
    m.recalculate_bounds();
    Arc::new(m)
}

/// `n` triangles about the unit cube, each up to `size` across.
fn soup(numbers: &mut Numbers, n: usize, size: f32) -> Arc<Mesh> {
    let mut vertices = Vec::with_capacity(n * 3);
    for _ in 0..n {
        let centre = numbers.vec(-1.0, 1.0);
        for _ in 0..3 {
            let position = centre + numbers.vec(-size, size);
            vertices.push(Vertex { position, normal: Vec3::ZERO, uv: Vec2::new(0.0, 0.0) });
        }
    }
    mesh(vertices)
}

/// A square of side 1 at z 0 facing -z, with the whole of a map across it.
fn card() -> Arc<Mesh> {
    let corner = |x: f32, y: f32| Vertex {
        position: Vec3::new(x - 0.5, y - 0.5, 0.0),
        normal: Vec3::new(0.0, 0.0, -1.0),
        uv: Vec2::new(x, y),
    };
    mesh(vec![
        corner(0.0, 0.0),
        corner(0.0, 1.0),
        corner(1.0, 1.0),
        corner(0.0, 0.0),
        corner(1.0, 1.0),
        corner(1.0, 0.0),
    ])
}

fn object(id: u64, mesh: &Arc<Mesh>, world: Mat4) -> RtObject {
    RtObject { id, mesh: mesh.clone(), material: None, albedo_map: None, emission_map: None, tint: Color::WHITE, world }
}

/// A triangle in the world as the CPU sees it.
struct WorldTri {
    id: u64,
    p: [Vec3; 3],
    uv: [Vec2; 3],
    /// Seen from both sides: no back.
    both: bool,
    /// Holes where u < 0.5.
    fence: bool,
}

fn world_tris(objects: &[RtObject]) -> Vec<WorldTri> {
    let mut all = Vec::new();
    for o in objects {
        let m = o.material.as_deref();
        let fence = m.is_some_and(|m| m.blend_mode == 1) && o.albedo_map.is_some();
        let both = fence || m.is_some_and(|m| m.double_sided);
        for t in o.mesh.indices.as_chunks::<3>().0 {
            let v = t.map(|i| &o.mesh.vertices[i as usize]);
            all.push(WorldTri {
                id: o.id,
                p: v.map(|v| o.world.transform_point(v.position)),
                uv: v.map(|v| v.uv),
                both,
                fence,
            });
        }
    }
    all
}

/// Möller-Trumbore on both faces: (t, u, v).
fn intersect(p: &[Vec3; 3], o: Vec3, d: Vec3) -> Option<(f32, f32, f32)> {
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let q = d.cross(e2);
    let det = e1.dot(q);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = o - p[0];
    let u = s.dot(q) / det;
    let r = s.cross(e1);
    let v = d.dot(r) / det;
    let t = e2.dot(r) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 1e-5).then_some((t, u, v))
}

/// A hit: t, object, back.
type Hit = (f32, u64, bool);

/// What the CPU finds: the nearest hit, the nearest from `from` on (t, object), whether anything is in the way.
type Found = (Option<Hit>, Option<(f32, u64)>, bool);

fn trace(tris: &[WorldTri], o: Vec3, d: Vec3, max_t: f32, from: f32) -> Found {
    let (mut h0, mut h1): (Option<Hit>, Option<(f32, u64)>) = (None, None);
    for w in tris {
        let Some((t, u, v)) = intersect(&w.p, o, d) else { continue };
        if t >= max_t {
            continue;
        }
        if w.fence {
            let uv = w.uv[0] * (1.0 - u - v) + w.uv[1] * u + w.uv[2] * v;
            if uv.x - uv.x.floor() < 0.5 {
                continue;
            }
        }
        let back = !w.both && (w.p[1] - w.p[0]).cross(w.p[2] - w.p[0]).dot(d) > 0.0;
        if h0.is_none_or(|h| t < h.0) {
            h0 = Some((t, w.id, back));
        }
        if t >= from && h1.is_none_or(|h| t < h.0) {
            h1 = Some((t, w.id));
        }
    }
    (h0, h1, h0.is_some())
}

#[test]
fn probe_rays_find_what_every_triangle_finds() {
    let mut r = match Renderer::headless() {
        Ok(r) => r,
        Err(e) => return eprintln!("skipping: {e}"),
    };
    let mut numbers = Numbers(7);
    let small = soup(&mut numbers, 48, 0.4);
    let large = soup(&mut numbers, 3000, 0.15);
    let card = card();
    let mut objects = vec![
        object(1, &small, Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0))),
        // Stretched and turned.
        object(
            2,
            &small,
            Mat4::trs(Vec3::new(-3.0, 1.0, 0.0), Quat::euler(Vec3::new(30.0, 50.0, 10.0)), Vec3::new(1.0, 3.0, 0.5)),
        ),
        // Mirrored: its faces turn the other way round.
        object(
            3,
            &small,
            Mat4::trs(Vec3::new(0.0, 0.0, 4.0), Quat::euler(Vec3::new(0.0, 20.0, 0.0)), Vec3::new(-1.0, 1.0, 1.0)),
        ),
        object(4, &large, Mat4::trs(Vec3::new(0.0, -3.0, -2.0), Quat::IDENTITY, Vec3::new(2.0, 2.0, 2.0))),
    ];
    // Many instances: a deeper tree over them.
    for k in 0..40u64 {
        let at = Vec3::new((k % 8) as f32 * 1.7 - 6.0, 4.0 + (k / 8) as f32 * 1.3, (k % 5) as f32 - 2.0);
        objects.push(object(
            100 + k,
            &small,
            Mat4::trs(at, Quat::euler(Vec3::new(k as f32 * 9.0, 0.0, 0.0)), Vec3::ONE * 0.4),
        ));
    }
    // Seen from both sides.
    let two_sided = Arc::new(Material { double_sided: true, ..Default::default() });
    objects.push(RtObject {
        material: Some(two_sided),
        ..object(5, &small, Mat4::from_translation(Vec3::new(5.0, -1.0, 3.0)))
    });
    // A fence: alpha 0 on the left half of its map, 1 on the right.
    let holes = Arc::new(Texture {
        width: 2,
        height: 1,
        rgba: vec![255, 255, 255, 0, 255, 255, 255, 255],
        ..Default::default()
    });
    let fence = Arc::new(Material { blend_mode: 1, cutoff: 0.5, ..Default::default() });
    objects.push(RtObject {
        material: Some(fence),
        albedo_map: Some(holes),
        ..object(6, &card, Mat4::trs(Vec3::new(0.0, 0.0, -5.0), Quat::IDENTITY, Vec3::new(6.0, 6.0, 1.0)))
    });
    let tris = world_tris(&objects);

    let mut rays = Vec::new();
    let targets: Vec<Vec3> = objects.iter().map(|o| o.world.translation()).collect();
    for k in 0..8192 {
        let o = numbers.vec(-9.0, 9.0);
        // Most at an object, the others anywhere.
        let d = if k % 4 != 3 {
            let at = targets[(numbers.next() * targets.len() as f32) as usize % targets.len()];
            (at + numbers.vec(-0.7, 0.7) - o).normalize()
        } else {
            numbers.vec(-1.0, 1.0).normalize()
        };
        let max_t = if k % 3 == 0 { 1e30 } else { 2.0 + numbers.next() * 20.0 };
        let from = if k % 4 == 0 { 0.0 } else { numbers.next() * 6.0 };
        rays.push([o.x, o.y, o.z, max_t, d.x, d.y, d.z, from]);
    }
    let (hits, ids) = r.probe_rays(objects, &rays).expect("rays on the GPU");
    assert_eq!(hits.len(), rays.len());

    let id_of = |bits: f32| ids.get(bits.to_bits() as usize).copied();
    let near = |a: f32, b: f32| (a - b).abs() <= 2e-3 * a.abs().max(1.0);
    let (mut wrong, mut hit, mut later, mut back, mut fenced) = (Vec::new(), 0, 0, 0, 0);
    for (k, (ray, h)) in rays.iter().zip(&hits).enumerate() {
        let (o, d) = (Vec3::new(ray[0], ray[1], ray[2]), Vec3::new(ray[4], ray[5], ray[6]));
        let (h0, h1, any) = trace(&tris, o, d, ray[3], ray[7]);
        let gpu0 = (h[0] >= 0.0).then(|| (h[0], id_of(h[1]), h[3] > 0.5));
        let gpu1 = (h[4] >= 0.0).then_some((h[4], ()));
        // Two surfaces at the same t may go either way; so may a ray along an edge, which `wrong` allows a few of.
        let same0 = match (h0, gpu0) {
            (None, None) => true,
            (Some((t, id, b)), Some((gt, gid, gb))) => near(t, gt) && (gid != Some(id) || gb == b),
            _ => false,
        };
        let same1 = match (h1, gpu1) {
            (None, None) => true,
            (Some((t, _)), Some((gt, _))) => near(t, gt),
            _ => false,
        };
        let same_any = any == (h[8] > 0.5);
        if !(same0 && same1 && same_any) {
            wrong.push(format!("ray {k}: cpu {h0:?} {h1:?} {any}, gpu {gpu0:?} {gpu1:?} {}", h[8] > 0.5));
        }
        hit += h0.is_some() as usize;
        later += h1.is_some_and(|h| h0.is_some_and(|h0| h.0 > h0.0)) as usize;
        back += h0.is_some_and(|h| h.2) as usize;
        fenced += h0.is_some_and(|h| h.1 == 6) as usize;
    }
    eprintln!(
        "probe rays: {hit} hit, {later} a later surface from their start on, {back} a back, {fenced} the fence; {} differ",
        wrong.len()
    );
    assert!(wrong.len() <= rays.len() / 500, "{} of {} rays differ:\n{}", wrong.len(), rays.len(), wrong.join("\n"));
    // What the rays have to have met for the test to say anything.
    assert!(hit > 1500 && later > 60 && back > 600 && fenced > 150, "{hit} {later} {back} {fenced}");
}
