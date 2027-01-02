//! Post-processing: camera-level effects ([`PostProcess`]), volumes ([`Volume`]) and their blending.

use zengine_core::ObjectId;
use zengine_math::{Color, Vec2, Vec3, clamp};

use crate::{Archive, Component, ReadArchive, Scene, describe_fields, p, p_asset, p_range};

/// Image effects applied to a camera's output (HDR rendering, bloom, tone mapping, colour grading).
#[derive(Clone, Debug, PartialEq)]
pub struct PostSettings {
    pub enabled: bool,
    pub exposure: f32,
    /// The image adapts to how bright the view is; `exposure` then shifts the result.
    pub auto_exposure: bool,
    /// 0 none, 1 ACES (Fitted), 2 Reinhard, 3 AgX.
    pub tonemap: i32,
    pub bloom: bool,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    /// 0..1
    pub vignette: f32,
    pub saturation: f32,
    pub contrast: f32,
    // Color grading.
    pub color_filter: Color,
    /// Degrees.
    pub hue_shift: f32,
    /// -1 (cool) .. 1 (warm)
    pub temperature: f32,
    /// -1 (green) .. 1 (magenta)
    pub tint: f32,
    // Depth of field: sharp within focus_distance +- focus_range (world units), blurred beyond.
    pub dof: bool,
    pub focus_distance: f32,
    pub focus_range: f32,
    /// 0..1
    pub dof_max_blur: f32,
    // Camera motion blur.
    pub motion_blur: bool,
    pub motion_blur_intensity: f32,
    // Screen-space ambient occlusion.
    pub ssao: bool,
    pub ssao_radius: f32,
    pub ssao_intensity: f32,
    // Screen-space reflections: smooth surfaces of the built-in material reflect what is on screen, up to
    // `ssr_max_distance` (world units) along the ray; `ssr_thickness` is how far behind a surface a ray still hits.
    pub ssr: bool,
    pub ssr_intensity: f32,
    pub ssr_max_distance: f32,
    pub ssr_thickness: f32,
    /// Half resolution, fewer steps, nothing traced for what could not show: the out-of-the-box look's. Never saved, a
    /// scene's own settings stay as they were.
    pub ssr_half: bool,
    // Screen-space ray-traced global illumination: rays from each pixel of the built-in material over the depth buffer
    // give its ambient occlusion, bent normal and the light bounced from what they hit, up to `ssrtgi_radius` (world
    // units). Replaces `ssao` while on.
    pub ssrtgi: bool,
    /// 0 Low, 1 Medium, 2 High, 3 Ultra, 4 Extreme, 5 Custom (the three settings below).
    pub ssrtgi_preset: i32,
    /// 0 quarter, 1 half, 2 full.
    pub ssrtgi_resolution: i32,
    pub ssrtgi_rays: i32,
    pub ssrtgi_steps: i32,
    pub ssrtgi_radius: f32,
    pub ssrtgi_thickness: f32,
    pub ssrtgi_ao_intensity: f32,
    pub ssrtgi_gi_intensity: f32,
    pub ssrtgi_bent_normals: bool,
    pub ssrtgi_denoise: bool,
    /// 0..1
    pub chromatic_aberration: f32,
    /// 0..1
    pub grain: f32,
    /// Lens distortion intensity (-1..1; 0 = off).
    pub lens_distortion: f32,
    /// Lens distortion global zoom scale (0.01..5, default 1).
    pub lens_distortion_scale: f32,
    /// Lens distortion center in normalized UV space (default 0.5, 0.5).
    pub lens_distortion_center: Vec2,
    /// Screen-space contact shadows from the primary directional light.
    pub contact_shadows: bool,
    pub contact_shadow_length: f32,
    pub contact_shadow_strength: f32,
    // Froxel 3D Volumetric Lighting & Fog.
    pub volumetric_lighting: bool,
    /// Extinction/fog media density (world units^-1).
    pub volumetric_density: f32,
    /// Scattering intensity multiplier.
    pub volumetric_scattering: f32,
    /// Henyey-Greenstein phase anisotropy (`-0.9..0.9`; positive = forward shafts toward light).
    pub volumetric_anisotropy: f32,
    /// Maximum view distance of the 3D froxel frustum (world units).
    pub volumetric_max_distance: f32,
    /// Exponential vertical height falloff (`0` = uniform height).
    pub volumetric_height_falloff: f32,
    /// World Y height where volumetric density is at full strength.
    pub volumetric_base_height: f32,
    /// Scattering tint color.
    pub volumetric_albedo: Color,
    /// Ambient / sky / light-probe in-scattering fill.
    pub volumetric_ambient: f32,
    /// 3D noise density modulation strength (`0..1`).
    pub volumetric_noise_intensity: f32,
    /// Spatial scale of the 3D noise coordinates.
    pub volumetric_noise_scale: f32,
    /// 3D noise scroll velocity (wind drift).
    pub volumetric_noise_speed: Vec3,
    /// Optional custom `Texture3D` asset ref for density noise (empty = built-in procedural 3D noise).
    pub volumetric_noise_texture: String,
}

