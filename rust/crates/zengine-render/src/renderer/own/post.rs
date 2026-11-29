//! Post-processing on the engine's own backends (backlog G-1): the HDR image of the scene pass through
//! screen-space reflections, ambient occlusion, depth of field, bloom and automatic exposure into the target, and FXAA
//! or SMAA over a finished image; screen-space global illumination
//! first, its trace denoised over the frames of the target's history.

use super::*;
use crate::cb::{FrameCb, PostCb};
use crate::renderer::frame;
use crate::rhi;
use crate::target::ExposureHistory;
use gpu::Bind;

/// A texture of post-processing: HDR, drawn into and sampled.
struct PostTexture {
    view: Arc<gpu::View>,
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
    /// Global illumination: the scene pass's indirect light and what bounced light multiplies; at the trace's size
    /// the depth and normals it steps over, its result and a scratch pair of the filter; the corrected image.
    gi_indirect: Option<PostTexture>,
    gi_diffuse: Option<PostTexture>,
    gi_depth: Option<PostTexture>,
    gi_trace: [Option<PostTexture>; 2],
    gi_filter: [Option<PostTexture>; 2],
    gi_resolved: Option<PostTexture>,
    /// SMAA: the edges found and how neighbours blend across them.
    smaa_edges: Option<PostTexture>,
    smaa_weights: Option<PostTexture>,
}

/// What screen-space global illumination takes from the scene pass: its two targets, the frame's constants and the
/// light probes of the frame (bent normals turn their light).
pub(super) struct GiInputs<'a> {
    pub(super) indirect: &'a gpu::View,
    pub(super) diffuse: &'a gpu::View,
    pub(super) frame: &'a FrameCb,
    pub(super) probes: Option<&'a [gpu::View; 3]>,
}

/// The programs and state of post-processing.
pub(super) struct PostPass {
    bright: Program,
    blur: Program,
    ssao: Program,
    exposure: Program,
    composite: Program,
    copy: Program,
    /// FidelityFX Super Resolution 1: the upscale and the sharpening.
    easu: Program,
    rcas: Program,
    ssr: Program,
    fxaa: Program,
    smaa_edges: Program,
    smaa_weights: Program,
    smaa_blend: Program,
    /// Global illumination: the trace's depth, the trace, the temporal and spatial filters (two targets each) and
    /// the resolve.
    gi_depth: Program,
    gi_trace: Program,
    gi_temporal: Program,
    gi_spatial: Program,
    gi_resolve: Program,
    /// s2: linear, clamped.
    sampler: gpu::Sampler,
    pub(super) textures: PostTextures,
    /// Advances a sixtieth of a second per post-processed frame (film grain).
    time: f32,
    /// What FXAA and SMAA read: a copy of the target.
    aa_src: Option<RenderTarget>,
    /// The upscaled image FSR sharpens.
    fsr_mid: Option<RenderTarget>,
}

/// The HDR texture in `slot`, of `w` x `h`.
fn ensure(device: &gpu::Device, slot: &mut Option<PostTexture>, w: u32, h: u32) -> Result<Arc<gpu::View>, String> {
    ensure_format(device, slot, w, h, Format::Rgba16Float)
}

/// The texture in `slot`, of `w` x `h` (a slot keeps one format).
fn ensure_format(
    device: &gpu::Device,
    slot: &mut Option<PostTexture>,
    w: u32,
    h: u32,
    format: Format,
) -> Result<Arc<gpu::View>, String> {
    let (w, h) = (w.max(1), h.max(1));
    if slot.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
        let desc = TextureDesc::d2(w, h, format, Usage::RENDER_TARGET | Usage::SAMPLED);
        let texture = device.create_texture(&desc)?;
        let view = Arc::new(device.create_view(&texture, &whole(&desc))?);
        *slot = Some(PostTexture { view, width: w, height: h });
    }
    Ok(slot.as_ref().expect("made").view.clone())
}

/// What a fullscreen pass draws with.
pub(super) struct Fullscreen<'a> {
    pub(super) device: &'a gpu::Device,
    pub(super) pipelines: &'a mut gpu::PipelineCache,
    pub(super) sampler: gpu::Sampler,
}

