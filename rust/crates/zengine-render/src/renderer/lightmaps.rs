//! Lightmaps of baked lighting (FR-GFX-09): the atlases as RGB9E5 textures, and per lightmapped renderer its atlas,
//! UV transform and a copy of its mesh with the lightmap UVs (vertices split where the UV charts meet) as a second
//! vertex stream. Shared by the backends: each makes the textures and buffers ([`LightmapGpu`]).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Mesh};
use zengine_core::{FastMap, ObjectId};
use zengine_gi_data::LightingData;
use zengine_gi_data::data::Atlas;
use zengine_math::{Aabb, Vec3};

use crate::renderer::draw_list::{DrawGpu, List};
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

fn distance_to_aabb(p: Vec3, b: &Aabb) -> f32 {
    let dx = (b.min.x - p.x).max(0.0).max(p.x - b.max.x);
    let dy = (b.min.y - p.y).max(0.0).max(p.y - b.max.y);
    let dz = (b.min.z - p.z).max(0.0).max(p.z - b.max.z);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn upload_atlas<G: LightmapGpu>(gpu: &mut G, width: u32, height: u32, atlas: Atlas<'_>) -> Option<View> {
    match atlas {
        Atlas::Halfs(halfs) => gpu.atlas(width, height, Format::Rgb9e5, &halfs.rgb9e5_bytes()),
        Atlas::Bc6h(blocks) => gpu.atlas(width, height, Format::Bc6h, blocks),
    }
}

/// The lightmaps of the scene's lighting data.
pub(super) struct LightmapState<M> {
    /// The lighting data (address) they came from.
    source: usize,
    packed_v3: bool,
    atlases: Vec<Option<View>>,
    loaded_atlases: Vec<View>,
    atlas_bounds: Vec<Option<Aabb>>,
    bounds_version: u64,
    resident_version: u64,
    /// Lightmapped objects: entry index into the data's renderers.
    by_object: FastMap<ObjectId, usize>,
    /// Pre-indexed `uv_index` into `data.mesh_uvs` per renderer entry (O(1) lookup, backlog G-17.2).
    renderer_uv: Vec<Option<usize>>,
    /// Cached `mesh_ref -> Arc::as_ptr(mesh)` per asset resolve epoch (avoids `db.load_mesh` per draw, G-17.2).
    resolved_meshes: (u64, FastMap<String, Option<usize>>),
    /// Lightmap meshes by (source mesh address, uv set index).
    meshes: FastMap<(usize, usize), Arc<M>>,
    data: Option<Arc<LightingData>>,
}

impl<M> Default for LightmapState<M> {
    fn default() -> Self {
        LightmapState {
            source: 0,
            packed_v3: false,
            atlases: Vec::new(),
            loaded_atlases: Vec::new(),
            atlas_bounds: Vec::new(),
            bounds_version: 0,
            resident_version: 0,
            by_object: FastMap::default(),
            renderer_uv: Vec::new(),
            resolved_meshes: (0, FastMap::default()),
            meshes: FastMap::default(),
            data: None,
        }
    }
}

impl<M> LightmapState<M> {
    /// Brings the lightmaps up to date with the scene's lighting data, streaming individual v3 atlases by
    /// `camera_pos` when `stream_distance > 0.0`.
    pub(super) fn update<G: LightmapGpu<Mesh = M>, B: DrawGpu>(
        &mut self,
        gpu: &mut G,
        db: &AssetDatabase,
        lighting_data: &str,
        camera_pos: Vec3,
        stream_distance: f32,
        draws: &List<B>,
    ) {
        let data = zengine_gi_data::data::load(db, lighting_data).filter(|d| !d.lightmaps.is_empty());
        let key = data.as_ref().map_or(0, |d| Arc::as_ptr(d) as usize);
        if key != self.source {
            let mut state = LightmapState { source: key, ..Default::default() };
            if let Some(d) = &data {
                let n_atlases = d.lightmaps.len();
                state.atlases = vec![None; n_atlases];
                state.atlas_bounds = vec![None; n_atlases];
                let uv_by_mesh: FastMap<&str, usize> =
                    d.mesh_uvs.iter().enumerate().map(|(idx, u)| (u.mesh.as_str(), idx)).collect();
                state.renderer_uv = Vec::with_capacity(d.renderers.len());
                for (i, e) in d.renderers.iter().enumerate() {
                    state.by_object.insert(e.object, i);
                    state.renderer_uv.push(uv_by_mesh.get(e.mesh_ref.as_str()).copied());
                }
                if d.lightmaps.iter().all(|l| !l.texels.is_empty()) {
                    for (i, lm) in d.lightmaps.iter().enumerate() {
                        let mut bytes = vec![0u8; lm.texels.len() * 4];
                        for (o, t) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&lm.texels) {
                            *o = zengine_math::rgb9e5(*t).to_le_bytes();
                        }
                        match gpu.atlas(lm.width, lm.height, Format::Rgb9e5, &bytes) {
                            Some(v) => {
                                state.atlases[i] = Some(v);
                                state.resident_version += 1;
                            }
                            None => break,
                        }
                    }
                    state.loaded_atlases = state.atlases.iter().flatten().cloned().collect();
                } else {
                    state.packed_v3 = zengine_gi_data::data::is_packed_v3(db, lighting_data);
                }
            }
            state.data = data;
            *self = state;
        }

        let Some(d) = self.data.as_ref().filter(|d| !d.lightmaps.is_empty()) else {
            return;
        };
        if !d.lightmaps.iter().all(|l| l.texels.is_empty()) {
            return;
        }

        if stream_distance > 0.0 && self.packed_v3 {
            if draws.version() != self.bounds_version {
                self.atlas_bounds.fill(None);
                for (_, r) in draws.live_records() {
                    if let Some(&i) = self.by_object.get(&r.go)
                        && r.bounds.is_valid()
                    {
                        let a = d.renderers[i].atlas as usize;
                        if let Some(slot) = self.atlas_bounds.get_mut(a) {
                            match slot {
                                Some(b) => b.encapsulate(&r.bounds),
                                None => *slot = Some(r.bounds),
                            }
                        }
                    }
                }
                self.bounds_version = draws.version();
            }
            let evict_distance = stream_distance * 1.25;
            let mut changed = false;
            for i in 0..d.lightmaps.len() {
                let Some(bounds) = self.atlas_bounds[i] else {
                    if self.atlases[i].take().is_some() {
                        changed = true;
                    }
                    continue;
                };
                let dist = distance_to_aabb(camera_pos, &bounds);
                if dist <= stream_distance && self.atlases[i].is_none() {
                    let expected = (d.lightmaps[i].width, d.lightmaps[i].height);
                    let mut uploaded = None;
                    zengine_gi_data::data::atlas_at(db, lighting_data, i, |w, h, atlas| {
                        if (w, h) == expected {
                            uploaded = upload_atlas(gpu, w, h, atlas);
                        }
                        false
                    });
                    if let Some(v) = uploaded {
                        self.atlases[i] = Some(v);
                        changed = true;
                    }
                } else if dist > evict_distance && self.atlases[i].is_some() {
                    self.atlases[i] = None;
                    changed = true;
                }
            }
            if changed {
                self.resident_version += 1;
                self.loaded_atlases = self.atlases.iter().flatten().cloned().collect();
            }
        } else if self.loaded_atlases.len() < d.lightmaps.len() {
            // Non-streaming or v2/JSON packed source: load all atlases sequentially.
            let mut next = 0usize;
            let mut uploaded = Vec::with_capacity(d.lightmaps.len());
            zengine_gi_data::data::atlases_any(db, lighting_data, |width, height, atlas| {
                let same = d.lightmaps.get(next).is_some_and(|l| (l.width, l.height) == (width, height));
                next += 1;
                let made = same.then(|| upload_atlas(gpu, width, height, atlas)).flatten();
                match made {
                    Some(v) => {
                        uploaded.push(v);
                        true
                    }
                    None => false,
                }
            });
            for (i, v) in uploaded.into_iter().enumerate() {
                self.atlases[i] = Some(v);
            }
            self.resident_version += 1;
            self.loaded_atlases = self.atlases.iter().flatten().cloned().collect();
        }
    }

    /// The lightmap of object `go` drawing `mesh` (None: not lightmapped, evicted, or baked with another mesh).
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
        let epoch = db.resolve_epoch();
        if self.resolved_meshes.0 != epoch {
            self.resolved_meshes.0 = epoch;
            self.resolved_meshes.1.clear();
        }
        let expected_ptr = match self.resolved_meshes.1.get(&e.mesh_ref) {
            Some(&ptr) => ptr,
            None => {
                let ptr = db.load_mesh(&e.mesh_ref).map(|m| Arc::as_ptr(&m) as usize);
                self.resolved_meshes.1.insert(e.mesh_ref.clone(), ptr);
                ptr
            }
        };
        if expected_ptr != Some(Arc::as_ptr(mesh) as usize) {
            return None;
        }
        let atlas = self.atlases.get(e.atlas as usize)?.as_ref()?.clone();
        let uv_index = self.renderer_uv.get(i).copied().flatten()?;
        let key = (Arc::as_ptr(mesh) as usize, uv_index);
        let lm_mesh = match self.meshes.get(&key) {
            Some(m) => m.clone(),
            None => {
                let uvs = &data.mesh_uvs[uv_index];
                if uvs.remap.iter().any(|&v| v as usize >= mesh.vertices.len()) || uvs.indices.is_empty() {
                    return None;
                }
                let src_tangents;
                let tangents = if mesh.tangents.len() == mesh.vertices.len() {
                    mesh.tangents.as_slice()
                } else {
                    src_tangents = mesh.compute_tangents();
                    src_tangents.as_slice()
                };
                if uvs.uv2.len() != uvs.remap.len() {
                    return None;
                }
                let mut vertices = Vec::with_capacity(uvs.remap.len() * 48);
                let mut charts = Vec::with_capacity(uvs.remap.len());
                let material_uvs = mesh.material_uvs();
                for (&v, &[u, t]) in uvs.remap.iter().zip(&uvs.uv2) {
                    let vi = v as usize;
                    let vert = &mesh.vertices[vi];
                    let uv1 = material_uvs.get(vi).copied().unwrap_or(vert.uv);
                    charts.push([u, t, uv1.x, uv1.y]);
                    let tan = tangents[vi];
                    for f in [
                        vert.position.x,
                        vert.position.y,
                        vert.position.z,
                        vert.normal.x,
                        vert.normal.y,
                        vert.normal.z,
                        vert.uv.x,
                        vert.uv.y,
                        tan[0],
                        tan[1],
                        tan[2],
                        tan[3],
                    ] {
                        vertices.extend_from_slice(&f.to_le_bytes());
                    }
                }
                let m = Arc::new(gpu.mesh(&vertices, &uvs.indices, bytemuck::cast_slice(&charts))?);
                self.meshes.insert(key, m.clone());
                m
            }
        };
        Some(Lightmapped { atlas, scale_offset: e.scale_offset, mesh: lm_mesh })
    }

    /// Whether object `go` has a currently resident lightmap (lightmapped draws are not instanced).
    pub(super) fn is_lightmapped(&self, go: ObjectId) -> bool {
        let Some(&i) = self.by_object.get(&go) else { return false };
        self.data.as_ref().and_then(|d| self.atlases.get(d.renderers[i].atlas as usize)).is_some_and(Option::is_some)
    }

    /// Identity of the currently loaded lighting data and atlas residency generation (0 when none).
    pub(super) fn source_key(&self) -> usize {
        if self.source == 0 { 0 } else { self.source.wrapping_mul(31).wrapping_add(self.resident_version as usize) }
    }

    /// Currently resident lightmap atlas views.
    pub(super) fn atlases(&self) -> &[View] {
        &self.loaded_atlases
    }

    /// Count of currently resident lightmap atlases.
    pub(super) fn resident_count(&self) -> usize {
        self.loaded_atlases.len()
    }
}
