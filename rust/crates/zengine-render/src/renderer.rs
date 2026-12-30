//! Forward renderer: shadows (directional cascades, spot and point lights), sky, opaque and transparent meshes
//! with the built-in physically based material, particles, debug lines and UI.
//!
//! Port of the C++ `Renderer` (Direct3D 11): what the backends share is here, the renderer itself in `renderer/own`.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::Zeroable;
use smallvec::{SmallVec, smallvec};
use zengine_assets::{AssetDatabase, Material, Mesh, Texture};
use zengine_core::{FastMap, FastSet, Json, ObjectId, log_error, log_info, log_warn};
use zengine_math::{Aabb, AabbSoa, Color, DEG2RAD, Frustum, Mat4, Vec3, clamp, lerp};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, PostSettings, SkinnedMeshRenderer, Terrain};

use crate::capture::{Capture, FrameEvent, cpu_track};
use crate::cb::{self, FrameCb, InstanceData, MaterialCb, ObjectCb};
use crate::dxc::Stage;
use crate::gpu::GraphicsApi;
use crate::program::{BindKind, Blend, DepthMode, PipelineKey, VertexKind};
use crate::resources::{Cache, View};
use crate::shader::ShaderAsset;
#[cfg(not(target_os = "emscripten"))]
use crate::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use crate::shaders::ShaderLibrary;
use crate::target::{COLOR_FORMAT, COLOR_SRGB, DEPTH_FORMAT, RenderTarget};
use crate::{custom, resources, rhi};

mod backend;
pub mod command_buffer;
mod custom_material;
mod debug_lines;
mod draw_list;
mod effects;
mod environment;
mod frame;
mod fsr3;
mod gi;
pub mod graph;
mod instance_cull;
mod light_clusters;
mod lightmaps;
mod lights2d;
pub(crate) mod occlusion;
/// The renderer on the engine's own backends: one generic source ([`own`]), specialized per backend via
/// [`own_backend::OwnBackend`].
mod own;
mod own_backend;
mod passes_off;
mod probes;
mod rc_scene;
mod sprite_quads;
mod streaming;
pub mod thread;
mod vt;
pub mod world;
pub use backend::{PendingReadBack, Renderer};
pub use command_buffer::{CameraEvent, CommandBuffer, RenderCommand, RenderTargetId};
use draw_list::DrawKind;
use frame::Item;
pub use graph::{CompiledGraph, PassDecl, PassStage, RenderGraph, ResourceDecl, ResourceId, ResourceKind};
pub use passes_off::{PASS_NAMES, set_passes_off};
use streaming::{Cover, StreamHint, Streaming};
pub use streaming::{StreamingStats, TextureStreaming};
pub use thread::{CompletedShot, RenderFrameJob, RenderFrameResult, RenderThread, RenderViewJob};
pub use vt::VirtualTextureStats;
pub use world::{DoubleBufferedWorld, RenderWorld};