impl Default for PostSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            exposure: 1.0,
            auto_exposure: false,
            tonemap: 3, // AgX
            bloom: true,
            bloom_threshold: 1.0,
            bloom_intensity: 0.35,
            vignette: 0.0,
            saturation: 1.0,
            contrast: 1.0,
            color_filter: Color::rgba(1.0, 1.0, 1.0, 1.0),
            hue_shift: 0.0,
            temperature: 0.0,
            tint: 0.0,
            dof: false,
            focus_distance: 10.0,
            focus_range: 3.0,
            dof_max_blur: 1.0,
            motion_blur: false,
            motion_blur_intensity: 0.5,
            ssao: false,
            ssao_radius: 0.6,
            ssao_intensity: 1.0,
            ssr: false,
            ssr_intensity: 1.0,
            ssr_max_distance: 30.0,
            ssr_thickness: 0.5,
            ssr_half: false,
            ssrtgi: false,
            ssrtgi_preset: 1,
            ssrtgi_resolution: 1,
            ssrtgi_rays: 8,
            ssrtgi_steps: 8,
            ssrtgi_radius: 8.0,
            ssrtgi_thickness: 0.5,
            ssrtgi_ao_intensity: 1.0,
            ssrtgi_gi_intensity: 1.0,
            ssrtgi_bent_normals: true,
            ssrtgi_denoise: true,
            chromatic_aberration: 0.0,
            grain: 0.0,
            lens_distortion: 0.0,
            lens_distortion_scale: 1.0,
            lens_distortion_center: Vec2::new(0.5, 0.5),
            contact_shadows: false,
            contact_shadow_length: 0.45,
            contact_shadow_strength: 0.85,
            volumetric_lighting: false,
            volumetric_density: 0.02,
            volumetric_scattering: 1.0,
            volumetric_anisotropy: 0.6,
            volumetric_max_distance: 100.0,
            volumetric_height_falloff: 0.0,
            volumetric_base_height: 0.0,
            volumetric_albedo: Color::rgba(1.0, 1.0, 1.0, 1.0),
            volumetric_ambient: 0.15,
            volumetric_noise_intensity: 0.0,
            volumetric_noise_scale: 0.08,
            volumetric_noise_speed: Vec3::new(0.2, 0.05, 0.1),
            volumetric_noise_texture: String::new(),
        }
    }
}

/// One "override" flag of a volume's parameter group (read-only).
fn group_read(ar: &mut dyn ReadArchive, overrides: Option<u32>, name: &'static str, g: u32) {
    if let Some(o) = overrides {
        ar.bool(&p(name), (o & g) != 0);
    }
}

/// One "override" flag of a volume's parameter group (only written when `overrides` is given).
fn group(ar: &mut dyn Archive, overrides: &mut Option<&mut u32>, name: &'static str, g: u32) {
    let Some(o) = overrides.as_deref_mut() else { return };
    let mut on = (*o & g) != 0;
    ar.bool(&p(name), &mut on);
    *o = if on { *o | g } else { *o & !g };
}

