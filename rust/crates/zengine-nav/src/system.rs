//! Runtime navigation (C++ `NavigationSystem`): the attached navmeshes, A* paths with area costs and off-mesh links,
//! sampling and ray casts, carving obstacles and agent movement.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, ObjectId};
use zengine_math::{DEG2RAD, Quat, Vec3};
use zengine_scene::Scene;

use crate::bake::box_corner;
use crate::data::dir_of;
use crate::{
    NAV_MAX_AREAS, NavArea, NavMeshAgent, NavMeshData, NavMeshObstacle, NavMeshSurface, NavPathStatus, OffMeshLink,
    load, set_surface_data, surface_data,
};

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
    /// Carved spans.
    blocked: Vec<u8>,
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

pub struct NavigationSystem {
    meshes: Vec<MeshState>,
    links: Vec<Link>,
    /// Pre-indexed off-mesh links per mesh: `link_from[mesh_idx][span] = indices into self.links`.
    link_from: Vec<FastMap<i32, Vec<usize>>>,
    cost_override: BTreeMap<i32, f32>,
    carve_version: u32,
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

struct SpatialGrid2D {
    inv_cell: f32,
    agent_cells: FastMap<(i32, i32), Vec<usize>>,
    obstacle_cells: FastMap<(i32, i32), Vec<usize>>,
    max_agent_r: f32,
    max_obstacle_r: f32,
}

impl SpatialGrid2D {
    fn build(agents: &[AgentSnap], obstacles: &[ObstacleSnap], is_2d: bool) -> Self {
        let mut max_agent_r = 0.5f32;
        for a in agents {
            max_agent_r = max_agent_r.max(a.radius);
        }
        let mut max_obstacle_r = 0.5f32;
        for o in obstacles {
            max_obstacle_r = max_obstacle_r.max(if is_2d { o.half_radius_2d } else { o.half_radius });
        }
        let cell = (max_agent_r.max(max_obstacle_r) * 2.0 + 0.5).max(1.0);
        let inv_cell = 1.0 / cell;
        let mut agent_cells: FastMap<(i32, i32), Vec<usize>> = FastMap::default();
        for (i, a) in agents.iter().enumerate() {
            let (px, py) = if is_2d { (a.pos.x, a.pos.y) } else { (a.pos.x, a.pos.z) };
            let key = ((px * inv_cell).floor() as i32, (py * inv_cell).floor() as i32);
            agent_cells.entry(key).or_default().push(i);
        }
        let mut obstacle_cells: FastMap<(i32, i32), Vec<usize>> = FastMap::default();
        for (i, o) in obstacles.iter().enumerate() {
            let (px, py) = if is_2d { (o.pos.x, o.pos.y) } else { (o.pos.x, o.pos.z) };
            let key = ((px * inv_cell).floor() as i32, (py * inv_cell).floor() as i32);
            obstacle_cells.entry(key).or_default().push(i);
        }
        Self { inv_cell, agent_cells, obstacle_cells, max_agent_r, max_obstacle_r }
    }
}

impl Default for NavigationSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// Is span `s` usable: not carved and its area is in the mask.
fn walkable(m: &MeshState, s: i32, area_mask: i32) -> bool {
    s >= 0 && m.blocked[s as usize] == 0 && (area_mask as u32) & (1u32 << m.data.spans[s as usize].area) != 0
}

/// Walks the grid cells crossed by a -> b (supercover). `None` when the way leaves the mesh, is carved, changes
/// area or the end cell is not the cell under b; otherwise the span reached.
fn line_of_sight(m: &MeshState, from_span: i32, a: Vec3, b: Vec3, area_mask: i32) -> Option<i32> {
    let d = &*m.data;
    let mut s = from_span;
    if !walkable(m, s, area_mask) {
        return None;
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
        if (t_max_x - t_max_z).abs() < 1e-6 {
            mx = step_x;
            mz = step_z;
            t_max_x += t_dx;
            t_max_z += t_dz;
        } else if t_max_x < t_max_z {
            mx = step_x;
            t_max_x += t_dx;
        } else {
            mz = step_z;
            t_max_z += t_dz;
        }
        let Some(dir) = dir_of(mx, mz) else { break };
        let n = d.links[s as usize * 8 + dir];
        if !walkable(m, n, area_mask) || d.spans[n as usize].area != area {
            return None;
        }
        s = n;
        x += mx;
        z += mz;
    }
    if x != tx || z != tz {
        return None;
    }
    Some(s)
}

impl NavigationSystem {
    pub fn new() -> Self {
        Self {
            meshes: Vec::new(),
            links: Vec::new(),
            link_from: Vec::new(),
            cost_override: BTreeMap::new(),
            carve_version: 1,
        }
    }

