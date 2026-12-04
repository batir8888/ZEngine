//! Cloth against cloth. A cloth keeps its own surface apart from itself (self collision) and stays off the
//! surfaces of the cloths it lists as colliders, which do not yield to it: particles from triangles, and where chains
//! span no surface, segments from segments. A contact keeps each side where it was when the step began.

use zengine_math::Vec3;

use crate::collide::{Contact, closest_on_segments};
use crate::grid::{Bounds, Grid, overlap};
use crate::solver::{Particles, Topology};

/// Times the contacts of a step are gone over.
const ITERATIONS: usize = 2;
/// The share of the way a pass pushes: all of it lets contacts that disagree (layers piled on a floor) trade places
/// step after step.
const RELAXATION: f32 = 0.8;

/// Another cloth as it is at the end of a step, at its start, and in its animated pose.
pub(crate) struct Surface<'a> {
    pub now: &'a [Vec3],
    pub before: &'a [Vec3],
    pub base: &'a [Vec3],
    pub topology: &'a Topology,
}

/// A triangle or a segment of a cloth: body 0 is the cloth being solved, the others its [`Surface`]s.
#[derive(Clone, Copy, Debug)]
struct Prim {
    body: u32,
    index: u32,
}

/// Two things that came close, and the distance they are to keep.
#[derive(Clone, Copy, Debug)]
struct Pair {
    first: Prim,
    second: Prim,
    /// The first is a particle (its body and number) against a triangle; otherwise both are segments.
    point: bool,
    /// Only enforce edge-edge contacts at interior segment crossings (`triangles` non-empty on both sides).
    interior_only: bool,
    keep: f32,
}

/// What a pair keeps whose animated pose has it `posed` apart: nothing when that is within the thickness (the
/// pose means it so), else the thickness, and less for pairs that start only just beyond it.
fn kept(posed: f32, thickness: f32) -> Option<f32> {
    (posed >= thickness).then(|| thickness.min(posed * 0.8))
}

/// Which particles each one is tied to, by a link or as corners of a triangle.
#[derive(Default, Debug)]
struct Neighbours {
    starts: Vec<u32>,
    list: Vec<u32>,
}

impl Neighbours {
    fn of(t: &Topology) -> Neighbours {
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for l in &t.links {
            pairs.extend([(l.a, l.b), (l.b, l.a)]);
        }
        for &[a, b, c] in &t.triangles {
            pairs.extend([(a, b), (b, a), (b, c), (c, b), (c, a), (a, c)]);
        }
        pairs.sort_unstable();
        pairs.dedup();
        let mut starts = vec![0u32; t.len() + 1];
        for &(a, _) in &pairs {
            starts[a as usize + 1] += 1;
        }
        for i in 0..t.len() {
            starts[i + 1] += starts[i];
        }
        Neighbours { starts, list: pairs.into_iter().map(|(_, b)| b).collect() }
    }

    fn tied(&self, a: u32, b: u32) -> bool {
        let own = &self.list[self.starts[a as usize] as usize..self.starts[a as usize + 1] as usize];
        own.binary_search(&b).is_ok()
    }
}

/// Where the bodies of a contact pass are.
struct World<'a, 'b> {
    own: &'a Topology,
    base: &'a [Vec3],
    surfaces: &'a [Surface<'b>],
    /// The motion of the step common to everything (the character running). Starts are taken this much further:
    /// contacts are about motion against each other, and what is common to both sides changes none of them, only
    /// how large the boxes they are searched in become.
    drift: Vec3,
}

impl World<'_, '_> {
    fn topology(&self, body: u32) -> &Topology {
        match body {
            0 => self.own,
            k => self.surfaces[k as usize - 1].topology,
        }
    }

    fn now(&self, p: &Particles, body: u32, i: u32) -> Vec3 {
        match body {
            0 => p.positions[i as usize],
            k => self.surfaces[k as usize - 1].now[i as usize],
        }
    }

    /// Where the step began, moved along by the drift.
    fn before(&self, p: &Particles, body: u32, i: u32) -> Vec3 {
        self.drift
            + match body {
                0 => p.start[i as usize],
                k => self.surfaces[k as usize - 1].before[i as usize],
            }
    }

    fn pose(&self, body: u32, i: u32) -> Vec3 {
        match body {
            0 => self.base[i as usize],
            k => self.surfaces[k as usize - 1].base[i as usize],
        }
    }

