//! Customizable render pipeline assets (`.rpipeline`), runtime pass configuration ([`RenderConfig`]),
//! and declarative renderer features built on top of [`crate::renderer::RenderGraph`] and
//! [`crate::renderer::CommandBuffer`].

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_math::Mat4;

use crate::renderer::command_buffer::{CameraEvent, CommandBuffer, RenderTargetId};

/// Shading path selected by a [`RenderPipelineAsset`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PipelineRendererKind {
    #[default]
    Forward,
    Deferred,
}

impl PipelineRendererKind {
    pub const NAMES: [&'static str; 2] = ["Forward", "Deferred"];

    pub fn from_name(s: &str) -> Self {
        if s.eq_ignore_ascii_case("Deferred") || s.eq_ignore_ascii_case("Deferred+") {
            Self::Deferred
        } else {
            Self::Forward
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Forward => "Forward",
            Self::Deferred => "Deferred",
        }
    }

    /// Falls back to `Forward` when compute shaders are unavailable (e.g. WebGL 2).
    pub fn effective(self, has_compute: bool) -> Self {
        match self {
            Self::Deferred if !has_compute => Self::Forward,
            other => other,
        }
    }
}

/// Geometry submission preference. Auto is evaluated per opaque run in the current camera.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GeometryMode {
    #[default]
    Auto,
    Standard,
    Compute,
    MeshShader,
    WorkGraph,
    VulkanDgc,
}

impl GeometryMode {
    pub const ALL: [Self; 6] =
        [Self::Auto, Self::Standard, Self::Compute, Self::MeshShader, Self::WorkGraph, Self::VulkanDgc];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Standard => "Standard",
            Self::Compute => "Compute",
            Self::MeshShader => "MeshShader",
            Self::WorkGraph => "WorkGraph",
            Self::VulkanDgc => "VulkanDgc",
        }
    }

    pub fn from_name(name: &str) -> Self {
        Self::ALL.into_iter().find(|mode| mode.name().eq_ignore_ascii_case(name)).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Compute => "Compute + MDI",
            Self::MeshShader => "Mesh Shaders",
            Self::WorkGraph => "Work Graphs",
            Self::VulkanDgc => "Vulkan DGC",
            _ => self.name(),
        }
    }
}

/// Near-field diffuse GI. RtxHigh requests one hardware ray per shaded pixel, with SSRTGI as fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NearGi {
    #[default]
    ScreenSpace,
    RtxHigh,
}

impl NearGi {
    pub fn from_name(name: &str) -> Self {
        if name.eq_ignore_ascii_case("RtxHigh") { Self::RtxHigh } else { Self::ScreenSpace }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ScreenSpace => "ScreenSpace",
            Self::RtxHigh => "RtxHigh",
        }
    }
}

/// Specular reflection backend. RayTraced requests inline hardware RayQuery reflections over the DDGI scene TLAS,
/// automatically falling back to ScreenSpace (SSR) when hardware ray queries or the TLAS are unavailable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReflectionMode {
    #[default]
    ScreenSpace,
    RayTraced,
}

impl ReflectionMode {
    pub fn from_name(name: &str) -> Self {
        if name.eq_ignore_ascii_case("RayTraced") || name.eq_ignore_ascii_case("Rtx") {
            Self::RayTraced
        } else {
            Self::ScreenSpace
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ScreenSpace => "ScreenSpace",
            Self::RayTraced => "RayTraced",
        }
    }
}

/// Directional shadow mapping strategy. Virtual uses paged clipmap virtual shadow maps (128x128 physical tiles)
/// with world-space static page caching, falling back to Cascaded when shadow maps are disabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShadowMode {
    #[default]
    Cascaded,
    Virtual,
}

impl ShadowMode {
    pub fn from_name(name: &str) -> Self {
        if name.eq_ignore_ascii_case("Virtual") || name.eq_ignore_ascii_case("Vsm") {
            Self::Virtual
        } else {
            Self::Cascaded
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Cascaded => "Cascaded",
            Self::Virtual => "Virtual",
        }
    }
}

/// Resolution preset for the 3D froxel volumetric lighting grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VolumetricQuality {
    Low,
    Medium,
    #[default]
    High,
    Ultra,
}

impl VolumetricQuality {
    pub const ALL: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::Ultra];

    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Ultra => "Ultra",
        }
    }

    pub fn from_name(name: &str) -> Self {
        Self::ALL.into_iter().find(|q| q.name().eq_ignore_ascii_case(name)).unwrap_or_default()
    }

    /// 3D froxel grid dimensions `[width, height, depth]`.
    pub fn grid_size(self) -> [u32; 3] {
        match self {
            Self::Low => [80, 45, 32],
            Self::Medium => [128, 72, 64],
            Self::High => [160, 90, 64],
            Self::Ultra => [192, 108, 96],
        }
    }
}

/// Allowed square shadow map resolutions for directional cascades and local shadow slices.
pub const SHADOW_RESOLUTIONS: [u32; 4] = [512, 1024, 2048, 4096];
pub const LOCAL_SHADOW_RESOLUTIONS: [u32; 4] = [256, 512, 1024, 2048];

/// Clamps `v` to the closest valid power-of-two resolution in `table`.
pub fn clamp_resolution(v: u32, table: &[u32]) -> u32 {
    let mut best = table[0];
    let mut best_diff = v.abs_diff(best);
    for &cand in &table[1..] {
        let diff = v.abs_diff(cand);
        if diff < best_diff || (diff == best_diff && cand > best) {
            best = cand;
            best_diff = diff;
        }
    }
    best
}

/// Operation performed by a declarative [`RendererFeature`].
#[derive(Clone, Debug, PartialEq)]
pub enum RendererFeatureKind {
    /// Fullscreen blit from the current camera target back into itself (or via a temp target).
    Blit { material: String, pass: i32 },
    /// Draws a mesh at an object transform using the given material and pass.
    DrawMesh { mesh: String, material: String, submesh: i32, pass: i32, matrix: Mat4 },
    /// Sets a global shader float before later passes run.
    SetGlobalFloat { name: String, value: f32 },
    /// Sets a global shader vector before later passes run.
    SetGlobalVector { name: String, value: [f32; 4] },
    /// Executes an embedded [`CommandBuffer`].
    CommandBuffer { buffer: CommandBuffer },
}

