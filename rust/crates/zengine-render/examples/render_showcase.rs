//! Visual showcase scenes for the 5 renderer quality upgrades (before/after comparison).
//!
//! `cargo run --release -p zengine-render --example render_showcase -- <out_dir> [width height]`
//! renders:
//! - `01_reflection_probe.png` — HDR ReflectionProbe, GGX prefiltered cubemap & multi-scattering rough metals
//! - `02_tonemap_bloom_exposure.png` — auto_exposure -> bloom order, mip-pyramid bloom, tonemapping & banding
//! - `03_ssr_ssao.png` — SSR replacement (vs lerp over direct light), roughness blur & indirect-only SSAO
//! - `03b_out_of_the_box.png` — default unconfigured 3D camera (`PostSettings::out_of_the_box`)
//! - `04_tangents_contact.png` — mirrored UV normal-map seam (vertex tangents vs ddx/ddy) & contact shadows
//! - `05_reversed_z_fog.png` — 0.1..1000 m coplanar plates (Depth24 vs Reversed-Z) & height fog / scattering

use std::sync::Arc;
use std::time::Duration;

use zengine_assets::{AssetDatabase, Material, Mesh, Texture, Vertex};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec2, Vec3};
use zengine_render::{Antialiasing, Renderer, ViewParams};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light, MeshRenderer, PostSettings, ProbeRefresh, ReflectionProbe, register_builtin_components, resolve_camera_post,
};

const WIDTH: u32 = 1024;
const HEIGHT: u32 = 576;

fn register_mat(db: &mut AssetDatabase, name: &str, m: Material) {
    db.register_transient_material(name, Some(Arc::new(m)));
}

