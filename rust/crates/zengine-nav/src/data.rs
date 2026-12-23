//! Baked navmesh data: columns of walkable spans on a regular grid, their neighbour links and the `.navmesh` JSON
//! format (C++ `NavMeshData`).

use serde_json::{Map, json};
use zengine_core::{Json, ObjectId, base64};
use zengine_math::{Aabb, Vec3};

use crate::NavBuildSettings;

/// Neighbour directions: E, NE, N, NW, W, SW, S, SE.
pub(crate) const DX: [i32; 8] = [1, 1, 0, -1, -1, -1, 0, 1];
pub(crate) const DZ: [i32; 8] = [0, 1, 1, 1, 0, -1, -1, -1];

pub(crate) fn dir_of(dx: i32, dz: i32) -> Option<usize> {
    (0..8).find(|&d| DX[d] == dx && DZ[d] == dz)
}

/// A walkable cell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavSpan {
    /// Floor height.
    pub y: f32,
    /// Height of the obstacle above the floor.
    pub top: f32,
    pub area: u8,
}

#[derive(Clone, Debug, Default)]
pub struct NavMeshData {
    pub settings: NavBuildSettings,
    /// Grid corner (min x, min z) and the bottom of the rasterized volume.
    pub origin: Vec3,
    pub width: i32,
    pub depth: i32,
    pub cell: f32,
    /// `width * depth + 1` offsets into `spans`.
    pub columns: Vec<u32>,
    pub spans: Vec<NavSpan>,
    /// 8 per span: neighbour in E, NE, N, NW, W, SW, S, SE (-1 = none).
    pub links: Vec<i32>,
    pub span_x: Vec<i32>,
    pub span_z: Vec<i32>,
    /// GameObject of the NavMeshSurface that baked it.
    pub surface: ObjectId,
}

impl NavMeshData {
    /// An empty grid (C++ default: cell 0.2).
    pub fn new() -> Self {
        Self { cell: 0.2, ..Default::default() }
    }

    /// Builds only the 4 orthogonal neighbour links (E, N, W, S) for erosion during bake without allocating
    /// full 8-direction links and `span_x`/`span_z` twice.
    pub(crate) fn build_ortho_links(&self) -> Vec<[i32; 4]> {
        let (step, height) = (self.settings.step_height, self.settings.agent_height);
        let n = self.spans.len();
        let mut span_x = vec![0i32; n];
        let mut span_z = vec![0i32; n];
        for z in 0..self.depth {
            for x in 0..self.width {
                let c = self.column(x, z);
                for s in self.columns[c]..self.columns[c + 1] {
                    span_x[s as usize] = x;
                    span_z[s as usize] = z;
                }
            }
        }
        let mut ortho = vec![[-1i32; 4]; n];
        let connect = |s: usize, nx: i32, nz: i32| -> i32 {
            if !self.in_grid(nx, nz) {
                return -1;
            }
            let nc = self.column(nx, nz);
            let (mut best, mut best_dy) = (-1, f32::MAX);
            let b = &self.spans[s];
            for t in self.columns[nc]..self.columns[nc + 1] {
                let a = &self.spans[t as usize];
                let dy = (a.y - b.y).abs();
                if dy > step {
                    continue;
                }
                let clearance = a.top.min(b.top) - a.y.max(b.y);
                if clearance < height {
                    continue;
                }
                if dy < best_dy {
                    best_dy = dy;
                    best = t as i32;
                }
            }
            best
        };
        const ORTHO_DX: [i32; 4] = [1, 0, -1, 0];
        const ORTHO_DZ: [i32; 4] = [0, 1, 0, -1];
        if n >= 4096 && !cfg!(target_os = "emscripten") {
            const CHUNK: usize = 1024;
            let chunks = n.div_ceil(CHUNK);
            let out_ptr = ortho.as_mut_ptr() as usize;
            let sx = &span_x;
            let sz = &span_z;
            zengine_platform::JobSystem::get().parallel_for(chunks, |ci| {
                let begin = ci * CHUNK;
                let end = (begin + CHUNK).min(n);
                for s in begin..end {
                    let row = unsafe { &mut *(out_ptr as *mut [i32; 4]).add(s) };
                    for d in 0..4 {
                        row[d] = connect(s, sx[s] + ORTHO_DX[d], sz[s] + ORTHO_DZ[d]);
                    }
                }
            });
        } else {
            for s in 0..n {
                for d in 0..4 {
                    ortho[s][d] = connect(s, span_x[s] + ORTHO_DX[d], span_z[s] + ORTHO_DZ[d]);
                }
            }
        }
        ortho
    }

