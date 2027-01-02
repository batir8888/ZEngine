//! Shader variants compiled ahead of time (FR-GFX-04): what a build ships in `Library/ShaderCache`, so that the
//! player finds its stages there ([`crate::program::add_shipped_cache`]) instead of running DXC.
//!
//! Compiled: the built-in programs and culling kernels; for every `.shader` and shader graph that materials use,
//! each pass that is drawn (forward and ShadowCaster) in every keyword combination the materials can select: all
//! keywords of the multi_compile sets, and of the shader_feature sets only those some material enables (the other
//! variants are stripped, as in Unity); shaders no material uses as a material without keywords would
//! (`Shader.Find`); the kernels of the `.compute` assets.
//!
//! A manifest ([`MANIFEST`]) lists the variants of each pass. A player draws a pass only with them: for keywords
//! that were stripped it takes the closest shipped variant ([`shipped_variant`]); release builds have no compiler.

#[cfg(not(target_os = "emscripten"))]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_os = "emscripten"))]
use std::sync::Mutex;
#[cfg(not(target_os = "emscripten"))]
use std::sync::atomic::{AtomicUsize, Ordering};

use zengine_assets::{AssetDatabase, Material};
#[cfg(not(target_os = "emscripten"))]
use zengine_core::Json;

#[cfg(not(target_os = "emscripten"))]
use crate::compute::{KERNEL_DEFINES, kernel_source};
#[cfg(not(target_os = "emscripten"))]
use crate::custom;
use crate::dxc::Stage;
#[cfg(not(target_os = "emscripten"))]
use crate::program::{
    precompile_dxil_stage, precompile_glsl_stage_with, precompile_reflect_stage, precompile_stage,
    precompile_wgsl_stage_with, webgl_defines, webgpu_defines,
};
#[cfg(not(target_os = "emscripten"))]
use crate::renderer::{
    BUILTIN_BINDLESS_STAGES, BUILTIN_NATIVE_STAGES, BUILTIN_STAGES, cascade_kernels, culling_kernels,
};
#[cfg(not(target_os = "emscripten"))]
use crate::shader::{BUILTIN_SHADERS, ZENGINE_LIBRARY};
use crate::shader::{ShaderAsset, resolve_set};
#[cfg(not(target_os = "emscripten"))]
use crate::shaders::{BUILTIN_TERRAIN_SPLAT_REF, ShaderLibrary};
#[cfg(not(target_os = "emscripten"))]
use crate::vfx::{VFX_DEFINES, VFX_STAGES, VfxAsset, effect_source};

/// Variants of one pass past this many are not precompiled (they compile when first used).
pub const MAX_PASS_VARIANTS: usize = 4096;

#[cfg(not(target_os = "emscripten"))]
use zengine_rhi::manifest::Manifest;
pub use zengine_rhi::manifest::{MANIFEST, nearest_variant, shipped_variant};

#[derive(Debug, Default)]
pub struct PrecompileReport {
    /// The SPIR-V and DXIL files written or already there (one of each per stage), sorted.
    pub files: Vec<PathBuf>,
    /// Shader variants compiled (pass and keyword combination).
    pub variants: usize,
    /// Variants of the used shaders left out: shader_feature keywords no material enables.
    pub stripped: usize,
    /// Parse and compile errors, variants not precompiled.
    pub errors: Vec<String>,
}

/// The keyword combinations of pass `pass` of `s` that `materials` can select, each as the renderer resolves it
/// (per keyword set one keyword or none, in set order), and how many of the pass's combinations are left out.
pub fn pass_variants(s: &ShaderAsset, pass: usize, materials: &[&Material]) -> (Vec<Vec<String>>, usize) {
    let Some(p) = s.passes.get(pass) else { return (Vec::new(), 0) };
    // The shader_feature sets resolve as the materials' keywords select.
    let mut feature_choices: BTreeSet<Vec<Option<String>>> = BTreeSet::new();
    for m in materials {
        let enabled: BTreeSet<String> = m.keywords.iter().cloned().collect();
        let sets = p.keyword_sets.iter().zip(&p.feature_sets).filter(|(_, feature)| **feature);
        feature_choices.insert(sets.map(|(set, _)| resolve_set(set, &enabled)).collect());
    }
    let mut variants: BTreeSet<Vec<String>> = BTreeSet::new();
    for choice in &feature_choices {
        let mut combos: Vec<Vec<String>> = vec![Vec::new()];
        let mut features = choice.iter();
        for (set, feature) in p.keyword_sets.iter().zip(&p.feature_sets) {
            // multi_compile: any of its keywords (or none for "_").
            let options: Vec<Option<String>> = if *feature {
                vec![features.next().cloned().flatten()]
            } else {
                set.iter().map(|k| (k != "_").then(|| k.clone())).collect()
            };
            combos = combos
                .iter()
                .flat_map(|c| {
                    options.iter().map(move |o| {
                        let mut c = c.clone();
                        c.extend(o.iter().cloned());
                        c
                    })
                })
                .collect();
        }
        variants.extend(combos);
    }
    let total: usize = p.keyword_sets.iter().map(|set| set.iter().collect::<BTreeSet<_>>().len()).product();
    let stripped = total.saturating_sub(variants.len());
    (variants.into_iter().collect(), stripped)
}

