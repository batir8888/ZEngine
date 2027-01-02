//! Post-processing on the engine's own backends (backlog G-1): the HDR image of the scene pass through
//! screen-space reflections, ambient occlusion, depth of field, bloom and automatic exposure into the target, and FXAA
//! or SMAA over a finished image; screen-space global illumination
//! first, its trace denoised over the frames of the target's history.

use super::*;
use crate::cb::{FrameCb, PostCb};
use crate::renderer::frame;
use crate::rhi;
use crate::target::ExposureHistory;

/// Per-`RenderTarget` ping-pong history buffers for lightweight single-pass `Antialiasing::FastTaa` (G-16.1:
/// 2-MRT output writes resolved display color + clean history in one pass with zero fullscreen `copy_texture`).
pub(super) struct FastTaaHistory<B: RenderBackend> {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) camera: u64,
    pub(super) frame: u32,
    pub(super) valid: bool,
    pub(super) cur: usize,
    pub(super) srgb: [B::View; 2],
}

impl<B: RenderBackend> FastTaaHistory<B> {
    fn new(device: &B::Device, width: u32, height: u32, camera: u64) -> Result<Self, String> {
        let desc = TextureDesc::d2(width.max(1), height.max(1), COLOR_SRGB, Usage::RENDER_TARGET | Usage::SAMPLED);
        let tex0 = device.create_texture(&desc)?;
        let tex1 = device.create_texture(&desc)?;
        let srgb = [device.create_view(&tex0, &whole(&desc))?, device.create_view(&tex1, &whole(&desc))?];
        Ok(Self { width, height, camera, frame: 0, valid: false, cur: 0, srgb })
    }
}

/// A texture of post-processing: HDR, drawn into and sampled (optionally also UAV-writable for Deferred+).
struct PostTexture<B: RenderBackend> {
    view: Arc<B::View>,
    width: u32,
    height: u32,
    storage: bool,
}

const BLOOM_LEVELS: usize = 6;

/// What post-processing draws into, made on first use and remade at another size.
pub(super) struct PostTextures<B: RenderBackend> {
    /// The scene pass's image and g-buffer.
    hdr: Option<PostTexture<B>>,
    gbuffer: Option<PostTexture<B>>,
    ssr: Option<PostTexture<B>>,
    ssr_blur: Option<PostTexture<B>>,
    ao_a: Option<PostTexture<B>>,
    ao_b: Option<PostTexture<B>>,
    /// Half-resolution linear view depth (R32Float) shared by SSAO and its bilateral blur (G-10.2).
    ao_depth: Option<PostTexture<B>>,
    dof_a: Option<PostTexture<B>>,
    dof_b: Option<PostTexture<B>>,
    bloom_down: [Option<PostTexture<B>>; BLOOM_LEVELS],
    bloom_up: [Option<PostTexture<B>>; BLOOM_LEVELS - 1],
    /// Global illumination: the scene pass's indirect light and what bounced light multiplies; at the trace's size
    /// the depth and normals it steps over, its result and a scratch pair of the filter; the corrected image.
    gi_indirect: Option<PostTexture<B>>,
    gi_diffuse: Option<PostTexture<B>>,
    gi_depth: Option<PostTexture<B>>,
    gi_trace: [Option<PostTexture<B>>; 2],
    gi_filter: [Option<PostTexture<B>>; 2],
    gi_resolved: Option<PostTexture<B>>,
    /// HDR scene after screen-space ambient occlusion, reflections and contact shadows.
    lighting_resolved: Option<PostTexture<B>>,
    /// SMAA: the edges found and how neighbours blend across them.
    smaa_edges: Option<PostTexture<B>>,
    smaa_weights: Option<PostTexture<B>>,
}

impl<B: RenderBackend> Default for PostTextures<B> {
    fn default() -> Self {
        Self {
            hdr: None,
            gbuffer: None,
            ssr: None,
            ssr_blur: None,
            ao_a: None,
            ao_b: None,
            ao_depth: None,
            dof_a: None,
            dof_b: None,
            bloom_down: std::array::from_fn(|_| None),
            bloom_up: std::array::from_fn(|_| None),
            gi_indirect: None,
            gi_diffuse: None,
            gi_depth: None,
            gi_trace: [None, None],
            gi_filter: [None, None],
            gi_resolved: None,
            lighting_resolved: None,
            smaa_edges: None,
            smaa_weights: None,
        }
    }
}

/// What screen-space global illumination takes from the scene pass: its two targets, the frame's constants and the
/// light probes of the frame (bent normals turn their light).
pub(super) struct GiInputs<'a, B: RenderBackend> {
    pub(super) rays: Option<&'a restir::RayScene<'a, B>>,
    pub(super) indirect: &'a B::View,
    pub(super) diffuse: &'a B::View,
    pub(super) frame: &'a FrameCb,
    pub(super) probes: Option<&'a [B::View; 3]>,
}

/// Precomputed SMAA LUT textures (`areaTex` 132x192 Rgba8Unorm, `searchTex` 33x99 Rgba8Unorm, G-10.3).
struct SmaaLuts<B: RenderBackend> {
    area: Arc<B::View>,
    search: Arc<B::View>,
}

/// The programs and state of post-processing.
pub(super) struct PostPass<B: RenderBackend> {
    bright: Program,
    bloom_down: Program,
    bloom_up: Program,
    blur: Program,
    half_depth: Program,
    ssao: Program,
    exposure: Program,
    composite: Program,
    pub(super) copy: Program,
    /// FidelityFX Super Resolution 1: the upscale and the sharpening.
    easu: Program,
    rcas: Program,
    ssr: Program,
    ssr_blur: Program,
    screen_lighting: Program,
    fxaa: Program,
    taa: Program,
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
    restir: std::sync::OnceLock<Option<restir::Kernels<B>>>,
    rt_reflections: std::sync::OnceLock<Option<rt_reflections::Kernels<B>>>,
    volumetric: std::sync::OnceLock<Option<volumetric::Kernels<B>>>,
    /// s2: linear, clamped.
    sampler: B::Sampler,
    pub(super) textures: PostTextures<B>,
    /// Advances a sixtieth of a second per post-processed frame (film grain).
    time: f32,
    /// What FXAA and SMAA read: a copy of the target.
    aa_src: Option<RenderTarget>,
    /// Precomputed SMAA LUT textures (`areaTex` 132x192 Rgba8Unorm, `searchTex` 33x99 Rgba8Unorm, G-10.3).
    smaa_luts: Option<SmaaLuts<B>>,
    /// The upscaled image FSR sharpens.
    fsr_mid: Option<RenderTarget>,
}

