//! Screen-space 2D Radiance Cascades (backlog G-6.1..G-6.3) for `Light2D` and `ShadowCaster2D`.
//!
//! Completely isolated from 3D DDGI (`renderer/core/ddgi.rs`). Runs lazily only when a view contains 2D lights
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
    crate::builtin_hlsl::RADIANCE_CASCADES_2D
}

struct Rc2dPipelines<B: RenderBackend> {
    seed: B::Pipeline,
    jfa: B::Pipeline,
    sdf: B::Pipeline,
    cascade: B::Pipeline,
    resolve: B::Pipeline,
}

impl<B: RenderBackend> Rc2dPipelines<B> {
    fn new(device: &B::Device) -> Result<Self, String> {
        #[cfg(not(target_os = "emscripten"))]
        let defines: Vec<String> =
            if device.compact_storage() { vec!["ZENGINE_RC2D_COMPACT=1".to_owned()] } else { Vec::new() };
        let compile = |entry: &str| -> Result<B::Pipeline, String> {
            #[cfg(target_os = "emscripten")]
            let (code, _) = B::compile_stage_hashed(
                crate::program::shader_hashes::RADIANCE_CASCADES_2D_HASH,
                entry,
                Stage::Compute,
                &[],
            )?;
            #[cfg(not(target_os = "emscripten"))]
            let (code, _) = B::compile_stage(rc2d_kernel_source(), entry, Stage::Compute, &defines)?;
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

struct Rc2dTargets<B: RenderBackend> {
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

impl<B: RenderBackend> Rc2dTargets<B> {
    fn new(device: &B::Device, gw: u32, gh: u32) -> Result<Self, String> {
        let compact = device.compact_storage();
        let make = |w: u32, h: u32, fmt: Format| -> Result<Arc<B::View>, String> {
            let desc = TextureDesc::d2(w, h, fmt, Usage::SAMPLED | Usage::STORAGE);
            let tex = device.create_texture(&desc)?;
            Ok(Arc::new(device.create_view(&tex, &whole(&desc))?))
        };
        let emit_fmt = if compact { Format::R11G11B10Float } else { Format::Rgba16Float };
        let jfa_fmt = if compact { Format::Rg16Float } else { Format::Rgba16Float };
        let sdf_fmt = if compact { Format::R16Float } else { Format::Rgba16Float };
        let gi_view = View::own(make(gw, gh, Format::Rgba16Float)?);
        Ok(Self {
            gw,
            gh,
            emit: make(gw, gh, emit_fmt)?,
            jfa_a: make(gw, gh, jfa_fmt)?,
            jfa_b: make(gw, gh, jfa_fmt)?,
            sdf: make(gw, gh, sdf_fmt)?,
            rc_a: make(gw * 2, gh * 2, Format::Rgba16Float)?,
            rc_b: make(gw * 2, gh * 2, Format::Rgba16Float)?,
            gi_out: gi_view,
        })
    }
}

const TILE: u32 = 16;

fn pixel([x, y]: [f32; 2], [w, h]: [u32; 2], [ox, oy, sx, sy]: [f32; 4]) -> [f32; 2] {
    [(x - ox) / sx * w as f32, (1. - (y - oy) / sy) * h as f32]
}

// Scan the strip covered by each segment instead of testing every segment at every pixel.
// Keep the shader's 0.85-pixel capsule, including both round end caps and point segments.
fn raster_mask(size: [u32; 2], rect: [f32; 4], segments: &[[f32; 4]], mask: &mut Vec<u32>) {
    let [w, h] = size;
    mask.clear();
    mask.resize((w * h).div_ceil(32) as usize, 0);
    const R: f32 = 0.85;
    for &[ax, ay, bx, by] in segments {
        let [x0, y0] = pixel([ax, ay], size, rect);
        let [x1, y1] = pixel([bx, by], size, rect);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let inv = 1. / (dx * dx + dy * dy).max(1e-8);
        for y in (y0.min(y1) - R).floor() as u32..((y0.max(y1) + R).ceil() as u32).min(h) {
            let py = y as f32 + 0.5;
            let (a, b) = if dy.abs() > 1e-6 {
                let at = |v: f32| x0 + dx * ((v - y0) / dy).clamp(0., 1.);
                (at(py - R), at(py + R))
            } else {
                (x0, x1)
            };
            for x in (a.min(b) - R).floor() as u32..((a.max(b) + R).ceil() as u32).min(w) {
                let px = x as f32 + 0.5;
                let t = (((px - x0) * dx + (py - y0) * dy) * inv).clamp(0., 1.);
                let (u, v) = (px - (x0 + dx * t), py - (y0 + dy * t));
                if u * u + v * v <= R * R {
                    let i = y * w + x;
                    mask[(i / 32) as usize] |= 1 << (i % 32);
                }
            }
        }
    }
}

fn light_tiles(size: [u32; 2], rect: [f32; 4], lights: &[[f32; 4]], grid: &mut super::light_grid::LightLists) {
    use super::light_grid::LightRange;
    let [w, h] = size;
    let dims = [w.div_ceil(TILE) as usize, h.div_ceil(TILE) as usize, 1];
    let ranges = &mut grid.ranges;
    ranges.clear();
    let px = (rect[2] / w as f32).max(rect[3] / h as f32);
    for (i, l) in lights.as_chunks::<6>().0.iter().enumerate() {
        let [x, y, _, kind] = l[0];
        if kind > 3.5 || (1.5..=2.5).contains(&kind) {
            continue;
        }
        let mut r = l[5][2];
        if kind > 2.5 {
            let core = l[2][0].max(l[2][1] * 0.14).max(px * 2.5);
            r = if r > 0. { r.min(core) } else { core };
        }
        let global = r <= 0. || !r.is_finite();
        let tile = |x, y| {
            let [u, v] = pixel([x, y], size, rect);
            [((u as usize) / TILE as usize).min(dims[0] - 1), ((v as usize) / TILE as usize).min(dims[1] - 1), 0]
        };
        let lo = tile(x - r, y + r);
        let hi = tile(x + r, y - r);
        ranges.push(LightRange {
            id: i as u32,
            lo,
            hi,
            global: global || (lo == [0; 3] && hi == [dims[0] - 1, dims[1] - 1, 0]),
        });
    }
    grid.pack(dims);
}

#[derive(Default)]
struct OccluderCache {
    rect: [f32; 4],
    segments: Vec<[f32; 4]>,
    mask: Vec<u32>,
    next_mask: Vec<u32>,
}

/// Lazy GPU state for screen-space 2D Radiance Cascades. Zero VRAM allocated unless enabled in a 2D-lit view.
pub(super) struct RadianceCascades2d<B: RenderBackend> {
    pipelines: Option<Rc2dPipelines<B>>,
    targets: Option<Rc2dTargets<B>>,
    seed_buf: Option<(B::Buffer, usize)>,
    occluders: OccluderCache,
    tiles: super::light_grid::LightLists,
}

impl<B: RenderBackend> Default for RadianceCascades2d<B> {
    fn default() -> Self {
        Self {
            pipelines: None,
            targets: None,
            seed_buf: None,
            occluders: OccluderCache::default(),
            tiles: Default::default(),
        }
    }
}

impl<B: RenderBackend> RadianceCascades2d<B> {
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
        lights: &[[f32; 4]],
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
            self.occluders.mask.clear();
        }

        let ortho = world_xy_bounds(inv_view_proj);
        let rebuild =
            self.occluders.mask.is_empty() || self.occluders.rect != ortho || self.occluders.segments != segments;
        if rebuild {
            raster_mask([gw, gh], ortho, segments, &mut self.occluders.next_mask);
        }
        light_tiles([gw, gh], ortho, lights, &mut self.tiles);
        let words = &mut self.tiles.words;
        let mask_offset = words.len() as u32;
        words.extend_from_slice(if rebuild { &self.occluders.next_mask } else { &self.occluders.mask });
        if self.seed_buf.as_ref().is_none_or(|(_, cap)| *cap < words.len()) {
            let cap = words.len().next_power_of_two();
            self.seed_buf = Some((device.create_buffer((cap * 4) as u64, BufferUsage::STORAGE)?, cap));
        }
        let (seed_buf, _) = self.seed_buf.as_ref().expect("made");
        list.write_buffer(seed_buf, 0, bytemuck::cast_slice(words))?;

        let pipes = self.pipelines.as_ref().expect("made");
        let tgt = self.targets.as_ref().expect("made");
        let atlas_w = gw * 2;
        let atlas_h = gh * 2;
        let mut p = Rc2dParams {
            grid: [gw, gh, cascades, (lights.len() / 6) as u32],
            misc: [mask_offset, ray_count, 0, 0],
            ortho,
            params: [BASE_INTERVAL_PX, RC2D_INTENSITY, atlas_w as f32, atlas_h as f32],
        };
        let seg_bind = Bind::Buffer(seed_buf, BufferRange { offset: 0, size: (words.len() * 4) as u64, stride: 4 });
        let (gx, gy) = (gw.div_ceil(GROUP), gh.div_ceil(GROUP));
        let (ax, ay) = (atlas_w.div_ceil(GROUP), atlas_h.div_ceil(GROUP));

        list.set_samplers(&[sampler])?;

        // 1. Seed emission (and initial JFA buffer when occluders changed)
        list.set_pipeline(&pipes.seed);
        p.misc[2] = u32::from(rebuild);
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
        list.set_storage(&[Bind::None, Bind::Texture(&tgt.emit), Bind::Texture(&tgt.jfa_a)])?;
        list.dispatch(gx, gy, 1);

        if rebuild {
            // 2. Jump Flooding (halving steps down to 1, bounded by the coarsest cascade's ray reach)
            list.set_pipeline(&pipes.jfa);
            let max_reach = (BASE_INTERVAL_PX as u32 * ((1u32 << (2 * cascades)) - 1) / 3 + 2).min(gw.max(gh));
            let grid_step = gw.max(gh).next_power_of_two() / 2;
            let mut step = max_reach.div_ceil(2).next_power_of_two().min(grid_step).max(1);
            let mut src_is_a = true;
            while step >= 1 {
                p.misc[2] = step;
                list.set_constants(0, bytemuck::bytes_of(&p))?;
                let (src, dst) = if src_is_a { (&tgt.jfa_a, &tgt.jfa_b) } else { (&tgt.jfa_b, &tgt.jfa_a) };
                let srvs: [OwnBind<'_, B>; 7] =
                    [Bind::None, Bind::None, Bind::None, Bind::None, Bind::Texture(src), Bind::None, Bind::None];
                list.set_resources(&srvs)?;
                list.set_storage(&[Bind::None, Bind::None, Bind::Texture(dst)])?;
                list.dispatch(gx, gy, 1);
                src_is_a.toggle();
                step /= 2;
            }
            let jfa_final = if src_is_a { &tgt.jfa_a } else { &tgt.jfa_b };

            // 3. Euclidean SDF
            list.set_pipeline(&pipes.sdf);
            list.set_constants(0, bytemuck::bytes_of(&p))?;
            let sdf_srvs: [OwnBind<'_, B>; 7] =
                [Bind::None, Bind::None, Bind::None, Bind::None, Bind::Texture(jfa_final), Bind::None, Bind::None];
            list.set_resources(&sdf_srvs)?;
            list.set_storage(&[Bind::None, Bind::None, Bind::None, Bind::Texture(&tgt.sdf)])?;
            list.dispatch(gx, gy, 1);

            self.occluders.rect = ortho;
            self.occluders.segments.clear();
            self.occluders.segments.extend_from_slice(segments);
            std::mem::swap(&mut self.occluders.mask, &mut self.occluders.next_mask);
        }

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
            prev_is_a.toggle();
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
    fn raster_mask_matches_pixel_distance_for_clipped_segments_and_caps() {
        let size = [96, 64];
        let rect = [-2., -3., 8., 12.];
        let segments = [[-8., 1., 7., 6.], [3., -5., 3., 5.], [-1., 4., 8., 4.], [1., 0., 1., 0.]];
        let mut mask = Vec::new();
        raster_mask(size, rect, &segments, &mut mask);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let covered = segments.iter().any(|&[a, b, c, d]| {
                    let [u, v] = pixel([a, b], size, rect);
                    let [s, t] = pixel([c, d], size, rect);
                    let (dx, dy) = (s - u, t - v);
                    let f = (((px - u) * dx + (py - v) * dy) / (dx * dx + dy * dy).max(1e-8)).clamp(0., 1.);
                    (px - (u + f * dx)).hypot(py - (v + f * dy)) <= 0.85
                });
                let bit = y * size[0] + x;
                assert_eq!(mask[(bit / 32) as usize] & (1 << (bit % 32)) != 0, covered, "{x},{y}");
            }
        }
    }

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
        use crate::renderer::backend::{D3d12, Vulkan};
        let src = rc2d_kernel_source();
        for defines in [&[][..], &["ZENGINE_RC2D_COMPACT=1".to_owned()][..]] {
            for entry in ["CSRc2dSeed", "CSRc2dJfa", "CSRc2dSdf", "CSRc2dCascade", "CSRc2dResolve"] {
                <D3d12 as RenderBackend>::compile_stage(src, entry, Stage::Compute, defines)
                    .unwrap_or_else(|e| panic!("D3D12 {entry} ({defines:?}): {e}"));
                <Vulkan as RenderBackend>::compile_stage(src, entry, Stage::Compute, defines)
                    .unwrap_or_else(|e| panic!("Vulkan {entry} ({defines:?}): {e}"));
            }
        }
    }

    #[cfg(all(target_os = "windows", not(target_os = "emscripten")))]
    #[test]
    fn rc2d_runs_over_120_lights_on_gpu() {
        exercise_rc2d(false);
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "GPU timing probe, run without other GPU workloads"]
    fn rc2d_seed_times() {
        exercise_rc2d(true);
    }

    #[cfg(target_os = "windows")]
    fn exercise_rc2d(benchmark: bool) {
        use crate::cb::{LIGHT2D_POLY_TEX_WIDTH, LIGHT2D_TEXELS_PER_LIGHT};
        use crate::renderer::backend::D3d12;
        let device = <D3d12 as RenderBackend>::Device::new(false).expect("d3d12 device");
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
        let mut segs = vec![[-2.0f32, -1.5, -2.0, 1.5], [2.0, -1.5, 2.0, 1.5]];
        let (w, h) = if benchmark {
            segs.extend((2..1000).map(|i| {
                let x = (i % 40) as f32 * 0.4 - 8.;
                let y = (i / 40) as f32 * 0.35 - 4.5;
                [x, y, x + 0.25, y + 0.18]
            }));
            (1920, 1080)
        } else {
            (640, 360)
        };
        let gi = rc
            .render(&device, &mut list, sampler, w, h, &inv_vp, &ld_view, &poly_view, &light_data, &segs, 4, 4)
            .expect("rc2d render");
        device.submit(list).expect("submit");
        device.wait_idle().unwrap();
        assert!(gi.as_own::<D3d12>().is_some());
        // Moving only the light must keep the original mask. Moving a wall must replace it.
        let mut timings = [Vec::new(), Vec::new()];
        for frame in 0..if benchmark { 42 } else { 2 } {
            let rebuild = frame % 2;
            if rebuild == 1 {
                segs[0][0] = -segs[0][0];
            }
            light_data[0][0] = -light_data[0][0];
            let mask = rc.occluders.mask.as_ptr();
            let start = std::time::Instant::now();
            let mut list = device.command_list().unwrap();
            list.write_texture_box(
                &ld_view,
                [0; 3],
                [LIGHT2D_TEXELS_PER_LIGHT, light_count, 1],
                bytemuck::cast_slice(&light_data),
            )
            .unwrap();
            rc.render(&device, &mut list, sampler, w, h, &inv_vp, &ld_view, &poly_view, &light_data, &segs, 4, 4)
                .unwrap();
            device.submit(list).unwrap();
            device.wait_idle().unwrap();
            if frame >= 2 {
                timings[rebuild].push(start.elapsed().as_secs_f64() * 1000.);
            }
            assert_eq!(mask == rc.occluders.mask.as_ptr(), rebuild == 0);
            assert_eq!(rc.occluders.segments, segs);
        }
        if benchmark {
            for (rebuild, mut times) in timings.into_iter().enumerate() {
                times.sort_by(f64::total_cmp);
                println!("RC2D 1000 walls, 128 lights, rebuild={rebuild}, median={:.3} ms", times[times.len() / 2]);
            }
        }
    }
}
