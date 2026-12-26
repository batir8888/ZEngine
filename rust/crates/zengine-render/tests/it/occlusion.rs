//! Occlusion culling on the GPU: hidden objects are not drawn, of every kind of draw, and the picture is that of a view
//! without culling in every frame, the frame when something comes into sight included.

use std::path::Path;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};
use zengine_render::{OcclusionCounts, RenderTarget, Renderer, ViewParams};
use zengine_scene::components::{MeshRenderer, register_builtin_components};
use zengine_scene::{InstanceBatch, ObjectId, Scene};

// Not powers of two: the depth pyramid's levels do not line up with the pixels.
const W: u32 = 333;
const H: u32 = 187;

fn renderer() -> Option<Renderer> {
    register_builtin_components();
    match Renderer::headless() {
        Ok(mut r) => {
            r.set_occlusion_min_triangles(0);
            Some(r)
        }
        Err(e) if std::env::var_os("CI").is_some() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

#[derive(Clone, Copy)]
struct Camera {
    eye: Vec3,
    target: Vec3,
    id: u64,
}

impl Camera {
    fn view(&self, culling: bool) -> ViewParams<'static> {
        ViewParams {
            camera_pos: self.eye,
            view: Mat4::look_at_lh(self.eye, self.target, Vec3::UP),
            proj: Mat4::perspective_fov_lh(60.0 * DEG2RAD, W as f32 / H as f32, 0.1, 100.0),
            draw_debug_lines: false,
            shadows: false,
            history: self.id,
            occlusion_culling: culling,
            ..Default::default()
        }
    }
}

const FRONT: Camera = Camera { eye: Vec3::new(-8.0, 2.0, 0.0), target: Vec3::new(8.0, 2.0, 0.0), id: 1 };
const BEHIND: Camera = Camera { eye: Vec3::new(16.0, 2.0, 0.0), target: Vec3::new(0.0, 2.0, 0.0), id: 1 };

fn object(scene: &mut Scene, material: &str, pos: Vec3, scale: Vec3) -> ObjectId {
    let go = scene.create("Object", None);
    let mut t = scene.transform_mut(go);
    t.local_position = pos;
    t.local_scale = scale;
    drop(t);
    let id = scene.add_component(go, "MeshRenderer").unwrap();
    let m = scene.get_as_mut::<MeshRenderer>(id).unwrap();
    m.mesh = "builtin:Cube".into();
    m.material = material.into();
    go
}

struct Lab {
    r: Renderer,
    db: AssetDatabase,
    scene: Scene,
    culled: RenderTarget,
    all: RenderTarget,
    sun: ObjectId,
    shadows: bool,
}

impl Lab {
    fn new() -> Option<Lab> {
        let r = renderer()?;
        let (culled, all) = (r.create_render_target(W, H), r.create_render_target(W, H));
        let mut scene = Scene::new();
        let sun = scene.create("Sun", None);
        scene.add_component(sun, "Light").unwrap();
        Some(Lab { r, db: AssetDatabase::new(), scene, culled, all, sun, shadows: false })
    }

    /// A frame, and how it differs from a frame without culling, with the channels of what it shows that are not the
    /// clear colour's.
    fn frame(&mut self, camera: Camera) -> (OcclusionCounts, Vec<u8>) {
        let shadows = self.shadows;
        let on = ViewParams { shadows, ..camera.view(true) };
        self.r.render_scene(&mut self.db, &mut self.scene, &on, &mut self.culled);
        let culled = self.r.readback_rgba(&self.culled).unwrap();
        let counts = self.r.occlusion_counts(&self.culled, camera.id).expect("culled");
        let off = ViewParams { shadows, ..camera.view(false) };
        self.r.render_scene(&mut self.db, &mut self.scene, &off, &mut self.all);
        let all = self.r.readback_rgba(&self.all).unwrap();
        let off = culled.iter().zip(&all).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{off} channels differ from the picture without culling ({counts:?})");
        (counts, culled)
    }

    /// Frames until culling has found what is hidden; the counts of the last.
    fn settle(&mut self, camera: Camera) -> OcclusionCounts {
        (0..4).map(|_| self.frame(camera).0).last().unwrap()
    }
}

/// Pixels with far more red than green and blue (of builtin:Red).
fn red(px: &[u8]) -> usize {
    px.as_chunks::<4>().0.iter().filter(|p| p[0] as i32 > p[1] as i32 + 20 && p[0] as i32 > p[2] as i32 + 20).count()
}

/// Pixels with far more green than red and blue (of builtin:Green).
fn green(px: &[u8]) -> usize {
    px.as_chunks::<4>().0.iter().filter(|p| p[1] as i32 > p[0] as i32 + 20 && p[1] as i32 > p[2] as i32 + 20).count()
}

/// Fills all that FRONT sees.
fn big_wall(scene: &mut Scene) -> ObjectId {
    object(scene, "builtin:Green", Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.5, 100.0, 100.0))
}