    /// How easily a contact moves a particle: other cloths do not yield.
    fn weight(&self, body: u32, i: u32) -> f32 {
        if body == 0 { self.own.inverse_mass(i as usize) } else { 0.0 }
    }

    /// The box around the points `list` of `body`, over the step.
    fn swept<const N: usize>(&self, p: &Particles, body: u32, list: [u32; N]) -> Bounds {
        let first = self.now(p, body, list[0]);
        list.iter().fold((first, first), |(low, high), &i| {
            let (a, b) = (self.now(p, body, i), self.before(p, body, i));
            (low.min(a).min(b), high.max(a).max(b))
        })
    }
}

/// The point of the triangle `a` `b` `c` nearest to `p` and its weights of the corners (Ericson 5.1.5).
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }
    let denom = va + vb + vc;
    if denom.abs() <= 1e-20 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let (v, w) = (vb / denom, vc / denom);
    (a + ab * v + ac * w, [1.0 - v - w, v, w])
}

fn face_normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a).normalize()
}

/// Whether the foot of `p` on the triangle's plane lies in it (or just past its edges).
fn over_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> bool {
    let n = (b - a).cross(c - a);
    let sq = n.dot(n);
    if sq <= 1e-20 {
        return false;
    }
    let share = |u: Vec3, v: Vec3| (v - u).cross(p - u).dot(n) / sq;
    share(a, b) >= -0.05 && share(b, c) >= -0.05 && share(c, a) >= -0.05
}

/// The push of one contact: along `normal` by `depth`.
struct Push {
    normal: Vec3,
    depth: f32,
}

/// Keeps a particle `thickness` from a triangle, on the side it began the step on.
fn point_push(point: [Vec3; 3], triangle: [[Vec3; 3]; 3], thickness: f32) -> Option<(Push, [f32; 3])> {
    let [now, before, pose] = point;
    let [tri, tri_before, tri_pose] = triangle;
    let n = face_normal(tri);
    let n_before = face_normal(tri_before);
    if n == Vec3::ZERO || n_before == Vec3::ZERO {
        return None;
    }
    let height = (now - tri[0]).dot(n);
    let height_before = (before - tri_before[0]).dot(n_before);
    // The side it was on; lying in the surface then, the side the animated pose has it on.
    let side = if height_before.abs() > thickness * 0.25 {
        height_before.signum()
    } else {
        let posed = (pose - tri_pose[0]).dot(face_normal(tri_pose));
        let by = if posed.abs() > 1e-5 { posed } else { height };
        if by < 0.0 { -1.0 } else { 1.0 }
    };
    let (nearest, weights) = closest_on_triangle(now, tri[0], tri[1], tri[2]);
    let away = now - nearest;
    let distance = away.length();
    // Through the triangle (not past its rim) during the step.
    let crossed = side * height < 0.0 && height_before * height < 0.0 && {
        let t = height_before / (height_before - height);
        let at: [Vec3; 3] = std::array::from_fn(|i| tri_before[i].lerp(tri[i], t));
        over_triangle(before.lerp(now, t), at)
    };
    let inside = weights.iter().all(|&w| w > 1e-4);
    let (normal, depth) = if crossed || (inside && distance < thickness) {
        (n * side, thickness - side * height)
    } else if distance < thickness && side * height >= 0.0 {
        // By an edge or a corner: away from it.
        (if distance > 1e-6 { away / distance } else { n * side }, thickness - distance)
    } else {
        return None;
    };
    (depth > 0.0).then_some((Push { normal, depth }, weights))
}

