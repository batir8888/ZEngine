//! Cubic Bezier curve primitive (`M-53`): splines, handles, de Casteljau splitting,
//! adaptive flattening, closest-point queries, planar offsetting, and tube meshing.

use serde::{Deserialize, Serialize};
use zengine_math::{PI, Quat, Vec2, Vec3};

use crate::primitives::{CapMode, cap_ring};
use crate::sweep::rmf_frames;
use crate::{BMesh, LoopData, ModelDocument, ModelError, ModelPart, Result, VertId};

const MAX_FLATTEN_DEPTH: u32 = 12;
const MAX_OFFSET_FIT_DEPTH: u32 = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleType {
    #[default]
    Free,
    Aligned,
    Vector,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HandleSide {
    In,
    Out,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BezierPoint {
    pub co: [f32; 3],
    #[serde(default)]
    pub handle_in: [f32; 3],
    #[serde(default)]
    pub handle_out: [f32; 3],
    #[serde(default)]
    pub handle_type: HandleType,
}

impl BezierPoint {
    pub fn new(co: [f32; 3], handle_in: [f32; 3], handle_out: [f32; 3], handle_type: HandleType) -> Self {
        Self { co, handle_in, handle_out, handle_type }
    }

    pub fn auto(co: [f32; 3]) -> Self {
        Self { co, handle_in: co, handle_out: co, handle_type: HandleType::Auto }
    }

    pub fn vector(co: [f32; 3]) -> Self {
        Self { co, handle_in: co, handle_out: co, handle_type: HandleType::Vector }
    }

    fn validate(&self) -> Result<()> {
        if !self.co.iter().all(|v| v.is_finite())
            || !self.handle_in.iter().all(|v| v.is_finite())
            || !self.handle_out.iter().all(|v| v.is_finite())
        {
            return Err(ModelError::invalid("curve coordinates and handles must be finite"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Spline {
    pub points: Vec<BezierPoint>,
    #[serde(default)]
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Curve {
    pub name: String,
    pub splines: Vec<Spline>,
}

fn v3(a: [f32; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn a3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

fn len_sq(v: Vec3) -> f32 {
    v.dot(v)
}

fn eval_cubic(p: [Vec3; 4], t: f32) -> Vec3 {
    let u = 1.0 - t;
    p[0] * (u * u * u) + p[1] * (3.0 * u * u * t) + p[2] * (3.0 * u * t * t) + p[3] * (t * t * t)
}

fn deriv_cubic(p: [Vec3; 4], t: f32) -> Vec3 {
    let u = 1.0 - t;
    (p[1] - p[0]) * (3.0 * u * u) + (p[2] - p[1]) * (6.0 * u * t) + (p[3] - p[2]) * (3.0 * t * t)
}

fn point_to_chord_dist(pt: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let l2 = len_sq(ab);
    if l2 < 1e-16 {
        return (pt - a).length();
    }
    let proj = ((pt - a).dot(ab) / l2).clamp(0.0, 1.0);
    (pt - (a + ab * proj)).length()
}

fn flatten_cubic_rec(p: [Vec3; 4], tol: f32, depth: u32, out: &mut Vec<Vec3>) {
    let d1 = point_to_chord_dist(p[1], p[0], p[3]);
    let d2 = point_to_chord_dist(p[2], p[0], p[3]);
    if depth >= MAX_FLATTEN_DEPTH || (d1 <= tol && d2 <= tol) {
        out.push(p[3]);
        return;
    }
    let q0 = p[0].lerp(p[1], 0.5);
    let q1 = p[1].lerp(p[2], 0.5);
    let q2 = p[2].lerp(p[3], 0.5);
    let r0 = q0.lerp(q1, 0.5);
    let r1 = q1.lerp(q2, 0.5);
    let s = r0.lerp(r1, 0.5);
    flatten_cubic_rec([p[0], q0, r0, s], tol, depth + 1, out);
    flatten_cubic_rec([s, r1, q2, p[3]], tol, depth + 1, out);
}

impl Spline {
    pub fn validate(&self) -> Result<()> {
        if self.points.len() < 2 {
            return Err(ModelError::invalid("spline needs at least 2 control points"));
        }
        for pt in &self.points {
            pt.validate()?;
        }
        Ok(())
    }

    pub fn segment_count(&self) -> usize {
        if self.points.len() < 2 {
            0
        } else if self.closed {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    pub fn segment_ctrl(&self, seg: usize) -> Result<[Vec3; 4]> {
        let count = self.segment_count();
        if seg >= count {
            return Err(ModelError::invalid(format!("segment index {seg} out of range (0..{count})")));
        }
        let a = &self.points[seg];
        let b = &self.points[(seg + 1) % self.points.len()];
        Ok([v3(a.co), v3(a.handle_out), v3(b.handle_in), v3(b.co)])
    }

    pub fn eval(&self, seg: usize, t: f32) -> Result<Vec3> {
        if !t.is_finite() {
            return Err(ModelError::invalid("curve parameter t must be finite"));
        }
        Ok(eval_cubic(self.segment_ctrl(seg)?, t.clamp(0.0, 1.0)))
    }

    pub fn tangent(&self, seg: usize, t: f32) -> Result<Vec3> {
        if !t.is_finite() {
            return Err(ModelError::invalid("curve parameter t must be finite"));
        }
        let p = self.segment_ctrl(seg)?;
        let tc = t.clamp(0.0, 1.0);
        let d = deriv_cubic(p, tc);
        if len_sq(d) > 1e-12 {
            return Ok(d.normalize());
        }
        let fallback = if tc < 0.5 {
            let v = p[2] - p[0];
            if len_sq(v) > 1e-12 { v } else { p[3] - p[0] }
        } else {
            let v = p[3] - p[1];
            if len_sq(v) > 1e-12 { v } else { p[3] - p[0] }
        };
        Ok(fallback.normalize())
    }

    /// Splits segment `seg` at parameter `t` in `(0, 1)` via de Casteljau without changing the curve shape.
    /// Returns the index of the newly inserted control point.
    pub fn split(&mut self, seg: usize, t: f32) -> Result<usize> {
        if !t.is_finite() || t <= 1e-6 || t >= 1.0 - 1e-6 {
            return Err(ModelError::invalid("split parameter t must be strictly inside (0, 1)"));
        }
        let p = self.segment_ctrl(seg)?;
        let q0 = p[0].lerp(p[1], t);
        let q1 = p[1].lerp(p[2], t);
        let q2 = p[2].lerp(p[3], t);
        let r0 = q0.lerp(q1, t);
        let r1 = q1.lerp(q2, t);
        let s = r0.lerp(r1, t);

        let next_idx = (seg + 1) % self.points.len();
        if matches!(self.points[seg].handle_type, HandleType::Auto | HandleType::Vector) {
            self.points[seg].handle_type = HandleType::Free;
        }
        if matches!(self.points[next_idx].handle_type, HandleType::Auto | HandleType::Vector) {
            self.points[next_idx].handle_type = HandleType::Free;
        }
        self.points[seg].handle_out = a3(q0);
        self.points[next_idx].handle_in = a3(q2);

        let insert_idx = seg + 1;
        self.points.insert(insert_idx, BezierPoint::new(a3(s), a3(r0), a3(r1), HandleType::Aligned));
        Ok(insert_idx)
    }

    /// Adaptively flattens the spline into a polyline within chord tolerance `tolerance`.
    /// For closed splines the first point is not duplicated at the end.
    pub fn flatten(&self, tolerance: f32) -> Result<Vec<Vec3>> {
        self.validate()?;
        if !tolerance.is_finite() || tolerance <= 0.0 {
            return Err(ModelError::invalid("flatten tolerance must be positive"));
        }
        let count = self.segment_count();
        let mut out = Vec::with_capacity(count * 8 + 1);
        out.push(v3(self.points[0].co));
        for seg in 0..count {
            let p = self.segment_ctrl(seg)?;
            flatten_cubic_rec(p, tolerance, 0, &mut out);
        }
        if self.closed && out.len() > 1 {
            out.pop();
        }
        Ok(out)
    }

    pub fn length(&self, tolerance: f32) -> Result<f32> {
        let pts = self.flatten(tolerance)?;
        let mut total = 0.0f32;
        for &[a, b] in pts.array_windows() {
            total += (b - a).length();
        }
        if self.closed && pts.len() >= 2 {
            total += (pts[0] - pts[pts.len() - 1]).length();
        }
        Ok(total)
    }

    /// Finds the closest point on the spline to `target`, returning `(segment, t, position, distance)`.
    pub fn closest_param(&self, target: Vec3) -> Result<(usize, f32, Vec3, f32)> {
        self.validate()?;
        let count = self.segment_count();
        let mut best_seg = 0usize;
        let mut best_t = 0.0f32;
        let mut best_pos = v3(self.points[0].co);
        let mut best_dist_sq = f32::INFINITY;

        const SAMPLES: usize = 16;
        const PHI: f32 = 0.618_034;

        for seg in 0..count {
            let ctrl = self.segment_ctrl(seg)?;
            let mut local_best = 0usize;
            let mut local_sq = f32::INFINITY;
            for i in 0..=SAMPLES {
                let t = i as f32 / SAMPLES as f32;
                let d2 = len_sq(eval_cubic(ctrl, t) - target);
                if d2 < local_sq {
                    local_sq = d2;
                    local_best = i;
                }
            }
            let mut lo = (local_best.saturating_sub(1)) as f32 / SAMPLES as f32;
            let mut hi = (local_best + 1).min(SAMPLES) as f32 / SAMPLES as f32;
            let mut x1 = hi - PHI * (hi - lo);
            let mut x2 = lo + PHI * (hi - lo);
            let mut f1 = len_sq(eval_cubic(ctrl, x1) - target);
            let mut f2 = len_sq(eval_cubic(ctrl, x2) - target);
            for _ in 0..24 {
                if f1 < f2 {
                    hi = x2;
                    x2 = x1;
                    f2 = f1;
                    x1 = hi - PHI * (hi - lo);
                    f1 = len_sq(eval_cubic(ctrl, x1) - target);
                } else {
                    lo = x1;
                    x1 = x2;
                    f1 = f2;
                    x2 = lo + PHI * (hi - lo);
                    f2 = len_sq(eval_cubic(ctrl, x2) - target);
                }
            }
            let t = 0.5 * (lo + hi);
            let pos = eval_cubic(ctrl, t);
            let d2 = len_sq(pos - target);
            if d2 < best_dist_sq {
                best_dist_sq = d2;
                best_seg = seg;
                best_t = t;
                best_pos = pos;
            }
        }
        Ok((best_seg, best_t, best_pos, best_dist_sq.sqrt()))
    }

    /// Recomputes `Auto`, `Vector`, and `Aligned` handles from control point positions.
    pub fn recalc_handles(&mut self) {
        let n = self.points.len();
        if n < 2 {
            return;
        }
        let coords: Vec<Vec3> = self.points.iter().map(|p| v3(p.co)).collect();
        for i in 0..n {
            let co = coords[i];
            let prev = if i > 0 {
                Some(coords[i - 1])
            } else if self.closed {
                Some(coords[n - 1])
            } else {
                None
            };
            let next = if i + 1 < n {
                Some(coords[i + 1])
            } else if self.closed {
                Some(coords[0])
            } else {
                None
            };
            match self.points[i].handle_type {
                HandleType::Free => {}
                HandleType::Vector => {
                    let h_in =
                        prev.map_or_else(|| next.map_or(co, |nx| co - (nx - co) / 3.0), |pr| co + (pr - co) / 3.0);
                    let h_out =
                        next.map_or_else(|| prev.map_or(co, |pr| co - (pr - co) / 3.0), |nx| co + (nx - co) / 3.0);
                    self.points[i].handle_in = a3(h_in);
                    self.points[i].handle_out = a3(h_out);
                }
                HandleType::Auto => match (prev, next) {
                    (Some(pr), Some(nx)) => {
                        let d_prev = (co - pr).length();
                        let d_next = (nx - co).length();
                        let dir = (nx - pr).normalize();
                        let dir = if dir == Vec3::ZERO { (co - pr).normalize() } else { dir };
                        self.points[i].handle_in = a3(co - dir * (d_prev / 3.0));
                        self.points[i].handle_out = a3(co + dir * (d_next / 3.0));
                    }
                    (None, Some(nx)) => {
                        let d = (nx - co) / 3.0;
                        self.points[i].handle_out = a3(co + d);
                        self.points[i].handle_in = a3(co - d);
                    }
                    (Some(pr), None) => {
                        let d = (co - pr) / 3.0;
                        self.points[i].handle_in = a3(co - d);
                        self.points[i].handle_out = a3(co + d);
                    }
                    (None, None) => {}
                },
                HandleType::Aligned => {
                    let vin = v3(self.points[i].handle_in) - co;
                    let vout = v3(self.points[i].handle_out) - co;
                    let lin = vin.length();
                    let lout = vout.length();
                    let dir = if lout > 1e-7 && lin > 1e-7 {
                        (vout / lout - vin / lin).normalize()
                    } else if lout > 1e-7 {
                        vout / lout
                    } else if lin > 1e-7 {
                        -(vin / lin)
                    } else {
                        Vec3::ZERO
                    };
                    if dir != Vec3::ZERO {
                        self.points[i].handle_out = a3(co + dir * lout);
                        self.points[i].handle_in = a3(co - dir * lin);
                    }
                }
            }
        }
    }

    /// Reverses point order and swaps in/out handles.
    pub fn reverse(&mut self) {
        self.points.reverse();
        for pt in &mut self.points {
            std::mem::swap(&mut pt.handle_in, &mut pt.handle_out);
        }
    }

    /// Offsets a planar spline in its plane by `distance` and refits cubic Bezier segments within `tolerance`.
    pub fn offset_planar(&self, distance: f32, plane_normal: Option<[f32; 3]>, tolerance: f32) -> Result<Spline> {
        self.validate()?;
        if !distance.is_finite() || !tolerance.is_finite() || tolerance <= 0.0 {
            return Err(ModelError::invalid("offset requires finite distance and positive tolerance"));
        }
        // Gather all control points and handles to test planarity.
        let mut all_pts = Vec::with_capacity(self.points.len() * 3);
        for pt in &self.points {
            all_pts.push(v3(pt.co));
            all_pts.push(v3(pt.handle_in));
            all_pts.push(v3(pt.handle_out));
        }
        let centroid = all_pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / all_pts.len() as f32;
        let max_extent = all_pts.iter().map(|p| (*p - centroid).length()).fold(0.0f32, f32::max).max(1.0);

        let normal = if let Some(n) = plane_normal {
            if !n.iter().all(|v| v.is_finite()) {
                return Err(ModelError::invalid("plane_normal must be non-zero and finite"));
            }
            let nv = v3(n).normalize();
            if nv == Vec3::ZERO {
                return Err(ModelError::invalid("plane_normal must be non-zero and finite"));
            }
            nv
        } else {
            estimate_plane_normal(&all_pts, centroid)
                .ok_or_else(|| ModelError::invalid("curve offset requires a planar spline with non-collinear points"))?
        };

        let planarity_tol = 1e-3 * max_extent;
        for pt in &all_pts {
            if (*pt - centroid).dot(normal).abs() > planarity_tol {
                return Err(ModelError::invalid("curve offset requires a planar spline"));
            }
        }

        let flat_tol = (tolerance * 0.1).min(1e-4 * max_extent).max(1e-6);
        let sampled = self.flatten(flat_tol)?;
        let n = sampled.len();
        if n < 2 {
            return Err(ModelError::invalid("spline is too short to offset"));
        }
        let mut offset_pts = Vec::with_capacity(n);
        for i in 0..n {
            let tangent = if self.closed {
                let prev = sampled[(i + n - 1) % n];
                let next = sampled[(i + 1) % n];
                (next - prev).normalize()
            } else if i == 0 {
                (sampled[1] - sampled[0]).normalize()
            } else if i + 1 == n {
                (sampled[n - 1] - sampled[n - 2]).normalize()
            } else {
                (sampled[i + 1] - sampled[i - 1]).normalize()
            };
            let out_dir = tangent.cross(normal).normalize();
            if out_dir == Vec3::ZERO {
                return Err(ModelError::invalid("degenerate tangent during planar curve offset"));
            }
            offset_pts.push(sampled[i] + out_dir * distance);
        }

        fit_polyline_to_spline(&offset_pts, self.closed, tolerance)
    }
}

fn estimate_plane_normal(pts: &[Vec3], centroid: Vec3) -> Option<Vec3> {
    let mut best = Vec3::ZERO;
    let mut best_len = 0.0f32;
    let first = pts.iter().find(|p| len_sq(**p - centroid) > 1e-10).copied()?;
    let a = first - centroid;
    for &p in pts {
        let c = a.cross(p - centroid);
        let l = c.length();
        if l > best_len {
            best_len = l;
            best = c;
        }
    }
    if best_len > 1e-8 { Some(best / best_len) } else { None }
}

/// Schneider's cubic Bezier fitting on a polyline (closed or open).
fn fit_polyline_to_spline(pts: &[Vec3], closed: bool, tolerance: f32) -> Result<Spline> {
    let mut work = pts.to_vec();
    if closed && work.len() >= 3 {
        work.push(work[0]);
    }
    if work.len() < 2 {
        return Err(ModelError::invalid("cannot fit spline with fewer than 2 points"));
    }
    let t_start = if closed { (work[1] - work[work.len() - 2]).normalize() } else { (work[1] - work[0]).normalize() };
    let t_end = if closed { -t_start } else { (work[work.len() - 2] - work[work.len() - 1]).normalize() };

    let mut segs: Vec<[Vec3; 4]> = Vec::new();
    fit_cubic_range(&work, t_start, t_end, tolerance, 0, &mut segs);
    if segs.is_empty() {
        return Err(ModelError::invalid("failed to fit offset curve"));
    }

    let mut bez_pts: Vec<BezierPoint> = Vec::with_capacity(segs.len() + 1);
    if closed {
        let m = segs.len();
        for i in 0..m {
            let prev = segs[(i + m - 1) % m];
            let curr = segs[i];
            bez_pts.push(BezierPoint::new(a3(curr[0]), a3(prev[2]), a3(curr[1]), HandleType::Free));
        }
    } else {
        for (i, seg) in segs.iter().enumerate() {
            let h_in = if i == 0 { seg[0] - (seg[1] - seg[0]) } else { segs[i - 1][2] };
            bez_pts.push(BezierPoint::new(a3(seg[0]), a3(h_in), a3(seg[1]), HandleType::Free));
        }
        let last = segs.last().unwrap();
        let h_out = last[3] + (last[3] - last[2]);
        bez_pts.push(BezierPoint::new(a3(last[3]), a3(last[2]), a3(h_out), HandleType::Free));
    }
    Ok(Spline { points: bez_pts, closed })
}

fn fit_cubic_range(pts: &[Vec3], t_hat1: Vec3, t_hat2: Vec3, tol: f32, depth: u32, out: &mut Vec<[Vec3; 4]>) {
    let n = pts.len();
    if n == 2 {
        let dist = (pts[1] - pts[0]).length() / 3.0;
        out.push([pts[0], pts[0] + t_hat1 * dist, pts[1] + t_hat2 * dist, pts[1]]);
        return;
    }

    // Chord-length parameterization.
    let mut u = Vec::with_capacity(n);
    u.push(0.0f32);
    for i in 1..n {
        u.push(u[i - 1] + (pts[i] - pts[i - 1]).length());
    }
    let total = *u.last().unwrap();
    if total < 1e-8 {
        out.push([pts[0], pts[0], pts[n - 1], pts[n - 1]]);
        return;
    }
    for v in &mut u {
        *v /= total;
    }

    let ctrl = generate_bezier(pts, &u, t_hat1, t_hat2);
    let mut max_err = 0.0f32;
    let mut split_idx = n / 2;
    for i in 1..n - 1 {
        let err = (eval_cubic(ctrl, u[i]) - pts[i]).length();
        if err > max_err {
            max_err = err;
            split_idx = i;
        }
    }
    if max_err <= tol || depth >= MAX_OFFSET_FIT_DEPTH || n <= 3 {
        out.push(ctrl);
        return;
    }
    let t_center = (pts[split_idx + 1] - pts[split_idx - 1]).normalize();
    let t_center = if t_center == Vec3::ZERO { (pts[split_idx] - pts[split_idx - 1]).normalize() } else { t_center };
    fit_cubic_range(&pts[..=split_idx], t_hat1, -t_center, tol, depth + 1, out);
    fit_cubic_range(&pts[split_idx..], t_center, t_hat2, tol, depth + 1, out);
}

fn generate_bezier(pts: &[Vec3], u: &[f32], t_hat1: Vec3, t_hat2: Vec3) -> [Vec3; 4] {
    let p0 = pts[0];
    let p3 = *pts.last().unwrap();
    let mut c00 = 0.0f32;
    let mut c01 = 0.0f32;
    let mut c11 = 0.0f32;
    let mut x0 = 0.0f32;
    let mut x1 = 0.0f32;

    for (&pt, &t) in pts.iter().zip(u) {
        let s = 1.0 - t;
        let b0 = s * s * s;
        let b1 = 3.0 * s * s * t;
        let b2 = 3.0 * s * t * t;
        let b3 = t * t * t;
        let a1 = t_hat1 * b1;
        let a2 = t_hat2 * b2;
        c00 += a1.dot(a1);
        c01 += a1.dot(a2);
        c11 += a2.dot(a2);
        let rhs = pt - (p0 * (b0 + b1) + p3 * (b2 + b3));
        x0 += a1.dot(rhs);
        x1 += a2.dot(rhs);
    }

    let det = c00 * c11 - c01 * c01;
    let (alpha_l, alpha_r) =
        if det.abs() > 1e-10 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (0.0, 0.0) };
    let seg_len = (p3 - p0).length();
    let eps = 1e-6 * seg_len;
    if alpha_l < eps || alpha_r < eps || !alpha_l.is_finite() || !alpha_r.is_finite() {
        let d = seg_len / 3.0;
        [p0, p0 + t_hat1 * d, p3 + t_hat2 * d, p3]
    } else {
        [p0, p0 + t_hat1 * alpha_l, p3 + t_hat2 * alpha_r, p3]
    }
}

// ---- recipe operations -----------------------------------------------------------------------------------------

/// Recipe op `"curve"`: creates or replaces a named Bezier curve in the document.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Create {
    pub name: String,
    pub splines: Vec<Spline>,
}

impl Create {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.name.trim().is_empty() || self.splines.is_empty() {
            return Err(ModelError::invalid("curve requires a non-empty name and at least one spline"));
        }
        let mut splines = self.splines.clone();
        for s in &mut splines {
            s.validate()?;
            s.recalc_handles();
        }
        let total_pts: usize = splines.iter().map(|s| s.points.len()).sum();
        if let Some(existing) = doc.curves.iter_mut().find(|c| c.name == self.name) {
            existing.splines = splines;
        } else {
            doc.curves.push(Curve { name: self.name.clone(), splines });
        }
        Ok(total_pts)
    }
}

fn default_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_offset_tol() -> f32 {
    1e-3
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum EditAction {
    Insert {
        #[serde(default)]
        spline: usize,
        segment: usize,
        t: f32,
    },
    DeletePoint {
        #[serde(default)]
        spline: usize,
        point: usize,
    },
    MovePoint {
        #[serde(default)]
        spline: usize,
        point: usize,
        position: [f32; 3],
    },
    SetHandle {
        #[serde(default)]
        spline: usize,
        point: usize,
        side: HandleSide,
        #[serde(default)]
        position: Option<[f32; 3]>,
        #[serde(default, rename = "type")]
        handle_type: Option<HandleType>,
    },
    Join {
        first: usize,
        second: usize,
        #[serde(default)]
        close: bool,
    },
    Split {
        #[serde(default)]
        spline: usize,
        point: usize,
        /// When true, duplicates the split point into both resulting splines.
        #[serde(default)]
        duplicate: bool,
    },
    Reverse {
        #[serde(default)]
        spline: usize,
    },
    Transform {
        #[serde(default)]
        spline: Option<usize>,
        #[serde(default)]
        translate: [f32; 3],
        #[serde(default)]
        rotate_deg: [f32; 3],
        #[serde(default = "default_scale")]
        scale: [f32; 3],
    },
    Offset {
        #[serde(default)]
        spline: usize,
        distance: f32,
        #[serde(default)]
        plane_normal: Option<[f32; 3]>,
        #[serde(default = "default_offset_tol")]
        tolerance: f32,
    },
}

/// Recipe op `"curve_edit"`: edits a named Bezier curve in place.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    pub curve: String,
    #[serde(flatten)]
    pub action: EditAction,
}

impl Edit {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let curve = doc
            .curves
            .iter_mut()
            .find(|c| c.name == self.curve)
            .ok_or_else(|| ModelError::not_found(format!("unknown curve '{}'", self.curve)))?;

        match &self.action {
            EditAction::Insert { spline, segment, t } => {
                let s = spline_mut(curve, *spline)?;
                let idx = s.split(*segment, *t)?;
                Ok(idx)
            }
            EditAction::DeletePoint { spline, point } => {
                let s = spline_mut(curve, *spline)?;
                if *point >= s.points.len() {
                    return Err(ModelError::invalid("point index out of range"));
                }
                if s.points.len() <= 2 {
                    return Err(ModelError::invalid("cannot delete point: spline needs at least 2 points"));
                }
                s.points.remove(*point);
                s.recalc_handles();
                Ok(s.points.len())
            }
            EditAction::MovePoint { spline, point, position } => {
                if !position.iter().all(|v| v.is_finite()) {
                    return Err(ModelError::invalid("position must be finite"));
                }
                let s = spline_mut(curve, *spline)?;
                if *point >= s.points.len() {
                    return Err(ModelError::invalid("point index out of range"));
                }
                let delta = v3(*position) - v3(s.points[*point].co);
                s.points[*point].co = *position;
                s.points[*point].handle_in = a3(v3(s.points[*point].handle_in) + delta);
                s.points[*point].handle_out = a3(v3(s.points[*point].handle_out) + delta);
                s.recalc_handles();
                Ok(1)
            }
            EditAction::SetHandle { spline, point, side, position, handle_type } => {
                let s = spline_mut(curve, *spline)?;
                if *point >= s.points.len() {
                    return Err(ModelError::invalid("point index out of range"));
                }
                if let Some(ht) = handle_type {
                    s.points[*point].handle_type = *ht;
                }
                if let Some(pos) = position {
                    if !pos.iter().all(|v| v.is_finite()) {
                        return Err(ModelError::invalid("handle position must be finite"));
                    }
                    let co = v3(s.points[*point].co);
                    match side {
                        HandleSide::In => s.points[*point].handle_in = *pos,
                        HandleSide::Out => s.points[*point].handle_out = *pos,
                    }
                    if s.points[*point].handle_type == HandleType::Aligned {
                        let moved = v3(*pos) - co;
                        let dir = moved.normalize();
                        if dir != Vec3::ZERO {
                            match side {
                                HandleSide::In => {
                                    let len = (v3(s.points[*point].handle_out) - co).length();
                                    s.points[*point].handle_out = a3(co - dir * len);
                                }
                                HandleSide::Out => {
                                    let len = (v3(s.points[*point].handle_in) - co).length();
                                    s.points[*point].handle_in = a3(co - dir * len);
                                }
                            }
                        }
                    }
                }
                if matches!(s.points[*point].handle_type, HandleType::Auto | HandleType::Vector) {
                    s.recalc_handles();
                }
                Ok(1)
            }
            EditAction::Join { first, second, close } => {
                if *first >= curve.splines.len() || *second >= curve.splines.len() {
                    return Err(ModelError::invalid("spline index out of range"));
                }
                if *first == *second {
                    curve.splines[*first].closed = true;
                    curve.splines[*first].recalc_handles();
                    return Ok(curve.splines[*first].points.len());
                }
                if curve.splines[*first].closed || curve.splines[*second].closed {
                    return Err(ModelError::invalid("cannot join closed splines"));
                }
                let mut rhs = curve.splines.remove(*second);
                let target_idx = if *second < *first { *first - 1 } else { *first };
                let lhs = &mut curve.splines[target_idx];
                let coincident = lhs
                    .points
                    .last()
                    .zip(rhs.points.first())
                    .is_some_and(|(a, b)| (v3(a.co) - v3(b.co)).length() < 1e-5);
                if coincident {
                    let b_first = rhs.points.remove(0);
                    if let Some(a_last) = lhs.points.last_mut() {
                        a_last.handle_out = b_first.handle_out;
                        a_last.handle_type = HandleType::Free;
                    }
                }
                lhs.points.append(&mut rhs.points);
                if *close {
                    lhs.closed = true;
                }
                lhs.recalc_handles();
                Ok(lhs.points.len())
            }
            EditAction::Split { spline, point, duplicate } => {
                let s = spline_mut(curve, *spline)?;
                let n = s.points.len();
                if *point >= n {
                    return Err(ModelError::invalid("split point index out of range"));
                }
                if s.closed {
                    // Open a closed spline starting at `point`.
                    s.points.rotate_left(*point);
                    s.closed = false;
                    s.recalc_handles();
                    return Ok(curve.splines.len());
                }
                let right = if *duplicate {
                    if *point == 0 || *point + 1 >= n {
                        return Err(ModelError::invalid("duplicate split requires an interior point"));
                    }
                    let mut tail = s.points.split_off(*point + 1);
                    tail.insert(0, s.points[*point].clone());
                    Spline { points: tail, closed: false }
                } else {
                    if *point < 2 || n - *point < 2 {
                        return Err(ModelError::invalid("split must leave at least 2 points in each spline"));
                    }
                    let tail = s.points.split_off(*point);
                    Spline { points: tail, closed: false }
                };
                let mut right = right;
                s.recalc_handles();
                right.recalc_handles();
                curve.splines.insert(*spline + 1, right);
                Ok(curve.splines.len())
            }
            EditAction::Reverse { spline } => {
                let s = spline_mut(curve, *spline)?;
                s.reverse();
                Ok(s.points.len())
            }
            EditAction::Transform { spline, translate, rotate_deg, scale } => {
                if !translate.iter().all(|v| v.is_finite())
                    || !rotate_deg.iter().all(|v| v.is_finite())
                    || !scale.iter().all(|v| v.is_finite())
                {
                    return Err(ModelError::invalid("transform parameters must be finite"));
                }
                let rot = Quat::euler(v3(*rotate_deg));
                let tr = v3(*translate);
                let sc = v3(*scale);
                let xform = |p: [f32; 3]| -> [f32; 3] {
                    let v = v3(p);
                    let scaled = Vec3::new(v.x * sc.x, v.y * sc.y, v.z * sc.z);
                    a3(rot.rotate(scaled) + tr)
                };
                let range = match spline {
                    Some(idx) => {
                        if *idx >= curve.splines.len() {
                            return Err(ModelError::invalid("spline index out of range"));
                        }
                        *idx..(*idx + 1)
                    }
                    None => 0..curve.splines.len(),
                };
                let mut count = 0usize;
                for s in &mut curve.splines[range] {
                    for pt in &mut s.points {
                        pt.co = xform(pt.co);
                        pt.handle_in = xform(pt.handle_in);
                        pt.handle_out = xform(pt.handle_out);
                        count += 1;
                    }
                    s.recalc_handles();
                }
                Ok(count)
            }
            EditAction::Offset { spline, distance, plane_normal, tolerance } => {
                let s = spline_mut(curve, *spline)?;
                let next = s.offset_planar(*distance, *plane_normal, *tolerance)?;
                let pts = next.points.len();
                *s = next;
                Ok(pts)
            }
        }
    }
}

fn spline_mut(curve: &mut Curve, index: usize) -> Result<&mut Spline> {
    curve.splines.get_mut(index).ok_or_else(|| ModelError::invalid(format!("spline index {index} out of range")))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RectProfile {
    pub w: f32,
    pub h: f32,
}

fn default_tube_segments() -> usize {
    16
}
fn default_tube_tolerance() -> f32 {
    1e-3
}
fn default_caps() -> bool {
    true
}

/// Recipe op `"curve_to_mesh"`: sweeps a circular or rectangular tube along a curve using RMF frames.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToMesh {
    pub curve: String,
    pub part: String,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub profile: Option<RectProfile>,
    #[serde(default = "default_tube_segments")]
    pub segments: usize,
    #[serde(default = "default_tube_tolerance")]
    pub tolerance: f32,
    #[serde(default = "default_caps")]
    pub caps: bool,
    #[serde(default)]
    pub width_axis: Option<[f32; 3]>,
    #[serde(default)]
    pub material: u16,
}

impl ToMesh {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        if self.part.trim().is_empty() {
            return Err(ModelError::invalid("curve_to_mesh requires a non-empty part name"));
        }
        let curve = doc
            .curves
            .iter()
            .find(|c| c.name == self.curve)
            .ok_or_else(|| ModelError::not_found(format!("unknown curve '{}'", self.curve)))?
            .clone();

        let profile_2d: Vec<(f32, f32)> = if let Some(rect) = self.profile {
            if !rect.w.is_finite() || !rect.h.is_finite() || rect.w <= 0.0 || rect.h <= 0.0 {
                return Err(ModelError::invalid("rect profile needs positive w and h"));
            }
            let (hw, hh) = (rect.w * 0.5, rect.h * 0.5);
            vec![(hw, -hh), (hw, hh), (-hw, hh), (-hw, -hh)]
        } else {
            let r = self.radius.unwrap_or(0.05);
            if !r.is_finite() || r <= 0.0 || !(3..=256).contains(&self.segments) {
                return Err(ModelError::invalid("curve_to_mesh needs positive radius and 3..256 segments"));
            }
            (0..self.segments)
                .map(|k| {
                    let theta = 2.0 * PI * k as f32 / self.segments as f32;
                    (r * theta.cos(), r * theta.sin())
                })
                .collect()
        };
        let smooth = self.profile.is_none();
        let n = profile_2d.len();
        let mut mesh = BMesh::new();

        for spline in &curve.splines {
            let raw_pts = spline.flatten(self.tolerance)?;
            let mut path = Vec::with_capacity(raw_pts.len());
            for p in raw_pts {
                if path.last().is_none_or(|&prev: &Vec3| (p - prev).length() > 1e-6) {
                    path.push(p);
                }
            }
            if spline.closed && path.len() >= 2 && (path[0] - *path.last().unwrap()).length() <= 1e-6 {
                path.pop();
            }
            let frames = rmf_frames(&path, spline.closed, self.width_axis)?;

            let mut lengths = vec![0.0f32];
            for &[a, b] in path.array_windows() {
                lengths.push(lengths.last().unwrap() + (b - a).length());
            }
            let total_len = if spline.closed {
                lengths.last().unwrap() + (path[0] - *path.last().unwrap()).length()
            } else {
                *lengths.last().unwrap()
            }
            .max(1e-6);

            let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(path.len());
            for (&c, &(_, u, v)) in path.iter().zip(&frames) {
                let mut ring = Vec::with_capacity(n);
                for &(px, py) in &profile_2d {
                    ring.push(mesh.add_vert(c + u * px + v * py));
                }
                rings.push(ring);
            }

            let ring_count = rings.len();
            let band_count = if spline.closed { ring_count } else { ring_count - 1 };
            let uv = |k: usize, y: f32| LoopData {
                uv: Vec2::new(0.02 + 0.96 * k as f32 / n as f32, y),
                ..Default::default()
            };
            for j in 0..band_count {
                let next = (j + 1) % ring_count;
                let v0 = 0.02 + 0.70 * lengths[j] / total_len;
                let v1 = if j + 1 < ring_count { 0.02 + 0.70 * lengths[j + 1] / total_len } else { 0.72 };
                for k in 0..n {
                    let l = (k + 1) % n;
                    let loops = [uv(k, v0), uv(k + 1, v0), uv(k + 1, v1), uv(k, v1)];
                    mesh.add_face(
                        &[rings[j][k], rings[j][l], rings[next][l], rings[next][k]],
                        Some(&loops),
                        self.material,
                        smooth,
                    )?;
                }
                if let Some(seam) = mesh.edge_between(rings[j][0], rings[next][0]) {
                    mesh.edge_mut(seam).unwrap().seam = true;
                }
            }

            if !spline.closed && self.caps {
                let cap_mode = CapMode::Ngon;
                let (t0, _, _) = frames[0];
                let (t1, _, _) = *frames.last().unwrap();
                let start_caps = cap_ring(&mut mesh, &rings[0], cap_mode, -t0, path[0])?;
                mesh.tag_faces("cap_start", &start_caps);
                let end_caps = cap_ring(&mut mesh, rings.last().unwrap(), cap_mode, t1, *path.last().unwrap())?;
                mesh.tag_faces("cap_end", &end_caps);
                for ring in [&rings[0], rings.last().unwrap()] {
                    for k in 0..n {
                        if let Some(e) = mesh.edge_between(ring[k], ring[(k + 1) % n]) {
                            mesh.edge_mut(e).unwrap().seam = true;
                        }
                    }
                }
            }
        }

        let faces = mesh.face_count();
        if let Some(existing) = doc.parts.iter_mut().find(|p| p.name == self.part) {
            existing.mesh = mesh;
        } else {
            doc.parts.push(ModelPart::new(&self.part, mesh));
        }
        Ok(faces)
    }
}
