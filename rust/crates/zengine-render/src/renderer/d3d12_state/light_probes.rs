//! Light probes on the engine's own D3D12 backend (backlog G-1): the textures of baked and real-time probes
//! ([`crate::renderer::gi`], [`crate::renderer::dynamic_gi`]), made and written by the scene pass's list.

use super::*;
use crate::renderer::gi::ProbeGpu;
use crate::rhi::Dimension;

/// The three probe textures, as the scene pass binds them (t21, t22, t23).
pub(super) type ProbeViews = Arc<[d3d12::View; 3]>;

/// The largest side of a 3D texture (`D3D12_REQ_TEXTURE3D_U_V_OR_W_DIMENSION`).
const LIMIT_3D: u32 = 2048;

/// [`ProbeGpu`] on D3D12, through the frame's list; the first failure kept for the pass to return.
pub(super) struct D3d12Probes<'a> {
    pub(super) device: &'a d3d12::Device,
    pub(super) list: &'a mut d3d12::CommandList,
    pub(super) failed: Option<String>,
}

impl D3d12Probes<'_> {
    fn try_make(&mut self, size: [u32; 3], data: &[Vec<u8>; 3]) -> Result<ProbeViews, String> {
        let [width, height, depth] = size;
        let desc = TextureDesc {
            width,
            height,
            layers: depth,
            mips: 1,
            format: Format::Rgba16Float,
            dimension: Dimension::D3,
            usage: Usage::SAMPLED,
            other_format: false,
        };
        let mut views = Vec::with_capacity(3);
        for bytes in data {
            let texture = self.device.create_texture(&desc)?;
            self.list.write_texture(&texture, 0, 0, bytes)?;
            views.push(self.device.create_view(&texture, &whole(&desc))?);
        }
        let views: [d3d12::View; 3] = views.try_into().map_err(|_| "three probe textures")?;
        Ok(Arc::new(views))
    }
}

impl ProbeGpu for D3d12Probes<'_> {
    type Textures = ProbeViews;

    fn limit(&self) -> u32 {
        LIMIT_3D
    }

    fn make(&mut self, _label: &str, size: [u32; 3], data: [Vec<u8>; 3]) -> Option<ProbeViews> {
        self.try_make(size, &data).inspect_err(|e| _ = self.failed.get_or_insert_with(|| e.clone())).ok()
    }

    fn write(&mut self, textures: &ProbeViews, ch: usize, x: u32, size: [u32; 3], bytes: &[u8]) {
        if let Err(e) = self.list.write_texture_box(&textures[ch], [x, 0, 0], size, bytes) {
            self.failed.get_or_insert(e);
        }
    }
}
