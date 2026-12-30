//! AMD FSR 3.1.6: the compute passes, their working textures and one display target's camera history.
use super::*;
use crate::renderer::fsr3;

type Image<B> = Arc<<B as RenderBackend>::View>;

#[derive(Clone, Copy)]
#[repr(usize)]
enum Kernel {
    ClearDepth,
    Prepare,
    Luma,
    ShadingPyramid,
    Reduce,
    Shading,
    Reactive,
    Reactivity,
    Instability,
    Accumulate,
    Rcas,
}

pub(super) struct Programs<B: RenderBackend> {
    pipelines: Vec<B::Pipeline>,
    linear: B::Sampler,
    point: B::Sampler,
    pub(super) camera: Program,
    pub(super) rigid: Program,
    pub(super) deformed: Program,
    pub(super) skin: Program,
    pub(super) sprite: Program,
    pub(super) copy: Program,
    pub(super) depth: Program,
}

impl<B: RenderBackend> Programs<B> {
    pub(super) fn new(device: &B::Device) -> Result<Self, String> {
        #[cfg(target_os = "emscripten")]
        let pipelines = crate::program::shader_hashes::FSR3_HASHES
            .iter()
            .map(|&hash| {
                let (code, _) = B::compile_stage_hashed(hash, "CS", Stage::Compute, &[])?;
                device.create_compute_pipeline(&code)
            })
            .collect::<Result<_, String>>()?;
        #[cfg(not(target_os = "emscripten"))]
        let defines: Vec<String> =
            if device.compact_storage() { vec!["ZENGINE_FSR3_COMPACT=1".to_owned()] } else { Vec::new() };
        #[cfg(not(target_os = "emscripten"))]
        let pipelines = fsr3::KERNELS
            .iter()
            .map(|src| {
                let (code, _) = B::compile_stage(src, "CS", Stage::Compute, &defines)?;
                device.create_compute_pipeline(&code)
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            pipelines,
            linear: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            point: device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp))?,
            camera: builtin_program::<B>("VSFull", Some("PSCameraMotion"))?,
            rigid: builtin_program::<B>("VSMotion", Some("PSMotion"))?,
            deformed: builtin_program::<B>("VSDeformedMotion", Some("PSMotion"))?,
            skin: builtin_program::<B>("VSSkinMotion", Some("PSMotion"))?,
            sprite: builtin_program::<B>("VSSpriteMotion", Some("PSSpriteMotion"))?,
            depth: builtin_program::<B>("VSFull", Some("PSDisplayDepth"))?,
            copy: builtin_program::<B>("VSFull", Some("PSCopy"))?,
        })
    }
}

type PreviousObject<B> = (u64, Mat4, Option<Arc<Vec<[f32; 16]>>>, Option<(Arc<<B as RenderBackend>::Buffer>, u64)>);

/// Matches cbFSR3Upscaler in ffx_fsr3upscaler_callbacks_hlsl.h, including the projection extension.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Constants {
    render: [u32; 2],
    previous_render: [u32; 2],
    display: [u32; 2],
    previous_display: [u32; 2],
    max_render: [u32; 2],
    max_display: [u32; 2],
    device_to_view: [f32; 4],
    jitter: [f32; 2],
    previous_jitter: [f32; 2],
    motion_scale: [f32; 2],
    downscale: [f32; 2],
    jitter_cancellation: [f32; 2],
    tan_half_fov: f32,
    phases: f32,
    delta_time: f32,
    delta_pre_exposure: f32,
    meters: f32,
    frame: f32,
    velocity: f32,
    reactiveness: f32,
    shading_change: f32,
    accumulation: f32,
    disocclusion: f32,
    orthographic: u32,
    padding: [u32; 2],
}