impl Default for RendererFeatureKind {
    fn default() -> Self {
        Self::Blit { material: String::new(), pass: 0 }
    }
}

impl RendererFeatureKind {
    pub const NAMES: [&'static str; 5] = ["Blit", "DrawMesh", "SetGlobalFloat", "SetGlobalVector", "CommandBuffer"];

    pub fn index(&self) -> i32 {
        match self {
            Self::Blit { .. } => 0,
            Self::DrawMesh { .. } => 1,
            Self::SetGlobalFloat { .. } => 2,
            Self::SetGlobalVector { .. } => 3,
            Self::CommandBuffer { .. } => 4,
        }
    }

    pub fn name(&self) -> &'static str {
        Self::NAMES[self.index() as usize]
    }
}

/// One customizable renderer feature scheduled at a [`CameraEvent`] injection point inside [`RenderGraph`].
#[derive(Clone, Debug, PartialEq)]
pub struct RendererFeature {
    pub name: String,
    pub enabled: bool,
    pub event: CameraEvent,
    pub kind: RendererFeatureKind,
}

impl Default for RendererFeature {
    fn default() -> Self {
        Self {
            name: "Custom Feature".into(),
            enabled: true,
            event: CameraEvent::AfterForwardOpaque,
            kind: RendererFeatureKind::default(),
        }
    }
}

impl RendererFeature {
    /// Converts this declarative feature into a [`CommandBuffer`] executed by the backend.
    pub fn to_command_buffer(&self) -> Option<CommandBuffer> {
        if !self.enabled {
            return None;
        }
        let mut cb = match &self.kind {
            RendererFeatureKind::Blit { material, pass } => {
                if material.is_empty() {
                    return None;
                }
                let mut cb = CommandBuffer::new(self.name.clone());
                cb.get_temporary_rt(1, 0, 0);
                cb.blit(RenderTargetId::CameraTarget, RenderTargetId::Temporary(1));
                cb.blit_material(RenderTargetId::Temporary(1), RenderTargetId::CameraTarget, material.clone(), *pass);
                cb.release_temporary_rt(1);
                cb
            }
            RendererFeatureKind::DrawMesh { mesh, material, submesh, pass, matrix } => {
                if mesh.is_empty() || material.is_empty() {
                    return None;
                }
                let mut cb = CommandBuffer::new(self.name.clone());
                cb.draw_mesh(mesh.clone(), *matrix, material.clone(), *submesh, *pass, None);
                cb
            }
            RendererFeatureKind::SetGlobalFloat { name, value } => {
                if name.is_empty() {
                    return None;
                }
                let mut cb = CommandBuffer::new(self.name.clone());
                cb.set_global_float(name.clone(), *value);
                cb
            }
            RendererFeatureKind::SetGlobalVector { name, value } => {
                if name.is_empty() {
                    return None;
                }
                let mut cb = CommandBuffer::new(self.name.clone());
                cb.set_global_vector(name.clone(), *value);
                cb
            }
            RendererFeatureKind::CommandBuffer { buffer } => {
                if buffer.commands.is_empty() {
                    return None;
                }
                let mut cb = buffer.clone();
                if cb.name.is_empty() {
                    cb.name = self.name.clone();
                }
                cb
            }
        };
        if cb.name.is_empty() {
            cb.name = self.name.clone();
        }
        Some(cb)
    }

