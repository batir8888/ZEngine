//! Coarse alignment before local silhouette edits. A translation and a
//! linear map inferred from all screen-space extents preserve the interior
//! surface, including its unconstrained depth on a single orthographic view.
use super::{
    PixelLength, Request,
    field::{Observation, View},
};
use crate::{
    BMesh,
    calibration::System,
    surface_tools::{v, xyz},
};
use zengine_math::{Vec2, Vec3};

struct Box2 {
    min: [f32; 2],
    max: [f32; 2],
}
impl Box2 {
    fn new() -> Self {
        Self { min: [f32::INFINITY; 2], max: [f32::NEG_INFINITY; 2] }
    }
    fn include(&mut self, point: Vec2) {
        for (i, p) in [point.x, point.y].into_iter().enumerate() {
            self.min[i] = self.min[i].min(p);
            self.max[i] = self.max[i].max(p);
        }
    }
}

pub(super) fn estimate(req: &Request, mesh: &BMesh, views: &[View], observed: &[Observation]) -> Option<Vec<Vec3>> {
    if observed.iter().any(|o| o.contour.is_empty() || !o.landmarks.is_empty()) {
        return None;
    }
    let center = mesh.bounds().center();
    let mut system: [System<3>; 4] = std::array::from_fn(|_| System::new());
    let mut weight = 0.;
    let mut residual = 0f32;
    for (view, obs) in views.iter().zip(observed) {
        let cam = &view.cam;
        // A non-linear lens does not admit a global screen-space affine fit.
        if !cam.lens.standard() {
            return None;
        }
        let size = view.size as f32;
        let mut current = Box2::new();
        let mut visible = Box2::new();
        let mut desired = Box2::new();
        for id in mesh.vert_ids() {
            current.include(view.project(mesh.pos(id)).ok()?);
        }
        for mark in &obs.contour {
            visible.include(mark.pixel);
            desired.include(mark.pixel + mark.shift);
        }
        let rel = center - cam.eye;
        for (i, axis) in [cam.right, -cam.up].into_iter().enumerate() {
            let a = current.min[i];
            let b = current.max[i];
            let u = desired.min[i] - 0.5;
            let w = desired.max[i] + 0.5;
            // Do not infer scale from an edge clipped by the film or by a
            // foreground occluder. Only reliable axes enter the system.
            if a < 0.
                || b > size
                || u < 1.
                || w > size - 1.
                || b - a < 2.
                || w - u < 2.
                || (visible.min[i] - a).abs() > 1.5
                || (visible.max[i] - b).abs() > 1.5
            {
                continue;
            }
            let scale = (w - u) / (b - a) - 1.;
            let offset = (u + w - a - b) * 0.5;
            let shift = offset + scale * (size - a - b) * 0.5;
            let (translation, linear) = if cam.ortho {
                (scale * axis.dot(rel) + shift * 2. * cam.half_extent / size, axis * scale)
            } else {
                let gradient = axis * scale + cam.forward * (shift * 2. * cam.fov_tan / size);
                (gradient.dot(rel), gradient)
            };
            for (sys, value) in system.iter_mut().zip([translation, linear.x, linear.y, linear.z]) {
                sys.add(xyz(axis).map(f64::from), value as f64, view.weight as f64);
            }
            weight += view.weight as f64;
            residual = residual.max((a - u).abs()).max((b - w).abs());
        }
    }
    if weight == 0. || residual <= req.tolerance_px.max(0.5) {
        return None;
    }
    let mut transform = [Vec3::ZERO; 4];
    for (sys, column) in system.into_iter().zip(&mut transform) {
        let mut sys = sys;
        for axis in [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD] {
            sys.add(xyz(axis).map(f64::from), 0., weight * 1e-5);
        }
        *column = v(sys.solve(0.)?.map(|a| a as f32));
    }
    let [t, x, y, z] = transform;
    let mut field = vec![Vec3::ZERO; mesh.vert_slots()];
    let mut max_step = 0f32;
    for id in mesh.vert_ids() {
        let p = mesh.pos(id);
        let q = p - center;
        let delta = t + x * q.x + y * q.y + z * q.z;
        if !delta.length().is_finite() {
            return None;
        }
        field[id.0 as usize] = delta;
        for view in views {
            let d = view.project(p + delta).ok()? - view.project(p).ok()?;
            max_step = max_step.max(d.length());
        }
    }
    if max_step <= req.tolerance_px {
        return None;
    }
    // Scale the entire map, never clamp vertices independently.
    if max_step > req.max_step_px {
        for d in &mut field {
            *d *= req.max_step_px / max_step;
        }
    }
    Some(field)
}
