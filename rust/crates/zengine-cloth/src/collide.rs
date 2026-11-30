//! Colliders in world space and how particles and segments get out of them.

use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::{ClothCapsuleCollider, ClothPlaneCollider, ClothSphereCollider};

use crate::math::orthogonal;

/// A collider at one instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Sphere {
        center: Vec3,
        radius: f32,
    },
    /// Between the centres of its end balls; the radius changes evenly from one to the other.
    Capsule {
        a: Vec3,
        b: Vec3,
        radius_a: f32,
        radius_b: f32,
    },
    /// Everything behind the plane is inside; `normal` is a unit vector.
    Plane {
        point: Vec3,
        normal: Vec3,
    },
}

/// A particle pushed out of a collider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Contact {
    /// From the collider to the particle, unit.
    pub normal: Vec3,
    /// How far along `normal` it has to move.
    pub depth: f32,
    /// Where on the collider (for its motion).
    pub at: Vec3,
}

/// A segment touching a collider: `along` of the way from its first end to its second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SegmentContact {
    pub along: f32,
    pub contact: Contact,
}

/// A ball of `radius` at `center` against a point of radius `r`.
fn ball(center: Vec3, radius: f32, p: Vec3, r: f32) -> Option<Contact> {
    let d = p - center;
    let reach = radius + r;
    let sq = d.dot(d);
    if sq >= reach * reach {
        return None;
    }
    let dist = sq.sqrt();
    // A particle at the very centre leaves upwards.
    let normal = if dist > 1e-6 { d / dist } else { Vec3::UP };
    Some(Contact { normal, depth: reach - dist, at: center + normal * radius })
}

/// How far along `a`..`b` the point nearest to `p` is.
fn along_segment(a: Vec3, b: Vec3, p: Vec3) -> f32 {
    let ab = b - a;
    let sq = ab.dot(ab);
    if sq > 1e-12 { ((p - a).dot(ab) / sq).clamp(0.0, 1.0) } else { 0.0 }
}

