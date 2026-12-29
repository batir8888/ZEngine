//! Cloth against cloth. A cloth keeps its own surface apart from itself (self collision) and stays off the
//! surfaces of the cloths it lists as colliders, which do not yield to it: particles from triangles, and where chains
//! span no surface, segments from segments. A contact keeps each side where it was when the step began.

use std::sync::Mutex;

use zengine_core::FastMap;
use zengine_math::Vec3;
use zengine_platform::JobSystem;

use crate::collide::{Contact, closest_on_segments};
use crate::grid::{Bounds, Grid, overlap};
use crate::solver::{Particles, Topology};

/// Another cloth as it is at the end of a step, at its start, and in its animated pose.
pub(crate) struct Surface<'a> {
    pub now: &'a [Vec3],
    pub before: &'a [Vec3],
    pub base: &'a [Vec3],
    pub topology: &'a Topology,
}

/// One active (yielding) cloth in a potentially coupled cloth-vs-cloth solve.
pub(crate) struct CoupledBody<'a> {
    pub particles: &'a mut Particles,
    pub topology: &'a Topology,
    /// Stable cache key for [`Neighbours`] (e.g. cloth component id; `0` falls back to topology pointer).
    pub cache_id: u64,
    pub neighbours: Option<&'a Neighbours>,
    pub base: &'a [Vec3],
    pub thickness: f32,
    pub self_collision: bool,
    pub resolve_rest: bool,
    /// Indices into the cluster slice this body collides with.
    pub peers: &'a [u32],
    /// Indices into the read-only `external` slice this body collides with.
    pub external_peers: &'a [u32],
}

/// A triangle or a segment of a cloth: indices `0..cluster.len()` are active bodies, the rest are read-only [`Surface`]s.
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

/// What a pair keeps whose animated pose has it `posed` apart: nothing when that is within the thickness (unless
/// it is a genuine interior rest-pose overlap and `resolve_rest` is enabled), else the thickness, and less for pairs
/// that start only just beyond it.
fn kept(posed: f32, thickness: f32, rest_overlap: bool) -> Option<f32> {
    if posed >= thickness {
        Some(thickness.min(posed * 0.8))
    } else if rest_overlap {
        Some(thickness)
    } else {
        None
    }
}

/// Which particles each one is tied to, by a link or as corners of a triangle.
#[derive(Default, Debug)]
pub(crate) struct Neighbours {
    starts: Vec<u32>,
    list: Vec<u32>,
    // Exact packed adjacency for repeatedly queried small garments. Bound
    // memory on large meshes by keeping their sparse row representation.
    bits: Vec<u64>,
}

impl Neighbours {
    pub(crate) fn of(t: &Topology) -> Neighbours {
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
        if t.len() <= 2048 {
            let stride = t.len().div_ceil(64);
            let mut bits = vec![0u64; t.len() * stride];
            for (a, b) in pairs {
                bits[a as usize * stride + b as usize / 64] |= 1u64 << (b % 64);
            }
            Neighbours { starts, list: Vec::new(), bits }
        } else {
            Neighbours { starts, list: pairs.into_iter().map(|(_, b)| b).collect(), bits: Vec::new() }
        }
    }

    #[inline]
    fn tied(&self, a: u32, b: u32) -> bool {
        if !self.bits.is_empty() {
            let stride = (self.starts.len() - 1).div_ceil(64);
            return self.bits[a as usize * stride + b as usize / 64] & (1u64 << (b % 64)) != 0;
        }
        let own = &self.list[self.starts[a as usize] as usize..self.starts[a as usize + 1] as usize];
        own.binary_search(&b).is_ok()
    }
}

/// Where the bodies of a contact pass are (`0..cluster.len()` are dynamic bodies, the rest are read-only surfaces).
struct World<'a, 'b> {
    surfaces: &'a [Surface<'b>],
    drift: Vec3,
}

