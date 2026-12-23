//! CPU ray casting against scene geometry (mesh renderers, terrains, sprites, skinned meshes).

use std::sync::{Arc, LazyLock, Mutex, Weak};

use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Aabb, Mat4, Ray, Vec3, ray_aabb, ray_plane, ray_triangle};
use zengine_scene::Scene;
use zengine_scene::components::{MeshRenderer, SkinnedMeshRenderer, SpriteRenderer, Terrain};

use crate::AssetDatabase;
use crate::types::Mesh;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RaycastHit {
    pub object: ObjectId,
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

// ----------------------------------------------------------------------------------------- Mesh BVH

/// Minimum triangle count before building a lazily-cached BVH for CPU ray picking.
const BVH_MIN_TRIS: usize = 64;
const BVH_LEAF_MAX: usize = 4;
const BVH_BINS: usize = 8;
const BVH_CACHE_PRUNE_THRESHOLD: usize = 256;

#[derive(Clone, Copy)]
struct BvhNode {
    min: [f32; 3],
    /// Leaf (`count > 0`): start index into `tri_order`. Internal (`count == 0`): left child index (`right = left + 1`).
    first_or_left: u32,
    max: [f32; 3],
    /// Triangle count for leaves; `0` for internal nodes.
    count: u32,
}

struct MeshBvh {
    nodes: Vec<BvhNode>,
    tri_order: Vec<u32>,
}

type BvhCacheKey = (usize, usize, usize);
type BvhCacheMap = FastMap<BvhCacheKey, (Weak<Mesh>, Arc<MeshBvh>)>;

static MESH_BVH_CACHE: LazyLock<Mutex<BvhCacheMap>> = LazyLock::new(|| Mutex::new(FastMap::default()));

#[inline]
fn slab_aabb(origin: [f32; 3], inv_dir: [f32; 3], min: [f32; 3], max: [f32; 3], t_max: f32) -> Option<f32> {
    let mut tmin = 0.0f32;
    let mut tmax = t_max;
    for k in 0..3 {
        let t1 = (min[k] - origin[k]) * inv_dir[k];
        let t2 = (max[k] - origin[k]) * inv_dir[k];
        tmin = tmin.max(t1.min(t2));
        tmax = tmax.min(t1.max(t2));
    }
    (tmax >= tmin).then_some(tmin)
}

#[inline]
fn safe_inv(v: f32) -> f32 {
    if v.abs() < 1e-20 { 1e20_f32.copysign(v) } else { 1.0 / v }
}

impl MeshBvh {
    fn build(mesh: &Mesh) -> Self {
        let tris = mesh.indices.as_chunks::<3>().0;
        let v = &mesh.vertices;
        let tri_count = tris.len();
        let mut tri_order: Vec<u32> = Vec::with_capacity(tri_count);
        let mut tri_min: Vec<[f32; 3]> = Vec::with_capacity(tri_count);
        let mut tri_max: Vec<[f32; 3]> = Vec::with_capacity(tri_count);
        let mut tri_cent: Vec<[f32; 3]> = Vec::with_capacity(tri_count);
        for (ti, t) in tris.iter().enumerate() {
            let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
            if i0 >= v.len() || i1 >= v.len() || i2 >= v.len() {
                continue;
            }
            let (a, b, c) = (v[i0].position, v[i1].position, v[i2].position);
            let lo = [a.x.min(b.x).min(c.x), a.y.min(b.y).min(c.y), a.z.min(b.z).min(c.z)];
            let hi = [a.x.max(b.x).max(c.x), a.y.max(b.y).max(c.y), a.z.max(b.z).max(c.z)];
            tri_order.push(ti as u32);
            tri_min.push(lo);
            tri_max.push(hi);
            tri_cent.push([(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5]);
        }

        let valid = tri_order.len();
        if valid == 0 {
            return Self { nodes: Vec::new(), tri_order };
        }
        let mut nodes = Vec::with_capacity((valid / 2).max(16));
        nodes.push(BvhNode { min: [0.0; 3], first_or_left: 0, max: [0.0; 3], count: valid as u32 });

        // Iterative build using a stack of (node_idx, start, count) to prevent stack overflow on pathological meshes.
        let mut work: Vec<(usize, usize, usize)> = vec![(0, 0, valid)];
        while let Some((node_idx, start, count)) = work.pop() {
            let mut bmin = [f32::INFINITY; 3];
            let mut bmax = [f32::NEG_INFINITY; 3];
            let mut cmin = [f32::INFINITY; 3];
            let mut cmax = [f32::NEG_INFINITY; 3];
            for &ord in &tri_order[start..start + count] {
                let idx = ord as usize;
                let lo = tri_min[idx];
                let hi = tri_max[idx];
                let ct = tri_cent[idx];
                for k in 0..3 {
                    bmin[k] = bmin[k].min(lo[k]);
                    bmax[k] = bmax[k].max(hi[k]);
                    cmin[k] = cmin[k].min(ct[k]);
                    cmax[k] = cmax[k].max(ct[k]);
                }
            }
            nodes[node_idx].min = bmin;
            nodes[node_idx].max = bmax;
            if count <= BVH_LEAF_MAX {
                nodes[node_idx].first_or_left = start as u32;
                nodes[node_idx].count = count as u32;
                continue;
            }

            // Pick split axis with widest centroid extent; use 8-bin SAH.
            let ext = [cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2]];
            let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
                0
            } else if ext[1] >= ext[2] {
                1
            } else {
                2
            };
            let split_mid = if ext[axis] <= 1e-6 {
                start + count / 2
            } else {
                let inv_ext = BVH_BINS as f32 / ext[axis];
                let mut bin_count = [0u32; BVH_BINS];
                let mut bin_min = [[f32::INFINITY; 3]; BVH_BINS];
                let mut bin_max = [[f32::NEG_INFINITY; 3]; BVH_BINS];
                for &ord in &tri_order[start..start + count] {
                    let idx = ord as usize;
                    let b = (((tri_cent[idx][axis] - cmin[axis]) * inv_ext) as usize).min(BVH_BINS - 1);
                    bin_count[b] += 1;
                    for k in 0..3 {
                        bin_min[b][k] = bin_min[b][k].min(tri_min[idx][k]);
                        bin_max[b][k] = bin_max[b][k].max(tri_max[idx][k]);
                    }
                }
                let area = |lo: [f32; 3], hi: [f32; 3]| -> f32 {
                    let dx = (hi[0] - lo[0]).max(0.0);
                    let dy = (hi[1] - lo[1]).max(0.0);
                    let dz = (hi[2] - lo[2]).max(0.0);
                    dx * dy + dy * dz + dz * dx
                };
                let mut left_area = [0.0f32; BVH_BINS - 1];
                let mut left_cnt = [0u32; BVH_BINS - 1];
                let (mut lmin, mut lmax, mut lc) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], 0u32);
                for i in 0..(BVH_BINS - 1) {
                    lc += bin_count[i];
                    if bin_count[i] > 0 {
                        for k in 0..3 {
                            lmin[k] = lmin[k].min(bin_min[i][k]);
                            lmax[k] = lmax[k].max(bin_max[i][k]);
                        }
                    }
                    left_cnt[i] = lc;
                    left_area[i] = if lc > 0 { area(lmin, lmax) } else { 0.0 };
                }
                let (mut rmin, mut rmax, mut rc) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], 0u32);
                let mut best_cost = f32::INFINITY;
                let mut best_split = BVH_BINS / 2;
                for i in (0..(BVH_BINS - 1)).rev() {
                    let bi = i + 1;
                    rc += bin_count[bi];
                    if bin_count[bi] > 0 {
                        for k in 0..3 {
                            rmin[k] = rmin[k].min(bin_min[bi][k]);
                            rmax[k] = rmax[k].max(bin_max[bi][k]);
                        }
                    }
                    if left_cnt[i] > 0 && rc > 0 {
                        let cost = left_cnt[i] as f32 * left_area[i] + rc as f32 * area(rmin, rmax);
                        if cost < best_cost {
                            best_cost = cost;
                            best_split = bi;
                        }
                    }
                }
                let split_pos = cmin[axis] + (best_split as f32 / BVH_BINS as f32) * ext[axis];
                // In-place Lomuto-style partition on `tri_order[start..start + count]`.
                let mut i = start;
                let mut j = start + count;
                while i < j {
                    if tri_cent[tri_order[i] as usize][axis] < split_pos {
                        i += 1;
                    } else {
                        j -= 1;
                        tri_order.swap(i, j);
                    }
                }
                if i == start || i == start + count { start + count / 2 } else { i }
            };

            let left_idx = nodes.len();
            nodes.push(BvhNode { min: [0.0; 3], first_or_left: 0, max: [0.0; 3], count: 0 });
            nodes.push(BvhNode { min: [0.0; 3], first_or_left: 0, max: [0.0; 3], count: 0 });
            nodes[node_idx].first_or_left = left_idx as u32;
            nodes[node_idx].count = 0;
            work.push((left_idx + 1, split_mid, start + count - split_mid));
            work.push((left_idx, start, split_mid - start));
        }

        Self { nodes, tri_order }
    }

    fn raycast(&self, mesh: &Mesh, ray: &Ray, max_t: f32) -> Option<(f32, Vec3)> {
        if self.nodes.is_empty() {
            return None;
        }
        let origin = [ray.origin.x, ray.origin.y, ray.origin.z];
        let inv_dir = [safe_inv(ray.dir.x), safe_inv(ray.dir.y), safe_inv(ray.dir.z)];
        let mut best_t = max_t;
        let mut best_n = Vec3::ZERO;
        let mut hit_any = false;
        let root = &self.nodes[0];
        slab_aabb(origin, inv_dir, root.min, root.max, best_t)?;

        let v = &mesh.vertices;
        let tris = mesh.indices.as_chunks::<3>().0;
        let mut stack = [(0u32, 0.0f32); 64];
        let mut sp = 1usize;
        stack[0] = (0, 0.0);

        while sp > 0 {
            sp -= 1;
            let (idx, node_t) = stack[sp];
            if node_t >= best_t {
                continue;
            }
            let node = &self.nodes[idx as usize];
            if node.count > 0 {
                let start = node.first_or_left as usize;
                let end = start + node.count as usize;
                for &ti in &self.tri_order[start..end] {
                    let t = tris[ti as usize];
                    let (a, b, c) = (v[t[0] as usize].position, v[t[1] as usize].position, v[t[2] as usize].position);
                    if let Some(tt) = ray_triangle(ray, a, b, c)
                        && tt < best_t
                    {
                        best_t = tt;
                        best_n = (b - a).cross(c - a).normalize();
                        hit_any = true;
                    }
                }
            } else {
                let l = node.first_or_left;
                let r = l + 1;
                let lt = slab_aabb(origin, inv_dir, self.nodes[l as usize].min, self.nodes[l as usize].max, best_t);
                let rt = slab_aabb(origin, inv_dir, self.nodes[r as usize].min, self.nodes[r as usize].max, best_t);
                match (lt, rt) {
                    (Some(tl), Some(tr)) => {
                        if sp + 2 <= stack.len() {
                            // Push farther child first so nearer child is popped next.
                            if tl <= tr {
                                stack[sp] = (r, tr);
                                stack[sp + 1] = (l, tl);
                            } else {
                                stack[sp] = (l, tl);
                                stack[sp + 1] = (r, tr);
                            }
                            sp += 2;
                        }
                    }
                    (Some(tl), None) => {
                        if sp < stack.len() {
                            stack[sp] = (l, tl);
                            sp += 1;
                        }
                    }
                    (None, Some(tr)) => {
                        if sp < stack.len() {
                            stack[sp] = (r, tr);
                            sp += 1;
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        hit_any.then_some((best_t, best_n))
    }
}

fn mesh_bvh(mesh: &Arc<Mesh>) -> Arc<MeshBvh> {
    let key = (Arc::as_ptr(mesh) as usize, mesh.vertices.len(), mesh.indices.len());
    {
        let cache = MESH_BVH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((weak, bvh)) = cache.get(&key)
            && weak.upgrade().is_some_and(|alive| Arc::ptr_eq(&alive, mesh))
        {
            return Arc::clone(bvh);
        }
    }
    let bvh = Arc::new(MeshBvh::build(mesh));
    let mut cache = MESH_BVH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= BVH_CACHE_PRUNE_THRESHOLD {
        cache.retain(|_, (w, _)| w.strong_count() > 0);
    }
    cache.insert(key, (Arc::downgrade(mesh), Arc::clone(&bvh)));
    bvh
}

// ----------------------------------------------------------------------------------------- Terrain 2D DDA

/// Raycasts a local-space ray against a Terrain's height grid via 2D DDA, matching `Terrain::build_geometry`'s
/// exact triangle split (`[p00, p01, p10]` and `[p10, p01, p11]`). Zero BVH build cost even during live sculpting.
fn raycast_terrain_local(terrain: &Terrain, local: &Ray, max_t: f32) -> Option<(f32, Vec3)> {
    let n = terrain.resolution;
    if n < 2 || terrain.size.x <= 0.0 || terrain.size.z <= 0.0 {
        return None;
    }
    let nu = n as usize;
    if terrain.data.len() < nu * nu {
        return None;
    }
    let cells = (n - 1) as usize;
    let dx = terrain.size.x / cells as f32;
    let dz = terrain.size.z / cells as f32;
    let y_scale = terrain.size.y / 65535.0;

    // Clip the ray to the terrain's local AABB (padded slightly on Y so flat terrains at y = 0 are never skipped).
    let inv_x = safe_inv(local.dir.x);
    let inv_y = safe_inv(local.dir.y);
    let inv_z = safe_inv(local.dir.z);
    let tx1 = (0.0 - local.origin.x) * inv_x;
    let tx2 = (terrain.size.x - local.origin.x) * inv_x;
    let ty1 = (-1e-4 - local.origin.y) * inv_y;
    let ty2 = (terrain.size.y + 1e-4 - local.origin.y) * inv_y;
    let tz1 = (0.0 - local.origin.z) * inv_z;
    let tz2 = (terrain.size.z - local.origin.z) * inv_z;

    let t_enter = tx1.min(tx2).max(ty1.min(ty2)).max(tz1.min(tz2)).max(0.0);
    let t_exit = tx1.max(tx2).min(ty1.max(ty2)).min(tz1.max(tz2)).min(max_t);
    if t_enter > t_exit {
        return None;
    }

    let h_at = |i: usize, j: usize| terrain.data[j * nu + i] as f32 * y_scale;
    let mut best_t = max_t;
    let mut best_n = Vec3::ZERO;
    let mut hit_any = false;

    let test_cell = |cx: usize, cz: usize, t0: f32, t1: f32, best_t: &mut f32, best_n: &mut Vec3, hit: &mut bool| {
        let h00 = h_at(cx, cz);
        let h10 = h_at(cx + 1, cz);
        let h01 = h_at(cx, cz + 1);
        let h11 = h_at(cx + 1, cz + 1);
        let ymin = h00.min(h10).min(h01).min(h11);
        let ymax = h00.max(h10).max(h01).max(h11);
        let ry0 = local.origin.y + local.dir.y * t0;
        let ry1 = local.origin.y + local.dir.y * t1;
        if ry0.max(ry1) < ymin - 1e-3 || ry0.min(ry1) > ymax + 1e-3 {
            return;
        }
        let x0 = cx as f32 * dx;
        let x1 = (cx + 1) as f32 * dx;
        let z0 = cz as f32 * dz;
        let z1 = (cz + 1) as f32 * dz;
        let p00 = Vec3::new(x0, h00, z0);
        let p10 = Vec3::new(x1, h10, z0);
        let p01 = Vec3::new(x0, h01, z1);
        let p11 = Vec3::new(x1, h11, z1);
        if let Some(tt) = ray_triangle(local, p00, p01, p10)
            && tt < *best_t
        {
            *best_t = tt;
            *best_n = (p01 - p00).cross(p10 - p00).normalize();
            *hit = true;
        }
        if let Some(tt) = ray_triangle(local, p10, p01, p11)
            && tt < *best_t
        {
            *best_t = tt;
            *best_n = (p01 - p10).cross(p11 - p10).normalize();
            *hit = true;
        }
    };

    let p_enter = local.at(t_enter);
    let mut cx = ((p_enter.x / dx).floor() as isize).clamp(0, cells as isize - 1);
    let mut cz = ((p_enter.z / dz).floor() as isize).clamp(0, cells as isize - 1);

    let (step_x, t_delta_x, mut t_max_x) = if local.dir.x.abs() > 1e-12 {
        let sx: isize = if local.dir.x > 0.0 { 1 } else { -1 };
        let next_x = if sx > 0 { (cx + 1) as f32 * dx } else { cx as f32 * dx };
        (sx, (dx / local.dir.x).abs(), (next_x - local.origin.x) / local.dir.x)
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };
    let (step_z, t_delta_z, mut t_max_z) = if local.dir.z.abs() > 1e-12 {
        let sz: isize = if local.dir.z > 0.0 { 1 } else { -1 };
        let next_z = if sz > 0 { (cz + 1) as f32 * dz } else { cz as f32 * dz };
        (sz, (dz / local.dir.z).abs(), (next_z - local.origin.z) / local.dir.z)
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };

    let mut t_cur = t_enter;
    let max_steps = cells * 2 + 4;
    for _ in 0..max_steps {
        let t_next = t_max_x.min(t_max_z);
        let t_cell_end = t_next.min(t_exit);
        test_cell(cx as usize, cz as usize, t_cur, t_cell_end, &mut best_t, &mut best_n, &mut hit_any);
        if hit_any && best_t <= t_next + 1e-5 {
            break;
        }
        if t_next > t_exit || !t_next.is_finite() {
            break;
        }
        t_cur = t_next;
        if t_max_x < t_max_z {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cz += step_z;
            t_max_z += t_delta_z;
        }
        if cx < 0 || cx >= cells as isize || cz < 0 || cz >= cells as isize {
            break;
        }
    }

    hit_any.then_some((best_t, best_n))
}

/// Local bounding rectangle `[x0, y0, x1, y1]` of a sprite quad in object space (world units before scale).
fn sprite_local_rect(db: &mut AssetDatabase, scene: &Scene, sprite_component: ObjectId) -> [f32; 4] {
    let Some(sp) = scene.get_as::<SpriteRenderer>(sprite_component).cloned() else {
        return [-0.5, -0.5, 0.5, 0.5];
    };
    let tex = if sp.sprite.is_empty() { None } else { db.load_texture(&sp.sprite) };
    crate::resolve_sprite_metrics(tex.as_deref(), &sp).local_rect
}

/// World-space bounds of an object's renderer (`None` when it has no geometry).
pub fn object_bounds(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<Aabb> {
    if let Some(sm) = scene.get_component::<SkinnedMeshRenderer>(go) {
        // Deformed vertices are not tracked on the CPU: use the bone positions padded by the mesh size.
        let (mesh_ref, bones) = (sm.mesh.clone(), sm.bone_objects(scene));
        let mesh = db.load_mesh(&mesh_ref).filter(|m| m.bounds.is_valid())?;
        let mut b = Aabb::default();
        for bone in bones.into_iter().flatten() {
            b.encapsulate_point(scene.position(bone));
        }
        if !b.is_valid() {
            return None;
        }
        let pad = (mesh.bounds.extents().length() * 0.35).max(0.05);
        let p = Vec3::new(pad, pad, pad);
        let (lo, hi) = (b.min - p, b.max + p);
        b.encapsulate_point(lo);
        b.encapsulate_point(hi);
        return Some(b);
    }
    if let Some(sid) = scene.find_component::<SpriteRenderer>(go) {
        let [x0, y0, x1, y1] = sprite_local_rect(db, scene, sid);
        let mut local = Aabb::default();
        local.encapsulate_point(Vec3::new(x0, y0, -0.01));
        local.encapsulate_point(Vec3::new(x1, y1, 0.01));
        return Some(local.transformed(&scene.local_to_world(go)));
    }
    if let Some(tid) = scene.find_component::<Terrain>(go) {
        let world = scene.local_to_world(go);
        let terrain = scene.get_as_mut::<Terrain>(tid)?;
        let m = db.terrain_mesh(tid, terrain);
        return m.bounds.is_valid().then(|| m.bounds.transformed(&world));
    }
    let mr = scene.get_component::<MeshRenderer>(go)?.mesh.clone();
    let mesh = db.load_mesh(&mr).filter(|m| m.bounds.is_valid())?;
    Some(mesh.bounds.transformed(&scene.local_to_world(go)))
}

/// Bounds of the object and all its descendants.
pub fn hierarchy_bounds(db: &mut AssetDatabase, scene: &mut Scene, go: ObjectId) -> Option<Aabb> {
    let mut out = Aabb::default();
    let mut any = false;
    if let Some(b) = object_bounds(db, scene, go) {
        out.encapsulate(&b);
        any = true;
    }
    for c in scene.transform(go).children().to_vec() {
        if let Some(b) = hierarchy_bounds(db, scene, c) {
            out.encapsulate(&b);
            any = true;
        }
    }
    any.then_some(out)
}

/// A world-space ray through a point in normalized device coordinates (-1..1, y up).
pub fn screen_ray(view: &Mat4, proj: &Mat4, nx: f32, ny: f32) -> Ray {
    let inv = (*view * *proj).inverse();
    let near = inv.project(Vec3::new(nx, ny, 0.0));
    let far = inv.project(Vec3::new(nx, ny, 1.0));
    Ray { origin: near, dir: (far - near).normalize() }
}

/// Closest hit among active renderers (triangle-accurate for meshes). `max_distance` <= 0 means unbounded.
/// Objects listed in `ignore` (editor: hidden / unpickable) are skipped.
pub fn raycast(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    ray: &Ray,
    max_distance: f32,
    ignore: Option<&FastSet<ObjectId>>,
) -> Option<RaycastHit> {
    let mut best = if max_distance > 0.0 { max_distance } else { 1e30 };
    let mut hit = None;
    let mut seen_objects: FastSet<ObjectId> = FastSet::default();

    // 1. SkinnedMeshRenderer: picked by (padded) bone bounds.
    let skinned: Vec<ObjectId> = scene
        .entries::<SkinnedMeshRenderer>()
        .iter()
        .filter(|e| e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)))
        .map(|e| e.owner)
        .collect();
    for go in skinned {
        if !seen_objects.insert(go) || !scene.active_in_hierarchy(go) {
            continue;
        }
        if let Some(wb) = object_bounds(db, scene, go)
            && let Some(tb) = ray_aabb(ray, &wb)
            && tb < best
        {
            best = tb;
            hit = Some(RaycastHit { object: go, distance: tb, point: ray.at(tb), normal: -ray.dir });
        }
    }

    // 2. SpriteRenderer: picked through quad plane intersection.
    let sprites: Vec<(ObjectId, ObjectId)> = scene
        .entries::<SpriteRenderer>()
        .iter()
        .filter(|e| e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)))
        .map(|e| (e.owner, e.id))
        .collect();
    for (go, sid) in sprites {
        if !seen_objects.insert(go) || !scene.active_in_hierarchy(go) {
            continue;
        }
        let w = scene.local_to_world(go);
        let (pos, normal) = (w.translation(), w.transform_dir(Vec3::FORWARD).normalize());
        if let Some(t) = ray_plane(ray, pos, normal)
            && t > 0.0
            && t < best
        {
            let p = ray.at(t);
            let local = w.inverse().transform_point(p);
            let [x0, y0, x1, y1] = sprite_local_rect(db, scene, sid);
            if local.x >= x0 && local.x <= x1 && local.y >= y0 && local.y <= y1 {
                best = t;
                let n = if normal.dot(ray.dir) > 0.0 { -normal } else { normal };
                hit = Some(RaycastHit { object: go, distance: t, point: p, normal: n });
            }
        }
    }

    // 3. MeshRenderer: zero String clones before active/AABB checks; BVH for meshes with >= 64 triangles.
    let mut mesh_targets: Vec<(ObjectId, ObjectId)> = Vec::new();
    for e in scene.entries::<MeshRenderer>() {
        if e.enabled
            && !e.data.mesh.is_empty()
            && !ignore.is_some_and(|i| i.contains(&e.owner))
            && seen_objects.insert(e.owner)
        {
            mesh_targets.push((e.owner, e.id));
        }
    }
    let mut terrain_targets: Vec<(ObjectId, ObjectId)> = Vec::new();
    for e in scene.entries::<Terrain>() {
        if e.enabled && !ignore.is_some_and(|i| i.contains(&e.owner)) && seen_objects.insert(e.owner) {
            terrain_targets.push((e.owner, e.id));
        }
    }
    let ray_dir_len = ray.dir.length().max(1e-12);
    for (go, cid) in mesh_targets {
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let mesh = {
            let Some(mr) = scene.get_as::<MeshRenderer>(cid) else { continue };
            db.load_mesh(&mr.mesh)
        };
        let Some(mesh) = mesh.filter(|m| !m.indices.is_empty()) else { continue };

        let world = scene.local_to_world(go);
        let wb = mesh.bounds.transformed(&world);
        match ray_aabb(ray, &wb) {
            Some(tb) if tb <= best => {}
            _ => continue,
        }

        // Triangle test in object space.
        let inv = world.inverse();
        let mut local = Ray { origin: inv.transform_point(ray.origin), dir: inv.transform_dir(ray.dir) };
        let scale = local.dir.length();
        if scale < 1e-12 {
            continue;
        }
        local.dir = local.dir / scale; // t is then in object-space units
        let max_local = if best < 1e29 { (best * scale / ray_dir_len).min(1e30) } else { 1e30 };

        let tri_count = mesh.indices.len() / 3;
        let local_hit = if tri_count >= BVH_MIN_TRIS {
            mesh_bvh(&mesh).raycast(&mesh, &local, max_local)
        } else {
            let mut best_local = max_local;
            let mut best_n = Vec3::ZERO;
            let mut found = false;
            let v = &mesh.vertices;
            for t in mesh.indices.as_chunks::<3>().0 {
                let (a, b, c) = (v[t[0] as usize].position, v[t[1] as usize].position, v[t[2] as usize].position);
                if let Some(tt) = ray_triangle(&local, a, b, c)
                    && tt < best_local
                {
                    best_local = tt;
                    best_n = (b - a).cross(c - a).normalize();
                    found = true;
                }
            }
            found.then_some((best_local, best_n))
        };
        let Some((best_local, best_n)) = local_hit else { continue };

        let world_point = world.transform_point(local.at(best_local));
        let dist = (world_point - ray.origin).length();
        if dist < best {
            best = dist;
            let mut wn = inv.transposed().transform_dir(best_n).normalize();
            if wn.dot(ray.dir) > 0.0 {
                wn = -wn; // face the ray origin
            }
            hit = Some(RaycastHit { object: go, distance: dist, point: world_point, normal: wn });
        }
    }

    // 4. Terrain: direct 2D-DDA heightfield traversal (avoids rebuilding/scanning up to 524K triangles per sculpt hover).
    for (go, tid) in terrain_targets {
        if !scene.active_in_hierarchy(go) {
            continue;
        }
        let world = scene.local_to_world(go);
        let Some(terrain) = scene.get_as_mut::<Terrain>(tid) else { continue };
        terrain.ensure_data();
        let local_bounds = Aabb { min: Vec3::ZERO, max: terrain.size };
        let wb = local_bounds.transformed(&world);
        match ray_aabb(ray, &wb) {
            Some(tb) if tb <= best => {}
            _ => continue,
        }

        let inv = world.inverse();
        let mut local = Ray { origin: inv.transform_point(ray.origin), dir: inv.transform_dir(ray.dir) };
        let scale = local.dir.length();
        if scale < 1e-12 {
            continue;
        }
        local.dir = local.dir / scale;
        let max_local = if best < 1e29 { (best * scale / ray_dir_len).min(1e30) } else { 1e30 };

        let Some((best_local, best_n)) = raycast_terrain_local(terrain, &local, max_local) else { continue };
        let world_point = world.transform_point(local.at(best_local));
        let dist = (world_point - ray.origin).length();
        if dist < best {
            best = dist;
            let mut wn = inv.transposed().transform_dir(best_n).normalize();
            if wn.dot(ray.dir) > 0.0 {
                wn = -wn;
            }
            hit = Some(RaycastHit { object: go, distance: dist, point: world_point, normal: wn });
        }
    }
    hit
}

/// Raycasts a single `Terrain` GameObject using direct 2D-DDA heightfield traversal (avoids scanning every mesh in
/// the scene during terrain brush hover/sculpting).
pub fn raycast_terrain(scene: &mut Scene, go: ObjectId, ray: &Ray, max_distance: f32) -> Option<RaycastHit> {
    if !scene.is_alive(go) || !scene.active_in_hierarchy(go) {
        return None;
    }
    let tid = scene.find_component::<Terrain>(go)?;
    if !scene.component(tid).is_some_and(|e| e.enabled) {
        return None;
    }
    let best = if max_distance > 0.0 { max_distance } else { 1e30 };
    let world = scene.local_to_world(go);
    let terrain = scene.get_as_mut::<Terrain>(tid)?;
    terrain.ensure_data();
    let local_bounds = Aabb { min: Vec3::ZERO, max: terrain.size };
    let wb = local_bounds.transformed(&world);
    if ray_aabb(ray, &wb).is_none_or(|tb| tb > best) {
        return None;
    }
    let ray_dir_len = ray.dir.length().max(1e-12);
    let inv = world.inverse();
    let mut local = Ray { origin: inv.transform_point(ray.origin), dir: inv.transform_dir(ray.dir) };
    let scale = local.dir.length();
    if scale < 1e-12 {
        return None;
    }
    local.dir = local.dir / scale;
    let max_local = if best < 1e29 { (best * scale / ray_dir_len).min(1e30) } else { 1e30 };
    let (best_local, best_n) = raycast_terrain_local(terrain, &local, max_local)?;
    let world_point = world.transform_point(local.at(best_local));
    let dist = (world_point - ray.origin).length();
    if dist > best {
        return None;
    }
    let mut wn = inv.transposed().transform_dir(best_n).normalize();
    if wn.dot(ray.dir) > 0.0 {
        wn = -wn;
    }
    Some(RaycastHit { object: go, distance: dist, point: world_point, normal: wn })
}
