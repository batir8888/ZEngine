//! Ray tracing acceleration structures of scripts on the engine's own backends (DXR 1.1, backlog G-1): the
//! instances are kept ([`RtasSet`]); a build records the bottom level structures of new meshes and the
//! top level one in one list. Compute kernels trace them with ray queries ([`super::compute`]).

use std::sync::Arc;

use super::*;
use crate::raytracing::{RtasSet, custom_id, instance_transform, mesh_key};

pub(super) type OwnRtas<B> = RtasSet<<B as RenderBackend>::AccelStructure, Arc<<B as RenderBackend>::AccelStructure>>;

impl<B: RenderBackend> State<B> {
    /// Whether scripts can trace rays: a GPU with DXR 1.1.
    pub fn ray_tracing(&self) -> bool {
        self.device.ray_queries()
    }

    /// A new acceleration structure; returns its id.
    pub fn rtas_create(&mut self, automatic: bool, layer_mask: u32) -> i32 {
        self.rtas.create(automatic, layer_mask)
    }

    pub fn rtas_release(&mut self, rtas: i32) {
        self.rtas.release(rtas);
    }

    /// See [`RtasSet::add_renderer`].
    pub fn rtas_add_renderer(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: u8,
        id: u32,
    ) -> i32 {
        self.rtas.add_renderer(db, scene, rtas, go, mask, id)
    }

    /// See [`RtasSet::remove`].
    pub fn rtas_remove(&mut self, rtas: i32, handle: i32, go: ObjectId) {
        self.rtas.remove(rtas, handle, go);
    }

    /// See [`RtasSet::update`].
    #[allow(clippy::too_many_arguments)]
    pub fn rtas_update(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        rtas: i32,
        go: ObjectId,
        mask: Option<u8>,
        id: Option<u32>,
    ) {
        self.rtas.update(db, scene, rtas, go, mask, id);
    }

    pub fn rtas_clear(&mut self, rtas: i32) {
        self.rtas.clear(rtas);
    }

    /// Instances of the last build.
    pub fn rtas_instance_count(&self, rtas: i32) -> usize {
        self.rtas.instance_count(rtas)
    }

    /// Builds the structure from its instances (an automatic one gathers the scene's renderers first): new meshes get
    /// their bottom level structure, then the top level one is made again. False without ray queries.
    pub fn rtas_build(&mut self, db: &mut AssetDatabase, scene: &mut Scene, rtas: i32) -> bool {
        if !self.device.ray_queries() {
            log_error!("RayTracingAccelerationStructure.Build: this GPU has no ray queries (DXR 1.1)");
            return false;
        }
        let Some(instances) = self.rtas.instances(db, scene, rtas) else { return false };
        let (device, set) = (&self.device, &mut self.rtas);
        let mut build = || -> Result<Arc<B::AccelStructure>, String> {
            let mut list = device.command_list()?;
            for (_, mesh) in set.missing(&instances) {
                let positions: Vec<[f32; 3]> =
                    mesh.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect();
                let blas = list.build_blas(&positions, &mesh.indices)?;
                set.insert_blas(&mesh, blas);
            }
            let placed: Vec<_> = instances
                .iter()
                .enumerate()
                .map(|(i, (mesh, world, mask, id))| {
                    (set.blas(mesh_key(mesh)), instance_transform(world), custom_id(i, *id), *mask)
                })
                .collect();
            let tlas = list.build_tlas(&placed)?;
            device.submit(list)?;
            Ok(tlas)
        };
        match build() {
            Ok(tlas) => {
                self.rtas.built(rtas, tlas, instances.len());
                true
            }
            Err(e) => {
                self.failed("ray tracing", &e);
                false
            }
        }
    }
}
