//! Mesh cloth: particles on one welded (and optionally coarser) proxy of one or more skinned meshes, the parts of a
//! garment. The animated pose is the skinned meshes with their blend shapes and scripts' deformers; the simulated one
//! goes back to each renderer as its cloth deformer, which adds to them before the bones move the vertices. So the
//! offsets are taken back through skin matrices: a particle's own for the vertices skinned like it, a vertex's own
//! for those of another part that are not. A vertex lying over the surface (a placket, a button) also turns with it:
//! the deformer has a node per particle for the turn of its normal, followed by the vertex's height.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Mesh, Texture, TextureFormat};
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Mat4, Quat, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{
    CLOTH_PAINT_FIXED, CLOTH_PAINT_MOVE, CLOTH_PAINT_NONE, CLOTH_PAINT_OUT, Cloth, MAX_DEFORMER_NODES, MeshRenderer,
    SkinnedMeshRenderer, VertexDeformer,
};

use crate::math::{finite, from_to, orthogonal, part_of};
use crate::solver::{Attribute, Bend, Link, LinkKind, NONE, Pose, SimCloth, Topology, fold_angle};
use crate::system::Rig;

/// Vertices closer than this are one particle even without `reduction`: the seams of UVs and hard edges.
const SEAM: f32 = 1e-5;
/// Joints a skinned draw reads.
const MAX_JOINTS: usize = 256;
/// Particles a vertex follows at most.
const NEAR: usize = 4;
/// A vertex of another part whose weights differ from those of the particles it follows by more than this (summed
/// over the bones) takes its offset back through its own skin matrix: theirs would turn it.
const OWN_SKIN: f32 = 0.25;

/// What a vertex is to the cloth, in rising priority when vertices share a particle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Paint {
    /// Left to the bones.
    Out,
    Move,
    Fixed,
}

/// The blend shape deltas of a particle's vertex.
#[derive(Debug)]
struct Morph {
    shape: u32,
    position: Vec3,
    normal: Vec3,
}

/// A SkinnedMeshRenderer or static MeshRenderer, and what it drew when the rig was built.
#[derive(Debug)]
struct Skinned {
    renderer: ObjectId,
    owner: ObjectId,
    is_skinned: bool,
    mesh_ref: String,
    mesh: Arc<Mesh>,
    bones: Vec<Option<ObjectId>>,
}

/// A particle a vertex follows: with what weight, and how far over it the vertex lies along its normal (0 where the
/// vertex just follows its offset).
#[derive(Clone, Copy, Debug)]
struct Follow {
    particle: u32,
    weight: f32,
    height: f32,
    offset: [f32; 3],
}

/// A vertex that takes its offset back through its own skin matrix.
#[derive(Debug)]
struct Own {
    vertex: u32,
    /// What it follows, the nearest first.
    follows: Vec<Follow>,
}

/// A renderer the cloth drives.
#[derive(Debug)]
struct Part {
    skinned: Skinned,
    /// Directions of this mesh's space into that of the first part and out of it; None where they are one space.
    space: Option<(Mat4, Mat4)>,
    /// Bound to the mesh: its nodes are the particles' offsets, then (`rot_nodes` of them, 3 orthonormal axes per
    /// particle when `reduction > 0`, or `lifts` of them for multi-part heights), then the vertices of `own`. Every
    /// frame a copy with this frame's offsets goes to the renderer.
    deformer: VertexDeformer,
    rot_nodes: usize,
    lifts: usize,
    own: Vec<Own>,
    // ---- this frame
    palette: Vec<Mat4>,
    world: Mat4,
    weights: Vec<f32>,
    offsets: Vec<f32>,
    normal_offsets: Vec<f32>,
}

type PaintMap = Option<(String, Arc<Texture>)>;

#[derive(Debug)]
pub(crate) struct MeshRig {
    parts: Vec<Part>,
    paint_map: PaintMap,
    /// Per particle: the part and the vertex it stands for, and that vertex's blend shapes.
    sources: Vec<(u32, u32)>,
    morphs: Vec<Vec<Morph>>,
    fixed: Vec<bool>,
    triangles: Vec<[u32; 3]>,
    // ---- this frame
    has_script_deformer: bool,
    script_offsets: Vec<(Vec3, Vec3)>,
    skins: Vec<Mat4>,
    /// Position and normal in the part's mesh space after the blend shapes and the script's deformer; the normal as
    /// the renderer sums it up, not normalized.
    rest: Vec<(Vec3, Vec3)>,
    animated_normals: Vec<Vec3>,
    simulated_normals: Vec<Vec3>,
    /// Per particle: the offsets of its position and normal and the turn of its unit normal in the first part's mesh
    /// space, how far it is drawn from its pose in the world, and how the surface around it turned.
    shared: Vec<(Vec3, Vec3)>,
    lifted: Vec<Vec3>,
    moved: Vec<Vec3>,
    turns: Vec<Quat>,
    /// Per particle when reduced (`rot_nodes > 0`): rest orthonormal basis in the first part's mesh space and this
    /// frame's axis deltas (`rotated - rest`).
    basis: Vec<[Vec3; 3]>,
    rot_axes: Vec<[Vec3; 3]>,
}

/// Orthonormal frame `[tangent, bitangent, normal]` built from a surface normal.
fn orthonormal_frame(normal: Vec3) -> [Vec3; 3] {
    let n = normal.normalize();
    let n = if n != Vec3::ZERO { n } else { Vec3::UP };
    let t = orthogonal(n);
    let b = n.cross(t).normalize();
    [t, b, n]
}

/// `Σ weight · palette[joint]` of a vertex, as the skinning shader blends it.
fn skin_matrix(mesh: &Mesh, palette: &[Mat4], vertex: usize) -> Mat4 {
    let s = &mesh.skin[vertex];
    let mut out = Mat4::ZERO;
    for (&joint, &weight) in s.joints.iter().zip(&s.weights) {
        if weight == 0.0 {
            continue;
        }
        if let Some(m) = palette.get(joint as usize) {
            for (row, from) in out.m.iter_mut().zip(&m.m) {
                for (v, f) in row.iter_mut().zip(from) {
                    *v += f * weight;
                }
            }
        }
    }
    out
}

/// The renderer's matrices of this frame: bind pose times bone, identity where a bone is missing.
fn bone_palette(scene: &Scene, mesh: &Mesh, bones: &[Option<ObjectId>], out: &mut Vec<Mat4>) {
    out.clear();
    out.extend(mesh.bind_poses.iter().take(MAX_JOINTS).enumerate().map(|(i, bind)| {
        match bones.get(i).copied().flatten().filter(|&b| scene.is_alive(b)) {
            Some(b) => *bind * scene.local_to_world(b),
            None => Mat4::IDENTITY,
        }
    }));
}