    pub fn to_json(&self) -> Json {
        let mut j = Map::new();
        j.insert("name".into(), json!(self.name));
        j.insert("enabled".into(), json!(self.enabled));
        j.insert("event".into(), json!(self.event.name()));
        j.insert("kind".into(), json!(self.kind.name()));
        match &self.kind {
            RendererFeatureKind::Blit { material, pass } => {
                j.insert("material".into(), json!(material));
                j.insert("pass".into(), json!(pass));
            }
            RendererFeatureKind::DrawMesh { mesh, material, submesh, pass, matrix } => {
                j.insert("mesh".into(), json!(mesh));
                j.insert("material".into(), json!(material));
                j.insert("submesh".into(), json!(submesh));
                j.insert("pass".into(), json!(pass));
                let m: [f32; 16] = bytemuck::cast(matrix.m);
                j.insert("matrix".into(), json!(m.to_vec()));
            }
            RendererFeatureKind::SetGlobalFloat { name, value } => {
                j.insert("property".into(), json!(name));
                j.insert("value".into(), json!(value));
            }
            RendererFeatureKind::SetGlobalVector { name, value } => {
                j.insert("property".into(), json!(name));
                j.insert("vector".into(), json!(value.to_vec()));
            }
            RendererFeatureKind::CommandBuffer { buffer } => {
                j.insert("buffer".into(), buffer.to_json());
            }
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json) -> Option<Self> {
        let o = j.as_object()?;
        let name = o.get("name").and_then(Json::as_str).unwrap_or("Custom Feature").to_owned();
        let enabled = o.get("enabled").and_then(Json::as_bool).unwrap_or(true);
        let event = o
            .get("event")
            .and_then(|v| {
                if let Some(s) = v.as_str() {
                    (0..=10).filter_map(CameraEvent::from_i32).find(|e| e.name().eq_ignore_ascii_case(s))
                } else {
                    v.as_i64().and_then(|i| CameraEvent::from_i32(i as i32))
                }
            })
            .unwrap_or(CameraEvent::AfterForwardOpaque);
        let kind_name = o.get("kind").and_then(Json::as_str).unwrap_or("Blit");
        let kind = match kind_name {
            "DrawMesh" => {
                let mut m = [0.0f32; 16];
                let matrix = if let Some(a) = o.get("matrix").and_then(Json::as_array)
                    && a.len() == 16
                {
                    for (i, v) in a.iter().enumerate() {
                        m[i] = v.as_f64().unwrap_or(0.0) as f32;
                    }
                    Mat4 { m: bytemuck::cast(m) }
                } else {
                    Mat4::IDENTITY
                };
                RendererFeatureKind::DrawMesh {
                    mesh: o.get("mesh").and_then(Json::as_str).unwrap_or("").to_owned(),
                    material: o.get("material").and_then(Json::as_str).unwrap_or("").to_owned(),
                    submesh: o.get("submesh").and_then(Json::as_i64).unwrap_or(0) as i32,
                    pass: o.get("pass").and_then(Json::as_i64).unwrap_or(0) as i32,
                    matrix,
                }
            }
            "SetGlobalFloat" => RendererFeatureKind::SetGlobalFloat {
                name: o.get("property").and_then(Json::as_str).unwrap_or("").to_owned(),
                value: o.get("value").and_then(Json::as_f64).unwrap_or(0.0) as f32,
            },
            "SetGlobalVector" => {
                let mut vec = [0.0f32; 4];
                if let Some(a) = o.get("vector").and_then(Json::as_array) {
                    for (i, v) in a.iter().take(4).enumerate() {
                        vec[i] = v.as_f64().unwrap_or(0.0) as f32;
                    }
                }
                RendererFeatureKind::SetGlobalVector {
                    name: o.get("property").and_then(Json::as_str).unwrap_or("").to_owned(),
                    value: vec,
                }
            }
            "CommandBuffer" => {
                let buffer = o.get("buffer").and_then(CommandBuffer::from_json).unwrap_or_default();
                RendererFeatureKind::CommandBuffer { buffer }
            }
            _ => RendererFeatureKind::Blit {
                material: o.get("material").and_then(Json::as_str).unwrap_or("").to_owned(),
                pass: o.get("pass").and_then(Json::as_i64).unwrap_or(0) as i32,
            },
        };
        Some(Self { name, enabled, event, kind })
    }
}

/// Per-view render pipeline configuration passed into [`crate::renderer::ViewParams`].
/// Defaults match ZEngine's historical built-in renderer constants exactly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderConfig {
    pub renderer_kind: PipelineRendererKind,
    // ---- Pass toggles ----
    pub shadows_enabled: bool,
    pub skybox_enabled: bool,
    pub opaque_enabled: bool,
    pub transparent_enabled: bool,
    pub overlays_enabled: bool,
    pub post_processing_enabled: bool,
    // ---- Shadows ----
    pub shadow_mode: ShadowMode,
    pub vsm_physical_pages: u32,
    pub shadow_resolution: u32,
    pub local_shadow_resolution: u32,
    pub max_local_shadow_slices: u32,
    pub shadow_depth_bias: i32,
    pub shadow_slope_bias_milli: i32,
    pub cascade_blend_fraction: f32,
    // ---- Culling & quality ----
    pub occlusion_min_triangles: u64,
    pub lod_bias: f32,
    pub max_lod_level: i32,
    pub anisotropic_filtering: i32,
    // ---- Post / SSR / contact shadows / GI ----
    pub bloom_levels: u32,
    pub ssr_steps: u32,
    pub contact_shadow_thickness: f32,
    pub gi_brightest_clamp: f32,
    pub gi_max_rays_per_frame: u32,
    pub gi_target_ms: f32,
    pub geometry_mode: GeometryMode,
    pub virtual_geometry: bool,
    pub cluster_lod_error_px: f32,
    pub near_gi: NearGi,
    pub reflections: ReflectionMode,
    pub async_compute: bool,
    // ---- Froxel 3D Volumetric Lighting ----
    pub volumetric_quality: VolumetricQuality,
    pub volumetric_temporal: bool,
    // ---- 2D Radiance Cascades (isolated from 3D DDGI, G-6.3) ----
    pub rc2d_enabled: bool,
    pub rc2d_cascades: u32,
    pub rc2d_ray_count: u32,
    // ---- Streaming & VT ----
    pub vt_tiles_per_view: u32,
    pub streaming_upload_mb_per_view: f32,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            renderer_kind: PipelineRendererKind::Forward,
            shadows_enabled: true,
            skybox_enabled: true,
            opaque_enabled: true,
            transparent_enabled: true,
            overlays_enabled: true,
            post_processing_enabled: true,
            shadow_mode: ShadowMode::Cascaded,
            vsm_physical_pages: 512,
            shadow_resolution: 2048,
            local_shadow_resolution: 1024,
            max_local_shadow_slices: 64,
            shadow_depth_bias: 1200,
            shadow_slope_bias_milli: 2000,
            cascade_blend_fraction: 0.15,
            occlusion_min_triangles: 1_000_000,
            lod_bias: 1.0,
            max_lod_level: 0,
            anisotropic_filtering: 8,
            bloom_levels: 6,
            ssr_steps: 48,
            contact_shadow_thickness: 0.06,
            gi_brightest_clamp: 4.0,
            gi_max_rays_per_frame: 1 << 18,
            gi_target_ms: 1.5,
            geometry_mode: GeometryMode::Auto,
            virtual_geometry: false,
            cluster_lod_error_px: 1.5,
            near_gi: NearGi::ScreenSpace,
            reflections: ReflectionMode::ScreenSpace,
            async_compute: false,
            volumetric_quality: VolumetricQuality::High,
            volumetric_temporal: true,
            rc2d_enabled: false,
            rc2d_cascades: 4,
            rc2d_ray_count: 4,
            vt_tiles_per_view: 32,
            streaming_upload_mb_per_view: 16.0,
        }
    }
}