pub(super) struct History<B: RenderBackend> {
    pub(super) size: [u32; 4],
    pub(super) camera: (u64, u64),
    pub(super) frame: u32,
    pub(super) prev_vp: Mat4,
    pub(super) jitter: [f32; 2],
    pub(super) prev_jitter: [f32; 2],
    /// 0..1, of the view drawn.
    pub(super) sharpness: f32,
    last: std::time::Instant,
    pub(super) objects: FastMap<(ObjectId, u32), PreviousObject<B>>,
    /// Previous world matrices of 2D sprites for sprite motion vectors.
    pub(super) sprites: FastMap<ObjectId, Mat4>,
    /// Scene time (`frame.time_params[1]`) of the previous frame for procedural shader motion passes.
    pub(super) prev_time: f32,
    pub(super) batch_version: u64,
    /// The latest move of the batches' instances `batches` hold ([`Scene::instances_moved`]).
    pub(super) batch_moved: u64,
    pub(super) batches: Vec<Arc<Vec<Mat4>>>,
    pub(super) motion: Image<B>,
    pub(super) opaque: Image<B>,
    reconstructed: B::Buffer,
    dilated_mv: Image<B>,
    dilated_depth: Image<B>,
    far: Image<B>,
    luma: [Image<B>; 2],
    luma_mips: Vec<Image<B>>,
    /// Unique 1x1 dummy UAV views for unused trailing SPD mip slots (`u1..u5`, G-16.1).
    spd_dummy: [Image<B>; 5],
    shading_mips: [Image<B>; 3],
    shading: Image<B>,
    masks: Image<B>,
    composition: Image<B>,
    dilated_masks: Image<B>,
    locks: Image<B>,
    accumulation: [Image<B>; 2],
    luma_history: [Image<B>; 2],
    instability: Image<B>,
    color_history: [Image<B>; 2],
    output: Image<B>,
    unit_exposure: Image<B>,
}

fn image<B: RenderBackend>(device: &B::Device, size: [u32; 2], format: Format) -> Result<Image<B>, String> {
    let desc = TextureDesc::d2(size[0], size[1], format, Usage::SAMPLED | Usage::STORAGE | Usage::RENDER_TARGET);
    let tex = device.create_texture(&desc)?;
    Ok(Arc::new(device.create_view(&tex, &whole(&desc))?))
}

pub(super) fn image_usage<B: RenderBackend>(
    device: &B::Device,
    size: [u32; 2],
    format: Format,
    usage: Usage,
) -> Result<Image<B>, String> {
    let desc = TextureDesc::d2(size[0], size[1], format, usage);
    let tex = device.create_texture(&desc)?;
    Ok(Arc::new(device.create_view(&tex, &whole(&desc))?))
}

impl<B: RenderBackend> History<B> {
    pub(super) fn new(device: &B::Device, size: [u32; 4], camera: (u64, u64)) -> Result<Self, String> {
        let [w, h, dw, dh] = size;
        let low = [w, h];
        let high = [dw, dh];
        let half = [(w / 2).max(1), (h / 2).max(1)];
        let compact = device.compact_storage();
        let hdr = |s| image::<B>(device, s, HDR_FORMAT);
        let r8 = |s| image::<B>(device, s, if compact { Format::R8Unorm } else { HDR_FORMAT });
        let r16 = |s| image::<B>(device, s, if compact { Format::R16Float } else { HDR_FORMAT });
        let rg16 = |s| image::<B>(device, s, if compact { Format::Rg16Float } else { HDR_FORMAT });
        let storage_only = Usage::SAMPLED | Usage::STORAGE;
        let mut luma_mips = Vec::new();
        let mut level = half;
        loop {
            luma_mips.push(image_usage::<B>(device, level, HDR_FORMAT, storage_only)?);
            if level == [1, 1] {
                break;
            }
            level = level.map(|n| n.div_ceil(2));
        }
        let spd_dummy = [
            image_usage::<B>(device, [1, 1], HDR_FORMAT, storage_only)?,
            image_usage::<B>(device, [1, 1], HDR_FORMAT, storage_only)?,
            image_usage::<B>(device, [1, 1], HDR_FORMAT, storage_only)?,
            image_usage::<B>(device, [1, 1], HDR_FORMAT, storage_only)?,
            image_usage::<B>(device, [1, 1], HDR_FORMAT, storage_only)?,
        ];
        Ok(Self {
            size,
            camera,
            frame: 0,
            prev_vp: Mat4::IDENTITY,
            jitter: [0.0; 2],
            prev_jitter: [0.0; 2],
            sharpness: 0.0,
            last: std::time::Instant::now(),
            objects: Default::default(),
            sprites: Default::default(),
            prev_time: 0.0,
            batch_version: 0,
            batch_moved: 0,
            batches: Vec::new(),
            reconstructed: device
                .create_buffer(u64::from(w) * u64::from(h) * 4, rhi::BufferUsage::STORAGE | rhi::BufferUsage::READ)?,
            motion: image_usage::<B>(device, low, Format::Rg16Float, Usage::SAMPLED | Usage::RENDER_TARGET)?,
            opaque: image_usage::<B>(device, low, HDR_FORMAT, Usage::SAMPLED | Usage::RENDER_TARGET)?,
            dilated_mv: rg16(low)?,
            dilated_depth: image_usage::<B>(device, low, Format::R32Float, storage_only)?,
            far: r16(low)?,
            luma: [r16(low)?, r16(low)?],
            luma_mips,
            spd_dummy,
            shading_mips: [rg16(half)?, rg16(half.map(|n| n.div_ceil(2)))?, rg16(half.map(|n| n.div_ceil(4)))?],
            shading: r8(half)?,
            masks: r8(low)?,
            composition: r8(low)?,
            dilated_masks: image_usage::<B>(device, low, Format::Rgba8Unorm, storage_only)?,
            locks: image_usage::<B>(
                device,
                high,
                if compact { Format::R8Unorm } else { Format::R32Float },
                storage_only,
            )?,
            accumulation: [r8(low)?, r8(low)?],
            luma_history: [hdr(low)?, hdr(low)?],
            instability: r16(low)?,
            color_history: [hdr(high)?, hdr(high)?],
            output: image_usage::<B>(
                device,
                high,
                if compact { Format::R11G11B10Float } else { HDR_FORMAT },
                storage_only,
            )?,
            unit_exposure: hdr([1, 1])?,
        })
    }

