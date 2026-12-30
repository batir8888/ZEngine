//! The scene as the radiance cascades of automatic lighting see it (`renderer/own/radiance_cascades.rs`), on the CPU:
//! what the draw list and the scene's instance batches have that rays can hit, flattened into the buffers of
//! `radiance_cascades.hlsl`. Rays go through a tree per mesh, kept for as long as the mesh is used, under a tree over
//! the instances, made again whenever objects change (split in the middle along the longest side, as on the CPU).

use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use zengine_assets::{AssetDatabase, Material, Mesh, Texture};
use zengine_core::{FastMap, FastSet, log_warn};
use zengine_gi_data::bvh::{BvhBuilder, Triangle};
use zengine_gi_data::rt::{RtLight, RtObject};
use zengine_gi_data::scene::{Rgb, linear};
use zengine_gi_data::tile::Tile;
use zengine_gi_data::{SkyImage, Surface};
use zengine_math::{Aabb, Color, Vec3};

use super::LightInfo;
use super::draw_list::{DrawGpu, DrawKind, List};
use super::environment::AutoSky;
use super::world::RenderWorld;
use crate::cb::FrameCb;

/// Grids of probes around the camera, each with twice the spacing of the one before.
pub(crate) const CASCADES: usize = 5;
/// Probes of a grid along x, y and z.
pub(crate) const COUNTS: [usize; 3] = [32, 16, 32];
pub(crate) const PROBES: usize = COUNTS[0] * COUNTS[1] * COUNTS[2];
pub(crate) const SPACINGS: [f32; CASCADES] = [1.0, 2.0, 4.0, 8.0, 16.0];
/// Directions per side of a probe's octahedral map, per grid: as rays go further, they need to be closer together.
/// 2, 4 or 8 (a group of the kernel takes 64 directions).
pub(crate) const SIDES: [u32; CASCADES] = [4, 4, 8, 8, 8];
/// How far rays of a grid go, in its spacings: twice the spacing of the next grid, whose probes take over from there
/// (the last grid's go on and on).
pub(crate) const REACH: f32 = 4.0;
/// Boxes of changes `CSRenew` takes at once.
pub(crate) const BOXES: usize = 8;

/// Keep the first BOXES exact. A final overflow entry tells every view to
/// combine the entire set, including any earlier changes pending for that view.
pub(crate) type ObjectChanges = smallvec::SmallVec<[Aabb; BOXES + 1]>;

fn add_change(changes: &mut ObjectChanges, bounds: Aabb) {
    if !bounds.is_valid() {
        return;
    }
    if changes.len() <= BOXES {
        changes.push(bounds);
    } else {
        changes[BOXES].encapsulate(&bounds);
    }
}

/// Instances that go into rays at most, the largest ones: grass by the million would only take the room of what casts
/// light's way.
const MOST_INSTANCES: usize = 20_000;
/// Instances' object ids have this bit, the rest are the batch and the instance in it.
const INSTANCE_ID: u64 = 1 << 63;
/// Chunked custom-shader instances' object ids (disjoint from plain records and `INSTANCE_ID`).
const CUSTOM_INSTANCE_ID: u64 = 1 << 62;
/// Triangles of a mesh at most (larger ones are left out).
const MAX_TRIANGLES: usize = 4_000_000;
/// Last resort for fragmentation when even coalesced holes cannot fit the incoming meshes.
const SPARE_TRIANGLES: usize = 1_000_000;

/// The entry points of [`kernel_source`].
#[cfg(not(target_os = "emscripten"))]
pub(crate) const KERNELS: [&str; 4] = ["CSTrace", "CSRenew", "CSTexels", "CSRays"];

/// The kernels of the cascades, the constants they share with this file first.
#[cfg(not(target_os = "emscripten"))]
pub(crate) fn kernel_source() -> String {
    let [nx, ny, nz] = COUNTS;
    format!(
        "#define CASCADES {CASCADES}\n#define NX {nx}\n#define NY {ny}\n#define NZ {nz}\n#define PROBES {PROBES}\n\
         #define BOXES {BOXES}\n{}",
        include_str!("../../shaders/radiance_cascades.hlsl")
    )
}

/// `Node` of the shader: a node of a mesh's tree (absolute indices into the pools) or of the tree over instances.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuNode {
    lo: [f32; 3],
    first: u32,
    hi: [f32; 3],
    count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuTri {
    p0: [f32; 3],
    n0: u32,
    e1: [f32; 3],
    n1: u32,
    e2: [f32; 3],
    n2: u32,
    uv01: [f32; 4],
    uv2: [f32; 2],
    pad: [u32; 2],
}

