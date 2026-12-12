//! Ray tracing acceleration structures (RayTracingAccelerationStructure): instances of meshes with their
//! transforms, a bottom level structure per mesh and a top level one per build. Compute kernels trace rays through
//! them with ray queries on the engine's own D3D12 and Vulkan backends (DXR 1.1 and its Vulkan equivalent, backlog
//! G-1). [`RtasSet`] keeps what they share; the builds are the backends'.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Weak};

use zengine_assets::{AssetDatabase, Mesh, Vertex};
use zengine_core::{Json, ObjectId};
use zengine_math::{Mat4, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, SkinnedMeshRenderer, Terrain};

/// `id` of an instance that takes its index in the structure as its custom data (Unity's default 0xFFFFFFFF).
pub const INSTANCE_ID_INDEX: u32 = u32::MAX;

struct Instance {
    /// The game object of a renderer instance.
    owner: ObjectId,
    mesh: Arc<Mesh>,
    world: Mat4,
    mask: u8,
    id: u32,
}

/// An acceleration structure of a script: manual (instances added one by one) or automatic (every renderer of the
/// scene on a layer of `layer_mask`, gathered again by each build). `T`: the backend's top level structure.
pub(crate) struct Rtas<T> {
    automatic: bool,
    layer_mask: u32,
    instances: BTreeMap<i32, Instance>,
    next_handle: i32,
    tlas: Option<Arc<T>>,
    built: usize,
}

/// The bottom level structure `B` of a mesh (while the mesh lives).
struct BlasEntry<B> {
    mesh: Weak<Mesh>,
    blas: B,
}

/// What a build takes of an instance: mesh, world matrix, mask and custom id.
pub(crate) type BuildInstance = (Arc<Mesh>, Mat4, u8, u32);

/// The key of a mesh's bottom level structure.
pub(crate) fn mesh_key(mesh: &Arc<Mesh>) -> usize {
    Arc::as_ptr(mesh) as usize
}

/// The custom data of instance `index` of a build: its id, or its index for [`INSTANCE_ID_INDEX`] (24 bits).
pub(crate) fn custom_id(index: usize, id: u32) -> u32 {
    (if id == INSTANCE_ID_INDEX { index as u32 } else { id }) & 0xFF_FFFF
}

/// The acceleration structures of scripts (top level `T`) and the bottom level structures `B` of their meshes: what
/// every backend keeps alike.
pub(crate) struct RtasSet<T, B> {
    rtas: HashMap<i32, Rtas<T>>,
    next: i32,
    blas: HashMap<usize, BlasEntry<B>>,
}

impl<T, B> Default for RtasSet<T, B> {
    fn default() -> Self {
        RtasSet { rtas: HashMap::new(), next: 1, blas: HashMap::new() }
    }
}

/// The 3x4 row-major instance transform (column vectors) of a world matrix (row vectors, `v * M`).
pub(crate) fn instance_transform(world: &Mat4) -> [f32; 12] {
    let m = &world.m;
    let mut t = [0.0; 12];
    for row in 0..3 {
        for col in 0..3 {
            t[row * 4 + col] = m[col][row];
        }
        t[row * 4 + 3] = m[3][row];
    }
    t
}

/// `mesh` with `renderer`'s blend shapes and deformers, posed by the joint matrices of `bones` (world space, as the
/// skinning shader does it).
fn skin_on_cpu(scene: &Scene, mesh: &Mesh, bones: &[ObjectId], renderer: &SkinnedMeshRenderer) -> Mesh {
    let palette: Vec<Mat4> = (0..mesh.bind_poses.len())
        .map(|j| match bones.get(j) {
            Some(&b) if b != 0 && scene.is_alive(b) => mesh.bind_poses[j] * scene.local_to_world(b),
            _ => Mat4 { m: [[0.0; 4]; 4] },
        })
        .collect();
    let mut morphed = Vec::new();
    // The blend shapes and the deformers before the bones, as drawn.
    let deformers = renderer.deformers_of(mesh.vertices.len());
    mesh.deformed_vertices(&renderer.blend_shape_weights, deformers, &mut morphed);
    let vertices = morphed
        .iter()
        .zip(&mesh.skin)
        .map(|(v, s)| {
            let mut p = Vec3::ZERO;
            for (&j, &w) in s.joints.iter().zip(&s.weights) {
                if w > 0.0
                    && let Some(m) = palette.get(j as usize)
                {
                    p += m.transform_point(v.position) * w;
                }
            }
            Vertex { position: p, ..*v }
        })
        .collect();
    let indices = (0..mesh.sub_mesh_count())
        .filter(|&i| renderer.sub_mesh_visible(i))
        .flat_map(|i| {
            let range = mesh.sub_mesh_indices(i);
            mesh.indices[range.start as usize..range.end as usize].iter().copied()
        })
        .collect();
    Mesh { name: mesh.name.clone(), vertices, indices, ..Default::default() }
}