/// The HDR texture in `slot`, of `w` x `h`.
fn ensure<B: RenderBackend>(
    device: &B::Device,
    slot: &mut Option<PostTexture<B>>,
    w: u32,
    h: u32,
) -> Result<Arc<B::View>, String> {
    ensure_format::<B>(device, slot, w, h, Format::Rgba16Float)
}

/// The texture in `slot`, of `w` x `h` (a slot keeps one format; recreated if `storage` UAV access is newly needed).
fn ensure_format<B: RenderBackend>(
    device: &B::Device,
    slot: &mut Option<PostTexture<B>>,
    w: u32,
    h: u32,
    format: Format,
) -> Result<Arc<B::View>, String> {
    ensure_format_usage::<B>(device, slot, w, h, format, false)
}

fn ensure_format_usage<B: RenderBackend>(
    device: &B::Device,
    slot: &mut Option<PostTexture<B>>,
    w: u32,
    h: u32,
    format: Format,
    storage: bool,
) -> Result<Arc<B::View>, String> {
    let (w, h) = (w.max(1), h.max(1));
    if slot.as_ref().is_none_or(|t| (t.width, t.height) != (w, h) || (storage && !t.storage)) {
        let usage = if storage {
            Usage::RENDER_TARGET | Usage::SAMPLED | Usage::STORAGE
        } else {
            Usage::RENDER_TARGET | Usage::SAMPLED
        };
        let desc = TextureDesc::d2(w, h, format, usage);
        let texture = device.create_texture(&desc)?;
        let view = Arc::new(device.create_view(&texture, &whole(&desc))?);
        *slot = Some(PostTexture { view, width: w, height: h, storage });
    }
    Ok(slot.as_ref().expect("made").view.clone())
}

/// What a fullscreen pass draws with.
pub(super) struct Fullscreen<'a, B: RenderBackend> {
    pub(super) device: &'a B::Device,
    pub(super) pipelines: &'a mut B::PipelineCache,
    pub(super) sampler: B::Sampler,
}

impl<B: RenderBackend> Fullscreen<'_, B> {
    /// One fullscreen triangle of `program` into `target` (cleared to black first), sources bound to t0.., the
    /// constants to b3.
    pub(super) fn pass(
        &mut self,
        list: &mut B::CommandList,
        program: &Program,
        target: &B::View,
        format: rhi::Format,
        cb: &PostCb,
        srcs: &[Option<&B::View>],
    ) -> Result<(), String> {
        self.pass_with(list, program, &[target], format, cb, srcs, None)
    }

    /// [`Fullscreen::pass`] into several `targets` of `format`, and the frame's constants to b0 (with the sampler of
    /// light probes, s3) where the program reads them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pass_with(
        &mut self,
        list: &mut B::CommandList,
        program: &Program,
        targets: &[&B::View],
        format: rhi::Format,
        cb: &PostCb,
        srcs: &[Option<&B::View>],
        frame: Option<&FrameCb>,
    ) -> Result<(), String> {
        let mut key = PipelineKey::with_id(program.id, VertexKind::None, Some(format), None);
        key.cull = rhi::Cull::None;
        if targets.len() > 1 {
            key.gbuffer = Some(format);
            key.depth_mode = DepthMode::TestWrite; // what lets the second target be written
        }
        // Fullscreen opaque triangles overwrite 100% of pixels with no discard; skipping `list.clear()` avoids
        // ~15-25 extra CLEAR render passes per frame on Vulkan and redundant RTV clears on D3D12 (G-10.1).
        list.set_targets(targets, None);
        list.set_pipeline(self.pipelines.get(self.device, program, &key)?);
        list.set_constants(3, bytemuck::bytes_of(cb))?;
        if let Some(f) = frame {
            list.set_constants(0, bytemuck::bytes_of(f))?;
        }
        let mut stack_binds: smallvec::SmallVec<[OwnBind<'_, B>; 8]> =
            srcs.iter().map(|s| s.map_or(Bind::None, Bind::Texture)).collect();
        list.set_resources(&stack_binds)?;
        stack_binds.clear();
        list.set_samplers(&[self.sampler; 4])?;
        list.draw(3, 1);
        Ok(())
    }
}

impl<B: RenderBackend> PostPass<B> {
    pub(super) fn new(device: &B::Device) -> Result<PostPass<B>, String> {
        let program = |ps: &str| builtin_program::<B>("VSFull", Some(ps));
        Ok(PostPass {
            bright: program("PSBright")?,
            bloom_down: program("PSBloomDown")?,
            bloom_up: program("PSBloomUp")?,
            blur: program("PSBlur")?,
            half_depth: program("PSHalfDepth")?,
            ssao: program("PSSsao")?,
            exposure: program("PSExposure")?,
            composite: program("PSComposite")?,
            copy: program("PSCopy")?,
            easu: program("PSEasu")?,
            rcas: program("PSRcas")?,
            ssr: program("PSSsr")?,
            ssr_blur: program("PSSsrBlur")?,
            screen_lighting: program("PSScreenLighting")?,
            fxaa: program("PSFxaa")?,
            taa: Program { outputs: 2, ..program("PSTaa")? },
            smaa_edges: program("PSSmaaEdges")?,
            smaa_weights: program("PSSmaaWeights")?,
            smaa_blend: program("PSSmaaBlend")?,
            gi_depth: program("PSGiDepth")?,
            gi_trace: Program { outputs: 2, ..program("PSGiTrace")? },
            gi_temporal: Program { outputs: 2, ..program("PSGiTemporal")? },
            gi_spatial: Program { outputs: 2, ..program("PSGiSpatial")? },
            gi_resolve: program("PSGiResolve")?,
            restir: Default::default(),
            rt_reflections: Default::default(),
            volumetric: Default::default(),
            sampler: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            textures: PostTextures::default(),
            time: 0.0,
            aa_src: None,
            smaa_luts: None,
            fsr_mid: None,
        })
    }

