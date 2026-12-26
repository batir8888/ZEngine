//! Camera calibration in the same left-handed film coordinates as
//! model sheets and projected paint. The input landmarks supply metric scale.
use crate::{
    ModelDocument, ModelError, Result,
    measure::Point,
    render_sheet::{Camera, ViewSpec},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zengine_math::{Quat, Vec2, Vec3};

/// Optical centre in fractions of the original image, radial distances in
/// half-heights. The square preview scales both axes to fit the tile exactly
/// like the reference mask loader.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Lens {
    aspect: f32,
    principal: [f32; 2],
    radial: [f32; 2],
}

impl Default for Lens {
    fn default() -> Self {
        Self { aspect: 1., principal: [0.5; 2], radial: [0.; 2] }
    }
}

impl Lens {
    pub(crate) fn standard(&self) -> bool {
        *self == Self::default()
    }

    fn valid(self) -> bool {
        (0.01..=100.).contains(&self.aspect)
            && self.principal.iter().all(|v| v.is_finite())
            && self.radial.iter().all(|v| v.is_finite())
            && [0., 1.].into_iter().all(|x| [0., 1.].into_iter().all(|y| self.unproject(Vec2::new(x, y)).is_some()))
    }

    pub(crate) fn project(self, x: f32, y: f32) -> Vec2 {
        let r2 = x * x + y * y;
        let scale = 0.5 * (1. + r2 * (self.radial[0] + r2 * self.radial[1]));
        Vec2::new(self.principal[0] + x * scale / self.aspect, self.principal[1] - y * scale)
    }

