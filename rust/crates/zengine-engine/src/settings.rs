//! Project settings (C++ `ProjectSettings` in Engine.h / Engine.cpp): `ProjectSettings/ProjectSettings.json`.
//!
//! [`ProjectSettings::to_json`] writes the same keys, in the same order and with the same omissions as C++, so a
//! file saved by one engine is byte-identical when saved by the other (floats are stored as the double value of
//! the `f32`, as nlohmann did: 0.02 is written as 0.019999999552965164).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_core::{Json, files};
use zengine_math::{Vec2, Vec3};
use zengine_nav::{NAV_MAX_AREAS, NavArea, default_nav_areas};

/// Upscaling modes of [`ProjectSettings::upscaling`] by value.
pub const UPSCALING_NAMES: [&str; 4] = ["Off", "Bilinear", "FSR 1", "FSR 3.1"];

/// Anti-aliasing modes of [`ProjectSettings::antialiasing`] by value (a camera counts the same from 1 on).
pub const ANTIALIASING_NAMES: [&str; 6] = ["Auto", "Off", "FXAA", "SMAA", "TAA", "FastTAA"];

/// A scene of the Build Settings list.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildScene {
    pub path: String,
    pub enabled: bool,
}

/// A named build profile: target platform, scripting backend, flags, defines, output folder and optional scene list.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildProfile {
    pub name: String,
    /// Target platform: 0 Windows x64, 1 Linux x64, 2 Web (WebGL 2 / WebGPU).
    pub target: i32,
    /// Scripting backend: 0 CoreCLR (JIT), 1 NativeAOT.
    pub scripting_backend: i32,
    pub development_build: bool,
    /// Dedicated server: headless player without textures, audio and fonts.
    pub server_build: bool,
    /// Web builds only: enables WebAssembly threads (`-pthread` / `SharedArrayBuffer`, requires COOP/COEP headers).
    pub web_multithreading: bool,
    /// Extra scripting defines for this profile, separated by ';' or ','.
    pub scripting_defines: String,
    /// Output folder (project-relative or absolute); empty = default `Build/<Product>-<Profile>`.
    pub output: String,
    /// When true, `scenes` replaces `ProjectSettings::build_scenes` for builds with this profile.
    pub override_scenes: bool,
    pub scenes: Vec<BuildScene>,
}

impl BuildProfile {
    pub fn target_name(target: i32) -> &'static str {
        match target {
            0 => "windows",
            1 => "linux",
            2 => "web",
            _ => Self::target_name(ProjectSettings::host_build_target()),
        }
    }

    pub fn target_from_name(s: &str) -> Option<i32> {
        if s.eq_ignore_ascii_case("windows") {
            Some(0)
        } else if s.eq_ignore_ascii_case("linux") {
            Some(1)
        } else if s.eq_ignore_ascii_case("web") {
            Some(2)
        } else {
            None
        }
    }

    pub fn default_for_target(name: impl Into<String>, target: i32) -> Self {
        Self {
            name: name.into(),
            target: target.clamp(0, 2),
            scripting_backend: 0,
            development_build: false,
            server_build: false,
            web_multithreading: false,
            scripting_defines: String::new(),
            output: String::new(),
            override_scenes: false,
            scenes: Vec::new(),
        }
    }

    pub fn scripting_define_list(&self) -> Vec<String> {
        split_scripting_defines(&self.scripting_defines)
    }

    pub fn to_json(&self) -> Json {
        let mut j = Map::new();
        j.insert("name".into(), json!(self.name));
        j.insert("target".into(), json!(Self::target_name(self.target)));
        if self.scripting_backend == 1 {
            j.insert("scriptingBackend".into(), json!("aot"));
        }
        if self.development_build {
            j.insert("developmentBuild".into(), json!(true));
        }
        if self.server_build && self.target != 2 {
            j.insert("serverBuild".into(), json!(true));
        }
        if self.web_multithreading && self.target == 2 {
            j.insert("webMultithreading".into(), json!(true));
        }
        if !self.scripting_defines.is_empty() {
            j.insert("scriptingDefines".into(), json!(self.scripting_defines));
        }
        if !self.output.is_empty() {
            j.insert("output".into(), json!(self.output));
        }
        if self.override_scenes {
            j.insert("overrideScenes".into(), json!(true));
        }
        if !self.scenes.is_empty() {
            let bs: Vec<Json> = self.scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect();
            j.insert("scenes".into(), Json::Array(bs));
        }
        Json::Object(j)
    }

    pub fn to_json_full(&self) -> Json {
        let mut j = self.to_json();
        if let Some(m) = j.as_object_mut() {
            let backend = if self.scripting_backend == 1 { "aot" } else { "coreclr" };
            let bs: Vec<Json> = self.scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect();
            for (k, v) in [
                ("scriptingBackend", json!(backend)),
                ("developmentBuild", json!(self.development_build)),
                ("serverBuild", json!(self.server_build && self.target != 2)),
                ("webMultithreading", json!(self.web_multithreading && self.target == 2)),
                ("scriptingDefines", json!(self.scripting_defines)),
                ("output", json!(self.output)),
                ("overrideScenes", json!(self.override_scenes)),
                ("scenes", Json::Array(bs)),
            ] {
                m.entry(k).or_insert(v);
            }
        }
        j
    }

    pub fn from_json(j: &Json) -> Option<Self> {
        if !j.is_object() {
            return None;
        }
        let name = get_str(j, "name", "");
        if name.trim().is_empty() {
            return None;
        }
        let target = match j.get("target") {
            Some(Json::String(s)) => Self::target_from_name(s).unwrap_or_else(ProjectSettings::host_build_target),
            Some(v) => v
                .as_i64()
                .or_else(|| v.as_f64().map(|x| x as i64))
                .filter(|v| (0..=2).contains(v))
                .map_or_else(ProjectSettings::host_build_target, |v| v as i32),
            None => ProjectSettings::host_build_target(),
        };
        let scripting_backend = match j.get("scriptingBackend") {
            Some(Json::String(s)) => i32::from(s.eq_ignore_ascii_case("aot")),
            Some(_) => get_i32(j, "scriptingBackend", 0).clamp(0, 1),
            None => 0,
        };
        let development_build = get_bool(j, "developmentBuild", false);
        let server_build = target != 2 && get_bool(j, "serverBuild", false);
        let web_multithreading = target == 2 && get_bool(j, "webMultithreading", false);
        let scripting_defines = get_str(j, "scriptingDefines", "");
        let output = get_str(j, "output", "");
        let override_scenes = get_bool(j, "overrideScenes", false);
        let mut scenes = Vec::new();
        if let Some(a) = j.get("scenes").and_then(Json::as_array) {
            for b in a.iter().filter(|b| b.is_object()) {
                let path = get_str(b, "path", "");
                if !path.is_empty() {
                    scenes.push(BuildScene { path, enabled: get_bool(b, "enabled", true) });
                }
            }
        }
        Some(Self {
            name,
            target,
            scripting_backend,
            development_build,
            server_build,
            web_multithreading,
            scripting_defines,
            output,
            override_scenes,
            scenes,
        })
    }
}

