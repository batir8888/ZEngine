//! Forward renderer: shadows (directional cascades, spot and point lights), sky, opaque and transparent meshes
//! with the built-in physically based material, particles, debug lines and UI.
//!
//! Port of the C++ `Renderer` (Direct3D 11) to wgpu. Draws of a pass are prepared first (pipeline, bind group,
//! buffers) and then recorded into the pass.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::Zeroable;
use smallvec::{SmallVec, smallvec};
use zengine_assets::{AssetDatabase, Material, Mesh, Texture};
use zengine_core::{FastMap, FastSet, Json, ObjectId, log_error, log_info, log_warn};
use zengine_math::{Aabb, AabbSoa, Color, DEG2RAD, Frustum, Mat4, Vec3, clamp, lerp};
use zengine_scene::Scene;
use zengine_scene::components::{
    Light, MeshRenderer, ParticleSystem, PostSettings, SkinnedMeshRenderer, SpriteRenderer, Terrain, TilemapRenderer,
};

use crate::capture::{Capture, FrameEvent, GpuTimers, cpu_track};
use crate::cb::{self, FrameCb, InstanceData, LineVertex, MaterialCb, ObjectCb, SpriteLitVertex, SpriteVertex};
use crate::custom::{self, CustomProgram};
use crate::dxc::{SAMPLER_BASE, SRV_BASE, Stage, UAV_BASE};
use crate::gpu::{Gpu, GraphicsApi};
use crate::program::{
    BindKind, Blend, DepthMode, LayoutOverrides, PipelineCache, PipelineKey, Program, VertexKind, build_stage,
};
use crate::resources::{self, Cache, Fallbacks, GpuMesh, GpuTexture, SamplerRef, Samplers, View};
use crate::shader::ShaderAsset;
use crate::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use crate::shaders::ShaderLibrary;
use crate::target::{COLOR_FORMAT, COLOR_SRGB, DEPTH_FORMAT, ExposureHistory, GiHistory, RenderTarget};
use crate::uniforms::{Arena, UniformRef};

mod backend;
#[cfg(windows)]
mod d3d12_state;
mod draw_list;
mod dynamic_gi;
mod effects;
mod environment;
mod gi;
mod instance_cull;
mod light_clusters;
mod lightmaps;
mod lights2d;
pub(crate) mod occlusion;
mod probes;
mod streaming;
mod vt;
pub use backend::{OWN_BACKEND_VAR, Renderer};
use draw_list::{DrawKind, DrawList, InstanceRange};
use lights2d::{LitBatch, lit_vertex, push_lit, world_axis};
use streaming::{StreamHint, Streaming};
pub use streaming::{StreamingStats, TextureStreaming};
pub use vt::VirtualTextureStats;
use vt::VirtualTexturing;

pub const SHADOW_SIZE: u32 = 2048;
pub const SHADOW_CASCADES: usize = 4;
pub const LOCAL_SHADOW_SIZE: u32 = 1024;
pub const LOCAL_SHADOW_SLICES: usize = cb::LOCAL_SHADOW_SLICES;
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Depth bias of shadow casters: constant, and slope x 1000.
const SHADOW_BIAS: i32 = 1500;
const SHADOW_SLOPE_BIAS_MILLI: i32 = 2000;
/// Depth comparisons of a shader pass's ZTest codes (see `ShaderPass::ztest`).
const ZTEST_COMPARE: [wgpu::CompareFunction; 8] = [
    wgpu::CompareFunction::LessEqual,
    wgpu::CompareFunction::Always,
    wgpu::CompareFunction::Less,
    wgpu::CompareFunction::Greater,
    wgpu::CompareFunction::GreaterEqual,
    wgpu::CompareFunction::Equal,
    wgpu::CompareFunction::NotEqual,
    wgpu::CompareFunction::Never,
];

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
    /// FXAA over the finished image (gizmos and lines included): the editor's Scene view.
    pub fxaa: bool,
    /// Editor scene visibility: objects not drawn.
    pub hidden: Option<&'a FastSet<ObjectId>>,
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
    /// The out-of-the-box lighting of a 3D camera (the project's Automatic lighting setting).
    pub auto_lighting: bool,
    /// Who this view is, for its own real-time light probes around the camera (a few views get them); 0: it reads those
    /// of another view and moves nothing, as reflection captures do.
    pub gi_view: u64,
    /// Project sorting layers after "Default" (sprites), and the transparency sort mode of 2D objects:
    /// 0 default (depth along the view), 1 perspective (distance), 2 orthographic, 3 custom axis.
    pub sorting_layers: Vec<String>,
    pub transparency_sort_mode: i32,
    pub transparency_sort_axis: Vec3,
    /// Camera clear flags: keep the target's colour (Depth Only, Don't Clear: no sky, post-processing starts from
    /// that image) and its depth (Don't Clear).
    pub keep_color: bool,
    pub keep_depth: bool,
    /// The part of the target drawn into (x, y, width, height in pixels from the top left; None: all of it).
    pub viewport: Option<[u32; 4]>,
    /// Motion blur history: a camera's id when several cameras draw into one target (0: the target's own).
    pub history: u64,
    /// Only objects with all of these static flags are drawn (0: every object); baked reflection probes.
    pub static_flags: i32,
    /// Occlusion culling on the GPU: objects hidden behind what the view draws are not drawn ([`occlusion`]).
    pub occlusion_culling: bool,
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
            auto_lighting: false,
            gi_view: 0,
            sorting_layers: Vec::new(),
            transparency_sort_mode: 0,
            transparency_sort_axis: Vec3::UP,
            keep_color: false,
            keep_depth: false,
            fxaa: false,
            viewport: None,
            history: 0,
            static_flags: 0,
            occlusion_culling: true,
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
    /// Shadow map passes drawn (local shadows kept from an earlier frame are not drawn again).
    pub shadow_passes: i32,
}

impl std::ops::AddAssign for RendererStats {
    /// Totals of several views (cameras) of one frame.
    fn add_assign(&mut self, o: RendererStats) {
        self.draw_calls += o.draw_calls;
        self.triangles += o.triangles;
        self.objects += o.objects;
        self.lights = self.lights.max(o.lights);
        self.culled += o.culled;
        self.shadow_passes += o.shadow_passes;
    }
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

/// Textures one UI draw can sample (`uiTex0..7` of the UI shader).
const UI_TEXTURE_SLOTS: usize = 8;
/// Texture slot of untextured UI geometry: the shader skips sampling.
const UI_SOLID: u32 = 255;
/// Flag of a texture slot: the shader encodes what it samples ([`View::decoded`]).
const UI_ENCODE: u32 = 256;

/// A [`UiVertex`] as the UI shader reads it: with the clip rectangle (target pixels: x0, y0, x1, y1) and the
/// texture slot of its batch, so batches with different textures and clips share a draw.
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct UiGpuVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub clip: [f32; 4],
    pub slot: u32,
}

/// Consecutive UI batches merged into one draw: vertices `first..first + count` of the batched stream.
pub struct UiDraw<V> {
    pub first: u32,
    pub count: u32,
    /// The draw's textures, by slot (`uiTex0..7`).
    pub views: Vec<V>,
    /// Ids of `views`.
    ids: Vec<u64>,
    /// The batches it covers, those [`ui_clip`] skips included.
    pub batches: std::ops::Range<usize>,
}

/// The clip rectangle of a UI batch in target pixels (`width` x `height`), `None` for a batch that draws nothing
/// (empty, outside the vertices or clipped away).
fn ui_clip(data: &UiDrawData, b: &UiBatch, width: u32, height: u32) -> Option<[u32; 4]> {
    let end = (b.first as usize).saturating_add(b.count as usize);
    if b.count == 0 || end > data.vertices.len() {
        return None;
    }
    let (sx, sy) = (width as f32 / data.width.max(1) as f32, height as f32 / data.height.max(1) as f32);
    let rect = match b.clip {
        Some(c) => [
            ((c[0] * sx).floor().max(0.0) as u32).min(width),
            ((c[1] * sy).floor().max(0.0) as u32).min(height),
            ((c[2] * sx).ceil().max(0.0) as u32).min(width),
            ((c[3] * sy).ceil().max(0.0) as u32).min(height),
        ],
        None => [0, 0, width, height],
    };
    (rect[2] > rect[0] && rect[3] > rect[1]).then_some(rect)
}

/// The pipeline key of the UI pass (program `program`) on a `format` target: alpha blending, no culling. The
/// engine's own backends take the same key (the D3D12 mirror test of the UI pass).
pub fn ui_pipeline_key(program: u64, format: wgpu::TextureFormat) -> PipelineKey {
    let mut key = PipelineKey::with_id(program, VertexKind::Ui, Some(format), None);
    key.cull = None;
    key.blend = Blend::Alpha;
    key
}

/// Merges consecutive UI batches into as few draws as the texture slots allow (painter's order is kept): a batch's
/// texture and clip rectangle travel with its vertices instead of splitting the draw. The vertices go to `verts`
/// (cleared first). `view_of` gives a batch's texture: the view, its id and whether it reads decoded
/// ([`View::decoded`]), which a target that is not sRGB (`srgb_target`) gets encoded. Backend-neutral: the
/// renderer passes its views, other backends (tests of `d3d12`) their own.
pub fn merge_ui_batches<V>(
    data: &UiDrawData,
    width: u32,
    height: u32,
    srgb_target: bool,
    mut view_of: impl FnMut(&UiBatch) -> Option<(V, u64, bool)>,
    verts: &mut Vec<UiGpuVertex>,
) -> Vec<UiDraw<V>> {
    verts.clear();
    let mut merged: Vec<UiDraw<V>> = Vec::new();
    for (i, b) in data.batches.iter().enumerate() {
        let Some([x0, y0, x1, y1]) = ui_clip(data, b, width, height) else { continue };
        let view = view_of(b);
        let encode = !srgb_target && view.as_ref().is_some_and(|v| v.2);
        let fits = |d: &UiDraw<V>| view.as_ref().is_none_or(|v| d.ids.len() < UI_TEXTURE_SLOTS || d.ids.contains(&v.1));
        if !merged.last().is_some_and(fits) {
            let first = verts.len() as u32;
            merged.push(UiDraw { first, count: 0, views: Vec::new(), ids: Vec::new(), batches: i..i });
        }
        let d = merged.last_mut().expect("draw");
        let slot = match view {
            Some((v, id, _)) => match d.ids.iter().position(|x| *x == id) {
                Some(i) => i as u32,
                None => {
                    d.views.push(v);
                    d.ids.push(id);
                    d.ids.len() as u32 - 1
                }
            },
            None => UI_SOLID,
        } | if encode { UI_ENCODE } else { 0 };
        d.count += b.count;
        d.batches.end = i + 1;
        let clip = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
        verts.extend(data.vertices[b.first as usize..][..b.count as usize].iter().map(|v| UiGpuVertex {
            pos: v.pos,
            uv: v.uv,
            color: v.color,
            clip,
            slot,
        }));
    }
    merged
}

/// The built-in programs.
struct Programs {
    mesh: Arc<Program>,
    mesh_inst: Arc<Program>,
    skinned: Arc<Program>,
    /// The mesh programs writing the g-buffer too (screen-space reflections).
    mesh_g: Arc<Program>,
    mesh_inst_g: Arc<Program>,
    skinned_g: Arc<Program>,
    /// Lightmapped static meshes (lightmap UVs as a second stream), without and with the g-buffer.
    mesh_lm: Arc<Program>,
    mesh_lm_g: Arc<Program>,
    shadow_inst: Arc<Program>,
    shadow_skinned: Arc<Program>,
    shadow_cutout_inst: Arc<Program>,
    shadow_cutout_skinned: Arc<Program>,
    sky: Arc<Program>,
    line: Arc<Program>,
    particle: Arc<Program>,
    particle_billboard: Arc<Program>,
    /// Sprites and tiles lit by 2D lights.
    sprite: Arc<Program>,
    ui: Arc<Program>,
    bright: Arc<Program>,
    blur: Arc<Program>,
    ssao: Arc<Program>,
    exposure: Arc<Program>,
    composite: Arc<Program>,
    copy: Arc<Program>,
    encode: Arc<Program>,
    decode: Arc<Program>,
    ssr: Arc<Program>,
    /// The mesh programs writing the targets of screen-space global illumination too, and its passes.
    mesh_gi: Arc<Program>,
    mesh_inst_gi: Arc<Program>,
    skinned_gi: Arc<Program>,
    mesh_lm_gi: Arc<Program>,
    gi_depth: Arc<Program>,
    gi_trace: Arc<Program>,
    gi_temporal: Arc<Program>,
    gi_spatial: Arc<Program>,
    gi_resolve: Arc<Program>,
    /// AMD FSR 1: upscaling and sharpening.
    easu: Arc<Program>,
    rcas: Arc<Program>,
    fxaa: Arc<Program>,
}

/// The target of a render texture (a [`Texture`] with `render_target` set) and its view for sampling.
struct RenderTexture {
    asset: std::sync::Weak<Texture>,
    /// Taken while a camera draws into it.
    target: Option<RenderTarget>,
    gpu: Arc<GpuTexture>,
}

/// What the draws of a material with its own shader share in a frame (see `Renderer::custom_material`).
struct CustomMaterial {
    /// Program and pipeline of each pass drawn, in order: the forward passes in the main pass, the ShadowCaster pass
    /// in shadow maps.
    passes: Vec<(Arc<CustomProgram>, wgpu::RenderPipeline, u32)>,
    /// Property constants without a renderer block.
    props: UniformRef,
    /// Register, view and sampler of each texture property.
    textures: CustomTextures,
    /// GrabPasses: (index into `passes` they come before, texture, for every object).
    grabs: Vec<(usize, String, bool)>,
    /// Whether a pass draws with the lightmap (its draws take the lightmap mesh, UVs and atlas).
    lightmap: bool,
}

/// Register, view and sampler of each texture property of a custom shader.
type CustomTextures = Vec<(u32, View, SamplerRef)>;

/// A custom shader material's frame state for one renderer keyword list (None: the shader cannot be used).
type CustomVariant = (Vec<String>, Option<Arc<CustomMaterial>>);

/// A shadow caster drawn with its shader's ShadowCaster pass: the pass, the object's constants (None: instanced, with
/// other casters of the same pass, mesh and tint), the properties and the textures of its renderer block (None: the
/// material's).
struct CasterDraw {
    material: Arc<CustomMaterial>,
    object: Option<UniformRef>,
    props: UniformRef,
    textures: Option<CustomTextures>,
}

/// What a shadow map binds for a built-in cutout material.
struct CutoutCaster {
    material: UniformRef,
    albedo: View,
    sampler: SamplerRef,
}

/// A SpriteRenderer's sprite reference and its texture.
type SpriteTexture = (String, Option<Arc<Texture>>);

/// Constants, textures (register, view) and sampler of a built-in material.
type MaterialBinds = Arc<(UniformRef, Vec<(u32, View)>, SamplerRef)>;

/// Dynamic offsets of a bind group (its constant buffers, in binding order).
type Offsets = SmallVec<[u32; 8]>;

/// One recorded draw of a pass.
struct Prepared {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    offsets: Offsets,
    vbs: SmallVec<[(wgpu::Buffer, u64); 3]>,
    ib: Option<wgpu::Buffer>,
    count: u32,
    first: u32,
    instances: std::ops::Range<u32>,
    scissor: Option<[u32; 4]>,
    /// Stencil reference value (pipelines with a stencil test).
    stencil: u32,
    /// Draw with these indirect arguments (written by a compute pass) instead of `count` and `instances`.
    indirect: Option<Indirect>,
}

/// Indirect arguments of a draw.
#[derive(Clone)]
struct Indirect {
    args: wgpu::Buffer,
    offset: u64,
    step: Step,
}

/// When a main pass split by occlusion culling makes an indirect draw.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// In its place.
    One,
    /// In both parts of the pass, from this record and from the next.
    Both,
    /// In the second part of the pass.
    Late,
}

