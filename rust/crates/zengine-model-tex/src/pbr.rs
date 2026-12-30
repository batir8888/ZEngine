//! Material sampling shared by atlas packing and high-to-low transfers.
//! Convert colour texels before filtering. Scalar maps and tangent normals
//! never pass through an sRGB transfer function.

use std::collections::{BTreeMap, BTreeSet};

use image::RgbaImage;
use rayon::prelude::*;
use zengine_math::{Vec2, Vec3};

use crate::types::{EmbeddedTexture, MaterialSampleInputs, TextureSlot};
use crate::{ModelError, Result};

pub fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
pub fn srgb(c: f32) -> u8 {
    let v = if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1. / 2.4) - 0.055 };
    (v * 255.).round() as u8
}
pub fn byte(c: f32) -> u8 {
    (c * 255.).round() as u8
}

pub struct Sample {
    pub color: [f32; 4],
    pub emission: [f32; 3],
    pub normal: Vec3,
    pub roughness: f32,
    pub metallic: f32,
    pub occlusion: f32,
    pub height: f32,
}

pub struct Sources {
    materials: Vec<MaterialSampleInputs>,
    textures: BTreeMap<usize, RgbaImage>,
}

impl Sources {
    pub fn from_parts(
        materials: Vec<MaterialSampleInputs>,
        doc_textures: &[EmbeddedTexture],
        slots: impl IntoIterator<Item = u16>,
    ) -> Result<Self> {
        let mut needed = BTreeSet::new();
        for index in slots {
            let m = materials
                .get(index as usize)
                .ok_or_else(|| ModelError::invalid(format!("material {index} missing")))?;
            for slot in [
                &m.albedo_texture,
                &m.normal_texture,
                &m.emissive_texture,
                &m.occlusion_texture,
                &m.metallic_roughness_texture,
                &m.height_texture,
            ]
            .into_iter()
            .flatten()
            {
                let TextureSlot::Embedded(i) = slot else {
                    return Err(ModelError::invalid("embed external maps before sampling the material"));
                };
                if *i >= doc_textures.len() {
                    return Err(ModelError::not_found("missing embedded material map"));
                }
                needed.insert(*i);
            }
        }
        let ids: Vec<usize> = needed.into_iter().collect();
        let decoded: Result<Vec<(usize, RgbaImage)>> = ids
            .par_iter()
            .map(|&i| {
                let img =
                    image::load_from_memory(&doc_textures[i].png_bytes).map_err(|e| ModelError::io(e.to_string()))?;
                Ok((i, img.to_rgba8()))
            })
            .collect();
        let textures = decoded?.into_iter().collect();
        Ok(Self { materials, textures })
    }

    fn map(&self, slot: &Option<TextureSlot>, uv: Vec2, color: bool, default: [f32; 4]) -> [f32; 4] {
        let Some(TextureSlot::Embedded(index)) = slot else {
            return default;
        };
        let img = &self.textures[index];
        let (w, h) = (img.width(), img.height());
        let x = uv.x.rem_euclid(1.) * w as f32 - 0.5;
        let y = uv.y.rem_euclid(1.) * h as f32 - 0.5;
        let fetch = |x: i32, y: i32| {
            let p = img.get_pixel(x.rem_euclid(w as i32) as u32, y.rem_euclid(h as i32) as u32);
            std::array::from_fn::<_, 4, _>(|i| {
                let v = p[i] as f32 / 255.;
                if color && i < 3 { linear(v) } else { v }
            })
        };
        let (i, j) = (x.floor() as i32, y.floor() as i32);
        let (u, v) = (x - i as f32, y - j as f32);
        let (a, b, c, d) = (fetch(i, j), fetch(i + 1, j), fetch(i, j + 1), fetch(i + 1, j + 1));
        std::array::from_fn(|k| (a[k] * (1. - u) + b[k] * u) * (1. - v) + (c[k] * (1. - u) + d[k] * u) * v)
    }

    pub fn sample(&self, index: u16, uv: Vec2) -> Sample {
        let m = &self.materials[index as usize];
        let base = self.map(&m.albedo_texture, uv, true, [1.; 4]);
        let glow = self.map(&m.emissive_texture, uv, true, [1.; 4]);
        let normal = self.map(&m.normal_texture, uv, false, [0.5, 0.5, 1., 1.]);
        let pack = self.map(&m.metallic_roughness_texture, uv, false, [1.; 4]);
        Sample {
            color: std::array::from_fn(|i| m.base_color[i] * base[i]),
            emission: std::array::from_fn(|i| m.emissive[i] * glow[i]),
            normal: Vec3::new(
                (2. * normal[0] - 1.) * m.normal_scale,
                (2. * normal[1] - 1.) * m.normal_scale,
                2. * normal[2] - 1.,
            )
            .normalize(),
            roughness: m.roughness * pack[1],
            metallic: m.metallic * pack[2],
            occlusion: 1. + (self.map(&m.occlusion_texture, uv, false, [1.; 4])[0] - 1.) * m.occlusion_strength,
            height: self.map(&m.height_texture, uv, false, [0.5; 4])[0],
        }
    }
}
