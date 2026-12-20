//! Universal game-asset packer (`model pack`, M-111):
//! merges multi-part props, environment assets, or characters into a target draw-call and
//! texture-atlas budget with texel density control, automatic UV unwrap fallback,
//! optional AO baking, and optional LOD generation.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::atlas::{Atlas, compact_export};
use crate::bake::{BakeMapKind, BakeOpts, bake_maps, encode_png};
use crate::document::TextureSlot;
use crate::lod::{DecimateOpts, decimate};
use crate::uv::{UnwrapMethod, unwrap};
use crate::{BMesh, EmbeddedTexture, ModelDocument, ModelError, ModelPart, PartRole, Result};

fn default_name() -> String {
    "Packed".into()
}
fn default_one_usize() -> usize {
    1
}
fn default_size() -> u32 {
    1024
}
fn default_mips() -> u32 {
    3
}
fn default_true() -> bool {
    true
}

/// Configuration for universal game-asset packing (`pack_asset` / `zengine model pack`).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PackOpts {
    /// Output packed part name (default `"Packed"`).
    #[serde(default = "default_name")]
    pub name: String,
    /// Optional subset of parts to pack; empty packs all visible `Main` and `Lowpoly` parts.
    #[serde(default)]
    pub parts: Vec<String>,
    /// Material slots kept independent (e.g. transparent glass or emissive screens).
    #[serde(default)]
    pub keep_materials: Vec<u16>,
    /// Maximum allowed draw calls (distinct materials on packed visible geometry, default `1`).
    #[serde(default = "default_one_usize")]
    pub max_draw_calls: usize,
    /// Maximum allowed texture atlases (default `1`).
    #[serde(default = "default_one_usize")]
    pub max_atlases: usize,
    /// Target atlas resolution in pixels (`32..=4096`, default `1024`).
    #[serde(default = "default_size")]
    pub atlas_size: u32,
    /// Target mip levels for automatic UV gutter padding (`1..=10`, default `3`).
    #[serde(default = "default_mips")]
    pub mip_levels: u32,
    /// Explicit UV gutter padding in pixels (`0` = derived from `mip_levels`).
    #[serde(default)]
    pub padding: u32,
    /// Optional target texel density (texels per meter). Omit to maximize uniform density inside the atlas.
    #[serde(default)]
    pub texels_per_meter: Option<f32>,
    /// Optional LOD triangle ratios generated on the packed mesh (e.g. `[0.5, 0.25]`).
    #[serde(default)]
    pub lod_ratios: Vec<f32>,
    /// Automatically unwrap parts lacking valid `[0, 1]` UVs before packing (default `true`).
    #[serde(default = "default_true")]
    pub auto_unwrap: bool,
    /// Bake an ambient occlusion map onto the packed atlas if none exists yet.
    #[serde(default)]
    pub bake_ao: bool,
}

impl Default for PackOpts {
    fn default() -> Self {
        Self {
            name: default_name(),
            parts: Vec::new(),
            keep_materials: Vec::new(),
            max_draw_calls: 1,
            max_atlases: 1,
            atlas_size: default_size(),
            mip_levels: default_mips(),
            padding: 0,
            texels_per_meter: None,
            lod_ratios: Vec::new(),
            auto_unwrap: true,
            bake_ao: false,
        }
    }
}

/// Structured budget and quality report produced by `pack_asset`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackReport {
    pub name: String,
    pub source_parts: usize,
    pub draw_calls: usize,
    pub atlases: usize,
    pub atlas_size: u32,
    pub total_tris: usize,
    pub lods: usize,
    pub texels_per_meter: f32,
    pub within_budget: bool,
}

fn needs_uv_unwrap(mesh: &BMesh) -> bool {
    let mut has_nonzero = false;
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = face.verts.len();
        if n < 3 {
            continue;
        }
        let mut area = 0.0f32;
        for i in 0..n {
            let a = face.loops[i].uv;
            let b = face.loops[(i + 1) % n].uv;
            if a.x < -0.001 || a.x > 1.001 || a.y < -0.001 || a.y > 1.001 || !a.x.is_finite() || !a.y.is_finite() {
                return true;
            }
            area += a.x * b.y - a.y * b.x;
        }
        if area.abs() > 1e-7 {
            has_nonzero = true;
        }
    }
    !has_nonzero
}

fn measure_texels_per_meter(mesh: &BMesh, atlas_size: u32) -> f32 {
    let mut area_uv = 0.0f64;
    let mut area_3d = 0.0f64;
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let n = face.verts.len();
        if n < 3 {
            continue;
        }
        area_3d += mesh.face_area(fid) as f64;
        let mut uv_sum = 0.0f64;
        for i in 0..n {
            let a = face.loops[i].uv;
            let b = face.loops[(i + 1) % n].uv;
            uv_sum += (a.x as f64) * (b.y as f64) - (a.y as f64) * (b.x as f64);
        }
        area_uv += uv_sum.abs() * 0.5;
    }
    if area_3d < 1e-9 || area_uv < 1e-12 {
        return 0.0;
    }
    ((area_uv / area_3d).sqrt() * atlas_size as f64) as f32
}