pub const SHADOW_SIZE: u32 = 2048;
pub const SHADOW_CASCADES: usize = 4;
pub const LOCAL_SHADOW_SIZE: u32 = 1024;
pub const LOCAL_SHADOW_SLICES: usize = cb::LOCAL_SHADOW_SLICES;
const SHADOW_FORMAT: rhi::Format = rhi::Format::Depth32Float;
/// Depth bias of shadow casters: constant, and slope x 1000.
const SHADOW_BIAS: i32 = 1200;
const SHADOW_SLOPE_BIAS_MILLI: i32 = 2000;
/// Depth comparisons of a shader pass's ZTest codes (see `ShaderPass::ztest`).
const ZTEST_COMPARE: [rhi::Compare; 8] = [
    rhi::Compare::LessEqual,
    rhi::Compare::Always,
    rhi::Compare::Less,
    rhi::Compare::Greater,
    rhi::Compare::GreaterEqual,
    rhi::Compare::Equal,
    rhi::Compare::NotEqual,
    rhi::Compare::Never,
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

/// How the edges of a view are smoothed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Antialiasing {
    #[default]
    Off,
    /// FXAA over the finished image (gizmos and lines included).
    Fxaa,
    /// Four-sample forward rasterization on native backends, SMAA for incompatible views.
    Msaa4,
    /// SMAA 1x over the finished image.
    Smaa,
    /// Temporal: FSR 3.1 at the target's own size over the jittered frames the target remembers, sharpened by
    /// `sharpness` (0..1). Where there is no such history (WebGL 2, the frame debugger, a view that keeps the
    /// colour, a part of a target) the view gets SMAA.
    Taa { sharpness: f32 },
    /// Lightweight single-pass built-in Temporal Anti-Aliasing (YCoCg variance-clipped history + sharpening),
    /// works on D3D12, Vulkan, WebGPU, and RenderTextures without FSR 3.1's compute pass stack.
    FastTaa { sharpness: f32 },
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
    /// How edges are smoothed.
    pub antialiasing: Antialiasing,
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
    /// Practical cascade split lambda (`0.0`: automatic — presets for `<= 250 m`, PSSM `0.92` for open worlds
    /// `> 250 m`; `(0.0, 1.0]`: explicit mix of linear and logarithmic splits).
    pub shadow_split_lambda: f32,
    /// The out-of-the-box lighting of a 3D camera (the project's Automatic lighting setting).
    pub auto_lighting: bool,
    /// Who this view is, for its own real-time light probes around the camera (a few views get them); 0: it reads those
    /// of another view and moves nothing, as reflection captures do.
    pub gi_view: u64,
    /// Project sorting layers after "Default" (sprites), and the transparency sort mode of 2D objects:
    /// 0 default (depth along the view), 1 perspective (distance), 2 orthographic, 3 custom axis.
    pub sorting_layers: Arc<[String]>,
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
    /// Temporal super resolution for this view (render scale, sharpness).
    pub temporal_upscale: Option<(f32, f32)>,
    /// Only objects with all of these static flags are drawn (0: every object); baked reflection probes.
    pub static_flags: i32,
    /// Occlusion culling on the GPU: objects hidden behind what the view draws are not drawn ([`occlusion`]).
    pub occlusion_culling: bool,
    /// Attached scriptable command buffers scheduled at [`CameraEvent`] injection points.
    pub command_buffers: &'a [(CameraEvent, Arc<CommandBuffer>)],
    /// Active render pipeline pass and quality configuration (defaults match legacy built-in constants).
    pub config: crate::pipeline::RenderConfig,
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
            shadow_split_lambda: 0.0,
            auto_lighting: false,
            gi_view: 0,
            sorting_layers: Arc::from([]),
            transparency_sort_mode: 0,
            transparency_sort_axis: Vec3::UP,
            keep_color: false,
            keep_depth: false,
            antialiasing: Antialiasing::Off,
            viewport: None,
            history: 0,
            temporal_upscale: None,
            static_flags: 0,
            occlusion_culling: true,
            command_buffers: &[],
            config: crate::pipeline::RenderConfig::default(),
        }
    }
}