const DOUBLE_SIDED: u32 = 1;
pub(crate) const CUTOUT: u32 = 2;
const MIRRORED: u32 = 4;
const MAPS: u32 = 8;
const NONE: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuInstance {
    inv: [[f32; 4]; 3],
    lo: [f32; 3],
    pub(crate) root: u32,
    hi: [f32; 3],
    pub(crate) flags: u32,
    albedo: [f32; 3],
    albedo_tile: u32,
    emission: [f32; 3],
    emission_tile: u32,
    plain_albedo: [f32; 3],
    alpha: f32,
    plain_emission: [f32; 3],
    cutoff: f32,
    tiling: [f32; 2],
    /// `pad[0]` = `first_tri` (offset in `tris` for hardware `RayQuery` primitive indexing).
    pub(crate) pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuLight {
    position: [f32; 3],
    kind: i32,
    direction: [f32; 3],
    range: f32,
    color: [f32; 3],
    cos_half: f32,
    cos_inner: f32,
    inverse_square: u32,
    shadows: u32,
    pad: u32,
}

fn v3(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// A unit vector in two snorm16s of its octahedral mapping; `NONE` for one without length.
fn pack_normal(n: Vec3) -> u32 {
    let l = n.x.abs() + n.y.abs() + n.z.abs();
    if !(l > 1e-6 && l.is_finite()) {
        return NONE;
    }
    let (mut x, mut y) = (n.x / l, n.y / l);
    if n.z < 0.0 {
        let sign = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
        (x, y) = ((1.0 - y.abs()) * sign(x), (1.0 - x.abs()) * sign(y));
    }
    let q = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16 as u32;
    let packed = q(x) | q(y) << 16;
    // Next to straight up, which NONE would be.
    if packed == NONE { 0 } else { packed }
}

/// A mesh in the pools.
struct PooledMesh {
    /// Kept so that no other mesh takes its address, the key.
    _mesh: Arc<Mesh>,
    /// Its root in the node pool.
    root: u32,
    nodes: usize,
    /// Its first triangle in both the software and hardware triangle pools.
    first_tri: u32,
    /// In its own space.
    bounds: Aabb,
    triangles: usize,
}

/// Absolute offsets in the BVHs must stay stable for all surviving meshes. Reuse holes
/// independently in each pool, since node and triangle counts need not grow together.
#[derive(Default)]
pub(crate) struct MeshSlots {
    free: Vec<Range<usize>>,
    pub(crate) patches: Vec<Range<usize>>,
}

impl MeshSlots {
    fn coalesce(&mut self) {
        self.free.sort_unstable_by_key(|r| r.start);
        self.free.dedup_by(|next, prev| {
            if prev.end == next.start {
                prev.end = next.end;
                true
            } else {
                false
            }
        });
    }

    fn allocate<T: Zeroable>(&mut self, pool: &mut Vec<T>, count: usize) -> usize {
        let best = self.free.iter().enumerate().filter(|(_, r)| r.len() >= count).min_by_key(|(_, r)| r.len());
        if let Some((i, r)) = best {
            let start = r.start;
            self.free[i].start += count;
            if self.free[i].is_empty() {
                self.free.swap_remove(i);
            }
            self.patches.push(start..start + count);
            start
        } else {
            let start = pool.len();
            pool.resize_with(start + count, T::zeroed);
            start
        }
    }
}

/// A map in the pools: where its texels start and its average colour, or None when it has no pixels here.
type PooledTile = (Arc<Texture>, Option<(u32, Rgb)>);

/// What rays hit, as the buffers of the kernels hold it.
#[derive(Default)]
pub(crate) struct RcScene {
    meshes: FastMap<usize, PooledMesh>,
    mesh_keys: FastMap<u32, usize>,
    live_meshes: FastSet<usize>,
    builder: BvhBuilder,
    /// Hardware primitive indices follow the same leaf order and free ranges as `tris`.
    blas_indices: Vec<[u32; 3]>,
    tiles: FastMap<usize, PooledTile>,
    /// Upload appended data and patches to recycled ranges since the last GPU update.
    pub(crate) nodes: Vec<GpuNode>,
    pub(crate) tris: Vec<GpuTri>,
    pub(crate) node_slots: MeshSlots,
    pub(crate) tri_slots: MeshSlots,
    pub(crate) retired_roots: Vec<u32>,
    /// Offset into `texels`, width, height.
    pub(crate) tile_info: Vec<[u32; 4]>,
    pub(crate) texels: Vec<[f32; 4]>,
    /// Counts up when the pools were made again.
    pub(crate) pools: u64,
    pub(crate) instances: Vec<GpuInstance>,
    /// Row-major 3x4 object-to-world transforms matching `instances` order (for hardware TLAS builds).
    pub(crate) world_3x4: Vec<[f32; 12]>,
    pub(crate) top: Vec<GpuNode>,
    /// Counts up when `instances` and `top` change.
    pub(crate) placed: u64,
    /// The ids of the objects of `instances`, in their order.
    ids: Vec<u64>,
    objects: Vec<RtObject>,
    spare_objects: Vec<RtObject>,
    order: Vec<u32>,
    dirty: Vec<usize>,
    /// Persistent lookup `object_id -> index in self.objects` and `object_id -> index in self.instances` (G-11.4),
    /// eliminating two 20k-entry `FastMap` allocations per update and enabling in-place TLAS BVH refits.
    obj_index: FastMap<u64, usize>,
    inst_index: FastMap<u64, usize>,
    seen_gen: Vec<u32>,
    diff_gen: u32,
    refit_count: u32,
    initial_top_area: f32,
    /// Object ids whose `mesh` is an opaque low-poly proxy (e.g. `shadow_proxy`): use real material's averaged
    /// albedo/emission without alpha-testing or UV-mismatched texture sampling.
    proxy_ids: FastSet<u64>,
    too_large: FastMap<usize, ()>,
}

/// The rigid objects of an [`RtObject`] that would look the same to rays.
fn same(a: &RtObject, b: &RtObject) -> bool {
    a.world == b.world
        && Arc::ptr_eq(&a.mesh, &b.mesh)
        && a.tint == b.tint
        && same_asset(&a.material, &b.material)
        && same_asset(&a.albedo_map, &b.albedo_map)
        && same_asset(&a.emission_map, &b.emission_map)
}

fn same_asset<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        (None, None) => true,
        _ => false,
    }
}

fn bounds_of(o: &RtObject) -> Aabb {
    if o.mesh.bounds.is_valid() { o.mesh.bounds.transformed(&o.world) } else { Aabb::default() }
}

impl RcScene {
    pub(crate) fn take_object_storage(&mut self) -> Vec<RtObject> {
        std::mem::take(&mut self.spare_objects)
    }