    pub(super) fn start<'a>(&mut self, vp: &ViewParams<'a>) -> ViewParams<'a> {
        let [w, h, dw, _] = self.size;
        self.jitter = fsr3::jitter(self.frame, fsr3::phases(w, dw));
        if self.frame == 0 {
            self.prev_vp = vp.view * vp.proj.to_reversed_z();
            self.prev_jitter = self.jitter;
        }
        let mut view = vp.clone();
        let mut shift = Mat4::IDENTITY;
        shift.m[3][0] = 2.0 * self.jitter[0] / w as f32;
        shift.m[3][1] = -2.0 * self.jitter[1] / h as f32;
        view.proj = vp.proj * shift;
        view
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve(
        &mut self,
        list: &mut B::CommandList,
        shaders: &Programs<B>,
        hdr: &B::View,
        composited: &B::View,
        depth: &B::View,
        projection: &Mat4,
    ) -> Result<Image<B>, String> {
        let [w, h, dw, dh] = self.size;
        let low = [w, h];
        let high = [dw, dh];
        let half = [(w / 2).max(1), (h / 2).max(1)];
        let prev = (self.frame % 2) as usize;
        let next = 1 - prev;
        if self.frame == 0 {
            for v in [&self.accumulation[prev], &self.luma[prev], &self.color_history[prev], &self.luma_history[prev]] {
                list.clear(v, [0.0; 4]);
            }
            list.clear(&self.unit_exposure, [1.0; 4]);
        }
        let m = &projection.m;
        let cb = Constants {
            render: low,
            previous_render: low,
            display: high,
            previous_display: high,
            max_render: low,
            max_display: high,
            device_to_view: [m[2][2], m[3][2], 1.0 / m[0][0], 1.0 / m[1][1]],
            jitter: self.jitter,
            previous_jitter: self.prev_jitter,
            motion_scale: [1.0; 2],
            downscale: [w as f32 / dw as f32, h as f32 / dh as f32],
            jitter_cancellation: [0.0; 2],
            tan_half_fov: 1.0 / m[0][0],
            phases: fsr3::phases(w, dw) as f32,
            delta_time: self.last.elapsed().as_secs_f32().min(1.0),
            delta_pre_exposure: 1.0,
            meters: 1.0,
            frame: self.frame as f32,
            velocity: 1.0,
            reactiveness: 1.0,
            shading_change: 1.0,
            accumulation: 1.0 / 3.0,
            disocclusion: -1.0 / 3.0,
            orthographic: u32::from(m[3][3] != 0.0),
            padding: [0; 2],
        };
        let buffer = || -> OwnBind<'_, B> {
            Bind::Buffer(
                &self.reconstructed,
                rhi::BufferRange { offset: 0, size: u64::from(w) * u64::from(h) * 4, stride: 4 },
            )
        };
        fn tex<'a, V, Buf, Acc>(v: &'a Arc<V>) -> Bind<'a, V, Buf, Acc> {
            Bind::Texture(v)
        }
        // Upload the shared `cbFSR3Upscaler` constants (`b0`) and bind the compute samplers once for all dispatches
        // in `resolve` instead of re-uploading and rebinding on every kernel (G-16.1).
        list.set_pipeline(&shaders.pipelines[Kernel::ClearDepth as usize]);
        list.set_constants(0, bytemuck::bytes_of(&cb))?;
        list.set_samplers(&[shaders.point, shaders.linear])?;
        let mut run = |kernel: Kernel,
                       size: [u32; 2],
                       group: u32,
                       reads: &[OwnBind<'_, B>],
                       writes: &[OwnBind<'_, B>],
                       extra: &[u32]|
         -> Result<(), String> {
            list.set_pipeline(&shaders.pipelines[kernel as usize]);
            if !extra.is_empty() {
                list.set_constants(1, bytemuck::cast_slice(extra))?;
            }
            list.set_resources(reads)?;
            list.set_storage(writes)?;
            list.dispatch(size[0].div_ceil(group), size[1].div_ceil(group), 1);
            Ok(())
        };
        // Clears `reconstructed` (render size) and `locks` (display size) in one compute dispatch (no render-pass clear).
        run(Kernel::ClearDepth, high, 8, &[], &[buffer(), tex(&self.locks)], &[])?;
        run(
            Kernel::Prepare,
            low,
            8,
            &[tex(&self.motion), Bind::Texture(depth), Bind::Texture(hdr)],
            &[tex(&self.dilated_mv), tex(&self.dilated_depth), buffer(), tex(&self.far), tex(&self.luma[next])],
            &[],
        )?;
        // Multi-level SPD luma pyramid: writes up to 6 mip levels per dispatch (2 dispatches at 1080p/4K instead of ~11).
        let spd_slot = |start: usize, k: usize| -> OwnBind<'_, B> {
            if let Some(m) = self.luma_mips.get(start + k) { tex(m) } else { tex(&self.spd_dummy[k - 1]) }
        };
        let first_count = self.luma_mips.len().min(6);
        let first_writes =
            [spd_slot(0, 0), spd_slot(0, 1), spd_slot(0, 2), spd_slot(0, 3), spd_slot(0, 4), spd_slot(0, 5)];
        run(
            Kernel::Luma,
            half,
            32,
            &[tex(&self.luma[next]), tex(&self.far)],
            &first_writes,
            &[first_count as u32, 0, 0, 0],
        )?;
        let mut written = first_count;
        let mut level = half;
        for _ in 0..first_count {
            level = level.map(|n| n.div_ceil(2));
        }
        while written < self.luma_mips.len() {
            let count = (self.luma_mips.len() - written).min(6);
            let writes = [
                spd_slot(written, 0),
                spd_slot(written, 1),
                spd_slot(written, 2),
                spd_slot(written, 3),
                spd_slot(written, 4),
                spd_slot(written, 5),
            ];
            run(Kernel::Reduce, level, 32, &[tex(&self.luma_mips[written - 1])], &writes, &[count as u32, 0, 0, 0])?;
            written += count;
            for _ in 0..count {
                level = level.map(|n| n.div_ceil(2));
            }
        }
        let exposure = &self.unit_exposure;
        // Single-pass 3-level SPD for shading_mips[0..3] (zero Reduce dispatches).
        run(
            Kernel::ShadingPyramid,
            half,
            16,
            &[tex(&self.luma[next]), tex(&self.luma[prev]), tex(&self.dilated_mv), tex(exposure)],
            &self.shading_mips.each_ref().map(tex),
            &[],
        )?;
        run(Kernel::Shading, half, 8, &self.shading_mips.each_ref().map(tex), &[tex(&self.shading)], &[])?;
        run(
            Kernel::Reactive,
            low,
            8,
            &[tex(&self.opaque), Bind::Texture(composited)],
            &[tex(&self.masks), tex(&self.composition)],
            &[1.0f32.to_bits(), 0, 0, 1],
        )?;
        run(
            Kernel::Reactivity,
            low,
            8,
            &[
                buffer(),
                tex(&self.dilated_mv),
                tex(&self.dilated_depth),
                tex(&self.masks),
                tex(&self.composition),
                tex(&self.accumulation[prev]),
                tex(&self.shading),
                tex(&self.luma[next]),
                tex(exposure),
            ],
            &[tex(&self.dilated_masks), tex(&self.locks), tex(&self.accumulation[next])],
            &[],
        )?;
        let last_luma = self.luma_mips.last().ok_or("temporal: missing luma mip")?;
        run(
            Kernel::Instability,
            low,
            8,
            &[
                tex(exposure),
                tex(&self.dilated_masks),
                tex(&self.dilated_mv),
                tex(last_luma),
                tex(&self.luma_history[prev]),
                tex(&self.luma_mips[0]),
                tex(&self.luma[next]),
            ],
            &[tex(&self.luma_history[next]), tex(&self.instability)],
            &[],
        )?;
        run(
            Kernel::Accumulate,
            high,
            8,
            &[
                tex(exposure),
                tex(&self.dilated_masks),
                tex(&self.dilated_mv),
                tex(&self.color_history[prev]),
                Bind::None,
                tex(&self.luma_mips[0]),
                tex(&self.luma[next]),
                tex(&self.instability),
                Bind::Texture(hdr),
                tex(&self.locks),
            ],
            &[tex(&self.color_history[next])],
            &[],
        )?;
        run(
            Kernel::Rcas,
            high,
            16,
            &[tex(exposure), tex(&self.color_history[next])],
            &[tex(&self.output)],
            &[2.0f32.powf(-2.0 * (1.0 - self.sharpness.clamp(0.0, 1.0))).to_bits(), 0, 0, 0],
        )?;
        self.last = std::time::Instant::now();
        self.frame = self.frame.saturating_add(1);
        self.prev_jitter = self.jitter;
        Ok(self.output.clone())
    }
}