impl Fullscreen<'_> {
    /// One fullscreen triangle of `program` into `target` (cleared to black first), sources bound to t0.., the
    /// constants to b3.
    pub(super) fn pass(
        &mut self,
        list: &mut gpu::CommandList,
        program: &Program,
        target: &gpu::View,
        format: rhi::Format,
        cb: &PostCb,
        srcs: &[Option<&gpu::View>],
    ) -> Result<(), String> {
        self.pass_with(list, program, &[target], format, cb, srcs, None)
    }

    /// [`Fullscreen::pass`] into several `targets` of `format`, and the frame's constants to b0 (with the sampler of
    /// light probes, s3) where the program reads them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pass_with(
        &mut self,
        list: &mut gpu::CommandList,
        program: &Program,
        targets: &[&gpu::View],
        format: rhi::Format,
        cb: &PostCb,
        srcs: &[Option<&gpu::View>],
        frame: Option<&FrameCb>,
    ) -> Result<(), String> {
        let mut key = PipelineKey::with_id(program.id, VertexKind::None, Some(format), None);
        key.cull = rhi::Cull::None;
        if targets.len() > 1 {
            key.gbuffer = Some(format);
            key.depth_mode = DepthMode::TestWrite; // what lets the second target be written
        }
        for target in targets {
            list.clear(target, [0.0, 0.0, 0.0, 1.0]);
        }
        list.set_targets(targets, None);
        list.set_pipeline(self.pipelines.get(self.device, program, &key)?);
        list.set_constants(3, bytemuck::bytes_of(cb))?;
        if let Some(f) = frame {
            list.set_constants(0, bytemuck::bytes_of(f))?;
        }
        let binds: Vec<Bind> = srcs.iter().map(|s| s.map_or(Bind::None, Bind::Texture)).collect();
        list.set_resources(&binds)?;
        list.set_samplers(&[self.sampler; 4])?;
        list.draw(3, 1);
        Ok(())
    }
}

impl PostPass {
    pub(super) fn new(device: &gpu::Device) -> Result<PostPass, String> {
        let program = |ps: &str| builtin_program("VSFull", Some(ps));
        Ok(PostPass {
            bright: program("PSBright")?,
            blur: program("PSBlur")?,
            ssao: program("PSSsao")?,
            exposure: program("PSExposure")?,
            composite: program("PSComposite")?,
            copy: program("PSCopy")?,
            easu: program("PSEasu")?,
            rcas: program("PSRcas")?,
            ssr: program("PSSsr")?,
            fxaa: program("PSFxaa")?,
            smaa_edges: program("PSSmaaEdges")?,
            smaa_weights: program("PSSmaaWeights")?,
            smaa_blend: program("PSSmaaBlend")?,
            gi_depth: program("PSGiDepth")?,
            gi_trace: Program { outputs: 2, ..program("PSGiTrace")? },
            gi_temporal: Program { outputs: 2, ..program("PSGiTemporal")? },
            gi_spatial: Program { outputs: 2, ..program("PSGiSpatial")? },
            gi_resolve: program("PSGiResolve")?,
            sampler: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            textures: PostTextures::default(),
            time: 0.0,
            aa_src: None,
            fsr_mid: None,
        })
    }