fn split_scripting_defines(s: &str) -> Vec<String> {
    s.split([';', ',']).map(|s| s.trim_matches([' ', '\t'])).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn sanitize_path_part(s: &str) -> String {
    s.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect()
}

/// Built-in tags (custom ones are added in the settings).
pub const BUILTIN_TAGS: [&str; 7] =
    ["Untagged", "Respawn", "Finish", "EditorOnly", "MainCamera", "Player", "GameController"];

/// Default window presentation mode names for `ProjectSettings::default_fullscreen_mode`.
pub const FULLSCREEN_MODE_NAMES: [&str; 4] = ["ExclusiveFullScreen", "FullScreenWindow", "MaximizedWindow", "Windowed"];

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectSettings {
    pub product_name: String,
    pub company_name: String,
    pub version: String,
    /// Texture or `.ico` asset reference (or project-relative path) used as the built player's icon.
    pub icon: String,
    pub start_scene: String,
    /// Solution file the IDE opens for scripts: "auto" (.slnx when the installed Visual Studio supports it), "sln",
    /// "slnx".
    pub script_solution: String,
    /// Project-wide scripting define symbols, separated by ';' (e.g. "MY_FEATURE;DEBUG_AI").
    pub scripting_defines: String,
    /// Enter Play Mode: reload the script assemblies so static fields start fresh.
    pub reload_scripts_on_play: bool,
    /// Build Settings: scenes of the game in build-index order (disabled ones are left out); empty = start scene only.
    pub build_scenes: Vec<BuildScene>,
    /// Named build profiles (`buildProfiles` in ProjectSettings.json).
    pub build_profiles: Vec<BuildProfile>,
    /// Name of the active build profile (`activeBuildProfile` in ProjectSettings.json).
    pub active_build_profile: String,
    pub development_build: bool,
    /// Dedicated server: headless player without textures, audio and fonts.
    pub server_build: bool,
    /// Build Settings platform: 0 Windows x64, 1 Linux x64, -1 this machine's platform.
    pub build_target: i32,
    /// Build Settings scripting backend: 0 CoreCLR (JIT, the .NET runtime goes along), 1 NativeAOT (the scripts
    /// compiled to native code with the engine's managed layer into one game library).
    pub scripting_backend: i32,
    /// Last output folder (project-relative or absolute).
    pub build_output: String,
    /// The project's mixer asset (groups, effects, snapshots).
    pub audio_mixer: String,
    /// How many voices are audible at once.
    pub max_real_voices: i32,
    /// Custom tags (see [`BUILTIN_TAGS`]).
    pub tags: Vec<String>,
    /// Sorting layers for sprites ("Default" is implicit and always first).
    pub sorting_layers: Vec<String>,
    /// Navigation areas (index = area id): 0 Walkable, 1 Not Walkable, 2 Jump, then user areas.
    pub nav_areas: Vec<NavArea>,
    /// How equal sprites are ordered: 0 default (camera depth), 1 perspective (distance to the camera),
    /// 2 orthographic (camera depth), 3 custom axis.
    pub transparency_sort_mode: i32,
    pub transparency_sort_axis: Vec3,
    /// Script Execution Order overrides (class name -> order).
    pub execution_order: BTreeMap<String, i32>,
    pub gravity: Vec3,
    pub gravity_2d: Vec2,
    pub fixed_timestep: f32,
    /// Directional light shadow cascades (1-4).
    pub shadow_cascades: i32,
    /// Distance from the camera the cascades cover.
    pub shadow_distance: f32,
    /// 3D cameras without a PostProcess component get the out-of-the-box lighting.
    pub auto_lighting: bool,
    /// The graphics APIs the game tries, in order (keys: d3d12, vulkan, metal, opengl); empty: the platform's
    /// default order.
    pub graphics_apis: Vec<String>,
    /// Anti-aliasing of cameras that leave it to the project: 0 auto (SMAA on automatically lit cameras), 1 off,
    /// 2 FXAA, 3 SMAA, 4 TAA ([`ANTIALIASING_NAMES`]).
    pub antialiasing: i32,
    /// Upscaling of the game's frames: 0 off, 1 bilinear, 2 AMD FSR 1, 3 AMD FSR 3.1; the scenes are drawn at
    /// `render_scale` (0.25..1) of the window, the UI at full size. `fsr_sharpness` 0..1 (1 the sharpest), of TAA
    /// too.
    pub upscaling: i32,
    pub render_scale: f32,
    pub fsr_sharpness: f32,
    /// Dynamic resolution: where the GPU's frame time is measured (WebGPU), the player lowers the scenes' scale below
    /// `render_scale` (to half at most) while the GPU misses 60 FPS and raises it back when there is room; with
    /// upscaling off it upscales with FSR 1. FSR 3.1 keeps its scale.
    pub dynamic_resolution: bool,
    /// Mipmap streaming of textures imported with Streaming Mipmaps: the GPU holds the levels their objects need,
    /// within `streaming_budget_mb` of texture memory, dropping at most `streaming_max_level_reduction` levels.
    pub texture_streaming: bool,
    pub streaming_budget_mb: f32,
    pub streaming_max_level_reduction: i32,
    /// Ray tracing: GPU devices are made with ray queries (DX12 or Vulkan) for compute kernels that trace rays
    /// through RayTracingAccelerationStructure. DX12 then compiles shaders with DXC, so builds ship its library.
    /// Read when the editor or the player starts.
    pub ray_tracing: bool,
    /// Diagnostic and validation switches configurable in Project Settings / Editor (`FR-DIA-06`).
    pub diagnostics: zengine_platform::profiler::DiagSwitches,
    /// Default window mode when a standalone player starts (0 ExclusiveFullScreen, 1 FullScreenWindow,
    /// 2 MaximizedWindow, 3 Windowed).
    pub default_fullscreen_mode: i32,
    /// Default cursor lock in Play Mode (`true` -> `CursorLockMode.Locked`).
    pub default_cursor_locked: bool,
    /// Default cursor visibility in Play Mode (`false` -> hidden).
    pub default_cursor_visible: bool,
    pub layer_names: [String; 32],
    pub collision_matrix: [u32; 32],
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            product_name: "My ZEngine Game".into(),
            company_name: "DefaultCompany".into(),
            version: "0.1.0".into(),
            icon: String::new(),
            start_scene: "Assets/Scenes/Main.scene".into(),
            script_solution: "auto".into(),
            scripting_defines: String::new(),
            reload_scripts_on_play: true,
            build_scenes: Vec::new(),
            build_profiles: Vec::new(),
            active_build_profile: String::new(),
            development_build: false,
            server_build: false,
            build_target: -1,
            scripting_backend: 0,
            build_output: String::new(),
            audio_mixer: String::new(),
            max_real_voices: 32,
            tags: Vec::new(),
            sorting_layers: Vec::new(),
            nav_areas: default_nav_areas(),
            transparency_sort_mode: 0,
            transparency_sort_axis: Vec3::new(0.0, 1.0, 0.0),
            execution_order: BTreeMap::new(),
            gravity: Vec3::new(0.0, -9.81, 0.0),
            gravity_2d: Vec2::new(0.0, -9.81),
            fixed_timestep: 0.02,
            shadow_cascades: 4,
            shadow_distance: 150.0,
            auto_lighting: true,
            ray_tracing: false,
            diagnostics: zengine_platform::profiler::DiagSwitches::default(),
            graphics_apis: Vec::new(),
            antialiasing: 0,
            upscaling: 0,
            render_scale: 1.0,
            fsr_sharpness: 0.9,
            dynamic_resolution: true,
            texture_streaming: false,
            streaming_budget_mb: 512.0,
            streaming_max_level_reduction: 2,
            default_fullscreen_mode: 3,
            default_cursor_locked: true,
            default_cursor_visible: false,
            layer_names: Self::default_layer_names(),
            collision_matrix: Self::default_collision_matrix(),
        }
    }
}

