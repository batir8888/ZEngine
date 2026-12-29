//! Screen-space 2D Radiance Cascades (backlog G-6.1..G-6.3) for `Light2D` and `ShadowCaster2D`.
//!
//! Completely isolated from 3D DDGI (`renderer/own/ddgi.rs`). Runs lazily only when a view contains 2D lights
//! and `RenderConfig::rc2d_enabled` is true on compute-capable backends (D3D12, Vulkan, WebGPU).
//! On WebGL 2 / non-compute builds, `lights2d` seamlessly falls back to its existing lighting path.

use super::*;
use crate::rhi::{Bind, BufferRange, BufferUsage, Format, TextureDesc, Usage};
use zengine_math::Mat4;

const MAX_GRID_DIM: u32 = 1024;
const GROUP: u32 = 8;
const BASE_INTERVAL_PX: f32 = 4.0;
const RC2D_INTENSITY: f32 = 0.85;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Rc2dParams {
    grid: [u32; 4],   // gw, gh, cascades, light_count
    misc: [u32; 4],   // seg_count, ray_count, jfa_step, cascade_idx
    ortho: [f32; 4],  // min_x, min_y, world_w, world_h
    params: [f32; 4], // base_interval_px, intensity, atlas_w, atlas_h
}

/// Computes half-resolution working grid dimensions padded to `1 << (cascades - 1)` and capped at `MAX_GRID_DIM`.
pub(crate) fn aligned_grid(width: u32, height: u32, cascades: u32) -> (u32, u32) {
    let c = cascades.clamp(2, 6);
    let align = 1u32 << (c - 1);
    let half_w = (width / 2).clamp(16, MAX_GRID_DIM);
    let half_h = (height / 2).clamp(16, MAX_GRID_DIM);
    let gw = half_w.next_multiple_of(align).min(MAX_GRID_DIM / align * align);
    let gh = half_h.next_multiple_of(align).min(MAX_GRID_DIM / align * align);
    (gw.max(align), gh.max(align))
}

/// Recovers the visible world-XY rectangle on the `z = 0` plane from `inv_view_proj`.
fn world_xy_bounds(inv_view_proj: &Mat4) -> [f32; 4] {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let ndcs = [[-1.0f32, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, 1.0]];
    for [nx, ny] in ndcs {
        let near = inv_view_proj.project(Vec3::new(nx, ny, 1.0));
        let far = inv_view_proj.project(Vec3::new(nx, ny, 0.0));
        let dz = far.z - near.z;
        let p = if dz.abs() > 1e-6 {
            let t = ((0.0 - near.z) / dz).clamp(0.0, 1.0);
            near + (far - near) * t
        } else {
            near
        };
        if p.x.is_finite() && p.y.is_finite() {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
    }
    if !min_x.is_finite() || !min_y.is_finite() {
        return [-10.0, -10.0, 20.0, 20.0];
    }
    [min_x, min_y, (max_x - min_x).max(0.01), (max_y - min_y).max(0.01)]
}

#[cfg(not(target_os = "emscripten"))]
pub(crate) fn rc2d_kernel_source() -> &'static str {
    include_str!("../../../shaders/radiance_cascades_2d.hlsl")
}

struct Rc2dPipelines<B: OwnBackend> {
    seed: B::Pipeline,
    jfa: B::Pipeline,
    sdf: B::Pipeline,
    cascade: B::Pipeline,
    resolve: B::Pipeline,
}

impl<B: OwnBackend> Rc2dPipelines<B> {
    fn new(device: &B::Device) -> Result<Self, String> {
        let compile = |entry: &str| -> Result<B::Pipeline, String> {
            #[cfg(target_os = "emscripten")]
            let (code, _) = B::compile_stage_hashed(
                crate::program::shader_hashes::RADIANCE_CASCADES_2D_HASH,
                entry,
                Stage::Compute,
                &[],
            )?;
            #[cfg(not(target_os = "emscripten"))]
            let (code, _) = B::compile_stage(rc2d_kernel_source(), entry, Stage::Compute, &[])?;
            device.create_compute_pipeline(&code)
        };
        Ok(Self {
            seed: compile("CSRc2dSeed")?,
            jfa: compile("CSRc2dJfa")?,
            sdf: compile("CSRc2dSdf")?,
            cascade: compile("CSRc2dCascade")?,
            resolve: compile("CSRc2dResolve")?,
        })
    }
}

