//! Lightmaps of baked lighting (FR-GFX-09): the atlases as Rgba16Float textures, and per lightmapped renderer its
//! atlas, UV transform and a copy of its mesh with the lightmap UVs (vertices split where the UV charts meet) as a
//! second vertex stream.

use std::sync::Arc;

use wgpu::util::DeviceExt;
use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::{FastMap, ObjectId};
use zengine_gi::LightingData;
use zengine_scene::Scene;

use super::WgpuState;
use crate::resources::{GpuMesh, View, f16_bits, next_id};

/// A lightmapped renderer's mesh: the split vertices and the lightmap UVs (location 3).
pub(super) struct LightmapMesh {
    pub(super) gpu: Arc<GpuMesh>,
    pub(super) uv2: wgpu::Buffer,
}

/// What a lightmapped renderer draws with.
#[derive(Clone)]
pub(super) struct Lightmapped {
    pub(super) atlas: View,
    pub(super) scale_offset: [f32; 4],
    pub(super) mesh: Arc<LightmapMesh>,
}

/// The lightmaps of the scene's lighting data.
#[derive(Default)]
pub(super) struct LightmapState {
    /// The lighting data (address) they came from.
    source: usize,
    atlases: Vec<View>,
    /// Lightmapped objects: entry index into the data's renderers.
    by_object: FastMap<ObjectId, usize>,
    /// Lightmap meshes by (source mesh address, uv set index).
    meshes: FastMap<(usize, usize), Arc<LightmapMesh>>,
    data: Option<Arc<LightingData>>,
}

impl WgpuState {
    /// Brings the lightmaps up to date with the scene's lighting data.
    pub(super) fn update_lightmaps(&mut self, db: &AssetDatabase, scene: &Scene) {
        let data = zengine_gi::data::load(db, &scene.settings.lighting_data).filter(|d| !d.lightmaps.is_empty());
        let key = data.as_ref().map_or(0, |d| Arc::as_ptr(d) as usize);
        if key == self.lightmaps.source {
            return;
        }
        let mut state = LightmapState { source: key, ..Default::default() };
        if let Some(d) = &data {
            state.atlases = d.lightmaps.iter().map(|lm| self.upload_lightmap(lm)).collect();
            for (i, e) in d.renderers.iter().enumerate() {
                state.by_object.insert(e.object, i);
            }
        }
        state.data = data;
        self.lightmaps = state;
    }

    /// The lightmap of object `go` drawing `mesh` (None: not lightmapped, or baked with another mesh).
    pub(super) fn lightmap_of(
        &mut self,
        db: &mut AssetDatabase,
        go: ObjectId,
        mesh: &Arc<Mesh>,
    ) -> Option<Lightmapped> {
        let data = self.lightmaps.data.clone()?;
        let &i = self.lightmaps.by_object.get(&go)?;
        let e = &data.renderers[i];
        if !db.load_mesh(&e.mesh_ref).is_some_and(|m| Arc::ptr_eq(&m, mesh)) {
            return None;
        }
        let uv_index = data.mesh_uvs.iter().position(|u| u.mesh == e.mesh_ref)?;
        let key = (Arc::as_ptr(mesh) as usize, uv_index);
        let lm_mesh = match self.lightmaps.meshes.get(&key) {
            Some(m) => m.clone(),
            None => {
                let m = Arc::new(self.upload_lightmap_mesh(mesh, &data.mesh_uvs[uv_index])?);
                self.lightmaps.meshes.insert(key, m.clone());
                m
            }
        };
        Some(Lightmapped {
            atlas: self.lightmaps.atlases.get(e.atlas as usize)?.clone(),
            scale_offset: e.scale_offset,
            mesh: lm_mesh,
        })
    }

    /// Whether object `go` has a lightmap (lightmapped draws are not instanced).
    pub(super) fn is_lightmapped(&self, go: ObjectId) -> bool {
        self.lightmaps.by_object.contains_key(&go)
    }

    fn upload_lightmap(&self, lm: &zengine_gi::Lightmap) -> View {
        let mut bytes = Vec::with_capacity(lm.texels.len() * 8);
        for t in &lm.texels {
            for v in [t[0], t[1], t[2], 1.0] {
                bytes.extend_from_slice(&f16_bits(v).to_le_bytes());
            }
        }
        let t = self.gpu.device.create_texture_with_data(
            &self.gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some("lightmap"),
                size: wgpu::Extent3d { width: lm.width, height: lm.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &bytes,
        );
        View::new(t.create_view(&Default::default()))
    }

    fn upload_lightmap_mesh(&self, mesh: &Mesh, uvs: &zengine_gi::LightmapUvs) -> Option<LightmapMesh> {
        let device = &self.gpu.device;
        if uvs.remap.iter().any(|&v| v as usize >= mesh.vertices.len()) || uvs.indices.is_empty() {
            return None;
        }
        let mut vbytes = Vec::with_capacity(uvs.remap.len() * 32);
        for &v in &uvs.remap {
            let v = &mesh.vertices[v as usize];
            for f in [v.position.x, v.position.y, v.position.z, v.normal.x, v.normal.y, v.normal.z, v.uv.x, v.uv.y] {
                vbytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lightmapped mesh"),
            contents: &vbytes,
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lightmapped mesh"),
            contents: bytemuck::cast_slice(&uvs.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let uv2 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lightmap uvs"),
            contents: bytemuck::cast_slice(&uvs.uv2),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some(LightmapMesh {
            gpu: Arc::new(GpuMesh {
                id: next_id(),
                vb,
                ib,
                skin_vb: None,
                skin_joints: 0,
                index_count: uvs.indices.len() as u32,
                vertex_count: uvs.remap.len() as u32,
            }),
            uv2,
        })
    }
}
