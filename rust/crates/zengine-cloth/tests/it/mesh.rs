//! Mesh cloth over a skinned sheet served by a stand-in for the model importer.

use std::sync::Arc;

use serde_json::json;
use zengine_assets::{
    AssetDatabase, BlendShape, Material, Mesh, SkinWeight, SubAssetProvider, Texture, TextureFormat, Vertex,
};
use zengine_cloth::{ClothSystem, Environment, apply_paint_brush, inspect_paint};
use zengine_core::ObjectId;
use zengine_math::{Mat4, Quat, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_MESH, CLOTH_PAINT_FIXED, CLOTH_PAINT_MOVE, CLOTH_PAINT_NONE, CLOTH_PAINT_OUT, Cloth, MeshRenderer,
    SkinnedMeshRenderer, VertexDeformer,
};

use crate::{GRAVITY, assert_near, v};

const MODEL: &str = "0123456789abcdef0123456789abcdef";
/// Quads along X and along Z of the sheet, and the size of one.
const COLUMNS: usize = 8;
const ROWS: usize = 4;
const CELL: f32 = 0.125;

/// A sheet in the XZ plane from x = 0 to 1, split down the middle like a UV seam: the vertices at x = 0 follow joint
/// 0, the others joint 1. Its one blend shape raises the pinned edge.
fn sheet() -> Mesh {
    let mut m = Mesh { name: "sheet".into(), bind_poses: vec![Mat4::IDENTITY; 2], ..Mesh::default() };
    for half in [0..=COLUMNS / 2, COLUMNS / 2..=COLUMNS] {
        let start = m.vertices.len() as u32;
        let width = half.end() - half.start() + 1;
        for z in 0..=ROWS {
            for x in half.clone() {
                m.vertices.push(Vertex {
                    position: v(x as f32 * CELL, 0.0, z as f32 * CELL),
                    normal: Vec3::UP,
                    uv: Vec2::new((x as f32 + 0.5) / (COLUMNS + 1) as f32, 0.5),
                });
                let joint = u8::from(x != 0);
                m.skin.push(SkinWeight { joints: [joint, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] });
            }
        }
        for z in 0..ROWS {
            for x in 0..width - 1 {
                let a = start + (z * width + x) as u32;
                let (b, c, d) = (a + 1, a + width as u32, a + width as u32 + 1);
                m.indices.extend([a, c, b, b, c, d]);
            }
        }
    }
    let pinned: Vec<u32> = (0..m.vertices.len() as u32).filter(|&i| m.vertices[i as usize].position.x == 0.0).collect();
    m.blend_shapes.push(BlendShape {
        name: "raise".into(),
        positions: vec![v(0.0, 0.25, 0.0); pinned.len()],
        vertices: pinned,
        ..BlendShape::default()
    });
    m.recalculate_bounds();
    m
}

/// How far the trim lies over the sheet.
const GAP: f32 = 0.002;
/// Where the button sits: a corner of four quads of the free half.
const BUTTON: Vec3 = Vec3::new(0.75, 0.0, 0.25);

/// A mesh of `quads` flat squares given by their corners (x, z) at height `GAP`, every vertex on joint 0 of
/// `joints`, in a mesh space `scale` times the sheet's.
fn flat(quads: &[[(f32, f32); 4]], joints: usize, scale: f32) -> Mesh {
    let unscale = Mat4::from_scale(v(1.0 / scale, 1.0 / scale, 1.0 / scale));
    let mut m = Mesh { name: "flat".into(), bind_poses: vec![unscale; joints], ..Mesh::default() };
    for quad in quads {
        let a = m.vertices.len() as u32;
        for &(x, z) in quad {
            let position = v(x, GAP, z) * scale;
            m.vertices.push(Vertex { position, normal: Vec3::UP, uv: Vec2::new(x, z) });
            m.skin.push(SkinWeight { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] });
        }
        m.indices.extend([a, a + 2, a + 1, a + 1, a + 2, a + 3]);
    }
    m.recalculate_bounds();
    m
}

/// A strip over the free half of the sheet, its vertices over the sheet's.
fn trim(scale: f32) -> Mesh {
    let mut quads = Vec::new();
    for x in 4..COLUMNS {
        let (left, right) = (x as f32 * CELL, (x + 1) as f32 * CELL);
        quads.push([(left, CELL), (right, CELL), (left, 2.0 * CELL), (right, 2.0 * CELL)]);
    }
    flat(&quads, 1, scale)
}

/// A small square at [`BUTTON`], on joint 0 of two.
fn button() -> Mesh {
    let (x, z, r) = (BUTTON.x, BUTTON.z, 0.01);
    let mut m = flat(&[[(x - r, z - r), (x + r, z - r), (x - r, z + r), (x + r, z + r)]], 2, 1.0);
    // Joint 0 turns about the button.
    m.bind_poses[0] = Mat4::from_translation(-BUTTON);
    m
}

fn ridge() -> Mesh {
    let mut m = Mesh { name: "ridge".into(), bind_poses: vec![Mat4::IDENTITY; 2], ..Mesh::default() };
    let cols = [0.0f32, 0.5, 1.0];
    let rows = [0.0f32, 0.25, 0.5];
    for &z in &rows {
        for &x in &cols {
            m.vertices.push(Vertex { position: v(x, 0.0, z), normal: Vec3::UP, uv: Vec2::new(x, z * 2.0) });
            m.skin.push(SkinWeight { joints: [u8::from(x != 0.0), 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] });
        }
    }
    for rz in 0..2 {
        for cx in 0..2 {
            let a = (rz * 3 + cx) as u32;
            let (b, c, d) = (a + 1, a + 3, a + 4);
            m.indices.extend([a, c, b, b, c, d]);
        }
    }
    // Offset fin triangle welded into `(1.0, 0.0, 0.25)` when `reduction = 0.15`.
    let base = m.vertices.len() as u32;
    for pos in [v(1.06, 0.06, 0.25), v(1.0, 0.0, 0.24), v(1.0, 0.0, 0.26)] {
        m.vertices.push(Vertex { position: pos, normal: Vec3::UP, uv: Vec2::new(1.0, 0.5) });
        m.skin.push(SkinWeight { joints: [1, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0] });
    }
    m.indices.extend([base, base + 1, base + 2]);
    m.recalculate_bounds();
    m
}