/// The weights of a vertex by bone object (empty for static MeshRenderers).
fn bone_weights(part: &Skinned, vertex: usize) -> [(Option<ObjectId>, f32); 4] {
    if !part.is_skinned {
        return [(None, 0.0); 4];
    }
    let s = &part.mesh.skin[vertex];
    std::array::from_fn(|i| (part.bones.get(s.joints[i] as usize).copied().flatten(), s.weights[i]))
}

/// How differently two vertices are skinned: the differences of their weights per bone, summed (0: alike, 2: no bone
/// in common).
fn skin_difference(a: [(Option<ObjectId>, f32); 4], b: [(Option<ObjectId>, f32); 4]) -> f32 {
    let of = |list: &[(Option<ObjectId>, f32)], bone| list.iter().filter(|w| w.0 == bone).map(|w| w.1).sum::<f32>();
    let bones: [Option<ObjectId>; 8] = std::array::from_fn(|i| if i < 4 { a[i].0 } else { b[i - 4].0 });
    let first = |i: &usize| !bones[..*i].contains(&bones[*i]);
    (0..8).filter(first).map(|i| (of(&a, bones[i]) - of(&b, bones[i])).abs()).sum()
}

/// Groups points closer than `distance`: the group of each point and the first point of each group.
fn weld(points: &[Vec3], distance: f32) -> (Vec<u32>, Vec<u32>) {
    let cell = distance.max(SEAM);
    let key = |p: Vec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut grid: FastMap<(i64, i64, i64), Vec<u32>> = FastMap::default();
    let (mut group, mut first) = (Vec::with_capacity(points.len()), Vec::<u32>::new());
    for (i, &p) in points.iter().enumerate() {
        let (x, y, z) = key(p);
        let mut best: Option<(f32, u32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let near = (x.saturating_add(dx), y.saturating_add(dy), z.saturating_add(dz));
                    for &g in grid.get(&near).into_iter().flatten() {
                        let d = (points[first[g as usize] as usize] - p).length();
                        if d <= cell && best.is_none_or(|(b, _)| d < b) {
                            best = Some((d, g));
                        }
                    }
                }
            }
        }
        let g = match best {
            Some((_, g)) => g,
            None => {
                let g = first.len() as u32;
                first.push(i as u32);
                grid.entry((x, y, z)).or_default().push(g);
                g
            }
        };
        group.push(g);
    }
    (group, first)
}

/// The paint map's texels as RGBA8, along with the loaded handle for reimport detection.
fn paint_texels(db: &mut AssetDatabase, map: &str) -> Result<(Arc<Texture>, Texture), String> {
    let handle = db.load_texture(map).ok_or("the paint map cannot be loaded")?;
    let mut texture = (*handle).clone();
    if texture.format != TextureFormat::Rgba8 {
        zengine_assets::import::decode_compressed(&mut texture);
    }
    let needed = (texture.width.max(0) as usize) * (texture.height.max(0) as usize) * 4;
    if texture.format != TextureFormat::Rgba8 || needed == 0 || texture.rgba.len() < needed {
        return Err("the paint map has no pixels to read (import it with compression None)".into());
    }
    Ok((handle, texture))
}

/// Red pins, green simulates, anything else is left to the bones. Coordinates wrap.
fn painted(texture: &Texture, uv: Vec2) -> Paint {
    let (w, h) = (texture.width as usize, texture.height as usize);
    let at = |t: f32, size: usize| ((t.rem_euclid(1.0) * size as f32) as usize).min(size - 1);
    let i = (at(uv.y, h) * w + at(uv.x, w)) * 4;
    let (r, g, b) = (texture.rgba[i], texture.rgba[i + 1], texture.rgba[i + 2]);
    match (r >= 128, g >= 128, b >= 128) {
        (true, false, false) => Paint::Fixed,
        (false, true, false) => Paint::Move,
        _ => Paint::Out,
    }
}

/// Applies editor `paint_mask` overrides on top of the base paint classification.
fn apply_paint_mask_overrides(cloth: &Cloth, out: &mut [Paint]) {
    for (v, &state) in cloth.paint_mask.iter().enumerate().take(out.len()) {
        match state {
            CLOTH_PAINT_FIXED => out[v] = Paint::Fixed,
            CLOTH_PAINT_MOVE => out[v] = Paint::Move,
            CLOTH_PAINT_OUT => out[v] = Paint::Out,
            _ => {}
        }
    }
}

/// World-space vertex matrix of `part` for vertex `v` in its current scene pose.
fn vertex_world(scene: &Scene, part: &Skinned, palette: &[Mat4], v: usize) -> Mat4 {
    if part.is_skinned { skin_matrix(&part.mesh, palette, v) } else { scene.local_to_world(part.owner) }
}

/// What each vertex of every part is, part after part: from the paint map (also returning its asset ref and handle),
/// else the fixed bones, else the pinned top of all of them, with `cloth.paint_mask` overrides overlaid.
fn paint(
    db: &mut AssetDatabase,
    scene: &Scene,
    cloth: &Cloth,
    parts: &[Skinned],
) -> Result<(Vec<Paint>, PaintMap), String> {
    let (mut out, map_handle) = if !cloth.paint_map.is_empty() {
        let (handle, texture) = paint_texels(db, &cloth.paint_map)?;
        let list = parts.iter().flat_map(|p| &p.mesh.vertices).map(|v| painted(&texture, v.uv)).collect();
        (list, Some((cloth.paint_map.clone(), handle)))
    } else {
        let pinned: FastSet<ObjectId> = cloth.fixed_bones.iter().copied().filter(|&b| b != 0).collect();
        if !pinned.is_empty() {
            let mut out = Vec::new();
            for part in parts {
                if !part.is_skinned {
                    out.resize(out.len() + part.mesh.vertices.len(), Paint::Move);
                    continue;
                }
                let joints: Vec<bool> = part.bones.iter().map(|b| b.is_some_and(|b| pinned.contains(&b))).collect();
                out.extend((0..part.mesh.vertices.len()).map(|v| {
                    let s = &part.mesh.skin[v];
                    let share: f32 = s
                        .joints
                        .iter()
                        .zip(&s.weights)
                        .filter(|&(&j, _)| joints.get(j as usize) == Some(&true))
                        .map(|(_, &w)| w)
                        .sum();
                    if share >= 0.5 { Paint::Fixed } else { Paint::Move }
                }));
            }
            (out, None)
        } else {
            // The top of the meshes as they stand now.
            let mut palette = Vec::new();
            let mut heights = Vec::new();
            for part in parts {
                let mesh = &part.mesh;
                if part.is_skinned {
                    bone_palette(scene, mesh, &part.bones, &mut palette);
                }
                heights.extend(
                    (0..mesh.vertices.len())
                        .map(|v| vertex_world(scene, part, &palette, v).transform_point(mesh.vertices[v].position).y),
                );
            }
            let (low, high) = heights.iter().fold((f32::MAX, f32::MIN), |(l, h), &y| (l.min(y), h.max(y)));
            let share = cloth.pin_height.clamp(0.0, 1.0);
            let line = high - (high - low) * share - (high - low) * 1e-4;
            let list =
                heights.iter().map(|&y| if share > 0.0 && y >= line { Paint::Fixed } else { Paint::Move }).collect();
            (list, None)
        }
    };
    if !cloth.paint_mask.is_empty() {
        apply_paint_mask_overrides(cloth, &mut out);
    }
    Ok((out, map_handle))
}