#[test]
fn an_object_behind_a_wall_is_not_drawn_and_comes_back_at_once() {
    let Some(mut lab) = Lab::new() else { return };
    let wall = big_wall(&mut lab.scene);
    object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));

    let first = lab.frame(FRONT).0;
    assert_eq!(first, OcclusionCounts { early: 0, late: 2 }, "a new view knows nothing yet: all in step 2");
    assert_eq!(lab.settle(FRONT), OcclusionCounts { early: 1, late: 0 }, "the wall alone");

    // The camera jumps past the wall: in sight in this very frame, without any history.
    let (counts, px) = lab.frame(BEHIND);
    assert!(red(&px) > 100, "the box is seen: {counts:?}");
    assert_eq!(counts.late, 1, "{counts:?}");

    // And the wall goes away.
    assert_eq!(lab.settle(FRONT), OcclusionCounts { early: 1, late: 0 });
    lab.scene.transform_mut(wall).local_position = Vec3::new(-50.0, 0.0, 0.0);
    let (counts, px) = lab.frame(FRONT);
    assert!(red(&px) > 100, "the box is seen: {counts:?}");
    assert_eq!(counts.late, 1, "{counts:?}");
}

#[test]
fn an_object_seen_through_a_slit_stays() {
    let Some(mut lab) = Lab::new() else { return };
    // A gap of a few pixels in the wall.
    let side = |z: f32| Vec3::new(0.0, 2.0, z * (50.0 + 0.03));
    object(&mut lab.scene, "builtin:Green", side(1.0), Vec3::new(0.5, 100.0, 100.0));
    object(&mut lab.scene, "builtin:Green", side(-1.0), Vec3::new(0.5, 100.0, 100.0));
    object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    let counts = lab.settle(FRONT);
    assert_eq!(counts, OcclusionCounts { early: 3, late: 0 }, "the box is still drawn");
    assert!(red(&lab.frame(FRONT).1) > 0, "and seen");
}

/// Half of what `kinds` draws in a plane behind the wall: covered up to z = 0, on the near side of the instances.
fn half_wall(scene: &mut Scene) -> ObjectId {
    object(scene, "builtin:Green", Vec3::new(0.0, 2.0, -50.0), Vec3::new(0.5, 100.0, 100.0))
}

/// Instances of `count` in columns of a grid behind FRONT's half wall.
fn grid(count: usize) -> Vec<Mat4> {
    let columns = (count as f32).sqrt().ceil() as usize;
    (0..count)
        .map(|i| {
            let (u, v) = ((i / columns) as f32 / columns as f32, (i % columns) as f32 / columns as f32);
            let size = 20.0 / columns as f32;
            Mat4::trs(
                Vec3::new(8.0, v * 12.0 - 4.0, u * 28.0 - 14.0),
                Quat::IDENTITY,
                Vec3::new(size, size * 0.5, size * 0.5),
            )
        })
        .collect()
}

