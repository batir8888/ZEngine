//! Ray tracing (FR-GFX-04): WGSL compute kernels, acceleration structures of mesh renderers traced with ray
//! queries on DX12 / Vulkan devices that have them (skipped elsewhere), and frames drawn on such a device.

use std::collections::HashSet;
use std::path::Path;

use zengine_assets::AssetDatabase;
use zengine_core::files;
use zengine_math::{DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{Gpu, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, register_builtin_components};

fn renderer() -> Option<Renderer> {
    match Renderer::headless() {
        Ok(r) => Some(r),
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

/// A renderer on a device with ray queries; None (skipped) when the GPU or graphics API has none.
fn rt_renderer() -> Option<Renderer> {
    let gpu = match Gpu::headless_ray_tracing() {
        Ok(g) => g,
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let info = gpu.adapter.get_info();
    if !gpu.ray_tracing() {
        eprintln!("skipped: no ray queries on {} ({:?})", info.name, info.backend);
        return None;
    }
    println!("ray queries on {} ({:?})", info.name, info.backend);
    Some(Renderer::new(gpu).unwrap())
}

fn compute(db: &mut AssetDatabase, root: &Path, name: &str, text: &str) -> String {
    let rel = format!("Assets/{name}.compute");
    files::write_text_file(root.join(&rel), text).unwrap();
    db.refresh();
    db.ref_from_path(&rel)
}

fn object(scene: &mut Scene, mesh: &str, pos: Vec3, euler: Vec3, scale: Vec3) -> u32 {
    let go = scene.create(mesh, None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_rotation = Quat::euler(euler);
        t.local_scale = scale;
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    scene.get_as_mut::<MeshRenderer>(id).unwrap().mesh = mesh.into();
    go
}

const SCALE: &str = "#pragma language wgsl
#pragma kernel Scale

struct Params { scale: f32, count: u32 }
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> source: array<f32>;
@group(0) @binding(2) var<storage, read_write> data: array<f32>;

@compute @workgroup_size(64)
fn Scale(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x < params.count) {
        data[id.x] = source[id.x] * params.scale + 1.0;
    }
}
";

/// Rays from (x, y, z0) along +Z; out: (t or -1, custom data, instance index, hit).
const TRACE: &str = "#pragma language wgsl
#pragma kernel Trace
enable wgpu_ray_query;

struct Params { origin_z: f32, mask: u32, count: u32 }
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var scene: acceleration_structure;
@group(0) @binding(2) var<storage, read> origins: array<vec2<f32>>;
@group(0) @binding(3) var<storage, read_write> hits: array<vec4<f32>>;

@compute @workgroup_size(8)
fn Trace(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    var rq: ray_query;
    let o = vec3<f32>(origins[id.x], params.origin_z);
    rayQueryInitialize(&rq, scene, RayDesc(0u, params.mask, 0.0, 1000.0, o, vec3<f32>(0.0, 0.0, 1.0)));
    rayQueryProceed(&rq);
    let hit = rayQueryGetCommittedIntersection(&rq);
    if (hit.kind == RAY_QUERY_INTERSECTION_NONE) {
        hits[id.x] = vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    } else {
        hits[id.x] = vec4<f32>(hit.t, f32(hit.instance_custom_data), f32(hit.instance_index), 1.0);
    }
}
";

#[test]
fn wgsl_kernels_and_their_errors() {
    let Some(mut r) = renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    let cref = compute(&mut db, dir.path(), "Scale", SCALE);
    let k = r.compute_find_kernel(&mut db, &cref, "Scale");
    assert_eq!(k, 0, "{}", r.shader_error("Assets/Scale.compute"));
    assert_eq!(r.compute_thread_group_size(&mut db, &cref, k), Some([64, 1, 1]));
    const N: usize = 100;
    let (src, dst) = (r.compute_create_buffer(N as i32, 4), r.compute_create_buffer(N as i32, 4));
    let input: Vec<f32> = (0..N).map(|i| i as f32).collect();
    assert!(r.compute_set_data(src, bytemuck::cast_slice(&input), 0));
    r.compute_set_value(&mut db, &cref, "scale", &2.0f32.to_le_bytes());
    r.compute_set_value(&mut db, &cref, "count", &(N as u32).to_le_bytes());
    r.compute_set_buffer(&mut db, &cref, k, "source", src);
    r.compute_set_buffer(&mut db, &cref, k, "data", dst);
    assert!(r.compute_dispatch(&mut db, &cref, k, 2, 1, 1));
    let mut out = vec![0f32; N];
    assert!(r.compute_get_data(dst, bytemuck::cast_slice_mut(&mut out), 0));
    assert!(out.iter().enumerate().all(|(i, &v)| v == i as f32 * 2.0 + 1.0), "{:?}", &out[..8]);

    // Errors are the asset's shader error, not a device error: WGSL syntax, a texture in a kernel, and (on a
    // device made without the Ray Tracing setting) ray queries.
    let bad = compute(&mut db, dir.path(), "Bad", "#pragma language wgsl\n#pragma kernel Main\nfn Main( {}\n");
    assert_eq!(r.compute_find_kernel(&mut db, &bad, "Main"), -1);
    assert!(r.shader_error("Assets/Bad.compute").contains("Bad.compute"), "{}", r.shader_error("Assets/Bad.compute"));
    let tex = compute(
        &mut db,
        dir.path(),
        "Tex",
        "#pragma language wgsl\n#pragma kernel Main\n@group(0) @binding(0) var t: texture_2d<f32>;\n\
         @compute @workgroup_size(1) fn Main() { _ = textureLoad(t, vec2<i32>(0), 0); }\n",
    );
    assert_eq!(r.compute_find_kernel(&mut db, &tex, "Main"), -1);
    assert!(r.shader_error("Assets/Tex.compute").contains("'t' is not a buffer"));
    if !r.gpu().ray_tracing() {
        let trace = compute(&mut db, dir.path(), "Trace", TRACE);
        assert_eq!(r.compute_find_kernel(&mut db, &trace, "Trace"), -1);
        assert!(r.shader_error("Assets/Trace.compute").contains("Ray Tracing project setting"));
        let rtas = r.rtas_create(true, u32::MAX);
        assert!(!r.rtas_build(&mut db, &mut Scene::new(), rtas));
    }
}

/// The closest hit of a ray from `o` along +Z on the triangles of `mesh` placed by `world` (CPU reference).
fn cpu_hit(db: &mut AssetDatabase, mesh: &str, world: &Mat4, o: Vec3) -> Option<f32> {
    let m = db.load_mesh(mesh).unwrap();
    let p: Vec<Vec3> = m.vertices.iter().map(|v| world.transform_point(v.position)).collect();
    let d = Vec3::new(0.0, 0.0, 1.0);
    let mut best: Option<f32> = None;
    for t in m.indices.as_chunks::<3>().0 {
        let (a, b, c) = (p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
        let (e1, e2) = (b - a, c - a);
        let h = d.cross(e2);
        let det = e1.dot(h);
        if det.abs() < 1e-8 {
            continue;
        }
        let s = o - a;
        let u = s.dot(h) / det;
        let q = s.cross(e1);
        let v = d.dot(q) / det;
        let dist = e2.dot(q) / det;
        if (0.0..=1.0).contains(&u) && v >= 0.0 && u + v <= 1.0 && dist > 0.0 {
            best = Some(best.map_or(dist, |x| x.min(dist)));
        }
    }
    best
}

struct Tracer {
    kernel: i32,
    shader: String,
    origins: i32,
    hits: i32,
    rays: Vec<[f32; 2]>,
}

impl Tracer {
    fn trace(&self, r: &mut Renderer, db: &mut AssetDatabase, rtas: i32, mask: u32) -> Option<Vec<[f32; 4]>> {
        r.compute_set_value(db, &self.shader, "origin_z", &0.0f32.to_le_bytes());
        r.compute_set_value(db, &self.shader, "mask", &mask.to_le_bytes());
        r.compute_set_value(db, &self.shader, "count", &(self.rays.len() as u32).to_le_bytes());
        r.compute_set_buffer(db, &self.shader, self.kernel, "scene", rtas);
        r.compute_set_buffer(db, &self.shader, self.kernel, "origins", self.origins);
        r.compute_set_buffer(db, &self.shader, self.kernel, "hits", self.hits);
        if !r.compute_dispatch(db, &self.shader, self.kernel, self.rays.len().div_ceil(8) as u32, 1, 1) {
            return None;
        }
        let mut out = vec![[0f32; 4]; self.rays.len()];
        assert!(r.compute_get_data(self.hits, bytemuck::cast_slice_mut(&mut out), 0));
        Some(out)
    }
}

#[test]
fn rays_hit_the_scene_mesh_renderers() {
    register_builtin_components();
    let Some(mut r) = rt_renderer() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut db = AssetDatabase::new();
    db.set_project_root(dir.path());
    let shader = compute(&mut db, dir.path(), "Trace", TRACE);
    let kernel = r.compute_find_kernel(&mut db, &shader, "Trace");
    assert_eq!(kernel, 0, "{}", r.shader_error("Assets/Trace.compute"));

    // A cube turned about two axes and stretched, a sphere squashed: a transposed or mis-ordered instance
    // transform moves the hits.
    let mut scene = Scene::new();
    let cube = object(
        &mut scene,
        "builtin:Cube",
        Vec3::new(0.0, 0.0, 5.0),
        Vec3::new(20.0, 35.0, 0.0),
        Vec3::new(1.0, 1.5, 2.0),
    );
    let sphere = object(
        &mut scene,
        "builtin:Sphere",
        Vec3::new(3.0, 0.3, 6.0),
        Vec3::new(0.0, 0.0, 30.0),
        Vec3::new(2.0, 1.0, 1.0),
    );
    let rays: Vec<[f32; 2]> = (0..40).map(|i| [-1.2 + i as f32 * 0.13, 0.2 + (i % 3) as f32 * 0.15]).collect();
    let origins = r.compute_create_buffer(rays.len() as i32, 8);
    let hits = r.compute_create_buffer(rays.len() as i32, 16);
    assert!(r.compute_set_data(origins, bytemuck::cast_slice(&rays), 0));
    let tracer = Tracer { kernel, shader, origins, hits, rays };
    let expected = |db: &mut AssetDatabase, scene: &mut Scene, objects: &[(u32, &str)]| -> Vec<Option<(f32, u32)>> {
        tracer
            .rays
            .iter()
            .map(|o| {
                let o = Vec3::new(o[0], o[1], 0.0);
                objects
                    .iter()
                    .filter_map(|&(go, mesh)| cpu_hit(db, mesh, &scene.local_to_world(go), o).map(|t| (t, go)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
            })
            .collect()
    };
    let objects = [(cube, "builtin:Cube"), (sphere, "builtin:Sphere")];
    let want = expected(&mut db, &mut scene, &objects);
    let sphere_only = expected(&mut db, &mut scene, &objects[1..]);
    let hit_count = want.iter().flatten().count();
    assert!((10..40).contains(&hit_count), "{hit_count} of 40 rays should hit");
    // The test sees the rotation's direction: the mirrored cube is hit elsewhere.
    let mut mirrored = Scene::new();
    let m = object(
        &mut mirrored,
        "builtin:Cube",
        Vec3::new(0.0, 0.0, 5.0),
        Vec3::new(-20.0, -35.0, 0.0),
        Vec3::new(1.0, 1.5, 2.0),
    );
    let mirror = expected(&mut db, &mut mirrored, &[(m, "builtin:Cube")]);
    assert!(
        want.iter()
            .zip(&mirror)
            .any(|(a, b)| matches!((a, b), (Some(a), Some(b)) if a.1 == cube && (a.0 - b.0).abs() > 0.05))
    );

    let check = |got: &[[f32; 4]], want: &[Option<(f32, u32)>], ids: &dyn Fn(u32) -> Option<f32>| {
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            match w {
                None => assert_eq!(g[3], 0.0, "ray {i} should miss: {g:?}"),
                Some((t, go)) => {
                    assert_eq!(g[3], 1.0, "ray {i} should hit at {t}: {g:?}");
                    assert!((g[0] - t).abs() < 2e-3, "ray {i}: t {} expected {t}", g[0]);
                    if let Some(id) = ids(*go) {
                        assert_eq!(g[1], id, "ray {i}: custom data");
                    }
                }
            }
        }
    };

    // ---- automatic: every mesh renderer of the scene
    let auto = r.rtas_create(true, u32::MAX);
    assert!(tracer.trace(&mut r, &mut db, auto, 0xFF).is_none(), "not built yet");
    assert!(r.rtas_build(&mut db, &mut scene, auto));
    assert_eq!(r.rtas_instance_count(auto), 2);
    let got = tracer.trace(&mut r, &mut db, auto, 0xFF).unwrap();
    check(&got, &want, &|_| None);

    // Layer mask: the cube on layer 8 is left out.
    scene.get_mut(cube).unwrap().layer = 8;
    let no_cube = r.rtas_create(true, !(1 << 8));
    assert!(r.rtas_build(&mut db, &mut scene, no_cube));
    assert_eq!(r.rtas_instance_count(no_cube), 1);
    let got = tracer.trace(&mut r, &mut db, no_cube, 0xFF).unwrap();
    check(&got, &sphere_only, &|_| None);

    // ---- manual: instances with ids and masks
    let manual = r.rtas_create(false, 0);
    let h_cube = r.rtas_add_renderer(&mut db, &scene, manual, cube, 0x01, 10);
    let h_sphere = r.rtas_add_renderer(&mut db, &scene, manual, sphere, 0x02, 20);
    assert!(h_cube > 0 && h_sphere > 0 && h_cube != h_sphere);
    let empty = scene.create("Empty", None);
    assert_eq!(r.rtas_add_renderer(&mut db, &scene, manual, empty, 0xFF, 0), -1);
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    let ids = |go: u32| Some(if go == cube { 10.0 } else { 20.0 });
    check(&tracer.trace(&mut r, &mut db, manual, 0xFF).unwrap(), &want, &ids);
    // A ray mask that takes only the sphere's instances.
    check(&tracer.trace(&mut r, &mut db, manual, 0x02).unwrap(), &sphere_only, &ids);
    // Moved: the instance keeps its old transform until updated (and built), then takes the new one.
    scene.transform_mut(sphere).local_position = Vec3::new(-0.5, 0.3, 9.0);
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    check(&tracer.trace(&mut r, &mut db, manual, 0x02).unwrap(), &sphere_only, &ids);
    r.rtas_update(&scene, manual, sphere, None, Some(21));
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    let moved = expected(&mut db, &mut scene, &objects[1..]);
    check(&tracer.trace(&mut r, &mut db, manual, 0x02).unwrap(), &moved, &|_| Some(21.0));
    // Removed by handle, then by game object; an empty structure misses everything.
    r.rtas_remove(manual, h_sphere, 0);
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    assert_eq!(r.rtas_instance_count(manual), 1);
    r.rtas_remove(manual, 0, cube);
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    assert_eq!(r.rtas_instance_count(manual), 0);
    assert!(tracer.trace(&mut r, &mut db, manual, 0xFF).unwrap().iter().all(|h| h[3] == 0.0));
    // The default id is the instance's index.
    r.rtas_add_renderer(&mut db, &scene, manual, sphere, 0xFF, zengine_render::raytracing::INSTANCE_ID_INDEX);
    assert!(r.rtas_build(&mut db, &mut scene, manual));
    check(&tracer.trace(&mut r, &mut db, manual, 0xFF).unwrap(), &moved, &|_| Some(0.0));
    r.rtas_release(manual);
    assert!(tracer.trace(&mut r, &mut db, manual, 0xFF).is_none(), "released");
}

/// On DX12 a device with ray tracing compiles every shader with DXC instead of FXC: frames must stay the same.
#[test]
fn frames_on_a_ray_tracing_device_match() {
    register_builtin_components();
    let Some(mut rt) = rt_renderer() else { return };
    let Some(mut plain) = renderer() else { return };
    let frame = |r: &mut Renderer| {
        let mut db = AssetDatabase::new();
        let mut scene = Scene::new();
        object(&mut scene, "builtin:Plane", Vec3::ZERO, Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
        object(
            &mut scene,
            "builtin:Cube",
            Vec3::new(-1.0, 0.5, 0.0),
            Vec3::new(0.0, 30.0, 0.0),
            Vec3::new(1.0, 1.0, 1.0),
        );
        object(&mut scene, "builtin:Sphere", Vec3::new(1.0, 0.5, 0.0), Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
        let light = scene.create("Light", None);
        scene.transform_mut(light).local_rotation = Quat::euler(Vec3::new(50.0, -30.0, 0.0));
        scene.add_component(light, "Light").unwrap();
        let eye = Vec3::new(0.0, 3.0, -6.0);
        let vp = ViewParams {
            camera_pos: eye,
            view: Mat4::look_at_lh(eye, Vec3::new(0.0, 0.5, 0.0), Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, 320.0 / 180.0, 0.1, 100.0),
            ..Default::default()
        };
        let mut target = r.create_render_target(320, 180);
        r.render_scene(&mut db, &mut scene, &vp, &mut target);
        r.readback_rgba(&target).unwrap()
    };
    let (a, b) = (frame(&mut rt), frame(&mut plain));
    let colors: HashSet<&[u8; 4]> = a.as_chunks::<4>().0.iter().step_by(31).collect();
    assert!(colors.len() > 20, "{} colours", colors.len());
    let diff: f64 = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .map(|(x, y)| (0..3).map(|c| (x[c] as i32 - y[c] as i32).unsigned_abs()).max().unwrap() as f64)
        .sum::<f64>()
        / (320.0 * 180.0);
    assert!(diff < 1.0, "mean channel difference {diff:.3}");
}