/// The particle graph of a welded mesh, ordered from the pinned groups outwards along its edges: for each particle
/// its group, the particle before it, the pinned one it came from and its distance from it. Groups left to the bones
/// and parts of the mesh with nothing pinned get no particle.
struct Order {
    group: Vec<u32>,
    parent: Vec<u32>,
    anchor: Vec<u32>,
    distance: Vec<f32>,
}

fn order(paint: &[Paint], at: &[Vec3], neighbours: &[Vec<u32>]) -> Order {
    #[derive(PartialEq)]
    struct Key(f32);
    impl Eq for Key {}
    impl PartialOrd for Key {
        fn partial_cmp(&self, other: &Key) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Key {
        fn cmp(&self, other: &Key) -> std::cmp::Ordering {
            self.0.total_cmp(&other.0)
        }
    }
    let n = paint.len();
    let mut best = vec![f32::INFINITY; n];
    let mut from = vec![NONE; n];
    let mut particle = vec![NONE; n];
    let mut heap = BinaryHeap::new();
    for g in 0..n {
        if paint[g] == Paint::Fixed {
            best[g] = 0.0;
            heap.push(Reverse((Key(0.0), g as u32)));
        }
    }
    let mut out = Order { group: Vec::new(), parent: Vec::new(), anchor: Vec::new(), distance: Vec::new() };
    while let Some(Reverse((Key(d), g))) = heap.pop() {
        let g = g as usize;
        if particle[g] != NONE || d > best[g] {
            continue;
        }
        let index = out.group.len() as u32;
        particle[g] = index;
        let parent = if from[g] == NONE { NONE } else { particle[from[g] as usize] };
        out.group.push(g as u32);
        out.parent.push(parent);
        out.anchor.push(match parent {
            NONE => NONE,
            // The parent is pinned, or knows the pinned particle it came from.
            p if out.anchor[p as usize] == NONE => p,
            p => out.anchor[p as usize],
        });
        out.distance.push(d);
        for &next in &neighbours[g] {
            let next = next as usize;
            let through = d + (at[next] - at[g]).length();
            if paint[next] == Paint::Move && through < best[next] {
                best[next] = through;
                from[next] = g as u32;
                heap.push(Reverse((Key(through), next as u32)));
            }
        }
    }
    out
}

/// The particles nearest to `at`, at most [`NEAR`] with their distances, walking both ways from it through
/// `sorted`: all particles by their X.
fn nearest(sorted: &[(Vec3, u32)], at: Vec3, out: &mut Vec<(f32, u32)>) {
    out.clear();
    let middle = sorted.partition_point(|(p, _)| p.x < at.x);
    let (mut down, mut up) = (middle, middle);
    loop {
        // The side whose next one is closer along X.
        let below = down.checked_sub(1).map(|i| (at.x - sorted[i].0.x, i));
        let above = sorted.get(up).map(|(p, _)| (p.x - at.x, up));
        let Some((gap, i)) = below.into_iter().chain(above).min_by(|a, b| a.0.total_cmp(&b.0)) else { return };
        if out.len() == NEAR && gap > out[NEAR - 1].0 {
            return;
        }
        if i < middle {
            down = i;
        } else {
            up = i + 1;
        }
        let distance = (sorted[i].0 - at).length();
        let place = out.partition_point(|&(d, _)| d <= distance);
        out.insert(place, (distance, sorted[i].1));
        out.truncate(NEAR);
    }
}

/// Weights by distance that sum to one: closer particles count far more, a vertex on a particle follows it alone.
fn weighted(near: &[(f32, u32)]) -> impl Iterator<Item = (u32, f32)> {
    let share = |d: f32| 1.0 / (d * d + SEAM * SEAM);
    let total: f32 = near.iter().map(|&(d, _)| share(d)).sum();
    near.iter().map(move |&(d, q)| (q, share(d) / total))
}

/// The name of the object a component is on.
fn name_of(scene: &Scene, object: ObjectId) -> &str {
    scene.get(object).map_or("", |g| g.name.as_str())
}

/// The SkinnedMeshRenderer or MeshRenderer components the cloth drives: that of `renderer` (or of the cloth's own
/// object) and those of the additional ones, each once. Returns `(component, is_skinned)`.
fn renderers(scene: &Scene, owner: ObjectId, cloth: &Cloth) -> Result<Vec<(ObjectId, bool)>, String> {
    let find = |object: ObjectId| {
        scene
            .find_component::<SkinnedMeshRenderer>(object)
            .map(|c| (c, true))
            .or_else(|| scene.find_component::<MeshRenderer>(object).map(|c| (c, false)))
    };
    let alive = |&object: &ObjectId| object != 0 && scene.is_alive(object);
    let missing = "no SkinnedMeshRenderer or MeshRenderer to simulate (set the renderer)";
    let first = if cloth.renderer != 0 { cloth.renderer } else { owner };
    let mut out: Vec<(ObjectId, bool)> = Some(first).filter(alive).and_then(find).into_iter().collect();
    // The cloth's own object may hold only the cloth of a garment whose parts are all listed.
    if out.is_empty() && (cloth.renderer != 0 || cloth.additional_renderers.is_empty()) {
        return Err(missing.into());
    }
    for &object in cloth.additional_renderers.iter().filter(|o| alive(o)) {
        let component = find(object)
            .ok_or_else(|| format!("'{}' has no SkinnedMeshRenderer or MeshRenderer", name_of(scene, object)))?;
        if !out.contains(&component) {
            out.push(component);
        }
    }
    if out.is_empty() { Err(missing.into()) } else { Ok(out) }
}

/// What the renderer `component` draws.
fn skinned(
    db: &mut AssetDatabase,
    scene: &Scene,
    (component, is_skinned): (ObjectId, bool),
) -> Result<Skinned, String> {
    let owner = scene.component_owner(component).unwrap_or(0);
    let name = || name_of(scene, owner);
    if is_skinned {
        let renderer = scene.get_as::<SkinnedMeshRenderer>(component).ok_or("no SkinnedMeshRenderer")?;
        let mesh = db.load_mesh(&renderer.mesh).ok_or_else(|| format!("the mesh of '{}' cannot be loaded", name()))?;
        if mesh.skin.len() != mesh.vertices.len() || mesh.bind_poses.is_empty() || mesh.vertices.is_empty() {
            return Err(format!("the mesh of '{}' has no skin", name()));
        }
        Ok(Skinned {
            renderer: component,
            owner,
            is_skinned: true,
            mesh_ref: renderer.mesh.clone(),
            bones: renderer.bone_objects(scene),
            mesh,
        })
    } else {
        let renderer = scene.get_as::<MeshRenderer>(component).ok_or("no MeshRenderer")?;
        let mesh = db.load_mesh(&renderer.mesh).ok_or_else(|| format!("the mesh of '{}' cannot be loaded", name()))?;
        if mesh.vertices.is_empty() {
            return Err(format!("the mesh of '{}' has no vertices", name()));
        }
        Ok(Skinned {
            renderer: component,
            owner,
            is_skinned: false,
            mesh_ref: renderer.mesh.clone(),
            bones: Vec::new(),
            mesh,
        })
    }
}

/// How the mesh space of `part` maps into that of `first`, from shared bone bind poses or relative world
/// transforms: None inside where they are one space. Outer None: skinned parts have no bone in common.
fn space_of(scene: &Scene, first: &Skinned, part: &Skinned) -> Option<Option<(Mat4, Mat4)>> {
    let into = if first.is_skinned && part.is_skinned {
        part.bones.iter().zip(&part.mesh.bind_poses).find_map(|(&bone, &bind)| {
            let other = first.bones.iter().zip(&first.mesh.bind_poses).find(|&(&o, _)| bone.is_some() && o == bone)?;
            Some(bind * other.1.inverse())
        })?
    } else {
        scene.local_to_world(part.owner) * scene.local_to_world(first.owner).inverse()
    };
    let identity = Mat4::IDENTITY;
    let same = into.m.iter().flatten().zip(identity.m.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-4);
    Some((!same).then(|| (into, into.inverse())))
}

/// The particles of the renderers' meshes; an error says what is missing.
pub(crate) fn build(
    db: &mut AssetDatabase,
    scene: &Scene,
    owner: ObjectId,
    cloth: &Cloth,
) -> Result<(MeshRig, Topology), String> {
    let parts = renderers(scene, owner, cloth)?
        .into_iter()
        .map(|component| skinned(db, scene, component))
        .collect::<Result<Vec<_>, _>>()?;
    let mut spaces = vec![None];
    for part in &parts[1..] {
        let space = space_of(scene, &parts[0], part).ok_or_else(|| {
            let object = scene.component_owner(part.renderer).unwrap_or(0);
            format!("'{}' has no bone in common with the first renderer", name_of(scene, object))
        })?;
        spaces.push(space);
    }
    let (vertex_paint, paint_map) = paint(db, scene, cloth, &parts)?;

    // The vertices of all parts one after another: where each part's begin, and where each vertex is in the first
    // part's mesh space.
    let mut starts = Vec::with_capacity(parts.len());
    let mut points = Vec::with_capacity(vertex_paint.len());
    for (part, space) in parts.iter().zip(&spaces) {
        starts.push(points.len());
        points.extend(part.mesh.vertices.iter().map(|v| match space {
            Some((into, _)) => into.transform_point(v.position),
            None => v.position,
        }));
    }
    // Which part a vertex of that list is of, and its index there.
    let source = |v: u32| {
        let k = starts.partition_point(|&s| s <= v as usize) - 1;
        (k as u32, v - starts[k] as u32)
    };

    // Groups of vertices that share a particle, their paint and the meshes' edges between them.
    let (group_of, first) = weld(&points, cloth.reduction.max(0.0));
    let mut group_paint = vec![Paint::Out; first.len()];
    for (v, &g) in group_of.iter().enumerate() {
        group_paint[g as usize] = group_paint[g as usize].max(vertex_paint[v]);
    }
    let at: Vec<Vec3> = first.iter().map(|&v| points[v as usize]).collect();
    let mut seen = FastSet::default();
    let mut faces: Vec<[u32; 3]> = Vec::new();
    // The faces the first part brought, which come first.
    let mut main_faces = 0;
    for (k, (part, &start)) in parts.iter().zip(&starts).enumerate() {
        let own = &group_of[start..start + part.mesh.vertices.len()];
        faces.extend(
            part.mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|t| t.iter().all(|&i| (i as usize) < own.len()))
                .map(|t| t.map(|i| own[i as usize]))
                .filter(|&[a, b, c]| {
                    let mut key = [a, b, c];
                    key.sort_unstable();
                    a != b && b != c && a != c && seen.insert(key)
                }),
        );
        if k == 0 {
            main_faces = faces.len();
        }
    }
    let mut neighbours = vec![Vec::new(); first.len()];
    let mut edges = FastSet::default();
    for t in &faces {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if edges.insert((a.min(b), a.max(b))) {
                neighbours[a as usize].push(b);
                neighbours[b as usize].push(a);
            }
        }
    }

    // A wholly unpinned soft body has no tether tree. All vertices have equal mass.
    // build_rig validates that every moving component really encloses a volume.
    let free = cloth.volume_stiffness > 0.0 && !group_paint.contains(&Paint::Fixed);
    let order = if free {
        let group: Vec<_> =
            (0..group_paint.len()).filter(|&i| group_paint[i] == Paint::Move).map(|i| i as u32).collect();
        let n = group.len();
        Order { group, parent: vec![NONE; n], anchor: vec![NONE; n], distance: vec![1.0; n] }
    } else {
        order(&group_paint, &at, &neighbours)
    };
    let count = order.group.len();
    if count == 0 || (!free && order.parent.iter().all(|&p| p == NONE)) {
        return Err(if group_paint.contains(&Paint::Fixed) {
            "nothing to simulate: no moving vertex is joined to a pinned one".into()
        } else {
            "no vertex is pinned: set a paint map, fixed bones or a pin height".into()
        });
    }
    if count > MAX_DEFORMER_NODES {
        return Err(format!("{count} particles are more than {MAX_DEFORMER_NODES}: raise the reduction"));
    }
    let mut particle_of_group = vec![NONE; first.len()];
    for (p, &g) in order.group.iter().enumerate() {
        particle_of_group[g as usize] = p as u32;
    }

    let mut t = Topology::default();
    let longest = order.distance.iter().copied().fold(0.0, f32::max).max(1e-6);
    for p in 0..count {
        let pinned = !free && order.parent[p] == NONE;
        t.attributes.push(if pinned { Attribute::Fixed } else { Attribute::Move });
        t.depths.push(if pinned { 0.0 } else { order.distance[p] / longest });
    }
    t.parents.clone_from(&order.parent);
    t.anchors.clone_from(&order.anchor);
    let moving = |p: u32| t.attributes[p as usize] == Attribute::Move;
    // Triangles with all corners simulated, and for each edge the corners facing it.
    let simulated = |faces: &[[u32; 3]]| -> Vec<[u32; 3]> {
        faces
            .iter()
            .map(|f| f.map(|g| particle_of_group[g as usize]))
            .filter(|f| f.iter().all(|&p| p != NONE))
            .collect()
    };
    let mut triangles = simulated(&faces[..main_faces]);
    let main_triangles = triangles.len();
    triangles.extend(simulated(&faces[main_faces..]));
    let mut facing: FastMap<(u32, u32), Vec<u32>> = FastMap::default();
    let mut edge_order = Vec::new();
    for (i, f) in triangles.iter().enumerate() {
        for (a, b, c) in [(f[0], f[1], f[2]), (f[1], f[2], f[0]), (f[2], f[0], f[1])] {
            let key = (a.min(b), a.max(b));
            let list = facing.entry(key).or_default();
            if list.is_empty() {
                edge_order.push(key);
            }
            // An edge bends between two triangles: another part lying on the first one's surface adds none to an
            // edge that has them.
            if i < main_triangles || list.len() < 2 {
                list.push(c);
            }
        }
    }
    let mut particle_links = vec![Vec::new(); count];
    for &(a, b) in &edge_order {
        particle_links[a as usize].push(b);
        particle_links[b as usize].push(a);
        if moving(a) || moving(b) {
            t.links.push(Link { a, b, kind: LinkKind::Structural });
        }
        if let [c, d] = facing[&(a, b)][..] {
            let corners = [c, d, a, b];
            let [p, q, r, s] = corners.map(|p| at[order.group[p as usize] as usize]);
            if c != d
                && corners.iter().any(|&p| moving(p))
                && let Some(rest) = fold_angle(p, q, r, s)
            {
                t.bends.push(Bend { corners, rest });
            }
        }
    }
    t.edges = t.links.iter().map(|l| [l.a, l.b]).collect();
    t.triangles.clone_from(&triangles);

    // Each particle's vertex and where it is.
    let vertices: Vec<u32> = order.group.iter().map(|&g| first[g as usize]).collect();
    let sources: Vec<(u32, u32)> = vertices.iter().map(|&v| source(v)).collect();
    let mut sorted: Vec<(Vec3, u32)> =
        vertices.iter().enumerate().map(|(p, &v)| (points[v as usize], p as u32)).collect();
    sorted.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));

    // Binds each part. A vertex follows its particle, with a coarser cloth also the particles linked to it. Where a
    // garment is several meshes, a piece that no pinned vertex reaches (a button, a thread) rides on the particles
    // nearest to it, so it does not stay behind on the bones.
    let mut near: Vec<(f32, u32)> = Vec::new();
    let mut rig_parts = Vec::with_capacity(parts.len());
    let several = parts.len() > 1;
    let particle_weights: Vec<_> = sources.iter().map(|&(k, v)| bone_weights(&parts[k as usize], v as usize)).collect();
    // The particles' normals in the first part's mesh space, for the heights over them.
    let particle_normals: Vec<Vec3> = sources
        .iter()
        .map(|&(k, v)| {
            let normal = parts[k as usize].mesh.vertices[v as usize].normal;
            spaces[k as usize].map_or(normal, |(into, _)| into.transform_dir(normal)).normalize()
        })
        .collect();
    let rot_nodes = if cloth.reduction > SEAM && count * 4 <= MAX_DEFORMER_NODES { count * 3 } else { 0 };
    let lifts = if rot_nodes == 0 && several && count * 2 <= MAX_DEFORMER_NODES { count } else { 0 };
    let extra = rot_nodes + lifts;
    let particle_bases: Vec<[Vec3; 3]> = particle_normals.iter().map(|&n| orthonormal_frame(n)).collect();
    for (k, (part, space)) in parts.into_iter().zip(spaces).enumerate() {
        let (mut of, mut node, mut weight) = (Vec::new(), Vec::new(), Vec::new());
        let mut own: Vec<Own> = Vec::new();
        let bind_vertex = |local: usize, near: &mut Vec<(f32, u32)>| -> (bool, Vec<Follow>) {
            let v = starts[k] + local;
            let p = particle_of_group[group_of[v] as usize];
            near.clear();
            if p != NONE {
                if cloth.reduction > SEAM {
                    for &q in std::iter::once(&p).chain(&particle_links[p as usize]) {
                        near.push(((points[vertices[q as usize] as usize] - points[v]).length(), q));
                    }
                    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                    near.truncate(NEAR);
                } else {
                    near.push((0.0, p));
                }
            } else if several && vertex_paint[v] == Paint::Move {
                nearest(&sorted, points[v], near);
            }
            if near.is_empty() {
                return (false, Vec::new());
            }
            let layered = k > 0 || p == NONE;
            let follows: Vec<Follow> = weighted(near)
                .map(|(q, weight)| {
                    let over = points[v] - points[vertices[q as usize] as usize];
                    let offset = if layered || rot_nodes > 0 {
                        particle_bases[q as usize].map(|axis| over.dot(axis))
                    } else {
                        [0.0; 3]
                    };
                    let height = if layered { offset[2] } else { 0.0 };
                    Follow { particle: q, weight, height, offset }
                })
                .collect();
            let wants_own = layered && near.iter().any(|&(_, q)| moving(q)) && {
                let mine = bone_weights(&part, local);
                let apart = weighted(near).map(|(q, w)| w * skin_difference(mine, particle_weights[q as usize]));
                apart.sum::<f32>() > OWN_SKIN
            };
            (wants_own, follows)
        };
        type VertexBind = (bool, Vec<Follow>);
        let n_verts = part.mesh.vertices.len();
        let bound: Vec<VertexBind> = if n_verts >= 512 && !cfg!(target_os = "emscripten") {
            const CHUNK: usize = 256;
            let num_chunks = n_verts.div_ceil(CHUNK);
            let slots: Vec<std::sync::Mutex<Vec<VertexBind>>> =
                (0..num_chunks).map(|_| std::sync::Mutex::new(Vec::new())).collect();
            zengine_platform::JobSystem::get().parallel_for(num_chunks, |c| {
                let begin = c * CHUNK;
                let end = (begin + CHUNK).min(n_verts);
                let mut local_near = Vec::new();
                let mut out = Vec::with_capacity(end - begin);
                for local in begin..end {
                    out.push(bind_vertex(local, &mut local_near));
                }
                *slots[c].lock().unwrap_or_else(|e| e.into_inner()) = out;
            });
            let mut all = Vec::with_capacity(n_verts);
            for slot in slots {
                all.extend(slot.into_inner().unwrap_or_else(|e| e.into_inner()));
            }
            all
        } else {
            (0..n_verts).map(|local| bind_vertex(local, &mut near)).collect()
        };
        for (local, (wants_own, follows)) in bound.into_iter().enumerate() {
            if follows.is_empty() {
                continue;
            }
            if wants_own && count + extra + own.len() < MAX_DEFORMER_NODES {
                of.push(local as i32);
                node.push((count + extra + own.len()) as i32);
                weight.push(1.0);
                own.push(Own { vertex: local as u32, follows });
                continue;
            }
            for follow in follows {
                of.push(local as i32);
                node.push(follow.particle as i32);
                weight.push(follow.weight);
                if rot_nodes > 0 {
                    for (a, &comp) in follow.offset.iter().enumerate() {
                        if comp.abs() > SEAM {
                            of.push(local as i32);
                            node.push((count + follow.particle as usize * 3 + a) as i32);
                            weight.push(follow.weight * comp);
                        }
                    }
                } else if lifts > 0 && follow.height.abs() > SEAM {
                    of.push(local as i32);
                    node.push((count + follow.particle as usize) as i32);
                    weight.push(follow.weight * follow.height);
                }
            }
        }
        let nodes = count + extra + own.len();
        let deformer = VertexDeformer::new(&part.mesh_ref, part.mesh.vertices.len(), nodes, &of, &node, &weight)
            .ok_or("the mesh cannot be bound")?;
        rig_parts.push(Part {
            skinned: part,
            space,
            deformer,
            rot_nodes,
            lifts,
            own,
            palette: Vec::new(),
            world: Mat4::IDENTITY,
            weights: Vec::new(),
            offsets: vec![0.0; nodes * 3],
            normal_offsets: vec![0.0; nodes * 3],
        });
    }

    let mut morphs: Vec<Vec<Morph>> = (0..count).map(|_| Vec::new()).collect();
    for (k, part) in rig_parts.iter().enumerate() {
        let node_of: FastMap<u32, usize> =
            sources.iter().enumerate().filter(|&(_, &(of, _))| of as usize == k).map(|(p, &(_, v))| (v, p)).collect();
        for (s, shape) in part.skinned.mesh.blend_shapes.iter().enumerate() {
            for (i, v) in shape.vertices.iter().enumerate() {
                if let Some(&p) = node_of.get(v) {
                    let normal = shape.normals.get(i).copied().unwrap_or(Vec3::ZERO);
                    morphs[p].push(Morph { shape: s as u32, position: shape.positions[i], normal });
                }
            }
        }
    }
    let rig = MeshRig {
        parts: rig_parts,
        paint_map,
        sources,
        morphs,
        fixed: t.attributes.iter().map(|&a| a == Attribute::Fixed).collect(),
        triangles,
        has_script_deformer: false,
        script_offsets: Vec::new(),
        skins: vec![Mat4::IDENTITY; count],
        rest: vec![(Vec3::ZERO, Vec3::ZERO); count],
        animated_normals: Vec::new(),
        simulated_normals: Vec::new(),
        shared: vec![(Vec3::ZERO, Vec3::ZERO); count],
        lifted: vec![Vec3::ZERO; count],
        moved: vec![Vec3::ZERO; count],
        turns: vec![Quat::IDENTITY; count],
        basis: if rot_nodes > 0 { particle_bases } else { Vec::new() },
        rot_axes: if rot_nodes > 0 { vec![[Vec3::ZERO; 3]; count] } else { Vec::new() },
    };
    Ok((rig, t))
}