/// Keeps two segments `thickness` apart, each on the side it began the step on. With the push of the first (the
/// second goes the other way): how far along each segment they are nearest.
fn segment_push(
    one: [[Vec3; 2]; 3],
    other: [[Vec3; 2]; 3],
    thickness: f32,
    interior_only: bool,
) -> Option<(Push, f32, f32)> {
    let [a, a_before, a_pose] = one;
    let [b, b_before, b_pose] = other;
    let (s, t) = closest_on_segments(a[0], a[1], b[0], b[1]);
    let apart = a[0].lerp(a[1], s) - b[0].lerp(b[1], t);
    let distance = apart.length();
    let (s0, t0) = closest_on_segments(a_before[0], a_before[1], b_before[0], b_before[1]);
    let apart_before = a_before[0].lerp(a_before[1], s0) - b_before[0].lerp(b_before[1], t0);
    let side = if apart_before.length() > thickness * 0.25 {
        apart_before.normalize()
    } else {
        let posed = a_pose[0].lerp(a_pose[1], s) - b_pose[0].lerp(b_pose[1], t);
        if posed.length() > 1e-5 { posed.normalize() } else { apart.normalize() }
    };
    if side == Vec3::ZERO {
        return None;
    }
    let along = apart.dot(side);
    // The way round the segments wind about each other changes when they pass through one another.
    let winding = |a: [Vec3; 2], b: [Vec3; 2]| (a[1] - a[0]).cross(b[1] - b[0]).dot(b[0] - a[0]);
    let interior = s > 0.001 && s < 0.999 && t > 0.001 && t < 0.999;
    if interior_only && !interior {
        return None;
    }
    let passed = along < 0.0 && interior && winding(a_before, b_before) * winding(a, b) < 0.0;
    let (normal, depth) = if passed || (along < 0.0 && interior && distance < thickness) {
        (side, thickness - along)
    } else if distance < thickness && along >= 0.0 {
        (if distance > 1e-6 { apart / distance } else { side }, thickness - distance)
    } else {
        return None;
    };
    (depth > 0.0).then_some((Push { normal, depth }, s, t))
}

/// The scratch of a cloth's contacts.
#[derive(Default, Debug)]
pub(crate) struct Contacts {
    neighbours: Neighbours,
    triangles: Grid,
    triangle_list: Vec<Prim>,
    segments: Grid,
    segment_list: Vec<Prim>,
    boxes: Vec<Bounds>,
    pairs: Vec<Pair>,
}

/// What a contact pass works with besides the particles.
pub(crate) struct Pass<'a, 'b> {
    pub topology: &'a Topology,
    /// The animated pose at the end of the step.
    pub base: &'a [Vec3],
    pub surfaces: &'a [Surface<'b>],
    pub itself: bool,
    pub thickness: f32,
    pub dt: f32,
}

impl Contacts {
    /// Finds what comes within the thickness during the step and pushes the particles out of it.
    pub(crate) fn solve(&mut self, particles: &mut Particles, pass: &Pass) {
        if self.neighbours.starts.len() != pass.topology.len() + 1 {
            self.neighbours = Neighbours::of(pass.topology);
        }
        let moved = particles.positions.iter().zip(&particles.start).fold(Vec3::ZERO, |sum, (&a, &b)| sum + (a - b));
        let drift = moved / particles.positions.len().max(1) as f32;
        let world = World { own: pass.topology, base: pass.base, surfaces: pass.surfaces, drift };
        self.find(particles, &world, pass);
        for _ in 0..ITERATIONS {
            for &pair in &self.pairs {
                resolve(particles, &world, pass, pair);
            }
        }
    }

