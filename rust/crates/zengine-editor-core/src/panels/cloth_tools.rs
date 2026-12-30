//! The editor's side of cloth: the Scene view gizmos of cloths and their colliders and the Inspector's tools.

use std::cell::RefCell;

use zengine_cloth::{Attribute, ClothDebug, Preview, Shape, apply_paint_brush, inspect_paint};
use zengine_core::{FastMap, ObjectId};
use zengine_engine::PlayState;
use zengine_math::{Color, Ray, Vec3};
use zengine_render::Renderer;
use zengine_scene::components::{
    CLOTH_MESH, CLOTH_PAINT_FIXED, CLOTH_PAINT_MOVE, CLOTH_PAINT_NONE, CLOTH_PAINT_OUT, CLOTH_PRESET_NAMES, Cloth,
    DepthCurve,
};

use crate::app::EditorApp;
use crate::imtk::ui;
use crate::panels::canvas_uitk::Canvas;

const COLLIDER: Color = Color::rgba(0.35, 0.95, 0.45, 1.0);
/// Colliders of the selected cloth that live on other objects.
const LISTED: Color = Color::rgba(0.35, 0.95, 0.45, 0.5);
const LINK: Color = Color::rgba(0.55, 0.8, 1.0, 0.75);
/// Past this many particles each is drawn as a cross rather than a ball.
const MANY: usize = 300;
/// Past this many the links between them are left out.
const TOO_MANY_TO_LINK: usize = 5000;

thread_local! {
    /// The edit mode previews by component, kept between frames (building a mesh cloth's takes a while).
    static PREVIEWS: RefCell<FastMap<ObjectId, Preview>> = RefCell::default();
}

/// Two unit vectors at right angles to `axis` and to each other.
fn across(axis: Vec3) -> (Vec3, Vec3) {
    let other = if axis.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP };
    let u = axis.cross(other).normalize();
    (u, axis.cross(u))
}

fn ball(r: &mut Renderer, center: Vec3, radius: f32, color: Color, depth_test: bool, segments: u32) {
    for (u, v) in [(Vec3::RIGHT, Vec3::UP), (Vec3::RIGHT, Vec3::FORWARD), (Vec3::UP, Vec3::FORWARD)] {
        r.draw_circle(center, u, v, radius, color, depth_test, segments);
    }
}

fn collider(r: &mut Renderer, shape: &Shape, color: Color) {
    match *shape {
        Shape::Sphere { center, radius } => ball(r, center, radius, color, true, 32),
        Shape::Capsule { a, b, radius_a, radius_b } => {
            let mut axis = (b - a).normalize();
            if axis == Vec3::ZERO {
                axis = Vec3::UP;
            }
            let (u, v) = across(axis);
            for (p, radius) in [(a, radius_a), (b, radius_b)] {
                r.draw_circle(p, u, v, radius, color, true, 24);
                r.draw_circle(p, u, axis, radius, color, true, 24);
                r.draw_circle(p, v, axis, radius, color, true, 24);
            }
            for side in [u, -u, v, -v] {
                r.draw_line(a + side * radius_a, b + side * radius_b, color, true);
            }
        }
        Shape::Plane { point, normal } => {
            let (u, v) = across(normal);
            for i in -4..=4 {
                let step = i as f32 * 0.25;
                r.draw_line(point + u * step - v, point + u * step + v, color, true);
                r.draw_line(point + v * step - u, point + v * step + u, color, true);
            }
            r.draw_line(point, point + normal * 0.5, color, false);
            r.draw_arrow_head(point + normal * 0.5, normal, 0.1, 0.035, color, false);
        }
    }
}

fn particles(r: &mut Renderer, cloth: &ClothDebug) {
    if cloth.particles.len() <= TOO_MANY_TO_LINK {
        for &[a, b] in &cloth.links {
            r.draw_line(cloth.particles[a as usize].position, cloth.particles[b as usize].position, LINK, false);
        }
    }
    for p in &cloth.particles {
        let color = match p.attribute {
            Attribute::Fixed => Color::rgba(1.0, 0.3, 0.25, 1.0),
            Attribute::Move => Color::rgba(0.35, 1.0, 0.4, 1.0),
            Attribute::Spring => Color::rgba(1.0, 0.85, 0.25, 1.0),
        };
        if cloth.particles.len() > MANY {
            let size = 0.004;
            for axis in [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD] {
                r.draw_line(p.position - axis * size, p.position + axis * size, color, false);
            }
        } else {
            ball(r, p.position, p.radius.max(0.004), color, false, 12);
        }
    }
}

