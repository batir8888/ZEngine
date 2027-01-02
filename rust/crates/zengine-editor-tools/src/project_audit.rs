//! Static Project Audit (`FR-DIA-04`): checks textures, meshes, materials, shaders, scenes, unused assets, and
//! project settings, producing a structured report usable in both the Editor UI and CI (`zengine audit`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zengine_assets::AssetDatabase;
use zengine_core::Json;
use zengine_engine::ProjectSettings;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditSeverity {
    Info,
    Warning,
    Error,
}

impl AuditSeverity {
    pub fn label(self) -> &'static str {
        match self {
            AuditSeverity::Info => "Info",
            AuditSeverity::Warning => "Warn",
            AuditSeverity::Error => "Error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: AuditSeverity,
    pub category: String,
    pub asset: String,
    pub rule: String,
    pub message: String,
    pub recommendation: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub assets_scanned: usize,
    pub findings: Vec<AuditFinding>,
}

impl AuditReport {
    fn push(
        &mut self,
        severity: AuditSeverity,
        category: &str,
        asset: &str,
        rule: &str,
        message: String,
        recommendation: &str,
    ) {
        match severity {
            AuditSeverity::Error => self.errors += 1,
            AuditSeverity::Warning => self.warnings += 1,
            AuditSeverity::Info => self.infos += 1,
        }
        self.findings.push(AuditFinding {
            severity,
            category: category.to_owned(),
            asset: asset.to_owned(),
            rule: rule.to_owned(),
            message,
            recommendation: recommendation.to_owned(),
        });
    }
}

/// Counts `#pragma multi_compile` / `#pragma shader_feature` keyword combinations in HLSL shader source.
pub fn estimate_shader_variants(source: &str) -> usize {
    let mut variants = 1usize;
    for line in source.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("#pragma multi_compile").or_else(|| t.strip_prefix("#pragma shader_feature"))
            && (rest.starts_with("_local") || rest.starts_with(" ") || rest.starts_with('\t'))
        {
            let body = rest.trim_prefix("_local");
            let count = body.split_whitespace().count();
            if count > 1 {
                variants = variants.saturating_mul(count.min(16));
            }
        }
    }
    variants
}