impl RenderConfig {
    pub fn clamped(mut self) -> Self {
        self.shadow_resolution = clamp_resolution(self.shadow_resolution, &SHADOW_RESOLUTIONS);
        self.vsm_physical_pages = self.vsm_physical_pages.clamp(64, 1024);
        self.local_shadow_resolution = clamp_resolution(self.local_shadow_resolution, &LOCAL_SHADOW_RESOLUTIONS);
        self.max_local_shadow_slices = self.max_local_shadow_slices.clamp(8, 64);
        self.shadow_depth_bias = self.shadow_depth_bias.clamp(0, 100_000);
        self.shadow_slope_bias_milli = self.shadow_slope_bias_milli.clamp(0, 100_000);
        self.cascade_blend_fraction = self.cascade_blend_fraction.clamp(0.0, 0.5);
        self.occlusion_min_triangles = self.occlusion_min_triangles.clamp(0, 100_000_000);
        self.lod_bias = self.lod_bias.clamp(0.1, 8.0);
        self.max_lod_level = self.max_lod_level.clamp(0, 7);
        self.anisotropic_filtering = self.anisotropic_filtering.clamp(1, 16);
        self.bloom_levels = self.bloom_levels.clamp(1, 6);
        self.ssr_steps = self.ssr_steps.clamp(8, 128);
        self.contact_shadow_thickness = self.contact_shadow_thickness.clamp(0.005, 1.0);
        self.gi_brightest_clamp = self.gi_brightest_clamp.clamp(0.5, 64.0);
        self.gi_max_rays_per_frame = self.gi_max_rays_per_frame.clamp(1 << 15, 1 << 19);
        self.gi_target_ms = self.gi_target_ms.clamp(0.25, 16.0);
        self.cluster_lod_error_px = self.cluster_lod_error_px.clamp(0.25, 16.0);
        self.rc2d_cascades = self.rc2d_cascades.clamp(2, 6);
        self.rc2d_ray_count = match self.rc2d_ray_count {
            0..=5 => 4,
            6..=11 => 8,
            _ => 16,
        };
        self.vt_tiles_per_view = self.vt_tiles_per_view.clamp(1, 128);
        self.streaming_upload_mb_per_view = self.streaming_upload_mb_per_view.clamp(1.0, 256.0);
        self
    }
}

/// Editable `.rpipeline` asset stored as JSON in `Assets/`.
/// Combines pass configuration, default shadow/quality overrides, and declarative [`RendererFeature`]s.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderPipelineAsset {
    pub name: String,
    pub renderer_kind: PipelineRendererKind,
    pub auto_lighting: bool,
    pub config: RenderConfig,
    /// Directional shadow cascades (1..4) and distance (used when not overridden by a higher-priority quality tier).
    pub shadow_cascades: i32,
    pub shadow_distance: f32,
    pub shadow_split_lambda: f32,
    pub antialiasing: i32,
    pub upscaling: i32,
    pub render_scale: f32,
    pub fsr_sharpness: f32,
    pub dynamic_resolution: bool,
    pub occlusion_culling: bool,
    pub texture_streaming: bool,
    pub streaming_budget_mb: f32,
    pub streaming_max_level_reduction: i32,
    pub features: Vec<RendererFeature>,
}

impl Default for RenderPipelineAsset {
    fn default() -> Self {
        Self {
            name: "Default Forward Pipeline".into(),
            renderer_kind: PipelineRendererKind::Forward,
            auto_lighting: true,
            config: RenderConfig::default(),
            shadow_cascades: 4,
            shadow_distance: 150.0,
            shadow_split_lambda: 0.0,
            antialiasing: 0,
            upscaling: 0,
            render_scale: 1.0,
            fsr_sharpness: 0.9,
            dynamic_resolution: true,
            occlusion_culling: true,
            texture_streaming: false,
            streaming_budget_mb: 512.0,
            streaming_max_level_reduction: 2,
            features: Vec::new(),
        }
    }
}

const AA_NAMES: [&str; 7] = ["Auto", "Off", "FXAA", "SMAA", "TAA", "FastTAA", "MSAA4x"];
const UPSCALE_NAMES: [&str; 4] = ["Off", "Bilinear", "FSR 1", "FSR 3.1"];

impl RenderPipelineAsset {
    /// Returns `(render_scale, fsr_sharpness)` when AMD FSR 3.1 temporal upscaling is active.
    pub fn temporal_upscale(&self) -> Option<(f32, f32)> {
        (self.upscaling == 3).then_some((self.render_scale.clamp(0.25, 1.0), self.fsr_sharpness.clamp(0.0, 1.0)))
    }

    /// Texture streaming configuration for the renderer, or `None` when streaming is disabled.
    pub fn texture_streaming(&self) -> Option<crate::renderer::TextureStreaming> {
        self.texture_streaming.then(|| crate::renderer::TextureStreaming {
            budget_mb: self.streaming_budget_mb.max(0.0),
            max_level_reduction: self.streaming_max_level_reduction.clamp(0, 7) as u32,
            upload_mb_per_view: self.config.streaming_upload_mb_per_view.clamp(1.0, 256.0),
        })
    }

    /// Clamps every numeric setting into its valid range and keeps `config.renderer_kind` in sync.
    pub fn clamped(mut self) -> Self {
        self.config.renderer_kind = self.renderer_kind;
        self.config = self.config.clamped();
        self.shadow_cascades = self.shadow_cascades.clamp(1, 4);
        self.shadow_distance = self.shadow_distance.clamp(1.0, 100_000.0);
        self.shadow_split_lambda = self.shadow_split_lambda.clamp(0.0, 1.0);
        self.antialiasing = self.antialiasing.clamp(0, 6);
        self.upscaling = self.upscaling.clamp(0, 3);
        self.render_scale = self.render_scale.clamp(0.25, 1.0);
        self.fsr_sharpness = self.fsr_sharpness.clamp(0.0, 1.0);
        self.streaming_budget_mb = self.streaming_budget_mb.max(0.0);
        self.streaming_max_level_reduction = self.streaming_max_level_reduction.clamp(0, 7);
        self
    }