/// Half the instances out of sight, the other half in it, then all of them when the wall goes: the second step's instances
/// follow those of the first, in one draw.
fn half_hidden(lab: &mut Lab, total: u32) {
    let wall = half_wall(&mut lab.scene);
    let settled = lab.settle(FRONT);
    assert_eq!(settled.late, 0, "{settled:?}");
    assert!(settled.early > 1 + total / 4 && settled.early < 1 + total * 3 / 4, "half of {total}: {settled:?}");
    let shown = red(&lab.frame(FRONT).1);
    assert!(shown > 50, "{shown} pixels");
    lab.scene.transform_mut(wall).local_position = Vec3::new(-50.0, 0.0, 0.0);
    let (counts, px) = lab.frame(FRONT);
    assert_eq!(counts.early, settled.early - 1, "all but the wall, gone: {counts:?}");
    assert!(counts.late > total / 4, "those behind the wall join in: {counts:?}");
    assert!(red(&px) > shown * 3 / 2, "{} pixels, {shown} before", red(&px));
    // And they go back behind it.
    lab.scene.transform_mut(wall).local_position = Vec3::new(0.0, 2.0, -50.0);
    assert_eq!(lab.settle(FRONT).late, 0);
}

fn instance_batch(count: usize) -> InstanceBatch {
    InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Red".into(),
        matrices: grid(count),
        cast_shadows: false,
        receive_shadows: true,
        ..Default::default()
    }
}

#[test]
fn instances_of_a_big_batch_are_culled_one_by_one() {
    let Some(mut lab) = Lab::new() else { return };
    lab.scene.set_instances(vec![instance_batch(6000)]);
    half_hidden(&mut lab, 6000);
}

#[test]
fn chunks_of_a_small_batch_are_culled() {
    let Some(mut lab) = Lab::new() else { return };
    lab.scene.set_instances(vec![instance_batch(2000)]);
    half_hidden(&mut lab, 2000);
}

#[test]
fn an_instanced_run_of_objects_is_culled_one_by_one() {
    let Some(mut lab) = Lab::new() else { return };
    for m in grid(16) {
        let (pos, _, scale) = m.decompose();
        object(&mut lab.scene, "builtin:Red", pos, scale);
    }
    half_hidden(&mut lab, 16);
}

#[test]
fn instanced_runs_of_several_meshes_are_culled_one_by_one() {
    // Runs of three meshes of the pool in one material: one multi-draw from the culling's records (backlog G-3).
    let Some(mut lab) = Lab::new() else { return };
    for (i, m) in grid(48).into_iter().enumerate() {
        let (pos, _, scale) = m.decompose();
        let go = object(&mut lab.scene, "builtin:Red", pos, scale);
        lab.scene.get_component_mut::<MeshRenderer>(go).unwrap().mesh =
            ["builtin:Cube", "builtin:Sphere", "builtin:Capsule"][i % 3].into();
    }
    half_hidden(&mut lab, 48);
}

