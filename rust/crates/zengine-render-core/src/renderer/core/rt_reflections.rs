//! Hardware ray-traced specular reflections over the DDGI RayQuery TLAS.
//! Automatically falls back to SSR when hardware ray queries or the DDGI TLAS are unavailable.

use super::restir::RayScene;
use super::*;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Constants {
    inverse: [f32; 16],
    current: [f32; 16],
    previous: [f32; 16],
    camera_pos: [f32; 4],
    size: [u32; 2],
    trace_size: [u32; 2],
    frame: u32,
    flags: u32,
    max_distance: f32,
    max_brightness: f32,
    jitter_delta: [f32; 2],
    depth_params: [f32; 2],
}

type Image<B> = Arc<<B as RenderBackend>::View>;

struct History<B: RenderBackend> {
    camera: (u64, u64, u64),
    size: [u32; 2],
    trace_size: [u32; 2],
    frame: u32,
    previous: [f32; 16],
    trace: Image<B>,
    hit: [Image<B>; 2],
    history: [Image<B>; 2],
    output: Image<B>,
}

pub(super) struct Kernels<B: RenderBackend> {
    trace: B::Pipeline,
    denoise: B::Pipeline,
}

#[cfg(not(target_os = "emscripten"))]
pub fn rt_reflections_kernel_source() -> (String, Vec<String>) {
    let source = format!("{}\n{}", ddgi::ddgi_kernel_source(), crate::builtin_hlsl::RT_REFLECTIONS);
    let defines = vec!["ZENGINE_RAY_QUERY=1".to_owned(), "ZENGINE_RESTIR=1".to_owned()];
    (source, defines)
}

#[cfg(not(target_os = "emscripten"))]
fn compile<B: RenderBackend>(entry: &str) -> Result<Vec<u8>, String> {
    let (source, defines) = rt_reflections_kernel_source();
    B::compile_ray_kernel(&source, entry, &defines).map(|p| p.0)
}

impl<B: RenderBackend> Kernels<B> {
    pub(super) fn new(device: &B::Device) -> Option<Self> {
        #[cfg(target_os = "emscripten")]
        let _ = device;
        #[cfg(not(target_os = "emscripten"))]
        if device.ray_queries() {
            let kernel = |name| device.create_compute_pipeline(&compile::<B>(name)?);
            let build = || -> Result<Self, String> {
                Ok(Self { trace: kernel("CSRtReflectionsTrace")?, denoise: kernel("CSRtReflectionsDenoise")? })
            };
            match build() {
                Ok(kernels) => return Some(kernels),
                Err(e) => zengine_core::log_warn!("RT reflections unavailable ({e}), falling back to SSR"),
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &self,
        list: &mut B::CommandList,
        device: &B::Device,
        rt: &mut RenderTarget,
        vp: &ViewParams<'_>,
        hdr: &B::View,
        normals: &B::View,
        scene: &RayScene<'_, B>,
        motion: Option<&temporal::History<B>>,
    ) -> Result<Image<B>, String> {
        let size = [rt.width.max(1), rt.height.max(1)];
        let half = vp.post.ssr_half;
        let trace_size = if half { [size[0].div_ceil(2), size[1].div_ceil(2)] } else { size };
        let camera = (scene.uid, vp.history, vp.gi_view);
        let depth = rt.depth_view.as_own::<B>().ok_or("invalid RT reflections depth")?;
        let view_proj = vp.view * vp.proj;
        let current = cb::mat(&view_proj);
        let inverse = cb::mat(&view_proj.inverse());

        if rt
            .rt_reflections
            .as_ref()
            .and_then(|h| h.downcast_ref::<History<B>>())
            .is_none_or(|h| h.size != size || h.trace_size != trace_size || h.camera != camera)
        {
            let make =
                |dim| temporal::image_usage::<B>(device, dim, Format::Rgba16Float, Usage::SAMPLED | Usage::STORAGE);
            rt.rt_reflections = Some(Box::new(History::<B> {
                camera,
                size,
                trace_size,
                frame: 0,
                previous: current,
                trace: make(trace_size)?,
                hit: [make(trace_size)?, make(trace_size)?],
                history: [make(size)?, make(size)?],
                output: make(size)?,
            }));
        }
        let history = rt
            .rt_reflections
            .as_mut()
            .and_then(|h| h.downcast_mut::<History<B>>())
            .ok_or("invalid RT reflections history")?;
        let valid = history.frame != 0 && rt.has_prev && motion.is_none_or(|h| h.frame != 0);
        let flags = u32::from(valid)
            | (u32::from(motion.is_some()) << 1)
            | (u32::from(vp.proj.m[2][3] == 0.0) << 2)
            | (u32::from(half) << 3);
        let cb = Constants {
            inverse,
            current,
            previous: history.previous,
            camera_pos: [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, vp.post.ssr_intensity.clamp(0.0, 2.0)],
            size,
            trace_size,
            frame: history.frame,
            flags,
            max_distance: vp.post.ssr_max_distance.clamp(1.0, 500.0),
            max_brightness: (vp.config.gi_brightest_clamp * 4.0).clamp(4.0, 64.0),
            jitter_delta: motion.map_or([0.0; 2], |h| std::array::from_fn(|i| h.prev_jitter[i] - h.jitter[i])),
            depth_params: [vp.proj.m[2][2], vp.proj.m[3][2]],
        };
        let idx = (history.frame & 1) as usize;
        let (prev_hit, cur_hit) = (&history.hit[idx], &history.hit[idx ^ 1]);
        let (old_hist, new_hist) = (&history.history[idx], &history.history[idx ^ 1]);

        let mut src = [Bind::None; 15];
        src[..8].copy_from_slice(&scene.binds);
        src[8] = Bind::Texture(depth);
        src[9] = Bind::Texture(normals);
        src[10] = Bind::Texture(hdr);

        list.set_pipeline(&self.trace);
        list.set_constants(0, bytemuck::bytes_of(&scene.params))?;
        list.set_constants(3, bytemuck::bytes_of(&cb))?;
        list.set_resources(&src[..11])?;
        list.set_storage(&[Bind::Texture(&history.trace), Bind::Texture(cur_hit)])?;
        list.dispatch(trace_size[0].div_ceil(8), trace_size[1].div_ceil(8), 1);

        list.set_pipeline(&self.denoise);
        src[..8].fill(Bind::None);
        src[10] = Bind::Texture(&history.trace);
        src[11] = Bind::Texture(cur_hit);
        src[12] = Bind::Texture(old_hist);
        src[13] = Bind::Texture(motion.map_or(normals, |h| &h.motion));
        src[14] = Bind::Texture(prev_hit);
        list.set_resources(&src)?;
        list.set_storage(&[Bind::Texture(&history.output), Bind::Texture(new_hist)])?;
        list.dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        list.bind_for_draws();

        history.frame = history.frame.wrapping_add(1);
        history.previous = current;
        Ok(history.output.clone())
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn rt_reflections_compiles_dxil_and_spirv() {
    use crate::renderer::backend::{D3d12, Vulkan};
    for entry in ["CSRtReflectionsTrace", "CSRtReflectionsDenoise"] {
        assert!(!compile::<D3d12>(entry).unwrap().is_empty());
        assert!(!compile::<Vulkan>(entry).unwrap().is_empty());
    }
}