    fn replace_objects(&mut self, objects: Vec<RtObject>) {
        self.spare_objects = std::mem::replace(&mut self.objects, objects);
        self.spare_objects.clear();
    }

    /// Takes the objects rays can hit; returned, the boxes of what changed (where an object was and where it is).
    #[allow(dead_code)]
    pub(crate) fn set_objects(&mut self, objects: Vec<RtObject>) -> ObjectChanges {
        self.set_objects_with_proxies(objects, FastSet::default())
    }

    /// Takes the objects rays can hit plus the ids backed by opaque proxy meshes (keeps averaged material albedo).
    /// Diffs against persistent `obj_index` + `seen_gen` (zero per-call `FastMap` allocations) and performs an
    /// incremental bottom-up TLAS BVH refit when only existing objects moved or changed material (G-11.4).
    pub(crate) fn set_objects_with_proxies(
        &mut self,
        objects: Vec<RtObject>,
        proxy_ids: FastSet<u64>,
    ) -> ObjectChanges {
        self.diff_gen = self.diff_gen.wrapping_add(1);
        if self.diff_gen == 0 {
            self.seen_gen.fill(0);
            self.diff_gen = 1;
        }
        let stamp = self.diff_gen;
        if self.seen_gen.len() < self.objects.len() {
            self.seen_gen.resize(self.objects.len(), 0);
        }
        let mut changed = ObjectChanges::new();
        self.dirty.clear();
        let mut kept = 0usize;
        let mut added = 0usize;
        let mut mesh_replaced = false;
        for (new_idx, o) in objects.iter().enumerate() {
            if let Some(&old_idx) = self.obj_index.get(&o.id) {
                self.seen_gen[old_idx] = stamp;
                kept += 1;
                let b = &self.objects[old_idx];
                if !same(b, o) || self.proxy_ids.contains(&o.id) != proxy_ids.contains(&o.id) {
                    mesh_replaced |= !Arc::ptr_eq(&b.mesh, &o.mesh);
                    add_change(&mut changed, bounds_of(b));
                    add_change(&mut changed, bounds_of(o));
                    self.dirty.push(new_idx);
                }
            } else {
                added += 1;
                add_change(&mut changed, bounds_of(o));
            }
        }
        let removed = self.objects.len().saturating_sub(kept);
        if removed > 0 {
            for (idx, o) in self.objects.iter().enumerate() {
                if self.seen_gen[idx] != stamp {
                    add_change(&mut changed, bounds_of(o));
                }
            }
        }
        if self.dirty.is_empty() && added == 0 && removed == 0 && self.placed > 0 {
            self.spare_objects = objects;
            self.spare_objects.clear();
            return changed;
        }
        if removed > 0 || mesh_replaced {
            self.retire_meshes(&objects);
        }
        // Incremental bottom-up TLAS BVH refit when the object set is unchanged and only a subset moved/edited.
        let refit_limit = (self.instances.len() / 4).max(64);
        if added == 0
            && removed == 0
            && self.placed > 0
            && !self.top.is_empty()
            && self.refit_count < 64
            && self.dirty.len() <= refit_limit
        {
            self.proxy_ids = proxy_ids;
            let mut can_refit = true;
            for i in 0..self.dirty.len() {
                let o = &objects[self.dirty[i]];
                let Some(&inst_idx) = self.inst_index.get(&o.id) else {
                    can_refit = false;
                    break;
                };
                let Some(g) = self.build_instance(o) else {
                    can_refit = false;
                    break;
                };
                self.instances[inst_idx] = g;
                self.world_3x4[inst_idx] = crate::raytracing::instance_transform(&o.world);
            }
            if can_refit {
                self.replace_objects(objects);
                self.obj_index.clear();
                for (i, o) in self.objects.iter().enumerate() {
                    self.obj_index.insert(o.id, i);
                }
                let area = self.refit_top();
                self.refit_count += 1;
                if self.initial_top_area <= 0.0 || area <= self.initial_top_area * 2.0 {
                    self.placed += 1;
                    return changed;
                }
                // Tree surface area grew >2x (large teleports): fall through to full rebuild.
            } else {
                self.replace_objects(objects);
            }
        } else {
            self.replace_objects(objects);
            self.proxy_ids = proxy_ids;
        }
        self.place();
        changed
    }

