//! Composite against immutable input for a stroke, so copy and filter brushes
//! cannot read their own output by accident, even across a UV seam.
use super::{Blend, Channel, Footprint, Layer, Paint, Stroke, Texel, Tool};
use crate::{BMesh, ModelError, Result, bmesh_bvh::TriBvh, screen::Projector, surface_tools::v};
use image::{Rgb, RgbImage};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

type Color = [f32; 3];
pub(super) struct Sample {
    pub x: u32,
    pub y: u32,
    pub texel: Texel,
    pub stencil: f32,
}
fn read(img: &RgbImage, x: u32, y: u32) -> Color {
    img.get_pixel(x, y).0.map(|x| x as f32 / 255.)
}
fn mix(a: Color, b: Color, f: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
}
fn blend(mode: Blend, base: Color, over: Color) -> Color {
    std::array::from_fn(|i| {
        let (d, s) = (base[i], over[i]);
        match mode {
            Blend::Normal => s,
            Blend::Multiply => d * s,
            Blend::Screen => 1. - (1. - d) * (1. - s),
            Blend::Overlay if d < 0.5 => 2. * d * s,
            Blend::Overlay => 1. - 2. * (1. - d) * (1. - s),
        }
    })
}
struct Context<'a> {
    mesh: &'a BMesh,
    channel: Channel,
    samples: &'a [Sample],
    camera: Option<&'a Projector>,
    target: Option<TriBvh>,
    surface: Option<TriBvh>,
    cache: Option<&'a super::CoverageCache>,
}
enum WorkBuf {
    /// Sample-indexed buffer (3 bytes per rasterized sample): avoids cloning full 4K images on local dabs.
    Sparse(Vec<[u8; 3]>),
    /// Full image buffer used when strokes read arbitrary/neighbor pixels (Clone, Smudge, Mix, Blur, Sharpen).
    Full(RgbImage),
}

impl WorkBuf {
    fn from_image(img: &RgbImage, samples: &[Sample], needs_full: bool) -> Self {
        if needs_full {
            Self::Full(img.clone())
        } else {
            Self::Sparse(samples.iter().map(|s| img.get_pixel(s.x, s.y).0).collect())
        }
    }

    fn clone_buf(&self) -> Self {
        match self {
            Self::Sparse(v) => Self::Sparse(v.clone()),
            Self::Full(img) => Self::Full(img.clone()),
        }
    }

    #[inline]
    fn read_sample(&self, idx: usize, x: u32, y: u32) -> Color {
        match self {
            Self::Sparse(v) => v[idx].map(|c| c as f32 / 255.),
            Self::Full(img) => read(img, x, y),
        }
    }

    #[inline]
    fn write_sample(&mut self, idx: usize, x: u32, y: u32, rgb: [u8; 3]) {
        match self {
            Self::Sparse(v) => v[idx] = rgb,
            Self::Full(img) => img.put_pixel(x, y, Rgb(rgb)),
        }
    }
}

fn layers_need_full_image(layers: &[Layer]) -> bool {
    layers.iter().any(|l| {
        l.strokes
            .iter()
            .any(|s| matches!(s.tool, Tool::Clone | Tool::Smudge | Tool::Mix | Tool::Blur | Tool::Sharpen | Tool::Heal))
            || layers_need_full_image(&l.layers)
    })
}

fn rgb_to_hsl(c: Color) -> Color {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - c[0]).abs() < 1e-6 {
        ((c[1] - c[2]) / d + if c[1] < c[2] { 6.0 } else { 0.0 }) / 6.0
    } else if (max - c[1]).abs() < 1e-6 {
        ((c[2] - c[0]) / d + 2.0) / 6.0
    } else {
        ((c[0] - c[1]) / d + 4.0) / 6.0
    };
    [h, s, l]
}

fn hsl_to_rgb(hsl: Color) -> Color {
    let (h, s, l) = (hsl[0].rem_euclid(1.0), hsl[1].clamp(0.0, 1.0), hsl[2].clamp(0.0, 1.0));
    if s < 1e-6 {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0)]
}

