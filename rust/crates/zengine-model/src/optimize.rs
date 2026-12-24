//! M-84 (`model optimize`) & M-95 (platform variants): polygon & texture budget optimization
//! with bounded geometric error (`TriBvh`), plus Desktop / Web / Mobile platform profiles.

use image::imageops::FilterType;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::bmesh::BMesh;
use crate::bmesh_bvh::TriBvh;
use crate::document::{ModelDocument, ModelPart, PartRole};
use crate::lod::{DecimateOpts, decimate};
use crate::proc_tex::encode_rgba_png;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OptimizeOpts {
    /// Target maximum total triangle count across main parts (0 = keep current).
    #[serde(default = "default_max_tris")]
    pub max_tris: usize,
    /// Maximum texture dimension (width/height) in pixels (0 = keep current).
    #[serde(default = "default_max_tex")]
    pub max_texture_size: u32,
    /// Maximum allowed average geometric deviation from the original surface (meters).
    #[serde(default = "default_max_error")]
    pub max_error: f32,
    #[serde(default = "default_true")]
    pub preserve_uv_seams: bool,
}

fn default_max_tris() -> usize {
    4000
}
fn default_max_tex() -> u32 {
    1024
}
fn default_max_error() -> f32 {
    0.05
}
fn default_true() -> bool {
    true
}

