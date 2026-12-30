//! Material sampling shared by atlas packing and high-to-low transfers.

use crate::{ModelDocument, Result};
pub(crate) use zengine_model_tex::pbr::{Sources, byte, srgb};

pub(crate) fn sources(doc: &ModelDocument, slots: impl IntoIterator<Item = u16>) -> Result<Sources> {
    let inputs = doc.materials.iter().map(|m| m.sample_inputs()).collect();
    Sources::from_parts(inputs, &doc.textures, slots)
}