    fn build_instance(&mut self, o: &RtObject) -> Option<GpuInstance> {
        let (root, first_tri, local) = self.pooled(&o.mesh)?;
        let bounds = local.transformed(&o.world);
        let inverse = o.world.inverse();
        let w = &o.world.m;
        let det = Vec3::new(w[0][0], w[0][1], w[0][2])
            .dot(Vec3::new(w[1][0], w[1][1], w[1][2]).cross(Vec3::new(w[2][0], w[2][1], w[2][2])));
        let mut g = GpuInstance {
            inv: std::array::from_fn(|j| std::array::from_fn(|i| inverse.m[i][j])),
            lo: v3(bounds.min),
            root,
            hi: v3(bounds.max),
            flags: if det < 0.0 { MIRRORED } else { 0 },
            albedo: [0.8; 3],
            albedo_tile: NONE,
            emission: [0.0; 3],
            emission_tile: NONE,
            plain_albedo: [0.0; 3],
            alpha: 1.0,
            plain_emission: [0.0; 3],
            cutoff: 0.0,
            tiling: [1.0; 2],
            pad: [first_tri, 0],
        };
        if let Some(m) = &o.material {
            let (albedo, emission) = (self.tile(&o.albedo_map), self.tile(&o.emission_map));
            let of = |t: Option<(u32, Rgb)>| t.map_or([1.0; 3], |t| t.1);
            let s = Surface::of(m, o.tint, of(albedo), of(emission));
            (g.albedo, g.emission) = (s.albedo, s.emission);
            let is_proxy = self.proxy_ids.contains(&o.id);
            if is_proxy {
                // Proxy crowns stand in for thin foliage cards: double-sided prevents canopy backfaces from
                // marking probes INSIDE a solid wall, and averaged albedo avoids alpha-test & UV mismatch.
                g.flags |= DOUBLE_SIDED;
            } else {
                if s.double_sided {
                    g.flags |= DOUBLE_SIDED;
                }
                // Unlit surfaces glow with their map, which an average does well enough for light from afar.
                if m.shader != "Unlit" && (albedo.is_some() || emission.is_some()) {
                    let plain = Surface::of(m, o.tint, [1.0; 3], [1.0; 3]);
                    (g.plain_albedo, g.plain_emission) = (plain.albedo, plain.emission);
                    g.flags |= MAPS;
                    g.albedo_tile = albedo.map_or(NONE, |t| t.0);
                    g.emission_tile = emission.map_or(NONE, |t| t.0);
                    g.tiling = [m.tiling.x, m.tiling.y];
                    if m.blend_mode == 1 {
                        g.flags |= CUTOUT;
                        (g.alpha, g.cutoff) = (m.color.a * o.tint.a, m.cutoff);
                    }
                }
            }
        }
        Some(g)
    }

    /// Bottom-up TLAS BVH refit: since `split` always appends children after their parent, reverse index order
    /// updates every child before its parent in one linear pass and returns total node surface area.
    fn refit_top(&mut self) -> f32 {
        let mut total_area = 0.0f32;
        for idx in (0..self.top.len()).rev() {
            let (first, count) = (self.top[idx].first as usize, self.top[idx].count as usize);
            let bounds = if count > 0 {
                let mut b = Aabb::default();
                for g in &self.instances[first..first + count] {
                    b.encapsulate(&instance_bounds(g));
                }
                b
            } else {
                let l = &self.top[first];
                let r = &self.top[first + 1];
                Aabb {
                    min: Vec3::new(l.lo[0].min(r.lo[0]), l.lo[1].min(r.lo[1]), l.lo[2].min(r.lo[2])),
                    max: Vec3::new(l.hi[0].max(r.hi[0]), l.hi[1].max(r.hi[1]), l.hi[2].max(r.hi[2])),
                }
            };
            (self.top[idx].lo, self.top[idx].hi) = (v3(bounds.min), v3(bounds.max));
            let s = bounds.max - bounds.min;
            if s.x >= 0.0 && s.y >= 0.0 && s.z >= 0.0 {
                total_area += s.x * s.y + s.y * s.z + s.z * s.x;
            }
        }
        total_area
    }

    /// The tree of `mesh` in the pools, made on first use; None for a mesh rays leave out.
    fn pooled(&mut self, mesh: &Arc<Mesh>) -> Option<(u32, u32, Aabb)> {
        let key = Arc::as_ptr(mesh) as usize;
        if let Some(p) = self.meshes.get(&key) {
            return Some((p.root, p.first_tri, p.bounds));
        }
        let triangles = mesh.indices.len() / 3;
        if triangles == 0 {
            return None;
        }
        if triangles > MAX_TRIANGLES {
            if self.too_large.insert(key, ()).is_none() {
                log_warn!(
                    "Real-time light probes leave out a mesh of {triangles} triangles: at most {MAX_TRIANGLES} go into \
                     their rays"
                );
            }
            return None;
        }
        let corners = mesh.indices.as_chunks::<3>().0;
        if corners.iter().flatten().any(|&i| i as usize >= mesh.vertices.len()) {
            return None;
        }
        let mut large = BvhBuilder::default();
        let builder = if triangles <= 32_768 { &mut self.builder } else { &mut large };
        let bvh = builder.build(corners.iter().map(|t| Triangle { p: t.map(|i| mesh.vertices[i as usize].position) }));
        let nodes = bvh.nodes().len();
        let node_base = self.node_slots.allocate(&mut self.nodes, nodes) as u32;
        let tri_base = self.tri_slots.allocate(&mut self.tris, triangles) as u32;
        for (dst, n) in self.nodes[node_base as usize..].iter_mut().zip(bvh.nodes()) {
            let first = if n.count > 0 { tri_base + n.first } else { node_base + n.first };
            *dst = GpuNode { lo: v3(n.bounds.min), first, hi: v3(n.bounds.max), count: n.count };
        }
        self.blas_indices.resize(self.tris.len(), [0; 3]);
        let indices = &mut self.blas_indices[tri_base as usize..];
        for ((dst, ordered), &i) in self.tris[tri_base as usize..].iter_mut().zip(indices).zip(bvh.order()) {
            let tri = corners[i as usize];
            *ordered = tri;
            let v = tri.map(|k| &mesh.vertices[k as usize]);
            let [p0, p1, p2] = [v[0].position, v[1].position, v[2].position];
            *dst = GpuTri {
                p0: v3(p0),
                n0: pack_normal(v[0].normal),
                e1: v3(p1 - p0),
                n1: pack_normal(v[1].normal),
                e2: v3(p2 - p0),
                n2: pack_normal(v[2].normal),
                uv01: [v[0].uv.x, v[0].uv.y, v[1].uv.x, v[1].uv.y],
                uv2: [v[2].uv.x, v[2].uv.y],
                pad: [0; 2],
            };
        }
        let bounds = bvh.bounds();
        self.mesh_keys.insert(node_base, key);
        self.meshes.insert(
            key,
            PooledMesh { _mesh: mesh.clone(), root: node_base, nodes, first_tri: tri_base, bounds, triangles },
        );
        Some((node_base, tri_base, bounds))
    }