struct Stub;
impl SubAssetProvider for Stub {
    fn handles(&self, _: &AssetDatabase, guid: &str) -> bool {
        guid == MODEL
    }
    fn mesh(&mut self, _: &mut AssetDatabase, _: &str, sub: &str) -> Option<Arc<Mesh>> {
        Some(Arc::new(match sub {
            "trim" => trim(1.0),
            "scaled" => trim(10.0),
            "button" => button(),
            "ridge" => ridge(),
            _ => sheet(),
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

pub struct Sheet {
    pub scene: Scene,
    db: AssetDatabase,
    system: ClothSystem,
    /// The bone of the pinned edge and the bone of the rest.
    pole: ObjectId,
    body: ObjectId,
    renderer: ObjectId,
    cloth: ObjectId,
}

impl Sheet {
    /// The sheet 2 up with `settings`; the pinned bone is listed unless the settings pin another way.
    pub fn new(mut settings: Cloth) -> Sheet {
        let mut db = AssetDatabase::new();
        db.set_provider(Some(Box::new(Stub)));
        let mut scene = Scene::new();
        let go = scene.create("Sheet", None);
        let pole = scene.create("Pole", Some(go));
        let body = scene.create("Body", Some(go));
        for bone in [pole, body] {
            scene.transform_mut(bone).local_position = v(0.0, 2.0, 0.0);
        }
        let renderer = scene
            .add(
                go,
                SkinnedMeshRenderer {
                    mesh: format!("{MODEL}#m0.0"),
                    bones: json!([{"$ref": pole}, {"$ref": body}]),
                    ..SkinnedMeshRenderer::default()
                },
            )
            .expect("renderer");
        if settings.paint_map.is_empty() && settings.pin_height == 0.0 {
            settings.fixed_bones = vec![pole];
        }
        settings.cloth_type = CLOTH_MESH;
        let cloth = scene.add(go, settings).expect("cloth");
        Sheet { scene, db, system: ClothSystem::new(), pole, body, renderer, cloth }
    }

    pub fn settings(&mut self) -> &mut Cloth {
        self.scene.get_as_mut::<Cloth>(self.cloth).expect("cloth")
    }

    /// The particles' triangles (the mesh's, by the particle each corner is drawn on) and links.
    pub fn surface(&mut self) -> (Vec<[u32; 3]>, Vec<[u32; 2]>) {
        let particles = self.particles().expect("running");
        let links = self.system.debug(&self.scene, self.cloth).expect("running").links;
        let drawn = self.drawn();
        let of: Vec<u32> = drawn
            .iter()
            .map(|(p, _)| {
                let near = (0..particles.len())
                    .min_by(|&a, &b| (particles[a] - *p).length().total_cmp(&(particles[b] - *p).length()));
                near.expect("particles") as u32
            })
            .collect();
        let triangles = sheet().indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| of[i as usize])).collect();
        (triangles, links)
    }

    pub fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds * 60.0).round() as usize {
            self.system.restore(&mut self.scene);
            let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: None };
            self.system.update(&mut self.db, &mut self.scene, &env, 1.0 / 60.0);
        }
    }

    fn renderer(&mut self) -> &mut SkinnedMeshRenderer {
        self.scene.get_as_mut::<SkinnedMeshRenderer>(self.renderer).expect("renderer")
    }

    /// The vertices as the renderer draws them: blend shapes and deformers, then the bones.
    fn drawn(&mut self) -> Vec<(Vec3, Vec3)> {
        self.vertices_of(self.renderer, true)
    }

    /// The vertices of the renderer component `of`, with the cloth's offsets or in the animated pose.
    fn vertices_of(&mut self, of: ObjectId, cloth: bool) -> Vec<(Vec3, Vec3)> {
        let mut r = self.scene.get_as::<SkinnedMeshRenderer>(of).expect("renderer").clone();
        if !cloth {
            r.cloth_deformer = None;
        }
        let mesh = self.db.load_mesh(&r.mesh).expect("mesh");
        let mut out = Vec::new();
        mesh.deformed_vertices(&r.blend_shape_weights, r.deformers_of(mesh.vertices.len()), &mut out);
        let bones: Vec<Mat4> = r
            .bone_objects(&self.scene)
            .iter()
            .zip(&mesh.bind_poses)
            .map(|(b, &bind)| bind * self.scene.local_to_world(b.expect("bone")))
            .collect();
        out.iter()
            .zip(&mesh.skin)
            .map(|(v, s)| {
                let m = bones[s.joints[0] as usize];
                (m.transform_point(v.position), m.transform_dir(v.normal).normalize())
            })
            .collect()
    }

    /// Another renderer on a child object, drawing sub mesh `sub` with `bones`, added to the cloth's parts. The
    /// object and the component.
    fn part(&mut self, sub: &str, bones: &[ObjectId]) -> (ObjectId, ObjectId) {
        let owner = self.scene.component_owner(self.renderer).expect("owner");
        let object = self.scene.create(sub, Some(owner));
        let bones = bones.iter().map(|b| json!({"$ref": b})).collect();
        let mesh = format!("{MODEL}#{sub}");
        let component = self
            .scene
            .add(object, SkinnedMeshRenderer { mesh, bones, ..SkinnedMeshRenderer::default() })
            .expect("renderer");
        self.settings().additional_renderers.push(object);
        (object, component)
    }

