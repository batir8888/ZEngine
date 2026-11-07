//! Post-processing on the engine's own D3D12 backend (backlog G-1): the HDR image of the scene pass through
//! screen-space reflections, ambient occlusion, depth of field, bloom and automatic exposure into the target, and FXAA
//! over a finished image, with wgpu's programs, constants and order of passes. Screen-space global illumination is
//! not here yet.

use super::*;
use crate::cb::PostCb;
use crate::d3d12::Bind;
use crate::renderer::frame;
use crate::target::ExposureHistory;

/// A texture of post-processing: HDR, drawn into and sampled.
struct PostTexture {
    view: Arc<d3d12::View>,
    width: u32,
    height: u32,
}

/// What post-processing draws into, made on first use and remade at another size.
#[derive(Default)]
pub(super) struct PostTextures {
    /// The scene pass's image and g-buffer.
    hdr: Option<PostTexture>,
    gbuffer: Option<PostTexture>,
    ssr: Option<PostTexture>,
    ao_a: Option<PostTexture>,
    ao_b: Option<PostTexture>,
    dof_a: Option<PostTexture>,
    dof_b: Option<PostTexture>,
    bloom_a: Option<PostTexture>,
    bloom_b: Option<PostTexture>,
}

/// The programs and state of post-processing.
pub(super) struct PostPass {
    bright: DxilProgram,
    blur: DxilProgram,
    ssao: DxilProgram,
    exposure: DxilProgram,
    composite: DxilProgram,
    copy: DxilProgram,
    ssr: DxilProgram,
    fxaa: DxilProgram,
    /// s2: linear, clamped.
    sampler: d3d12::Sampler,
    pub(super) textures: PostTextures,
    /// Advances a sixtieth of a second per post-processed frame (film grain), as on wgpu.
    time: f32,
    /// What FXAA reads: a copy of the target.
    fxaa_src: Option<RenderTarget>,
}

/// The HDR texture in `slot`, of `w` x `h`.
fn ensure(device: &d3d12::Device, slot: &mut Option<PostTexture>, w: u32, h: u32) -> Result<Arc<d3d12::View>, String> {
    let (w, h) = (w.max(1), h.max(1));
    if slot.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
        let desc = TextureDesc::d2(w, h, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
        let texture = device.create_texture(&desc)?;
        let view = Arc::new(device.create_view(&texture, &whole(&desc))?);
        *slot = Some(PostTexture { view, width: w, height: h });
    }
    Ok(slot.as_ref().expect("made").view.clone())
}

/// What a fullscreen pass draws with.
pub(super) struct Fullscreen<'a> {
    pub(super) device: &'a d3d12::Device,
    pub(super) pipelines: &'a mut d3d12::PipelineCache,
    pub(super) sampler: d3d12::Sampler,
}

impl Fullscreen<'_> {
    /// One fullscreen triangle of `program` into `target` (cleared to black first), sources bound to t0.., the
    /// constants to b3, as wgpu's `post_pass`.
    pub(super) fn pass(
        &mut self,
        list: &mut d3d12::CommandList,
        program: &DxilProgram,
        target: &d3d12::View,
        format: wgpu::TextureFormat,
        cb: &PostCb,
        srcs: &[Option<&d3d12::View>],
    ) -> Result<(), String> {
        let mut key = PipelineKey::with_id(program.id, VertexKind::None, Some(format), None);
        key.cull = None;
        list.clear(target, [0.0, 0.0, 0.0, 1.0]);
        list.set_targets(&[target], None);
        list.set_pipeline(self.pipelines.get(self.device, program, &key)?);
        list.set_constants(3, bytemuck::bytes_of(cb))?;
        let binds: Vec<Bind> = srcs.iter().map(|s| s.map_or(Bind::None, Bind::Texture)).collect();
        list.set_resources(&binds)?;
        list.set_samplers(&[self.sampler; 3])?;
        list.draw(3, 1);
        Ok(())
    }
}

impl PostPass {
    pub(super) fn new(device: &d3d12::Device) -> Result<PostPass, String> {
        let program = |ps: &str| builtin_program("VSFull", Some(ps));
        Ok(PostPass {
            bright: program("PSBright")?,
            blur: program("PSBlur")?,
            ssao: program("PSSsao")?,
            exposure: program("PSExposure")?,
            composite: program("PSComposite")?,
            copy: program("PSCopy")?,
            ssr: program("PSSsr")?,
            fxaa: program("PSFxaa")?,
            sampler: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            textures: PostTextures::default(),
            time: 0.0,
            fxaa_src: None,
        })
    }