    /// A map in the pools: its index and average, None without pixels here.
    fn tile(&mut self, t: &Option<Arc<Texture>>) -> Option<(u32, Rgb)> {
        let t = t.as_ref()?;
        let key = Arc::as_ptr(t) as usize;
        if let Some((_, pooled)) = self.tiles.get(&key) {
            return *pooled;
        }
        let pooled = Tile::of(t).map(|tile| {
            let (w, h) = tile.size();
            self.tile_info.push([self.texels.len() as u32, w as u32, h as u32, 0]);
            self.texels.extend_from_slice(tile.texels());
            ((self.tile_info.len() - 1) as u32, tile.average())
        });
        self.tiles.insert(key, (t.clone(), pooled));
        pooled
    }

    fn retire_meshes(&mut self, objects: &[RtObject]) {
        let live = &mut self.live_meshes;
        live.clear();
        live.extend(objects.iter().map(|o| Arc::as_ptr(&o.mesh) as usize));
        self.meshes.retain(|key, m| {
            if live.contains(key) {
                return true;
            }
            let (n, t) = (m.root as usize, m.first_tri as usize);
            self.node_slots.free.push(n..n + m.nodes);
            self.tri_slots.free.push(t..t + m.triangles);
            self.retired_roots.push(m.root);
            self.mesh_keys.remove(&m.root);
            false
        });
        self.node_slots.coalesce();
        self.tri_slots.coalesce();
    }

    fn compact(&mut self) {
        if self.tri_slots.free.iter().map(Range::len).sum::<usize>() <= SPARE_TRIANGLES {
            return;
        }
        self.meshes.clear();
        self.mesh_keys.clear();
        self.blas_indices.clear();
        self.tiles.clear();
        self.nodes.clear();
        self.tris.clear();
        self.node_slots = MeshSlots::default();
        self.tri_slots = MeshSlots::default();
        self.retired_roots.clear();
        self.tile_info.clear();
        self.texels.clear();
        self.pools += 1;
    }

    fn place(&mut self) {
        self.compact();
        let objects = std::mem::take(&mut self.objects);
        self.instances.clear();
        self.world_3x4.clear();
        self.ids.clear();
        self.instances.reserve(objects.len());
        self.world_3x4.reserve(objects.len());
        self.ids.reserve(objects.len());
        for o in &objects {
            let Some(g) = self.build_instance(o) else { continue };
            self.instances.push(g);
            self.world_3x4.push(crate::raytracing::instance_transform(&o.world));
            self.ids.push(o.id);
        }
        self.objects = objects;
        self.obj_index.clear();
        for (i, o) in self.objects.iter().enumerate() {
            self.obj_index.insert(o.id, i);
        }
        self.order.clear();
        self.order.extend(0..self.instances.len() as u32);
        self.top.clear();
        if !self.instances.is_empty() {
            self.top.push(GpuNode { lo: [0.0; 3], first: 0, hi: [0.0; 3], count: self.instances.len() as u32 });
            split(&mut self.top, &mut self.order, &self.instances, 0);
        }
        // Apply the leaf permutation in place. Mark each visited destination as fixed.
        for start in 0..self.order.len() {
            let mut dst = start;
            while self.order[dst] as usize != start {
                let src = self.order[dst] as usize;
                self.instances.swap(dst, src);
                self.world_3x4.swap(dst, src);
                self.ids.swap(dst, src);
                self.order[dst] = dst as u32;
                dst = src;
            }
            self.order[dst] = dst as u32;
        }
        self.inst_index.clear();
        for (i, &id) in self.ids.iter().enumerate() {
            self.inst_index.insert(id, i);
        }
        self.refit_count = 0;
        self.initial_top_area = self
            .top
            .iter()
            .map(|n| {
                let dx = (n.hi[0] - n.lo[0]).max(0.0);
                let dy = (n.hi[1] - n.lo[1]).max(0.0);
                let dz = (n.hi[2] - n.lo[2]).max(0.0);
                dx * dy + dy * dz + dz * dx
            })
            .sum();
        self.placed += 1;
    }

    /// Geometry for compact hardware BLAS construction in the software BVH's triangle order.
    pub(crate) fn mesh_blas_geometry(&self, root: u32, positions: &mut Vec<[f32; 3]>) -> Option<&[u32]> {
        let pm = self.meshes.get(self.mesh_keys.get(&root)?)?;
        positions.clear();
        positions.extend(pm._mesh.vertices.iter().map(|v| v3(v.position)));
        let first = pm.first_tri as usize;
        Some(self.blas_indices[first..first + pm.triangles].as_flattened())
    }

    /// The ids of the objects behind the instances of the kernels, in their order.
    pub(crate) fn instance_ids(&self) -> &[u64] {
        &self.ids
    }
}

fn instance_bounds(g: &GpuInstance) -> Aabb {
    Aabb { min: Vec3::new(g.lo[0], g.lo[1], g.lo[2]), max: Vec3::new(g.hi[0], g.hi[1], g.hi[2]) }
}

