//! The editor's side of cloth: the Scene view gizmos of cloths and their colliders and the Inspector's tools.

use std::cell::RefCell;

use zengine_cloth::{Attribute, ClothDebug, Preview, Shape};
use zengine_core::{FastMap, ObjectId};
use zengine_engine::PlayState;
use zengine_math::{Color, Vec3};
use zengine_render::Renderer;
use zengine_scene::components::{CLOTH_PRESET_NAMES, Cloth};

use crate::app::EditorApp;
use crate::imtk::ui;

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

    /// Under a Cloth's fields: presets, a restart while playing and what it simulates.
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
}