/// Area weighted normals of the particles' surface.
pub(crate) fn surface_normals(triangles: &[[u32; 3]], at: &[Vec3], out: &mut Vec<Vec3>) {
    out.clear();
    out.resize(at.len(), Vec3::ZERO);
    for t in triangles {
        let [a, b, c] = t.map(|i| i as usize);
        let n = (at[b] - at[a]).cross(at[c] - at[a]);
        for i in [a, b, c] {
            out[i] += n;
        }
    }
}

/// Writes the offsets of node `i` into the flat lists a deformer takes.
fn set_node(offsets: &mut [f32], normals: &mut [f32], i: usize, offset: Vec3, turned: Vec3) {
    offsets[i * 3..i * 3 + 3].copy_from_slice(&[offset.x, offset.y, offset.z]);
    normals[i * 3..i * 3 + 3].copy_from_slice(&[turned.x, turned.y, turned.z]);
}

impl Rig for MeshRig {
    fn is_valid(&self, scene: &Scene, check_bones: bool) -> bool {
        self.parts.iter().all(|part| {
            let part = &part.skinned;
            if part.is_skinned {
                scene
                    .get_as::<SkinnedMeshRenderer>(part.renderer)
                    .is_some_and(|r| r.mesh == part.mesh_ref && (!check_bones || r.bones_match(scene, &part.bones)))
            } else {
                scene.get_as::<MeshRenderer>(part.renderer).is_some_and(|r| r.mesh == part.mesh_ref)
                    && scene.is_alive(part.owner)
            }
        })
    }

