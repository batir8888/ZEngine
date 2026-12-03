//! Lightmaps of baked lighting (FR-GFX-09): the atlases as RGB9E5 textures, and per lightmapped renderer its atlas,
//! UV transform and a copy of its mesh with the lightmap UVs (vertices split where the UV charts meet) as a second
//! vertex stream. Shared by the backends: each makes the textures and buffers ([`LightmapGpu`]).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::{FastMap, ObjectId};
use zengine_gi_data::LightingData;
use zengine_gi_data::data::Atlas;

use crate::resources::View;
use crate::rhi::Format;

/// What a backend makes lightmaps of.
pub(super) trait LightmapGpu {
    /// A lightmapped renderer's mesh.
    type Mesh;
    /// An atlas of `width` x `height` texels in `format` (`Format::Rgb9e5` or `Format::Bc6h`).
    fn atlas(&mut self, width: u32, height: u32, format: Format, texels: &[u8]) -> Option<View>;
    /// A mesh of `vertices` (mesh layout), `indices` and lightmap UVs (location 3, two floats per vertex).
    fn mesh(&mut self, vertices: &[u8], indices: &[u32], uv2: &[u8]) -> Option<Self::Mesh>;
}

/// What a lightmapped renderer draws with.
pub(super) struct Lightmapped<M> {
    pub(super) atlas: View,
    pub(super) scale_offset: [f32; 4],
    pub(super) mesh: Arc<M>,
}

impl<M> Clone for Lightmapped<M> {
    fn clone(&self) -> Self {
        Lightmapped { atlas: self.atlas.clone(), scale_offset: self.scale_offset, mesh: self.mesh.clone() }
    }
}

/// The lightmaps of the scene's lighting data.
pub(super) struct LightmapState<M> {
    /// The lighting data (address) they came from.
    source: usize,
    atlases: Vec<View>,
    /// Lightmapped objects: entry index into the data's renderers.
    by_object: FastMap<ObjectId, usize>,
    /// Lightmap meshes by (source mesh address, uv set index).
    meshes: FastMap<(usize, usize), Arc<M>>,
    data: Option<Arc<LightingData>>,
}

impl<M> Default for LightmapState<M> {
    fn default() -> Self {
        LightmapState {
            source: 0,
            atlases: Vec::new(),
            by_object: FastMap::default(),
            meshes: FastMap::default(),
            data: None,
        }
    }
}

impl<M> LightmapState<M> {
    /// Brings the lightmaps up to date with the scene's lighting data.
    pub(super) fn update<G: LightmapGpu<Mesh = M>>(&mut self, gpu: &mut G, db: &AssetDatabase, lighting_data: &str) {
        let data = zengine_gi_data::data::load(db, lighting_data).filter(|d| !d.lightmaps.is_empty());
        let key = data.as_ref().map_or(0, |d| Arc::as_ptr(d) as usize);
        if key == self.source {
            return;
        }
        let mut state = LightmapState { source: key, ..Default::default() };
        if let Some(d) = &data {
            // An atlas that cannot be made leaves its renderers and those of the atlases after it to the probes
            // (`lightmap_of` finds no atlas).
            if d.lightmaps.iter().all(|l| !l.texels.is_empty()) {
                // The JSON form (the editor's): the texels came with the data.
                for lm in &d.lightmaps {
                    let mut bytes = vec![0u8; lm.texels.len() * 4];
                    for (o, t) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&lm.texels) {
                        *o = zengine_math::rgb9e5(*t).to_le_bytes();
                    }
                    match gpu.atlas(lm.width, lm.height, Format::Rgb9e5, &bytes) {
                        Some(v) => state.atlases.push(v),
                        None => break,
                    }
                }
            } else {
                // The packed form (builds): the atlases come from the file one at a time, never all in memory.
                let atlases = &mut state.atlases;
                zengine_gi_data::data::atlases_any(db, lighting_data, |width, height, atlas| {
                    let same = d.lightmaps.get(atlases.len()).is_some_and(|l| (l.width, l.height) == (width, height));
                    let made = same
                        .then(|| match atlas {
                            Atlas::Halfs(halfs) => gpu.atlas(width, height, Format::Rgb9e5, &halfs.rgb9e5_bytes()),
                            Atlas::Bc6h(blocks) => gpu.atlas(width, height, Format::Bc6h, blocks),
                        })
                        .flatten();
                    match made {
                        Some(v) => {
                            atlases.push(v);
                            true
                        }
                        None => false,
                    }
                });
            }
            for (i, e) in d.renderers.iter().enumerate() {
                state.by_object.insert(e.object, i);
            }
        }
        state.data = data;
        *self = state;
    }

    /// The lightmap of object `go` drawing `mesh` (None: not lightmapped, or baked with another mesh).
    pub(super) fn lightmap_of<G: LightmapGpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        db: &mut AssetDatabase,
        go: ObjectId,
        mesh: &Arc<Mesh>,
    ) -> Option<Lightmapped<M>> {
        let data = self.data.clone()?;
        let &i = self.by_object.get(&go)?;
        let e = &data.renderers[i];
        if !db.load_mesh(&e.mesh_ref).is_some_and(|m| Arc::ptr_eq(&m, mesh)) {
            return None;
        }
        let atlas = self.atlases.get(e.atlas as usize)?.clone();
        let uv_index = data.mesh_uvs.iter().position(|u| u.mesh == e.mesh_ref)?;
        let key = (Arc::as_ptr(mesh) as usize, uv_index);
        let lm_mesh = match self.meshes.get(&key) {
            Some(m) => m.clone(),
            None => {
                let uvs = &data.mesh_uvs[uv_index];
                if uvs.remap.iter().any(|&v| v as usize >= mesh.vertices.len()) || uvs.indices.is_empty() {
                    return None;
                }
                let mut vertices = Vec::with_capacity(uvs.remap.len() * 32);
                for &v in &uvs.remap {
                    let v = &mesh.vertices[v as usize];
                    for f in
                        [v.position.x, v.position.y, v.position.z, v.normal.x, v.normal.y, v.normal.z, v.uv.x, v.uv.y]
                    {
                        vertices.extend_from_slice(&f.to_le_bytes());
                    }
                }
                let m = Arc::new(gpu.mesh(&vertices, &uvs.indices, bytemuck::cast_slice(&uvs.uv2))?);
                self.meshes.insert(key, m.clone());
                m
            }
        };
        Some(Lightmapped { atlas, scale_offset: e.scale_offset, mesh: lm_mesh })
    }

    /// Whether object `go` has a lightmap (lightmapped draws are not instanced).
    pub(super) fn is_lightmapped(&self, go: ObjectId) -> bool {
        self.by_object.contains_key(&go)
    }

    /// Identity of the currently loaded lighting data (0 when none).
    pub(super) fn source_key(&self) -> usize {
        self.source
    }

    /// All loaded lightmap atlas views.
    pub(super) fn atlases(&self) -> &[View] {
        &self.atlases
    }
}
