//! Raster comparison in a fixed frame. Retain the nearest contour pixel in
//! each direction so the same correspondences drive fitting and diagnostics.
use super::{InputView, PixelLength, Request};
use crate::{
    ModelDocument, ModelError, Result, VertId, calibration::FixedView, reference, render_sheet::Camera, screen::Frame,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use zengine_math::{Vec2, Vec3};

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Source {
    Path(String),
    Detailed {
        source: String,
        #[serde(default)]
        color: Option<[u8; 3]>,
        #[serde(default)]
        tolerance: Option<u8>,
        #[serde(default)]
        alpha: Option<bool>,
        #[serde(default)]
        threshold: Option<u8>,
        #[serde(default)]
        crop: Option<[u32; 4]>,
        #[serde(default)]
        invert: bool,
    },
}

impl Source {
    pub(super) fn path(&self) -> &str {
        match self {
            Self::Path(key) => key,
            Self::Detailed { source, .. } => source,
        }
    }
    fn load(&self, root: &Path, n: u32) -> Result<Vec<bool>> {
        let (source, color, tolerance, alpha, threshold, crop, invert) = match self {
            Self::Path(key) => (key, None, 0, None, 128, None, false),
            Self::Detailed { source, color, tolerance, alpha, threshold, crop, invert } => {
                (source, *color, tolerance.unwrap_or(0), *alpha, threshold.unwrap_or(128), *crop, *invert)
            }
        };
        let open = || {
            image::ImageReader::open(root.join(source))
                .and_then(|r| r.with_guessed_format())
                .map_err(|e| ModelError::not_found(format!("reference '{source}': {e}")))
        };
        let (w, h) =
            open()?.into_dimensions().map_err(|e| ModelError::invalid(format!("reference '{source}': {e}")))?;
        if w as u64 * h as u64 > 32_000_000 {
            return Err(ModelError::invalid("reference exceeds 32M pixels"));
        }
        let [left, top, width, height] = crop.unwrap_or([0, 0, w, h]);
        if width == 0 || height == 0 || width > w.saturating_sub(left) || height > h.saturating_sub(top) {
            return Err(ModelError::invalid("invalid reference mask crop"));
        }
        let image = open()?.decode().map_err(|e| ModelError::invalid(format!("reference '{source}': {e}")))?;
        let img = image.crop_imm(left, top, width, height).to_rgba8();
        let use_alpha = alpha.unwrap_or_else(|| img.pixels().any(|p| p[3] != 255));
        let resized = image::imageops::resize(&img, n, n, image::imageops::FilterType::Nearest);
        Ok(resized
            .pixels()
            .map(|p| {
                let inside = if let Some(rgb) = color {
                    p[3] >= threshold && (0..3).all(|c| p[c].abs_diff(rgb[c]) <= tolerance)
                } else if use_alpha {
                    p[3] >= threshold
                } else {
                    let [r, g, b, _] = p.0;
                    (54 * r as u32 + 183 * g as u32 + 19 * b as u32 + 128) / 256 >= threshold as u32
                };
                inside != invert
            })
            .collect())
    }
}

struct Boundary {
    pixels: Vec<usize>,
    nearest: Vec<u32>,
}

impl Boundary {
    fn new(bits: &[bool], ignored: &[bool], size: usize) -> Result<Self> {
        let mut edge = reference::outline(bits, size);
        for (i, p) in edge.iter_mut().enumerate() {
            // The edge of an occlusion mask supplies no shape evidence.
            if *p
                && (ignored[i]
                    || i >= size && ignored[i - size]
                    || i + size < bits.len() && ignored[i + size]
                    || i % size != 0 && ignored[i - 1]
                    || i % size + 1 < size && ignored[i + 1])
            {
                *p = false;
            }
        }
        let pixels: Vec<_> = edge.iter().enumerate().filter_map(|(i, &on)| on.then_some(i)).collect();
        if pixels.is_empty() {
            return Err(ModelError::selection("no reliable outline in mask or rendered part"));
        }
        if pixels.len() > size * 128 {
            return Err(ModelError::invalid("noisy mask, simplify the contour before fitting"));
        }
        let nearest = reference::nearest(&edge, size);
        Ok(Self { pixels, nearest })
    }
}

struct Silhouette {
    bits: Vec<bool>,
    edge: Boundary,
}

pub(super) struct Landmark {
    pub vertex: VertId,
    pub target: Vec2,
    pub weight: f32,
}

pub(super) struct View {
    pub cam: Camera,
    pub size: u32,
    pub weight: f32,
    pub marks: Vec<Landmark>,
    pub ignored: Vec<bool>,
    silhouette: Option<Silhouette>,
}

pub(super) struct Match {
    pub pixel: Vec2,
    pub shift: Vec2,
    pub weight: f32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Contact {
    pub vertices: [VertId; 3],
    pub bary: [f32; 3],
}
pub(super) struct Observation {
    pub loss: f32,
    pub report: Value,
    pub bitmap: Vec<bool>,
    pub contour: Vec<Match>,
    pub contacts: Vec<Contact>,
    pub visible: Vec<bool>,
    pub landmarks: Vec<Match>,
}

fn xy(i: usize, size: usize) -> Vec2 {
    Vec2::new((i % size) as f32 + 0.5, (i / size) as f32 + 0.5)
}

impl View {
    pub fn new(
        request: &Request,
        doc: &ModelDocument,
        part: &str,
        input: &InputView,
        root: &Path,
        ids: &[VertId],
    ) -> Result<Self> {
        let size = request.tile_size;
        if input.landmarks.is_empty() && input.mask.is_none() || !(1e-6..=1e6).contains(&input.weight) {
            return Err(ModelError::invalid("each fit view requires a mask or landmarks and a positive weight"));
        }
        let frame = Frame {
            view: input.view.clone(),
            tile_size: size,
            focus: request.focus,
            through: true,
            lasso: Vec::new(),
            stencil: None,
        };
        let cam = frame.prepare(doc, part)?.cam;
        let ignored = match &input.ignore {
            Some(mask) => mask.load(root, size)?,
            None => vec![false; (size * size) as usize],
        };
        let silhouette = if let Some(mask) = &input.mask {
            let bits = mask.load(root, size)?;
            let edge = Boundary::new(&bits, &ignored, size as usize)?;
            Some(Silhouette { bits, edge })
        } else {
            None
        };
        if input.landmarks.len() > 8192 {
            return Err(ModelError::invalid("at most 8192 landmarks per fit view"));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut marks = Vec::new();
        for mark in &input.landmarks {
            let &vertex = ids.get(mark.vertex).ok_or_else(|| ModelError::selection("missing fit landmark vertex"))?;
            if !seen.insert(vertex) {
                return Err(ModelError::invalid("duplicate landmark vertex in a fit view"));
            }
            if !(1e-6..=1e6).contains(&mark.weight) || mark.target.iter().any(|&v| !(0.0..size as f32).contains(&v)) {
                return Err(ModelError::invalid("landmark needs a positive weight and a pixel inside the frame"));
            }
            let target = Vec2::new(mark.target[0], mark.target[1]);
            if ignored[target.y as usize * size as usize + target.x as usize] {
                return Err(ModelError::invalid("landmark target inside an ignored region"));
            }
            marks.push(Landmark { vertex, target, weight: mark.weight });
        }
        Ok(Self { cam, size, weight: input.weight, marks, ignored, silhouette })
    }

    pub fn target(&self, i: usize) -> Option<bool> {
        self.silhouette.as_ref().map(|target| target.bits[i])
    }

    pub fn project(&self, world: Vec3) -> Result<Vec2> {
        self.cam
            .project(world, self.size as f32)
            .map(|[x, y, _]| Vec2::new(x, y))
            .ok_or_else(|| ModelError::selection("fit landmark behind the camera"))
    }

    pub fn compare(&self, mesh: &crate::BMesh, triangles: &[[VertId; 3]]) -> Result<Observation> {
        let n = self.size as usize;
        let mut depth = vec![f32::INFINITY; n * n];
        let mut samples = vec![Contact::default(); n * n];
        for &vertices in triangles {
            self.cam.rasterize(vertices.map(|v| mesh.pos(v)), self.size, &mut depth, |i, bary| {
                samples[i] = Contact { vertices, bary };
            });
        }
        let mut visible = vec![false; mesh.vert_slots()];
        for (i, sample) in samples.iter().enumerate() {
            if self.ignored[i] || !depth[i].is_finite() {
                continue;
            }
            for (id, w) in sample.vertices.into_iter().zip(sample.bary) {
                if w > 0.01 {
                    visible[id.0 as usize] = true;
                }
            }
        }
        let mut contacts = Vec::new();
        let bitmap = depth.iter().map(|z| z.is_finite()).collect::<Vec<_>>();
        let mut contour = Vec::new();
        let mut landmarks = Vec::new();
        let mut report = json!({"view":FixedView::from_camera(&self.cam),"ignored_pixels":self.ignored.iter().filter(|&&b|b).count()});
        let mut loss = 0.;
        if let Some(target) = &self.silhouette {
            let mut common = 0;
            let mut extra = 0;
            let mut missing = 0;
            for (i, &covered) in bitmap.iter().enumerate() {
                if self.ignored[i] {
                    continue;
                }
                match (covered, target.bits[i]) {
                    (true, true) => common += 1,
                    (true, false) => extra += 1,
                    (false, true) => missing += 1,
                    _ => {}
                }
            }
            let model = Boundary::new(&bitmap, &self.ignored, n)?;
            let iou = common as f32 / (common + extra + missing).max(1) as f32;
            for (a, b, reversed) in [(&model, &target.edge, false), (&target.edge, &model, true)] {
                for &i in &a.pixels {
                    let dest = b.nearest[i] as usize;
                    let (p, q) = if reversed { (dest, i) } else { (i, dest) };
                    let pixel = xy(p, n);
                    contacts.push(samples[p]);
                    contour.push(Match { pixel, shift: xy(q, n) - pixel, weight: 1. });
                }
            }
            let mean = contour.iter().map(|m| m.shift.length()).sum::<f32>() / contour.len() as f32;
            let max = contour.iter().map(|m| m.shift.length()).fold(0., f32::max);
            loss += mean + (1. - iou) * self.size as f32 * 0.05;
            report["silhouette"] =
                json!({"iou":iou,"extra":extra,"missing":missing,"contour_mean_px":mean,"contour_max_px":max});
        }
        if !self.marks.is_empty() {
            let mut sum = 0.;
            let mut weights = 0.;
            let mut details = Vec::new();
            for mark in &self.marks {
                let pixel = self.project(mesh.pos(mark.vertex))?;
                let shift = mark.target - pixel;
                sum += (shift.x * shift.x + shift.y * shift.y) * mark.weight;
                weights += mark.weight;
                details.push(
                    json!({"pixel":[pixel.x,pixel.y],"correction_px":[shift.x,shift.y],"distance_px":shift.length()}),
                );
                landmarks.push(Match { pixel, shift, weight: mark.weight });
            }
            let rms = (sum / weights).sqrt();
            loss += rms;
            report["landmark_rms_px"] = json!(rms);
            report["landmarks"] = json!(details);
        }
        if !loss.is_finite() {
            return Err(ModelError::invalid("non-finite reference error"));
        }
        Ok(Observation { loss, report, bitmap, contour, landmarks, contacts, visible })
    }
}