    fn is_current(&self, db: &mut AssetDatabase) -> bool {
        self.parts
            .iter()
            .all(|part| db.load_mesh(&part.skinned.mesh_ref).is_some_and(|m| Arc::ptr_eq(&m, &part.skinned.mesh)))
            && self
                .paint_map
                .as_ref()
                .is_none_or(|(guid, tex)| db.load_texture(guid).is_some_and(|t| Arc::ptr_eq(&t, tex)))
    }

    fn gather_scene(&mut self, scene: &Scene, _cloth: &SimCloth, _pose: &mut Pose) -> bool {
        let mut any_script = false;
        for part in &mut self.parts {
            part.weights.clear();
            if part.skinned.is_skinned {
                let Some(renderer) = scene.get_as::<SkinnedMeshRenderer>(part.skinned.renderer) else {
                    return false;
                };
                bone_palette(scene, &part.skinned.mesh, &part.skinned.bones, &mut part.palette);
                part.weights.extend_from_slice(&renderer.blend_shape_weights);
                if renderer.deformer_of(part.skinned.mesh.vertices.len()).is_some() {
                    any_script = true;
                }
            } else {
                let Some(renderer) = scene.get_as::<MeshRenderer>(part.skinned.renderer) else { return false };
                part.world = scene.local_to_world(part.skinned.owner);
                if renderer.deformer_of(part.skinned.mesh.vertices.len()).is_some() {
                    any_script = true;
                }
            }
        }
        self.has_script_deformer = any_script;
        if any_script {
            self.script_offsets.clear();
            self.script_offsets.reserve(self.sources.len());
            for &(k, v) in &self.sources {
                let part = &self.parts[k as usize];
                let nv = part.skinned.mesh.vertices.len();
                let off = if part.skinned.is_skinned {
                    scene
                        .get_as::<SkinnedMeshRenderer>(part.skinned.renderer)
                        .and_then(|r| r.deformer_of(nv))
                        .map_or((Vec3::ZERO, Vec3::ZERO), |d| d.offset_of(v as usize))
                } else {
                    scene
                        .get_as::<MeshRenderer>(part.skinned.renderer)
                        .and_then(|r| r.deformer_of(nv))
                        .map_or((Vec3::ZERO, Vec3::ZERO), |d| d.offset_of(v as usize))
                };
                self.script_offsets.push(off);
            }
        }
        true
    }