    /// Standard Low / Medium / High / Ultra pipeline presets (`High` matches [`Self::default`]).
    pub fn default_presets() -> Vec<(&'static str, Self)> {
        let high_cfg = RenderConfig::default();
        let low = Self {
            name: "Low Pipeline".into(),
            auto_lighting: false,
            shadow_cascades: 1,
            shadow_distance: 50.0,
            shadow_split_lambda: 0.0,
            antialiasing: 2, // FXAA
            upscaling: 2,    // FSR 1
            render_scale: 0.75,
            fsr_sharpness: 0.8,
            dynamic_resolution: true,
            occlusion_culling: true,
            texture_streaming: true,
            streaming_budget_mb: 256.0,
            streaming_max_level_reduction: 3,
            config: RenderConfig {
                shadow_resolution: 512,
                local_shadow_resolution: 256,
                max_local_shadow_slices: 16,
                occlusion_min_triangles: 250_000,
                lod_bias: 0.5,
                max_lod_level: 1,
                anisotropic_filtering: 2,
                bloom_levels: 3,
                ssr_steps: 16,
                gi_max_rays_per_frame: 1 << 16,
                gi_target_ms: 0.75,
                volumetric_quality: VolumetricQuality::Low,
                vt_tiles_per_view: 16,
                streaming_upload_mb_per_view: 8.0,
                ..high_cfg
            },
            ..Self::default()
        };
        let medium = Self {
            name: "Medium Pipeline".into(),
            auto_lighting: true,
            shadow_cascades: 2,
            shadow_distance: 100.0,
            shadow_split_lambda: 0.0,
            antialiasing: 3, // SMAA
            upscaling: 0,
            render_scale: 1.0,
            fsr_sharpness: 0.85,
            dynamic_resolution: true,
            occlusion_culling: true,
            texture_streaming: false,
            streaming_budget_mb: 512.0,
            streaming_max_level_reduction: 2,
            config: RenderConfig {
                shadow_resolution: 1024,
                local_shadow_resolution: 512,
                max_local_shadow_slices: 32,
                occlusion_min_triangles: 500_000,
                lod_bias: 0.8,
                max_lod_level: 0,
                anisotropic_filtering: 4,
                bloom_levels: 5,
                ssr_steps: 32,
                gi_max_rays_per_frame: 1 << 17,
                gi_target_ms: 1.0,
                volumetric_quality: VolumetricQuality::Medium,
                vt_tiles_per_view: 24,
                streaming_upload_mb_per_view: 12.0,
                ..high_cfg
            },
            ..Self::default()
        };
        let high = Self { name: "High Pipeline".into(), ..Self::default() };
        let ultra = Self {
            name: "Ultra Pipeline".into(),
            auto_lighting: true,
            shadow_cascades: 4,
            shadow_distance: 300.0,
            shadow_split_lambda: 0.85,
            antialiasing: 4, // TAA
            upscaling: 0,
            render_scale: 1.0,
            fsr_sharpness: 0.9,
            dynamic_resolution: false,
            occlusion_culling: true,
            texture_streaming: false,
            streaming_budget_mb: 1024.0,
            streaming_max_level_reduction: 1,
            config: RenderConfig {
                shadow_resolution: 4096,
                local_shadow_resolution: 2048,
                max_local_shadow_slices: 64,
                occlusion_min_triangles: 1_000_000,
                lod_bias: 2.0,
                max_lod_level: 0,
                anisotropic_filtering: 16,
                bloom_levels: 6,
                ssr_steps: 64,
                contact_shadow_thickness: 0.05,
                gi_brightest_clamp: 6.0,
                gi_max_rays_per_frame: 1 << 19,
                gi_target_ms: 3.0,
                volumetric_quality: VolumetricQuality::Ultra,
                vt_tiles_per_view: 64,
                streaming_upload_mb_per_view: 32.0,
                ..high_cfg
            },
            ..Self::default()
        };
        vec![("Low", low), ("Medium", medium), ("High", high), ("Ultra", ultra)]
    }

    /// Hashes all rendering-relevant fields so edit-mode view caches invalidate on any pipeline edit.
    pub fn hash_render_state(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash as _;
        let c = self.config;
        (
            self.renderer_kind,
            self.auto_lighting,
            self.shadow_cascades,
            self.shadow_distance.to_bits(),
            self.shadow_split_lambda.to_bits(),
            self.antialiasing,
            self.upscaling,
            self.render_scale.to_bits(),
        )
            .hash(h);
        (
            self.fsr_sharpness.to_bits(),
            self.dynamic_resolution,
            self.occlusion_culling,
            self.texture_streaming,
            self.streaming_budget_mb.to_bits(),
            self.streaming_max_level_reduction,
            self.features.len(),
        )
            .hash(h);
        (
            c.renderer_kind,
            c.shadows_enabled,
            c.skybox_enabled,
            c.opaque_enabled,
            c.transparent_enabled,
            c.overlays_enabled,
            c.post_processing_enabled,
            c.shadow_mode,
        )
            .hash(h);
        (
            c.vsm_physical_pages,
            c.shadow_resolution,
            c.local_shadow_resolution,
            c.max_local_shadow_slices,
            c.shadow_depth_bias,
            c.shadow_slope_bias_milli,
            c.cascade_blend_fraction.to_bits(),
            c.occlusion_min_triangles,
        )
            .hash(h);
        (
            c.lod_bias.to_bits(),
            c.max_lod_level,
            c.anisotropic_filtering,
            c.bloom_levels,
            c.ssr_steps,
            c.contact_shadow_thickness.to_bits(),
            c.gi_brightest_clamp.to_bits(),
            c.gi_max_rays_per_frame,
        )
            .hash(h);
        (
            c.gi_target_ms.to_bits(),
            c.geometry_mode,
            c.virtual_geometry,
            c.cluster_lod_error_px.to_bits(),
            c.near_gi,
            c.reflections,
            c.async_compute,
            c.rc2d_enabled,
        )
            .hash(h);
        (
            c.rc2d_cascades,
            c.rc2d_ray_count,
            c.vt_tiles_per_view,
            c.streaming_upload_mb_per_view.to_bits(),
            c.volumetric_quality,
            c.volumetric_temporal,
        )
            .hash(h);
    }