    /// Loads the data of every NavMeshSurface in the scene (keeps freshly built data in memory).
    pub fn attach(&mut self, db: &mut AssetDatabase, scene: &mut Scene) {
        self.meshes.clear();
        self.links.clear();
        self.link_from.clear();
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
            let blocked = vec![0; data.spans.len()];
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
        self.cost_override.clear();
    }

    pub fn meshes(&self) -> Vec<Arc<NavMeshData>> {
        self.meshes.iter().map(|m| m.data.clone()).collect()
    }

    pub fn carve_version(&self) -> u32 {
        self.carve_version
    }

    /// Area cost: the run-time override, else the project's cost (at least 0.01), else 1.
    pub fn area_cost(&self, area: i32, areas: &[NavArea]) -> f32 {
        if let Some(c) = self.cost_override.get(&area) {
            return *c;
        }
        match usize::try_from(area).ok().and_then(|a| areas.get(a)) {
            Some(a) => a.cost.max(0.01),
            None => 1.0,
        }
    }

    /// Overrides an area's cost at run time (NavMesh.SetAreaCost).
    pub fn set_area_cost(&mut self, area: i32, cost: f32) {
        self.cost_override.insert(area, cost);
    }

    pub fn reset_area_costs(&mut self) {
        self.cost_override.clear();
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

    /// The closest walkable point within `max_distance` (inside the query's own cell its planar coords are kept).
    pub fn sample_position(&self, p: Vec3, max_distance: f32, area_mask: i32) -> Option<NavHit> {
        let mut out = NavHit::default();
        let mut best = max_distance;
        for m in &self.meshes {
            let d = &*m.data;
            let r = (max_distance / d.cell).ceil() as i32;
            let (fx, fz) = d.grid_coords(p);
            let (cx, cz) = (fx.floor() as i32, fz.floor() as i32);
            for z in cz - r..=cz + r {
                for x in cx - r..=cx + r {
                    if !d.in_grid(x, z) {
                        continue;
                    }
                    let c = d.column(x, z);
                    for s in d.columns[c] as i32..d.columns[c + 1] as i32 {
                        if !walkable(m, s, area_mask) {
                            continue;
                        }
                        let mut q = d.span_position(s);
                        if x == cx && z == cz {
                            q = d.on_plane(p, d.spans[s as usize].y);
                        }
                        let dist = (q - p).length();
                        if dist <= best {
                            best = dist;
                            out = NavHit {
                                hit: true,
                                position: q,
                                normal: d.normal(),
                                distance: dist,
                                area: d.spans[s as usize].area as i32,
                            };
                        }
                    }
                }
            }
        }
        out.hit.then_some(out)
    }

    /// Marches from `from` towards `to` over the mesh; `hit` is true when something blocks the way (`position` is
    /// then the last reachable point). Without a mesh under `from` the ray is blocked at its start.
    pub fn raycast(&self, from: Vec3, to: Vec3, area_mask: i32) -> NavHit {
        let mut out = NavHit::default();
        let Some((mi, mut s)) = self.mesh_at(from, 2.0) else {
            out.hit = true;
            out.position = from;
            return out;
        };
        let m = &self.meshes[mi];
        let d = &*m.data;
        out.normal = d.normal();
        // March in half-cell steps and stop at the first step that cannot be taken.
        let delta = to - from;
        let len = d.planar_len(delta);
        let steps = ((len / (d.cell * 0.5)).ceil() as i32).max(1);
        let mut prev = d.on_plane(from, d.spans[s as usize].y);
        for i in 1..=steps {
            let p = from + delta * (i as f32 / steps as f32);
            let Some(ns) = line_of_sight(m, s, prev, p, area_mask) else {
                out.hit = true;
                out.position = prev;
                out.distance = d.planar_len(prev - from);
                out.area = d.spans[s as usize].area as i32;
                return out;
            };
            s = ns;
            prev = d.on_plane(p, d.spans[s as usize].y);
        }
        out.position = prev;
        out.distance = len;
        out
    }

    /// A* from the span under `from` to `to` (or the walkable point nearest to it), straightened by line-of-sight
    /// checks. `None` when `from` is not on a walkable cell; a `Partial` path ends at the closest reachable cell.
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
        let min_cost = (0..NAV_MAX_AREAS)
            .filter(|a| (area_mask as u32) & (1u32 << a) != 0)
            .map(|a| self.area_cost(a, areas))
            .fold(f32::MAX, f32::min);
        if min_cost == f32::MAX {
            return None;
        }
        let goal = if s1 >= 0 { d.on_plane(to, d.spans[s1 as usize].y) } else { to };
        let h = |s: i32| (d.span_position(s) - goal).length() * min_cost;
        let empty_links: FastMap<i32, Vec<usize>> = FastMap::default();
        let link_from = self.link_from.get(mi).unwrap_or(&empty_links);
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
                let ps = d.span_position(s);
                let g_su = sc.g[su];
                for dir in 0..8 {
                    let t = d.links[su * 8 + dir];
                    if t < 0 || sc.closed_stamp[t as usize] == epoch || !walkable(m, t, area_mask) {
                        continue;
                    }
                    let tu = t as usize;
                    let cost =
                        g_su + (d.span_position(t) - ps).length() * self.area_cost(d.spans[tu].area as i32, areas);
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
                        (l.end - l.start).length() * self.area_cost(l.area, areas)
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
        // Straighten each run between off-mesh links with line-of-sight checks.
        out.corners.push(start);
        out.link_at.push(-1);
        let mut i = 0;
        let mut cur = start;
        let mut cur_span = s0;
        while i + 1 < seq.len() {
            // Furthest reachable span of this run.
            let (mut j, mut last_good) = (i + 1, i);
            while j < seq.len() && seq_link[j] < 0 {
                let target = if j + 1 == seq.len() { finish } else { d.span_position(seq[j]) };
                if line_of_sight(m, cur_span, cur, target, area_mask).is_some() {
                    last_good = j;
                } else if last_good > i {
                    break;
                }
                j += 1;
            }
            if last_good == i {
                last_good = i + 1; // neighbours are always reachable
            }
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
                let p = if last_good + 1 == seq.len() { finish } else { d.span_position(seq[last_good]) };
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
            a.corners.clear();
            a.link_at.clear();
            a.path_status = NavPathStatus::Invalid;
            return false;
        };
        a.corners = path.corners;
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
        a.corners.clear();
        a.link_at.clear();
        a.has_destination = false;
        a.on_link = false;
        let world = if is_2d { Vec3::new(p.x, p.y, p.z + offset) } else { Vec3::new(p.x, p.y + offset, p.z) };
        scene.set_position(go, world);
    }

    /// Per frame while playing: carving, off-mesh links, agents.
    pub fn update(&mut self, scene: &mut Scene, dt: f32, areas: &[NavArea]) {
        if self.meshes.is_empty() {
            return;
        }
        self.update_carving(scene);
        self.update_links(scene);
        scene.update_world_matrices();
        let agents = scene.view::<NavMeshAgent>().to_vec();
        let obstacles = scene.view::<NavMeshObstacle>().to_vec();
        let mut agent_snaps = Vec::new();
        for aid in agents {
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
        let mut obstacle_snaps = Vec::new();
        for oid in obstacles {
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
        let grid_3d = use_grid.then(|| SpatialGrid2D::build(&agent_snaps, &obstacle_snaps, false));
        let grid_2d = (use_grid && self.meshes.iter().any(|m| m.data.is_2d()))
            .then(|| SpatialGrid2D::build(&agent_snaps, &obstacle_snaps, true));
        if agent_snaps.len() >= 4 && !cfg!(target_os = "emscripten") {
            type NavJob = std::sync::Mutex<(NavMeshAgent, Option<Vec3>, Option<Quat>)>;
            let jobs: Vec<NavJob> = agent_snaps
                .iter()
                .map(|s| {
                    let agent = scene.get_as_mut::<NavMeshAgent>(s.id).map(std::mem::take).unwrap_or_default();
                    std::sync::Mutex::new((agent, None, None))
                })
                .collect();
            zengine_platform::JobSystem::get().parallel_for(jobs.len(), |i| {
                let mut g = jobs[i].lock().unwrap_or_else(|e| e.into_inner());
                let (np, nr) = self.move_agent_pure(
                    i,
                    &mut g.0,
                    dt,
                    &agent_snaps,
                    &obstacle_snaps,
                    grid_3d.as_ref(),
                    grid_2d.as_ref(),
                    areas,
                );
                g.1 = np;
                g.2 = nr;
            });
            for (s, job) in agent_snaps.iter().zip(jobs) {
                let (agent, new_pos, new_rot) = job.into_inner().unwrap_or_else(|e| e.into_inner());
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
                let (new_pos, new_rot) = self.move_agent_pure(
                    i,
                    &mut a,
                    dt,
                    &agent_snaps,
                    &obstacle_snaps,
                    grid_3d.as_ref(),
                    grid_2d.as_ref(),
                    areas,
                );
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
    }

    fn update_links(&mut self, scene: &Scene) {
        self.links.clear();
        self.link_from.clear();
        self.link_from.resize_with(self.meshes.len(), FastMap::default);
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
    }

    fn update_carving(&mut self, scene: &mut Scene) {
        let obstacles = scene.view::<NavMeshObstacle>().to_vec();
        let state = |scene: &Scene, oid: ObjectId| {
            let e = scene.component(oid)?;
            let o = scene.get_as::<NavMeshObstacle>(oid)?;
            let active = e.enabled && o.carve && scene.active_in_hierarchy(e.owner);
            Some((e.owner, active, scene.position(e.owner), scene.rotation(e.owner)))
        };
        let mut dirty = false;
        for &oid in &obstacles {
            let (Some((_, active, p, r)), Some(o)) = (state(scene, oid), scene.get_as::<NavMeshObstacle>(oid)) else {
                continue;
            };
            let c = o.carved_rot;
            if active != o.carved
                || (active
                    && ((p - o.carved_at).length() > o.move_threshold
                        || (r.x * c.x + r.y * c.y + r.z * c.z + r.w * c.w).abs() < 0.9995))
            {
                dirty = true;
            }
        }
        if !dirty {
            return;
        }
        for m in &mut self.meshes {
            m.blocked.fill(0);
        }
        for &oid in &obstacles {
            let Some((go, active, p, r)) = state(scene, oid) else { continue };
            let mw = scene.local_to_world(go);
            let Some(o) = scene.get_as_mut::<NavMeshObstacle>(oid) else { continue };
            o.carved = active;
            o.carved_at = p;
            o.carved_rot = r;
            if !o.carved {
                continue;
            }
            let h = if o.shape == 1 { o.size * 0.5 } else { Vec3::new(o.size.x * 0.5, o.size.y * 0.5, o.size.x * 0.5) };
            let mut bmin = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
            let mut bmax = Vec3::new(-f32::MAX, -f32::MAX, -f32::MAX);
            for i in 0..8 {
                let q = mw.transform_point(box_corner(o.center, h, i));
                bmin = bmin.min(q);
                bmax = bmax.max(q);
            }
            for m in &mut self.meshes {
                let d = &*m.data;
                let r = d.settings.agent_radius;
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
                            if d.is_2d() {
                                if y >= bmin.z - 0.5 && y <= bmax.z + 0.5 {
                                    m.blocked[s] = 1;
                                }
                            } else if y <= bmax.y && y + d.settings.agent_height >= bmin.y {
                                m.blocked[s] = 1;
                            }
                        }
                    }
                }
            }
        }
        self.carve_version = self.carve_version.wrapping_add(1);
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
        // Repath when carving changed the mesh.
        if a.has_destination && a.auto_repath && a.path_version != self.carve_version && !a.corners.is_empty() {
            let dest = a.destination;
            self.set_destination_from(a, snap.pos, dest, areas);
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
            let remaining = a.corners[a.corner as usize..].windows(2).fold(dist, |r, w| r + d.planar_len(w[1] - w[0]));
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
                if !grid.obstacle_cells.is_empty() {
                    let or = a.radius + grid.max_obstacle_r + 0.2;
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