/// Category breakdown of real GPU memory usage reported by backends (`FR-DIA-02`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GpuMemoryBreakdown {
    pub total_used: u64,
    pub budget: u64,
    pub render_targets: u64,
    pub shadow_maps: u64,
    pub textures: u64,
    pub mesh_buffers: u64,
    pub mesh_pools: u64,
    pub lightmap_pools: u64,
    pub compute_buffers: u64,
    pub accel_structs: u64,
    pub bindless_heaps: u64,
    pub other_buffers: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RendererStats {
    pub draw_calls: i32,
    pub triangles: i32,
    pub vertices: i32,
    pub objects: i32,
    pub lights: i32,
    /// Outside the camera frustum or hidden by occlusion.
    pub culled: i32,
    pub culled_frustum: i32,
    pub culled_occlusion: i32,
    /// Pipeline/material/shader state switches.
    pub set_pass_calls: i32,
    pub instanced_draws: i32,
    pub skinned_draws: i32,
    pub static_draws: i32,
    /// Shadow map passes drawn (local shadows kept from an earlier frame are not drawn again).
    pub shadow_passes: i32,
    /// Bytes uploaded to GPU textures/buffers during this frame.
    pub upload_bytes: u64,
    /// Number of shader/pipeline compiles executed during this frame.
    pub shader_compiles: u32,
    /// Total time spent compiling shaders/pipelines during this frame (microseconds).
    pub shader_compile_us: u64,
    /// Driver-reported VRAM usage and budget (0 when unavailable).
    pub gpu_memory_bytes: u64,
    pub vram_budget_bytes: u64,
}

impl std::ops::AddAssign for RendererStats {
    /// Totals of several views (cameras) of one frame.
    fn add_assign(&mut self, o: RendererStats) {
        self.draw_calls += o.draw_calls;
        self.triangles += o.triangles;
        self.vertices += o.vertices;
        self.objects += o.objects;
        self.lights = self.lights.max(o.lights);
        self.culled += o.culled;
        self.culled_frustum += o.culled_frustum;
        self.culled_occlusion += o.culled_occlusion;
        self.set_pass_calls += o.set_pass_calls;
        self.instanced_draws += o.instanced_draws;
        self.skinned_draws += o.skinned_draws;
        self.static_draws += o.static_draws;
        self.shadow_passes += o.shadow_passes;
        self.upload_bytes = self.upload_bytes.saturating_add(o.upload_bytes);
        self.shader_compiles = self.shader_compiles.saturating_add(o.shader_compiles);
        self.shader_compile_us = self.shader_compile_us.saturating_add(o.shader_compile_us);
        self.gpu_memory_bytes = self.gpu_memory_bytes.max(o.gpu_memory_bytes);
        self.vram_budget_bytes = self.vram_budget_bytes.max(o.vram_budget_bytes);
    }
}

pub use zengine_assets::{UiBatch, UiDrawData, UiVertex, UiView};

/// Textures one UI draw can sample (`uiTex0..7` of the UI shader).
const UI_TEXTURE_SLOTS: usize = 8;
/// Texture slot of untextured UI geometry: the shader skips sampling.
const UI_SOLID: u32 = 255;
/// Flag of a texture slot: the shader encodes what it samples ([`View::decoded`]).
const UI_ENCODE: u32 = 256;
/// Flag of a texture slot: single-channel `R8` coverage atlas (`float4(1, 1, 1, t.r)`).
const UI_ALPHA_ONLY: u32 = 512;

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
    /// True when the draw's textured batches use `filterMode: Point` (nearest-neighbour sampling).
    pub point: bool,
}

