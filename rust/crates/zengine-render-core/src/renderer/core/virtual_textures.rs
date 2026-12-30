//! Virtual textures on the engine's own backends: the GPU's side of [`super::super::vt`]. What a texture's first use in a
//! view needs is written on the view's list, the tiles the feedback asks for on a list of their own before it.

use std::sync::Arc;

use super::*;
use crate::renderer::vt::{VirtualTexturing, VtGpu};
use crate::rhi::{BufferRange, BufferUsage, Filter, Format, SamplerDesc, TextureDesc, Usage, ViewDesc};

enum Reading {
    /// Copied on a list that is not submitted yet.
    Copied,
    /// Ready once the GPU reaches this value.
    Submitted(u64),
}

struct Resources<B: RenderBackend> {
    /// The cache: sRGB and linear views.
    cache: Option<(View, View)>,
    /// The feedback buffer and its words.
    feedback: Option<(Arc<B::Buffer>, u32)>,
    readback: Option<(B::Buffer, Reading)>,
    spare: Option<B::Buffer>,
    /// s14: filtering between the texels of a tile.
    sampler: Option<B::Sampler>,
}

impl<B: RenderBackend> Default for Resources<B> {
    fn default() -> Self {
        Self { cache: None, feedback: None, readback: None, spare: None, sampler: None }
    }
}

struct Gpu<'a, B: RenderBackend> {
    device: &'a B::Device,
    list: &'a mut B::CommandList,
    resources: &'a mut Resources<B>,
    failed: Option<String>,
}

impl<B: RenderBackend> Gpu<'_, B> {
    fn checked<R>(&mut self, result: Result<R, String>) -> Option<R> {
        result.map_err(|e| self.failed = Some(e)).ok()
    }
}

impl<B: RenderBackend> VtGpu for Gpu<'_, B> {
    type Table = B::Texture;

    fn create_table(&mut self, dims: [u32; 2], levels: u32) -> Option<(B::Texture, View)> {
        let mut desc = TextureDesc::d2(dims[0], dims[1], Format::R32Uint, Usage::SAMPLED);
        desc.mips = levels;
        let table = self.device.create_texture(&desc);
        let table = self.checked(table)?;
        let view = self.device.create_view(&table, &whole(&desc));
        let view = self.checked(view)?;
        Some((table, View::own(Arc::new(view))))
    }

    fn create_cache(&mut self, size: u32) -> Option<()> {
        let mut desc = TextureDesc::d2(size, size, Format::Rgba8UnormSrgb, Usage::SAMPLED);
        desc.other_format = true;
        let texture = self.device.create_texture(&desc);
        let texture = self.checked(texture)?;
        let srgb = self.device.create_view(&texture, &whole(&desc));
        let srgb = self.checked(srgb)?;
        let linear = self.device.create_view(&texture, &ViewDesc { format: Some(Format::Rgba8Unorm), ..whole(&desc) });
        let linear = self.checked(linear)?;
        self.resources.cache = Some((View::own(Arc::new(srgb)), View::own(Arc::new(linear))));
        Some(())
    }

    fn ensure_feedback(&mut self, need: u32) {
        if self.resources.feedback.as_ref().is_none_or(|f| f.1 < need) {
            let words = need.next_power_of_two().max(4096);
            let buffer = self.device.create_buffer(words as u64 * 4, BufferUsage::STORAGE);
            if let Some(buffer) = self.checked(buffer) {
                self.resources.feedback = Some((Arc::new(buffer), words));
                self.resources.spare = None;
            }
        }
    }

    fn write_tile(&mut self, x: u32, y: u32, size: u32, texels: &[u8]) {
        let Some(view) = self.resources.cache.as_ref().and_then(|(srgb, _)| srgb.as_own::<B>()).cloned() else {
            return;
        };
        let written = self.list.write_texture_box(&view, [x, y, 0], [size, size, 1], texels);
        self.checked(written);
    }

    fn write_table(&mut self, table: &B::Texture, level: u32, _size: [u32; 2], pages: &[u32]) {
        let written = self.list.write_texture(table, level, 0, bytemuck::cast_slice(pages));
        self.checked(written);
    }

    fn read_feedback(&mut self) -> Option<Vec<u32>> {
        let Some((_, Reading::Submitted(value))) = &self.resources.readback else { return None };
        if !self.device.reached(*value) {
            return None;
        }
        let (buffer, _) = self.resources.readback.take().expect("readback");
        let bytes = self.device.read_buffer_now(&buffer);
        let words = self.checked(bytes).map_or_else(Vec::new, |b| bytemuck::pod_collect_to_vec(&b));
        self.resources.spare = Some(buffer);
        Some(words)
    }

    fn restart_feedback(&mut self, read: Option<u32>) {
        let Some((feedback, words)) = self.resources.feedback.clone() else { return };
        if let Some(n) = read {
            let bytes = n as u64 * 4;
            let spare = self.resources.spare.take().filter(|b| b.size() >= bytes);
            let buffer = match spare {
                Some(b) => b,
                None => {
                    let buffer = self.device.create_buffer(words as u64 * 4, BufferUsage::MAP_READ);
                    let Some(buffer) = self.checked(buffer) else { return };
                    buffer
                }
            };
            self.list.copy_buffer(&feedback, 0, &buffer, 0, bytes);
            self.resources.readback = Some((buffer, Reading::Copied));
        }
        // Native GPU clear instead of heap-allocating and uploading a zero Vec<u8> every frame (backlog G-17.2).
        let cleared = self.list.clear_buffer(&feedback, 0, words as u64 * 4);
        self.checked(cleared);
    }
}

