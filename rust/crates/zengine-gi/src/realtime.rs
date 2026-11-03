//! Light probes kept up to date while the game runs, on the CPU: three nested grids around the camera, with the light
//! as a linear function of the normal per probe, as baked probes have it. No step of it depends on the frame: a thread
//! traces a few probes at a time and hands whole grids to the renderer (`zengine_render`'s `dynamic_gi`), the shaders
//! only read them, so a frame pays the same for any scene and for any number of objects.
//!
//! A ray from a probe that leaves the scene brings the sky. One that meets a surface brings what the surface emits and
//! reflects: the lights there (with shadow rays) and what the grids hold there already, so that light bounces further
//! with every round. Rigid meshes get a ray tree each, shared by all their instances, under a tree of the objects;
//! skinned meshes, transparent surfaces and instance batches are not in it.

use std::sync::Arc;

use zengine_assets::{Material, Mesh, Texture};
use zengine_core::FastMap;
use zengine_math::{Aabb, Color, Mat4, Vec3, f16_bits};

use crate::bvh::{Bvh, Hit, Triangle, slab};
use crate::scene::{Rgb, Surface, average};
use crate::sky::SkyImage;
use crate::trace::sphere;

pub const CASCADES: usize = 3;
/// Probes of a grid per axis.
pub const COUNTS: [usize; 3] = [32, 16, 32];
const PROBES: usize = COUNTS[0] * COUNTS[1] * COUNTS[2];
/// World distance between the probes of each grid.
pub const SPACINGS: [f32; CASCADES] = [1.0, 3.0, 9.0];
/// Which grid goes next: finer ones cover less at the same number of probes, yet are looked at most.
const ROUNDS: [usize; 7] = [0, 1, 0, 2, 0, 1, 0];
/// Updates of a probe until it counts as done, per grid. Each brings one more bounce.
const UPDATES: [u8; CASCADES] = [8, 6, 4];
/// Updates after that, once no grid waits for any: plain averages that only take the error of the rays away.
const REFINED: [u8; CASCADES] = [24, 16, 12];
/// What an update of a probe traces (and the least share of the new light in the result).
const RAYS: u32 = 64;
const MIN_SHARE: f32 = 0.25;
/// Updates a probe is set back to when something around it changes.
const RENEWED: u8 = 2;
/// How far around what changed that happens, in spacings.
const RENEW_AROUND: f32 = 1.5;
/// A probe is inside something from this many rays that hit the backs of surfaces. Fewer happen right on a wall: its
/// rays into the wall tell nothing, the others what is in front of it (moving it would take it through a thin wall).
const BACK_LIMIT: u32 = RAYS * 9 / 10;
/// Probes further than this from any object (in spacings) cannot be sampled by a surface: nothing is traced for them.
const NEAR: f32 = 3.0;
/// The camera may leave the centre of a grid by this many spacings before the grid moves.
const SLACK: f32 = 2.0;
/// Larger meshes are left out.
const MAX_TRIANGLES: usize = 4_000_000;
const EPS: f32 = 2e-3;
/// The way to the next probe along an axis is free.
const NO_WALL: f32 = 2.0;
/// A wall crosses a cell along an axis when all of four rays through the cell meet something (or start inside something).
const WALL_RAYS: u32 = 4;
/// It counts by what it separates: from this ratio of the light on its two sides on, up to fully at the second. Between
/// sides alike there is nothing to keep apart, and a cell split where its neighbours are not shows as the cell's outline.
const WALL_RATIO: [f32; 2] = [1.25, 2.5];
/// The same for a wall flat across the cell (its rays all ended within `FLAT_WITHIN` spacings of each other): that is what
/// the outside is behind, and even a little light through it shows as a strip along the corner. Round things are not flat
/// and need the first ratio, or their cells show around them.
const FLAT_WALL_RATIO: [f32; 2] = [1.15, 1.5];
const FLAT_WITHIN: f32 = 0.02;
/// How far past its ends (in spacings) the way between two probes has to be free.
const OPEN_MARGIN: f32 = 0.05;
/// A wall at the cell's very ends leaves everything on one side of it.
const WALL_MARGIN: f32 = 0.02;

/// An object rays can hit, as the renderer has it.
#[derive(Clone)]
pub struct RtObject {
    /// Stays the same over the object's life.
    pub id: u64,
    pub mesh: Arc<Mesh>,
    /// None: reflects white.
    pub material: Option<Arc<Material>>,
    pub albedo_map: Option<Arc<Texture>>,
    pub emission_map: Option<Arc<Texture>>,
    pub tint: Color,
    pub world: Mat4,
}

impl RtObject {
    /// Nothing about it that rays can see has changed.
    fn same(&self, o: &RtObject) -> bool {
        Arc::ptr_eq(&self.mesh, &o.mesh)
            && self.world == o.world
            && self.tint == o.tint
            && match (&self.material, &o.material) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
    fn bounds(&self) -> Aabb {
        if self.mesh.bounds.is_valid() { self.mesh.bounds.transformed(&self.world) } else { Aabb::default() }
    }
}

/// A light, with the conventions of the shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RtLight {
    /// 0 directional, 1 point, 2 spot.
    pub kind: i32,
    pub position: Vec3,
    /// The way the light travels (directional and spot).
    pub direction: Vec3,
    /// Colour times intensity.
    pub color: Rgb,
    pub range: f32,
    pub cos_half: f32,
    pub shadows: bool,
}