macro_rules! post_settings_fields {
    (@$mode:ident, $self:ident, $ar:ident, $ov:ident) => {
        $crate::describe_fields!(@$mode $ar;
            const TONE: &[&str] = &["None", "ACES", "Reinhard", "AgX"];
            custom {
                read => { group_read($ar, $ov, "overrideExposure", Self::EXPOSURE); },
                write => { group($ar, $ov, "overrideExposure", Self::EXPOSURE); }
            };
            float(p_range("exposure", 0.0, 8.0), $self.exposure);
            bool(p("autoExposure"), $self.auto_exposure);
            choice(p("tonemap"), $self.tonemap, TONE);
            custom {
                read => { group_read($ar, $ov, "overrideBloom", Self::BLOOM); },
                write => { group($ar, $ov, "overrideBloom", Self::BLOOM); }
            };
            bool(p("bloom"), $self.bloom);
            float(p_range("bloomThreshold", 0.0, 8.0), $self.bloom_threshold);
            float(p_range("bloomIntensity", 0.0, 4.0), $self.bloom_intensity);
            custom {
                read => { group_read($ar, $ov, "overrideColorGrading", Self::GRADING); },
                write => { group($ar, $ov, "overrideColorGrading", Self::GRADING); }
            };
            float(p_range("saturation", 0.0, 2.0), $self.saturation);
            float(p_range("contrast", 0.5, 1.5), $self.contrast);
            colour(p("colorFilter"), $self.color_filter);
            float(p_range("hueShift", -180.0, 180.0), $self.hue_shift);
            float(p_range("temperature", -1.0, 1.0), $self.temperature);
            float(p_range("tint", -1.0, 1.0), $self.tint);
            custom {
                read => { group_read($ar, $ov, "overrideVignette", Self::VIGNETTE); },
                write => { group($ar, $ov, "overrideVignette", Self::VIGNETTE); }
            };
            float(p_range("vignette", 0.0, 1.0), $self.vignette);
            custom {
                read => { group_read($ar, $ov, "overrideDepthOfField", Self::DOF); },
                write => { group($ar, $ov, "overrideDepthOfField", Self::DOF); }
            };
            bool(p("depthOfField"), $self.dof);
            float(p("focusDistance"), $self.focus_distance);
            float(p("focusRange"), $self.focus_range);
            float(p_range("dofMaxBlur", 0.0, 1.0), $self.dof_max_blur);
            custom {
                read => { group_read($ar, $ov, "overrideMotionBlur", Self::MOTION); },
                write => { group($ar, $ov, "overrideMotionBlur", Self::MOTION); }
            };
            bool(p("motionBlur"), $self.motion_blur);
            float(p_range("motionBlurIntensity", 0.0, 2.0), $self.motion_blur_intensity);
            custom {
                read => { group_read($ar, $ov, "overrideAmbientOcclusion", Self::AO); },
                write => { group($ar, $ov, "overrideAmbientOcclusion", Self::AO); }
            };
            bool(p("ambientOcclusion"), $self.ssao);
            float(p_range("aoRadius", 0.05, 4.0), $self.ssao_radius);
            float(p_range("aoIntensity", 0.0, 2.0), $self.ssao_intensity);
            bool(p("contactShadows"), $self.contact_shadows);
            float(p_range("contactShadowLength", 0.05, 2.0), $self.contact_shadow_length);
            float(p_range("contactShadowStrength", 0.0, 1.0), $self.contact_shadow_strength);
            custom {
                read => { group_read($ar, $ov, "overrideScreenSpaceReflections", Self::SSR); },
                write => { group($ar, $ov, "overrideScreenSpaceReflections", Self::SSR); }
            };
            bool(p("screenSpaceReflections"), $self.ssr);
            float(p_range("ssrIntensity", 0.0, 1.0), $self.ssr_intensity);
            float(p_range("ssrMaxDistance", 1.0, 500.0), $self.ssr_max_distance);
            float(p_range("ssrThickness", 0.01, 5.0), $self.ssr_thickness);
            custom {
                read => { group_read($ar, $ov, "overrideGlobalIllumination", Self::SSRTGI); },
                write => { group($ar, $ov, "overrideGlobalIllumination", Self::SSRTGI); }
            };
            bool(p("globalIllumination"), $self.ssrtgi);
            choice(p("giPreset"), $self.ssrtgi_preset, &["Low", "Medium", "High", "Ultra", "Extreme", "Custom"]);
            choice(p("giResolution"), $self.ssrtgi_resolution, &["Quarter", "Half", "Full"]);
            int(p("giRays"), $self.ssrtgi_rays);
            int(p("giSteps"), $self.ssrtgi_steps);
            float(p_range("giRadius", 0.1, 100.0), $self.ssrtgi_radius);
            float(p_range("giThickness", 0.01, 5.0), $self.ssrtgi_thickness);
            float(p_range("giOcclusionIntensity", 0.0, 4.0), $self.ssrtgi_ao_intensity);
            float(p_range("giBounceIntensity", 0.0, 4.0), $self.ssrtgi_gi_intensity);
            bool(p("giBentNormals"), $self.ssrtgi_bent_normals);
            bool(p("giDenoise"), $self.ssrtgi_denoise);
            custom {
                read => { group_read($ar, $ov, "overrideLens", Self::LENS); },
                write => { group($ar, $ov, "overrideLens", Self::LENS); }
            };
            float(p_range("chromaticAberration", 0.0, 1.0), $self.chromatic_aberration);
            float(p_range("grain", 0.0, 1.0), $self.grain);
            float(p_range("lensDistortion", -1.0, 1.0), $self.lens_distortion);
            float(p_range("lensDistortionScale", 0.01, 5.0), $self.lens_distortion_scale);
            vector2(p("lensDistortionCenter"), $self.lens_distortion_center);
            custom {
                read => { group_read($ar, $ov, "overrideVolumetricLighting", Self::VOLUMETRIC); },
                write => { group($ar, $ov, "overrideVolumetricLighting", Self::VOLUMETRIC); }
            };
            bool(p("volumetricLighting"), $self.volumetric_lighting);
            float(p_range("volumetricDensity", 0.0, 1.0), $self.volumetric_density);
            float(p_range("volumetricScattering", 0.0, 8.0), $self.volumetric_scattering);
            float(p_range("volumetricAnisotropy", -0.9, 0.9), $self.volumetric_anisotropy);
            float(p_range("volumetricMaxDistance", 1.0, 1000.0), $self.volumetric_max_distance);
            float(p_range("volumetricHeightFalloff", 0.0, 2.0), $self.volumetric_height_falloff);
            float(p("volumetricBaseHeight"), $self.volumetric_base_height);
            colour(p("volumetricColor"), $self.volumetric_albedo);
            float(p_range("volumetricAmbient", 0.0, 4.0), $self.volumetric_ambient);
            float(p_range("volumetricNoiseIntensity", 0.0, 1.0), $self.volumetric_noise_intensity);
            float(p_range("volumetricNoiseScale", 0.001, 4.0), $self.volumetric_noise_scale);
            vector(p("volumetricNoiseSpeed"), $self.volumetric_noise_speed);
            asset_ref(p_asset("volumetricNoiseTexture", "Texture"), $self.volumetric_noise_texture);
        );
    };
}