/// How far along each segment their closest points are (Ericson, "Real-Time Collision Detection" 5.1.9).
pub(crate) fn closest_on_segments(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (f32, f32) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    if a <= 1e-12 && e <= 1e-12 {
        return (0.0, 0.0);
    }
    if a <= 1e-12 {
        return (0.0, (f / e).clamp(0.0, 1.0));
    }
    let c = d1.dot(r);
    if e <= 1e-12 {
        return ((-c / a).clamp(0.0, 1.0), 0.0);
    }
    let b = d1.dot(d2);
    let denom = a * e - b * b;
    let mut s = if denom > 1e-12 { ((b * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
    let mut t = (b * s + f) / e;
    if t < 0.0 {
        t = 0.0;
        s = (-c / a).clamp(0.0, 1.0);
    } else if t > 1.0 {
        t = 1.0;
        s = ((b - c) / a).clamp(0.0, 1.0);
    }
    (s, t)
}

impl Shape {
    /// A box around everything inside the shape (a plane's reaches everywhere): what lies outside it cannot touch.
    pub(crate) fn bounds(&self) -> (Vec3, Vec3) {
        let around = |c: Vec3, r: f32| (c - Vec3::new(r, r, r), c + Vec3::new(r, r, r));
        match *self {
            Shape::Sphere { center, radius } => around(center, radius),
            Shape::Capsule { a, b, radius_a, radius_b } => {
                let ((a0, a1), (b0, b1)) = (around(a, radius_a), around(b, radius_b));
                (a0.min(b0), a1.max(b1))
            }
            Shape::Plane { .. } => (Vec3::new(f32::MIN, f32::MIN, f32::MIN), Vec3::new(f32::MAX, f32::MAX, f32::MAX)),
        }
    }

    /// The push that takes a particle of radius `r` at `p` out; None when it is outside.
    pub(crate) fn touch_point(&self, p: Vec3, r: f32) -> Option<Contact> {
        match *self {
            Shape::Sphere { center, radius } => ball(center, radius, p, r),
            Shape::Capsule { a, b, radius_a, radius_b } => {
                let t = along_segment(a, b, p);
                let center = a.lerp(b, t);
                let radius = radius_a + (radius_b - radius_a) * t;
                let d = p - center;
                if d.dot(d) > 1e-12 {
                    ball(center, radius, p, r)
                } else {
                    let axis = (b - a).normalize();
                    let normal = if axis == Vec3::ZERO { Vec3::UP } else { orthogonal(axis) };
                    Some(Contact { normal, depth: radius + r, at: center + normal * radius })
                }
            }
            Shape::Plane { point, normal } => {
                let height = (p - point).dot(normal);
                (height < r).then(|| Contact { normal, depth: r - height, at: p - normal * height })
            }
        }
    }

    /// The same for the segment `p0`..`p1` whose radius goes from `r0` to `r1`: the place that is deepest inside.
    pub(crate) fn touch_segment(&self, p0: Vec3, p1: Vec3, r0: f32, r1: f32) -> Option<SegmentContact> {
        let along = match *self {
            Shape::Sphere { center, .. } => along_segment(p0, p1, center),
            Shape::Capsule { a, b, .. } => closest_on_segments(p0, p1, a, b).0,
            Shape::Plane { point, normal } => {
                if (p0 - point).dot(normal) - r0 <= (p1 - point).dot(normal) - r1 {
                    0.0
                } else {
                    1.0
                }
            }
        };
        let contact = self.touch_point(p0.lerp(p1, along), r0 + (r1 - r0) * along)?;
        Some(SegmentContact { along, contact })
    }

    /// How fast the collider moves at `at`, having been `before` a step of `dt` ago.
    pub(crate) fn velocity_at(&self, before: &Shape, at: Vec3, dt: f32) -> Vec3 {
        let moved = match (*self, *before) {
            (Shape::Sphere { center, .. }, Shape::Sphere { center: old, .. }) => center - old,
            (Shape::Capsule { a, b, .. }, Shape::Capsule { a: old_a, b: old_b, .. }) => {
                (a - old_a).lerp(b - old_b, along_segment(a, b, at))
            }
            (Shape::Plane { point, normal }, Shape::Plane { point: old, .. }) => normal * (point - old).dot(normal),
            _ => Vec3::ZERO,
        };
        moved / dt
    }

    /// The shape the share `t` of the way from `from` to `to`.
    pub(crate) fn between(from: &Shape, to: &Shape, t: f32) -> Shape {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        match (*from, *to) {
            (Shape::Sphere { center: c0, radius: r0 }, Shape::Sphere { center: c1, radius: r1 }) => {
                Shape::Sphere { center: c0.lerp(c1, t), radius: mix(r0, r1) }
            }
            (
                Shape::Capsule { a: a0, b: b0, radius_a: ra0, radius_b: rb0 },
                Shape::Capsule { a: a1, b: b1, radius_a: ra1, radius_b: rb1 },
            ) => Shape::Capsule {
                a: a0.lerp(a1, t),
                b: b0.lerp(b1, t),
                radius_a: mix(ra0, ra1),
                radius_b: mix(rb0, rb1),
            },
            (Shape::Plane { point: p0, normal: n0 }, Shape::Plane { point: p1, normal: n1 }) => {
                let normal = n0.lerp(n1, t).normalize();
                Shape::Plane { point: p0.lerp(p1, t), normal: if normal == Vec3::ZERO { n1 } else { normal } }
            }
            _ => *to,
        }
    }
}

/// Appends the cloth colliders of object `go` (enabled components), in world space.
pub fn collider_shapes(scene: &Scene, go: ObjectId, out: &mut Vec<Shape>) {
    let Some(object) = scene.get(go) else { return };
    for &id in object.components() {
        let Some(entry) = scene.component(id).filter(|e| e.enabled) else { continue };
        if let Some(c) = entry.data.downcast_ref::<ClothSphereCollider>() {
            let world = scene.local_to_world(go);
            let s = scene.lossy_scale(go);
            let scale = s.x.abs().max(s.y.abs()).max(s.z.abs());
            out.push(Shape::Sphere { center: world.transform_point(c.center), radius: c.radius.max(0.0) * scale });
        } else if let Some(c) = entry.data.downcast_ref::<ClothCapsuleCollider>() {
            let world = scene.local_to_world(go);
            let s = scene.lossy_scale(go);
            let s = Vec3::new(s.x.abs(), s.y.abs(), s.z.abs());
            let (axis, along, across) = match c.direction {
                0 => (Vec3::RIGHT, s.x, s.y.max(s.z)),
                2 => (Vec3::FORWARD, s.z, s.x.max(s.y)),
                _ => (Vec3::UP, s.y, s.x.max(s.z)),
            };
            let radius_a = c.radius.max(0.0) * across;
            let radius_b = if c.end_radius > 0.0 { c.end_radius * across } else { radius_a };
            let center = world.transform_point(c.center);
            let dir = world.transform_dir(axis).normalize();
            let half = c.height.max(0.0) * along * 0.5;
            out.push(Shape::Capsule {
                a: center - dir * (half - radius_a).max(0.0),
                b: center + dir * (half - radius_b).max(0.0),
                radius_a,
                radius_b,
            });
        } else if let Some(c) = entry.data.downcast_ref::<ClothPlaneCollider>() {
            let point = scene.local_to_world(go).transform_point(c.center);
            out.push(Shape::Plane { point, normal: scene.up(go).normalize() });
        }
    }
}

/// The shapes of the colliders a cloth names ([`gather`]).
pub fn listed_colliders(scene: &Scene, listed: &[ObjectId]) -> Vec<Shape> {
    let mut out = Vec::new();
    gather(scene, listed, &mut out);
    out
}

/// The colliders a cloth names: those of each listed object, or without any on it, of all the objects below it.
pub(crate) fn gather(scene: &Scene, listed: &[ObjectId], out: &mut Vec<Shape>) {
    out.clear();
    let mut stack = Vec::new();
    for &go in listed {
        if go == 0 || !scene.is_alive(go) || !scene.active_in_hierarchy(go) {
            continue;
        }
        let before = out.len();
        collider_shapes(scene, go, out);
        if out.len() > before {
            continue;
        }
        stack.extend(scene.transform(go).children().iter().rev());
        while let Some(child) = stack.pop() {
            if scene.get(child).is_some_and(|g| g.active_self()) {
                collider_shapes(scene, child, out);
                stack.extend(scene.transform(child).children().iter().rev());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    #[test]
    fn points_leave_every_shape() {
        let sphere = Shape::Sphere { center: Vec3::ZERO, radius: 1.0 };
        let c = sphere.touch_point(v(0.0, 0.5, 0.0), 0.1).expect("inside");
        assert!((c.depth - 0.6).abs() < 1e-5 && c.normal == v(0.0, 1.0, 0.0) && c.at == v(0.0, 1.0, 0.0));
        assert!(sphere.touch_point(v(0.0, 1.2, 0.0), 0.1).is_none());
        assert!((sphere.touch_point(Vec3::ZERO, 0.0).expect("centre").depth - 1.0).abs() < 1e-5);

        // A capsule from radius 0.5 to 0.1: the radius in between follows.
        let capsule = Shape::Capsule { a: Vec3::ZERO, b: v(0.0, 2.0, 0.0), radius_a: 0.5, radius_b: 0.1 };
        let c = capsule.touch_point(v(0.2, 1.0, 0.0), 0.0).expect("inside");
        assert!((c.depth - 0.1).abs() < 1e-5);
        assert!(capsule.touch_point(v(0.2, 2.0, 0.0), 0.0).is_none());
        let on_axis = capsule.touch_point(v(0.0, 1.0, 0.0), 0.0).expect("on the axis");
        assert!(on_axis.normal.dot(v(0.0, 1.0, 0.0)).abs() < 1e-5 && (on_axis.depth - 0.3).abs() < 1e-5);

        let floor = Shape::Plane { point: Vec3::ZERO, normal: Vec3::UP };
        let c = floor.touch_point(v(3.0, -0.5, 1.0), 0.1).expect("below");
        assert!((c.depth - 0.6).abs() < 1e-5 && c.at == v(3.0, 0.0, 1.0));
        assert!(floor.touch_point(v(0.0, 0.2, 0.0), 0.1).is_none());
    }

    #[test]
    fn segments_are_caught_between_their_ends() {
        let sphere = Shape::Sphere { center: Vec3::ZERO, radius: 0.5 };
        let hit = sphere.touch_segment(v(-1.0, 0.2, 0.0), v(1.0, 0.2, 0.0), 0.0, 0.0).expect("crosses");
        assert!((hit.along - 0.5).abs() < 1e-5 && (hit.contact.depth - 0.3).abs() < 1e-5);
        assert!(sphere.touch_segment(v(-1.0, 0.9, 0.0), v(1.0, 0.9, 0.0), 0.0, 0.0).is_none());
        let capsule = Shape::Capsule { a: v(0.0, -1.0, 0.0), b: v(0.0, 1.0, 0.0), radius_a: 0.5, radius_b: 0.5 };
        let hit = capsule.touch_segment(v(-1.0, 0.5, 0.3), v(1.0, 0.5, 0.3), 0.0, 0.0).expect("crosses");
        assert!((hit.along - 0.5).abs() < 1e-5 && (hit.contact.depth - 0.2).abs() < 1e-5);
        assert_eq!(closest_on_segments(Vec3::ZERO, Vec3::ZERO, v(1.0, 0.0, 0.0), v(1.0, 0.0, 0.0)), (0.0, 0.0));
    }

    #[test]
    fn moving_colliders_have_a_velocity() {
        let before = Shape::Capsule { a: Vec3::ZERO, b: v(0.0, 2.0, 0.0), radius_a: 0.1, radius_b: 0.1 };
        let after = Shape::Capsule { a: Vec3::ZERO, b: v(1.0, 2.0, 0.0), radius_a: 0.1, radius_b: 0.1 };
        let speed = after.velocity_at(&before, v(0.5, 1.0, 0.0), 0.5);
        assert!((speed.x - 1.0).abs() < 0.2 && speed.y.abs() < 1e-5);
        let mid = Shape::between(&before, &after, 0.5);
        assert!(matches!(mid, Shape::Capsule { b, .. } if (b.x - 0.5).abs() < 1e-6));
    }
}