impl World<'_, '_> {
    fn topology<'c>(cluster: &'c [CoupledBody<'c>], surfaces: &'c [Surface<'_>], body: u32) -> &'c Topology {
        let b = body as usize;
        if b < cluster.len() { cluster[b].topology } else { surfaces[b - cluster.len()].topology }
    }

    fn now(cluster: &[CoupledBody<'_>], surfaces: &[Surface<'_>], body: u32, i: u32) -> Vec3 {
        let b = body as usize;
        if b < cluster.len() {
            cluster[b].particles.positions[i as usize]
        } else {
            surfaces[b - cluster.len()].now[i as usize]
        }
    }

    /// Where the step began, moved along by the drift.
    fn before(&self, cluster: &[CoupledBody<'_>], body: u32, i: u32) -> Vec3 {
        let b = body as usize;
        self.drift
            + if b < cluster.len() {
                cluster[b].particles.start[i as usize]
            } else {
                self.surfaces[b - cluster.len()].before[i as usize]
            }
    }

    fn pose(cluster: &[CoupledBody<'_>], surfaces: &[Surface<'_>], body: u32, i: u32) -> Vec3 {
        let b = body as usize;
        if b < cluster.len() { cluster[b].base[i as usize] } else { surfaces[b - cluster.len()].base[i as usize] }
    }

    /// How easily a contact moves a particle: listed external cloths do not yield.
    fn weight(cluster: &[CoupledBody<'_>], body: u32, i: u32) -> f32 {
        let b = body as usize;
        if b < cluster.len() { cluster[b].particles.inv_masses[i as usize] } else { 0.0 }
    }
}

/// The point of the triangle `a` `b` `c` nearest to `p` and its weights of the corners (Ericson 5.1.5).
pub(crate) fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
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
#[derive(Clone, Copy, Debug)]
struct Push {
    normal: Vec3,
    depth: f32,
}

/// Isolates real roots of `c0 + c1*t + c2*t^2 + c3*t^3 = 0` in `[0, 1]` using critical-point bracketing + bisection.
fn cubic_roots_01(c0: f32, c1: f32, c2: f32, c3: f32) -> ([f32; 4], usize) {
    let scale = c0.abs().max(c1.abs()).max(c2.abs()).max(c3.abs());
    let mut out = [0.0f32; 4];
    let mut count = 0usize;
    if scale <= 1e-18 || !scale.is_finite() {
        return (out, 0);
    }
    let (a, b, c, d) = (c0 / scale, c1 / scale, c2 / scale, c3 / scale);
    let eval = |t: f32| ((d * t + c) * t + b) * t + a;
    let mut knots = [0.0f32; 4];
    let mut nk = 1usize;
    knots[0] = 0.0;
    let qa = 3.0 * d;
    let qb = 2.0 * c;
    let qc = b;
    if qa.abs() > 1e-9 {
        let disc = qb * qb - 4.0 * qa * qc;
        if disc >= 0.0 {
            let s = disc.sqrt();
            let (mut r0, mut r1) = ((-qb - s) / (2.0 * qa), (-qb + s) / (2.0 * qa));
            if r0 > r1 {
                std::mem::swap(&mut r0, &mut r1);
            }
            for r in [r0, r1] {
                if r > 1e-6 && r < 1.0 - 1e-6 {
                    knots[nk] = r;
                    nk += 1;
                }
            }
        }
    } else if qb.abs() > 1e-9 {
        let r = -qc / qb;
        if r > 1e-6 && r < 1.0 - 1e-6 {
            knots[nk] = r;
            nk += 1;
        }
    }
    knots[nk] = 1.0;
    nk += 1;
    let mut push = |r: f32| {
        if count < 4 && (count == 0 || (out[count - 1] - r).abs() > 1e-5) {
            out[count] = r;
            count += 1;
        }
    };
    for w in knots[..nk].windows(2) {
        let (mut lo, mut hi) = (w[0], w[1]);
        let (mut flo, mut fhi) = (eval(lo), eval(hi));
        if flo.abs() <= 1e-6 {
            push(lo);
        } else if flo * fhi <= 0.0 {
            // Safeguarded secant / bisection hybrid: converges in ~4-6 steps instead of 24 fixed bisections.
            let mut x = 0.5 * (lo + hi);
            for iter in 0..14 {
                if hi - lo <= 1e-5 {
                    break;
                }
                let denom = fhi - flo;
                let cand = if (iter & 1) == 0 && denom.abs() > 1e-12 {
                    let s = lo - flo * (hi - lo) / denom;
                    if s > lo + 0.05 * (hi - lo) && s < hi - 0.05 * (hi - lo) { s } else { 0.5 * (lo + hi) }
                } else {
                    0.5 * (lo + hi)
                };
                x = cand;
                let fm = eval(x);
                if fm.abs() <= 1e-6 {
                    break;
                }
                if flo * fm <= 0.0 {
                    hi = x;
                    fhi = fm;
                } else {
                    lo = x;
                    flo = fm;
                }
            }
            push(x);
        }
    }
    if eval(1.0).abs() <= 1e-6 {
        push(1.0);
    }
    (out, count)
}

/// True if particle moving linearly from `before` to `now` becomes coplanar inside moving triangle `[tri_before -> tri]`.
fn ccd_point_triangle(before: Vec3, now: Vec3, tri_before: [Vec3; 3], tri: [Vec3; 3]) -> bool {
    let u0 = before - tri_before[0];
    let u1 = (now - tri[0]) - u0;
    let e0 = tri_before[1] - tri_before[0];
    let e1 = (tri[1] - tri[0]) - e0;
    let f0 = tri_before[2] - tri_before[0];
    let f1 = (tri[2] - tri[0]) - f0;
    let n0 = e0.cross(f0);
    let n1 = e0.cross(f1) + e1.cross(f0);
    let n2 = e1.cross(f1);
    let (roots, n) = cubic_roots_01(n0.dot(u0), n0.dot(u1) + n1.dot(u0), n1.dot(u1) + n2.dot(u0), n2.dot(u1));
    roots[..n].iter().any(|&t| {
        let pt = before.lerp(now, t);
        let at: [Vec3; 3] = std::array::from_fn(|i| tri_before[i].lerp(tri[i], t));
        over_triangle(pt, at)
    })
}

/// True if moving edge `a_before -> a` intersects moving edge `b_before -> b` at an interior time `t in [0, 1]`.
fn ccd_edge_edge(a_before: [Vec3; 2], a: [Vec3; 2], b_before: [Vec3; 2], b: [Vec3; 2], thickness: f32) -> bool {
    let da0 = a_before[1] - a_before[0];
    let da1 = (a[1] - a[0]) - da0;
    let db0 = b_before[1] - b_before[0];
    let db1 = (b[1] - b[0]) - db0;
    let ab0 = b_before[0] - a_before[0];
    let ab1 = (b[0] - a[0]) - ab0;
    let n0 = da0.cross(db0);
    let n1 = da0.cross(db1) + da1.cross(db0);
    let n2 = da1.cross(db1);
    let (roots, n) = cubic_roots_01(n0.dot(ab0), n0.dot(ab1) + n1.dot(ab0), n1.dot(ab1) + n2.dot(ab0), n2.dot(ab1));
    let tol = (thickness * 0.15).max(1e-3);
    roots[..n].iter().any(|&t| {
        let at = [a_before[0].lerp(a[0], t), a_before[1].lerp(a[1], t)];
        let bt = [b_before[0].lerp(b[0], t), b_before[1].lerp(b[1], t)];
        let (su, tu) = closest_on_segments(at[0], at[1], bt[0], bt[1]);
        let dist = (at[0].lerp(at[1], su) - bt[0].lerp(bt[1], tu)).length();
        dist <= tol && su > 0.001 && su < 0.999 && tu > 0.001 && tu < 0.999
    })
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
    // Through the triangle (not past its rim) during the step: exact continuous coplanarity check plus linear guard.
    let linear_crossed = side * height < 0.0 && height_before * height < 0.0 && {
        let t = height_before / (height_before - height);
        let at: [Vec3; 3] = std::array::from_fn(|i| tri_before[i].lerp(tri[i], t));
        over_triangle(before.lerp(now, t), at)
    };
    let swept_crossed = side * height < 0.0 && !linear_crossed && ccd_point_triangle(before, now, tri_before, tri);
    let crossed = linear_crossed || swept_crossed;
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
    let interior = s > 0.001 && s < 0.999 && t > 0.001 && t < 0.999;
    if interior_only && !interior {
        return None;
    }
    let apart = a[0].lerp(a[1], s) - b[0].lerp(b[1], t);
    let distance = apart.length();
    let (s0, t0) = closest_on_segments(a_before[0], a_before[1], b_before[0], b_before[1]);
    let apart_before = a_before[0].lerp(a_before[1], s0) - b_before[0].lerp(b_before[1], t0);
    let side = if apart_before.length() > thickness * 0.25 {
        apart_before.normalize()
    } else {
        let posed = a_pose[0].lerp(a_pose[1], s) - b_pose[0].lerp(b_pose[1], t);
        if posed.length() > 1e-5 {
            posed.normalize()
        } else if apart.length() > 1e-6 {
            apart.normalize()
        } else {
            (a[1] - a[0]).cross(b[1] - b[0]).normalize()
        }
    };
    if side == Vec3::ZERO {
        return None;
    }
    let along = apart.dot(side);
    // The way round the segments wind about each other changes when they pass through one another.
    let winding = |a: [Vec3; 2], b: [Vec3; 2]| (a[1] - a[0]).cross(b[1] - b[0]).dot(b[0] - a[0]);
    let passed = along < 0.0
        && interior
        && (winding(a_before, b_before) * winding(a, b) < 0.0 || ccd_edge_edge(a_before, a, b_before, b, thickness));
    let (normal, depth) = if passed || (along < 0.0 && interior && distance < thickness) {
        (side, thickness - along)
    } else if distance < thickness && along >= 0.0 {
        (if distance > 1e-6 { apart / distance } else { side }, thickness - distance)
    } else {
        return None;
    };
    (depth > 0.0).then_some((Push { normal, depth }, s, t))
}

/// Cached adjacency entry keyed by cloth id / topology signature.
#[derive(Debug)]
struct CachedNeighbours {
    len: usize,
    links: usize,
    triangles: usize,
    neighbours: Neighbours,
}

/// The scratch of a cloth (or coupled cluster) contact solve.
#[derive(Default, Debug)]
pub(crate) struct Contacts {
    neighbours_cache: FastMap<u64, CachedNeighbours>,
    triangles: Grid,
    triangle_list: Vec<Prim>,
    segments: Grid,
    segment_list: Vec<Prim>,
    vertex_bounds: Vec<Vec<Bounds>>,
    body_bounds: Vec<Bounds>,
    active_body: Vec<bool>,
    pair_table: Vec<Option<(f32, bool)>>,
    pairs: Vec<Pair>,
    batches: Vec<Mutex<Vec<Pair>>>,
    predictions: Vec<Option<Projection>>,
}

/// What a contact pass works with besides the particles.
pub(crate) struct Pass<'a, 'b> {
    pub topology: &'a Topology,
    pub cache_id: u64,
    pub neighbours: Option<&'a Neighbours>,
    /// The animated pose at the end of the step.
    pub base: &'a [Vec3],
    pub surfaces: &'a [Surface<'b>],
    pub itself: bool,
    pub iterations: usize,
    pub relaxation: f32,
    pub thickness: f32,
    pub resolve_rest: bool,
    pub dt: f32,
}

/// Run independent read-only grid queries concurrently. Each job owns a disjoint
/// range and locks its own reusable buffer just once. Merge in query order:
/// changing the order of the later in-place corrections changes the simulation.
fn collect_pairs(
    count: usize,
    batches: &mut Vec<Mutex<Vec<Pair>>>,
    pairs: &mut Vec<Pair>,
    query: impl Fn(usize, &mut Vec<Pair>) + Sync,
) {
    if count < 256 || cfg!(target_os = "emscripten") || JobSystem::get().worker_count() == 0 {
        for i in 0..count {
            query(i, pairs);
        }
        return;
    }
    // Large edge grids can dominate a solve. Keep smaller jobs on
    // two participants to avoid waking the whole pool for short work.
    let jobs = count.div_ceil(512).clamp(2, 6);
    let chunk = count.div_ceil(jobs);
    if batches.len() < jobs {
        batches.resize_with(jobs, Mutex::default);
    }
    JobSystem::get().parallel_for(jobs, |job| {
        let mut batch = batches[job].lock().unwrap_or_else(|e| e.into_inner());
        batch.clear();
        let start = job * chunk;
        for i in start..(start + chunk).min(count) {
            query(i, &mut batch);
        }
    });
    for batch in &mut batches[..jobs] {
        pairs.append(batch.get_mut().unwrap_or_else(|e| e.into_inner()));
    }
}

impl Contacts {
    /// Finds what comes within the thickness during the step and pushes the particles out of it.
    pub(crate) fn solve(&mut self, particles: &mut Particles, pass: &Pass) {
        let external_peers: Vec<u32> = (0..pass.surfaces.len() as u32).collect();
        let mut body = [CoupledBody {
            particles,
            topology: pass.topology,
            cache_id: pass.cache_id,
            neighbours: pass.neighbours,
            base: pass.base,
            thickness: pass.thickness,
            self_collision: pass.itself,
            resolve_rest: pass.resolve_rest,
            peers: &[],
            external_peers: &external_peers,
        }];
        self.solve_coupled_tuned(&mut body, pass.surfaces, pass.dt, pass.iterations, pass.relaxation);
    }

    pub(crate) fn solve_coupled_tuned(
        &mut self,
        cluster: &mut [CoupledBody<'_>],
        external: &[Surface<'_>],
        dt: f32,
        iterations: usize,
        relaxation: f32,
    ) {
        if cluster.is_empty() {
            return;
        }
        // Ensure cached Neighbours exist for any body that did not supply a prebuilt one.
        for body in cluster.iter() {
            if body.neighbours.is_some() {
                continue;
            }
            let key = if body.cache_id != 0 { body.cache_id } else { body.topology as *const Topology as u64 };
            let stale = self.neighbours_cache.get(&key).is_none_or(|c| {
                c.len != body.topology.len()
                    || c.links != body.topology.links.len()
                    || c.triangles != body.topology.triangles.len()
            });
            if stale {
                self.neighbours_cache.insert(
                    key,
                    CachedNeighbours {
                        len: body.topology.len(),
                        links: body.topology.links.len(),
                        triangles: body.topology.triangles.len(),
                        neighbours: Neighbours::of(body.topology),
                    },
                );
            }
        }
        let mut moved = Vec3::ZERO;
        let mut total_particles = 0usize;
        for body in cluster.iter() {
            for (&a, &b) in body.particles.positions.iter().zip(&body.particles.start) {
                moved += a - b;
            }
            total_particles += body.particles.positions.len();
        }
        let drift = moved / total_particles.max(1) as f32;
        let world = World { surfaces: external, drift };
        self.find(cluster, &world);
        let iters = iterations.clamp(1, 12);
        let relax = relaxation.clamp(0.1, 1.0);
        if self.pairs.is_empty() {
            return;
        }
        for body in cluster.iter_mut() {
            body.particles.contact_pass.fill(0);
        }
        // The narrow phase is expensive even for candidates that ultimately
        // miss. Test them concurrently, then commit in the original order.
        // On later passes the contact_pass filter already skips cold regions.
        let concurrent = predict(&self.pairs, cluster, &world, &mut self.predictions);
        for pass in 1..=iters as u8 {
            for (index, &pair) in self.pairs.iter().enumerate() {
                let predicted = (pass == 1 && concurrent).then(|| self.predictions[index]);
                resolve(cluster, &world, dt, pair, relax, pass, predicted);
            }
        }
    }

    fn pair_settings(cluster: &[CoupledBody<'_>], a: u32, b: u32) -> Option<(f32, bool)> {
        let n = cluster.len();
        let (a_u, b_u) = (a as usize, b as usize);
        if a_u >= n {
            return None;
        }
        if a_u == b_u {
            let ca = &cluster[a_u];
            return (ca.self_collision && ca.thickness > 0.0).then_some((ca.thickness, ca.resolve_rest));
        }
        if b_u < n {
            let (ca, cb) = (&cluster[a_u], &cluster[b_u]);
            let linked = ca.peers.contains(&b) || cb.peers.contains(&a);
            let h = ca.thickness.max(cb.thickness);
            return (linked && h > 0.0).then_some((h, ca.resolve_rest || cb.resolve_rest));
        }
        let ext = (b_u - n) as u32;
        let ca = &cluster[a_u];
        (ca.thickness > 0.0 && ca.external_peers.contains(&ext)).then_some((ca.thickness, ca.resolve_rest))
    }

    fn find(&mut self, cluster: &[CoupledBody<'_>], world: &World) {
        let dyn_count = cluster.len() as u32;
        let bodies = dyn_count + world.surfaces.len() as u32;
        let bodies_u = bodies as usize;
        let max_h = cluster.iter().map(|b| b.thickness).fold(0.0f32, f32::max);
        let any_self = cluster.iter().any(|b| b.self_collision && b.thickness > 0.0);
        let any_multi = dyn_count > 1 || !world.surfaces.is_empty();
        self.pairs.clear();
        if max_h <= 0.0 || (!any_self && !any_multi) {
            return;
        }
        // Precompute O(1) pair settings lookup table for inner grid query loops.
        self.pair_table.clear();
        self.pair_table.resize(cluster.len() * bodies_u, None);
        for a in 0..dyn_count {
            for b in 0..bodies {
                self.pair_table[a as usize * bodies_u + b as usize] = Self::pair_settings(cluster, a, b);
            }
        }
        let mut edge_sum = 0.0f32;
        let mut edge_count = 0usize;
        let mut max_motion_sq = 0.0f32;
        for (b, body) in cluster.iter().enumerate() {
            let b = b as u32;
            for &[u, v] in &body.topology.edges {
                edge_sum += (body.base[u as usize] - body.base[v as usize]).length();
                edge_count += 1;
            }
            for i in 0..body.topology.len() as u32 {
                let d = World::now(cluster, world.surfaces, b, i) - world.before(cluster, b, i);
                max_motion_sq = max_motion_sq.max(d.dot(d));
            }
        }
        let max_motion = max_motion_sq.sqrt();
        let mean = if edge_count > 0 { edge_sum / edge_count as f32 } else { 0.0 };
        let cell = mean.max(max_h + max_motion);
        let grow = Vec3::new(max_h, max_h, max_h);
        self.body_bounds.clear();
        self.vertex_bounds.resize_with(bodies_u, Vec::new);
        let mut total_vertices = 0;
        for (body, points) in self.vertex_bounds.iter_mut().enumerate() {
            let (now, before) = if body < cluster.len() {
                let p = &cluster[body].particles;
                (&p.positions[..], &p.start[..])
            } else {
                let s = &world.surfaces[body - cluster.len()];
                (s.now, s.before)
            };
            let mut low = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
            let mut high = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
            points.clear();
            points.reserve(now.len());
            for (&p, &q) in now.iter().zip(before) {
                let past = world.drift + q;
                let (a, b) = (p.min(past), p.max(past));
                low = low.min(a);
                high = high.max(b);
                points.push((a, b));
            }
            total_vertices += points.len();
            self.body_bounds.push((low - grow, high + grow));
        }

        // A body participates if it collides with itself or overlaps at least one other body it interacts with.
        self.active_body.clear();
        self.active_body.resize(bodies_u, false);
        for a in 0..dyn_count {
            if cluster[a as usize].self_collision && cluster[a as usize].thickness > 0.0 {
                self.active_body[a as usize] = true;
            }
            for b in 0..bodies {
                if a != b
                    && self.pair_table[a as usize * bodies_u + b as usize].is_some()
                    && overlap(&self.body_bounds[a as usize], &self.body_bounds[b as usize])
                {
                    self.active_body[a as usize] = true;
                    self.active_body[b as usize] = true;
                }
            }
        }
        if self.active_body.iter().all(|&x| !x) {
            return;
        }

        // A vertex participates in multiple faces and segments. Compute its
        // motion bounds once and share the read-only array across both grids.
        // In a one-way garment pair (e.g. shirt on trousers) there are
        // no same-layer contacts. Index just the opposing segments, and
        // exclude primitives beyond the other layer's swept, padded extent.
        let paired = dyn_count == 1 && bodies == 2;
        let layers = paired && !any_self;
        let extent = &self.body_bounds;
        let bounds = &self.vertex_bounds;
        let active = &self.active_body;
        let build = |segments: bool, grid: &mut Grid, list: &mut Vec<Prim>| {
            list.clear();
            grid.build(
                cell,
                (0..bodies)
                    .filter(|&b| active[b as usize] && !(layers && segments && b == 0))
                    .flat_map(|body| {
                        let topo = World::topology(cluster, world.surfaces, body);
                        let vertices = &bounds[body as usize];
                        let count = if segments { topo.edges.len() } else { topo.triangles.len() };
                        (0..count).map(move |index| {
                            let combine = |a: Bounds, b: Bounds| (a.0.min(b.0), a.1.max(b.1));
                            let at = |v: u32| vertices[v as usize];
                            let bbox = if segments {
                                let [a, b] = topo.edges[index].map(at);
                                combine(a, b)
                            } else {
                                let [a, b, c] = topo.triangles[index].map(at);
                                combine(combine(a, b), c)
                            };
                            (Prim { body, index: index as u32 }, bbox)
                        })
                    })
                    .filter(|(prim, bbox)| {
                        !paired || (prim.body == 0 && any_self) || overlap(bbox, &extent[1 - prim.body as usize])
                    })
                    .map(|(prim, bbox)| {
                        list.push(prim);
                        bbox
                    }),
            );
        };
        let need_edges =
            cluster.iter().any(|b| b.self_collision || !b.peers.is_empty() || !b.external_peers.is_empty());
        if need_edges && !cfg!(target_os = "emscripten") && total_vertices >= 512 {
            let jobs = [
                Mutex::new((&mut self.triangles, &mut self.triangle_list)),
                Mutex::new((&mut self.segments, &mut self.segment_list)),
            ];
            JobSystem::get().parallel_for(2, |i| {
                let mut job = jobs[i].lock().unwrap_or_else(|e| e.into_inner());
                let (grid, list) = &mut *job;
                build(i == 1, grid, list);
            });
        } else {
            build(false, &mut self.triangles, &mut self.triangle_list);
            self.segment_list.clear();
            if need_edges {
                build(true, &mut self.segments, &mut self.segment_list);
            }
        }
        let pair_table = &self.pair_table;
        let neighbours_cache = &self.neighbours_cache;
        let get_nb = |b: u32| -> Option<&Neighbours> {
            let cb = &cluster[b as usize];
            if let Some(nb) = cb.neighbours {
                return Some(nb);
            }
            let key = if cb.cache_id != 0 { cb.cache_id } else { cb.topology as *const Topology as u64 };
            neighbours_cache.get(&key).map(|c| &c.neighbours)
        };
        let pairs = &mut self.pairs;
        // A one-way contact can also put a read-only point against the interior of a
        // dynamic face. In either direction only particles in the cluster may yield.
        let query_external = cluster.iter().any(|b| !b.external_peers.is_empty() && !b.topology.triangles.is_empty());
        for body in 0..if query_external { bodies } else { dyn_count } {
            if !self.active_body[body as usize] {
                continue;
            }
            let nb = if body < dyn_count { get_nb(body) } else { None };
            let row = body as usize * bodies_u;
            let len = World::topology(cluster, world.surfaces, body).len();
            collect_pairs(len, &mut self.batches, pairs, |i, pairs| {
                let i = i as u32;
                let (low, high) = bounds[body as usize][i as usize];
                let at = (low - grow, high + grow);
                if paired && (layers || body == 1) && !overlap(&at, &extent[1 - body as usize]) {
                    return;
                }
                let wi = World::weight(cluster, body, i);
                self.triangles.query(&at, 0, |found| {
                    let t = self.triangle_list[found as usize];
                    let settings = if body < dyn_count {
                        pair_table[row + t.body as usize]
                    } else if t.body < dyn_count {
                        pair_table[t.body as usize * bodies_u + body as usize]
                    } else {
                        None
                    };
                    let Some((h, resolve_rest)) = settings else { return };
                    let c = World::topology(cluster, world.surfaces, t.body).triangles[t.index as usize];
                    if body == t.body && c.iter().any(|&c| c == i || nb.is_some_and(|n| n.tied(i, c))) {
                        return;
                    }
                    if wi + c.iter().map(|&c| World::weight(cluster, t.body, c)).sum::<f32>() <= 0.0 {
                        return;
                    }
                    let at_p = World::pose(cluster, world.surfaces, body, i);
                    let [a, b, cp] = c.map(|c| World::pose(cluster, world.surfaces, t.body, c));
                    let (closest, weights) = closest_on_triangle(at_p, a, b, cp);
                    let posed = (at_p - closest).length();
                    let min_w = if body == t.body { 0.02 } else { 1e-3 };
                    let rest_overlap = resolve_rest
                        && posed < h * 0.75
                        && weights.iter().all(|&w| w > min_w)
                        && face_normal([a, b, cp]) != Vec3::ZERO;
                    if let Some(keep) = kept(posed, h, rest_overlap) {
                        pairs.push(Pair {
                            first: Prim { body, index: i },
                            second: t,
                            point: true,
                            interior_only: false,
                            keep,
                        });
                    }
                });
            });
        }
        // Segments of dynamic bodies against segments.
        if self.segment_list.is_empty() {
            return;
        }
        let mut offset = 0;
        for body in 0..dyn_count {
            if !self.active_body[body as usize] {
                continue;
            }
            let nb = get_nb(body);
            let row = body as usize * bodies_u;
            let topo = cluster[body as usize].topology;
            collect_pairs(topo.edges.len(), &mut self.batches, pairs, |e, pairs| {
                let [i, j] = topo.edges[e];
                let (a, b) = bounds[body as usize][i as usize];
                let (c, d) = bounds[body as usize][j as usize];
                let (low, high) = (a.min(c), b.max(d));
                let at = (low - grow, high + grow);
                if layers && !overlap(&at, &extent[1]) {
                    return;
                }
                let wij = World::weight(cluster, body, i) + World::weight(cluster, body, j);
                // Segments are inserted in active body / edge order, then external bodies.
                let first = if layers { 0 } else { (offset + e + 1) as u32 };
                self.segments.query(&at, first, |found| {
                    let s = self.segment_list[found as usize];
                    let Some((h, resolve_rest)) = pair_table[row + s.body as usize] else { return };
                    let other_topo = World::topology(cluster, world.surfaces, s.body);
                    let [k, l] = other_topo.edges[s.index as usize];
                    if body == s.body {
                        let tied = |a: u32, b: u32| a == b || nb.is_some_and(|n| n.tied(a, b));
                        if tied(i, k) || tied(i, l) || tied(j, k) || tied(j, l) {
                            return;
                        }
                    }
                    let weight = wij + World::weight(cluster, s.body, k) + World::weight(cluster, s.body, l);
                    if weight <= 0.0 {
                        return;
                    }
                    let (a, b) =
                        (World::pose(cluster, world.surfaces, body, i), World::pose(cluster, world.surfaces, body, j));
                    let (c, d) = (
                        World::pose(cluster, world.surfaces, s.body, k),
                        World::pose(cluster, world.surfaces, s.body, l),
                    );
                    let (u, v) = closest_on_segments(a, b, c, d);
                    let posed = (a.lerp(b, u) - c.lerp(d, v)).length();
                    let rest_overlap = resolve_rest && posed < h * 0.6 && u > 0.02 && u < 0.98 && v > 0.02 && v < 0.98;
                    if let Some(keep) = kept(posed, h, rest_overlap) {
                        let first = Prim { body, index: e as u32 };
                        let interior_only = !topo.triangles.is_empty() && !other_topo.triangles.is_empty();
                        pairs.push(Pair { first, second: s, point: false, interior_only, keep });
                    }
                });
            });
            offset += topo.edges.len();
        }
    }
}

/// How fast a particle moves, as the particle being pushed sees it (`own`: its body and index).
fn velocity(
    cluster: &[CoupledBody<'_>],
    external: &[Surface<'_>],
    body: u32,
    i: u32,
    own_body: u32,
    own: u32,
    dt: f32,
) -> Vec3 {
    let b = body as usize;
    if b < cluster.len() {
        let p = &cluster[b].particles;
        (p.positions[i as usize] - p.old[i as usize]) / dt
    } else {
        let surface = &external[b - cluster.len()];
        let carried = cluster[own_body as usize].particles.carried[own as usize];
        (surface.now[i as usize] - surface.before[i as usize] - carried) / dt
    }
}

#[derive(Clone, Copy, Debug)]
struct Projection {
    push: Push,
    members: [(u32, u32, f32); 4],
}

/// No particle state is changed during prediction. First-pass misses must
/// also be re-tested if an earlier correction has moved any of the vertices.
fn predict(pairs: &[Pair], cluster: &[CoupledBody<'_>], world: &World, out: &mut Vec<Option<Projection>>) -> bool {
    if cfg!(target_os = "emscripten") || pairs.len() < 384 || JobSystem::get().worker_count() == 0 {
        return false;
    }
    out.resize(pairs.len(), None);
    let count = pairs.len().div_ceil(1024).clamp(2, 4);
    let size = pairs.len().div_ceil(count);
    let mut chunks = out.chunks_mut(size);
    let lanes: [_; 4] = std::array::from_fn(|_| Mutex::new(chunks.next().unwrap_or_default()));
    JobSystem::get().parallel_for(count, |i| {
        let mut lane = lanes[i].lock().unwrap_or_else(|e| e.into_inner());
        for (slot, &pair) in lane.iter_mut().zip(&pairs[i * size..]) {
            *slot = evaluate(cluster, world, pair);
        }
    });
    true
}

#[inline]
fn changed(cluster: &[CoupledBody<'_>], world: &World, pair: Pair, since: u8) -> bool {
    let moved =
        |body: u32, i: u32| cluster.get(body as usize).is_some_and(|b| b.particles.contact_pass[i as usize] >= since);
    let (a, b) = (pair.first, pair.second);
    if pair.point {
        moved(a.body, a.index)
            || World::topology(cluster, world.surfaces, b.body).triangles[b.index as usize]
                .iter()
                .any(|&v| moved(b.body, v))
    } else {
        [a, b].iter().any(|e| {
            World::topology(cluster, world.surfaces, e.body).edges[e.index as usize].iter().any(|&v| moved(e.body, v))
        })
    }
}

fn evaluate(cluster: &[CoupledBody<'_>], world: &World, pair: Pair) -> Option<Projection> {
    let h = pair.keep;
    // The particles of the contact with their share of the push (negative: the other way).
    let (push, members) = match pair {
        Pair { first: point, second: t, point: true, .. } => {
            let c = World::topology(cluster, world.surfaces, t.body).triangles[t.index as usize];
            let at = |i: u32, body: u32| {
                [
                    World::now(cluster, world.surfaces, body, i),
                    world.before(cluster, body, i),
                    World::pose(cluster, world.surfaces, body, i),
                ]
            };
            let corner = c.map(|c| at(c, t.body));
            let triangle: [[Vec3; 3]; 3] = std::array::from_fn(|k| [corner[0][k], corner[1][k], corner[2][k]]);
            let (push, w) = point_push(at(point.index, point.body), triangle, h)?;
            let members =
                [(point.body, point.index, 1.0), (t.body, c[0], -w[0]), (t.body, c[1], -w[1]), (t.body, c[2], -w[2])];
            (push, members)
        }
        Pair { first: a, second: b, point: false, interior_only, .. } => {
            let ([i, j], [k, l]) = (
                World::topology(cluster, world.surfaces, a.body).edges[a.index as usize],
                World::topology(cluster, world.surfaces, b.body).edges[b.index as usize],
            );
            let of = |s: Prim, [i, j]: [u32; 2]| {
                [
                    [World::now(cluster, world.surfaces, s.body, i), World::now(cluster, world.surfaces, s.body, j)],
                    [world.before(cluster, s.body, i), world.before(cluster, s.body, j)],
                    [World::pose(cluster, world.surfaces, s.body, i), World::pose(cluster, world.surfaces, s.body, j)],
                ]
            };
            let (push, s, t) = segment_push(of(a, [i, j]), of(b, [k, l]), h, interior_only)?;
            let members = [(a.body, i, 1.0 - s), (a.body, j, s), (b.body, k, t - 1.0), (b.body, l, -t)];
            (push, members)
        }
    };
    if push.depth < 1e-6 {
        return None;
    }
    Some(Projection { push, members })
}

fn resolve(
    cluster: &mut [CoupledBody<'_>],
    world: &World,
    dt: f32,
    pair: Pair,
    relaxation: f32,
    pass: u8,
    prediction: Option<Option<Projection>>,
) {
    let external = world.surfaces;
    if pass > 1 && !changed(cluster, world, pair, pass - 1) {
        return;
    }
    let result = match prediction {
        Some(hit) if !changed(cluster, world, pair, pass) => hit,
        _ => evaluate(cluster, world, pair),
    };
    let Some(projection) = result else {
        return;
    };
    let Projection { push, members } = projection;
    let total: f32 = members.iter().map(|&(body, i, share)| World::weight(cluster, body, i) * share * share).sum();
    if total <= 1e-6 {
        return;
    }
    let scale = push.depth / total * relaxation;
    // What each particle moves against: the velocity both sides share once they no longer close in on each other
    // (each side's before the push, the lighter giving more), so a contact takes speed away and returns none. A
    // side that cannot move, pinned or a one-sided cloth, sets that velocity alone.
    let against: [Vec3; 4] = std::array::from_fn(|k| {
        let (body, i, share) = members[k];
        if World::weight(cluster, body, i) <= 0.0 {
            return Vec3::ZERO;
        }
        let side = |first: bool| {
            let own = members.iter().filter(|&&(.., s)| (s > 0.0) == first);
            own.fold((Vec3::ZERO, 0.0), |(sum, give), &(b, j, s)| {
                let moving = velocity(cluster, external, b, j, body, i, dt) * s.abs();
                (sum + moving, give + World::weight(cluster, b, j) * s * s)
            })
        };
        let ((mine, my_give), (theirs, their_give)) = (side(share > 0.0), side(share <= 0.0));
        let give = my_give + their_give;
        if give > 1e-9 { (mine * their_give + theirs * my_give) / give } else { theirs }
    });
    for (&(body, i, share), surface) in members.iter().zip(against) {
        let weight = World::weight(cluster, body, i);
        if weight * share.abs() <= 1e-6 || (body as usize) >= cluster.len() {
            continue;
        }
        let moved = push.normal * (scale * weight * share);
        let p = &mut cluster[body as usize].particles;
        let idx = i as usize;
        p.contact_pass[idx] = pass;
        p.positions[idx] += moved;
        p.old[idx] += moved;
        let normal = if share > 0.0 { push.normal } else { -push.normal };
        p.touch(idx, &Contact { normal, depth: push.depth, at: p.positions[idx] }, surface);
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
    fn parallel_contact_batches_preserve_order_and_drop_stale_pairs() {
        let mut scratch = Vec::new();
        let mut pairs = Vec::new();
        for count in [8195, 512, 3, 0, 901] {
            pairs.clear();
            collect_pairs(count, &mut scratch, &mut pairs, |i, out| {
                for j in 0..i % 5 {
                    let first = Prim { body: 0, index: i as u32 };
                    let second = Prim { body: 0, index: j as u32 };
                    out.push(Pair { first, second, point: false, interior_only: true, keep: 0.01 });
                }
            });
            let expected = (0..count as u32).flat_map(|i| (0..i % 5).map(move |j| (i, j)));
            assert!(pairs.iter().map(|p| (p.first.index, p.second.index)).eq(expected));
        }
    }

    #[test]
    fn a_later_contact_can_activate_an_earlier_one_on_the_next_pass() {
        let floors = [FLOOR, FLOOR.map(|v| v + Vec3::new(0.0, 0.14, 0.0))];
        let face = Topology { triangles: vec![[0, 1, 2]], ..Default::default() };
        let surfaces = floors.each_ref().map(|p| Surface { now: p, before: p, base: p, topology: &face });
        let world = World { surfaces: &surfaces, drift: Vec3::ZERO };
        let point = [v(0.0, 0.105, 0.0)];
        let mut particles = Particles::new(1, Default::default());
        particles.positions[0] = point[0];
        particles.old[0] = point[0];
        particles.start[0] = point[0];
        particles.inv_masses.push(1.0);
        let topology = Topology::default();
        let mut cluster = [CoupledBody {
            particles: &mut particles,
            topology: &topology,
            cache_id: 0,
            neighbours: None,
            base: &point,
            thickness: 0.1,
            self_collision: false,
            resolve_rest: false,
            peers: &[],
            external_peers: &[0, 1],
        }];
        let pair = |body| Pair {
            first: Prim { body: 0, index: 0 },
            second: Prim { body, index: 0 },
            point: true,
            interior_only: false,
            keep: 0.1,
        };
        let mut step = |body, pass| {
            resolve(&mut cluster, &world, 1.0 / 60.0, pair(body), 0.5, pass, None);
            cluster[0].particles.positions[0].y
        };
        assert_eq!(step(1, 1), point[0].y);
        let below = step(2, 1);
        assert!(below < 0.1);
        let lifted = step(1, 2);
        assert!(lifted > below);
        assert!(step(2, 2) < lifted);
    }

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

    #[test]
    fn continuous_ccd_catches_rotating_triangle_and_crossing_edges() {
        let tri_before = [v(-1.0, 0.0, -1.0), v(0.0, 0.0, 1.0), v(1.0, 0.0, -1.0)];
        // Triangle rotates/tilts and rises while particle plunges rapidly from y = 0.6 to y = -0.6.
        let tri_now = [v(-1.0, 0.25, -1.0), v(0.0, 0.15, 1.0), v(1.0, 0.05, -1.0)];
        let tri_pose = [tri_now, tri_before, tri_before];
        let p = point_push([v(0.0, -0.6, 0.0), v(0.0, 0.6, 0.0), v(0.0, 0.6, 0.0)], tri_pose, 0.05)
            .expect("CCD catches particle passing through moving tilted triangle");
        assert!(p.0.normal.y > 0.5 && p.0.depth > 0.5, "pushed back up to start side: {:?} {}", p.0.normal, p.0.depth);

        // Two fast skew segments swapping sides linearly while translating along X/Y.
        let a_before = [v(-1.0, 0.4, 0.0), v(1.0, 0.4, 0.0)];
        let a_now = [v(-1.0, -0.3, 0.0), v(1.0, -0.3, 0.0)];
        let b_before = [v(0.0, 0.0, -1.0), v(0.0, 0.0, 1.0)];
        let b_now = [v(0.1, 0.1, -1.0), v(0.1, 0.1, 1.0)];
        let (push, s, t) = segment_push([a_now, a_before, a_before], [b_now, b_before, b_before], 0.05, true)
            .expect("CCD catches crossing segments");
        assert!(push.normal.y > 0.9 && push.depth > 0.4 && s > 0.1 && s < 0.9 && t > 0.1 && t < 0.9);
        assert!(ccd_edge_edge(a_before, a_now, b_before, b_now, 0.05));
    }
    #[test]
    #[cfg(not(target_os = "emscripten"))]
    fn predicted_miss_is_retested_after_a_neighbour_moves() {
        if JobSystem::get().worker_count() == 0 {
            return;
        }
        let floors = [FLOOR, FLOOR.map(|v| v + Vec3::new(0.0, 0.14, 0.0))];
        let face = Topology { triangles: vec![[0, 1, 2]], ..Default::default() };
        let surfaces = floors.each_ref().map(|p| Surface { now: p, before: p, base: p, topology: &face });
        let world = World { surfaces: &surfaces, drift: Vec3::ZERO };
        let topology = Topology::default();
        let base = vec![v(0.0, 0.105, 0.0); 389];
        let pairs: Vec<_> = (0..base.len() as u32)
            .flat_map(|index| {
                [2, 1].map(|body| Pair {
                    first: Prim { body: 0, index },
                    second: Prim { body, index: 0 },
                    point: true,
                    interior_only: false,
                    keep: 0.1,
                })
            })
            .collect();
        let run = |parallel| {
            let mut p = Particles::new(base.len(), Default::default());
            p.positions.clone_from(&base);
            p.old.clone_from(&base);
            p.start.clone_from(&base);
            p.inv_masses.resize(base.len(), 1.0);
            let mut bodies = [CoupledBody {
                particles: &mut p,
                topology: &topology,
                cache_id: 0,
                neighbours: None,
                base: &base,
                thickness: 0.1,
                self_collision: false,
                resolve_rest: false,
                peers: &[],
                external_peers: &[0, 1],
            }];
            let mut results = Vec::new();
            if parallel {
                assert!(predict(&pairs, &bodies, &world, &mut results));
                assert!(results[0].is_some() && results[1].is_none());
            }
            for (i, &pair) in pairs.iter().enumerate() {
                resolve(&mut bodies, &world, 1.0 / 60.0, pair, 0.5, 1, results.get(i).copied());
            }
            assert!(p.positions[0].y < base[0].y);
            (p.positions, p.old, p.contact_pass)
        };
        assert_eq!(run(true), run(false));
    }
}
