//! Forward renderer: shadows (directional cascades, spot and point lights), sky, opaque and transparent meshes
//! with the built-in physically based material, particles, debug lines and UI.
//!
//! Port of the C++ `Renderer` (Direct3D 11) to wgpu. Draws of a pass are prepared first (pipeline, bind group,
//! buffers) and then recorded into the pass.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::Zeroable;
use zengine_assets::{AssetDatabase, Material, Mesh, Texture};
use zengine_core::{Json, ObjectId, log_error, log_info};
use zengine_math::{Aabb, AabbSoa, Color, DEG2RAD, Frustum, Mat4, Vec3, clamp, lerp};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light, MeshRenderer, ParticleSystem, PostSettings, SkinnedMeshRenderer, SpriteRenderer, Terrain, TilemapRenderer,
};

use crate::capture::{Capture, FrameEvent, GpuTimers, cpu_track};
use crate::cb::{self, FrameCb, InstanceData, LineVertex, MaterialCb, ObjectCb, SpriteVertex};
use crate::custom::{self, CustomProgram};
use crate::dxc::{SAMPLER_BASE, SRV_BASE, Stage};
use crate::gpu::Gpu;
use crate::program::{
    BindKind, Blend, DepthMode, LayoutOverrides, PipelineCache, PipelineKey, Program, VertexKind, build_stage,
};
use crate::resources::{self, Cache, Fallbacks, GpuMesh, GpuTexture, SamplerRef, Samplers, View};
use crate::shader::ShaderAsset;
use crate::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use crate::shaders::ShaderLibrary;
use crate::target::{COLOR_FORMAT, COLOR_SRGB, DEPTH_FORMAT, RenderTarget};
use crate::uniforms::{Arena, UniformRef};

pub const SHADOW_SIZE: u32 = 2048;
pub const SHADOW_CASCADES: usize = 4;
pub const LOCAL_SHADOW_SIZE: u32 = 1024;
pub const LOCAL_SHADOW_SLICES: usize = 16;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Scene view draw modes (FR-SV-05).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum DrawMode {
    #[default]
    Shaded = 0,
    Wireframe = 1,
    ShadedWireframe = 2,
    Unlit = 3,
    LightingOnly = 4,
    Normals = 5,
    UvChecker = 6,
    Overdraw = 7,
    Mipmaps = 8,
}

#[derive(Clone, Debug)]
pub struct ViewParams<'a> {
    pub view: Mat4,
    pub proj: Mat4,
    pub camera_pos: Vec3,
    pub clear_color: Color,
    pub use_skybox: bool,
    pub draw_debug_lines: bool,
    pub shadows: bool,
    /// Same as `draw_mode = Wireframe`.
    pub wireframe: bool,
    pub draw_mode: DrawMode,
    /// HDR + image effects when `post.enabled` (not ported yet: ignored).
    pub post: PostSettings,
    /// Editor scene visibility: objects not drawn.
    pub hidden: Option<&'a HashSet<ObjectId>>,
    /// Camera culling mask: objects on layers outside it are not drawn.
    pub culling_mask: i32,
    /// Editor Scene view switches: scene lights (off: one white directional light along `default_light_dir`),
    /// fog, particles.
    pub scene_lighting: bool,
    pub fog: bool,
    pub particles: bool,
    pub default_light_dir: Vec3,
    /// `_Time` of shaders: game time while playing, wall-clock time in the editor.
    pub time: f32,
    /// Project settings: directional shadow cascades (1..4) and their distance.
    pub shadow_cascades: i32,
    pub shadow_distance: f32,
    /// Project sorting layers after "Default" (sprites), and the transparency sort mode of 2D objects:
    /// 0 default (depth along the view), 1 perspective (distance), 2 orthographic, 3 custom axis.
    pub sorting_layers: Vec<String>,
    pub transparency_sort_mode: i32,
    pub transparency_sort_axis: Vec3,
}

impl Default for ViewParams<'_> {
    fn default() -> Self {
        Self {
            view: Mat4::IDENTITY,
            proj: Mat4::IDENTITY,
            camera_pos: Vec3::ZERO,
            clear_color: Color::rgba(0.19, 0.30, 0.47, 1.0),
            use_skybox: true,
            draw_debug_lines: true,
            shadows: true,
            wireframe: false,
            draw_mode: DrawMode::Shaded,
            post: PostSettings::default(),
            hidden: None,
            culling_mask: -1,
            scene_lighting: true,
            fog: true,
            particles: true,
            default_light_dir: Vec3::new(0.3, -0.8, 0.5),
            time: 0.0,
            shadow_cascades: 4,
            shadow_distance: 150.0,
            sorting_layers: Vec::new(),
            transparency_sort_mode: 0,
            transparency_sort_axis: Vec3::UP,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RendererStats {
    pub draw_calls: i32,
    pub triangles: i32,
    pub objects: i32,
    pub lights: i32,
    /// Outside the camera frustum.
    pub culled: i32,
}

/// UI geometry in pixel coordinates (gamma-space colours for the editor interface, linear for game UI).
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct UiVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone)]
pub struct UiBatch {
    pub first: u32,
    pub count: u32,
    pub texture: Option<Arc<Texture>>,
    /// A ready view (render targets shown in the editor); wins over `texture`.
    pub view: Option<View>,
    /// Clip rectangle in UI pixels (x0, y0, x1, y1).
    pub clip: Option<[f32; 4]>,
}

#[derive(Clone, Default)]
pub struct UiDrawData {
    pub width: u32,
    pub height: u32,
    pub vertices: Vec<UiVertex>,
    pub batches: Vec<UiBatch>,
}

/// The built-in programs.
struct Programs {
    mesh: Arc<Program>,
    mesh_inst: Arc<Program>,
    skinned: Arc<Program>,
    shadow_inst: Arc<Program>,
    shadow_skinned: Arc<Program>,
    sky: Arc<Program>,
    line: Arc<Program>,
    particle: Arc<Program>,
    ui: Arc<Program>,
    bright: Arc<Program>,
    blur: Arc<Program>,
    ssao: Arc<Program>,
    composite: Arc<Program>,
}

/// Constants, textures (register, view) and sampler of a built-in material.
type MaterialBinds = (UniformRef, Vec<(u32, View)>, SamplerRef);

/// One recorded draw of a pass.
struct Prepared {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    offsets: Vec<u32>,
    vbs: Vec<(wgpu::Buffer, u64)>,
    ib: Option<wgpu::Buffer>,
    count: u32,
    first: u32,
    instances: std::ops::Range<u32>,
    scissor: Option<[u32; 4]>,
}

/// Timestamp writes of a timed pass (see `Renderer::pass_timing`).
fn timestamp_writes(t: &Option<(wgpu::QuerySet, u32, u32)>) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
    t.as_ref().map(|(q, b, e)| wgpu::RenderPassTimestampWrites {
        query_set: q,
        beginning_of_pass_write_index: Some(*b),
        end_of_pass_write_index: Some(*e),
    })
}

/// A timed part of the main pass (C++ `Marker`): the draws `range` of the pass, timed on `track` ("GPU.<part>").
struct Section {
    track: &'static str,
    range: std::ops::Range<usize>,
}

/// [`replay`] with timestamps written around each section (`timers` can time inside passes).
fn replay_sections(pass: &mut wgpu::RenderPass<'_>, draws: &[Prepared], sections: &[Section], timers: &mut GpuTimers) {
    let mut at = 0;
    for s in sections {
        if s.range.is_empty() {
            continue;
        }
        replay(pass, &draws[at..s.range.start]);
        let timing = timers.pass(s.track);
        if let Some((q, b, _)) = &timing {
            pass.write_timestamp(q, *b);
        }
        replay(pass, &draws[s.range.clone()]);
        if let Some((q, _, e)) = &timing {
            pass.write_timestamp(q, *e);
        }
        at = s.range.end;
    }
    replay(pass, &draws[at..]);
}

fn replay(pass: &mut wgpu::RenderPass<'_>, draws: &[Prepared]) {
    for d in draws {
        pass.set_pipeline(&d.pipeline);
        pass.set_bind_group(0, &d.bind_group, &d.offsets);
        for (i, (b, off)) in d.vbs.iter().enumerate() {
            pass.set_vertex_buffer(i as u32, b.slice(*off..));
        }
        if let Some([x, y, w, h]) = d.scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        match &d.ib {
            Some(ib) => {
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..d.count, 0, d.instances.clone());
            }
            None => pass.draw(d.first..d.first + d.count, d.instances.clone()),
        }
    }
}

/// Renderable object of the view being drawn: gathered once and shared by the shadow passes and the main pass.
/// One object's renderer chosen by the gather plan.
#[derive(Clone, Copy)]
enum Pick {
    /// Row in the MeshRenderer array, and the owner's transform slot.
    Mesh {
        row: usize,
        slot: u32,
    },
    Skinned {
        go: ObjectId,
        id: ObjectId,
    },
    Terrain {
        go: ObjectId,
        id: ObjectId,
        slot: u32,
    },
}

/// A MeshRenderer's mesh, material and GPU mesh as last resolved, kept per row of the MeshRenderer array.
#[derive(Default)]
struct ResolvedRenderer {
    /// The component the row held (rows shift when components come and go).
    id: ObjectId,
    /// [`AssetDatabase::resolve_epoch`] at resolve time.
    epoch: u64,
    mesh_ref: String,
    mat_ref: String,
    mesh: Option<Arc<Mesh>>,
    mat: Option<Arc<Material>>,
    gpu: Option<Arc<GpuMesh>>,
}

struct DrawRec {
    go: ObjectId,
    /// The object's name while the frame is captured (frame debugger events), else empty.
    name: String,
    mesh: Arc<Mesh>,
    gpu: Arc<GpuMesh>,
    /// None: default material.
    mat: Option<Arc<Material>>,
    /// World space (invalid: unknown, never culled).
    bounds: Aabb,
    tint: Color,
    cast_shadows: bool,
    receive_shadows: bool,
    world: Mat4,
    normal: Mat4,
    /// MeshRenderer per-renderer shader properties and keywords (custom shaders).
    block: Option<Json>,
    keywords: Vec<String>,
    /// Skinned: the bone palette (bind pose * bone world), uploaded by every pass.
    skin: Option<Arc<Vec<[f32; 16]>>>,
}

#[derive(Clone)]
struct LightInfo {
    pos: Vec3,
    dir: Vec3,
    color: Color,
    range: f32,
    cos_half: f32,
    light_type: i32,
    shadows: bool,
    strength: f32,
    bias: f32,
    /// Radians.
    spot_half: f32,
    /// First slice of the local shadow map (-1: no shadow).
    slice: i32,
    /// World size of one shadow texel per unit of distance.
    texel_per_dist: f32,
}

struct ShadowMap {
    layers: Vec<View>,
    array: View,
    _texture: wgpu::Texture,
}

impl ShadowMap {
    fn new(device: &wgpu::Device, size: u32, layers: usize, label: &str) -> ShadowMap {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let layers = (0..layers as u32)
            .map(|l| {
                View::new(texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: l,
                    array_layer_count: Some(1),
                    ..Default::default()
                }))
            })
            .collect();
        let array = View::new(texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        }));
        ShadowMap { layers, array, _texture: texture }
    }
}

fn clamp_point(c: Vec3, b: &Aabb) -> Vec3 {
    Vec3::new(c.x.clamp(b.min.x, b.max.x), c.y.clamp(b.min.y, b.max.y), c.z.clamp(b.min.z, b.max.z))
}

/// Bound resources of a draw: register -> resource.
#[derive(Default)]
struct Binds {
    cbs: Vec<(u32, UniformRef)>,
    textures: Vec<(u32, View)>,
    samplers: Vec<(u32, SamplerRef)>,
}

impl Binds {
    fn cb(mut self, register: u32, r: UniformRef) -> Self {
        self.cbs.push((register, r));
        self
    }
    fn tex(mut self, register: u32, v: &View) -> Self {
        self.textures.push((SRV_BASE + register, v.clone()));
        self
    }
    fn sam(mut self, register: u32, s: &SamplerRef) -> Self {
        self.samplers.push((SAMPLER_BASE + register, s.clone()));
        self
    }
}

pub struct Renderer {
    gpu: Arc<Gpu>,
    programs: Programs,
    pipelines: PipelineCache,
    uniforms: Arena,
    streams: Arena,
    bind_groups: HashMap<Vec<u64>, wgpu::BindGroup>,
    meshes: Cache<Mesh, GpuMesh>,
    textures: Cache<Texture, GpuTexture>,
    samplers: Samplers,
    fallbacks: Fallbacks,
    shadow: Option<ShadowMap>,
    local_shadow: Option<ShadowMap>,
    lines_depth: Vec<LineVertex>,
    lines_overlay: Vec<LineVertex>,
    stash_depth: Vec<LineVertex>,
    stash_overlay: Vec<LineVertex>,
    stats: RendererStats,
    frame_draws: Vec<DrawRec>,
    /// World bounds of `frame_draws` as structure-of-arrays, culled four at a time.
    frame_bounds: AabbSoa,
    /// Scratch: per-draw result of the last frustum cull.
    cull_visible: Vec<bool>,
    /// Per MeshRenderer row: resolved assets reused across frames.
    resolved: Vec<ResolvedRenderer>,
    /// Scratch: the gather plan.
    gather_picks: Vec<Pick>,
    backbuffer: RenderTarget,
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    post: PostTargets,
    post_time: f32,
    shaders: ShaderLibrary,
    custom: HashMap<String, Option<Arc<CustomProgram>>>,
    shader_errors: HashMap<String, String>,
    pub(crate) compute: HashMap<String, crate::compute::ComputeState>,
    pub(crate) compute_buffers: HashMap<i32, crate::compute::ComputeBuffer>,
    pub(crate) next_compute_buffer: i32,
    lod: crate::sprites::LodState,
    tilemaps: crate::tilemaps::TilemapCaches,
    capture: Capture,
    timers: GpuTimers,
}

