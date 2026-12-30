//! Procedural brush tip builder embedded into `ModelDocument`.

use crate::Result;
use crate::document::{EmbeddedTexture, ModelDocument};
use crate::proc_tex::encode_rgba_png;
pub use zengine_model_tex::brush_builder::*;

/// Compiles stamp 0 of `spec` and embeds it as a brush texture in `doc`.
pub fn apply_build_brush(doc: &mut ModelDocument, spec: &BrushBuilderSpec) -> Result<BuildBrushReport> {
    let stamp = compile_brush_stamp(spec, 0)?;
    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("brush_{}", spec.name),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&stamp.mask)?,
    });
    Ok(BuildBrushReport { texture_index: tex_idx, tip_index: stamp.tip_index, size_px: spec.size_px.clamp(8, 512) })
}