impl Indirect {
    fn at_start(args: wgpu::Buffer) -> Self {
        Self { args, offset: 0, step: Step::One }
    }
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
fn replay_sections(
    pass: &mut wgpu::RenderPass<'_>,
    draws: &[Prepared],
    start: usize,
    sections: &[Section],
    timers: &mut GpuTimers,
) {
    let mut at = start;
    for s in sections.iter().filter(|s| s.range.start >= start) {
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

/// Finishes a frame's first command encoder on a thread of its own: wgpu encodes the passes in `finish`, which takes
/// long in frames with many draws, while the main thread goes on preparing the next passes. None on the web, which
/// has no threads.
struct EncoderThread {
    #[cfg(not(target_os = "emscripten"))]
    work: Option<(std::sync::mpsc::Sender<wgpu::CommandEncoder>, std::sync::mpsc::Receiver<wgpu::CommandBuffer>)>,
    /// Encoders out, not yet back.
    pending: usize,
    /// Command buffers to submit before the next ones.
    finished: Vec<wgpu::CommandBuffer>,
}

impl EncoderThread {
    fn new() -> Self {
        Self {
            #[cfg(not(target_os = "emscripten"))]
            work: None,
            pending: 0,
            finished: Vec::new(),
        }
    }

    #[cfg(not(target_os = "emscripten"))]
    fn finish(&mut self, enc: wgpu::CommandEncoder) {
        let (tx, _) = self.work.get_or_insert_with(|| {
            let (send_work, work) = std::sync::mpsc::channel::<wgpu::CommandEncoder>();
            let (send_done, done) = std::sync::mpsc::channel();
            let body = move || {
                for enc in work {
                    if send_done.send(enc.finish()).is_err() {
                        break;
                    }
                }
            };
            std::thread::Builder::new().name("Render encoder".into()).spawn(body).expect("encoder thread");
            (send_work, done)
        });
        tx.send(enc).expect("encoder thread");
        self.pending += 1;
    }

    #[cfg(target_os = "emscripten")]
    fn finish(&mut self, enc: wgpu::CommandEncoder) {
        self.finished.push(enc.finish());
    }

    /// The command buffers encoded so far, in order, waiting for the thread.
    fn take(&mut self) -> Vec<wgpu::CommandBuffer> {
        #[cfg(not(target_os = "emscripten"))]
        if let Some((_, done)) = &self.work {
            for _ in 0..self.pending {
                self.finished.push(done.recv().expect("encoder thread"));
            }
        }
        self.pending = 0;
        std::mem::take(&mut self.finished)
    }
}

/// Fewer shadow draws than this stay on the frame's encoder (handing them over would cost more than it saves).
const ENCODER_THREAD_MIN_DRAWS: usize = 64;

/// Vertex buffer slots whose binding [`replay`] remembers (the draws use at most three).
const REPLAY_SLOTS: usize = 4;

fn replay(pass: &mut wgpu::RenderPass<'_>, draws: &[Prepared]) {
    replay_step(pass, draws, false);
}

/// The second part of a main pass split by occlusion culling: of `draws`, those that the culling decides.
fn replay_late(pass: &mut wgpu::RenderPass<'_>, draws: &[Prepared]) {
    replay_step(pass, draws, true);
}

fn replay_step(pass: &mut wgpu::RenderPass<'_>, draws: &[Prepared], late: bool) {
    let mut stencil = 0;
    // What the pass has bound: wgpu encodes every call, and sorted draws repeat most of them.
    let mut last: Option<&Prepared> = None;
    let mut slots: [Option<(&wgpu::Buffer, u64)>; REPLAY_SLOTS] = [None; REPLAY_SLOTS];
    for d in draws {
        let step = d.indirect.as_ref().map(|i| i.step);
        if if late { !matches!(step, Some(Step::Both | Step::Late)) } else { step == Some(Step::Late) } {
            continue;
        }
        if last.is_none_or(|l| l.pipeline != d.pipeline) {
            pass.set_pipeline(&d.pipeline);
        }
        if d.stencil != stencil {
            pass.set_stencil_reference(d.stencil);
            stencil = d.stencil;
        }
        if last.is_none_or(|l| l.bind_group != d.bind_group || l.offsets != d.offsets) {
            pass.set_bind_group(0, &d.bind_group, &d.offsets);
        }
        for (i, (b, off)) in d.vbs.iter().enumerate() {
            if i >= REPLAY_SLOTS || slots[i] != Some((b, *off)) {
                pass.set_vertex_buffer(i as u32, b.slice(*off..));
                if i < REPLAY_SLOTS {
                    slots[i] = Some((b, *off));
                }
            }
        }
        if let Some([x, y, w, h]) = d.scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        match &d.ib {
            Some(ib) => {
                if last.is_none_or(|l| l.ib.as_ref() != Some(ib)) {
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                }
                match &d.indirect {
                    Some(i) => pass
                        .draw_indexed_indirect(&i.args, i.offset + if late && i.step == Step::Both { 20 } else { 0 }),
                    None => pass.draw_indexed(0..d.count, 0, d.instances.clone()),
                }
            }
            None => pass.draw(d.first..d.first + d.count, d.instances.clone()),
        }
        last = Some(d);
    }
}

/// Renderable object of a scene, kept across frames ([`DrawList`]) and shared by the shadow passes and the main pass.
struct DrawRec {
    go: ObjectId,
    kind: DrawKind,
    /// The object's layer (culling masks) and transform slot.
    layer: i32,
    slot: u32,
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
    /// Skinned: the bone objects (0: missing reference), from the renderer's `bones`.
    bones: Vec<ObjectId>,
    /// Skinned: this frame's bone palette (bind pose * bone world), shared by every pass.
    skin: Option<UniformRef>,
    /// A chunk of an instance batch: its instances, drawn with their matrices instead of `world`.
    instances: Option<InstanceRange>,
}

/// A slice of the local shadow map: the light drawn into it and what it was drawn from (0: nothing to reuse).
#[derive(Clone, Copy, Default, PartialEq)]
struct LocalSlice {
    light: Option<ObjectId>,
    signature: u64,
}

#[derive(Clone)]
struct LightInfo {
    /// The component (None: the default light of a view without scene lighting).
    id: Option<ObjectId>,
    pos: Vec3,
    dir: Vec3,
    color: Color,
    range: f32,
    cos_half: f32,
    /// Cosine of half the angle at full strength; the falloff by the inverse square of the distance.
    cos_inner: f32,
    inverse_square: bool,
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
    /// Soft shadows: radius (point, spot) or tan of half the angular diameter (directional); 0 hard.
    soft: f32,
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

/// `f` as an unsigned key in the order of `f32::total_cmp`.
fn order_bits(f: f32) -> u32 {
    let b = f.to_bits();
    if b >> 31 == 1 { !b } else { b | 0x8000_0000 }
}

/// Ranks of a few distinct values (pointers, ids) in ascending order, for packed sort keys.
struct Ranks(Vec<u64>);

impl Ranks {
    fn new(values: impl Iterator<Item = u64>) -> Ranks {
        let mut v: Vec<u64> = Vec::new();
        for x in values {
            if v.last() != Some(&x) {
                v.push(x); // runs of equal values are common (list order follows the scene)
            }
        }
        v.sort_unstable();
        v.dedup();
        Ranks(v)
    }
    fn fits(&self, bits: u32) -> bool {
        self.0.len() < 1 << bits
    }
    fn of(&self, x: u64) -> u64 {
        self.0.binary_search(&x).unwrap_or(0) as u64
    }
}

/// Reorders `items` by sorted `keys` whose low 32 bits are positions in `items`.
fn permute<T>(items: &mut Vec<T>, keys: &[u128]) {
    let mut old: Vec<Option<T>> = std::mem::take(items).into_iter().map(Some).collect();
    items.extend(keys.iter().map(|&k| old[k as u32 as usize].take().expect("each position once")));
}

fn clamp_point(c: Vec3, b: &Aabb) -> Vec3 {
    Vec3::new(c.x.clamp(b.min.x, b.max.x), c.y.clamp(b.min.y, b.max.y), c.z.clamp(b.min.z, b.max.z))
}

/// Shader `_Time` at `t` seconds: t / 20, t, 2t, 3t.
fn time_params(t: f32) -> [f32; 4] {
    [t / 20.0, t, t * 2.0, t * 3.0]
}

/// Bound resources of a draw: register -> resource.
#[derive(Default)]
struct Binds {
    cbs: SmallVec<[(u32, UniformRef); 6]>,
    textures: SmallVec<[(u32, View); 10]>,
    samplers: SmallVec<[(u32, SamplerRef); 6]>,
    /// Storage buffers by binding (t / u registers already mapped): (binding, stable id, buffer).
    storage: SmallVec<[(u32, u64, wgpu::Buffer); 2]>,
}

/// A cached bind group: its full key (program and resource ids) and the last submission that used it.
struct BindEntry {
    key: Box<[u64]>,
    group: wgpu::BindGroup,
    used: u64,
}

/// Bind groups kept at most; past it, those unused for a few submissions are dropped.
const BIND_GROUPS_MAX: usize = 8192;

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

/// The renderer on wgpu ([`Renderer`] with the wgpu backend).
pub(crate) struct WgpuState {
    gpu: Arc<Gpu>,
    programs: Programs,
    pipelines: PipelineCache,
    uniforms: Arena,
    /// Zero blocks in `uniforms` by size, for constant buffers a draw leaves unbound (until the arena resets): one
    /// for all of them rather than one per draw, as the 64 KiB light rows of a view without lights would be.
    zero_cbs: Vec<(usize, UniformRef)>,
    streams: Arena,
    /// Bind groups by the hash of their key.
    bind_groups: FastMap<u64, BindEntry>,
    /// Submissions so far (bind group ages).
    submits: u64,
    meshes: Cache<Mesh, GpuMesh>,
    textures: Cache<Texture, GpuTexture>,
    /// Mipmap streaming of textures imported with Streaming Mipmaps.
    streaming: Streaming,
    /// Virtual textures of `[VirtualTexture]` shader properties.
    vt: VirtualTexturing,
    samplers: Samplers,
    fallbacks: Fallbacks,
    shadow: Option<ShadowMap>,
    local_shadow: Option<ShadowMap>,
    /// Per view (`ViewParams::gi_view`): the lights with shadow slices, who keep them against slightly better ones.
    shadow_holders: FastMap<u64, FastSet<ObjectId>>,
    /// What each slice of `local_shadow` holds, so that unchanged shadows are not drawn again.
    local_slices: [LocalSlice; LOCAL_SHADOW_SLICES],
    light_grid: light_clusters::LightGrid,
    light_cells: Option<light_clusters::GrowingBuffer>,
    lines_depth: Vec<LineVertex>,
    lines_overlay: Vec<LineVertex>,
    stash_depth: Vec<LineVertex>,
    stash_overlay: Vec<LineVertex>,
    stats: RendererStats,
    /// The renderers of the scene being drawn, kept across frames, and of a few other scenes drawn lately.
    draws: DrawList,
    other_draws: Vec<DrawList>,
    gathers: u64,
    /// This view's draws: slots of `draws`, in object order.
    frame_draws: Vec<usize>,
    /// Scratch: per slot of `draws`, the result of the last frustum cull.
    cull_visible: Vec<bool>,
    backbuffer: RenderTarget,
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    post: PostTargets,
    post_time: f32,
    shaders: ShaderLibrary,
    custom: HashMap<String, Option<Arc<CustomProgram>>>,
    /// This frame's custom shader materials: (material, shader, shadow caster pass, instanced, lightmapped) -> per
    /// renderer keyword list.
    custom_frame: FastMap<(usize, usize, bool, bool, bool), Vec<CustomVariant>>,
    encoder_thread: EncoderThread,
    instance_cull: instance_cull::InstanceCull,
    /// Draws of this frame's shadow passes so far.
    shadow_draw_count: usize,
    /// This view's shadow casters with a ShadowCaster pass, by draw, and the draws whose shader casts no shadows.
    casters: FastMap<usize, CasterDraw>,
    /// The view's built-in cutout materials that cast shadows, by material.
    cutouts: FastMap<usize, CutoutCaster>,
    no_shadow: FastSet<usize>,
    /// The view's shadow casters with double-sided materials: their back faces cast too.
    two_sided: FastSet<usize>,
    /// The view's time (shader `_Time`), for the shadow passes.
    view_time: f32,
    shader_errors: HashMap<String, String>,
    pub(crate) compute: HashMap<String, crate::compute::ComputeState>,
    pub(crate) compute_buffers: HashMap<i32, crate::compute::ComputeBuffer>,
    pub(crate) next_compute_buffer: i32,
    /// Ray tracing acceleration structures of scripts, bottom level structures by mesh.
    pub(crate) rtas: HashMap<i32, crate::raytracing::Rtas>,
    pub(crate) next_rtas: i32,
    pub(crate) blas: HashMap<usize, crate::raytracing::BlasEntry>,
    /// Storage buffers of draws without one bound.
    fallback_storage: wgpu::Buffer,
    /// Visual effects: their programs by asset version and their particle buffers by component.
    effect_programs: HashMap<String, Option<Arc<effects::EffectPrograms>>>,
    effects: FastMap<ObjectId, effects::EffectState>,
    lod: crate::sprites::LodState,
    tilemaps: crate::tilemaps::TilemapCaches,
    capture: Capture,
    timers: GpuTimers,
    /// Scratch: the batched UI vertex stream.
    ui_vertices: Vec<UiGpuVertex>,
    /// Scratch: the sprite pass's vertices.
    sprite_verts: Vec<SpriteVertex>,
    /// The particles of one system, reused from frame to frame.
    particle_instances: Vec<cb::ParticleInstance>,
    /// Sprite textures by SpriteRenderer component: (asset resolve epoch, component -> (reference, texture)).
    sprite_textures: (u64, FastMap<ObjectId, SpriteTexture>),
    /// Scratch: a bone palette.
    palette: Vec<[f32; 16]>,
    /// Scratch: the prepared draws of the main pass and of a shadow pass.
    main_draws: Vec<Prepared>,
    /// Visual effect sorts of the view being drawn, run before its main pass: (pipeline, bind group, offsets,
    /// workgroups).
    pub(crate) vfx_sorts: Vec<(wgpu::ComputePipeline, wgpu::BindGroup, Vec<u32>, u32)>,
    /// The depth of the last view that drew particles (its depth view, view-projection, size): Collide with Depth
    /// Buffer reads it in the next simulation.
    pub(crate) vfx_depth: Option<(View, Mat4, u32, u32)>,
    /// The device runs on OpenGL (the fallback API: no shadows).
    opengl: bool,
    /// Upscaling: the low resolution target views are drawn into, and the full resolution one between EASU and
    /// RCAS.
    low_res: Option<RenderTarget>,
    fsr_mid: Option<RenderTarget>,
    /// The image FXAA reads (the target is its output).
    fxaa_src: Option<RenderTarget>,
    /// Where gamma-space UI is blended on OpenGL (see [`Renderer::draw_ui_gamma_layer`]).
    gamma_ui: Option<PostTarget>,
    /// GrabPass textures by name: (texture, sampled view, format, width, height).
    grab_textures: HashMap<String, (wgpu::Texture, View, wgpu::TextureFormat, u32, u32)>,
    /// The main target of the view being drawn (format, width, height): what grabs copy.
    grab_target: (wgpu::TextureFormat, u32, u32),
    /// This view's grabs (index of the main pass draw they come before, texture) and the named ones done.
    grab_points: Vec<(usize, String)>,
    grabbed: Vec<String>,
    shadow_draws: Vec<Prepared>,
    /// Scratch of a shadow pass: instanced and skinned casters, instanced casters by mesh, instance data.
    shadow_batch: Vec<usize>,
    shadow_skinned: Vec<usize>,
    shadow_keyed: Vec<((u64, bool), usize)>,
    shadow_instances: Vec<InstanceData>,
    /// Render textures by the address of their texture asset.
    render_textures: FastMap<usize, RenderTexture>,
    /// The render texture a camera is drawing into (it samples as `black_texture` meanwhile).
    drawing_into: usize,
    black_texture: Arc<Texture>,
    /// Scratch target of cameras that draw into a part of their target.
    viewport_rt: Option<RenderTarget>,
    /// Last frame's camera of each view with a history id (motion blur).
    history: FastMap<u64, Mat4>,
    /// The main pass of the view being drawn writes the g-buffer (screen-space reflections on).
    gbuffer_pass: bool,
    /// With the targets of screen-space global illumination as well.
    gi_pass: bool,
    /// Reflection probes: the cube array, per probe component its cubemap, the scratch face target, whether a
    /// probe face is being drawn, views drawn (slot ages) and Bake Reflection Probes requests.
    probe_array: Option<probes::ProbeArray>,
    probe_states: FastMap<ObjectId, probes::ProbeState>,
    probe_rt: Option<RenderTarget>,
    in_probe: bool,
    probe_frames: u64,
    probe_bake: u64,
    /// The uploaded light probe grid of baked lighting.
    gi: Option<gi::GiVolume>,
    auto_sky: Option<environment::AutoSky>,
    dynamic_gi: dynamic_gi::DynamicGi,
    /// Shadow maps of 2D point lights.
    shadow_2d: Option<lights2d::ShadowMap2d>,
    /// The lightmaps of baked lighting.
    lightmaps: lightmaps::LightmapState,
    occlusion: occlusion::Occlusion,
}

/// Resources of a compute dispatch: constant buffers and storage buffers (binding, id, buffer).
pub(crate) struct ComputeBinds {
    pub cbs: Vec<(u32, UniformRef)>,
    pub storage: Vec<(u32, u64, wgpu::Buffer)>,
    /// Acceleration structures by binding (ray queries).
    pub tlas: Vec<(u32, Arc<wgpu::Tlas>)>,
    /// Sampled textures by binding (without one: white).
    pub textures: Vec<(u32, View)>,
}

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The g-buffer of screen-space reflections: octahedral normal, smoothness, reflectance.
const GBUFFER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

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
    gbuffer: Option<PostTarget>,
    ssr: Option<PostTarget>,
    // Screen-space global illumination: the main pass's targets, the traced and filtered results, the corrected image.
    gi_indirect: Option<PostTarget>,
    gi_diffuse: Option<PostTarget>,
    gi_depth: Option<PostTarget>,
    gi_trace: [Option<PostTarget>; 2],
    gi_filter: [Option<PostTarget>; 2],
    gi_resolved: Option<PostTarget>,
}

/// What the passes of screen-space global illumination take from the main pass.
struct GiInputs {
    indirect: View,
    diffuse: View,
    frame: UniformRef,
    probes: Option<[View; 3]>,
}

/// A texture of screen-space global illumination's history.
/// What rays of the screen-space pass bring back at most under automatic lighting, as a multiple of the light the pixel
/// already has from the probes.
const GI_BRIGHTEST: f32 = 4.0;

fn gi_history_texture(device: &wgpu::Device, w: u32, h: u32) -> View {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("global illumination history"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    View::new(tex.create_view(&Default::default()))
}

/// How fast automatic exposure follows the view (1 / seconds).
const EXPOSURE_SPEED: f32 = 1.5;

/// A texture of automatic exposure's state.
fn exposure_texture(device: &wgpu::Device) -> View {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("exposure"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    View::new(tex.create_view(&Default::default()))
}

fn ensure_post(device: &wgpu::Device, slot: &mut Option<PostTarget>, w: u32, h: u32) -> View {
    ensure_target(device, slot, w, h, HDR_FORMAT)
}

fn ensure_target(
    device: &wgpu::Device,
    slot: &mut Option<PostTarget>,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> View {
    let (w, h) = (w.max(1), h.max(1));
    if slot.as_ref().is_none_or(|t| (t.width, t.height) != (w, h)) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("post"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        *slot = Some(PostTarget { view: View::new(tex.create_view(&Default::default())), width: w, height: h });
    }
    slot.as_ref().expect("created").view.clone()
}

/// The entry points of the built-in programs, compiled from [`ZENGINE_LIBRARY`] + [`BUILTIN_SHADERS`] without
/// defines when a renderer is created (and precompiled by builds).
pub const BUILTIN_STAGES: [(&str, Stage); 37] = [
    ("VSMesh", Stage::Vertex),
    ("VSMeshInst", Stage::Vertex),
    ("VSSkinned", Stage::Vertex),
    ("VSMeshLM", Stage::Vertex),
    ("VSSky", Stage::Vertex),
    ("VSLine", Stage::Vertex),
    ("VSParticle", Stage::Vertex),
    ("VSParticleBillboard", Stage::Vertex),
    ("VSUI", Stage::Vertex),
    ("VSFull", Stage::Vertex),
    ("VSSprite", Stage::Vertex),
    ("PSMesh", Stage::Fragment),
    ("PSMeshG", Stage::Fragment),
    ("PSMeshGI", Stage::Fragment),
    ("PSShadowCutout", Stage::Fragment),
    ("PSSky", Stage::Fragment),
    ("PSLine", Stage::Fragment),
    ("PSParticle", Stage::Fragment),
    ("PSUI", Stage::Fragment),
    ("PSBright", Stage::Fragment),
    ("PSBlur", Stage::Fragment),
    ("PSSsao", Stage::Fragment),
    ("PSExposure", Stage::Fragment),
    ("PSComposite", Stage::Fragment),
    ("PSCopy", Stage::Fragment),
    ("PSEncode", Stage::Fragment),
    ("PSDecode", Stage::Fragment),
    ("PSSsr", Stage::Fragment),
    ("PSGiDepth", Stage::Fragment),
    ("PSGiTrace", Stage::Fragment),
    ("PSGiTemporal", Stage::Fragment),
    ("PSGiSpatial", Stage::Fragment),
    ("PSGiResolve", Stage::Fragment),
    ("PSSprite", Stage::Fragment),
    ("PSEasu", Stage::Fragment),
    ("PSRcas", Stage::Fragment),
    ("PSFxaa", Stage::Fragment),
];

/// The compute kernels of GPU culling ([`occlusion`], [`instance_cull`]): HLSL sources and their entry points,
/// compiled without defines when first used (and precompiled by builds).
pub fn culling_kernels() -> [(String, &'static str); 7] {
    let test = include_str!("../shaders/occlusion_test.hlsl");
    let hi_z = include_str!("../shaders/hi_z.hlsl");
    let cull = include_str!("../shaders/instance_cull.hlsl");
    let items = format!("{test}\n{}", include_str!("../shaders/occlusion_items.hlsl"));
    let instances = format!("{test}\n{}", include_str!("../shaders/occlusion_instances.hlsl"));
    [
        (hi_z.to_owned(), "CSHiZFromDepth"),
        (hi_z.to_owned(), "CSHiZDownsample"),
        (cull.to_owned(), "CSInstanceCull"),
        (items.clone(), "CSOcclusionItemsEarly"),
        (items, "CSOcclusionItemsLate"),
        (instances.clone(), "CSOcclusionBatchEarly"),
        (instances, "CSOcclusionBatchLate"),
    ]
}

/// The shader module of culling kernel `entry` (of [`culling_kernels`]); panics when it cannot be compiled.
fn culling_kernel(device: &wgpu::Device, entry: &str) -> wgpu::ShaderModule {
    let (source, _) = culling_kernels().into_iter().find(|(_, e)| *e == entry).expect("a culling kernel");
    build_stage(device, &source, entry, Stage::Compute, &[]).unwrap_or_else(|e| panic!("{e}")).module
}

impl WgpuState {
    /// A renderer on `gpu`. Fails when the built-in shaders cannot be compiled (DXC missing or broken).
    pub fn new(gpu: Arc<Gpu>) -> Result<WgpuState, String> {
        let device = &gpu.device;
        let source = format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}");
        let stage = |entry: &str, s: Stage| {
            debug_assert!(BUILTIN_STAGES.contains(&(entry, s)), "{entry} missing from BUILTIN_STAGES");
            build_stage(device, &source, entry, s, &[])
        };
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
            mesh_g: prog("Mesh + g-buffer", "VSMesh", Some("PSMeshG"))?,
            mesh_inst_g: prog("Mesh (instanced) + g-buffer", "VSMeshInst", Some("PSMeshG"))?,
            skinned_g: prog("Mesh (skinned) + g-buffer", "VSSkinned", Some("PSMeshG"))?,
            mesh_lm: prog("Mesh (lightmapped)", "VSMeshLM", Some("PSMesh"))?,
            mesh_lm_g: prog("Mesh (lightmapped) + g-buffer", "VSMeshLM", Some("PSMeshG"))?,
            mesh_gi: prog("Mesh + GI targets", "VSMesh", Some("PSMeshGI"))?,
            mesh_inst_gi: prog("Mesh (instanced) + GI targets", "VSMeshInst", Some("PSMeshGI"))?,
            skinned_gi: prog("Mesh (skinned) + GI targets", "VSSkinned", Some("PSMeshGI"))?,
            mesh_lm_gi: prog("Mesh (lightmapped) + GI targets", "VSMeshLM", Some("PSMeshGI"))?,
            shadow_skinned: prog("Shadow (skinned)", "VSSkinned", None)?,
            shadow_inst: prog("Shadow (instanced)", "VSMeshInst", None)?,
            shadow_cutout_inst: prog("Shadow (cutout, instanced)", "VSMeshInst", Some("PSShadowCutout"))?,
            shadow_cutout_skinned: prog("Shadow (cutout, skinned)", "VSSkinned", Some("PSShadowCutout"))?,
            sky: prog("Sky", "VSSky", Some("PSSky"))?,
            line: prog("Line", "VSLine", Some("PSLine"))?,
            particle: prog("Particle", "VSParticle", Some("PSParticle"))?,
            particle_billboard: prog("Particle (billboards)", "VSParticleBillboard", Some("PSParticle"))?,
            // The 2D shadow maps are float textures read with Load.
            sprite: prog_with(
                "Sprite (2D lights)",
                "VSSprite",
                Some("PSSprite"),
                &LayoutOverrides { unfilterable_textures: vec![SRV_BASE + 27], non_filtering_samplers: vec![] },
            )?,
            ui: prog("UI", "VSUI", Some("PSUI"))?,
            bright: prog_with("Post bright", "VSFull", Some("PSBright"), &post)?,
            blur: prog_with("Post blur", "VSFull", Some("PSBlur"), &post)?,
            ssao: prog_with("Post SSAO", "VSFull", Some("PSSsao"), &post)?,
            exposure: prog_with("Post exposure", "VSFull", Some("PSExposure"), &post)?,
            composite: prog_with("Post composite", "VSFull", Some("PSComposite"), &post)?,
            copy: prog_with("Copy", "VSFull", Some("PSCopy"), &post)?,
            encode: prog_with("Encode", "VSFull", Some("PSEncode"), &post)?,
            decode: prog_with("Decode", "VSFull", Some("PSDecode"), &post)?,
            ssr: prog_with("Post SSR", "VSFull", Some("PSSsr"), &post)?,
            gi_depth: prog_with("Global illumination: depth", "VSFull", Some("PSGiDepth"), &post)?,
            gi_trace: prog_with("Global illumination: trace", "VSFull", Some("PSGiTrace"), &post)?,
            gi_temporal: prog_with("Global illumination: temporal", "VSFull", Some("PSGiTemporal"), &post)?,
            gi_spatial: prog_with("Global illumination: spatial", "VSFull", Some("PSGiSpatial"), &post)?,
            gi_resolve: prog_with("Global illumination: resolve", "VSFull", Some("PSGiResolve"), &post)?,
            easu: prog_with("FSR EASU", "VSFull", Some("PSEasu"), &post)?,
            rcas: prog_with("FSR RCAS", "VSFull", Some("PSRcas"), &post)?,
            fxaa: prog_with("FXAA", "VSFull", Some("PSFxaa"), &post)?,
        };
        Ok(WgpuState {
            programs,
            pipelines: PipelineCache::new(wgpu::DownlevelFlags::all() - gpu.adapter.get_downlevel_capabilities().flags),
            uniforms: Arena::uniforms(device),
            zero_cbs: Vec::new(),
            streams: Arena::vertices(device),
            bind_groups: FastMap::default(),
            submits: 0,
            meshes: Cache::default(),
            textures: Cache::default(),
            streaming: Streaming::default(),
            vt: VirtualTexturing::default(),
            samplers: Samplers::new(device),
            fallbacks: Fallbacks::new(device, &gpu.queue),
            shadow: None,
            local_shadow: None,
            shadow_holders: FastMap::default(),
            local_slices: [LocalSlice::default(); LOCAL_SHADOW_SLICES],
            light_grid: Default::default(),
            light_cells: None,
            lines_depth: Vec::new(),
            lines_overlay: Vec::new(),
            stash_depth: Vec::new(),
            stash_overlay: Vec::new(),
            stats: RendererStats::default(),
            draws: DrawList::default(),
            other_draws: Vec::new(),
            gathers: 0,
            frame_draws: Vec::new(),
            cull_visible: Vec::new(),
            backbuffer: RenderTarget::new(device, 1, 1),
            surface: None,
            post: PostTargets::default(),
            post_time: 0.0,
            shaders: ShaderLibrary::default(),
            custom: HashMap::new(),
            custom_frame: FastMap::default(),
            encoder_thread: EncoderThread::new(),
            instance_cull: Default::default(),
            shadow_draw_count: 0,
            casters: FastMap::default(),
            cutouts: FastMap::default(),
            no_shadow: FastSet::default(),
            two_sided: FastSet::default(),
            view_time: 0.0,
            shader_errors: HashMap::new(),
            compute: HashMap::new(),
            compute_buffers: HashMap::new(),
            next_compute_buffer: 1,
            rtas: HashMap::new(),
            next_rtas: 1,
            blas: HashMap::new(),
            fallback_storage: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("empty storage"),
                size: 64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            effect_programs: HashMap::new(),
            effects: FastMap::default(),
            lod: crate::sprites::LodState::default(),
            tilemaps: Default::default(),
            capture: Capture::default(),
            timers: GpuTimers::new(device, &gpu.queue),
            ui_vertices: Vec::new(),
            sprite_verts: Vec::new(),
            particle_instances: Vec::new(),
            sprite_textures: (0, FastMap::default()),
            palette: Vec::new(),
            main_draws: Vec::new(),
            vfx_sorts: Vec::new(),
            vfx_depth: None,
            opengl: gpu.adapter.get_info().backend == wgpu::Backend::Gl,
            low_res: None,
            fsr_mid: None,
            fxaa_src: None,
            gamma_ui: None,
            grab_textures: HashMap::new(),
            grab_target: (COLOR_SRGB, 1, 1),
            grab_points: Vec::new(),
            grabbed: Vec::new(),
            shadow_draws: Vec::new(),
            shadow_batch: Vec::new(),
            shadow_skinned: Vec::new(),
            shadow_keyed: Vec::new(),
            shadow_instances: Vec::new(),
            render_textures: FastMap::default(),
            drawing_into: 0,
            black_texture: Arc::new(Texture {
                width: 1,
                height: 1,
                mipmaps: false,
                rgba: vec![0, 0, 0, 255],
                ..Default::default()
            }),
            viewport_rt: None,
            history: FastMap::default(),
            gbuffer_pass: false,
            gi_pass: false,
            probe_array: None,
            probe_states: FastMap::default(),
            probe_rt: None,
            in_probe: false,
            probe_frames: 0,
            probe_bake: 0,
            gi: None,
            auto_sky: None,
            dynamic_gi: Default::default(),
            shadow_2d: None,
            lightmaps: Default::default(),
            occlusion: occlusion::Occlusion::new(),
            gpu,
        })
    }

    /// A renderer on its own headless device (tools, tests).
    pub fn headless() -> Result<WgpuState, String> {
        WgpuState::new(Gpu::headless()?)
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

    /// Gives `rt` (from [`Renderer::create_render_target`]) a new size; the same size keeps it as it is.
    pub fn resize_render_target(&self, rt: &mut RenderTarget, width: u32, height: u32) {
        rt.resize(&self.gpu.device, width, height);
    }

    /// A renderer presenting to `window`, on the first API of `order` that works (see [`Gpu::with_priority`]).
    pub fn for_window(order: &[GraphicsApi], window: &zengine_platform::Window) -> Result<WgpuState, String> {
        let (gpu, surface) = Gpu::with_priority(order, |instance| {
            instance
                .create_surface(window.native().clone())
                .map_err(|e| format!("Cannot create the window surface: {e}"))
        })?;
        let mut r = WgpuState::new(gpu)?;
        r.set_surface(Some(surface), window.width(), window.height());
        Ok(r)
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
        let target = View::new(frame.texture.create_view(&Default::default()));
        self.show_backbuffer(&target, format, cw, ch);
        self.gpu.queue.present(frame);
    }

    /// Copies the encoded image of the back buffer to `target` (any format), as [`Renderer::present`] does to the
    /// window.
    pub fn show_backbuffer(&mut self, target: &View, format: wgpu::TextureFormat, cw: u32, ch: u32) {
        // OpenGL: the back buffer is an sRGB texture, read decoded. The windows of WebGL have no sRGB format.
        if self.backbuffer.unorm_format.is_srgb() && !format.is_srgb() {
            let mut enc = self.gpu.device.create_command_encoder(&Default::default());
            let (program, c) = (self.programs.encode.clone(), self.push_cb(&cb::PostCb::zeroed()));
            let source = self.backbuffer.unorm_view.clone();
            self.post_pass(&mut enc, &program, target, format, c, [Some(&source), None, None, None, None, None]);
            self.submit(enc);
            return;
        }
        let (w, h) = (cw as f32, ch as f32);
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
        self.draw_ui_into(&quad, target, format, cw, ch, false);
    }

    // ------------------------------------------------------------------ resources

    fn gpu_mesh(&mut self, mesh: &Arc<Mesh>) -> Option<Arc<GpuMesh>> {
        let device = &self.gpu.device;
        self.meshes.get_or(mesh, || resources::upload_mesh(device, mesh))
    }

    fn gpu_texture(&mut self, tex: &Arc<Texture>) -> Option<Arc<GpuTexture>> {
        if tex.render_target {
            return self.render_texture(tex);
        }
        if tex.streaming_mipmaps
            && self.streaming.settings.is_some()
            && let Some(g) = self.streamed_texture(tex)
        {
            return Some(g);
        }
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let view_formats = !self.pipelines.downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        self.textures.get_or(tex, || resources::upload_texture(device, queue, tex, view_formats))
    }

    /// The GPU texture of render texture `tex` (black while a camera draws into it).
    fn render_texture(&mut self, tex: &Arc<Texture>) -> Option<Arc<GpuTexture>> {
        let key = Arc::as_ptr(tex) as usize;
        if key == self.drawing_into {
            let black = self.black_texture.clone();
            let (device, queue) = (&self.gpu.device, &self.gpu.queue);
            let view_formats = !self.pipelines.downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
            return self.textures.get_or(&black, || resources::upload_texture(device, queue, &black, view_formats));
        }
        if let Some(r) = self.render_textures.get(&key).filter(|r| r.asset.strong_count() > 0) {
            return Some(r.gpu.clone());
        }
        if self.render_textures.len() > 64 {
            self.render_textures.retain(|_, r| r.asset.strong_count() > 0);
        }
        let rt = RenderTarget::new(&self.gpu.device, tex.width.max(1) as u32, tex.height.max(1) as u32);
        let gpu = Arc::new(GpuTexture {
            texture: rt.color.clone(),
            view: rt.srgb_view.clone(),
            view_linear: rt.unorm_view.clone(),
        });
        self.render_textures
            .insert(key, RenderTexture { asset: Arc::downgrade(tex), target: Some(rt), gpu: gpu.clone() });
        Some(gpu)
    }

    /// Draws the scene as `vp` sees it into render texture `tex` (a texture with `render_target` set; other
    /// textures are ignored). Materials that sample `tex` read black meanwhile.
    pub fn render_to_texture(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        tex: &Arc<Texture>,
    ) {
        if !tex.render_target || self.render_texture(tex).is_none() {
            return;
        }
        let key = Arc::as_ptr(tex) as usize;
        let Some(mut rt) = self.render_textures.get_mut(&key).and_then(|r| r.target.take()) else { return };
        self.drawing_into = key;
        self.render_scene(db, scene, vp, &mut rt);
        self.drawing_into = 0;
        if let Some(r) = self.render_textures.get_mut(&key) {
            r.target = Some(rt);
        }
    }

    /// The target of render texture `tex` (created on first use), e.g. to draw UI into it or read it back.
    pub fn render_texture_target(&mut self, tex: &Arc<Texture>) -> Option<&mut RenderTarget> {
        self.render_texture(tex)?;
        self.render_textures.get_mut(&(Arc::as_ptr(tex) as usize)).and_then(|r| r.target.as_mut())
    }

    /// GPU view of a texture asset (created on demand), e.g. for UI thumbnails.
    pub fn texture_view(&mut self, tex: &Arc<Texture>) -> Option<View> {
        self.gpu_texture(tex).map(|g| g.view.clone())
    }

    /// The texture of SpriteRenderer `id` showing `sprite` (looked up again when the reference changes).
    fn sprite_texture(&mut self, db: &mut AssetDatabase, id: ObjectId, sprite: &str) -> Option<Arc<Texture>> {
        if sprite.is_empty() {
            return None;
        }
        let map = &mut self.sprite_textures.1;
        if let Some((r, t)) = map.get(&id)
            && r == sprite
        {
            return t.clone();
        }
        let t = db.load_texture(sprite);
        map.insert(id, (sprite.to_owned(), t.clone()));
        t
    }

    /// The view an unbound texture slot reads.
    fn fallback_view(&self, dim: wgpu::TextureViewDimension, sample: wgpu::TextureSampleType) -> &View {
        match (dim, sample) {
            (wgpu::TextureViewDimension::D2Array, wgpu::TextureSampleType::Depth) => &self.fallbacks.depth_array,
            (_, wgpu::TextureSampleType::Depth) => &self.fallbacks.depth,
            (wgpu::TextureViewDimension::D2Array, _) => &self.fallbacks.white_array,
            (wgpu::TextureViewDimension::CubeArray, _) => &self.fallbacks.cube_array,
            (wgpu::TextureViewDimension::D3, _) => &self.fallbacks.volume,
            _ => &self.fallbacks.black, // D3D reads zeros from an unbound slot
        }
    }

    /// A block of `size` zero bytes in the uniform arena, shared by every draw until the arena resets.
    fn zero_cb(&mut self, size: usize) -> UniformRef {
        if let Some(&(_, r)) = self.zero_cbs.iter().find(|(s, _)| *s == size) {
            return r;
        }
        let r = self.uniforms.push(&self.gpu.device, &[], size);
        self.zero_cbs.push((size, r));
        r
    }

    /// Bind group for `program` with the draw's resources; empty bindings get fallbacks. Returns the group and
    /// the dynamic offsets (constant buffers in binding order).
    fn bind(&mut self, program: &Program, binds: &Binds) -> (wgpu::BindGroup, Offsets) {
        // The key: program, then per binding the arena chunk of a constant buffer or the id of a view / sampler.
        let mut key: SmallVec<[u64; 24]> = smallvec![program.id];
        let mut offsets = Offsets::new();
        for b in &program.bindings {
            match &b.kind {
                BindKind::Uniform { size } => {
                    let r = binds
                        .cbs
                        .iter()
                        .find(|(reg, _)| *reg == b.binding)
                        .map(|(_, r)| *r)
                        .unwrap_or_else(|| self.zero_cb(*size as usize));
                    key.push(r.chunk as u64 | 1 << 40);
                    offsets.push(r.offset);
                }
                BindKind::Texture { dim, sample } => {
                    let v = binds.textures.iter().find(|(reg, _)| *reg == b.binding).map(|(_, v)| v);
                    key.push(v.unwrap_or_else(|| self.fallback_view(*dim, *sample)).id);
                }
                BindKind::Sampler { comparison } => {
                    let s = binds.samplers.iter().find(|(reg, _)| *reg == b.binding).map(|(_, s)| s.id);
                    key.push(s.unwrap_or(if *comparison { self.samplers.shadow.id } else { self.samplers.linear.id }));
                }
                BindKind::Storage { .. } => {
                    let id = binds.storage.iter().find(|(b0, _, _)| *b0 == b.binding).map_or(0, |s| s.1);
                    key.push(id | 1 << 41);
                }
                // Draw programs do not trace rays (compute programs bind theirs in bind_compute).
                BindKind::AccelerationStructure => key.push(0),
            }
        }
        let hash = key.iter().fold(0u64, |h, &k| (h.rotate_left(5) ^ k).wrapping_mul(0x517c_c1b7_2722_0a95));
        if let Some(e) = self.bind_groups.get_mut(&hash)
            && *e.key == key[..]
        {
            e.used = self.submits;
            return (e.group.clone(), offsets);
        }
        // A new group: the resources again, by the key (fallbacks are found the same way).
        let group = {
            let mut entries: SmallVec<[wgpu::BindGroupEntry<'_>; 24]> = SmallVec::new();
            // Every binding has its entry in the key, after the program id.
            for (at, b) in (1..).zip(program.bindings.iter()) {
                let resource = match &b.kind {
                    BindKind::Uniform { size } => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: self.uniforms.buffer((key[at] & 0xffff_ffff) as u32),
                        offset: 0,
                        size: wgpu::BufferSize::new(*size),
                    }),
                    BindKind::Texture { dim, sample } => {
                        let v = binds.textures.iter().find(|(reg, _)| *reg == b.binding).map(|(_, v)| v);
                        wgpu::BindingResource::TextureView(&v.unwrap_or_else(|| self.fallback_view(*dim, *sample)).view)
                    }
                    BindKind::Sampler { comparison } => {
                        let s = binds.samplers.iter().find(|(reg, _)| *reg == b.binding).map(|(_, s)| s);
                        let fallback = if *comparison { &self.samplers.shadow } else { &self.samplers.linear };
                        wgpu::BindingResource::Sampler(&s.unwrap_or(fallback).sampler)
                    }
                    BindKind::AccelerationStructure => continue,
                    BindKind::Storage { .. } => match binds.storage.iter().find(|(b0, _, _)| *b0 == b.binding) {
                        Some((_, _, buf)) => buf.as_entire_binding(),
                        None => self.fallback_storage.as_entire_binding(),
                    },
                };
                entries.push(wgpu::BindGroupEntry { binding: b.binding, resource });
            }
            self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&program.name),
                layout: &program.bind_group_layout,
                entries: &entries,
            })
        };
        if self.bind_groups.len() >= BIND_GROUPS_MAX {
            let now = self.submits;
            self.bind_groups.retain(|_, e| now - e.used < 4);
            if self.bind_groups.len() >= BIND_GROUPS_MAX / 2 {
                self.bind_groups.clear();
            }
        }
        self.bind_groups.insert(hash, BindEntry { key: key[..].into(), group: group.clone(), used: self.submits });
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
        // Every draw of a main pass that writes the g-buffer has the second target (masked unless it writes it).
        let mut key = *key;
        if self.gbuffer_pass && key.color.is_some() && key.depth == Some(DEPTH_FORMAT) {
            key.gbuffer = Some(GBUFFER_FORMAT);
            key.gbuffer_gi = self.gi_pass;
        }
        self.pipelines.get(&self.gpu.device, program, &key).clone()
    }

    /// Uploads the frame's constants and streams and submits `enc`.
    fn submit(&mut self, mut enc: wgpu::CommandEncoder) {
        // Parts of every submit of the frame, to tell the API's cost from ours (backlog G-1).
        let start = std::time::Instant::now();
        self.uniforms.flush(&self.gpu.queue);
        self.streams.flush(&self.gpu.queue);
        cpu_track("CPU.Submit.Write", start);
        let start = std::time::Instant::now();
        self.timers.resolve(&mut enc);
        let last = enc.finish();
        cpu_track("CPU.Submit.Finish", start);
        let start = std::time::Instant::now();
        let mut buffers = self.encoder_thread.take();
        cpu_track("CPU.Submit.Wait", start);
        buffers.push(last);
        let start = std::time::Instant::now();
        self.gpu.queue.submit(buffers);
        cpu_track("CPU.Submit.Queue", start);
        self.timers.submitted();
        self.uniforms.reset();
        self.zero_cbs.clear();
        self.streams.reset();
        self.submits += 1;
    }

    // ------------------------------------------------------------------ debug drawing

    // ------------------------------------------------------------------ frame debugger and GPU timers

    /// Frame debugger: while on, the next `render_scene` calls (+ `draw_ui`) are recorded, as one frame since this
    /// call (its cameras one after the other); drawing stops after event `limit` when it is >= 0.
    pub fn set_frame_capture(&mut self, on: bool, limit: i32) {
        self.capture.on = on;
        self.capture.limit = limit;
        if on {
            self.capture.restart();
        }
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

    fn is_hidden(&self, scene: &Scene, go: ObjectId, hidden: Option<&FastSet<ObjectId>>, mask: i32) -> bool {
        let layer = scene.get(go).map_or(0, |g| g.layer);
        self.hidden_by(go, layer, hidden, mask)
    }

    /// [`Renderer::is_hidden`] for an object whose layer is already known.
    fn hidden_by(&self, go: ObjectId, layer: i32, hidden: Option<&FastSet<ObjectId>>, mask: i32) -> bool {
        hidden.is_some_and(|h| h.contains(&go))
            || ((mask >> (layer & 31)) & 1) == 0
            || (!self.lod.hidden.is_empty() && self.lod.hidden.contains(&go))
    }

    /// The pipeline of shadow casters drawn by `program`: the casters' bias, the fragment stage (if it has one) for
    /// clip().
    fn shadow_pipeline(&mut self, program: &Program, vertex: VertexKind, two_sided: bool) -> wgpu::RenderPipeline {
        let mut key = PipelineKey::new(program, vertex, None, Some(SHADOW_FORMAT));
        key.depth_bias = SHADOW_BIAS;
        key.slope_bias_milli = SHADOW_SLOPE_BIAS_MILLI;
        key.depth_only_fragment = true;
        if two_sided {
            key.cull = None;
        }
        self.pipeline(program, &key)
    }

    /// Puts the `chosen` lights into slices of the local shadow map: each where it was before if it still can be
    /// (its shadow may not need drawing again), the others into the free slices. Returns the slices in use.
    fn place_local_shadows(&mut self, lights: &mut [LightInfo], chosen: &[usize]) -> usize {
        let need = |l: &LightInfo| if l.light_type == 1 { 6 } else { 1 };
        let mut used = [false; LOCAL_SHADOW_SLICES];
        let mut rest = Vec::new();
        for &i in chosen {
            let (n, id) = (need(&lights[i]), lights[i].id);
            let before = id.and_then(|id| self.local_slices.iter().position(|s| s.light == Some(id)));
            match before {
                Some(s)
                    if s + n <= LOCAL_SHADOW_SLICES
                        && (s..s + n).all(|k| !used[k] && self.local_slices[k].light == id) =>
                {
                    used[s..s + n].fill(true);
                    lights[i].slice = s as i32;
                }
                _ => rest.push(i),
            }
        }
        for &i in &rest {
            let n = need(&lights[i]);
            match (0..=LOCAL_SHADOW_SLICES - n).find(|&s| used[s..s + n].iter().all(|u| !u)) {
                Some(s) => {
                    used[s..s + n].fill(true);
                    lights[i].slice = s as i32;
                }
                None => {
                    // Too scattered for this light: all of them in a row again.
                    let mut s = 0;
                    for &i in chosen {
                        lights[i].slice = s as i32;
                        s += need(&lights[i]);
                    }
                    return s;
                }
            }
        }
        used.iter().rposition(|&u| u).map_or(0, |s| s + 1)
    }

    /// What the local shadow of `l` is drawn from: the light's place and reach and its casters' meshes, places and
    /// materials. None when a caster can change without that (skinned ones, ShadowCaster passes of their own).
    fn local_signature(&self, l: &LightInfo, casters: &[usize]) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        l.light_type.hash(&mut h);
        h.write(bytemuck::cast_slice(&[l.pos.x, l.pos.y, l.pos.z, l.range, l.dir.x, l.dir.y, l.dir.z, l.spot_half]));
        for &i in casters {
            let r = &self.draws[i];
            if r.skin.is_some() || self.casters.contains_key(&i) {
                return None;
            }
            r.gpu.id.hash(&mut h);
            match &r.instances {
                Some(c) => (self.draws.tail_version(), c.batch, c.first, c.count).hash(&mut h),
                None => h.write(bytemuck::bytes_of(&r.world.m)),
            }
            r.mat.as_ref().map(|m| Arc::as_ptr(m) as usize).hash(&mut h);
            (r.tint.a.to_bits(), self.two_sided.contains(&i), self.no_shadow.contains(&i)).hash(&mut h);
        }
        Some(h.finish() | 1)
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
        self.stats.shadow_passes += 1;
        let mut frame = FrameCb::zeroed();
        frame.view_proj = cb::mat(view_proj);
        frame.time_params = time_params(self.view_time);
        let frame_ref = self.push_cb(&frame);
        let frustum = Frustum::from_view_proj(view_proj);
        // Every draw: one SoA pass over all bounds. A short caster list is cheaper tested box by box.
        let soa = casters.is_none();
        if soa {
            frustum.cull(self.draws.bounds(), &mut self.cull_visible);
        }
        let visible = |i: usize| {
            let r = &self.draws[i];
            if !r.cast_shadows || self.no_shadow.contains(&i) {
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
        // One instanced draw per mesh (depth only: materials and draw order do not matter), except for skinned
        // casters and those with a ShadowCaster pass.
        let (mut batch, mut skinned) =
            (std::mem::take(&mut self.shadow_batch), std::mem::take(&mut self.shadow_skinned));
        batch.clear();
        skinned.clear();
        let (mut own, mut chunks, mut cutouts) = (Vec::new(), Vec::new(), Vec::new());
        for &i in casters.unwrap_or(&self.frame_draws) {
            if visible(i) {
                let cutout = !self.cutouts.is_empty()
                    && self.draws[i]
                        .mat
                        .as_ref()
                        .is_some_and(|m| self.cutouts.contains_key(&(Arc::as_ptr(m) as usize)));
                if cutout {
                    cutouts.push(i)
                } else if self.draws[i].instances.is_some() {
                    chunks.push(i)
                } else if self.draws[i].skin.is_some() {
                    skinned.push(i)
                } else if self.casters.contains_key(&i) {
                    own.push(i)
                } else {
                    batch.push(i)
                }
            }
        }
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
                if self.capture.record(|| shadow_event(&self.draws[i])) {
                    keep.push(i);
                }
            }
            batch = keep;
        }
        // Sorted by mesh with the key next to the slot (no record lookups per comparison); stable: list order
        // within a mesh. A stable sort on the mesh alone is fast with the few distinct meshes casters have (keys
        // made unique with the position are sorted fully).
        let mut keyed = std::mem::take(&mut self.shadow_keyed);
        keyed.clear();
        keyed.extend(batch.iter().map(|&i| ((self.draws[i].gpu.id, self.two_sided.contains(&i)), i)));
        keyed.sort_by_key(|&(key, _)| key);
        let mut draws = std::mem::take(&mut self.shadow_draws);
        if !keyed.is_empty() {
            let mut inst = std::mem::take(&mut self.shadow_instances);
            inst.clear();
            inst.extend(keyed.iter().map(|&(_, i)| InstanceData::new(&self.draws[i].world, None)));
            let (ivb, ioff) = self.push_stream(bytemuck::cast_slice(&inst));
            self.shadow_instances = inst;
            let program = self.programs.shadow_inst.clone();
            let pipeline = self.shadow_pipeline(&program, VertexKind::MeshInstanced, false);
            let (bg, offsets) = self.bind(&program, &Binds::default().cb(0, frame_ref));
            let mut i = 0;
            while i < keyed.len() {
                let (group, rec) = keyed[i];
                let g = self.draws[rec].gpu.clone();
                let n = if capturing { 1 } else { keyed[i..].iter().take_while(|e| e.0 == group).count() };
                let pipeline = if group.1 {
                    self.shadow_pipeline(&program, VertexKind::MeshInstanced, true)
                } else {
                    pipeline.clone()
                };
                draws.push(Prepared {
                    stencil: 0,
                    indirect: None,
                    pipeline,
                    bind_group: bg.clone(),
                    offsets: offsets.clone(),
                    // The group's instances from the buffer offset, not from a first instance (OpenGL reads per
                    // instance data from instance 0 whatever the draw's first instance).
                    vbs: smallvec![
                        (g.vb.clone(), 0),
                        (ivb.clone(), ioff + (i * std::mem::size_of::<InstanceData>()) as u64)
                    ],
                    ib: Some(g.ib.clone()),
                    count: g.index_count,
                    first: 0,
                    instances: 0..n as u32,
                    scissor: None,
                });
                i += n;
            }
        }
        // Instance batch chunks: their batch's instance runs (one run per chunk when capturing), or all its instances
        // culled on the GPU.
        if !chunks.is_empty() {
            let culled = self.cull_shadow_chunks(&mut chunks, view_proj);
            let program = self.programs.shadow_inst.clone();
            let pipeline = self.shadow_pipeline(&program, VertexKind::MeshInstanced, false);
            let (bg, offsets) = self.bind(&program, &Binds::default().cb(0, frame_ref));
            for (rec, visible, args) in culled {
                let pipeline = if self.two_sided.contains(&rec) {
                    self.shadow_pipeline(&program, VertexKind::MeshInstanced, true)
                } else {
                    pipeline.clone()
                };
                let g = &self.draws[rec].gpu;
                draws.push(Prepared {
                    stencil: 0,
                    indirect: Some(Indirect::at_start(args)),
                    pipeline,
                    bind_group: bg.clone(),
                    offsets: offsets.clone(),
                    vbs: smallvec![(g.vb.clone(), 0), (visible, 0)],
                    ib: Some(g.ib.clone()),
                    count: g.index_count,
                    first: 0,
                    instances: 0..0,
                    scissor: None,
                });
            }
            if capturing {
                chunks.retain(|&i| self.capture.record(|| shadow_event(&self.draws[i])));
            }
            let mut runs = Vec::new();
            let groups: Vec<&[usize]> = if capturing { chunks.chunks(1).collect() } else { vec![&chunks[..]] };
            for group in groups {
                self.draws.chunk_runs(group.iter().copied(), &mut runs);
                for &(rec, first, count) in &runs {
                    let pipeline = if self.two_sided.contains(&rec) {
                        self.shadow_pipeline(&program, VertexKind::MeshInstanced, true)
                    } else {
                        pipeline.clone()
                    };
                    let r = &self.draws[rec];
                    let (g, buffer) = (&r.gpu, &r.instances.as_ref().expect("chunk").buffer);
                    draws.push(Prepared {
                        stencil: 0,
                        indirect: None,
                        pipeline,
                        bind_group: bg.clone(),
                        offsets: offsets.clone(),
                        vbs: smallvec![
                            (g.vb.clone(), 0),
                            (buffer.clone(), first as u64 * std::mem::size_of::<InstanceData>() as u64)
                        ],
                        ib: Some(g.ib.clone()),
                        count: g.index_count,
                        first: 0,
                        instances: 0..count,
                        scissor: None,
                    });
                }
            }
        }
        // Skinned casters: one draw each with their bone palette (vertices are already in world space).
        let mut identity = None;
        for &i in &skinned {
            if !self.capture.record(|| shadow_event(&self.draws[i])) {
                continue;
            }
            let (gpu, bones) = (self.draws[i].gpu.clone(), self.draws[i].skin.expect("skinned"));
            let obj_ref = *identity.get_or_insert_with(|| {
                let mut o = ObjectCb::zeroed();
                o.world = cb::mat(&Mat4::IDENTITY);
                self.push_cb(&o)
            });
            let program = self.programs.shadow_skinned.clone();
            let pipeline = self.shadow_pipeline(&program, VertexKind::Skinned, self.two_sided.contains(&i));
            let (bind_group, offsets) =
                self.bind(&program, &Binds::default().cb(0, frame_ref).cb(1, obj_ref).cb(4, bones));
            draws.push(Prepared {
                stencil: 0,
                indirect: None,
                pipeline,
                bind_group,
                offsets,
                vbs: smallvec![(gpu.vb.clone(), 0), (gpu.skin_vb.clone().expect("skin buffer"), 0)],
                ib: Some(gpu.ib.clone()),
                count: gpu.index_count,
                first: 0,
                instances: 0..1,
                scissor: None,
            });
        }
        // Casters with a ShadowCaster pass: one draw each with their own program, properties and textures.
        // Instanced ones together: same pass, mesh and tint.
        let caster_key = |this: &Self, i: usize| {
            let (c, r) = (&this.casters[&i], &this.draws[i]);
            let tint = [r.tint.r, r.tint.g, r.tint.b, r.tint.a].map(f32::to_bits);
            (c.object.is_none(), Arc::as_ptr(&c.material) as usize, r.gpu.id, tint)
        };
        own.sort_by_cached_key(|&i| caster_key(self, i));
        let mut at = 0;
        while at < own.len() {
            let i = own[at];
            let key = caster_key(self, i);
            let n = if key.0 && !capturing {
                own[at..].iter().take_while(|&&j| caster_key(self, j) == key).count()
            } else {
                1
            };
            let run = at..at + n;
            at += n;
            if !self.capture.record(|| shadow_event(&self.draws[i])) {
                continue;
            }
            let c = &self.casters[&i];
            let (material, object, props) = (c.material.clone(), c.object, c.props);
            let textures = c.textures.clone();
            let gpu = self.draws[i].gpu.clone();
            let mut vbs: SmallVec<[(wgpu::Buffer, u64); 3]> = smallvec![(gpu.vb.clone(), 0)];
            let object = match object {
                Some(object) => object,
                None => {
                    vbs.push(self.push_instances(&own[run.clone()]));
                    self.push_run_object(i)
                }
            };
            let mut binds = Binds::default().cb(0, frame_ref).cb(1, object).cb(2, props);
            for (reg, view, sampler) in textures.as_ref().unwrap_or(&material.textures) {
                binds = binds.tex(*reg, view).sam(*reg, sampler);
            }
            let binds = self.bind_vt_feedback(binds);
            for (cp, pipeline, _) in &material.passes {
                let (bind_group, offsets) = self.bind(&cp.program, &binds);
                draws.push(Prepared {
                    stencil: 0,
                    indirect: None,
                    pipeline: pipeline.clone(),
                    bind_group,
                    offsets,
                    vbs: vbs.clone(),
                    ib: Some(gpu.ib.clone()),
                    count: gpu.index_count,
                    first: 0,
                    instances: 0..n as u32,
                    scissor: None,
                });
            }
        }
        if capturing {
            cutouts.retain(|&i| self.capture.record(|| shadow_event(&self.draws[i])));
        }
        self.cutout_shadow_draws(frame_ref, view_proj, &mut cutouts, &mut draws);
        self.run_instance_culls(enc);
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
        self.shadow_draw_count += draws.len();
        replay(&mut pass, &draws);
        drop(pass);
        draws.clear();
        self.shadow_draws = draws;
        (self.shadow_batch, self.shadow_skinned, self.shadow_keyed) = (batch, skinned, keyed);
    }

    /// The draws of built-in cutout casters `recs` into a shadow map, per material and alpha of the tint (what the
    /// pixels are dropped by) and instanced per mesh like the others.
    fn cutout_shadow_draws(
        &mut self,
        frame_ref: UniformRef,
        view_proj: &Mat4,
        recs: &mut [usize],
        draws: &mut Vec<Prepared>,
    ) {
        let capturing = self.capture.capturing;
        let group_of = |r: &DrawRec| (r.mat.as_ref().map_or(0, |m| Arc::as_ptr(m) as usize), r.tint.a.to_bits());
        recs.sort_by_key(|&i| (group_of(&self.draws[i]), self.draws[i].gpu.id));
        let mut start = 0;
        while start < recs.len() {
            let group = group_of(&self.draws[recs[start]]);
            let n = recs[start..].iter().take_while(|&&i| group_of(&self.draws[i]) == group).count();
            let mine = &recs[start..start + n];
            start += n;
            let double_sided = self.draws[mine[0]].mat.as_ref().is_some_and(|m| m.double_sided);
            let c = &self.cutouts[&group.0];
            let (material, albedo, sampler) = (c.material, c.albedo.clone(), c.sampler.clone());
            let mut o = ObjectCb::zeroed();
            o.world = cb::mat(&Mat4::IDENTITY);
            o.tint = cb::color(self.draws[mine[0]].tint);
            let object = self.push_cb(&o);
            let binds =
                || Binds::default().cb(0, frame_ref).cb(1, object).cb(2, material).tex(0, &albedo).sam(0, &sampler);
            let of = |this: &Self, chunk: bool, skin: bool| -> Vec<usize> {
                let kind = |r: &DrawRec| r.instances.is_some() == chunk && r.skin.is_some() == skin;
                mine.iter().copied().filter(|&i| kind(&this.draws[i])).collect()
            };
            let (plain, mut chunks, skinned) = (of(self, false, false), of(self, true, false), of(self, false, true));
            if !plain.is_empty() || !chunks.is_empty() {
                let program = self.programs.shadow_cutout_inst.clone();
                let pipeline = self.shadow_pipeline(&program, VertexKind::MeshInstanced, double_sided);
                let (bind_group, offsets) = self.bind(&program, &binds());
                if !plain.is_empty() {
                    let mut inst = std::mem::take(&mut self.shadow_instances);
                    inst.clear();
                    inst.extend(plain.iter().map(|&i| InstanceData::new(&self.draws[i].world, None)));
                    let (ivb, ioff) = self.push_stream(bytemuck::cast_slice(&inst));
                    self.shadow_instances = inst;
                    let mut i = 0;
                    while i < plain.len() {
                        let g = self.draws[plain[i]].gpu.clone();
                        let n = if capturing {
                            1
                        } else {
                            plain[i..].iter().take_while(|&&k| self.draws[k].gpu.id == g.id).count()
                        };
                        draws.push(Prepared {
                            stencil: 0,
                            indirect: None,
                            pipeline: pipeline.clone(),
                            bind_group: bind_group.clone(),
                            offsets: offsets.clone(),
                            vbs: smallvec![
                                (g.vb.clone(), 0),
                                (ivb.clone(), ioff + (i * std::mem::size_of::<InstanceData>()) as u64)
                            ],
                            ib: Some(g.ib.clone()),
                            count: g.index_count,
                            first: 0,
                            instances: 0..n as u32,
                            scissor: None,
                        });
                        i += n;
                    }
                }
                for (rec, visible, args) in self.cull_shadow_chunks(&mut chunks, view_proj) {
                    let g = &self.draws[rec].gpu;
                    draws.push(Prepared {
                        stencil: 0,
                        indirect: Some(Indirect::at_start(args)),
                        pipeline: pipeline.clone(),
                        bind_group: bind_group.clone(),
                        offsets: offsets.clone(),
                        vbs: smallvec![(g.vb.clone(), 0), (visible, 0)],
                        ib: Some(g.ib.clone()),
                        count: g.index_count,
                        first: 0,
                        instances: 0..0,
                        scissor: None,
                    });
                }
                let mut runs = Vec::new();
                for chunk in chunks.chunks(if capturing { 1 } else { chunks.len().max(1) }) {
                    self.draws.chunk_runs(chunk.iter().copied(), &mut runs);
                    for &(rec, first, count) in &runs {
                        let r = &self.draws[rec];
                        let (g, buffer) = (&r.gpu, &r.instances.as_ref().expect("chunk").buffer);
                        draws.push(Prepared {
                            stencil: 0,
                            indirect: None,
                            pipeline: pipeline.clone(),
                            bind_group: bind_group.clone(),
                            offsets: offsets.clone(),
                            vbs: smallvec![
                                (g.vb.clone(), 0),
                                (buffer.clone(), first as u64 * std::mem::size_of::<InstanceData>() as u64)
                            ],
                            ib: Some(g.ib.clone()),
                            count: g.index_count,
                            first: 0,
                            instances: 0..count,
                            scissor: None,
                        });
                    }
                }
            }
            if !skinned.is_empty() {
                let program = self.programs.shadow_cutout_skinned.clone();
                let pipeline = self.shadow_pipeline(&program, VertexKind::Skinned, double_sided);
                for &i in &skinned {
                    let (gpu, bones) = (self.draws[i].gpu.clone(), self.draws[i].skin.expect("skinned"));
                    let (bind_group, offsets) = self.bind(&program, &binds().cb(4, bones));
                    draws.push(Prepared {
                        stencil: 0,
                        indirect: None,
                        pipeline: pipeline.clone(),
                        bind_group,
                        offsets,
                        vbs: smallvec![(gpu.vb.clone(), 0), (gpu.skin_vb.clone().expect("skin buffer"), 0)],
                        ib: Some(gpu.ib.clone()),
                        count: gpu.index_count,
                        first: 0,
                        instances: 0..1,
                        scissor: None,
                    });
                }
            }
        }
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
            f.cascade_extent[0] = r * 2.0;
            f.cascade_depth[0] = r * 4.0 - 0.1;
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
            f.cascade_extent[c] = r * 2.0;
            f.cascade_depth[c] = back + r - 0.1;
            prev = slice_far;
        }
        f.cascade_params[0] = count as f32;
        f.cascade_params[1] = 0.1;
        f.light_view_proj = f.cascade_vp[0];
    }

    /// All real-time lights of the scene, in an order that depends on the scene alone: real-time light probes compare
    /// this list from frame to frame.
    fn gather_lights(&self, scene: &Scene, vp: &ViewParams<'_>) -> Vec<LightInfo> {
        let mut lights = Vec::new();
        for (id, l) in scene.iter::<Light>() {
            let go = scene.component_owner(id).expect("live component");
            // Baked lights (and area lights, which are always baked) light through baked lighting only.
            if !scene.component(id).is_some_and(|e| e.enabled)
                || !scene.active_in_hierarchy(go)
                || l.lightmapping == 2
                || l.light_type >= 3
            {
                continue;
            }
            let (cos_half, cos_inner) = l.spot_cosines();
            lights.push(LightInfo {
                id: Some(id),
                light_type: l.light_type,
                pos: scene.position(go),
                dir: scene.forward(go),
                color: Color::rgba(l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity, 1.0),
                range: l.range,
                cos_half,
                cos_inner,
                inverse_square: scene.settings.light_falloff == 1,
                // OpenGL draws without shadows (its shadow maps read back inconsistently).
                shadows: l.shadows && !self.opengl,
                strength: l.shadow_strength,
                bias: l.shadow_bias,
                spot_half: clamp(l.spot_angle * 0.5, 0.5, 85.0) * DEG2RAD,
                slice: -1,
                texel_per_dist: 0.0,
                soft: if l.light_type == 0 {
                    (l.shadow_angle.clamp(0.0, 90.0) * 0.5 * DEG2RAD).tan()
                } else {
                    l.shadow_radius.max(0.0)
                },
            });
        }
        if !vp.scene_lighting {
            // Scene view with lighting off: a default light that follows the camera.
            lights = vec![LightInfo {
                id: None,
                light_type: 0,
                pos: Vec3::ZERO,
                dir: vp.default_light_dir.normalize(),
                color: Color::WHITE,
                range: 0.0,
                cos_half: 0.0,
                cos_inner: 1.0,
                inverse_square: false,
                shadows: false,
                strength: 1.0,
                bias: 1.0,
                spot_half: 0.0,
                slice: -1,
                texel_per_dist: 0.0,
                soft: 0.0,
            }];
        }
        // Directional first, shadow-casting directional before the others.
        lights.sort_by_key(|l| (l.light_type != 0, !(l.light_type == 0 && l.shadows)));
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
        if let Some([x, y, w, h]) = vp.viewport {
            let (x, y) = (x.min(rt.width), y.min(rt.height));
            let rect = [x, y, w.min(rt.width - x), h.min(rt.height - y)];
            if rect != [0, 0, rt.width, rt.height] {
                self.render_viewport(db, scene, vp, rt, rect);
                return;
            }
        }
        let _p = zengine_platform::profile!("Render.Scene");
        if vp.history != 0 {
            match self.history.get(&vp.history) {
                Some(m) => (rt.prev_view_proj, rt.has_prev) = (*m, true),
                None => rt.has_prev = false,
            }
        }
        db.new_stamp_epoch(); // shader files are checked for changes once per rendered view
        // Reflection probes first: their cubemaps are drawn with this same renderer.
        let mut probe_cb = FrameCb::zeroed();
        self.update_probes(db, scene, vp, &mut probe_cb);
        self.meshes.prune();
        self.textures.prune();
        self.update_streaming();
        self.update_virtual_textures();
        self.tilemaps.begin_frame();
        self.stats = RendererStats::default();
        self.timers.harvest(&self.gpu.device, false);
        self.capture.capturing = self.capture.on;
        let capture_view = self.capture.begin_view();
        self.custom_frame.clear();
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("scene") });

