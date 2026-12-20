//! M-107: Brush constructor — combine masks, procedural grain/noise, palettes, sequential or weighted
//! tip selection, and PBR channel sets from JSON or generated C# scripts.

use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::document::{EmbeddedTexture, ModelDocument};
use crate::proc_tex::{ProcPattern, encode_rgba_png, eval_pattern, tileable_fbm};
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipShape {
    #[default]
    Circle,
    Square,
    Diamond,
    Bristle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipSelectionMode {
    #[default]
    Sequential,
    WeightedRandom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskBlendOp {
    #[default]
    Multiply,
    Add,
    Subtract,
    Max,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BrushTip {
    pub name: String,
    #[serde(default)]
    pub shape: TipShape,
    #[serde(default = "default_one")]
    pub weight: f32,
    #[serde(default = "default_hardness")]
    pub hardness: f32,
    #[serde(default = "default_one")]
    pub aspect: f32,
    #[serde(default)]
    pub angle_deg: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BrushMaskLayer {
    #[serde(default = "default_four")]
    pub frequency: u32,
    #[serde(default = "default_three")]
    pub octaves: u32,
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "default_one")]
    pub strength: f32,
    #[serde(default)]
    pub op: MaskBlendOp,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BrushPbrSet {
    #[serde(default = "default_half")]
    pub roughness: f32,
    #[serde(default)]
    pub metallic: f32,
    #[serde(default = "default_half")]
    pub height: f32,
    #[serde(default = "default_one")]
    pub normal_strength: f32,
}

impl Default for BrushPbrSet {
    fn default() -> Self {
        Self { roughness: 0.5, metallic: 0.0, height: 0.5, normal_strength: 1.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BrushBuilderSpec {
    pub name: String,
    #[serde(default = "default_size")]
    pub size_px: u32,
    pub tips: Vec<BrushTip>,
    #[serde(default)]
    pub tip_selection: TipSelectionMode,
    #[serde(default)]
    pub masks: Vec<BrushMaskLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grain: Option<ProcPattern>,
    #[serde(default = "default_half")]
    pub grain_strength: f32,
    #[serde(default)]
    pub palette: Vec<[f32; 3]>,
    #[serde(default)]
    pub pbr: BrushPbrSet,
    #[serde(default)]
    pub seed: u64,
}

fn default_one() -> f32 {
    1.0
}
fn default_half() -> f32 {
    0.5
}
fn default_hardness() -> f32 {
    0.75
}
fn default_three() -> u32 {
    3
}
fn default_four() -> u32 {
    4
}
fn default_size() -> u32 {
    64
}

#[derive(Clone, Debug)]
pub struct CompiledStamp {
    pub tip_index: usize,
    pub tip_name: String,
    pub color: [f32; 3],
    pub pbr: BrushPbrSet,
    pub mask: RgbaImage,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BuildBrushReport {
    pub texture_index: usize,
    pub tip_index: usize,
    pub size_px: u32,
}

fn hash_u64(x: u64) -> f32 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as f32 / 16_777_215.0
}

fn eval_tip_alpha(tip: &BrushTip, u: f32, v: f32) -> f32 {
    let rad = tip.angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let dx = (u - 0.5) * 2.0;
    let dy = (v - 0.5) * 2.0;
    let rx = dx * c - dy * s;
    let ry = (dx * s + dy * c) / tip.aspect.max(0.1);
    let dist = match tip.shape {
        TipShape::Circle => (rx * rx + ry * ry).sqrt(),
        TipShape::Square => rx.abs().max(ry.abs()),
        TipShape::Diamond => rx.abs() + ry.abs(),
        TipShape::Bristle => {
            let base = (rx * rx + ry * ry).sqrt();
            let strands = ((rx * 18.0).sin() * 0.5 + 0.5) * 0.35;
            base + strands * 0.4
        }
    };
    let hard = tip.hardness.clamp(0.0, 0.99);
    if dist >= 1.0 {
        0.0
    } else if dist <= hard {
        1.0
    } else {
        let t = (dist - hard) / (1.0 - hard);
        (1.0 - t * t).clamp(0.0, 1.0)
    }
}

/// Selects tip & palette color for `stamp_index` and rasterizes the combined alpha/PBR stamp.
pub fn compile_brush_stamp(spec: &BrushBuilderSpec, stamp_index: usize) -> Result<CompiledStamp> {
    if spec.tips.is_empty() {
        return Err(ModelError::invalid("brush builder requires at least one tip"));
    }
    let tip_index = match spec.tip_selection {
        TipSelectionMode::Sequential => stamp_index % spec.tips.len(),
        TipSelectionMode::WeightedRandom => {
            let total: f32 = spec.tips.iter().map(|t| t.weight.max(0.0)).sum();
            if total <= 1e-6 {
                stamp_index % spec.tips.len()
            } else {
                let target = hash_u64(spec.seed ^ (stamp_index as u64).wrapping_mul(1315423911)) * total;
                let mut acc = 0.0;
                let mut picked = spec.tips.len() - 1;
                for (i, t) in spec.tips.iter().enumerate() {
                    acc += t.weight.max(0.0);
                    if target <= acc {
                        picked = i;
                        break;
                    }
                }
                picked
            }
        }
    };
    let tip = &spec.tips[tip_index];
    let color = if spec.palette.is_empty() { [1.0, 1.0, 1.0] } else { spec.palette[stamp_index % spec.palette.len()] };

    let sz = spec.size_px.clamp(8, 512);
    let mut img = ImageBuffer::new(sz, sz);
    for y in 0..sz {
        let v = (y as f32 + 0.5) / sz as f32;
        for x in 0..sz {
            let u = (x as f32 + 0.5) / sz as f32;
            let mut a = eval_tip_alpha(tip, u, v);
            for m in &spec.masks {
                let n = tileable_fbm(u, v, m.frequency.max(1), m.octaves.clamp(1, 6), m.seed);
                let w = m.strength.clamp(0.0, 1.0);
                a = match m.op {
                    MaskBlendOp::Multiply => a * (1.0 - w + w * n),
                    MaskBlendOp::Add => (a + n * w).min(1.0),
                    MaskBlendOp::Subtract => (a - n * w).max(0.0),
                    MaskBlendOp::Max => a.max(n * w),
                };
            }
            if let Some(ref grain) = spec.grain {
                let (_, gh) = eval_pattern(grain, u, v, 1.0);
                let gw = spec.grain_strength.clamp(0.0, 1.0);
                a *= 1.0 - gw + gw * gh;
            }
            let alpha_u8 = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
            img.put_pixel(
                x,
                y,
                Rgba([
                    (color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    alpha_u8,
                ]),
            );
        }
    }

    Ok(CompiledStamp { tip_index, tip_name: tip.name.clone(), color, pbr: spec.pbr.clone(), mask: img })
}

/// Generates a C# brush generator class for ZEngine's C# scripting API from a `BrushBuilderSpec`.
pub fn generate_csharp_brush(spec: &BrushBuilderSpec) -> String {
    let class_name: String = spec.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let class_name = if class_name.is_empty() { "GeneratedBrush".to_owned() } else { class_name };
    let json_literal = serde_json::to_string(spec).unwrap_or_default().replace('"', "\"\"");
    format!(
        "// Auto-generated by ZEngine Brush Builder (M-107)\n\
         using ZEngine;\n\n\
         public static class {class_name}Preset\n\
         {{\n\
         \tpublic const string Name = \"{name}\";\n\
         \tpublic const int SizePx = {size};\n\
         \tpublic const float Roughness = {rough:.3}f;\n\
         \tpublic const float Metallic = {metal:.3}f;\n\
         \tpublic static string ToRecipeJson() => @\"{json}\";\n\
         }}\n",
        name = spec.name,
        size = spec.size_px,
        rough = spec.pbr.roughness,
        metal = spec.pbr.metallic,
        json = json_literal,
    )
}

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