impl EditorApp {
    /// What a cloth is made of: as it runs in play mode, as it would start otherwise.
    fn cloth_particles(&self, component: ObjectId) -> Option<ClothDebug> {
        let scene = self.scene();
        if self.engine.state() != PlayState::Edit {
            return self.engine.cloth().borrow().debug(&scene, component);
        }
        let mut db = self.engine.db().try_borrow_mut().ok()?;
        PREVIEWS.with_borrow_mut(|previews| previews.entry(component).or_default().show(&mut db, &scene, component))
    }

    /// Gizmos of the selected object's cloths (particles, links and colliders) and of its own cloth colliders.
    pub(crate) fn draw_cloth_gizmos(&mut self, r: &mut Renderer, selected: ObjectId, colliders: bool) {
        let (own, cloths) = {
            let scene = self.scene();
            let Some(object) = scene.get(selected) else { return };
            let mut own = Vec::new();
            zengine_cloth::collider_shapes(&scene, selected, &mut own);
            let cloths: Vec<(ObjectId, Vec<Shape>)> = object
                .components()
                .iter()
                .filter_map(|&c| {
                    let cloth = scene.get_as::<Cloth>(c)?;
                    Some((c, zengine_cloth::listed_colliders(&scene, &cloth.colliders)))
                })
                .collect();
            (own, cloths)
        };
        if colliders {
            for shape in &own {
                collider(r, shape, COLLIDER);
            }
        }
        for (component, listed) in cloths {
            if colliders {
                for shape in &listed {
                    collider(r, shape, LISTED);
                }
            }
            if let Some(cloth) = self.cloth_particles(component) {
                particles(r, &cloth);
            }
        }
    }

    /// Interactive Scene view pin-painting brush for mesh cloths in Edit mode; returns true when it owns the mouse.
    pub(crate) fn cloth_paint_frame(&mut self, dl: &Canvas, sel: Option<ObjectId>, ray: &Ray) -> bool {
        let Some(sel) = sel else { return false };
        if !self.views.scene_view.cloth_paint
            || !self.scene_hovered
            || self.camera_drag != 0
            || dl.alt
            || !self.editing()
        {
            return false;
        }
        let Some(cid) = ({
            let scene = self.scene();
            scene
                .find_component::<Cloth>(sel)
                .filter(|&id| scene.get_as::<Cloth>(id).is_some_and(|c| c.cloth_type == CLOTH_MESH))
        }) else {
            return false;
        };
        let inspected = {
            let scene = self.scene();
            let Some(cloth) = scene.get_as::<Cloth>(cid) else { return false };
            let Ok(mut db) = self.engine.db().try_borrow_mut() else { return false };
            inspect_paint(&mut db, &scene, sel, cloth)
        };
        let Some((vertices, triangles)) = inspected else { return false };
        if let Some(r) = self.renderer.as_mut() {
            for v in &vertices {
                let color = match v.state {
                    CLOTH_PAINT_FIXED => Color::rgba(1.0, 0.3, 0.25, 1.0),
                    CLOTH_PAINT_MOVE => Color::rgba(0.35, 1.0, 0.4, 1.0),
                    _ => Color::rgba(0.55, 0.55, 0.55, 0.7),
                };
                let s = 0.004;
                for axis in [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD] {
                    r.draw_line(v.position - axis * s, v.position + axis * s, color, false);
                }
            }
        }
        let dir = ray.dir.normalize();
        let hit = ray_triangle_hit(ray.origin, dir, &vertices, &triangles).or_else(|| {
            let r_pick = (self.workspace.panels.cloth_brush_radius * 1.5).max(0.05);
            vertices
                .iter()
                .filter_map(|v| {
                    let to = v.position - ray.origin;
                    let proj = to.dot(dir);
                    if proj <= 0.0 {
                        return None;
                    }
                    let dist2 = (to - dir * proj).dot(to - dir * proj);
                    (dist2 <= r_pick * r_pick).then_some((proj, v.position))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, p)| p)
        });
        let Some(center) = hit else { return true };
        let radius = self.workspace.panels.cloth_brush_radius.max(0.01);
        let brush_color = match self.workspace.panels.cloth_brush_mode {
            0 => Color::rgba(1.0, 0.35, 0.25, 1.0),
            1 => Color::rgba(0.35, 1.0, 0.45, 1.0),
            2 => Color::rgba(0.65, 0.65, 0.65, 1.0),
            _ => Color::rgba(1.0, 1.0, 1.0, 1.0),
        };
        if let Some(r) = self.renderer.as_mut() {
            ball(r, center, radius, brush_color, false, 28);
        }
        if dl.down(0) {
            let value = match self.workspace.panels.cloth_brush_mode {
                0 => CLOTH_PAINT_FIXED,
                1 => CLOTH_PAINT_MOVE,
                2 => CLOTH_PAINT_OUT,
                _ => CLOTH_PAINT_NONE,
            };
            let changed = {
                let Ok(mut db) = self.engine.db().try_borrow_mut() else { return true };
                let scene = self.scene();
                let mut clone = match scene.get_as::<Cloth>(cid) {
                    Some(c) => c.clone(),
                    None => return true,
                };
                if apply_paint_brush(&mut db, &scene, sel, &mut clone, center, radius, value) {
                    drop(scene);
                    if let Some(c) = self.scene_mut().get_as_mut::<Cloth>(cid) {
                        c.paint_mask = clone.paint_mask;
                    }
                    true
                } else {
                    false
                }
            };
            if changed {
                self.mark_changed("Paint Cloth Pins");
            }
        }
        true
    }

