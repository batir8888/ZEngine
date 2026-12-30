//! Trim sheet atlas definitions and mitered trim strip generation (`M-66`).

use crate::Result;
use crate::document::{ModelDocument, ModelPart};
pub use zengine_model_mesh::trim_sheet::*;

/// Builds a mitered trim strip along `opts.path` mapped to the selected `TrimBand` in `opts.atlas`.
pub fn apply_trim_strip(doc: &mut ModelDocument, opts: &TrimStripOpts) -> Result<TrimStripReport> {
    let (mesh, report) = build_trim_strip(opts)?;
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), mesh));
    }
    Ok(report)
}