/// The clip rectangle of a UI batch in target pixels (`width` x `height`), `None` for a batch that draws nothing
/// (empty, outside the vertices or clipped away).
fn ui_clip(data: &UiDrawData, b: &UiBatch, width: u32, height: u32) -> Option<[u32; 4]> {
    let end = (b.first as usize).saturating_add(b.count as usize);
    let max_len = if data.indices.is_empty() { data.vertices.len() } else { data.indices.len() };
    if b.count == 0 || end > max_len {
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
pub fn ui_pipeline_key(program: u64, format: rhi::Format) -> PipelineKey {
    let mut key = PipelineKey::with_id(program, VertexKind::Ui, Some(format), None);
    key.cull = rhi::Cull::None;
    key.blend = Blend::Alpha;
    key
}

/// The frame debugger's event of the UI draw of `count` vertices that merges `batches`, named after their textures.
fn ui_event(data: &UiDrawData, batches: std::ops::Range<usize>, count: u32, width: u32, height: u32) -> FrameEvent {
    let (t, v) = (count as i32 / 3, count as i32);
    let mut names: Vec<&str> = Vec::new();
    for b in &data.batches[batches] {
        let name = match (&b.view, &b.texture) {
            (Some(_), _) => "render target",
            (None, Some(t)) => t.name.as_str(),
            _ => "untextured",
        };
        if ui_clip(data, b, width, height).is_some() && !names.contains(&name) {
            names.push(name);
        }
    }
    FrameEvent::new("UI", &names.join(", "), "UI quads", "", "UI", "Alpha blend", "Off", "No cull", t, v)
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
    view_of: impl FnMut(&UiBatch) -> Option<(V, u64, bool)>,
    verts: &mut Vec<UiGpuVertex>,
) -> Vec<UiDraw<V>> {
    let mut merged = Vec::new();
    merge_ui_batches_into(data, (width, height), srgb_target, view_of, verts, &mut merged);
    merged
}

fn merge_ui_batches_into<V>(
    data: &UiDrawData,
    (width, height): (u32, u32),
    srgb_target: bool,
    mut view_of: impl FnMut(&UiBatch) -> Option<(V, u64, bool)>,
    verts: &mut Vec<UiGpuVertex>,
    merged: &mut Vec<UiDraw<V>>,
) {
    verts.clear();
    let mut used = 0;
    for (i, b) in data.batches.iter().enumerate() {
        let Some([x0, y0, x1, y1]) = ui_clip(data, b, width, height) else { continue };
        let view = view_of(b);
        let encode = !srgb_target && view.as_ref().is_some_and(|v| v.2);
        let alpha_only =
            b.view.is_none() && b.texture.as_ref().is_some_and(|t| t.format == zengine_assets::TextureFormat::R8);
        let point = b.texture.as_ref().is_some_and(|t| t.filter_mode == 0);
        let fits = |d: &UiDraw<V>| {
            view.as_ref().is_none_or(|v| {
                d.ids.is_empty() || (d.point == point && (d.ids.len() < UI_TEXTURE_SLOTS || d.ids.contains(&v.1)))
            })
        };
        if used == 0 || !fits(&merged[used - 1]) {
            let first = verts.len() as u32;
            if let Some(d) = merged.get_mut(used) {
                d.first = first;
                d.count = 0;
                d.views.clear();
                d.ids.clear();
                d.batches = i..i;
                d.point = point;
            } else {
                merged.push(UiDraw { first, count: 0, views: Vec::new(), ids: Vec::new(), batches: i..i, point });
            }
            used += 1;
        }
        let d = &mut merged[used - 1];
        let slot = match view {
            Some((v, id, _)) => {
                if d.ids.is_empty() {
                    d.point = point;
                }
                match d.ids.iter().position(|x| *x == id) {
                    Some(i) => i as u32,
                    None => {
                        d.views.push(v);
                        d.ids.push(id);
                        d.ids.len() as u32 - 1
                    }
                }
            }
            None => UI_SOLID,
        } | if encode { UI_ENCODE } else { 0 }
            | if alpha_only { UI_ALPHA_ONLY } else { 0 };
        d.count += b.count;
        d.batches.end = i + 1;
        let clip = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
        if data.indices.is_empty() {
            verts.extend(data.vertices[b.first as usize..][..b.count as usize].iter().map(|v| UiGpuVertex {
                pos: v.pos,
                uv: v.uv,
                color: v.color,
                clip,
                slot,
            }));
        } else {
            let src = &data.vertices;
            verts.extend(data.indices[b.first as usize..][..b.count as usize].iter().map(|&idx| {
                let v = &src[idx as usize];
                UiGpuVertex { pos: v.pos, uv: v.uv, color: v.color, clip, slot }
            }));
        }
    }
    merged.truncate(used);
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

/// `f` as an unsigned key in the order of `f32::total_cmp`.
fn order_bits(f: f32) -> u32 {
    let b = f.to_bits();
    if b >> 31 == 1 { !b } else { b | 0x8000_0000 }
}

/// Only empty vectors cross a frame boundary. Clearing first releases all borrowed records
/// and shader handles. Vec's in-place collect can then reuse the allocation with a new lifetime.
fn cleared<T, U>(mut items: Vec<T>) -> Vec<U> {
    if items.capacity() * size_of::<T>() > 4 * 1024 * 1024 {
        return Vec::new();
    }
    items.clear();
    items.into_iter().map(|_| unreachable!()).collect()
}

fn clamp_point(c: Vec3, b: &Aabb) -> Vec3 {
    Vec3::new(c.x.clamp(b.min.x, b.max.x), c.y.clamp(b.min.y, b.max.y), c.z.clamp(b.min.z, b.max.z))
}

/// Shader `_Time` at `t` seconds: t / 20, t, 2t, 3t.
fn time_params(t: f32) -> [f32; 4] {
    [t / 20.0, t, t * 2.0, t * 3.0]
}

const HDR_FORMAT: rhi::Format = rhi::Format::Rgba16Float;
/// The g-buffer of screen-space reflections: octahedral normal, smoothness, reflectance.
const GBUFFER_FORMAT: rhi::Format = rhi::Format::Rgba16Float;

/// How fast automatic exposure follows the view (1 / seconds).
const EXPOSURE_SPEED: f32 = 1.5;

/// The entry points of the built-in programs, compiled from [`ZENGINE_LIBRARY`] + [`BUILTIN_SHADERS`] without
/// defines when a renderer is created (and precompiled by builds).
pub const BUILTIN_STAGES: [(&str, Stage); 54] = [
    ("VSMesh", Stage::Vertex),
    ("VSMeshInst", Stage::Vertex),
    ("VSMeshLMInst", Stage::Vertex),
    ("VSSkinned", Stage::Vertex),
    ("VSMotion", Stage::Vertex),
    ("VSSkinMotion", Stage::Vertex),
    ("PSMotion", Stage::Fragment),
    ("PSCameraMotion", Stage::Fragment),
    ("PSDisplayDepth", Stage::Fragment),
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
    ("PSBloomDown", Stage::Fragment),
    ("PSBloomUp", Stage::Fragment),
    ("PSBlur", Stage::Fragment),
    ("PSHalfDepth", Stage::Fragment),
    ("PSSsao", Stage::Fragment),
    ("PSExposure", Stage::Fragment),
    ("PSComposite", Stage::Fragment),
    ("PSCopy", Stage::Fragment),
    ("PSMipDown", Stage::Fragment),
    ("PSEncode", Stage::Fragment),
    ("PSDecode", Stage::Fragment),
    ("PSSsr", Stage::Fragment),
    ("PSSsrBlur", Stage::Fragment),
    ("PSScreenLighting", Stage::Fragment),
    ("PSGiDepth", Stage::Fragment),
    ("PSGiTrace", Stage::Fragment),
    ("PSGiTemporal", Stage::Fragment),
    ("PSGiSpatial", Stage::Fragment),
    ("PSGiResolve", Stage::Fragment),
    ("PSSprite", Stage::Fragment),
    ("PSLight2DVolumetric", Stage::Fragment),
    ("PSEasu", Stage::Fragment),
    ("PSRcas", Stage::Fragment),
    ("PSFxaa", Stage::Fragment),
    ("PSTaa", Stage::Fragment),
    ("PSSmaaEdges", Stage::Fragment),
    ("PSSmaaWeights", Stage::Fragment),
    ("PSSmaaBlend", Stage::Fragment),
];

/// Entry points of the built-in instanced programs compiled with `ZENGINE_BINDLESS=1` (SM 6.6 / Vulkan 1.2).
pub const BUILTIN_BINDLESS_STAGES: [(&str, Stage); 9] = [
    ("VSMeshInst", Stage::Vertex),
    ("VSMeshLMInst", Stage::Vertex),
    ("PSMesh", Stage::Fragment),
    ("PSMeshG", Stage::Fragment),
    ("PSMeshGI", Stage::Fragment),
    ("PSMeshEq", Stage::Fragment),
    ("PSMeshGEq", Stage::Fragment),
    ("PSMeshGIEq", Stage::Fragment),
    ("PSShadowCutout", Stage::Fragment),
];

/// Entry points of native-only built-in stages excluded from `ZENGINE_GLES` (WebGL 2) builds.
pub const BUILTIN_NATIVE_STAGES: [(&str, Stage); 5] = [
    ("PSCubeDown", Stage::Fragment),
    ("PSPrefilterCube", Stage::Fragment),
    ("PSMeshEq", Stage::Fragment),
    ("PSMeshGEq", Stage::Fragment),
    ("PSMeshGIEq", Stage::Fragment),
];

/// The compute kernels of GPU culling and morphing ([`occlusion`], [`instance_cull`], `CSMorph`, `CSDeform`): HLSL
/// sources and their entry points, compiled without defines when first used (and precompiled by builds).
#[cfg(not(target_os = "emscripten"))]
pub fn culling_kernels() -> [(String, &'static str); 12] {
    let test = include_str!("../shaders/occlusion_test.hlsl");
    let hi_z = include_str!("../shaders/hi_z.hlsl");
    let lod = include_str!("../shaders/instance_lod.hlsl");
    let cull = format!("{lod}\n{}", include_str!("../shaders/instance_cull.hlsl"));
    let items = format!("{test}\n{}", include_str!("../shaders/occlusion_items.hlsl"));
    let instances =
        format!("{test}\n#define HI_Z_BATCH\n{lod}\n{}", include_str!("../shaders/occlusion_instances.hlsl"));
    let morph = include_str!("../shaders/morph.hlsl");
    [
        (hi_z.to_owned(), "CSHiZFromDepth"),
        (hi_z.to_owned(), "CSHiZDownsample"),
        (cull.clone(), "CSExpandInstances"),
        (cull.clone(), "CSInstanceCull"),
        (cull, "CSInstancePack"),
        (items.clone(), "CSOcclusionItemsEarly"),
        (items, "CSOcclusionItemsLate"),
        (instances.clone(), "CSOcclusionBatchEarly"),
        (instances, "CSOcclusionBatchLate"),
        (morph.to_owned(), "CSMorph"),
        (morph.to_owned(), "CSDeform"),
        (morph.to_owned(), "CSDeformNormals"),
    ]
}

/// FSR 3.1 compute stages compiled into the game's shader cache.
#[cfg(not(target_os = "emscripten"))]
pub fn fsr3_kernels() -> impl ExactSizeIterator<Item = (String, &'static str)> {
    fsr3::KERNELS.into_iter().map(|source| (source.to_owned(), "CS"))
}

#[cfg(not(target_os = "emscripten"))]
pub(crate) use own::ddgi::ddgi_kernel_source;
#[cfg(not(target_os = "emscripten"))]
pub(crate) use own::restir::restir_kernel_source;

/// The compute kernels of real-time light probes and 2D cascades.
#[cfg(not(target_os = "emscripten"))]
pub fn cascade_kernels() -> impl Iterator<Item = (String, &'static str)> {
    let source = rc_scene::kernel_source();
    let ddgi = own::ddgi::ddgi_kernel_source();
    let rc2d = own::radiance_cascades::rc2d_kernel_source();
    rc_scene::KERNELS
        .into_iter()
        .map(move |entry| (source.clone(), entry))
        .chain(rc_scene::KERNELS.into_iter().map(move |entry| (ddgi.clone(), entry)))
        .chain(
            ["CSRc2dSeed", "CSRc2dJfa", "CSRc2dSdf", "CSRc2dCascade", "CSRc2dResolve"]
                .into_iter()
                .map(move |entry| (rc2d.to_owned(), entry)),
        )
}