    pub fn particles(&self) -> Option<Vec<Vec3>> {
        Some(self.system.debug(&self.scene, self.cloth)?.particles.iter().map(|p| p.position).collect())
    }
}

pub fn settings() -> Cloth {
    Cloth { pin_height: 0.0, restoration: 0.0, damping: 0.3, ..Cloth::default() }
}

#[test]
fn a_pinned_sheet_falls_and_the_mesh_follows() {
    let mut s = Sheet::new(settings());
    s.run(4.0);
    // 9 x 5 vertices and the seam's 5 doubled ones: one particle each place.
    let particles = s.particles().expect("running");
    assert_eq!(particles.len(), (COLUMNS + 1) * (ROWS + 1));
    let mesh = sheet();
    let drawn = s.drawn();
    for (i, (p, normal)) in drawn.iter().enumerate() {
        let rest = mesh.vertices[i].position;
        if rest.x == 0.0 {
            assert_near(*p, rest + v(0.0, 2.0, 0.0), 1e-4, "pinned vertex");
        }
        // Every vertex is drawn on a particle.
        assert!(particles.iter().any(|q| (*q - *p).length() < 2e-3), "vertex {i} at {p:?}");
        assert!((normal.length() - 1.0).abs() < 1e-3);
    }
    // The free edge hangs below the pole, and its normals turned from up toward the side.
    let end = drawn.iter().zip(&mesh.vertices).filter(|(_, v)| v.position.x == 1.0);
    for ((p, normal), _) in end {
        assert!(p.y < 1.2 && p.x < 0.45, "hangs: {p:?}");
        assert!(normal.y.abs() < 0.6, "normal turned: {normal:?}");
    }
    // The two halves of the seam stay together.
    let seam: Vec<Vec3> = drawn
        .iter()
        .zip(&mesh.vertices)
        .filter(|(_, v)| v.position.x == 0.5 && v.position.z == 0.0)
        .map(|((p, _), _)| *p)
        .collect();
    assert_eq!(seam.len(), 2);
    assert_near(seam[0], seam[1], 1e-5, "seam");
    // Edges keep their lengths.
    let debug = s.system.debug(&s.scene, s.cloth).expect("running");
    let longest =
        debug.links.iter().map(|&[a, b]| (particles[a as usize] - particles[b as usize]).length()).fold(0.0, f32::max);
    assert!(longest < CELL * std::f32::consts::SQRT_2 * 1.08, "stretched to {longest}");
}

#[test]
fn offsets_go_through_turned_and_moved_bones() {
    let mut s = Sheet::new(settings());
    // Both bones turned: the sheet starts along -Z and its up side faces +X.
    let turn = Quat::angle_axis(90.0, Vec3::UP) * Quat::angle_axis(-90.0, Vec3::FORWARD);
    for bone in [s.pole, s.body] {
        s.scene.transform_mut(bone).local_rotation = turn;
    }
    s.run(0.5);
    let particles = s.particles().expect("running");
    let drawn = s.drawn();
    for (p, _) in &drawn {
        assert!(particles.iter().any(|q| (*q - *p).length() < 2e-3), "{p:?}");
    }
    // The free bone moving does not move the cloth's particles by itself: the offsets cancel it.
    s.scene.transform_mut(s.body).local_position = v(3.0, 2.0, 0.0);
    s.run(0.5);
    let particles = s.particles().expect("running");
    for (p, _) in s.drawn() {
        assert!(particles.iter().any(|q| (*q - p).length() < 5e-3), "{p:?}");
    }
}

#[test]
fn blend_shapes_move_the_animated_pose() {
    let mut s = Sheet::new(settings());
    s.scene.get_as_mut::<SkinnedMeshRenderer>(s.renderer).expect("renderer").blend_shape_weights = vec![1.0];
    s.run(2.0);
    let mesh = sheet();
    for ((p, _), vertex) in s.drawn().iter().zip(&mesh.vertices) {
        if vertex.position.x == 0.0 {
            assert_near(*p, vertex.position + v(0.0, 2.25, 0.0), 1e-4, "raised pinned edge");
        } else if vertex.position.x == 1.0 {
            assert!(p.y < 1.45, "{p:?}");
        }
    }
}

#[test]
fn coarser_cloth_moves_every_vertex() {
    let mut s = Sheet::new(Cloth { reduction: CELL * 1.5, ..settings() });
    s.run(3.0);
    let particles = s.particles().expect("running").len();
    assert!(particles < 25 && particles > 5, "{particles}");
    let mesh = sheet();
    let drawn = s.drawn();
    for ((p, _), vertex) in drawn.iter().zip(&mesh.vertices) {
        if vertex.position.x == 1.0 {
            assert!(p.y < 1.5, "the free edge fell: {p:?}");
        }
    }
    // Neighbouring vertices stay near each other.
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| drawn[i as usize].0);
        assert!((a - b).length() < CELL * 3.0 && (b - c).length() < CELL * 3.0);
    }
}

#[test]
fn a_paint_map_pins_moves_and_leaves_out() {
    // One texel per column: the first red, the last two black, the others green.
    let mut rgba = Vec::new();
    for x in 0..=COLUMNS {
        rgba.extend_from_slice(match x {
            0 => &[255, 0, 0, 255],
            x if x >= COLUMNS - 1 => &[0, 0, 0, 255],
            _ => &[0, 255, 0, 255],
        });
    }
    let map = Texture { width: COLUMNS as i32 + 1, height: 1, rgba, ..Texture::default() };
    let mut s = Sheet::new(Cloth { paint_map: "paint".into(), ..settings() });
    s.db.register_transient_texture("paint", Some(Arc::new(map)));
    s.run(3.0);
    assert_eq!(s.particles().expect("running").len(), (COLUMNS - 1) * (ROWS + 1));
    let mesh = sheet();
    for ((p, _), vertex) in s.drawn().iter().zip(&mesh.vertices) {
        let rest = vertex.position + v(0.0, 2.0, 0.0);
        let column = (vertex.position.x / CELL).round() as usize;
        if column == 0 || column >= COLUMNS - 1 {
            assert_near(*p, rest, 1e-4, "pinned or left to the bones");
        } else if column == COLUMNS - 2 {
            assert!(p.y < 1.6, "{p:?}");
        }
    }
}