    /// The scene pass's HDR image of `rt`'s size and, with `gbuffer`, its g-buffer.
    pub(super) fn targets(
        &mut self,
        device: &d3d12::Device,
        rt: &RenderTarget,
        gbuffer: bool,
    ) -> Result<(Arc<d3d12::View>, Option<Arc<d3d12::View>>), String> {
        let t = &mut self.textures;
        let hdr = ensure(device, &mut t.hdr, rt.width, rt.height)?;
        let g = if gbuffer { Some(ensure(device, &mut t.gbuffer, rt.width, rt.height)?) } else { None };
        Ok((hdr, g))
    }

    /// The image of the cameras before this one into `hdr` (a camera that keeps the colour).
    pub(super) fn copy_in(
        &mut self,
        list: &mut d3d12::CommandList,
        device: &d3d12::Device,
        pipelines: &mut d3d12::PipelineCache,
        rt: &RenderTarget,
        hdr: &d3d12::View,
    ) -> Result<(), String> {
        let source = rt.srgb_view.as_d3d12().ok_or("a target of another renderer")?;
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, hdr, HDR_FORMAT, &PostCb::zeroed(), &[Some(source)])
    }

    /// Post-processing of `hdr` (and the g-buffer when reflections are on) into `rt`, as wgpu's `run_post_process`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        list: &mut d3d12::CommandList,
        device: &d3d12::Device,
        pipelines: &mut d3d12::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &d3d12::View,
        gbuffer: Option<&d3d12::View>,
    ) -> Result<(), String> {
        self.time += 1.0 / 60.0;
        let depth = rt.depth_view.as_d3d12().ok_or("a target of another renderer")?.clone();
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        let time = self.time;
        let t = &mut self.textures;
        let params = |t: &PostTextures, rt: &RenderTarget, flags, tx, ty, dx, dy| {
            let ssr = vp.post.ssr && t.ssr.is_some();
            frame::post_constants(vp, rt, flags, (tx, ty, dx, dy), time, ssr)
        };
        let none = (false, false, false);
        if vp.post.auto_exposure {
            let now = std::time::Instant::now();
            let mut history = match rt.exposure.take() {
                Some(e) if e.camera == vp.history => e,
                _ => ExposureHistory {
                    textures: [exposure_texture(device)?, exposure_texture(device)?],
                    current: 0,
                    camera: vp.history,
                    last: None,
                },
            };
            // At once in a view's first frame.
            let adapt =
                history.last.map_or(1.0, |t| 1.0 - (-now.duration_since(t).as_secs_f32() * EXPOSURE_SPEED).exp());
            let write = 1 - history.current;
            let c = params(t, rt, none, adapt, 0.0, 0.0, 0.0);
            let view = |v: &View| v.as_d3d12().cloned().ok_or("a texture of another renderer");
            let (old, new) = (view(&history.textures[history.current])?, view(&history.textures[write])?);
            fs.pass(list, &self.exposure, &new, HDR_FORMAT, &c, &[Some(hdr), Some(&old)])?;
            history.current = write;
            history.last = Some(now);
            rt.exposure = Some(history);
        }
        let blur = |fs: &mut Fullscreen<'_>,
                    list: &mut d3d12::CommandList,
                    t: &PostTextures,
                    (a, b): (&d3d12::View, &d3d12::View),
                    size: (u32, u32),
                    iterations: usize,
                    flags: (bool, bool, bool)|
         -> Result<(), String> {
            let (tx, ty) = (1.0 / size.0.max(1) as f32, 1.0 / size.1.max(1) as f32);
            for _ in 0..iterations {
                let c = params(t, rt, flags, tx, ty, 1.0, 0.0);
                fs.pass(list, &self.blur, b, HDR_FORMAT, &c, &[Some(a), None, Some(&depth)])?;
                let c = params(t, rt, flags, tx, ty, 0.0, 1.0);
                fs.pass(list, &self.blur, a, HDR_FORMAT, &c, &[Some(b), None, Some(&depth)])?;
            }
            Ok(())
        };
        // Screen-space reflections: the reflected colour and its weight, blended in the composite.
        let ssr = match gbuffer.filter(|_| vp.post.ssr) {
            Some(g) => {
                let div = if vp.post.ssr_half { 2 } else { 1 };
                let a = ensure(device, &mut t.ssr, rt.width / div, rt.height / div)?;
                let c = params(t, rt, none, 0.0, 0.0, 0.0, 0.0);
                fs.pass(list, &self.ssr, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth), None, None, Some(g)])?;
                Some(a)
            }
            None => None,
        };
        let half = (rt.width / 2, rt.height / 2);
        let texel = (1.0 / rt.width as f32, 1.0 / rt.height as f32);
        // Ambient occlusion (half resolution, blurred).
        let ao = if vp.post.ssao {
            let a = ensure(device, &mut t.ao_a, half.0, half.1)?;
            let b = ensure(device, &mut t.ao_b, half.0, half.1)?;
            let c = params(t, rt, none, 0.0, 0.0, 0.0, 0.0);
            fs.pass(list, &self.ssao, &a, HDR_FORMAT, &c, &[None, None, Some(&depth)])?;
            blur(&mut fs, list, t, (&a, &b), half, 1, none)?;
            Some(a)
        } else {
            None
        };
        // Depth of field: a blurred half-resolution copy of the image.
        let dof = if vp.post.dof {
            let a = ensure(device, &mut t.dof_a, half.0, half.1)?;
            let b = ensure(device, &mut t.dof_b, half.0, half.1)?;
            let flags = (false, ao.is_some(), false);
            let c = params(t, rt, flags, texel.0, texel.1, 0.0, 0.0);
            fs.pass(list, &self.blur, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth)])?; // downsample
            blur(&mut fs, list, t, (&a, &b), half, 3, flags)?;
            Some(a)
        } else {
            None
        };
        let bloom = if vp.post.bloom {
            let a = ensure(device, &mut t.bloom_a, half.0, half.1)?;
            let b = ensure(device, &mut t.bloom_b, half.0, half.1)?;
            let flags = (false, ao.is_some(), dof.is_some());
            let c = params(t, rt, flags, texel.0, texel.1, 0.0, 0.0);
            fs.pass(list, &self.bright, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth)])?;
            blur(&mut fs, list, t, (&a, &b), half, 2, flags)?;
            Some(a)
        } else {
            None
        };
        let c = params(t, rt, (bloom.is_some(), ao.is_some(), dof.is_some()), 0.0, 0.0, 0.0, 0.0);
        let target = rt.srgb_view.as_d3d12().ok_or("a target of another renderer")?;
        let adapted = match rt.exposure.as_ref().filter(|_| vp.post.auto_exposure) {
            Some(e) => Some(e.textures[e.current].as_d3d12().ok_or("a texture of another renderer")?),
            None => None,
        };
        let srcs = [
            Some(hdr),
            bloom.as_deref(),
            Some(&*depth),
            ao.as_deref(),
            dof.as_deref(),
            ssr.as_deref(),
            adapted.map(|v| &**v),
        ];
        fs.pass(list, &self.composite, target, COLOR_SRGB, &c, &srcs)
    }

    /// FXAA over the finished image of `rt`: copied to a scratch target, filtered back into it, as on wgpu.
    pub(super) fn fxaa(
        &mut self,
        list: &mut d3d12::CommandList,
        device: &d3d12::Device,
        pipelines: &mut d3d12::PipelineCache,
        rt: &RenderTarget,
    ) -> Result<(), String> {
        let src = match self.fxaa_src.take() {
            Some(t) if (t.width, t.height) == (rt.width, rt.height) => t,
            _ => RenderTarget::new_d3d12(device, rt.width, rt.height)?,
        };
        let mut c = PostCb::zeroed();
        c.v[10..12].copy_from_slice(&[1.0 / rt.width.max(1) as f32, 1.0 / rt.height.max(1) as f32]);
        let view = |v: &View| v.as_d3d12().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(&src.unorm_view)?, view(&rt.unorm_view)?);
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, &from, src.unorm_format, &c, &[Some(&to)])?;
        fs.pass(list, &self.fxaa, &to, rt.unorm_format, &c, &[Some(&from)])?;
        self.fxaa_src = Some(src);
        Ok(())
    }
}

/// A texture of automatic exposure's state: one HDR pixel.
fn exposure_texture(device: &d3d12::Device) -> Result<View, String> {
    let desc = TextureDesc::d2(1, 1, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    Ok(View::d3d12(Arc::new(device.create_view(&texture, &whole(&desc))?)))
}