#[cfg(all(test, not(target_os = "emscripten")))]
mod tests {
    use super::*;
    use zengine_scene::InstanceBatch;

    fn check_velocity<B: RenderBackend>() {
        zengine_scene::components::register_builtin_components();
        let mut renderer = match State::<B>::headless(false) {
            Ok(state) => state,
            Err(e) if std::env::var_os("CI").is_some() => return eprintln!("skipped: {e}"),
            Err(e) => panic!("{e}"),
        };
        let mut db = AssetDatabase::new();
        let mut scene = Scene::new();
        let go = scene.create("Cube", None);
        scene.add_component(go, "MeshRenderer").unwrap();
        scene.set_position(go, Vec3::new(-1.0, 0.7, 3.0));
        let batch = |x| InstanceBatch {
            mesh: "builtin:Cube".into(),
            material: "builtin:Red".into(),
            layer: 0,
            matrices: vec![Mat4::from_translation(Vec3::new(x, -0.7, 3.0))],
            cast_shadows: false,
            receive_shadows: false,
            ..Default::default()
        };
        scene.set_instances(vec![batch(1.0)]);
        let vp = ViewParams {
            proj: Mat4::ortho_lh(4.0, 4.0, 0.1, 20.0),
            temporal_upscale: Some((0.5, 0.8)),
            view: Mat4::IDENTITY,
            shadows: false,
            use_skybox: false,
            ..Default::default()
        };
        let mut target = renderer.create_render_target(128, 128);
        renderer.render_scene(&mut db, &mut scene, &vp, &mut target);
        scene.set_position(go, Vec3::new(-0.5, 0.7, 3.0));
        scene.set_instances(vec![batch(0.5)]);
        renderer.render_scene(&mut db, &mut scene, &vp, &mut target);
        let history = target.temporal.as_ref().unwrap().downcast_ref::<History<B>>().unwrap();
        let velocity = renderer.device.read_back(&history.motion).unwrap();
        let stride = history.motion.desc().format.block().0 as usize;
        let x_at = |x, y| {
            let i: usize = (y * 64 + x) * stride;
            u16::from_le_bytes([velocity[i], velocity[i + 1]])
        };
        // A half-unit translation in a four-unit orthographic frustum: +/-0.125 UV as binary16.
        assert!(x_at(24usize, 21usize).abs_diff(0xb000) <= 1, "rigid motion within one binary16 ULP");
        assert!(x_at(40usize, 43usize).abs_diff(0x3000) <= 1, "instanced motion within one binary16 ULP");
        assert_eq!(x_at(5usize, 5usize) & 0x7fff, 0, "jitter alone produces no velocity");
    }

    #[cfg(windows)]
    #[test]
    fn previous_object_and_batch_transforms_reach_the_velocity_target_d3d12() {
        check_velocity::<crate::renderer::backend::D3d12>();
    }

    #[test]
    fn previous_object_and_batch_transforms_reach_the_velocity_target_vulkan() {
        check_velocity::<crate::renderer::backend::Vulkan>();
    }
}