/// Virtual texturing on the GPU.
pub(super) struct VirtualTextures<B: RenderBackend> {
    pub policy: VirtualTexturing<B::Texture>,
    resources: Resources<B>,
}

impl<B: RenderBackend> Default for VirtualTextures<B> {
    fn default() -> Self {
        Self { policy: VirtualTexturing::default(), resources: Resources::default() }
    }
}

impl<B: RenderBackend> VirtualTextures<B> {
    /// Records VT feedback readback / tile uploads / page-table updates directly onto the frame's `list` (no extra
    /// per-frame `device.submit`, backlog G-17.2). Call [`Self::submitted`] with the frame's fence value after submit.
    pub fn update(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<(), String> {
        if !self.policy.active() {
            return Ok(());
        }
        let mut gpu = Gpu { device, list, resources: &mut self.resources, failed: None };
        self.policy.update(&mut gpu);
        gpu.failed.map_or(Ok(()), Err)
    }

    /// Marks any feedback readback copy recorded during [`Self::update`] as submitted at `fence`.
    pub fn submitted(&mut self, fence: u64) {
        if let Some((_, reading @ Reading::Copied)) = &mut self.resources.readback {
            *reading = Reading::Submitted(fence);
        }
    }

    /// The page table and the constants of the property showing `tex` (white when it cannot be virtual).
    pub fn property(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        tex: Option<Arc<Texture>>,
    ) -> Result<Option<(View, [f32; 4])>, String> {
        let mut gpu = Gpu { device, list, resources: &mut self.resources, failed: None };
        let shown = tex.and_then(|t| self.policy.virtual_texture(&t, &mut gpu)).or_else(|| {
            let white = self.policy.default_texture("white");
            self.policy.virtual_texture(&white, &mut gpu)
        });
        gpu.failed.map_or(Ok(shown), Err)
    }

    /// The views of the cache (sRGB, linear) and its sampler.
    pub fn cache(&mut self, device: &B::Device) -> Result<Option<(View, View, B::Sampler)>, String> {
        let Some((srgb, linear)) = self.resources.cache.clone() else { return Ok(None) };
        let sampler = match self.resources.sampler {
            Some(s) => s,
            None => *self
                .resources
                .sampler
                .insert(device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?),
        };
        Ok(Some((srgb, linear, sampler)))
    }

    /// The buffer of u1, which shaders mark the pages they sample in.
    pub fn feedback(&self) -> Option<Arc<B::Buffer>> {
        self.resources.feedback.as_ref().map(|f| f.0.clone())
    }
}

/// Lets the next draws mark the pages they sample in `feedback` (u1).
pub(super) fn bind_feedback<B: RenderBackend>(list: &mut B::CommandList, feedback: &B::Buffer) -> Result<(), String> {
    let range = BufferRange { offset: 0, size: feedback.size(), stride: 4 };
    list.set_unordered_storage(&[Bind::None, Bind::Buffer(feedback, range)])
}