/// A mesh with its ray tree, in the mesh's space.
struct MeshTree {
    mesh: Arc<Mesh>,
    bvh: Bvh,
}

impl MeshTree {
    fn new(mesh: Arc<Mesh>) -> MeshTree {
        let tris = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| Triangle { p: t.map(|i| mesh.vertices[i as usize].position) })
            .collect();
        MeshTree { bvh: Bvh::new(tris), mesh }
    }
}

struct Placed {
    tree: Arc<MeshTree>,
    inverse: Mat4,
    /// Takes normals to the world.
    normals: Mat4,
    /// A negative scale turns the triangles over.
    mirrored: bool,
    surface: Surface,
    bounds: Aabb,
}

struct Node {
    bounds: Aabb,
    /// Leaf: first object (of `order`) and count; inner: the left child (the right one follows it), count 0.
    first: u32,
    count: u32,
}

struct SceneHit {
    point: Vec3,
    /// Facing the ray's origin.
    normal: Vec3,
    surface: Surface,
    back: bool,
}

/// The objects and a tree over them (split in the middle along the longest side: objects change often).
#[derive(Default)]
struct World {
    placed: Vec<Placed>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl World {
    fn new(placed: Vec<Placed>) -> World {
        let mut w = World { order: (0..placed.len() as u32).collect(), placed, nodes: Vec::new() };
        if !w.placed.is_empty() {
            w.nodes.push(Node { bounds: Aabb::default(), first: 0, count: w.placed.len() as u32 });
            w.split(0);
        }
        w
    }

    fn split(&mut self, node: usize) {
        let (first, count) = (self.nodes[node].first as usize, self.nodes[node].count as usize);
        let mut bounds = Aabb::default();
        for &i in &self.order[first..first + count] {
            bounds.encapsulate(&self.placed[i as usize].bounds);
        }
        self.nodes[node].bounds = bounds;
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
        let placed = &self.placed;
        let middle = |i: u32| {
            let b = &placed[i as usize].bounds;
            b.min[axis] + b.max[axis]
        };
        let half = count / 2;
        self.order[first..first + count].select_nth_unstable_by(half, |&a, &b| middle(a).total_cmp(&middle(b)));
        let left = self.nodes.len();
        self.nodes.push(Node { bounds: Aabb::default(), first: first as u32, count: half as u32 });
        self.nodes.push(Node { bounds: Aabb::default(), first: (first + half) as u32, count: (count - half) as u32 });
        self.nodes[node].first = left as u32;
        self.nodes[node].count = 0;
        self.split(left);
        self.split(left + 1);
    }

    /// Calls `visit` for the objects whose box the ray meets before `max_t`; it returns the new limit, or None to stop.
    fn walk(&self, o: Vec3, d: Vec3, mut max_t: f32, mut visit: impl FnMut(&Placed, u32, f32) -> Option<f32>) {
        if self.nodes.is_empty() {
            return;
        }
        let inv = Vec3::new(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut stack = [0u32; 64];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let n = &self.nodes[stack[sp] as usize];
            if !slab(&n.bounds, o, inv, max_t) {
                continue;
            }
            if n.count > 0 {
                for &i in &self.order[n.first as usize..(n.first + n.count) as usize] {
                    let p = &self.placed[i as usize];
                    if slab(&p.bounds, o, inv, max_t) {
                        match visit(p, i, max_t) {
                            Some(t) => max_t = t,
                            None => return,
                        }
                    }
                }
            } else {
                stack[sp] = n.first;
                stack[sp + 1] = n.first + 1;
                sp += 2;
            }
        }
    }

    /// How far along `d` the nearest surface is, up to `max_t`.
    fn distance(&self, o: Vec3, d: Vec3, max_t: f32) -> Option<f32> {
        let mut best = None;
        self.walk(o, d, max_t, |p, _, max_t| {
            let hit = p.tree.bvh.closest(p.inverse.transform_point(o), p.inverse.transform_dir(d), max_t);
            Some(hit.map_or(max_t, |h| {
                best = Some(h.t);
                h.t
            }))
        });
        best
    }

    fn closest(&self, o: Vec3, d: Vec3) -> Option<SceneHit> {
        let mut best: Option<(Hit, u32)> = None;
        self.walk(o, d, f32::MAX, |p, i, max_t| {
            // The direction stays as long as the world's: t means the same in the mesh's space.
            let hit = p.tree.bvh.closest(p.inverse.transform_point(o), p.inverse.transform_dir(d), max_t);
            match hit {
                Some(h) => {
                    best = Some((h, i));
                    Some(h.t)
                }
                None => Some(max_t),
            }
        });
        let (h, i) = best?;
        let p = &self.placed[i as usize];
        let tri = &p.tree.bvh.triangles()[h.tri as usize];
        let geo = (tri.p[1] - tri.p[0]).cross(tri.p[2] - tri.p[0]);
        let inwards = geo.dot(p.inverse.transform_dir(d)) > 0.0;
        let back = !p.surface.double_sided && inwards != p.mirrored;
        let at = h.tri as usize * 3;
        let m = &p.tree.mesh;
        let n: [Vec3; 3] = [0, 1, 2].map(|k| m.vertices[m.indices[at + k] as usize].normal);
        let smooth = n[0] * (1.0 - h.u - h.v) + n[1] * h.u + n[2] * h.v;
        let local = if smooth.length() > 0.1 { smooth } else { geo };
        let mut normal = p.normals.transform_dir(local).normalize();
        if normal.dot(d) > 0.0 {
            normal = -normal;
        }
        Some(SceneHit { point: o + d * h.t, normal, surface: p.surface, back })
    }

    fn occluded(&self, o: Vec3, d: Vec3, max_t: f32) -> bool {
        let mut hit = false;
        self.walk(o, d, max_t, |p, _, max_t| {
            if p.tree.bvh.occluded(p.inverse.transform_point(o), p.inverse.transform_dir(d), max_t) {
                hit = true;
                return None;
            }
            Some(max_t)
        });
        hit
    }

    /// Whether the box of an object is within `radius` of `p`.
    fn near(&self, p: Vec3, radius: f32) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let close = |b: &Aabb| {
            let gap = (b.min - p).max(p - b.max).max(Vec3::ZERO);
            gap.dot(gap) <= radius * radius
        };
        let mut stack = [0u32; 64];
        let mut sp = 1;
        while sp > 0 {
            sp -= 1;
            let n = &self.nodes[stack[sp] as usize];
            if !close(&n.bounds) {
                continue;
            }
            if n.count > 0 {
                let objects = &self.order[n.first as usize..(n.first + n.count) as usize];
                if objects.iter().any(|&i| close(&self.placed[i as usize].bounds)) {
                    return true;
                }
            } else {
                stack[sp] = n.first;
                stack[sp + 1] = n.first + 1;
                sp += 2;
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Not looked at since it came up, or it held no light of its own when something around it changed.
    New,
    /// Traced.
    Lit,
    /// Nothing near it: it holds what the next grid says.
    Empty,
    /// In solid matter: it holds what its darkest neighbour says.
    Inside,
}

#[derive(Clone, Copy)]
struct Probe {
    /// Per channel: the constant and the normal's x, y, z.
    light: [f32; 12],
    /// Where a wall crosses the cell of which it is the first probe along each axis, in 0..1 (`NO_WALL`: none).
    walls: [f32; 3],
    /// Bit per axis: nothing at all lies on the way to the next probe along it.
    open: u8,
    /// Bit per axis: the wall in `walls` is flat across the cell.
    flat: u8,
    /// Something around it moved: `walls` and `open` are to be looked at again.
    rays_stale: bool,
    updates: u8,
    state: State,
}

/// One grid. Texture layout: x fastest, z slowest.
pub struct Cascade {
    spacing: f32,
    /// Place of the first probe, in spacings.
    corner: [i32; 3],
    probes: Vec<Probe>,
    /// Probes that need an update.
    pending: usize,
    /// Probes that could use a better average.
    refining: usize,
    /// What rays read of it has changed since `take_changes`.
    changed: bool,
    cursor: usize,
    done: u8,
    refined: u8,
}

fn index(i: usize, j: usize, k: usize) -> usize {
    (k * COUNTS[1] + j) * COUNTS[0] + i
}

fn coords(at: usize) -> [usize; 3] {
    [at % COUNTS[0], (at / COUNTS[0]) % COUNTS[1], at / (COUNTS[0] * COUNTS[1])]
}

impl Cascade {
    /// World position of the first probe.
    pub fn origin(&self) -> Vec3 {
        Vec3::new(self.corner[0] as f32, self.corner[1] as f32, self.corner[2] as f32) * self.spacing
    }
    pub fn spacing(&self) -> f32 {
        self.spacing
    }
    fn position(&self, at: usize) -> Vec3 {
        let [i, j, k] = coords(at);
        self.origin() + Vec3::new(i as f32, j as f32, k as f32) * self.spacing
    }
    fn contains(&self, p: Vec3) -> bool {
        let q = (p - self.origin()) * (1.0 / self.spacing);
        (0..3).all(|a| q[a] >= 0.0 && q[a] <= (COUNTS[a] - 1) as f32)
    }
    /// The nearest probe of `p`, which must be inside.
    fn nearest(&self, p: Vec3) -> &Probe {
        let q = (p - self.origin()) * (1.0 / self.spacing);
        let [i, j, k] = [0, 1, 2].map(|a| ((q[a] + 0.5) as usize).min(COUNTS[a] - 1));
        &self.probes[index(i, j, k)]
    }
    /// The light at `p`, between the probes around it (outside the grid: at its side).
    fn blended(&self, p: Vec3) -> [f32; 12] {
        let q = (p - self.origin()) * (1.0 / self.spacing);
        let (mut cell, mut frac) = ([0usize; 3], [0f32; 3]);
        for a in 0..3 {
            let v = q[a].clamp(0.0, (COUNTS[a] - 1) as f32);
            cell[a] = (v as usize).min(COUNTS[a] - 2);
            frac[a] = v - cell[a] as f32;
        }
        let mut out = [0.0; 12];
        for corner in 0..8 {
            let pick = |a: usize| (corner >> a) & 1;
            let weight = (0..3).fold(1.0, |w, a| w * if pick(a) == 1 { frac[a] } else { 1.0 - frac[a] });
            let probe = &self.probes[index(cell[0] + pick(0), cell[1] + pick(1), cell[2] + pick(2))];
            for (o, v) in out.iter_mut().zip(&probe.light) {
                *o += v * weight;
            }
        }
        out
    }
    /// A probe with this many updates needs no more.
    fn leave(&mut self, updates: u8) {
        if updates < self.done {
            self.pending -= 1;
        } else {
            self.refining -= 1;
        }
    }
    fn recount(&mut self) {
        let (done, refined) = (self.done, self.refined);
        self.pending = self.probes.iter().filter(|p| p.updates < done).count();
        self.refining = self.probes.iter().filter(|p| p.updates >= done && p.updates < refined).count();
        self.cursor = 0;
    }
    /// Sets the probes around `b` back.
    fn renew(&mut self, b: &Aabb) {
        let margin = RENEW_AROUND * self.spacing;
        let origin = self.origin();
        let span = |a: usize| {
            let lo = ((b.min[a] - margin - origin[a]) / self.spacing).floor().max(0.0) as usize;
            let hi = ((b.max[a] + margin - origin[a]) / self.spacing).ceil().max(0.0) as usize;
            lo..=hi.min(COUNTS[a] - 1)
        };
        let (xs, ys, zs) = (span(0), span(1), span(2));
        for k in zs {
            for j in ys.clone() {
                for i in xs.clone() {
                    let p = &mut self.probes[index(i, j, k)];
                    // Light that is there stays until better is found: anything else shows as a dark blot around
                    // whatever moves.
                    p.state = if p.state == State::Lit { State::Lit } else { State::New };
                    p.rays_stale = true;
                    p.updates = p.updates.min(RENEWED);
                }
            }
        }
    }
}

fn coefficient_of(sky: &SkyImage) -> [f32; 12] {
    let a = sky.ambient;
    [a[0][0], a[0][1], a[0][2], a[0][3], a[1][0], a[1][1], a[1][2], a[1][3], a[2][0], a[2][1], a[2][2], a[2][3]]
}

fn light_towards(c: &[f32; 12], n: Vec3) -> Rgb {
    [0, 4, 8].map(|o| (c[o] + c[o + 1] * n.x + c[o + 2] * n.y + c[o + 3] * n.z).max(0.0))
}

/// See the module's description.
pub struct RealtimeGi {
    cascades: Vec<Cascade>,
    /// Probes of a grid from its centre outwards.
    order: Vec<u32>,
    world: World,
    objects: Vec<RtObject>,
    lights: Vec<RtLight>,
    sky: Arc<SkyImage>,
    round: usize,
    /// Buffers of `texels`.
    smoothed: Vec<[f32; 12]>,
    line: Vec<[f32; 12]>,
    trees: FastMap<usize, Arc<MeshTree>>,
    /// Average of a texture, by address (with the texture, so that the address stays its own).
    averages: FastMap<usize, (Arc<Texture>, Rgb)>,
}

impl RealtimeGi {
    pub fn new(camera: Vec3, sky: Arc<SkyImage>) -> RealtimeGi {
        let open = coefficient_of(&sky);
        let cascades = (0..CASCADES)
            .map(|c| {
                let probe = Probe {
                    light: open,
                    walls: [NO_WALL; 3],
                    open: 0,
                    flat: 0,
                    rays_stale: true,
                    updates: 0,
                    state: State::New,
                };
                Cascade {
                    spacing: SPACINGS[c],
                    corner: corner_around(camera, SPACINGS[c]),
                    probes: vec![probe; PROBES],
                    pending: PROBES,
                    refining: 0,
                    changed: true,
                    cursor: 0,
                    done: UPDATES[c],
                    refined: REFINED[c],
                }
            })
            .collect();
        let middle = COUNTS.map(|n| (n as f32 - 1.0) * 0.5);
        let mut order: Vec<u32> = (0..PROBES as u32).collect();
        order.sort_by_key(|&at| {
            let [i, j, k] = coords(at as usize);
            let d = Vec3::new(i as f32 - middle[0], j as f32 - middle[1], k as f32 - middle[2]);
            (d.dot(d) * 4.0) as u32
        });
        RealtimeGi {
            cascades,
            order,
            world: World::default(),
            objects: Vec::new(),
            lights: Vec::new(),
            sky,
            round: 0,
            smoothed: Vec::new(),
            line: Vec::new(),
            trees: FastMap::default(),
            averages: FastMap::default(),
        }
    }

    pub fn cascade(&self, k: usize) -> &Cascade {
        &self.cascades[k]
    }

    /// Nothing is left to trace.
    pub fn converged(&self) -> bool {
        self.cascades.iter().all(|c| c.pending == 0 && c.refining == 0)
    }

    /// All the light is there: what is left only makes it smoother.
    pub fn settled(&self) -> bool {
        self.cascades.iter().all(|c| c.pending == 0)
    }

    fn renew_all(&mut self) {
        for c in &mut self.cascades {
            for p in &mut c.probes {
                p.updates = p.updates.min(RENEWED);
            }
            c.recount();
            c.changed = true;
        }
    }

    pub fn set_lights(&mut self, lights: Vec<RtLight>) {
        if self.lights != lights {
            self.lights = lights;
            self.renew_all();
        }
    }

    pub fn set_sky(&mut self, sky: Arc<SkyImage>) {
        if !Arc::ptr_eq(&self.sky, &sky) {
            self.sky = sky;
            self.renew_all();
        }
    }

    /// Whether a grid has to move for a camera at `camera`.
    pub fn camera_left(&self, camera: Vec3) -> bool {
        self.cascades.iter().any(|c| left_centre(c.corner, camera, c.spacing))
    }

    /// Moves the grids along with the camera, coarse ones first: new probes start from what the next grid says.
    pub fn set_camera(&mut self, camera: Vec3) {
        for k in (0..CASCADES).rev() {
            let (fine, coarse) = self.cascades.split_at_mut(k + 1);
            let c = &mut fine[k];
            if !left_centre(c.corner, camera, c.spacing) {
                continue;
            }
            let corner = corner_around(camera, c.spacing);
            let delta = [0, 1, 2].map(|a| corner[a] - c.corner[a]);
            let mut moved = c.probes.clone();
            let open = coefficient_of(&self.sky);
            let origin = Vec3::new(corner[0] as f32, corner[1] as f32, corner[2] as f32) * c.spacing;
            for (at, p) in moved.iter_mut().enumerate() {
                let [i, j, l] = coords(at);
                let from = [i as i32 + delta[0], j as i32 + delta[1], l as i32 + delta[2]];
                *p = if (0..3).all(|a| from[a] >= 0 && from[a] < COUNTS[a] as i32) {
                    c.probes[index(from[0] as usize, from[1] as usize, from[2] as usize)]
                } else {
                    let place = origin + Vec3::new(i as f32, j as f32, l as f32) * c.spacing;
                    let light = coarse.first().map_or(open, |g| g.blended(place));
                    Probe {
                        light,
                        walls: [NO_WALL; 3],
                        open: 0,
                        flat: 0,
                        rays_stale: true,
                        updates: 0,
                        state: State::New,
                    }
                };
            }
            c.probes = moved;
            c.corner = corner;
            c.changed = true;
            c.recount();
        }
    }

    /// Takes over the objects of the scene: probes around what changed start over. False when nothing did.
    pub fn set_objects(&mut self, objects: Vec<RtObject>) -> bool {
        let before: FastMap<u64, &RtObject> = self.objects.iter().map(|o| (o.id, o)).collect();
        let mut changed: Vec<Aabb> = Vec::new();
        let mut kept = 0;
        for o in &objects {
            match before.get(&o.id) {
                Some(b) if b.same(o) => kept += 1,
                Some(b) => {
                    kept += 1;
                    changed.push(b.bounds());
                    changed.push(o.bounds());
                }
                None => changed.push(o.bounds()),
            }
        }
        if changed.is_empty() && kept == self.objects.len() {
            return false;
        }
        if kept != self.objects.len() {
            let ids: FastMap<u64, ()> = objects.iter().map(|o| (o.id, ())).collect();
            changed.extend(self.objects.iter().filter(|o| !ids.contains_key(&o.id)).map(RtObject::bounds));
        }
        drop(before);
        self.objects = objects;
        self.place_objects();
        for c in &mut self.cascades {
            for b in changed.iter().filter(|b| b.is_valid()) {
                c.renew(b);
            }
            c.recount();
        }
        true
    }

    fn average(&mut self, t: &Option<Arc<Texture>>) -> Rgb {
        let Some(t) = t else { return [1.0; 3] };
        self.averages.entry(Arc::as_ptr(t) as usize).or_insert_with(|| (t.clone(), average(t))).1
    }

    fn place_objects(&mut self) {
        let objects = std::mem::take(&mut self.objects);
        let mut placed = Vec::with_capacity(objects.len());
        let mut used = FastMap::default();
        for o in &objects {
            if o.mesh.indices.len() / 3 > MAX_TRIANGLES || o.mesh.indices.is_empty() {
                continue;
            }
            let key = Arc::as_ptr(&o.mesh) as usize;
            let tree = self.trees.entry(key).or_insert_with(|| Arc::new(MeshTree::new(o.mesh.clone()))).clone();
            used.insert(key, ());
            let bounds = tree.bvh.bounds().transformed(&o.world);
            let surface = match &o.material {
                Some(m) => {
                    let (a, e) = (self.average(&o.albedo_map), self.average(&o.emission_map));
                    Surface::of(m, o.tint, a, e)
                }
                None => Surface { albedo: [0.8; 3], emission: [0.0; 3], double_sided: false },
            };
            let inverse = o.world.inverse();
            let w = &o.world.m;
            let det = Vec3::new(w[0][0], w[0][1], w[0][2])
                .dot(Vec3::new(w[1][0], w[1][1], w[1][2]).cross(Vec3::new(w[2][0], w[2][1], w[2][2])));
            placed.push(Placed { tree, inverse, normals: inverse.transposed(), mirrored: det < 0.0, surface, bounds });
        }
        self.trees.retain(|k, _| used.contains_key(k));
        self.objects = objects;
        self.world = World::new(placed);
    }

    /// Up to `budget` probes get an update; how many did. 0: nothing is left to trace.
    pub fn step(&mut self, budget: usize) -> usize {
        let mut done = 0;
        let mut idle = 0;
        while done < budget && idle < ROUNDS.len() {
            let k = ROUNDS[self.round];
            self.round = (self.round + 1) % ROUNDS.len();
            let c = &self.cascades[k];
            let open = if self.settled() { c.refining > 0 } else { c.pending > 0 };
            if !open {
                idle += 1;
                continue;
            }
            idle = 0;
            self.update_next(k);
            done += 1;
        }
        done
    }

    fn update_next(&mut self, k: usize) {
        let c = &mut self.cascades[k];
        let goal = if c.pending > 0 { c.done } else { c.refined };
        let at = loop {
            let at = self.order[c.cursor] as usize;
            c.cursor = (c.cursor + 1) % PROBES;
            if c.probes[at].updates < goal {
                break at;
            }
        };
        let (place, done, refined, updates) = (c.position(at), c.done, c.refined, c.probes[at].updates);
        if c.probes[at].state == State::New && !self.world.near(place, NEAR * c.spacing) {
            let p = &mut c.probes[at];
            p.state = State::Empty;
            p.updates = refined;
            c.leave(updates);
            c.changed = true;
            return;
        }
        let (new, backs) = self.trace(place, updates);
        let spacing = self.cascades[k].spacing;
        let walls = self.cascades[k].probes[at].rays_stale.then(|| self.cell_walls_at(place, spacing));
        let c = &mut self.cascades[k];
        let p = &mut c.probes[at];
        c.changed = true;
        if let Some((w, open, flat)) = walls {
            p.walls = w;
            p.open = open;
            p.flat = flat;
            p.rays_stale = false;
        }
        if backs >= BACK_LIMIT {
            p.light = [0.0; 12];
            p.state = State::Inside;
            p.updates = refined;
            c.leave(updates);
            return;
        }
        let average = 1.0 / (updates as f32 + 1.0);
        let share = match p.state {
            State::Lit if updates < done => average.max(MIN_SHARE),
            State::Lit => average,
            _ => 1.0,
        };
        for (old, v) in p.light.iter_mut().zip(new) {
            *old += (v - *old) * share;
        }
        p.state = State::Lit;
        p.updates += 1;
        if p.updates == done {
            c.pending -= 1;
            c.refining += 1;
        } else if p.updates == refined {
            c.refining -= 1;
        }
    }

    /// The light at `from` from the rays that tell something (see `BACK_LIMIT`), and how many hit a back.
    fn trace(&self, from: Vec3, update: u8) -> ([f32; 12], u32) {
        // All the probes of an update shoot the same directions: what the rays miss is then alike in neighbours, where
        // errors of their own would show as blotches on walls. Between updates the directions spread evenly.
        let (shift, spin) = ((update as f32 * 0.754_877_7).fract(), (update as f32 * 0.569_840_3).fract());
        let mut mean = [0.0f32; 3];
        let mut along = [[0.0f32; 3]; 3];
        let mut towards = [0.0f32; 3];
        let mut backs = 0;
        for i in 0..RAYS {
            // A spiral over the sphere, turned at random per update.
            let u = (i as f32 + shift) / RAYS as f32;
            let v = (i as f32 * 0.618_034 + spin).fract();
            let d = sphere(u, v);
            let light = match self.world.closest(from, d) {
                None => self.sky.sample(d),
                Some(h) if h.back => {
                    backs += 1;
                    continue;
                }
                Some(h) => self.shade(&h),
            };
            for c in 0..3 {
                mean[c] += light[c];
                for a in 0..3 {
                    along[c][a] += light[c] * d[a];
                }
            }
            for a in 0..3 {
                towards[a] += d[a];
            }
        }
        let seen = (RAYS - backs).max(1) as f32;
        let mut out = [0.0; 12];
        for c in 0..3 {
            let m = mean[c] / seen;
            out[c * 4] = m;
            // Mean(L) + 2 mean(L dir) . n, with the rays that told nothing as bright as the others on average.
            for a in 0..3 {
                out[c * 4 + 1 + a] = 2.0 * (along[c][a] - m * towards[a]) / RAYS as f32;
            }
        }
        (out, backs)
    }

    /// See `Probe::walls`, `Probe::open` and `Probe::flat`. The rays go through the inside of the cell: along its edges they would slide
    /// over floors that have just the height of a row of probes, as things in round numbers do.
    fn cell_walls_at(&self, corner: Vec3, spacing: f32) -> ([f32; 3], u8, u8) {
        let (mut open, mut flat) = (0, 0);
        let walls = [0, 1, 2].map(|axis| {
            let mut dir = Vec3::ZERO;
            dir[axis] = 1.0;
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let start = |a: f32, b: f32| {
                let mut from = corner;
                from[u] += a * spacing;
                from[v] += b * spacing;
                from
            };
            let (mut sum, mut hits, mut solid) = (0.0, 0, 0);
            let (mut nearest, mut farthest) = (f32::MAX, 0.0f32);
            for (a, b) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let from = start(a, b);
                if let Some(t) = self.world.distance(from, dir, spacing) {
                    sum += t / spacing;
                    hits += 1;
                    (nearest, farthest) = (nearest.min(t), farthest.max(t));
                } else if self.world.closest(from, dir).is_some_and(|h| h.back) {
                    // In another wall, which this one meets in a corner.
                    solid += 1;
                }
            }
            // Past the next probe and from before this one, for what ends right at a probe.
            let reach = spacing * (1.0 + 2.0 * OPEN_MARGIN);
            let back = dir * (spacing * OPEN_MARGIN);
            let free = [(0.0, 0.0), (0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)]
                .iter()
                .all(|&(a, b)| self.world.distance(start(a, b) - back, dir, reach).is_none());
            if free {
                open |= 1 << axis;
            }
            if farthest - nearest < FLAT_WITHIN * spacing {
                flat |= 1 << axis;
            }
            let at = sum / hits.max(1) as f32;
            if hits > 0 && hits + solid >= WALL_RAYS && at > WALL_MARGIN && at < 1.0 - WALL_MARGIN {
                at
            } else {
                NO_WALL
            }
        });
        (walls, open, flat)
    }

    /// What a surface sends back along a ray.
    fn shade(&self, h: &SceneHit) -> Rgb {
        let s = &h.surface;
        if s.albedo == [0.0; 3] {
            return s.emission;
        }
        let mut light = self.bounced(h.point, h.normal);
        for l in &self.lights {
            let c = self.light_at(l, h.point, h.normal);
            (0..3).for_each(|i| light[i] += c[i]);
        }
        [0, 1, 2].map(|i| s.emission[i] + s.albedo[i] * light[i])
    }

    /// What the grids hold at a surface, a spacing off it as the shaders read them: probes right at a wall may well be
    /// in it or behind it.
    fn bounced(&self, p: Vec3, n: Vec3) -> Rgb {
        for c in &self.cascades {
            let off = p + n * c.spacing;
            if c.contains(off) {
                // Probes not traced yet would only bring the sky in everywhere.
                let probe = c.nearest(off);
                return if probe.state == State::New { [0.0; 3] } else { light_towards(&probe.light, n) };
            }
        }
        self.sky.ambient_at(n)
    }

    fn light_at(&self, l: &RtLight, p: Vec3, n: Vec3) -> Rgb {
        let (to, dist, att) = if l.kind == 0 {
            (-l.direction, f32::MAX, 1.0)
        } else {
            let d = l.position - p;
            let dist = d.length();
            let to = d * (1.0 / dist.max(1e-4));
            let mut att = (1.0 - dist / l.range.max(1e-3)).clamp(0.0, 1.0);
            att *= att;
            if l.kind == 2 {
                let t = (((-to).dot(l.direction) - l.cos_half) / 0.08).clamp(0.0, 1.0);
                att *= t * t * (3.0 - 2.0 * t);
            }
            (to, dist, att)
        };
        let ndl = n.dot(to);
        if ndl <= 0.0 || att <= 0.0 {
            return [0.0; 3];
        }
        if l.shadows && self.world.occluded(p + n * EPS, to, dist - 2.0 * EPS) {
            return [0.0; 3];
        }
        l.color.map(|c| c * att * ndl)
    }

    /// The light for a surface facing `n` at `p`, as the shaders read it (the finest grid there).
    pub fn light(&self, p: Vec3, n: Vec3) -> Rgb {
        match self.cascades.iter().find(|c| c.contains(p)) {
            Some(c) => light_towards(&c.blended(p), n),
            None => self.sky.ambient_at(n),
        }
    }

    /// Fills in the probes that hold what others say, coarse grids first; the grids to hand over.
    pub fn take_changes(&mut self) -> [bool; CASCADES] {
        let mut changes = [false; CASCADES];
        let open = coefficient_of(&self.sky);
        for k in (0..CASCADES).rev() {
            let coarser_changed = k + 1 < CASCADES && changes[k + 1];
            let (fine, coarse) = self.cascades.split_at_mut(k + 1);
            let c = &mut fine[k];
            if !c.changed && !coarser_changed {
                continue;
            }
            for at in 0..PROBES {
                match c.probes[at].state {
                    State::Empty => {
                        let place = c.position(at);
                        c.probes[at].light = coarse.first().map_or(open, |g| g.blended(place));
                    }
                    State::Inside => {
                        if let Some(light) = darkest_neighbour(c, at) {
                            c.probes[at].light = light;
                        }
                    }
                    _ => {}
                }
            }
            c.changed = false;
            changes[k] = true;
        }
        changes
    }

    /// Per cell of grid `k` (named after its first probe) as Rgba16Float rows, right after `texels`: where a wall crosses
    /// it along each axis, in 0..1, 2 for none; and how much that counts. The shaders read a pixel's light from its side
    /// of it only, as far as it counts.
    pub fn cell_walls(&self, k: usize, out: &mut Vec<u8>) {
        out.clear();
        out.reserve(PROBES * 8);
        let luma = |at: usize| {
            let l = &self.smoothed[at];
            0.2126 * l[0] + 0.7152 * l[4] + 0.0722 * l[8]
        };
        for (at, p) in self.cascades[k].probes.iter().enumerate() {
            let [i, j, l] = coords(at);
            let mut strength = 0.0f32;
            if i + 1 < COUNTS[0] && j + 1 < COUNTS[1] && l + 1 < COUNTS[2] {
                for axis in (0..3).filter(|&a| p.walls[a] < NO_WALL) {
                    let (mut low, mut high) = (0.0, 0.0);
                    for corner in 0..8usize {
                        let c = index(i + (corner & 1), j + ((corner >> 1) & 1), l + ((corner >> 2) & 1));
                        if (corner >> axis) & 1 == 0 { low += luma(c) } else { high += luma(c) }
                    }
                    let ratio = (f32::max(low, high) + 1e-3) / (f32::min(low, high) + 1e-3);
                    let [from, to] = if p.flat & (1 << axis) != 0 { FLAT_WALL_RATIO } else { WALL_RATIO };
                    let t = ((ratio - from) / (to - from)).clamp(0.0, 1.0);
                    strength = strength.max(t * t * (3.0 - 2.0 * t));
                }
            }
            for v in [p.walls[0], p.walls[1], p.walls[2], strength] {
                out.extend_from_slice(&f16_bits(v).to_le_bytes());
            }
        }
    }

    /// Grid `k` as rows of three Rgba16Float 3D textures: red, green, blue. What shaders get is smoothed over the probes
    /// around, which takes out what is left of the error of the rays; rays keep reading what the probes found.
    pub fn texels(&mut self, k: usize, out: &mut [Vec<u8>; 3]) {
        let c = &self.cascades[k];
        let mut light = std::mem::take(&mut self.smoothed);
        light.clear();
        light.extend(c.probes.iter().map(|p| p.light));
        for axis in 0..3 {
            smooth_along(c, axis, &mut light, &mut self.line);
        }
        for (ch, bytes) in out.iter_mut().enumerate() {
            bytes.clear();
            bytes.reserve(PROBES * 8);
            for l in &light {
                for v in &l[ch * 4..ch * 4 + 4] {
                    bytes.extend_from_slice(&f16_bits(*v).to_le_bytes());
                }
            }
        }
        self.smoothed = light;
    }
}

/// One pass of a 1 2 1 filter over the rows of grid `c` along `axis`, for traced probes and with those nothing separates
/// them from. Others are left as they are: they follow from traced ones, and may be as dark as a wall's inside.
fn smooth_along(c: &Cascade, axis: usize, light: &mut [[f32; 12]], line: &mut Vec<[f32; 12]>) {
    let stride = [1, COUNTS[0], COUNTS[0] * COUNTS[1]][axis];
    let n = COUNTS[axis];
    for start in 0..PROBES {
        if coords(start)[axis] != 0 {
            continue;
        }
        line.clear();
        line.extend((0..n).map(|i| light[start + i * stride]));
        let lit = |i: usize| c.probes[start + i * stride].state == State::Lit;
        let open = |i: usize| c.probes[start + i * stride].open & (1 << axis) != 0;
        for i in (0..n).filter(|&i| lit(i)) {
            let mut sum = line[i].map(|v| v * 2.0);
            let mut total = 2.0;
            let mut add = |other: &[f32; 12]| {
                sum.iter_mut().zip(other).for_each(|(s, o)| *s += o);
                total += 1.0;
            };
            if i > 0 && lit(i - 1) && open(i - 1) {
                add(&line[i - 1]);
            }
            if i + 1 < n && lit(i + 1) && open(i) {
                add(&line[i + 1]);
            }
            light[start + i * stride] = sum.map(|v| v / total);
        }
    }
}

/// The darkest of the traced probes next to probe `at`: such a probe sits in a wall, and a room should not get light from
/// the other side of it.
fn darkest_neighbour(c: &Cascade, at: usize) -> Option<[f32; 12]> {
    let [i, j, k] = coords(at);
    let mut best: Option<(f32, [f32; 12])> = None;
    for z in k.saturating_sub(1)..=(k + 1).min(COUNTS[2] - 1) {
        for y in j.saturating_sub(1)..=(j + 1).min(COUNTS[1] - 1) {
            for x in i.saturating_sub(1)..=(i + 1).min(COUNTS[0] - 1) {
                let p = &c.probes[index(x, y, z)];
                let luma = p.light[0] + p.light[4] + p.light[8];
                if p.state == State::Lit && best.is_none_or(|b| luma < b.0) {
                    best = Some((luma, p.light));
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// The first probe of a grid centred on `camera`.
fn corner_around(camera: Vec3, spacing: f32) -> [i32; 3] {
    [0, 1, 2].map(|a| (camera[a] / spacing).round() as i32 - COUNTS[a] as i32 / 2)
}

fn left_centre(corner: [i32; 3], camera: Vec3, spacing: f32) -> bool {
    (0..3).any(|a| (camera[a] / spacing - (corner[a] + COUNTS[a] as i32 / 2) as f32).abs() > SLACK)
}