    /// Rebuilds `links` / `span_x` / `span_z` from `columns` + `spans` (after loading or erosion).
    pub fn build_links(&mut self) {
        let (step, height) = (self.settings.step_height, self.settings.agent_height);
        let n = self.spans.len();
        self.links = vec![-1; n * 8];
        self.span_x = vec![0; n];
        self.span_z = vec![0; n];
        for z in 0..self.depth {
            for x in 0..self.width {
                let c = self.column(x, z);
                for s in self.columns[c]..self.columns[c + 1] {
                    self.span_x[s as usize] = x;
                    self.span_z[s as usize] = z;
                }
            }
        }
        let connect = |d: &NavMeshData, s: usize, nx: i32, nz: i32| -> i32 {
            if !d.in_grid(nx, nz) {
                return -1;
            }
            let nc = d.column(nx, nz);
            let (mut best, mut best_dy) = (-1, f32::MAX);
            let b = &d.spans[s];
            for t in d.columns[nc]..d.columns[nc + 1] {
                let a = &d.spans[t as usize];
                let dy = (a.y - b.y).abs();
                if dy > step {
                    continue;
                }
                let clearance = a.top.min(b.top) - a.y.max(b.y);
                if clearance < height {
                    continue;
                }
                if dy < best_dy {
                    best_dy = dy;
                    best = t as i32;
                }
            }
            best
        };
        if n >= 4096 && !cfg!(target_os = "emscripten") {
            const CHUNK: usize = 1024;
            let chunks = n.div_ceil(CHUNK);
            let mut links = std::mem::take(&mut self.links);
            let links_ptr = links.as_mut_ptr() as usize;
            let data_ref: &NavMeshData = self;
            zengine_platform::JobSystem::get().parallel_for(chunks, |ci| {
                let begin = ci * CHUNK;
                let end = (begin + CHUNK).min(n);
                for s in begin..end {
                    let row = unsafe { std::slice::from_raw_parts_mut((links_ptr as *mut i32).add(s * 8), 8) };
                    for d in (0..8).step_by(2) {
                        row[d] = connect(data_ref, s, data_ref.span_x[s] + DX[d], data_ref.span_z[s] + DZ[d]);
                    }
                    // Diagonals depend only on this span's own orthogonal links, already computed above.
                    for d in (1..8).step_by(2) {
                        let (a, b) = (row[d - 1], row[(d + 1) & 7]);
                        if a >= 0 && b >= 0 {
                            row[d] = connect(data_ref, s, data_ref.span_x[s] + DX[d], data_ref.span_z[s] + DZ[d]);
                        }
                    }
                }
            });
            self.links = links;
        } else {
            for s in 0..n {
                for d in (0..8).step_by(2) {
                    self.links[s * 8 + d] = connect(self, s, self.span_x[s] + DX[d], self.span_z[s] + DZ[d]);
                }
                for d in (1..8).step_by(2) {
                    let (a, b) = (self.links[s * 8 + (d - 1)], self.links[s * 8 + ((d + 1) & 7)]);
                    if a >= 0 && b >= 0 {
                        self.links[s * 8 + d] = connect(self, s, self.span_x[s] + DX[d], self.span_z[s] + DZ[d]);
                    }
                }
            }
        }
    }

    /// True when this navmesh lies in the 2D XY plane (grid axes X/Y, `span.y` stores plane Z).
    pub fn is_2d(&self) -> bool {
        self.settings.is_2d
    }

    /// Surface normal of the navigation plane (`+Y` in 3D XZ, `-Z` in 2D XY).
    pub fn normal(&self) -> Vec3 {
        if self.settings.is_2d { Vec3::new(0.0, 0.0, -1.0) } else { Vec3::UP }
    }

