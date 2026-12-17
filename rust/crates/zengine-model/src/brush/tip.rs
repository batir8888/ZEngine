use super::{checksum, read};
use crate::{ModelError, Result, detail::Alpha};
use image::{DynamicImage, GenericImageView, GrayImage, ImageFormat, ImageReader, Luma};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Cursor, path::Path};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Tip {
    Embedded(Alpha),
    Map {
        source: String,
        #[serde(flatten)]
        convert: Convert,
    },
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Component {
    #[default]
    Auto,
    Alpha,
    Luminance,
    Red,
    Green,
    Blue,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Convert {
    pub channel: Component,
    pub rect: Option<[u32; 4]>,
    pub trim: bool,
    pub levels: Option<[u8; 2]>,
    pub threshold: Option<u8>,
    pub invert: bool,
    pub center: Option<[f32; 2]>,
}

pub(super) fn png(bytes: &[u8]) -> Result<DynamicImage> {
    let reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let dimensions = reader.into_dimensions().map_err(|e| ModelError::invalid(format!("brush PNG: {e}")))?;
    if dimensions.0 > 8192 || dimensions.1 > 8192 {
        return Err(ModelError::invalid("maximum brush input size is 8192x8192"));
    }
    image::load_from_memory_with_format(bytes, ImageFormat::Png)
        .map_err(|e| ModelError::invalid(format!("brush PNG: {e}")))
}

pub(super) fn grid(alpha: &Alpha) -> Result<GrayImage> {
    alpha.validate()?;
    match alpha {
        Alpha::Texture(rows) => {
            Ok(GrayImage::from_fn(rows[0].len() as u32, rows.len() as u32, |x, y| Luma([rows[y as usize][x as usize]])))
        }
        Alpha::Preset(_) => Ok(GrayImage::from_fn(128, 128, |x, y| {
            let v = alpha.sample((x as f32 + 0.5) / 64. - 1., 1. - (y as f32 + 0.5) / 64.);
            Luma([(v * 255.).round() as u8])
        })),
    }
}

pub(super) fn mask(img: &GrayImage) -> Alpha {
    Alpha::Texture(img.rows().map(|row| row.map(|p| p[0]).collect()).collect())
}

impl Tip {
    pub(super) fn load(&self, root: &Path, deps: &mut BTreeMap<String, String>) -> Result<Alpha> {
        match self {
            Self::Embedded(alpha) => {
                alpha.validate()?;
                Ok(alpha.clone())
            }
            Self::Map { source, convert } => {
                let bytes = read(root, source)?;
                deps.insert(source.clone(), checksum(&bytes));
                convert.process(&png(&bytes)?)
            }
        }
    }
}

impl Convert {
    pub(super) fn process(&self, src: &DynamicImage) -> Result<Alpha> {
        let [left, top, w, h] = self.rect.unwrap_or([0, 0, src.width(), src.height()]);
        if w == 0
            || h == 0
            || left.checked_add(w).is_none_or(|x| x > src.width())
            || top.checked_add(h).is_none_or(|y| y > src.height())
        {
            return Err(ModelError::invalid("brush rect must lie inside the source image"));
        }
        let [lo, hi] = self.levels.unwrap_or([0, 255]);
        if lo >= hi {
            return Err(ModelError::invalid("brush levels need low < high"));
        }
        let alpha = src.color().has_alpha();
        if self.channel == Component::Alpha && !alpha {
            return Err(ModelError::invalid("source image has no alpha channel"));
        }
        let mut img = GrayImage::from_fn(w, h, |x, y| {
            let [r, g, b, a] = src.get_pixel(left + x, top + y).0;
            let sample = match self.channel {
                Component::Auto if alpha => a,
                Component::Alpha => a,
                Component::Auto | Component::Luminance => {
                    ((54 * r as u32 + 183 * g as u32 + 19 * b as u32 + 128) / 256) as u8
                }
                Component::Red => r,
                Component::Green => g,
                Component::Blue => b,
            };
            let mut value = (sample.saturating_sub(lo) as f32 * 255. / (hi - lo) as f32).round() as u8;
            if self.invert {
                value = 255 - value;
            }
            if let Some(t) = self.threshold {
                value = if value >= t { 255 } else { 0 };
            }
            Luma([value])
        });
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (x, y, p) in img.enumerate_pixels() {
            if p[0] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        if x1 == 0 {
            return Err(ModelError::invalid("empty brush tip after processing"));
        }
        if self.trim {
            img = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
        }
        if let Some([x, y]) = self.center {
            if !(0.0..=1.).contains(&x) || !(0.0..=1.).contains(&y) {
                return Err(ModelError::invalid("use brush center in 0..1"));
            }
            let dx = ((x - 0.5) * (img.width() - 1) as f32).round() as i64;
            let dy = ((y - 0.5) * (img.height() - 1) as f32).round() as i64;
            let mut shifted = GrayImage::new(img.width(), img.height());
            image::imageops::replace(&mut shifted, &img, -dx, -dy);
            img = shifted;
        }
        if img.width() > 2048 || img.height() > 2048 || !img.as_raw().iter().any(|&v| v > 0) {
            return Err(ModelError::invalid("use a nonempty brush mask up to 2048x2048"));
        }
        Ok(mask(&img))
    }
}