    pub fn to_json(&self) -> Json {
        let c = self.config.clamped();
        let features: Vec<Json> = self.features.iter().map(RendererFeature::to_json).collect();
        json!({
            "format": "zengine.renderPipeline",
            "version": 1,
            "name": self.name,
            "renderer": self.renderer_kind.name(),
            "autoLighting": self.auto_lighting,
            "passes": {
                "shadows": c.shadows_enabled,
                "skybox": c.skybox_enabled,
                "opaque": c.opaque_enabled,
                "transparent": c.transparent_enabled,
                "overlays": c.overlays_enabled,
                "postProcessing": c.post_processing_enabled,
            },
            "shadows": {
                "mode": c.shadow_mode.name(),
                "vsmPhysicalPages": c.vsm_physical_pages,
                "cascades": self.shadow_cascades.clamp(1, 4),
                "distance": self.shadow_distance.clamp(1.0, 100_000.0),
                "splitLambda": self.shadow_split_lambda.clamp(0.0, 1.0),
                "resolution": c.shadow_resolution,
                "localResolution": c.local_shadow_resolution,
                "maxLocalSlices": c.max_local_shadow_slices,
                "depthBias": c.shadow_depth_bias,
                "slopeBias": c.shadow_slope_bias_milli as f32 / 1000.0,
                "cascadeBlend": c.cascade_blend_fraction,
            },
            "culling": {
                "occlusionCulling": self.occlusion_culling,
                "occlusionMinTriangles": c.occlusion_min_triangles,
                "lodBias": c.lod_bias,
                "maxLodLevel": c.max_lod_level,
            },
            "quality": {
                "antiAliasing": self.antialiasing.clamp(0, 6),
                "upscaling": self.upscaling.clamp(0, 3),
                "renderScale": self.render_scale.clamp(0.25, 1.0),
                "fsrSharpness": self.fsr_sharpness.clamp(0.0, 1.0),
                "dynamicResolution": self.dynamic_resolution,
                "anisotropicFiltering": c.anisotropic_filtering,
                "bloomLevels": c.bloom_levels,
                "ssrSteps": c.ssr_steps,
                "contactShadowThickness": c.contact_shadow_thickness,
                "giBrightestClamp": c.gi_brightest_clamp,
                "giMaxRaysPerFrame": c.gi_max_rays_per_frame,
                "giTargetMs": c.gi_target_ms,
                "geometryMode": c.geometry_mode.name(),
                "virtualGeometry": c.virtual_geometry,
                "clusterLodErrorPx": c.cluster_lod_error_px,
                "nearGi": c.near_gi.name(),
                "reflections": c.reflections.name(),
                "asyncCompute": c.async_compute,
                "volumetricQuality": c.volumetric_quality.name(),
                "volumetricTemporal": c.volumetric_temporal,
            },
            "radianceCascades2d": {
                "enabled": c.rc2d_enabled,
                "cascades": c.rc2d_cascades,
                "rayCount": c.rc2d_ray_count,
            },
            "streaming": {
                "enabled": self.texture_streaming,
                "budgetMb": self.streaming_budget_mb.max(0.0),
                "maxLevelReduction": self.streaming_max_level_reduction.clamp(0, 7),
                "uploadMbPerView": c.streaming_upload_mb_per_view,
                "vtTilesPerView": c.vt_tiles_per_view,
            },
            "features": features,
        })
    }