/// One stage to compile: source, entry point, stage, defines, SPIR-V with semantics (vertex input mapping).
#[cfg(not(target_os = "emscripten"))]
type Job = (Arc<String>, String, Stage, Vec<String>, bool);

/// What a build's cache holds of each stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outputs {
    /// SPIR-V: Vulkan runs it.
    pub spirv: bool,
    /// DXIL with DXC's listing, which the engine's own backends reflect (D3D12 runs the code).
    pub dxil: bool,
    /// Compact `.refl` reflection metadata (bindings, semantics, output targets) instead of raw DXIL for web builds.
    pub reflect: bool,
    /// WGSL for the own WebGPU backend of web builds ([`crate::wgsl`]).
    pub wgsl: bool,
    /// GLSL ES 3.00 for the own WebGL 2 backend of web builds ([`crate::glsl`]): the graphics stages only, compiled
    /// with [`webgl_defines`].
    pub glsl: bool,
}

impl Outputs {
    /// Windows desktop builds (D3D12 + Vulkan): SPIR-V and DXIL.
    pub const DESKTOP: Outputs = Outputs { spirv: true, dxil: true, reflect: false, wgsl: false, glsl: false };
    /// Linux desktop builds (Vulkan only): SPIR-V with compact `.refl` reflection metadata, no DXIL.
    pub const LINUX: Outputs = Outputs { spirv: true, dxil: false, reflect: true, wgsl: false, glsl: false };
    /// Web builds on WebGPU: WGSL with compact `.refl` reflection metadata.
    pub const WEBGPU: Outputs = Outputs { spirv: false, dxil: false, reflect: true, wgsl: true, glsl: false };
    /// Web builds on WebGL 2: GLSL with compact `.refl` reflection metadata of the graphics stages.
    pub const WEBGL: Outputs = Outputs { spirv: false, dxil: false, reflect: true, wgsl: false, glsl: true };
}

/// Compiles into `dir` the built-in programs, the variants of the shaders `materials` use (`shaders`: every shader
/// of the build, references; those no material uses get the variants of a material without keywords), the kernels
/// of the `.compute` assets `compute` and the stages of the visual effect graphs `effects` (references), and writes
/// the manifest. Stages already in `dir` are kept. A player on the engine's own D3D12 backend finds them as DXIL.
pub fn precompile(
    db: &mut AssetDatabase,
    dir: &Path,
    materials: &[Arc<Material>],
    shaders: &[String],
    compute: &[String],
    effects: &[String],
) -> PrecompileReport {
    precompile_with(db, dir, materials, shaders, compute, effects, &[], Outputs::DESKTOP)
}

/// Function turning a stage's SPIR-V bytes into a [`crate::wgsl::WgslStage`].
pub type WgslTranslator = fn(&[u8]) -> Result<crate::wgsl::WgslStage, String>;
/// Function turning a stage's SPIR-V bytes into a [`crate::glsl::GlslStage`].
pub type GlslTranslator = fn(&[u8], Stage) -> Result<crate::glsl::GlslStage, String>;

/// Optional SPIR-V translators for web shader caches (`zengine-shader-web`).
#[derive(Clone, Copy, Default)]
pub struct WebTranslators {
    pub wgsl: Option<WgslTranslator>,
    pub glsl: Option<GlslTranslator>,
}