#[test]
fn the_top_share_is_pinned_without_bones_or_a_map() {
    let mut s = Sheet::new(Cloth { pin_height: 0.2, ..settings() });
    // Standing up: rows go down.
    for bone in [s.pole, s.body] {
        s.scene.transform_mut(bone).local_rotation = Quat::angle_axis(90.0, Vec3::RIGHT);
    }
    s.run(0.2);
    let debug = s.system.debug(&s.scene, s.cloth).expect("running");
    let fixed: Vec<Vec3> =
        debug.particles.iter().filter(|p| p.attribute == zengine_cloth::Attribute::Fixed).map(|p| p.position).collect();
    assert_eq!(fixed.len(), COLUMNS + 1);
    assert!(fixed.iter().all(|p| (p.y - 2.0).abs() < 1e-4), "{fixed:?}");
}

#[test]
fn nothing_pinned_or_no_skin_does_not_run_and_removal_releases() {
    let mut s = Sheet::new(Cloth { pin_height: 0.1, ..settings() });
    s.scene.get_as_mut::<Cloth>(s.cloth).expect("cloth").pin_height = 0.0;
    s.run(0.1);
    assert!(s.particles().is_none());
    s.scene.get_as_mut::<Cloth>(s.cloth).expect("cloth").fixed_bones = vec![s.pole];
    s.run(1.0);
    assert!(s.particles().is_some());
    assert!(s.renderer().cloth_deformer.is_some() && s.renderer().deformer.is_none());
    // Another mesh on the renderer rebuilds; one without a skin stops the cloth and lets go.
    s.renderer().mesh = "builtin:Cube".into();
    s.run(0.1);
    assert!(s.particles().is_none());
    assert!(s.renderer().cloth_deformer.is_none());
    s.renderer().mesh = format!("{MODEL}#m0.0");
    s.run(0.5);
    s.scene.remove_component(s.cloth);
    s.run(0.1);
    assert!(s.renderer().cloth_deformer.is_none());
}

#[test]
fn a_script_deformer_is_part_of_the_pose_and_stays() {
    let mut s = Sheet::new(settings());
    let mesh = sheet();
    // Every vertex follows one node, which a script moves 0.3 along Z.
    let all: Vec<i32> = (0..mesh.vertices.len() as i32).collect();
    let (node, whole) = (vec![0; all.len()], vec![1.0; all.len()]);
    let name = s.renderer().mesh.clone();
    let mut script = VertexDeformer::new(&name, all.len(), 1, &all, &node, &whole).expect("deformer");
    script.set(0, &[0.0, 0.0, 0.3], &[]).expect("set");
    let version = script.version();
    s.renderer().deformer = Some(Box::new(script));
    s.run(3.0);
    let check = |s: &mut Sheet, shift: f32| {
        let particles = s.particles().expect("running");
        for ((p, _), vertex) in s.drawn().iter().zip(&mesh.vertices) {
            // Drawn on a particle: the offset counts once, in the pose the cloth simulates, not again on top.
            assert!(particles.iter().any(|q| (*q - *p).length() < 2e-3), "{p:?} from {:?}", vertex.position);
            if vertex.position.x == 0.0 {
                assert_near(*p, vertex.position + v(0.0, 2.0, shift), 1e-4, "pinned vertex");
            } else if vertex.position.x == 1.0 {
                assert!((p.z - vertex.position.z - shift).abs() < 0.05 && p.y < 1.5, "{p:?}");
            }
        }
    };
    check(&mut s, 0.3);
    assert_eq!(s.renderer().deformer.as_ref().expect("the script's").version(), version);
    // The cloth follows what the script does next, and leaving it stays the script's.
    s.renderer().deformer.as_mut().expect("the script's").set(0, &[0.0, 0.0, -0.2], &[]).expect("set");
    s.run(3.0);
    check(&mut s, -0.2);
    s.scene.remove_component(s.cloth);
    s.run(0.1);
    assert!(s.renderer().deformer.is_some() && s.renderer().cloth_deformer.is_none());
}

/// The trim's vertices stay `GAP` over the sheet's vertices they lie on, along the sheet's normal.
fn assert_trim_on_the_sheet(s: &mut Sheet, trim_renderer: ObjectId) {
    let (under, over) = (s.drawn(), s.vertices_of(trim_renderer, true));
    let rest = sheet();
    let places = trim(1.0);
    let mut turned = 0.0f32;
    for ((p, _), vertex) in over.iter().zip(&places.vertices) {
        let below = rest
            .vertices
            .iter()
            .position(|v| v.position.x == vertex.position.x && v.position.z == vertex.position.z)
            .expect("a sheet vertex under it");
        let (q, normal) = under[below];
        let gap = *p - q;
        let along = gap.dot(normal);
        assert!((along - GAP).abs() < 0.4 * GAP, "{along} over the sheet at {:?}", vertex.position);
        assert!((gap - normal * along).length() < 0.6 * GAP, "slid {gap:?} at {:?}", vertex.position);
        turned = turned.max(1.0 - normal.y.abs());
    }
    // The sheet swung far enough that an offset alone would have lost the gap.
    assert!(turned > 0.5, "{turned}");
}