struct Rc2dTargets<B: OwnBackend> {
    gw: u32,
    gh: u32,
    emit: Arc<B::View>,
    jfa_a: Arc<B::View>,
    jfa_b: Arc<B::View>,
    sdf: Arc<B::View>,
    rc_a: Arc<B::View>,
    rc_b: Arc<B::View>,
    gi_out: View,
}

impl<B: OwnBackend> Rc2dTargets<B> {
    fn new(device: &B::Device, gw: u32, gh: u32) -> Result<Self, String> {
        let make = |w: u32, h: u32| -> Result<Arc<B::View>, String> {
            let desc = TextureDesc::d2(w, h, Format::Rgba16Float, Usage::SAMPLED | Usage::STORAGE);
            let tex = device.create_texture(&desc)?;
            Ok(Arc::new(device.create_view(&tex, &whole(&desc))?))
        };
        let gi_view = View::own(make(gw, gh)?);
        Ok(Self {
            gw,
            gh,
            emit: make(gw, gh)?,
            jfa_a: make(gw, gh)?,
            jfa_b: make(gw, gh)?,
            sdf: make(gw, gh)?,
            rc_a: make(gw * 2, gh * 2)?,
            rc_b: make(gw * 2, gh * 2)?,
            gi_out: gi_view,
        })
    }
}

/// Lazy GPU state for screen-space 2D Radiance Cascades. Zero VRAM allocated unless enabled in a 2D-lit view.
pub(super) struct RadianceCascades2d<B: OwnBackend> {
    pipelines: Option<Rc2dPipelines<B>>,
    targets: Option<Rc2dTargets<B>>,
    segs_buf: Option<(B::Buffer, usize)>,
}

impl<B: OwnBackend> Default for RadianceCascades2d<B> {
    fn default() -> Self {
        Self { pipelines: None, targets: None, segs_buf: None }
    }
}

