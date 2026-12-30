//! M-67: Extended UV operations and PBR texture transfer across UV changes.

use crate::bmesh_bvh::TriBvh;
use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};
pub use zengine_model_tex::uv_ops::*;

/// Applies an extended UV operation (`M-67`) to `step.part` in `doc`.
pub fn apply_uv_op(doc: &mut ModelDocument, step: &UvOpStep) -> Result<UvOpReport> {
    let part_idx = doc
        .parts
        .iter()
        .position(|p| p.name == step.part)
        .ok_or_else(|| ModelError::not_found(format!("part '{}' not found", step.part)))?;

    if let Some(report) = apply_mesh_uv_op(&mut doc.parts[part_idx].mesh, &step.kind) {
        return Ok(report);
    }

    match &step.kind {
        UvOpKind::TransferTextures { source_part, material, resolution } => {
            let src_part = doc
                .part(source_part)
                .ok_or_else(|| ModelError::not_found(format!("source part '{source_part}' not found")))?;
            let src_mesh = doc.evaluate_part_mesh(src_part);
            let dst_mesh = doc.evaluate_part_mesh(&doc.parts[part_idx]);
            let src_bvh = TriBvh::build(&src_mesh);
            let mat = doc
                .materials
                .get(*material)
                .ok_or_else(|| ModelError::not_found(format!("material {material} not found")))?
                .clone();

            let res = (*resolution).clamp(16, 2048);
            let mut transferred = 0usize;
            let mut total_covered = 0usize;
            let mut total_missed = 0usize;

            let slots = [
                ("albedo", mat.albedo_texture.clone()),
                ("normal", mat.normal_texture.clone()),
                ("metallic_roughness", mat.metallic_roughness_texture.clone()),
                ("occlusion", mat.occlusion_texture.clone()),
                ("height", mat.height_texture.clone()),
                ("emissive", mat.emissive_texture.clone()),
            ];
            let mut new_indices: [Option<usize>; 6] = [None; 6];

            for (si, (label, slot)) in slots.iter().enumerate() {
                let Some(TextureSlot::Embedded(tex_idx)) = slot else { continue };
                let Some(tex) = doc.textures.get(*tex_idx) else { continue };
                let Ok(img) = image::load_from_memory(&tex.png_bytes).map(|i| i.to_rgba8()) else { continue };
                let (baked, cov, miss) = transfer_single_map(&dst_mesh, &src_bvh, &img, res);
                let new_idx = doc.textures.len();
                doc.textures.push(EmbeddedTexture {
                    name: format!("{}_{label}_transferred", step.part),
                    mime: "image/png".into(),
                    png_bytes: encode_rgba_png(&baked)?,
                });
                new_indices[si] = Some(new_idx);
                transferred += 1;
                total_covered += cov;
                total_missed += miss;
            }

            if let Some(m) = doc.materials.get_mut(*material) {
                if let Some(i) = new_indices[0] {
                    m.albedo_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[1] {
                    m.normal_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[2] {
                    m.metallic_roughness_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[3] {
                    m.occlusion_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[4] {
                    m.height_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[5] {
                    m.emissive_texture = Some(TextureSlot::Embedded(i));
                }
            }

            let denom = (total_covered + total_missed).max(1) as f32;
            Ok(UvOpReport {
                islands: collect_uv_islands(&dst_mesh).len(),
                modified_loops: 0,
                transferred_maps: transferred,
                missed_pixels: total_missed,
                coverage_pct: (total_covered as f32 / denom) * 100.0,
            })
        }
        _ => unreachable!(),
    }
}