    pub fn from_json(j: &Json) -> Option<Self> {
        let o = j.as_object()?;
        let mut a = Self::default();
        if let Some(n) = o.get("name").and_then(Json::as_str) {
            a.name = n.to_owned();
        }
        if let Some(r) = o.get("renderer").and_then(Json::as_str) {
            a.renderer_kind = PipelineRendererKind::from_name(r);
            a.config.renderer_kind = a.renderer_kind;
        }
        if let Some(v) = o.get("autoLighting").and_then(Json::as_bool) {
            a.auto_lighting = v;
        }
        if let Some(p) = o.get("passes").and_then(Json::as_object) {
            if let Some(v) = p.get("shadows").and_then(Json::as_bool) {
                a.config.shadows_enabled = v;
            }
            if let Some(v) = p.get("skybox").and_then(Json::as_bool) {
                a.config.skybox_enabled = v;
            }
            if let Some(v) = p.get("opaque").and_then(Json::as_bool) {
                a.config.opaque_enabled = v;
            }
            if let Some(v) = p.get("transparent").and_then(Json::as_bool) {
                a.config.transparent_enabled = v;
            }
            if let Some(v) = p.get("overlays").and_then(Json::as_bool) {
                a.config.overlays_enabled = v;
            }
            if let Some(v) = p.get("postProcessing").and_then(Json::as_bool) {
                a.config.post_processing_enabled = v;
            }
        }
        if let Some(s) = o.get("shadows").and_then(Json::as_object) {
            if let Some(v) = s.get("mode").and_then(Json::as_str) {
                a.config.shadow_mode = ShadowMode::from_name(v);
            }
            if let Some(v) = s.get("vsmPhysicalPages").and_then(Json::as_u64) {
                a.config.vsm_physical_pages = v as u32;
            }
            if let Some(v) = s.get("cascades").and_then(Json::as_i64) {
                a.shadow_cascades = (v as i32).clamp(1, 4);
            }
            if let Some(v) = s.get("distance").and_then(Json::as_f64) {
                a.shadow_distance = (v as f32).clamp(1.0, 100_000.0);
            }
            if let Some(v) = s.get("splitLambda").and_then(Json::as_f64) {
                a.shadow_split_lambda = (v as f32).clamp(0.0, 1.0);
            }
            if let Some(v) = s.get("resolution").and_then(Json::as_u64) {
                a.config.shadow_resolution = v as u32;
            }
            if let Some(v) = s.get("localResolution").and_then(Json::as_u64) {
                a.config.local_shadow_resolution = v as u32;
            }
            if let Some(v) = s.get("maxLocalSlices").and_then(Json::as_u64) {
                a.config.max_local_shadow_slices = v as u32;
            }
            if let Some(v) = s.get("depthBias").and_then(Json::as_i64) {
                a.config.shadow_depth_bias = v as i32;
            }
            if let Some(v) = s.get("slopeBias").and_then(Json::as_f64) {
                a.config.shadow_slope_bias_milli = (v * 1000.0).round() as i32;
            }
            if let Some(v) = s.get("cascadeBlend").and_then(Json::as_f64) {
                a.config.cascade_blend_fraction = v as f32;
            }
        }
        if let Some(c) = o.get("culling").and_then(Json::as_object) {
            if let Some(v) = c.get("occlusionCulling").and_then(Json::as_bool) {
                a.occlusion_culling = v;
            }
            if let Some(v) = c.get("occlusionMinTriangles").and_then(Json::as_u64) {
                a.config.occlusion_min_triangles = v;
            }
            if let Some(v) = c.get("lodBias").and_then(Json::as_f64) {
                a.config.lod_bias = v as f32;
            }
            if let Some(v) = c.get("maxLodLevel").and_then(Json::as_i64) {
                a.config.max_lod_level = v as i32;
            }
        }
        if let Some(q) = o.get("quality").and_then(Json::as_object) {
            if let Some(v) = q.get("antiAliasing") {
                if let Some(n) = v.as_i64() {
                    a.antialiasing = (n as i32).clamp(0, 6);
                } else if let Some(s) = v.as_str()
                    && let Some(idx) = AA_NAMES.iter().position(|n| n.eq_ignore_ascii_case(s))
                {
                    a.antialiasing = idx as i32;
                }
            }
            if let Some(v) = q.get("upscaling") {
                if let Some(n) = v.as_i64() {
                    a.upscaling = (n as i32).clamp(0, 3);
                } else if let Some(s) = v.as_str()
                    && let Some(idx) = UPSCALE_NAMES.iter().position(|n| n.eq_ignore_ascii_case(s))
                {
                    a.upscaling = idx as i32;
                }
            }
            if let Some(v) = q.get("renderScale").and_then(Json::as_f64) {
                a.render_scale = (v as f32).clamp(0.25, 1.0);
            }
            if let Some(v) = q.get("fsrSharpness").and_then(Json::as_f64) {
                a.fsr_sharpness = (v as f32).clamp(0.0, 1.0);
            }
            if let Some(v) = q.get("dynamicResolution").and_then(Json::as_bool) {
                a.dynamic_resolution = v;
            }
            if let Some(v) = q.get("anisotropicFiltering").and_then(Json::as_i64) {
                a.config.anisotropic_filtering = v as i32;
            }
            if let Some(v) = q.get("bloomLevels").and_then(Json::as_u64) {
                a.config.bloom_levels = v as u32;
            }
            if let Some(v) = q.get("ssrSteps").and_then(Json::as_u64) {
                a.config.ssr_steps = v as u32;
            }
            if let Some(v) = q.get("contactShadowThickness").and_then(Json::as_f64) {
                a.config.contact_shadow_thickness = v as f32;
            }
            if let Some(v) = q.get("giBrightestClamp").and_then(Json::as_f64) {
                a.config.gi_brightest_clamp = v as f32;
            }
            if let Some(v) = q.get("giMaxRaysPerFrame").and_then(Json::as_u64) {
                a.config.gi_max_rays_per_frame = v as u32;
            }
            if let Some(v) = q.get("giTargetMs").and_then(Json::as_f64) {
                a.config.gi_target_ms = v as f32;
            }
            if let Some(v) = q.get("geometryMode").and_then(Json::as_str) {
                a.config.geometry_mode = GeometryMode::from_name(v);
            }
            if let Some(v) = q.get("virtualGeometry").and_then(Json::as_bool) {
                a.config.virtual_geometry = v;
            }
            if let Some(v) = q.get("clusterLodErrorPx").and_then(Json::as_f64) {
                a.config.cluster_lod_error_px = v as f32;
            }
            if let Some(v) = q.get("nearGi").and_then(Json::as_str) {
                a.config.near_gi = NearGi::from_name(v);
            }
            if let Some(v) = q.get("reflections").and_then(Json::as_str) {
                a.config.reflections = ReflectionMode::from_name(v);
            }
            if let Some(v) = q.get("asyncCompute").and_then(Json::as_bool) {
                a.config.async_compute = v;
            }
            if let Some(v) = q.get("volumetricQuality").and_then(Json::as_str) {
                a.config.volumetric_quality = VolumetricQuality::from_name(v);
            }
            if let Some(v) = q.get("volumetricTemporal").and_then(Json::as_bool) {
                a.config.volumetric_temporal = v;
            }
        }
        if let Some(rc) = o.get("radianceCascades2d").and_then(Json::as_object) {
            if let Some(v) = rc.get("enabled").and_then(Json::as_bool) {
                a.config.rc2d_enabled = v;
            }
            if let Some(v) = rc.get("cascades").and_then(Json::as_u64) {
                a.config.rc2d_cascades = v as u32;
            }
            if let Some(v) = rc.get("rayCount").and_then(Json::as_u64) {
                a.config.rc2d_ray_count = v as u32;
            }
        }
        if let Some(st) = o.get("streaming").and_then(Json::as_object) {
            if let Some(v) = st.get("enabled").and_then(Json::as_bool) {
                a.texture_streaming = v;
            }
            if let Some(v) = st.get("budgetMb").and_then(Json::as_f64) {
                a.streaming_budget_mb = (v as f32).max(0.0);
            }
            if let Some(v) = st.get("maxLevelReduction").and_then(Json::as_i64) {
                a.streaming_max_level_reduction = (v as i32).clamp(0, 7);
            }
            if let Some(v) = st.get("uploadMbPerView").and_then(Json::as_f64) {
                a.config.streaming_upload_mb_per_view = v as f32;
            }
            if let Some(v) = st.get("vtTilesPerView").and_then(Json::as_u64) {
                a.config.vt_tiles_per_view = v as u32;
            }
        }
        if let Some(fs) = o.get("features").and_then(Json::as_array) {
            for f in fs {
                if let Some(feat) = RendererFeature::from_json(f) {
                    a.features.push(feat);
                }
            }
        }
        a.config = a.config.clamped();
        Some(a)
    }

