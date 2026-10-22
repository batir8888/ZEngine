//! Baked lighting (FR-GFX-09): the scene's light probe grid as three 3D textures (red, green, blue: the constant
//! and the normal's x, y, z) that the shaders sample per pixel for the ambient light.

use std::sync::Arc;

use wgpu::util::DeviceExt;
use zengine_assets::AssetDatabase;
use zengine_gi::{LightingData, ProbeGrid};
use zengine_scene::Scene;

use super::{Renderer, ViewParams};
use crate::cb::FrameCb;
use crate::resources::{View, f16_bits};

/// The uploaded probe grid of a view.
pub(super) struct GiVolume {
    /// The lighting data (address) and the grid it came from.
    source: (usize, usize),
    pub(super) views: [View; 3],
}

/// The grid around `pos`, else the nearest one.
fn grid_for(data: &LightingData, pos: zengine_math::Vec3) -> Option<usize> {
    let dist = |g: &ProbeGrid| {
        let b = &g.bounds;
        let d = (b.min - pos).max(pos - b.max).max(zengine_math::Vec3::ZERO);
        d.length()
    };
    (0..data.probe_grids.len()).min_by(|&a, &b| dist(&data.probe_grids[a]).total_cmp(&dist(&data.probe_grids[b])))
}

impl Renderer {
    /// Uploads the probe grid this view uses (once per lighting data) and fills its frame constants; the views of
    /// its textures, None without baked probes.
    pub(super) fn update_gi(
        &mut self,
        db: &AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        f: &mut FrameCb,
    ) -> Option<[View; 3]> {
        let data = zengine_gi::data::load(db, &scene.settings.lighting_data)?;
        let gi = grid_for(&data, vp.camera_pos)?;
        let key = (Arc::as_ptr(&data) as usize, gi);
        if self.gi.as_ref().is_none_or(|g| g.source != key) {
            self.gi = Some(GiVolume { source: key, views: self.upload_grid(&data.probe_grids[gi]) });
        }
        let g = &data.probe_grids[gi];
        let s = g.spacing();
        f.gi_min = [g.bounds.min.x, g.bounds.min.y, g.bounds.min.z, s.x.min(s.y).min(s.z)];
        f.gi_max = [g.bounds.max.x, g.bounds.max.y, g.bounds.max.z, 0.0];
        f.gi_params = [1.0, g.counts[0] as f32, g.counts[1] as f32, g.counts[2] as f32];
        self.gi.as_ref().map(|g| g.views.clone())
    }

    fn upload_grid(&self, g: &ProbeGrid) -> [View; 3] {
        let [nx, ny, nz] = g.counts;
        [0, 1, 2].map(|ch| {
            let mut bytes = Vec::with_capacity(g.probes.len() * 8);
            for p in &g.probes {
                for v in &p[ch * 4..ch * 4 + 4] {
                    bytes.extend_from_slice(&f16_bits(*v).to_le_bytes());
                }
            }
            let t = self.gpu.device.create_texture_with_data(
                &self.gpu.queue,
                &wgpu::TextureDescriptor {
                    label: Some("light probes"),
                    size: wgpu::Extent3d { width: nx, height: ny, depth_or_array_layers: nz },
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
        })
    }
}