/// Packs a multi-part `.zmodel` document into a target draw-call and texture-atlas budget.
pub fn pack_asset(doc: &mut ModelDocument, opts: &PackOpts) -> Result<PackReport> {
    if opts.name.trim().is_empty() {
        return Err(ModelError::invalid("pack name must be non-empty"));
    }
    if opts.max_draw_calls == 0 || opts.max_atlases == 0 {
        return Err(ModelError::invalid("max_draw_calls and max_atlases must be >= 1"));
    }
    if !(32..=4096).contains(&opts.atlas_size) || !(1..=10).contains(&opts.mip_levels) {
        return Err(ModelError::invalid("atlas_size must be 32..=4096 and mip_levels 1..=10"));
    }
    for &r in &opts.lod_ratios {
        if !r.is_finite() || !(0.01..1.0).contains(&r) {
            return Err(ModelError::invalid("lod_ratios entries must be in (0.01, 1.0)"));
        }
    }

    let part_names: Vec<String> = if opts.parts.is_empty() {
        doc.parts
            .iter()
            .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
            .map(|p| p.name.clone())
            .collect()
    } else {
        opts.parts.clone()
    };
    if part_names.is_empty() {
        return Err(ModelError::selection("pack_asset found no visible parts to pack"));
    }

    let history = std::mem::take(&mut doc.history);
    let mut staged = doc.clone();
    doc.history = history;

    // 1. Ensure valid UVs on every source part if auto_unwrap is enabled.
    if opts.auto_unwrap {
        for pname in &part_names {
            let p = staged
                .part_mut(pname)
                .ok_or_else(|| ModelError::not_found(format!("pack_asset part '{pname}' not found")))?;
            if needs_uv_unwrap(&p.mesh) {
                unwrap(&mut p.mesh, UnwrapMethod::Box, opts.padding.max(2), opts.atlas_size)?;
            }
        }
    }

    // 2. Merge and atlas-pack all selected parts via `Atlas`.
    let atlas = Atlas {
        name: opts.name.clone(),
        parts: part_names.clone(),
        keep: opts.keep_materials.clone(),
        size: opts.atlas_size,
        mip_levels: opts.mip_levels,
        padding: opts.padding,
        texels_per_meter: opts.texels_per_meter,
    };
    let atlas_rep = atlas.apply(&mut staged)?;

    // 3. Optional AO baking on the packed part when requested and no occlusion map exists.
    if opts.bake_ao
        && let Some(packed_part) = staged.part(&opts.name).cloned()
    {
        let mat_idx = packed_part
            .mesh
            .face_ids()
            .next()
            .map(|f| packed_part.mesh.face(f).unwrap().material as usize)
            .unwrap_or(0);
        if mat_idx < staged.materials.len() && staged.materials[mat_idx].occlusion_texture.is_none() {
            let ao_size = opts.atlas_size.min(1024);
            let (baked, _) = bake_maps(
                &packed_part.mesh,
                &packed_part.mesh,
                &[BakeMapKind::AmbientOcclusion],
                &BakeOpts {
                    width: ao_size,
                    height: ao_size,
                    padding_px: opts.padding.max(2),
                    ao_samples: 16,
                    ..Default::default()
                },
            )?;
            if let Some((_, ao_img)) = baked.into_iter().next() {
                let tid = staged.textures.len();
                staged.textures.push(EmbeddedTexture {
                    name: format!("{}_ao", opts.name),
                    mime: "image/png".into(),
                    png_bytes: encode_png(&ao_img)?,
                });
                staged.materials[mat_idx].occlusion_texture = Some(TextureSlot::Embedded(tid));
                staged.materials[mat_idx].occlusion_strength = 1.0;
            }
        }
    }

    // 4. Optional LOD generation on the packed part.
    let mut lods = 0usize;
    if !opts.lod_ratios.is_empty() {
        let base_mesh =
            staged.part(&opts.name).ok_or_else(|| ModelError::not_found("packed part missing"))?.mesh.clone();
        for (i, &ratio) in opts.lod_ratios.iter().enumerate() {
            let lod_mesh = decimate(
                &base_mesh,
                &DecimateOpts {
                    ratio,
                    target_tris: None,
                    preserve_boundaries: true,
                    preserve_uv_seams: true,
                    preserve_sharp: true,
                },
            );
            let mut lod_part = ModelPart::new(format!("{}_LOD{}", opts.name, i + 1), lod_mesh);
            lod_part.role = PartRole::Lod((i + 1) as u8);
            lod_part.visible = false;
            staged.parts.push(lod_part);
            lods += 1;
        }
    }

    // 5. Compact export copy to remove hidden source parts/unused materials and verify budgets.
    let mut compacted = compact_export(&staged)?;
    let mut used_mats = BTreeSet::new();
    let mut total_tris = 0usize;
    let mut tpm = 0.0f32;
    for p in &compacted.parts {
        if !p.visible || matches!(p.role, PartRole::Lod(_)) {
            continue;
        }
        let d = p.mesh.describe();
        total_tris += d.estimated_tris;
        for f in p.mesh.face_ids() {
            used_mats.insert(p.mesh.face(f).unwrap().material);
        }
        if p.name == opts.name {
            tpm = measure_texels_per_meter(&p.mesh, opts.atlas_size);
        }
    }

    let draw_calls = used_mats.len();
    let atlases = atlas_rep.get("materials").copied().unwrap_or(draw_calls).max(1);
    let within_budget = draw_calls <= opts.max_draw_calls && atlases <= opts.max_atlases;
    if !within_budget {
        return Err(ModelError::invalid(format!(
            "pack_asset exceeded budget: draw_calls={draw_calls} (max {}), atlases={atlases} (max {})",
            opts.max_draw_calls, opts.max_atlases
        )));
    }

    compacted.history = std::mem::take(&mut doc.history);
    *doc = compacted;
    Ok(PackReport {
        name: opts.name.clone(),
        source_parts: part_names.len(),
        draw_calls,
        atlases,
        atlas_size: opts.atlas_size,
        total_tris,
        lods,
        texels_per_meter: tpm,
        within_budget,
    })
}
