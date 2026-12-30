//! Core texture and material sampling types independent of `ModelDocument`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum TextureSlot {
    Embedded(usize),
    Path(String),
}

#[derive(Clone, Debug)]
pub struct EmbeddedTexture {
    pub name: String,
    pub mime: String,
    pub png_bytes: Vec<u8>,
}

/// Pure PBR sampling inputs extracted from a `ModelMaterial` for texture baking and atlas sampling.
#[derive(Clone, Debug)]
pub struct MaterialSampleInputs {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub albedo_texture: Option<TextureSlot>,
    pub normal_texture: Option<TextureSlot>,
    pub metallic_roughness_texture: Option<TextureSlot>,
    pub occlusion_texture: Option<TextureSlot>,
    pub height_texture: Option<TextureSlot>,
    pub emissive_texture: Option<TextureSlot>,
}
