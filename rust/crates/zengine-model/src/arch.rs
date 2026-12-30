//! Procedural architectural geometry generation (`M-60`).

use crate::Result;
use crate::document::{ModelDocument, ModelPart};
pub use zengine_model_mesh::arch::*;

/// Generates a procedural architectural building and stores it in `opts.output_part`.
pub fn apply_architecture(doc: &mut ModelDocument, opts: &ArchOpts) -> Result<ArchReport> {
    let (out, report) = build_architecture(opts)?;
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = out;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), out));
    }
    Ok(report)
}