    fn build_pose(&mut self, _cloth: &SimCloth, pose: &mut Pose) -> bool {
        pose.positions.clear();
        pose.normals.clear();
        pose.axes.clear();
        pose.positions.reserve(self.sources.len());
        pose.normals.reserve(self.sources.len());
        for (p, &(k, v)) in self.sources.iter().enumerate() {
            let part = &self.parts[k as usize];
            let mesh = &part.skinned.mesh;
            let vertex = &mesh.vertices[v as usize];
            let (mut position, mut normal) = (vertex.position, vertex.normal);
            for m in &self.morphs[p] {
                let w = part.weights.get(m.shape as usize).copied().unwrap_or(0.0);
                position += m.position * w;
                normal += m.normal * w;
            }
            if self.has_script_deformer {
                let (moved, turned) = self.script_offsets[p];
                position += moved;
                normal += turned;
            }
            let skin = if part.skinned.is_skinned { skin_matrix(mesh, &part.palette, v as usize) } else { part.world };
            self.rest[p] = (position, normal);
            self.skins[p] = skin;
            pose.positions.push(skin.transform_point(position));
            pose.normals.push(skin.transform_dir(normal).normalize());
        }
        pose.positions.iter().all(|&p| finite(p))
    }

    fn compute_write(&mut self, cloth: &SimCloth, pose: &Pose, positions: &[Vec3]) {
        let blend = cloth.blend_weight.clamp(0.0, 1.0);
        surface_normals(&self.triangles, &pose.positions, &mut self.animated_normals);
        surface_normals(&self.triangles, positions, &mut self.simulated_normals);
        let has_basis = !self.basis.is_empty();
        for p in 0..self.sources.len() {
            let (mut offset, mut turned, mut moved) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
            let mut turn = Quat::IDENTITY;
            let mut back_mat = None;
            if !self.fixed[p] {
                let (rest, rest_normal) = self.rest[p];
                let back = self.skins[p].inverse();
                back_mat = Some(back);
                offset = (back.transform_point(positions[p]) - rest) * blend;
                moved = (positions[p] - pose.positions[p]) * blend;
                // The shading normal turns as the surface around the particle did.
                turn = from_to(self.animated_normals[p], self.simulated_normals[p]);
                let normal = back.transform_dir(turn.rotate(pose.normals[p])).normalize();
                if normal != Vec3::ZERO {
                    turned = (normal - rest_normal) * blend;
                }
                if !finite(offset) || !finite(turned) || !finite(moved) {
                    (offset, turned, moved) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
                }
            }
            // The turn of the unit normal: the rest one with blend shapes or a script's offsets need not be of length
            // one, and nothing may move while it does not turn.
            let space = self.parts[self.sources[p].0 as usize].space;
            let normal = self.rest[p].1;
            let unit = |v: Vec3| space.map_or(v, |(into, _)| into.transform_dir(v)).normalize();
            let lifted = unit(normal + turned) - unit(normal);
            if let Some((into, _)) = space {
                (offset, turned) = (into.transform_dir(offset), into.transform_dir(turned));
            }
            (self.shared[p], self.moved[p], self.turns[p]) = ((offset, turned), moved, turn);
            self.lifted[p] = lifted;
            if has_basis {
                let blended_turn = part_of(turn, blend);
                if let Some(back) = back_mat
                    && blended_turn != Quat::IDENTITY
                {
                    let skin = self.skins[p];
                    for (a, &b) in self.basis[p].iter().enumerate() {
                        let b_part = space.map_or(b, |(_, out)| out.transform_dir(b));
                        let r_part = back.transform_dir(blended_turn.rotate(skin.transform_dir(b_part)));
                        let r_root = space.map_or(r_part, |(into, _)| into.transform_dir(r_part)).normalize();
                        self.rot_axes[p][a] =
                            if r_root != Vec3::ZERO && finite(r_root) { r_root - b } else { Vec3::ZERO };
                    }
                } else {
                    self.rot_axes[p] = [Vec3::ZERO; 3];
                }
            }
        }
        for part in &mut self.parts {
            for (p, &(mut offset, mut turned)) in self.shared.iter().enumerate() {
                if let Some((_, out)) = part.space {
                    (offset, turned) = (out.transform_dir(offset), out.transform_dir(turned));
                }
                set_node(&mut part.offsets, &mut part.normal_offsets, p, offset, turned);
            }
            let count = self.shared.len();
            let into_part = |v: Vec3| part.space.map_or(v, |(_, out)| out.transform_dir(v));
            for (p, axes) in self.rot_axes.iter().enumerate().take(part.rot_nodes / 3) {
                for (a, &delta) in axes.iter().enumerate() {
                    let node = count + p * 3 + a;
                    set_node(&mut part.offsets, &mut part.normal_offsets, node, into_part(delta), Vec3::ZERO);
                }
            }
            for (p, &lifted) in self.lifted.iter().enumerate().take(part.lifts) {
                let node = count + part.rot_nodes + p;
                set_node(&mut part.offsets, &mut part.normal_offsets, node, into_part(lifted), Vec3::ZERO);
            }
            let mesh = &part.skinned.mesh;
            for (i, own) in part.own.iter().enumerate() {
                let (mut moved, mut lifted) = (Vec3::ZERO, Vec3::ZERO);
                for follow in &own.follows {
                    let q = follow.particle as usize;
                    moved += self.moved[q] * follow.weight;
                    if part.rot_nodes > 0 {
                        for (a, &delta) in self.rot_axes[q].iter().enumerate() {
                            lifted += delta * (follow.weight * follow.offset[a]);
                        }
                    } else {
                        lifted += self.lifted[q] * (follow.weight * follow.height);
                    }
                }
                let (mut offset, mut turned) = (Vec3::ZERO, Vec3::ZERO);
                if moved != Vec3::ZERO || lifted != Vec3::ZERO {
                    let skin = if part.skinned.is_skinned {
                        skin_matrix(mesh, &part.palette, own.vertex as usize)
                    } else {
                        part.world
                    };
                    let back = skin.inverse();
                    offset = back.transform_dir(moved) + into_part(lifted);
                    // The normal turns with the surface around the nearest particle.
                    let normal = mesh.vertices[own.vertex as usize].normal.normalize();
                    let turn = self.turns[own.follows[0].particle as usize];
                    let new = back.transform_dir(turn.rotate(skin.transform_dir(normal))).normalize();
                    if new != Vec3::ZERO {
                        turned = (new - normal) * blend;
                    }
                    if !finite(offset) || !finite(turned) {
                        (offset, turned) = (Vec3::ZERO, Vec3::ZERO);
                    }
                }
                let node = count + part.rot_nodes + part.lifts + i;
                set_node(&mut part.offsets, &mut part.normal_offsets, node, offset, turned);
            }
            part.deformer.set(0, &part.offsets, &part.normal_offsets);
        }
    }

