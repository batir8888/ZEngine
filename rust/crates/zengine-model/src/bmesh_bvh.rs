//! Fast triangle BVH built from a `BMesh` for raycasting, closest-surface queries (`shrinkwrap`,
//! Voxel Remesh SDF), highpoly→lowpoly texture baking, and spatial contact / self-intersection checks.

use zengine_math::{Aabb, Ray, Vec2, Vec3, ray_triangle};

use crate::bmesh::{BMesh, FaceId, triangulate_polygon_indices};

#[derive(Clone, Copy, Debug)]
pub struct BvhTri {
    pub vertices: [crate::VertId; 3],
    pub face: FaceId,
    pub material: u16,
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub n0: Vec3,
    pub n1: Vec3,
    pub n2: Vec3,
    pub uv0: Vec2,
    pub uv1: Vec2,
    pub uv2: Vec2,
    pub face_normal: Vec3,
    pub bounds: Aabb,
    pub centroid: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub t: f32,
    pub tri_index: usize,
    pub face: FaceId,
    pub position: Vec3,
    pub normal: Vec3,
    pub face_normal: Vec3,
    pub uv: Vec2,
    pub bary: [f32; 3],
    pub material: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct ClosestHit {
    pub dist_sq: f32,
    pub tri_index: usize,
    pub face: FaceId,
    pub position: Vec3,
    pub normal: Vec3,
    pub face_normal: Vec3,
    pub uv: Vec2,
    pub bary: [f32; 3],
}

#[derive(Clone, Debug)]
struct Node {
    bounds: Aabb,
    /// When `count > 0`, leaf covering `tris[left_or_first .. left_or_first + count]`.
    /// When `count == 0`, internal node with children `left_or_first` and `right`.
    left_or_first: u32,
    right: u32,
    count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct TriBvh {
    pub tris: Vec<BvhTri>,
    /// Compact 36-byte triangle positions parallel to `tris` for cache-dense traversal.
    tri_pos: Vec<[Vec3; 3]>,
    /// Compact 4-byte face IDs parallel to `tris` for `ignore_face` filtering without touching `BvhTri`.
    tri_faces: Vec<FaceId>,
    nodes: Vec<Node>,
}

impl TriBvh {
    pub fn build(mesh: &BMesh) -> Self {
        let mut tris = Vec::with_capacity(mesh.face_count() * 2);
        // Precompute smooth vertex normals for shading interpolation.
        let vslots = mesh.vert_slots();
        let mut vnormals = vec![Vec3::ZERO; vslots];
        for vid in mesh.vert_ids() {
            vnormals[vid.0 as usize] = mesh.vert_normal(vid);
        }

        for fid in mesh.face_ids() {
            let face = mesh.face(fid).unwrap();
            let fn_ = mesh.face_normal(fid);
            if fn_.length() < 1e-8 {
                continue;
            }
            for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
                let (va, vb, vc) = (face.verts[a], face.verts[b], face.verts[c]);
                let (p0, p1, p2) = (mesh.pos(va), mesh.pos(vb), mesh.pos(vc));
                let (n0, n1, n2) = if face.smooth {
                    (vnormals[va.0 as usize], vnormals[vb.0 as usize], vnormals[vc.0 as usize])
                } else {
                    (fn_, fn_, fn_)
                };
                let mut bounds = Aabb::default();
                bounds.encapsulate_point(p0);
                bounds.encapsulate_point(p1);
                bounds.encapsulate_point(p2);
                tris.push(BvhTri {
                    vertices: [va, vb, vc],
                    face: fid,
                    material: face.material,
                    p0,
                    p1,
                    p2,
                    n0: if n0.length() > 1e-6 { n0 } else { fn_ },
                    n1: if n1.length() > 1e-6 { n1 } else { fn_ },
                    n2: if n2.length() > 1e-6 { n2 } else { fn_ },
                    uv0: face.loops[a].uv,
                    uv1: face.loops[b].uv,
                    uv2: face.loops[c].uv,
                    face_normal: fn_,
                    bounds,
                    centroid: (p0 + p1 + p2) / 3.0,
                });
            }
        }
        Self::from_tris(tris)
    }