/// Splits node `node` of the tree over instances (`order` into `placed`) in the middle along its longest side.
fn split(top: &mut Vec<GpuNode>, order: &mut [u32], placed: &[GpuInstance], node: usize) {
    let (first, count) = (top[node].first as usize, top[node].count as usize);
    let mut bounds = Aabb::default();
    for &i in &order[first..first + count] {
        bounds.encapsulate(&instance_bounds(&placed[i as usize]));
    }
    (top[node].lo, top[node].hi) = (v3(bounds.min), v3(bounds.max));
    if count <= 2 {
        return;
    }
    let d = bounds.max - bounds.min;
    let axis = if d.x >= d.y && d.x >= d.z {
        0
    } else if d.y >= d.z {
        1
    } else {
        2
    };
    let middle = |i: u32| placed[i as usize].lo[axis] + placed[i as usize].hi[axis];
    let half = count / 2;
    order[first..first + count].select_nth_unstable_by(half, |&a, &b| middle(a).total_cmp(&middle(b)));
    let left = top.len();
    top.push(GpuNode { lo: [0.0; 3], first: first as u32, hi: [0.0; 3], count: half as u32 });
    top.push(GpuNode { lo: [0.0; 3], first: (first + half) as u32, hi: [0.0; 3], count: (count - half) as u32 });
    top[node].first = left as u32;
    top[node].count = 0;
    split(top, order, placed, left);
    split(top, order, placed, left + 1);
}

/// The lights as the kernels take them.
pub(crate) fn gpu_lights(lights: &[RtLight]) -> impl ExactSizeIterator<Item = GpuLight> {
    lights.iter().map(|l| GpuLight {
        position: v3(l.position),
        kind: l.kind,
        direction: v3(l.direction),
        range: l.range,
        color: l.color,
        cos_half: l.cos_half,
        cos_inner: l.cos_inner,
        inverse_square: l.inverse_square as u32,
        shadows: l.shadows as u32,
        pad: 0,
    })
}

pub(crate) fn rt_lights(lights: &[LightInfo]) -> impl ExactSizeIterator<Item = RtLight> {
    lights.iter().map(|l| RtLight {
        kind: l.light_type,
        position: l.pos,
        direction: l.dir.normalize(),
        color: [l.color.r, l.color.g, l.color.b],
        range: l.range,
        cos_half: l.cos_half,
        cos_inner: l.cos_inner,
        inverse_square: l.inverse_square,
        shadows: l.shadows,
    })
}

/// A material with its albedo and emission maps.
type MaterialMaps = (Arc<Material>, Option<Arc<Texture>>, Option<Arc<Texture>>);

/// Descriptor of one instance batch collected in [`Gather::rt_objects`] for O(1) lookup (`G-14.5`).
struct GatheredBatch {
    /// True for `tail_rt_batches` (custom shader / foliage), false for `world.instances`.
    is_custom: bool,
    source_idx: usize,
    is_proxy: bool,
    mesh: Arc<Mesh>,
    mat: Option<Arc<Material>>,
    albedo_map: Option<Arc<Texture>>,
    emission_map: Option<Arc<Texture>>,
}

/// What the scene gives rays, gathered with what it takes to do that again quickly.
#[derive(Default)]
pub(crate) struct Gather {
    /// Maps of a material, by its address, for as long as the assets stay.
    maps: FastMap<usize, MaterialMaps>,
    assets: u64,
    /// The sky of scenes on their colours, and these colours.
    colours: Option<(Rgb, Arc<SkyImage>)>,
    /// It has been said that some instances are left out.
    told_instances: bool,
    /// Reusable scratch for instance batch selection (`(score_sq, batch_idx, inst_idx)`, `G-14.5`).
    inst_candidates: Vec<(f32, u32, u32)>,
}

impl Gather {
    /// The maps of a material, kept for as long as the assets stay.
    fn maps_of(&mut self, db: &mut AssetDatabase, m: &Arc<Material>) -> (Option<Arc<Texture>>, Option<Arc<Texture>>) {
        let (_, a, e) = self.maps.entry(Arc::as_ptr(m) as usize).or_insert_with(|| {
            let mut load = |name: &str| if name.is_empty() { None } else { db.load_texture(name) };
            (m.clone(), load(&m.albedo_map), load(&m.emission_map))
        });
        (a.clone(), e.clone())
    }

    /// The rigid opaque objects of the draw list, and the world's instance batches drawn in chunks.
    /// Returns `(objects, proxy_ids)` where `proxy_ids` identifies objects using opaque `shadow_proxy` meshes.
    pub(crate) fn rt_objects<G: DrawGpu>(
        &mut self,
        draws: &List<G>,
        db: &mut AssetDatabase,
        world: &RenderWorld,
        mut out: Vec<RtObject>,
    ) -> (Vec<RtObject>, FastSet<u64>) {
        if self.assets != db.binding_epoch() {
            self.assets = db.binding_epoch();
            self.maps.clear();
        }
        out.clear();
        let mut proxy_ids = FastSet::default();
        for (i, r) in draws.live_records() {
            if !matches!(r.kind, DrawKind::Mesh | DrawKind::DeformedMesh(_) | DrawKind::Terrain(_))
                || r.instances.is_some()
                || r.mesh.is_skinned()
                || r.mat.as_ref().is_some_and(|m| m.blend_mode == 2)
            {
                continue;
            }
            let (albedo_map, emission_map) = r.mat.as_ref().map_or((None, None), |m| self.maps_of(db, m));
            let (mesh, is_proxy) = match r.shadow_proxy.as_ref().filter(|p| p.2) {
                Some(p) => (p.0.clone(), true),
                None => (r.mesh.clone(), false),
            };
            let id = i as u64;
            if is_proxy {
                proxy_ids.insert(id);
            }
            out.push(RtObject {
                id,
                mesh,
                material: r.mat.clone(),
                albedo_map,
                emission_map,
                tint: r.tint,
                world: r.world,
            });
        }
        self.add_instances(draws, db, world, &mut out, &mut proxy_ids);
        (out, proxy_ids)
    }