    fn commit_write(&mut self, scene: &mut Scene, _cloth: &SimCloth, _pose: &Pose, _positions: &[Vec3]) {
        for part in &self.parts {
            let update_in_place = |slot: &mut Option<Box<zengine_scene::components::VertexDeformer>>| {
                if let Some(existing) = slot.as_deref_mut()
                    && existing.same_binding(&part.deformer)
                {
                    existing.copy_from(&part.deformer);
                } else {
                    *slot = Some(Box::new(part.deformer.clone()));
                }
            };
            if part.skinned.is_skinned {
                if let Some(renderer) = scene.get_as_mut::<SkinnedMeshRenderer>(part.skinned.renderer) {
                    update_in_place(&mut renderer.cloth_deformer);
                }
            } else if let Some(renderer) = scene.get_as_mut::<MeshRenderer>(part.skinned.renderer) {
                update_in_place(&mut renderer.cloth_deformer);
            }
        }
    }

    /// The renderers keep the last result between frames: the bones are read, never replaced.
    fn restore(&mut self, _scene: &mut Scene) {}

    fn release(&mut self, scene: &mut Scene) {
        for part in &self.parts {
            if part.skinned.is_skinned {
                if let Some(renderer) = scene.get_as_mut::<SkinnedMeshRenderer>(part.skinned.renderer)
                    && renderer.cloth_deformer.as_ref().is_some_and(|d| d.version() == part.deformer.version())
                {
                    renderer.cloth_deformer = None;
                }
            } else if let Some(renderer) = scene.get_as_mut::<MeshRenderer>(part.skinned.renderer)
                && renderer.cloth_deformer.as_ref().is_some_and(|d| d.version() == part.deformer.version())
            {
                renderer.cloth_deformer = None;
            }
        }
    }
}