    fn find(&mut self, p: &Particles, world: &World, pass: &Pass) {
        let own = pass.topology;
        let h = pass.thickness;
        // Cells the size of a segment, but no smaller than the thickness and a step's motion.
        let mean =
            own.edges.iter().map(|&[a, b]| (pass.base[a as usize] - pass.base[b as usize]).length()).sum::<f32>()
                / own.edges.len().max(1) as f32;
        let motion =
            (0..own.len() as u32).map(|i| (world.now(p, 0, i) - world.before(p, 0, i)).length()).fold(0.0, f32::max);
        let cell = mean.max(h + motion);
        let bodies = pass.surfaces.len() as u32 + 1;
        let grow = Vec3::new(h, h, h);
        // Where each body is during the step. Only what reaches both sides of a pair is searched: a listed cloth far
        // away costs next to nothing.
        let around = |body: u32| {
            let empty = (Vec3::new(f32::MAX, f32::MAX, f32::MAX), Vec3::new(f32::MIN, f32::MIN, f32::MIN));
            (0..world.topology(body).len() as u32).fold(empty, |(low, high), i| {
                let (a, b) = world.swept(p, body, [i]);
                (low.min(a), high.max(b))
            })
        };
        let mine = around(0);
        let mine = (mine.0 - grow, mine.1 + grow);
        let near: Vec<Option<Bounds>> =
            (1..bodies).map(|body| Some(around(body)).filter(|b| overlap(b, &mine))).collect();
        let theirs = near.iter().flatten().copied().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let theirs = theirs.map(|(low, high)| (low - grow, high + grow));
        self.pairs.clear();
        if !pass.itself && theirs.is_none() {
            return;
        }
        // Whether something of `body` in the box `at` can meet anything.
        let meets = |body: u32, at: &Bounds| match body {
            0 => pass.itself || theirs.is_some_and(|t| overlap(at, &t)),
            k => near[k as usize - 1].is_some() && overlap(at, &mine),
        };

        self.triangle_list.clear();
        self.boxes.clear();
        for body in 0..bodies {
            for (index, &corners) in world.topology(body).triangles.iter().enumerate() {
                let at = world.swept(p, body, corners);
                if meets(body, &at) {
                    self.triangle_list.push(Prim { body, index: index as u32 });
                    self.boxes.push(at);
                }
            }
        }
        let corners = |t: Prim| world.topology(t.body).triangles[t.index as usize];
        self.triangles.build(cell, self.boxes.iter().copied());

        self.segment_list.clear();
        self.boxes.clear();
        for body in 0..bodies {
            let other = world.topology(body);
            if body == 0 && !pass.itself {
                continue;
            }
            for (index, &ends) in other.edges.iter().enumerate() {
                let at = world.swept(p, body, ends);
                if meets(body, &at) {
                    self.segment_list.push(Prim { body, index: index as u32 });
                    self.boxes.push(at);
                }
            }
        }
        let ends = |s: Prim| world.topology(s.body).edges[s.index as usize];
        self.segments.build(cell, self.boxes.iter().copied());

        let (neighbours, pairs) = (&self.neighbours, &mut self.pairs);
        // Particles against triangles: this cloth's against all it collides with, and the others' against its own.
        for body in 0..bodies {
            for i in 0..world.topology(body).len() as u32 {
                let (low, high) = world.swept(p, body, [i]);
                let at = (low - grow, high + grow);
                if !meets(body, &at) {
                    continue;
                }
                self.triangles.query(&at, |found| {
                    let t = self.triangle_list[found as usize];
                    let wanted = match (body, t.body) {
                        (0, 0) => pass.itself,
                        (0, _) | (_, 0) => true,
                        _ => false,
                    };
                    if !wanted {
                        return;
                    }
                    let c = corners(t);
                    if body == 0 && t.body == 0 && c.iter().any(|&c| c == i || neighbours.tied(i, c)) {
                        return;
                    }
                    if world.weight(body, i) + c.iter().map(|&c| world.weight(t.body, c)).sum::<f32>() <= 0.0 {
                        return;
                    }
                    // What the animated pose already holds this close is meant to be.
                    let at = world.pose(body, i);
                    let [a, b, c] = c.map(|c| world.pose(t.body, c));
                    if let Some(keep) = kept((at - closest_on_triangle(at, a, b, c).0).length(), h) {
                        pairs.push(Pair {
                            first: Prim { body, index: i },
                            second: t,
                            point: true,
                            interior_only: false,
                            keep,
                        });
                    }
                });
            }
        }
        // This cloth's segments against segments.
        if self.segment_list.is_empty() {
            return;
        }
        for (e, &[i, j]) in own.edges.iter().enumerate() {
            let (low, high) = world.swept(p, 0, [i, j]);
            let at = (low - grow, high + grow);
            if !meets(0, &at) {
                continue;
            }
            self.segments.query(&at, |found| {
                let s = self.segment_list[found as usize];
                let [k, l] = ends(s);
                if s.body == 0 {
                    // Each pair of its own once, and none that are tied. (Its segments are all in the list, in
                    // order: it searches itself everywhere.)
                    let tied = |a: u32, b: u32| a == b || neighbours.tied(a, b);
                    if s.index <= e as u32 || tied(i, k) || tied(i, l) || tied(j, k) || tied(j, l) {
                        return;
                    }
                }
                let weight =
                    world.weight(0, i) + world.weight(0, j) + world.weight(s.body, k) + world.weight(s.body, l);
                if weight <= 0.0 {
                    return;
                }
                let (a, b) = (world.pose(0, i), world.pose(0, j));
                let (c, d) = (world.pose(s.body, k), world.pose(s.body, l));
                let (u, v) = closest_on_segments(a, b, c, d);
                if let Some(keep) = kept((a.lerp(b, u) - c.lerp(d, v)).length(), h) {
                    let first = Prim { body: 0, index: e as u32 };
                    let interior_only = !own.triangles.is_empty() && !world.topology(s.body).triangles.is_empty();
                    pairs.push(Pair { first, second: s, point: false, interior_only, keep });
                }
            });
        }
    }
}