/// [`precompile`] with `extra` defines added to every stage, as the player of another platform adds them, as `outputs`
/// says ([`Outputs::WEBGL`]: the defines of the WebGL 2 backend too, and no compute kernels).
#[allow(clippy::too_many_arguments)]
pub fn precompile_with(
    db: &mut AssetDatabase,
    dir: &Path,
    materials: &[Arc<Material>],
    shaders: &[String],
    compute: &[String],
    effects: &[String],
    extra: &[&str],
    outputs: Outputs,
) -> PrecompileReport {
    precompile_with_translators(
        db,
        dir,
        materials,
        shaders,
        compute,
        effects,
        extra,
        outputs,
        WebTranslators::default(),
    )
}

/// [`precompile_with`] with explicit web shader translators (from `zengine-shader-web`).
#[cfg(target_os = "emscripten")]
#[allow(clippy::too_many_arguments)]
pub fn precompile_with_translators(
    _db: &mut AssetDatabase,
    _dir: &Path,
    _materials: &[Arc<Material>],
    _shaders: &[String],
    _compute: &[String],
    _effects: &[String],
    _extra: &[&str],
    _outputs: Outputs,
    _translators: WebTranslators,
) -> PrecompileReport {
    PrecompileReport {
        errors: vec!["precompiling shaders is not supported in web players".into()],
        ..Default::default()
    }
}