    /// Upscales `src` into `dst`: FidelityFX Super Resolution 1 (EASU, then RCAS sharpening by
    /// `sharpness` stops, 0 the sharpest) when `fsr`, else bilinear. Both hold encoded (sRGB) colours.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upscale(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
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
        let view = |rt: &RenderTarget| rt.unorm_view.as_own::<B>().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(src)?, view(dst)?);
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        if fsr {
            let mid = match self.fsr_mid.take() {
                Some(rt) if (rt.width, rt.height) == (dst.width, dst.height) => rt,
                _ => render_target::<B>(device, dst.width, dst.height)?,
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

    /// The scene pass's HDR image of `rt`'s size and, with `gbuffer`, its g-buffer (with `storage` UAV usage when
    /// running Deferred+ compute lighting).
    #[allow(clippy::type_complexity)]
    pub(super) fn targets_with_storage(
        &mut self,
        device: &B::Device,
        rt: &RenderTarget,
        gbuffer: bool,
        gi: bool,
        storage: bool,
    ) -> Result<(Arc<B::View>, Option<Arc<B::View>>, Option<[Arc<B::View>; 2]>), String> {
        let t = &mut self.textures;
        let (w, h) = (rt.width, rt.height);
        let hdr = ensure_format_usage::<B>(device, &mut t.hdr, w, h, Format::Rgba16Float, storage)?;
        let g = if gbuffer || gi {
            Some(ensure_format_usage::<B>(device, &mut t.gbuffer, w, h, Format::Rgba16Float, storage)?)
        } else {
            None
        };
        let gi = if gi {
            Some([
                ensure_format_usage::<B>(device, &mut t.gi_indirect, w, h, Format::Rgba16Float, storage)?,
                ensure_format_usage::<B>(device, &mut t.gi_diffuse, w, h, Format::Rgba16Float, storage)?,
            ])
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
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &B::View,
        gbuffer: &B::View,
        gi: &GiInputs<'_, B>,
    ) -> Result<Arc<B::View>, String> {
        let post = &vp.post;
        let (divisor, _, _) = post.ssrtgi_quality();
        let (w, h) = ((rt.width / divisor).max(1), (rt.height / divisor).max(1));
        let g = frame::gi_frame(&mut rt.gi_history, vp, rt.has_prev, (w, h), || gi_texture::<B>(device, w, h))?;
        let depth = rt.depth_view.as_own::<B>().ok_or("a target of another renderer")?.clone();
        let (time, ssr) = (self.time, post.ssr && self.textures.ssr.is_some());
        let constants = |spread: f32| {
            let mut p = frame::post_constants(vp, rt, (false, false, false), (0.0, 0.0, 0.0, 0.0), time, ssr);
            p.gi = frame::gi_constants(vp, &g, (w, h), spread);
            p
        };
        let t = &mut self.textures;
        let [trace_a, trace_b] = &mut t.gi_trace;
        let trace = [ensure::<B>(device, trace_a, w, h)?, ensure::<B>(device, trace_b, w, h)?];
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        let c = constants(1.0);
        // The rays step over depth and normals gathered at the trace's size: a quarter of the memory to read.
        let march = ensure::<B>(device, &mut t.gi_depth, w, h)?;
        let srcs = [None, None, Some(&*depth), None, None, Some(gbuffer), Some(gi.diffuse)];
        fs.pass(list, &self.gi_depth, &march, HDR_FORMAT, &c, &srcs)?;
        let srcs = [Some(hdr), Some(&*march), Some(&*depth), None, Some(gi.indirect), Some(gbuffer), Some(gi.diffuse)];
        fs.pass_with(list, &self.gi_trace, &[&trace[0], &trace[1]], HDR_FORMAT, &c, &srcs, None)?;
        if post.ssrtgi_denoise {
            let view = |v: &View| v.as_own::<B>().cloned().ok_or("a texture of another renderer");
            let new = [view(&g.write[0])?, view(&g.write[1])?];
            let old = [view(&g.read[0])?, view(&g.read[1])?];
            let srcs = [Some(&*trace[0]), Some(&*trace[1]), Some(&*depth), Some(&*old[0]), Some(&*old[1])];
            fs.pass_with(list, &self.gi_temporal, &[&new[0], &new[1]], HDR_FORMAT, &c, &srcs, None)?;
            // Three rounds of the spatial filter, wider each time: the accumulated result stays unfiltered for the next
            // frame.
            let [filter_a, filter_b] = &mut t.gi_filter;
            let filter = [ensure::<B>(device, filter_a, w, h)?, ensure::<B>(device, filter_b, w, h)?];
            for (from, to, spread) in [(&new, &trace, 1.0), (&trace, &filter, 2.0), (&filter, &trace, 4.0)] {
                let c = constants(spread);
                let srcs = [Some(&*from[0]), Some(&*from[1]), None, None, None, Some(&*march)];
                fs.pass_with(list, &self.gi_spatial, &[&to[0], &to[1]], HDR_FORMAT, &c, &srcs, None)?;
            }
        }
        let resolved = ensure::<B>(device, &mut t.gi_resolved, rt.width, rt.height)?;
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
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        rt: &RenderTarget,
        hdr: &B::View,
    ) -> Result<(), String> {
        let source = rt.srgb_view.as_own::<B>().ok_or("a target of another renderer")?;
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, hdr, HDR_FORMAT, &PostCb::zeroed(), &[Some(source)])
    }

    /// Screen-space lighting in HDR before temporal anti-aliasing and post-processing: global illumination (SSRTGI),
    /// ambient occlusion (SSAO with G-buffer normals and depth-aware blur), screen-space reflections (SSR with
    /// roughness-aware bilateral blur) and directional contact shadows. Returns `Some` when any pass modified `hdr`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn screen_lighting(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &B::View,
        gbuffer: Option<&B::View>,
        indirect: Option<&B::View>,
        gi: Option<&GiInputs<'_, B>>,
        rtx_refl: bool,
        refl_rays: Option<&restir::RayScene<'_, B>>,
        primary_dir: [f32; 4],
        motion: Option<&temporal::History<B>>,
        timers: &mut timers::Timers<B>,
    ) -> Result<Option<Arc<B::View>>, String> {
        if vp.time > 0.0 {
            self.time = vp.time;
        } else {
            self.time += 1.0 / 60.0;
        }
        if !vp.post.enabled {
            return Ok(None);
        }
        let temporal = motion.is_some();
        let hardware = gi
            .and_then(|g| g.rays)
            .and_then(|r| self.restir.get_or_init(|| restir::Kernels::new(device)).as_ref().map(|k| (r, k)));
        if hardware.is_none() {
            rt.restir = None;
        }
        let corrected = match (gbuffer.zip(gi), hardware) {
            (Some((g, gi)), Some((rays, kernels))) => {
                rt.gi_history = None;
                let span = timers.begin(list, "GPU.Post.ReSTIR");
                let image = kernels.draw(list, device, rt, vp, hdr, g, gi, rays, motion)?;
                timers.end(list, span);
                Some(image)
            }
            (Some((g, gi)), None) => Some(self.global_illumination(list, device, pipelines, vp, rt, hdr, g, gi)?),
            (None, _) => None,
        };
        let hdr = corrected.as_deref().unwrap_or(hdr);
        let depth = rt.depth_view.as_own::<B>().ok_or("a target of another renderer")?.clone();
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        let time = self.time;
        let t = &mut self.textures;
        let none = (false, false, false);
        let half = (rt.width / 2, rt.height / 2);
        let pm = &vp.proj.m;
        let ortho = if pm[2][3] == 0.0 { 1.0 } else { 0.0 };
        let set_proj = |c: &mut PostCb| {
            c.gi[0] = pm[2][2];
            c.gi[1] = pm[3][2];
            c.gi[2] = ortho;
        };
        // Ambient occlusion (half-res linear depth + view-space SSAO + depth-aware blur in R8Unorm, G-10.2/G-16.1);
        // global illumination has its own.
        let ao = match gbuffer.filter(|_| vp.post.ssao && gi.is_none()) {
            Some(g) => {
                let (hw, hh) = (half.0.max(1), half.1.max(1));
                let a = ensure_format::<B>(device, &mut t.ao_a, hw, hh, Format::R8Unorm)?;
                let b = ensure_format::<B>(device, &mut t.ao_b, hw, hh, Format::R8Unorm)?;
                let d_half = ensure_format::<B>(device, &mut t.ao_depth, hw, hh, Format::R32Float)?;
                let mut cd = frame::post_constants(vp, rt, none, (0.0, 0.0, 0.0, 0.0), time, false);
                set_proj(&mut cd);
                fs.pass(list, &self.half_depth, &d_half, Format::R32Float, &cd, &[None, None, Some(&depth)])?;

                let mut c = frame::post_constants(vp, rt, none, (0.0, 0.0, 0.0, 0.0), time, false);
                set_proj(&mut c);
                let (p00, p11) = (
                    if pm[0][0].abs() > 1e-6 { pm[0][0] } else { 1.0 },
                    if pm[1][1].abs() > 1e-6 { pm[1][1] } else { 1.0 },
                );
                c.gi[4..8].copy_from_slice(&[1.0 / p00, 1.0 / p11, pm[2][0], pm[2][1]]);
                c.gi[8..12].copy_from_slice(&[p00, p11, pm[3][0], pm[3][1]]);
                c.gi[12..14].copy_from_slice(&[hw as f32, hh as f32]);
                c.prev_view_proj = cb::mat(&vp.view);
                fs.pass(list, &self.ssao, &a, Format::R8Unorm, &c, &[None, None, Some(&d_half), None, None, Some(g)])?;

                let (tx, ty) = (1.0 / hw as f32, 1.0 / hh as f32);
                let mut ch = frame::post_constants(vp, rt, none, (tx, ty, 1.0, 0.0), time, false);
                set_proj(&mut ch);
                ch.gi[12..16].copy_from_slice(&[hw as f32, hh as f32, 1.0, 1.0]);
                fs.pass(list, &self.blur, &b, Format::R8Unorm, &ch, &[Some(&a), None, Some(&d_half)])?;
                let mut cv = frame::post_constants(vp, rt, none, (tx, ty, 0.0, 1.0), time, false);
                set_proj(&mut cv);
                cv.gi[12..16].copy_from_slice(&[hw as f32, hh as f32, 1.0, 1.0]);
                fs.pass(list, &self.blur, &a, Format::R8Unorm, &cv, &[Some(&b), None, Some(&d_half)])?;
                Some(a)
            }
            None => None,
        };
        // Hardware ray-traced reflections when requested and supported, with automatic fallback to SSR + bilateral blur.
        let hw_refl = if rtx_refl {
            refl_rays.and_then(|r| {
                self.rt_reflections.get_or_init(|| rt_reflections::Kernels::new(device)).as_ref().map(|k| (r, k))
            })
        } else {
            None
        };
        if hw_refl.is_none() {
            rt.rt_reflections = None;
        }
        let (ssr, ssr_full_res) = match (gbuffer, hw_refl) {
            (Some(g), Some((rays, kernels))) => {
                let span = timers.begin(list, "GPU.Post.RtReflections");
                let image = kernels.draw(list, device, rt, vp, hdr, g, rays, motion)?;
                timers.end(list, span);
                (Some(image), true)
            }
            (Some(g), None) if vp.post.ssr || rtx_refl => {
                let div = if vp.post.ssr_half { 2 } else { 1 };
                let (sw, sh) = ((rt.width / div).max(1), (rt.height / div).max(1));
                let a = ensure::<B>(device, &mut t.ssr, sw, sh)?;
                let b = ensure::<B>(device, &mut t.ssr_blur, sw, sh)?;
                let mut c = frame::post_constants(vp, rt, none, (0.0, 0.0, 0.0, 0.0), time, false);
                set_proj(&mut c);
                c.gi[14] = f32::from(u8::from(temporal));
                fs.pass(list, &self.ssr, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth), None, None, Some(g)])?;
                let (tx, ty) = (1.0 / sw as f32, 1.0 / sh as f32);
                let mut ch = frame::post_constants(vp, rt, none, (tx, ty, 1.0, 0.0), time, false);
                set_proj(&mut ch);
                fs.pass(
                    list,
                    &self.ssr_blur,
                    &b,
                    HDR_FORMAT,
                    &ch,
                    &[Some(&a), None, Some(&depth), None, None, Some(g)],
                )?;
                let mut cv = frame::post_constants(vp, rt, none, (tx, ty, 0.0, 1.0), time, false);
                set_proj(&mut cv);
                fs.pass(
                    list,
                    &self.ssr_blur,
                    &a,
                    HDR_FORMAT,
                    &cv,
                    &[Some(&b), None, Some(&depth), None, None, Some(g)],
                )?;
                (Some(a), false)
            }
            _ => (None, false),
        };
        let use_contact = vp.post.contact_shadows && primary_dir[3] > 0.5;
        let Some(g) = gbuffer else {
            return Ok(corrected);
        };
        if ao.is_none() && ssr.is_none() && !use_contact {
            return Ok(corrected);
        }
        let lit = ensure::<B>(device, &mut t.lighting_resolved, rt.width, rt.height)?;
        let mut c =
            frame::post_constants(vp, rt, (false, ao.is_some(), false), (0.0, 0.0, 0.0, 0.0), time, ssr.is_some());
        set_proj(&mut c);
        if ssr_full_res {
            c.v[39] = 0.0;
        }
        c.gi[3] = f32::from(u8::from(indirect.is_some()));
        c.p17 = primary_dir;
        let srcs = [Some(hdr), indirect, Some(&*depth), ao.as_deref(), Some(g), ssr.as_deref()];
        fs.pass(list, &self.screen_lighting, &lit, HDR_FORMAT, &c, &srcs)?;
        Ok(Some(lit))
    }

    /// 3D froxel volumetric lighting & fog over HDR `hdr`, returning the composited HDR image when enabled.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn volumetric_lighting(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        db: &mut AssetDatabase,
        textures: &mut Textures<B>,
        rt: &mut RenderTarget,
        vp: &ViewParams<'_>,
        f: &FrameCb,
        light_rows: &[[f32; 4]],
        scene_views: &super::scene::SceneViews<'_, B>,
        samplers: &super::scene::CustomSamplers<B>,
        hdr: &B::View,
        timers: &mut timers::Timers<B>,
    ) -> Result<Option<Arc<B::View>>, String> {
        if !vp.post.enabled || !vp.post.volumetric_lighting || crate::program::no_compute() {
            rt.volumetric = None;
            return Ok(None);
        }
        let Some(kernels) = self.volumetric.get_or_init(|| volumetric::Kernels::new(device)).as_ref() else {
            rt.volumetric = None;
            return Ok(None);
        };
        let span = timers.begin(list, "GPU.Post.Volumetric");
        let out = kernels.draw(list, device, db, textures, rt, vp, f, light_rows, scene_views, samplers, hdr)?;
        timers.end(list, span);
        Ok(Some(out))
    }

    /// Post-processing of `hdr` (with screen-space lighting already applied) into `rt` (or directly into `aa_src`
    /// when `to_aa_src` is set so spatial AA skips `copy_for_aa`, backlog G-10.3): auto exposure, depth of field,
    /// bloom, motion blur, tonemapping and colour grading. When `defer_grain` is set, film grain is left for the
    /// spatial anti-aliasing pass so FXAA/SMAA do not blur it or mistake noise for edges.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &B::View,
        defer_grain: bool,
        to_aa_src: bool,
    ) -> Result<(), String> {
        let depth = rt.depth_view.as_own::<B>().ok_or("a target of another renderer")?.clone();
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        let time = self.time;
        let t = &mut self.textures;
        let params = |rt: &RenderTarget, flags, tx, ty, dx, dy| {
            frame::post_constants(vp, rt, flags, (tx, ty, dx, dy), time, false)
        };
        let none = (false, false, false);
        if vp.post.auto_exposure {
            let now = std::time::Instant::now();
            let mut history = match rt.exposure.take() {
                Some(e) if e.camera == vp.history => e,
                _ => ExposureHistory {
                    textures: [exposure_texture::<B>(device)?, exposure_texture::<B>(device)?],
                    current: 0,
                    camera: vp.history,
                    last: None,
                },
            };
            // At once in a view's first frame; clamp dt so frame hitches or pauses do not snap exposure.
            let adapt = history
                .last
                .map_or(1.0, |t| 1.0 - (-now.duration_since(t).as_secs_f32().min(0.1) * EXPOSURE_SPEED).exp());
            let write = 1 - history.current;
            let c = params(rt, none, adapt, 0.0, 0.0, 0.0);
            let view = |v: &View| v.as_own::<B>().cloned().ok_or("a texture of another renderer");
            let (old, new) = (view(&history.textures[history.current])?, view(&history.textures[write])?);
            fs.pass(list, &self.exposure, &new, HDR_FORMAT, &c, &[Some(hdr), Some(&old)])?;
            history.current = write;
            history.last = Some(now);
            rt.exposure = Some(history);
        }
        let blur = |fs: &mut Fullscreen<'_, B>,
                    list: &mut B::CommandList,
                    (a, b): (&B::View, &B::View),
                    size: (u32, u32),
                    iterations: usize,
                    flags: (bool, bool, bool)|
         -> Result<(), String> {
            let (tx, ty) = (1.0 / size.0.max(1) as f32, 1.0 / size.1.max(1) as f32);
            for _ in 0..iterations {
                let c = params(rt, flags, tx, ty, 1.0, 0.0);
                fs.pass(list, &self.blur, b, HDR_FORMAT, &c, &[Some(a), None, Some(&depth)])?;
                let c = params(rt, flags, tx, ty, 0.0, 1.0);
                fs.pass(list, &self.blur, a, HDR_FORMAT, &c, &[Some(b), None, Some(&depth)])?;
            }
            Ok(())
        };
        let half = (rt.width / 2, rt.height / 2);
        let texel = (1.0 / rt.width as f32, 1.0 / rt.height as f32);
        // Depth of field: a blurred half-resolution copy of the image.
        let dof = if vp.post.dof {
            let a = ensure::<B>(device, &mut t.dof_a, half.0, half.1)?;
            let b = ensure::<B>(device, &mut t.dof_b, half.0, half.1)?;
            let flags = (false, false, false);
            let c = params(rt, flags, texel.0, texel.1, 0.0, 0.0);
            fs.pass(list, &self.blur, &a, HDR_FORMAT, &c, &[Some(hdr), None, Some(&depth)])?; // downsample
            blur(&mut fs, list, (&a, &b), half, 3, flags)?;
            Some(a)
        } else {
            None
        };
        let adapted = match rt.exposure.as_ref().filter(|_| vp.post.auto_exposure) {
            Some(e) => Some(e.textures[e.current].as_own::<B>().ok_or("a texture of another renderer")?),
            None => None,
        };
        let max_bloom_levels = vp.config.bloom_levels.clamp(1, BLOOM_LEVELS as u32) as usize;
        let bloom = if vp.post.bloom {
            let mut sizes = Vec::with_capacity(max_bloom_levels);
            let (mut bw, mut bh) = ((rt.width / 2).max(1), (rt.height / 2).max(1));
            for k in 0..max_bloom_levels {
                sizes.push((bw, bh));
                if k + 1 < max_bloom_levels && bw <= 4 && bh <= 4 {
                    break;
                }
                bw = (bw / 2).max(1);
                bh = (bh / 2).max(1);
            }
            let levels = sizes.len();
            let mut down = Vec::with_capacity(levels);
            for (k, &(w, h)) in sizes.iter().enumerate() {
                down.push(ensure::<B>(device, &mut t.bloom_down[k], w, h)?);
            }
            let flags = (false, false, dof.is_some());
            // Apply exposure before bloom thresholding using adapted exposure (t6).
            let c = params(rt, flags, texel.0, texel.1, 0.0, 0.0);
            let bright_srcs = [Some(hdr), None, Some(&depth), None, None, None, adapted.map(|v| &**v)];
            fs.pass(list, &self.bright, &down[0], HDR_FORMAT, &c, &bright_srcs)?;
            for k in 1..levels {
                let (sw, sh) = sizes[k - 1];
                let cd = params(rt, flags, 1.0 / sw as f32, 1.0 / sh as f32, 0.0, 0.0);
                fs.pass(list, &self.bloom_down, &down[k], HDR_FORMAT, &cd, &[Some(&down[k - 1])])?;
            }
            let mut cur = down[levels - 1].clone();
            for k in (0..levels - 1).rev() {
                let (sw, sh) = sizes[k + 1];
                let (dw, dh) = sizes[k];
                let dst = ensure::<B>(device, &mut t.bloom_up[k], dw, dh)?;
                let cu = params(rt, flags, 1.0 / sw as f32, 1.0 / sh as f32, 1.0, 0.0);
                fs.pass(list, &self.bloom_up, &dst, HDR_FORMAT, &cu, &[Some(&cur), Some(&down[k])])?;
                cur = dst;
            }
            Some(cur)
        } else {
            None
        };
        let mut c = params(rt, (bloom.is_some(), false, dof.is_some()), 0.0, 0.0, 0.0, 0.0);
        if defer_grain {
            c.v[21] = 0.0;
        }
        // Apply triangular IGN output dithering only in the final output pass.
        c.gi[15] = if defer_grain { 0.0 } else { 1.0 };
        let srcs = [Some(hdr), bloom.as_deref(), Some(&*depth), None, dof.as_deref(), None, adapted.map(|v| &**v)];
        if to_aa_src {
            if self.aa_src.as_ref().is_none_or(|t| (t.width, t.height) != (rt.width, rt.height)) {
                self.aa_src = Some(render_target::<B>(device, rt.width, rt.height)?);
            }
            let target =
                self.aa_src.as_ref().expect("made").srgb_view.as_own::<B>().ok_or("a target of another renderer")?;
            fs.pass(list, &self.composite, target, COLOR_SRGB, &c, &srcs)
        } else {
            let target = rt.srgb_view.as_own::<B>().ok_or("a target of another renderer")?;
            fs.pass(list, &self.composite, target, COLOR_SRGB, &c, &srcs)
        }
    }

    /// FXAA over the finished image of `rt`: reads directly from `aa_src` when `aa_src_ready` (skipping `copy_for_aa`),
    /// otherwise copies `rt` to `aa_src` first, and applies optional film grain after edge filtering.
    pub(super) fn fxaa(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        rt: &RenderTarget,
        grain: f32,
        aa_src_ready: bool,
    ) -> Result<(), String> {
        let src = self.take_aa_src(list, device, pipelines, rt, aa_src_ready)?;
        let mut c = aa_constants(rt);
        c.v[21] = grain;
        c.v[22] = self.time;
        let view = |v: &View| v.as_own::<B>().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(&src.unorm_view)?, view(&rt.unorm_view)?);
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.fxaa, &to, rt.unorm_format, &c, &[Some(&from)])?;
        self.aa_src = Some(src);
        Ok(())
    }

    /// SMAA 1x over the finished image of `rt`: uses precomputed `areaTex` & `searchTex` LUTs (G-10.3) and reads
    /// directly from `aa_src` when `aa_src_ready` (skipping `copy_for_aa`), with optional film grain after blending.
    pub(super) fn smaa(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        rt: &RenderTarget,
        grain: f32,
        aa_src_ready: bool,
    ) -> Result<(), String> {
        let SmaaLuts { area: area_lut, search: search_lut } = self.ensure_smaa_luts(device, list)?;
        let src = self.take_aa_src(list, device, pipelines, rt, aa_src_ready)?;
        let (w, h) = (rt.width, rt.height);
        let edges = ensure_format::<B>(device, &mut self.textures.smaa_edges, w, h, Format::Rgba8Unorm)?;
        let weights = ensure_format::<B>(device, &mut self.textures.smaa_weights, w, h, Format::Rgba8Unorm)?;
        let mut c = aa_constants(rt);
        // WebGL 2 reads the linear view of an encoded image decoded; edges are found in encoded values.
        c.v[0] = f32::from(u8::from(src.unorm_view.decoded));
        c.v[21] = grain;
        c.v[22] = self.time;
        let view = |v: &View| v.as_own::<B>().cloned().ok_or("a target of another renderer");
        let (encoded, linear) = (view(&src.unorm_view)?, view(&src.srgb_view)?);
        let to = view(&rt.srgb_view)?;
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.smaa_edges, &edges, Format::Rgba8Unorm, &c, &[Some(&encoded)])?;
        fs.pass(
            list,
            &self.smaa_weights,
            &weights,
            Format::Rgba8Unorm,
            &c,
            &[Some(&edges), Some(&area_lut), None, Some(&search_lut)],
        )?;
        fs.pass(list, &self.smaa_blend, &to, COLOR_SRGB, &c, &[Some(&linear), Some(&weights)])?;
        self.aa_src = Some(src);
        Ok(())
    }

    /// Lightweight single-pass Temporal Anti-Aliasing (YCoCg variance-clipped history + sharpening) stored per
    /// `RenderTarget`, works across D3D12, Vulkan, WebGPU, and RenderTextures without FSR 3.1.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fast_taa(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        sharpness: f32,
        grain: f32,
        aa_src_ready: bool,
    ) -> Result<(), String> {
        let src = self.take_aa_src(list, device, pipelines, rt, aa_src_ready)?;
        let (w, h) = (rt.width, rt.height);
        let mut hist = match rt.fast_taa.take().and_then(|b| b.downcast::<FastTaaHistory<B>>().ok()) {
            Some(h_box) if h_box.width == w && h_box.height == h && h_box.camera == vp.history => h_box,
            _ => Box::new(FastTaaHistory::<B>::new(device, w, h, vp.history)?),
        };
        let mut c = aa_constants(rt);
        let view_proj = vp.view * vp.proj;
        c.inv_view_proj = cb::mat(&view_proj.inverse());
        c.view_proj = cb::mat(&view_proj);
        c.prev_view_proj = cb::mat(&if rt.has_prev { rt.prev_view_proj } else { view_proj });
        c.v[0] = if hist.valid && rt.has_prev { 1.0 } else { 0.0 };
        c.v[1] = sharpness.clamp(0.0, 1.0);
        c.v[21] = grain;
        c.v[22] = self.time;
        let view = |v: &View| v.as_own::<B>().cloned().ok_or("a target of another renderer");
        let cur_linear = view(&src.srgb_view)?;
        let depth = view(&rt.depth_view)?;
        let to = view(&rt.srgb_view)?;
        let prev = hist.cur;
        let next = 1 - prev;
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        // Single-pass 2-MRT ping-pong writes resolved output to `rt` and clean history to `hist.srgb[next]` (G-16.1).
        fs.pass_with(
            list,
            &self.taa,
            &[&to, &hist.srgb[next]],
            COLOR_SRGB,
            &c,
            &[Some(&cur_linear), Some(&hist.srgb[prev]), Some(&depth)],
            None,
        )?;
        hist.cur = next;
        hist.valid = true;
        rt.fast_taa = Some(hist);
        self.aa_src = Some(src);
        Ok(())
    }

    /// Lazily builds and uploads the SMAA area (`132x192`) and search (`33x99`) LUT textures once per `PostPass`.
    fn ensure_smaa_luts(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<SmaaLuts<B>, String> {
        if let Some(luts) = &self.smaa_luts {
            return Ok(SmaaLuts { area: luts.area.clone(), search: luts.search.clone() });
        }
        let area_bytes = build_smaa_area_lut();
        let area_desc = TextureDesc::d2(SMAA_AREA_W, SMAA_AREA_H, Format::Rgba8Unorm, Usage::SAMPLED);
        let area_tex = device.create_texture(&area_desc)?;
        let area = Arc::new(device.create_view(&area_tex, &whole(&area_desc))?);
        list.write_texture_box(&area, [0; 3], [SMAA_AREA_W, SMAA_AREA_H, 1], &area_bytes)?;

        let search_bytes = build_smaa_search_lut();
        let search_desc = TextureDesc::d2(SMAA_SEARCH_W, SMAA_SEARCH_H, Format::Rgba8Unorm, Usage::SAMPLED);
        let search_tex = device.create_texture(&search_desc)?;
        let search = Arc::new(device.create_view(&search_tex, &whole(&search_desc))?);
        list.write_texture_box(&search, [0; 3], [SMAA_SEARCH_W, SMAA_SEARCH_H, 1], &search_bytes)?;

        self.smaa_luts = Some(SmaaLuts { area: area.clone(), search: search.clone() });
        Ok(SmaaLuts { area, search })
    }

    /// Returns `aa_src` directly when `Composite` already wrote into it, else copies `rt` into `aa_src`.
    fn take_aa_src(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        rt: &RenderTarget,
        ready: bool,
    ) -> Result<RenderTarget, String> {
        if ready
            && let Some(src) = self.aa_src.take()
            && (src.width, src.height) == (rt.width, rt.height)
        {
            return Ok(src);
        }
        self.copy_for_aa(list, device, pipelines, rt)
    }

    /// A copy of `rt` for a pass that filters it back into itself (returned to `aa_src` by the caller).
    fn copy_for_aa(
        &mut self,
        list: &mut B::CommandList,
        device: &B::Device,
        pipelines: &mut B::PipelineCache,
        rt: &RenderTarget,
    ) -> Result<RenderTarget, String> {
        let src = match self.aa_src.take() {
            Some(t) if (t.width, t.height) == (rt.width, rt.height) => t,
            _ => render_target::<B>(device, rt.width, rt.height)?,
        };
        let view = |v: &View| v.as_own::<B>().cloned().ok_or("a target of another renderer");
        let (from, to) = (view(&rt.unorm_view)?, view(&src.unorm_view)?);
        let mut fs = Fullscreen::<B> { device, pipelines, sampler: self.sampler };
        fs.pass(list, &self.copy, &to, src.unorm_format, &aa_constants(rt), &[Some(&from)])?;
        Ok(src)
    }
}