    /// Under a Cloth's fields: presets, pin paint brush, depth curves, restart while playing and what it simulates.
    pub(crate) fn draw_cloth_extras(&mut self, component: ObjectId) {
        ui::spacing();
        let mut preset = 0;
        let items: Vec<&str> = std::iter::once("Choose...").chain(CLOTH_PRESET_NAMES.iter().copied()).collect();
        if ui::combo("Apply Preset", &mut preset, &items)
            && let Some(&name) = items.get(preset.max(0) as usize).filter(|_| preset > 0)
        {
            if let Some(cloth) = self.scene_mut().get_as_mut::<Cloth>(component) {
                cloth.apply_preset(name);
            }
            self.mark_changed("Apply Cloth Preset");
        }
        let is_mesh = self.scene().get_as::<Cloth>(component).is_some_and(|c| c.cloth_type == CLOTH_MESH);
        if is_mesh && self.engine.state() == PlayState::Edit {
            ui::checkbox("Paint Pins in Scene view", &mut self.views.scene_view.cloth_paint);
            if self.views.scene_view.cloth_paint {
                ui::combo(
                    "Brush Mode",
                    &mut self.workspace.panels.cloth_brush_mode,
                    &["Pin (Fixed)", "Simulate (Move)", "Exclude (Out)", "Erase (Default)"],
                );
                ui::slider_float("Brush Radius", &mut self.workspace.panels.cloth_brush_radius, 0.01, 1.0);
                if ui::button("Clear Painted Pins") {
                    if let Some(c) = self.scene_mut().get_as_mut::<Cloth>(component) {
                        c.paint_mask.clear();
                    }
                    self.mark_changed("Clear Cloth Pins");
                }
            }
        }
        self.draw_cloth_curve_editor(component);
        if self.engine.state() != PlayState::Edit {
            if ui::button("Reset Cloth")
                && let Some(cloth) = self.scene_mut().get_as_mut::<Cloth>(component)
            {
                cloth.commands.reset = true;
            }
            let count = self.engine.cloth().borrow().particle_count(component);
            ui::text_disabled(&format!("{count} particles"));
        } else {
            match self.cloth_particles(component) {
                Some(c) => ui::text_disabled(&format!("{} particles, {} links", c.particles.len(), c.links.len())),
                None => ui::text_disabled("Nothing to simulate: set the root bones or the renderer."),
            }
        }
    }