impl PostSettings {
    // Parameter groups (Volume override bits).
    pub const EXPOSURE: u32 = 1;
    pub const BLOOM: u32 = 2;
    pub const GRADING: u32 = 4;
    pub const VIGNETTE: u32 = 8;
    pub const DOF: u32 = 16;
    pub const MOTION: u32 = 32;
    pub const AO: u32 = 64;
    pub const LENS: u32 = 128;
    pub const SSR: u32 = 256;
    pub const SSRTGI: u32 = 512;
    pub const VOLUMETRIC: u32 = 1024;

    /// The effects of a 3D camera nobody configured: clean out-of-the-box look without noisy quarter-res 1-ray SSRTGI.
    pub fn out_of_the_box() -> Self {
        Self {
            enabled: true,
            auto_exposure: true,
            tonemap: 3, // AgX
            bloom_intensity: 0.25,
            ssao: true,
            ssao_radius: 0.65,
            ssao_intensity: 1.0,
            ssrtgi: false,
            ssr: true,
            ssr_half: true,
            contact_shadows: true,
            ..Self::default()
        }
    }

    /// What a preset traces: the divisor of the resolution, rays per pixel and steps per ray.
    pub fn ssrtgi_quality(&self) -> (u32, u32, u32) {
        match self.ssrtgi_preset {
            0 => (4, 1, 8),
            1 => (2, 2, 12),
            2 => (2, 4, 16),
            3 => (1, 4, 24),
            4 => (1, 8, 32),
            _ => (
                match self.ssrtgi_resolution {
                    0 => 4,
                    1 => 2,
                    _ => 1,
                },
                self.ssrtgi_rays.clamp(1, 64) as u32,
                self.ssrtgi_steps.clamp(1, 128) as u32,
            ),
        }
    }