    /// Converts all enabled declarative features into `(CameraEvent, CommandBuffer)` pairs.
    pub fn feature_command_buffers(&self) -> Vec<(CameraEvent, std::sync::Arc<CommandBuffer>)> {
        self.features
            .iter()
            .filter_map(|f| f.to_command_buffer().map(|cb| (f.event, std::sync::Arc::new(cb))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_render_config_matches_legacy_constants() {
        let c = RenderConfig::default();
        assert_eq!(c.shadow_resolution, 2048);
        assert_eq!(c.local_shadow_resolution, 1024);
        assert_eq!(c.max_local_shadow_slices, 64);
        assert_eq!(c.shadow_depth_bias, 1200);
        assert_eq!(c.shadow_slope_bias_milli, 2000);
        assert!((c.cascade_blend_fraction - 0.15).abs() < 1e-6);
        assert_eq!(c.occlusion_min_triangles, 1_000_000);
        assert_eq!(c.bloom_levels, 6);
        assert_eq!(c.ssr_steps, 48);
        assert!((c.contact_shadow_thickness - 0.06).abs() < 1e-6);
        assert!((c.gi_brightest_clamp - 4.0).abs() < 1e-6);
        assert_eq!(c.gi_max_rays_per_frame, 1 << 18);
        assert!((c.gi_target_ms - 1.5).abs() < 1e-6);
        assert!(!c.rc2d_enabled);
        assert_eq!(c.rc2d_cascades, 4);
        assert_eq!(c.rc2d_ray_count, 4);
        assert_eq!(c.vt_tiles_per_view, 32);
        assert!((c.streaming_upload_mb_per_view - 16.0).abs() < 1e-6);
    }

    #[test]
    fn clamp_resolution_snaps_to_supported_values() {
        assert_eq!(clamp_resolution(100, &SHADOW_RESOLUTIONS), 512);
        assert_eq!(clamp_resolution(1536, &SHADOW_RESOLUTIONS), 2048);
        assert_eq!(clamp_resolution(8192, &SHADOW_RESOLUTIONS), 4096);
        assert_eq!(clamp_resolution(64, &LOCAL_SHADOW_RESOLUTIONS), 256);
    }

    #[test]
    fn pipeline_asset_roundtrips_json_and_features() {
        let mut asset =
            RenderPipelineAsset { name: "Stylized Forward".into(), shadow_split_lambda: 0.75, ..Default::default() };
        asset.config.shadows_enabled = false;
        asset.config.shadow_resolution = 4096;
        asset.config.bloom_levels = 4;
        asset.config.ssr_steps = 64;
        asset.config.vt_tiles_per_view = 48;
        asset.features.push(RendererFeature {
            name: "Outline Blit".into(),
            enabled: true,
            event: CameraEvent::AfterForwardOpaque,
            kind: RendererFeatureKind::Blit { material: "builtin:Unlit".into(), pass: 0 },
        });
        asset.features.push(RendererFeature {
            name: "Disabled Feature".into(),
            enabled: false,
            event: CameraEvent::AfterEverything,
            kind: RendererFeatureKind::SetGlobalFloat { name: "_Tint".into(), value: 0.5 },
        });
        asset.features.push(RendererFeature {
            name: "Global Tint".into(),
            enabled: true,
            event: CameraEvent::BeforeImageEffects,
            kind: RendererFeatureKind::SetGlobalVector { name: "_FogTint".into(), value: [1.0, 0.5, 0.25, 1.0] },
        });

        let j = asset.to_json();
        let parsed = RenderPipelineAsset::from_json(&j).expect("parse pipeline");
        assert_eq!(parsed.name, "Stylized Forward");
        assert!(!parsed.config.shadows_enabled);
        assert_eq!(parsed.config.shadow_resolution, 4096);
        assert_eq!(parsed.config.bloom_levels, 4);
        assert_eq!(parsed.config.ssr_steps, 64);
        assert_eq!(parsed.config.vt_tiles_per_view, 48);
        assert!((parsed.shadow_split_lambda - 0.75).abs() < 1e-6);
        assert_eq!(parsed.features.len(), 3);

        let cbs = parsed.feature_command_buffers();
        assert_eq!(cbs.len(), 2);
        assert_eq!(cbs[0].0, CameraEvent::AfterForwardOpaque);
        assert_eq!(cbs[0].1.commands.len(), 4);
        assert_eq!(cbs[1].0, CameraEvent::BeforeImageEffects);
        assert_eq!(cbs[1].1.commands.len(), 1);
    }

    #[test]
    fn geometry_mode_defaults_and_roundtrips_all_modes() {
        assert_eq!(RenderConfig::default().geometry_mode, GeometryMode::Auto);
        let mut asset = RenderPipelineAsset::default();
        for mode in GeometryMode::ALL {
            asset.config.geometry_mode = mode;
            let json = asset.to_json();
            assert_eq!(json["quality"]["geometryMode"], mode.name());
            assert_eq!(RenderPipelineAsset::from_json(&json).expect("pipeline").config.geometry_mode, mode);
        }
        let mut old = asset.to_json();
        old["quality"].as_object_mut().expect("quality").remove("geometryMode");
        assert_eq!(RenderPipelineAsset::from_json(&old).expect("legacy").config.geometry_mode, GeometryMode::Auto);
        old["quality"]["geometryMode"] = json!("future");
        assert_eq!(RenderPipelineAsset::from_json(&old).expect("unknown").config.geometry_mode, GeometryMode::Auto);
    }

    #[test]
    fn pipeline_renderer_kind_roundtrips_deferred_and_falls_back() {
        let mut asset = RenderPipelineAsset {
            name: "Deferred Test".into(),
            renderer_kind: PipelineRendererKind::Deferred,
            ..Default::default()
        };
        asset.config.renderer_kind = PipelineRendererKind::Deferred;
        asset.config.near_gi = NearGi::RtxHigh;
        asset.config.reflections = ReflectionMode::RayTraced;
        let parsed = RenderPipelineAsset::from_json(&asset.to_json()).expect("parse deferred pipeline");
        assert_eq!(parsed.renderer_kind, PipelineRendererKind::Deferred);
        assert_eq!(parsed.config.renderer_kind, PipelineRendererKind::Deferred);
        assert_eq!(parsed.config.near_gi, NearGi::RtxHigh);
        assert_eq!(parsed.config.reflections, ReflectionMode::RayTraced);
        assert_eq!(ReflectionMode::from_name("Unknown"), ReflectionMode::ScreenSpace);
        assert_eq!(RenderConfig::default().reflections, ReflectionMode::ScreenSpace);
        assert_eq!(NearGi::from_name("Unknown"), NearGi::ScreenSpace);
        assert_eq!(RenderConfig::default().near_gi, NearGi::ScreenSpace);
        assert_eq!(parsed.renderer_kind.effective(true), PipelineRendererKind::Deferred);
        assert_eq!(parsed.renderer_kind.effective(false), PipelineRendererKind::Forward);
        assert_eq!(PipelineRendererKind::from_name("deferred+"), PipelineRendererKind::Deferred);
        assert_eq!(PipelineRendererKind::from_name("Unknown"), PipelineRendererKind::Forward);
        asset.config.rc2d_enabled = true;
        asset.config.rc2d_cascades = 5;
        asset.config.rc2d_ray_count = 8;
        let parsed2 = RenderPipelineAsset::from_json(&asset.to_json()).expect("parse rc2d pipeline");
        assert!(parsed2.config.rc2d_enabled);
        assert_eq!(parsed2.config.rc2d_cascades, 5);
        assert_eq!(parsed2.config.rc2d_ray_count, 8);
    }
}