pub(super) fn apply(
    mesh: &BMesh,
    opts: &Paint,
    img: &mut RgbImage,
    camera: Option<&Projector>,
    samples: &[Sample],
    cache: Option<&super::CoverageCache>,
) -> Result<(usize, super::DirtyRect)> {
    let mut context = Context { mesh, channel: opts.channel, samples, camera, target: None, surface: None, cache };
    let needs_full = layers_need_full_image(&opts.layers);
    let mut working = WorkBuf::from_image(img, samples, needs_full);
    let coverage = context.stack(&opts.layers, &mut working, 0)?;
    let mut count = 0;
    let mut dirty = super::DirtyRect::empty();
    for (i, (s, a)) in samples.iter().zip(coverage).enumerate() {
        if a <= 0. {
            continue;
        }
        let rgb = mix(read(img, s.x, s.y), working.read_sample(i, s.x, s.y), s.stencil);
        img.put_pixel(s.x, s.y, Rgb(opts.channel.encode(rgb)));
        dirty.include(s.x, s.y);
        count += 1;
    }
    Ok((count, dirty))
}

impl Context<'_> {
    fn stack(&mut self, layers: &[Layer], image: &mut WorkBuf, depth: usize) -> Result<Vec<f32>> {
        if depth > 8 || layers.is_empty() {
            return Err(ModelError::invalid("use nonempty paint groups, at most eight deep"));
        }
        let mut coverage = vec![0.; self.samples.len()];
        let clips = layers.iter().filter_map(|l| l.clip.as_deref()).collect::<BTreeSet<_>>();
        let mut masks = BTreeMap::<&str, Vec<f32>>::new();
        if clips.len().saturating_mul(self.samples.len()) > 64_000_000 {
            return Err(ModelError::invalid("too many simultaneous paint masks for this size"));
        }
        for layer in layers {
            if layer.layers.is_empty() == layer.strokes.is_empty() || !(0.0..=1.).contains(&layer.opacity) {
                return Err(ModelError::invalid("each layer needs strokes or sublayers and opacity in 0..1"));
            }
            let mask = layer
                .mask_tag
                .as_ref()
                .map(|name| {
                    self.mesh
                        .face_tags
                        .get(name)
                        .ok_or_else(|| ModelError::selection(format!("unknown paint face tag '{name}'")))
                })
                .transpose()?;
            let clip = layer
                .clip
                .as_deref()
                .map(|name| {
                    masks
                        .get(name)
                        .ok_or_else(|| ModelError::selection(format!("unknown or forward clipping mask '{name}'")))
                })
                .transpose()?;
            let mut work = image.clone_buf();
            let mut layer_alpha = if !layer.layers.is_empty() {
                self.stack(&layer.layers, &mut work, depth + 1)?
            } else {
                let mut a = vec![0.; self.samples.len()];
                for stroke in &layer.strokes {
                    self.paint(stroke, image, &mut work, &mut a)?;
                }
                a
            };
            for (i, s) in self.samples.iter().enumerate() {
                let a = layer_alpha[i];
                let weight = if mask.is_some_and(|set| !set.contains(&s.texel.face)) {
                    0.
                } else {
                    layer.opacity * clip.map_or(1., |v| v[i])
                };
                layer_alpha[i] *= weight;
                if layer_alpha[i] <= 0. {
                    continue;
                }
                let base = image.read_sample(i, s.x, s.y);
                let result = work.read_sample(i, s.x, s.y);
                let pixel = if layer.blend == Blend::Normal {
                    mix(base, result, weight)
                } else {
                    // Remove the backdrop before applying a non-normal blend.
                    let source = std::array::from_fn(|c| ((result[c] - base[c] * (1. - a)) / a).clamp(0., 1.));
                    mix(base, blend(layer.blend, base, source), layer_alpha[i])
                };
                image.write_sample(i, s.x, s.y, pixel.map(|v| (v * 255.).round() as u8));
                coverage[i] += (1. - coverage[i]) * layer_alpha[i];
            }
            if clips.contains(layer.name.as_str())
                && (layer.name.is_empty() || masks.insert(&layer.name, layer_alpha).is_some())
            {
                return Err(ModelError::invalid("use distinct nonempty names for clipping masks"));
            }
        }
        Ok(coverage)
    }

    fn paint(&mut self, s: &Stroke, backdrop: &WorkBuf, work: &mut WorkBuf, alpha: &mut [f32]) -> Result<()> {
        if !(0.0..=1.).contains(&s.opacity) || !(0.0..=1.).contains(&s.pickup) || !(0.15..=16.).contains(&s.sigma) {
            return Err(ModelError::invalid("stroke opacity and pickup must be 0..1, filter sigma 0.15..16"));
        }
        if self.camera.is_some() {
            crate::screen::check_path(&s.path)?;
        }
        let path = crate::detail::stabilized(&s.path, s.stabilize)?;
        if let Some(brush) = &s.brush {
            brush.check()?;
        }
        s.alpha.validate()?;
        let local = super::CoverageCache::new();
        let stamps = self.cache.unwrap_or(&local);
        let footprint = if let Some(settings) = &s.stroke {
            if stamps.get().is_none() {
                let coverage = settings.coverage(
                    &path,
                    &s.alpha,
                    self.mesh,
                    &mut self.surface,
                    self.camera.is_some(),
                    self.samples,
                )?;
                let _ = stamps.set(coverage);
            }
            None
        } else {
            Some(Footprint::new(&path, self.mesh, &mut self.surface, true)?)
        };
        let first = v(path.points[0]);
        let dir = v(*path.points.last().unwrap()) - first;
        let mut start = [0.; 3];
        let mut stop = [0.; 3];
        if matches!(s.tool, Tool::Brush | Tool::Gradient | Tool::Mix) {
            start = s.target(self.channel)?;
        }
        if s.tool == Tool::Gradient {
            if dir.length() < 1e-8 {
                return Err(ModelError::invalid("a gradient needs distinct endpoints"));
            }
            let end = Stroke { color: s.end_color, value: s.end_value, normal: None, ..s.clone() };
            stop = end.target(self.channel)?;
        }
        let (source_pt, offset) = if matches!(s.tool, Tool::Clone | Tool::Heal) {
            let from = v(s.source.ok_or_else(|| ModelError::invalid("clone/heal requires a source point"))?);
            if !from.length().is_finite() || self.camera.is_some() && from.z != 0. {
                return Err(ModelError::invalid("invalid clone/heal source"));
            }
            (from, from - first)
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };
        let wear = s.wear.as_ref().map(|options| options.prepare(self.mesh)).transpose()?;
        if self.camera.is_some() && wear.is_some() {
            return Err(ModelError::invalid("use surface points for curvature wear"));
        }
        if let Some(d) = &s.decal {
            d.validate()?;
            if self.camera.is_none() {
                return Err(ModelError::invalid("decal requires a projection frame"));
            }
        }
        let wet = matches!(s.tool, Tool::Clone | Tool::Smudge | Tool::Mix | Tool::Heal);
        if wet && self.target.is_none() {
            let bvh = TriBvh::build(self.mesh);
            let material = self.samples.first().and_then(|s| self.mesh.face(s.texel.face)).map(|f| f.material);
            self.target =
                Some(TriBvh::from_tris(bvh.tris.into_iter().filter(|t| Some(t.material) == material).collect()));
        }
        let copy = wet.then(|| match work {
            WorkBuf::Full(img) => img.clone(),
            WorkBuf::Sparse(_) => unreachable!("wet tools always use WorkBuf::Full"),
        });
        let blur = matches!(s.tool, Tool::Blur | Tool::Sharpen | Tool::Heal).then(|| match work {
            WorkBuf::Full(img) => image::imageops::blur(img, s.sigma.max(2.0)),
            WorkBuf::Sparse(_) => unreachable!("filter tools always use WorkBuf::Full"),
        });
        for (i, sample) in self.samples.iter().enumerate() {
            let p = sample.texel.p;
            let mut w = match &footprint {
                Some(footprint) => footprint.texel(&sample.texel),
                None => stamps.get().unwrap().alpha[i],
            } * s.opacity;
            if w <= 0. {
                continue;
            }
            if footprint.is_some() && !matches!(s.alpha, crate::detail::Alpha::Preset(crate::detail::Preset::Solid)) {
                let d = (p - first) / path.radius;
                let axis = if self.camera.is_some() { -Vec3::FORWARD } else { sample.texel.n };
                let seed = if axis.x.abs() < 0.99 { Vec3::RIGHT } else { Vec3::UP };
                let u = (seed - axis * axis.dot(seed)).normalize();
                w *= s.alpha.sample(u.dot(d), axis.cross(u).dot(d));
            }
            if w <= 0. {
                continue;
            }
            if let Some(wear) = &wear {
                w *= wear.weight(sample.texel.face, p);
            }
            let mut pigment = None;
            if let Some(stamp) = &s.decal {
                let [r, g, b, a] = stamp.sample(p.x, p.y);
                w *= a;
                pigment = Some([r, g, b]);
            }
            if w <= 0. {
                continue;
            }
            let (x, y) = (sample.x, sample.y);
            let base = work.read_sample(i, x, y);
            if s.tool == Tool::Erase {
                let bg = backdrop.read_sample(i, x, y);
                let pixel = mix(base, bg, w);
                work.write_sample(i, x, y, pixel.map(|v| (v * 255.).round() as u8));
                alpha[i] *= (1. - w).clamp(0., 1.);
                continue;
            }
            let color = match s.tool {
                Tool::Brush => start,
                Tool::Gradient => mix(start, stop, ((p - first).dot(dir) / dir.dot(dir)).clamp(0., 1.)),
                Tool::Clone | Tool::Smudge | Tool::Mix | Tool::Heal => {
                    let at = if matches!(s.tool, Tool::Clone | Tool::Heal) {
                        if s.clone_aligned { p + offset } else { source_pt }
                    } else {
                        // Pick up pigment upstream from the nearest segment
                        // instead of smearing across the chord of a bent stroke.
                        let (mut closest, mut source) = (f32::INFINITY, first);
                        for pair in path.points.windows(2) {
                            let a = v(pair[0]);
                            let d = v(pair[1]) - a;
                            let t = ((p - a).dot(d) / d.dot(d).max(1e-12)).clamp(0., 1.);
                            let dist = (p - a - d * t).length();
                            if dist < closest {
                                closest = dist;
                                source = p - d * t * s.pickup;
                            }
                        }
                        source
                    };
                    let tree = self.target.as_ref().unwrap();
                    let uv = if let Some(camera) = self.camera {
                        camera.source_uv(tree, at)
                    } else {
                        tree.closest_point_within(at, path.radius).map(|h| h.uv)
                    };
                    let Some(uv) = uv else { continue };
                    let coord = |f: f32| {
                        let w = copy.as_ref().unwrap().width();
                        ((f * w as f32) as u32).min(w - 1)
                    };
                    let (sx, sy) = (coord(uv.x), coord(uv.y));
                    let color = read(copy.as_ref().unwrap(), sx, sy);
                    match s.tool {
                        Tool::Mix => mix(start, color, s.pickup),
                        Tool::Heal => {
                            // High-frequency detail from source + low-frequency tone from destination.
                            let b_img = blur.as_ref().unwrap();
                            let src_mean = read(b_img, sx, sy);
                            let dst_mean = read(b_img, x, y);
                            std::array::from_fn(|k| (dst_mean[k] + (color[k] - src_mean[k])).clamp(0., 1.))
                        }
                        _ => color,
                    }
                }
                Tool::Blur => read(blur.as_ref().unwrap(), x, y),
                Tool::Sharpen => mix(base, read(blur.as_ref().unwrap(), x, y), -1.),
                Tool::Invert => base.map(|v| 1. - v),
                Tool::Desaturate => [base[0] * 0.2126 + base[1] * 0.7152 + base[2] * 0.0722; 3],
                Tool::Restore => backdrop.read_sample(i, x, y),
                Tool::Dodge => {
                    let exp = s.value.unwrap_or(0.5).clamp(0., 1.);
                    base.map(|v| (v + (1. - v) * exp).clamp(0., 1.))
                }
                Tool::Burn => {
                    let exp = s.value.unwrap_or(0.5).clamp(0., 1.);
                    base.map(|v| (v * (1. - exp)).clamp(0., 1.))
                }
                Tool::HueSat => {
                    let mut hsl = rgb_to_hsl(base);
                    hsl[0] += s.hue_deg / 360.0;
                    hsl[1] = (hsl[1] * s.saturation).clamp(0., 1.);
                    hsl[2] = (hsl[2] + s.lightness).clamp(0., 1.);
                    hsl_to_rgb(hsl)
                }
                Tool::Erase => unreachable!(),
            };
            let color = if matches!(self.channel, Channel::Albedo | Channel::Emissive)
                && let Some(target) = s.stroke.as_ref().and_then(|p| p.dynamics.as_ref()).and_then(|d| d.color)
                && let Some(tint) = stamps.get().and_then(|c| c.tint.as_ref())
            {
                mix(color, target.map(|x| x as f32 / 255.), tint[i])
            } else {
                color
            };
            let pixel = mix(base, pigment.unwrap_or(color), w);
            work.write_sample(i, x, y, pixel.map(|v| (v * 255.).round() as u8));
            alpha[i] += (1. - alpha[i]) * w;
        }
        Ok(())
    }
}