    /// Read-only Inspector/serialization of the effect parameters.
    pub fn describe_read(&self, ar: &mut dyn ReadArchive, overrides: Option<u32>) {
        post_settings_fields!(@read, self, ar, overrides);
    }

    /// Inspector/serialization of the effect parameters; `overrides` (Volume) adds one "override" flag per group.
    pub fn describe(&mut self, ar: &mut dyn Archive, mut overrides: Option<&mut u32>) {
        let o = &mut overrides;
        post_settings_fields!(@write, self, ar, o);
    }
}

/// Camera-level image effects (volumes blend on top).
#[derive(Clone, Debug, Default)]
pub struct PostProcess {
    pub settings: PostSettings,
}

impl PostProcess {
    /// The settings with `enabled` taken from the component's enabled flag (`ComponentEntry::enabled`).
    pub fn to_settings(&self, enabled: bool) -> PostSettings {
        let mut s = self.settings.clone();
        s.enabled = enabled;
        s
    }
}

impl Component for PostProcess {
    fn type_name(&self) -> &'static str {
        "PostProcess"
    }
    fn describe_read(&self, ar: &mut dyn ReadArchive) {
        self.settings.describe_read(ar, None);
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        self.settings.describe(ar, None);
    }
}

/// Post-processing volume (FR-GFX-11): global, or a local box (`size`, in local space) that fades in over
/// `blend_distance`. Volumes are applied in priority order; each overrides the parameter groups that are on.
#[derive(Clone, Debug)]
pub struct Volume {
    pub is_global: bool,
    pub priority: f32,
    pub weight: f32,
    pub blend_distance: f32,
    pub size: Vec3,
    /// [`PostSettings`] group bits.
    pub overrides: u32,
    pub profile: PostSettings,
}

impl Default for Volume {
    fn default() -> Self {
        Self {
            is_global: true,
            priority: 0.0,
            weight: 1.0,
            blend_distance: 0.0,
            size: Vec3::new(10.0, 10.0, 10.0),
            overrides: 0,
            profile: PostSettings::default(),
        }
    }
}

impl Component for Volume {
    fn type_name(&self) -> &'static str {
        "Volume"
    }
    describe_fields!(self, ar => {
        bool(p("isGlobal"), self.is_global);
        float(p("priority"), self.priority);
        float(p_range("weight", 0.0, 1.0), self.weight);
        float(p("blendDistance"), self.blend_distance);
        vector(p("size"), self.size);
        custom {
            read => { self.profile.describe_read(ar, Some(self.overrides)); },
            write => { self.profile.describe(ar, Some(&mut self.overrides)); }
        };
    });
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Effects switched on by a volume fade in with its weight; switched off when it dominates.
fn effect(on: &mut bool, target: bool, amount: &mut f32, target_amount: f32, t: f32) {
    if target && !*on {
        *on = true;
        *amount = target_amount * t;
    } else if target {
        *amount = mix(*amount, target_amount, t);
    } else if t > 0.5 {
        *on = false;
    }
}

/// Whether the camera has a PostProcess component that is switched off: no effects, anti-aliasing included.
pub fn post_process_disabled(scene: &Scene, camera: ObjectId) -> bool {
    scene.find_component::<PostProcess>(camera).and_then(|id| scene.component(id)).is_some_and(|e| !e.enabled)
}

/// Effects for a camera: its PostProcess component, then the volumes around `camera_pos`. `enabled` is false
/// when no component or volume applies.
pub fn resolve_post_settings(scene: &Scene, camera: Option<ObjectId>, camera_pos: Vec3) -> PostSettings {
    resolve_camera_post(scene, camera, camera_pos, false)
}