/// Resources of a compute dispatch: constant buffers and storage buffers (binding, id, buffer).
pub(crate) struct ComputeBinds {
    pub cbs: Vec<(u32, UniformRef)>,
    pub storage: Vec<(u32, u64, wgpu::Buffer)>,
}

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// An HDR intermediate of the post-processing chain.
struct PostTarget {
    view: View,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct PostTargets {
    hdr: Option<PostTarget>,
    bloom_a: Option<PostTarget>,
    bloom_b: Option<PostTarget>,
    ao_a: Option<PostTarget>,
    ao_b: Option<PostTarget>,
    dof_a: Option<PostTarget>,
    dof_b: Option<PostTarget>,
}

fn ensure_post(device: &wgpu::Device, slot: &mut Option<PostTarget>, w: u32, h: u32) -> View {
    let (w, h) = (w.max(1), h.max(1));
    if slot.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("post"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        *slot = Some(PostTarget { view: View::new(tex.create_view(&Default::default())), width: w, height: h });
    }
    slot.as_ref().expect("created").view.clone()
}

impl Renderer {
    /// A renderer on `gpu`. Fails when the built-in shaders cannot be compiled (DXC missing or broken).
    pub fn new(gpu: Arc<Gpu>) -> Result<Renderer, String> {
        let device = &gpu.device;
        let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
        let stage = |entry: &str, s: Stage| build_stage(device, &source, entry, s, &[]);
        let no = LayoutOverrides::default();
        // Post-processing reads the depth buffer with Load: an unfilterable float texture.
        let post = LayoutOverrides { unfilterable_textures: vec![SRV_BASE + 2], non_filtering_samplers: vec![] };
        let prog_with =
            |name: &str, vs: &str, fs: Option<&str>, ov: &LayoutOverrides| -> Result<Arc<Program>, String> {
                let fs = fs.map(|f| stage(f, Stage::Fragment)).transpose()?;
                Ok(Arc::new(Program::new(device, name, stage(vs, Stage::Vertex)?, fs, ov)))
            };
        let prog = |name: &str, vs: &str, fs: Option<&str>| prog_with(name, vs, fs, &no);
        let programs = Programs {
            mesh: prog("Mesh", "VSMesh", Some("PSMesh"))?,
            mesh_inst: prog("Mesh (instanced)", "VSMeshInst", Some("PSMesh"))?,
            skinned: prog("Mesh (skinned)", "VSSkinned", Some("PSMesh"))?,
            shadow_skinned: prog("Shadow (skinned)", "VSSkinned", None)?,
            shadow_inst: prog("Shadow (instanced)", "VSMeshInst", None)?,
            sky: prog("Sky", "VSSky", Some("PSSky"))?,
            line: prog("Line", "VSLine", Some("PSLine"))?,
            particle: prog("Particle", "VSParticle", Some("PSParticle"))?,
            ui: prog("UI", "VSUI", Some("PSUI"))?,
            bright: prog_with("Post bright", "VSFull", Some("PSBright"), &post)?,
            blur: prog_with("Post blur", "VSFull", Some("PSBlur"), &post)?,
            ssao: prog_with("Post SSAO", "VSFull", Some("PSSsao"), &post)?,
            composite: prog_with("Post composite", "VSFull", Some("PSComposite"), &post)?,
        };
        Ok(Renderer {
            programs,
            pipelines: PipelineCache::default(),
            uniforms: Arena::uniforms(device),
            streams: Arena::vertices(device),
            bind_groups: HashMap::new(),
            meshes: Cache::default(),
            textures: Cache::default(),
            samplers: Samplers::new(device),
            fallbacks: Fallbacks::new(device, &gpu.queue),
            shadow: None,
            local_shadow: None,
            lines_depth: Vec::new(),
            lines_overlay: Vec::new(),
            stash_depth: Vec::new(),
            stash_overlay: Vec::new(),
            stats: RendererStats::default(),
            frame_draws: Vec::new(),
            frame_bounds: AabbSoa::default(),
            cull_visible: Vec::new(),
            resolved: Vec::new(),
            gather_picks: Vec::new(),
            backbuffer: RenderTarget::new(device, 1, 1),
            surface: None,
            post: PostTargets::default(),
            post_time: 0.0,
            shaders: ShaderLibrary::default(),
            custom: HashMap::new(),
            shader_errors: HashMap::new(),
            compute: HashMap::new(),
            compute_buffers: HashMap::new(),
            next_compute_buffer: 1,
            lod: crate::sprites::LodState::default(),
            tilemaps: Default::default(),
            capture: Capture::default(),
            timers: GpuTimers::new(device, &gpu.queue),
            gpu,
        })
    }

    /// A renderer on its own headless device (tools, tests).
    pub fn headless() -> Result<Renderer, String> {
        Renderer::new(Gpu::headless()?)
    }

    pub fn gpu(&self) -> &Arc<Gpu> {
        &self.gpu
    }
    /// Whether the renderer holds a GPU copy of the mesh (memory snapshots).
    pub fn has_gpu_mesh(&self, mesh: &Arc<Mesh>) -> bool {
        self.meshes.contains(mesh)
    }
    /// Whether the renderer holds a GPU copy of the texture (memory snapshots).
    pub fn has_gpu_texture(&self, texture: &Arc<Texture>) -> bool {
        self.textures.contains(texture)
    }

    pub fn stats(&self) -> &RendererStats {
        &self.stats
    }
    pub fn restore_stats(&mut self, s: RendererStats) {
        self.stats = s;
    }

    // ------------------------------------------------------------------ targets and presentation

    pub fn create_render_target(&self, width: u32, height: u32) -> RenderTarget {
        RenderTarget::new(&self.gpu.device, width, height)
    }

    pub fn readback_rgba(&self, rt: &RenderTarget) -> Option<Vec<u8>> {
        rt.readback(&self.gpu.device, &self.gpu.queue)
    }

