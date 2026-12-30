//! M-63: Seamless procedural textures embedded into `ModelDocument`.

use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::{ModelError, Result};
pub use zengine_model_tex::proc_tex::*;

/// Generates a seamless procedural texture and embeds it into `doc.textures`.
pub fn apply_proc_texture(doc: &mut ModelDocument, opts: &ProcTexOpts) -> Result<ProcTexReport> {
    let (albedo, normal, w, h) = generate_proc_texture(opts);

    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: opts.name.clone(),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&albedo)?,
    });

    let mut normal_idx = None;
    if let Some(nrm) = normal {
        let idx = doc.textures.len();
        doc.textures.push(EmbeddedTexture {
            name: format!("{}_normal", opts.name),
            mime: "image/png".into(),
            png_bytes: encode_rgba_png(&nrm)?,
        });
        normal_idx = Some(idx);
    }

    if let Some(mat_idx) = opts.material {
        let mat = doc
            .materials
            .get_mut(mat_idx)
            .ok_or_else(|| ModelError::not_found(format!("material {mat_idx} not found")))?;
        mat.albedo_texture = Some(TextureSlot::Embedded(tex_idx));
        if let Some(ni) = normal_idx {
            mat.normal_texture = Some(TextureSlot::Embedded(ni));
        }
    }

    Ok(ProcTexReport { texture_index: tex_idx, normal_texture_index: normal_idx, width: w, height: h })
}