/// [`resolve_post_settings`] on top of what a camera has by itself: with `out_of_the_box`, a camera without a
/// PostProcess component starts from [`PostSettings::out_of_the_box`]. A disabled component still means no effects.
pub fn resolve_camera_post(
    scene: &Scene,
    camera: Option<ObjectId>,
    camera_pos: Vec3,
    out_of_the_box: bool,
) -> PostSettings {
    let mut s = PostSettings::default();
    let mut any = false;
    match camera.and_then(|c| scene.find_component::<PostProcess>(c)).and_then(|id| scene.component(id)) {
        Some(e) => {
            if e.enabled
                && let Some(pp) = e.data.downcast_ref::<PostProcess>()
            {
                s = pp.to_settings(e.enabled);
                any = true;
            }
        }
        None if out_of_the_box => {
            s = PostSettings::out_of_the_box();
            any = true;
        }
        None => {}
    }
    let mut volumes: smallvec::SmallVec<[(ObjectId, &Volume); 8]> = smallvec::SmallVec::new();
    let mut last_owner = zengine_core::NULL_ID;
    for e in scene.entries::<Volume>() {
        if e.owner == last_owner {
            continue;
        }
        last_owner = e.owner;
        if e.enabled && e.data.weight > 0.0 && scene.active_in_hierarchy(e.owner) {
            volumes.push((e.owner, &e.data));
        }
    }
    if volumes.len() > 1 {
        volumes.sort_by(|a, b| a.1.priority.partial_cmp(&b.1.priority).unwrap_or(std::cmp::Ordering::Equal));
    }
    for (go, v) in volumes {
        let mut t = clamp(v.weight, 0.0, 1.0);
        if !v.is_global {
            // Distance from the camera to the volume's box (0 inside).
            let w = scene.local_to_world(go);
            let local = w.inverse().transform_point(camera_pos);
            let h = v.size * 0.5;
            let c = Vec3::new(clamp(local.x, -h.x, h.x), clamp(local.y, -h.y, h.y), clamp(local.z, -h.z, h.z));
            let d = (camera_pos - w.transform_point(c)).length();
            let f = if v.blend_distance > 0.0 {
                1.0 - clamp(d / v.blend_distance, 0.0, 1.0)
            } else if d <= 1e-4 {
                1.0
            } else {
                0.0
            };
            t *= f;
        }
        if t <= 0.0 {
            continue;
        }
        any = true;
        let pr = &v.profile;
        let o = v.overrides;
        if o & PostSettings::EXPOSURE != 0 {
            s.exposure = mix(s.exposure, pr.exposure, t);
            if t > 0.5 {
                s.tonemap = pr.tonemap;
                s.auto_exposure = pr.auto_exposure;
            }
        }
        if o & PostSettings::BLOOM != 0 {
            effect(&mut s.bloom, pr.bloom, &mut s.bloom_intensity, pr.bloom_intensity, t);
            s.bloom_threshold = mix(s.bloom_threshold, pr.bloom_threshold, t);
        }
        if o & PostSettings::GRADING != 0 {
            s.saturation = mix(s.saturation, pr.saturation, t);
            s.contrast = mix(s.contrast, pr.contrast, t);
            s.color_filter = Color::rgba(
                mix(s.color_filter.r, pr.color_filter.r, t),
                mix(s.color_filter.g, pr.color_filter.g, t),
                mix(s.color_filter.b, pr.color_filter.b, t),
                1.0,
            );
            s.hue_shift = mix(s.hue_shift, pr.hue_shift, t);
            s.temperature = mix(s.temperature, pr.temperature, t);
            s.tint = mix(s.tint, pr.tint, t);
        }
        if o & PostSettings::VIGNETTE != 0 {
            s.vignette = mix(s.vignette, pr.vignette, t);
        }
        if o & PostSettings::DOF != 0 {
            effect(&mut s.dof, pr.dof, &mut s.dof_max_blur, pr.dof_max_blur, t);
            s.focus_distance = mix(s.focus_distance, pr.focus_distance, t);
            s.focus_range = mix(s.focus_range, pr.focus_range, t);
        }
        if o & PostSettings::MOTION != 0 {
            effect(&mut s.motion_blur, pr.motion_blur, &mut s.motion_blur_intensity, pr.motion_blur_intensity, t);
        }
        if o & PostSettings::AO != 0 {
            effect(&mut s.ssao, pr.ssao, &mut s.ssao_intensity, pr.ssao_intensity, t);
            s.ssao_radius = mix(s.ssao_radius, pr.ssao_radius, t);
        }
        if o & PostSettings::SSR != 0 {
            effect(&mut s.ssr, pr.ssr, &mut s.ssr_intensity, pr.ssr_intensity, t);
            s.ssr_max_distance = mix(s.ssr_max_distance, pr.ssr_max_distance, t);
            s.ssr_thickness = mix(s.ssr_thickness, pr.ssr_thickness, t);
            if t > 0.5 {
                s.ssr_half = false;
            }
        }
        if o & PostSettings::SSRTGI != 0 {
            effect(&mut s.ssrtgi, pr.ssrtgi, &mut s.ssrtgi_gi_intensity, pr.ssrtgi_gi_intensity, t);
            s.ssrtgi_ao_intensity = mix(s.ssrtgi_ao_intensity, pr.ssrtgi_ao_intensity, t);
            s.ssrtgi_radius = mix(s.ssrtgi_radius, pr.ssrtgi_radius, t);
            s.ssrtgi_thickness = mix(s.ssrtgi_thickness, pr.ssrtgi_thickness, t);
            if t > 0.5 {
                s.ssrtgi_preset = pr.ssrtgi_preset;
                s.ssrtgi_resolution = pr.ssrtgi_resolution;
                s.ssrtgi_rays = pr.ssrtgi_rays;
                s.ssrtgi_steps = pr.ssrtgi_steps;
                s.ssrtgi_bent_normals = pr.ssrtgi_bent_normals;
                s.ssrtgi_denoise = pr.ssrtgi_denoise;
            }
        }
        if o & PostSettings::LENS != 0 {
            s.chromatic_aberration = mix(s.chromatic_aberration, pr.chromatic_aberration, t);
            s.grain = mix(s.grain, pr.grain, t);
            s.lens_distortion = mix(s.lens_distortion, pr.lens_distortion, t);
            s.lens_distortion_scale = mix(s.lens_distortion_scale, pr.lens_distortion_scale, t);
            s.lens_distortion_center = s.lens_distortion_center * (1.0 - t) + pr.lens_distortion_center * t;
        }
        if o & PostSettings::VOLUMETRIC != 0 {
            effect(
                &mut s.volumetric_lighting,
                pr.volumetric_lighting,
                &mut s.volumetric_density,
                pr.volumetric_density,
                t,
            );
            s.volumetric_scattering = mix(s.volumetric_scattering, pr.volumetric_scattering, t);
            s.volumetric_anisotropy = mix(s.volumetric_anisotropy, pr.volumetric_anisotropy, t);
            s.volumetric_max_distance = mix(s.volumetric_max_distance, pr.volumetric_max_distance, t);
            s.volumetric_height_falloff = mix(s.volumetric_height_falloff, pr.volumetric_height_falloff, t);
            s.volumetric_base_height = mix(s.volumetric_base_height, pr.volumetric_base_height, t);
            s.volumetric_albedo = Color::rgba(
                mix(s.volumetric_albedo.r, pr.volumetric_albedo.r, t),
                mix(s.volumetric_albedo.g, pr.volumetric_albedo.g, t),
                mix(s.volumetric_albedo.b, pr.volumetric_albedo.b, t),
                1.0,
            );
            s.volumetric_ambient = mix(s.volumetric_ambient, pr.volumetric_ambient, t);
            s.volumetric_noise_intensity = mix(s.volumetric_noise_intensity, pr.volumetric_noise_intensity, t);
            s.volumetric_noise_scale = mix(s.volumetric_noise_scale, pr.volumetric_noise_scale, t);
            s.volumetric_noise_speed = s.volumetric_noise_speed * (1.0 - t) + pr.volumetric_noise_speed * t;
            if t > 0.5 && !pr.volumetric_noise_texture.is_empty() {
                s.volumetric_noise_texture = pr.volumetric_noise_texture.clone();
            }
        }
    }
    s.enabled = any;
    s
}
