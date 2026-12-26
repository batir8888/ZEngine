//! Near-field diffuse GI using the current DDGI scene. Only a hardware view allocates reservoirs.

use super::post::GiInputs;
use super::*;

pub(super) struct RayScene<'a, B: OwnBackend> {
    pub uid: u64,
    pub binds: [OwnBind<'a, B>; 8],
    pub params: ddgi::Params,
}

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Constants {
    inverse: [f32; 16],
    current: [f32; 16],
    previous: [f32; 16],
    previous_inverse: [f32; 16],
    size: [u32; 2],
    frame: u32,
    flags: u32,
    radius: f32,
    brightness: f32,
    gi: f32,
    ao: f32,
    jitter_delta: [f32; 2],
    depth_params: [f32; 2],
}

type Image<B> = Arc<<B as OwnBackend>::View>;

struct History<B: OwnBackend> {
    camera: (u64, u64, u64),
    size: [u32; 2],
    frame: u32,
    previous: [f32; 16],
    previous_inverse: [f32; 16],
    // Four reservoir planes and the filtered result. Never alias a dispatch's inputs with its outputs.
    planes: [[Image<B>; 5]; 2],
    noisy: Image<B>,
    output: Image<B>,
}

pub(super) struct Kernels<B: OwnBackend> {
    temporal: B::Pipeline,
    spatial: B::Pipeline,
    denoise: B::Pipeline,
}

#[cfg(not(target_os = "emscripten"))]
pub(crate) fn restir_kernel_source() -> (String, [String; 2]) {
    let source = format!("{}\n{}", ddgi::ddgi_kernel_source(), include_str!("../../../shaders/restir_gi.hlsl"));
    let defines = ["ZENGINE_RAY_QUERY=1".to_owned(), "ZENGINE_RESTIR=1".to_owned()];
    (source, defines)
}

#[cfg(not(target_os = "emscripten"))]
fn compile<B: OwnBackend>(entry: &str) -> Result<Vec<u8>, String> {
    let (source, defines) = restir_kernel_source();
    B::compile_ray_kernel(&source, entry, &defines).map(|p| p.0)
}

impl<B: OwnBackend> Kernels<B> {
    pub(super) fn new(device: &B::Device) -> Option<Self> {
        #[cfg(target_os = "emscripten")]
        let _ = device;
        #[cfg(not(target_os = "emscripten"))]
        if device.ray_queries() {
            let kernel = |name| device.create_compute_pipeline(&compile::<B>(name)?);
            let build = || -> Result<Self, String> {
                Ok(Self {
                    temporal: kernel("CSTemporalGI")?,
                    spatial: kernel("CSSpatialGI")?,
                    denoise: kernel("CSDenoiseGI")?,
                })
            };
            match build() {
                Ok(kernels) => return Some(kernels),
                Err(e) => zengine_core::log_warn!("ReSTIR GI unavailable ({e}), using SSRTGI"),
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
        gi: &GiInputs<'_, B>,
        scene: &RayScene<'_, B>,
        motion: Option<&temporal::History<B>>,
    ) -> Result<Image<B>, String> {
        let size = [rt.width, rt.height];
        let camera = (scene.uid, vp.history, vp.gi_view);
        let depth = rt.depth_view.as_own::<B>().ok_or("invalid GI depth")?;
        if rt
            .restir
            .as_ref()
            .and_then(|h| h.downcast_ref::<History<B>>())
            .is_none_or(|h| h.size != size || h.camera != camera)
        {
            let image =
                || temporal::image_usage::<B>(device, size, Format::Rgba16Float, Usage::SAMPLED | Usage::STORAGE);
            let planes = || -> Result<_, String> { Ok([image()?, image()?, image()?, image()?, image()?]) };
            rt.restir = Some(Box::new(History::<B> {
                camera,
                size,
                frame: 0,
                previous: gi.frame.view_proj,
                previous_inverse: gi.frame.inv_view_proj,
                planes: [planes()?, planes()?],
                noisy: image()?,
                output: image()?,
            }));
        }
        let history =
            rt.restir.as_mut().and_then(|h| h.downcast_mut::<History<B>>()).ok_or("invalid ReSTIR history")?;
        let valid = history.frame != 0 && rt.has_prev && motion.is_none_or(|h| h.frame != 0);
        let cb = Constants {
            inverse: gi.frame.inv_view_proj,
            current: gi.frame.view_proj,
            previous: history.previous,
            previous_inverse: history.previous_inverse,
            size,
            frame: history.frame,
            flags: u32::from(valid) | (u32::from(motion.is_some()) << 1) | (u32::from(vp.proj.m[2][3] == 0.0) << 2),
            radius: vp.post.ssrtgi_radius.clamp(0.01, 1000.0),
            brightness: vp.config.gi_brightest_clamp.clamp(0.5, 64.0),
            gi: vp.post.ssrtgi_gi_intensity.max(0.0),
            ao: vp.post.ssrtgi_ao_intensity.max(0.0),
            jitter_delta: motion.map_or([0.0; 2], |h| std::array::from_fn(|i| h.prev_jitter[i] - h.jitter[i])),
            depth_params: [vp.proj.m[2][2], vp.proj.m[3][2]],
        };
        let idx = (history.frame & 1) as usize;
        let (old, new) = (&history.planes[idx], &history.planes[idx ^ 1]);
        let mut src = [Bind::None; 20];
        src[..8].copy_from_slice(&scene.binds);
        src[8..14].copy_from_slice(&[
            Bind::Texture(depth),
            Bind::Texture(normals),
            Bind::Texture(gi.diffuse),
            Bind::Texture(gi.indirect),
            Bind::Texture(hdr),
            Bind::Texture(motion.map_or(normals, |h| &h.motion)),
        ]);
        let dispatch = |list: &mut B::CommandList| list.dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        list.set_pipeline(&self.temporal);
        list.set_constants(0, bytemuck::bytes_of(&scene.params))?;
        list.set_constants(3, bytemuck::bytes_of(&cb))?;
        for (binding, image) in src[14..18].iter_mut().zip(old) {
            *binding = Bind::Texture(image);
        }
        list.set_resources(&src)?;
        list.set_storage(&[
            Bind::Texture(&new[0]),
            Bind::Texture(&new[1]),
            Bind::Texture(&new[2]),
            Bind::Texture(&new[3]),
        ])?;
        dispatch(list);

        list.set_pipeline(&self.spatial);
        src[..8].fill(Bind::None);
        for (binding, image) in src[14..18].iter_mut().zip(new) {
            *binding = Bind::Texture(image);
        }
        list.set_resources(&src)?;
        list.set_storage(&[Bind::Texture(&history.noisy)])?;
        dispatch(list);

        list.set_pipeline(&self.denoise);
        src[18] = Bind::Texture(&history.noisy);
        src[19] = Bind::Texture(&old[4]);
        list.set_resources(&src)?;
        list.set_storage(&[Bind::Texture(&history.output), Bind::Texture(&new[4])])?;
        dispatch(list);
        list.bind_for_draws();
        history.frame = history.frame.wrapping_add(1);
        history.previous = cb.current;
        history.previous_inverse = cb.inverse;
        Ok(history.output.clone())
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn restir_compiles_dxil_and_spirv() {
    use crate::renderer::own_backend::{D3d12, Vulkan};
    for entry in ["CSTemporalGI", "CSSpatialGI", "CSDenoiseGI"] {
        assert!(!compile::<D3d12>(entry).unwrap().is_empty());
        assert!(!compile::<Vulkan>(entry).unwrap().is_empty());
    }
}