#[test]
fn a_part_over_the_cloth_moves_with_it() {
    // Apart by more than a seam: the strip joins no pinned vertex and rides on the particles under it. With a
    // reduction wider than the gap it welds into them.
    for reduction in [0.0, 0.01] {
        let mut s = Sheet::new(Cloth { reduction, bend_stiffness: 1.0, ..settings() });
        let (_, over) = s.part("trim", &[s.body]);
        s.run(3.0);
        assert_eq!(s.particles().expect("running").len(), (COLUMNS + 1) * (ROWS + 1), "one proxy");
        assert_trim_on_the_sheet(&mut s, over);
    }
}

#[test]
fn normals_of_any_length_shift_nothing() {
    // A script's normal offsets lengthen the rest normals; the part over the sheet keeps its height all the same.
    let mut s = Sheet::new(Cloth { bend_stiffness: 1.0, ..settings() });
    let (_, over) = s.part("trim", &[s.body]);
    let mesh = sheet();
    let all: Vec<i32> = (0..mesh.vertices.len() as i32).collect();
    let (node, whole) = (vec![0; all.len()], vec![1.0; all.len()]);
    let name = s.renderer().mesh.clone();
    let mut script = VertexDeformer::new(&name, all.len(), 1, &all, &node, &whole).expect("deformer");
    script.set(0, &[0.0; 3], &[0.0, 1.0, 0.0]).expect("set");
    s.renderer().deformer = Some(Box::new(script));
    s.run(3.0);
    assert_trim_on_the_sheet(&mut s, over);
}

#[test]
fn a_part_in_another_mesh_space_moves_with_it() {
    let mut s = Sheet::new(Cloth { bend_stiffness: 1.0, ..settings() });
    // Ten times larger in mesh space, bound back by its bind pose: the same place on the same bone.
    let (_, over) = s.part("scaled", &[s.body]);
    s.run(3.0);
    assert_trim_on_the_sheet(&mut s, over);
}

#[test]
fn a_part_skinned_unlike_the_cloth_moves_with_it() {
    let mut s = Sheet::new(settings());
    // The button's own bone, turned a quarter about the button: its mesh space moves it sideways, not as the
    // sheet's does.
    let owner = s.scene.component_owner(s.renderer).expect("owner");
    let twist = s.scene.create("Twist", Some(owner));
    s.scene.transform_mut(twist).local_position = BUTTON + v(0.0, 2.0, 0.0);
    s.scene.transform_mut(twist).local_rotation = Quat::angle_axis(90.0, Vec3::UP);
    let (_, button_renderer) = s.part("button", &[twist, s.body]);
    s.run(3.0);
    let middle = sheet().vertices.iter().position(|v| v.position == BUTTON).expect("a vertex");
    let moved = s.drawn()[middle].0 - s.vertices_of(s.renderer, false)[middle].0;
    assert!(moved.length() > 0.3, "the sheet swung: {moved:?}");
    let (drawn, posed) = (s.vertices_of(button_renderer, true), s.vertices_of(button_renderer, false));
    for ((p, _), (q, _)) in drawn.iter().zip(&posed) {
        assert_near(*p - *q, moved, 0.01, "the button moves as the cloth under it");
    }
}

#[test]
fn parts_are_checked_released_and_may_replace_the_main_renderer() {
    let mut s = Sheet::new(settings());
    let (strip, over) = s.part("trim", &[s.body]);
    // A listed object without a renderer stops the cloth; one that is gone is skipped.
    let empty = s.scene.create("Empty", None);
    s.settings().additional_renderers.push(empty);
    s.run(0.1);
    assert!(s.particles().is_none());
    s.scene.destroy_immediate(empty);
    s.run(0.5);
    assert!(s.particles().is_some());
    let cloth_on =
        |s: &Sheet, r: ObjectId| s.scene.get_as::<SkinnedMeshRenderer>(r).expect("r").cloth_deformer.is_some();
    assert!(cloth_on(&s, s.renderer) && cloth_on(&s, over));
    // A part that follows none of the first one's bones cannot be placed on it.
    let stray = s.scene.create("Stray", None);
    s.scene.get_as_mut::<SkinnedMeshRenderer>(over).expect("r").bones = json!([{"$ref": stray}]);
    s.run(0.1);
    assert!(s.particles().is_none());
    assert!(!cloth_on(&s, s.renderer) && !cloth_on(&s, over));
    let body = s.body;
    s.scene.get_as_mut::<SkinnedMeshRenderer>(over).expect("r").bones = json!([{"$ref": body}]);
    s.run(0.5);
    assert!(cloth_on(&s, over));
    // Removing a part lets it go and rebuilds the cloth without it.
    s.settings().additional_renderers.clear();
    s.run(0.1);
    assert!(cloth_on(&s, s.renderer) && !cloth_on(&s, over));
    // A cloth on an object of its own simulates the listed ones alone.
    let main = s.scene.component_owner(s.renderer).expect("owner");
    let holder = s.scene.create("Holder", None);
    let settings = Cloth { additional_renderers: vec![main, strip], ..s.settings().clone() };
    s.scene.remove_component(s.cloth);
    s.cloth = s.scene.add(holder, settings).expect("cloth");
    s.run(0.5);
    assert_eq!(s.particles().expect("running").len(), (COLUMNS + 1) * (ROWS + 1));
    assert!(cloth_on(&s, s.renderer) && cloth_on(&s, over));
    s.scene.remove_component(s.cloth);
    s.run(0.1);
    assert!(!cloth_on(&s, s.renderer) && !cloth_on(&s, over));
}

