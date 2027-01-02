//! 3D Froxel Volumetric Lighting & Fog (`volumetric.hlsl`).
//!
//! Runs three compute passes over a camera-frustum 3D froxel grid (`Texture3D<Rgba16Float>`):
//! 1. `CSVolumetricInject`: evaluates directional + clustered point/spot lights with shadows and Henyey-Greenstein
//!    phase, ambient/DDGI in-scattering, height-exponential density + 3D noise (built-in or user `Texture3D`), and
//!    optional temporal reprojection into ping-pong 3D froxel volumes.
//! 2. `CSVolumetricAccumulate`: front-to-back Beer-Lambert integration along Z slices.
//! 3. `CSVolumetricApply`: depth-aware trilinear froxel compositing into HDR linear space (before bloom/tonemapping).
//!
//! Zero VRAM is allocated when `PostSettings::volumetric_lighting` is false, and WebGL 2 (no compute) skips cleanly.

use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_math::Vec3;

use super::scene::{CustomSamplers, MESH_SRVS, SceneViews};
use super::*;
use crate::cb::FrameCb;
use crate::dxc::Stage;
use crate::renderer::light_clusters;
use crate::rhi::{Bind, Format, TextureDesc, Usage};

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct VolumetricCb {
    prev_view_proj: [f32; 16],
    prev_cam_pos: [f32; 4],
    prev_cam_fwd: [f32; 4],
    depth_params: [f32; 4],
    scatter_params: [f32; 4],
    albedo: [f32; 4],
    noise_params: [f32; 4],
    noise_speed: [f32; 4],
    grid_size: [u32; 4],
    screen_size: [u32; 4],
}

type Image<B> = Arc<<B as RenderBackend>::View>;

struct History<B: RenderBackend> {
    camera: u64,
    grid: [u32; 3],
    screen: [u32; 2],
    frame: u32,
    prev_vp: [f32; 16],
    prev_pos: [f32; 3],
    prev_fwd: [f32; 3],
    /// Ping-pong 3D froxel scattering + extinction volumes (`Rgba16Float`).
    inject: [Image<B>; 2],
    /// Front-to-back integrated `(inscatter.rgb, transmittance.a)` 3D volume (`Rgba16Float`).
    integrated: Image<B>,
    /// Volumetric-composited HDR 2D image (`Rgba16Float`).
    output: Image<B>,
}

pub(super) struct Kernels<B: RenderBackend> {
    inject: B::Pipeline,
    accumulate: B::Pipeline,
    apply: B::Pipeline,
    fallback_noise: Image<B>,
}

fn make_3d<B: RenderBackend>(device: &B::Device, dim: [u32; 3]) -> Result<Image<B>, String> {
    let desc = TextureDesc::d3(
        dim[0].max(1),
        dim[1].max(1),
        dim[2].max(1),
        Format::Rgba16Float,
        Usage::SAMPLED | Usage::STORAGE,
    );
    let tex = device.create_texture(&desc)?;
    Ok(Arc::new(device.create_view(&tex, &whole(&desc))?))
}

#[cfg(not(target_os = "emscripten"))]
pub fn volumetric_kernel_source() -> String {
    format!("{}\n{}", crate::shader::ZENGINE_LIBRARY, crate::builtin_hlsl::VOLUMETRIC)
}

