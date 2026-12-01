//! Mesh cloth: particles on a welded (and optionally coarser) copy of a skinned mesh. The animated pose is the
//! skinned mesh with its blend shapes and the script's deformer; the simulated one goes back to the renderer as its
//! cloth deformer, which adds to them before the bones move the vertices, so each particle's offset is taken back
//! through the particle's own skin matrix.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Mesh, Texture, TextureFormat};
use zengine_core::{FastMap, FastSet, Json, ObjectId};
use zengine_math::{Mat4, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Cloth, MAX_DEFORMER_NODES, SkinnedMeshRenderer, VertexDeformer};

use crate::math::{finite, from_to};
use crate::solver::{Attribute, Bend, Link, LinkKind, NONE, Pose, Topology, fold_angle};
use crate::system::Rig;

/// Vertices closer than this are one particle even without `reduction`: the seams of UVs and hard edges.
const SEAM: f32 = 1e-5;
/// Joints a skinned draw reads.
const MAX_JOINTS: usize = 256;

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

#[derive(Debug)]
pub(crate) struct MeshRig {
    /// The SkinnedMeshRenderer, and what it drew when the rig was built.
    renderer: ObjectId,
    mesh_ref: String,
    bone_list: Json,
    mesh: Arc<Mesh>,
    bones: Vec<Option<ObjectId>>,
    /// Per particle: the mesh vertex it stands for, and that vertex's blend shapes.
    vertices: Vec<u32>,
    morphs: Vec<Vec<Morph>>,
    fixed: Vec<bool>,
    triangles: Vec<[u32; 3]>,
    /// Bound to the mesh; every frame a copy with this frame's offsets goes to the renderer.
    deformer: VertexDeformer,
    // ---- this frame
    palette: Vec<Mat4>,
    skins: Vec<Mat4>,
    /// Position and normal in mesh space after the blend shapes and the script's deformer; the normal as the renderer
    /// sums it up, not normalized.
    rest: Vec<(Vec3, Vec3)>,
    animated_normals: Vec<Vec3>,
    simulated_normals: Vec<Vec3>,
    offsets: Vec<f32>,
    normal_offsets: Vec<f32>,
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

/// Groups vertices closer than `distance`: the group of each vertex and the first vertex of each group.
fn weld(mesh: &Mesh, distance: f32) -> (Vec<u32>, Vec<u32>) {
    let cell = distance.max(SEAM);
    let key = |p: Vec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut grid: FastMap<(i64, i64, i64), Vec<u32>> = FastMap::default();
    let (mut group, mut first) = (Vec::with_capacity(mesh.vertices.len()), Vec::<u32>::new());
    for (i, v) in mesh.vertices.iter().enumerate() {
        let p = v.position;
        let (x, y, z) = key(p);
        let mut best: Option<(f32, u32)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let near = (x.saturating_add(dx), y.saturating_add(dy), z.saturating_add(dz));
                    for &g in grid.get(&near).into_iter().flatten() {
                        let d = (mesh.vertices[first[g as usize] as usize].position - p).length();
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

/// The paint map's texels as RGBA8.
fn paint_texels(db: &mut AssetDatabase, map: &str) -> Result<Texture, String> {
    let texture = db.load_texture(map).ok_or("the paint map cannot be loaded")?;
    let mut texture = (*texture).clone();
    if matches!(texture.format, TextureFormat::Bc1 | TextureFormat::Bc3) {
        zengine_assets::import::decode_bc(&mut texture);
    }
    let needed = (texture.width.max(0) as usize) * (texture.height.max(0) as usize) * 4;
    if texture.format != TextureFormat::Rgba8 || needed == 0 || texture.rgba.len() < needed {
        return Err("the paint map has no pixels to read (import it with compression None)".into());
    }
    Ok(texture)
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

/// What each vertex is: from the paint map, else the fixed bones, else the pinned top of the mesh.
fn paint(
    db: &mut AssetDatabase,
    scene: &Scene,
    cloth: &Cloth,
    mesh: &Mesh,
    bones: &[Option<ObjectId>],
) -> Result<Vec<Paint>, String> {
    let count = mesh.vertices.len();
    if !cloth.paint_map.is_empty() {
        let texture = paint_texels(db, &cloth.paint_map)?;
        return Ok(mesh.vertices.iter().map(|v| painted(&texture, v.uv)).collect());
    }
    let pinned: FastSet<ObjectId> = cloth.fixed_bones.iter().copied().filter(|&b| b != 0).collect();
    if !pinned.is_empty() {
        let joints: Vec<bool> = bones.iter().map(|b| b.is_some_and(|b| pinned.contains(&b))).collect();
        return Ok((0..count)
            .map(|v| {
                let s = &mesh.skin[v];
                let share: f32 = s
                    .joints
                    .iter()
                    .zip(&s.weights)
                    .filter(|&(&j, _)| joints.get(j as usize) == Some(&true))
                    .map(|(_, &w)| w)
                    .sum();
                if share >= 0.5 { Paint::Fixed } else { Paint::Move }
            })
            .collect());
    }
    // The top of the mesh as it stands now.
    let mut palette = Vec::new();
    bone_palette(scene, mesh, bones, &mut palette);
    let heights: Vec<f32> =
        (0..count).map(|v| skin_matrix(mesh, &palette, v).transform_point(mesh.vertices[v].position).y).collect();
    let (low, high) = heights.iter().fold((f32::MAX, f32::MIN), |(l, h), &y| (l.min(y), h.max(y)));
    let share = cloth.pin_height.clamp(0.0, 1.0);
    let line = high - (high - low) * share - (high - low) * 1e-4;
    Ok(heights.iter().map(|&y| if share > 0.0 && y >= line { Paint::Fixed } else { Paint::Move }).collect())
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

/// The vertex deformer that moves each vertex by its particle, or with a coarser cloth by the particles around it.
fn bind(
    mesh_ref: &str,
    mesh: &Mesh,
    reduction: f32,
    particle_of: &[u32],
    vertices: &[u32],
    links: &[Vec<u32>],
) -> Option<VertexDeformer> {
    let (mut of, mut node, mut weight) = (Vec::new(), Vec::new(), Vec::new());
    let mut near: Vec<(f32, u32)> = Vec::new();
    for (v, &p) in particle_of.iter().enumerate() {
        if p == NONE {
            continue;
        }
        near.clear();
        near.push((0.0, p));
        if reduction > SEAM {
            near.clear();
            let at = mesh.vertices[v].position;
            for &q in std::iter::once(&p).chain(&links[p as usize]) {
                let d = (mesh.vertices[vertices[q as usize] as usize].position - at).length();
                near.push((d, q));
            }
            near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            near.truncate(4);
        }
        // Closer particles count far more: a vertex on a particle follows it alone.
        let share = |d: f32| 1.0 / (d * d + SEAM * SEAM);
        let total: f32 = near.iter().map(|&(d, _)| share(d)).sum();
        for &(d, q) in &near {
            of.push(v as i32);
            node.push(q as i32);
            weight.push(share(d) / total);
        }
    }
    VertexDeformer::new(mesh_ref, mesh.vertices.len(), vertices.len(), &of, &node, &weight)
}

/// The particles of the renderer's mesh; an error says what is missing.
pub(crate) fn build(
    db: &mut AssetDatabase,
    scene: &Scene,
    owner: ObjectId,
    cloth: &Cloth,
) -> Result<(MeshRig, Topology), String> {
    let object = if cloth.renderer != 0 { cloth.renderer } else { owner };
    let component = scene
        .is_alive(object)
        .then(|| scene.find_component::<SkinnedMeshRenderer>(object))
        .flatten()
        .ok_or("no SkinnedMeshRenderer to simulate (set the renderer)")?;
    let renderer = scene.get_as::<SkinnedMeshRenderer>(component).ok_or("no SkinnedMeshRenderer")?;
    let mesh = db.load_mesh(&renderer.mesh).ok_or("the renderer's mesh cannot be loaded")?;
    if mesh.skin.len() != mesh.vertices.len() || mesh.bind_poses.is_empty() || mesh.vertices.is_empty() {
        return Err("the renderer's mesh has no skin".into());
    }
    let bones = renderer.bone_objects(scene);
    let vertex_paint = paint(db, scene, cloth, &mesh, &bones)?;

    // Groups of vertices that share a particle, their paint and the mesh's edges between them.
    let (group_of, first) = weld(&mesh, cloth.reduction.max(0.0));
    let mut group_paint = vec![Paint::Out; first.len()];
    for (v, &g) in group_of.iter().enumerate() {
        group_paint[g as usize] = group_paint[g as usize].max(vertex_paint[v]);
    }
    let at: Vec<Vec3> = first.iter().map(|&v| mesh.vertices[v as usize].position).collect();
    let mut seen = FastSet::default();
    let faces: Vec<[u32; 3]> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| t.iter().all(|&i| (i as usize) < group_of.len()))
        .map(|t| t.map(|i| group_of[i as usize]))
        .filter(|&[a, b, c]| {
            let mut key = [a, b, c];
            key.sort_unstable();
            a != b && b != c && a != c && seen.insert(key)
        })
        .collect();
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

    let order = order(&group_paint, &at, &neighbours);
    let count = order.group.len();
    if order.parent.iter().all(|&p| p == NONE) {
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
        let pinned = order.parent[p] == NONE;
        t.attributes.push(if pinned { Attribute::Fixed } else { Attribute::Move });
        t.depths.push(if pinned { 0.0 } else { order.distance[p] / longest });
    }
    t.parents.clone_from(&order.parent);
    t.anchors.clone_from(&order.anchor);
    let moving = |p: u32| t.attributes[p as usize] == Attribute::Move;
    // Triangles with all corners simulated, and for each edge the corners facing it.
    let triangles: Vec<[u32; 3]> = faces
        .iter()
        .map(|f| f.map(|g| particle_of_group[g as usize]))
        .filter(|f| f.iter().all(|&p| p != NONE))
        .collect();
    let mut facing: FastMap<(u32, u32), Vec<u32>> = FastMap::default();
    let mut edge_order = Vec::new();
    for f in &triangles {
        for (a, b, c) in [(f[0], f[1], f[2]), (f[1], f[2], f[0]), (f[2], f[0], f[1])] {
            let key = (a.min(b), a.max(b));
            let list = facing.entry(key).or_default();
            if list.is_empty() {
                edge_order.push(key);
            }
            list.push(c);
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

    let vertices: Vec<u32> = order.group.iter().map(|&g| first[g as usize]).collect();
    let particle_of_vertex: Vec<u32> = group_of.iter().map(|&g| particle_of_group[g as usize]).collect();
    let deformer = bind(&renderer.mesh, &mesh, cloth.reduction, &particle_of_vertex, &vertices, &particle_links)
        .ok_or("the mesh cannot be bound")?;
    let mut node_of: FastMap<u32, usize> = FastMap::default();
    for (p, &v) in vertices.iter().enumerate() {
        node_of.insert(v, p);
    }
    let mut morphs: Vec<Vec<Morph>> = (0..count).map(|_| Vec::new()).collect();
    for (s, shape) in mesh.blend_shapes.iter().enumerate() {
        for (k, v) in shape.vertices.iter().enumerate() {
            if let Some(&p) = node_of.get(v) {
                let normal = shape.normals.get(k).copied().unwrap_or(Vec3::ZERO);
                morphs[p].push(Morph { shape: s as u32, position: shape.positions[k], normal });
            }
        }
    }
    let rig = MeshRig {
        renderer: component,
        mesh_ref: renderer.mesh.clone(),
        bone_list: renderer.bones.clone(),
        bones,
        fixed: t.attributes.iter().map(|&a| a == Attribute::Fixed).collect(),
        vertices,
        morphs,
        triangles,
        deformer,
        mesh,
        palette: Vec::new(),
        skins: vec![Mat4::IDENTITY; count],
        rest: vec![(Vec3::ZERO, Vec3::ZERO); count],
        animated_normals: Vec::new(),
        simulated_normals: Vec::new(),
        offsets: vec![0.0; count * 3],
        normal_offsets: vec![0.0; count * 3],
    };
    Ok((rig, t))
}

/// Area weighted normals of the particles' surface.
fn surface_normals(triangles: &[[u32; 3]], at: &[Vec3], out: &mut Vec<Vec3>) {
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

impl Rig for MeshRig {
    fn is_valid(&self, scene: &Scene) -> bool {
        scene
            .get_as::<SkinnedMeshRenderer>(self.renderer)
            .is_some_and(|r| r.mesh == self.mesh_ref && r.bones == self.bone_list)
    }

    fn is_current(&self, db: &mut AssetDatabase) -> bool {
        db.load_mesh(&self.mesh_ref).is_some_and(|m| Arc::ptr_eq(&m, &self.mesh))
    }

    fn read(&mut self, scene: &Scene, _cloth: &Cloth, pose: &mut Pose) -> bool {
        let Some(renderer) = scene.get_as::<SkinnedMeshRenderer>(self.renderer) else { return false };
        bone_palette(scene, &self.mesh, &self.bones, &mut self.palette);
        let script = renderer.deformer_of(self.mesh.vertices.len());
        pose.positions.clear();
        pose.normals.clear();
        pose.axes.clear();
        for (p, &v) in self.vertices.iter().enumerate() {
            let vertex = &self.mesh.vertices[v as usize];
            let (mut position, mut normal) = (vertex.position, vertex.normal);
            for m in &self.morphs[p] {
                let w = renderer.blend_shape_weights.get(m.shape as usize).copied().unwrap_or(0.0);
                position += m.position * w;
                normal += m.normal * w;
            }
            if let Some(script) = script {
                let (moved, turned) = script.offset_of(v as usize);
                position += moved;
                normal += turned;
            }
            let skin = skin_matrix(&self.mesh, &self.palette, v as usize);
            self.rest[p] = (position, normal);
            self.skins[p] = skin;
            pose.positions.push(skin.transform_point(position));
            pose.normals.push(skin.transform_dir(normal).normalize());
        }
        pose.positions.iter().all(|&p| finite(p))
    }

    fn write(&mut self, scene: &mut Scene, cloth: &Cloth, pose: &Pose, positions: &[Vec3]) {
        let blend = cloth.blend_weight.clamp(0.0, 1.0);
        surface_normals(&self.triangles, &pose.positions, &mut self.animated_normals);
        surface_normals(&self.triangles, positions, &mut self.simulated_normals);
        for p in 0..self.vertices.len() {
            let (mut offset, mut turned) = (Vec3::ZERO, Vec3::ZERO);
            if !self.fixed[p] {
                let (rest, rest_normal) = self.rest[p];
                let back = self.skins[p].inverse();
                offset = (back.transform_point(positions[p]) - rest) * blend;
                // The shading normal turns as the surface around the particle did.
                let turn = from_to(self.animated_normals[p], self.simulated_normals[p]);
                let normal = back.transform_dir(turn.rotate(pose.normals[p])).normalize();
                if normal != Vec3::ZERO {
                    turned = (normal - rest_normal) * blend;
                }
                if !finite(offset) || !finite(turned) {
                    (offset, turned) = (Vec3::ZERO, Vec3::ZERO);
                }
            }
            self.offsets[p * 3..p * 3 + 3].copy_from_slice(&[offset.x, offset.y, offset.z]);
            self.normal_offsets[p * 3..p * 3 + 3].copy_from_slice(&[turned.x, turned.y, turned.z]);
        }
        self.deformer.set(0, &self.offsets, &self.normal_offsets);
        if let Some(renderer) = scene.get_as_mut::<SkinnedMeshRenderer>(self.renderer) {
            renderer.cloth_deformer = Some(Box::new(self.deformer.clone()));
        }
    }

    /// The renderer keeps the last result between frames: the bones are read, never replaced.
    fn restore(&mut self, _scene: &mut Scene) {}

    fn release(&mut self, scene: &mut Scene) {
        if let Some(renderer) = scene.get_as_mut::<SkinnedMeshRenderer>(self.renderer)
            && renderer.cloth_deformer.as_ref().is_some_and(|d| d.version() == self.deformer.version())
        {
            renderer.cloth_deformer = None;
        }
    }
}