#[test]
fn transparent_objects_are_culled_behind_a_wall_and_drawn_before_it() {
    let Some(mut lab) = Lab::new() else { return };
    let glass = Material { color: Color::rgba(1.0, 0.0, 0.0, 0.9), blend_mode: 2, ..Default::default() };
    lab.db.register_transient_material("test:glass", Some(Arc::new(glass)));
    big_wall(&mut lab.scene);
    let hidden = object(&mut lab.scene, "test:glass", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    assert_eq!(lab.settle(FRONT), OcclusionCounts { early: 1, late: 0 }, "the wall alone");
    lab.scene.transform_mut(hidden).local_position = Vec3::new(-2.0, 2.0, 0.0);
    let (counts, px) = lab.frame(FRONT);
    assert_eq!(counts, OcclusionCounts { early: 1, late: 1 });
    assert!(red(&px) > 100, "the glass is over the wall");
}

/// Each camera has its own history: what one sees does not hide it from another, in a target they share.
#[test]
fn cameras_of_a_target_do_not_share_their_history() {
    let Some(mut lab) = Lab::new() else { return };
    big_wall(&mut lab.scene);
    object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    let (a, b) = (FRONT, Camera { id: 2, ..BEHIND });
    for _ in 0..4 {
        lab.frame(a);
        lab.frame(b);
    }
    assert_eq!(lab.frame(a).0, OcclusionCounts { early: 1, late: 0 });
    let (counts, px) = lab.frame(b);
    assert_eq!(counts.late, 0, "the box was seen last frame: {counts:?}");
    assert!(counts.early >= 1, "{counts:?}");
    assert!(red(&px) > 100);
}

/// A lit floor, the half wall, and the sun shining along +z and down: what stands behind the wall, hidden from FRONT, has
/// its shadow on the floor FRONT sees past the wall's edge.
fn shadow_lab() -> Option<Lab> {
    let mut lab = Lab::new()?;
    lab.shadows = true;
    lab.scene.transform_mut(lab.sun).local_rotation = Quat::euler(Vec3::new(45.0, 0.0, 0.0));
    let white = Material { color: Color::WHITE, ..Default::default() };
    lab.db.register_transient_material("test:white", Some(Arc::new(white)));
    object(&mut lab.scene, "test:white", Vec3::new(8.0, -0.1, 0.0), Vec3::new(40.0, 0.2, 40.0));
    half_wall(&mut lab.scene);
    Some(lab)
}

/// Hidden cubes in a box at (8, 5, -3), whose shadows fall on the floor in sight.
fn shadow_casters(count: usize) -> Vec<Mat4> {
    let side = (count as f32).cbrt().ceil() as usize;
    let size = 2.0 / side as f32;
    (0..count)
        .map(|i| {
            let (x, y, z) = (i % side, i / side % side, i / side / side);
            let at = |n: usize| (n as f32 + 0.5) * size - 1.0;
            let pos = Vec3::new(8.0 + at(x), 5.0 + at(y), -3.0 + at(z));
            Mat4::trs(pos, Quat::IDENTITY, Vec3::new(size, size, size))
        })
        .collect()
}

/// The shadows of what `show` puts behind the wall, with culling, are those of a frame without it; `hide` takes it away and
/// the picture has to change, or nothing here looked at a shadow. The casters are not drawn, in the main pass.
fn shadows_of_hidden_casters_stay(lab: &mut Lab, hide: impl FnOnce(&mut Lab)) {
    let settled = lab.settle(FRONT);
    assert_eq!(settled.late, 0, "{settled:?}");
    assert_eq!(settled.early, 2, "the floor and the wall alone: {settled:?}");
    let with = lab.frame(FRONT).1;
    hide(lab);
    lab.settle(FRONT);
    let without = lab.frame(FRONT).1;
    let changed = with.chunks(4).zip(without.chunks(4)).filter(|(a, b)| a[0].abs_diff(b[0]) > 10).count();
    assert!(changed > 50, "only {changed} pixels are in the casters' shadow");
}

#[test]
fn the_shadow_of_a_hidden_object_stays() {
    let Some(mut lab) = shadow_lab() else { return };
    let caster = object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 5.0, -3.0), Vec3::new(2.0, 2.0, 2.0));
    shadows_of_hidden_casters_stay(&mut lab, |lab| {
        lab.scene.transform_mut(caster).local_position = Vec3::new(8.0, -50.0, 0.0)
    });
}

#[test]
fn the_shadows_of_a_hidden_instanced_run_stay() {
    let Some(mut lab) = shadow_lab() else { return };
    let casters: Vec<_> = shadow_casters(27)
        .iter()
        .map(|m| {
            let (pos, _, scale) = m.decompose();
            object(&mut lab.scene, "builtin:Red", pos, scale)
        })
        .collect();
    shadows_of_hidden_casters_stay(&mut lab, |lab| {
        for c in casters {
            lab.scene.transform_mut(c).local_position = Vec3::new(8.0, -50.0, 0.0);
        }
    });
}

#[test]
fn the_shadows_of_hidden_instances_of_a_batch_stay() {
    for count in [2000, 6000] {
        let Some(mut lab) = shadow_lab() else { return };
        let batch = InstanceBatch {
            mesh: "builtin:Cube".into(),
            material: "builtin:Red".into(),
            matrices: shadow_casters(count),
            cast_shadows: true,
            receive_shadows: true,
            ..Default::default()
        };
        lab.scene.set_instances(vec![batch]);
        shadows_of_hidden_casters_stay(&mut lab, |lab| {
            lab.scene.set_instances(Vec::new());
        });
    }
}