impl<B: RenderBackend> Kernels<B> {
    pub(super) fn new(device: &B::Device) -> Option<Self> {
        if crate::program::no_compute() {
            return None;
        }
        let build = || -> Result<Self, String> {
            let defs_vol = vec!["ZENGINE_COMPUTE_LIGHTING=1".to_owned()];
            let defs_apply = vec!["ZENGINE_COMPUTE_LIGHTING=1".to_owned(), "VOLUMETRIC_APPLY=1".to_owned()];
            #[cfg(target_os = "emscripten")]
            let (inject_code, accum_code, apply_code) = {
                // WebGPU uses precompiled WGSL stages keyed by source hash.
                let hash = crate::program::shader_hashes::VOLUMETRIC_HASH;
                (
                    B::compile_stage_hashed(hash, "CSVolumetricInject", Stage::Compute, &defs_vol)?.0,
                    B::compile_stage_hashed(hash, "CSVolumetricAccumulate", Stage::Compute, &defs_vol)?.0,
                    B::compile_stage_hashed(hash, "CSVolumetricApply", Stage::Compute, &defs_apply)?.0,
                )
            };
            #[cfg(not(target_os = "emscripten"))]
            let (inject_code, accum_code, apply_code) = {
                let src = volumetric_kernel_source();
                (
                    B::compile_stage(&src, "CSVolumetricInject", Stage::Compute, &defs_vol)?.0,
                    B::compile_stage(&src, "CSVolumetricAccumulate", Stage::Compute, &defs_vol)?.0,
                    B::compile_stage(&src, "CSVolumetricApply", Stage::Compute, &defs_apply)?.0,
                )
            };
            let inject = device.create_compute_pipeline(&inject_code)?;
            let accumulate = device.create_compute_pipeline(&accum_code)?;
            let apply = device.create_compute_pipeline(&apply_code)?;
            let noise_desc = TextureDesc::d3(1, 1, 1, Format::Rgba8Unorm, Usage::SAMPLED);
            let noise_tex = device.create_texture(&noise_desc)?;
            let fallback_noise = Arc::new(device.create_view(&noise_tex, &whole(&noise_desc))?);
            let mut list = device.command_list()?;
            list.write_texture_box(&fallback_noise, [0, 0, 0], [1, 1, 1], &[128, 128, 128, 255])?;
            list.use_texture(&fallback_noise);
            device.submit(list)?;
            Ok(Self { inject, accumulate, apply, fallback_noise })
        };
        match build() {
            Ok(k) => Some(k),
            Err(e) => {
                zengine_core::log_warn!("Volumetric lighting unavailable ({e})");
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &self,
        list: &mut B::CommandList,
        device: &B::Device,
        db: &mut AssetDatabase,
        textures: &mut Textures<B>,
        rt: &mut RenderTarget,
        vp: &ViewParams<'_>,
        f: &FrameCb,
        light_rows: &[[f32; 4]],
        scene_views: &SceneViews<'_, B>,
        samplers: &CustomSamplers<B>,
        hdr: &B::View,
    ) -> Result<Image<B>, String> {
        let grid = vp.config.volumetric_quality.grid_size();
        let screen = [rt.width.max(1), rt.height.max(1)];
        let depth = rt.depth_view.as_own::<B>().ok_or("invalid volumetric depth")?;
        let view_proj = vp.view * vp.proj.to_reversed_z();
        let cur_vp = cb::mat(&view_proj);
        let cam_pos = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z];
        let cam_fwd_v = Vec3::new(f.camera_fwd[0], f.camera_fwd[1], f.camera_fwd[2]);
        let cam_fwd = [cam_fwd_v.x, cam_fwd_v.y, cam_fwd_v.z];

        if rt
            .volumetric
            .as_ref()
            .and_then(|h| h.downcast_ref::<History<B>>())
            .is_none_or(|h| h.grid != grid || h.screen != screen || h.camera != vp.history)
        {
            rt.volumetric = Some(Box::new(History::<B> {
                camera: vp.history,
                grid,
                screen,
                frame: 0,
                prev_vp: cur_vp,
                prev_pos: cam_pos,
                prev_fwd: cam_fwd,
                inject: [make_3d::<B>(device, grid)?, make_3d::<B>(device, grid)?],
                integrated: make_3d::<B>(device, grid)?,
                output: temporal::image_usage::<B>(
                    device,
                    screen,
                    Format::Rgba16Float,
                    Usage::SAMPLED | Usage::STORAGE,
                )?,
            }));
        }

        // Resolve optional user Texture3D noise volume before borrowing `rt.volumetric`.
        let noise_tex = if !vp.post.volumetric_noise_texture.is_empty() && vp.post.volumetric_noise_intensity > 0.0 {
            db.load_texture(&vp.post.volumetric_noise_texture)
                .filter(|t| t.is_volume())
                .and_then(|t| upload::<B>(device, textures, &t).ok().flatten())
                .and_then(|(_, linear)| linear.as_own::<B>().cloned())
        } else {
            None
        };
        let has_noise_tex = noise_tex.is_some();
        let noise_view = noise_tex.unwrap_or_else(|| self.fallback_noise.clone());

        let history =
            rt.volumetric.as_mut().and_then(|h| h.downcast_mut::<History<B>>()).ok_or("invalid volumetric history")?;

        let near_z = 0.25f32;
        let far_z = vp.post.volumetric_max_distance.clamp(near_z + 1.0, 1000.0);
        let inv_log_range = 1.0 / (far_z / near_z).log2();
        let temporal_on = vp.config.volumetric_temporal;
        let temporal_valid = temporal_on && history.frame > 0;
        let to_lin = |c: f32| c.max(0.0).powf(2.2);
        let col = vp.post.volumetric_albedo;

        let cb = VolumetricCb {
            prev_view_proj: history.prev_vp,
            prev_cam_pos: [
                history.prev_pos[0],
                history.prev_pos[1],
                history.prev_pos[2],
                if temporal_on { 0.88 } else { 0.0 },
            ],
            prev_cam_fwd: [history.prev_fwd[0], history.prev_fwd[1], history.prev_fwd[2], history.frame as f32],
            depth_params: [near_z, far_z, inv_log_range, vp.post.volumetric_density.max(0.0)],
            scatter_params: [
                vp.post.volumetric_scattering.max(0.0),
                vp.post.volumetric_anisotropy.clamp(-0.9, 0.9),
                vp.post.volumetric_height_falloff.max(0.0),
                vp.post.volumetric_base_height,
            ],
            albedo: [to_lin(col.r), to_lin(col.g), to_lin(col.b), vp.post.volumetric_ambient.max(0.0)],
            noise_params: [
                vp.post.volumetric_noise_intensity.clamp(0.0, 1.0),
                vp.post.volumetric_noise_scale.max(0.001),
                f32::from(u8::from(has_noise_tex)),
                vp.time,
            ],
            noise_speed: [
                vp.post.volumetric_noise_speed.x,
                vp.post.volumetric_noise_speed.y,
                vp.post.volumetric_noise_speed.z,
                0.0,
            ],
            grid_size: [grid[0], grid[1], grid[2], u32::from(temporal_valid)],
            screen_size: [screen[0], screen[1], 0, 0],
        };

        let idx = (history.frame & 1) as usize;
        let (prev_vol, cur_vol) = (&history.inject[idx], &history.inject[idx ^ 1]);

        let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
        scene_views.bind(&mut binds);
        binds[27] = Bind::Texture(prev_vol);
        binds[28] = Bind::Texture(&noise_view);

        // Pass 1: Inject scattering + extinction + shadows + temporal reprojection into 3D froxels.
        list.set_pipeline(&self.inject);
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(3, bytemuck::bytes_of(&cb))?;
        debug_assert_eq!(light_rows.len(), light_clusters::LIGHT_ROWS_MAX);
        list.set_constants(7, bytemuck::cast_slice(light_rows))?;
        list.set_resources(&binds)?;
        list.set_samplers(&[samplers.linear, samplers.compare, samplers.point, samplers.clamped])?;
        list.set_storage(&[Bind::Texture(cur_vol)])?;
        list.dispatch(grid[0].div_ceil(4), grid[1].div_ceil(4), grid[2].div_ceil(4));

        // Pass 2: Front-to-back Beer-Lambert integration along Z slices.
        binds[27] = Bind::Texture(cur_vol);
        list.set_pipeline(&self.accumulate);
        list.set_resources(&binds[..29])?;
        list.set_storage(&[Bind::Texture(&history.integrated)])?;
        list.dispatch(grid[0].div_ceil(8), grid[1].div_ceil(8), 1);

        // Pass 3: Depth-aware trilinear froxel compositing into HDR linear image.
        let mut apply_binds: [OwnBind<'_, B>; 32] = [Bind::None; 32];
        apply_binds[29] = Bind::Texture(hdr);
        apply_binds[30] = Bind::Texture(depth);
        apply_binds[31] = Bind::Texture(&history.integrated);
        list.set_pipeline(&self.apply);
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(3, bytemuck::bytes_of(&cb))?;
        list.set_resources(&apply_binds)?;
        list.set_samplers(&[samplers.linear, samplers.compare, samplers.point, samplers.clamped])?;
        list.set_storage(&[Bind::Texture(&history.output)])?;
        list.dispatch(screen[0].div_ceil(8), screen[1].div_ceil(8), 1);
        list.bind_for_draws();

        history.frame = history.frame.wrapping_add(1);
        history.prev_vp = cur_vp;
        history.prev_pos = cam_pos;
        history.prev_fwd = cam_fwd;
        Ok(history.output.clone())
    }
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn volumetric_shaders_compile_dxil_and_spirv() {
    use crate::renderer::backend::{D3d12, Vulkan};
    let src = volumetric_kernel_source();
    let defs_vol = vec!["ZENGINE_COMPUTE_LIGHTING=1".to_owned()];
    let defs_apply = vec!["ZENGINE_COMPUTE_LIGHTING=1".to_owned(), "VOLUMETRIC_APPLY=1".to_owned()];
    for entry in ["CSVolumetricInject", "CSVolumetricAccumulate"] {
        assert!(!D3d12::compile_stage(&src, entry, Stage::Compute, &defs_vol).unwrap().0.is_empty());
        assert!(!Vulkan::compile_stage(&src, entry, Stage::Compute, &defs_vol).unwrap().0.is_empty());
    }
    assert!(!D3d12::compile_stage(&src, "CSVolumetricApply", Stage::Compute, &defs_apply).unwrap().0.is_empty());
    assert!(!Vulkan::compile_stage(&src, "CSVolumetricApply", Stage::Compute, &defs_apply).unwrap().0.is_empty());
}