const SMAA_AREA_W: u32 = 132;
const SMAA_AREA_H: u32 = 192;
const SMAA_SEARCH_W: u32 = 33;
const SMAA_SEARCH_H: u32 = 99;

fn smaa_piece(a: f32, b: f32, ya: f32, yb: f32, x0: f32) -> (f32, f32) {
    let from = a.max(x0);
    let to = b.min(x0 + 1.0);
    if to <= from {
        return (0.0, 0.0);
    }
    let height = ya + (yb - ya) * (((from + to) * 0.5 - a) / (b - a));
    let area = height * (to - from);
    (area.max(0.0), (-area).max(0.0))
}

/// Generates the SMAA area LUT (`132x192` Rgba8Unorm, values scaled by 2x into `[0..255]`):
/// - rows `0..132`: orthogonal areas (`4x4` crossing patterns x `33x33` distances `(before, after)`).
/// - rows `132..183`: diagonal areas (`3x3` endpoint patterns x `17x17` distances `(d1, d2)`).
fn build_smaa_area_lut() -> Vec<u8> {
    let mut data = vec![0u8; (SMAA_AREA_W * SMAA_AREA_H * 4) as usize];
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let mut put = |x: u32, y: u32, a: (f32, f32)| {
        let i = ((y * SMAA_AREA_W + x) * 4) as usize;
        data[i] = q(a.0 * 2.0);
        data[i + 1] = q(a.1 * 2.0);
        data[i + 3] = 255;
    };
    for p2 in 0..4u32 {
        let (c2x, c2y) = (f32::from((p2 & 1) as u8), f32::from(((p2 >> 1) & 1) as u8));
        for p1 in 0..4u32 {
            let (c1x, c1y) = (f32::from((p1 & 1) as u8), f32::from(((p1 >> 1) & 1) as u8));
            let mut h1 = 0.5 * (c1x - c1y);
            let mut h2 = 0.5 * (c2x - c2y);
            if p1 == 3 {
                h1 = -h2;
            }
            if p2 == 3 {
                h2 = -h1;
            }
            for after in 0..=32u32 {
                for before in 0..=32u32 {
                    let area = if before == 0 && after == 0 && p1 == 3 && p2 == 3 {
                        (0.0, 0.0)
                    } else {
                        let span = (before + after + 1) as f32;
                        let a0 = smaa_piece(0.0, span * 0.5, h1, 0.0, before as f32);
                        let a1 = smaa_piece(span * 0.5, span, 0.0, h2, before as f32);
                        (a0.0 + a1.0, a0.1 + a1.1)
                    };
                    put(p1 * 33 + before, p2 * 33 + after, area);
                }
            }
        }
    }
    const HEIGHTS: [f32; 3] = [-0.5, 0.0, 0.5];
    for (h2_idx, &h2) in HEIGHTS.iter().enumerate() {
        for (h1_idx, &h1) in HEIGHTS.iter().enumerate() {
            for d2 in 0..=16u32 {
                for d1 in 0..=16u32 {
                    let total = (d1 + d2 + 1) as f32;
                    let area = if total >= 2.0 {
                        let a0 = smaa_piece(0.0, total * 0.5, h1, 0.0, d1 as f32);
                        let a1 = smaa_piece(total * 0.5, total, 0.0, h2, d1 as f32);
                        (a0.0 + a1.0, a0.1 + a1.1)
                    } else {
                        (0.0, 0.0)
                    };
                    put(h1_idx as u32 * 17 + d1, 132 + h2_idx as u32 * 17 + d2, area);
                }
            }
        }
    }
    data
}