    pub fn from_tris(mut tris: Vec<BvhTri>) -> Self {
        if tris.is_empty() {
            return Self::default();
        }
        let mut nodes = Vec::with_capacity(tris.len() * 2);
        let len = tris.len();
        build_node(&mut tris, &mut nodes, 0, len);
        let tri_pos = tris.iter().map(|t| [t.p0, t.p1, t.p2]).collect();
        let tri_faces = tris.iter().map(|t| t.face).collect();
        Self { tris, tri_pos, tri_faces, nodes }
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    pub fn bounds(&self) -> Aabb {
        self.nodes.first().map_or_else(Aabb::default, |n| n.bounds)
    }

    /// Casts a ray and returns the nearest intersection in `[t_min, t_max]`.
    pub fn raycast(
        &self,
        origin: Vec3,
        dir: Vec3,
        t_min: f32,
        t_max: f32,
        ignore_face: Option<FaceId>,
    ) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let ray = Ray { origin, dir };
        let fast = FastRay::new(origin, dir);
        let root_t = fast.aabb(&self.nodes[0].bounds, t_max)?;
        let mut best_t = t_max;
        let mut best_idx = None;
        let mut stack = [(0u32, 0.0f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, root_t);

        while sp > 0 {
            sp -= 1;
            let (ni, t0) = stack[sp];
            if t0 > best_t {
                continue;
            }
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for i in start..end {
                    if ignore_face == Some(self.tri_faces[i]) {
                        continue;
                    }
                    let [p0, p1, p2] = self.tri_pos[i];
                    if let Some(t) = ray_triangle(&ray, p0, p1, p2)
                        && t >= t_min
                        && t < best_t
                    {
                        best_t = t;
                        best_idx = Some(i);
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = node.left_or_first;
                let r = node.right;
                let tl = fast.aabb(&self.nodes[l as usize].bounds, best_t);
                let tr = fast.aabb(&self.nodes[r as usize].bounds, best_t);
                match (tl, tr) {
                    (Some(dl), Some(dr)) => {
                        if dl < dr {
                            stack[sp] = (r, dr);
                            stack[sp + 1] = (l, dl);
                        } else {
                            stack[sp] = (l, dl);
                            stack[sp + 1] = (r, dr);
                        }
                        sp += 2;
                    }
                    (Some(dl), None) => {
                        stack[sp] = (l, dl);
                        sp += 1;
                    }
                    (None, Some(dr)) => {
                        stack[sp] = (r, dr);
                        sp += 1;
                    }
                    (None, None) => {}
                }
            }
        }

        let idx = best_idx?;
        let tr = &self.tris[idx];
        let pos = origin + dir * best_t;
        let bary = barycentric(pos, tr.p0, tr.p1, tr.p2);
        let normal = (tr.n0 * bary[0] + tr.n1 * bary[1] + tr.n2 * bary[2]).normalize();
        let uv = tr.uv0 * bary[0] + tr.uv1 * bary[1] + tr.uv2 * bary[2];
        Some(RayHit {
            t: best_t,
            tri_index: idx,
            face: tr.face,
            position: pos,
            normal: if normal.length() > 1e-6 { normal } else { tr.face_normal },
            face_normal: tr.face_normal,
            uv,
            bary,
            material: tr.material,
        })
    }

    /// Fast early-exit occlusion test (for AO rays) with child-AABB culling and near-first traversal.
    pub fn raycast_any(&self, origin: Vec3, dir: Vec3, t_min: f32, t_max: f32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let ray = Ray { origin, dir };
        let fast = FastRay::new(origin, dir);
        if fast.aabb(&self.nodes[0].bounds, t_max).is_none() {
            return false;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for &[p0, p1, p2] in &self.tri_pos[start..end] {
                    if let Some(t) = ray_triangle(&ray, p0, p1, p2)
                        && t >= t_min
                        && t <= t_max
                    {
                        return true;
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = node.left_or_first;
                let r = node.right;
                let tl = fast.aabb(&self.nodes[l as usize].bounds, t_max);
                let tr = fast.aabb(&self.nodes[r as usize].bounds, t_max);
                match (tl, tr) {
                    (Some(dl), Some(dr)) => {
                        if dl < dr {
                            stack[sp] = r;
                            stack[sp + 1] = l;
                        } else {
                            stack[sp] = l;
                            stack[sp + 1] = r;
                        }
                        sp += 2;
                    }
                    (Some(_), None) => {
                        stack[sp] = l;
                        sp += 1;
                    }
                    (None, Some(_)) => {
                        stack[sp] = r;
                        sp += 1;
                    }
                    (None, None) => {}
                }
            }
        }
        false
    }

    /// Finds the closest point on the mesh surface to `query`.
    pub fn closest_point(&self, query: Vec3) -> Option<ClosestHit> {
        self.closest_point_within(query, f32::INFINITY)
    }

    pub fn closest_point_within(&self, query: Vec3, max_dist: f32) -> Option<ClosestHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_sq = if max_dist.is_finite() { max_dist * max_dist } else { f32::INFINITY };
        let root_d = point_aabb_dist_sq(query, &self.nodes[0].bounds);
        if root_d > best_sq {
            return None;
        }
        let mut best: Option<(usize, Vec3, [f32; 3])> = None;

        let mut stack = [(0u32, 0.0f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, root_d);

        while sp > 0 {
            sp -= 1;
            let (ni, nd) = stack[sp];
            if nd > best_sq {
                continue;
            }
            let node = &self.nodes[ni as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for (offset, &[p0, p1, p2]) in self.tri_pos[start..end].iter().enumerate() {
                    let (cp, bary) = closest_point_on_tri(query, p0, p1, p2);
                    let d = cp - query;
                    let dsq = d.dot(d);
                    if dsq < best_sq {
                        best_sq = dsq;
                        best = Some((start + offset, cp, bary));
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = node.left_or_first;
                let r = node.right;
                let dl = point_aabb_dist_sq(query, &self.nodes[l as usize].bounds);
                let dr = point_aabb_dist_sq(query, &self.nodes[r as usize].bounds);
                if dl < dr {
                    if dr <= best_sq {
                        stack[sp] = (r, dr);
                        sp += 1;
                    }
                    if dl <= best_sq {
                        stack[sp] = (l, dl);
                        sp += 1;
                    }
                } else {
                    if dl <= best_sq {
                        stack[sp] = (l, dl);
                        sp += 1;
                    }
                    if dr <= best_sq {
                        stack[sp] = (r, dr);
                        sp += 1;
                    }
                }
            }
        }

        let (idx, pos, bary) = best?;
        let tr = &self.tris[idx];
        let normal = (tr.n0 * bary[0] + tr.n1 * bary[1] + tr.n2 * bary[2]).normalize();
        let uv = tr.uv0 * bary[0] + tr.uv1 * bary[1] + tr.uv2 * bary[2];
        Some(ClosestHit {
            dist_sq: best_sq,
            tri_index: idx,
            face: tr.face,
            position: pos,
            normal: if normal.length() > 1e-6 { normal } else { tr.face_normal },
            face_normal: tr.face_normal,
            uv,
            bary,
        })
    }

    /// Invokes `f(tri_index)` for every triangle whose AABB overlaps `box_q`.
    pub fn query_aabb<F: FnMut(usize)>(&self, box_q: &Aabb, mut f: F) {
        if self.nodes.is_empty() || !aabb_overlaps(&self.nodes[0].bounds, box_q) {
            return;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for (offset, &[p0, p1, p2]) in self.tri_pos[start..end].iter().enumerate() {
                    let tmin = p0.min(p1).min(p2);
                    let tmax = p0.max(p1).max(p2);
                    if tmin.x <= box_q.max.x
                        && tmax.x >= box_q.min.x
                        && tmin.y <= box_q.max.y
                        && tmax.y >= box_q.min.y
                        && tmin.z <= box_q.max.z
                        && tmax.z >= box_q.min.z
                    {
                        f(start + offset);
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = node.left_or_first;
                let r = node.right;
                if aabb_overlaps(&self.nodes[l as usize].bounds, box_q) {
                    stack[sp] = l;
                    sp += 1;
                }
                if aabb_overlaps(&self.nodes[r as usize].bounds, box_q) {
                    stack[sp] = r;
                    sp += 1;
                }
            }
        }
    }

    /// Signed distance to a closed mesh using closest surface + generalized winding / ray-parity sign.
    pub fn signed_distance(&self, query: Vec3) -> f32 {
        let Some(hit) = self.closest_point(query) else { return f32::INFINITY };
        let dist = hit.dist_sq.sqrt();
        // Inside test via odd-even ray parity along an oblique axis to avoid grazing edges.
        let dir = Vec3::new(0.731_21, 0.489_17, 0.475_31).normalize();
        let inside = self.ray_parity_inside(query, dir);
        if inside { -dist } else { dist }
    }

    /// Narrow-band signed distance query: returns `Some(signed_dist)` when the unsigned distance is
    /// `<= max_dist`, or `None` when the query lies farther than `max_dist` from the surface.
    pub fn signed_distance_within(&self, query: Vec3, max_dist: f32) -> Option<f32> {
        let hit = self.closest_point_within(query, max_dist)?;
        let dist = hit.dist_sq.sqrt();
        let dir = Vec3::new(0.731_21, 0.489_17, 0.475_31).normalize();
        let inside = self.ray_parity_inside(query, dir);
        Some(if inside { -dist } else { dist })
    }

    /// Counts ray intersections with all triangles; odd count = inside closed manifold mesh.
    pub fn ray_parity_inside(&self, origin: Vec3, dir: Vec3) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let fast = FastRay::new(origin, dir);
        if fast.aabb(&self.nodes[0].bounds, f32::INFINITY).is_none() {
            return false;
        }
        let ray = Ray { origin, dir };
        let mut hits = 0u32;
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start + node.count as usize;
                for &[p0, p1, p2] in &self.tri_pos[start..end] {
                    if let Some(t) = ray_triangle(&ray, p0, p1, p2)
                        && t > 1e-6
                    {
                        hits += 1;
                    }
                }
            } else if sp + 2 <= stack.len() {
                let l = node.left_or_first;
                let r = node.right;
                if fast.aabb(&self.nodes[l as usize].bounds, f32::INFINITY).is_some() {
                    stack[sp] = l;
                    sp += 1;
                }
                if fast.aabb(&self.nodes[r as usize].bounds, f32::INFINITY).is_some() {
                    stack[sp] = r;
                    sp += 1;
                }
            }
        }
        hits % 2 == 1
    }

    /// Rejects vertex edits that fold or invert any triangle relative to the snapshot.
    pub(crate) fn preserves_winding(&self, mesh: &BMesh) -> bool {
        self.tris.iter().all(|tri| {
            let [a, b, c] = tri.vertices.map(|id| mesh.pos(id));
            let area = (b - a).cross(c - a);
            let old = (tri.p1 - tri.p0).cross(tri.p2 - tri.p0);
            area.length().is_finite() && (old.dot(old) < 1e-30 || area.dot(old) > 1e-4 * old.dot(old))
        })
    }
}

struct FastRay {
    origin: [f32; 3],
    inv_dir: [f32; 3],
    zero_axis: [bool; 3],
}

impl FastRay {
    #[inline]
    fn new(origin: Vec3, dir: Vec3) -> Self {
        let d = [dir.x, dir.y, dir.z];
        let zero_axis = [d[0].abs() < 1e-9, d[1].abs() < 1e-9, d[2].abs() < 1e-9];
        let inv_dir = [
            if zero_axis[0] { 0.0 } else { 1.0 / d[0] },
            if zero_axis[1] { 0.0 } else { 1.0 / d[1] },
            if zero_axis[2] { 0.0 } else { 1.0 / d[2] },
        ];
        Self { origin: [origin.x, origin.y, origin.z], inv_dir, zero_axis }
    }

    #[inline]
    fn aabb(&self, b: &Aabb, max_t: f32) -> Option<f32> {
        let mut t0 = 0.0f32;
        let mut t1 = max_t.min(1e30);
        let bmin = [b.min.x, b.min.y, b.min.z];
        let bmax = [b.max.x, b.max.y, b.max.z];
        for i in 0..3 {
            let o = self.origin[i];
            if self.zero_axis[i] {
                if o < bmin[i] || o > bmax[i] {
                    return None;
                }
            } else {
                let inv = self.inv_dir[i];
                let a = (bmin[i] - o) * inv;
                let c = (bmax[i] - o) * inv;
                let (lo, hi) = if a <= c { (a, c) } else { (c, a) };
                t0 = t0.max(lo);
                t1 = t1.min(hi);
                if t0 > t1 {
                    return None;
                }
            }
        }
        Some(t0)
    }
}

#[inline]
fn aabb_half_area(b: &Aabb) -> f32 {
    let e = b.max - b.min;
    (e.x * e.y + e.y * e.z + e.z * e.x).max(0.0)
}

#[inline]
fn aabb_union(a: &Aabb, b: &Aabb) -> Aabb {
    Aabb { min: a.min.min(b.min), max: a.max.max(b.max) }
}

fn build_node(tris: &mut [BvhTri], nodes: &mut Vec<Node>, start: usize, end: usize) -> u32 {
    let mut bounds = Aabb::default();
    let mut cbounds = Aabb::default();
    for t in &tris[start..end] {
        bounds.encapsulate_point(t.bounds.min);
        bounds.encapsulate_point(t.bounds.max);
        cbounds.encapsulate_point(t.centroid);
    }
    let count = end - start;
    let my_idx = nodes.len() as u32;
    if count <= 4 {
        nodes.push(Node { bounds, left_or_first: start as u32, right: 0, count: count as u32 });
        return my_idx;
    }

    // 8-bucket binned Surface Area Heuristic (SAH) across all 3 axes.
    const BINS: usize = 8;
    let ext = [cbounds.max.x - cbounds.min.x, cbounds.max.y - cbounds.min.y, cbounds.max.z - cbounds.min.z];
    let cmin = [cbounds.min.x, cbounds.min.y, cbounds.min.z];
    let mut best_cost = f32::INFINITY;
    let mut best_axis = 0usize;
    let mut best_split = 0.0f32;

    for axis in 0..3 {
        if ext[axis] < 1e-6 {
            continue;
        }
        let scale = BINS as f32 / ext[axis];
        let mut bin_bounds = [Aabb::default(); BINS];
        let mut bin_counts = [0u32; BINS];
        for t in &tris[start..end] {
            let c = match axis {
                0 => t.centroid.x,
                1 => t.centroid.y,
                _ => t.centroid.z,
            };
            let b = (((c - cmin[axis]) * scale) as usize).min(BINS - 1);
            bin_counts[b] += 1;
            bin_bounds[b].encapsulate_point(t.bounds.min);
            bin_bounds[b].encapsulate_point(t.bounds.max);
        }

        let mut left_area = [0.0f32; BINS - 1];
        let mut left_count = [0u32; BINS - 1];
        let mut acc_b = Aabb::default();
        let mut acc_c = 0u32;
        for i in 0..BINS - 1 {
            if bin_counts[i] > 0 {
                acc_b = if acc_c == 0 { bin_bounds[i] } else { aabb_union(&acc_b, &bin_bounds[i]) };
                acc_c += bin_counts[i];
            }
            left_count[i] = acc_c;
            left_area[i] = if acc_c > 0 { aabb_half_area(&acc_b) } else { 0.0 };
        }

        let mut right_b = Aabb::default();
        let mut right_c = 0u32;
        for i in (0..BINS - 1).rev() {
            let rb = i + 1;
            if bin_counts[rb] > 0 {
                right_b = if right_c == 0 { bin_bounds[rb] } else { aabb_union(&right_b, &bin_bounds[rb]) };
                right_c += bin_counts[rb];
            }
            if left_count[i] > 0 && right_c > 0 {
                let cost = left_area[i] * left_count[i] as f32 + aabb_half_area(&right_b) * right_c as f32;
                if cost < best_cost {
                    best_cost = cost;
                    best_axis = axis;
                    best_split = cmin[axis] + ext[axis] * ((i + 1) as f32 / BINS as f32);
                }
            }
        }
    }

    let mut mid = start;
    if best_cost.is_finite() {
        let mut i = start;
        let mut j = end;
        while i < j {
            let c = match best_axis {
                0 => tris[i].centroid.x,
                1 => tris[i].centroid.y,
                _ => tris[i].centroid.z,
            };
            if c < best_split {
                i += 1;
            } else {
                j -= 1;
                tris.swap(i, j);
            }
        }
        mid = i;
    }

    if mid == start || mid == end {
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        mid = start + count / 2;
        tris[start..end].select_nth_unstable_by(mid - start, |a, b| {
            let ca = match axis {
                0 => a.centroid.x,
                1 => a.centroid.y,
                _ => a.centroid.z,
            };
            let cb = match axis {
                0 => b.centroid.x,
                1 => b.centroid.y,
                _ => b.centroid.z,
            };
            ca.total_cmp(&cb)
        });
    }

    nodes.push(Node { bounds, left_or_first: 0, right: 0, count: 0 });
    let left = build_node(tris, nodes, start, mid);
    let right = build_node(tris, nodes, mid, end);
    nodes[my_idx as usize].left_or_first = left;
    nodes[my_idx as usize].right = right;
    my_idx
}

#[inline]
pub fn aabb_overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x
        && a.max.x >= b.min.x
        && a.min.y <= b.max.y
        && a.max.y >= b.min.y
        && a.min.z <= b.max.z
        && a.max.z >= b.min.z
}

#[inline]
fn point_aabb_dist_sq(p: Vec3, b: &Aabb) -> f32 {
    let cx = p.x.clamp(b.min.x, b.max.x) - p.x;
    let cy = p.y.clamp(b.min.y, b.max.y) - p.y;
    let cz = p.z.clamp(b.min.z, b.max.z) - p.z;
    cx * cx + cy * cy + cz * cz
}

/// Closest point on triangle `(a, b, c)` to `p` (Ericson, Real-Time Collision Detection) + barycentric weights.
pub fn closest_point_on_tri(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 > d3 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, [1.0 - v, v, 0.0]);
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 > d6 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, [1.0 - w, 0.0, w]);
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 >= d3 && d5 >= d6 && (d4 > d3 || d5 > d6) {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, [0.0, 1.0 - w, w]);
    }

    // The denominator scales with length to the fourth power. A fixed
    // tolerance here pulls submillimetre embroidery and eyelids towards A.
    let denom = 1.0 / (va + vb + vc).max(f32::MIN_POSITIVE);
    let v = vb * denom;
    let w = vc * denom;
    let u = 1.0 - v - w;
    (a + ab * v + ac * w, [u, v, w])
}

pub fn barycentric(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> [f32; 3] {
    let v0 = b - a;
    let v1 = c - a;
    let v2 = p - a;
    let normal = v0.cross(v1);
    let denom = normal.dot(normal);
    if denom < f32::MIN_POSITIVE {
        return [1.0 / 3.0; 3];
    }
    let v = v2.cross(v1).dot(normal) / denom;
    let w = v0.cross(v2).dot(normal) / denom;
    let u = 1.0 - v - w;
    [u, v, w]
}