    fn draw_cloth_curve_editor(&mut self, component: ObjectId) {
        ui::separator_text("Depth Curves");
        ui::combo(
            "Parameter",
            &mut self.workspace.panels.cloth_curve_slot,
            &["Restoration", "Radius", "Damping", "Inertia", "Max Distance"],
        );
        let slot = self.workspace.panels.cloth_curve_slot.clamp(0, 4);
        let (mut curve, base_end) = {
            let scene = self.scene();
            let Some(cloth) = scene.get_as::<Cloth>(component) else { return };
            match slot {
                0 => (cloth.restoration_curve.clone(), (1.0, cloth.restoration_tip)),
                1 => (cloth.radius_curve.clone(), (1.0, cloth.radius_tip)),
                2 => (cloth.damping_curve.clone(), (1.0, 1.0)),
                3 => (cloth.inertia_curve.clone(), (1.0 - cloth.depth_inertia, 1.0)),
                _ => (cloth.max_distance_curve.clone(), (0.0, 1.0)),
            }
        };
        let mut changed = false;
        if ui::button("Linear") {
            curve = DepthCurve::linear(base_end.0, base_end.1);
            changed = true;
        }
        ui::same_line();
        if ui::button("Ease In") {
            curve = DepthCurve::ease_in(base_end.0, base_end.1);
            changed = true;
        }
        ui::same_line();
        if ui::button("Ease Out") {
            curve = DepthCurve::ease_out(base_end.0, base_end.1);
            changed = true;
        }
        ui::same_line();
        if ui::button("S-Curve") {
            curve = DepthCurve::s_curve(base_end.0, base_end.1);
            changed = true;
        }
        ui::same_line();
        if ui::button("Reset##curve") {
            curve.keys.clear();
            changed = true;
        }
        if curve.is_empty() {
            ui::text_disabled("Linear (no curve override)");
        } else {
            let mut remove = None;
            for idx in 0..curve.keys.len() {
                let (mut t, mut v) = curve.keys[idx];
                if ui::drag_float(&format!("t{idx}##ct"), &mut t, 0.0, 1.0) {
                    curve.keys[idx].0 = t.clamp(0.0, 1.0);
                    curve.keys.sort_by(|a, b| a.0.total_cmp(&b.0));
                    changed = true;
                }
                ui::same_line();
                if ui::drag_float(&format!("v{idx}##cv"), &mut v, 0.0, 5.0) {
                    if idx < curve.keys.len() {
                        curve.keys[idx].1 = v.max(0.0);
                    }
                    changed = true;
                }
                ui::same_line();
                if ui::button(&format!("x##cr{idx}")) {
                    remove = Some(idx);
                }
            }
            if let Some(idx) = remove {
                curve.keys.remove(idx);
                changed = true;
            }
            if ui::button("+ Key##ck") {
                curve.set_key(0.5, curve.evaluate(0.5, base_end.0, base_end.1));
                changed = true;
            }
        }
        if changed {
            if let Some(cloth) = self.scene_mut().get_as_mut::<Cloth>(component) {
                match slot {
                    0 => cloth.restoration_curve = curve,
                    1 => cloth.radius_curve = curve,
                    2 => cloth.damping_curve = curve,
                    3 => cloth.inertia_curve = curve,
                    _ => cloth.max_distance_curve = curve,
                }
            }
            self.mark_changed("Edit Cloth Depth Curve");
        }
    }
}

fn ray_triangle_hit(
    origin: Vec3,
    dir: Vec3,
    vertices: &[zengine_cloth::PaintVertex],
    tris: &[[u32; 3]],
) -> Option<Vec3> {
    let mut best_t = f32::MAX;
    for &[i0, i1, i2] in tris {
        let (p0, p1, p2) =
            (vertices[i0 as usize].position, vertices[i1 as usize].position, vertices[i2 as usize].position);
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-7 {
            continue;
        }
        let inv = 1.0 / det;
        let tvec = origin - p0;
        let u = tvec.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            continue;
        }
        let q = tvec.cross(e1);
        let v = dir.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            continue;
        }
        let t = e2.dot(q) * inv;
        if t > 0.0 && t < best_t {
            best_t = t;
        }
    }
    (best_t < f32::MAX).then(|| origin + dir * best_t)
}