/// Decodes a quantized bilinear sample `idx in 0..=32` with superincreasing weights `(21, 7, 3, 1)` back into its
/// 4 source edge bits `(b0, b1, b2, b3)` using nearest-weight matching.
fn decode_smaa_bilinear(idx: u32) -> (bool, bool, bool, bool) {
    let (mut best_m, mut best_d) = (0u32, u32::MAX);
    for m in 0..16u32 {
        let sum = 21 * (m & 1) + 7 * ((m >> 1) & 1) + 3 * ((m >> 2) & 1) + ((m >> 3) & 1);
        let d = sum.abs_diff(idx);
        if d < best_d {
            best_d = d;
            best_m = m;
        }
    }
    ((best_m & 1) != 0, (best_m & 2) != 0, (best_m & 4) != 0, (best_m & 8) != 0)
}

/// Generates the SMAA 2-texel search LUT (`33x99` Rgba8Unorm):
/// - rows `0..33`: forward search (`after`)
/// - rows `33..66`: backward search step 0 (`before`, `k == 0`)
/// - rows `66..99`: backward search step >= 1 (`before`, `k >= 1`)
///
/// Channels: `r` = delta (0..2 encoded as `delta * 85`), `g`/`b` = endpoint crossing `(cx, cy)`, `a` = continue flag.
fn build_smaa_search_lut() -> Vec<u8> {
    let mut data = vec![0u8; (SMAA_SEARCH_W * SMAA_SEARCH_H * 4) as usize];
    for mode in 0..3u32 {
        for idx_c in 0..33u32 {
            let (c0_0, c1_0, c0_1, c1_1) = decode_smaa_bilinear(idx_c);
            let c0_any = c0_0 || c0_1;
            let c1_any = c1_0 || c1_1;
            for idx_l in 0..33u32 {
                let (l0, l1, _, _) = decode_smaa_bilinear(idx_l);
                let (delta, cx, cy, cont) = match mode {
                    0 => {
                        if c0_any {
                            (0u8, c0_0, c0_1, false)
                        } else if !l0 {
                            (0, false, false, false)
                        } else if c1_any {
                            (1, c1_0, c1_1, false)
                        } else if !l1 {
                            (1, false, false, false)
                        } else {
                            (2, false, false, true)
                        }
                    }
                    1 => {
                        if c0_any {
                            (0, c0_0, c0_1, false)
                        } else if !l1 {
                            (0, false, false, false)
                        } else if c1_any {
                            (1, c1_0, c1_1, false)
                        } else {
                            (1, false, false, true)
                        }
                    }
                    _ => {
                        if !l0 {
                            (0, false, false, false)
                        } else if c0_any {
                            (1, c0_0, c0_1, false)
                        } else if !l1 {
                            (1, false, false, false)
                        } else if c1_any {
                            (2, c1_0, c1_1, false)
                        } else {
                            (2, false, false, true)
                        }
                    }
                };
                let y = mode * 33 + idx_c;
                let i = ((y * SMAA_SEARCH_W + idx_l) * 4) as usize;
                data[i] = delta * 85;
                data[i + 1] = if cx { 255 } else { 0 };
                data[i + 2] = if cy { 255 } else { 0 };
                data[i + 3] = if cont { 255 } else { 0 };
            }
        }
    }
    data
}

/// The constants of FXAA and SMAA: p2 the size of the image in pixels and one texel of it.
fn aa_constants(rt: &RenderTarget) -> PostCb {
    let (w, h) = (rt.width.max(1) as f32, rt.height.max(1) as f32);
    let mut c = PostCb::zeroed();
    c.v[8..12].copy_from_slice(&[w, h, 1.0 / w, 1.0 / h]);
    c
}

/// A texture of screen-space global illumination's history, of `w` x `h`.
fn gi_texture<B: RenderBackend>(device: &B::Device, w: u32, h: u32) -> Result<View, String> {
    let desc = TextureDesc::d2(w, h, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    Ok(View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)))
}

/// A texture of automatic exposure's state: one HDR pixel.
fn exposure_texture<B: RenderBackend>(device: &B::Device) -> Result<View, String> {
    let desc = TextureDesc::d2(1, 1, Format::Rgba16Float, Usage::RENDER_TARGET | Usage::SAMPLED);
    let texture = device.create_texture(&desc)?;
    Ok(View::own(Arc::new(device.create_view(&texture, &whole(&desc))?)))
}
