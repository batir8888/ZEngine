//! Depth curves, scene serialization round-trip, and an articulated animated character wearing Bone Cloth,
//! Skinned Mesh Cloth, and static MeshRenderer Cloth simultaneously.

use std::sync::Arc;

use serde_json::json;
use zengine_assets::{AssetDatabase, Material, Mesh, SkinWeight, SubAssetProvider, Texture, Vertex};
use zengine_cloth::{ClothSystem, Environment};
use zengine_math::{Mat4, Quat, Vec2, Vec3};
use zengine_scene::components::{
    CLOTH_COLLIDE_EDGE, CLOTH_MESH, CLOTH_SEQUENCE, Cloth, ClothCapsuleCollider, DepthCurve, MeshRenderer,
    SkinnedMeshRenderer, register_builtin_components,
};
use zengine_scene::{Scene, SceneSerializer};

use crate::{GRAVITY, v};

const CHAR_MODEL: &str = "fedcba9876543210fedcba9876543210";

fn cape_grid(cols: usize, rows: usize, width: f32, height: f32) -> Mesh {
    let mut m = Mesh { name: "cape".into(), ..Mesh::default() };
    for r in 0..=rows {
        let y = -(r as f32 / rows as f32) * height;
        for c in 0..=cols {
            let x = (c as f32 / cols as f32 - 0.5) * width;
            m.vertices.push(Vertex {
                position: v(x, y, 0.0),
                normal: Vec3::FORWARD,
                uv: Vec2::new(c as f32 / cols as f32, r as f32 / rows as f32),
            });
        }
    }
    for r in 0..rows {
        for c in 0..cols {
            let a = (r * (cols + 1) + c) as u32;
            let (b, c0, d) = (a + 1, a + cols as u32 + 1, a + cols as u32 + 2);
            m.indices.extend([a, c0, b, b, c0, d]);
        }
    }
    m.recalculate_bounds();
    m
}

fn skinned_skirt(ring: usize, rows: usize, radius_top: f32, radius_bottom: f32, height: f32) -> Mesh {
    let mut m = Mesh { name: "skirt".into(), bind_poses: vec![Mat4::IDENTITY], ..Mesh::default() };
    for r in 0..=rows {
        let t = r as f32 / rows as f32;
        let rad = radius_top + (radius_bottom - radius_top) * t;
        let y = -t * height;
        for c in 0..ring {
            let ang = c as f32 / ring as f32 * std::f32::consts::TAU;
            let pos = v(ang.cos() * rad, y, ang.sin() * rad);
            let nrm = v(ang.cos(), 0.2, ang.sin()).normalize();
            m.vertices.push(Vertex { position: pos, normal: nrm, uv: Vec2::new(c as f32 / ring as f32, t) });
            m.skin.push(SkinWeight { joints: [0, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] });
        }
    }
    for r in 0..rows {
        for c in 0..ring {
            let n = (c + 1) % ring;
            let a = (r * ring + c) as u32;
            let b = (r * ring + n) as u32;
            let c0 = ((r + 1) * ring + c) as u32;
            let d = ((r + 1) * ring + n) as u32;
            m.indices.extend([a, c0, b, b, c0, d]);
        }
    }
    m.recalculate_bounds();
    m
}