    /// Collects chunked custom-shader (`tail_rt_batches`) and entity (`world.instances`) batches under a unified
    /// `MOST_INSTANCES` budget using squared extents (zero `sqrt`) and O(1) batch indexing (`G-14.5`).
    fn add_instances<G: DrawGpu>(
        &mut self,
        draws: &List<G>,
        db: &mut AssetDatabase,
        world: &RenderWorld,
        out: &mut Vec<RtObject>,
        proxy_ids: &mut FastSet<u64>,
    ) {
        let tail_rt = draws.tail_rt_batches();
        let mut batches: Vec<GatheredBatch> = Vec::with_capacity(tail_rt.len() + world.instances.len());
        self.inst_candidates.clear();
        let max_axis_len_sq = |w: &zengine_math::Mat4| -> f32 {
            let l0 = w.m[0][0] * w.m[0][0] + w.m[0][1] * w.m[0][1] + w.m[0][2] * w.m[0][2];
            let l1 = w.m[1][0] * w.m[1][0] + w.m[1][1] * w.m[1][1] + w.m[1][2] * w.m[1][2];
            let l2 = w.m[2][0] * w.m[2][0] + w.m[2][1] * w.m[2][1] + w.m[2][2] * w.m[2][2];
            l0.max(l1).max(l2)
        };
        for (at, b) in tail_rt.iter().enumerate() {
            let (mesh, is_proxy) = match b.shadow_proxy.as_ref() {
                Some(p) => (p.clone(), true),
                None => (b.mesh.clone(), false),
            };
            let ext = mesh.bounds.max - mesh.bounds.min;
            let size_sq = ext.dot(ext);
            let batch_idx = batches.len() as u32;
            let (albedo_map, emission_map) = b.mat.as_ref().map_or((None, None), |m| self.maps_of(db, m));
            batches.push(GatheredBatch {
                is_custom: true,
                source_idx: at,
                is_proxy,
                mesh,
                mat: b.mat.clone(),
                albedo_map,
                emission_map,
            });
            self.inst_candidates.reserve(b.matrices.len());
            for (j, w) in b.matrices.iter().enumerate() {
                self.inst_candidates.push((size_sq * max_axis_len_sq(w), batch_idx, j as u32));
            }
        }
        for (at, b) in world.instances.iter().enumerate() {
            let Some(mesh) = db.load_mesh(&b.mesh) else { continue };
            let mat = db.load_material(&b.material);
            if mesh.is_skinned()
                || mat.as_ref().is_some_and(|m| m.blend_mode == 2 || Material::is_custom_shader(&m.shader))
            {
                continue;
            }
            let ext = mesh.bounds.max - mesh.bounds.min;
            let size_sq = ext.dot(ext);
            let batch_idx = batches.len() as u32;
            let (albedo_map, emission_map) = mat.as_ref().map_or((None, None), |m| self.maps_of(db, m));
            batches.push(GatheredBatch {
                is_custom: false,
                source_idx: at,
                is_proxy: false,
                mesh,
                mat,
                albedo_map,
                emission_map,
            });
            self.inst_candidates.reserve(b.matrices.len());
            for (i, w) in b.matrices.iter().enumerate() {
                self.inst_candidates.push((size_sq * max_axis_len_sq(w), batch_idx, i as u32));
            }
        }
        if self.inst_candidates.len() > MOST_INSTANCES {
            if !self.told_instances {
                self.told_instances = true;
                log_warn!(
                    "Real-time light probes take the largest {MOST_INSTANCES} of {} instances into their rays",
                    self.inst_candidates.len()
                );
            }
            self.inst_candidates.select_nth_unstable_by(MOST_INSTANCES, |a, b| b.0.total_cmp(&a.0));
            self.inst_candidates.truncate(MOST_INSTANCES);
        }
        out.reserve(self.inst_candidates.len());
        for &(_, batch_idx, i) in &self.inst_candidates {
            let gb = &batches[batch_idx as usize];
            let (id, tint, world_mat) = if gb.is_custom {
                let src = &tail_rt[gb.source_idx];
                let id = CUSTOM_INSTANCE_ID | (gb.source_idx as u64) << 32 | i as u64;
                if gb.is_proxy {
                    proxy_ids.insert(id);
                }
                (id, src.tints.get(i as usize).copied().unwrap_or(Color::WHITE), src.matrices[i as usize])
            } else {
                (
                    INSTANCE_ID | (gb.source_idx as u64) << 32 | i as u64,
                    Color::WHITE,
                    world.instances[gb.source_idx].matrices[i as usize],
                )
            };
            out.push(RtObject {
                id,
                mesh: gb.mesh.clone(),
                material: gb.mat.clone(),
                albedo_map: gb.albedo_map.clone(),
                emission_map: gb.emission_map.clone(),
                tint,
                world: world_mat,
            });
        }
    }

    /// The sky rays of `world` end in: the one of `update_environment`, else the scene's colours.
    pub(crate) fn probe_sky(&mut self, auto_sky: Option<&AutoSky>, world: &RenderWorld, f: &FrameCb) -> Arc<SkyImage> {
        if f.sky_params[3] > 0.0
            && let Some(sky) = auto_sky
        {
            return sky.image.clone();
        }
        let st = &world.settings;
        let c = linear(st.ambient).map(|v| v * st.ambient_intensity);
        match &self.colours {
            Some((key, sky)) if *key == c => sky.clone(),
            _ => {
                let sky = Arc::new(SkyImage::colours(c));
                self.colours = Some((c, sky.clone()));
                sky
            }
        }
    }
}

/// The first probe (in probes of `spacing`) of a grid centred on `camera`.
pub(crate) fn corner_around(camera: Vec3, spacing: f32) -> [i32; 3] {
    [0, 1, 2].map(|a| (camera[a] / spacing).round() as i32 - COUNTS[a] as i32 / 2)
}