impl<B: OwnBackend> RadianceCascades2d<B> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        sampler: B::Sampler,
        width: u32,
        height: u32,
        inv_view_proj: &Mat4,
        light_data: &Arc<B::View>,
        poly_view: &Arc<B::View>,
        light_count: u32,
        segments: &[[f32; 4]],
        cascades: u32,
        ray_count: u32,
    ) -> Result<View, String> {
        let cascades = cascades.clamp(2, 6);
        let ray_count = match ray_count {
            0..=5 => 4,
            6..=11 => 8,
            _ => 16,
        };
        let (gw, gh) = aligned_grid(width, height, cascades);
        if self.pipelines.is_none() {
            self.pipelines = Some(Rc2dPipelines::new(device)?);
        }
        if self.targets.as_ref().is_none_or(|t| t.gw != gw || t.gh != gh) {
            self.targets = Some(Rc2dTargets::new(device, gw, gh)?);
        }

        // Upload 2D occluder segments (always at least 1 dummy entry so SRV binding is valid).
        let need_segs = segments.len().max(1);
        if self.segs_buf.as_ref().is_none_or(|(_, cap)| *cap < need_segs) {
            let cap = need_segs.next_power_of_two().max(16);
            let bytes = (cap * 16) as u64;
            let buf = device.create_buffer(bytes, BufferUsage::STORAGE)?;
            self.segs_buf = Some((buf, cap));
        }
        let (seg_buf, seg_cap) = self.segs_buf.as_ref().expect("made");
        if !segments.is_empty() {
            list.write_buffer(seg_buf, 0, bytemuck::cast_slice(segments))?;
        } else {
            let dummy = [0.0f32; 4];
            list.write_buffer(seg_buf, 0, bytemuck::cast_slice(&dummy))?;
        }

        let pipes = self.pipelines.as_ref().expect("made");
        let tgt = self.targets.as_ref().expect("made");
        let atlas_w = gw * 2;
        let atlas_h = gh * 2;
        let ortho = world_xy_bounds(inv_view_proj);
        let mut p = Rc2dParams {
            grid: [gw, gh, cascades, light_count],
            misc: [segments.len() as u32, ray_count, 0, 0],
            ortho,
            params: [BASE_INTERVAL_PX, RC2D_INTENSITY, atlas_w as f32, atlas_h as f32],
        };
        let seg_bind = Bind::Buffer(seg_buf, BufferRange { offset: 0, size: (*seg_cap * 16) as u64, stride: 16 });
        let (gx, gy) = (gw.div_ceil(GROUP), gh.div_ceil(GROUP));
        let (ax, ay) = (atlas_w.div_ceil(GROUP), atlas_h.div_ceil(GROUP));

        list.set_samplers(&[sampler])?;

        // 1. Seed emission & occluders
        list.set_pipeline(&pipes.seed);
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let seed_srvs: [OwnBind<'_, B>; 7] = [
            Bind::None,
            seg_bind,
            Bind::Texture(light_data),
            Bind::Texture(poly_view),
            Bind::None,
            Bind::None,
            Bind::None,
        ];
        list.set_resources(&seed_srvs)?;
        list.set_storage(&[Bind::Texture(&tgt.emit)])?;
        list.dispatch(gx, gy, 1);

        // 2. Jump Flooding (seed copy step=0, then halving steps down to 1)
        list.set_pipeline(&pipes.jfa);
        p.misc[2] = 0;
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let jfa_seed_srvs: [OwnBind<'_, B>; 7] =
            [Bind::Texture(&tgt.emit), Bind::None, Bind::None, Bind::None, Bind::None, Bind::None, Bind::None];
        list.set_resources(&jfa_seed_srvs)?;
        list.set_storage(&[Bind::Texture(&tgt.jfa_a)])?;
        list.dispatch(gx, gy, 1);

        let mut step = gw.max(gh).next_power_of_two() / 2;
        let mut src_is_a = true;
        while step >= 1 {
            p.misc[2] = step;
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            let (src, dst) = if src_is_a { (&tgt.jfa_a, &tgt.jfa_b) } else { (&tgt.jfa_b, &tgt.jfa_a) };
            let srvs: [OwnBind<'_, B>; 7] =
                [Bind::None, Bind::None, Bind::None, Bind::None, Bind::Texture(src), Bind::None, Bind::None];
            list.set_resources(&srvs)?;
            list.set_storage(&[Bind::Texture(dst)])?;
            list.dispatch(gx, gy, 1);
            src_is_a = !src_is_a;
            step /= 2;
        }
        let jfa_final = if src_is_a { &tgt.jfa_a } else { &tgt.jfa_b };

        // 3. Euclidean SDF
        list.set_pipeline(&pipes.sdf);
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let sdf_srvs: [OwnBind<'_, B>; 7] =
            [Bind::None, Bind::None, Bind::None, Bind::None, Bind::Texture(jfa_final), Bind::None, Bind::None];
        list.set_resources(&sdf_srvs)?;
        list.set_storage(&[Bind::Texture(&tgt.sdf)])?;
        list.dispatch(gx, gy, 1);

        // 4. Top-down 2D Radiance Cascades
        list.set_pipeline(&pipes.cascade);
        let mut prev_is_a = false;
        for c in (0..cascades).rev() {
            p.misc[3] = c;
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            let (prev, dst) = if prev_is_a { (&tgt.rc_a, &tgt.rc_b) } else { (&tgt.rc_b, &tgt.rc_a) };
            let srvs: [OwnBind<'_, B>; 7] = [
                Bind::Texture(&tgt.emit),
                Bind::None,
                Bind::None,
                Bind::None,
                Bind::None,
                Bind::Texture(&tgt.sdf),
                if c + 1 < cascades { Bind::Texture(prev) } else { Bind::None },
            ];
            list.set_resources(&srvs)?;
            list.set_storage(&[Bind::Texture(dst)])?;
            list.dispatch(ax, ay, 1);
            prev_is_a = !prev_is_a;
        }
        let cascade0 = if prev_is_a { &tgt.rc_a } else { &tgt.rc_b };

        // 5. Resolve cascade 0 into final irradiance texture
        list.set_pipeline(&pipes.resolve);
        list.set_constants(0, bytemuck::bytes_of(&p))?;
        let resolve_srvs: [OwnBind<'_, B>; 7] =
            [Bind::None, Bind::None, Bind::None, Bind::None, Bind::None, Bind::None, Bind::Texture(cascade0)];
        list.set_resources(&resolve_srvs)?;
        list.set_storage(&[Bind::Texture(tgt.gi_out.as_own::<B>().expect("made here"))])?;
        list.dispatch(gx, gy, 1);

        list.bind_for_draws();
        Ok(tgt.gi_out.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc2d_parameters_and_atlas_alignment() {
        let (gw, gh) = aligned_grid(1920, 1080, 4);
        assert_eq!(gw % 8, 0);
        assert_eq!(gh % 8, 0);
        assert!(gw <= MAX_GRID_DIM && gh <= MAX_GRID_DIM);
        let (gw6, gh6) = aligned_grid(3840, 2160, 6);
        assert_eq!(gw6 % 32, 0);
        assert_eq!(gh6 % 32, 0);
        assert!(gw6 <= MAX_GRID_DIM && gh6 <= MAX_GRID_DIM);
    }

    #[cfg(all(target_os = "windows", not(target_os = "emscripten")))]
    #[test]
    fn rc2d_kernels_compile_d3d12_and_vulkan() {
        use crate::renderer::own_backend::{D3d12, Vulkan};
        let src = rc2d_kernel_source();
        for entry in ["CSRc2dSeed", "CSRc2dJfa", "CSRc2dSdf", "CSRc2dCascade", "CSRc2dResolve"] {
            <D3d12 as OwnBackend>::compile_stage(src, entry, Stage::Compute, &[])
                .unwrap_or_else(|e| panic!("D3D12 {entry}: {e}"));
            <Vulkan as OwnBackend>::compile_stage(src, entry, Stage::Compute, &[])
                .unwrap_or_else(|e| panic!("Vulkan {entry}: {e}"));
        }
    }

    #[cfg(all(target_os = "windows", not(target_os = "emscripten")))]
    #[test]
    fn rc2d_runs_over_120_lights_on_gpu() {
        use crate::cb::{LIGHT2D_POLY_TEX_WIDTH, LIGHT2D_TEXELS_PER_LIGHT};
        use crate::renderer::own_backend::D3d12;
        let device = <D3d12 as OwnBackend>::Device::new(false).expect("d3d12 device");
        let sampler = device
            .create_sampler(&SamplerDesc {
                min: Filter::Linear,
                mag: Filter::Linear,
                mip: Filter::Linear,
                address: [Address::Clamp; 3],
                anisotropy: 1,
                compare: None,
                mip_lod_bias_milli: 0,
            })
            .expect("sampler");
        let light_count = 128u32;
        let mut light_data = Vec::with_capacity((light_count * LIGHT2D_TEXELS_PER_LIGHT) as usize);
        for i in 0..light_count {
            let x = ((i % 16) as f32 - 7.5) * 0.9;
            let y = ((i / 16) as f32 - 3.5) * 0.9;
            light_data.push([x, y, 1.0, 3.0]); // Point light
            light_data.push([1.0, 0.7, 0.4, -1.0]); // Warm color
            light_data.push([0.3, 2.5, -2.0, -2.0]); // inner/outer/cone
            light_data.push([0.0, 1.0, 1.0, 1.0]); // dir/falloff/shadow
            light_data.push([255.0; 4]); // all layers
            light_data.push([0.0, 0.0, 2.5, 0.0]); // bounds
        }
        let ld_desc = TextureDesc::d2(LIGHT2D_TEXELS_PER_LIGHT, light_count, Format::Rgba32Float, Usage::SAMPLED);
        let ld_tex = device.create_texture(&ld_desc).expect("ld tex");
        let ld_view = Arc::new(device.create_view(&ld_tex, &whole(&ld_desc)).expect("ld view"));
        let poly_desc = TextureDesc::d2(LIGHT2D_POLY_TEX_WIDTH, 1, Format::Rg32Float, Usage::SAMPLED);
        let poly_tex = device.create_texture(&poly_desc).expect("poly tex");
        let poly_view = Arc::new(device.create_view(&poly_tex, &whole(&poly_desc)).expect("poly view"));

        let mut rc = RadianceCascades2d::<D3d12>::default();
        let mut list = device.command_list().expect("cmd list");
        list.write_texture_box(
            &ld_view,
            [0; 3],
            [LIGHT2D_TEXELS_PER_LIGHT, light_count, 1],
            bytemuck::cast_slice(&light_data),
        )
        .expect("upload lights");
        let zeros = vec![[0.0f32; 2]; LIGHT2D_POLY_TEX_WIDTH as usize];
        list.write_texture_box(&poly_view, [0; 3], [LIGHT2D_POLY_TEX_WIDTH, 1, 1], bytemuck::cast_slice(&zeros))
            .expect("upload poly");
        let view = Mat4::look_at_lh(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::UP);
        let proj = Mat4::ortho_lh(16.0, 9.0, 0.1, 100.0);
        let inv_vp = (view * proj).inverse();
        let segs = [[-2.0f32, -1.5, -2.0, 1.5], [2.0, -1.5, 2.0, 1.5]];
        let gi = rc
            .render(&device, &mut list, sampler, 640, 360, &inv_vp, &ld_view, &poly_view, light_count, &segs, 4, 4)
            .expect("rc2d render");
        device.submit(list).expect("submit");
        assert!(gi.as_own::<D3d12>().is_some());
    }
}
