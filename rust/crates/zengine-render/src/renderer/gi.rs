//! Baked lighting (FR-GFX-09): the scene's light probe grids, side by side in three 3D textures (red, green, blue: the
//! constant and the normal's x, y, z) that the shaders sample per pixel for the ambient light.

use std::sync::Arc;

use wgpu::util::DeviceExt;
use zengine_assets::AssetDatabase;
use zengine_core::log_warn;
use zengine_gi::{LightingData, ProbeGrid};
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::ProbeVolume;

use super::{ViewParams, WgpuState};
use crate::cb::{FrameCb, VIEW_GRIDS};
use crate::resources::{View, f16_bits};

/// The uploaded probe grids of a lighting data.
pub(super) struct GiVolume {
    data: Arc<LightingData>,
    /// Column of the first probe of each grid; None when it did not fit in the textures.
    columns: Vec<Option<u32>>,
    size: [u32; 3],
    pub(super) views: [View; 3],
}

/// Distance from `pos` to the box of a grid.
fn distance(g: &ProbeGrid, pos: Vec3) -> f32 {
    (g.bounds.min - pos).max(pos - g.bounds.max).max(Vec3::ZERO).length()
}

/// Where grids overlap, the one with the least space per probe wins, then the smaller box.
fn fineness(g: &ProbeGrid) -> (f32, f32) {
    let (s, d) = (g.spacing(), g.bounds.max - g.bounds.min);
    (s.x * s.y * s.z, d.x * d.y * d.z)
}

/// The grids a view uses: the nearest to `pos`, finest first.
fn view_grids(data: &LightingData, columns: &[Option<u32>], pos: Vec3) -> Vec<usize> {
    let mut grids: Vec<usize> = (0..data.probe_grids.len()).filter(|&i| columns[i].is_some()).collect();
    grids.sort_by(|&a, &b| distance(&data.probe_grids[a], pos).total_cmp(&distance(&data.probe_grids[b], pos)));
    grids.truncate(VIEW_GRIDS);
    grids.sort_by(|&a, &b| {
        let (a, b) = (fineness(&data.probe_grids[a]), fineness(&data.probe_grids[b]));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    grids
}

/// How far from a surface a grid is sampled per axis, in world units: from its volume, while the scene still has it.
/// Per axis because large volumes have their probes further apart across than upwards.
fn normal_bias(scene: &Scene, g: &ProbeGrid) -> [f32; 4] {
    let s = g.spacing();
    let volume = scene.view::<ProbeVolume>().iter().find(|&&cid| scene.component_owner(cid) == Some(g.object));
    let share = volume
        .and_then(|&cid| scene.get_as::<ProbeVolume>(cid))
        .map_or_else(|| ProbeVolume::default().normal_bias, |v| v.normal_bias);
    [share * s.x, share * s.y, share * s.z, 0.0]
}

impl WgpuState {
    /// Uploads the probe grids (once per lighting data) and fills the frame constants of the view; the views of the
    /// textures, None without baked probes.
    pub(super) fn update_gi(
        &mut self,
        db: &AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        f: &mut FrameCb,
    ) -> Option<[View; 3]> {
        let data = zengine_gi::data::load(db, &scene.settings.lighting_data)?;
        if data.probe_grids.is_empty() {
            return None;
        }
        if self.gi.as_ref().is_none_or(|g| !Arc::ptr_eq(&g.data, &data)) {
            self.gi = Some(self.upload_grids(data));
        }
        let gi = self.gi.as_ref()?;
        let grids = view_grids(&gi.data, &gi.columns, vp.camera_pos);
        for (at, &i) in grids.iter().enumerate() {
            let g = &gi.data.probe_grids[i];
            let s = g.spacing();
            let column = gi.columns[i].unwrap_or(0);
            let [w, h, d] = gi.size.map(|v| v as f32);
            f.gi_min[at] = [g.bounds.min.x, g.bounds.min.y, g.bounds.min.z, s.x.min(s.y).min(s.z)];
            f.gi_max[at] = [g.bounds.max.x, g.bounds.max.y, g.bounds.max.z, 0.0];
            f.gi_bias[at] = normal_bias(scene, g);
            f.gi_first[at] = [(column as f32 + 0.5) / w, 0.5 / h, 0.5 / d, 0.0];
            f.gi_extent[at] =
                [(g.counts[0] - 1) as f32 / w, (g.counts[1] - 1) as f32 / h, (g.counts[2] - 1) as f32 / d, 0.0];
        }
        f.gi_count = [grids.len() as f32, 0.0, 0.0, 0.0];
        Some(gi.views.clone())
    }

    fn upload_grids(&self, data: Arc<LightingData>) -> GiVolume {
        let limit = self.gpu.device.limits().max_texture_dimension_3d;
        let mut columns = Vec::with_capacity(data.probe_grids.len());
        let mut size = [0u32, 1, 1];
        for g in &data.probe_grids {
            let [nx, ny, nz] = g.counts;
            let fits = size[0] + nx <= limit && ny <= limit && nz <= limit;
            if !fits {
                log_warn!("Light probes: a grid of {nx} x {ny} x {nz} does not fit in {limit} texels, left out");
            }
            columns.push(fits.then_some(size[0]));
            if fits {
                size = [size[0] + nx, size[1].max(ny), size[2].max(nz)];
            }
        }
        let [w, h, d] = [size[0].max(1), size[1], size[2]];
        let views = [0, 1, 2].map(|ch| {
            let mut bytes = vec![0u8; (w * h * d) as usize * 8];
            for (g, column) in data.probe_grids.iter().zip(&columns) {
                let Some(column) = column else { continue };
                for k in 0..g.counts[2] {
                    for j in 0..g.counts[1] {
                        for i in 0..g.counts[0] {
                            let p = &g.probes[g.index(i, j, k)];
                            let at = (((k * h + j) * w + column + i) * 8) as usize;
                            for (c, v) in p[ch * 4..ch * 4 + 4].iter().enumerate() {
                                bytes[at + c * 2..at + c * 2 + 2].copy_from_slice(&f16_bits(*v).to_le_bytes());
                            }
                        }
                    }
                }
            }
            let t = self.gpu.device.create_texture_with_data(
                &self.gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some("light probes"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: d },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &bytes,
            );
            View::new(t.create_view(&Default::default()))
        });
        GiVolume { data, columns, size: [w, h, d], views }
    }
}