#[test]
fn a_kept_preview_follows_the_pose_and_the_setup() {
    let mut s = Sheet::new(settings());
    let mut kept = zengine_cloth::Preview::default();
    let first = kept.show(&mut s.db, &s.scene, s.cloth).expect("preview");
    s.scene.transform_mut(s.pole).local_position.y = 3.0;
    let moved = kept.show(&mut s.db, &s.scene, s.cloth).expect("preview");
    assert_eq!(moved.particles.len(), first.particles.len());
    let highest = |c: &zengine_cloth::ClothDebug| c.particles.iter().map(|p| p.position.y).fold(f32::MIN, f32::max);
    assert!((highest(&moved) - highest(&first) - 1.0).abs() < 1e-5, "reads this frame's bones");
    // A coarser cloth is built again; without anything pinned there is none until that changes.
    s.scene.get_as_mut::<Cloth>(s.cloth).expect("cloth").reduction = CELL * 1.5;
    assert!(kept.show(&mut s.db, &s.scene, s.cloth).expect("preview").particles.len() < first.particles.len());
    s.scene.get_as_mut::<Cloth>(s.cloth).expect("cloth").fixed_bones.clear();
    assert!(kept.show(&mut s.db, &s.scene, s.cloth).is_none() && kept.show(&mut s.db, &s.scene, s.cloth).is_none());
    s.scene.get_as_mut::<Cloth>(s.cloth).expect("cloth").fixed_bones = vec![s.pole];
    assert!(kept.show(&mut s.db, &s.scene, s.cloth).is_some());
}

#[test]
fn bending_keeps_a_sheet_flatter() {
    // As the sheet swings down: the most its middle leaves the straight line from the pinned edge to the free one.
    let curled = |bend_stiffness: f32| {
        let mut s = Sheet::new(Cloth { bend_stiffness, ..settings() });
        let mut most = 0.0f32;
        for _ in 0..60 {
            s.run(1.0 / 60.0);
            let drawn = s.drawn();
            let mesh = sheet();
            let at = |x: f32| {
                let i = mesh.vertices.iter().position(|v| v.position.x == x && v.position.z == 0.25).expect("vertex");
                drawn[i].0
            };
            let (start, middle, end) = (at(0.0), at(0.5), at(1.0));
            let along = (end - start).normalize();
            let off = (middle - start) - along * (middle - start).dot(along);
            most = most.max(off.length());
        }
        most
    };
    let (loose, stiff) = (curled(0.0), curled(1.0));
    assert!(loose > 0.03 && stiff < loose * 0.6, "loose {loose}, stiff {stiff}");
}

#[test]
fn the_backstop_keeps_the_sheet_off_the_body_side() {
    // Normals face up: the backstop is below, a ball under each particle that it cannot enter.
    let mut s = Sheet::new(Cloth { backstop_radius: 1.0, backstop_distance: 0.05, max_distance: 0.0, ..settings() });
    s.run(3.0);
    let mesh = sheet();
    for ((p, _), vertex) in s.drawn().iter().zip(&mesh.vertices) {
        assert!(p.y > 1.9, "held up: {p:?} from {:?}", vertex.position);
    }
}

#[test]
fn reduced_proxy_rotates_offset_vertices_with_surface() {
    let mut s = Sheet::new(Cloth { reduction: 0.15, ..settings() });
    s.renderer().mesh = format!("{MODEL}#ridge");
    s.run(2.5);
    assert_eq!(s.particles().expect("running").len(), 9, "fin welded into its 9 grid particles");
    let drawn = s.drawn();
    let (anchor, anchor_normal) = drawn[5]; // (1.0, 0.0, 0.25)
    let (tip, _) = drawn[9]; // rest offset (+0.06, +0.06, 0) from anchor
    let delta = tip - anchor;
    // Free edge has swung downward (~90 deg): the rest +Y height became +X along the turned surface normal,
    // and the rest +X tangent became downward (-Y) instead of keeping unrotated +0.06 in Y.
    assert!(
        anchor_normal.x > 0.7 && delta.y < -0.02 && delta.dot(anchor_normal) > 0.02,
        "offset vertex did not rotate with surface: delta={delta:?} normal={anchor_normal:?}"
    );
    assert!(
        (delta.length() - (0.06f32.hypot(0.06))).abs() < 0.03,
        "offset length changed excessively: delta={delta:?}"
    );
}

#[test]
fn paint_map_reimport_refreshes_preview_and_simulation() {
    let strip = |pinned_cols: usize, active_cols: usize| {
        let mut rgba = Vec::new();
        for x in 0..=COLUMNS {
            rgba.extend_from_slice(if x < pinned_cols {
                &[255, 0, 0, 255]
            } else if x < active_cols {
                &[0, 255, 0, 255]
            } else {
                &[0, 0, 0, 255]
            });
        }
        Arc::new(Texture { width: COLUMNS as i32 + 1, height: 1, rgba, ..Texture::default() })
    };

    let mut s = Sheet::new(Cloth { paint_map: "paint_reimport".into(), ..settings() });
    let mut preview = zengine_cloth::Preview::default();
    // Initial paint map has no pinned vertices -> preview fails and simulation does not start.
    s.db.register_transient_texture("paint_reimport", Some(strip(0, COLUMNS + 1)));
    assert!(preview.show(&mut s.db, &s.scene, s.cloth).is_none());
    s.run(0.1);
    assert!(s.particles().is_none());

    // Reimporting paint map with pinned column 0 wakes both Preview and ClothSystem without changing settings.
    s.db.register_transient_texture("paint_reimport", Some(strip(1, COLUMNS + 1)));
    assert_eq!(
        preview.show(&mut s.db, &s.scene, s.cloth).expect("preview").particles.len(),
        (COLUMNS + 1) * (ROWS + 1)
    );
    s.run(0.1);
    assert_eq!(s.particles().expect("running").len(), (COLUMNS + 1) * (ROWS + 1));

    // Narrowing the painted strip rebuilds both the kept preview and the live simulation rig.
    s.db.register_transient_texture("paint_reimport", Some(strip(1, COLUMNS - 1)));
    assert_eq!(
        preview.show(&mut s.db, &s.scene, s.cloth).expect("preview").particles.len(),
        (COLUMNS - 1) * (ROWS + 1)
    );
    s.run(0.1);
    assert_eq!(s.particles().expect("running").len(), (COLUMNS - 1) * (ROWS + 1));
}