/// World-space vertex and its current paint state ([`CLOTH_PAINT_FIXED`], [`CLOTH_PAINT_MOVE`] or [`CLOTH_PAINT_OUT`]).
#[derive(Clone, Copy, Debug)]
pub struct PaintVertex {
    pub position: Vec3,
    pub state: u8,
}

/// Evaluates world-space vertices, their current paint states, and global triangles of a mesh `Cloth` for editor tools.
pub fn inspect_paint(
    db: &mut AssetDatabase,
    scene: &Scene,
    owner: ObjectId,
    cloth: &Cloth,
) -> Option<(Vec<PaintVertex>, Vec<[u32; 3]>)> {
    let parts = renderers(scene, owner, cloth)
        .ok()?
        .into_iter()
        .map(|component| skinned(db, scene, component))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let (vertex_paint, _) = paint(db, scene, cloth, &parts).ok()?;
    let mut palette = Vec::new();
    let mut vertices = Vec::with_capacity(vertex_paint.len());
    let mut triangles = Vec::new();
    let mut offset = 0usize;
    for part in &parts {
        if part.is_skinned {
            bone_palette(scene, &part.mesh, &part.bones, &mut palette);
        }
        let n = part.mesh.vertices.len();
        for v in 0..n {
            let p = vertex_world(scene, part, &palette, v).transform_point(part.mesh.vertices[v].position);
            let state = match vertex_paint[offset + v] {
                Paint::Fixed => CLOTH_PAINT_FIXED,
                Paint::Move => CLOTH_PAINT_MOVE,
                Paint::Out => CLOTH_PAINT_OUT,
            };
            vertices.push(PaintVertex { position: p, state });
        }
        let base = offset as u32;
        for tri in part.mesh.indices.as_chunks::<3>().0 {
            if tri.iter().all(|&i| (i as usize) < n) {
                triangles.push([base + tri[0], base + tri[1], base + tri[2]]);
            }
        }
        offset += n;
    }
    Some((vertices, triangles))
}

/// Paints [`Cloth::paint_mask`] within world-space `radius` of `center` with `value` (`CLOTH_PAINT_*`). Returns true if
/// any vertex mask entry changed.
pub fn apply_paint_brush(
    db: &mut AssetDatabase,
    scene: &Scene,
    owner: ObjectId,
    cloth: &mut Cloth,
    center: Vec3,
    radius: f32,
    value: u8,
) -> bool {
    let Some((vertices, _)) = inspect_paint(db, scene, owner, cloth) else { return false };
    let r = radius.max(1e-4);
    let r2 = r * r;
    if cloth.paint_mask.len() < vertices.len() {
        cloth.paint_mask.resize(vertices.len(), CLOTH_PAINT_NONE);
    }
    cloth.paint_mask.truncate(vertices.len());
    let value = value.min(CLOTH_PAINT_OUT);
    let mut changed = false;
    for (i, v) in vertices.iter().enumerate() {
        if (v.position - center).dot(v.position - center) <= r2 && cloth.paint_mask[i] != value {
            cloth.paint_mask[i] = value;
            changed = true;
        }
    }
    if changed && cloth.paint_mask.iter().all(|&s| s == CLOTH_PAINT_NONE) {
        cloth.paint_mask.clear();
    }
    changed
}