/// [`precompile_with`] with explicit web shader translators (from `zengine-shader-web`).
#[cfg(not(target_os = "emscripten"))]
#[allow(clippy::too_many_arguments)]
pub fn precompile_with_translators(
    db: &mut AssetDatabase,
    dir: &Path,
    materials: &[Arc<Material>],
    shaders: &[String],
    compute: &[String],
    effects: &[String],
    extra: &[&str],
    outputs: Outputs,
    translators: WebTranslators,
) -> PrecompileReport {
    let mut report = PrecompileReport::default();
    let mut jobs: Vec<Job> = Vec::new();
    let builtin = Arc::new(format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}"));
    for (entry, stage) in BUILTIN_STAGES {
        jobs.push((builtin.clone(), entry.to_owned(), stage, Vec::new(), false));
    }
    if !outputs.wgsl && !outputs.glsl {
        let msaa = Arc::new(crate::builtin_hlsl::MSAA.to_owned());
        jobs.push((msaa.clone(), "VSResolve4".into(), Stage::Vertex, Vec::new(), false));
        jobs.push((msaa, "PSResolve4".into(), Stage::Fragment, Vec::new(), false));
        let clusters = Arc::new(crate::builtin_hlsl::MESHLETS.to_owned());
        for defines in [Vec::new(), vec!["INSTANCE_BATCH=1".into()]] {
            jobs.push((clusters.clone(), "CSCullClusters".into(), Stage::Compute, defines, false));
        }
        jobs.push((clusters, "CSCullClusterDag".into(), Stage::Compute, vec!["VIRTUAL_DAG=1".into()], false));
        // RayQuery uses shader model 6.5 and a distinct cache format. The other two
        // DDGI kernels and the complete proxy-BVH path use normal compute stages below.
        let source = crate::renderer::ddgi_kernel_source();
        for entry in ["CSTrace", "CSRays"] {
            match crate::passthrough::precompile_with(
                dir,
                &source,
                entry,
                &["ZENGINE_RAY_QUERY=1".to_owned()],
                outputs.spirv,
                outputs.dxil,
                outputs.reflect,
            ) {
                Ok(files) => report.files.extend(files),
                Err(e) => report.errors.push(format!("DDGI {entry}: {e}")),
            }
        }
        let (source, defines) = crate::renderer::restir_kernel_source();
        for entry in ["CSTemporalGI", "CSSpatialGI", "CSDenoiseGI"] {
            match crate::passthrough::precompile_with(
                dir,
                &source,
                entry,
                &defines,
                outputs.spirv,
                outputs.dxil,
                outputs.reflect,
            ) {
                Ok(files) => report.files.extend(files),
                Err(e) => report.errors.push(format!("ReSTIR GI {entry}: {e}")),
            }
        }
        let (source, defines) = crate::renderer::rt_reflections_kernel_source();
        for entry in ["CSRtReflectionsTrace", "CSRtReflectionsDenoise"] {
            match crate::passthrough::precompile_with(
                dir,
                &source,
                entry,
                &defines,
                outputs.spirv,
                outputs.dxil,
                outputs.reflect,
            ) {
                Ok(files) => report.files.extend(files),
                Err(e) => report.errors.push(format!("RT Reflections {entry}: {e}")),
            }
        }
        let bindless = vec!["ZENGINE_BINDLESS=1".to_owned()];
        for (entry, stage) in BUILTIN_BINDLESS_STAGES {
            jobs.push((builtin.clone(), entry.to_owned(), stage, bindless.clone(), false));
        }
        // Native-only cubemap prefiltering stages (excluded from ZENGINE_GLES).
        for (entry, stage) in BUILTIN_NATIVE_STAGES {
            jobs.push((builtin.clone(), entry.to_owned(), stage, Vec::new(), false));
        }
    }
    let rc2d_defines =
        if !outputs.wgsl && !outputs.glsl { vec!["ZENGINE_RC2D_COMPACT=1".to_owned()] } else { Vec::new() };
    for (source, entry) in culling_kernels().into_iter().chain(cascade_kernels()) {
        let defines = if entry.starts_with("CSRc2d") { rc2d_defines.clone() } else { Vec::new() };
        jobs.push((Arc::new(source), entry.to_owned(), Stage::Compute, defines, false));
    }
    let deferred = format!("{ZENGINE_LIBRARY}\n{}", crate::builtin_hlsl::DEFERRED_LIGHTING);
    jobs.push((
        Arc::new(deferred),
        "CSDeferredLighting".into(),
        Stage::Compute,
        vec!["ZENGINE_COMPUTE_LIGHTING=1".into()],
        false,
    ));
    if !outputs.glsl {
        let gpu_particles = Arc::new(crate::builtin_hlsl::GPU_PARTICLES.to_owned());
        let gp_cdefs = vec!["ZENGINE=1".into(), "GPU_PARTICLE_COMPUTE=1".into()];
        let gp_gdefs = vec!["ZENGINE=1".into()];
        for entry in ["CSGpuParticleSpawn", "CSGpuParticleUpdate", "CSGpuParticleCompact"] {
            jobs.push((gpu_particles.clone(), entry.into(), Stage::Compute, gp_cdefs.clone(), false));
        }
        jobs.push((gpu_particles.clone(), "VSGpuParticle".into(), Stage::Vertex, gp_gdefs.clone(), false));
        jobs.push((gpu_particles, "PSGpuParticle".into(), Stage::Fragment, gp_gdefs, false));

        let volumetric = Arc::new(format!("{ZENGINE_LIBRARY}\n{}", crate::builtin_hlsl::VOLUMETRIC));
        let vol_defs = vec!["ZENGINE_COMPUTE_LIGHTING=1".into()];
        let vol_apply_defs = vec!["ZENGINE_COMPUTE_LIGHTING=1".into(), "VOLUMETRIC_APPLY=1".into()];
        jobs.push((volumetric.clone(), "CSVolumetricInject".into(), Stage::Compute, vol_defs.clone(), false));
        jobs.push((volumetric.clone(), "CSVolumetricAccumulate".into(), Stage::Compute, vol_defs, false));
        jobs.push((volumetric, "CSVolumetricApply".into(), Stage::Compute, vol_apply_defs, false));
    }
    let fsr3_defines =
        if !outputs.wgsl && !outputs.glsl { vec!["ZENGINE_FSR3_COMPACT=1".to_owned()] } else { Vec::new() };
    for (source, entry) in crate::renderer::fsr3_kernels() {
        jobs.push((Arc::new(source), entry.to_owned(), Stage::Compute, fsr3_defines.clone(), false));
    }
    let mut library = ShaderLibrary::default();
    let mut by_shader: BTreeMap<&str, Vec<&Material>> = BTreeMap::new();
    for m in materials.iter().filter(|m| Material::is_custom_shader(&m.shader)) {
        by_shader.entry(m.shader.as_str()).or_default().push(m);
    }
    let unused = Material::default();
    for r in shaders {
        by_shader.entry(r.as_str()).or_insert_with(|| vec![&unused]);
    }
    by_shader.entry(BUILTIN_TERRAIN_SPLAT_REF).or_insert_with(|| vec![&unused]);
    let mut manifest = Manifest::new();
    for (shader_ref, mats) in &by_shader {
        let Some(s) = library.load(db, shader_ref) else {
            report.errors.push(format!("Shader {shader_ref} of {} material(s) is missing", mats.len()));
            continue;
        };
        if !s.errors.is_empty() {
            report.errors.extend(s.errors.iter().cloned());
            continue;
        }
        let drawn: Vec<usize> = s.forward_passes().map(|(i, _)| i).chain(s.shadow_caster().map(|(i, _)| i)).collect();
        for pass in drawn {
            let (variants, stripped) = pass_variants(&s, pass, mats);
            report.stripped += stripped;
            if variants.len() > MAX_PASS_VARIANTS {
                report.errors.push(format!(
                    "{}: pass {pass} has {} variants; {MAX_PASS_VARIANTS} are precompiled, the others compile when used",
                    s.path,
                    variants.len()
                ));
            }
            let p = &s.passes[pass];
            let shipped = manifest.entry((s.path.clone(), pass)).or_default();
            // Shaders with virtual textures also with them as ordinary textures (devices without virtual
            // texturing, e.g. OpenGL, add ZE_VT_FALLBACK to the variant's keywords).
            let virtual_textures = s.properties.iter().any(|p| p.virtual_texture);
            for keywords in variants.into_iter().take(MAX_PASS_VARIANTS) {
                let mut sets = vec![keywords.clone()];
                if virtual_textures {
                    sets.push(keywords.iter().cloned().chain(["ZE_VT_FALLBACK".to_owned()]).collect());
                }
                if p.instancing {
                    let instanced: Vec<Vec<String>> = sets
                        .iter()
                        .map(|set| set.iter().cloned().chain([custom::INSTANCING.to_owned()]).collect())
                        .collect();
                    sets.extend(instanced);
                }
                // Skinned renderers take the skinned variants of the shaders/casters that skin (never instanced).
                if (custom::takes_skinning(&s) && p.is_forward())
                    || (p.is_shadow_caster() && custom::pass_takes_skinning(&s, p))
                {
                    let skinned: Vec<Vec<String>> = sets
                        .iter()
                        .filter(|set| !set.iter().any(|k| k == custom::INSTANCING))
                        .map(|set| set.iter().cloned().chain([custom::SKINNED.to_owned()]).collect())
                        .collect();
                    sets.extend(skinned);
                }
                // Lightmapped objects take the lightmap variants of the passes that read lightmaps (never instanced).
                if custom::takes_lightmap(&s, p) {
                    let lightmapped: Vec<Vec<String>> = sets
                        .iter()
                        .filter(|set| !set.iter().any(|k| k == custom::INSTANCING))
                        .map(|set| set.iter().cloned().chain([custom::LIGHTMAP.to_owned()]).collect())
                        .collect();
                    sets.extend(lightmapped);
                }
                let mut ok = true;
                for set in &sets {
                    let (source, defines) = match custom::variant_input(db, &s, pass, set) {
                        Ok(v) => v,
                        Err(e) => {
                            report.errors.push(e);
                            ok = false;
                            break;
                        }
                    };
                    // What `custom::build` compiles: the vertex stage with semantics (input mapping) and without.
                    let source = Arc::new(source);
                    jobs.push((source.clone(), p.vertex_entry.clone(), Stage::Vertex, defines.clone(), true));
                    jobs.push((source.clone(), p.vertex_entry.clone(), Stage::Vertex, defines.clone(), false));
                    jobs.push((source, p.fragment_entry.clone(), Stage::Fragment, defines, false));
                    // The fragment stage with the g-buffer targets of the main pass (SSR, then SSR and SSGI).
                    if custom::takes_gbuffer(p) {
                        for targets in [&[custom::GBUFFER_TARGETS][..], &[custom::GBUFFER_TARGETS, custom::GI_TARGETS]]
                        {
                            let with: Vec<String> =
                                set.iter().cloned().chain(targets.iter().map(|k| (*k).to_owned())).collect();
                            match custom::fragment_input(db, &s, pass, &with) {
                                Ok(Some((source, entry, defines))) => {
                                    jobs.push((Arc::new(source), entry, Stage::Fragment, defines, false))
                                }
                                Ok(None) => break,
                                Err(e) => {
                                    report.errors.push(e);
                                    break;
                                }
                            }
                        }
                    }
                }
                if ok {
                    shipped.push(keywords);
                    report.variants += 1;
                }
            }
        }
    }
    for r in compute {
        let Some(c) = library.load_compute(db, r) else { continue };
        if !c.errors.is_empty() {
            report.errors.extend(c.errors.iter().cloned());
            continue;
        }
        if let Ok(source) = kernel_source(db, &c)
            && crate::passthrough::uses_ray_queries(&source)
        {
            // Ray query kernels: their SPIR-V (Vulkan) and DXIL (DX12) as the target platform takes them.
            let defines: Vec<String> = KERNEL_DEFINES.map(str::to_owned).into();
            for k in &c.kernels {
                match crate::passthrough::precompile_with(
                    dir,
                    &source,
                    k,
                    &defines,
                    outputs.spirv,
                    outputs.dxil,
                    outputs.reflect,
                ) {
                    Ok(files) => report.files.extend(files),
                    Err(e) => report.errors.push(format!("{}: kernel {k}: {e}", c.path)),
                }
            }
            continue;
        }
        match kernel_source(db, &c) {
            Ok(source) => {
                let source = Arc::new(source);
                for k in &c.kernels {
                    jobs.push((
                        source.clone(),
                        k.clone(),
                        Stage::Compute,
                        KERNEL_DEFINES.map(str::to_owned).into(),
                        false,
                    ));
                }
            }
            Err(e) => report.errors.push(e),
        }
    }
    for r in effects {
        let path = db.path_from_ref(r);
        let graph = zengine_core::files::read_text_file(db.absolute_path(&path))
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .and_then(|j| VfxAsset::from_json(&j));
        let Some(graph) = graph else {
            report.errors.push(format!("{path}: not a visual effect graph"));
            continue;
        };
        match effect_source(db, &graph, &path) {
            Ok(source) => {
                let source = Arc::new(source);
                for (entry, stage) in VFX_STAGES {
                    jobs.push((source.clone(), entry.to_owned(), stage, VFX_DEFINES.map(str::to_owned).into(), false));
                }
            }
            Err(e) => report.errors.push(e),
        }
    }
    if outputs.glsl {
        jobs.retain(|job| job.2 != Stage::Compute);
    }
    for job in &mut jobs {
        job.3.extend(extra.iter().map(|d| (*d).to_owned()));
        if outputs.glsl {
            job.3 = webgl_defines(&job.3);
        } else if outputs.wgsl {
            job.3 = webgpu_defines(&job.3);
        }
    }
    for r in compile_all(&jobs, dir, outputs, translators) {
        match r {
            Ok(file) => report.files.push(file),
            Err(e) => report.errors.push(e),
        }
    }
    match write_manifest(dir, &manifest) {
        Ok(file) => report.files.push(file),
        Err(e) => report.errors.push(e),
    }
    report.files.sort();
    report.files.dedup();
    report
}