fn brick_normal_map(size: usize) -> Texture {
    let mut h = vec![0.0f32; size * size];
    for y in 0..size {
        let v = y as f32 / size as f32;
        let row = (v * 8.0).floor() as i32;
        let fy = (v * 8.0).fract();
        for x in 0..size {
            let u = x as f32 / size as f32;
            let shift = if row & 1 != 0 { 0.5 } else { 0.0 };
            let fx = (u * 4.0 + shift).fract();
            let bx = fx.min(1.0 - fx);
            let by = fy.min(1.0 - fy);
            let bevel_x = (bx / 0.10).clamp(0.0, 1.0);
            let bevel_y = (by / 0.16).clamp(0.0, 1.0);
            let grain = ((u * 53.0).sin() * (v * 67.0).cos() * 0.08 + (u * 131.0 + v * 97.0).sin() * 0.04) * bevel_x;
            let mortar = if bx < 0.035 || by < 0.055 { 0.0 } else { 1.0 };
            h[y * size + x] = (bevel_x.min(bevel_y) * mortar + grain).clamp(0.0, 1.0);
        }
    }
    let mut rgba = Vec::with_capacity(size * size * 4);
    let sample = |x: i32, y: i32| {
        let xx = x.rem_euclid(size as i32) as usize;
        let yy = y.rem_euclid(size as i32) as usize;
        h[yy * size + xx]
    };
    let strength = 6.0f32;
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let dx = (sample(x + 1, y) - sample(x - 1, y)) * strength;
            // OpenGL +Y up (v grows down in texture)
            let dy = (sample(x, y - 1) - sample(x, y + 1)) * strength;
            let n = Vec3::new(-dx, -dy, 1.0).normalize();
            let r = ((n.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            let g = ((n.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            let b = ((n.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Texture {
        name: "showcase:brick_n".into(),
        width: size as i32,
        height: size as i32,
        source_width: size as i32,
        source_height: size as i32,
        srgb: false,
        mipmaps: true,
        rgba,
        ..Default::default()
    }
}

fn mirrored_uv_wall() -> Mesh {
    // Vertical wall facing -Z with two halves sharing a mirrored UV seam at x = 0.
    // Right half flips U (mirrors), stressing ddx/ddy vs proper vertex tangents.
    let n = Vec3::new(0.0, 0.0, -1.0);
    let vertices = vec![
        // Left half: u 0 -> 1
        Vertex { position: Vec3::new(-2.4, 0.0, 0.0), normal: n, uv: Vec2::new(0.0, 1.0) },
        Vertex { position: Vec3::new(0.0, 0.0, 0.0), normal: n, uv: Vec2::new(1.0, 1.0) },
        Vertex { position: Vec3::new(0.0, 2.4, 0.0), normal: n, uv: Vec2::new(1.0, 0.0) },
        Vertex { position: Vec3::new(-2.4, 2.4, 0.0), normal: n, uv: Vec2::new(0.0, 0.0) },
        // Right half (mirrored): u 1 -> 0
        Vertex { position: Vec3::new(0.0, 0.0, 0.0), normal: n, uv: Vec2::new(1.0, 1.0) },
        Vertex { position: Vec3::new(2.4, 0.0, 0.0), normal: n, uv: Vec2::new(0.0, 1.0) },
        Vertex { position: Vec3::new(2.4, 2.4, 0.0), normal: n, uv: Vec2::new(0.0, 0.0) },
        Vertex { position: Vec3::new(0.0, 2.4, 0.0), normal: n, uv: Vec2::new(1.0, 0.0) },
    ];
    let indices = vec![0, 2, 1, 0, 3, 2, 4, 6, 5, 4, 7, 6];
    Mesh { name: "showcase:mirrored_wall".into(), vertices, indices, ..Default::default() }
}

fn database() -> AssetDatabase {
    register_builtin_components();
    let mut db = AssetDatabase::new();

    let brick = brick_normal_map(256);
    db.register_transient_texture("sc:brick_n", Some(Arc::new(brick)));
    db.register_transient_mesh("sc:mirrored_wall", Some(Arc::new(mirrored_uv_wall())));

    let plain = |name: &'static str, color: Color, metallic: f32, roughness: f32| {
        (name, Material { color, metallic, roughness, ..Default::default() })
    };
    for (name, m) in [
        plain("sc:white", Color::rgba(0.78, 0.78, 0.78, 1.0), 0.0, 0.80),
        plain("sc:dark", Color::rgba(0.10, 0.11, 0.13, 1.0), 0.0, 0.75),
        plain("sc:mid_grey", Color::rgba(0.32, 0.34, 0.38, 1.0), 0.0, 0.65),
        plain("sc:floor_gloss", Color::rgba(0.14, 0.15, 0.17, 1.0), 0.0, 0.06),
        plain("sc:floor_semi", Color::rgba(0.14, 0.15, 0.17, 1.0), 0.0, 0.26),
        plain("sc:floor_rough", Color::rgba(0.14, 0.15, 0.17, 1.0), 0.0, 0.50),
        plain("sc:ground", Color::rgba(0.36, 0.35, 0.32, 1.0), 0.0, 0.90),
        plain("sc:red_wall", Color::rgba(0.72, 0.14, 0.11, 1.0), 0.0, 0.75),
        plain("sc:blue_wall", Color::rgba(0.12, 0.24, 0.68, 1.0), 0.0, 0.75),
        plain("sc:green_wall", Color::rgba(0.14, 0.58, 0.18, 1.0), 0.0, 0.75),
        plain("sc:orange_plate", Color::rgba(0.95, 0.42, 0.08, 1.0), 0.0, 0.65),
        plain("sc:white_plate", Color::rgba(0.88, 0.90, 0.94, 1.0), 0.0, 0.65),
        plain("sc:gold_05", Color::rgba(1.0, 0.78, 0.36, 1.0), 1.0, 0.05),
        plain("sc:gold_25", Color::rgba(1.0, 0.78, 0.36, 1.0), 1.0, 0.25),
        plain("sc:gold_45", Color::rgba(1.0, 0.78, 0.36, 1.0), 1.0, 0.45),
        plain("sc:gold_70", Color::rgba(1.0, 0.78, 0.36, 1.0), 1.0, 0.70),
        plain("sc:gold_90", Color::rgba(1.0, 0.78, 0.36, 1.0), 1.0, 0.90),
        plain("sc:chrome", Color::rgba(0.92, 0.92, 0.94, 1.0), 1.0, 0.04),
        plain("sc:plastic", Color::rgba(0.82, 0.82, 0.84, 1.0), 0.0, 0.18),
    ] {
        register_mat(&mut db, name, m);
    }

    // HDR emissive materials (authored in sRGB-encoded space matching ShadeMesh ToLinear; e.g. 2.6^2.4 ~= 10 linear)
    let emissive = |_name: &str, base: Color, em: Color| Material {
        color: base,
        emission: em,
        roughness: 0.4,
        ..Default::default()
    };
    register_mat(&mut db, "sc:em_warm", emissive("sc:em_warm", Color::BLACK, Color::rgba(2.5, 1.8, 0.9, 1.0)));
    register_mat(&mut db, "sc:em_cyan", emissive("sc:em_cyan", Color::BLACK, Color::rgba(0.8, 1.9, 2.4, 1.0)));
    register_mat(&mut db, "sc:em_red", emissive("sc:em_red", Color::BLACK, Color::rgba(2.8, 0.6, 0.55, 1.0)));
    register_mat(&mut db, "sc:em_orange", emissive("sc:em_orange", Color::BLACK, Color::rgba(2.9, 1.5, 0.45, 1.0)));
    register_mat(&mut db, "sc:em_green", emissive("sc:em_green", Color::BLACK, Color::rgba(0.55, 2.8, 0.7, 1.0)));
    register_mat(&mut db, "sc:em_blue", emissive("sc:em_blue", Color::BLACK, Color::rgba(0.65, 1.1, 3.0, 1.0)));
    register_mat(&mut db, "sc:em_white", emissive("sc:em_white", Color::BLACK, Color::rgba(2.8, 2.5, 2.1, 1.0)));

    // Brick normal-mapped material for tangent test
    register_mat(
        &mut db,
        "sc:brick",
        Material {
            color: Color::rgba(0.68, 0.38, 0.26, 1.0),
            normal_map: "sc:brick_n".into(),
            normal_scale: 1.35,
            roughness: 0.32,
            metallic: 0.15,
            tiling: Vec2::new(1.5, 1.5),
            ..Default::default()
        },
    );

    // Checkerboard-less subtle floor for contact shadows
    register_mat(
        &mut db,
        "sc:concrete",
        Material { color: Color::rgba(0.62, 0.60, 0.56, 1.0), roughness: 0.82, metallic: 0.0, ..Default::default() },
    );

    db
}

fn place(scene: &mut Scene, mesh: &str, mat: &str, pos: Vec3, scale: Vec3) {
    let go = scene.create("Obj", None);
    {
        let mut t = scene.transform_mut(go);
        t.local_position = pos;
        t.local_scale = scale;
    }
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let mr = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    mr.mesh = mesh.into();
    mr.material = mat.into();
}

fn cube(scene: &mut Scene, mat: &str, min: [f32; 3], max: [f32; 3]) {
    let (a, b) = (Vec3::new(min[0], min[1], min[2]), Vec3::new(max[0], max[1], max[2]));
    place(scene, "builtin:Cube", mat, (a + b) * 0.5, b - a);
}

fn add_dir_light(scene: &mut Scene, euler_x: f32, euler_y: f32, color: Color, intensity: f32) {
    let go = scene.create("Sun", None);
    scene.transform_mut(go).local_rotation = Quat::euler(Vec3::new(euler_x, euler_y, 0.0));
    let id = scene.add_component(go, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    l.light_type = 0;
    l.color = color;
    l.intensity = intensity;
    l.shadows = true;
}

fn add_point_light(scene: &mut Scene, pos: Vec3, color: Color, intensity: f32, range: f32) {
    let go = scene.create("PointLight", None);
    scene.transform_mut(go).local_position = pos;
    let id = scene.add_component(go, "Light").unwrap();
    let l = scene.get_as_mut::<Light>(id).unwrap();
    l.light_type = 1;
    l.color = color;
    l.intensity = intensity;
    l.range = range;
    l.shadows = true;
}

fn add_probe(scene: &mut Scene, pos: Vec3, size: Vec3, resolution: i32) {
    let go = scene.create("ReflectionProbe", None);
    scene.transform_mut(go).local_position = pos;
    let id = scene.add_component(go, "ReflectionProbe").unwrap();
    let p = scene.get_as_mut::<ReflectionProbe>(id).unwrap();
    p.refresh = ProbeRefresh::OnAwake as i32;
    p.size = size;
    p.box_projection = true;
    p.resolution = resolution;
    p.blend_distance = 0.5;
    p.intensity = 1.0;
}

/// Scene 1: HDR ReflectionProbe + rough metal spheres (roughness 0.05..0.90) + HDR panels.
fn scene_01_probe() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    cube(&mut s, "sc:dark", [-8.0, -0.3, -6.0], [8.0, 0.0, 8.0]);
    cube(&mut s, "sc:dark", [-8.0, 5.5, -6.0], [8.0, 5.8, 8.0]);
    cube(&mut s, "sc:mid_grey", [-8.0, 0.0, 7.6], [8.0, 5.5, 8.0]); // back wall
    cube(&mut s, "sc:red_wall", [-8.0, 0.0, -6.0], [-7.6, 5.5, 8.0]); // left wall
    cube(&mut s, "sc:blue_wall", [7.6, 0.0, -6.0], [8.0, 5.5, 8.0]); // right wall
    // Bright HDR light strips near cubemap face seams (sharp contrast to reveal seam & LDR clipping)
    cube(&mut s, "sc:em_warm", [-7.58, 1.5, -1.5], [-7.50, 4.2, 2.5]);
    cube(&mut s, "sc:em_cyan", [7.50, 1.5, -1.5], [7.58, 4.2, 2.5]);
    cube(&mut s, "sc:em_white", [-1.8, 5.42, 0.0], [1.8, 5.50, 3.0]);
    // Five metallic spheres with increasing roughness
    for (i, mat) in ["sc:gold_05", "sc:gold_25", "sc:gold_45", "sc:gold_70", "sc:gold_90"].iter().enumerate() {
        let x = (i as f32 - 2.0) * 2.1;
        place(&mut s, "builtin:Sphere", mat, Vec3::new(x, 1.3, 2.2), Vec3::new(1.75, 1.75, 1.75));
        cube(&mut s, "sc:dark", [x - 0.55, 0.0, 1.65], [x + 0.55, 0.45, 2.75]);
    }
    // Large chrome ball above for clear cube seam inspection
    place(&mut s, "builtin:Sphere", "sc:chrome", Vec3::new(0.0, 3.6, 4.5), Vec3::new(1.6, 1.6, 1.6));
    add_probe(&mut s, Vec3::new(0.0, 2.2, 1.5), Vec3::new(16.0, 6.8, 14.0), 256);
    add_dir_light(&mut s, 32.0, -35.0, Color::rgba(1.0, 0.96, 0.88, 1.0), 1.4);
    add_point_light(&mut s, Vec3::new(0.0, 4.8, 1.0), Color::rgba(1.0, 0.95, 0.85, 1.0), 1.6, 16.0);
    let post = PostSettings {
        enabled: true,
        tonemap: 1,
        exposure: 1.0,
        bloom: true,
        bloom_intensity: 0.3,
        bloom_threshold: 1.0,
        ..Default::default()
    };
    (s, Vec3::new(0.0, 2.1, -4.8), Vec3::new(0.0, 1.7, 2.4), post, true)
}

/// Scene 2: Dark room with HDR emissive colors, twilight sky gradient, auto_exposure + bloom.
fn scene_02_tonemap_bloom() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    s.settings.sky_top = Color::rgba(0.02, 0.03, 0.09, 1.0);
    s.settings.sky_horizon = Color::rgba(0.14, 0.19, 0.32, 1.0);
    s.settings.sky_ground = Color::rgba(0.03, 0.03, 0.04, 1.0);
    s.settings.ambient = Color::rgba(0.06, 0.07, 0.10, 1.0);
    s.settings.ambient_intensity = 0.5;
    cube(&mut s, "sc:dark", [-9.0, -0.3, -8.0], [9.0, 0.0, 8.0]);
    cube(&mut s, "sc:dark", [-9.0, 0.0, 6.0], [-4.5, 4.2, 6.4]);
    cube(&mut s, "sc:dark", [4.5, 0.0, 6.0], [9.0, 4.2, 6.4]);
    cube(&mut s, "sc:dark", [-9.0, 4.2, 6.0], [9.0, 5.2, 6.4]);
    // Emissive spheres showcasing highlight desaturation (Narkowicz ACES vs AgX) and bloom halo shape
    for (i, mat) in ["sc:em_red", "sc:em_orange", "sc:em_white", "sc:em_green", "sc:em_blue"].iter().enumerate() {
        let x = (i as f32 - 2.0) * 2.1;
        place(&mut s, "builtin:Sphere", mat, Vec3::new(x, 1.35, 3.0), Vec3::new(0.85, 0.85, 0.85));
        cube(&mut s, "sc:mid_grey", [x - 0.35, 0.0, 2.65], [x + 0.35, 0.85, 3.35]);
    }
    add_point_light(&mut s, Vec3::new(0.0, 2.6, 2.0), Color::rgba(1.0, 0.88, 0.72, 1.0), 0.9, 14.0);
    let post = PostSettings {
        enabled: true,
        auto_exposure: true,
        exposure: 1.0,
        tonemap: 1,
        bloom: true,
        bloom_threshold: 1.0,
        bloom_intensity: 0.45,
        ..Default::default()
    };
    (s, Vec3::new(0.0, 2.1, -5.2), Vec3::new(0.0, 1.9, 3.5), post, false)
}

/// Scene 3: SSR over direct sunlight + roughness strip (0.06, 0.26, 0.50) + SSAO on sunlit wall corner.
fn scene_03_ssr_ssao() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    // Three floor strips: glossy (0.06), semi-rough (0.26), rougher (0.50)
    cube(&mut s, "sc:floor_gloss", [-9.0, -0.4, -10.0], [-2.0, 0.0, 20.0]);
    cube(&mut s, "sc:floor_semi", [-2.0, -0.4, -10.0], [2.0, 0.0, 20.0]);
    cube(&mut s, "sc:floor_rough", [2.0, -0.4, -10.0], [9.0, 0.0, 20.0]);
    // Pillars with bright emissive bands
    for i in 0..5 {
        let z = i as f32 * 4.5 - 2.0;
        let col = if i % 2 == 0 { "sc:red_wall" } else { "sc:blue_wall" };
        cube(&mut s, col, [-5.6, 0.0, z], [-4.6, 5.2, z + 1.0]);
        cube(&mut s, col, [4.6, 0.0, z], [5.6, 5.2, z + 1.0]);
        cube(&mut s, "sc:em_warm", [-4.58, 1.8, z + 0.2], [-4.50, 3.4, z + 0.8]);
        cube(&mut s, "sc:em_cyan", [4.50, 1.8, z + 0.2], [4.58, 3.4, z + 0.8]);
    }
    // Sunlit concrete corner box on floor to expose SSAO darkening direct sunlight
    cube(&mut s, "sc:white", [-2.2, 0.0, 8.0], [2.2, 3.2, 9.0]);
    cube(&mut s, "sc:white", [-2.2, 0.0, 6.2], [-1.5, 3.2, 8.0]);
    place(&mut s, "builtin:Sphere", "sc:plastic", Vec3::new(0.4, 0.85, 5.2), Vec3::new(1.7, 1.7, 1.7));
    add_dir_light(&mut s, 32.0, -28.0, Color::rgba(1.0, 0.94, 0.82, 1.0), 2.2);
    let post = PostSettings {
        enabled: true,
        tonemap: 1,
        exposure: 1.0,
        bloom: true,
        bloom_intensity: 0.25,
        ssao: true,
        ssao_radius: 1.2,
        ssao_intensity: 1.5,
        ssr: true,
        ssr_intensity: 1.0,
        ssr_max_distance: 35.0,
        ssr_thickness: 0.6,
        ssr_half: true,
        ..Default::default()
    };
    (s, Vec3::new(0.0, 2.0, -9.2), Vec3::new(0.0, 1.0, 7.0), post, true)
}

/// Scene 3b: Out-of-the-box unconfigured 3D camera (`resolve_camera_post`).
fn scene_03b_out_of_the_box() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    cube(&mut s, "sc:ground", [-80.0, -1.0, -80.0], [80.0, 0.0, 80.0]);
    for i in 0..7 {
        let z = i as f32 * 4.0 - 8.0;
        cube(&mut s, "sc:white", [-6.0, 0.0, z], [-5.2, 5.0, z + 0.8]);
        cube(&mut s, "sc:white", [5.2, 0.0, z], [6.0, 5.0, z + 0.8]);
    }
    cube(&mut s, "sc:white", [-7.5, 5.0, -8.0], [-5.2, 5.6, 17.0]);
    cube(&mut s, "sc:white", [5.2, 5.0, -8.0], [7.5, 5.6, 17.0]);
    cube(&mut s, "sc:red_wall", [-7.5, 0.0, -8.0], [-7.0, 5.0, 17.0]);
    cube(&mut s, "sc:blue_wall", [7.0, 0.0, -8.0], [7.5, 5.0, 17.0]);
    place(&mut s, "builtin:Sphere", "sc:gold_25", Vec3::new(-2.0, 0.8, 3.5), Vec3::new(1.6, 1.6, 1.6));
    place(&mut s, "builtin:Sphere", "sc:gold_70", Vec3::new(0.0, 0.8, 3.5), Vec3::new(1.6, 1.6, 1.6));
    place(&mut s, "builtin:Sphere", "sc:plastic", Vec3::new(2.0, 0.8, 3.5), Vec3::new(1.6, 1.6, 1.6));
    cube(&mut s, "sc:green_wall", [-1.2, 0.0, 7.5], [1.2, 2.2, 9.5]);
    add_dir_light(&mut s, 38.0, 35.0, Color::rgba(1.0, 0.96, 0.90, 1.0), 1.4);
    let eye = Vec3::new(0.0, 1.85, -8.5);
    let post = resolve_camera_post(&s, None, eye, true);
    (s, eye, Vec3::new(0.0, 1.4, 5.0), post, true)
}

/// Scene 4: Mirrored UV seam with brick normal map (tangents vs ddx/ddy) + small legs/spheres (contact shadows).
fn scene_04_tangents_contact() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    cube(&mut s, "sc:concrete", [-12.0, -0.4, -12.0], [12.0, 0.0, 12.0]);
    // Custom mirrored-UV brick wall facing the camera
    place(&mut s, "sc:mirrored_wall", "sc:brick", Vec3::new(0.0, 0.25, 1.6), Vec3::new(1.0, 1.0, 1.0));
    // Brick cylinder & box beside it
    place(&mut s, "builtin:Cylinder", "sc:brick", Vec3::new(-3.2, 1.2, 1.5), Vec3::new(1.1, 2.4, 1.1));
    place(&mut s, "builtin:Cube", "sc:brick", Vec3::new(3.2, 1.1, 1.5), Vec3::new(1.5, 2.2, 1.5));
    // Small legs & pebbles resting on concrete floor under grazing sunlight to expose missing contact shadows
    for i in 0..6 {
        let x = (i as f32 - 2.5) * 0.85;
        cube(&mut s, "sc:mid_grey", [x - 0.06, 0.0, -1.1], [x + 0.06, 0.72, -0.98]);
        place(&mut s, "builtin:Sphere", "sc:white", Vec3::new(x + 0.28, 0.14, -1.35), Vec3::new(0.28, 0.28, 0.28));
    }
    cube(&mut s, "sc:white", [-2.4, 0.72, -1.25], [2.4, 0.84, -0.82]); // bench top resting on the 6 legs
    add_dir_light(&mut s, 22.0, -52.0, Color::rgba(1.0, 0.92, 0.78, 1.0), 2.0);
    let post = PostSettings {
        enabled: true,
        tonemap: 1,
        exposure: 1.0,
        bloom: false,
        ssao: false,
        contact_shadows: true,
        contact_shadow_length: 0.55,
        contact_shadow_strength: 0.9,
        ..Default::default()
    };
    (s, Vec3::new(-0.6, 1.45, -4.4), Vec3::new(0.0, 1.05, 1.2), post, true)
}

/// Scene 5: 0.1..1000 m open vista with nearly coplanar plates (z-fighting) & mountains/towers in fog.
fn scene_05_reversed_z_fog() -> (Scene, Vec3, Vec3, PostSettings, bool) {
    let mut s = Scene::new();
    s.settings.fog_mode = 3; // Height fog + aerial perspective
    s.settings.fog_density = 0.0032;
    s.settings.fog_height_falloff = 0.032;
    s.settings.fog_base_height = 0.0;
    s.settings.fog_scatter_intensity = 1.4;
    s.settings.fog_scatter_exponent = 6.0;
    s.settings.fog_color = Color::rgba(0.62, 0.70, 0.82, 1.0);
    cube(&mut s, "sc:ground", [-900.0, -2.0, -50.0], [900.0, 0.0, 1000.0]);
    // Coplanar-ish plates separated by tiny gaps at far distances (z-fighting stress test for Depth24)
    for (dist, gap, x, scale) in [(180.0f32, 0.05f32, -26.0, 38.0), (360.0, 0.10, 0.0, 62.0), (580.0, 0.18, 36.0, 90.0)]
    {
        cube(
            &mut s,
            "sc:white_plate",
            [x - scale * 0.5, 0.0, dist - scale * 0.5],
            [x + scale * 0.5, 2.0, dist + scale * 0.5],
        );
        cube(
            &mut s,
            "sc:orange_plate",
            [x - scale * 0.45, 2.0 + gap, dist - scale * 0.45],
            [x + scale * 0.45, 2.2 + gap, dist + scale * 0.45],
        );
    }
    // Tall towers & ridges across depth layers (kept clear of the central sightline) to showcase height fog + aerial perspective
    for i in 0..16 {
        let z = 90.0 + i as f32 * 48.0;
        let side = if i % 2 == 0 { -1.0 } else { 1.0 };
        let x = side * (68.0 + ((i * 3) % 5) as f32 * 28.0);
        let h = 28.0 + ((i * 7) % 5) as f32 * 18.0;
        let w = 14.0 + ((i * 3) % 4) as f32 * 6.0;
        cube(&mut s, "sc:mid_grey", [x - w, 0.0, z - w], [x + w, h, z + w]);
    }
    // Distant mountain ridge blocks
    for i in 0..9 {
        let x = (i as f32 - 4.0) * 140.0;
        let h = 90.0 + ((i * 5) % 4) as f32 * 45.0;
        cube(&mut s, "sc:dark", [x - 85.0, 0.0, 740.0], [x + 85.0, h, 860.0]);
    }
    add_dir_light(&mut s, 10.0, 12.0, Color::rgba(1.0, 0.78, 0.48, 1.0), 2.4);
    let post = PostSettings {
        enabled: true,
        tonemap: 1,
        exposure: 1.0,
        bloom: true,
        bloom_intensity: 0.25,
        ..Default::default()
    };
    (s, Vec3::new(0.0, 42.0, -35.0), Vec3::new(0.0, 12.0, 420.0), post, true)
}

fn render_shot(
    r: &mut Renderer,
    db: &mut AssetDatabase,
    out: &str,
    name: &str,
    (mut scene, eye, target, post, auto_lighting): (Scene, Vec3, Vec3, PostSettings, bool),
    (width, height): (u32, u32),
    far: f32,
) {
    let mut rt = r.create_render_target(width, height);
    let vp = ViewParams {
        camera_pos: eye,
        view: Mat4::look_at_lh(eye, target, Vec3::UP),
        proj: Mat4::perspective_fov_lh(55.0 * DEG2RAD, width as f32 / height as f32, 0.1, far),
        draw_debug_lines: false,
        history: 1,
        auto_lighting,
        gi_view: 1,
        post,
        antialiasing: Antialiasing::Smaa,
        shadow_cascades: 4,
        shadow_distance: if far > 500.0 { 400.0 } else { 80.0 },
        ..Default::default()
    };
    // Warm up probes, auto exposure & temporal history
    let warmup = if name == "03b_out_of_the_box" { 180 } else { 40 };
    for _ in 0..warmup {
        r.render_scene(db, &mut scene, &vp, &mut rt);
        let _ = r.collect_gpu_timings(true);
    }
    let px = r.readback_rgba(&rt).expect("readback");
    let path = format!("{out}/{name}.png");
    image::save_buffer(&path, &px, width, height, image::ColorType::Rgba8).expect("save png");
    println!("saved {path} ({}x{})", width, height);
    std::thread::sleep(Duration::from_millis(10));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).map(String::as_str).expect("usage: render_showcase <out_dir> [w h]");
    let width = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(WIDTH);
    let height = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(HEIGHT);
    std::fs::create_dir_all(out).expect("create out dir");

    let mut db = database();
    let mut r = Renderer::headless().expect("headless renderer");
    println!("renderer: {}", r.description());

    render_shot(&mut r, &mut db, out, "01_reflection_probe", scene_01_probe(), (width, height), 200.0);
    render_shot(&mut r, &mut db, out, "02_tonemap_bloom_exposure", scene_02_tonemap_bloom(), (width, height), 200.0);
    let mut agx_shot = scene_02_tonemap_bloom();
    agx_shot.3.tonemap = 3; // AgX
    render_shot(&mut r, &mut db, out, "02b_tonemap_agx", agx_shot, (width, height), 200.0);
    render_shot(&mut r, &mut db, out, "03_ssr_ssao", scene_03_ssr_ssao(), (width, height), 200.0);
    render_shot(&mut r, &mut db, out, "03b_out_of_the_box", scene_03b_out_of_the_box(), (width, height), 200.0);
    render_shot(&mut r, &mut db, out, "04_tangents_contact", scene_04_tangents_contact(), (width, height), 200.0);
    render_shot(&mut r, &mut db, out, "05_reversed_z_fog", scene_05_reversed_z_fog(), (width, height), 1000.0);
}
