//! Optional stylised response of the built-in material. Shader parameters
//! are shared by model recipes, glTF extras and ordinary material assets.
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Shading {
    #[default]
    Toon = 1,
    Skin = 2,
    Eye = 3,
    Hair = 4,
    Fabric = 5,
}
#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArtStyle {
    pub kind: Shading,
    /// Zero for a continuous ramp, or a count of steps including black.
    pub bands: u8,
    pub softness: f32,
    /// Width in pixels along curved silhouettes.
    pub contour: f32,
    pub ink: [f32; 3],
    pub wrap: f32,
    pub highlight: f32,
    pub anisotropy: f32,
    /// Direction from U towards V, in degrees. Hair defaults to V.
    pub angle_deg: Option<f32>,
    pub flow_uv1: bool,
    pub sheen: [f32; 3],
    pub shift: f32,
}

impl Default for ArtStyle {
    fn default() -> Self {
        Self {
            kind: Shading::Toon,
            bands: 0,
            softness: 0.07,
            contour: 0.,
            ink: [0.012, 0.008, 0.025],
            wrap: 0.35,
            highlight: 0.55,
            anisotropy: 0.78,
            angle_deg: None,
            flow_uv1: false,
            sheen: [1.; 3],
            shift: 0.,
        }
    }
}
impl ArtStyle {
    pub fn valid(&self) -> bool {
        (self.bands == 0 || (2..=32).contains(&self.bands))
            && (0.0..=1.).contains(&self.softness)
            && (0.0..=16.).contains(&self.contour)
            && (0.0..=1.).contains(&self.wrap)
            && (0.0..=16.).contains(&self.highlight)
            && (0.0..=1.).contains(&self.anisotropy)
            && (-1.0..=1.).contains(&self.shift)
            && self.angle_deg.is_none_or(f32::is_finite)
            && self.ink.iter().chain(&self.sheen).all(|c| (0.0..=16.).contains(c))
    }
    pub fn uniforms(self) -> [[f32; 4]; 4] {
        let [r, g, b] = self.ink;
        let [x, y, z] = self.sheen;
        let angle = self.angle_deg.unwrap_or(if self.kind == Shading::Hair { 90. } else { 0. });
        [
            [self.kind as u8 as f32, self.bands as f32, self.softness, self.contour],
            [r, g, b, self.wrap],
            [self.highlight, self.anisotropy, angle.to_radians(), u8::from(self.flow_uv1) as f32],
            [x, y, z, self.shift],
        ]
    }
}
