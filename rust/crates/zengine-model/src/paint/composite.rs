//! Composite against immutable input for a stroke, so copy and filter brushes
//! cannot read their own output by accident, even across a UV seam.
use super::{Blend, Channel, Footprint, Layer, Paint, Stroke, Texel, Tool};
use crate::{BMesh, ModelError, Result, bmesh_bvh::TriBvh, screen::Projector, surface_tools::v};
use image::{Rgb, RgbImage, RgbaImage};
use std::collections::{BTreeMap, BTreeSet};
use zengine_core::FastMap;
use zengine_math::Vec3;

type Color = [f32; 3];
pub(super) struct Sample {
    pub x: u32,
    pub y: u32,
    pub texel: Texel,
    pub stencil: f32,
}

#[derive(Clone, Copy)]
enum ImageView<'a> {
    Rgb(&'a RgbImage),
    RgbChannel(&'a RgbImage, usize),
    RgbaAlpha(&'a RgbaImage),
}

impl ImageView<'_> {
    #[inline]
    fn width(&self) -> u32 {
        match self {
            Self::Rgb(im) | Self::RgbChannel(im, _) => im.width(),
            Self::RgbaAlpha(im) => im.width(),
        }
    }

    #[inline]
    fn height(&self) -> u32 {
        match self {
            Self::Rgb(im) | Self::RgbChannel(im, _) => im.height(),
            Self::RgbaAlpha(im) => im.height(),
        }
    }

    #[inline]
    fn get_rgb(&self, x: u32, y: u32) -> [u8; 3] {
        match self {
            Self::Rgb(im) => im.get_pixel(x, y).0,
            Self::RgbChannel(im, ch) => [im.get_pixel(x, y).0[*ch]; 3],
            Self::RgbaAlpha(im) => [im.get_pixel(x, y).0[3]; 3],
        }
    }
}

/// Fast `(x, y) -> sample_idx` overlay lookup so wet and filter tools can read prior stroke pixels
/// without ever cloning a full 4K `RgbImage`.
enum SampleLookup {
    Sparse(FastMap<(u32, u32), usize>),
    Dense { w: u32, idx: Vec<u32> },
}

impl SampleLookup {
    fn build(samples: &[Sample], w: u32, h: u32) -> Self {
        let total = (w as usize).saturating_mul(h as usize);
        if total > 0 && samples.len() * 4 >= total {
            let mut idx = vec![u32::MAX; total];
            for (i, s) in samples.iter().enumerate() {
                idx[(s.y * w + s.x) as usize] = i as u32;
            }
            Self::Dense { w, idx }
        } else {
            let mut map = FastMap::with_capacity_and_hasher(samples.len(), Default::default());
            for (i, s) in samples.iter().enumerate() {
                map.insert((s.x, s.y), i);
            }
            Self::Sparse(map)
        }
    }

    #[inline]
    fn get(&self, x: u32, y: u32) -> Option<usize> {
        match self {
            Self::Sparse(map) => map.get(&(x, y)).copied(),
            Self::Dense { w, idx } => {
                let v = idx[(y * *w + x) as usize];
                (v != u32::MAX).then_some(v as usize)
            }
        }
    }
}

struct BlurCrop {
    x0: u32,
    y0: u32,
    img: RgbImage,
}

impl BlurCrop {
    #[inline]
    fn read(&self, x: u32, y: u32) -> Color {
        self.img.get_pixel(x - self.x0, y - self.y0).0.map(|c| c as f32 / 255.)
    }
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
    base: ImageView<'a>,
    camera: Option<&'a Projector>,
    target: Option<TriBvh>,
    surface: Option<TriBvh>,
    lookup: Option<SampleLookup>,
    cache: Option<&'a super::CoverageCache>,
}

/// Sample-indexed working buffer (3 bytes per rasterized sample): avoids cloning 4K images across
/// all tools, including Blur, Sharpen, Clone, Smudge, Mix, and Heal.
#[derive(Clone)]
struct WorkBuf(Vec<[u8; 3]>);

impl WorkBuf {
    fn from_view(view: ImageView<'_>, samples: &[Sample]) -> Self {
        Self(samples.iter().map(|s| view.get_rgb(s.x, s.y)).collect())
    }

    #[inline]
    fn read_sample(&self, idx: usize) -> Color {
        self.0[idx].map(|c| c as f32 / 255.)
    }

    #[inline]
    fn write_sample(&mut self, idx: usize, rgb: [u8; 3]) {
        self.0[idx] = rgb;
    }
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
    let (working, coverage) = {
        let view = ImageView::Rgb(img);
        let mut context = Context {
            mesh,
            channel: opts.channel,
            samples,
            base: view,
            camera,
            target: None,
            surface: None,
            lookup: None,
            cache,
        };
        let mut working = WorkBuf::from_view(view, samples);
        let coverage = context.stack(&opts.layers, &mut working, 0)?;
        (working, coverage)
    };
    let mut count = 0;
    let mut dirty = super::DirtyRect::empty();
    for (i, (s, a)) in samples.iter().zip(coverage).enumerate() {
        if a <= 0. {
            continue;
        }
        let base_c = img.get_pixel(s.x, s.y).0.map(|x| x as f32 / 255.);
        let rgb = mix(base_c, working.read_sample(i), s.stencil);
        img.put_pixel(s.x, s.y, Rgb(opts.channel.encode(rgb)));
        dirty.include(s.x, s.y);
        count += 1;
    }
    Ok((count, dirty))
}

/// Applies `opts` strictly onto a single byte channel (`channel_idx` = 1 for Roughness, 2 for Metallic)
/// of a packed ORM `RgbImage` without cloning or scanning the full image.
pub(super) fn apply_single_channel(
    mesh: &BMesh,
    opts: &Paint,
    img: &mut RgbImage,
    channel_idx: usize,
    camera: Option<&Projector>,
    samples: &[Sample],
    cache: Option<&super::CoverageCache>,
) -> Result<(usize, super::DirtyRect)> {
    let (working, coverage) = {
        let view = ImageView::RgbChannel(img, channel_idx);
        let mut context = Context {
            mesh,
            channel: opts.channel,
            samples,
            base: view,
            camera,
            target: None,
            surface: None,
            lookup: None,
            cache,
        };
        let mut working = WorkBuf::from_view(view, samples);
        let coverage = context.stack(&opts.layers, &mut working, 0)?;
        (working, coverage)
    };
    let mut count = 0;
    let mut dirty = super::DirtyRect::empty();
    for (i, (s, a)) in samples.iter().zip(coverage).enumerate() {
        if a <= 0. {
            continue;
        }
        let p = img.get_pixel_mut(s.x, s.y);
        let base_v = p.0[channel_idx] as f32 / 255.;
        let rgb = mix([base_v; 3], working.read_sample(i), s.stencil);
        p.0[channel_idx] = opts.channel.encode(rgb)[0];
        dirty.include(s.x, s.y);
        count += 1;
    }
    Ok((count, dirty))
}

/// Applies `opts` directly onto the alpha byte (`rgba[3]`) of an `RgbaImage` without allocating a
/// full-resolution temporary RGB copy.
pub(super) fn apply_alpha(
    mesh: &BMesh,
    opts: &Paint,
    rgba: &mut RgbaImage,
    camera: Option<&Projector>,
    samples: &[Sample],
    cache: Option<&super::CoverageCache>,
) -> Result<(usize, super::DirtyRect)> {
    let (working, coverage) = {
        let view = ImageView::RgbaAlpha(rgba);
        let mut context = Context {
            mesh,
            channel: opts.channel,
            samples,
            base: view,
            camera,
            target: None,
            surface: None,
            lookup: None,
            cache,
        };
        let mut working = WorkBuf::from_view(view, samples);
        let coverage = context.stack(&opts.layers, &mut working, 0)?;
        (working, coverage)
    };
    let mut count = 0;
    let mut dirty = super::DirtyRect::empty();
    for (i, (s, a)) in samples.iter().zip(coverage).enumerate() {
        if a <= 0. {
            continue;
        }
        let p = rgba.get_pixel_mut(s.x, s.y);
        let base_v = p.0[3] as f32 / 255.;
        let rgb = mix([base_v; 3], working.read_sample(i), s.stencil);
        p.0[3] = opts.channel.encode(rgb)[0];
        dirty.include(s.x, s.y);
        count += 1;
    }
    Ok((count, dirty))
}

impl Context<'_> {
    fn ensure_lookup(&mut self) {
        if self.lookup.is_none() {
            self.lookup = Some(SampleLookup::build(self.samples, self.base.width(), self.base.height()));
        }
    }

    #[inline]
    fn read_work_at(&self, work: &WorkBuf, x: u32, y: u32) -> [u8; 3] {
        match self.lookup.as_ref().and_then(|l| l.get(x, y)) {
            Some(idx) => work.0[idx],
            None => self.base.get_rgb(x, y),
        }
    }

    #[inline]
    fn read_work_color(&self, work: &WorkBuf, x: u32, y: u32) -> Color {
        self.read_work_at(work, x, y).map(|c| c as f32 / 255.)
    }

    /// Blurs strictly the padded `[min_x..=max_x, min_y..=max_y]` sub-rectangle instead of the
    /// full 4K texture.
    fn build_blur_crop(&self, work: &WorkBuf, min_x: u32, min_y: u32, max_x: u32, max_y: u32, sigma: f32) -> BlurCrop {
        let w = self.base.width();
        let h = self.base.height();
        let pad = (sigma * 3.0).ceil() as u32 + 4;
        let x0 = min_x.saturating_sub(pad);
        let y0 = min_y.saturating_sub(pad);
        let x1 = (max_x.saturating_add(pad) + 1).min(w);
        let y1 = (max_y.saturating_add(pad) + 1).min(h);
        let cw = (x1 - x0).max(1);
        let ch = (y1 - y0).max(1);
        let mut crop = RgbImage::new(cw, ch);
        for sy in 0..ch {
            let py = y0 + sy;
            for sx in 0..cw {
                let px = x0 + sx;
                crop.put_pixel(sx, sy, Rgb(self.read_work_at(work, px, py)));
            }
        }
        BlurCrop { x0, y0, img: image::imageops::blur(&crop, sigma) }
    }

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
            let mut work = image.clone();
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
                let base = image.read_sample(i);
                let result = work.read_sample(i);
                let pixel = if layer.blend == Blend::Normal {
                    mix(base, result, weight)
                } else {
                    // Remove the backdrop before applying a non-normal blend.
                    let source = std::array::from_fn(|c| ((result[c] - base[c] * (1. - a)) / a).clamp(0., 1.));
                    mix(base, blend(layer.blend, base, source), layer_alpha[i])
                };
                image.write_sample(i, pixel.map(|v| (v * 255.).round() as u8));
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
        let needs_blur = matches!(s.tool, Tool::Blur | Tool::Sharpen | Tool::Heal);
        if wet && self.target.is_none() {
            let bvh = TriBvh::build(self.mesh);
            let material = self.samples.first().and_then(|s| self.mesh.face(s.texel.face)).map(|f| f.material);
            self.target =
                Some(TriBvh::from_tris(bvh.tris.into_iter().filter(|t| Some(t.material) == material).collect()));
        }
        if wet || needs_blur {
            self.ensure_lookup();
        }

        // For Blur/Sharpen, compute a tight padded blur crop strictly around active samples.
        // For Heal, pre-resolve source coords so both destination and source regions are cropped tightly.
        let img_w = self.base.width();
        let sigma_eff = s.sigma.max(2.0);
        let dst_blur: Option<BlurCrop> = if matches!(s.tool, Tool::Blur | Tool::Sharpen) && !self.samples.is_empty() {
            let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
            for sample in self.samples {
                x0 = x0.min(sample.x);
                y0 = y0.min(sample.y);
                x1 = x1.max(sample.x);
                y1 = y1.max(sample.y);
            }
            Some(self.build_blur_crop(work, x0, y0, x1, y1, sigma_eff))
        } else {
            None
        };

        // Pre-resolve Heal source UVs so we only blur the small destination and source patches.
        let mut heal_src_uv: Vec<Option<(u32, u32)>> = Vec::new();
        let mut heal_dst_blur: Option<BlurCrop> = None;
        let mut heal_src_blur: Option<BlurCrop> = None;
        if s.tool == Tool::Heal && !self.samples.is_empty() {
            let tree = self.target.as_ref().unwrap();
            let coord = |f: f32| ((f * img_w as f32) as u32).min(img_w - 1);
            let (mut dx0, mut dy0, mut dx1, mut dy1) = (u32::MAX, u32::MAX, 0u32, 0u32);
            let (mut sx0, mut sy0, mut sx1, mut sy1) = (u32::MAX, u32::MAX, 0u32, 0u32);
            heal_src_uv.resize(self.samples.len(), None);
            for (i, sample) in self.samples.iter().enumerate() {
                let w = match &footprint {
                    Some(fp) => fp.texel(&sample.texel),
                    None => stamps.get().unwrap().alpha[i],
                } * s.opacity;
                if w <= 0. {
                    continue;
                }
                let at = if s.clone_aligned { sample.texel.p + offset } else { source_pt };
                let uv = if let Some(camera) = self.camera {
                    camera.source_uv(tree, at)
                } else {
                    tree.closest_point_within(at, path.radius).map(|h| h.uv)
                };
                if let Some(uv) = uv {
                    let (sx, sy) = (coord(uv.x), coord(uv.y));
                    heal_src_uv[i] = Some((sx, sy));
                    dx0 = dx0.min(sample.x);
                    dy0 = dy0.min(sample.y);
                    dx1 = dx1.max(sample.x);
                    dy1 = dy1.max(sample.y);
                    sx0 = sx0.min(sx);
                    sy0 = sy0.min(sy);
                    sx1 = sx1.max(sx);
                    sy1 = sy1.max(sy);
                }
            }
            if dx0 <= dx1 {
                heal_dst_blur = Some(self.build_blur_crop(work, dx0, dy0, dx1, dy1, sigma_eff));
                heal_src_blur = Some(self.build_blur_crop(work, sx0, sy0, sx1, sy1, sigma_eff));
            }
        }

        // Buffer writes for wet strokes so `work` stays strictly immutable while reading `(sx, sy)`
        // without cloning a full 4K image.
        let mut pending: Vec<(usize, [u8; 3], f32)> = Vec::new();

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
            let base = work.read_sample(i);
            if s.tool == Tool::Erase {
                let bg = backdrop.read_sample(i);
                let pixel = mix(base, bg, w);
                work.write_sample(i, pixel.map(|v| (v * 255.).round() as u8));
                alpha[i] *= (1. - w).clamp(0., 1.);
                continue;
            }
            let color = match s.tool {
                Tool::Brush => start,
                Tool::Gradient => mix(start, stop, ((p - first).dot(dir) / dir.dot(dir)).clamp(0., 1.)),
                Tool::Clone | Tool::Smudge | Tool::Mix | Tool::Heal => {
                    let (sx, sy) = if s.tool == Tool::Heal {
                        let Some(pair) = heal_src_uv[i] else { continue };
                        pair
                    } else {
                        let at = if s.tool == Tool::Clone {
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
                        let coord = |f: f32| ((f * img_w as f32) as u32).min(img_w - 1);
                        (coord(uv.x), coord(uv.y))
                    };
                    let color = self.read_work_color(work, sx, sy);
                    match s.tool {
                        Tool::Mix => mix(start, color, s.pickup),
                        Tool::Heal => {
                            // High-frequency detail from source + low-frequency tone from destination.
                            let src_mean = heal_src_blur.as_ref().unwrap().read(sx, sy);
                            let dst_mean = heal_dst_blur.as_ref().unwrap().read(x, y);
                            std::array::from_fn(|k| (dst_mean[k] + (color[k] - src_mean[k])).clamp(0., 1.))
                        }
                        _ => color,
                    }
                }
                Tool::Blur => dst_blur.as_ref().unwrap().read(x, y),
                Tool::Sharpen => mix(base, dst_blur.as_ref().unwrap().read(x, y), -1.),
                Tool::Invert => base.map(|v| 1. - v),
                Tool::Desaturate => [base[0] * 0.2126 + base[1] * 0.7152 + base[2] * 0.0722; 3],
                Tool::Restore => backdrop.read_sample(i),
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
            let pixel = mix(base, pigment.unwrap_or(color), w).map(|v| (v * 255.).round() as u8);
            if wet {
                pending.push((i, pixel, w));
            } else {
                work.write_sample(i, pixel);
                alpha[i] += (1. - alpha[i]) * w;
            }
        }
        for (i, pixel, w) in pending {
            work.write_sample(i, pixel);
            alpha[i] += (1. - alpha[i]) * w;
        }
        Ok(())
    }
}
