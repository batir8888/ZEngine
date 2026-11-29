//! Light probes kept up to date while the game runs, on the CPU: three nested grids around the camera, with the light
//! as a linear function of the normal per probe, as baked probes have it. No step of it depends on the frame: a thread
//! traces a few probes at a time and hands whole grids to the renderer (once `zengine_render`'s `dynamic_gi`, now the
//! renderer traces its probes on the GPU and calls none of this), the shaders only read them, so a frame pays the same
//! for any scene and for any number of objects.
//!
//! A ray from a probe that leaves the scene brings the sky. One that meets a surface brings what the surface emits and
//! reflects: the lights there (with shadow rays) and what the grids hold there already, so that light bounces further
//! with every round. Rigid meshes get a ray tree each, shared by all their instances, under a tree of the objects, and
//! rays read the colours and the holes of their textures from tiles; skinned meshes and transparent surfaces are not in it.
//!
//! What gets traced is a matter of what changed. Around something that moved probes start over; something large also has
//! the `Lit` probes of a wide area looked at once, with the rays of their last update, and those whose light is not what it
//! was pass it on to their neighbours. That is how light finds its way through a door without tracing a house per frame.

use std::sync::Arc;

use zengine_assets::{Material, Mesh, Texture};
use zengine_core::{FastMap, log_warn};
use zengine_math::{Aabb, Color, Mat4, Vec2, Vec3, f16_bits};