/// How fast a particle moves, as the particle being pushed sees it (`own`: its number in this cloth).
fn velocity(p: &Particles, world: &World, body: u32, i: u32, own: u32, dt: f32) -> Vec3 {
    match body {
        0 => (p.positions[i as usize] - p.old[i as usize]) / dt,
        // Another cloth's motion without the part of its own object's that this particle was carried along by.
        k => {
            let surface = &world.surfaces[k as usize - 1];
            (surface.now[i as usize] - surface.before[i as usize] - p.carried[own as usize]) / dt
        }
    }
}

fn resolve(p: &mut Particles, world: &World, pass: &Pass, pair: Pair) {
    let h = pair.keep;
    // The particles of the contact with their share of the push (negative: the other way).
    let (push, members) = match pair {
        Pair { first: point, second: t, point: true, .. } => {
            let c = world.topology(t.body).triangles[t.index as usize];
            let at = |i: u32, body: u32| [world.now(p, body, i), world.before(p, body, i), world.pose(body, i)];
            let corner = c.map(|c| at(c, t.body));
            let triangle: [[Vec3; 3]; 3] = std::array::from_fn(|k| [corner[0][k], corner[1][k], corner[2][k]]);
            let Some((push, w)) = point_push(at(point.index, point.body), triangle, h) else { return };
            let members =
                [(point.body, point.index, 1.0), (t.body, c[0], -w[0]), (t.body, c[1], -w[1]), (t.body, c[2], -w[2])];
            (push, members)
        }
        Pair { first: a, second: b, point: false, interior_only, .. } => {
            let ends = |s: Prim| world.topology(s.body).edges[s.index as usize];
            let ([i, j], [k, l]) = (ends(a), ends(b));
            let of = |s: Prim, [i, j]: [u32; 2]| {
                [
                    [world.now(p, s.body, i), world.now(p, s.body, j)],
                    [world.before(p, s.body, i), world.before(p, s.body, j)],
                    [world.pose(s.body, i), world.pose(s.body, j)],
                ]
            };
            let Some((push, s, t)) = segment_push(of(a, [i, j]), of(b, [k, l]), h, interior_only) else { return };
            let members = [(a.body, i, 1.0 - s), (a.body, j, s), (b.body, k, t - 1.0), (b.body, l, -t)];
            (push, members)
        }
    };
    let total: f32 = members.iter().map(|&(body, i, share)| world.weight(body, i) * share * share).sum();
    if total <= 1e-6 {
        return;
    }
    let scale = push.depth / total * RELAXATION;
    // What each particle moves against: the velocity both sides share once they no longer close in on each other
    // (each side's before the push, the lighter giving more), so a contact takes speed away and returns none. A
    // side that cannot move, pinned or another cloth, sets that velocity alone.
    let against: [Vec3; 4] = std::array::from_fn(|k| {
        let (body, i, share) = members[k];
        if world.weight(body, i) <= 0.0 {
            return Vec3::ZERO;
        }
        let side = |first: bool| {
            let own = members.iter().filter(|&&(.., s)| (s > 0.0) == first);
            own.fold((Vec3::ZERO, 0.0), |(sum, give), &(b, j, s)| {
                let moving = velocity(p, world, b, j, i, pass.dt) * s.abs();
                (sum + moving, give + world.weight(b, j) * s * s)
            })
        };
        let ((mine, my_give), (theirs, their_give)) = (side(share > 0.0), side(share <= 0.0));
        let give = my_give + their_give;
        if give > 1e-9 { (mine * their_give + theirs * my_give) / give } else { theirs }
    });
    for (&(body, i, share), surface) in members.iter().zip(against) {
        let weight = world.weight(body, i);
        if weight * share.abs() <= 1e-6 {
            continue;
        }
        // The push only moves them apart: it is no motion of theirs, so the position they come from moves along.
        // What speed passes between the sides is the shared velocity below.
        let moved = push.normal * (scale * weight * share);
        let i = i as usize;
        p.positions[i] += moved;
        p.old[i] += moved;
        let normal = if share > 0.0 { push.normal } else { -push.normal };
        p.touch(i, &Contact { normal, depth: push.depth, at: p.positions[i] }, surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    const FLOOR: [Vec3; 3] = [Vec3::new(-1.0, 0.0, -1.0), Vec3::new(0.0, 0.0, 1.0), Vec3::new(1.0, 0.0, -1.0)];

    #[test]
    fn nearest_points_of_a_triangle() {
        let [a, b, c] = FLOOR;
        let (p, w) = closest_on_triangle(v(0.0, 2.0, -0.2), a, b, c);
        assert!((p - v(0.0, 0.0, -0.2)).length() < 1e-5 && (w.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(closest_on_triangle(v(-5.0, 0.0, -5.0), a, b, c).0, a);
        let (p, w) = closest_on_triangle(v(0.0, 1.0, -3.0), a, b, c);
        assert!((p - v(0.0, 0.0, -1.0)).length() < 1e-5 && w[1].abs() < 1e-5, "{p:?} {w:?}");
        assert_eq!(closest_on_triangle(v(1.0, 0.0, 0.0), a, a, a).0, a);
    }

    #[test]
    fn a_particle_stays_on_the_side_it_came_from() {
        let still = [FLOOR, FLOOR, FLOOR];
        let above = v(0.0, 0.5, 0.0);
        let push = |now: Vec3, before: Vec3| point_push([now, before, above], still, 0.1).map(|(p, _)| p);
        // Coming near: back to the thickness.
        let p = push(v(0.0, 0.04, 0.0), v(0.0, 0.3, 0.0)).expect("near");
        assert!((p.depth - 0.06).abs() < 1e-5 && p.normal.y == 1.0);
        // Through it in one step: all the way back, whichever the winding.
        let p = push(v(0.0, -0.4, 0.0), v(0.0, 0.3, 0.0)).expect("through");
        assert!((p.depth - 0.5).abs() < 1e-5 && p.normal.y > 0.0, "{} {:?}", p.depth, p.normal);
        let under = push(v(0.0, 0.4, 0.0), v(0.0, -0.3, 0.0)).expect("from below");
        assert!(under.normal.y < 0.0);
        // Round the rim: not through.
        assert!(push(v(0.0, -0.4, 0.0), v(3.0, 0.3, 0.0)).is_none());
        // Lying in the surface when the step began: the pose says which side.
        let p = push(v(0.0, -0.001, 0.0), v(0.0, 0.001, 0.0)).expect("tangled");
        assert!(p.normal.y > 0.0);
        assert!(push(v(0.0, 0.2, 0.0), v(0.0, 0.3, 0.0)).is_none());
        // By an edge: away from the edge.
        let p = push(v(0.0, 0.0, -1.05), v(0.0, 0.0, -1.3)).expect("edge");
        assert!((p.normal - v(0.0, 0.0, -1.0)).length() < 1e-4 && (p.depth - 0.05).abs() < 1e-4);
    }

    #[test]
    fn segments_stay_on_their_side_of_each_other() {
        let along_x = [v(-1.0, 0.0, 0.0), v(1.0, 0.0, 0.0)];
        let along_z = |y: f32| [v(0.0, y, -1.0), v(0.0, y, 1.0)];
        let still = [along_x, along_x, along_x];
        let push =
            |now: f32, before: f32| segment_push([along_z(now), along_z(before), along_z(0.5)], still, 0.1, false);
        let (p, s, t) = push(0.03, 0.3).expect("near");
        assert!((p.depth - 0.07).abs() < 1e-5 && p.normal.y > 0.99 && (s - 0.5).abs() < 1e-5 && (t - 0.5).abs() < 1e-5);
        let (p, ..) = push(-0.4, 0.3).expect("through");
        assert!((p.depth - 0.5).abs() < 1e-5 && p.normal.y > 0.99);
        let (p, ..) = push(-0.03, -0.3).expect("from below");
        assert!(p.normal.y < -0.99);
        assert!(push(0.2, 0.3).is_none());
        // Past the end of the other: not through it.
        let beyond = [v(3.0, -0.4, -1.0), v(3.0, -0.4, 1.0)];
        let before = [v(3.0, 0.3, -1.0), v(3.0, 0.3, 1.0)];
        assert!(segment_push([beyond, before, before], still, 0.1, false).is_none());
    }
}
