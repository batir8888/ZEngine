//! Photo-to-normal reconstruction embedded into `ModelDocument`.

use std::path::Path;

use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};
pub use zengine_model_tex::photo_normal::*;

/// Executes `RecipeStep::PhotoToNormal` and embeds the 1:1 normal map into `doc`.
pub fn apply_photo_normal(doc: &mut ModelDocument, opts: &PhotoNormalOpts) -> Result<PhotoNormalReport> {
    let src_img = if let Some(idx) = opts.source_texture {
        let tex =
            doc.textures.get(idx).ok_or_else(|| ModelError::not_found(format!("source texture {idx} not found")))?;
        image::load_from_memory(&tex.png_bytes)
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("failed to decode texture {idx}: {e}")))?
    } else if let Some(ref p) = opts.source_path {
        image::open(Path::new(p))
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("failed to open '{p}': {e}")))?
    } else {
        return Err(ModelError::invalid("photo_to_normal requires 'source_texture' or 'source_path'"));
    };

    let (w, h) = src_img.dimensions();
    let (nrm, mean_slope) = reconstruct_normal_1to1(&src_img, opts);
    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: opts.output_name.clone(),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&nrm)?,
    });
    if let Some(mat_idx) = opts.material {
        let mat = doc
            .materials
            .get_mut(mat_idx)
            .ok_or_else(|| ModelError::not_found(format!("material {mat_idx} not found")))?;
        mat.normal_texture = Some(TextureSlot::Embedded(tex_idx));
    }

    Ok(PhotoNormalReport { texture_index: tex_idx, width: w, height: h, mean_slope })
}
