//! A bounding volume hierarchy over triangles (binned surface area heuristic) with closest-hit and any-hit rays.

use zengine_math::{Aabb, Vec3};

/// A triangle of the baked scene: world positions and an index into the caller's per-triangle data.
#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub p: [Vec3; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub bounds: Aabb,
    /// Leaf: first triangle (into `order`) and count; inner: the left child (the right one follows it), count 0.
    pub first: u32,
    pub count: u32,
}

/// The nearest intersection of a ray: distance, triangle and barycentrics (u for p1, v for p2).
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub t: f32,
    pub tri: u32,
    pub u: f32,
    pub v: f32,
}

pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangle indices, leaves own contiguous ranges.
    order: Vec<u32>,
    tris: Vec<Triangle>,
}

/// What a ray makes of a triangle it hit.
enum Seen {
    Stop,
    /// Whatever else counts is nearer.
    Nearer,
    /// As if it were not there.
    Through,
}

const LEAF: usize = 4;
const BINS: usize = 12;
const MOST_UNSPLIT: usize = 16;

fn centroid(t: &Triangle) -> Vec3 {
    (t.p[0] + t.p[1] + t.p[2]) * (1.0 / 3.0)
}

fn bounds_of(t: &Triangle) -> Aabb {
    Aabb::from_points(t.p)
}

fn area(b: &Aabb) -> f32 {
    if !b.is_valid() {
        return 0.0;
    }
    let d = b.max - b.min;
    d.x * d.y + d.y * d.z + d.z * d.x
}

impl Bvh {
    pub fn new(tris: Vec<Triangle>) -> Bvh {
        let mut bvh = Bvh { nodes: Vec::new(), order: (0..tris.len() as u32).collect(), tris };
        if !bvh.tris.is_empty() {
            let centroids: Vec<Vec3> = bvh.tris.iter().map(centroid).collect();
            let boxes: Vec<Aabb> = bvh.tris.iter().map(bounds_of).collect();
            bvh.nodes.push(Node { bounds: Aabb::default(), first: 0, count: bvh.tris.len() as u32 });
            bvh.split(0, &centroids, &boxes);
        }
        bvh
    }