fn mesh_renderer_drawn(db: &mut AssetDatabase, scene: &Scene, renderer: ObjectId) -> Vec<Vec3> {
    let r = scene.get_as::<MeshRenderer>(renderer).expect("MeshRenderer");
    let mesh = db.load_mesh(&r.mesh).expect("mesh");
    let mut verts = Vec::new();
    mesh.deformed_vertices(&[], r.deformers_of(mesh.vertices.len()), &mut verts);
    let world = scene.local_to_world(scene.component_owner(renderer).expect("owner"));
    verts.into_iter().map(|v| world.transform_point(v.position)).collect()
}

#[test]
fn mesh_renderer_cloth_simulates_and_releases() {
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let mut scene = Scene::new();
    let flag = scene.create("Flag", None);
    scene.transform_mut(flag).local_position = v(1.0, 2.0, 0.0);
    // Rotate the XZ sheet upright around Z so x=0 is the top edge (y=2.0) and x=1 hangs down to y=1.0.
    scene.transform_mut(flag).local_rotation =
        Quat::angle_axis(45.0, Vec3::UP) * Quat::angle_axis(-90.0, Vec3::FORWARD);
    let mr = scene
        .add(flag, MeshRenderer { mesh: format!("{MODEL}#m0.0"), ..MeshRenderer::default() })
        .expect("MeshRenderer");
    let cloth = scene.add(flag, Cloth { cloth_type: CLOTH_MESH, pin_height: 0.1, ..settings() }).expect("cloth");

    let mut sys = ClothSystem::new();
    let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: None };
    for _ in 0..90 {
        sys.restore(&mut scene);
        sys.update(&mut db, &mut scene, &env, 1.0 / 60.0);
    }
    let particles = sys.debug(&scene, cloth).expect("running").particles;
    assert_eq!(particles.len(), (COLUMNS + 1) * (ROWS + 1));
    assert!(scene.get_as::<MeshRenderer>(mr).expect("mr").cloth_deformer.is_some());

    let drawn = mesh_renderer_drawn(&mut db, &scene, mr);
    let mesh = sheet();
    // Top edge (x == 0 in local space) remains pinned at world height ~2.0 while bottom (x == 1) hangs near y ~ 1.0,
    // and wind blows it laterally (+X/+Z).
    let top_y = mesh
        .vertices
        .iter()
        .enumerate()
        .filter(|(_, v)| v.position.x == 0.0)
        .map(|(i, _)| drawn[i].y)
        .fold(0.0, f32::max);
    let tip_y = mesh
        .vertices
        .iter()
        .enumerate()
        .filter(|(_, v)| v.position.x > 0.99)
        .map(|(i, _)| drawn[i].y)
        .fold(f32::MAX, f32::min);
    assert!((top_y - 2.0).abs() < 1e-3, "pinned top moved: {top_y}");
    assert!(tip_y < 1.2, "free tip did not hang: {tip_y}");

    // Disabling Cloth releases MeshRenderer::cloth_deformer cleanly.
    scene.remove_component(cloth);
    sys.update(&mut db, &mut scene, &env, 1.0 / 60.0);
    assert!(scene.get_as::<MeshRenderer>(mr).expect("mr").cloth_deformer.is_none());
}

#[test]
fn multi_part_mesh_renderer_cloth_follows_simulation() {
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let mut scene = Scene::new();
    let root = scene.create("Banner", None);
    scene.transform_mut(root).local_position = v(0.0, 2.0, 0.0);
    let main_mr = scene.add(root, MeshRenderer { mesh: format!("{MODEL}#m0.0"), ..MeshRenderer::default() }).unwrap();
    let trim_obj = scene.create("Trim", Some(root));
    let trim_mr =
        scene.add(trim_obj, MeshRenderer { mesh: format!("{MODEL}#trim"), ..MeshRenderer::default() }).unwrap();
    let mut mask = vec![CLOTH_PAINT_NONE; sheet().vertices.len()];
    for (i, vert) in sheet().vertices.iter().enumerate() {
        if vert.position.x == 0.0 {
            mask[i] = CLOTH_PAINT_FIXED;
        }
    }
    let cloth = scene
        .add(
            root,
            Cloth { cloth_type: CLOTH_MESH, paint_mask: mask, additional_renderers: vec![trim_obj], ..settings() },
        )
        .unwrap();

    let mut sys = ClothSystem::new();
    let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: None };
    for _ in 0..90 {
        sys.restore(&mut scene);
        sys.update(&mut db, &mut scene, &env, 1.0 / 60.0);
    }
    assert!(scene.get_as::<MeshRenderer>(main_mr).unwrap().cloth_deformer.is_some());
    assert!(scene.get_as::<MeshRenderer>(trim_mr).unwrap().cloth_deformer.is_some());
    assert!(sys.debug(&scene, cloth).is_some());
    let trim_verts = mesh_renderer_drawn(&mut db, &scene, trim_mr);
    assert!(trim_verts.iter().all(|p| p.y < 1.85), "trim did not fall with main mesh: {trim_verts:?}");
}