/// The jobs on all cores (DXC runs as one process per stage), results in job order.
#[cfg(not(target_os = "emscripten"))]
fn compile_all(
    jobs: &[Job],
    dir: &Path,
    outputs: Outputs,
    translators: WebTranslators,
) -> Vec<Result<PathBuf, String>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(jobs.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len()).max(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((source, entry, stage, defines, reflect)) = jobs.get(i) else { break };
                    let tagged = |r: Result<PathBuf, String>| (i, r.map_err(|e| format!("{entry} ({stage:?}): {e}")));
                    let push = |r| results.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                    if outputs.spirv {
                        push(tagged(precompile_stage(dir, source, entry, *stage, defines, *reflect)));
                    }
                    // DXC's listing or compact `.refl` tells the semantics of every vertex stage: no second one with them.
                    if outputs.dxil && !*reflect {
                        push(tagged(precompile_dxil_stage(dir, source, entry, *stage, defines)));
                    }
                    if outputs.reflect && !*reflect {
                        push(tagged(precompile_reflect_stage(dir, source, entry, *stage, defines)));
                    }
                    if outputs.wgsl && !*reflect {
                        let res = match translators.wgsl {
                            Some(t) => precompile_wgsl_stage_with(dir, source, entry, *stage, defines, t),
                            None => Err("no WGSL translator configured (use zengine-shader-web)".to_owned()),
                        };
                        push(tagged(res));
                    }
                    if outputs.glsl && !*reflect {
                        let res = match translators.glsl {
                            Some(t) => precompile_glsl_stage_with(dir, source, entry, *stage, defines, t),
                            None => Err("no GLSL translator configured (use zengine-shader-web)".to_owned()),
                        };
                        push(tagged(res));
                    }
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

/// Writes the manifest (left alone when unchanged, so incremental builds do not copy it again).
#[cfg(not(target_os = "emscripten"))]
fn write_manifest(dir: &Path, manifest: &Manifest) -> Result<PathBuf, String> {
    let mut shaders = serde_json::Map::new();
    for ((path, pass), variants) in manifest {
        let entry = shaders.entry(path.clone()).or_insert_with(|| Json::Object(serde_json::Map::new()));
        entry[pass.to_string()] = serde_json::json!(variants);
    }
    let text = serde_json::to_string_pretty(&serde_json::json!({"shaders": shaders})).unwrap_or_default() + "\n";
    let file = dir.join(MANIFEST);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(file)
}