    /// Continuous grid coordinates `(gx, gz)` for world point `p` (X/Z in 3D, X/Y in 2D).
    pub fn grid_coords(&self, p: Vec3) -> (f32, f32) {
        if self.settings.is_2d {
            ((p.x - self.origin.x) / self.cell, (p.y - self.origin.y) / self.cell)
        } else {
            ((p.x - self.origin.x) / self.cell, (p.z - self.origin.z) / self.cell)
        }
    }

    /// Coordinate along the normal axis (`p.y` in 3D, `p.z` in 2D).
    pub fn height_of(&self, p: Vec3) -> f32 {
        if self.settings.is_2d { p.z } else { p.y }
    }

    /// Planar distance of vector `v` (XZ in 3D, XY in 2D).
    pub fn planar_len(&self, v: Vec3) -> f32 {
        if self.settings.is_2d { (v.x * v.x + v.y * v.y).sqrt() } else { (v.x * v.x + v.z * v.z).sqrt() }
    }

    /// Projects `p` onto a span's surface plane (`span_h` = `span.y`).
    pub fn on_plane(&self, p: Vec3, span_h: f32) -> Vec3 {
        if self.settings.is_2d { Vec3::new(p.x, p.y, span_h) } else { Vec3::new(p.x, span_h, p.z) }
    }

    /// Span under/near a position: within `vertical` of its floor/plane. -1 when there is none.
    pub fn span_at(&self, p: Vec3, vertical: f32) -> i32 {
        if self.width <= 0 {
            return -1;
        }
        let (gx, gz) = self.grid_coords(p);
        let (x, z) = (gx.floor() as i32, gz.floor() as i32);
        if !self.in_grid(x, z) {
            return -1;
        }
        let c = self.column(x, z);
        let h = self.height_of(p);
        let (mut best, mut best_dy) = (-1, f32::MAX);
        for s in self.columns[c]..self.columns[c + 1] {
            let dy = (h - self.spans[s as usize].y).abs();
            if dy <= vertical && dy < best_dy {
                best_dy = dy;
                best = s as i32;
            }
        }
        best
    }

    /// Centre of a span's cell at its floor height (3D XZ) or plane Z (2D XY).
    pub fn span_position(&self, s: i32) -> Vec3 {
        let s = s as usize;
        if self.settings.is_2d {
            Vec3::new(
                self.origin.x + (self.span_x[s] as f32 + 0.5) * self.cell,
                self.origin.y + (self.span_z[s] as f32 + 0.5) * self.cell,
                self.spans[s].y,
            )
        } else {
            Vec3::new(
                self.origin.x + (self.span_x[s] as f32 + 0.5) * self.cell,
                self.spans[s].y,
                self.origin.z + (self.span_z[s] as f32 + 0.5) * self.cell,
            )
        }
    }

    pub fn in_grid(&self, x: i32, z: i32) -> bool {
        x >= 0 && z >= 0 && x < self.width && z < self.depth
    }

    pub fn column(&self, x: i32, z: i32) -> usize {
        (z * self.width + x) as usize
    }

    pub fn bounds(&self) -> Aabb {
        let mut b = Aabb::default();
        if self.spans.is_empty() {
            return b;
        }
        let (mut lo, mut hi) = (f32::MAX, -f32::MAX);
        for s in &self.spans {
            lo = lo.min(s.y);
            hi = hi.max(s.y);
        }
        if self.settings.is_2d {
            b.encapsulate_point(Vec3::new(self.origin.x, self.origin.y, lo));
            b.encapsulate_point(Vec3::new(
                self.origin.x + self.width as f32 * self.cell,
                self.origin.y + self.depth as f32 * self.cell,
                hi,
            ));
        } else {
            b.encapsulate_point(Vec3::new(self.origin.x, lo, self.origin.z));
            b.encapsulate_point(Vec3::new(
                self.origin.x + self.width as f32 * self.cell,
                hi,
                self.origin.z + self.depth as f32 * self.cell,
            ));
        }
        b
    }