impl Default for OptimizeOpts {
    fn default() -> Self {
        Self {
            max_tris: default_max_tris(),
            max_texture_size: default_max_tex(),
            max_error: default_max_error(),
            preserve_uv_seams: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OptimizeReport {
    pub tris_before: usize,
    pub tris_after: usize,
    pub textures_resized: usize,
    pub mean_error: f32,
    pub max_error: f32,
    pub within_error_budget: bool,
}

fn count_tris(mesh: &BMesh) -> usize {
    mesh.face_ids().filter_map(|f| mesh.face(f).map(|face| face.verts.len().saturating_sub(2))).sum()
}

/// Measures `(mean_dist, max_dist)` from `candidate` vertices to `reference_bvh` in parallel.
pub fn surface_error(reference_bvh: &TriBvh, candidate: &BMesh) -> (f32, f32) {
    let verts: Vec<_> = candidate.vert_ids().collect();
    let (sum, max_d, n) = verts
        .par_iter()
        .filter_map(|&v| {
            let vert = candidate.vert(v)?;
            let hit = reference_bvh.closest_point(vert.pos)?;
            Some(hit.dist_sq.sqrt())
        })
        .fold(|| (0.0f64, 0.0f32, 0usize), |(sum, mx, cnt), d| (sum + d as f64, mx.max(d), cnt + 1))
        .reduce(|| (0.0f64, 0.0f32, 0usize), |(s0, m0, c0), (s1, m1, c1)| (s0 + s1, m0.max(m1), c0 + c1));
    let mean = if n > 0 { (sum / n as f64) as f32 } else { 0.0 };
    (mean, max_d)
}

/// Optimizes geometry and embedded textures in `doc` to fit polygon/texture/error budgets (`M-84`).
pub fn optimize_model(doc: &mut ModelDocument, opts: &OptimizeOpts) -> Result<OptimizeReport> {
    let main_indices: Vec<usize> = doc
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
        .map(|(i, _)| i)
        .collect();

    let tris_before: usize = main_indices.iter().map(|&i| count_tris(&doc.parts[i].mesh)).sum();
    let mut mean_err_acc = 0.0f32;
    let mut max_err_overall = 0.0f32;
    let mut err_samples = 0usize;

    if opts.max_tris > 0 && tris_before > opts.max_tris {
        let global_ratio = (opts.max_tris as f32 / tris_before as f32).clamp(0.05, 0.98);
        for &pi in &main_indices {
            let orig_tris = count_tris(&doc.parts[pi].mesh);
            if orig_tris <= 12 {
                continue;
            }
            let (best_mesh, best_err) = {
                let orig = &doc.parts[pi].mesh;
                let bvh = TriBvh::build(orig);
                let mut ratio = global_ratio;
                let mut best: Option<(BMesh, (f32, f32))> = None;

                // Try requested ratio; if error exceeds `max_error`, back off toward higher detail.
                for _attempt in 0..4 {
                    let target = ((orig_tris as f32 * ratio).round() as usize).max(12);
                    let dec_opts = DecimateOpts {
                        ratio,
                        target_tris: Some(target),
                        preserve_boundaries: true,
                        preserve_uv_seams: opts.preserve_uv_seams,
                        preserve_sharp: true,
                    };
                    let cand = decimate(orig, &dec_opts);
                    let err = surface_error(&bvh, &cand);
                    best = Some((cand, err));
                    if opts.max_error <= 0.0 || err.0 <= opts.max_error {
                        break;
                    }
                    ratio = (ratio + 1.0) * 0.5;
                }
                best.unwrap()
            };
            doc.parts[pi].mesh = best_mesh;
            mean_err_acc += best_err.0;
            max_err_overall = max_err_overall.max(best_err.1);
            err_samples += 1;
        }
    }

    let mut textures_resized = 0usize;
    if opts.max_texture_size > 0 {
        let cap = opts.max_texture_size.max(16);
        // Inspect header dimensions first so textures already within `cap` skip full PNG decoding,
        // and resize/re-encode oversized textures in parallel.
        let resized: Result<Vec<Option<Vec<u8>>>> = doc
            .textures
            .par_iter()
            .map(|tex| {
                let dims = image::ImageReader::new(std::io::Cursor::new(&tex.png_bytes))
                    .with_guessed_format()
                    .ok()
                    .and_then(|r| r.into_dimensions().ok());
                if let Some((w, h)) = dims
                    && w <= cap
                    && h <= cap
                {
                    return Ok(None);
                }
                let Ok(img) = image::load_from_memory(&tex.png_bytes) else {
                    return Ok(None);
                };
                let (w, h) = (img.width(), img.height());
                if w > cap || h > cap {
                    let scale = (cap as f32 / w.max(h) as f32).min(1.0);
                    let nw = ((w as f32 * scale).round() as u32).max(1);
                    let nh = ((h as f32 * scale).round() as u32).max(1);
                    let resized = img.resize_exact(nw, nh, FilterType::Triangle).to_rgba8();
                    Ok(Some(encode_rgba_png(&resized)?))
                } else {
                    Ok(None)
                }
            })
            .collect();
        for (tex, new_bytes) in doc.textures.iter_mut().zip(resized?) {
            if let Some(bytes) = new_bytes {
                tex.png_bytes = bytes;
                textures_resized += 1;
            }
        }
    }

    let tris_after: usize = main_indices.iter().map(|&i| count_tris(&doc.parts[i].mesh)).sum();
    let mean_error = if err_samples > 0 { mean_err_acc / err_samples as f32 } else { 0.0 };
    let within_error_budget = opts.max_error <= 0.0 || mean_error <= opts.max_error;

    Ok(OptimizeReport {
        tris_before,
        tris_after,
        textures_resized,
        mean_error,
        max_error: max_err_overall,
        within_error_budget,
    })
}

// ------------------------------------------------------------------ M-95: Platform variants

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlatformTarget {
    Desktop,
    Web,
    Mobile,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlatformBudget {
    pub target: PlatformTarget,
    pub max_tris: usize,
    pub max_texture_size: u32,
    pub max_error: f32,
    pub lod_levels: u32,
}

impl PlatformTarget {
    pub fn default_budget(self) -> PlatformBudget {
        match self {
            PlatformTarget::Desktop => PlatformBudget {
                target: self,
                max_tris: 25_000,
                max_texture_size: 2048,
                max_error: 0.01,
                lod_levels: 3,
            },
            PlatformTarget::Web => PlatformBudget {
                target: self,
                max_tris: 8_000,
                max_texture_size: 1024,
                max_error: 0.025,
                lod_levels: 2,
            },
            PlatformTarget::Mobile => {
                PlatformBudget { target: self, max_tris: 3_000, max_texture_size: 512, max_error: 0.04, lod_levels: 2 }
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlatformVariantReport {
    pub target: PlatformTarget,
    pub optimize: OptimizeReport,
    pub lods_generated: u32,
    pub fits_budget: bool,
}

/// Generates a platform-tailored copy of `doc` for Desktop, Web, or Mobile (`M-95`).
pub fn build_platform_variant(
    doc: &ModelDocument,
    budget: &PlatformBudget,
) -> Result<(ModelDocument, PlatformVariantReport)> {
    let mut variant = doc.clone();
    variant.name = format!("{}_{:?}", doc.name, budget.target);
    let opt_rep = optimize_model(
        &mut variant,
        &OptimizeOpts {
            max_tris: budget.max_tris,
            max_texture_size: budget.max_texture_size,
            max_error: budget.max_error,
            preserve_uv_seams: true,
        },
    )?;

    // Generate requested LOD levels in parallel from main parts without cloning source meshes upfront.
    let mut lods_generated = 0u32;
    let main_indices: Vec<usize> = variant
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.visible && p.role == PartRole::Main)
        .map(|(i, _)| i)
        .collect();
    let max_levels = budget.lod_levels.min(3);
    let mut jobs: Vec<(u32, usize, String, f32)> = Vec::new();
    for level in 1..=max_levels {
        let ratio = 0.5f32.powi(level as i32);
        for &pi in &main_indices {
            let lod_name = format!("{}_LOD{level}", variant.parts[pi].name);
            if variant.part(&lod_name).is_none() {
                jobs.push((level, pi, lod_name, ratio));
            }
        }
    }
    let built: Vec<(u32, String, BMesh)> = jobs
        .into_par_iter()
        .map(|(level, pi, lod_name, ratio)| {
            let mesh = &variant.parts[pi].mesh;
            let target_tris = ((count_tris(mesh) as f32 * ratio).round() as usize).max(12);
            let lod_mesh = decimate(
                mesh,
                &DecimateOpts {
                    ratio,
                    target_tris: Some(target_tris),
                    preserve_boundaries: true,
                    preserve_uv_seams: true,
                    preserve_sharp: true,
                },
            );
            (level, lod_name, lod_mesh)
        })
        .collect();
    let mut added_levels = [false; 4];
    for (level, lod_name, lod_mesh) in built {
        let mut p = ModelPart::new(lod_name, lod_mesh);
        p.role = PartRole::Lod(level as u8);
        variant.parts.push(p);
        added_levels[level as usize] = true;
    }
    lods_generated += added_levels.iter().filter(|&&b| b).count() as u32;

    let fits_budget = opt_rep.tris_after <= budget.max_tris && opt_rep.within_error_budget;
    Ok((variant, PlatformVariantReport { target: budget.target, optimize: opt_rep, lods_generated, fits_budget }))
}