/// Runs all static audit rules on the project rooted at `project_root`.
pub fn audit_project(project_root: &Path, db: &mut AssetDatabase, settings: &ProjectSettings) -> AuditReport {
    let mut report = AuditReport::default();
    let records: Vec<(String, String, zengine_assets::AssetType)> =
        db.all().iter().filter(|r| !r.is_folder).map(|r| (r.path.clone(), r.guid.to_string(), r.asset_type)).collect();
    report.assets_scanned = records.len();

    // Build reverse-reference map across all assets and scenes.
    let mut ref_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut root_guids: BTreeSet<String> = BTreeSet::new();
    for (path, guid, ty) in &records {
        if matches!(ty, zengine_assets::AssetType::Scene) {
            root_guids.insert(guid.clone());
        }
        for target in db.referenced_guids(path) {
            *ref_counts.entry(target).or_default() += 1;
        }
    }

    // Check ProjectSettings health.
    if settings.diagnostics.d3d12_debug || settings.diagnostics.vulkan_validation || settings.diagnostics.vulkan_strict
    {
        report.push(
            AuditSeverity::Warning,
            "Settings",
            "ProjectSettings.json",
            "debug-validation-on",
            "Graphics API debug/validation layers are enabled in project settings.".into(),
            "Disable validation layers for release builds and benchmarks.",
        );
    }
    if settings.diagnostics.deep_script_profiling {
        report.push(
            AuditSeverity::Info,
            "Settings",
            "ProjectSettings.json",
            "deep-profiling-on",
            "Deep script profiling is enabled (adds per-call timing/alloc overhead).".into(),
            "Disable when measuring baseline release frame times.",
        );
    }

    let mut total_texture_bytes = 0u64;
    for (path, guid, ty) in &records {
        let abs = project_root.join(path);
        let file_bytes = std::fs::metadata(&abs).map(|m| m.len()).unwrap_or(0);

        match ty {
            zengine_assets::AssetType::Texture => {
                total_texture_bytes = total_texture_bytes.saturating_add(file_bytes);
                let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                if file_bytes > 16 * 1024 * 1024 {
                    report.push(
                        AuditSeverity::Warning,
                        "Textures",
                        path,
                        "texture-large-file",
                        format!("Texture file is {:.1} MB on disk.", file_bytes as f64 / (1024.0 * 1024.0)),
                        "Compress as KTX2/BC7 or reduce source resolution.",
                    );
                }
                if let Some(tex) = db.load_texture(path) {
                    if tex.width >= 4096 || tex.height >= 4096 {
                        report.push(
                            AuditSeverity::Warning,
                            "Textures",
                            path,
                            "texture-oversized",
                            format!("Texture resolution is {}x{}.", tex.width, tex.height),
                            "Verify 4K resolution is required; otherwise cap max size to 2048 or enable streaming.",
                        );
                    }
                    let looks_ui = path.to_ascii_lowercase().contains("ui")
                        || path.to_ascii_lowercase().contains("icon")
                        || path.to_ascii_lowercase().contains("sprite");
                    if !tex.mipmaps && !looks_ui && tex.width >= 512 && tex.height >= 512 {
                        report.push(
                            AuditSeverity::Warning,
                            "Textures",
                            path,
                            "texture-no-mipmaps",
                            format!("{}x{} texture has mipmaps disabled.", tex.width, tex.height),
                            "Enable mipmaps to prevent aliasing and bandwidth spikes at distance.",
                        );
                    }
                    if matches!(ext.as_str(), "bmp" | "tga") && tex.width >= 1024 {
                        report.push(
                            AuditSeverity::Info,
                            "Textures",
                            path,
                            "texture-uncompressed-source",
                            format!("Large uncompressed .{ext} texture ({}x{}).", tex.width, tex.height),
                            "Import with BC/Basis compression for smaller builds and VRAM usage.",
                        );
                    }
                }
            }
            zengine_assets::AssetType::Mesh | zengine_assets::AssetType::Model => {
                if let Some(mesh) = db.load_mesh(path) {
                    let tris = mesh.indices.len() / 3;
                    if tris >= 50_000 {
                        report.push(
                            AuditSeverity::Warning,
                            "Meshes",
                            path,
                            "mesh-high-poly",
                            format!("Mesh has {tris} triangles."),
                            "Add LOD levels or simplify geometry in your external 3D tool (e.g. ZModel).",
                        );
                    } else if tris >= 20_000 {
                        report.push(
                            AuditSeverity::Info,
                            "Meshes",
                            path,
                            "mesh-dense",
                            format!("Mesh has {tris} triangles."),
                            "Consider generating LODs if instanced heavily.",
                        );
                    }
                }
            }
            zengine_assets::AssetType::Shader => {
                if let Ok(src) = zengine_core::files::read_text_file(&abs) {
                    let variants = estimate_shader_variants(&src);
                    if variants >= 128 {
                        report.push(
                            AuditSeverity::Error,
                            "Shaders",
                            path,
                            "shader-variant-explosion",
                            format!("Estimated {variants} shader variants from #pragma directives."),
                            "Switch multi_compile to shader_feature or remove unused keyword combinations.",
                        );
                    } else if variants >= 32 {
                        report.push(
                            AuditSeverity::Warning,
                            "Shaders",
                            path,
                            "shader-many-variants",
                            format!("Estimated {variants} shader variants."),
                            "Audit keyword combinations to reduce compile hitches and build size.",
                        );
                    }
                }
            }
            zengine_assets::AssetType::Material => {
                if let Ok(text) = zengine_core::files::read_text_file(&abs)
                    && let Ok(j) = serde_json::from_str::<Json>(&text)
                {
                    for key in ["albedoMap", "normalMap", "metallicMap", "roughnessMap", "emissionMap"] {
                        if let Some(r) =
                            j.get(key).and_then(Json::as_str).filter(|s| !s.is_empty() && !s.starts_with("builtin:"))
                            && db.path_from_ref(r).is_empty()
                            && !project_root.join(r).exists()
                        {
                            report.push(
                                AuditSeverity::Error,
                                "Materials",
                                path,
                                "material-missing-texture",
                                format!("Material references missing texture '{r}' in {key}."),
                                "Reassign or remove the broken texture reference.",
                            );
                        }
                    }
                }
            }
            zengine_assets::AssetType::Scene => {
                if let Ok(text) = zengine_core::files::read_text_file(&abs)
                    && let Ok(j) = serde_json::from_str::<Json>(&text)
                {
                    let objects = j.get("objects").and_then(Json::as_array).map_or(0, |a| a.len());
                    let mut lights = 0usize;
                    let mut shadow_lights = 0usize;
                    for o in j.get("objects").and_then(Json::as_array).into_iter().flatten() {
                        for c in o.get("components").and_then(Json::as_array).into_iter().flatten() {
                            if c.get("type").and_then(Json::as_str) == Some("Light") {
                                lights += 1;
                                if c.get("shadows").and_then(Json::as_bool).unwrap_or(false) {
                                    shadow_lights += 1;
                                }
                            }
                        }
                    }
                    if objects >= 5000 {
                        report.push(
                            AuditSeverity::Warning,
                            "Scenes",
                            path,
                            "scene-many-objects",
                            format!("Scene contains {objects} GameObjects."),
                            "Consider ECS instancing (`InstanceBatch`), static batching, or scene streaming.",
                        );
                    }
                    if shadow_lights > 6 {
                        report.push(
                            AuditSeverity::Warning,
                            "Scenes",
                            path,
                            "scene-shadow-lights",
                            format!("Scene has {shadow_lights} shadow-casting lights ({lights} total lights)."),
                            "Bake static lights or limit real-time shadow casters.",
                        );
                    }
                }
            }
            _ => {}
        }

        // Unused asset hint (skip scripts, scenes, settings, meta-only).
        if !root_guids.contains(guid)
            && !matches!(
                ty,
                zengine_assets::AssetType::Scene
                    | zengine_assets::AssetType::Script
                    | zengine_assets::AssetType::Unknown
            )
            && !ref_counts.contains_key(guid)
        {
            report.push(
                AuditSeverity::Info,
                "Unused",
                path,
                "asset-unused",
                "No direct GUID references found from other assets or scenes.".into(),
                "Confirm whether loaded dynamically at runtime; otherwise remove to shrink builds.",
            );
        }
    }

    let pipeline_ref = settings.active_pipeline_ref();
    let streaming_enabled = if pipeline_ref.is_empty() {
        false
    } else {
        let resolved = db.path_from_ref(pipeline_ref);
        let rel = if resolved.is_empty() { pipeline_ref } else { resolved.as_str() };
        zengine_core::files::read_text_file(db.absolute_path(rel))
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| j.pointer("/streaming/enabled").and_then(Json::as_bool))
            .unwrap_or(false)
    };
    if total_texture_bytes > 128 * 1024 * 1024 && !streaming_enabled {
        let asset_label = if pipeline_ref.is_empty() { "ProjectSettings.json" } else { pipeline_ref };
        report.push(
            AuditSeverity::Warning,
            "Settings",
            asset_label,
            "streaming-disabled",
            format!(
                "Project has {:.0} MB of textures on disk, but Texture Streaming is disabled.",
                total_texture_bytes as f64 / (1024.0 * 1024.0)
            ),
            "Enable Texture Streaming in the active .rpipeline asset.",
        );
    }

    // Sort: Error -> Warning -> Info, then category/asset.
    report.findings.sort_by(|a, b| {
        b.severity.cmp(&a.severity).then_with(|| a.category.cmp(&b.category)).then_with(|| a.asset.cmp(&b.asset))
    });
    report
}