/// Whether `camera` has left the middle of a grid at `corner` by more than `slack` probes.
pub(crate) fn left_centre(corner: [i32; 3], camera: Vec3, spacing: f32, slack: f32) -> bool {
    (0..3).any(|a| (camera[a] / spacing - (corner[a] + COUNTS[a] as i32 / 2) as f32).abs() > slack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zengine_assets::create_builtin_mesh;
    use zengine_math::Mat4;

    fn object(id: u64, mesh: &Arc<Mesh>) -> RtObject {
        RtObject {
            id,
            mesh: mesh.clone(),
            material: None,
            albedo_map: None,
            emission_map: None,
            tint: Color::WHITE,
            world: Mat4::IDENTITY,
        }
    }

    #[test]
    fn large_updates_preserve_the_union_without_growing_a_box_per_instance() {
        let mut changes = ObjectChanges::new();
        add_change(&mut changes, Aabb::default());
        assert!(changes.is_empty());
        let mut expected = Aabb::default();
        for i in 0..40_000 {
            let at = Vec3::new(i as f32, -(i as f32), (i % 39) as f32);
            let one = Aabb { min: at, max: at + Vec3::ONE };
            add_change(&mut changes, one);
            expected.encapsulate(&one);
            if i < BOXES {
                assert_eq!(changes[i].min, one.min);
            }
        }
        assert!(!changes.spilled());
        assert_eq!(changes.len(), BOXES + 1);
        let mut actual = Aabb::default();
        for bounds in changes {
            actual.encapsulate(&bounds);
        }
        assert_eq!((actual.min, actual.max), (expected.min, expected.max));
    }

    #[test]
    fn top_level_permutation_preserves_ids_and_worlds_and_refits_texture_edits() {
        let mut scene = RcScene::default();
        let quad = Arc::new(create_builtin_mesh("Quad").unwrap());
        let mut objects = Vec::new();
        for i in 0..127 {
            let mut item = object(i, &quad);
            item.world = Mat4::from_translation(Vec3::new(((i * 43) % 127) as f32, i as f32, 0.));
            objects.push(item);
        }
        scene.set_objects(objects.clone());
        assert_eq!(scene.ids.len(), 127);
        for (i, &id) in scene.ids.iter().enumerate() {
            let item = &objects[id as usize];
            assert_eq!(scene.world_3x4[i], crate::raytracing::instance_transform(&item.world));
            assert_eq!(scene.inst_index[&id], i);
            assert_eq!(instance_bounds(&scene.instances[i]).center(), bounds_of(item).center());
        }
        assert!(scene.set_objects(objects.clone()).is_empty());
        objects[12].emission_map = Some(Arc::new(Texture::default()));
        assert_eq!(scene.set_objects(objects.clone()).len(), 2);
        objects[12].emission_map = Some(Arc::new(Texture::default()));
        assert_eq!(scene.set_objects(objects).len(), 2);
        let spare = scene.take_object_storage();
        assert!(spare.is_empty() && spare.capacity() >= 127);
    }

    #[test]
    fn replacements_patch_only_retired_geometry_across_refits_and_rebuilds() {
        let mut scene = RcScene::default();
        let mut quad = create_builtin_mesh("Quad").unwrap();
        let shared = Arc::new(quad.clone());
        scene.set_objects(vec![object(1, &shared), object(2, &shared)]);
        let root = scene.instances[0].root;
        for i in 1..=200 {
            quad.vertices[0].position.x = -(i as f32);
            quad.recalculate_bounds();
            scene.set_objects(vec![object(1, &Arc::new(quad.clone())), object(2, &shared)]);
            assert_eq!(scene.tris.len(), 4);
            assert_eq!(scene.pools, 0);
            assert_eq!(scene.instances[scene.inst_index[&2]].root, root);
            let replaced = scene.instances[scene.inst_index[&1]].root;
            assert_ne!(root, replaced);
            let mut positions = Vec::new();
            let indices = scene.mesh_blas_geometry(replaced, &mut positions).unwrap();
            assert_eq!(positions[0][0], -(i as f32));
            assert_eq!(indices.len(), quad.indices.len());
            assert_eq!(scene.mesh_keys.len(), 2);
            if i > 1 {
                assert_eq!(scene.retired_roots, [replaced]);
                assert_eq!(scene.tri_slots.patches.len(), 1);
                assert_eq!(scene.tri_slots.patches[0], 2..4);
                assert_eq!(scene.node_slots.patches.len(), 1);
            }
            scene.retired_roots.clear();
            scene.tri_slots.patches.clear();
            scene.node_slots.patches.clear();
        }
    }

    #[test]
    fn adjacent_holes_accept_a_larger_mesh_without_moving_survivors() {
        let mut scene = RcScene::default();
        let quad = create_builtin_mesh("Quad").unwrap();
        let keep = Arc::new(quad.clone());
        scene.set_objects(vec![
            object(1, &Arc::new(quad.clone())),
            object(2, &Arc::new(quad.clone())),
            object(3, &keep),
        ]);
        let root = scene.instances[scene.inst_index[&3]].root;
        let mut larger = quad.clone();
        larger.indices.extend_from_slice(&quad.indices);
        scene.set_objects(vec![object(3, &keep), object(4, &Arc::new(larger))]);
        assert_eq!(scene.instances[scene.inst_index[&3]].root, root);
        assert_eq!(scene.tris.len(), 6);
        assert_eq!(scene.tri_slots.patches.len(), 1);
        assert_eq!(scene.tri_slots.patches[0], 0..4);
        assert_eq!(scene.retired_roots.len(), 2);
    }
}
