//! Multi-view, triplanar, and primitive texture projection onto `ModelDocument` UVs.

use image::RgbaImage;

use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};
pub use zengine_model_tex::projection::*;

/// Projects source texture(s) onto `opts.part`'s UV map using `opts.mode`.
pub fn apply_projection(doc: &mut ModelDocument, opts: &ProjectionOpts) -> Result<ProjectionReport> {
    let part = doc.part(&opts.part).ok_or_else(|| ModelError::not_found(format!("part '{}' not found", opts.part)))?;
    let mesh = doc.evaluate_part_mesh(part);

    let load_tex = |idx: usize| -> Result<RgbaImage> {
        let tex = doc.textures.get(idx).ok_or_else(|| ModelError::not_found(format!("texture {idx} not found")))?;
        image::load_from_memory(&tex.png_bytes)
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("cannot decode texture {idx}: {e}")))
    };

    let primary_img = match &opts.mode {
        ProjectionMode::MultiView { .. } => None,
        _ => Some(load_tex(opts.source_texture)?),
    };
    let view_imgs: Vec<RgbaImage> = match &opts.mode {
        ProjectionMode::MultiView { views, .. } => {
            let mut imgs = Vec::with_capacity(views.len());
            for v in views {
                imgs.push(load_tex(v.texture_index)?);
            }
            imgs
        }
        _ => Vec::new(),
    };

    let (out, seam_img, seam_pixels) = project_on_mesh(&mesh, opts, primary_img.as_ref(), &view_imgs);

    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_projected", opts.part),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&out)?,
    });
    if let Some(mat) = doc.materials.get_mut(opts.material) {
        mat.albedo_texture = Some(TextureSlot::Embedded(tex_idx));
    }

    let seam_preview_index = if let Some(si) = seam_img {
        let idx = doc.textures.len();
        doc.textures.push(EmbeddedTexture {
            name: format!("{}_projection_seams", opts.part),
            mime: "image/png".into(),
            png_bytes: encode_rgba_png(&si)?,
        });
        Some(idx)
    } else {
        None
    };

    Ok(ProjectionReport { texture_index: tex_idx, seam_preview_index, seam_pixels })
}
