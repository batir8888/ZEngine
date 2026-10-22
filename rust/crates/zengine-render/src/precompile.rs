//! Shader variants compiled ahead of time (FR-GFX-04): what a build ships in `Library/ShaderCache`, so that the
//! player finds its stages there ([`crate::program::add_shipped_cache`]) instead of running DXC.
//!
//! Compiled: the built-in programs; for every `.shader` and shader graph that materials use, each pass that is
//! drawn (forward and ShadowCaster) in every keyword combination the materials can select: all keywords of the
//! multi_compile sets, and of the shader_feature sets only those some material enables (the other variants are
//! stripped, as in Unity); the kernels of the `.compute` assets.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use zengine_assets::{AssetDatabase, Material};

use crate::compute::{KERNEL_DEFINES, kernel_source};
use crate::custom;
use crate::dxc::Stage;
use crate::program::precompile_stage;
use crate::renderer::BUILTIN_STAGES;
use crate::shader::{BUILTIN_SHADERS, ShaderAsset, ZENGINE_LIBRARY, resolve_set};
use crate::shaders::ShaderLibrary;

/// Variants of one pass past this many are not precompiled (they compile when first used).
pub const MAX_PASS_VARIANTS: usize = 4096;

#[derive(Debug, Default)]
pub struct PrecompileReport {
    /// The SPIR-V files written or already there (one per stage), sorted.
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
type Job = (Arc<String>, String, Stage, Vec<String>, bool);

/// Compiles into `dir` the built-in programs, the variants of the shaders `materials` use, and the kernels of the
/// `.compute` assets `compute` (references). Stages already in `dir` are kept.
pub fn precompile(
    db: &mut AssetDatabase,
    dir: &Path,
    materials: &[Arc<Material>],
    compute: &[String],
) -> PrecompileReport {
    let mut report = PrecompileReport::default();
    let mut jobs: Vec<Job> = Vec::new();
    let builtin = Arc::new(format!("{ZENGINE_LIBRARY}{BUILTIN_SHADERS}"));
    for (entry, stage) in BUILTIN_STAGES {
        jobs.push((builtin.clone(), entry.to_owned(), stage, Vec::new(), false));
    }
    let mut library = ShaderLibrary::default();
    let mut by_shader: BTreeMap<&str, Vec<&Material>> = BTreeMap::new();
    for m in materials.iter().filter(|m| Material::is_custom_shader(&m.shader)) {
        by_shader.entry(m.shader.as_str()).or_default().push(m);
    }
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
            for keywords in variants.into_iter().take(MAX_PASS_VARIANTS) {
                let (source, defines) = match custom::variant_input(db, &s, pass, &keywords) {
                    Ok(v) => v,
                    Err(e) => {
                        report.errors.push(e);
                        continue;
                    }
                };
                // What `custom::build` compiles: the vertex stage with semantics (input mapping) and without.
                let source = Arc::new(source);
                jobs.push((source.clone(), p.vertex_entry.clone(), Stage::Vertex, defines.clone(), true));
                jobs.push((source.clone(), p.vertex_entry.clone(), Stage::Vertex, defines.clone(), false));
                jobs.push((source, p.fragment_entry.clone(), Stage::Fragment, defines, false));
                report.variants += 1;
            }
        }
    }
    for r in compute {
        let Some(c) = library.load_compute(db, r) else { continue };
        if !c.errors.is_empty() {
            report.errors.extend(c.errors.iter().cloned());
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
    for r in compile_all(&jobs, dir) {
        match r {
            Ok(file) => report.files.push(file),
            Err(e) => report.errors.push(e),
        }
    }
    report.files.sort();
    report.files.dedup();
    report
}

/// The jobs on all cores (DXC runs as one process per stage), results in job order.
fn compile_all(jobs: &[Job], dir: &Path) -> Vec<Result<PathBuf, String>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(jobs.len()));
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(jobs.len()).max(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((source, entry, stage, defines, reflect)) = jobs.get(i) else { break };
                    let r = precompile_stage(dir, source, entry, *stage, defines, *reflect)
                        .map_err(|e| format!("{entry} ({stage:?}): {e}"));
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}