#[test]
fn paint_mask_and_editor_brush_pin_move_and_exclude() {
    let mut db = AssetDatabase::new();
    db.set_provider(Some(Box::new(Stub)));
    let mut scene = Scene::new();
    let go = scene.create("Curtain", None);
    scene.transform_mut(go).local_position = v(0.0, 2.0, 0.0);
    let mr = scene.add(go, MeshRenderer { mesh: format!("{MODEL}#m0.0"), ..MeshRenderer::default() }).unwrap();
    let cloth_id = scene.add(go, Cloth { cloth_type: CLOTH_MESH, pin_height: 0.0, ..settings() }).unwrap();

    // Paint the left corner (x == 0, z == 0..0.5) as fixed via editor brush helper and exclude x > 0.9.
    let (verts, tris) = inspect_paint(&mut db, &scene, go, scene.get_as::<Cloth>(cloth_id).unwrap()).unwrap();
    assert!(!verts.is_empty() && !tris.is_empty());
    let mut cfg = scene.get_as::<Cloth>(cloth_id).unwrap().clone();
    assert!(apply_paint_brush(&mut db, &scene, go, &mut cfg, v(0.0, 2.0, 0.25), 0.3, CLOTH_PAINT_FIXED));
    assert!(apply_paint_brush(&mut db, &scene, go, &mut cfg, v(1.0, 2.0, 0.25), 0.3, CLOTH_PAINT_OUT));
    *scene.get_as_mut::<Cloth>(cloth_id).unwrap() = cfg;

    let (inspected, _) = inspect_paint(&mut db, &scene, go, scene.get_as::<Cloth>(cloth_id).unwrap()).unwrap();
    let fixed_count = inspected.iter().filter(|p| p.state == CLOTH_PAINT_FIXED).count();
    let out_count = inspected.iter().filter(|p| p.state == CLOTH_PAINT_OUT).count();
    assert!(fixed_count > 0 && out_count > 0);

    let mut sys = ClothSystem::new();
    let env = Environment { gravity: GRAVITY, wind: &[], time: 0.0, camera: None };
    for _ in 0..90 {
        sys.restore(&mut scene);
        sys.update(&mut db, &mut scene, &env, 1.0 / 60.0);
    }
    let particle_count = sys.particle_count(cloth_id);
    assert!(particle_count > 0 && particle_count < verts.len(), "excluded vertices should reduce particles");
    let drawn = mesh_renderer_drawn(&mut db, &scene, mr);
    // Out vertices at x = 1.0, z = 0.25 stayed at y = 2.0 while Move vertices in middle drooped.
    let mesh = sheet();
    let out_y = mesh
        .vertices
        .iter()
        .enumerate()
        .find(|(_, p)| p.position == v(1.0, 0.0, 0.25))
        .map(|(i, _)| drawn[i].y)
        .unwrap();
    let mid_y = mesh
        .vertices
        .iter()
        .enumerate()
        .find(|(_, p)| p.position == v(0.5, 0.0, 0.25))
        .map(|(i, _)| drawn[i].y)
        .unwrap();
    assert!((out_y - 2.0).abs() < 1e-4, "Out vertex should stay un-simulated: {out_y}");
    assert!(mid_y < 1.9, "Move vertex should hang in catenary sag: {mid_y}");

    // Erasing mask back to None clears paint_mask cleanly.
    let mut cfg = scene.get_as::<Cloth>(cloth_id).unwrap().clone();
    apply_paint_brush(&mut db, &scene, go, &mut cfg, v(0.5, 2.0, 0.25), 5.0, CLOTH_PAINT_NONE);
    assert!(cfg.paint_mask.is_empty());
    // Painting explicitly with CLOTH_PAINT_MOVE records Move override in mask.
    assert!(apply_paint_brush(&mut db, &scene, go, &mut cfg, v(0.5, 2.0, 0.25), 0.3, CLOTH_PAINT_MOVE));
    assert!(cfg.paint_mask.contains(&CLOTH_PAINT_MOVE));
}

#[test]
fn etc2_and_astc_compressed_paint_maps_drive_mesh_cloth() {
    // 16x16 paint texture matching UV.x: x < 4 => red (Fixed), 4..12 => green (Move), x >= 12 => black (Out).
    let (w, h) = (16u32, 16u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let px = if x < 4 {
                [255, 0, 0, 255]
            } else if x < 12 {
                [0, 255, 0, 255]
            } else {
                [0, 0, 0, 255]
            };
            rgba[i..i + 4].copy_from_slice(&px);
        }
    }
    let ktx = zengine_basisu_encode::encode_uastc(&[(&rgba, w, h)], true, 2, 1.0).unwrap();
    let container = zengine_basisu::Ktx2::open(&ktx).unwrap();

    for (target, format) in [
        (zengine_basisu::Target::Etc1, TextureFormat::Etc2Rgb),
        (zengine_basisu::Target::Etc2Rgba, TextureFormat::Etc2Rgba),
        (zengine_basisu::Target::Astc4x4, TextureFormat::Astc4x4),
    ] {
        let blocks = container.transcode(0, target).unwrap();
        let tex =
            Arc::new(Texture { width: w as i32, height: h as i32, format, mips: vec![blocks], ..Texture::default() });
        let mut s = Sheet::new(Cloth { paint_map: "compressed_paint".into(), ..settings() });
        s.db.register_transient_texture("compressed_paint", Some(tex));
        s.run(2.0);
        let parts = s.particles().unwrap_or_else(|| panic!("{format:?} failed to build cloth from paint map"));
        assert!(!parts.is_empty());
        let drawn = s.drawn();
        let rest = s.vertices_of(s.renderer, false);
        let mesh = sheet();
        for (i, v) in mesh.vertices.iter().enumerate() {
            if v.uv.x < 0.2 || v.uv.x > 0.8 {
                assert_near(drawn[i].0, rest[i].0, 1e-4, &format!("{format:?} Fixed/Out vertex {}", v.position.x));
            }
            if (v.uv.x - 0.5).abs() < 0.15 {
                assert!(drawn[i].0.y < rest[i].0.y - 0.1, "{format:?} green Move vertex did not hang");
            }
        }
    }
}