    /// Upscales `src` into `dst`: FidelityFX Super Resolution 1 (EASU, then RCAS sharpening by
    /// `sharpness` stops, 0 the sharpest) when `fsr`, else bilinear. Both hold encoded (sRGB) colours.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upscale(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        src: &RenderTarget,
        dst: &RenderTarget,
        fsr: bool,
        sharpness: f32,
    ) -> Result<(), String> {
        let mut p = PostCb::zeroed();
        p.v[8..12].copy_from_slice(&[
            src.width as f32 / dst.width.max(1) as f32,
            src.height as f32 / dst.height.max(1) as f32,
            1.0 / src.width.max(1) as f32,
            1.0 / src.height.max(1) as f32,
        ]);
        p.v[12] = (-sharpness.max(0.0)).exp2();
        p.v[36..38].copy_from_slice(&[src.width as f32, src.height as f32]);
        let view = |rt: &RenderTarget| rt.unorm_view.as_own().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(src)?, view(dst)?);
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        if fsr {
            let mid = match self.fsr_mid.take() {
                Some(rt) if (rt.width, rt.height) == (dst.width, dst.height) => rt,
                _ => render_target(device, dst.width, dst.height)?,
            };
            let between = view(&mid)?;
            fs.pass(list, &self.easu, &between, mid.unorm_format, &p, &[Some(&from)])?;
            // RCAS reads the upscaled image at its own size.
            let mut q = p;
            q.v[36..38].copy_from_slice(&[dst.width as f32, dst.height as f32]);
            fs.pass(list, &self.rcas, &to, dst.unorm_format, &q, &[Some(&between)])?;
            self.fsr_mid = Some(mid);
        } else {
            fs.pass(list, &self.copy, &to, dst.unorm_format, &p, &[Some(&from)])?;
        }
        Ok(())
    }

    /// The scene pass's HDR image of `rt`'s size and, with `gbuffer`, its g-buffer.
    #[allow(clippy::type_complexity)]
    pub(super) fn targets(
        &mut self,
        device: &gpu::Device,
        rt: &RenderTarget,
        gbuffer: bool,
        gi: bool,
    ) -> Result<(Arc<gpu::View>, Option<Arc<gpu::View>>, Option<[Arc<gpu::View>; 2]>), String> {
        let t = &mut self.textures;
        let (w, h) = (rt.width, rt.height);
        let hdr = ensure(device, &mut t.hdr, w, h)?;
        let g = if gbuffer || gi { Some(ensure(device, &mut t.gbuffer, w, h)?) } else { None };
        let gi = if gi {
            Some([ensure(device, &mut t.gi_indirect, w, h)?, ensure(device, &mut t.gi_diffuse, w, h)?])
        } else {
            None
        };
        Ok((hdr, g, gi))
    }

    /// Screen-space ray-traced global illumination: traces at the preset's
    /// size, denoises over the frames of `rt`'s history and returns the image with its indirect light corrected.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn global_illumination(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &gpu::View,
        gbuffer: &gpu::View,
        gi: &GiInputs<'_>,
    ) -> Result<Arc<gpu::View>, String> {
        let post = &vp.post;
        let (divisor, _, _) = post.ssrtgi_quality();
        let (w, h) = ((rt.width / divisor).max(1), (rt.height / divisor).max(1));
        let g = frame::gi_frame(&mut rt.gi_history, vp, rt.has_prev, (w, h), || gi_texture(device, w, h))?;
        let depth = rt.depth_view.as_own().ok_or("a target of another renderer")?.clone();
        let (time, ssr) = (self.time, post.ssr && self.textures.ssr.is_some());
        let constants = |spread: f32| {
            let mut p = frame::post_constants(vp, rt, (false, false, false), (0.0, 0.0, 0.0, 0.0), time, ssr);
            p.gi = frame::gi_constants(vp, &g, (w, h), spread);
            p
        };
        let t = &mut self.textures;
        let [trace_a, trace_b] = &mut t.gi_trace;
        let trace = [ensure(device, trace_a, w, h)?, ensure(device, trace_b, w, h)?];
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        let c = constants(1.0);
        // The rays step over depth and normals gathered at the trace's size: a quarter of the memory to read.
        let march = ensure(device, &mut t.gi_depth, w, h)?;
        let srcs = [None, None, Some(&*depth), None, None, Some(gbuffer), Some(gi.diffuse)];
        fs.pass(list, &self.gi_depth, &march, HDR_FORMAT, &c, &srcs)?;
        let srcs = [Some(hdr), Some(&*march), Some(&*depth), None, Some(gi.indirect), Some(gbuffer), Some(gi.diffuse)];
        fs.pass_with(list, &self.gi_trace, &[&trace[0], &trace[1]], HDR_FORMAT, &c, &srcs, None)?;
        if post.ssrtgi_denoise {
            let view = |v: &View| v.as_own().cloned().ok_or("a texture of another renderer");
            let new = [view(&g.write[0])?, view(&g.write[1])?];
            let old = [view(&g.read[0])?, view(&g.read[1])?];
            let srcs = [Some(&*trace[0]), Some(&*trace[1]), Some(&*depth), Some(&*old[0]), Some(&*old[1])];
            fs.pass_with(list, &self.gi_temporal, &[&new[0], &new[1]], HDR_FORMAT, &c, &srcs, None)?;
            // Three rounds of the spatial filter, wider each time: the accumulated result stays unfiltered for the next
            // frame.
            let [filter_a, filter_b] = &mut t.gi_filter;
            let filter = [ensure(device, filter_a, w, h)?, ensure(device, filter_b, w, h)?];
            for (from, to, spread) in [(&new, &trace, 1.0), (&trace, &filter, 2.0), (&filter, &trace, 4.0)] {
                let c = constants(spread);
                let srcs = [Some(&*from[0]), Some(&*from[1]), None, None, None, Some(gbuffer)];
                fs.pass_with(list, &self.gi_spatial, &[&to[0], &to[1]], HDR_FORMAT, &c, &srcs, None)?;
            }
        }
        let resolved = ensure(device, &mut t.gi_resolved, rt.width, rt.height)?;
        let mut srcs = [None; 24];
        srcs[..7].copy_from_slice(&[
            Some(hdr),
            Some(&*trace[0]),
            Some(&*depth),
            Some(&*trace[1]),
            Some(gi.indirect),
            Some(gbuffer),
            Some(gi.diffuse),
        ]);
        if let Some(p) = gi.probes {
            (srcs[21], srcs[22], srcs[23]) = (Some(&p[0]), Some(&p[1]), Some(&p[2]));
        }
        fs.pass_with(list, &self.gi_resolve, &[&resolved], HDR_FORMAT, &c, &srcs, Some(gi.frame))?;
        Ok(resolved)
    }

    /// The image of the cameras before this one into `hdr` (a camera that keeps the colour).
    pub(super) fn copy_in(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        rt: &RenderTarget,
        hdr: &gpu::View,
    ) -> Result<(), String> {
        let source = rt.srgb_view.as_own().ok_or("a target of another renderer")?;
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, hdr, HDR_FORMAT, &PostCb::zeroed(), &[Some(source)])
    }

    /// Post-processing of `hdr` (and the g-buffer when reflections or global illumination are on) into `rt`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &gpu::View,
        gbuffer: Option<&gpu::View>,
        gi: Option<&GiInputs<'_>>,
        material_uv_offset: [f32; 2],
    ) -> Result<(), String> {
        self.time += 1.0 / 60.0;
        let corrected = match gbuffer.zip(gi) {
            Some((g, gi)) => Some(self.global_illumination(list, device, pipelines, vp, rt, hdr, g, gi)?),
            None => None,
        };
        let hdr = corrected.as_deref().unwrap_or(hdr);
        let depth = rt.depth_view.as_own().ok_or("a target of another renderer")?.clone();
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
            let view = |v: &View| v.as_own().cloned().ok_or("a texture of another renderer");
            let (old, new) = (view(&history.textures[history.current])?, view(&history.textures[write])?);
            fs.pass(list, &self.exposure, &new, HDR_FORMAT, &c, &[Some(hdr), Some(&old)])?;
            history.current = write;
            history.last = Some(now);
            rt.exposure = Some(history);
        }
        let blur = |fs: &mut Fullscreen<'_>,
                    list: &mut gpu::CommandList,
                    t: &PostTextures,
                    (a, b): (&gpu::View, &gpu::View),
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
                let mut c = params(t, rt, none, 0.0, 0.0, 0.0, 0.0);
                c.gi[14..16].copy_from_slice(&material_uv_offset);
                fs.pass(list, &self.ssr, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth), None, None, Some(g)])?;
                Some(a)
            }
            None => None,
        };
        let half = (rt.width / 2, rt.height / 2);
        let texel = (1.0 / rt.width as f32, 1.0 / rt.height as f32);
        // Ambient occlusion (half resolution, blurred); global illumination has its own.
        let ao = if vp.post.ssao && gi.is_none() {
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
        let target = rt.srgb_view.as_own().ok_or("a target of another renderer")?;
        let adapted = match rt.exposure.as_ref().filter(|_| vp.post.auto_exposure) {
            Some(e) => Some(e.textures[e.current].as_own().ok_or("a texture of another renderer")?),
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

    /// FXAA over the finished image of `rt`: copied to a scratch target, filtered back into it.
    pub(super) fn fxaa(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        rt: &RenderTarget,
    ) -> Result<(), String> {
        let src = self.copy_for_aa(list, device, pipelines, rt)?;
        let c = aa_constants(rt);
        let view = |v: &View| v.as_own().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(&src.unorm_view)?, view(&rt.unorm_view)?);
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.fxaa, &to, rt.unorm_format, &c, &[Some(&from)])?;
        self.aa_src = Some(src);
        Ok(())
    }

    /// SMAA 1x over the finished image of `rt`: the edges of a copy, the share each neighbour takes across them, and
    /// the blend of the copy back into `rt`, in linear light.
    pub(super) fn smaa(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        rt: &RenderTarget,
    ) -> Result<(), String> {
        let src = self.copy_for_aa(list, device, pipelines, rt)?;
        let (w, h) = (rt.width, rt.height);
        let edges = ensure_format(device, &mut self.textures.smaa_edges, w, h, Format::Rgba8Unorm)?;
        let weights = ensure_format(device, &mut self.textures.smaa_weights, w, h, Format::Rgba8Unorm)?;
        let mut c = aa_constants(rt);
        // WebGL 2 reads the linear view of an encoded image decoded; edges are found in encoded values.
        c.v[0] = f32::from(u8::from(src.unorm_view.decoded));
        let view = |v: &View| v.as_own().cloned().ok_or("a target of another renderer");
        let (encoded, linear) = (view(&src.unorm_view)?, view(&src.srgb_view)?);
        let to = view(&rt.srgb_view)?;
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.smaa_edges, &edges, Format::Rgba8Unorm, &c, &[Some(&encoded)])?;
        fs.pass(list, &self.smaa_weights, &weights, Format::Rgba8Unorm, &c, &[Some(&edges)])?;
        fs.pass(list, &self.smaa_blend, &to, COLOR_SRGB, &c, &[Some(&linear), Some(&weights)])?;
        self.aa_src = Some(src);
        Ok(())
    }

    /// A copy of `rt` for a pass that filters it back into itself (returned to `aa_src` by the caller).
    fn copy_for_aa(
        &mut self,
        list: &mut gpu::CommandList,
        device: &gpu::Device,
        pipelines: &mut gpu::PipelineCache,
        rt: &RenderTarget,
    ) -> Result<RenderTarget, String> {
        let src = match self.aa_src.take() {
            Some(t) if (t.width, t.height) == (rt.width, rt.height) => t,
            _ => render_target(device, rt.width, rt.height)?,
        };
        let view = |v: &View| v.as_own().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(&rt.unorm_view)?, view(&src.unorm_view)?);
        let mut fs = Fullscreen { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, &to, src.unorm_format, &aa_constants(rt), &[Some(&from)])?;
        Ok(src)
    }
}

/// The constants of FXAA and SMAA: p2 the size of the image in pixels and one texel of it.
fn aa_constants(rt: &RenderTarget) -> PostCb {
    let (w, h) = (rt.width.max(1) as f32, rt.height.max(1) as f32);
    let mut c = PostCb::zeroed();
    c.v[8..12].copy_from_slice(&[w, h, 1.0 / w, 1.0 / h]);
    c
}

/// A texture of screen-space global illumination's history, of `w` x `h`.
fn gi_texture(device: &gpu::Device, w: u32, h: u32) -> Result<View, String> {
    let desc = TextureDesc::d2(w, h, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    Ok(View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)))
}

/// A texture of automatic exposure's state: one HDR pixel.
fn exposure_texture(device: &gpu::Device) -> Result<View, String> {
    let desc = TextureDesc::d2(1, 1, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    Ok(View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)))
}