use crate::bvh::{Bvh, Hit, Triangle, slab};
use crate::scene::{Rgb, Surface};
use crate::sky::SkyImage;
use crate::tile::Tile;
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
/// What changed farther away than that shows only through a sweep: every lit probe around it is traced once more, and
/// those that have changed start over. This far around an object, in its radiuses; closer, it is a good share of a
/// probe's rays.
const SWEEP_AROUND: f32 = 10.0;
/// An object sets off a sweep once its box overlaps the one of its last sweep by no more than this: a door turning around
/// its hinge has hardly moved its centre.
const MOVED_OVERLAP: f32 = 0.7;
/// More places to sweep at once than this become one.
const SWEEP_PLACES: usize = 8;
/// A probe that was set back has changed when its light differs by this share...
const CHANGED: f32 = 0.25;
/// ...and a swept probe when what the same rays find differs by this one: nothing but a change can make them differ.
const SWEEP_CHANGED: f32 = 0.1;
/// Either of whatever is more, its old light, its new light or this share of the sky: what is far below that does not show.
const CHANGED_FLOOR: f32 = 0.02;
/// The share of a swept probe's new light when it follows a light that changes.
const SWEEP_SHARE: f32 = 0.5;
/// Probes taken at a time per thread when several trace: starting threads must not count next to the work.
const THREAD_BATCH: usize = 128;
/// Probes behind the camera wait as if they were this many times as far (in squares of distance).
const BEHIND: f32 = 3.0;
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
        self.world == o.world && !self.looks_different(o)
    }
    /// Other than where it is.
    fn looks_different(&self, o: &RtObject) -> bool {
        !Arc::ptr_eq(&self.mesh, &o.mesh)
            || self.tint != o.tint
            || match (&self.material, &o.material) {
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                (None, None) => false,
                _ => true,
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
    pub cos_inner: f32,
    /// By the inverse square of the distance (`SceneSettings::light_falloff`).
    pub inverse_square: bool,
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
    /// With the averages of the maps; what a hit gets where `maps` has nothing better.
    surface: Surface,
    bounds: Aabb,
    /// None: all of one colour.
    maps: Option<Box<Maps>>,
}

/// The textures of what rays hit.
struct Maps {
    /// The surface with its maps out of the picture: what their texels are multiplied with.
    plain: Surface,
    albedo: Option<Arc<Tile>>,
    emission: Option<Arc<Tile>>,
    tiling: Vec2,
    /// Alpha tested: its colour's alpha and the threshold.
    cutout: Option<(f32, f32)>,
}

impl Placed {
    /// The texture coordinates of a point of triangle `tri`.
    fn uv(&self, tiling: Vec2, tri: u32, u: f32, v: f32) -> Vec2 {
        let (m, at) = (&self.tree.mesh, tri as usize * 3);
        let [a, b, c] = [0, 1, 2].map(|k| m.vertices[m.indices[at + k] as usize].uv);
        let w = 1.0 - u - v;
        Vec2::new((a.x * w + b.x * u + c.x * v) * tiling.x, (a.y * w + b.y * u + c.y * v) * tiling.y)
    }

    /// Whether a point of triangle `tri` is there for rays: an alpha tested surface has holes.
    fn solid(&self, tri: u32, u: f32, v: f32) -> bool {
        let Some(maps) = &self.maps else { return true };
        let (Some((alpha, cutoff)), Some(albedo)) = (maps.cutout, &maps.albedo) else { return true };
        let at = self.uv(maps.tiling, tri, u, v);
        albedo.at(at.x, at.y)[3] * alpha >= cutoff
    }

    fn cutout(&self) -> bool {
        self.maps.as_ref().is_some_and(|m| m.cutout.is_some())
    }

    /// What is at a point of triangle `tri`.
    fn surface_at(&self, tri: u32, u: f32, v: f32) -> Surface {
        let Some(maps) = &self.maps else { return self.surface };
        let at = self.uv(maps.tiling, tri, u, v);
        let mut s = maps.plain;
        if let Some(t) = &maps.albedo {
            let texel = t.at(at.x, at.y);
            s.albedo = [0, 1, 2].map(|k| s.albedo[k] * texel[k]);
        }
        if let Some(t) = &maps.emission {
            let texel = t.at(at.x, at.y);
            s.emission = [0, 1, 2].map(|k| s.emission[k] * texel[k]);
        }
        s
    }

    fn closest(&self, o: Vec3, d: Vec3, max_t: f32) -> Option<Hit> {
        let (o, d) = (self.inverse.transform_point(o), self.inverse.transform_dir(d));
        if self.cutout() {
            self.tree.bvh.closest_where(o, d, max_t, |tri, u, v| self.solid(tri, u, v))
        } else {
            self.tree.bvh.closest(o, d, max_t)
        }
    }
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
    /// On something with holes.
    cutout: bool,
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

    /// How far along `d` the nearest surface is, up to `max_t`, of those that can make a wall: light gets through a fence
    /// even where a ray does not.
    fn distance(&self, o: Vec3, d: Vec3, max_t: f32) -> Option<f32> {
        let mut best = None;
        self.walk(o, d, max_t, |p, _, max_t| {
            if p.cutout() {
                return Some(max_t);
            }
            let hit = p.closest(o, d, max_t);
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
            match p.closest(o, d, max_t) {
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
        // Leaves and fences are seen from both sides, whichever way their cards face.
        let cutout = p.cutout();
        let back = !p.surface.double_sided && !cutout && inwards != p.mirrored;
        let at = h.tri as usize * 3;
        let m = &p.tree.mesh;
        let n: [Vec3; 3] = [0, 1, 2].map(|k| m.vertices[m.indices[at + k] as usize].normal);
        let smooth = n[0] * (1.0 - h.u - h.v) + n[1] * h.u + n[2] * h.v;
        let local = if smooth.length() > 0.1 { smooth } else { geo };
        let mut normal = p.normals.transform_dir(local).normalize();
        if normal.dot(d) > 0.0 {
            normal = -normal;
        }
        let surface = p.surface_at(h.tri, h.u, h.v);
        Some(SceneHit { point: o + d * h.t, normal, surface, back, cutout })
    }

    fn occluded(&self, o: Vec3, d: Vec3, max_t: f32) -> bool {
        let mut hit = false;
        self.walk(o, d, max_t, |p, _, max_t| {
            let (local, along) = (p.inverse.transform_point(o), p.inverse.transform_dir(d));
            let blocked = if p.cutout() {
                p.tree.bvh.occluded_where(local, along, max_t, |tri, u, v| p.solid(tri, u, v))
            } else {
                p.tree.bvh.occluded(local, along, max_t)
            };
            if blocked {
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

/// What a probe is to be traced once more for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sweep {
    No,
    /// Something moved: it starts over if its light has changed.
    Object,
    /// A light changed a little: its new light goes in.
    Light,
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
    sweep: Sweep,
    /// Its light when something set it back (below 0: nothing has): once it has found its new light, the probes next to
    /// it have to look too if that has changed.
    before: f32,
    /// What the rays of update `Cascade::done - 1` found (below 0: not known). Directions depend on the number of an update
    /// only, so a sweep tracing them again tells a change from noise, which it could not by the average.
    found: f32,
    /// In a batch that is being traced.
    taken: bool,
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
    /// Probes to be swept, and how many of these for a light.
    sweeping: usize,
    sweeping_light: usize,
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
    /// Gives probe `at` a number of updates, with the counts that follow from it.
    fn set_updates(&mut self, at: usize, updates: u8) {
        let old = self.probes[at].updates;
        if old < self.done {
            self.pending -= 1;
        } else if old < self.refined {
            self.refining -= 1;
        }
        if updates < self.done {
            self.pending += 1;
        } else if updates < self.refined {
            self.refining += 1;
        }
        self.probes[at].updates = updates;
    }
    fn set_sweep(&mut self, at: usize, sweep: Sweep) {
        match self.probes[at].sweep {
            Sweep::No => {}
            Sweep::Object => self.sweeping -= 1,
            Sweep::Light => {
                self.sweeping -= 1;
                self.sweeping_light -= 1;
            }
        }
        match sweep {
            Sweep::No => {}
            Sweep::Object => self.sweeping += 1,
            Sweep::Light => {
                self.sweeping += 1;
                self.sweeping_light += 1;
            }
        }
        self.probes[at].sweep = sweep;
    }
    fn recount(&mut self) {
        let (done, refined) = (self.done, self.refined);
        self.pending = self.probes.iter().filter(|p| p.updates < done).count();
        self.refining = self.probes.iter().filter(|p| p.updates >= done && p.updates < refined).count();
        self.sweeping = self.probes.iter().filter(|p| p.sweep != Sweep::No).count();
        self.sweeping_light = self.probes.iter().filter(|p| p.sweep == Sweep::Light).count();
        self.cursor = 0;
    }
    /// The probes in `b` and `margin` around it (the grid is all of it without `b`), by their numbers along each axis.
    fn span(&self, b: Option<&Aabb>, margin: f32) -> [std::ops::RangeInclusive<usize>; 3] {
        let origin = self.origin();
        [0, 1, 2].map(|a| match b {
            Some(b) => {
                let lo = ((b.min[a] - margin - origin[a]) / self.spacing).floor().max(0.0) as usize;
                let hi = ((b.max[a] + margin - origin[a]) / self.spacing).ceil().max(0.0) as usize;
                lo..=hi.min(COUNTS[a] - 1)
            }
            None => 0..=COUNTS[a] - 1,
        })
    }
    /// Sets the probes around `b` back, where something has moved.
    fn renew(&mut self, b: &Aabb) {
        let [xs, ys, zs] = self.span(Some(b), RENEW_AROUND * self.spacing);
        for k in zs {
            for j in ys.clone() {
                for i in xs.clone() {
                    let at = index(i, j, k);
                    let p = &mut self.probes[at];
                    // Light that is there stays until better is found: anything else shows as a dark blot around
                    // whatever moves.
                    p.state = if p.state == State::Lit { State::Lit } else { State::New };
                    p.rays_stale = true;
                    if p.state == State::Lit && p.before < 0.0 {
                        p.before = luma_of(&p.light);
                    }
                    p.updates = p.updates.min(RENEWED);
                    if p.state != State::Lit {
                        p.sweep = Sweep::No;
                    }
                }
            }
        }
    }
    /// Sets the lit probes in `b` and `margin` around it back, where a light has changed much. Nothing has moved there and
    /// probes without light of their own stay as they are.
    fn renew_light(&mut self, b: Option<&Aabb>, margin: f32) {
        let [xs, ys, zs] = self.span(b, margin);
        for k in zs {
            for j in ys.clone() {
                for i in xs.clone() {
                    let at = index(i, j, k);
                    let p = &mut self.probes[at];
                    if p.state == State::Lit && p.updates > RENEWED {
                        if p.before < 0.0 {
                            p.before = luma_of(&p.light);
                        }
                        self.set_updates(at, RENEWED);
                    }
                }
            }
        }
    }
    /// Has the lit probes in `b` and `margin` around it swept, those that are not being set right anyway.
    fn sweep(&mut self, b: Option<&Aabb>, margin: f32, sweep: Sweep) {
        let [xs, ys, zs] = self.span(b, margin);
        for k in zs {
            for j in ys.clone() {
                for i in xs.clone() {
                    let at = index(i, j, k);
                    let p = &self.probes[at];
                    if p.state == State::Lit && p.updates >= self.done && p.sweep != Sweep::Light {
                        self.set_sweep(at, sweep);
                    }
                }
            }
        }
    }
    /// Has the probes that nothing separates from probe `at` looked at.
    fn sweep_next_to(&mut self, at: usize) {
        let [i, j, k] = coords(at);
        let c = [i, j, k];
        for axis in 0..3 {
            let stride = [1, COUNTS[0], COUNTS[0] * COUNTS[1]][axis];
            // The bit of a cell is about the way to the next probe along the axis.
            let forward = c[axis] + 1 < COUNTS[axis] && self.probes[at].open & (1 << axis) != 0;
            let back = c[axis] > 0 && self.probes[at - stride].open & (1 << axis) != 0;
            for (near, free) in [(at + stride, forward), (at.wrapping_sub(stride), back)] {
                if free {
                    let p = &self.probes[near];
                    if p.state == State::Lit && p.updates >= self.done && p.sweep == Sweep::No {
                        self.set_sweep(near, Sweep::Object);
                    }
                }
            }
        }
    }
    /// How many updates the probe nearest to `p` has had (`p` must be inside the grid).
    pub fn updates_at(&self, p: Vec3) -> u8 {
        self.nearest(p).updates
    }
}

fn luma_of(c: &[f32; 12]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[4] + 0.0722 * c[8]
}

/// How much a light has changed for what it brings.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LightChange {
    None,
    Small,
    Large,
}

/// Compares what counts for the kind of light. The thresholds come from what shows: a light that wavers by less cannot be
/// told apart in what the probes hold, and rays bring more noise than that.
fn light_change(a: &RtLight, b: &RtLight) -> LightChange {
    if a.kind != b.kind || a.shadows != b.shadows {
        return LightChange::Large;
    }
    let of = |v: f32, small: f32, large: f32| {
        if v > large {
            LightChange::Large
        } else if v > small {
            LightChange::Small
        } else {
            LightChange::None
        }
    };
    let most = (0..3).fold(1e-3f32, |m, i| m.max(a.color[i]).max(b.color[i]));
    let difference = (0..3).fold(0.0f32, |m, i| m.max((a.color[i] - b.color[i]).abs()));
    let mut change = of(difference / most, 0.02, 0.3);
    if a.kind != 1 {
        // Half a degree and ten, as one minus their cosines.
        change = change.max(of(1.0 - a.direction.dot(b.direction), 4e-5, 0.015));
    }
    if a.inverse_square != b.inverse_square {
        return LightChange::Large;
    }
    if a.kind != 0 {
        let range = a.range.max(b.range).max(1e-3);
        change = change.max(of((a.position - b.position).length() / range, 0.005, 0.25));
        change = change.max(of((a.range - b.range).abs() / range, 0.02, 0.25));
    }
    if a.kind == 2 {
        change = change.max(of((a.cos_half - b.cos_half).abs(), 0.002, 0.05));
        change = change.max(of((a.cos_inner - b.cos_inner).abs(), 0.002, 0.05));
    }
    change
}

/// How much of what two boxes hold they share.
fn overlap(a: &Aabb, b: &Aabb) -> f32 {
    if !(0..3).all(|i| a.min[i] <= b.max[i] && b.min[i] <= a.max[i]) {
        return 0.0;
    }
    let volume = |min: Vec3, max: Vec3| {
        let d = max - min;
        // Thin things count too: a flat box has no volume to share.
        (d.x + 1e-2) * (d.y + 1e-2) * (d.z + 1e-2)
    };
    let shared = volume(a.min.max(b.min), a.max.min(b.max));
    shared / (volume(a.min, a.max) + volume(b.min, b.max) - shared).max(1e-6)
}

/// What gets a probe traced.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    /// It has no light yet, or the wrong one.
    Pending,
    Sweep,
    /// Its light can only get smoother.
    Refine,
}

/// A probe to trace.
#[derive(Clone, Copy)]
struct Job {
    grid: usize,
    at: usize,
    tier: Tier,
    place: Vec3,
    spacing: f32,
    /// What the probe had when it was taken.
    updates: u8,
    /// Which update's rays to trace.
    rays: u8,
    /// Look at the cell's walls too.
    walls: bool,
}

/// What tracing a [`Job`] found.
struct Traced {
    light: [f32; 12],
    backs: u32,
    walls: Option<([f32; 3], u8, u8)>,
}

/// Where a sweep goes for an object that was in one box and is in another: the two together and how far around them.
fn sweep_of(was: &Aabb, now: &Aabb) -> (Aabb, f32) {
    let mut both = *was;
    both.encapsulate(now);
    let size = now.max - now.min;
    (both, size.length() * 0.5 * SWEEP_AROUND)
}

fn blend(light: &mut [f32; 12], new: &[f32; 12], share: f32) {
    for (old, v) in light.iter_mut().zip(new) {
        *old += (v - *old) * share;
    }
}

fn coefficient_of(sky: &SkyImage) -> [f32; 12] {
    let a = sky.ambient;
    [a[0][0], a[0][1], a[0][2], a[0][3], a[1][0], a[1][1], a[1][2], a[1][3], a[2][0], a[2][1], a[2][2], a[2][3]]
}

fn light_towards(c: &[f32; 12], n: Vec3) -> Rgb {
    [0, 4, 8].map(|o| (c[o] + c[o + 1] * n.x + c[o + 2] * n.y + c[o + 3] * n.z).max(0.0))
}

/// How much the probes have done and where they stand, for tools that measure them.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProbeStats {
    /// Updates traced so far, each of `RAYS` rays.
    pub updates: u64,
    pub rays: u64,
    pub lit: usize,
    pub empty: usize,
    pub inside: usize,
    pub new: usize,
    /// Probes waiting for light, and for a better average.
    pub pending: usize,
    pub refining: usize,
}

impl ProbeStats {
    pub fn add(&mut self, o: &ProbeStats) {
        self.updates += o.updates;
        self.rays += o.rays;
        self.lit += o.lit;
        self.empty += o.empty;
        self.inside += o.inside;
        self.new += o.new;
        self.pending += o.pending;
        self.refining += o.refining;
    }
}

/// See the module's description.
pub struct RealtimeGi {
    cascades: Vec<Cascade>,
    /// See [`ProbeStats::updates`].
    traced: u64,
    /// Probes of a grid from its centre outwards, those ahead first, for each of four ways of looking.
    orders: [Vec<u32>; 4],
    /// Which of `orders` goes.
    looking: usize,
    /// The box of an object at its last sweep.
    swept_at: FastMap<u64, Aabb>,
    /// Numbers the rays of sweeps for lights, whose light goes in: all with the same rays would stay as noisy as one.
    light_round: u8,
    world: World,
    objects: Vec<RtObject>,
    lights: Vec<RtLight>,
    sky: Arc<SkyImage>,
    round: usize,
    /// Buffers of `texels`.
    smoothed: Vec<[f32; 12]>,
    line: Vec<[f32; 12]>,
    trees: FastMap<usize, Arc<MeshTree>>,
    /// A texture as rays read it, by address (with the texture, so that the address stays its own).
    tiles: FastMap<usize, (Arc<Texture>, Option<Arc<Tile>>)>,
    /// Meshes left out for their size that have been said so.
    too_large: FastMap<usize, ()>,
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
                    sweep: Sweep::No,
                    before: -1.0,
                    found: -1.0,
                    taken: false,
                };
                Cascade {
                    spacing: SPACINGS[c],
                    corner: corner_around(camera, SPACINGS[c]),
                    probes: vec![probe; PROBES],
                    pending: PROBES,
                    refining: 0,
                    sweeping: 0,
                    sweeping_light: 0,
                    changed: true,
                    cursor: 0,
                    done: UPDATES[c],
                    refined: REFINED[c],
                }
            })
            .collect();
        let middle = COUNTS.map(|n| (n as f32 - 1.0) * 0.5);
        let orders = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].map(|(x, z)| {
            let mut order: Vec<u32> = (0..PROBES as u32).collect();
            order.sort_by_key(|&at| {
                let [i, j, k] = coords(at as usize);
                let d = Vec3::new(i as f32 - middle[0], j as f32 - middle[1], k as f32 - middle[2]);
                let behind = if d.x * x + d.z * z < 0.0 { BEHIND } else { 1.0 };
                (d.dot(d) * behind * 4.0) as u32
            });
            order
        });
        RealtimeGi {
            cascades,
            traced: 0,
            orders,
            looking: 0,
            swept_at: FastMap::default(),
            light_round: 0,
            world: World::default(),
            objects: Vec::new(),
            lights: Vec::new(),
            sky,
            round: 0,
            smoothed: Vec::new(),
            line: Vec::new(),
            trees: FastMap::default(),
            tiles: FastMap::default(),
            too_large: FastMap::default(),
        }
    }

    pub fn cascade(&self, k: usize) -> &Cascade {
        &self.cascades[k]
    }

    pub fn stats(&self) -> ProbeStats {
        let mut s = ProbeStats { updates: self.traced, rays: self.traced * RAYS as u64, ..Default::default() };
        for c in &self.cascades {
            s.pending += c.pending;
            s.refining += c.refining;
            for p in &c.probes {
                match p.state {
                    State::New => s.new += 1,
                    State::Lit => s.lit += 1,
                    State::Empty => s.empty += 1,
                    State::Inside => s.inside += 1,
                }
            }
        }
        s
    }

    /// Nothing is left to trace.
    pub fn converged(&self) -> bool {
        self.cascades.iter().all(|c| c.pending == 0 && c.refining == 0 && c.sweeping == 0)
    }

    /// All the light is there: what is left makes it smoother, or looks at whether things that moved far away matter here.
    pub fn settled(&self) -> bool {
        self.cascades.iter().all(|c| c.pending == 0 && c.sweeping_light == 0)
    }

    /// Probes waiting for light: a lot of them is worth more threads than the steady trickle of a scene that moves.
    pub fn backlog(&self) -> usize {
        self.cascades.iter().map(|c| c.pending).sum()
    }

    /// A light has changed: in `b` and a spacing around it, everywhere without one.
    fn light_changed(&mut self, b: Option<&Aabb>, change: LightChange) {
        for c in &mut self.cascades {
            let margin = c.spacing;
            match change {
                LightChange::None => {}
                LightChange::Small => c.sweep(b, margin, Sweep::Light),
                LightChange::Large => c.renew_light(b, margin),
            }
            c.changed = true;
        }
    }

    /// Takes over the lights that have changed so that it shows. The others stay as they were last taken over: a light
    /// creeping along is noticed in the end, however slowly it goes.
    pub fn set_lights(&mut self, lights: Vec<RtLight>) {
        if lights.len() != self.lights.len() {
            self.lights = lights;
            self.light_changed(None, LightChange::Large);
            return;
        }
        for (i, &new) in lights.iter().enumerate() {
            let old = self.lights[i];
            let change = light_change(&old, &new);
            if change == LightChange::None {
                continue;
            }
            self.lights[i] = new;
            if new.kind == 0 {
                self.light_changed(None, change);
            } else {
                let mut b = Aabb::default();
                for l in [old, new] {
                    let r = Vec3::new(l.range, l.range, l.range);
                    b.encapsulate(&Aabb { min: l.position - r, max: l.position + r });
                }
                self.light_changed(Some(&b), change);
            }
        }
    }

    /// Rays read the new sky from now on; what probes hold changes only if it means other light for them.
    pub fn set_sky(&mut self, sky: Arc<SkyImage>) {
        if Arc::ptr_eq(&self.sky, &sky) {
            return;
        }
        let (old, new) = (coefficient_of(&self.sky), coefficient_of(&sky));
        let most = old.iter().chain(&new).fold(1e-3f32, |m, v| m.max(v.abs()));
        let difference = old.iter().zip(&new).fold(0.0f32, |m, (a, b)| m.max((a - b).abs())) / most;
        self.sky = sky;
        let change = if difference > 0.3 {
            LightChange::Large
        } else if difference > 0.01 {
            LightChange::Small
        } else {
            LightChange::None
        };
        if change != LightChange::None {
            self.light_changed(None, change);
        }
    }

    /// Which way the camera looks: what is ahead goes first.
    pub fn set_forward(&mut self, forward: Vec3) {
        let looking = if forward.x.abs() >= forward.z.abs() {
            if forward.x >= 0.0 { 0 } else { 1 }
        } else if forward.z >= 0.0 {
            2
        } else {
            3
        };
        if looking != self.looking {
            self.looking = looking;
            for c in &mut self.cascades {
                c.cursor = 0;
            }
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
                        sweep: Sweep::No,
                        before: -1.0,
                        found: -1.0,
                        taken: false,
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
        let mut sweeps: Vec<(Aabb, f32)> = Vec::new();
        let mut kept = 0;
        for o in &objects {
            match before.get(&o.id) {
                Some(b) if b.same(o) => kept += 1,
                Some(b) => {
                    kept += 1;
                    changed.push(b.bounds());
                    changed.push(o.bounds());
                    let bounds = o.bounds();
                    let was = self.swept_at.get(&o.id).copied().unwrap_or_else(|| b.bounds());
                    if b.looks_different(o) || overlap(&was, &bounds) <= MOVED_OVERLAP {
                        sweeps.push(sweep_of(&was, &bounds));
                        self.swept_at.insert(o.id, bounds);
                    }
                }
                None => {
                    let bounds = o.bounds();
                    changed.push(bounds);
                    self.swept_at.insert(o.id, bounds);
                    if !before.is_empty() {
                        sweeps.push(sweep_of(&bounds, &bounds));
                    }
                }
            }
        }
        if changed.is_empty() && kept == self.objects.len() {
            return false;
        }
        if kept != self.objects.len() {
            let ids: FastMap<u64, ()> = objects.iter().map(|o| (o.id, ())).collect();
            for o in self.objects.iter().filter(|o| !ids.contains_key(&o.id)) {
                let bounds = o.bounds();
                changed.push(bounds);
                sweeps.push(sweep_of(&bounds, &bounds));
                self.swept_at.remove(&o.id);
            }
        }
        drop(before);
        self.objects = objects;
        self.place_objects();
        if sweeps.len() > SWEEP_PLACES {
            let mut all = Aabb::default();
            let mut margin = 0.0f32;
            for (b, m) in &sweeps {
                all.encapsulate(b);
                margin = margin.max(*m);
            }
            sweeps = vec![(all, margin)];
        }
        for c in &mut self.cascades {
            for b in changed.iter().filter(|b| b.is_valid()) {
                c.renew(b);
            }
            // What the sweep needs to know of the probes comes from their numbers.
            c.recount();
            for (b, margin) in sweeps.iter().filter(|s| s.0.is_valid()) {
                c.sweep(Some(b), *margin, Sweep::Object);
            }
        }
        true
    }

    fn tile(&mut self, t: &Option<Arc<Texture>>) -> Option<Arc<Tile>> {
        let t = t.as_ref()?;
        let at = Arc::as_ptr(t) as usize;
        self.tiles.entry(at).or_insert_with(|| (t.clone(), Tile::of(t).map(Arc::new))).1.clone()
    }

    fn place_objects(&mut self) {
        let objects = std::mem::take(&mut self.objects);
        let mut placed = Vec::with_capacity(objects.len());
        let mut used = FastMap::default();
        for o in &objects {
            let key = Arc::as_ptr(&o.mesh) as usize;
            if o.mesh.indices.len() / 3 > MAX_TRIANGLES {
                if self.too_large.insert(key, ()).is_none() {
                    log_warn!(
                        "Real-time light probes leave out a mesh of {} triangles: at most {MAX_TRIANGLES} go into their rays",
                        o.mesh.indices.len() / 3
                    );
                }
                continue;
            }
            if o.mesh.indices.is_empty() {
                continue;
            }
            let tree = self.trees.entry(key).or_insert_with(|| Arc::new(MeshTree::new(o.mesh.clone()))).clone();
            used.insert(key, ());
            let bounds = tree.bvh.bounds().transformed(&o.world);
            let (surface, maps) = match &o.material {
                Some(m) => {
                    let (albedo, emission) = (self.tile(&o.albedo_map), self.tile(&o.emission_map));
                    let of = |t: &Option<Arc<Tile>>| t.as_ref().map_or([1.0; 3], |t| t.average());
                    let surface = Surface::of(m, o.tint, of(&albedo), of(&emission));
                    // Unlit surfaces glow with their map, which an average does well enough for light from afar.
                    let maps = (m.shader != "Unlit" && (albedo.is_some() || emission.is_some())).then(|| {
                        Box::new(Maps {
                            plain: Surface::of(m, o.tint, [1.0; 3], [1.0; 3]),
                            cutout: (m.blend_mode == 1).then_some((m.color.a * o.tint.a, m.cutoff)),
                            albedo,
                            emission,
                            tiling: m.tiling,
                        })
                    });
                    (surface, maps)
                }
                None => (Surface { albedo: [0.8; 3], emission: [0.0; 3], double_sided: false }, None),
            };
            let inverse = o.world.inverse();
            let w = &o.world.m;
            let det = Vec3::new(w[0][0], w[0][1], w[0][2])
                .dot(Vec3::new(w[1][0], w[1][1], w[1][2]).cross(Vec3::new(w[2][0], w[2][1], w[2][2])));
            placed.push(Placed {
                tree,
                inverse,
                normals: inverse.transposed(),
                mirrored: det < 0.0,
                surface,
                bounds,
                maps,
            });
        }
        self.trees.retain(|k, _| used.contains_key(k));
        self.objects = objects;
        self.world = World::new(placed);
    }

    /// Up to `budget` probes get an update; how many did. 0: nothing is left to trace.
    pub fn step(&mut self, budget: usize) -> usize {
        let mut done = 0;
        while done < budget {
            let mut jobs = Vec::with_capacity(1);
            let looked = self.take_jobs(1, &mut jobs);
            if looked == 0 {
                break;
            }
            done += looked;
            for job in jobs {
                let traced = self.run_job(&job);
                self.finish_job(&job, traced);
            }
        }
        done
    }

    /// The same on `threads` threads: a batch at a time, whose probes see one another's light as it was before. Each
    /// helper calls `prepare` first.
    pub fn step_on_threads(&mut self, budget: usize, threads: usize, prepare: fn()) -> usize {
        if threads <= 1 {
            return self.step(budget);
        }
        let mut done = 0;
        let mut jobs = Vec::new();
        while done < budget {
            jobs.clear();
            let looked = self.take_jobs((budget - done).min(THREAD_BATCH * threads), &mut jobs);
            if looked == 0 {
                break;
            }
            done += looked;
            let next = std::sync::atomic::AtomicUsize::new(0);
            let this = &*self;
            let work = |out: &mut Vec<(usize, Traced)>| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    out.push((i, this.run_job(job)));
                }
            };
            let mut results: Vec<(usize, Traced)> = Vec::with_capacity(jobs.len());
            std::thread::scope(|scope| {
                let helpers: Vec<_> = (1..threads)
                    .map(|_| {
                        scope.spawn(|| {
                            prepare();
                            let mut out = Vec::new();
                            work(&mut out);
                            out
                        })
                    })
                    .collect();
                work(&mut results);
                for h in helpers {
                    if let Ok(mut out) = h.join() {
                        results.append(&mut out);
                    }
                }
            });
            // In the order they were taken, so that the outcome does not depend on the threads' timing.
            results.sort_by_key(|r| r.0);
            for (i, traced) in results {
                self.finish_job(&jobs[i], traced);
            }
        }
        done
    }

    /// Takes up to `want` probes to trace, in the order of `ROUNDS`; how many it has looked at, which includes those that
    /// turned out to need no rays.
    fn take_jobs(&mut self, want: usize, jobs: &mut Vec<Job>) -> usize {
        let mut looked = 0;
        let mut idle = 0;
        while looked < want && idle < ROUNDS.len() {
            let k = ROUNDS[self.round];
            self.round = (self.round + 1) % ROUNDS.len();
            let (pending, sweeping) = self.cascades.iter().fold((0, 0), |s, c| (s.0 + c.pending, s.1 + c.sweeping));
            let c = &self.cascades[k];
            let (open, tier) = if pending > 0 {
                (c.pending > 0, Tier::Pending)
            } else if sweeping > 0 {
                (c.sweeping > 0, Tier::Sweep)
            } else {
                (c.refining > 0, Tier::Refine)
            };
            if open && self.take_job(k, tier, jobs) {
                idle = 0;
                looked += 1;
            } else {
                idle += 1;
            }
        }
        looked
    }

    /// The next probe of grid `k` for what `tier` asks. False: there is none that is not taken already.
    fn take_job(&mut self, k: usize, tier: Tier, jobs: &mut Vec<Job>) -> bool {
        let c = &mut self.cascades[k];
        let order = &self.orders[self.looking];
        let mut found = None;
        for _ in 0..PROBES {
            let at = order[c.cursor] as usize;
            c.cursor = (c.cursor + 1) % PROBES;
            let p = &c.probes[at];
            let wanted = match tier {
                Tier::Pending => p.updates < c.done,
                Tier::Sweep => p.sweep != Sweep::No,
                Tier::Refine => p.updates < c.refined,
            };
            if wanted && !p.taken {
                found = Some(at);
                break;
            }
        }
        let Some(at) = found else { return false };
        let (place, refined, updates, spacing) = (c.position(at), c.refined, c.probes[at].updates, c.spacing);
        if c.probes[at].state == State::New && !self.world.near(place, NEAR * spacing) {
            let c = &mut self.cascades[k];
            c.probes[at].state = State::Empty;
            c.set_updates(at, refined);
            c.set_sweep(at, Sweep::No);
            c.changed = true;
            return true;
        }
        let p = &mut self.cascades[k].probes[at];
        p.taken = true;
        let rays = match (tier, p.sweep) {
            (Tier::Sweep, Sweep::Light) => {
                self.light_round = self.light_round.wrapping_add(1);
                self.light_round
            }
            (Tier::Sweep, _) => self.cascades[k].done - 1,
            _ => updates,
        };
        let walls = self.cascades[k].probes[at].rays_stale;
        jobs.push(Job { grid: k, at, tier, place, spacing, updates, rays, walls });
        true
    }

    /// The part of an update that only reads.
    fn run_job(&self, job: &Job) -> Traced {
        let (light, backs) = self.trace(job.place, job.rays);
        let walls = job.walls.then(|| self.cell_walls_at(job.place, job.spacing));
        Traced { light, backs, walls }
    }

    fn finish_job(&mut self, job: &Job, traced: Traced) {
        self.traced += 1;
        let floor = luma_of(&coefficient_of(&self.sky)).max(0.0) * CHANGED_FLOOR;
        let c = &mut self.cascades[job.grid];
        let at = job.at;
        let (done, refined) = (c.done, c.refined);
        c.changed = true;
        let p = &mut c.probes[at];
        p.taken = false;
        if let Some((w, open, flat)) = traced.walls {
            p.walls = w;
            p.open = open;
            p.flat = flat;
            p.rays_stale = false;
        }
        let swept = p.sweep;
        if traced.backs >= BACK_LIMIT {
            p.light = [0.0; 12];
            p.state = State::Inside;
            p.before = -1.0;
            p.found = -1.0;
            c.set_updates(at, refined);
            c.set_sweep(at, Sweep::No);
            return;
        }
        let differs = |a: f32, b: f32, share: f32| (a - b).abs() > share * a.max(b).max(floor);
        let found = luma_of(&traced.light);
        if job.tier == Tier::Sweep {
            match swept {
                Sweep::Light => {
                    blend(&mut p.light, &traced.light, SWEEP_SHARE);
                    // Other rays than those it holds what they found of.
                    p.found = -1.0;
                }
                _ if p.found < 0.0 => p.found = found,
                _ if differs(p.found, found, SWEEP_CHANGED) => {
                    if p.before < 0.0 {
                        p.before = luma_of(&p.light);
                    }
                    blend(&mut p.light, &traced.light, SWEEP_SHARE);
                    c.set_updates(at, RENEWED);
                    c.sweep_next_to(at);
                }
                // Nothing that shows here: the rays of an update it has had add nothing either.
                _ => {}
            }
            c.set_sweep(at, Sweep::No);
            return;
        }
        if job.updates + 1 == done {
            p.found = found;
        }
        let average = 1.0 / (job.updates as f32 + 1.0);
        let share = match p.state {
            State::Lit if job.updates < done => average.max(MIN_SHARE),
            State::Lit => average,
            _ => 1.0,
        };
        blend(&mut p.light, &traced.light, share);
        p.state = State::Lit;
        let updates = p.updates + 1;
        c.set_updates(at, updates);
        if updates == done {
            let p = &mut c.probes[at];
            let (before, now) = (p.before, luma_of(&p.light));
            p.before = -1.0;
            if before >= 0.0 && differs(before, now, CHANGED) {
                c.sweep_next_to(at);
            }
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
                } else if self.world.closest(from, dir).is_some_and(|h| h.back && !h.cutout) {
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
            let mut att = crate::light_falloff(l.inverse_square, dist, l.range);
            if l.kind == 2 {
                att *= crate::spot_edge((-to).dot(l.direction), l.cos_half, l.cos_inner);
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