/// Culling costs more than a light frame could save: it starts from a number of triangles in sight.
#[test]
fn a_light_frame_is_not_culled() {
    let Some(mut lab) = Lab::new() else { return };
    big_wall(&mut lab.scene);
    let cube = 12;
    lab.r.set_occlusion_min_triangles(cube * 2 + 1);
    let view = FRONT.view(true);
    lab.r.render_scene(&mut lab.db, &mut lab.scene, &view, &mut lab.culled);
    assert_eq!(lab.r.occlusion_counts(&lab.culled, FRONT.id), None, "one cube");
    object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    object(&mut lab.scene, "builtin:Red", Vec3::new(8.0, 5.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    assert_eq!(lab.settle(FRONT), OcclusionCounts { early: 1, late: 0 }, "three cubes");
}

#[test]
fn a_target_of_any_size_works() {
    let Some(mut r) = renderer() else { return };
    let mut db = AssetDatabase::new();
    let mut scene = Scene::new();
    big_wall(&mut scene);
    object(&mut scene, "builtin:Red", Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    for (w, h) in [(1, 1), (1, 9), (9, 1), (64, 64), (65, 63)] {
        let mut rt = r.create_render_target(w, h);
        for _ in 0..4 {
            r.render_scene(&mut db, &mut scene, &FRONT.view(true), &mut rt);
            // Plain draws follow what the CPU has read back, and that takes the GPU's time.
            r.readback_rgba(&rt).unwrap();
        }
        let counts = r.occlusion_counts(&rt, FRONT.id).expect("culled");
        assert_eq!(counts, OcclusionCounts { early: 1, late: 0 }, "{w} x {h}");
    }
}

/// `state` in the pass of a shader of one colour, in the queue `queue`.
fn solid_shader(rgb: &str, state: &str, queue: &str) -> String {
    format!(
        r#"Shader "Test/Solid"
SubShader {{
Tags {{ "Queue" = "{queue}" }}
Pass {{
{state}
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile_instancing
#include "ZEngine.hlsl"
float4 vert(ZEngineAttributes v) : SV_POSITION {{
    ZENGINE_SETUP_INSTANCE(v);
    return ZEngineObjectToClip(v.positionOS);
}}
float4 frag() : SV_Target {{ return float4({rgb}, 1); }}
ENDHLSL
}}
}}
"#
    )
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// Registers a material of `shader`; its path.
fn custom_material(lab: &mut Lab, root: &Path, name: &str, shader: &str) -> String {
    write(root, &format!("Assets/{name}.shader"), shader);
    lab.db.set_project_root(root);
    lab.db.refresh();
    let material = Material { shader: lab.db.ref_from_path(&format!("Assets/{name}.shader")), ..Default::default() };
    write(root, &format!("Assets/{name}.mat"), &serde_json::to_string_pretty(&material.to_json()).unwrap());
    lab.db.refresh();
    lab.db.ref_from_path(&format!("Assets/{name}.mat"))
}

#[test]
fn custom_shaders_are_culled_as_instanced_runs_too() {
    let Some(mut lab) = Lab::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mat = custom_material(&mut lab, dir.path(), "S", &solid_shader("1, 0, 0", "", "Geometry"));
    for m in grid(16) {
        let (pos, _, scale) = m.decompose();
        object(&mut lab.scene, &mat, pos, scale);
    }
    half_hidden(&mut lab, 16);
    assert!(lab.r.shader_error("Assets/S.shader").is_empty(), "{}", lab.r.shader_error("Assets/S.shader"));
}

/// What a shader's state makes depend on the order of the draws is drawn in that order, seen in every frame.
#[test]
fn shaders_that_depend_on_the_order_of_the_draws_are_not_culled() {
    for (state, queue) in [
        // After the wall in its queue, over it.
        ("ZTest Always", "Geometry+10"),
        // Under what follows, wherever it is hidden.
        ("ZTest Always\nZWrite Off", "Geometry-10"),
        ("ZWrite Off", "Geometry+10"),
        ("Stencil { Ref 1 Comp Always Pass Replace }", "Geometry+10"),
        ("Offset -1, -1", "Geometry+10"),
    ] {
        let Some(mut lab) = Lab::new() else { return };
        let dir = tempfile::tempdir().unwrap();
        let mat = custom_material(&mut lab, dir.path(), "S", &solid_shader("1, 0, 0", state, queue));
        // The picture's check in `frame` does the work, in the first frames above all.
        big_wall(&mut lab.scene);
        object(&mut lab.scene, &mat, Vec3::new(8.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
        let counts = lab.settle(FRONT);
        assert_eq!(counts, OcclusionCounts { early: 1, late: 0 }, "only the wall is culled ({state})");
        let seen = red(&lab.frame(FRONT).1);
        assert_eq!(seen > 0, state.starts_with("ZTest Always") && queue == "Geometry+10", "{state}: {seen} pixels");
        assert!(lab.r.shader_error("Assets/S.shader").is_empty(), "{}", lab.r.shader_error("Assets/S.shader"));
    }
}

/// A GrabPass copies what was drawn before it: the opaque objects it comes after are all there.
#[test]
fn a_grab_pass_among_the_opaque_objects_copies_them_all() {
    let Some(mut lab) = Lab::new() else { return };
    let dir = tempfile::tempdir().unwrap();
    let grab = r#"Shader "Test/Grab"
SubShader {
Tags { "Queue" = "Geometry+10" }
GrabPass { "_Seen" }
Pass {
HLSLPROGRAM
#pragma vertex vert
#pragma fragment frag
#include "ZEngine.hlsl"
struct V2F { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
V2F vert(ZEngineAttributes v) {
    V2F o;
    o.pos = ZEngineObjectToClip(v.positionOS);
    o.uv = o.pos.xy / o.pos.w * float2(0.5, -0.5) + 0.5;
    return o;
}
float4 frag(V2F i) : SV_Target { return float4(_Seen.Sample(sampler_Seen, i.uv).rgb, 1); }
ENDHLSL
}
}
"#;
    let mat = custom_material(&mut lab, dir.path(), "G", grab);
    // In front of the wall, so it shows the wall it copied; and the wall appears in step 2 of the first frame.
    big_wall(&mut lab.scene);
    object(&mut lab.scene, &mat, Vec3::new(-2.0, 2.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    let first = lab.frame(FRONT);
    assert_eq!(first.0.late, 1, "the wall: {:?}", first.0);
    let seen = green(&first.1);
    lab.settle(FRONT);
    assert!(seen > 1000, "{seen} pixels show the wall");
    assert!(lab.r.shader_error("Assets/G.shader").is_empty(), "{}", lab.r.shader_error("Assets/G.shader"));
}

#[test]
fn multi_lod_hiz_packs_early_and_late_instances_in_each_bucket() {
    use zengine_scene::InstanceLod;

    let Some(mut lab) = Lab::new() else { return };
    let wall = big_wall(&mut lab.scene);
    // Two instances in front of the wall, two behind it and one beyond the last LOD.
    let mut matrices = vec![
        Mat4::from_translation(Vec3::new(-4.0, 2.0, -2.0)),
        Mat4::from_translation(Vec3::new(-2.0, 2.0, 2.0)),
        Mat4::from_translation(Vec3::new(4.0, 2.0, -1.0)),
        Mat4::from_translation(Vec3::new(8.0, 2.0, 1.0)),
        Mat4::from_translation(Vec3::new(24.0, 2.0, 0.0)),
    ];
    matrices.resize(2048, Mat4::from_translation(Vec3::new(-20.0, 0.0, 0.0)));
    let lods = [("Red", 5.0), ("Blue", 8.0), ("Green", 14.0), ("Red", 20.0)]
        .into_iter()
        .map(|(color, max_distance)| InstanceLod {
            material: format!("builtin:{color}"),
            max_distance,
            ..Default::default()
        })
        .collect();
    lab.scene.set_instances(vec![InstanceBatch {
        mesh: "builtin:Cube".into(),
        material: "builtin:Default".into(),
        lods,
        matrices,
        ..Default::default()
    }]);
    assert_eq!(lab.frame(FRONT).0, OcclusionCounts { early: 0, late: 5 });
    assert_eq!(lab.settle(FRONT), OcclusionCounts { early: 3, late: 0 });
    lab.scene.transform_mut(wall).local_position.y = -200.0;
    assert_eq!(lab.frame(FRONT).0, OcclusionCounts { early: 2, late: 2 });
    assert_eq!(lab.frame(FRONT).0, OcclusionCounts { early: 4, late: 0 });
}