fn f(v: f32) -> Json {
    json!(v as f64)
}

fn get_str(j: &Json, key: &str, default: &str) -> String {
    j.get(key).and_then(Json::as_str).unwrap_or(default).to_owned()
}
fn get_bool(j: &Json, key: &str, default: bool) -> bool {
    j.get(key).and_then(Json::as_bool).unwrap_or(default)
}
fn get_i32(j: &Json, key: &str, default: i32) -> i32 {
    j.get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|x| x as i64)))
        .map_or(default, |v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}
fn get_f32(j: &Json, key: &str, default: f32) -> f32 {
    j.get(key).and_then(Json::as_f64).map_or(default, |v| v as f32)
}
fn floats(j: &Json, key: &str, len: usize) -> Option<Vec<f32>> {
    let a = j.get(key)?.as_array().filter(|a| a.len() >= len)?;
    Some(a.iter().take(len).map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
}

impl ProjectSettings {
    pub fn temporal_upscale(&self) -> Option<(f32, f32)> {
        (self.upscaling == 3).then_some((self.render_scale, self.fsr_sharpness))
    }

    /// Every top-level key [`ProjectSettings::from_json`] reads (`to_json` leaves some out at their defaults).
    pub const KEYS: [&'static str; 45] = [
        "productName",
        "companyName",
        "version",
        "startScene",
        "scriptSolution",
        "scriptingDefines",
        "reloadScriptsOnPlay",
        "audioMixer",
        "buildScenes",
        "activeBuildProfile",
        "buildProfiles",
        "developmentBuild",
        "serverBuild",
        "buildTarget",
        "scriptingBackend",
        "buildOutput",
        "maxRealVoices",
        "sortingLayers",
        "transparencySortMode",
        "navAreas",
        "transparencySortAxis",
        "tags",
        "executionOrder",
        "gravity2D",
        "gravity",
        "fixedTimestep",
        "shadowCascades",
        "shadowDistance",
        "autoLighting",
        "rayTracing",
        "graphicsApis",
        "antiAliasing",
        "upscaling",
        "renderScale",
        "fsrSharpness",
        "dynamicResolution",
        "streamingMipmaps",
        "streamingMipmapsMemoryBudget",
        "streamingMipmapsMaxLevelReduction",
        "defaultFullScreenMode",
        "defaultCursorLocked",
        "defaultCursorVisible",
        "layers",
        "collisionMatrix",
        "diagnostics",
    ];

    /// The renderer's texture streaming (None when off).
    pub fn texture_streaming(&self) -> Option<zengine_render::TextureStreaming> {
        self.texture_streaming.then(|| zengine_render::TextureStreaming {
            budget_mb: self.streaming_budget_mb,
            max_level_reduction: self.streaming_max_level_reduction.clamp(0, 7) as u32,
        })
    }

    pub fn default_layer_names() -> [String; 32] {
        let mut n: [String; 32] = std::array::from_fn(|_| String::new());
        n[0] = "Default".into();
        n[1] = "TransparentFX".into();
        n[2] = "Ignore Raycast".into();
        n[4] = "Water".into();
        n[5] = "UI".into();
        n
    }

    pub fn default_collision_matrix() -> [u32; 32] {
        [u32::MAX; 32]
    }

    /// Scenes of a build: the enabled build scenes, else the start scene.
    pub fn scenes_in_build(&self) -> Vec<String> {
        let mut out: Vec<String> = self.build_scenes.iter().filter(|b| b.enabled).map(|b| b.path.clone()).collect();
        if out.is_empty() && !self.start_scene.is_empty() {
            out.push(self.start_scene.clone());
        }
        out
    }

    /// Built-in tags followed by the custom ones (without duplicates).
    pub fn all_tags(&self) -> Vec<String> {
        let mut all: Vec<String> = BUILTIN_TAGS.iter().map(|s| s.to_string()).collect();
        for t in &self.tags {
            if !all.contains(t) {
                all.push(t.clone());
            }
        }
        all
    }

    /// Area index of a navigation area name, -1 when unknown.
    pub fn nav_area_from_name(&self, name: &str) -> i32 {
        zengine_nav::nav_area_from_name(&self.nav_areas, name)
    }

    /// "Default" followed by the custom sorting layers.
    pub fn all_sorting_layers(&self) -> Vec<String> {
        let mut v = vec!["Default".to_owned()];
        v.extend(self.sorting_layers.iter().cloned());
        v
    }

    /// Index of a sorting layer; unknown names sort as Default (0).
    pub fn sorting_layer_index(&self, name: &str) -> i32 {
        self.sorting_layers.iter().position(|l| l == name).map_or(0, |i| i as i32 + 1)
    }

    /// The scripting defines split at ';' and ',' (trimmed, empty entries dropped).
    pub fn scripting_define_list(&self) -> Vec<String> {
        split_scripting_defines(&self.scripting_defines)
    }

    pub fn host_build_target() -> i32 {
        if cfg!(windows) { 0 } else { 1 }
    }

    pub fn find_build_profile_index(&self, name: &str) -> Option<usize> {
        self.build_profiles
            .iter()
            .position(|p| p.name == name)
            .or_else(|| self.build_profiles.iter().position(|p| p.name.eq_ignore_ascii_case(name)))
    }

    pub fn find_build_profile(&self, name: &str) -> Option<&BuildProfile> {
        self.find_build_profile_index(name).and_then(|i| self.build_profiles.get(i))
    }

    pub fn active_profile_index(&self) -> Option<usize> {
        if self.build_profiles.is_empty() {
            return None;
        }
        self.find_build_profile_index(&self.active_build_profile).or(Some(0))
    }

    pub fn active_profile(&self) -> Option<&BuildProfile> {
        self.active_profile_index().and_then(|i| self.build_profiles.get(i))
    }

    pub fn active_profile_mut(&mut self) -> Option<&mut BuildProfile> {
        self.active_profile_index().and_then(|i| self.build_profiles.get_mut(i))
    }

    pub fn unique_build_profile_name(&self, base: &str, skip_index: Option<usize>) -> String {
        let base = base.trim();
        let base = if base.is_empty() { "Profile" } else { base };
        let taken = |cand: &str| {
            self.build_profiles
                .iter()
                .enumerate()
                .any(|(i, p)| Some(i) != skip_index && p.name.eq_ignore_ascii_case(cand))
        };
        if !taken(base) {
            return base.to_owned();
        }
        let mut n = 2;
        loop {
            let cand = format!("{base} {n}");
            if !taken(&cand) {
                return cand;
            }
            n += 1;
        }
    }

    pub fn ensure_default_build_profiles(&mut self) {
        if self.build_profiles.is_empty() {
            let mut profiles = vec![
                BuildProfile::default_for_target("Windows", 0),
                BuildProfile::default_for_target("Linux", 1),
                BuildProfile::default_for_target("Web", 2),
            ];
            let active_idx = if (0..=2).contains(&self.build_target) {
                self.build_target as usize
            } else {
                Self::host_build_target() as usize
            };
            let p = &mut profiles[active_idx];
            p.development_build = self.development_build;
            p.server_build = p.target != 2 && self.server_build;
            p.scripting_backend = self.scripting_backend.clamp(0, 1);
            p.output = std::mem::take(&mut self.build_output);
            self.active_build_profile = p.name.clone();
            self.build_profiles = profiles;
            self.build_target = -1;
            self.development_build = false;
            self.server_build = false;
            self.scripting_backend = 0;
        } else if self.find_build_profile_index(&self.active_build_profile).is_none() {
            self.active_build_profile = self.build_profiles[0].name.clone();
        }
    }

    pub fn effective_build_profile(&self, profile_override: Option<&str>) -> Result<BuildProfile, String> {
        if let Some(name) = profile_override.filter(|s| !s.is_empty()) {
            return self.find_build_profile(name).cloned().ok_or_else(|| {
                if self.build_profiles.is_empty() {
                    format!("Build profile '{name}' was not found: no build profiles are configured.")
                } else {
                    let names: Vec<&str> = self.build_profiles.iter().map(|p| p.name.as_str()).collect();
                    format!("Unknown build profile '{name}' (available: {})", names.join(", "))
                }
            });
        }
        if let Some(p) = self.active_profile() {
            return Ok(p.clone());
        }
        let target = if (0..=2).contains(&self.build_target) { self.build_target } else { Self::host_build_target() };
        Ok(BuildProfile {
            name: String::new(),
            target,
            scripting_backend: self.scripting_backend.clamp(0, 1),
            development_build: self.development_build,
            server_build: target != 2 && self.server_build,
            web_multithreading: false,
            scripting_defines: String::new(),
            output: self.build_output.clone(),
            override_scenes: false,
            scenes: Vec::new(),
        })
    }

    pub fn scenes_for_profile(&self, profile: &BuildProfile) -> Vec<String> {
        if profile.override_scenes {
            profile.scenes.iter().filter(|b| b.enabled).map(|b| b.path.clone()).collect()
        } else {
            self.scenes_in_build()
        }
    }

    pub fn defines_for_profile(&self, profile: &BuildProfile) -> Vec<String> {
        let mut defines = self.scripting_define_list();
        for d in profile.scripting_define_list() {
            if !defines.contains(&d) {
                defines.push(d);
            }
        }
        defines
    }

    pub fn default_profile_output(&self, profile: &BuildProfile, project_root: &Path) -> PathBuf {
        if !profile.output.is_empty() {
            let p = PathBuf::from(&profile.output);
            return if p.is_absolute() { p } else { project_root.join(p) };
        }
        let product = sanitize_path_part(&self.product_name);
        if !profile.name.is_empty() {
            let prof = sanitize_path_part(profile.name.trim());
            project_root.join("Build").join(format!("{product}-{prof}"))
        } else {
            project_root.join("Build").join(product)
        }
    }

    pub fn to_json(&self) -> Json {
        let mut j = Map::new();
        j.insert("productName".into(), json!(self.product_name));
        j.insert("companyName".into(), json!(self.company_name));
        j.insert("version".into(), json!(self.version));
        if !self.icon.is_empty() {
            j.insert("icon".into(), json!(self.icon));
        }
        j.insert("startScene".into(), json!(self.start_scene));
        j.insert("scriptSolution".into(), json!(self.script_solution));
        j.insert("scriptingDefines".into(), json!(self.scripting_defines));
        j.insert("reloadScriptsOnPlay".into(), json!(self.reload_scripts_on_play));
        if !self.execution_order.is_empty() {
            let m: Map<String, Json> = self.execution_order.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            j.insert("executionOrder".into(), Json::Object(m));
        }
        if !self.tags.is_empty() {
            j.insert("tags".into(), json!(self.tags));
        }
        if !self.sorting_layers.is_empty() {
            j.insert("sortingLayers".into(), json!(self.sorting_layers));
        }
        let areas: Vec<Json> = self.nav_areas.iter().map(|a| json!({"name": a.name, "cost": f(a.cost)})).collect();
        j.insert("navAreas".into(), Json::Array(areas));
        if self.transparency_sort_mode != 0 {
            j.insert("transparencySortMode".into(), json!(self.transparency_sort_mode));
        }
        if self.transparency_sort_mode == 3 {
            let a = self.transparency_sort_axis;
            j.insert("transparencySortAxis".into(), json!([f(a.x), f(a.y), f(a.z)]));
        }
        if !self.audio_mixer.is_empty() {
            j.insert("audioMixer".into(), json!(self.audio_mixer));
        }
        if !self.build_scenes.is_empty() {
            let bs: Vec<Json> =
                self.build_scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect();
            j.insert("buildScenes".into(), Json::Array(bs));
        }
        if self.build_profiles.is_empty() {
            if self.development_build {
                j.insert("developmentBuild".into(), json!(true));
            }
            if self.server_build {
                j.insert("serverBuild".into(), json!(true));
            }
            if self.build_target >= 0 {
                j.insert("buildTarget".into(), json!(self.build_target));
            }
            if self.scripting_backend != 0 {
                j.insert("scriptingBackend".into(), json!(self.scripting_backend));
            }
            if !self.build_output.is_empty() {
                j.insert("buildOutput".into(), json!(self.build_output));
            }
        } else {
            if !self.active_build_profile.is_empty() {
                j.insert("activeBuildProfile".into(), json!(self.active_build_profile));
            }
            let ps: Vec<Json> = self.build_profiles.iter().map(BuildProfile::to_json).collect();
            j.insert("buildProfiles".into(), Json::Array(ps));
        }
        j.insert("maxRealVoices".into(), json!(self.max_real_voices));
        let g = self.gravity;
        j.insert("gravity".into(), json!([f(g.x), f(g.y), f(g.z)]));
        j.insert("gravity2D".into(), json!([f(self.gravity_2d.x), f(self.gravity_2d.y)]));
        j.insert("fixedTimestep".into(), f(self.fixed_timestep));
        if self.shadow_cascades != 4 {
            j.insert("shadowCascades".into(), json!(self.shadow_cascades));
        }
        if self.shadow_distance != 150.0 {
            j.insert("shadowDistance".into(), f(self.shadow_distance));
        }
        if !self.auto_lighting {
            j.insert("autoLighting".into(), json!(false));
        }
        if self.ray_tracing {
            j.insert("rayTracing".into(), json!(true));
        }
        if self.diagnostics != zengine_platform::profiler::DiagSwitches::default()
            && let Ok(dj) = serde_json::to_value(self.diagnostics)
        {
            j.insert("diagnostics".into(), dj);
        }
        if !self.graphics_apis.is_empty() {
            j.insert("graphicsApis".into(), json!(self.graphics_apis));
        }
        if self.antialiasing != 0 {
            j.insert("antiAliasing".into(), json!(ANTIALIASING_NAMES[self.antialiasing.clamp(0, 5) as usize]));
        }
        if self.upscaling != 0 {
            j.insert("upscaling".into(), json!(UPSCALING_NAMES[self.upscaling.clamp(0, 3) as usize]));
            j.insert("renderScale".into(), f(self.render_scale));
        }
        // TAA sharpens with it too, whatever asked for TAA.
        if self.upscaling != 0 || self.fsr_sharpness != Self::default().fsr_sharpness {
            j.insert("fsrSharpness".into(), f(self.fsr_sharpness));
        }
        if !self.dynamic_resolution {
            j.insert("dynamicResolution".into(), json!(false));
        }
        if self.texture_streaming {
            j.insert("streamingMipmaps".into(), json!(true));
            j.insert("streamingMipmapsMemoryBudget".into(), f(self.streaming_budget_mb));
            j.insert("streamingMipmapsMaxLevelReduction".into(), json!(self.streaming_max_level_reduction));
        }
        if self.default_fullscreen_mode != 3 {
            j.insert(
                "defaultFullScreenMode".into(),
                json!(FULLSCREEN_MODE_NAMES[self.default_fullscreen_mode.clamp(0, 3) as usize]),
            );
        }
        if !self.default_cursor_locked {
            j.insert("defaultCursorLocked".into(), json!(false));
        }
        if self.default_cursor_visible {
            j.insert("defaultCursorVisible".into(), json!(true));
        }
        let names: Map<String, Json> = self
            .layer_names
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.is_empty())
            .map(|(i, n)| (i.to_string(), json!(n)))
            .collect();
        j.insert("layers".into(), Json::Object(names));
        j.insert("collisionMatrix".into(), json!(self.collision_matrix.to_vec()));
        Json::Object(j)
    }

    /// [`ProjectSettings::to_json`] plus the keys it leaves out at their defaults, so every key in
    /// [`ProjectSettings::KEYS`] is present.
    pub fn to_json_full(&self) -> Json {
        let mut j = self.to_json();
        if let Some(m) = j.as_object_mut() {
            let a = self.transparency_sort_axis;
            let bs: Vec<Json> =
                self.build_scenes.iter().map(|b| json!({"path": b.path, "enabled": b.enabled})).collect();
            let order: Map<String, Json> = self.execution_order.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
            let bp: Vec<Json> = self.build_profiles.iter().map(BuildProfile::to_json_full).collect();
            m.insert("buildProfiles".into(), Json::Array(bp));
            let rest = [
                ("executionOrder", Json::Object(order)),
                ("tags", json!(self.tags)),
                ("sortingLayers", json!(self.sorting_layers)),
                ("transparencySortMode", json!(self.transparency_sort_mode)),
                ("transparencySortAxis", json!([f(a.x), f(a.y), f(a.z)])),
                ("audioMixer", json!(self.audio_mixer)),
                ("buildScenes", Json::Array(bs)),
                ("activeBuildProfile", json!(self.active_build_profile)),
                ("developmentBuild", json!(self.development_build)),
                ("serverBuild", json!(self.server_build)),
                ("buildTarget", json!(self.build_target)),
                ("scriptingBackend", json!(self.scripting_backend)),
                ("buildOutput", json!(self.build_output)),
                ("shadowCascades", json!(self.shadow_cascades)),
                ("shadowDistance", f(self.shadow_distance)),
                ("autoLighting", json!(self.auto_lighting)),
                ("rayTracing", json!(self.ray_tracing)),
                ("diagnostics", serde_json::to_value(self.diagnostics).unwrap_or_else(|_| json!({}))),
                ("graphicsApis", json!(self.graphics_apis)),
                ("antiAliasing", json!(ANTIALIASING_NAMES[self.antialiasing.clamp(0, 5) as usize])),
                ("upscaling", json!(UPSCALING_NAMES[self.upscaling.clamp(0, 3) as usize])),
                ("renderScale", f(self.render_scale)),
                ("fsrSharpness", f(self.fsr_sharpness)),
                ("dynamicResolution", json!(self.dynamic_resolution)),
                ("streamingMipmaps", json!(self.texture_streaming)),
                ("streamingMipmapsMemoryBudget", f(self.streaming_budget_mb)),
                ("streamingMipmapsMaxLevelReduction", json!(self.streaming_max_level_reduction)),
                (
                    "defaultFullScreenMode",
                    json!(FULLSCREEN_MODE_NAMES[self.default_fullscreen_mode.clamp(0, 3) as usize]),
                ),
                ("defaultCursorLocked", json!(self.default_cursor_locked)),
                ("defaultCursorVisible", json!(self.default_cursor_visible)),
            ];
            for (k, v) in rest {
                m.entry(k).or_insert(v);
            }
        }
        j
    }

    /// The settings of the project at `root` (defaults when the file is missing): for what is needed before the
    /// engine opens the project, such as the Ray Tracing setting GPU devices are made with.
    pub fn read(root: &Path) -> Self {
        let text =
            files::read_text_file(root.join("ProjectSettings").join("ProjectSettings.json")).ok().or_else(|| {
                let pak = root.join("game.pak");
                if !pak.is_file() {
                    return None;
                }
                let bytes = files::read_pak_entry(&pak, "ProjectSettings/ProjectSettings.json").ok()?;
                let s = String::from_utf8_lossy(&bytes);
                Some(s.strip_prefix('\u{FEFF}').unwrap_or(&s).to_owned())
            });
        text.and_then(|t| serde_json::from_str::<Json>(&t).ok()).map_or_else(Self::default, |j| Self::from_json(&j))
    }

    /// Reads settings; missing or malformed keys keep their defaults, values are clamped like C++.
    pub fn from_json(j: &Json) -> Self {
        let mut s = Self::default();
        if !j.is_object() {
            return s;
        }
        s.product_name = get_str(j, "productName", &s.product_name);
        s.company_name = get_str(j, "companyName", &s.company_name);
        s.version = get_str(j, "version", &s.version);
        s.icon = get_str(j, "icon", "");
        s.start_scene = get_str(j, "startScene", &s.start_scene);
        s.script_solution = get_str(j, "scriptSolution", &s.script_solution);
        if s.script_solution != "sln" && s.script_solution != "slnx" {
            s.script_solution = "auto".into();
        }
        s.scripting_defines = get_str(j, "scriptingDefines", &s.scripting_defines);
        s.reload_scripts_on_play = get_bool(j, "reloadScriptsOnPlay", s.reload_scripts_on_play);
        s.audio_mixer = get_str(j, "audioMixer", &s.audio_mixer);
        if let Some(a) = j.get("buildScenes").and_then(Json::as_array) {
            for b in a.iter().filter(|b| b.is_object()) {
                let path = get_str(b, "path", "");
                if !path.is_empty() {
                    s.build_scenes.push(BuildScene { path, enabled: get_bool(b, "enabled", true) });
                }
            }
        }
        if let Some(a) = j.get("buildProfiles").and_then(Json::as_array) {
            for p in a {
                if let Some(profile) = BuildProfile::from_json(p) {
                    s.build_profiles.push(profile);
                }
            }
        }
        s.active_build_profile = get_str(j, "activeBuildProfile", "");
        if !s.build_profiles.is_empty() && s.find_build_profile_index(&s.active_build_profile).is_none() {
            s.active_build_profile = s.build_profiles[0].name.clone();
        }
        s.development_build = get_bool(j, "developmentBuild", false);
        s.server_build = get_bool(j, "serverBuild", false);
        s.build_target = get_i32(j, "buildTarget", -1);
        s.scripting_backend = get_i32(j, "scriptingBackend", 0).clamp(0, 1);
        s.build_output = get_str(j, "buildOutput", "");
        s.max_real_voices = get_i32(j, "maxRealVoices", s.max_real_voices).clamp(1, 255);
        if let Some(a) = j.get("sortingLayers").and_then(Json::as_array) {
            s.sorting_layers = a
                .iter()
                .filter_map(Json::as_str)
                .filter(|t| !t.is_empty() && *t != "Default")
                .map(str::to_owned)
                .collect();
        }
        s.transparency_sort_mode = get_i32(j, "transparencySortMode", 0).clamp(0, 3);
        if let Some(a) = j.get("navAreas").and_then(Json::as_array)
            && a.len() >= 3
        {
            s.nav_areas = a
                .iter()
                .map(|e| NavArea { name: get_str(e, "name", ""), cost: get_f32(e, "cost", 1.0) })
                .take(NAV_MAX_AREAS as usize)
                .collect();
        }
        if let Some(a) = j.get("transparencySortAxis").and_then(Json::as_array)
            && a.len() == 3
            && let Some(v) = floats(j, "transparencySortAxis", 3)
        {
            s.transparency_sort_axis = Vec3::new(v[0], v[1], v[2]);
        }
        if let Some(a) = j.get("tags").and_then(Json::as_array) {
            s.tags = a.iter().filter_map(Json::as_str).filter(|t| !t.is_empty()).map(str::to_owned).collect();
        }
        if let Some(m) = j.get("executionOrder").and_then(Json::as_object) {
            for (k, v) in m {
                if let Some(i) = v.as_i64() {
                    s.execution_order.insert(k.clone(), i as i32);
                }
            }
        }
        if j.get("gravity2D").and_then(Json::as_array).is_some_and(|a| a.len() == 2)
            && let Some(v) = floats(j, "gravity2D", 2)
        {
            s.gravity_2d = Vec2::new(v[0], v[1]);
        }
        if let Some(v) = floats(j, "gravity", 3) {
            s.gravity = Vec3::new(v[0], v[1], v[2]);
        }
        s.fixed_timestep = get_f32(j, "fixedTimestep", s.fixed_timestep).clamp(0.001, 0.1);
        s.shadow_cascades = get_i32(j, "shadowCascades", s.shadow_cascades).clamp(1, 4);
        s.shadow_distance = get_f32(j, "shadowDistance", s.shadow_distance).clamp(1.0, 100000.0);
        s.auto_lighting = get_bool(j, "autoLighting", true);
        s.ray_tracing = get_bool(j, "rayTracing", false);
        if let Some(dj) = j.get("diagnostics")
            && let Ok(sw) = serde_json::from_value::<zengine_platform::profiler::DiagSwitches>(dj.clone())
        {
            s.diagnostics = sw;
        }
        s.antialiasing = j
            .get("antiAliasing")
            .and_then(Json::as_str)
            .and_then(|n| ANTIALIASING_NAMES.iter().position(|x| *x == n))
            .unwrap_or(0) as i32;
        s.upscaling = j
            .get("upscaling")
            .and_then(Json::as_str)
            .and_then(|n| UPSCALING_NAMES.iter().position(|x| *x == n))
            .unwrap_or(0) as i32;
        s.render_scale = get_f32(j, "renderScale", 1.0).clamp(0.25, 1.0);
        s.fsr_sharpness = get_f32(j, "fsrSharpness", 0.9).clamp(0.0, 1.0);
        s.dynamic_resolution = get_bool(j, "dynamicResolution", true);
        s.texture_streaming = get_bool(j, "streamingMipmaps", false);
        s.streaming_budget_mb = get_f32(j, "streamingMipmapsMemoryBudget", 512.0).max(0.0);
        s.streaming_max_level_reduction = get_i32(j, "streamingMipmapsMaxLevelReduction", 2).clamp(0, 7);
        s.default_fullscreen_mode = j
            .get("defaultFullScreenMode")
            .and_then(|v| {
                v.as_str()
                    .and_then(|n| {
                        FULLSCREEN_MODE_NAMES.iter().position(|x| x.eq_ignore_ascii_case(n)).map(|i| i as i32)
                    })
                    .or_else(|| v.as_i64().map(|i| i as i32))
            })
            .unwrap_or(3)
            .clamp(0, 3);
        s.default_cursor_locked = get_bool(j, "defaultCursorLocked", true);
        s.default_cursor_visible = get_bool(j, "defaultCursorVisible", false);
        s.graphics_apis = j
            .get("graphicsApis")
            .and_then(Json::as_array)
            .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        if let Some(m) = j.get("layers").and_then(Json::as_object) {
            s.layer_names = std::array::from_fn(|_| String::new());
            for (k, v) in m {
                // std::atoi: leading digits, 0 when there are none.
                let digits: String = k.trim_start().chars().take_while(char::is_ascii_digit).collect();
                let i = digits.parse::<usize>().unwrap_or(0);
                if i < 32
                    && let Some(n) = v.as_str()
                {
                    s.layer_names[i] = n.to_owned();
                }
            }
        }
        if let Some(a) = j.get("collisionMatrix").and_then(Json::as_array)
            && a.len() == 32
        {
            for (i, v) in a.iter().enumerate() {
                s.collision_matrix[i] = v.as_u64().unwrap_or(0) as u32;
            }
        }
        s
    }
}