/// What `go`'s first enabled renderer traces: (mesh, world). A skinned mesh is posed on the CPU into world space
/// (identity world); a terrain gives its current height mesh.
fn renderer_geometry(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<(Arc<Mesh>, Mat4)> {
    let enabled = |scene: &Scene, c: ObjectId| scene.component(c).is_some_and(|e| e.enabled);
    if let Some(id) = scene.find_component::<MeshRenderer>(go)
        && enabled(scene, id)
    {
        let mr = scene.get_as::<MeshRenderer>(id)?;
        let mesh = db.load_mesh(&mr.mesh)?;
        if mesh.indices.is_empty() {
            return None;
        }
        if mr.deformers_of(mesh.vertices.len()).any(|d| !d.is_rest()) {
            let mut vertices = Vec::new();
            mesh.deformed_vertices(&[], mr.deformers_of(mesh.vertices.len()), &mut vertices);
            return Some((
                Arc::new(Mesh {
                    name: mesh.name.clone(),
                    vertices,
                    indices: mesh.indices.clone(),
                    ..Default::default()
                }),
                scene.local_to_world(go),
            ));
        }
        return Some((mesh, scene.local_to_world(go)));
    }
    if let Some(id) = scene.find_component::<SkinnedMeshRenderer>(go)
        && enabled(scene, id)
    {
        let sm = scene.get_as::<SkinnedMeshRenderer>(id)?;
        let mesh = db.load_mesh(&sm.mesh)?;
        if mesh.indices.is_empty() {
            return None;
        }
        if !mesh.is_skinned() || mesh.bind_poses.is_empty() {
            return Some((mesh, scene.local_to_world(go)));
        }
        let ref_id = |j: &Json| {
            let r = j.as_object()?.get("$ref")?;
            r.as_u64().map(|u| u as ObjectId).or_else(|| r.as_i64().map(|i| i as ObjectId))
        };
        let bones: Vec<ObjectId> =
            sm.bones.as_array().map_or_else(Vec::new, |a| a.iter().map(|b| ref_id(b).unwrap_or(0)).collect());
        let posed = skin_on_cpu(scene, &mesh, &bones, sm);
        return Some((Arc::new(posed), Mat4::IDENTITY));
    }
    if let Some(id) = scene.find_component::<Terrain>(go)
        && enabled(scene, id)
    {
        let terrain = scene.get_as_mut::<Terrain>(id)?;
        let mesh = db.terrain_mesh(id, terrain);
        return (!mesh.indices.is_empty()).then(|| (mesh, scene.local_to_world(go)));
    }
    None
}

impl<T, B> RtasSet<T, B> {
    /// A new acceleration structure; returns its id.
    pub fn create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
        let id = self.next;
        self.next += 1;
        let r = Rtas { automatic, layer_mask, instances: BTreeMap::new(), next_handle: 1, tlas: None, built: 0 };
        self.rtas.insert(id, r);
        id
    }

    pub fn release(&mut self, rtas: i32) {
        self.rtas.remove(&rtas);
    }

    /// Adds `go`'s renderer (mesh, skinned mesh in its current pose, terrain) with its current transform; returns
    /// the instance handle (-1 when `go` has no traceable renderer). `id` [`INSTANCE_ID_INDEX`]: the instance's
    /// index in the built structure.
    pub fn add_renderer(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: u8,
        id: u32,
    ) -> i32 {
        if !self.rtas.contains_key(&rtas) {
            return -1;
        }
        let Some((mesh, world)) = renderer_geometry(db, scene, go) else { return -1 };
        if mesh.indices.is_empty() {
            return -1;
        }
        let Some(r) = self.rtas.get_mut(&rtas) else { return -1 };
        let handle = r.next_handle;
        r.next_handle += 1;
        r.instances.insert(handle, Instance { owner: go, mesh, world, mask, id });
        handle
    }

    /// Removes an instance by handle, or every instance of game object `go` when `handle` is 0.
    pub fn remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
        if let Some(r) = self.rtas.get_mut(&rtas) {
            if handle != 0 {
                r.instances.remove(&handle);
            } else {
                r.instances.retain(|_, i| i.owner != go);
            }
        }
    }

    /// Takes the transform (and a skinned mesh's pose, a terrain's heights) of `go` again for its instances, and
    /// the mask / id when given.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: Option<u8>,
        id: Option<u32>,
    ) {
        if !self.rtas.get(&rtas).is_some_and(|r| r.instances.values().any(|i| i.owner == go)) {
            return;
        }
        let geometry = renderer_geometry(db, scene, go);
        if let Some(r) = self.rtas.get_mut(&rtas) {
            for i in r.instances.values_mut().filter(|i| i.owner == go) {
                if let Some((mesh, world)) = &geometry {
                    i.mesh = mesh.clone();
                    i.world = *world;
                }
                i.mask = mask.unwrap_or(i.mask);
                i.id = id.unwrap_or(i.id);
            }
        }
    }

    pub fn clear(&mut self, rtas: i32) {
        if let Some(r) = self.rtas.get_mut(&rtas) {
            r.instances.clear();
        }
    }

    /// Instances of the last build.
    pub fn instance_count(&self, rtas: i32) -> usize {
        self.rtas.get(&rtas).map_or(0, |r| r.built)
    }

    /// The top level structure of the last build.
    pub fn tlas(&self, rtas: i32) -> Option<Arc<T>> {
        self.rtas.get(&rtas)?.tlas.clone()
    }

    /// What a build of `rtas` takes: its instances, or for an automatic structure the scene's mesh renderers, skinned
    /// meshes and terrains on its layers, in creation order. None for an unknown structure.
    pub fn instances(&self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> Option<Vec<BuildInstance>> {
        let r = self.rtas.get(&rtas)?;
        if !r.automatic {
            return Some(
                r.instances
                    .values()
                    .filter(|i| !i.mesh.indices.is_empty())
                    .map(|i| (i.mesh.clone(), i.world, i.mask, i.id))
                    .collect(),
            );
        }
        scene.update_world_matrices();
        let mut objects: Vec<(u64, ObjectId)> = Vec::new();
        let pairs = [
            scene.first_of_each::<MeshRenderer>(),
            scene.first_of_each::<SkinnedMeshRenderer>(),
            scene.first_of_each::<Terrain>(),
        ];
        for (go, _) in pairs.into_iter().flatten() {
            if let Some(g) = scene.get(go) {
                objects.push((g.creation_index(), go));
            }
        }
        objects.sort_unstable();
        objects.dedup();
        let mut out = Vec::new();
        for (_, go) in objects {
            let on_layer = scene.get(go).is_some_and(|g| r.layer_mask & (1u32 << (g.layer & 31)) != 0);
            if !on_layer || !scene.active_in_hierarchy(go) {
                continue;
            }
            if let Some((mesh, world)) = renderer_geometry(db, scene, go)
                && !mesh.indices.is_empty()
            {
                out.push((mesh, world, 0xFF, INSTANCE_ID_INDEX));
            }
        }
        Some(out)
    }

    /// Forgets the bottom level structures of meshes that are gone; the meshes of `instances` that have none, once
    /// each, with their keys.
    pub fn missing(&mut self, instances: &[BuildInstance]) -> Vec<(usize, Arc<Mesh>)> {
        self.blas.retain(|_, b| b.mesh.strong_count() > 0);
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (mesh, ..) in instances {
            let key = mesh_key(mesh);
            let known = self.blas.get(&key).is_some_and(|b| b.mesh.upgrade().is_some_and(|m| Arc::ptr_eq(&m, mesh)));
            if !known && seen.insert(key) {
                out.push((key, mesh.clone()));
            }
        }
        out
    }

    /// Remembers the bottom level structure of `mesh`.
    pub fn insert_blas(&mut self, mesh: &Arc<Mesh>, blas: B) {
        self.blas.insert(mesh_key(mesh), BlasEntry { mesh: Arc::downgrade(mesh), blas });
    }

    /// The bottom level structure of the mesh of `key` (after [`RtasSet::missing`] / [`RtasSet::insert_blas`]).
    pub fn blas(&self, key: usize) -> &B {
        &self.blas[&key].blas
    }

    /// Ends a build of `rtas`: its top level structure and how many instances it has.
    pub fn built(&mut self, rtas: i32, tlas: Arc<T>, count: usize) {
        if let Some(r) = self.rtas.get_mut(&rtas) {
            r.tlas = Some(tlas);
            r.built = count;
        }
    }
}