    pub(crate) fn unproject(self, pixel: Vec2) -> Option<Vec2> {
        let p = Vec2::new((pixel.x - self.principal[0]) * 2. * self.aspect, (self.principal[1] - pixel.y) * 2.);
        let r = f64::from(p.x.hypot(p.y));
        if self.radial == [0.; 2] || r == 0. {
            return Some(p);
        }
        let [a, b] = self.radial.map(f64::from);
        let distorted = |d: f64| d * (1. + d * d * (a + b * d * d));
        // The inverse is unique only up to the first positive root of
        // 1 + 3*k1*r^2 + 5*k2*r^4. Refuse points on a folded image.
        let disc = 9. * a * a - 20. * b;
        let max =
            if disc >= 0. && 3. * a - disc.sqrt() < 0. { (-2. / (3. * a - disc.sqrt())).sqrt() } else { f64::INFINITY };
        let mut hi = r.min(max);
        while distorted(hi) < r {
            if hi >= max || hi > 1e6 {
                return None;
            }
            hi = (hi * 2.).min(max);
        }
        let mut lo = 0.;
        for _ in 0..32 {
            let mid = (lo + hi) * 0.5;
            if distorted(mid) < r {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(p * ((lo + hi) * 0.5 / r) as f32)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    label: String,
    #[serde(default, skip_serializing_if = "Lens::standard")]
    lens: Lens,
    eye: [f32; 3],
    target: [f32; 3],
    up: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fov_y_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ortho_height_m: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct FixedView(Settings);

impl<'de> Deserialize<'de> for FixedView {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Self::checked(Settings::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

impl FixedView {
    fn checked(settings: Settings) -> Result<Self> {
        let forward = v(settings.target) - v(settings.eye);
        if !settings.lens.valid()
            || !forward.length().is_finite()
            || forward.length() < 1e-6
            || !v(settings.up).length().is_finite()
            || v(settings.up).normalize().cross(forward.normalize()).length() < 1e-5
            || settings.fov_y_deg.is_some() == settings.ortho_height_m.is_some()
            || settings.fov_y_deg.is_some_and(|f| !(1.0..=175.).contains(&f))
            || settings.ortho_height_m.is_some_and(|h| !h.is_finite() || h <= 1e-7)
        {
            return Err(ModelError::invalid("use a nondegenerate camera frame and one of fov_y_deg or ortho_height_m"));
        }
        Ok(Self(settings))
    }

    pub(crate) fn camera(&self) -> Camera {
        let opt = &self.0;
        let eye = v(opt.eye);
        let target = v(opt.target);
        let forward = (target - eye).normalize();
        let right = v(opt.up).cross(forward).normalize();
        let up = forward.cross(right);
        let fov_tan = (opt.fov_y_deg.unwrap_or(36.) * 0.5).to_radians().tan();
        let half_extent = opt.ortho_height_m.map_or((target - eye).length() * fov_tan, |h| h * 0.5);
        Camera {
            label: opt.label.to_uppercase(),
            lens: opt.lens,
            eye,
            target,
            forward,
            right,
            up,
            ortho: opt.ortho_height_m.is_some(),
            half_extent,
            fov_tan,
        }
    }
    pub(crate) fn from_camera(cam: &Camera) -> Self {
        Self(Settings {
            label: cam.label.clone(),
            lens: cam.lens,
            eye: xyz(cam.eye),
            target: xyz(cam.target),
            up: xyz(cam.up),
            fov_y_deg: (!cam.ortho).then_some(cam.fov_tan.atan().to_degrees() * 2.),
            ortho_height_m: cam.ortho.then_some(cam.half_extent * 2.),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Projection {
    #[default]
    Auto,
    Orthographic,
    Perspective,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Landmark {
    point: Point,
    pixel: [f32; 2],
    #[serde(default = "one")]
    weight: f32,
}
fn one() -> f32 {
    1.
}
fn size() -> u32 {
    512
}
fn robust() -> f64 {
    2.
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    #[serde(default = "size")]
    tile_size: u32,
    #[serde(default)]
    image_size: Option<[u32; 2]>,
    #[serde(default)]
    principal_px: Option<[f32; 2]>,
    #[serde(default)]
    radial: [f32; 2],
    #[serde(default)]
    planar: bool,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    projection: Projection,
    #[serde(default = "robust")]
    huber_px: f64,
    landmarks: Vec<Landmark>,
}

struct Match {
    p: Vec3,
    uv: [f64; 2],
    weight: f64,
}

/// Small dense normal equations, with a pivot check for planar or repeated observations.
pub(crate) struct System<const N: usize> {
    a: [[f64; N]; N],
    b: [f64; N],
}
impl<const N: usize> System<N> {
    pub(crate) fn new() -> Self {
        Self { a: [[0.; N]; N], b: [0.; N] }
    }
    pub(crate) fn add(&mut self, row: [f64; N], value: f64, weight: f64) {
        for (i, &c) in row.iter().enumerate() {
            self.b[i] += weight * c * value;
            for (j, &d) in row.iter().enumerate() {
                self.a[i][j] += weight * c * d;
            }
        }
    }
    pub(crate) fn solve(mut self, damping: f64) -> Option<[f64; N]> {
        let maximum = (0..N).map(|i| self.a[i][i]).fold(0., f64::max);
        for (i, row) in self.a.iter_mut().enumerate() {
            row[i] += damping * (1e-6 + row[i]);
        }
        for col in 0..N {
            let at = (col..N).max_by(|&i, &j| self.a[i][col].abs().total_cmp(&self.a[j][col].abs()))?;
            self.a.swap(at, col);
            self.b.swap(at, col);
            let d = self.a[col][col];
            if d.abs() <= maximum * 1e-12 || !d.is_finite() {
                return None;
            }
            self.a[col] = self.a[col].map(|x| x / d);
            self.b[col] /= d;
            let row = self.a[col];
            for i in 0..N {
                if i == col {
                    continue;
                }
                let scale = self.a[i][col];
                for (x, y) in self.a[i].iter_mut().zip(row) {
                    *x -= scale * y;
                }
                self.b[i] -= scale * self.b[col];
            }
        }
        self.b.iter().all(|n| n.is_finite()).then_some(self.b)
    }
}

#[derive(Clone, Copy)]
struct Pose {
    basis: [Vec3; 3],
    translation: Vec3,
    focal: f64,
    ortho: bool,
}

impl Pose {
    /// Recover a camera from a plane-to-image homography. Plane coordinates
    /// are metric and centred, so its first two columns are orthogonal with
    /// equal length after removing the focal scale. A fronto-parallel
    /// perspective view cannot resolve focal length separately from depth.
    fn planar(points: &[Match], sample: &[usize], ortho: bool) -> Option<Self> {
        let longest = |a: &Vec3, b: &Vec3| a.dot(*a).total_cmp(&b.dot(*b));
        let x = points.iter().map(|m| m.p).max_by(longest)?.normalize();
        let n = points.iter().map(|m| x.cross(m.p)).max_by(longest)?.normalize();
        if n.length() < 0.5 || points.iter().any(|m| n.dot(m.p).abs() > 1e-4) {
            return None;
        }
        let y = n.cross(x);
        let mut system = System::<8>::new();
        for &idx in sample {
            let item = &points[idx];
            let (s, t) = (f64::from(item.p.dot(x)), f64::from(item.p.dot(y)));
            let [u, v] = item.uv;
            let [a, b] = if ortho { [0., 0.] } else { [u, v] };
            system.add([s, t, 1., 0., 0., 0., -s * a, -t * a], u, item.weight);
            system.add([0., 0., 0., s, t, 1., -s * b, -t * b], v, item.weight);
        }
        if ortho {
            system.a[6][6] = 1.;
            system.a[7][7] = 1.;
        }
        let [a, b, c, d, e, g, h, i] = system.solve(0.)?;
        let (xx, yy, xy) = (a * a + d * d, b * b + e * e, a * b + d * e);
        let (focal, depth, u, v) = if ortho {
            // Complete the hidden row of a scaled orthonormal pair. Either
            // sign is valid without depth observations. Pick one consistently.
            let sq = 0.5 * (xx + yy + (xx - yy).hypot(2. * xy));
            let (sx, sy) = ((sq - xx).max(0.).sqrt(), (sq - yy).max(0.).sqrt().copysign(-xy));
            (sq.sqrt(), 4., sx, sy)
        } else {
            let (dot, diff) = (2. * h * i, h * h - i * i);
            let sq = -(dot * 2. * xy + diff * (xx - yy)) / (dot * dot + diff * diff);
            if !sq.is_finite() || sq <= 1e-8 || dot.hypot(diff) < 1e-10 {
                return None;
            }
            let f = sq.sqrt();
            (f, (2. / ((xx + yy) / sq + h * h + i * i)).sqrt(), f * h, f * i)
        };
        if !focal.is_finite() || focal <= 1e-6 {
            return None;
        }
        let first = Vec3::new(a as f32, d as f32, u as f32).normalize();
        let third = first.cross(Vec3::new(b as f32, e as f32, v as f32)).normalize();
        if third.length() < 0.5 {
            return None;
        }
        let second = third.cross(first);
        let basis = [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD]
            .map(|dir| x * dir.dot(first) + y * dir.dot(second) + n * dir.dot(third));
        let scale = if ortho { 1. / focal } else { depth / focal };
        Some(Self { basis, translation: Vec3::new((c * scale) as f32, (g * scale) as f32, depth as f32), focal, ortho })
    }

    fn estimate(points: &[Match], sample: &[usize], ortho: bool) -> Option<Self> {
        let mut sys = System::<11>::new();
        // DLT with the depth of the centroid fixed at one. For an
        // orthographic camera all three denominator coefficients vanish.
        for &idx in sample {
            let entry = &points[idx];
            let [x, y, z] = xyz(entry.p).map(f64::from);
            let [u, v] = entry.uv;
            let [a, b] = if ortho { [0.; 2] } else { [u, v] };
            sys.add([x, y, z, 1., 0., 0., 0., 0., -a * x, -a * y, -a * z], u, entry.weight);
            sys.add([0., 0., 0., 0., x, y, z, 1., -b * x, -b * y, -b * z], v, entry.weight);
        }
        if ortho {
            for (i, row) in sys.a.iter_mut().enumerate().skip(8) {
                row[i] = 1.;
            }
        }
        let k = sys.solve(0.)?;
        let vec = |i: usize| Vec3::new(k[i] as f32, k[i + 1] as f32, k[i + 2] as f32);
        let (a, b, c) = (vec(0), vec(4), vec(8));
        let right = a.normalize();
        let forward = right.cross(b).normalize();
        let up = forward.cross(right);
        if forward.length() < 0.5 || !ortho && forward.dot(c) <= 0. {
            return None;
        }
        let scale = (a.length() + b.length()) * 0.5;
        let depth = if ortho { 4. } else { 1. / c.length() };
        let focal = f64::from(if ortho { scale } else { scale * depth });
        if !focal.is_finite() || focal <= 1e-6 {
            return None;
        }
        Some(Self {
            basis: [right, up, forward],
            translation: Vec3::new(k[3] as f32 / scale, k[7] as f32 / scale, depth),
            focal,
            ortho,
        })
    }

    fn equations(self, points: &[Match], threshold: f64) -> Option<(f64, System<7>)> {
        let mut cost = 0.;
        let mut sys = System::new();
        for entry in points {
            let [a, b, c] = self.basis.map(|dir| dir.dot(entry.p) as f64);
            let x = a + self.translation.x as f64;
            let y = b + self.translation.y as f64;
            let z = c + self.translation.z as f64;
            if !self.ortho && z <= 1e-6 {
                return None;
            }
            let inv = if self.ortho { 0. } else { 1. / z };
            let f = if self.ortho { self.focal } else { self.focal * inv };
            let (u, w) = (x * f, y * f);
            let (du, dw) = (entry.uv[0] - u, entry.uv[1] - w);
            let r = du.hypot(dw);
            if !r.is_finite() {
                return None;
            }
            let weight = entry.weight * if r > threshold { threshold / r } else { 1. };
            cost += entry.weight * if r > threshold { threshold * (2. * r - threshold) } else { r * r };
            let (su, sw) = (u * inv, w * inv);
            // Left multiplication by a small camera-space rotation plus
            // translation and a logarithmic change in focal length.
            sys.add([-b * su, c * f + a * su, -b * f, f, 0., -su, u], du, weight);
            sys.add([-c * f - b * sw, a * sw, a * f, 0., f, -sw, w], dw, weight);
        }
        if self.ortho {
            sys.a[5][5] = 1.;
        }
        Some((cost, sys))
    }

    fn displaced(self, step: [f64; 7]) -> Self {
        let [a, b, c, x, y, z, f] = step.map(|d| d as f32);
        let omega = Vec3::new(a, b, c);
        let q = Quat::angle_axis(omega.length().to_degrees(), omega).inverse();
        let basis = [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD].map(|axis| {
            let d = q.rotate(axis);
            (self.basis[0] * d.x + self.basis[1] * d.y + self.basis[2] * d.z).normalize()
        });
        Self {
            basis,
            translation: self.translation + Vec3::new(x, y, z),
            focal: self.focal * (f as f64).exp(),
            ortho: self.ortho,
        }
    }

    fn refine(mut self, points: &[Match], threshold: f64) -> Option<(Self, f64)> {
        let mut damping = 1e-4;
        for _ in 0..32 {
            let (score, sys) = self.equations(points, threshold)?;
            let Some(step) = sys.solve(damping) else {
                break;
            };
            if step.iter().all(|x| x.abs() < 1e-9) {
                break;
            }
            let next = self.displaced(step);
            if next.equations(points, threshold).is_some_and(|(s, _)| s < score) {
                self = next;
                damping = (damping * 0.25).max(1e-10);
            } else {
                damping *= 10.;
                if damping > 1e6 {
                    break;
                }
            }
        }
        let (cost, _) = self.equations(points, threshold)?;
        Some((self, cost))
    }

    fn settings(self, center: Vec3, radius: f32, label: &str, lens: Lens) -> Settings {
        let [right, up, forward] = self.basis;
        let t = self.translation * radius;
        let target = center - right * t.x - up * t.y;
        Settings {
            label: label.into(),
            lens,
            eye: xyz(target - forward * t.z),
            target: xyz(target),
            up: xyz(up),
            fov_y_deg: (!self.ortho).then_some((2. * (1. / self.focal).atan().to_degrees()) as f32),
            ortho_height_m: self.ortho.then_some(2. * radius / self.focal as f32),
        }
    }
}

impl Calibration {
    /// Estimate a robust pose, then report residuals from the actual camera
    /// that will be consumed by the render and edit commands.
    pub fn solve(&self, doc: &ModelDocument) -> Result<Value> {
        let count = self.landmarks.len();
        let [width, height] = self.image_size.unwrap_or([self.tile_size; 2]);
        let [w, h] = [width as f32, height as f32];
        let [x, y] = self.principal_px.unwrap_or([w * 0.5, h * 0.5]);
        let lens = Lens { aspect: w / h, principal: [x / w, y / h], radial: self.radial };
        if !lens.valid() || width == 0 || height == 0 {
            return Err(ModelError::invalid("use positive image_size and an invertible lens over the whole image"));
        }
        if !(128..=2048).contains(&self.tile_size)
            || !(0.01..=2048.).contains(&self.huber_px)
            || !(4..=8192).contains(&count)
            || !self.planar && self.projection == Projection::Perspective && count < 6
        {
            return Err(ModelError::invalid(
                "use 4..8192 landmarks (6+ for non-planar perspective), tile_size 128..2048 and positive huber_px",
            ));
        }
        let mut points = Vec::with_capacity(count);
        let mut center = Vec3::ZERO;
        let half = height as f64 * 0.5;
        let threshold = self.huber_px / half;
        for mark in &self.landmarks {
            let p = mark.point.resolve(doc)?;
            if !p.length().is_finite()
                || !(1e-6..=1e6).contains(&mark.weight)
                || mark.pixel.iter().any(|x| !x.is_finite())
            {
                return Err(ModelError::invalid("use finite landmarks and positive weights"));
            }
            let [u, w] = mark.pixel;
            center += p / (count as f32);
            let film = lens
                .unproject(Vec2::new(u / width as f32, w / h))
                .ok_or_else(|| ModelError::invalid("landmark outside the invertible lens"))?;
            points.push(Match { p, uv: [f64::from(film.x), f64::from(film.y)], weight: mark.weight as f64 });
        }
        let radius = points.iter().map(|m| (m.p - center).length()).fold(0., f32::max);
        if !radius.is_finite() || radius < 1e-6 {
            return Err(ModelError::invalid("coincident calibration landmarks"));
        }
        for m in &mut points {
            m.p = (m.p - center) / radius;
        }
        let mut best: Option<(f64, FixedView)> = None;
        let mut rng = 43_u32;
        let label = self.label.as_deref().unwrap_or("Calibrated");
        for ortho in [true, false] {
            if ortho && self.projection == Projection::Perspective
                || !ortho && (!self.planar && count < 6 || self.projection == Projection::Orthographic)
            {
                continue;
            }
            let n = if ortho || self.planar { 4 } else { 6 };
            let mut candidates = Vec::new();
            for attempt in 0..=if count > n { 32 } else { 0 } {
                let mut sample = Vec::new();
                if attempt == 0 {
                    sample.extend(0..count);
                } else {
                    while sample.len() < n {
                        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                        let index = ((rng as u64 * count as u64) >> 32) as usize;
                        if !sample.contains(&index) {
                            sample.push(index);
                        }
                    }
                }
                let pose = if self.planar {
                    Pose::planar(&points, &sample, ortho)
                } else {
                    Pose::estimate(&points, &sample, ortho)
                };
                if let Some(pose) = pose
                    && let Some((cost, _)) = pose.equations(&points, threshold)
                {
                    candidates.push((cost, pose));
                }
            }
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, pose) in candidates.into_iter().take(3) {
                if let Some((solved, cost)) = pose.refine(&points, threshold)
                    && let Ok(view) = FixedView::checked(solved.settings(center, radius, label, lens))
                {
                    let score = cost + if ortho { 0. } else { (0.1 / half).powi(2) * count as f64 };
                    if best.as_ref().is_none_or(|(s, _)| score < *s) {
                        best = Some((score, view));
                    }
                }
            }
        }
        let (_, fixed) = best.ok_or_else(|| {
            ModelError::selection(
                "calibration is underdetermined, use distinct non-coplanar landmarks or planar=true for a tilted plane",
            )
        })?;
        let camera = fixed.camera();
        let mut errors = Vec::new();
        let mut maximum = 0f32;
        let mut total = 0f64;
        let mut weights = 0f64;
        let mut inliers = 0;
        for mark in &self.landmarks {
            let [x, y, _] = camera
                .project(mark.point.resolve(doc)?, self.tile_size as f32)
                .ok_or_else(|| ModelError::selection("landmark behind calibrated camera"))?;
            let x = x * w / self.tile_size as f32;
            let y = y * h / self.tile_size as f32;
            let [u, w] = mark.pixel;
            let error = (u - x).hypot(w - y);
            let accepted = error as f64 <= self.huber_px;
            inliers += usize::from(accepted);
            maximum = maximum.max(error);
            total += (error as f64).powi(2) * mark.weight as f64;
            weights += mark.weight as f64;
            errors.push(json!({"projected":[x,y],"target":mark.pixel,"error_px":[u-x,w-y],"distance_px":error,"inlier":accepted}));
        }
        let scale = 2. * camera.half_extent / h;
        Ok(json!({"view":ViewSpec::Calibrated(fixed),"tile_size":self.tile_size,"image_size":[width,height],
            "projection":if camera.ortho{"orthographic"}else{"perspective"},
            "depth_observable":!camera.ortho,"meters_per_pixel_at_target":scale,
            "rms_px":(total/weights).sqrt(),"max_px":maximum,"inliers":inliers,
            "observations":errors}))
    }
}