    /// The `.navmesh` document: settings, grid, and base64 of the column offsets (u32 LE) and the spans
    /// (9 bytes each: y, top as f32 LE, then the area).
    pub fn to_json(&self) -> Json {
        let s = &self.settings;
        let mut j = Map::new();
        j.insert("format".into(), json!("zengine.navmesh"));
        j.insert("version".into(), json!(1));
        let mut st = Map::new();
        st.insert("agentRadius".into(), json!(s.agent_radius));
        st.insert("agentHeight".into(), json!(s.agent_height));
        st.insert("maxSlope".into(), json!(s.max_slope));
        st.insert("stepHeight".into(), json!(s.step_height));
        st.insert("cellSize".into(), json!(s.cell_size));
        st.insert("cellHeight".into(), json!(s.cell_height));
        if s.is_2d {
            st.insert("is2D".into(), json!(true));
        }
        j.insert("settings".into(), Json::Object(st));
        j.insert("origin".into(), json!([self.origin.x, self.origin.y, self.origin.z]));
        j.insert("width".into(), json!(self.width));
        j.insert("depth".into(), json!(self.depth));
        j.insert("cell".into(), json!(self.cell));
        let cols: Vec<u8> = self.columns.iter().flat_map(|c| c.to_le_bytes()).collect();
        j.insert("columns".into(), json!(base64::encode(&cols)));
        let mut packed = Vec::with_capacity(self.spans.len() * 9);
        for sp in &self.spans {
            packed.extend_from_slice(&sp.y.to_le_bytes());
            packed.extend_from_slice(&sp.top.to_le_bytes());
            packed.push(sp.area);
        }
        j.insert("spans".into(), json!(base64::encode(&packed)));
        Json::Object(j)
    }

    /// Parses a `.navmesh` document and rebuilds the links. `None` when the format or the sizes do not match.
    pub fn from_json(j: &Json) -> Option<NavMeshData> {
        if !j.is_object() || j.get("format").and_then(Json::as_str) != Some("zengine.navmesh") {
            return None;
        }
        let f = |o: Option<&Json>, key: &str, def: f32| {
            o.and_then(|o| o.get(key)).and_then(Json::as_f64).map_or(def, |v| v as f32)
        };
        let i = |key: &str| j.get(key).and_then(Json::as_i64).map_or(0, |v| v as i32);
        let s = j.get("settings");
        let mut d = NavMeshData::new();
        d.settings = NavBuildSettings {
            agent_radius: f(s, "agentRadius", 0.5),
            agent_height: f(s, "agentHeight", 2.0),
            max_slope: f(s, "maxSlope", 45.0),
            step_height: f(s, "stepHeight", 0.4),
            cell_size: f(s, "cellSize", 0.0),
            cell_height: f(s, "cellHeight", 0.05),
            is_2d: s.and_then(|o| o.get("is2D")).and_then(Json::as_bool).unwrap_or(false),
        };
        if let Some(o) = j.get("origin").and_then(Json::as_array).filter(|o| o.len() == 3) {
            let c = |k: usize| o[k].as_f64().unwrap_or(0.0) as f32;
            d.origin = Vec3::new(c(0), c(1), c(2));
        }
        d.width = i("width");
        d.depth = i("depth");
        d.cell = f(Some(j), "cell", 0.2);
        let text = |key: &str| j.get(key).and_then(Json::as_str).unwrap_or_default();
        let (cols, packed) = (base64::decode(text("columns")), base64::decode(text("spans")));
        if d.width < 0
            || d.depth < 0
            || cols.len() != (d.width as usize * d.depth as usize + 1) * 4
            || packed.len() % 9 != 0
        {
            return None;
        }
        d.columns = cols.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
        d.spans = packed
            .as_chunks::<9>()
            .0
            .iter()
            .map(|c| NavSpan {
                y: f32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                top: f32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                area: c[8],
            })
            .collect();
        // C++ only checks the last offset; decreasing offsets would index out of bounds here.
        if d.columns.last().copied() != Some(d.spans.len() as u32) || d.columns.windows(2).any(|w| w[0] > w[1]) {
            return None;
        }
        d.build_links();
        Some(d)
    }
}