struct CharStub;
impl SubAssetProvider for CharStub {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == CHAR_MODEL
    }
    fn mesh(&mut self, _: &mut AssetDatabase, _: &str, sub: &str) -> Option<Arc<Mesh>> {
        Some(Arc::new(match sub {
            "skirt" => skinned_skirt(10, 4, 0.22, 0.34, 0.55),
            _ => cape_grid(4, 5, 0.5, 0.8),
        }))
    }
    fn texture(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Texture>> {
        None
    }
    fn material(&mut self, _: &mut AssetDatabase, _: &str, _: &str) -> Option<Arc<Material>> {
        None
    }
    fn invalidate(&mut self, _: &str) {}
    fn invalidate_all(&mut self) {}
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[test]
fn depth_curves_shape_simulation_and_round_trip_in_scene_json() {
    let mut curve = DepthCurve::default();
    assert!((curve.evaluate(0.25, 2.0, 6.0) - 3.0).abs() < 1e-6);
    curve = DepthCurve::s_curve(0.0, 1.0);
    // Monotonicity: strictly inside [0, 1] with no cubic overshoot.
    for i in 0..=20 {
        let t = i as f32 / 20.0;
        let y = curve.evaluate(t, 0.0, 1.0);
        assert!((0.0..=1.0).contains(&y), "overshoot at t={t}: y={y}");
    }
    assert!(curve.evaluate(0.25, 0.0, 1.0) < 0.2);
    assert!(curve.evaluate(0.75, 0.0, 1.0) > 0.8);

    // Verify scene serialization preserves all depth curves and paint_mask cleanly.
    register_builtin_components();
    let mut scene = Scene::new();
    let go = scene.create("CurveTest", None);
    let mut cfg = Cloth { cloth_type: CLOTH_MESH, paint_mask: vec![1, 2, 3], ..Cloth::default() };
    cfg.restoration_curve = DepthCurve::ease_in(1.0, 0.1);
    cfg.radius_curve = DepthCurve::ease_out(0.5, 2.0);
    cfg.damping_curve = DepthCurve::linear(0.2, 1.0);
    cfg.inertia_curve = DepthCurve::s_curve(0.3, 1.0);
    cfg.max_distance_curve = DepthCurve::ease_out(0.0, 1.0);
    scene.add(go, cfg.clone());

    let saved = SceneSerializer::save(&mut scene);
    let mut loaded = Scene::new();
    assert!(SceneSerializer::load(&mut loaded, &saved));
    let lid = loaded.view::<Cloth>()[0];
    let loaded_cloth = loaded.get_as::<Cloth>(lid).unwrap();
    assert_eq!(loaded_cloth.paint_mask, vec![1, 2, 3]);
    assert_eq!(loaded_cloth.restoration_curve, cfg.restoration_curve);
    assert_eq!(loaded_cloth.radius_curve, cfg.radius_curve);
    assert_eq!(loaded_cloth.damping_curve, cfg.damping_curve);
    assert_eq!(loaded_cloth.inertia_curve, cfg.inertia_curve);
    assert_eq!(loaded_cloth.max_distance_curve, cfg.max_distance_curve);

    // Compare solver sag with ease_out (strong restoration down the chain) vs ease_in (weak middle restoration).
    let run_sag = |curve: DepthCurve| -> f32 {
        let mut r = crate::Rig::new(
            &[v(0.0, 0.0, 0.0)],
            5,
            v(1.0, 0.0, 0.0),
            Cloth { restoration: 0.4, restoration_tip: 0.1, restoration_curve: curve, ..crate::limp() },
        );
        r.run(0.4, 60.0);
        2.0 - r.particles()[2].y
    };
    let sag_weak_mid = run_sag(DepthCurve { keys: vec![(0.0, 1.0), (0.5, 0.05), (1.0, 0.1)] });
    let sag_strong_mid = run_sag(DepthCurve { keys: vec![(0.0, 1.0), (0.5, 1.5), (1.0, 0.1)] });
    assert!(
        sag_weak_mid > sag_strong_mid + 0.02,
        "curve did not shape mid-chain restoration: {sag_weak_mid} vs {sag_strong_mid}"
    );
}

#[test]
fn articulated_animated_character_with_bone_skinned_and_mesh_cloth() {
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(CharStub)));
    let mut scene = Scene::new();

    // Build an articulated humanoid skeleton with torso/thigh capsule colliders.
    let character = scene.create("Hero", None);
    let pelvis = scene.create("Pelvis", Some(character));
    scene.transform_mut(pelvis).local_position = v(0.0, 0.95, 0.0);
    let spine = scene.create("Spine", Some(pelvis));
    scene.transform_mut(spine).local_position = v(0.0, 0.25, 0.0);
    scene.add(
        spine,
        ClothCapsuleCollider { center: Vec3::ZERO, direction: 1, radius: 0.16, end_radius: 0.14, height: 0.5 },
    );
    let head = scene.create("Head", Some(spine));
    scene.transform_mut(head).local_position = v(0.0, 0.4, 0.0);
    let thigh_l = scene.create("ThighL", Some(pelvis));
    scene.transform_mut(thigh_l).local_position = v(-0.11, -0.05, 0.0);
    scene.add(
        thigh_l,
        ClothCapsuleCollider { center: v(0.0, -0.2, 0.0), direction: 1, radius: 0.09, end_radius: 0.07, height: 0.42 },
    );
    let thigh_r = scene.create("ThighR", Some(pelvis));
    scene.transform_mut(thigh_r).local_position = v(0.11, -0.05, 0.0);
    scene.add(
        thigh_r,
        ClothCapsuleCollider { center: v(0.0, -0.2, 0.0), direction: 1, radius: 0.09, end_radius: 0.07, height: 0.42 },
    );

    // 1) Bone Cloth hair attached to Head.
    let mut hair_roots = Vec::new();
    for &x in &[-0.06f32, 0.06] {
        let mut p = scene.create("HairRoot", Some(head));
        scene.transform_mut(p).local_position = v(x, 0.1, -0.1);
        hair_roots.push(p);
        for _ in 0..4 {
            let seg = scene.create("HairSeg", Some(p));
            scene.transform_mut(seg).local_position = v(0.0, -0.1, -0.02);
            p = seg;
        }
    }
    let hair_id = scene
        .add(
            head,
            Cloth {
                root_bones: hair_roots,
                collision_mode: CLOTH_COLLIDE_EDGE,
                colliders: vec![spine],
                restoration_curve: DepthCurve::ease_in(0.25, 0.05),
                ..Cloth::default()
            },
        )
        .unwrap();

    // 2) Skinned Mesh Cloth skirt parented under Pelvis colliding with both thighs.
    let skirt_go = scene.create("Skirt", Some(pelvis));
    scene
        .add(
            skirt_go,
            SkinnedMeshRenderer {
                mesh: format!("{CHAR_MODEL}#skirt"),
                bones: json!([{"$ref": pelvis}]),
                ..SkinnedMeshRenderer::default()
            },
        )
        .unwrap();
    let mut skirt_cfg = Cloth {
        cloth_type: CLOTH_MESH,
        pin_height: 0.15,
        collision_mode: CLOTH_COLLIDE_EDGE,
        colliders: vec![thigh_l, thigh_r],
        self_collision: false,
        ..Cloth::default()
    };
    skirt_cfg.apply_preset("Skirt");
    let skirt_id = scene.add(skirt_go, skirt_cfg).unwrap();

    // 3) Static MeshRenderer cape mounted behind Spine colliding with torso & thighs.
    let cape_go = scene.create("Cape", Some(spine));
    scene.transform_mut(cape_go).local_position = v(0.0, 0.2, -0.18);
    let cape_mr =
        scene.add(cape_go, MeshRenderer { mesh: format!("{CHAR_MODEL}#cape"), ..MeshRenderer::default() }).unwrap();
    let mut cape_cfg = Cloth {
        cloth_type: CLOTH_MESH,
        pin_height: 0.1,
        collision_mode: CLOTH_COLLIDE_EDGE,
        colliders: vec![spine, thigh_l, thigh_r],
        ..Cloth::default()
    };
    cape_cfg.apply_preset("Cape");
    let cape_id = scene.add(cape_go, cape_cfg).unwrap();

    let mut sys = ClothSystem::new();
    let wind = [];
    let mut max_cape_trail = 0.0f32;
    let total_frames = 360usize; // 6s @ 60 Hz: 4s running + turning + jumping, 2s resting.
    for frame in 0..total_frames {
        sys.restore(&mut scene);
        let t = frame as f32 / 60.0;
        let moving = t < 4.0;
        if moving {
            let yaw = if t < 2.0 { 0.0 } else { ((t - 2.0) / 0.6).min(1.0) * 180.0 };
            let fwd_z = if t < 2.0 { t * 2.2 } else { 4.4 - (t - 2.0) * 1.5 };
            let jump_y =
                if (1.2..1.7).contains(&t) { ((t - 1.2) / 0.5 * std::f32::consts::PI).sin() * 0.45 } else { 0.0 };
            scene.transform_mut(character).local_position = v(0.0, jump_y, fwd_z);
            scene.transform_mut(character).local_rotation = Quat::angle_axis(yaw, Vec3::UP);
            scene.transform_mut(pelvis).local_position = v(0.0, 0.95 + (t * 10.0).sin() * 0.03, 0.0);
            let swing = (t * 8.0).sin() * 28.0;
            scene.transform_mut(thigh_l).local_rotation = Quat::angle_axis(swing, Vec3::RIGHT);
            scene.transform_mut(thigh_r).local_rotation = Quat::angle_axis(-swing, Vec3::RIGHT);
        } else {
            scene.transform_mut(thigh_l).local_rotation = Quat::IDENTITY;
            scene.transform_mut(thigh_r).local_rotation = Quat::IDENTITY;
        }
        let env = Environment { gravity: GRAVITY, wind: &wind, time: t, camera: None };
        sys.update(&mut db, &mut scene, &env, 1.0 / 60.0);

        for cid in [hair_id, skirt_id, cape_id] {
            let dbg = sys.debug(&scene, cid).unwrap_or_else(|| panic!("cloth {cid} stopped on frame {frame}"));
            assert!(
                dbg.particles
                    .iter()
                    .all(|p| p.position.x.is_finite() && p.position.y.is_finite() && p.position.z.is_finite())
            );
        }
        if moving && t > 0.5 && t < 1.5 {
            let (posed, drawn) = sys.positions(cape_id).unwrap();
            for (a, b) in posed.iter().zip(drawn) {
                max_cape_trail = max_cape_trail.max((*b - *a).length());
            }
        }
    }
    assert!(max_cape_trail > 0.05, "cape should trail dynamically while running: {max_cape_trail}");
    assert!(scene.get_as::<MeshRenderer>(cape_mr).unwrap().cloth_deformer.is_some());

    // After 2 seconds at rest, particles have settled tightly (< 1 mm per frame).
    let before: Vec<Vec3> = sys.debug(&scene, cape_id).unwrap().particles.into_iter().map(|p| p.position).collect();
    sys.restore(&mut scene);
    sys.update(&mut db, &mut scene, &Environment { gravity: GRAVITY, wind: &[], time: 6.1, camera: None }, 1.0 / 60.0);
    let after: Vec<Vec3> = sys.debug(&scene, cape_id).unwrap().particles.into_iter().map(|p| p.position).collect();
    let settle = before.iter().zip(&after).map(|(a, b)| (*a - *b).length()).fold(0.0f32, f32::max);
    assert!(settle < 1e-3, "cape did not settle after character stopped: {settle}");
    let _ = CLOTH_SEQUENCE;
}