        let mut all_lights = self.gather_lights(scene, vp);
        let mut lights = light_clusters::view_lights(
            &all_lights,
            &Frustum::from_view_proj(&(vp.view * vp.proj)),
            vp.camera_pos,
            Some(if light_clusters::LIGHT_BUFFER { light_clusters::BUFFER_LIGHTS } else { cb::MAX_LIGHTS }),
        );
        self.stats.lights = lights.len() as i32;
        {
            let _g = zengine_platform::profile!("Render.Gather");
            self.lod = crate::sprites::compute_lods(db, scene, vp);
            self.gather_draws(db, scene, vp);
        }

        // ---- shadows
        self.view_time = vp.time;
        // Shadow casters take the texture levels the visible objects ask for.
        self.streaming.hint = StreamHint::Ignore;
        self.prepare_casters(db);
        self.streaming.hint = StreamHint::Full;
        let mut scene_bounds = Aabb::default();
        for &i in &self.frame_draws {
            let r = &self.draws[i];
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
            // The most significant lights first; one that has slices keeps them against slightly better ones, so that
            // shadows do not come and go as lights trade places.
            let holders = self.shadow_holders.entry(vp.gi_view).or_default();
            let worth = |l: &LightInfo| {
                let held = l.id.is_some_and(|id| holders.contains(&id));
                light_clusters::significance(l, vp.camera_pos) * if held { 1.25 } else { 1.0 }
            };
            candidates.sort_by(|&a, &b| worth(&lights[b]).total_cmp(&worth(&lights[a])));
            let (mut held, mut chosen, mut budget) = (FastSet::default(), Vec::new(), 0);
            for i in candidates {
                let need = if lights[i].light_type == 1 { 6 } else { 1 };
                if budget + need > LOCAL_SHADOW_SLICES {
                    continue;
                }
                budget += need;
                chosen.push(i);
                held.extend(lights[i].id);
            }
            *holders = held;
            slice_count = self.place_local_shadows(&mut lights, &chosen);
            if slice_count > 0 {
                // The map grows with what views ask for: 16 slices are 64 MB.
                if self.local_shadow.as_ref().is_none_or(|s| s.layers.len() < slice_count) {
                    let layers = slice_count.next_power_of_two().clamp(16, LOCAL_SHADOW_SLICES);
                    self.local_shadow =
                        Some(ShadowMap::new(&self.gpu.device, LOCAL_SHADOW_SIZE, layers, "local shadows"));
                    self.local_slices = [LocalSlice::default(); LOCAL_SHADOW_SLICES];
                }
                let layers = self.local_shadow.as_ref().expect("created").layers.clone();
                const MARGIN: f32 = 1.02; // faces overlap a little so that filtering stays inside them
                for l in lights.iter_mut().filter(|l| l.slice >= 0) {
                    let s = l.slice as usize;
                    // Casters within the light's range, gathered once for its faces.
                    let casters: Vec<usize> = self
                        .frame_draws
                        .iter()
                        .copied()
                        .filter(|&i| {
                            let r = &self.draws[i];
                            r.cast_shadows
                                && (!r.bounds.is_valid() || (clamp_point(l.pos, &r.bounds) - l.pos).length() <= l.range)
                        })
                        .collect();
                    // A slice drawn for the same light and casters as they are now is kept (the frame debugger
                    // records every pass).
                    let signature = if self.capture.capturing { None } else { self.local_signature(l, &casters) };
                    let redraw = |this: &mut Self, slice: usize| {
                        let held = LocalSlice { light: l.id, signature: signature.map_or(0, |h| h ^ slice as u64) };
                        let keep = signature.is_some() && this.local_slices[slice] == held;
                        this.local_slices[slice] = held;
                        !keep
                    };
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
                        for face in 0..6 {
                            local_vp[s + face] = Mat4::look_at_lh(l.pos, l.pos + DIRS[face], UPS[face]) * proj;
                            if !redraw(self, s + face) {
                                continue;
                            }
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
                        if redraw(self, s) {
                            self.render_shadow_depth(
                                &mut enc,
                                &local_vp[s],
                                &layers[s],
                                Some((l.pos, l.range)),
                                Some(&casters),
                                "GPU.Local shadows",
                            );
                        }
                    }
                }
            }
        }
        if slice_count > 0 {
            cpu_track("CPU.Local shadows", local_start);
        }
        // The shadow passes get encoded while the main pass is being prepared.
        if self.shadow_draw_count >= ENCODER_THREAD_MIN_DRAWS {
            let next = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("scene") });
            self.encoder_thread.finish(std::mem::replace(&mut enc, next));
        }
        self.shadow_draw_count = 0;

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
        let atmosphere = self.update_environment(db, scene, vp, &mut lights, &mut f);
        // Real-time probes see the sun as the view does. Both lists start with the directional lights.
        for (a, l) in all_lights.iter_mut().zip(&lights).take_while(|(_, l)| l.light_type == 0) {
            *a = l.clone();
        }
        // A row per property of every light: the light buffer has them all, the frame constants the first ones.
        let mut light_rows: Vec<[f32; 4]> =
            Vec::with_capacity(lights.len() * light_clusters::LIGHT_ROWS + slice_count * 4);
        for (i, l) in lights.iter().enumerate() {
            let d = l.dir.normalize();
            let pos = if l.light_type == 0 { [-d.x, -d.y, -d.z, 0.0] } else { [l.pos.x, l.pos.y, l.pos.z, l.range] };
            let mut shadow = [-1.0, 0.0, 0.0, 0.0];
            let mut soft = [0.0; 4];
            if i == 0 && do_shadow {
                shadow[1] = clamp(l.strength, 0.0, 1.0); // strength of the directional shadow
                soft[0] = l.soft;
            }
            if l.slice >= 0 {
                shadow = [
                    l.slice as f32,
                    clamp(l.strength, 0.0, 1.0),
                    l.texel_per_dist * l.bias,
                    if l.light_type == 1 { 6.0 } else { 1.0 },
                ];
                // Near plane 0.05 and the light's range, as the local shadow maps are drawn.
                soft = [l.soft, 0.05, l.range, l.texel_per_dist * LOCAL_SHADOW_SIZE as f32 * 0.5];
            }
            let scale = 1.0 / (l.cos_inner - l.cos_half).max(1e-3);
            let cone = [scale, -l.cos_half * scale, if l.inverse_square { 1.0 } else { 0.0 }, 0.0];
            let rows = [
                pos,
                [l.color.r, l.color.g, l.color.b, l.light_type as f32],
                [d.x, d.y, d.z, l.cos_half],
                shadow,
                soft,
                cone,
            ];
            light_rows.extend_from_slice(&rows);
            if i < cb::MAX_LIGHTS {
                [
                    f.light_pos[i],
                    f.light_color[i],
                    f.light_dir[i],
                    f.light_shadow[i],
                    f.light_soft[i],
                    f.light_cone[i],
                ] = rows;
            }
        }
        let directional = lights.iter().filter(|l| l.light_type == 0).count();
        let visit = if light_clusters::LIGHT_BUFFER { directional } else { lights.len() };
        f.params = [visit as f32, if do_shadow { 1.0 } else { 0.0 }, 1.0 / SHADOW_SIZE as f32, 0.0];
        for s in &mut f.light_shadow[lights.len().min(cb::MAX_LIGHTS)..] {
            s[0] = -1.0;
        }
        f.shadow_params[0] = 1.0 / LOCAL_SHADOW_SIZE as f32;
        let (mut light_storage, mut light_rows_ref) = (None, None);
        if light_clusters::LIGHT_BUFFER && !lights.is_empty() {
            f.light_grid[3] = light_rows.len() as f32;
            for m in local_vp.iter().take(slice_count) {
                light_rows.extend_from_slice(&bytemuck::cast::<[f32; 16], [[f32; 4]; 4]>(cb::mat(m)));
            }
            let spheres: Vec<(u32, Vec3, f32)> = lights
                .iter()
                .enumerate()
                .skip(directional)
                .map(|(i, l)| {
                    let (c, r) = light_clusters::reach(l);
                    (i as u32, c, r)
                })
                .collect();
            let grid = self.light_grid.build(&spheres, &vp.view, &vp.proj);
            (f.light_grid[0], f.light_grid[1]) = (grid[0], grid[1]);
            f.light_grid[2] = spheres.len() as f32;
            debug_assert!(light_rows.len() <= light_clusters::LIGHT_ROWS_MAX);
            let rows = &light_rows[..light_rows.len().min(light_clusters::LIGHT_ROWS_MAX)];
            light_rows_ref = Some(self.uniforms.push_bound(
                &self.gpu.device,
                bytemuck::cast_slice(rows),
                light_clusters::LIGHT_ROWS_MAX * 16,
            ));
            let (device, queue) = (&self.gpu.device, &self.gpu.queue);
            let cells = bytemuck::cast_slice(&self.light_grid.words);
            light_clusters::GrowingBuffer::write(&mut self.light_cells, device, queue, cells, "light grid");
            let c = self.light_cells.as_ref().expect("written");
            light_storage = Some((SRV_BASE + 33, c.id, c.buffer.clone()));
        }
        f.probe_min = probe_cb.probe_min;
        f.probe_max = probe_cb.probe_max;
        f.probe_pos = probe_cb.probe_pos;
        f.probe_params = probe_cb.probe_params;
        f.probe_count = probe_cb.probe_count;
        f.fog_color = cb::color(st.fog_color);
        f.fog_params = [if vp.fog { st.fog_mode as f32 } else { 0.0 }, st.fog_density, st.fog_start, st.fog_end];
        for c in 0..3 {
            f.ambient[c] *= st.ambient_intensity;
        }
        let sky_tex = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
        let sky_view = sky_tex.as_ref().and_then(|t| self.gpu_texture(t)).map(|g| g.view.clone()).or(atmosphere);
        f.sky_params =
            [if sky_view.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, f.sky_params[3]];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        let wire_ok = self.gpu.has(wgpu::Features::POLYGON_MODE_LINE);
        f.debug_params[0] = draw_mode as i32 as f32;
        f.time_params = time_params(vp.time);
        let gi_views = match self.update_gi(db, scene, vp, &mut f) {
            Some(baked) => Some(baked),
            None => self.update_dynamic_gi(db, scene, vp, &all_lights, &mut f),
        };
        self.update_lightmaps(db, scene);
        let frame_ref = self.push_cb(&f);

        let shadow_view = if do_shadow { self.shadow.as_ref().map(|s| s.array.clone()) } else { None };
        let local_view = if slice_count > 0 { self.local_shadow.as_ref().map(|s| s.array.clone()) } else { None };
        let probe_view = self.probe_array.as_ref().filter(|_| probe_cb.probe_count[0] > 0.0).map(|a| a.view.clone());
        let probe_sampler = self.samplers.ui.clone();
        let raw_sampler = self.samplers.point.clone();
        // Bindings every mesh draw shares.
        let shared = |b: Binds| {
            let mut b = b.cb(0, frame_ref).sam(3, &probe_sampler).sam(5, &raw_sampler);
            if let (Some(rows), Some(cells)) = (light_rows_ref, &light_storage) {
                b = b.cb(7, rows);
                b.storage.push(cells.clone());
            }
            if let Some(v) = &probe_view {
                b = b.tex(20, v);
            }
            if let Some(g) = &gi_views {
                b = b.tex(21, &g[0]).tex(22, &g[1]).tex(23, &g[2]);
            }
            if let Some(v) = &shadow_view {
                b = b.tex(1, v).tex(25, v);
            }
            if let Some(v) = &sky_view {
                b = b.tex(3, v);
            }
            if let Some(v) = &local_view {
                b = b.tex(18, v).tex(26, v);
            }
            b
        };

        let mut main = std::mem::take(&mut self.main_draws);
        let mut sections: Vec<Section> = Vec::new();
        // A frame debugger stop before the post-processing event renders straight into the target.
        let stop_before_post = self.capture.stop_before_post(capture_view);
        let post_on = vp.post.enabled && !stop_before_post;
        let main_format = if post_on { HDR_FORMAT } else { COLOR_SRGB };
        let main_view = if post_on {
            ensure_post(&self.gpu.device, &mut self.post.hdr, rt.width, rt.height)
        } else {
            rt.srgb_view.clone()
        };
        // Screen-space global illumination also needs the indirect light apart and what bounced light multiplies: two
        // more targets. It stays off on OpenGL (the web player), where a frame could not afford its passes.
        let shaded = post_on && draw_mode == DrawMode::Shaded;
        let gi_on = shaded && vp.post.ssrtgi && !self.opengl;
        // Screen-space reflections need the surfaces' normals and smoothness: a second target of the main pass.
        let gbuffer = (shaded && (self.ssr_on(&vp.post) || gi_on))
            .then(|| ensure_post(&self.gpu.device, &mut self.post.gbuffer, rt.width, rt.height));
        let gi_targets = gi_on.then(|| {
            let device = &self.gpu.device;
            (
                ensure_post(device, &mut self.post.gi_indirect, rt.width, rt.height),
                ensure_post(device, &mut self.post.gi_diffuse, rt.width, rt.height),
            )
        });
        self.grab_target = (main_format, rt.width, rt.height);
        self.grab_points.clear();
        self.grabbed.clear();
        self.gbuffer_pass = gbuffer.is_some();
        self.gi_pass = gi_on;

        // ---- sky
        let panorama = sky_view.is_some();
        if vp.use_skybox
            && !vp.keep_color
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
                stencil: 0,
                indirect: None,
                pipeline,
                bind_group,
                offsets,
                vbs: SmallVec::new(),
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
            /// GPU mesh id, or a batch's for instance chunks (sort key).
            mesh: u64,
            mat: Arc<Material>,
            dist: f32,
            /// Custom shader (None: built-in Standard/Unlit).
            shader: Option<Arc<ShaderAsset>>,
        }
        let items_start = std::time::Instant::now();
        let default_mat = db.load_material("builtin:Default").expect("builtin material");
        let (mut opaque, mut transparent) = (Vec::new(), Vec::new());
        // Shader asset of each custom shader material, looked up once per frame.
        let mut shader_of: FastMap<usize, Option<Arc<ShaderAsset>>> = FastMap::default();
        frustum.cull(self.draws.bounds(), &mut self.cull_visible);
        // Mipmap streaming: the largest size on screen of the objects of each material, in pixels (the textures'
        // level is chosen from it).
        let mut cover: FastMap<usize, f32> = FastMap::default();
        let streaming = self.streaming.settings.is_some();
        let (proj_y, ortho, half_h) = (vp.proj.m[1][1].abs(), vp.proj.m[3][3] != 0.0, rt.height as f32 * 0.5);
        for &i in &self.frame_draws {
            let r = &self.draws[i];
            if !self.cull_visible[i] {
                self.stats.culled += r.instances.as_ref().map_or(1, |c| c.count as i32);
                continue;
            }
            let mat = r.mat.clone().unwrap_or_else(|| default_mat.clone());
            let dist = (r.world.translation() - vp.camera_pos).length();
            if streaming && r.bounds.is_valid() {
                let size = (r.bounds.max - r.bounds.min).length();
                let depth = if ortho { 1.0 } else { (dist - size * 0.5).max(0.01) };
                let tiling = mat.tiling.x.abs().max(mat.tiling.y.abs()).max(0.01);
                let px = size * proj_y * half_h / depth * tiling;
                let c = cover.entry(Arc::as_ptr(&mat) as usize).or_insert(0.0);
                *c = c.max(px);
            }
            let shader = if Material::is_custom_shader(&mat.shader) {
                let shaders = &mut self.shaders;
                shader_of.entry(Arc::as_ptr(&mat) as usize).or_insert_with(|| shaders.load(db, &mat.shader)).clone()
            } else {
                None
            };
            // Chunks of an instance batch sort next to each other, apart from renderers of the same mesh.
            let mesh = r.instances.as_ref().map_or(r.gpu.id, |c| u64::MAX - c.batch as u64);
            let item = Item { rec: i, mesh, mat, dist, shader };
            if item.mat.blend_mode == 2 || item.shader.as_ref().is_some_and(|s| s.transparent()) {
                transparent.push(item)
            } else {
                opaque.push(item)
            }
        }
        // Render queues first, as in Unity (a shader's Queue; built-in materials: Geometry, AlphaTest for cutout,
        // Transparent). Sorted on packed keys that end with the list position: the order of a stable sort, no Item
        // moves while sorting. Transparent objects back to front within a queue.
        let queue = |i: &Item| match &i.shader {
            Some(s) => s.queue.clamp(0, 65535) as u64,
            None if i.mat.blend_mode == 2 => 3000,
            None if i.mat.blend_mode == 1 => 2450,
            None => 2000,
        };
        let mut keys: Vec<u128> = transparent
            .iter()
            .enumerate()
            .map(|(k, it)| (queue(it) as u128) << 64 | ((!order_bits(it.dist) as u128) << 32) | k as u128)
            .collect();
        keys.sort_unstable();
        permute(&mut transparent, &keys);
        // Opaque objects grouped by shader, material and mesh (fewer state changes; by address and id, through
        // their ranks), near to far within a group.
        let sp = |i: &Item| i.shader.as_ref().map_or(0, |s| Arc::as_ptr(s) as u64);
        let queue_ranks = Ranks::new(opaque.iter().map(queue));
        let shader_ranks = Ranks::new(opaque.iter().map(sp));
        let mat_ranks = Ranks::new(opaque.iter().map(|i| Arc::as_ptr(&i.mat) as u64));
        let mesh_ranks = Ranks::new(opaque.iter().map(|i| i.mesh));
        if queue_ranks.fits(4) && shader_ranks.fits(12) && mat_ranks.fits(24) && mesh_ranks.fits(24) {
            keys.clear();
            keys.extend(opaque.iter().enumerate().map(|(k, it)| {
                let group = queue_ranks.of(queue(it)) << 60
                    | shader_ranks.of(sp(it)) << 48
                    | mat_ranks.of(Arc::as_ptr(&it.mat) as u64) << 24
                    | mesh_ranks.of(it.mesh);
                (group as u128) << 64 | (order_bits(it.dist) as u128) << 32 | k as u128
            }));
            keys.sort_unstable();
            permute(&mut opaque, &keys);
        } else {
            opaque.sort_by(|a, b| {
                queue(a)
                    .cmp(&queue(b))
                    .then(sp(a).cmp(&sp(b)))
                    .then((Arc::as_ptr(&a.mat) as usize).cmp(&(Arc::as_ptr(&b.mat) as usize)))
                    .then(a.mesh.cmp(&b.mesh))
                    .then(a.dist.total_cmp(&b.dist))
            });
        }

        cpu_track("CPU.Items", items_start);

        // Occlusion culling splits the main pass around the opaque objects before this one.
        let mut unculled_from = usize::MAX;
        if vp.occlusion_culling
            && draw_mode == DrawMode::Shaded
            && !self.opengl
            && !self.capture.capturing
            && self.gpu.has(wgpu::Features::INDIRECT_FIRST_INSTANCE)
            && opaque.iter().chain(&transparent).fold(0, |sum, i| {
                let r = &self.draws[i.rec];
                sum + r.gpu.index_count as u64 / 3 * r.instances.as_ref().map_or(1, |c| c.count as u64)
            }) >= self.occlusion.min_triangles
        {
            self.begin_occlusion(vp.history, rt, opaque.len() + transparent.len());
            unculled_from = occlusion::unculled_from(opaque.iter().map(|i| i.shader.as_deref()));
        }

        // Material constants and textures, once per material per view.
        let mut material_binds: FastMap<usize, MaterialBinds> = FastMap::default();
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
                None => views.push((17, white.clone())),
            }
            match tex(this, &mat.emission_map, false) {
                Some((v, _)) => {
                    views.push((19, v));
                    m.misc5[2] = 1.0;
                }
                None => views.push((19, white)),
            }
            if let Some((v, _)) = tex(this, &mat.normal_map, true) {
                views.push((2, v));
                m.misc3 = [1.0, mat.normal_scale, 0.0, 0.0];
            }
            let r = Arc::new((this.push_cb(&m), views, sampler));
            material_binds.insert(key, r.clone());
            r
        };

        let overdraw = draw_mode == DrawMode::Overdraw;
        // The draws of the opaque objects in `main`.
        let mut opaque_range = 0..0;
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
            this.streaming.hint =
                cover.get(&(Arc::as_ptr(&it.mat) as usize)).map_or(StreamHint::Full, |&px| StreamHint::Pixels(px));
            if this.capture.capturing {
                // Frame debugger only: the event strings are not built for normal frames.
                let r = &this.draws[it.rec];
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
                let mut shader = format!("{}{}", mat.shader, if r.skin.is_some() { " (skinned)" } else { "" });
                let passes = it.shader.as_ref().map_or(1, |s| s.forward_passes().count());
                if passes > 1 {
                    shader += &format!(" ({passes} passes)");
                }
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
                && this.draws[it.rec].skin.is_none()
                && !overdraw
                && !overlay
                && draw_mode != DrawMode::Wireframe
            {
                let run: SmallVec<[usize; 16]> = items[at..at + n].iter().map(|it| it.rec).collect();
                let lightmaps = draw_mode == DrawMode::Shaded;
                if this.prepare_custom(
                    db,
                    shader,
                    &it.mat,
                    &run,
                    main_format,
                    &shared,
                    transparent_pass,
                    lightmaps,
                    out,
                ) {
                    return;
                }
            }
            let r = &this.draws[it.rec];
            let (mut gpu, tint, receive, world, normal, tris, go) =
                (r.gpu.clone(), r.tint, r.receive_shadows, r.world, r.normal, (r.mesh.indices.len() / 3) as i32, r.go);
            let chunked = r.instances.is_some();
            let instanced = n >= 2 || chunked;
            let skin = r.skin;
            // Static objects baked with lightmaps (never instanced: each has its own lightmap rectangle).
            let lightmapped =
                if n == 1 && !chunked && skin.is_none() && it.shader.is_none() && draw_mode == DrawMode::Shaded {
                    let mesh = r.mesh.clone();
                    this.lightmap_of(db, go, &mesh)
                } else {
                    None
                };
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
            o.lod_fade = [
                fade,
                if invert { 1.0 } else { 0.0 },
                if receive { 0.0 } else { 1.0 },
                if lightmapped.is_some() { 1.0 } else { 0.0 },
            ];
            if let Some(lm) = &lightmapped {
                o.lightmap_st = lm.scale_offset;
            }
            let obj_ref = this.push_cb(&o);
            let mb = material(this, db, &it.mat);
            let (mat_ref, views, sampler) = (mb.0, &mb.1, &mb.2);
            let programs = &this.programs;
            let pick = |plain: &Arc<Program>, g: &Arc<Program>, gi: &Arc<Program>| {
                if this.gi_pass {
                    gi.clone()
                } else if this.gbuffer_pass {
                    g.clone()
                } else {
                    plain.clone()
                }
            };
            let (program, vertex) = if lightmapped.is_some() {
                (pick(&programs.mesh_lm, &programs.mesh_lm_g, &programs.mesh_lm_gi), VertexKind::MeshLightmapped)
            } else if skin.is_some() {
                (pick(&programs.skinned, &programs.skinned_g, &programs.skinned_gi), VertexKind::Skinned)
            } else if instanced {
                (pick(&programs.mesh_inst, &programs.mesh_inst_g, &programs.mesh_inst_gi), VertexKind::MeshInstanced)
            } else {
                (pick(&programs.mesh, &programs.mesh_g, &programs.mesh_gi), VertexKind::Mesh)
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
                .sam(0, sampler)
                .sam(1, &this.samplers.shadow.clone());
            for (reg, v) in views {
                binds = binds.tex(*reg, v);
            }
            if let Some(bones) = skin {
                binds = binds.cb(4, bones); // skinned vertices are already in world space
            }
            if let Some(lm) = &lightmapped {
                binds = binds.tex(24, &lm.atlas);
            }
            let (bind_group, offsets) = this.bind(&program, &binds);
            if let Some(lm) = &lightmapped {
                gpu = lm.mesh.gpu.clone();
            }
            let mut vbs: SmallVec<[(wgpu::Buffer, u64); 3]> = smallvec![(gpu.vb.clone(), 0)];
            if let Some(skin_vb) = gpu.skin_vb.as_ref().filter(|_| skin.is_some()) {
                vbs.push((skin_vb.clone(), 0));
            }
            if let Some(lm) = &lightmapped {
                vbs.push((lm.mesh.uv2.clone(), 0));
            }
            if chunked && !overdraw && !overlay {
                // A big batch: all its instances, culled on the GPU. The statistics count those of its visible chunks.
                let recs = || items[at..at + n].iter().map(|it| it.rec);
                let first = recs().next().expect("a run");
                let culled = if this.occluding() {
                    this.occlusion_batch(first, &view_proj)
                } else {
                    this.cull_instances(first, &view_proj).map(|(v, a)| (v, Indirect::at_start(a)))
                };
                if let Some((visible, indirect)) = culled {
                    let mut vbs = vbs.clone();
                    vbs.push((visible, 0));
                    out.push(Prepared {
                        stencil: 0,
                        indirect: Some(indirect),
                        pipeline,
                        bind_group,
                        offsets,
                        vbs,
                        ib: Some(gpu.ib.clone()),
                        count: gpu.index_count,
                        first: 0,
                        instances: 0..0,
                        scissor: None,
                    });
                    this.stats.draw_calls += 1;
                    let count: i32 =
                        recs().map(|i| this.draws[i].instances.as_ref().map_or(0, |c| c.count as i32)).sum();
                    this.stats.objects += count;
                    this.stats.triangles += tris * count;
                    return;
                }
            }
            if chunked {
                if this.occluding() {
                    // Each chunk on its own: what is left of a run depends on the GPU.
                    for it in &items[at..at + n] {
                        let c = this.draws[it.rec].instances.as_ref().expect("chunk");
                        let (buffer, first, count) = (c.buffer.clone(), c.first, c.count);
                        let mut vbs = vbs.clone();
                        vbs.push((buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64));
                        out.push(Prepared {
                            stencil: 0,
                            indirect: this.occlusion_chunk(it.rec, gpu.index_count),
                            pipeline: pipeline.clone(),
                            bind_group: bind_group.clone(),
                            offsets: offsets.clone(),
                            vbs,
                            ib: Some(gpu.ib.clone()),
                            count: gpu.index_count,
                            first: 0,
                            instances: 0..count,
                            scissor: None,
                        });
                        this.stats.draw_calls += 1;
                        this.stats.objects += count as i32;
                        this.stats.triangles += tris * count as i32;
                    }
                    return;
                }
                // Instance chunks: the runs of their batch's buffer.
                let mut runs = Vec::new();
                this.draws.chunk_runs(items[at..at + n].iter().map(|it| it.rec), &mut runs);
                for &(rec, first, count) in &runs {
                    let buffer = &this.draws[rec].instances.as_ref().expect("chunk").buffer;
                    let mut vbs = vbs.clone();
                    vbs.push((buffer.clone(), first as u64 * std::mem::size_of::<InstanceData>() as u64));
                    out.push(Prepared {
                        stencil: 0,
                        indirect: None,
                        pipeline: pipeline.clone(),
                        bind_group: bind_group.clone(),
                        offsets: offsets.clone(),
                        vbs,
                        ib: Some(gpu.ib.clone()),
                        count: gpu.index_count,
                        first: 0,
                        instances: 0..count,
                        scissor: None,
                    });
                    this.stats.draw_calls += 1;
                    this.stats.objects += count as i32;
                    this.stats.triangles += tris * count as i32;
                }
                return;
            }
            let (indirect, stream) =
                this.occlusion_run(items[at..at + n].iter().map(|it| it.rec), gpu.index_count, transparent_pass);
            if let Some(stream) = stream {
                vbs.push(stream);
            } else if instanced {
                let inst: Vec<InstanceData> = (at..at + n)
                    .map(|k| {
                        let d = &this.draws[items[k].rec];
                        InstanceData::new(&d.world, Some(&d.normal))
                    })
                    .collect();
                vbs.push(this.push_stream(bytemuck::cast_slice(&inst)));
            }
            out.push(Prepared {
                stencil: 0,
                indirect,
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
                let (ra, rb) = (&this.draws[a.rec], &this.draws[b.rec]);
                if let (Some(x), Some(y)) = (&ra.instances, &rb.instances) {
                    return !this.capture.capturing && x.batch == y.batch; // chunks of one batch: its runs
                }
                // Custom shaders: those that declare instancing, without a renderer's own properties.
                let shaders = match (&a.shader, &b.shader) {
                    (None, None) => true,
                    (Some(x), Some(y)) => {
                        Arc::ptr_eq(x, y)
                            && x.instanced_forward()
                            && ra.block.is_none()
                            && rb.block.is_none()
                            && ra.keywords == rb.keywords
                    }
                    _ => false,
                };
                !this.capture.capturing
                    && shaders
                    && ra.instances.is_none()
                    && rb.instances.is_none()
                    && ra.skin.is_none()
                    && rb.skin.is_none()
                    && !this.lod.fade.contains_key(&ra.go)
                    && !this.lod.fade.contains_key(&rb.go)
                    && ra.gpu.id == rb.gpu.id
                    && Arc::ptr_eq(&a.mat, &b.mat)
                    && ra.receive_shadows == rb.receive_shadows
                    && ra.tint == rb.tint
                    && !this.is_lightmapped(ra.go)
                    && !this.is_lightmapped(rb.go)
            };
            let (start, first) = (std::time::Instant::now(), main.len());
            let mut culled_end = None;
            let mut i = 0;
            while i < opaque.len() {
                if i == unculled_from {
                    culled_end = Some(main.len());
                    self.occlusion.plain = true;
                }
                let mut n = 1;
                while i + n < opaque.len() && same(self, &opaque[i], &opaque[i + n]) {
                    n += 1;
                }
                prepare(self, db, &opaque, i, n, false, false, &mut main);
                i += n;
            }
            sections.push(Section { track: "GPU.Opaque", range: first..main.len() });
            opaque_range = first..culled_end.unwrap_or(main.len());
            self.occlusion.plain = false;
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

        self.streaming.hint = StreamHint::Full;

        // ---- sprites: sorted by sorting order (then back to front), alpha blended, depth tested but not written.
        // With 2D lights in view the same quads also go into a lit stream (sprite program) with their axes, sorting
        // layers, shadow caster ids and normal maps.
        let sprites_start = std::time::Instant::now();
        let mut verts = std::mem::take(&mut self.sprite_verts);
        verts.clear();
        {
            let cam_fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]);
            let order = crate::sprites::draw_2d_order(scene, vp.camera_pos, cam_fwd, vp);
            let epoch = db.resolve_epoch();
            if self.sprite_textures.0 != epoch || self.sprite_textures.1.len() > 2 * order.len() + 1024 {
                self.sprite_textures.0 = epoch;
                self.sprite_textures.1.clear();
            }
            let lights2d = if order.is_empty() { None } else { self.prepare_lights2d(db, scene, vp, &frustum) };
            let mut lit_verts: Vec<SpriteLitVertex> = Vec::new();
            let mut lit_batches: Vec<LitBatch> = Vec::new();
            let mut batches: Vec<crate::tilemaps::SpriteBatch> = Vec::new();
            let now = crate::tilemaps::now();
            for id in order {
                let go = scene.component_owner(id).expect("live");
                if self.is_hidden(scene, go, vp.hidden, vp.culling_mask) {
                    continue;
                }
                if let Some(tr) = scene.get_as::<TilemapRenderer>(id) {
                    // Tilemap: one quad per cell, batched by texture.
                    let layer = crate::sprites::sorting_layer_index(&vp.sorting_layers, &tr.sorting_layer) as f32;
                    let (v0, b0) = (verts.len(), batches.len());
                    let t = &mut self.tilemaps;
                    crate::tilemaps::append_tilemap(t, db, scene, id, now, &frustum, &mut verts, &mut batches);
                    if lights2d.is_some() && verts.len() > v0 {
                        let axis = world_axis(&scene.local_to_world(go), 1.0, 1.0);
                        // The new vertices by batch (the first may continue the batch before).
                        let mut start: usize = batches[..b0.saturating_sub(1)].iter().map(|b| b.2 as usize).sum();
                        for (tex, point, count) in batches[b0.saturating_sub(1)..].iter().cloned() {
                            let (a, b) = (start.max(v0), start + count as usize);
                            start = b;
                            if a >= b {
                                continue;
                            }
                            lit_verts.extend(verts[a..b].iter().map(|v| lit_vertex(v, axis)));
                            push_lit(&mut lit_batches, LitBatch::new(tex, point, (b - a) as u32, layer, 0.0));
                        }
                    }
                    continue;
                }
                let world = scene.local_to_world(go);
                let sp = scene.get_as::<SpriteRenderer>(id).expect("found");
                let tex = self.sprite_texture(db, id, &sp.sprite);
                let (cols, rows) = (sp.columns.max(1), sp.rows.max(1));
                let (w, h) = lights2d::sprite_size(tex.as_ref(), sp);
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
                if !frustum.intersects_aabb(&Aabb::from_points(q)) {
                    continue; // off screen
                }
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
                if let Some(l2d) = &lights2d {
                    let flip = |f: bool| if f { -1.0 } else { 1.0 };
                    let axis = world_axis(&world, flip(sp.flip_x), flip(sp.flip_y));
                    lit_verts.extend(verts[verts.len() - 6..].iter().map(|v| lit_vertex(v, axis)));
                    let layer = crate::sprites::sorting_layer_index(&vp.sorting_layers, &sp.sorting_layer) as f32;
                    let caster = l2d.no_self_shadow.get(&go).copied().unwrap_or(0.0);
                    push_lit(&mut lit_batches, LitBatch::new(tex.clone(), point, 6, layer, caster));
                }
                match batches.last_mut() {
                    Some(b) if b.1 == point && b.0.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) => {
                        b.2 += 6
                    }
                    _ => batches.push((tex, point, 6)),
                }
            }
            if let Some(l2d) = lights2d.filter(|_| !lit_verts.is_empty()) {
                self.draw_lit_sprites(db, &mut main, frame_ref, main_format, &l2d, &lit_verts, lit_batches);
            } else if !verts.is_empty() {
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
                        stencil: 0,
                        indirect: None,
                        pipeline: pipeline.clone(),
                        bind_group,
                        offsets,
                        vbs: smallvec![stream.clone()],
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

        self.sprite_verts = verts;
        cpu_track("CPU.Sprites", sprites_start);

        // ---- particles: billboards after all geometry, depth tested but not written
        let particles_start = std::time::Instant::now();
        if vp.particles {
            // One instance per particle: the vertex shader turns its quad to the camera along these axes.
            let billboard = cb::BillboardCb {
                right: [vp.view.m[0][0], vp.view.m[1][0], vp.view.m[2][0], 0.0],
                up: [vp.view.m[0][1], vp.view.m[1][1], vp.view.m[2][1], 0.0],
            };
            let mut billboard_ref = None;
            let mut insts = std::mem::take(&mut self.particle_instances);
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
                insts.clear();
                insts.extend(sys.particles.iter().map(|p| {
                    let t = clamp(p.age / p.lifetime, 0.0, 1.0);
                    let c = Color::rgba(
                        lerp(p.color0.r, p.color1.r, t),
                        lerp(p.color0.g, p.color1.g, t),
                        lerp(p.color0.b, p.color1.b, t),
                        lerp(p.color0.a, p.color1.a, t),
                    );
                    let half = 0.5 * p.size * lerp(1.0, sys.size_end, t);
                    let centre = if sys.world_space { p.position } else { world.transform_point(p.position) };
                    cb::ParticleInstance {
                        centre: [centre.x, centre.y, centre.z, half],
                        color: [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b), c.a],
                        angle: p.rotation * DEG2RAD,
                    }
                }));
                let (blend, tex_ref) =
                    (sys.blend, if sys.texture.is_empty() { "builtin:Soft".to_owned() } else { sys.texture.clone() });
                let texture_name =
                    if sys.texture.is_empty() { "Soft (builtin)".to_owned() } else { sys.texture.clone() };
                let name = scene.get(go).map_or_else(String::new, |g| g.name.clone());
                let n = insts.len() as i32 * 6;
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
                let stream = self.push_stream(bytemuck::cast_slice(&insts));
                let billboard_ref = *billboard_ref.get_or_insert_with(|| self.push_cb(&billboard));
                let program = self.programs.particle_billboard.clone();
                let mut key =
                    PipelineKey::new(&program, VertexKind::ParticleInstance, Some(main_format), Some(DEPTH_FORMAT));
                key.cull = None;
                key.depth_mode = DepthMode::Test;
                key.blend = if blend == 1 { Blend::Additive } else { Blend::Alpha };
                let pipeline = self.pipeline(&program, &key);
                let binds = Binds::default()
                    .cb(0, frame_ref)
                    .cb(6, billboard_ref)
                    .tex(0, &view)
                    .sam(2, &self.samplers.ui.clone());
                let (bind_group, offsets) = self.bind(&program, &binds);
                main.push(Prepared {
                    stencil: 0,
                    indirect: None,
                    pipeline,
                    bind_group,
                    offsets,
                    vbs: smallvec![stream],
                    ib: None,
                    count: 6,
                    first: 0,
                    instances: 0..insts.len() as u32,
                    scissor: None,
                });
                self.stats.draw_calls += 1;
            }
            self.particle_instances = insts;
        }

        // ---- visual effects (simulated by update_effects, once per frame)
        if vp.particles {
            self.draw_effects(db, scene, vp, frame_ref, main_format, &mut main);
        }
        cpu_track("CPU.Particles", particles_start);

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
            // Both lists keep their capacity across frames (taken for the upload, put back after).
            let depth_count = self.lines_depth.len() as u32;
            self.lines_depth.append(&mut self.lines_overlay);
            let all = std::mem::take(&mut self.lines_depth);
            let stream = self.push_stream(bytemuck::cast_slice(&all));
            let all_count = all.len() as u32;
            self.lines_depth = all;
            let program = self.programs.line.clone();
            let (bind_group, offsets) = self.bind(&program, &Binds::default().cb(0, frame_ref));
            for (first, count, depth) in
                [(0, depth_count, DepthMode::Test), (depth_count, all_count - depth_count, DepthMode::Off)]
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
                    stencil: 0,
                    indirect: None,
                    pipeline,
                    bind_group: bind_group.clone(),
                    offsets: offsets.clone(),
                    vbs: smallvec![stream.clone()],
                    ib: None,
                    count,
                    first,
                    instances: 0..1,
                    scissor: None,
                });
            }
        }
        // A view without debug lines leaves them for the next view that draws them (a camera into a render texture
        // before the game camera).
        if vp.draw_debug_lines || self.lines_depth.len() + self.lines_overlay.len() > 1 << 20 {
            self.lines_depth.clear();
            self.lines_overlay.clear();
        }
        sections.push(Section { track: "GPU.Lines", range: lines_first..main.len() });
        cpu_track("CPU.Lines", lines_start);

        // ---- record the main pass
        let record_start = std::time::Instant::now();
        if vp.keep_color && post_on {
            // Post-processing of this camera works on the image of the cameras before it.
            let (program, cbr) = (self.programs.copy.clone(), self.push_cb(&cb::PostCb::zeroed()));
            let source = rt.srgb_view.clone();
            self.post_pass(
                &mut enc,
                &program,
                &main_view,
                HDR_FORMAT,
                cbr,
                [Some(&source), None, None, None, None, None],
            );
        }
        {
            // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
            let lin = |c: f32| c.max(0.0).powf(2.2) as f64;
            let cc = vp.clear_color;
            let color_load = if vp.keep_color {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(wgpu::Color { r: lin(cc.r), g: lin(cc.g), b: lin(cc.b), a: 1.0 })
            };
            let depth_load = if vp.keep_depth { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(1.0) };
            let stencil_load = if vp.keep_depth { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(0) };
            let timing = self.pass_timing("GPU.Main");
            // The g-buffer targets of the pass: cleared at its start, kept when it goes on after a GrabPass.
            let g_views = [gbuffer.as_ref(), gi_targets.as_ref().map(|t| &t.0), gi_targets.as_ref().map(|t| &t.1)];
            let targets = 1 + g_views.iter().flatten().count();
            let g_attachment = |k: usize, first: bool| {
                g_views[k].map(|g| wgpu::RenderPassColorAttachment {
                    view: &g.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if first { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                        store: wgpu::StoreOp::Store,
                    },
                })
            };
            // Visual effects drawn back to front: their particles sorted for this view first.
            let sorts = std::mem::take(&mut self.vfx_sorts);
            if !sorts.is_empty() {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("vfx sort"),
                    timestamp_writes: None,
                });
                for (pipeline, group, offsets, groups) in &sorts {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, group, offsets);
                    pass.dispatch_workgroups((*groups).min(65535), groups.div_ceil(65535), 1);
                }
            }
            self.run_instance_culls(&mut enc);
            let split = self.occlusion_upload(&view_proj);
            if split {
                // Occlusion culling: first what was seen last frame, then what its depth does not hide.
                self.occlusion_early(&mut enc);
                let early = self.pass_timing("GPU.Main");
                let attachments = [
                    Some(wgpu::RenderPassColorAttachment {
                        view: &main_view.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                    }),
                    g_attachment(0, true),
                    g_attachment(1, true),
                    g_attachment(2, true),
                ];
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("main early"),
                    color_attachments: &attachments[..targets],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &rt.depth_target.view,
                        depth_ops: Some(wgpu::Operations { load: depth_load, store: wgpu::StoreOp::Store }),
                        stencil_ops: Some(wgpu::Operations { load: stencil_load, store: wgpu::StoreOp::Store }),
                    }),
                    timestamp_writes: timestamp_writes(&early),
                    ..Default::default()
                });
                let early_draws = &main[..opaque_range.end];
                if self.timers.inside_passes() {
                    let track = [Section { track: "GPU.Opaque", range: opaque_range.clone() }];
                    replay_sections(&mut pass, early_draws, 0, &track, &mut self.timers);
                } else {
                    replay(&mut pass, early_draws);
                }
                drop(pass);
                self.occlusion_late(&mut enc);
            }
            // What the pass goes on with: all of it, or what the first part left.
            let (color_load, depth_load, stencil_load, rest) = if split {
                (wgpu::LoadOp::Load, wgpu::LoadOp::Load, wgpu::LoadOp::Load, opaque_range.end)
            } else {
                (color_load, depth_load, stencil_load, 0)
            };
            let grabs = std::mem::take(&mut self.grab_points);
            if grabs.is_empty() {
                let attachments = [
                    Some(wgpu::RenderPassColorAttachment {
                        view: &main_view.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: color_load, store: wgpu::StoreOp::Store },
                    }),
                    g_attachment(0, !split),
                    g_attachment(1, !split),
                    g_attachment(2, !split),
                ];
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("main"),
                    color_attachments: &attachments[..targets],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &rt.depth_target.view,
                        depth_ops: Some(wgpu::Operations { load: depth_load, store: wgpu::StoreOp::Store }),
                        stencil_ops: Some(wgpu::Operations { load: stencil_load, store: wgpu::StoreOp::Store }),
                    }),
                    timestamp_writes: timestamp_writes(&timing),
                    ..Default::default()
                });
                if split {
                    replay_late(&mut pass, &main[opaque_range.clone()]);
                }
                if self.timers.inside_passes() {
                    replay_sections(&mut pass, &main, rest, &sections, &mut self.timers);
                } else {
                    replay(&mut pass, &main[rest..]);
                }
            } else {
                // GrabPass: the main pass stops before each grab, the target is copied into the grab texture, and the
                // pass goes on from what it holds.
                let mut start = rest;
                for k in 0..=grabs.len() {
                    let end = grabs.get(k).map_or(main.len(), |g| g.0.min(main.len()));
                    let first = k == 0;
                    let keep = |l: wgpu::LoadOp<f32>| if first { l } else { wgpu::LoadOp::Load };
                    let attachments = [
                        Some(wgpu::RenderPassColorAttachment {
                            view: &main_view.view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: if first { color_load } else { wgpu::LoadOp::Load },
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        g_attachment(0, first && !split),
                        g_attachment(1, first && !split),
                        g_attachment(2, first && !split),
                    ];
                    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("main"),
                        color_attachments: &attachments[..targets],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &rt.depth_target.view,
                            depth_ops: Some(wgpu::Operations { load: keep(depth_load), store: wgpu::StoreOp::Store }),
                            stencil_ops: Some(wgpu::Operations {
                                load: if first { stencil_load } else { wgpu::LoadOp::Load },
                                store: wgpu::StoreOp::Store,
                            }),
                        }),
                        timestamp_writes: if first { timestamp_writes(&timing) } else { None },
                        ..Default::default()
                    });
                    if first && split {
                        replay_late(&mut pass, &main[opaque_range.clone()]);
                    }
                    replay(&mut pass, &main[start..end]);
                    drop(pass);
                    if let Some((_, name)) = grabs.get(k)
                        && let Some((tex, ..)) = self.grab_textures.get(name)
                    {
                        enc.copy_texture_to_texture(
                            main_view.view.texture().as_image_copy(),
                            tex.as_image_copy(),
                            wgpu::Extent3d { width: rt.width, height: rt.height, depth_or_array_layers: 1 },
                        );
                    }
                    start = end;
                }
            }
        }
        main.clear();
        self.main_draws = main;
        self.gbuffer_pass = false;
        self.gi_pass = false;
        if vp.particles {
            // Depth collisions of visual effects use what this view saw.
            self.vfx_depth = Some((rt.depth_view.clone(), vp.view * vp.proj, rt.width, rt.height));
        }
        cpu_track("CPU.Record", record_start);
        if vp.post.enabled {
            // What the view asks for, not what this frame ran: a frame debugger stop before this event turns them off.
            let lit = draw_mode == DrawMode::Shaded;
            let gi = lit && vp.post.ssrtgi && !self.opengl;
            let mut effects = "tonemap".to_owned();
            for (on, name) in [
                (vp.post.bloom, ", bloom"),
                (vp.post.ssao && !gi, ", AO"),
                (gi, ", SSRTGI"),
                (vp.post.dof, ", depth of field"),
                (vp.post.motion_blur, ", motion blur"),
                (lit && self.ssr_on(&vp.post), ", SSR"),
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
                self.capture.posts[capture_view] = index;
            }
            if post_on && keep {
                let _p = zengine_platform::profile!("Render.Post");
                let start = std::time::Instant::now();
                let gi = gi_targets.map(|(indirect, diffuse)| GiInputs {
                    indirect,
                    diffuse,
                    frame: frame_ref,
                    probes: gi_views.clone(),
                });
                self.run_post_process(&mut enc, vp, rt, &main_view, gbuffer.as_ref(), gi.as_ref());
                cpu_track("CPU.PostProcess", start);
            }
        }
        if vp.fxaa {
            self.run_fxaa(&mut enc, rt);
        }
        self.capture.publish();
        self.custom_frame.clear(); // its constants live until the submit
        let submit_start = std::time::Instant::now();
        self.submit(enc);
        self.end_occlusion(rt);
        cpu_track("CPU.Submit", submit_start);
        rt.prev_view_proj = view_proj;
        rt.has_prev = true;
        if vp.history != 0 {
            if self.history.len() > 256 {
                self.history.clear(); // ids of cameras that are gone
            }
            self.history.insert(vp.history, view_proj);
        }
    }

    /// A camera drawing into the part `rect` of `rt`: it renders into a scratch target of that size (post-processing
    /// stays inside the rect), which is then copied into place. Depth Only and Don't Clear start from the rect's
    /// colour; the depth of the cameras before is not kept.
    fn render_viewport(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        rect: [u32; 4],
    ) {
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 {
            return;
        }
        let device = self.gpu.device.clone();
        let mut sub = self
            .viewport_rt
            .take()
            .filter(|t| (t.width, t.height) == (w, h))
            .unwrap_or_else(|| RenderTarget::new(&device, w, h));
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        fn at(texture: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            }
        }
        if vp.keep_color {
            let mut enc = device.create_command_encoder(&Default::default());
            enc.copy_texture_to_texture(at(&rt.color, x, y), at(&sub.color, 0, 0), size);
            self.gpu.queue.submit([enc.finish()]);
        }
        let inner = ViewParams { viewport: None, keep_depth: false, ..vp.clone() };
        sub.has_prev = false; // the scratch target is shared: history only through `vp.history`
        self.render_scene(db, scene, &inner, &mut sub);
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_texture(at(&sub.color, 0, 0), at(&rt.color, x, y), size);
        self.gpu.queue.submit([enc.finish()]);
        self.viewport_rt = Some(sub);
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

    /// Bind group of a compute program (constant buffers with dynamic offsets, storage buffers, acceleration
    /// structures).
    pub(crate) fn bind_compute(&mut self, program: &Program, binds: &ComputeBinds) -> (wgpu::BindGroup, Vec<u32>) {
        let mut offsets = Vec::new();
        /// A constant buffer (arena chunk, size), a storage buffer or an acceleration structure.
        enum Src {
            Cb(u32, u64),
            Storage(wgpu::Buffer),
            Tlas(Arc<wgpu::Tlas>),
            Texture(View),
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
                        .unwrap_or_else(|| self.zero_cb(*size as usize));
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
                BindKind::AccelerationStructure => {
                    if let Some((_, t)) = binds.tlas.iter().find(|(reg, _)| *reg == b.binding) {
                        entries_src.push((b.binding, Src::Tlas(t.clone())));
                    }
                }
                BindKind::Texture { .. } => {
                    let view = binds
                        .textures
                        .iter()
                        .find(|(reg, _)| *reg == b.binding)
                        .map_or_else(|| self.fallbacks.white.clone(), |(_, v)| v.clone());
                    entries_src.push((b.binding, Src::Texture(view)));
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
                    Src::Tlas(t) => t.as_binding(),
                    Src::Texture(v) => wgpu::BindingResource::TextureView(&v.view),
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
        pass: usize,
        active: &[String],
    ) -> Option<Arc<CustomProgram>> {
        let key = custom::variant_key(shader_ref, self.shaders.stamp(db, shader_ref), pass, active);
        let targets = active.iter().any(|k| k == custom::GBUFFER_TARGETS);
        let lightmap = active.iter().any(|k| k == custom::LIGHTMAP);
        if let Some(p) = self.custom.get(&key) {
            return p.clone();
        }
        let built = match custom::build(&self.gpu.device, db, s, pass, active) {
            Ok(p) => {
                if !targets {
                    self.shader_errors.remove(&s.path);
                }
                Some(Arc::new(p))
            }
            // The g-buffer variants are optional: draws without one take the plain variant.
            Err(e) if targets => {
                if e != custom::NO_GBUFFER_VARIANT {
                    log_warn!("Shader '{}' is drawn without its g-buffer targets:\n{e}", s.name);
                }
                None
            }
            // So are the lightmap variants: lightmapped objects then take the probes' light.
            Err(e) if lightmap => {
                log_warn!("Shader '{}' draws lightmapped objects without their lightmaps:\n{e}", s.name);
                None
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

    /// What draws of material `mat` with shader `s` and renderer keywords `keywords` share in a frame: programs and
    /// pipelines of the passes drawn into `color` (None: of the ShadowCaster pass into shadow maps), property
    /// constants and textures. None when the shader cannot be used. `lightmapped`: for an object with a lightmap,
    /// drawn with it by the passes that take one ([`custom::takes_lightmap`]).
    #[allow(clippy::too_many_arguments)]
    fn custom_material(
        &mut self,
        db: &mut AssetDatabase,
        s: &ShaderAsset,
        mat: &Material,
        keywords: &[String],
        color: Option<wgpu::TextureFormat>,
        instanced: bool,
        lightmapped: bool,
    ) -> Option<Arc<CustomMaterial>> {
        let indices: Vec<usize> = match color {
            Some(_) => s.forward_passes().map(|(i, _)| i).collect(),
            None => s.shadow_caster().map(|(i, _)| i).into_iter().collect(),
        };
        // GrabPasses: before the forward passes that follow them.
        let grabs: Vec<(usize, String, bool)> = match color {
            Some(_) => s
                .passes
                .iter()
                .enumerate()
                .filter(|(_, p)| !p.grab.is_empty())
                .map(|(i, p)| (indices.iter().filter(|&&f| f < i).count(), p.grab.clone(), p.grab_each))
                .collect(),
            None => Vec::new(),
        };
        if indices.is_empty() {
            return None;
        }
        let mut passes = Vec::with_capacity(indices.len());
        for i in indices {
            // A build's player draws with the variants it shipped (the closest one for stripped keywords).
            let mut active =
                crate::precompile::shipped_variant(&s.path, i, custom::active_keywords(s, i, mat, keywords));
            // Virtual texture properties as ordinary textures where the device cannot do virtual texturing.
            if !self.supports_virtual_textures() && s.properties.iter().any(|p| p.virtual_texture) {
                active.push("ZE_VT_FALLBACK".into());
            }
            if instanced {
                active.push(custom::INSTANCING.into());
            }
            let p = &s.passes[i];
            // A lightmapped object: the lightmap variant, the plain one when it does not build.
            let tries: &[bool] =
                if lightmapped && color.is_some() && custom::takes_lightmap(s, p) { &[true, false] } else { &[false] };
            let mut cp = None;
            for &lightmap in tries {
                let mut base = active.clone();
                if lightmap {
                    base.push(custom::LIGHTMAP.into());
                }
                // Into the main pass: the variant that writes the surface's g-buffer targets where the pass has one.
                if color.is_some() && self.gbuffer_pass && custom::takes_gbuffer(p) {
                    let mut with = base.clone();
                    with.push(custom::GBUFFER_TARGETS.into());
                    if self.gi_pass {
                        with.push(custom::GI_TARGETS.into());
                    }
                    cp = self.custom_program(db, &mat.shader, s, i, &with);
                }
                if cp.is_none() {
                    cp = self.custom_program(db, &mat.shader, s, i, &base);
                }
                if cp.is_some() {
                    break;
                }
            }
            let cp = cp?;
            let depth = if color.is_some() { DEPTH_FORMAT } else { SHADOW_FORMAT };
            let vertex = match (cp.instance.filter(|_| instanced), cp.lightmap) {
                (Some(rows), _) => VertexKind::MeshMappedInstanced(cp.inputs, rows),
                (None, Some(uv)) => VertexKind::MeshMappedLightmapped(cp.inputs, uv),
                (None, None) => VertexKind::MeshMapped(cp.inputs),
            };
            let mut key = PipelineKey::new(&cp.program, vertex, color, Some(depth));
            key.cull = match p.cull {
                0 => None,
                1 => Some(wgpu::Face::Front),
                _ => Some(wgpu::Face::Back),
            };
            key.blend = match p.blend {
                1 => Blend::Alpha,
                2 => Blend::Additive,
                3 => Blend::Premultiplied,
                _ => Blend::Opaque,
            };
            key.depth_mode = match (p.ztest, p.zwrite) {
                (0, true) => DepthMode::TestWrite,
                (0, false) => DepthMode::Test,
                (1, true) => DepthMode::AlwaysWrite,
                (1, false) => DepthMode::Off,
                (z, write) => DepthMode::Compare(ZTEST_COMPARE[z.clamp(0, 7) as usize], write),
            };
            key.color_mask = p.color_mask;
            // Stencil: numbers or material properties; the reference value goes with each draw.
            let mut stencil_ref = 0;
            if let (Some(st), Some(_)) = (&p.stencil, color) {
                let n = |v: &crate::shader::StencilValue| custom::stencil_number(s, mat, v);
                stencil_ref = n(&st.reference) & 255;
                if n(&st.comp) != 0 {
                    key.stencil = Some(crate::program::StencilKey::from_unity(
                        n(&st.comp),
                        n(&st.pass),
                        n(&st.fail),
                        n(&st.zfail),
                        n(&st.read_mask),
                        n(&st.write_mask),
                    ));
                }
            }
            key.depth_bias = p.offset[1] as i32;
            key.slope_bias_milli = (p.offset[0] * 1000.0) as i32;
            if color.is_none() {
                // Shadow maps: the casters' bias on top, the fragment stage kept for clip().
                key.blend = Blend::Opaque;
                key.depth_bias += SHADOW_BIAS;
                key.slope_bias_milli += SHADOW_SLOPE_BIAS_MILLI;
                key.depth_only_fragment = true;
            }
            let pipeline = self.pipeline(&cp.program, &key);
            passes.push((cp, pipeline, stencil_ref));
        }
        let (mut values, textures) = custom::property_values(s, mat, None);
        let textures = self.custom_textures(db, s, &textures, &mut values);
        let props = self.uniforms.push(&self.gpu.device, bytemuck::cast_slice(&values), 0);
        let lightmap = passes.iter().any(|(cp, _, _)| cp.lightmap.is_some());
        Some(Arc::new(CustomMaterial { passes, props, textures, grabs, lightmap }))
    }

    /// [`Self::custom_material`] of draw `rec`, once per material, shader, renderer keywords and target per frame.
    #[allow(clippy::too_many_arguments)]
    fn frame_custom_material(
        &mut self,
        db: &mut AssetDatabase,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        rec: usize,
        color: Option<wgpu::TextureFormat>,
        instanced: bool,
        lightmapped: bool,
    ) -> Option<Arc<CustomMaterial>> {
        let key = (Arc::as_ptr(mat) as usize, Arc::as_ptr(s) as usize, color.is_none(), instanced, lightmapped);
        let keywords = &self.draws[rec].keywords;
        let cached =
            self.custom_frame.get(&key).and_then(|v| v.iter().find(|(k, _)| k == keywords)).map(|e| e.1.clone());
        match cached {
            Some(c) => c,
            None => {
                let keywords = keywords.clone();
                let c = self.custom_material(db, s, mat, &keywords, color, instanced, lightmapped);
                self.custom_frame.entry(key).or_default().push((keywords, c.clone()));
                c
            }
        }
    }

    /// The constants of draw `rec` with a custom shader: object constants (with the lightmap rectangle of a
    /// lightmapped draw), and the property constants and textures of its renderer block (the material's without one).
    fn custom_object(
        &mut self,
        db: &mut AssetDatabase,
        s: &ShaderAsset,
        mat: &Material,
        rec: usize,
        cm: &CustomMaterial,
        lightmap: Option<[f32; 4]>,
    ) -> (UniformRef, UniformRef, Option<CustomTextures>) {
        let r = &self.draws[rec];
        let mut o = ObjectCb::zeroed();
        o.world = cb::mat(&r.world);
        o.world_inv_t = cb::mat(&r.normal);
        o.tint = cb::color(r.tint);
        o.lod_fade = [1.0, 0.0, if r.receive_shadows { 0.0 } else { 1.0 }, if lightmap.is_some() { 1.0 } else { 0.0 }];
        if let Some(st) = lightmap {
            o.lightmap_st = st;
        }
        let obj_ref = self.push_cb(&o);
        // A per-renderer property block: this draw's own constants and textures.
        let own = self.draws[rec].block.as_ref().map(|block| custom::property_values(s, mat, Some(block)));
        match own {
            Some((mut values, textures)) => {
                let textures = self.custom_textures(db, s, &textures, &mut values);
                let props = self.uniforms.push(&self.gpu.device, bytemuck::cast_slice(&values), 0);
                (obj_ref, props, Some(textures))
            }
            None => (obj_ref, cm.props, None),
        }
    }

    /// The instance stream of records `recs`, for this frame.
    fn push_instances(&mut self, recs: &[usize]) -> (wgpu::Buffer, u64) {
        let mut inst = std::mem::take(&mut self.shadow_instances);
        inst.clear();
        inst.extend(recs.iter().map(|&i| InstanceData::new(&self.draws[i].world, Some(&self.draws[i].normal))));
        let stream = self.push_stream(bytemuck::cast_slice(&inst));
        self.shadow_instances = inst;
        stream
    }

    /// The object constants an instanced run of custom shader draws shares (`rec`: one of them).
    fn push_run_object(&mut self, rec: usize) -> UniformRef {
        let r = &self.draws[rec];
        let mut o = ObjectCb::zeroed();
        o.tint = cb::color(r.tint);
        o.lod_fade = [1.0, 0.0, if r.receive_shadows { 0.0 } else { 1.0 }, 0.0];
        self.push_cb(&o)
    }

    /// What a shadow map binds for the built-in cutout material `mat`, once per view.
    fn prepare_cutout_caster(&mut self, db: &mut AssetDatabase, mat: &Arc<Material>) {
        let key = Arc::as_ptr(mat) as usize;
        if self.cutouts.contains_key(&key) {
            return;
        }
        let mut m = MaterialCb::zeroed();
        m.color = cb::color(mat.color);
        m.tiling = [mat.tiling.x, mat.tiling.y, 0.0, 0.0];
        m.misc2 = [mat.blend_mode as f32, mat.cutoff, 0.0, 0.0];
        let (mut albedo, mut sampler) = (self.fallbacks.white.clone(), self.samplers.linear.clone());
        if !mat.albedo_map.is_empty()
            && let Some(t) = db.load_texture(&mat.albedo_map)
            && let Some(g) = self.gpu_texture(&t)
        {
            albedo = g.view.clone();
            m.misc[3] = 1.0;
            sampler = self.samplers.for_texture(&self.gpu.device, &t);
        }
        let material = self.push_cb(&m);
        self.cutouts.insert(key, CutoutCaster { material, albedo, sampler });
    }

    /// The view's shadow casters whose shaders have a ShadowCaster pass (skinned ones keep the built-in caster), those
    /// whose shaders cast no shadows (neither a ShadowCaster pass nor a Fallback), and built-in cutout materials.
    fn prepare_casters(&mut self, db: &mut AssetDatabase) {
        self.casters.clear();
        self.no_shadow.clear();
        self.two_sided.clear();
        self.cutouts.clear();
        let mut shader_of: FastMap<usize, Option<Arc<ShaderAsset>>> = FastMap::default();
        for k in 0..self.frame_draws.len() {
            let i = self.frame_draws[k];
            let r = &self.draws[i];
            if !r.cast_shadows {
                continue;
            }
            let skinned = r.skin.is_some();
            let Some(mat) = r.mat.clone() else { continue };
            if mat.double_sided {
                self.two_sided.insert(i);
            }
            // A shader that cannot be used is drawn by the built-in path, shadows included.
            let shader = if Material::is_custom_shader(&mat.shader) {
                let shaders = &mut self.shaders;
                shader_of.entry(Arc::as_ptr(&mat) as usize).or_insert_with(|| shaders.load(db, &mat.shader)).clone()
            } else {
                None
            };
            let Some(s) = shader.filter(|s| s.errors.is_empty()) else {
                if mat.blend_mode == 1 {
                    self.prepare_cutout_caster(db, &mat);
                }
                continue;
            };
            if !s.casts_shadows() {
                self.no_shadow.insert(i);
                continue;
            }
            if skinned || s.shadow_caster().is_none() {
                continue;
            }
            let instanced = self.draws[i].block.is_none() && s.shadow_caster().is_some_and(|(_, p)| p.instancing);
            let Some(material) = self.frame_custom_material(db, &s, &mat, i, None, instanced, false) else { continue };
            let caster = if instanced {
                let props = material.props;
                CasterDraw { material, object: None, props, textures: None }
            } else {
                let (object, props, textures) = self.custom_object(db, &s, &mat, i, &material, None);
                CasterDraw { material, object: Some(object), props, textures }
            };
            self.casters.insert(i, caster);
        }
    }

    /// Views and samplers of a custom shader's texture properties (t4.. / s4..), from [`custom::property_values`].
    /// Virtual texture properties bind their page tables (and the tile cache once) and write their constants into
    /// `values`.
    fn custom_textures(
        &mut self,
        db: &mut AssetDatabase,
        s: &ShaderAsset,
        textures: &[String],
        values: &mut [f32],
    ) -> CustomTextures {
        let mut out = Vec::with_capacity(textures.len() + 2);
        let virtual_props: Vec<bool> = s
            .properties
            .iter()
            .filter(|p| p.prop_type == crate::shader::PropertyType::Texture)
            .map(|p| p.virtual_texture)
            .collect();
        let vt_on = self.supports_virtual_textures();
        let (mut vt_index, vt_base) = (0, s.properties.len().max(1) * 4);
        for (i, t) in textures.iter().enumerate() {
            let reg = 4 + i as u32;
            if virtual_props.get(i) == Some(&true) {
                vt_index += 1;
                if vt_on {
                    let tex = match t.strip_prefix("default:") {
                        Some(d) => Some(self.vt_default(d)),
                        None => db.load_texture(t),
                    };
                    // Compressed textures cannot be virtual: white instead.
                    let vt = tex.and_then(|t| self.virtual_texture(&t)).or_else(|| {
                        let white = self.vt_default("white");
                        self.virtual_texture(&white)
                    });
                    if let Some((view, params)) = vt {
                        let at = vt_base + (vt_index - 1) * 4;
                        if let Some(v) = values.get_mut(at..at + 4) {
                            v.copy_from_slice(&params);
                        }
                        out.push((reg, view, self.samplers.linear.clone()));
                    }
                    continue;
                }
            }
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
            out.push((reg, view, sampler));
        }
        if vt_on
            && vt_index > 0
            && let Some((srgb, linear, _)) = self.vt_shared()
        {
            let reg = crate::shader::VT_CACHE_REGISTER;
            out.push((reg, srgb, self.samplers.ui.clone()));
            out.push((reg + 1, linear, self.samplers.ui.clone()));
        }
        out
    }

    /// The feedback buffer of virtual textures (u1) in `binds`, when there is one.
    fn bind_vt_feedback(&self, mut binds: Binds) -> Binds {
        if let Some((_, _, (id, buffer))) = self.vt_shared() {
            binds.storage.push((UAV_BASE + crate::shader::VT_FEEDBACK_UAV, id, buffer));
        }
        binds
    }

    /// One draw with a material's own shader (each of its forward passes); false when the shader cannot be used
    /// (the built-in path draws it). `lightmaps`: whether a lightmapped object is drawn with its lightmap (shaded
    /// views).
    #[allow(clippy::too_many_arguments)]
    fn prepare_custom(
        &mut self,
        db: &mut AssetDatabase,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        run: &[usize],
        color: wgpu::TextureFormat,
        shared: &dyn Fn(Binds) -> Binds,
        transparent: bool,
        lightmaps: bool,
        out: &mut Vec<Prepared>,
    ) -> bool {
        let rec = run[0];
        let n = run.len();
        let instanced = n > 1;
        // Static objects baked with lightmaps (never instanced: each has its own lightmap rectangle).
        let r = &self.draws[rec];
        let lightmapped = if lightmaps && n == 1 && r.instances.is_none() && r.skin.is_none() {
            let (go, mesh) = (r.go, r.mesh.clone());
            self.lightmap_of(db, go, &mesh)
        } else {
            None
        };
        let Some(cm) = self.frame_custom_material(db, s, mat, rec, Some(color), instanced, lightmapped.is_some())
        else {
            return false;
        };
        // Drawn with the lightmap only when a pass takes it (the lightmap mesh splits vertices at the UV seams).
        let lightmapped = lightmapped.filter(|_| cm.lightmap);
        let tris = (self.draws[rec].mesh.indices.len() / 3) as i32;
        let gpu = match &lightmapped {
            Some(lm) => lm.mesh.gpu.clone(),
            None => self.draws[rec].gpu.clone(),
        };
        let mut vbs: SmallVec<[(wgpu::Buffer, u64); 3]> = smallvec![(gpu.vb.clone(), 0)];
        if let Some(lm) = &lightmapped {
            vbs.push((lm.mesh.uv2.clone(), 0));
        }
        // Culled only when its order and depth state do not matter.
        let (indirect, stream) = if s.occludable(transparent) {
            self.occlusion_run(run.iter().copied(), gpu.index_count, transparent)
        } else {
            (None, None)
        };
        let (obj_ref, props_ref, own_textures) = if instanced {
            let stream = match stream {
                Some(stream) => stream,
                None => self.push_instances(run),
            };
            vbs.push(stream);
            (self.push_run_object(rec), cm.props, None)
        } else {
            self.custom_object(db, s, mat, rec, &cm, lightmapped.as_ref().map(|lm| lm.scale_offset))
        };
        let mut binds = shared(Binds::default())
            .cb(1, obj_ref)
            .cb(2, props_ref)
            .sam(0, &self.samplers.linear.clone())
            .sam(1, &self.samplers.shadow.clone());
        if let Some(lm) = &lightmapped {
            binds = binds.tex(24, &lm.atlas);
        }
        for (reg, view, sampler) in own_textures.as_ref().unwrap_or(&cm.textures) {
            binds = binds.tex(*reg, view).sam(*reg, sampler);
        }
        binds = self.bind_vt_feedback(binds);
        for (i, name) in s.grab_names().iter().enumerate() {
            let view = self.grab_view(name);
            let reg = crate::shader::GRAB_REGISTER + i as u32;
            binds = binds.tex(reg, &view).sam(reg, &self.samplers.ui.clone());
        }
        for (k, (cp, pipeline, stencil)) in cm.passes.iter().enumerate() {
            // The view so far is copied before this pass (named grabs: for the first object only).
            for (at, name, each) in &cm.grabs {
                if *at == k && (*each || !self.grabbed.contains(name)) {
                    self.grabbed.push(name.clone());
                    self.grab_points.push((out.len(), name.clone()));
                }
            }
            let (bind_group, offsets) = self.bind(&cp.program, &binds);
            out.push(Prepared {
                stencil: *stencil,
                indirect: indirect.clone(),
                pipeline: pipeline.clone(),
                bind_group,
                offsets,
                vbs: vbs.clone(),
                ib: Some(gpu.ib.clone()),
                count: gpu.index_count,
                first: 0,
                instances: 0..n as u32,
                scissor: None,
            });
            self.stats.draw_calls += 1;
            self.stats.triangles += tris * n as i32;
        }
        self.stats.objects += n as i32;
        true
    }

    /// The target views are drawn into before an upscale to `width` x `height` at `scale` (0.25..1): kept between
    /// frames; give it back with [`Renderer::put_low_res`].
    pub fn take_low_res(&mut self, width: u32, height: u32, scale: f32) -> RenderTarget {
        let s = scale.clamp(0.25, 1.0);
        let (w, h) = (((width as f32 * s).round() as u32).max(1), ((height as f32 * s).round() as u32).max(1));
        match self.low_res.take() {
            Some(rt) if (rt.width, rt.height) == (w, h) => rt,
            _ => RenderTarget::new(&self.gpu.device, w, h),
        }
    }

    pub fn put_low_res(&mut self, rt: RenderTarget) {
        self.low_res = Some(rt);
    }

    /// Upscales `src` into `dst`: AMD FidelityFX Super Resolution 1 (EASU, then RCAS sharpening by `sharpness`
    /// stops, 0 the sharpest) when `fsr`, else bilinear. Both hold encoded (sRGB) colours, as FSR expects.
    pub fn upscale(&mut self, src: &RenderTarget, dst: &RenderTarget, fsr: bool, sharpness: f32) {
        let mut enc =
            self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("upscale") });
        let mut p = cb::PostCb::zeroed();
        p.v[8..12].copy_from_slice(&[
            src.width as f32 / dst.width.max(1) as f32,
            src.height as f32 / dst.height.max(1) as f32,
            1.0 / src.width.max(1) as f32,
            1.0 / src.height.max(1) as f32,
        ]);
        p.v[12] = (-sharpness.max(0.0)).exp2();
        p.v[36..38].copy_from_slice(&[src.width as f32, src.height as f32]);
        let c = self.push_cb(&p);
        if fsr {
            let mid = match self.fsr_mid.take() {
                Some(rt) if (rt.width, rt.height) == (dst.width, dst.height) => rt,
                _ => RenderTarget::new(&self.gpu.device, dst.width, dst.height),
            };
            let (easu, rcas) = (self.programs.easu.clone(), self.programs.rcas.clone());
            self.post_pass(
                &mut enc,
                &easu,
                &mid.unorm_view,
                mid.unorm_format,
                c,
                [Some(&src.unorm_view), None, None, None, None, None],
            );
            // RCAS reads the upscaled image at its own size.
            let mut q = p;
            q.v[36..38].copy_from_slice(&[dst.width as f32, dst.height as f32]);
            let c2 = self.push_cb(&q);
            self.post_pass(
                &mut enc,
                &rcas,
                &dst.unorm_view,
                dst.unorm_format,
                c2,
                [Some(&mid.unorm_view), None, None, None, None, None],
            );
            self.fsr_mid = Some(mid);
        } else {
            let copy = self.programs.copy.clone();
            self.post_pass(
                &mut enc,
                &copy,
                &dst.unorm_view,
                dst.unorm_format,
                c,
                [Some(&src.unorm_view), None, None, None, None, None],
            );
        }
        self.submit(enc);
    }

    /// The GrabPass texture `name`, sized and formatted as the view's main target (sampled with its colour
    /// encoding).
    fn grab_view(&mut self, name: &str) -> View {
        let (format, w, h) = self.grab_target;
        if let Some((_, view, f, tw, th)) = self.grab_textures.get(name)
            && (*f, *tw, *th) == (format, w, h)
        {
            return view.clone();
        }
        // The sRGB main target is an RGBA8 texture drawn through its sRGB view: copied as RGBA8, sampled as sRGB
        // (on OpenGL, without views of other formats, it is an sRGB texture).
        let view_formats = !self.pipelines.downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let base = if format == COLOR_SRGB && view_formats { COLOR_FORMAT } else { format };
        let views = [COLOR_SRGB];
        let tex = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(name),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: base,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: if base != format { &views } else { &[] },
        });
        let view =
            View::new(tex.create_view(&wgpu::TextureViewDescriptor { format: Some(format), ..Default::default() }));
        self.grab_textures.insert(name.to_owned(), (tex, view.clone(), format, w, h));
        view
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
        let p = self.post_constants(vp, rt, flags, tx, ty, dx, dy);
        self.push_cb(&p)
    }

    #[allow(clippy::too_many_arguments)]
    fn post_constants(
        &self,
        vp: &ViewParams<'_>,
        rt: &RenderTarget,
        flags: (bool, bool, bool),
        tx: f32,
        ty: f32,
        dx: f32,
        dy: f32,
    ) -> cb::PostCb {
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
            flag(self.ssr_on(post) && self.post.ssr.is_some()),
            rt.width as f32,
            rt.height as f32,
            flag(post.auto_exposure),
            flag(post.ssr_half),
        ];
        p.inv_view_proj = cb::mat(&view_proj.inverse());
        p.view_proj = cb::mat(&view_proj);
        p.prev_view_proj = cb::mat(&prev);
        let ssr_steps = if post.ssr_half { 32.0 } else { 48.0 };
        p.p10 = [post.ssr_intensity, post.ssr_max_distance.max(0.1), post.ssr_thickness.max(0.001), ssr_steps];
        p
    }

    /// Whether a view gets its reflections: the out-of-the-box look does without them where it does without global
    /// illumination for the price of a frame (OpenGL, the web player); whoever asks for them gets them everywhere.
    fn ssr_on(&self, post: &PostSettings) -> bool {
        post.ssr && !(post.ssr_half && self.opengl)
    }

    /// One fullscreen pass into `target`: sources bound to t0..t4.
    fn post_pass(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        program: &Arc<Program>,
        target: &View,
        format: wgpu::TextureFormat,
        cbr: UniformRef,
        srcs: [Option<&View>; 6],
    ) {
        self.post_pass_with(enc, program, &[target], format, cbr, &srcs, Binds::default());
    }

    /// A fullscreen pass into one or two `targets`, with more bindings than [`Self::post_pass`] makes.
    #[allow(clippy::too_many_arguments)]
    fn post_pass_with(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        program: &Arc<Program>,
        targets: &[&View],
        format: wgpu::TextureFormat,
        cbr: UniformRef,
        srcs: &[Option<&View>],
        binds: Binds,
    ) {
        let mut key = PipelineKey::new(program, VertexKind::None, Some(format), None);
        key.cull = None;
        if targets.len() > 1 {
            key.gbuffer = Some(format);
            key.depth_mode = DepthMode::TestWrite; // what lets the second target be written
        }
        let pipeline = self.pipeline(program, &key);
        let mut binds = binds.cb(3, cbr).sam(2, &self.samplers.ui.clone());
        for (reg, s) in srcs.iter().enumerate() {
            if let Some(v) = s {
                binds = binds.tex(reg as u32, v);
            }
        }
        let (bind_group, offsets) = self.bind(program, &binds);
        let draw = Prepared {
            stencil: 0,
            indirect: None,
            pipeline,
            bind_group,
            offsets,
            vbs: SmallVec::new(),
            ib: None,
            count: 3,
            first: 0,
            instances: 0..1,
            scissor: None,
        };
        let timing = self.pass_timing("GPU.PostProcess");
        let attachments: SmallVec<[_; 2]> = targets
            .iter()
            .map(|target| {
                Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            })
            .collect();
        let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(&program.name),
            color_attachments: &attachments,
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
            self.post_pass(enc, &program, b, HDR_FORMAT, c, [Some(a), None, Some(&depth), None, None, None]);
            let c = self.post_params(vp, rt, flags, tx, ty, 0.0, 1.0);
            self.post_pass(enc, &program, a, HDR_FORMAT, c, [Some(b), None, Some(&depth), None, None, None]);
        }
    }

    /// Screen-space ray-traced global illumination: traces, denoises and returns the image with its indirect light
    /// corrected.
    fn run_global_illumination(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &View,
        gbuffer: &View,
        gi: &GiInputs,
    ) -> View {
        let device = self.gpu.device.clone();
        let post = &vp.post;
        let depth = rt.depth_view.clone();
        let (divisor, rays, steps) = post.ssrtgi_quality();
        let (w, h) = ((rt.width / divisor).max(1), (rt.height / divisor).max(1));

        // The history of this target and camera: its result is only good for what it was accumulated from.
        let history = match &mut rt.gi_history {
            Some(history) if (history.width, history.height) == (w, h) => history,
            slot => slot.insert(GiHistory {
                textures: std::array::from_fn(|_| std::array::from_fn(|_| gi_history_texture(&device, w, h))),
                width: w,
                height: h,
                current: 0,
                camera: vp.history,
                frames: 0,
            }),
        };
        if history.camera != vp.history {
            history.camera = vp.history;
            history.frames = 0;
        }
        let usable = post.ssrtgi_denoise && rt.has_prev && history.frames > 0;
        let frame = history.frames;
        history.frames = history.frames.wrapping_add(1).max(1);
        let read = history.current;
        let write = 1 - read;
        history.current = write;
        let textures = history.textures.clone();

        let m = &vp.proj.m;
        let constants = |this: &Self, spread: f32| {
            let mut p = this.post_constants(vp, rt, (false, false, false), 0.0, 0.0, 0.0, 0.0);
            p.gi = [
                m[2][2],
                m[3][2],
                if m[2][3] == 0.0 { 1.0 } else { 0.0 },
                frame as f32,
                post.ssrtgi_radius.max(0.01),
                post.ssrtgi_thickness.max(0.001),
                rays as f32,
                steps as f32,
                post.ssrtgi_ao_intensity.max(0.0),
                post.ssrtgi_gi_intensity.max(0.0),
                if post.ssrtgi_bent_normals { 1.0 } else { 0.0 },
                if usable { 1.0 } else { 0.0 },
                w as f32,
                h as f32,
                spread,
                if vp.auto_lighting { GI_BRIGHTEST } else { 0.0 },
            ];
            p
        };
        let [trace_a, trace_b] = &mut self.post.gi_trace;
        let trace = [ensure_post(&device, trace_a, w, h), ensure_post(&device, trace_b, w, h)];
        let p = constants(self, 1.0);
        let c = self.push_cb(&p);
        // The rays step over depth and normals gathered at the trace's size: a quarter of the memory to read.
        let march = ensure_post(&device, &mut self.post.gi_depth, w, h);
        let program = self.programs.gi_depth.clone();
        self.post_pass_with(
            enc,
            &program,
            &[&march],
            HDR_FORMAT,
            c,
            &[None, None, Some(&depth), None, None, Some(gbuffer), Some(&gi.diffuse)],
            Binds::default(),
        );
        let program = self.programs.gi_trace.clone();
        self.post_pass_with(
            enc,
            &program,
            &[&trace[0], &trace[1]],
            HDR_FORMAT,
            c,
            &[Some(hdr), Some(&march), Some(&depth), None, Some(&gi.indirect), Some(gbuffer), Some(&gi.diffuse)],
            Binds::default(),
        );
        if post.ssrtgi_denoise {
            let program = self.programs.gi_temporal.clone();
            let [new_a, new_b] = &textures[write];
            let [old_a, old_b] = &textures[read];
            self.post_pass_with(
                enc,
                &program,
                &[new_a, new_b],
                HDR_FORMAT,
                c,
                &[Some(&trace[0]), Some(&trace[1]), Some(&depth), Some(old_a), Some(old_b)],
                Binds::default(),
            );
            // Three rounds of the spatial filter, wider each time: the accumulated result stays unfiltered for the next
            // frame.
            let [filter_a, filter_b] = &mut self.post.gi_filter;
            let filter = [ensure_post(&device, filter_a, w, h), ensure_post(&device, filter_b, w, h)];
            let program = self.programs.gi_spatial.clone();
            for (from, to, spread) in [(&textures[write], &trace, 1.0), (&trace, &filter, 2.0), (&filter, &trace, 4.0)]
            {
                let p = constants(self, spread);
                let c = self.push_cb(&p);
                self.post_pass_with(
                    enc,
                    &program,
                    &[&to[0], &to[1]],
                    HDR_FORMAT,
                    c,
                    &[Some(&from[0]), Some(&from[1]), None, None, None, Some(gbuffer)],
                    Binds::default(),
                );
            }
        }

        let resolved = ensure_post(&device, &mut self.post.gi_resolved, rt.width, rt.height);
        let mut binds = Binds::default().cb(0, gi.frame).sam(3, &self.samplers.ui.clone());
        if let Some(g) = &gi.probes {
            binds = binds.tex(21, &g[0]).tex(22, &g[1]).tex(23, &g[2]);
        }
        let program = self.programs.gi_resolve.clone();
        self.post_pass_with(
            enc,
            &program,
            &[&resolved],
            HDR_FORMAT,
            c,
            &[
                Some(hdr),
                Some(&trace[0]),
                Some(&depth),
                Some(&trace[1]),
                Some(&gi.indirect),
                Some(gbuffer),
                Some(&gi.diffuse),
            ],
            binds,
        );
        resolved
    }

    /// HDR image effects: screen-space global illumination, screen-space reflections (with the main pass's `gbuffer`),
    /// ambient occlusion, depth of field, bloom, then the composite (tonemap, grading, vignette, motion blur, ...) into
    /// the target.
    fn run_post_process(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &View,
        gbuffer: Option<&View>,
        gi: Option<&GiInputs>,
    ) {
        let device = self.gpu.device.clone();
        self.post_time += 1.0 / 60.0;
        let depth = rt.depth_view.clone();
        let corrected = gbuffer.zip(gi).map(|(g, gi)| self.run_global_illumination(enc, vp, rt, hdr, g, gi));
        let hdr = corrected.as_ref().unwrap_or(hdr);
        if vp.post.auto_exposure {
            self.run_auto_exposure(enc, vp, rt, hdr);
        }
        let rt = &*rt;
        let gbuffer = gbuffer.filter(|_| self.ssr_on(&vp.post));
        // Screen-space reflections: the reflected colour and its weight, blended in the composite.
        let ssr = gbuffer.map(|g| {
            let div = if vp.post.ssr_half { 2 } else { 1 };
            let a = ensure_post(&device, &mut self.post.ssr, rt.width / div, rt.height / div);
            let c = self.post_params(vp, rt, (false, false, false), 0.0, 0.0, 0.0, 0.0);
            let program = self.programs.ssr.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [Some(hdr), None, Some(&depth), None, None, Some(g)]);
            a
        });
        let half = (rt.width / 2, rt.height / 2);
        let texel = (1.0 / rt.width as f32, 1.0 / rt.height as f32);
        // Ambient occlusion (half resolution, blurred); global illumination brings its own.
        let ao = (vp.post.ssao && gi.is_none()).then(|| {
            let a = ensure_post(&device, &mut self.post.ao_a, half.0, half.1);
            let b = ensure_post(&device, &mut self.post.ao_b, half.0, half.1);
            let c = self.post_params(vp, rt, (false, false, false), 0.0, 0.0, 0.0, 0.0);
            let program = self.programs.ssao.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [None, None, Some(&depth), None, None, None]);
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
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [Some(hdr), None, Some(&depth), None, None, None]); // downsample
            self.post_blur(enc, vp, rt, &a, &b, half, 3, flags);
            a
        });
        let bloom = vp.post.bloom.then(|| {
            let a = ensure_post(&device, &mut self.post.bloom_a, half.0, half.1);
            let b = ensure_post(&device, &mut self.post.bloom_b, half.0, half.1);
            let flags = (false, ao.is_some(), dof.is_some());
            let c = self.post_params(vp, rt, flags, texel.0, texel.1, 0.0, 0.0);
            let program = self.programs.bright.clone();
            self.post_pass(enc, &program, &a, HDR_FORMAT, c, [Some(hdr), None, Some(&depth), None, None, None]);
            self.post_blur(enc, vp, rt, &a, &b, half, 2, flags);
            a
        });
        let c = self.post_params(vp, rt, (bloom.is_some(), ao.is_some(), dof.is_some()), 0.0, 0.0, 0.0, 0.0);
        let program = self.programs.composite.clone();
        let target = rt.srgb_view.clone();
        let adapted = rt.exposure.as_ref().map(|e| e.textures[e.current].clone());
        self.post_pass_with(
            enc,
            &program,
            &[&target],
            COLOR_SRGB,
            c,
            &[
                Some(hdr),
                bloom.as_ref(),
                Some(&depth),
                ao.as_ref(),
                dof.as_ref(),
                ssr.as_ref(),
                adapted.as_ref().filter(|_| vp.post.auto_exposure),
            ],
            Binds::default(),
        );
    }

    /// How bright the view is, followed over time, in the target's exposure state.
    fn run_auto_exposure(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
        hdr: &View,
    ) {
        let now = std::time::Instant::now();
        let mut history = match rt.exposure.take() {
            Some(e) if e.camera == vp.history => e,
            _ => ExposureHistory {
                textures: std::array::from_fn(|_| exposure_texture(&self.gpu.device)),
                current: 0,
                camera: vp.history,
                last: None,
            },
        };
        // At once in a view's first frame.
        let adapt = history.last.map_or(1.0, |t| 1.0 - (-now.duration_since(t).as_secs_f32() * EXPOSURE_SPEED).exp());
        let write = 1 - history.current;
        let c = self.post_params(vp, rt, (false, false, false), adapt, 0.0, 0.0, 0.0);
        let program = self.programs.exposure.clone();
        let (old, new) = (history.textures[history.current].clone(), history.textures[write].clone());
        self.post_pass(enc, &program, &new, HDR_FORMAT, c, [Some(hdr), Some(&old), None, None, None, None]);
        history.current = write;
        history.last = Some(now);
        rt.exposure = Some(history);
    }

    /// FXAA over the finished image of `rt`: copied to a scratch target, filtered back into it.
    fn run_fxaa(&mut self, enc: &mut wgpu::CommandEncoder, rt: &RenderTarget) {
        let src = match self.fxaa_src.take() {
            Some(t) if (t.width, t.height) == (rt.width, rt.height) => t,
            _ => RenderTarget::new(&self.gpu.device, rt.width, rt.height),
        };
        let mut p = cb::PostCb::zeroed();
        p.v[10..12].copy_from_slice(&[1.0 / rt.width.max(1) as f32, 1.0 / rt.height.max(1) as f32]);
        let c = self.push_cb(&p);
        let (copy, fxaa) = (self.programs.copy.clone(), self.programs.fxaa.clone());
        self.post_pass(
            enc,
            &copy,
            &src.unorm_view,
            src.unorm_format,
            c,
            [Some(&rt.unorm_view), None, None, None, None, None],
        );
        self.post_pass(
            enc,
            &fxaa,
            &rt.unorm_view,
            rt.unorm_format,
            c,
            [Some(&src.unorm_view), None, None, None, None, None],
        );
        self.fxaa_src = Some(src);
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
        if self.backbuffer.unorm_format.is_srgb() {
            self.draw_ui_gamma_layer(data, w, h);
        } else {
            self.draw_ui_into(data, &target, COLOR_FORMAT, w, h, true);
        }
        self.capture.capturing = capturing;
    }

    /// [`Renderer::draw_ui_gamma`] on OpenGL: the back buffer encodes what is written to it and blends in linear
    /// light, so the UI is blended on a copy of its encoded image in a plain texture, which then goes back.
    fn draw_ui_gamma_layer(&mut self, data: &UiDrawData, w: u32, h: u32) {
        if data.vertices.is_empty() {
            return;
        }
        let layer = ensure_target(&self.gpu.device, &mut self.gamma_ui, w, h, COLOR_FORMAT);
        let (back, back_srgb) = (self.backbuffer.unorm_view.clone(), self.backbuffer.srgb_view.clone());
        let (encode, decode) = (self.programs.encode.clone(), self.programs.decode.clone());
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        let c = self.push_cb(&cb::PostCb::zeroed());
        self.post_pass(&mut enc, &encode, &layer, COLOR_FORMAT, c, [Some(&back), None, None, None, None, None]);
        self.submit(enc);
        self.draw_ui_into(data, &layer, COLOR_FORMAT, w, h, true);
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        let c = self.push_cb(&cb::PostCb::zeroed());
        self.post_pass(&mut enc, &decode, &back_srgb, COLOR_SRGB, c, [Some(&layer), None, None, None, None, None]);
        self.submit(enc);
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
        let mut verts = std::mem::take(&mut self.ui_vertices);
        let merged = merge_ui_batches(
            data,
            width,
            height,
            format.is_srgb(),
            |b| {
                let view = match (&b.view, &b.texture) {
                    (Some(v), _) => Some(v.clone()),
                    (None, Some(t)) => self.gpu_texture(t).map(|g| g.view.clone()),
                    _ => None,
                };
                view.map(|v| {
                    let (id, decoded) = (v.id, v.decoded);
                    (v, id, decoded)
                })
            },
            &mut verts,
        );
        let stream = self.push_stream(bytemuck::cast_slice(&verts));
        self.ui_vertices = verts;
        let program = self.programs.ui.clone();
        let key = ui_pipeline_key(program.id, format);
        let pipeline = self.pipeline(&program, &key);
        let sampler = self.samplers.ui.clone();
        let white = self.fallbacks.white.clone();
        let mut draws = Vec::new();
        for d in &merged {
            if count_stats
                && !self.capture.record(|| {
                    let (t, v) = (d.count as i32 / 3, d.count as i32);
                    // Texture names of the merged batches.
                    let mut names: Vec<&str> = Vec::new();
                    for b in &data.batches[d.batches.clone()] {
                        let name = match (&b.view, &b.texture) {
                            (Some(_), _) => "render target",
                            (None, Some(t)) => t.name.as_str(),
                            _ => "untextured",
                        };
                        if ui_clip(data, b, width, height).is_some() && !names.contains(&name) {
                            names.push(name);
                        }
                    }
                    FrameEvent::new(
                        "UI",
                        &names.join(", "),
                        "UI quads",
                        "",
                        "UI",
                        "Alpha blend",
                        "Off",
                        "No cull",
                        t,
                        v,
                    )
                })
            {
                continue;
            }
            let mut binds = Binds::default().cb(3, screen_ref).sam(2, &sampler);
            for slot in 0..UI_TEXTURE_SLOTS {
                binds = binds.tex(slot as u32, d.views.get(slot).unwrap_or(&white));
            }
            let (bind_group, offsets) = self.bind(&program, &binds);
            draws.push(Prepared {
                stencil: 0,
                indirect: None,
                pipeline: pipeline.clone(),
                bind_group,
                offsets,
                vbs: smallvec![stream.clone()],
                ib: None,
                count: d.count,
                first: d.first,
                instances: 0..1,
                scissor: Some([0, 0, width, height]),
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
                .map_or(0, |s| (LOCAL_SHADOW_SIZE * LOCAL_SHADOW_SIZE * 4) as usize * s.layers.len());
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