    /// Presents to `surface` (a window). Without one the back buffer is an offscreen target (headless runs).
    pub fn set_surface(&mut self, surface: Option<wgpu::Surface<'static>>, width: u32, height: u32) {
        self.surface = surface.and_then(|s| {
            let caps = s.get_capabilities(&self.gpu.adapter);
            log_info!("Present modes: {:?}", caps.present_modes);
            let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
                .into_iter()
                .find(|f| caps.formats.contains(f))
                .or_else(|| caps.formats.first().copied())?;
            let config = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: width.max(1),
                height: height.max(1),
                present_mode: wgpu::PresentMode::AutoVsync,
                desired_maximum_frame_latency: 2,
                alpha_mode: caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Auto),
                view_formats: vec![],
                color_space: wgpu::SurfaceColorSpace::Auto,
            };
            s.configure(&self.gpu.device, &config);
            Some((s, config))
        });
        self.resize_backbuffer(width, height);
    }

    /// The target the frame is drawn into (copied to the window by [`Renderer::present`]).
    pub fn backbuffer(&mut self) -> &mut RenderTarget {
        &mut self.backbuffer
    }

    pub fn resize_backbuffer(&mut self, width: u32, height: u32) {
        self.backbuffer.resize(&self.gpu.device, width, height);
        if let Some((s, cfg)) = &mut self.surface
            && (cfg.width, cfg.height) != (width.max(1), height.max(1))
        {
            cfg.width = width.max(1);
            cfg.height = height.max(1);
            s.configure(&self.gpu.device, cfg);
        }
    }

    /// Clears the back buffer (`rgba` in gamma space, as authored).
    pub fn begin_backbuffer(&mut self, rgba: [f32; 4]) {
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        let lin = |c: f32| c.max(0.0).powf(2.2) as f64;
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("clear backbuffer"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.backbuffer.srgb_view.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: lin(rgba[0]),
                        g: lin(rgba[1]),
                        b: lin(rgba[2]),
                        a: rgba[3] as f64,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        self.gpu.queue.submit([enc.finish()]);
    }

    /// Shows the back buffer in the window (a no-op without one). `vsync` picks the present mode.
    pub fn present(&mut self, vsync: bool) {
        let Some((surface, cfg)) = &mut self.surface else { return };
        let mode = if vsync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync };
        if cfg.present_mode != mode {
            cfg.present_mode = mode;
            // Frames still in flight keep the old swapchain's pacing: without the wait, a switch from VSync to
            // Immediate stays locked to the monitor's refresh rate.
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            surface.configure(&self.gpu.device, cfg);
        }
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                surface.configure(&self.gpu.device, cfg);
                return;
            }
        };
        let (format, cw, ch) = (cfg.format, cfg.width, cfg.height);
        let (w, h) = (cw as f32, ch as f32);
        let view = frame.texture.create_view(&Default::default());
        // A full-screen UI quad copies the encoded back buffer (any surface format).
        let quad = UiDrawData {
            width: cw,
            height: ch,
            vertices: [[0.0, 0.0], [w, 0.0], [w, h], [0.0, 0.0], [w, h], [0.0, h]]
                .iter()
                .map(|p| UiVertex { pos: *p, uv: [p[0] / w, p[1] / h], color: [1.0; 4] })
                .collect(),
            batches: vec![UiBatch {
                first: 0,
                count: 6,
                texture: None,
                view: Some(self.backbuffer.unorm_view.clone()),
                clip: None,
            }],
        };
        let target = View::new(view);
        self.draw_ui_into(&quad, &target, format, cw, ch, false);
        self.gpu.queue.present(frame);
    }

    // ------------------------------------------------------------------ resources

    fn gpu_mesh(&mut self, mesh: &Arc<Mesh>) -> Option<Arc<GpuMesh>> {
        let device = &self.gpu.device;
        self.meshes.get_or(mesh, || resources::upload_mesh(device, mesh))
    }

    fn gpu_texture(&mut self, tex: &Arc<Texture>) -> Option<Arc<GpuTexture>> {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        self.textures.get_or(tex, || resources::upload_texture(device, queue, tex))
    }

    /// GPU view of a texture asset (created on demand), e.g. for UI thumbnails.
    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        self.gpu_texture(tex).map(|g| g.view.clone())
    }

    /// Bind group for `program` with the draw's resources; empty bindings get fallbacks. Returns the group and
    /// the dynamic offsets (constant buffers in binding order).
    fn bind(&mut self, program: &Program, binds: &Binds) -> (wgpu::BindGroup, Vec<u32>) {
        let mut key = vec![program.id];
        let mut offsets = Vec::new();
        enum Res {
            Cb(u32, u64),
            Tex(View),
            Sam(SamplerRef),
        }
        let mut res = Vec::with_capacity(program.bindings.len());
        for b in &program.bindings {
            match &b.kind {
                BindKind::Uniform { size } => {
                    let r = binds.cbs.iter().find(|(reg, _)| *reg == b.binding).map(|(_, r)| *r).unwrap_or_else(|| {
                        self.uniforms.push(&self.gpu.device, &[], *size as usize) // zeros
                    });
                    key.push(r.chunk as u64 | 1 << 40);
                    offsets.push(r.offset);
                    res.push(Res::Cb(r.chunk, *size));
                }
                BindKind::Texture { dim, sample } => {
                    let v = binds
                        .textures
                        .iter()
                        .find(|(reg, _)| *reg == b.binding)
                        .map(|(_, v)| v.clone())
                        .unwrap_or_else(|| {
                            match (dim, sample) {
                                (_, wgpu::TextureSampleType::Depth) if *dim == wgpu::TextureViewDimension::D2Array => {
                                    self.fallbacks.depth_array.clone()
                                }
                                (_, wgpu::TextureSampleType::Depth) => self.fallbacks.depth.clone(),
                                (wgpu::TextureViewDimension::D2Array, _) => self.fallbacks.white_array.clone(),
                                _ => self.fallbacks.black.clone(), // D3D reads zeros from an unbound slot
                            }
                        });
                    key.push(v.id);
                    res.push(Res::Tex(v));
                }
                BindKind::Sampler { comparison } => {
                    let s = binds
                        .samplers
                        .iter()
                        .find(|(reg, _)| *reg == b.binding)
                        .map(|(_, s)| s.clone())
                        .unwrap_or_else(|| {
                            if *comparison { self.samplers.shadow.clone() } else { self.samplers.linear.clone() }
                        });
                    key.push(s.id);
                    res.push(Res::Sam(s));
                }
                BindKind::Storage { .. } => {}
            }
        }
        if self.bind_groups.len() > 8192 {
            self.bind_groups.clear();
        }
        let group = self
            .bind_groups
            .entry(key)
            .or_insert_with(|| {
                let entries: Vec<wgpu::BindGroupEntry<'_>> = program
                    .bindings
                    .iter()
                    .filter(|b| !matches!(b.kind, BindKind::Storage { .. }))
                    .zip(&res)
                    .map(|(b, r)| wgpu::BindGroupEntry {
                        binding: b.binding,
                        resource: match r {
                            Res::Cb(chunk, size) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: self.uniforms.buffer(*chunk),
                                offset: 0,
                                size: wgpu::BufferSize::new(*size),
                            }),
                            Res::Tex(v) => wgpu::BindingResource::TextureView(&v.view),
                            Res::Sam(s) => wgpu::BindingResource::Sampler(&s.sampler),
                        },
                    })
                    .collect();
                self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(&program.name),
                    layout: &program.bind_group_layout,
                    entries: &entries,
                })
            })
            .clone();
        (group, offsets)
    }

    fn push_cb<T: bytemuck::Pod>(&mut self, v: &T) -> UniformRef {
        self.uniforms.push(&self.gpu.device, bytemuck::bytes_of(v), 0)
    }

    fn push_stream(&mut self, data: &[u8]) -> (wgpu::Buffer, u64) {
        let r = self.streams.push(&self.gpu.device, data, 0);
        (self.streams.buffer(r.chunk).clone(), r.offset as u64)
    }

    fn pipeline(&mut self, program: &Program, key: &PipelineKey) -> wgpu::RenderPipeline {
        self.pipelines.get(&self.gpu.device, program, key).clone()
    }

    /// Uploads the frame's constants and streams and submits `enc`.
    fn submit(&mut self, mut enc: wgpu::CommandEncoder) {
        self.uniforms.flush(&self.gpu.queue);
        self.streams.flush(&self.gpu.queue);
        self.timers.resolve(&mut enc);
        self.gpu.queue.submit([enc.finish()]);
        self.timers.submitted();
        self.uniforms.reset();
        self.streams.reset();
    }

    // ------------------------------------------------------------------ debug drawing

    // ------------------------------------------------------------------ frame debugger and GPU timers

    /// Frame debugger: while on, the next `render_scene` (+ `draw_ui`) of a view is recorded; drawing stops after
    /// event `limit` when it is >= 0.
    pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
        self.capture.on = on;
        self.capture.limit = limit;
    }

    /// The events of the last captured view.
    pub fn frame_events(&self) -> &[FrameEvent] {
        &self.capture.events
    }

    /// Whether render passes are GPU-timed (the adapter supports timestamp queries).
    pub fn gpu_timing_available(&self) -> bool {
        self.timers.available()
    }
    /// Whether the parts of the main pass get their own GPU tracks ("GPU.Opaque", "GPU.Transparent", "GPU.Lines").
    pub fn gpu_pass_parts_timed(&self) -> bool {
        self.timers.inside_passes()
    }

    /// Collects finished GPU pass timings into the profiler (`"GPU.<pass>"`); `wait` blocks until the GPU is done.
    /// Returns the timings collected last (milliseconds per track).
    pub fn collect_gpu_timings(&mut self, wait: bool) -> Vec<(&'static str, f64)> {
        self.timers.harvest(&self.gpu.device, wait);
        self.timers.last.clone()
    }

    /// Timestamp writes of a render pass on profiler track `track`.
    fn pass_timing(&mut self, track: &'static str) -> Option<(wgpu::QuerySet, u32, u32)> {
        self.timers.pass(track)
    }

    /// A world-space line drawn by the next [`Renderer::render_scene`] (then cleared).
    pub fn draw_line(&mut self, a: Vec3, b: Vec3, c: Color, depth_test: bool) {
        let v = if depth_test { &mut self.lines_depth } else { &mut self.lines_overlay };
        let col = cb::color(c);
        v.push(LineVertex { pos: [a.x, a.y, a.z], color: col });
        v.push(LineVertex { pos: [b.x, b.y, b.z], color: col });
    }

    pub fn draw_box(&mut self, b: &Aabb, c: Color, depth_test: bool) {
        if !b.is_valid() {
            return;
        }
        let p: [Vec3; 8] = std::array::from_fn(|i| {
            Vec3::new(
                if i & 1 != 0 { b.max.x } else { b.min.x },
                if i & 2 != 0 { b.max.y } else { b.min.y },
                if i & 4 != 0 { b.max.z } else { b.min.z },
            )
        });
        self.box_edges(&p, c, depth_test);
    }

    pub fn draw_oriented_box(&mut self, world: &Mat4, center: Vec3, ext: Vec3, c: Color, depth_test: bool) {
        let p: [Vec3; 8] = std::array::from_fn(|i| {
            world.transform_point(Vec3::new(
                center.x + if i & 1 != 0 { ext.x } else { -ext.x },
                center.y + if i & 2 != 0 { ext.y } else { -ext.y },
                center.z + if i & 4 != 0 { ext.z } else { -ext.z },
            ))
        });
        self.box_edges(&p, c, depth_test);
    }

    fn box_edges(&mut self, p: &[Vec3; 8], c: Color, depth_test: bool) {
        const EDGES: [[usize; 2]; 12] =
            [[0, 1], [2, 3], [4, 5], [6, 7], [0, 2], [1, 3], [4, 6], [5, 7], [0, 4], [1, 5], [2, 6], [3, 7]];
        for e in EDGES {
            self.draw_line(p[e[0]], p[e[1]], c, depth_test);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle(&mut self, center: Vec3, u: Vec3, v: Vec3, r: f32, c: Color, depth_test: bool, segments: u32) {
        let mut prev = center + u * r;
        for i in 1..=segments {
            let a = i as f32 / segments as f32 * 2.0 * zengine_math::PI;
            let p = center + u * (a.cos() * r) + v * (a.sin() * r);
            self.draw_line(prev, p, c, depth_test);
            prev = p;
        }
    }

    pub fn draw_arrow_head(&mut self, tip: Vec3, dir: Vec3, length: f32, radius: f32, c: Color, depth_test: bool) {
        let d = dir.normalize();
        let base = tip - d * length;
        let u = d.cross(if d.y.abs() > 0.9 { Vec3::RIGHT } else { Vec3::UP }).normalize();
        let v = d.cross(u);
        for i in 0..8 {
            let a = i as f32 / 8.0 * 2.0 * zengine_math::PI;
            self.draw_line(tip, base + u * (a.cos() * radius) + v * (a.sin() * radius), c, depth_test);
        }
        self.draw_circle(base, u, v, radius, c, depth_test, 16);
    }

    /// Sets the queued lines aside (e.g. lines meant for another view) and brings them back later.
    pub fn stash_lines(&mut self) {
        std::mem::swap(&mut self.stash_depth, &mut self.lines_depth);
        std::mem::swap(&mut self.stash_overlay, &mut self.lines_overlay);
        self.lines_depth.clear();
        self.lines_overlay.clear();
    }
    pub fn restore_lines(&mut self) {
        self.lines_depth.append(&mut self.stash_depth);
        self.lines_overlay.append(&mut self.stash_overlay);
    }

    // ------------------------------------------------------------------ scene

    fn is_hidden(&self, scene: &Scene, go: ObjectId, hidden: Option<&HashSet<ObjectId>>, mask: i32) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        self.hidden_by(go, layer, hidden, mask)
    }

    /// [`Renderer::is_hidden`] for an object whose layer is already known.
    fn hidden_by(&self, go: ObjectId, layer: i32, hidden: Option<&HashSet<ObjectId>>, mask: i32) -> bool {
        hidden.is_some_and(|h| h.contains(&go))
            || ((mask >> (layer & 31)) & 1) == 0
            || (!self.lod.hidden.is_empty() && self.lod.hidden.contains(&go))
    }

    /// Gathers this view's renderers once; the shadow passes and the main pass then work from the list.
    ///
    /// One object draws through its first MeshRenderer when enabled, else its first SkinnedMeshRenderer, else its
    /// first Terrain. The three component arrays are merged in object order (no lookup per object to find its
    /// renderer); each candidate object is looked up once, and its matrices are read by transform slot.
    fn gather_draws(&mut self, db: &mut AssetDatabase, scene: &mut Scene, vp: &ViewParams<'_>) {
        self.frame_draws.clear();
        self.frame_bounds.clear();
        // One pass over the transform arrays; the per-object reads below then find clean matrices.
        scene.update_world_matrices();

        // ---- plan: which renderer of which object, in object order
        let mut picks = std::mem::take(&mut self.gather_picks);
        picks.clear();
        {
            let s: &Scene = scene;
            let (mr, ms) = (s.entries::<MeshRenderer>(), s.entry_seqs::<MeshRenderer>());
            let (sk, ss) = (s.entries::<SkinnedMeshRenderer>(), s.entry_seqs::<SkinnedMeshRenderer>());
            let (tr, ts) = (s.entries::<Terrain>(), s.entry_seqs::<Terrain>());
            let head = |seqs: &[u64], n: usize| seqs.get(n).copied().unwrap_or(u64::MAX);
            // The object's first component in an array (what find_component returns); skips its others.
            fn take(seqs: &[u64], n: &mut usize, seq: u64) -> Option<usize> {
                if seqs.get(*n) != Some(&seq) {
                    return None;
                }
                let first = *n;
                while seqs.get(*n) == Some(&seq) {
                    *n += 1;
                }
                Some(first)
            }
            let (mut i, mut j, mut k) = (0, 0, 0);
            loop {
                let seq = head(ms, i).min(head(ss, j)).min(head(ts, k));
                if seq == u64::MAX {
                    break;
                }
                let (m, sm, t) = (take(ms, &mut i, seq), take(ss, &mut j, seq), take(ts, &mut k, seq));
                let owner = match (m, sm, t) {
                    (Some(r), _, _) => mr[r].owner,
                    (_, Some(r), _) => sk[r].owner,
                    (_, _, Some(r)) => tr[r].owner,
                    _ => unreachable!("the smallest head belongs to one of the arrays"),
                };
                let Some(g) = s.get(owner) else { continue };
                if !s.active_in_hierarchy_of(g) || self.hidden_by(owner, g.layer, vp.hidden, vp.culling_mask) {
                    continue;
                }
                let slot = g.transform_slot();
                if let Some(row) = m.filter(|&r| mr[r].enabled) {
                    picks.push(Pick::Mesh { row, slot });
                } else if let Some(r) = sm.filter(|&r| sk[r].enabled) {
                    picks.push(Pick::Skinned { go: owner, id: sk[r].id });
                } else if let Some(r) = t.filter(|&r| tr[r].enabled) {
                    picks.push(Pick::Terrain { go: owner, id: tr[r].id, slot });
                }
            }
        }

        // ---- draws
        let epoch = db.resolve_epoch();
        let mut p = 0;
        while p < picks.len() {
            if let Pick::Terrain { go, id, slot } = picks[p] {
                p += 1;
                let terrain = scene.get_as_mut::<Terrain>(id).expect("picked");
                let mat_ref = terrain.material.clone();
                let mesh = db.terrain_mesh(id, terrain);
                let mat = db.load_material(&mat_ref);
                if let Some(gpu) = self.gpu_mesh(&mesh) {
                    let s: &Scene = scene;
                    self.push_draw(s, go, slot, mesh, gpu, mat, (Color::WHITE, true, true), None, Vec::new());
                }
                continue;
            }
            // A run of mesh and skinned picks only reads the scene: the MeshRenderer array is borrowed once for it.
            let s: &Scene = scene;
            let mr = s.entries::<MeshRenderer>();
            if self.resolved.len() < mr.len() {
                self.resolved.resize_with(mr.len(), ResolvedRenderer::default);
            }
            while p < picks.len() {
                match picks[p] {
                    Pick::Terrain { .. } => break,
                    Pick::Skinned { go, id } => self.push_skinned(db, s, go, id),
                    Pick::Mesh { row, slot } => {
                        let e = &mr[row];
                        let d = &e.data;
                        // Mesh, material and GPU mesh are kept per row and looked up again only when the row holds
                        // another component, the references changed, or the asset database invalidated them.
                        let r = &self.resolved[row];
                        if r.id != e.id || r.epoch != epoch || r.mesh_ref != d.mesh || r.mat_ref != d.material {
                            let mesh = db.load_mesh(&d.mesh);
                            let mat = db.load_material(&d.material);
                            let gpu = mesh.as_ref().and_then(|m| self.gpu_mesh(m));
                            let r = &mut self.resolved[row];
                            r.id = e.id;
                            r.epoch = epoch;
                            r.mesh_ref.clone_from(&d.mesh);
                            r.mat_ref.clone_from(&d.material);
                            (r.mesh, r.mat, r.gpu) = (mesh, mat, gpu);
                        }
                        let r = &self.resolved[row];
                        if let (Some(mesh), Some(gpu)) = (r.mesh.clone(), r.gpu.clone()) {
                            let mat = r.mat.clone();
                            let block = d
                                .property_block
                                .as_object()
                                .is_some_and(|o| !o.is_empty())
                                .then(|| d.property_block.clone());
                            let style = (d.tint, d.cast_shadows, d.receive_shadows);
                            self.push_draw(s, e.owner, slot, mesh, gpu, mat, style, block, d.keywords.clone());
                        }
                    }
                }
                p += 1;
            }
        }
        self.gather_picks = picks;
    }

    /// A static (non-skinned) draw: world bounds and matrices by transform slot.
    #[allow(clippy::too_many_arguments)]
    fn push_draw(
        &mut self,
        scene: &Scene,
        go: ObjectId,
        slot: u32,
        mesh: Arc<Mesh>,
        gpu: Arc<GpuMesh>,
        mat: Option<Arc<Material>>,
        (tint, cast, receive): (Color, bool, bool),
        block: Option<Json>,
        keywords: Vec<String>,
    ) {
        let world = scene.world_at_slot(slot);
        let bounds = if mesh.bounds.is_valid() { mesh.bounds.transformed(&world) } else { Aabb::default() };
        let cast = cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2); // alpha-blended objects cast no shadows
        self.frame_bounds.push(&bounds);
        self.frame_draws.push(DrawRec {
            go,
            name: if self.capture.capturing {
                scene.get(go).map_or_else(String::new, |g| g.name.clone())
            } else {
                String::new()
            },
            mesh,
            gpu,
            mat,
            bounds,
            tint,
            cast_shadows: cast,
            receive_shadows: receive,
            world,
            normal: scene.normal_at_slot(slot),
            block,
            keywords,
            skin: None,
        });
    }

    /// A skinned draw: bone palette and bounds from the bone positions.
    fn push_skinned(&mut self, db: &mut AssetDatabase, scene: &Scene, go: ObjectId, id: ObjectId) {
        let sm = scene.get_as::<SkinnedMeshRenderer>(id).expect("picked");
        let (mesh_ref, mat_ref, tint, cast, recv) =
            (sm.mesh.clone(), sm.material.clone(), sm.tint, sm.cast_shadows, sm.receive_shadows);
        let bones = sm.bone_objects(scene);
        let Some(mesh) = db.load_mesh(&mesh_ref) else { return };
        if mesh.bind_poses.is_empty() || bones.is_empty() {
            return;
        }
        let Some(gpu) = self.gpu_mesh(&mesh) else { return };
        if gpu.skin_vb.is_none() {
            return; // mesh without skin data cannot be deformed
        }
        let joints = mesh.bind_poses.len().min(256);
        let mut skin = vec![cb::mat(&Mat4::IDENTITY); joints];
        let mut bounds = Aabb::default();
        for (i, bone) in bones.iter().take(joints).enumerate() {
            if let Some(b) = bone {
                let w = scene.local_to_world(*b);
                skin[i] = cb::mat(&(mesh.bind_poses[i] * w));
                bounds.encapsulate_point(w.translation());
            }
        }
        if bounds.is_valid() && mesh.bounds.is_valid() {
            let pad = (mesh.bounds.extents().length() * 0.35).max(0.05);
            let p = Vec3::new(pad, pad, pad);
            let (lo, hi) = (bounds.min - p, bounds.max + p);
            bounds.encapsulate_point(lo);
            bounds.encapsulate_point(hi);
        }
        let mat = db.load_material(&mat_ref);
        let cast = cast && !mat.as_ref().is_some_and(|m| m.blend_mode == 2);
        self.frame_bounds.push(&bounds);
        self.frame_draws.push(DrawRec {
            go,
            name: if self.capture.capturing {
                scene.get(go).map_or_else(String::new, |g| g.name.clone())
            } else {
                String::new()
            },
            mesh,
            gpu,
            mat,
            bounds,
            tint,
            cast_shadows: cast,
            receive_shadows: recv,
            world: Mat4::IDENTITY,
            normal: Mat4::IDENTITY,
            block: None,
            keywords: Vec::new(),
            skin: Some(Arc::new(skin)),
        });
    }

    /// Depth-only pass of the shadow casters into `target`; casters outside the sphere (when given) are skipped.
    /// `casters`: indices into the frame's draws to consider (None: all).
    fn render_shadow_depth(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        view_proj: &Mat4,
        target: &View,
        cull: Option<(Vec3, f32)>,
        casters: Option<&[usize]>,
        track: &'static str,
    ) {
        let mut frame = FrameCb::zeroed();
        frame.view_proj = cb::mat(view_proj);
        let frame_ref = self.push_cb(&frame);
        let frustum = Frustum::from_view_proj(view_proj);
        // Every draw: one SoA pass over all bounds. A short caster list is cheaper tested box by box.
        let soa = casters.is_none();
        if soa {
            frustum.cull(&self.frame_bounds, &mut self.cull_visible);
        }
        let visible = |i: usize| {
            let r = &self.frame_draws[i];
            if !r.cast_shadows {
                return false;
            }
            let inside =
                if soa { self.cull_visible[i] } else { !r.bounds.is_valid() || frustum.intersects_aabb(&r.bounds) };
            if !inside {
                return false;
            }
            if r.bounds.is_valid()
                && let Some((c, radius)) = cull
                && (clamp_point(c, &r.bounds) - c).length() > radius
            {
                return false;
            }
            true
        };
        // One instanced draw per mesh (depth only: materials and draw order do not matter).
        let all: Vec<usize> = match casters {
            Some(list) => list.iter().copied().filter(|&i| visible(i)).collect(),
            None => (0..self.frame_draws.len()).filter(|&i| visible(i)).collect(),
        };
        let (skinned, mut batch): (Vec<usize>, Vec<usize>) =
            all.into_iter().partition(|&i| self.frame_draws[i].skin.is_some());
        // The frame debugger records every caster on its own (no instanced runs), skipping those past its limit.
        let capturing = self.capture.capturing;
        let shadow_event = |r: &DrawRec| {
            FrameEvent::new(
                "Shadows",
                &r.name,
                &r.mesh.name,
                "",
                "Shadow (depth only)",
                "Opaque",
                "Less, write",
                "Solid, depth bias",
                (r.mesh.indices.len() / 3) as i32,
                r.mesh.vertices.len() as i32,
            )
        };
        if capturing {
            let mut keep = Vec::new();
            for i in batch {
                let ev = shadow_event(&self.frame_draws[i]);
                if self.capture.record(|| ev) {
                    keep.push(i);
                }
            }
            batch = keep;
        }
        batch.sort_by_key(|&i| self.frame_draws[i].gpu.id);
        let mut draws = Vec::new();
        if !batch.is_empty() {
            let inst: Vec<InstanceData> =
                batch.iter().map(|&i| InstanceData::new(&self.frame_draws[i].world, None)).collect();
            let (ivb, ioff) = self.push_stream(bytemuck::cast_slice(&inst));
            let program = self.programs.shadow_inst.clone();
            let mut key = PipelineKey::new(&program, VertexKind::MeshInstanced, None, Some(SHADOW_FORMAT));
            key.depth_bias = 1500;
            key.slope_bias_milli = 2000;
            let pipeline = self.pipeline(&program, &key);
            let (bg, offsets) = self.bind(&program, &Binds::default().cb(0, frame_ref));
            let mut i = 0;
            while i < batch.len() {
                let g = self.frame_draws[batch[i]].gpu.clone();
                let n = if capturing {
                    1
                } else {
                    batch[i..].iter().take_while(|&&j| self.frame_draws[j].gpu.id == g.id).count()
                };
                draws.push(Prepared {
                    pipeline: pipeline.clone(),
                    bind_group: bg.clone(),
                    offsets: offsets.clone(),
                    vbs: vec![(g.vb.clone(), 0), (ivb.clone(), ioff)],
                    ib: Some(g.ib.clone()),
                    count: g.index_count,
                    first: 0,
                    instances: i as u32..(i + n) as u32,
                    scissor: None,
                });
                i += n;
            }
        }
        // Skinned casters: one draw each with their bone palette (vertices are already in world space).
        for i in skinned {
            let ev = shadow_event(&self.frame_draws[i]);
            if !self.capture.record(|| ev) {
                continue;
            }
            let (gpu, skin) = (self.frame_draws[i].gpu.clone(), self.frame_draws[i].skin.clone().expect("skinned"));
            let mut o = ObjectCb::zeroed();
            o.world = cb::mat(&Mat4::IDENTITY);
            let obj_ref = self.push_cb(&o);
            let bones = self.uniforms.push(&self.gpu.device, bytemuck::cast_slice(&skin), 256 * 64);
            let program = self.programs.shadow_skinned.clone();
            let mut key = PipelineKey::new(&program, VertexKind::Skinned, None, Some(SHADOW_FORMAT));
            key.depth_bias = 1500;
            key.slope_bias_milli = 2000;
            let pipeline = self.pipeline(&program, &key);
            let (bind_group, offsets) =
                self.bind(&program, &Binds::default().cb(0, frame_ref).cb(1, obj_ref).cb(4, bones));
            draws.push(Prepared {
                pipeline,
                bind_group,
                offsets,
                vbs: vec![(gpu.vb.clone(), 0), (gpu.skin_vb.clone().expect("skin buffer"), 0)],
                ib: Some(gpu.ib.clone()),
                count: gpu.index_count,
                first: 0,
                instances: 0..1,
                scissor: None,
            });
        }
        let timing = self.pass_timing(track);
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: timestamp_writes(&timing),
            ..Default::default()
        });
        replay(&mut pass, &draws);
    }

    /// Directional light cascades for this view: renders them and fills the cascade constants of `f`.
    fn render_cascades(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        vp: &ViewParams<'_>,
        light_dir: Vec3,
        scene_bounds: &Aabb,
        f: &mut FrameCb,
    ) {
        if self.shadow.is_none() {
            self.shadow = Some(ShadowMap::new(&self.gpu.device, SHADOW_SIZE, SHADOW_CASCADES, "cascades"));
        }
        let layers: Vec<View> = self.shadow.as_ref().expect("created").layers.clone();
        let count = vp.shadow_cascades.clamp(1, SHADOW_CASCADES as i32) as usize;
        let up = if light_dir.y.abs() > 0.98 { Vec3::RIGHT } else { Vec3::UP };
        let scene_radius = scene_bounds.extents().length().max(1.0);
        // Camera frustum: the four corner rays from the near to the far plane, and the view direction.
        let inv_vp = (vp.view * vp.proj).inverse();
        let mut near_c = [Vec3::ZERO; 4];
        let mut far_c = [Vec3::ZERO; 4];
        for i in 0..4 {
            let (x, y) = (if i & 1 != 0 { 1.0 } else { -1.0 }, if i & 2 != 0 { 1.0 } else { -1.0 });
            near_c[i] = inv_vp.project(Vec3::new(x, y, 0.0));
            far_c[i] = inv_vp.project(Vec3::new(x, y, 1.0));
        }
        let fwd =
            ((far_c[0] + far_c[1] + far_c[2] + far_c[3]) - (near_c[0] + near_c[1] + near_c[2] + near_c[3])).normalize();
        let d0 = (near_c[0] - vp.camera_pos).dot(fwd);
        let d1 = (far_c[0] - vp.camera_pos).dot(fwd);
        let max_d = vp.shadow_distance.min(d1);
        // Written so that NaN distances also take the single-map path.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        let degenerate = !(d1 > d0 + 1e-4) || !(max_d > d0);
        if count == 1 || degenerate {
            // One map fitted to the whole scene.
            let center = scene_bounds.center();
            let r = scene_radius;
            let view = Mat4::look_at_lh(center - light_dir * (r * 2.0), center, up);
            let vpm = view * Mat4::ortho_lh(r * 2.0, r * 2.0, 0.1, r * 4.0);
            self.render_shadow_depth(enc, &vpm, &layers[0], None, None, "GPU.Shadows");
            f.cascade_vp[0] = cb::mat(&vpm);
            f.cascade_splits[0] = 3.0e38;
            f.cascade_texel[0] = 0.02; // normal offset 0.03, as before
            f.cascade_params[0] = 1.0;
            f.light_view_proj = cb::mat(&vpm);
            return;
        }
        // Split distances: 2 and 4 cascades like the reference engine, an even log/linear mix for 3.
        let fractions: &[f32] = match count {
            2 => &[0.333, 1.0],
            3 => &[0.15, 0.4, 1.0],
            _ => &[0.067, 0.2, 0.467, 1.0],
        };
        let light_rot = Mat4::look_at_lh(Vec3::ZERO, light_dir, up); // light space without translation
        let light_rot_inv = light_rot.inverse();
        let mut prev = d0;
        for c in 0..count {
            let slice_far = d0 + (max_d - d0) * fractions[c];
            let mut pts = [Vec3::ZERO; 8];
            for i in 0..4 {
                let ray = far_c[i] - near_c[i];
                pts[i] = near_c[i] + ray * ((prev - d0) / (d1 - d0));
                pts[i + 4] = near_c[i] + ray * ((slice_far - d0) / (d1 - d0));
            }
            let mut center = pts.iter().fold(Vec3::ZERO, |a, &p| a + p) * (1.0 / 8.0);
            let mut r = pts.iter().map(|&p| (p - center).length()).fold(0.0, f32::max);
            r = (r * 16.0).ceil() / 16.0;
            let texel = 2.0 * r / SHADOW_SIZE as f32;
            // Stable cascades: the centre moves in whole shadow texels across the light's view plane.
            let mut lc = light_rot.transform_point(center);
            lc.x = (lc.x / texel).floor() * texel;
            lc.y = (lc.y / texel).floor() * texel;
            center = light_rot_inv.transform_point(lc);
            // Casters between the light and the slice count too: the near plane is pulled back past the scene.
            let back = r + scene_radius * 2.0 + (center - scene_bounds.center()).length();
            let view = Mat4::look_at_lh(center - light_dir * back, center, up);
            let vpm = view * Mat4::ortho_lh(r * 2.0, r * 2.0, 0.1, back + r);
            self.render_shadow_depth(enc, &vpm, &layers[c], None, None, "GPU.Shadows");
            f.cascade_vp[c] = cb::mat(&vpm);
            f.cascade_splits[c] = slice_far;
            f.cascade_texel[c] = texel;
            prev = slice_far;
        }
        f.cascade_params[0] = count as f32;
        f.cascade_params[1] = 0.1;
        f.light_view_proj = f.cascade_vp[0];
    }

    fn gather_lights(&self, scene: &Scene, vp: &ViewParams<'_>) -> Vec<LightInfo> {
        let mut lights = Vec::new();
        for (id, l) in scene.iter::<Light>() {
            let go = scene.component_owner(id).expect("live component");
            if !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            lights.push(LightInfo {
                light_type: l.light_type,
                pos: scene.position(go),
                dir: scene.forward(go),
                color: Color::rgba(l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity, 1.0),
                range: l.range,
                cos_half: (l.spot_angle * 0.5 * DEG2RAD).cos(),
                shadows: l.shadows,
                strength: l.shadow_strength,
                bias: l.shadow_bias,
                spot_half: clamp(l.spot_angle * 0.5, 0.5, 85.0) * DEG2RAD,
                slice: -1,
                texel_per_dist: 0.0,
            });
        }
        if !vp.scene_lighting {
            // Scene view with lighting off: a default light that follows the camera.
            lights = vec![LightInfo {
                light_type: 0,
                pos: Vec3::ZERO,
                dir: vp.default_light_dir.normalize(),
                color: Color::WHITE,
                range: 0.0,
                cos_half: 0.0,
                shadows: false,
                strength: 1.0,
                bias: 1.0,
                spot_half: 0.0,
                slice: -1,
                texel_per_dist: 0.0,
            }];
        }
        // Directional first, shadow-casting directional before the others.
        lights.sort_by_key(|l| (l.light_type != 0, !(l.light_type == 0 && l.shadows)));
        lights.truncate(cb::MAX_LIGHTS);
        lights
    }

    /// Draws the scene from `vp` into `rt`.
    pub fn render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) {
        let _p = zengine_platform::profile!("Render.Scene");
        db.new_stamp_epoch(); // shader files are checked for changes once per rendered view
        self.meshes.prune();
        self.textures.prune();
        self.tilemaps.begin_frame();
        self.stats = RendererStats::default();
        self.timers.harvest(&self.gpu.device, false);
        self.capture.capturing = self.capture.on;
        if self.capture.capturing {
            self.capture.recording.clear();
        }
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("scene") });

        let mut lights = self.gather_lights(scene, vp);
        self.stats.lights = lights.len() as i32;
        {
            let _g = zengine_platform::profile!("Render.Gather");
            self.lod = crate::sprites::compute_lods(db, scene, vp);
            self.gather_draws(db, scene, vp);
        }

        // ---- shadows
        let mut scene_bounds = Aabb::default();
        for r in &self.frame_draws {
            if r.bounds.is_valid() {
                scene_bounds.encapsulate(&r.bounds);
            }
        }
        let view_proj = vp.view * vp.proj;
        let frustum = Frustum::from_view_proj(&view_proj);
        let do_shadow =
            vp.shadows && lights.first().is_some_and(|l| l.light_type == 0 && l.shadows) && scene_bounds.is_valid();
        let mut f = FrameCb::zeroed();
        if do_shadow {
            let start = std::time::Instant::now();
            let dir = lights[0].dir.normalize();
            self.render_cascades(&mut enc, vp, dir, &scene_bounds, &mut f);
            cpu_track("CPU.Shadows", start);
        }

        // Spot and point light shadows: the lights nearest to the camera get slices while slices last.
        let mut local_vp = [Mat4::IDENTITY; LOCAL_SHADOW_SLICES];
        let mut slice_count = 0usize;
        let local_start = std::time::Instant::now();
        if vp.shadows && scene_bounds.is_valid() {
            let mut candidates: Vec<usize> = (0..lights.len())
                .filter(|&i| {
                    let l = &lights[i];
                    l.light_type != 0
                        && l.shadows
                        && l.strength > 0.0
                        && l.range > 0.0
                        && frustum.intersects_sphere(l.pos, l.range)
                })
                .collect();
            candidates.sort_by(|&a, &b| {
                (lights[a].pos - vp.camera_pos).length().total_cmp(&(lights[b].pos - vp.camera_pos).length())
            });
            for i in candidates {
                let need = if lights[i].light_type == 1 { 6 } else { 1 };
                if slice_count + need > LOCAL_SHADOW_SLICES {
                    continue;
                }
                lights[i].slice = slice_count as i32;
                slice_count += need;
            }
            if slice_count > 0 {
                if self.local_shadow.is_none() {
                    self.local_shadow =
                        Some(ShadowMap::new(&self.gpu.device, LOCAL_SHADOW_SIZE, LOCAL_SHADOW_SLICES, "local shadows"));
                }
                let layers = self.local_shadow.as_ref().expect("created").layers.clone();
                const MARGIN: f32 = 1.02; // faces overlap a little so that filtering stays inside them
                for l in lights.iter_mut().filter(|l| l.slice >= 0) {
                    let s = l.slice as usize;
                    if l.light_type == 1 {
                        const DIRS: [Vec3; 6] = [
                            Vec3::RIGHT,
                            Vec3::new(-1.0, 0.0, 0.0),
                            Vec3::UP,
                            Vec3::new(0.0, -1.0, 0.0),
                            Vec3::FORWARD,
                            Vec3::new(0.0, 0.0, -1.0),
                        ];
                        const UPS: [Vec3; 6] =
                            [Vec3::UP, Vec3::UP, Vec3::new(0.0, 0.0, -1.0), Vec3::FORWARD, Vec3::UP, Vec3::UP];
                        let proj = Mat4::perspective_fov_lh(2.0 * MARGIN.atan(), 1.0, 0.05, l.range);
                        l.texel_per_dist = 2.0 * MARGIN / LOCAL_SHADOW_SIZE as f32;
                        // Casters within the light's range, gathered once for the six faces.
                        let casters: Vec<usize> = (0..self.frame_draws.len())
                            .filter(|&i| {
                                let r = &self.frame_draws[i];
                                r.cast_shadows
                                    && (!r.bounds.is_valid()
                                        || (clamp_point(l.pos, &r.bounds) - l.pos).length() <= l.range)
                            })
                            .collect();
                        for face in 0..6 {
                            local_vp[s + face] = Mat4::look_at_lh(l.pos, l.pos + DIRS[face], UPS[face]) * proj;
                            self.render_shadow_depth(
                                &mut enc,
                                &local_vp[s + face],
                                &layers[s + face],
                                Some((l.pos, l.range)),
                                Some(&casters),
                                "GPU.Local shadows",
                            );
                        }
                    } else {
                        let dir = l.dir.normalize();
                        let up = if dir.y.abs() > 0.98 { Vec3::RIGHT } else { Vec3::UP };
                        let tan_half = l.spot_half.tan() * MARGIN;
                        let proj = Mat4::perspective_fov_lh(2.0 * tan_half.atan(), 1.0, 0.05, l.range);
                        l.texel_per_dist = 2.0 * tan_half / LOCAL_SHADOW_SIZE as f32;
                        local_vp[s] = Mat4::look_at_lh(l.pos, l.pos + dir, up) * proj;
                        self.render_shadow_depth(
                            &mut enc,
                            &local_vp[s],
                            &layers[s],
                            Some((l.pos, l.range)),
                            None,
                            "GPU.Local shadows",
                        );
                    }
                }
            }
        }
        if slice_count > 0 {
            cpu_track("CPU.Local shadows", local_start);
        }

        // ---- frame constants
        f.view_proj = cb::mat(&view_proj);
        f.inv_view_proj = cb::mat(&view_proj.inverse());
        let fwd = vp.view.inverse().transform_dir(Vec3::FORWARD).normalize();
        f.camera_fwd = [fwd.x, fwd.y, fwd.z, 0.0];
        f.camera_pos = [vp.camera_pos.x, vp.camera_pos.y, vp.camera_pos.z, 1.0];
        let st = &scene.settings;
        f.ambient = cb::color(st.ambient);
        f.sky_top = cb::color(st.sky_top);
        f.sky_horizon = cb::color(st.sky_horizon);
        f.sky_ground = cb::color(st.sky_ground);
        for (i, l) in lights.iter().enumerate() {
            if l.light_type == 0 {
                let to_light = -l.dir.normalize();
                f.light_pos[i] = [to_light.x, to_light.y, to_light.z, 0.0];
            } else {
                f.light_pos[i] = [l.pos.x, l.pos.y, l.pos.z, l.range];
            }
            f.light_color[i] = [l.color.r, l.color.g, l.color.b, l.light_type as f32];
            let d = l.dir.normalize();
            f.light_dir[i] = [d.x, d.y, d.z, l.cos_half];
        }
        f.params = [lights.len() as f32, if do_shadow { 1.0 } else { 0.0 }, 1.0 / SHADOW_SIZE as f32, 0.0];
        for s in &mut f.light_shadow {
            s[0] = -1.0;
        }
        if do_shadow {
            f.light_shadow[0][1] = clamp(lights[0].strength, 0.0, 1.0); // strength of the directional shadow
        }
        for (i, l) in lights.iter().enumerate().filter(|(_, l)| l.slice >= 0) {
            f.light_shadow[i] = [
                l.slice as f32,
                clamp(l.strength, 0.0, 1.0),
                l.texel_per_dist * l.bias,
                if l.light_type == 1 { 6.0 } else { 1.0 },
            ];
        }
        f.shadow_params[0] = 1.0 / LOCAL_SHADOW_SIZE as f32;
        for (dst, m) in f.local_shadow_vp.iter_mut().zip(&local_vp).take(slice_count) {
            *dst = cb::mat(m);
        }
        f.fog_color = cb::color(st.fog_color);
        f.fog_params = [if vp.fog { st.fog_mode as f32 } else { 0.0 }, st.fog_density, st.fog_start, st.fog_end];
        for c in 0..3 {
            f.ambient[c] *= st.ambient_intensity;
        }
        let sky_tex = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
        let sky_view = sky_tex.as_ref().and_then(|t| self.gpu_texture(t)).map(|g| g.view.clone());
        f.sky_params = [if sky_view.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, 0.0];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        let wire_ok = self.gpu.has(wgpu::Features::POLYGON_MODE_LINE);
        f.debug_params[0] = draw_mode as i32 as f32;
        let t = vp.time;
        f.time_params = [t / 20.0, t, t * 2.0, t * 3.0];
        let frame_ref = self.push_cb(&f);

        let shadow_view = if do_shadow { self.shadow.as_ref().map(|s| s.array.clone()) } else { None };
        let local_view = if slice_count > 0 { self.local_shadow.as_ref().map(|s| s.array.clone()) } else { None };
        // Bindings every mesh draw shares.
        let shared = |b: Binds| {
            let mut b = b.cb(0, frame_ref);
            if let Some(v) = &shadow_view {
                b = b.tex(1, v);
            }
            if let Some(v) = &sky_view {
                b = b.tex(3, v);
            }
            if let Some(v) = &local_view {
                b = b.tex(18, v);
            }
            b
        };

        let mut main: Vec<Prepared> = Vec::new();
        let mut sections: Vec<Section> = Vec::new();
        // A frame debugger stop before the post-processing event renders straight into the target.
        let stop_before_post = self.capture.stop_before_post();
        let post_on = vp.post.enabled && !stop_before_post;
        let main_format = if post_on { HDR_FORMAT } else { COLOR_SRGB };
        let main_view = if post_on {
            ensure_post(&self.gpu.device, &mut self.post.hdr, rt.width, rt.height)
        } else {
            rt.srgb_view.clone()
        };

        // ---- sky
        let panorama = sky_view.is_some();
        if vp.use_skybox
            && self.capture.record(|| {
                let shader = if panorama { "Sky (panorama)" } else { "Sky (gradient)" };
                FrameEvent::new("Sky", "Skybox", "fullscreen triangle", "", shader, "Opaque", "Off", "No cull", 1, 3)
            })
        {
            let program = self.programs.sky.clone();
            let mut key = PipelineKey::new(&program, VertexKind::None, Some(main_format), Some(DEPTH_FORMAT));
            key.depth_mode = DepthMode::Off;
            key.cull = None;
            let pipeline = self.pipeline(&program, &key);
            let binds = shared(Binds::default()).sam(0, &self.samplers.linear.clone());
            let (bind_group, offsets) = self.bind(&program, &binds);
            main.push(Prepared {
                pipeline,
                bind_group,
                offsets,
                vbs: vec![],
                ib: None,
                count: 3,
                first: 0,
                instances: 0..1,
                scissor: None,
            });
        }

        // ---- meshes: opaque + cutout first, then transparent objects back to front
        struct Item {
            rec: usize,
            mat: Arc<Material>,
            dist: f32,
            /// Custom shader (None: built-in Standard/Unlit).
            shader: Option<Arc<ShaderAsset>>,
        }
        let default_mat = db.load_material("builtin:Default").expect("builtin material");
        let (mut opaque, mut transparent) = (Vec::new(), Vec::new());
        frustum.cull(&self.frame_bounds, &mut self.cull_visible);
        for (i, r) in self.frame_draws.iter().enumerate() {
            if !self.cull_visible[i] {
                self.stats.culled += 1;
                continue;
            }
            let mat = r.mat.clone().unwrap_or_else(|| default_mat.clone());
            let dist = (r.world.translation() - vp.camera_pos).length();
            let shader = Material::is_custom_shader(&mat.shader).then(|| self.shaders.load(db, &mat.shader)).flatten();
            let item = Item { rec: i, mat, dist, shader };
            if item.mat.blend_mode == 2 || item.shader.as_ref().is_some_and(|s| s.transparent()) {
                transparent.push(item)
            } else {
                opaque.push(item)
            }
        }
        transparent.sort_by(|a, b| b.dist.total_cmp(&a.dist));
        // Opaque objects grouped by material and mesh (fewer state changes), near to far within a group.
        opaque.sort_by(|a, b| {
            let sp = |i: &Item| i.shader.as_ref().map_or(0, |s| Arc::as_ptr(s) as usize);
            sp(a)
                .cmp(&sp(b))
                .then((Arc::as_ptr(&a.mat) as usize).cmp(&(Arc::as_ptr(&b.mat) as usize)))
                .then(self.frame_draws[a.rec].gpu.id.cmp(&self.frame_draws[b.rec].gpu.id))
                .then(a.dist.total_cmp(&b.dist))
        });

        // Material constants and textures, once per material per view.
        let mut material_binds: HashMap<usize, MaterialBinds> = HashMap::new();
        let mut material = |this: &mut Self, db: &mut AssetDatabase, mat: &Arc<Material>| {
            let key = Arc::as_ptr(mat) as usize;
            if let Some(m) = material_binds.get(&key) {
                return m.clone();
            }
            let mut m = MaterialCb::zeroed();
            m.color = cb::color(mat.color);
            m.emission = cb::color(mat.emission);
            m.misc = [mat.specular, mat.shininess, if mat.shader == "Unlit" { 1.0 } else { 0.0 }, 0.0];
            let mut views = Vec::new();
            let mut sampler = this.samplers.linear.clone();
            let mut tex = |this: &mut Self, r: &str, linear: bool| -> Option<(View, Arc<Texture>)> {
                if r.is_empty() {
                    return None;
                }
                let t = db.load_texture(r)?;
                let g = this.gpu_texture(&t)?;
                Some((if linear { g.view_linear.clone() } else { g.view.clone() }, t))
            };
            match tex(this, &mat.albedo_map, false) {
                Some((v, t)) => {
                    views.push((0, v));
                    m.misc[3] = 1.0;
                    sampler = this.samplers.for_texture(&this.gpu.device, &t);
                }
                None => views.push((0, this.fallbacks.white.clone())),
            }
            m.tiling = [mat.tiling.x, mat.tiling.y, 0.0, 0.0];
            m.misc2 = [mat.blend_mode as f32, mat.cutoff, 0.0, 0.0];
            m.misc4 = [
                clamp(mat.metallic, 0.0, 1.0),
                clamp(mat.roughness, 0.0, 1.0),
                clamp(mat.occlusion_strength, 0.0, 1.0),
                0.0,
            ];
            let white = this.fallbacks.white.clone();
            match tex(this, &mat.metallic_roughness_map, true) {
                Some((v, _)) => {
                    views.push((16, v));
                    m.misc5[0] = 1.0;
                }
                None => views.push((16, white.clone())),
            }
            match tex(this, &mat.occlusion_map, true) {
                Some((v, _)) => {
                    views.push((17, v));
                    m.misc5[1] = 1.0;
                }
                None => views.push((17, white)),
            }
            if let Some((v, _)) = tex(this, &mat.normal_map, true) {
                views.push((2, v));
                m.misc3 = [1.0, mat.normal_scale, 0.0, 0.0];
            }
            let r = (this.push_cb(&m), views, sampler);
            material_binds.insert(key, r.clone());
            r
        };

        let overdraw = draw_mode == DrawMode::Overdraw;
        // One mesh draw (or an instanced run of `n` items starting at `items[at]`).
        let mut prepare = |this: &mut Self,
                           db: &mut AssetDatabase,
                           items: &[Item],
                           at: usize,
                           n: usize,
                           transparent_pass: bool,
                           overlay: bool,
                           out: &mut Vec<Prepared>| {
            let it = &items[at];
            if this.capture.capturing {
                // Frame debugger only: the event strings are not built for normal frames.
                let r = &this.frame_draws[it.rec];
                let mat = &it.mat;
                let pass = if overlay {
                    "Wireframe overlay"
                } else if transparent_pass {
                    "Transparent"
                } else {
                    "Opaque"
                };
                const BLENDS: [&str; 3] = ["Opaque", "Cutout (alpha test)", "Alpha blend"];
                let blend = if overdraw { "Additive" } else { BLENDS[mat.blend_mode.clamp(0, 2) as usize] };
                let depth = if mat.blend_mode == 2 || overdraw { "Test, no write" } else { "Less, write" };
                let mut raster = if overdraw || overlay {
                    "Forced (debug mode)".to_owned()
                } else if draw_mode == DrawMode::Wireframe {
                    "Wireframe".to_owned()
                } else if mat.double_sided {
                    "No cull".to_owned()
                } else {
                    "Back-face cull".to_owned()
                };
                if this.lod.fade.get(&r.go).is_some_and(|f| f.0 < 0.999) {
                    raster += ", LOD dither";
                }
                let shader = format!("{}{}", mat.shader, if r.skin.is_some() { " (skinned)" } else { "" });
                let ev = FrameEvent {
                    pass: pass.into(),
                    name: r.name.clone(),
                    mesh: r.mesh.name.clone(),
                    material: mat.name.clone(),
                    shader,
                    blend: blend.into(),
                    depth: depth.into(),
                    raster,
                    triangles: (r.mesh.indices.len() / 3) as i32,
                    vertices: r.mesh.vertices.len() as i32,
                };
                if !this.capture.record(|| ev) {
                    return;
                }
            }
            if let Some(shader) = &it.shader
                && n == 1
                && this.frame_draws[it.rec].skin.is_none()
                && !overdraw
                && !overlay
                && draw_mode != DrawMode::Wireframe
                && this.prepare_custom(db, shader, &it.mat, it.rec, main_format, &shared, out)
            {
                return;
            }
            let r = &this.frame_draws[it.rec];
            let (gpu, tint, receive, world, normal, tris, go) =
                (r.gpu.clone(), r.tint, r.receive_shadows, r.world, r.normal, (r.mesh.indices.len() / 3) as i32, r.go);
            let instanced = n >= 2;
            let skin = r.skin.clone();
            let mut o = ObjectCb::zeroed();
            if instanced {
                o.world = cb::mat(&Mat4::IDENTITY);
                o.world_inv_t = cb::mat(&Mat4::IDENTITY);
            } else {
                o.world = cb::mat(&world);
                o.world_inv_t = cb::mat(&normal);
            }
            o.tint = cb::color(tint);
            let (fade, invert) =
                if instanced { (1.0, false) } else { this.lod.fade.get(&go).copied().unwrap_or((1.0, false)) };
            o.lod_fade = [fade, if invert { 1.0 } else { 0.0 }, if receive { 0.0 } else { 1.0 }, 0.0];
            let obj_ref = this.push_cb(&o);
            let (mat_ref, views, sampler) = material(this, db, &it.mat);
            let (program, vertex) = if skin.is_some() {
                (this.programs.skinned.clone(), VertexKind::Skinned)
            } else if instanced {
                (this.programs.mesh_inst.clone(), VertexKind::MeshInstanced)
            } else {
                (this.programs.mesh.clone(), VertexKind::Mesh)
            };
            let mut key = PipelineKey::new(&program, vertex, Some(main_format), Some(DEPTH_FORMAT));
            key.cull = if it.mat.double_sided { None } else { Some(wgpu::Face::Back) };
            if overdraw {
                key.blend = Blend::Additive;
                key.depth_mode = DepthMode::Off;
                key.cull = None;
            } else if overlay {
                key.wireframe = true;
                key.depth_mode = DepthMode::Test;
                key.depth_bias = -200;
                key.slope_bias_milli = -1000;
            } else {
                if transparent_pass {
                    key.blend = Blend::Alpha;
                    key.depth_mode = DepthMode::Test; // depth test, no depth write
                }
                if draw_mode == DrawMode::Wireframe && wire_ok {
                    key.wireframe = true;
                }
            }
            let pipeline = this.pipeline(&program, &key);
            let mut binds = shared(Binds::default())
                .cb(1, obj_ref)
                .cb(2, mat_ref)
                .sam(0, &sampler)
                .sam(1, &this.samplers.shadow.clone());
            for (reg, v) in &views {
                binds = binds.tex(*reg, v);
            }
            if let Some(skin) = &skin {
                // Skinned vertices are already in world space.
                let bones = this.uniforms.push(&this.gpu.device, bytemuck::cast_slice(skin), 256 * 64);
                binds = binds.cb(4, bones);
            }
            let (bind_group, offsets) = this.bind(&program, &binds);
            let mut vbs = vec![(gpu.vb.clone(), 0)];
            if let Some(skin_vb) = gpu.skin_vb.as_ref().filter(|_| skin.is_some()) {
                vbs.push((skin_vb.clone(), 0));
            }
            if instanced {
                let inst: Vec<InstanceData> = (at..at + n)
                    .map(|k| {
                        let d = &this.frame_draws[items[k].rec];
                        InstanceData::new(&d.world, Some(&d.normal))
                    })
                    .collect();
                vbs.push(this.push_stream(bytemuck::cast_slice(&inst)));
            }
            out.push(Prepared {
                pipeline,
                bind_group,
                offsets,
                vbs,
                ib: Some(gpu.ib.clone()),
                count: gpu.index_count,
                first: 0,
                instances: 0..n as u32,
                scissor: None,
            });
            this.stats.draw_calls += 1;
            this.stats.objects += n as i32;
            this.stats.triangles += tris * n as i32;
        };

        if overdraw {
            for i in 0..opaque.len() {
                prepare(self, db, &opaque, i, 1, false, false, &mut main);
            }
            for i in 0..transparent.len() {
                prepare(self, db, &transparent, i, 1, true, false, &mut main);
            }
        } else {
            // Instanced runs: consecutive opaque items with the same mesh, material, tint and shadow receiving.
            let same = |this: &Self, a: &Item, b: &Item| {
                let (ra, rb) = (&this.frame_draws[a.rec], &this.frame_draws[b.rec]);
                !this.capture.capturing
                    && a.shader.is_none()
                    && b.shader.is_none()
                    && ra.skin.is_none()
                    && rb.skin.is_none()
                    && !this.lod.fade.contains_key(&ra.go)
                    && !this.lod.fade.contains_key(&rb.go)
                    && ra.gpu.id == rb.gpu.id
                    && Arc::ptr_eq(&a.mat, &b.mat)
                    && ra.receive_shadows == rb.receive_shadows
                    && ra.tint == rb.tint
            };
            let (start, first) = (std::time::Instant::now(), main.len());
            let mut i = 0;
            while i < opaque.len() {
                let mut n = 1;
                while i + n < opaque.len() && same(self, &opaque[i], &opaque[i + n]) {
                    n += 1;
                }
                prepare(self, db, &opaque, i, n, false, false, &mut main);
                i += n;
            }
            sections.push(Section { track: "GPU.Opaque", range: first..main.len() });
            cpu_track("CPU.Opaque", start);
            if !transparent.is_empty() {
                let (start, first) = (std::time::Instant::now(), main.len());
                for i in 0..transparent.len() {
                    prepare(self, db, &transparent, i, 1, true, false, &mut main);
                }
                sections.push(Section { track: "GPU.Transparent", range: first..main.len() });
                cpu_track("CPU.Transparent", start);
            }
        }
        if draw_mode == DrawMode::ShadedWireframe && wire_ok {
            // Dark edges over the shaded result.
            let mut f2 = f;
            f2.debug_params[0] = 9.0;
            let overlay_frame = self.push_cb(&f2);
            let mut overlay = Vec::new();
            let stats = self.stats;
            for i in 0..opaque.len() {
                prepare(self, db, &opaque, i, 1, false, true, &mut overlay);
            }
            self.stats = stats;
            // The overlay draws read the overlay frame block.
            for d in &mut overlay {
                d.offsets[0] = overlay_frame.offset;
            }
            if overlay_frame.chunk == frame_ref.chunk {
                main.append(&mut overlay);
            }
        }

        // ---- sprites: sorted by sorting order (then back to front), alpha blended, depth tested but not written
        {
            let cam_fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]);
            let order = crate::sprites::draw_2d_order(scene, vp.camera_pos, cam_fwd, vp);
            let mut verts: Vec<SpriteVertex> = Vec::new();
            let mut batches: Vec<crate::tilemaps::SpriteBatch> = Vec::new();
            let now = crate::tilemaps::now();
            for id in order {
                let go = scene.component_owner(id).expect("live");
                if self.is_hidden(scene, go, vp.hidden, vp.culling_mask) {
                    continue;
                }
                if scene.get_as::<TilemapRenderer>(id).is_some() {
                    // Tilemap: one quad per cell, batched by texture.
                    let t = &mut self.tilemaps;
                    crate::tilemaps::append_tilemap(t, db, scene, id, now, &frustum, &mut verts, &mut batches);
                    continue;
                }
                let world = scene.local_to_world(go);
                let sp = scene.get_as::<SpriteRenderer>(id).expect("found");
                let tex = if sp.sprite.is_empty() { None } else { db.load_texture(&sp.sprite.clone()) };
                let (cols, rows) = (sp.columns.max(1), sp.rows.max(1));
                let (mut w, mut h) = (1.0f32, 1.0f32);
                if let Some(t) = &tex {
                    let ppu = sp.pixels_per_unit.max(0.001);
                    w = t.width as f32 / cols as f32 / ppu;
                    h = t.height as f32 / rows as f32 / ppu;
                }
                let frame = sp.frame.clamp(0, cols * rows - 1);
                let mut u0 = (frame % cols) as f32 / cols as f32;
                let mut u1 = u0 + 1.0 / cols as f32;
                let mut v0 = (frame / cols) as f32 / rows as f32;
                let mut v1 = v0 + 1.0 / rows as f32;
                if let Some(t) = tex.as_ref().filter(|_| cols > 1 || rows > 1) {
                    // Keep filtering from bleeding into the neighbouring cells of a sheet.
                    let (iu, iv) = (0.5 / t.width as f32, 0.5 / t.height as f32);
                    u0 += iu;
                    u1 -= iu;
                    v0 += iv;
                    v1 -= iv;
                }
                if sp.flip_x {
                    std::mem::swap(&mut u0, &mut u1);
                }
                if sp.flip_y {
                    std::mem::swap(&mut v0, &mut v1);
                }
                let q = [
                    world.transform_point(Vec3::new(-w * 0.5, h * 0.5, 0.0)),
                    world.transform_point(Vec3::new(w * 0.5, h * 0.5, 0.0)),
                    world.transform_point(Vec3::new(w * 0.5, -h * 0.5, 0.0)),
                    world.transform_point(Vec3::new(-w * 0.5, -h * 0.5, 0.0)),
                ];
                let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
                let c = sp.color;
                let rgb = [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b)];
                for k in [0, 1, 2, 0, 2, 3] {
                    verts.push(SpriteVertex {
                        pos: [q[k].x, q[k].y, q[k].z],
                        uv: uv[k],
                        color: [rgb[0], rgb[1], rgb[2], c.a],
                    });
                }
                let point = sp.point_filter;
                match batches.last_mut() {
                    Some(b) if b.1 == point && b.0.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) => {
                        b.2 += 6
                    }
                    _ => batches.push((tex, point, 6)),
                }
            }
            if !verts.is_empty() {
                let stream = self.push_stream(bytemuck::cast_slice(&verts));
                let program = self.programs.particle.clone();
                let mut key = PipelineKey::new(&program, VertexKind::Particle, Some(main_format), Some(DEPTH_FORMAT));
                key.cull = None;
                key.depth_mode = DepthMode::Test;
                key.blend = Blend::Alpha;
                let pipeline = self.pipeline(&program, &key);
                let mut first = 0;
                for (tex, point, count) in batches {
                    let name = tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                    if !self.capture.record(|| {
                        let (t, v) = (count as i32 / 3, count as i32);
                        let (sh, bl, de) = ("Particle/Sprite", "Alpha blend", "Test, no write");
                        FrameEvent::new("Sprites", &name, "sprite quads", "", sh, bl, de, "No cull", t, v)
                    }) {
                        first += count;
                        continue;
                    }
                    let view = tex
                        .as_ref()
                        .and_then(|t| self.gpu_texture(t))
                        .map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone());
                    let point = point || tex.as_ref().is_some_and(|t| t.filter_mode == 0);
                    let sampler = if point { self.samplers.point.clone() } else { self.samplers.ui.clone() };
                    let binds = Binds::default().cb(0, frame_ref).tex(0, &view).sam(2, &sampler);
                    let (bind_group, offsets) = self.bind(&program, &binds);
                    main.push(Prepared {
                        pipeline: pipeline.clone(),
                        bind_group,
                        offsets,
                        vbs: vec![stream.clone()],
                        ib: None,
                        count,
                        first,
                        instances: 0..1,
                        scissor: None,
                    });
                    self.stats.draw_calls += 1;
                    first += count;
                }
            }
        }

        // ---- particles: billboards after all geometry, depth tested but not written
        if vp.particles {
            let cam_right = Vec3::new(vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0]);
            let cam_up = Vec3::new(vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1]);
            let ids: Vec<ObjectId> = scene.view::<ParticleSystem>().to_vec();
            for id in ids {
                let go = scene.component_owner(id).expect("live");
                if !scene.component(id).is_some_and(|e| e.enabled)
                    || !scene.active_in_hierarchy(go)
                    || self.is_hidden(scene, go, vp.hidden, vp.culling_mask)
                {
                    continue;
                }
                let world = scene.local_to_world(go);
                let sys = scene.get_as::<ParticleSystem>(id).expect("found");
                if sys.particles.is_empty() {
                    continue;
                }
                let mut verts = Vec::with_capacity(sys.particles.len() * 6);
                for p in &sys.particles {
                    let t = clamp(p.age / p.lifetime, 0.0, 1.0);
                    let c = Color::rgba(
                        lerp(p.color0.r, p.color1.r, t),
                        lerp(p.color0.g, p.color1.g, t),
                        lerp(p.color0.b, p.color1.b, t),
                        lerp(p.color0.a, p.color1.a, t),
                    );
                    let half = 0.5 * p.size * lerp(1.0, sys.size_end, t);
                    let (cs, sn) = ((p.rotation * DEG2RAD).cos(), (p.rotation * DEG2RAD).sin());
                    let ax = (cam_right * cs + cam_up * sn) * half;
                    let ay = (cam_up * cs - cam_right * sn) * half;
                    let centre = if sys.world_space { p.position } else { world.transform_point(p.position) };
                    let q = [centre - ax + ay, centre + ax + ay, centre + ax - ay, centre - ax - ay];
                    const UV: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
                    let rgb = [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b)];
                    for k in [0, 1, 2, 0, 2, 3] {
                        verts.push(SpriteVertex {
                            pos: [q[k].x, q[k].y, q[k].z],
                            uv: UV[k],
                            color: [rgb[0], rgb[1], rgb[2], c.a],
                        });
                    }
                }
                let (blend, tex_ref) =
                    (sys.blend, if sys.texture.is_empty() { "builtin:Soft".to_owned() } else { sys.texture.clone() });
                let texture_name =
                    if sys.texture.is_empty() { "Soft (builtin)".to_owned() } else { sys.texture.clone() };
                let name = scene.get(go).map_or_else(String::new, |g| g.name.clone());
                let n = verts.len() as i32;
                if !self.capture.record(|| {
                    let b = if blend == 1 { "Additive" } else { "Alpha blend" };
                    let de = "Test, no write";
                    FrameEvent::new(
                        "Particles",
                        &name,
                        "billboards",
                        &texture_name,
                        "Particle",
                        b,
                        de,
                        "No cull",
                        n / 3,
                        n,
                    )
                }) {
                    continue;
                }
                let view = db
                    .load_texture(&tex_ref)
                    .and_then(|t| self.gpu_texture(&t))
                    .map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone());
                let stream = self.push_stream(bytemuck::cast_slice(&verts));
                let program = self.programs.particle.clone();
                let mut key = PipelineKey::new(&program, VertexKind::Particle, Some(main_format), Some(DEPTH_FORMAT));
                key.cull = None;
                key.depth_mode = DepthMode::Test;
                key.blend = if blend == 1 { Blend::Additive } else { Blend::Alpha };
                let pipeline = self.pipeline(&program, &key);
                let binds = Binds::default().cb(0, frame_ref).tex(0, &view).sam(2, &self.samplers.ui.clone());
                let (bind_group, offsets) = self.bind(&program, &binds);
                main.push(Prepared {
                    pipeline,
                    bind_group,
                    offsets,
                    vbs: vec![stream],
                    ib: None,
                    count: verts.len() as u32,
                    first: 0,
                    instances: 0..1,
                    scissor: None,
                });
                self.stats.draw_calls += 1;
            }
        }

        // ---- debug lines
        let (lines_start, lines_first) = (std::time::Instant::now(), main.len());
        let total = self.lines_depth.len() + self.lines_overlay.len();
        if total > 0
            && vp.draw_debug_lines
            && self.capture.record(|| {
                let (bl, de) = ("Alpha blend", "Test / off");
                FrameEvent::new(
                    "Lines",
                    "Gizmos and debug lines",
                    "line list",
                    "",
                    "Line",
                    bl,
                    de,
                    "No cull",
                    0,
                    total as i32,
                )
            })
        {
            let mut all = std::mem::take(&mut self.lines_depth);
            let depth_count = all.len() as u32;
            all.append(&mut self.lines_overlay);
            let stream = self.push_stream(bytemuck::cast_slice(&all));
            let program = self.programs.line.clone();
            let (bind_group, offsets) = self.bind(&program, &Binds::default().cb(0, frame_ref));
            for (first, count, depth) in
                [(0, depth_count, DepthMode::Test), (depth_count, all.len() as u32 - depth_count, DepthMode::Off)]
            {
                if count == 0 {
                    continue;
                }
                let mut key = PipelineKey::new(&program, VertexKind::Line, Some(main_format), Some(DEPTH_FORMAT));
                key.topology = wgpu::PrimitiveTopology::LineList;
                key.cull = None;
                key.blend = Blend::Alpha;
                key.depth_mode = depth;
                let pipeline = self.pipeline(&program, &key);
                main.push(Prepared {
                    pipeline,
                    bind_group: bind_group.clone(),
                    offsets: offsets.clone(),
                    vbs: vec![stream.clone()],
                    ib: None,
                    count,
                    first,
                    instances: 0..1,
                    scissor: None,
                });
            }
        }
        self.lines_depth.clear();
        self.lines_overlay.clear();
        sections.push(Section { track: "GPU.Lines", range: lines_first..main.len() });
        cpu_track("CPU.Lines", lines_start);

        // ---- record the main pass
        {
            // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
            let lin = |c: f32| c.max(0.0).powf(2.2) as f64;
            let cc = vp.clear_color;
            let timing = self.pass_timing("GPU.Main");
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &main_view.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: lin(cc.r), g: lin(cc.g), b: lin(cc.b), a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &rt.depth_view.view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: timestamp_writes(&timing),
                ..Default::default()
            });
            if self.timers.inside_passes() {
                replay_sections(&mut pass, &main, &sections, &mut self.timers);
            } else {
                replay(&mut pass, &main);
            }
        }
        if vp.post.enabled {
            let mut effects = "tonemap".to_owned();
            for (on, name) in [
                (vp.post.bloom, ", bloom"),
                (vp.post.ssao, ", AO"),
                (vp.post.dof, ", depth of field"),
                (vp.post.motion_blur, ", motion blur"),
            ] {
                if on {
                    effects += name;
                }
            }
            let index = self.capture.next_index();
            let keep = self.capture.record(|| {
                FrameEvent::new(
                    "PostProcess",
                    &effects,
                    "fullscreen passes",
                    "",
                    "Post (HDR)",
                    "Opaque",
                    "Off",
                    "No cull",
                    0,
                    3,
                )
            });
            if self.capture.capturing {
                self.capture.last_post_event = index;
            }
            if post_on && keep {
                let _p = zengine_platform::profile!("Render.Post");
                let start = std::time::Instant::now();
                self.run_post_process(&mut enc, vp, rt, &main_view);
                cpu_track("CPU.PostProcess", start);
            }
        } else if self.capture.capturing {
            self.capture.last_post_event = -1;
        }
        self.capture.publish();
        self.submit(enc);
        rt.prev_view_proj = view_proj;
        rt.has_prev = true;
    }

    // ------------------------------------------------------------------ custom shaders

    /// The shader assets of the project (loaded and cached by the renderer).
    pub fn shaders(&mut self) -> &mut ShaderLibrary {
        &mut self.shaders
    }

    pub(crate) fn shader_errors_mut(&mut self) -> &mut HashMap<String, String> {
        &mut self.shader_errors
    }

    pub(crate) fn push_uniform_bytes(&mut self, data: &[u8]) -> UniformRef {
        self.uniforms.push(&self.gpu.device, data, 0)
    }

    pub(crate) fn submit_encoder(&mut self, enc: wgpu::CommandEncoder) {
        self.submit(enc);
    }

    /// Bind group of a compute program (constant buffers with dynamic offsets, storage buffers).
    pub(crate) fn bind_compute(&mut self, program: &Program, binds: &ComputeBinds) -> (wgpu::BindGroup, Vec<u32>) {
        let mut offsets = Vec::new();
        /// A constant buffer (arena chunk, size) or a storage buffer.
        enum Src {
            Cb(u32, u64),
            Storage(wgpu::Buffer),
        }
        let mut entries_src: Vec<(u32, Src)> = Vec::new();
        for b in &program.bindings {
            match &b.kind {
                BindKind::Uniform { size } => {
                    let r = binds
                        .cbs
                        .iter()
                        .find(|(reg, _)| *reg == b.binding)
                        .map(|(_, r)| *r)
                        .unwrap_or_else(|| self.uniforms.push(&self.gpu.device, &[], *size as usize));
                    offsets.push(r.offset);
                    entries_src.push((b.binding, Src::Cb(r.chunk, *size)));
                }
                BindKind::Storage { .. } => {
                    let buf = binds
                        .storage
                        .iter()
                        .find(|(reg, _, _)| *reg == b.binding)
                        .map(|(_, _, buf)| buf.clone())
                        .unwrap_or_else(|| {
                            self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("empty storage"),
                                size: 16,
                                usage: wgpu::BufferUsages::STORAGE,
                                mapped_at_creation: false,
                            })
                        });
                    entries_src.push((b.binding, Src::Storage(buf)));
                }
                _ => {}
            }
        }
        let entries: Vec<wgpu::BindGroupEntry<'_>> = entries_src
            .iter()
            .map(|(binding, r)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: match r {
                    Src::Cb(chunk, size) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: self.uniforms.buffer(*chunk),
                        offset: 0,
                        size: wgpu::BufferSize::new(*size),
                    }),
                    Src::Storage(buf) => buf.as_entire_binding(),
                },
            })
            .collect();
        let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&program.name),
            layout: &program.bind_group_layout,
            entries: &entries,
        });
        (group, offsets)
    }

    /// Last compile error of a shader asset (empty when it compiled).
    pub fn shader_error(&self, project_path: &str) -> &str {
        self.shader_errors.get(project_path).map_or("", String::as_str)
    }

    fn custom_program(
        &mut self,
        db: &AssetDatabase,
        shader_ref: &str,
        s: &ShaderAsset,
        active: &[String],
    ) -> Option<Arc<CustomProgram>> {
        let key = custom::variant_key(shader_ref, self.shaders.stamp(db, shader_ref), active);
        if let Some(p) = self.custom.get(&key) {
            return p.clone();
        }
        let built = match custom::build(&self.gpu.device, db, s, active) {
            Ok(p) => {
                self.shader_errors.remove(&s.path);
                Some(Arc::new(p))
            }
            Err(e) => {
                log_error!("Shader '{}' failed to compile:\n{e}", s.name);
                self.shader_errors.insert(s.path.clone(), e);
                None
            }
        };
        self.custom.insert(key, built.clone());
        built
    }

    /// One draw with a material's own shader; false when the shader cannot be used (the built-in path draws it).
    #[allow(clippy::too_many_arguments)]
    fn prepare_custom(
        &mut self,
        db: &mut AssetDatabase,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        rec: usize,
        color: wgpu::TextureFormat,
        shared: &dyn Fn(Binds) -> Binds,
        out: &mut Vec<Prepared>,
    ) -> bool {
        let (keywords, block) = (self.frame_draws[rec].keywords.clone(), self.frame_draws[rec].block.clone());
        let active = custom::active_keywords(s, mat, &keywords);
        let Some(cp) = self.custom_program(db, &mat.shader, s, &active) else { return false };
        let r = &self.frame_draws[rec];
        let (gpu, world, normal, tint, receive, tris) =
            (r.gpu.clone(), r.world, r.normal, r.tint, r.receive_shadows, (r.mesh.indices.len() / 3) as i32);
        let mut o = ObjectCb::zeroed();
        o.world = cb::mat(&world);
        o.world_inv_t = cb::mat(&normal);
        o.tint = cb::color(tint);
        o.lod_fade = [1.0, 0.0, if receive { 0.0 } else { 1.0 }, 0.0];
        let obj_ref = self.push_cb(&o);
        let (values, textures) = custom::property_values(s, mat, block.as_ref());
        let props_ref = self.uniforms.push(&self.gpu.device, bytemuck::cast_slice(&values), 0);
        let mut binds = shared(Binds::default())
            .cb(1, obj_ref)
            .cb(2, props_ref)
            .sam(0, &self.samplers.linear.clone())
            .sam(1, &self.samplers.shadow.clone());
        for (i, t) in textures.iter().enumerate() {
            let reg = 4 + i as u32;
            let (view, sampler) = match t.strip_prefix("default:") {
                Some(d) => (
                    match d {
                        "black" => self.fallbacks.black.clone(),
                        "gray" | "grey" => self.fallbacks.gray.clone(),
                        "bump" => self.fallbacks.bump.clone(),
                        _ => self.fallbacks.white.clone(),
                    },
                    self.samplers.linear.clone(),
                ),
                None => match db.load_texture(t).and_then(|tex| self.gpu_texture(&tex).map(|g| (g, tex))) {
                    Some((g, tex)) => (
                        if tex.srgb { g.view.clone() } else { g.view_linear.clone() },
                        self.samplers.for_texture(&self.gpu.device, &tex),
                    ),
                    None => (self.fallbacks.white.clone(), self.samplers.linear.clone()),
                },
            };
            binds = binds.tex(reg, &view).sam(reg, &sampler);
        }
        let program = cp.program.clone();
        let mut key = PipelineKey::new(&program, VertexKind::MeshMapped(cp.inputs), Some(color), Some(DEPTH_FORMAT));
        key.cull = match s.cull {
            0 => None,
            1 => Some(wgpu::Face::Front),
            _ => Some(wgpu::Face::Back),
        };
        key.blend = match s.blend {
            1 => Blend::Alpha,
            2 => Blend::Additive,
            3 => Blend::Premultiplied,
            _ => Blend::Opaque,
        };
        key.depth_mode = match (s.ztest == 1, s.zwrite) {
            (false, true) => DepthMode::TestWrite,
            (false, false) => DepthMode::Test,
            (true, true) => DepthMode::AlwaysWrite,
            (true, false) => DepthMode::Off,
        };
        let pipeline = self.pipeline(&program, &key);
        let (bind_group, offsets) = self.bind(&program, &binds);
        out.push(Prepared {
            pipeline,
            bind_group,
            offsets,
            vbs: vec![(gpu.vb.clone(), 0)],
            ib: Some(gpu.ib.clone()),
            count: gpu.index_count,
            first: 0,
            instances: 0..1,
            scissor: None,
        });
        self.stats.draw_calls += 1;
        self.stats.objects += 1;
        self.stats.triangles += tris;
        true
    }

    // ------------------------------------------------------------------ post-processing

    /// The post constants (p0..p9 and the matrices) of one pass.
    #[allow(clippy::too_many_arguments)]
    fn post_params(
        &mut self,
        vp: &ViewParams<'_>,
        rt: &RenderTarget,
        flags: (bool, bool, bool),
        tx: f32,
        ty: f32,
        dx: f32,
        dy: f32,
    ) -> UniformRef {
        let post = &vp.post;
        let (bloom, ao, dof) = flags;
        let view_proj = vp.view * vp.proj;
        let prev = if rt.has_prev { rt.prev_view_proj } else { view_proj };
        let fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]).normalize();
        let flag = |b: bool| if b { 1.0 } else { 0.0 };
        let mut p = cb::PostCb::zeroed();
        p.v = [
            post.exposure,
            post.bloom_intensity,
            post.vignette,
            post.tonemap as f32,
            post.saturation,
            post.contrast,
            post.bloom_threshold,
            flag(bloom),
            tx,
            ty,
            dx,
            dy,
            flag(dof),
            post.focus_distance,
            post.focus_range.max(0.01),
            post.dof_max_blur,
            if post.motion_blur && rt.has_prev { post.motion_blur_intensity } else { 0.0 },
            flag(ao),
            post.ssao_intensity,
            post.ssao_radius,
            post.chromatic_aberration,
            post.grain,
            self.post_time,
            post.hue_shift,
            post.color_filter.r,
            post.color_filter.g,
            post.color_filter.b,
            post.temperature,
            post.tint,
            vp.camera_pos.x,
            vp.camera_pos.y,
            vp.camera_pos.z,
            fwd.x,
            fwd.y,
            fwd.z,
            0.0,
            rt.width as f32,
            rt.height as f32,
            0.0,
            0.0,
        ];
        p.inv_view_proj = cb::mat(&view_proj.inverse());
        p.view_proj = cb::mat(&view_proj);
        p.prev_view_proj = cb::mat(&prev);
        self.push_cb(&p)
    }

    /// One fullscreen pass into `target`: sources bound to t0..t4.
    fn post_pass(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        program: &Arc<Program>,
        target: &View,
        format: wgpu::TextureFormat,
        cbr: UniformRef,
        srcs: [Option<&View>; 5],
    ) {
        let mut key = PipelineKey::new(program, VertexKind::None, Some(format), None);
        key.cull = None;
        let pipeline = self.pipeline(program, &key);
        let mut binds = Binds::default().cb(3, cbr).sam(2, &self.samplers.ui.clone());
        for (reg, s) in srcs.iter().enumerate() {
            if let Some(v) = s {
                binds = binds.tex(reg as u32, v);
            }
        }
        let (bind_group, offsets) = self.bind(program, &binds);
        let draw = Prepared {
            pipeline,
            bind_group,
            offsets,
            vbs: vec![],
            ib: None,
            count: 3,
            first: 0,
            instances: 0..1,
            scissor: None,
        };
        let timing = self.pass_timing("GPU.PostProcess");
        let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(&program.name),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            timestamp_writes: timestamp_writes(&timing),
            ..Default::default()
        });
        replay(&mut p, std::slice::from_ref(&draw));
    }

    /// Separable blur `a` -> `b` -> `a`, `iterations` times.
    #[allow(clippy::too_many_arguments)]
    fn post_blur(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        vp: &ViewParams<'_>,
        rt: &RenderTarget,
        a: &View,
        b: &View,
        size: (u32, u32),
        iterations: usize,
        flags: (bool, bool, bool),
    ) {
        let program = self.programs.blur.clone();
        let depth = rt.depth_view.clone();
        let (tx, ty) = (1.0 / size.0.max(1) as f32, 1.0 / size.1.max(1) as f32);
        for _ in 0..iterations {
            let c = self.post_params(vp, rt, flags, tx, ty, 1.0, 0.0);
            self.post_pass(enc, &program, b, HDR_FORMAT, c, [Some(a), None, Some(&depth), None, None]);
            let c = self.post_params(vp, rt, flags, tx, ty, 0.0, 1.0);
            self.post_pass(enc, &program, a, HDR_FORMAT, c, [Some(b), None, Some(&depth), None, None]);
        }
    }

    /// HDR image effects: ambient occlusion, depth of field, bloom, then the composite (tonemap, grading,
    /// vignette, motion blur, ...) into the target.
    fn run_post_process(&mut self, enc: &mut wgpu::CommandEncoder, vp: &ViewParams<'_>, rt: &RenderTarget, hdr: &View) {
        let device = self.gpu.device.clone();
        self.post_time += 1.0 / 60.0;
        let depth = rt.depth_view.clone();
        let half = (rt.width / 2, rt.height / 2);
        let texel = (1.0 / rt.width as f32, 1.0 / rt.height as f32);
        // Ambient occlusion (half resolution, blurred).
        let ao = vp.post.ssao.then(|| {
            let a = ensure_post(&device, &mut self.post.ao_a, half.0, half.1);
            let b = ensure_post(&device, &mut self.post.ao_b, half.0, half.1);
            let c = self.post_params(vp, rt, (false, false, false), 0.0, 0.0, 0.0, 0.0);
            let program = self.programs.ssao.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [None, None, Some(&depth), None, None]);
            self.post_blur(enc, vp, rt, &a, &b, half, 1, (false, false, false));
            a
        });
        // Depth of field: a blurred half-resolution copy of the image.
        let dof = vp.post.dof.then(|| {
            let a = ensure_post(&device, &mut self.post.dof_a, half.0, half.1);
            let b = ensure_post(&device, &mut self.post.dof_b, half.0, half.1);
            let flags = (false, ao.is_some(), false);
            let c = self.post_params(vp, rt, flags, texel.0, texel.1, 0.0, 0.0);
            let program = self.programs.blur.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [Some(hdr), None, Some(&depth), None, None]); // downsample
            self.post_blur(enc, vp, rt, &a, &b, half, 3, flags);
            a
        });
        let bloom = vp.post.bloom.then(|| {
            let a = ensure_post(&device, &mut self.post.bloom_a, half.0, half.1);
            let b = ensure_post(&device, &mut self.post.bloom_b, half.0, half.1);
            let flags = (false, ao.is_some(), dof.is_some());
            let c = self.post_params(vp, rt, flags, texel.0, texel.1, 0.0, 0.0);
            let program = self.programs.bright.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [Some(hdr), None, Some(&depth), None, None]);
            self.post_blur(enc, vp, rt, &a, &b, half, 2, flags);
            a
        });
        let c = self.post_params(vp, rt, (bloom.is_some(), ao.is_some(), dof.is_some()), 0.0, 0.0, 0.0, 0.0);
        let program = self.programs.composite.clone();
        let target = rt.srgb_view.clone();
        self.post_pass(
            enc,
            &program,
            &target,
            COLOR_SRGB,
            c,
            [Some(hdr), bloom.as_ref(), Some(&depth), ao.as_ref(), dof.as_ref()],
        );
    }

    // ------------------------------------------------------------------ UI

    /// Draws UI geometry (pixel coordinates) on top of `rt` (linear colours, sRGB target).
    pub fn draw_ui(&mut self, data: &UiDrawData, rt: &RenderTarget) {
        let target = rt.srgb_view.clone();
        self.draw_ui_into(data, &target, COLOR_SRGB, rt.width, rt.height, true);
        self.capture.publish();
    }

    /// Draws UI geometry with gamma-space colours into the back buffer (the editor's interface).
    pub fn draw_ui_gamma(&mut self, data: &UiDrawData) {
        let (target, w, h) = (self.backbuffer.unorm_view.clone(), self.backbuffer.width, self.backbuffer.height);
        // The editor's interface is not part of a captured frame.
        let capturing = std::mem::replace(&mut self.capture.capturing, false);
        self.draw_ui_into(data, &target, COLOR_FORMAT, w, h, true);
        self.capture.capturing = capturing;
    }

    fn draw_ui_into(
        &mut self,
        data: &UiDrawData,
        target: &View,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        count_stats: bool,
    ) {
        if data.vertices.is_empty() {
            return;
        }
        let _p = zengine_platform::profile!("Render.UI");
        let cpu_start = std::time::Instant::now();
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui") });
        let screen = [data.width.max(1) as f32, data.height.max(1) as f32, 0.0, 0.0];
        let screen_ref = self.uniforms.push(&self.gpu.device, bytemuck::cast_slice(&screen), 0);
        let stream = self.push_stream(bytemuck::cast_slice(&data.vertices));
        let program = self.programs.ui.clone();
        let mut key = PipelineKey::new(&program, VertexKind::Ui, Some(format), None);
        key.cull = None;
        key.blend = Blend::Alpha;
        let pipeline = self.pipeline(&program, &key);
        let (sx, sy) = (width as f32 / data.width.max(1) as f32, height as f32 / data.height.max(1) as f32);
        let mut draws = Vec::new();
        for b in &data.batches {
            let view = match (&b.view, &b.texture) {
                (Some(v), _) => v.clone(),
                (None, Some(t)) => self.gpu_texture(t).map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone()),
                _ => self.fallbacks.white.clone(),
            };
            if count_stats
                && !self.capture.record(|| {
                    let name = b.texture.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
                    let (t, v) = (b.count as i32 / 3, b.count as i32);
                    FrameEvent::new("UI", &name, "UI quads", "", "UI", "Alpha blend", "Off", "No cull", t, v)
                })
            {
                continue;
            }
            let scissor = match b.clip {
                Some(c) => {
                    let x0 = ((c[0] * sx).floor().max(0.0) as u32).min(width);
                    let y0 = ((c[1] * sy).floor().max(0.0) as u32).min(height);
                    let x1 = ((c[2] * sx).ceil().max(0.0) as u32).min(width);
                    let y1 = ((c[3] * sy).ceil().max(0.0) as u32).min(height);
                    if x1 <= x0 || y1 <= y0 {
                        continue;
                    }
                    Some([x0, y0, x1 - x0, y1 - y0])
                }
                None => Some([0, 0, width, height]),
            };
            let (bind_group, offsets) = self
                .bind(&program, &Binds::default().cb(3, screen_ref).tex(0, &view).sam(2, &self.samplers.ui.clone()));
            draws.push(Prepared {
                pipeline: pipeline.clone(),
                bind_group,
                offsets,
                vbs: vec![stream.clone()],
                ib: None,
                count: b.count,
                first: b.first,
                instances: 0..1,
                scissor,
            });
            if count_stats {
                self.stats.draw_calls += 1;
            }
        }
        {
            let timing = self.pass_timing("GPU.UI");
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                timestamp_writes: timestamp_writes(&timing),
                ..Default::default()
            });
            replay(&mut pass, &draws);
        }
        cpu_track("CPU.UI", cpu_start);
        self.submit(enc);
    }

    /// GPU memory of render targets, shadow maps and streamed data in megabytes (approximate).
    pub fn gpu_memory_mb(&self) -> f64 {
        let shadows = self.shadow.as_ref().map_or(0, |_| (SHADOW_SIZE * SHADOW_SIZE * 4) as usize * SHADOW_CASCADES)
            + self
                .local_shadow
                .as_ref()
                .map_or(0, |_| (LOCAL_SHADOW_SIZE * LOCAL_SHADOW_SIZE * 4) as usize * LOCAL_SHADOW_SLICES);
        (shadows + self.uniforms.capacity() + self.streams.capacity()) as f64 / (1024.0 * 1024.0)
    }

    /// Drops cached pipelines and bind groups (after shader changes).
    pub fn reload_shaders(&mut self) {
        self.pipelines.clear();
        self.bind_groups.clear();
        self.custom.clear();
        self.shaders.clear();
        self.compute.clear();
    }

    /// Logs a failure of the built-in shader compile (used by callers that want to continue without a renderer).
    pub fn report(e: &str) {
        log_error!("Renderer: {e}");
    }
}
