//! Rigging, skeleton templates, automatic skinning, and `ModelDocument` reconstruction helpers.

use zengine_assets::Mesh;

use crate::document::{ModelDocument, ModelPart, Skeleton};
pub use zengine_model_mesh::rig::*;

/// Convenience helper wrapping reconstructed mesh(es) and skeleton into a `ModelDocument`.
pub fn document_from_render_meshes(
    name: impl Into<String>,
    parts: Vec<(String, Vec<(u16, &Mesh)>)>,
    skeleton: Skeleton,
    recover_quads: bool,
) -> ModelDocument {
    let mut doc = ModelDocument::new(name);
    doc.skeleton = skeleton;
    for (pname, prims) in parts {
        let bm = bmesh_from_render_meshes(&prims, 1e-5, recover_quads);
        doc.parts.push(ModelPart::new(pname, bm));
    }
    doc
}
