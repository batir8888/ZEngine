//! Ray tracing acceleration structures (RayTracingAccelerationStructure): instances of meshes with their
//! transforms, a bottom level structure per mesh and a top level one per build. WGSL compute kernels trace rays
//! through them with ray queries (DX12 and Vulkan devices made with the project's Ray Tracing setting).

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::{ObjectId, log_error};
use zengine_math::Mat4;
use zengine_scene::Scene;
use zengine_scene::components::MeshRenderer;

use crate::renderer::Renderer;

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

/// An acceleration structure of a script: manual (instances added one by one) or automatic (every mesh renderer
/// of the scene on a layer of `layer_mask`, gathered again by each build).
pub(crate) struct Rtas {
    automatic: bool,
    layer_mask: u32,
    instances: BTreeMap<i32, Instance>,
    next_handle: i32,
    tlas: Option<Arc<wgpu::Tlas>>,
    built: usize,
}

/// The bottom level structure of a mesh (while the mesh lives).
pub(crate) struct BlasEntry {
    mesh: Weak<Mesh>,
    blas: wgpu::Blas,
}

/// The 3x4 row-major instance transform (column vectors) of a world matrix (row vectors, `v * M`).
fn instance_transform(world: &Mat4) -> [f32; 12] {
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

/// The mesh of `go`'s enabled mesh renderer (skinned meshes and terrains are not traced).
fn renderer_mesh(db: &mut AssetDatabase, scene: &Scene, go: ObjectId) -> Option<Arc<Mesh>> {
    let id = scene.find_component::<MeshRenderer>(go)?;
    if !scene.component(id).is_some_and(|c| c.enabled) {
        return None;
    }
    let mesh = db.load_mesh(&scene.get_as::<MeshRenderer>(id)?.mesh)?;
    (!mesh.is_skinned() && !mesh.indices.is_empty()).then_some(mesh)
}

impl Renderer {
    /// A new acceleration structure; returns its id.
    pub fn rtas_create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
        let id = self.next_rtas;
        self.next_rtas += 1;
        let r = Rtas { automatic, layer_mask, instances: BTreeMap::new(), next_handle: 1, tlas: None, built: 0 };
        self.rtas.insert(id, r);
        id
    }

    pub fn rtas_release(&mut self, rtas: i32) {
        self.rtas.remove(&rtas);
    }

    /// Adds `go`'s mesh renderer with its current transform; returns the instance handle (-1 when `go` has no
    /// traceable mesh renderer). `id` [`INSTANCE_ID_INDEX`]: the instance's index in the built structure.
    pub fn rtas_add_renderer(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        rtas: i32,
        go: ObjectId,
        mask: u8,
        id: u32,
    ) -> i32 {
        let Some(mesh) = renderer_mesh(db, scene, go) else { return -1 };
        let world = scene.local_to_world(go);
        let Some(r) = self.rtas.get_mut(&rtas) else { return -1 };
        let handle = r.next_handle;
        r.next_handle += 1;
        r.instances.insert(handle, Instance { owner: go, mesh, world, mask, id });
        handle
    }

    /// Removes an instance by handle, or every instance of game object `go` when `handle` is 0.
    pub fn rtas_remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
        if let Some(r) = self.rtas.get_mut(&rtas) {
            if handle != 0 {
                r.instances.remove(&handle);
            } else {
                r.instances.retain(|_, i| i.owner != go);
            }
        }
    }

    /// Takes the transform of `go` again for its instances (and the mask / id when given).
    pub fn rtas_update(&mut self, scene: &Scene, rtas: i32, go: ObjectId, mask: Option<u8>, id: Option<u32>) {
        let world = scene.local_to_world(go);
        if let Some(r) = self.rtas.get_mut(&rtas) {
            for i in r.instances.values_mut().filter(|i| i.owner == go) {
                i.world = world;
                i.mask = mask.unwrap_or(i.mask);
                i.id = id.unwrap_or(i.id);
            }
        }
    }

    pub fn rtas_clear(&mut self, rtas: i32) {
        if let Some(r) = self.rtas.get_mut(&rtas) {
            r.instances.clear();
        }
    }

    /// Instances of the last build.
    pub fn rtas_instance_count(&self, rtas: i32) -> usize {
        self.rtas.get(&rtas).map_or(0, |r| r.built)
    }

    /// The top level structure of the last build.
    pub(crate) fn rtas_tlas(&self, rtas: i32) -> Option<Arc<wgpu::Tlas>> {
        self.rtas.get(&rtas)?.tlas.clone()
    }

    /// Builds the structure from its instances (an automatic one gathers the scene's mesh renderers first): new
    /// meshes get their bottom level structure, then the top level one is made again. False without ray queries.
    pub fn rtas_build(&mut self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> bool {
        if !self.gpu().ray_tracing() {
            log_error!(
                "RayTracingAccelerationStructure.Build: ray tracing is off (Project Settings > Ray Tracing, \
                 a DX12 or Vulkan GPU with ray tracing)"
            );
            return false;
        }
        let Some(r) = self.rtas.get(&rtas) else { return false };
        let (automatic, layer_mask) = (r.automatic, r.layer_mask);
        let instances: Vec<(Arc<Mesh>, Mat4, u8, u32)> = if automatic {
            scene.update_world_matrices();
            let mut out = Vec::new();
            for (go, _) in scene.first_of_each::<MeshRenderer>() {
                let on_layer = scene.get(go).is_some_and(|g| layer_mask & (1u32 << (g.layer & 31)) != 0);
                if !on_layer || !scene.active_in_hierarchy(go) {
                    continue;
                }
                if let Some(mesh) = renderer_mesh(db, scene, go) {
                    out.push((mesh, scene.local_to_world(go), 0xFF, INSTANCE_ID_INDEX));
                }
            }
            out
        } else {
            r.instances.values().map(|i| (i.mesh.clone(), i.world, i.mask, i.id)).collect()
        };
        let device = self.gpu().device.clone();
        // Bottom level structures of meshes not seen yet (positions and indices in their own BLAS_INPUT buffers).
        self.blas.retain(|_, b| b.mesh.strong_count() > 0);
        let mut fresh = Vec::new();
        for (mesh, ..) in &instances {
            let key = Arc::as_ptr(mesh) as usize;
            if self.blas.get(&key).is_some_and(|b| b.mesh.upgrade().is_some_and(|m| Arc::ptr_eq(&m, mesh))) {
                continue;
            }
            use wgpu::util::DeviceExt;
            let positions: Vec<[f32; 3]> =
                mesh.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect();
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blas vertices"),
                contents: bytemuck::cast_slice(&positions),
                usage: wgpu::BufferUsages::BLAS_INPUT,
            });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("blas indices"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::BLAS_INPUT,
            });
            let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                vertex_format: wgpu::VertexFormat::Float32x3,
                vertex_count: positions.len() as u32,
                index_format: Some(wgpu::IndexFormat::Uint32),
                index_count: Some(mesh.indices.len() as u32),
                flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
            };
            let blas = device.create_blas(
                &wgpu::CreateBlasDescriptor {
                    label: Some(&mesh.name),
                    flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                    update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                },
                wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
            );
            self.blas.insert(key, BlasEntry { mesh: Arc::downgrade(mesh), blas });
            fresh.push((key, size, vb, ib));
        }
        let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("tlas"),
            max_instances: instances.len().max(1) as u32,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        });
        for (i, (mesh, world, mask, id)) in instances.iter().enumerate() {
            let blas = &self.blas[&(Arc::as_ptr(mesh) as usize)].blas;
            let custom = (if *id == INSTANCE_ID_INDEX { i as u32 } else { *id }) & 0xFF_FFFF;
            tlas[i] = Some(wgpu::TlasInstance::new(blas, instance_transform(world), custom, *mask));
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rtas build") });
        {
            let geometries: Vec<_> = fresh
                .iter()
                .map(|(_, size, vb, ib)| {
                    vec![wgpu::BlasTriangleGeometry {
                        size,
                        vertex_buffer: vb,
                        first_vertex: 0,
                        vertex_stride: 12,
                        index_buffer: Some(ib),
                        first_index: Some(0),
                        transform_buffer: None,
                        transform_buffer_offset: None,
                    }]
                })
                .collect();
            let entries: Vec<wgpu::BlasBuildEntry<'_>> = fresh
                .iter()
                .zip(geometries)
                .map(|((key, ..), g)| wgpu::BlasBuildEntry {
                    blas: &self.blas[key].blas,
                    geometry: wgpu::BlasGeometries::TriangleGeometries(g),
                })
                .collect();
            enc.build_acceleration_structures(entries.iter(), std::iter::once(&tlas));
        }
        self.submit_encoder(enc);
        let r = self.rtas.get_mut(&rtas).expect("checked");
        r.tlas = Some(Arc::new(tlas));
        r.built = instances.len();
        true
    }
}