    pub fn triangles(&self) -> &[Triangle] {
        &self.tris
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// Triangle indices in the order leaves refer to them.
    pub fn order(&self) -> &[u32] {
        &self.order
    }

    /// Bounds of everything (the empty box without triangles).
    pub fn bounds(&self) -> Aabb {
        self.nodes.first().map_or_else(Aabb::default, |n| n.bounds)
    }

    fn split(&mut self, node: usize, centroids: &[Vec3], boxes: &[Aabb]) {
        let (first, count) = (self.nodes[node].first as usize, self.nodes[node].count as usize);
        let range = first..first + count;
        let mut bounds = Aabb::default();
        let mut cb = Aabb::default();
        for &i in &self.order[range.clone()] {
            bounds.encapsulate(&boxes[i as usize]);
            cb.encapsulate_point(centroids[i as usize]);
        }
        self.nodes[node].bounds = bounds;
        if count <= LEAF {
            return;
        }
        // Binned SAH across all 3 axes using O(BINS) prefix/suffix scans.
        let ext = cb.max - cb.min;
        let mut best_cost = f32::MAX;
        let mut best_axis = 0usize;
        let mut best_split = 0usize;
        for axis in 0..3 {
            if ext[axis] <= 1e-9 {
                continue;
            }
            let scale = BINS as f32 / ext[axis];
            let min_a = cb.min[axis];
            let mut bin_box = [Aabb::default(); BINS];
            let mut bin_count = [0usize; BINS];
            for &i in &self.order[range.clone()] {
                let b = (((centroids[i as usize][axis] - min_a) * scale) as usize).min(BINS - 1);
                bin_box[b].encapsulate(&boxes[i as usize]);
                bin_count[b] += 1;
            }
            let mut left_area = [0.0f32; BINS];
            let mut left_cnt = [0usize; BINS];
            let mut lb = Aabb::default();
            let mut lc = 0usize;
            for b in 0..BINS - 1 {
                if bin_count[b] > 0 {
                    lb.encapsulate(&bin_box[b]);
                    lc += bin_count[b];
                }
                left_area[b] = area(&lb);
                left_cnt[b] = lc;
            }
            let mut rb = Aabb::default();
            let mut rc = 0usize;
            for b in (1..BINS).rev() {
                if bin_count[b] > 0 {
                    rb.encapsulate(&bin_box[b]);
                    rc += bin_count[b];
                }
                let l_cnt = left_cnt[b - 1];
                if l_cnt > 0 && rc > 0 {
                    let cost = left_area[b - 1] * l_cnt as f32 + area(&rb) * rc as f32;
                    if cost < best_cost {
                        best_cost = cost;
                        best_axis = axis;
                        best_split = b;
                    }
                }
            }
        }
        if best_split == 0 {
            return;
        }
        // A large triangle among small ones (a floor and what stands on it) makes every split look useless: both sides
        // are as wide as the node. Rays would then test all its triangles, so only small nodes may stay whole.
        if count <= MOST_UNSPLIT && best_cost >= area(&bounds) * count as f32 {
            return; // splitting does not pay
        }
        // Partition the range: bins below the split first.
        let scale = BINS as f32 / ext[best_axis];
        let min_a = cb.min[best_axis];
        let slice = &mut self.order[range];
        let mut mid = 0;
        for k in 0..slice.len() {
            let b = (((centroids[slice[k] as usize][best_axis] - min_a) * scale) as usize).min(BINS - 1);
            if b < best_split {
                slice.swap(k, mid);
                mid += 1;
            }
        }
        if mid == 0 || mid == count {
            return;
        }
        let left = self.nodes.len();
        self.nodes.push(Node { bounds: Aabb::default(), first: first as u32, count: mid as u32 });
        self.nodes.push(Node { bounds: Aabb::default(), first: (first + mid) as u32, count: (count - mid) as u32 });
        self.nodes[node].first = left as u32;
        self.nodes[node].count = 0;
        self.split(left, centroids, boxes);
        self.split(left + 1, centroids, boxes);
    }

    /// The nearest triangle along `dir` from `origin` closer than `max_t`.
    pub fn closest(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<Hit> {
        self.closest_where(origin, dir, max_t, |_, _, _| true)
    }

    /// Whether anything is along `dir` from `origin` closer than `max_t` (shadow rays).
    pub fn occluded(&self, origin: Vec3, dir: Vec3, max_t: f32) -> bool {
        self.occluded_where(origin, dir, max_t, |_, _, _| true)
    }

    /// The same as [`Bvh::closest`] over the points that `solid` (triangle, u, v) lets count: holes of alpha tested surfaces.
    pub fn closest_where(
        &self,
        origin: Vec3,
        dir: Vec3,
        max_t: f32,
        solid: impl Fn(u32, f32, f32) -> bool,
    ) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        self.walk(origin, dir, max_t, |t, tri, u, v| {
            if !solid(tri, u, v) {
                return Seen::Through;
            }
            if best.is_none_or(|b| t < b.t) {
                best = Some(Hit { t, tri, u, v });
            }
            Seen::Nearer
        });
        best
    }

    /// The same as [`Bvh::occluded`] over the points that `solid` lets count.
    pub fn occluded_where(&self, origin: Vec3, dir: Vec3, max_t: f32, solid: impl Fn(u32, f32, f32) -> bool) -> bool {
        let mut hit = false;
        self.walk(origin, dir, max_t, |_, tri, u, v| {
            if !solid(tri, u, v) {
                return Seen::Through;
            }
            hit = true;
            Seen::Stop
        });
        hit
    }

    /// Visits the triangles the ray hits (nearer than the best so far for closest-hit).
    fn walk(&self, origin: Vec3, dir: Vec3, mut max_t: f32, mut found: impl FnMut(f32, u32, f32, f32) -> Seen) {
        if self.nodes.is_empty() {
            return;
        }
        let inv = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let Some(root_t) = slab_t(&self.nodes[0].bounds, origin, inv, max_t) else {
            return;
        };
        let mut stack = [(0u32, 0.0f32); 64];
        stack[0] = (0, root_t);
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let (idx, t_near) = stack[sp];
            if t_near >= max_t {
                continue;
            }
            let n = &self.nodes[idx as usize];
            if n.count > 0 {
                for &i in &self.order[n.first as usize..(n.first + n.count) as usize] {
                    if let Some((t, u, v)) = intersect(&self.tris[i as usize], origin, dir)
                        && t < max_t
                    {
                        match found(t, i, u, v) {
                            Seen::Stop => return,
                            Seen::Nearer => max_t = t,
                            Seen::Through => {}
                        }
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = n.first;
                let r = l + 1;
                let tl = slab_t(&self.nodes[l as usize].bounds, origin, inv, max_t);
                let tr = slab_t(&self.nodes[r as usize].bounds, origin, inv, max_t);
                match (tl, tr) {
                    (Some(a), Some(b)) => {
                        if a <= b {
                            stack[sp] = (r, b);
                            stack[sp + 1] = (l, a);
                        } else {
                            stack[sp] = (l, a);
                            stack[sp + 1] = (r, b);
                        }
                        sp += 2;
                    }
                    (Some(a), None) => {
                        stack[sp] = (l, a);
                        sp += 1;
                    }
                    (None, Some(b)) => {
                        stack[sp] = (r, b);
                        sp += 1;
                    }
                    (None, None) => {}
                }
            }
        }
    }
}

/// Ray / box test returning entry distance `t_near` when hit within `max_t`.
#[inline]
fn slab_t(b: &Aabb, o: Vec3, inv: Vec3, max_t: f32) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, max_t);
    for a in 0..3 {
        let (near, far) = ((b.min[a] - o[a]) * inv[a], (b.max[a] - o[a]) * inv[a]);
        let (lo, hi) = if near <= far { (near, far) } else { (far, near) };
        t0 = t0.max(lo);
        t1 = t1.min(hi);
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// Ray / box test (slabs) within `max_t`.
pub fn slab(b: &Aabb, o: Vec3, inv: Vec3, max_t: f32) -> bool {
    slab_t(b, o, inv, max_t).is_some()
}

/// Möller-Trumbore, both faces: (t, u, v).
fn intersect(t: &Triangle, o: Vec3, d: Vec3) -> Option<(f32, f32, f32)> {
    let e1 = t.p[1] - t.p[0];
    let e2 = t.p[2] - t.p[0];
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - t.p[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let dist = e2.dot(q) * inv;
    (dist > 1e-5).then_some((dist, u, v))
}
