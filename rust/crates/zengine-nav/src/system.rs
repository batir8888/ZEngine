//! Runtime navigation (C++ `NavigationSystem`): the attached navmeshes, A* paths with area costs and off-mesh links,
//! sampling and ray casts, carving obstacles and agent movement.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::f32::consts::SQRT_2;
use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, FastSet, ObjectId};
use zengine_math::{Aabb, DEG2RAD, Quat, Vec3};
use zengine_scene::{Scene, StructureChange, SubtreeChange};

use crate::bake::box_corner;
use crate::data::dir_of;
use crate::{
    NAV_MAX_AREAS, NavArea, NavMeshAgent, NavMeshData, NavMeshObstacle, NavMeshSurface, NavPathStatus, OffMeshLink,
    load, set_surface_data, surface_data,
};

/// Upper bound on A* node expansions per query to prevent unbounded stalls on unreachable targets.
const ASTAR_MAX_EXPANSIONS: usize = 32_768;

/// Maximum number of recent carving delta regions retained for localized agent repathing.
const CARVE_HISTORY_CAP: usize = 16;

const MAX_AREAS: usize = NAV_MAX_AREAS as usize;

/// IEEE remainder (C++ `std::remainder`): `x - n * y` with `n` the nearest integer to `x / y` (ties to even).
fn remainder(x: f32, y: f32) -> f32 {
    let (x, y) = (x as f64, y as f64);
    (x - (x / y).round_ties_even() * y) as f32
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavPath {
    pub status: NavPathStatus,
    pub corners: Vec<Vec3>,
    /// Per corner: index of the off-mesh link that starts there (-1 otherwise).
    pub link_at: Vec<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavHit {
    pub hit: bool,
    pub position: Vec3,
    pub normal: Vec3,
    pub distance: f32,
    pub area: i32,
}

impl Default for NavHit {
    fn default() -> Self {
        Self { hit: false, position: Vec3::ZERO, normal: Vec3::UP, distance: 0.0, area: 0 }
    }
}

struct MeshState {
    data: Arc<NavMeshData>,
    /// Per-span carve reference count (0 = unblocked, >0 = carved by one or more obstacles).
    blocked: Vec<u16>,
}

#[derive(Clone, Debug)]
struct Link {
    start_span: i32,
    end_span: i32,
    start: Vec3,
    end: Vec3,
    cost_override: f32,
    area: i32,
}

struct CachedLinkStamp {
    start_go: ObjectId,
    end_go: ObjectId,
    start_ver: u32,
    end_ver: u32,
}

struct CarvedObstacle {
    bounds: Aabb,
    spans: Vec<(usize, usize)>,
}

#[derive(Default)]
struct SpatialGrid2D {
    inv_cell: f32,
    agent_cells: FastMap<(i32, i32), Vec<usize>>,
    agent_used: Vec<(i32, i32)>,
    obstacle_cells: FastMap<(i32, i32), Vec<usize>>,
    obstacle_used: Vec<(i32, i32)>,
    /// Oversized obstacles (radius > 2 * agent cell) kept separate so they do not bloat the crowd cell size.
    large_obstacles: Vec<usize>,
    max_agent_r: f32,
    max_small_obstacle_r: f32,
}

impl SpatialGrid2D {
    fn rebuild(&mut self, agents: &[AgentSnap], obstacles: &[ObstacleSnap], is_2d: bool) {
        for key in self.agent_used.drain(..) {
            if let Some(v) = self.agent_cells.get_mut(&key) {
                v.clear();
            }
        }
        for key in self.obstacle_used.drain(..) {
            if let Some(v) = self.obstacle_cells.get_mut(&key) {
                v.clear();
            }
        }
        self.large_obstacles.clear();

        let mut max_agent_r = 0.5f32;
        for a in agents {
            max_agent_r = max_agent_r.max(a.radius);
        }
        // Keep cell size driven by agents only so huge obstacles never collapse the crowd into one cell.
        let cell = (max_agent_r * 2.0 + 0.5).max(1.0);
        let large_threshold = cell * 2.0;
        self.inv_cell = 1.0 / cell;
        self.max_agent_r = max_agent_r;
        self.max_small_obstacle_r = 0.0;

        for (i, a) in agents.iter().enumerate() {
            let (px, py) = if is_2d { (a.pos.x, a.pos.y) } else { (a.pos.x, a.pos.z) };
            let key = ((px * self.inv_cell).floor() as i32, (py * self.inv_cell).floor() as i32);
            let list = self.agent_cells.entry(key).or_default();
            if list.is_empty() {
                self.agent_used.push(key);
            }
            list.push(i);
        }
        for (i, o) in obstacles.iter().enumerate() {
            let ob_r = if is_2d { o.half_radius_2d } else { o.half_radius };
            if ob_r > large_threshold {
                self.large_obstacles.push(i);
                continue;
            }
            self.max_small_obstacle_r = self.max_small_obstacle_r.max(ob_r);
            let (px, py) = if is_2d { (o.pos.x, o.pos.y) } else { (o.pos.x, o.pos.z) };
            let key = ((px * self.inv_cell).floor() as i32, (py * self.inv_cell).floor() as i32);
            let list = self.obstacle_cells.entry(key).or_default();
            if list.is_empty() {
                self.obstacle_used.push(key);
            }
            list.push(i);
        }
    }
}

pub struct NavigationSystem {
    meshes: Vec<MeshState>,
    links: Vec<Link>,
    /// Pre-indexed off-mesh links per mesh: `link_from[mesh_idx][span] = indices into self.links`.
    link_from: Vec<FastMap<i32, Vec<usize>>>,
    /// `[f32; MAX_AREAS]` LUT for runtime area cost overrides (`f32::NAN` = no override).
    cost_override: [f32; MAX_AREAS],
    carve_version: u32,
    /// Per-obstacle carved span lists and world bounds for localized carving updates.
    carved_obstacles: FastMap<ObjectId, CarvedObstacle>,
    /// Ring history of `(carve_version, dirty_aabbs)` so agents only repath when their path/target is affected.
    carve_history: Vec<(u32, Vec<Aabb>)>,
    // ---- OffMeshLink cache
    links_scene_uid: u64,
    links_active_ver: u64,
    links_comp_stamp: u64,
    links_stamps: Vec<CachedLinkStamp>,
    links_valid: bool,
    // ---- Reusable frame scratch buffers
    agent_snaps: Vec<AgentSnap>,
    obstacle_snaps: Vec<ObstacleSnap>,
    grid_3d: SpatialGrid2D,
    grid_2d: SpatialGrid2D,
}

#[derive(Default)]
struct AStarScratch {
    stamp: Vec<u32>,
    closed_stamp: Vec<u32>,
    g: Vec<f32>,
    parent: Vec<i32>,
    parent_link: Vec<i32>,
    epoch: u32,
    open: BinaryHeap<Reverse<(u32, i32)>>,
}

impl AStarScratch {
    fn begin(&mut self, n: usize) -> u32 {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
            self.closed_stamp.resize(n, 0);
            self.g.resize(n, f32::MAX);
            self.parent.resize(n, -1);
            self.parent_link.resize(n, -1);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.closed_stamp.fill(0);
            self.epoch = 1;
        }
        self.open.clear();
        self.epoch
    }
}

thread_local! {
    static ASTAR_SCRATCH: RefCell<AStarScratch> = RefCell::new(AStarScratch::default());
}

impl Default for NavigationSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// Is span `s` usable: not carved and its area is in the mask.
#[inline]
fn walkable(m: &MeshState, s: i32, area_mask: i32) -> bool {
    s >= 0 && m.blocked[s as usize] == 0 && (area_mask as u32) & (1u32 << m.data.spans[s as usize].area) != 0
}

/// Single-pass supercover DDA from `a` (`from_span`) toward `b`.
/// Returns `(reached, last_valid_span, last_valid_t)` where `last_valid_t` in `[0, 1]` lies inside `last_valid_span`.
fn march_dda(m: &MeshState, from_span: i32, a: Vec3, b: Vec3, area_mask: i32) -> (bool, i32, f32) {
    let d = &*m.data;
    let mut s = from_span;
    if !walkable(m, s, area_mask) {
        return (false, s, 0.0);
    }
    let area = d.spans[s as usize].area;
    let (ax, az) = d.grid_coords(a);
    let (bx, bz) = d.grid_coords(b);
    let (mut x, mut z) = (d.span_x[s as usize], d.span_z[s as usize]);
    let (tx, tz) = (bx.floor() as i32, bz.floor() as i32);
    let (dx, dz) = (bx - ax, bz - az);
    let sign = |v: f32| {
        if v > 0.0 {
            1
        } else if v < 0.0 {
            -1
        } else {
            0
        }
    };
    let (step_x, step_z) = (sign(dx), sign(dz));
    let first = |step: i32, a: f32, delta: f32| match step {
        0 => f32::MAX,
        1 => (a.floor() + 1.0 - a) / delta.abs(),
        _ => (a - a.floor()) / delta.abs(),
    };
    let mut t_max_x = first(step_x, ax, dx);
    let mut t_max_z = first(step_z, az, dz);
    let t_dx = if step_x != 0 { 1.0 / dx.abs() } else { f32::MAX };
    let t_dz = if step_z != 0 { 1.0 / dz.abs() } else { f32::MAX };
    let max_steps = (tx - x).abs() + (tz - z).abs() + 2;
    let mut guard = 0;
    while (x != tx || z != tz) && guard < max_steps {
        guard += 1;
        let (mut mx, mut mz) = (0, 0);
        let t_cross;
        if (t_max_x - t_max_z).abs() < 1e-6 {
            t_cross = t_max_x.min(t_max_z);
            mx = step_x;
            mz = step_z;
            t_max_x += t_dx;
            t_max_z += t_dz;
        } else if t_max_x < t_max_z {
            t_cross = t_max_x;
            mx = step_x;
            t_max_x += t_dx;
        } else {
            t_cross = t_max_z;
            mz = step_z;
            t_max_z += t_dz;
        }
        let Some(dir) = dir_of(mx, mz) else {
            return (false, s, (t_cross.clamp(0.0, 1.0) - 1e-4).max(0.0));
        };
        let n = d.links[s as usize * 8 + dir];
        if !walkable(m, n, area_mask) || d.spans[n as usize].area != area {
            return (false, s, (t_cross.clamp(0.0, 1.0) - 1e-4).max(0.0));
        }
        s = n;
        x += mx;
        z += mz;
    }
    if x != tx || z != tz {
        return (false, s, 0.0);
    }
    (true, s, 1.0)
}

/// Walks the grid cells crossed by a -> b (supercover). `None` when the way leaves the mesh, is carved, changes
/// area or the end cell is not the cell under b; otherwise the span reached.
fn line_of_sight(m: &MeshState, from_span: i32, a: Vec3, b: Vec3, area_mask: i32) -> Option<i32> {
    let (reached, s, _) = march_dda(m, from_span, a, b, area_mask);
    reached.then_some(s)
}

#[inline]
fn aabb_contains(b: &Aabb, p: Vec3) -> bool {
    p.x >= b.min.x && p.x <= b.max.x && p.y >= b.min.y && p.y <= b.max.y && p.z >= b.min.z && p.z <= b.max.z
}

fn segment_hits_aabb(a: Vec3, b: Vec3, box_: &Aabb) -> bool {
    let d = b - a;
    let mut tmin = 0.0f32;
    let mut tmax = 1.0f32;
    for (o, dir, lo, hi) in
        [(a.x, d.x, box_.min.x, box_.max.x), (a.y, d.y, box_.min.y, box_.max.y), (a.z, d.z, box_.min.z, box_.max.z)]
    {
        if dir.abs() < 1e-8 {
            if o < lo || o > hi {
                return false;
            }
        } else {
            let inv = 1.0 / dir;
            let (mut t0, mut t1) = ((lo - o) * inv, (hi - o) * inv);
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            tmin = tmin.max(t0);
            tmax = tmax.min(t1);
            if tmin > tmax {
                return false;
            }
        }
    }
    true
}

impl NavigationSystem {
    pub fn new() -> Self {
        Self {
            meshes: Vec::new(),
            links: Vec::new(),
            link_from: Vec::new(),
            cost_override: [f32::NAN; MAX_AREAS],
            carve_version: 1,
            carved_obstacles: FastMap::default(),
            carve_history: Vec::new(),
            links_scene_uid: 0,
            links_active_ver: u64::MAX,
            links_comp_stamp: 0,
            links_stamps: Vec::new(),
            links_valid: false,
            agent_snaps: Vec::new(),
            obstacle_snaps: Vec::new(),
            grid_3d: SpatialGrid2D::default(),
            grid_2d: SpatialGrid2D::default(),
        }
    }

    /// Loads the data of every NavMeshSurface in the scene (keeps freshly built data in memory).
    pub fn attach(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        self.meshes.clear();
        self.links.clear();
        self.link_from.clear();
        self.carved_obstacles.clear();
        self.carve_history.clear();
        self.links_valid = false;
        let surfaces = scene.view::<NavMeshSurface>().to_vec();
        for sid in surfaces {
            let Some(go) = scene.component_owner(sid) else { continue };
            if !scene.component(sid).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            let Some(surface) = scene.get_as_mut::<NavMeshSurface>(sid) else { continue };
            let mut data = surface_data(surface);
            if data.is_none() && !surface.nav_mesh_data.is_empty() {
                let path = db.path_from_ref(&surface.nav_mesh_data);
                if !path.is_empty() {
                    data = load(&db.absolute_path(&path));
                }
            }
            // The component's copy is dropped first so that `make_mut` normally does not need to clone.
            set_surface_data(surface, None);
            let Some(mut data) = data else { continue };
            if data.surface != go {
                Arc::make_mut(&mut data).surface = go;
            }
            set_surface_data(surface, Some(data.clone()));
            let blocked = vec![0u16; data.spans.len()];
            self.meshes.push(MeshState { data, blocked });
        }
        let obstacles = scene.view::<NavMeshObstacle>().to_vec();
        for oid in obstacles {
            if let Some(o) = scene.get_as_mut::<NavMeshObstacle>(oid) {
                o.carved = false;
            }
        }
        self.carve_version = self.carve_version.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        self.meshes.clear();
        self.links.clear();
        self.link_from.clear();
        self.carved_obstacles.clear();
        self.carve_history.clear();
        self.links_valid = false;
        self.cost_override = [f32::NAN; MAX_AREAS];
    }

    pub fn meshes(&self) -> Vec<Arc<NavMeshData>> {
        self.meshes.iter().map(|m| m.data.clone()).collect()
    }

    pub fn carve_version(&self) -> u32 {
        self.carve_version
    }

    /// Area cost: the run-time override, else the project's cost (at least 0.01), else 1.
    #[inline]
    pub fn area_cost(&self, area: i32, areas: &[NavArea]) -> f32 {
        if let Ok(a) = usize::try_from(area) {
            if let Some(&ov) = self.cost_override.get(a)
                && !ov.is_nan()
            {
                return ov;
            }
            if let Some(ar) = areas.get(a) {
                return ar.cost.max(0.01);
            }
        }
        1.0
    }

    #[inline]
    fn build_area_cost_lut(&self, areas: &[NavArea]) -> [f32; MAX_AREAS] {
        let mut lut = [1.0f32; MAX_AREAS];
        for (a, slot) in lut.iter_mut().enumerate() {
            let ov = self.cost_override[a];
            *slot = if !ov.is_nan() { ov } else { areas.get(a).map_or(1.0, |ar| ar.cost.max(0.01)) };
        }
        lut
    }

    /// Overrides an area's cost at run time (NavMesh.SetAreaCost).
    pub fn set_area_cost(&mut self, area: i32, cost: f32) {
        if let Ok(a) = usize::try_from(area)
            && let Some(slot) = self.cost_override.get_mut(a)
        {
            *slot = cost;
        }
    }

    pub fn reset_area_costs(&mut self) {
        self.cost_override = [f32::NAN; MAX_AREAS];
    }

    /// Whether the navmesh matching `p` (or all attached navmeshes) is 2D XY.
    pub fn is_2d_at(&self, p: Vec3) -> bool {
        if let Some((mi, _)) = self.mesh_at(p, 2.0) {
            return self.meshes[mi].data.is_2d();
        }
        !self.meshes.is_empty() && self.meshes.iter().all(|m| m.data.is_2d())
    }

    /// The mesh (and span) whose floor is closest to `p` within `vertical`.
    fn mesh_at(&self, p: Vec3, vertical: f32) -> Option<(usize, i32)> {
        let mut best = None;
        let mut best_dy = f32::MAX;
        for (i, m) in self.meshes.iter().enumerate() {
            let s = m.data.span_at(p, vertical);
            if s < 0 {
                continue;
            }
            let dy = (m.data.spans[s as usize].y - m.data.height_of(p)).abs();
            if dy < best_dy {
                best_dy = dy;
                best = Some((i, s));
            }
        }
        best
    }

    /// The closest walkable point within `max_distance` using expanding rings with dynamic radius tightening.
    pub fn sample_position(&self, p: Vec3, max_distance: f32, area_mask: i32) -> Option<NavHit> {
        let mut out = NavHit::default();
        let mut best = max_distance;
        for m in &self.meshes {
            let d = &*m.data;
            if d.width <= 0 || d.depth <= 0 {
                continue;
            }
            let (fx, fz) = d.grid_coords(p);
            let (cx, cz) = (fx.floor() as i32, fz.floor() as i32);
            let visit_cell = |x: i32, z: i32, best: &mut f32, out: &mut NavHit| {
                if !d.in_grid(x, z) {
                    return;
                }
                let c = d.column(x, z);
                for s in d.columns[c] as i32..d.columns[c + 1] as i32 {
                    if !walkable(m, s, area_mask) {
                        continue;
                    }
                    let q = if x == cx && z == cz { d.on_plane(p, d.spans[s as usize].y) } else { d.span_position(s) };
                    let dist = (q - p).length();
                    if dist <= *best {
                        *best = dist;
                        *out = NavHit {
                            hit: true,
                            position: q,
                            normal: d.normal(),
                            distance: dist,
                            area: d.spans[s as usize].area as i32,
                        };
                    }
                }
            };

            let mut max_r = (best / d.cell).ceil() as i32;
            visit_cell(cx, cz, &mut best, &mut out);
            max_r = max_r.min((best / d.cell).ceil() as i32);

            let mut ring = 1i32;
            while ring <= max_r {
                // Any cell on ring `ring` is at least `(ring - 1) * cell` away from `p` in planar distance.
                if (ring - 1) as f32 * d.cell > best {
                    break;
                }
                let (x0, x1) = (cx - ring, cx + ring);
                let (z0, z1) = (cz - ring, cz + ring);
                for x in x0..=x1 {
                    visit_cell(x, z0, &mut best, &mut out);
                    visit_cell(x, z1, &mut best, &mut out);
                }
                for z in (z0 + 1)..z1 {
                    visit_cell(x0, z, &mut best, &mut out);
                    visit_cell(x1, z, &mut best, &mut out);
                }
                max_r = max_r.min((best / d.cell).ceil() as i32);
                ring += 1;
            }
        }
        out.hit.then_some(out)
    }

    /// Single-pass DDA march from `from` towards `to` over the mesh; `hit` is true when something blocks the way
    /// (`position` is then the last reachable point). Without a mesh under `from` the ray is blocked at its start.
    pub fn raycast(&self, from: Vec3, to: Vec3, area_mask: i32) -> NavHit {
        let mut out = NavHit::default();
        let Some((mi, s)) = self.mesh_at(from, 2.0) else {
            out.hit = true;
            out.position = from;
            return out;
        };
        let m = &self.meshes[mi];
        let d = &*m.data;
        out.normal = d.normal();
        let delta = to - from;
        let len = d.planar_len(delta);
        if !walkable(m, s, area_mask) {
            out.hit = true;
            out.position = d.on_plane(from, d.spans[s as usize].y);
            out.distance = 0.0;
            out.area = d.spans[s as usize].area as i32;
            return out;
        }
        let (reached, last_s, t) = march_dda(m, s, from, to, area_mask);
        if reached {
            out.hit = false;
            out.position = d.on_plane(to, d.spans[last_s as usize].y);
            out.distance = len;
        } else {
            let stop = from + delta * t;
            out.hit = true;
            out.position = d.on_plane(stop, d.spans[last_s as usize].y);
            out.distance = len * t;
            out.area = d.spans[last_s as usize].area as i32;
        }
        out
    }

    /// A* from the span under `from` to `to` (or the walkable point nearest to it), straightened by binary-search
    /// line-of-sight checks. `None` when `from` is not on a walkable cell; a `Partial` path ends at the closest
    /// reachable cell.
    pub fn calculate_path(&self, from: Vec3, to: Vec3, area_mask: i32, areas: &[NavArea]) -> Option<NavPath> {
        let (mi, s0) = self.mesh_at(from, 2.0)?;
        let m = &self.meshes[mi];
        let d = &*m.data;
        let mut to = to;
        let mut s1 = d.span_at(to, 2.0);
        if s1 < 0
            && let Some(h) = self.sample_position(to, 3.0, area_mask)
        {
            to = h.position;
            s1 = d.span_at(to, 0.5);
        }
        if !walkable(m, s0, area_mask) {
            return None;
        }
        let n = d.spans.len();
        let area_costs = self.build_area_cost_lut(areas);
        let min_cost = (0..MAX_AREAS)
            .filter(|&a| (area_mask as u32) & (1u32 << a) != 0)
            .map(|a| area_costs[a])
            .fold(f32::MAX, f32::min);
        if min_cost == f32::MAX {
            return None;
        }
        let goal = if s1 >= 0 { d.on_plane(to, d.spans[s1 as usize].y) } else { to };
        let h = |s: i32| (d.span_position(s) - goal).length() * min_cost;
        let empty_links: FastMap<i32, Vec<usize>> = FastMap::default();
        let link_from = self.link_from.get(mi).unwrap_or(&empty_links);
        let ortho_step_sq = d.cell * d.cell;
        let diag_step_sq = (d.cell * SQRT_2) * (d.cell * SQRT_2);
        let (end, seq, seq_link) = ASTAR_SCRATCH.with(|cell| {
            let mut sc = cell.borrow_mut();
            let epoch = sc.begin(n);
            let s0u = s0 as usize;
            sc.stamp[s0u] = epoch;
            sc.g[s0u] = 0.0;
            sc.parent[s0u] = -1;
            sc.parent_link[s0u] = -1;
            sc.open.push(Reverse((h(s0).to_bits(), s0)));
            let mut best = s0;
            let mut best_h = h(s0);
            let mut expanded = 0usize;
            while let Some(Reverse((_, s))) = sc.open.pop() {
                let su = s as usize;
                if sc.closed_stamp[su] == epoch {
                    continue;
                }
                sc.closed_stamp[su] = epoch;
                let hs = h(s);
                if hs < best_h {
                    best_h = hs;
                    best = s;
                }
                if s == s1 {
                    break;
                }
                expanded += 1;
                if expanded >= ASTAR_MAX_EXPANSIONS {
                    break;
                }
                let sy = d.spans[su].y;
                let g_su = sc.g[su];
                let link_base = su * 8;
                for dir in 0..8 {
                    let t = d.links[link_base + dir];
                    if t < 0 || sc.closed_stamp[t as usize] == epoch || !walkable(m, t, area_mask) {
                        continue;
                    }
                    let tu = t as usize;
                    let dy = d.spans[tu].y - sy;
                    let planar_sq = if (dir & 1) == 0 { ortho_step_sq } else { diag_step_sq };
                    let step_len = (planar_sq + dy * dy).sqrt();
                    let area_idx = (d.spans[tu].area as usize).min(MAX_AREAS - 1);
                    let cost = g_su + step_len * area_costs[area_idx];
                    if sc.stamp[tu] != epoch || cost < sc.g[tu] {
                        sc.stamp[tu] = epoch;
                        sc.g[tu] = cost;
                        sc.parent[tu] = s;
                        sc.parent_link[tu] = -1;
                        sc.open.push(Reverse(((cost + h(t)).to_bits(), t)));
                    }
                }
                for &li in link_from.get(&s).map_or(&[][..], |v| v.as_slice()) {
                    let l = &self.links[li];
                    if (area_mask as u32) & (1u32 << l.area) == 0 {
                        continue;
                    }
                    let t = if l.start_span == s { l.end_span } else { l.start_span };
                    if t < 0 || sc.closed_stamp[t as usize] == epoch || !walkable(m, t, area_mask) {
                        continue;
                    }
                    let tu = t as usize;
                    let lc = if l.cost_override >= 0.0 {
                        l.cost_override
                    } else {
                        let a_idx = usize::try_from(l.area).ok().filter(|&a| a < MAX_AREAS);
                        (l.end - l.start).length() * a_idx.map_or(1.0, |a| area_costs[a])
                    };
                    let cost = g_su + lc;
                    if sc.stamp[tu] != epoch || cost < sc.g[tu] {
                        sc.stamp[tu] = epoch;
                        sc.g[tu] = cost;
                        sc.parent[tu] = s;
                        sc.parent_link[tu] = li as i32;
                        sc.open.push(Reverse(((cost + h(t)).to_bits(), t)));
                    }
                }
            }
            let end = if s1 >= 0 && sc.closed_stamp[s1 as usize] == epoch { s1 } else { best };
            let (mut seq, mut seq_link) = (Vec::new(), Vec::new());
            let mut s = end;
            while s >= 0 {
                seq.push(s);
                seq_link.push(sc.parent_link[s as usize]);
                s = sc.parent[s as usize];
            }
            seq.reverse();
            seq_link.reverse();
            (end, seq, seq_link)
        });
        let mut out = NavPath {
            status: if end == s1 { NavPathStatus::Complete } else { NavPathStatus::Partial },
            ..NavPath::default()
        };
        let start = d.on_plane(from, d.spans[s0 as usize].y);
        let finish = if out.status == NavPathStatus::Complete { goal } else { d.span_position(end) };
        // Straighten each run between off-mesh links using exponential + binary search line-of-sight checks.
        out.corners.push(start);
        out.link_at.push(-1);
        let mut i = 0;
        let mut cur = start;
        let mut cur_span = s0;
        let target_pos = |j: usize| if j + 1 == seq.len() { finish } else { d.span_position(seq[j]) };
        while i + 1 < seq.len() {
            let last_good = if seq_link[i + 1] >= 0 {
                i + 1
            } else {
                let run_end = (i + 1..seq.len()).find(|&k| seq_link[k] >= 0).unwrap_or(seq.len());
                let max_j = run_end - 1;
                if max_j == i + 1 {
                    i + 1
                } else if line_of_sight(m, cur_span, cur, target_pos(max_j), area_mask).is_some() {
                    max_j
                } else {
                    // Exponential gallop to bracket the first obstructed index, then binary search.
                    let mut lo = i + 1;
                    let mut step = 1usize;
                    let mut hi = (lo + step).min(max_j);
                    while hi < max_j && line_of_sight(m, cur_span, cur, target_pos(hi), area_mask).is_some() {
                        lo = hi;
                        step <<= 1;
                        hi = (lo + step).min(max_j);
                    }
                    // Binary search in (lo, hi) for the furthest reachable node.
                    while lo + 1 < hi {
                        let mid = lo + (hi - lo) / 2;
                        if line_of_sight(m, cur_span, cur, target_pos(mid), area_mask).is_some() {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    lo
                }
            };
            if seq_link[last_good] >= 0 {
                // Take the link: corner at its start, then at its end.
                let l = &self.links[seq_link[last_good] as usize];
                let forward = l.start_span == seq[last_good - 1];
                let (a, b) = if forward { (l.start, l.end) } else { (l.end, l.start) };
                if out.corners.last().is_none_or(|c| (a - *c).length() > 1e-3) {
                    out.corners.push(a);
                    out.link_at.push(-1);
                }
                if let Some(la) = out.link_at.last_mut() {
                    *la = seq_link[last_good];
                }
                out.corners.push(b);
                out.link_at.push(-1);
                cur = b;
            } else {
                let p = target_pos(last_good);
                out.corners.push(p);
                out.link_at.push(-1);
                cur = p;
            }
            cur_span = seq[last_good];
            i = last_good;
        }
        if out.corners.len() == 1 || out.corners.last().is_some_and(|c| (*c - finish).length() > 1e-3) {
            out.corners.push(finish);
            out.link_at.push(-1);
        }
        Some(out)
    }

    /// Paths an agent (component id) to `target`. False (and an Invalid path) when there is no way.
    pub fn set_destination(&mut self, scene: &mut Scene, agent: ObjectId, target: Vec3, areas: &[NavArea]) -> bool {
        let Some(go) = scene.component_owner(agent) else { return false };
        let pos = scene.position(go);
        let Some(a) = scene.get_as_mut::<NavMeshAgent>(agent) else { return false };
        self.set_destination_from(a, pos, target, areas)
    }

    /// `pos`: the agent object's position (the base offset is removed here).
    fn set_destination_from(&self, a: &mut NavMeshAgent, mut pos: Vec3, target: Vec3, areas: &[NavArea]) -> bool {
        if self.is_2d_at(pos) {
            pos.z -= a.base_offset;
        } else {
            pos.y -= a.base_offset;
        }
        a.destination = target;
        a.has_destination = true;
        let Some(path) = self.calculate_path(pos, target, a.area_mask, areas) else {
            a.replace_corners(Vec::new());
            a.link_at.clear();
            a.path_status = NavPathStatus::Invalid;
            return false;
        };
        a.replace_corners(path.corners);
        a.link_at = path.link_at;
        a.corner = 1;
        a.path_status = path.status;
        a.path_version = self.carve_version;
        a.on_link = false;
        true
    }

    /// Moves an agent (component id) onto the mesh at `position` and drops its path.
    pub fn warp(&mut self, scene: &mut Scene, agent: ObjectId, position: Vec3) {
        let Some(go) = scene.component_owner(agent) else { return };
        let mut p = position;
        let mut is_2d = self.is_2d_at(position);
        if let Some((mi, s)) = self.mesh_at(position, 2.0) {
            let d = &*self.meshes[mi].data;
            is_2d = d.is_2d();
            p = d.on_plane(position, d.spans[s as usize].y);
        }
        let Some(a) = scene.get_as_mut::<NavMeshAgent>(agent) else { return };
        let offset = a.base_offset;
        a.next_position = p;
        a.velocity = Vec3::ZERO;
        a.replace_corners(Vec::new());
        a.link_at.clear();
        a.has_destination = false;
        a.on_link = false;
        let world = if is_2d { Vec3::new(p.x, p.y, p.z + offset) } else { Vec3::new(p.x, p.y + offset, p.z) };
        scene.set_position(go, world);
    }

    /// True if any carving delta since `path_version` overlaps the agent's remaining path or destination
    /// (or if carving history wrapped past `path_version`).
    fn path_affected_by_carving(&self, a: &NavMeshAgent, cur_pos: Vec3) -> bool {
        if self.carve_history.is_empty() {
            return true;
        }
        // Check that every version between `a.path_version` and `self.carve_version` is still in history.
        let oldest = self.carve_history[0].0;
        let delta_since = self.carve_version.wrapping_sub(a.path_version);
        let history_span = self.carve_version.wrapping_sub(oldest) + 1;
        if delta_since > history_span {
            return true;
        }
        let start_corner = (a.corner.max(1) as usize).min(a.corners.len());
        for (ver, boxes) in &self.carve_history {
            if ver.wrapping_sub(a.path_version) == 0 || ver.wrapping_sub(a.path_version) > delta_since {
                continue;
            }
            for box_ in boxes {
                if aabb_contains(box_, a.destination) || aabb_contains(box_, cur_pos) {
                    return true;
                }
                let mut prev = cur_pos;
                for &c in &a.corners[start_corner..] {
                    if segment_hits_aabb(prev, c, box_) {
                        return true;
                    }
                    prev = c;
                }
            }
        }
        false
    }

    /// Per frame while playing: carving, off-mesh links, agents.
    pub fn update(&mut self, scene: &mut Scene, dt: f32, areas: &[NavArea]) {
        if self.meshes.is_empty() {
            return;
        }
        self.update_carving(scene);
        self.update_links(scene);
        scene.update_world_matrices();

        let mut agent_snaps = std::mem::take(&mut self.agent_snaps);
        let mut obstacle_snaps = std::mem::take(&mut self.obstacle_snaps);
        agent_snaps.clear();
        obstacle_snaps.clear();

        for &aid in scene.view::<NavMeshAgent>().iter() {
            let Some(e) = scene.component(aid) else { continue };
            if !e.enabled || !scene.active_in_hierarchy(e.owner) {
                continue;
            }
            let Some(a) = scene.get_as::<NavMeshAgent>(aid) else { continue };
            let rot = scene.rotation(e.owner);
            let fwd = rot.rotate(Vec3::FORWARD);
            let up = rot.rotate(Vec3::UP);
            agent_snaps.push(AgentSnap {
                id: aid,
                go: e.owner,
                pos: scene.position(e.owner),
                base_offset: a.base_offset,
                radius: a.radius,
                avoidance_priority: a.avoidance_priority,
                yaw_deg: fwd.x.atan2(fwd.z) / DEG2RAD,
                roll_z_deg: (-up.x).atan2(up.y) / DEG2RAD,
            });
        }
        for &oid in scene.view::<NavMeshObstacle>().iter() {
            let Some(e) = scene.component(oid) else { continue };
            let Some(o) = scene.get_as::<NavMeshObstacle>(oid) else { continue };
            if !e.enabled || o.carve || !scene.active_in_hierarchy(e.owner) {
                continue;
            }
            obstacle_snaps.push(ObstacleSnap {
                pos: scene.local_to_world(e.owner).transform_point(o.center),
                half_radius: o.size.x.max(o.size.z) * 0.5,
                half_radius_2d: o.size.x.max(o.size.y) * 0.5,
            });
        }
        let use_grid = agent_snaps.len() + obstacle_snaps.len() > 24;
        let has_2d = self.meshes.iter().any(|m| m.data.is_2d());
        let mut grid_3d = std::mem::take(&mut self.grid_3d);
        let mut grid_2d = std::mem::take(&mut self.grid_2d);
        if use_grid {
            grid_3d.rebuild(&agent_snaps, &obstacle_snaps, false);
            if has_2d {
                grid_2d.rebuild(&agent_snaps, &obstacle_snaps, true);
            }
        }
        let g3 = use_grid.then_some(&grid_3d);
        let g2 = (use_grid && has_2d).then_some(&grid_2d);

        if agent_snaps.len() >= 4 && !cfg!(target_os = "emscripten") {
            let mut jobs: Vec<(NavMeshAgent, Option<Vec3>, Option<Quat>)> = agent_snaps
                .iter()
                .map(|s| {
                    let agent = scene.get_as_mut::<NavMeshAgent>(s.id).map(std::mem::take).unwrap_or_default();
                    (agent, None, None)
                })
                .collect();
            // SAFETY: each worker accesses a distinct index `i` in `jobs`.
            let jobs_ptr = jobs.as_mut_ptr() as usize;
            let nav_ref: &NavigationSystem = self;
            let snaps_ref = &agent_snaps;
            let obs_ref = &obstacle_snaps;
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let slot = unsafe { &mut *(jobs_ptr as *mut (NavMeshAgent, Option<Vec3>, Option<Quat>)).add(i) };
                let (np, nr) = nav_ref.move_agent_pure(i, &mut slot.0, dt, snaps_ref, obs_ref, g3, g2, areas);
                slot.1 = np;
                slot.2 = nr;
            });
            for (s, (agent, new_pos, new_rot)) in agent_snaps.iter().zip(jobs) {
                if let Some(slot) = scene.get_as_mut::<NavMeshAgent>(s.id) {
                    *slot = agent;
                }
                if let Some(p) = new_pos {
                    scene.set_position(s.go, p);
                }
                if let Some(r) = new_rot {
                    scene.set_rotation(s.go, r);
                }
            }
        } else {
            for (i, s) in agent_snaps.iter().enumerate() {
                let Some(slot) = scene.get_as_mut::<NavMeshAgent>(s.id) else { continue };
                let mut a = std::mem::take(slot);
                let (new_pos, new_rot) =
                    self.move_agent_pure(i, &mut a, dt, &agent_snaps, &obstacle_snaps, g3, g2, areas);
                if let Some(slot) = scene.get_as_mut::<NavMeshAgent>(s.id) {
                    *slot = a;
                }
                if let Some(p) = new_pos {
                    scene.set_position(s.go, p);
                }
                if let Some(r) = new_rot {
                    scene.set_rotation(s.go, r);
                }
            }
        }
        self.grid_3d = grid_3d;
        self.grid_2d = grid_2d;
        self.agent_snaps = agent_snaps;
        self.obstacle_snaps = obstacle_snaps;
    }

    fn update_links(&mut self, scene: &mut Scene) {
        let uid = scene.uid();
        if self.links_scene_uid != uid {
            scene.track_changes::<OffMeshLink>();
            scene.track_changes::<StructureChange>();
            scene.track_changes::<SubtreeChange>();
            self.links_scene_uid = uid;
            self.links_valid = false;
        }
        let link_ids = scene.view::<OffMeshLink>();
        if link_ids.is_empty() {
            if !self.links.is_empty() || self.link_from.len() != self.meshes.len() {
                self.links.clear();
                self.link_from.clear();
                self.link_from.resize_with(self.meshes.len(), FastMap::default);
                self.links_stamps.clear();
            }
            self.links_valid = true;
            self.links_active_ver = scene.active_version();
            self.links_comp_stamp = scene.change_stamp();
            return;
        }
        if self.links_valid && self.links_active_ver == scene.active_version() {
            let comp_clean = scene.changes_since::<OffMeshLink>(self.links_comp_stamp).is_some_and(|c| c.is_empty());
            if comp_clean {
                let transforms_clean = self.links_stamps.iter().all(|st| {
                    scene.is_alive(st.start_go)
                        && scene.is_alive(st.end_go)
                        && scene.transform(st.start_go).version() == st.start_ver
                        && scene.transform(st.end_go).version() == st.end_ver
                });
                if transforms_clean {
                    return;
                }
            }
        }
        self.links.clear();
        self.link_from.clear();
        self.link_from.resize_with(self.meshes.len(), FastMap::default);
        self.links_stamps.clear();
        for (lid, l) in scene.iter::<OffMeshLink>() {
            let Some(e) = scene.component(lid) else { continue };
            if !e.enabled || !l.activated || !scene.active_in_hierarchy(e.owner) {
                continue;
            }
            let a = if l.start_transform != 0 { Some(l.start_transform) } else { Some(e.owner) };
            let b = if l.end_transform != 0 { Some(l.end_transform) } else { None };
            let (Some(a), Some(b)) = (a.filter(|&a| scene.is_alive(a)), b.filter(|&b| scene.is_alive(b))) else {
                continue;
            };
            self.links_stamps.push(CachedLinkStamp {
                start_go: a,
                end_go: b,
                start_ver: scene.transform(a).version(),
                end_ver: scene.transform(b).version(),
            });
            let (pa, pb) = (scene.position(a), scene.position(b));
            let (Some((ma, sa)), Some((mb, sb))) = (self.mesh_at(pa, 1.5), self.mesh_at(pb, 1.5)) else { continue };
            if ma != mb {
                continue;
            }
            let d = &*self.meshes[ma].data;
            let li = self.links.len();
            self.links.push(Link {
                start_span: sa,
                end_span: sb,
                start: d.on_plane(pa, d.spans[sa as usize].y),
                end: d.on_plane(pb, d.spans[sb as usize].y),
                cost_override: l.cost_override,
                area: l.area,
            });
            self.link_from[ma].entry(sa).or_default().push(li);
            if l.bi_directional {
                self.link_from[ma].entry(sb).or_default().push(li);
            }
        }
        self.links_valid = true;
        self.links_active_ver = scene.active_version();
        self.links_comp_stamp = scene.change_stamp();
    }

    fn uncarve_obstacle(&mut self, oid: ObjectId, dirty_boxes: &mut Vec<Aabb>) {
        if let Some(prev) = self.carved_obstacles.remove(&oid) {
            dirty_boxes.push(prev.bounds);
            for (mi, s) in prev.spans {
                if let Some(m) = self.meshes.get_mut(mi)
                    && let Some(slot) = m.blocked.get_mut(s)
                {
                    *slot = slot.saturating_sub(1);
                }
            }
        }
    }

    fn update_carving(&mut self, scene: &mut Scene) {
        let obstacles = scene.view::<NavMeshObstacle>().to_vec();
        let state = |scene: &Scene, oid: ObjectId| {
            let e = scene.component(oid)?;
            let o = scene.get_as::<NavMeshObstacle>(oid)?;
            let active = e.enabled && o.carve && scene.active_in_hierarchy(e.owner);
            Some((e.owner, active, scene.position(e.owner), scene.rotation(e.owner)))
        };

        let mut dirty_boxes: Vec<Aabb> = Vec::new();
        // Remove any previously carved obstacles that were destroyed.
        if !self.carved_obstacles.is_empty() {
            let live: FastSet<ObjectId> = obstacles.iter().copied().collect();
            let gone: Vec<ObjectId> = self.carved_obstacles.keys().copied().filter(|id| !live.contains(id)).collect();
            for oid in gone {
                self.uncarve_obstacle(oid, &mut dirty_boxes);
            }
        }

        let mut changed: Vec<(ObjectId, ObjectId, bool, Vec3, Quat)> = Vec::new();
        for &oid in &obstacles {
            let (Some((go, active, p, r)), Some(o)) = (state(scene, oid), scene.get_as::<NavMeshObstacle>(oid)) else {
                continue;
            };
            let c = o.carved_rot;
            let tracked = self.carved_obstacles.contains_key(&oid);
            if active != o.carved
                || active != tracked
                || (active
                    && ((p - o.carved_at).length() > o.move_threshold
                        || (r.x * c.x + r.y * c.y + r.z * c.z + r.w * c.w).abs() < 0.9995))
            {
                changed.push((oid, go, active, p, r));
            }
        }
        if changed.is_empty() && dirty_boxes.is_empty() {
            return;
        }

        for (oid, go, active, p, r) in changed {
            self.uncarve_obstacle(oid, &mut dirty_boxes);
            let mw = scene.local_to_world(go);
            let (center, h) = {
                let Some(o) = scene.get_as_mut::<NavMeshObstacle>(oid) else { continue };
                o.carved = active;
                o.carved_at = p;
                o.carved_rot = r;
                if !o.carved {
                    continue;
                }
                let h =
                    if o.shape == 1 { o.size * 0.5 } else { Vec3::new(o.size.x * 0.5, o.size.y * 0.5, o.size.x * 0.5) };
                (o.center, h)
            };
            let mut bmin = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
            let mut bmax = Vec3::new(-f32::MAX, -f32::MAX, -f32::MAX);
            for i in 0..8 {
                let q = mw.transform_point(box_corner(center, h, i));
                bmin = bmin.min(q);
                bmax = bmax.max(q);
            }
            let mut pad = 0.0f32;
            let mut spans = Vec::new();
            for (mi, m) in self.meshes.iter_mut().enumerate() {
                let d = &*m.data;
                let r = d.settings.agent_radius;
                pad = pad.max(r + d.cell);
                let x0 = ((bmin.x - r - d.origin.x) / d.cell).floor() as i32;
                let x1 = ((bmax.x + r - d.origin.x) / d.cell).floor() as i32;
                let (z0, z1) = if d.is_2d() {
                    (
                        ((bmin.y - r - d.origin.y) / d.cell).floor() as i32,
                        ((bmax.y + r - d.origin.y) / d.cell).floor() as i32,
                    )
                } else {
                    (
                        ((bmin.z - r - d.origin.z) / d.cell).floor() as i32,
                        ((bmax.z + r - d.origin.z) / d.cell).floor() as i32,
                    )
                };
                for z in z0.max(0)..=z1.min(d.depth - 1) {
                    for x in x0.max(0)..=x1.min(d.width - 1) {
                        let c = d.column(x, z);
                        for s in d.columns[c] as usize..d.columns[c + 1] as usize {
                            let y = d.spans[s].y;
                            let hit = if d.is_2d() {
                                y >= bmin.z - 0.5 && y <= bmax.z + 0.5
                            } else {
                                y <= bmax.y && y + d.settings.agent_height >= bmin.y
                            };
                            if hit {
                                m.blocked[s] = m.blocked[s].saturating_add(1);
                                spans.push((mi, s));
                            }
                        }
                    }
                }
            }
            let expanded =
                Aabb { min: bmin - Vec3::new(pad, pad.max(2.0), pad), max: bmax + Vec3::new(pad, pad.max(2.0), pad) };
            dirty_boxes.push(expanded);
            self.carved_obstacles.insert(oid, CarvedObstacle { bounds: expanded, spans });
        }
        self.carve_version = self.carve_version.wrapping_add(1);
        if self.carve_history.len() >= CARVE_HISTORY_CAP {
            self.carve_history.remove(0);
        }
        self.carve_history.push((self.carve_version, dirty_boxes));
    }

    #[allow(clippy::too_many_arguments)]
    fn move_agent_pure(
        &self,
        idx: usize,
        a: &mut NavMeshAgent,
        dt: f32,
        agents: &[AgentSnap],
        obstacles: &[ObstacleSnap],
        grid_3d: Option<&SpatialGrid2D>,
        grid_2d: Option<&SpatialGrid2D>,
        areas: &[NavArea],
    ) -> (Option<Vec3>, Option<Quat>) {
        let snap = &agents[idx];
        let hint_2d = self.is_2d_at(snap.pos);
        let mut pos = snap.pos;
        if hint_2d {
            pos.z -= a.base_offset;
        } else {
            pos.y -= a.base_offset;
        }
        if !a.initialized {
            a.next_position = pos;
            a.initialized = true;
        }
        if !a.update_position {
            pos = a.next_position;
        }
        // Off-mesh link traversal.
        if a.on_link {
            if !a.auto_traverse_off_mesh_link {
                return (None, None); // waits for CompleteOffMeshLink()
            }
            let len = (a.link_end - a.link_start).length().max(0.01);
            a.link_t = (a.link_t + a.speed * dt / len).min(1.0);
            let mut p = a.link_start + (a.link_end - a.link_start) * a.link_t;
            if !hint_2d {
                p.y += (a.link_t * std::f32::consts::PI).sin() * (len * 0.25).min(1.0);
            }
            a.next_position = p;
            let world = if hint_2d {
                Vec3::new(p.x, p.y, p.z + a.base_offset)
            } else {
                Vec3::new(p.x, p.y + a.base_offset, p.z)
            };
            let new_pos = a.update_position.then_some(world);
            if a.link_t >= 1.0 {
                a.on_link = false;
                a.corner = (a.corner + 1).min(a.corners.len() as i32 - 1);
            }
            return (new_pos, None);
        }
        let Some((mi, span)) = self.mesh_at(pos, (a.height * 0.5).max(1.0)) else {
            a.velocity = Vec3::ZERO;
            return (None, None);
        };
        let m = &self.meshes[mi];
        let d = &*m.data;
        let is_2d = d.is_2d();
        // Repath only when carving overlapped this agent's remaining path or destination.
        if a.has_destination && a.auto_repath && a.path_version != self.carve_version && !a.corners.is_empty() {
            if self.path_affected_by_carving(a, pos) {
                let dest = a.destination;
                self.set_destination_from(a, snap.pos, dest, areas);
            } else {
                a.path_version = self.carve_version;
            }
        }

        let mut desired = Vec3::ZERO;
        let moving = a.has_destination && !a.is_stopped && a.corner < a.corners.len() as i32 && a.corners.len() >= 2;
        if moving {
            let mut target = a.corners[a.corner as usize];
            let mut to = target - pos;
            let mut dist = d.planar_len(to);
            // Advance through corners we have reached.
            while dist < (a.speed * dt).max(0.05) && a.corner + 1 < a.corners.len() as i32 {
                if a.link_at.get(a.corner as usize).is_some_and(|&l| l >= 0) {
                    a.on_link = true;
                    a.link_start = a.corners[a.corner as usize];
                    a.link_end = a.corners[a.corner as usize + 1];
                    a.link_t = 0.0;
                    a.velocity = Vec3::ZERO;
                    return (None, None);
                }
                a.corner += 1;
                target = a.corners[a.corner as usize];
                to = target - pos;
                dist = d.planar_len(to);
            }
            let tail = a.path_lengths.get(a.corner as usize).copied().unwrap_or_default();
            let remaining = dist + if d.is_2d() { tail.z } else { tail.y };
            let mut want_speed = a.speed;
            if remaining <= a.stopping_distance + 1e-3 {
                want_speed = 0.0;
            } else if a.auto_braking && a.acceleration > 0.0 {
                let brake = a.speed * a.speed / (2.0 * a.acceleration);
                if remaining < brake {
                    want_speed = a.speed * ((remaining - a.stopping_distance) / brake).max(0.0).sqrt();
                }
            }
            if dist > 1e-4 {
                desired = if is_2d {
                    Vec3::new(to.x / dist, to.y / dist, 0.0) * want_speed
                } else {
                    Vec3::new(to.x / dist, 0.0, to.z / dist) * want_speed
                };
            }
            if dist < 1e-3 && a.corner + 1 >= a.corners.len() as i32 {
                desired = Vec3::ZERO;
            }
        }
        // Avoidance: push away from nearby agents and obstacles (more important agents push less).
        if desired.dot(desired) > 1e-8 {
            let mut push = Vec3::ZERO;
            let check_agent = |oi: usize, push: &mut Vec3| {
                if oi == idx {
                    return;
                }
                let o = &agents[oi];
                let (dv, vert_diff) = if is_2d {
                    (Vec3::new(pos.x - o.pos.x, pos.y - o.pos.y, 0.0), (o.pos.z - o.base_offset - pos.z).abs())
                } else {
                    (Vec3::new(pos.x - o.pos.x, 0.0, pos.z - o.pos.z), (o.pos.y - o.base_offset - pos.y).abs())
                };
                if vert_diff > a.height {
                    return;
                }
                let r = a.radius + o.radius + 0.2;
                let dd_sq = dv.x * dv.x + dv.y * dv.y + dv.z * dv.z;
                if dd_sq >= r * r || dd_sq < 1e-8 {
                    return;
                }
                let dd = dd_sq.sqrt();
                let weight = if o.avoidance_priority <= a.avoidance_priority { 1.0 } else { 0.4 };
                *push += dv * ((1.0 - dd / r) / dd * weight);
            };
            let check_obstacle = |o: &ObstacleSnap, push: &mut Vec3| {
                let dv = if is_2d {
                    Vec3::new(pos.x - o.pos.x, pos.y - o.pos.y, 0.0)
                } else {
                    Vec3::new(pos.x - o.pos.x, 0.0, pos.z - o.pos.z)
                };
                let ob_r = if is_2d { o.half_radius_2d } else { o.half_radius };
                let r = a.radius + ob_r + 0.2;
                let dd_sq = dv.x * dv.x + dv.y * dv.y + dv.z * dv.z;
                if dd_sq >= r * r || dd_sq < 1e-8 {
                    return;
                }
                let dd = dd_sq.sqrt();
                *push += dv * ((1.0 - dd / r) / dd * 1.5);
            };
            if let Some(grid) = if is_2d { grid_2d } else { grid_3d } {
                let (px, py) = if is_2d { (pos.x, pos.y) } else { (pos.x, pos.z) };
                let ar = a.radius + grid.max_agent_r + 0.2;
                let (ax0, ax1) =
                    (((px - ar) * grid.inv_cell).floor() as i32, ((px + ar) * grid.inv_cell).floor() as i32);
                let (ay0, ay1) =
                    (((py - ar) * grid.inv_cell).floor() as i32, ((py + ar) * grid.inv_cell).floor() as i32);
                for cy in ay0..=ay1 {
                    for cx in ax0..=ax1 {
                        if let Some(list) = grid.agent_cells.get(&(cx, cy)) {
                            for &oi in list {
                                check_agent(oi, &mut push);
                            }
                        }
                    }
                }
                if !grid.obstacle_used.is_empty() {
                    let or = a.radius + grid.max_small_obstacle_r + 0.2;
                    let (ox0, ox1) =
                        (((px - or) * grid.inv_cell).floor() as i32, ((px + or) * grid.inv_cell).floor() as i32);
                    let (oy0, oy1) =
                        (((py - or) * grid.inv_cell).floor() as i32, ((py + or) * grid.inv_cell).floor() as i32);
                    for cy in oy0..=oy1 {
                        for cx in ox0..=ox1 {
                            if let Some(list) = grid.obstacle_cells.get(&(cx, cy)) {
                                for &oi in list {
                                    check_obstacle(&obstacles[oi], &mut push);
                                }
                            }
                        }
                    }
                }
                for &oi in &grid.large_obstacles {
                    check_obstacle(&obstacles[oi], &mut push);
                }
            } else {
                for oi in 0..agents.len() {
                    check_agent(oi, &mut push);
                }
                for o in obstacles {
                    check_obstacle(o, &mut push);
                }
            }
            desired += push * a.speed;
            let l = d.planar_len(desired);
            if l > a.speed {
                desired *= a.speed / l;
            }
        }
        // Accelerate towards the desired velocity.
        let dv = desired - a.velocity;
        let max_dv = a.acceleration * dt;
        let dl = dv.length();
        a.velocity = if dl > max_dv && dl > 0.0 { a.velocity + dv * (max_dv / dl) } else { desired };
        let step = a.velocity * dt;
        let mut next = pos;
        if d.planar_len(step) > 1e-6 {
            // Stay on the mesh: try the full move, then each axis (sliding along edges).
            let tries = if is_2d {
                [pos + step, pos + Vec3::new(step.x, 0.0, 0.0), pos + Vec3::new(0.0, step.y, 0.0)]
            } else {
                [pos + step, pos + Vec3::new(step.x, 0.0, 0.0), pos + Vec3::new(0.0, 0.0, step.z)]
            };
            let mut moved = false;
            for t in tries {
                if let Some(ns) = line_of_sight(m, span, pos, t, a.area_mask) {
                    next = d.on_plane(t, d.spans[ns as usize].y);
                    moved = true;
                    break;
                }
            }
            if !moved {
                a.velocity = Vec3::ZERO;
            }
        } else {
            next = d.on_plane(next, d.spans[span as usize].y);
        }
        a.next_position = next;
        let world_next = if is_2d {
            Vec3::new(next.x, next.y, next.z + a.base_offset)
        } else {
            Vec3::new(next.x, next.y + a.base_offset, next.z)
        };
        let new_pos = a.update_position.then_some(world_next);
        let new_rot = if a.update_rotation && d.planar_len(a.velocity) > 0.05 {
            if is_2d {
                // 2D XY agent: rotate strictly around Z without tilting X/Y axes (aligns +Y up with velocity).
                let want = (-a.velocity.x).atan2(a.velocity.y) / DEG2RAD;
                let cur = snap.roll_z_deg;
                let diff = remainder(want - cur, 360.0);
                let max_turn = a.angular_speed * dt;
                let z_deg = cur + diff.max(-max_turn).min(max_turn);
                Some(Quat::euler(Vec3::new(0.0, 0.0, z_deg)))
            } else {
                let want = a.velocity.x.atan2(a.velocity.z) / DEG2RAD;
                let cur = snap.yaw_deg;
                let diff = remainder(want - cur, 360.0);
                let max_turn = a.angular_speed * dt;
                let yaw = cur + diff.max(-max_turn).min(max_turn);
                Some(Quat::euler(Vec3::new(0.0, yaw, 0.0)))
            }
        } else {
            None
        };
        (new_pos, new_rot)
    }
}

struct AgentSnap {
    id: ObjectId,
    go: ObjectId,
    pos: Vec3,
    base_offset: f32,
    radius: f32,
    avoidance_priority: i32,
    yaw_deg: f32,
    roll_z_deg: f32,
}

struct ObstacleSnap {
    pos: Vec3,
    half_radius: f32,
    half_radius_2d: f32,
}
