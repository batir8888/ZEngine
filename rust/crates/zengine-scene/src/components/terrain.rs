//! Height-field terrain.

use zengine_core::base64;
use zengine_math::{Vec2, Vec3, clamp, lerp};

use crate::{Component, describe_fields, p, p_asset};

/// A grayscale heightmap image used to initialise empty terrain (RGBA8, the red channel is read).
#[derive(Clone, Copy, Debug)]
pub struct HeightmapImage<'a> {
    pub width: i32,
    pub height: i32,
    pub rgba: &'a [u8],
}

/// Render + collision geometry of a terrain, in local space (built by [`Terrain::build_geometry`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainGeometry {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// Normalized `0..1` terrain coordinates for splatmap sampling.
    pub uv1: Vec<Vec2>,
    pub indices: Vec<u32>,
}

/// Terrain neighbor edge indices for [`Terrain::build_lod_geometry`] and border stitching.
pub const TERRAIN_EDGE_NEG_X: usize = 0;
pub const TERRAIN_EDGE_POS_X: usize = 1;
pub const TERRAIN_EDGE_NEG_Z: usize = 2;
pub const TERRAIN_EDGE_POS_Z: usize = 3;

/// Optional adjacent terrain tiles used for seamless edge height stitching and cross-tile normal calculation.
#[derive(Clone, Copy, Debug, Default)]
pub struct TerrainNeighbors<'a> {
    pub neg_x: Option<&'a Terrain>,
    pub pos_x: Option<&'a Terrain>,
    pub neg_z: Option<&'a Terrain>,
    pub pos_z: Option<&'a Terrain>,
}

/// Height-field terrain: a grid mesh whose heights can be sculpted in the editor, with optional 4-layer PBR
/// splatmap blending (R, G, B, A channels select layers 0..3 when `splatmap` is set).
#[derive(Clone, Debug)]
pub struct Terrain {
    /// Vertices per side.
    pub resolution: i32,
    /// Extent in world units; heights span 0..size.y.
    pub size: Vec3,
    pub material: String,
    /// Optional grayscale texture used to initialise empty terrain.
    pub heightmap: String,
    /// Texture tiles across the terrain.
    pub uv_repeat: f32,
    /// Optional RGBA splatmap texture blending up to 4 PBR layers (empty: use single `material`).
    pub splatmap: String,
    /// Albedo textures for splatmap layers 0..3.
    pub layer_albedo: [String; 4],
    /// Normal map textures for splatmap layers 0..3 (optional; flat normal when empty).
    pub layer_normal: [String; 4],
    /// UV tile repeats per layer across the full terrain.
    pub layer_tile: [f32; 4],
    /// Roughness per layer (0..1).
    pub layer_roughness: [f32; 4],
    /// Metallic per layer (0..1).
    pub layer_metallic: [f32; 4],
    /// Anti-tiling stochastic rotation/offset strength (0 = disabled, 1 = full).
    pub anti_tiling: f32,
    /// Secondary macro UV scale relative to layer tiling (breaks long-range repetition).
    pub macro_scale: f32,
    /// Macro/micro albedo blend strength (0 = disabled, 1 = strong).
    pub macro_strength: f32,
    /// Slope-based layer blend strength (0 = disabled, 1 = full).
    pub slope_blend: f32,
    /// Slope factor (1 - normal.y) where slope blending begins.
    pub slope_start: f32,
    /// Slope factor (1 - normal.y) where slope blending reaches full strength.
    pub slope_end: f32,
    /// Splat layer index (0..3) blended onto steep slopes (default 2).
    pub slope_layer: i32,
    /// Altitude/height-based layer blend strength (0 = disabled, 1 = full).
    pub height_blend: f32,
    /// Normalized terrain height (0..1 of `size.y`) where altitude blending begins.
    pub height_start: f32,
    /// Normalized terrain height (0..1 of `size.y`) where altitude blending reaches full strength.
    pub height_end: f32,
    /// Splat layer index (0..3) blended at high altitudes (default 3).
    pub height_layer: i32,
    /// Grid tile coordinate along +X (used for tiled terrain stitching and geomipmap neighbor matching).
    pub tile_x: i32,
    /// Grid tile coordinate along +Z (used for tiled terrain stitching and geomipmap neighbor matching).
    pub tile_z: i32,
    /// Logical tile group identifier shared by adjacent terrain tiles.
    pub tile_group: String,
    /// World distance where geomipmap steps from LOD 0 to LOD 1 (doubles per level; `<= 0` disables LOD switching).
    pub lod_distance: f32,
    /// Serialized height data (base64 of little-endian uint16 samples).
    pub heights: String,

    // Runtime.
    /// resolution * resolution samples, row-major (z rows).
    pub data: Vec<u16>,
    // The renderer keeps the built mesh (C++ `std::shared_ptr<Mesh> mesh`); see `build_geometry`.
    pub mesh_dirty: bool,
    pub revision: u32,
    pub encoded_revision: u32,
}

impl Default for Terrain {
    fn default() -> Self {
        Self {
            resolution: 129,
            size: Vec3::new(100.0, 30.0, 100.0),
            material: "builtin:Green".into(),
            heightmap: String::new(),
            uv_repeat: 25.0,
            splatmap: String::new(),
            layer_albedo: Default::default(),
            layer_normal: Default::default(),
            layer_tile: [20.0, 20.0, 20.0, 20.0],
            layer_roughness: [0.85, 0.80, 0.78, 0.72],
            layer_metallic: [0.0; 4],
            anti_tiling: 0.0,
            macro_scale: 0.15,
            macro_strength: 0.0,
            slope_blend: 0.0,
            slope_start: 0.35,
            slope_end: 0.65,
            slope_layer: 2,
            height_blend: 0.0,
            height_start: 0.6,
            height_end: 0.85,
            height_layer: 3,
            tile_x: 0,
            tile_z: 0,
            tile_group: String::new(),
            lod_distance: 120.0,
            heights: String::new(),
            data: Vec::new(),
            mesh_dirty: true,
            revision: 0,
            encoded_revision: u32::MAX,
        }
    }
}

impl Component for Terrain {
    fn type_name(&self) -> &'static str {
        "Terrain"
    }
    describe_fields!(self, ar => {
        let old_res = self.resolution;
        int(p("resolution"), self.resolution);
        vector(p("size"), self.size);
        asset_ref(p_asset("material", "Material"), self.material);
        asset_ref(p_asset("heightmap", "Texture"), self.heightmap);
        float(p("uvRepeat"), self.uv_repeat);
        asset_ref(p_asset("splatmap", "Texture"), self.splatmap);
        const ALBEDO_KEYS: [&str; 4] = ["layer0Albedo", "layer1Albedo", "layer2Albedo", "layer3Albedo"];
        const NORMAL_KEYS: [&str; 4] = ["layer0Normal", "layer1Normal", "layer2Normal", "layer3Normal"];
        const TILE_KEYS: [&str; 4] = ["layer0Tile", "layer1Tile", "layer2Tile", "layer3Tile"];
        const ROUGH_KEYS: [&str; 4] = ["layer0Roughness", "layer1Roughness", "layer2Roughness", "layer3Roughness"];
        const METAL_KEYS: [&str; 4] = ["layer0Metallic", "layer1Metallic", "layer2Metallic", "layer3Metallic"];
        for i in (0..4) {
            asset_ref(p_asset(ALBEDO_KEYS[i], "Texture"), self.layer_albedo[i]);
            asset_ref(p_asset(NORMAL_KEYS[i], "Texture"), self.layer_normal[i]);
            float(p(TILE_KEYS[i]), self.layer_tile[i]);
            float(p(ROUGH_KEYS[i]), self.layer_roughness[i]);
            float(p(METAL_KEYS[i]), self.layer_metallic[i]);
        };
        float(p("antiTiling"), self.anti_tiling);
        float(p("macroScale"), self.macro_scale);
        float(p("macroStrength"), self.macro_strength);
        float(p("slopeBlend"), self.slope_blend);
        float(p("slopeStart"), self.slope_start);
        float(p("slopeEnd"), self.slope_end);
        int(p("slopeLayer"), self.slope_layer);
        float(p("heightBlend"), self.height_blend);
        float(p("heightStart"), self.height_start);
        float(p("heightEnd"), self.height_end);
        int(p("heightLayer"), self.height_layer);
        int(p("tileX"), self.tile_x);
        int(p("tileZ"), self.tile_z);
        text(p("tileGroup"), self.tile_group);
        float(p("lodDistance"), self.lod_distance);
        custom {
            read => {
                let _ = old_res;
                if self.encoded_revision != self.revision && !self.data.is_empty() {
                    let bytes: Vec<u8> = self.data.iter().flat_map(|v| v.to_le_bytes()).collect();
                    let encoded = base64::encode(&bytes);
                    ar.text(&p("heights").hidden(), &encoded);
                } else {
                    ar.text(&p("heights").hidden(), &self.heights);
                }
            },
            write => {
                if !ar.reading() && self.encoded_revision != self.revision && !self.data.is_empty() {
                    let bytes: Vec<u8> = self.data.iter().flat_map(|v| v.to_le_bytes()).collect();
                    self.heights = base64::encode(&bytes);
                    self.encoded_revision = self.revision;
                }
                ar.text(&p("heights").hidden(), &mut self.heights);
            }
        };
        on_read {
            self.resolution = self.resolution.clamp(3, 513);
            self.anti_tiling = self.anti_tiling.clamp(0.0, 1.0);
            self.macro_scale = self.macro_scale.max(1e-3);
            self.macro_strength = self.macro_strength.clamp(0.0, 1.0);
            self.slope_blend = self.slope_blend.clamp(0.0, 1.0);
            self.slope_start = self.slope_start.clamp(0.0, 1.0);
            self.slope_end = self.slope_end.clamp(0.0, 1.0);
            self.slope_layer = self.slope_layer.clamp(0, 3);
            self.height_blend = self.height_blend.clamp(0.0, 1.0);
            self.height_start = self.height_start.clamp(0.0, 1.0);
            self.height_end = self.height_end.clamp(0.0, 1.0);
            self.height_layer = self.height_layer.clamp(0, 3);
            self.lod_distance = self.lod_distance.max(0.0);
            if self.resolution != old_res || !self.heights.is_empty() {
                // New serialized data: rebuild from it on next use.
                self.data.clear();
                self.encoded_revision = u32::MAX;
            }
            self.mesh_dirty = true;
            self.revision = self.revision.wrapping_add(1);
        };
    });
}

impl Terrain {
    fn n(&self) -> usize {
        self.resolution as usize * self.resolution as usize
    }

    /// Decodes `heights`, or makes flat terrain. Terrain initialised from a heightmap texture goes through
    /// [`Terrain::ensure_data_with`] (the asset database lives above this crate).
    pub fn ensure_data(&mut self) {
        self.ensure_data_with(None);
    }

    /// Decodes `heights` / initialises from `heightmap` (the loaded `self.heightmap` texture) / flat.
    pub fn ensure_data_with(&mut self, heightmap: Option<HeightmapImage<'_>>) {
        let n = self.n();
        if self.data.len() == n {
            return;
        }
        self.data.clear();
        self.data.resize(n, 0);
        if !self.heights.is_empty() {
            let raw = base64::decode(&self.heights);
            if raw.len() == n * 2 {
                for (d, b) in self.data.iter_mut().zip(raw.as_chunks::<2>().0) {
                    *d = u16::from_le_bytes(*b);
                }
                return;
            }
        }
        if !self.heightmap.is_empty()
            && let Some(tex) = heightmap
            && tex.width > 0
            && tex.height > 0
            && tex.rgba.len() >= tex.width as usize * tex.height as usize * 4
        {
            let res = self.resolution;
            for j in 0..res {
                for i in 0..res {
                    let x = (tex.width - 1).min(i * tex.width / res);
                    let y = (tex.height - 1).min(j * tex.height / res);
                    let g = tex.rgba[(y as usize * tex.width as usize + x as usize) * 4];
                    self.data[j as usize * res as usize + i as usize] = g as u16 * 257;
                }
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn sample(&self, i: i32, j: i32) -> f32 {
        self.data[j as usize * self.resolution as usize + i as usize] as f32 / 65535.0 * self.size.y
    }

    fn sample_edge_raw(&self, u: i32, max_u: i32, getter: impl Fn(&Terrain, i32, i32) -> u16) -> u16 {
        let n = self.resolution;
        if max_u <= 0 || n <= 1 {
            return getter(self, 0, 0);
        }
        let f = (u as f32 / max_u as f32).clamp(0.0, 1.0) * (n - 1) as f32;
        let i0 = (f.floor() as i32).clamp(0, n - 1);
        let i1 = (i0 + 1).min(n - 1);
        let t = f - i0 as f32;
        let h0 = getter(self, i0, i0) as f32;
        let h1 = getter(self, i1, i1) as f32;
        lerp(h0, h1, t).round().clamp(0.0, 65535.0) as u16
    }

    /// Samples a height (in world units) along a neighbor's row/column, supporting mismatched resolutions via linear
    /// interpolation.
    fn sample_neighbor_height(nb: &Terrain, i_norm: f32, j_norm: f32, inner_offset: (i32, i32)) -> f32 {
        if nb.data.len() != nb.n() {
            return 0.0;
        }
        let n = nb.resolution;
        let (fx, fz) = if inner_offset.0 != 0 {
            let ci = if inner_offset.0 < 0 { n - 2 } else { 1 }.clamp(0, n - 1) as f32;
            (ci, j_norm.clamp(0.0, 1.0) * (n - 1) as f32)
        } else {
            let cj = if inner_offset.1 < 0 { n - 2 } else { 1 }.clamp(0, n - 1) as f32;
            (i_norm.clamp(0.0, 1.0) * (n - 1) as f32, cj)
        };
        let i0 = (fx.floor() as i32).clamp(0, n - 2);
        let j0 = (fz.floor() as i32).clamp(0, n - 2);
        let tx = fx - i0 as f32;
        let tz = fz - j0 as f32;
        let h0 = lerp(nb.sample(i0, j0), nb.sample(i0 + 1, j0), tx);
        let h1 = lerp(nb.sample(i0, j0 + 1), nb.sample(i0 + 1, j0 + 1), tx);
        lerp(h0, h1, tz)
    }

    /// Maximum geomipmap LOD level for this terrain (keeps at least a 2x2 quad grid and divides `resolution - 1`).
    pub fn max_lod(&self) -> u32 {
        let cells = (self.resolution - 1).max(0) as u32;
        if cells < 4 {
            return 0;
        }
        let mut lod = 0u32;
        while cells.is_multiple_of(1u32 << (lod + 1)) && cells / (1u32 << (lod + 1)) >= 2 {
            lod += 1;
        }
        lod
    }

    /// Selects a geomipmap LOD level based on distance from the camera to this tile.
    pub fn choose_lod(&self, distance: f32) -> u32 {
        if self.lod_distance <= 0.0 || !distance.is_finite() {
            return 0;
        }
        let max_l = self.max_lod();
        let mut lod = 0u32;
        let mut threshold = self.lod_distance;
        while lod < max_l && distance > threshold {
            lod += 1;
            threshold *= 2.0;
        }
        lod
    }

    /// Marks this terrain as changed after direct height buffer modifications.
    fn mark_modified(&mut self) {
        self.mesh_dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Symmetrically averages shared edge heights between `self` and any provided adjacent neighbor tiles so borders
    /// match exactly without vertical cracks.
    pub fn stitch_borders(
        &mut self,
        neg_x: Option<&mut Terrain>,
        pos_x: Option<&mut Terrain>,
        neg_z: Option<&mut Terrain>,
        pos_z: Option<&mut Terrain>,
    ) {
        self.ensure_data();
        let n = self.resolution as usize;

        if let Some(nb) = neg_x {
            nb.ensure_data();
            let nb_n = nb.resolution as usize;
            let (mut self_changed, mut nb_changed) = (false, false);
            if n == nb_n {
                for j in 0..n {
                    let a = self.data[j * n];
                    let b = nb.data[j * nb_n + (nb_n - 1)];
                    let avg = ((a as u32 + b as u32) / 2) as u16;
                    if a != avg {
                        self.data[j * n] = avg;
                        self_changed = true;
                    }
                    if b != avg {
                        nb.data[j * nb_n + (nb_n - 1)] = avg;
                        nb_changed = true;
                    }
                }
            } else {
                for j in 0..n {
                    let v = nb.sample_edge_raw(j as i32, (n - 1) as i32, |t, _, jj| {
                        let tn = t.resolution as usize;
                        t.data[jj as usize * tn + (tn - 1)]
                    });
                    if self.data[j * n] != v {
                        self.data[j * n] = v;
                        self_changed = true;
                    }
                }
            }
            if self_changed {
                self.mark_modified();
            }
            if nb_changed {
                nb.mark_modified();
            }
        }

        if let Some(nb) = pos_x {
            nb.ensure_data();
            let nb_n = nb.resolution as usize;
            let (mut self_changed, mut nb_changed) = (false, false);
            if n == nb_n {
                for j in 0..n {
                    let a = self.data[j * n + (n - 1)];
                    let b = nb.data[j * nb_n];
                    let avg = ((a as u32 + b as u32) / 2) as u16;
                    if a != avg {
                        self.data[j * n + (n - 1)] = avg;
                        self_changed = true;
                    }
                    if b != avg {
                        nb.data[j * nb_n] = avg;
                        nb_changed = true;
                    }
                }
            } else {
                for j in 0..n {
                    let v = nb.sample_edge_raw(j as i32, (n - 1) as i32, |t, _, jj| {
                        let tn = t.resolution as usize;
                        t.data[jj as usize * tn]
                    });
                    if self.data[j * n + (n - 1)] != v {
                        self.data[j * n + (n - 1)] = v;
                        self_changed = true;
                    }
                }
            }
            if self_changed {
                self.mark_modified();
            }
            if nb_changed {
                nb.mark_modified();
            }
        }

        if let Some(nb) = neg_z {
            nb.ensure_data();
            let nb_n = nb.resolution as usize;
            let (mut self_changed, mut nb_changed) = (false, false);
            if n == nb_n {
                for i in 0..n {
                    let a = self.data[i];
                    let b = nb.data[(nb_n - 1) * nb_n + i];
                    let avg = ((a as u32 + b as u32) / 2) as u16;
                    if a != avg {
                        self.data[i] = avg;
                        self_changed = true;
                    }
                    if b != avg {
                        nb.data[(nb_n - 1) * nb_n + i] = avg;
                        nb_changed = true;
                    }
                }
            } else {
                for (i, dst) in self.data.iter_mut().enumerate().take(n) {
                    let v = nb.sample_edge_raw(i as i32, (n - 1) as i32, |t, ii, _| {
                        let tn = t.resolution as usize;
                        t.data[(tn - 1) * tn + ii as usize]
                    });
                    if *dst != v {
                        *dst = v;
                        self_changed = true;
                    }
                }
            }
            if self_changed {
                self.mark_modified();
            }
            if nb_changed {
                nb.mark_modified();
            }
        }

        if let Some(nb) = pos_z {
            nb.ensure_data();
            let nb_n = nb.resolution as usize;
            let (mut self_changed, mut nb_changed) = (false, false);
            if n == nb_n {
                for i in 0..n {
                    let a = self.data[(n - 1) * n + i];
                    let b = nb.data[i];
                    let avg = ((a as u32 + b as u32) / 2) as u16;
                    if a != avg {
                        self.data[(n - 1) * n + i] = avg;
                        self_changed = true;
                    }
                    if b != avg {
                        nb.data[i] = avg;
                        nb_changed = true;
                    }
                }
            } else {
                for i in 0..n {
                    let v = nb.sample_edge_raw(i as i32, (n - 1) as i32, |t, ii, _| t.data[ii as usize]);
                    if self.data[(n - 1) * n + i] != v {
                        self.data[(n - 1) * n + i] = v;
                        self_changed = true;
                    }
                }
            }
            if self_changed {
                self.mark_modified();
            }
            if nb_changed {
                nb.mark_modified();
            }
        }
    }

    /// Copies shared boundary height samples from already-loaded read-only neighbors into `self`.
    pub fn stitch_with_neighbors(&mut self, neighbors: TerrainNeighbors<'_>) {
        self.ensure_data();
        let n = self.resolution as usize;
        let mut changed = false;

        if let Some(nb) = neighbors.neg_x
            && nb.data.len() == nb.n()
        {
            for j in 0..n {
                let v = nb.sample_edge_raw(j as i32, (n - 1) as i32, |t, _, jj| {
                    let tn = t.resolution as usize;
                    t.data[jj as usize * tn + (tn - 1)]
                });
                if self.data[j * n] != v {
                    self.data[j * n] = v;
                    changed = true;
                }
            }
        }
        if let Some(nb) = neighbors.pos_x
            && nb.data.len() == nb.n()
        {
            for j in 0..n {
                let v = nb.sample_edge_raw(j as i32, (n - 1) as i32, |t, _, jj| {
                    let tn = t.resolution as usize;
                    t.data[jj as usize * tn]
                });
                if self.data[j * n + (n - 1)] != v {
                    self.data[j * n + (n - 1)] = v;
                    changed = true;
                }
            }
        }
        if let Some(nb) = neighbors.neg_z
            && nb.data.len() == nb.n()
        {
            for (i, dst) in self.data.iter_mut().enumerate().take(n) {
                let v = nb.sample_edge_raw(i as i32, (n - 1) as i32, |t, ii, _| {
                    let tn = t.resolution as usize;
                    t.data[(tn - 1) * tn + ii as usize]
                });
                if *dst != v {
                    *dst = v;
                    changed = true;
                }
            }
        }
        if let Some(nb) = neighbors.pos_z
            && nb.data.len() == nb.n()
        {
            for i in 0..n {
                let v = nb.sample_edge_raw(i as i32, (n - 1) as i32, |t, ii, _| t.data[ii as usize]);
                if self.data[(n - 1) * n + i] != v {
                    self.data[(n - 1) * n + i] = v;
                    changed = true;
                }
            }
        }
        if changed {
            self.mark_modified();
        }
    }

    /// Stitches all adjacent terrain tiles in `tiles` that share the same `tile_group`.
    pub fn stitch_tile_group(tiles: &mut [&mut Terrain]) {
        for t in tiles.iter_mut() {
            t.ensure_data();
        }
        let len = tiles.len();
        for a in 0..len {
            for b in (a + 1)..len {
                let Ok([ta, tb]) = tiles.get_disjoint_mut([a, b]) else { continue };
                if ta.tile_group != tb.tile_group {
                    continue;
                }
                let dx = tb.tile_x - ta.tile_x;
                let dz = tb.tile_z - ta.tile_z;
                match (dx, dz) {
                    (1, 0) => ta.stitch_borders(None, Some(tb), None, None),
                    (-1, 0) => ta.stitch_borders(Some(tb), None, None, None),
                    (0, 1) => ta.stitch_borders(None, None, None, Some(tb)),
                    (0, -1) => ta.stitch_borders(None, None, Some(tb), None),
                    _ => {}
                }
            }
        }
    }

    /// Computes seamless per-vertex normals for the full grid using adjacent tile heights across edges.
    pub fn compute_seamless_normals(&mut self, neighbors: TerrainNeighbors<'_>) -> Vec<Vec3> {
        self.ensure_data();
        let n = self.resolution;
        let dx = self.size.x / (n - 1) as f32;
        let dz = self.size.z / (n - 1) as f32;
        let mut normals = Vec::with_capacity(self.n());
        let h_at = |i: i32, j: i32| -> f32 {
            let u01 = i.clamp(0, n - 1) as f32 / (n - 1) as f32;
            let v01 = j.clamp(0, n - 1) as f32 / (n - 1) as f32;
            if i < 0
                && let Some(nb) = neighbors.neg_x
            {
                return Self::sample_neighbor_height(nb, u01, v01, (-1, 0));
            }
            if i >= n
                && let Some(nb) = neighbors.pos_x
            {
                return Self::sample_neighbor_height(nb, u01, v01, (1, 0));
            }
            if j < 0
                && let Some(nb) = neighbors.neg_z
            {
                return Self::sample_neighbor_height(nb, u01, v01, (0, -1));
            }
            if j >= n
                && let Some(nb) = neighbors.pos_z
            {
                return Self::sample_neighbor_height(nb, u01, v01, (0, 1));
            }
            self.sample(i.clamp(0, n - 1), j.clamp(0, n - 1))
        };
        for j in 0..n {
            for i in 0..n {
                let nrm = Vec3::new(
                    (h_at(i - 1, j) - h_at(i + 1, j)) * dz,
                    2.0 * dx * dz,
                    (h_at(i, j - 1) - h_at(i, j + 1)) * dx,
                );
                normals.push(nrm.normalize());
            }
        }
        normals
    }

    /// (Re)builds the render + collision geometry at full LOD 0 (C++ `GetMesh`); clears `mesh_dirty`.
    pub fn build_geometry(&mut self) -> TerrainGeometry {
        let g = self.build_lod_geometry(0, [0; 4]);
        self.mesh_dirty = false;
        g
    }

    /// Builds geomipmap terrain geometry at `lod`, stitching any border facing a coarser neighbor
    /// (`neighbor_lods`: `[neg_x, pos_x, neg_z, pos_z]`) so there are no T-junction cracks.
    pub fn build_lod_geometry(&mut self, lod: u32, neighbor_lods: [u32; 4]) -> TerrainGeometry {
        self.build_lod_geometry_with_neighbors(lod, neighbor_lods, TerrainNeighbors::default())
    }

    /// Builds geomipmap terrain geometry at `lod` with both T-junction edge stitching and seamless cross-tile normals.
    pub fn build_lod_geometry_with_neighbors(
        &mut self,
        lod: u32,
        neighbor_lods: [u32; 4],
        neighbors: TerrainNeighbors<'_>,
    ) -> TerrainGeometry {
        self.ensure_data();
        let n = self.resolution;
        let max_l = self.max_lod();
        let eff_lod = lod.min(max_l);
        let step = 1i32 << eff_lod;
        let grid_n = (n - 1) / step + 1;
        let count = (grid_n * grid_n) as usize;
        let mut g = TerrainGeometry {
            positions: Vec::with_capacity(count),
            normals: Vec::with_capacity(count),
            uvs: Vec::with_capacity(count),
            uv1: Vec::with_capacity(count),
            indices: build_geomipmap_indices(n, eff_lod, neighbor_lods),
        };
        let dx = self.size.x / (n - 1) as f32;
        let dz = self.size.z / (n - 1) as f32;
        let h_at = |i: i32, j: i32| -> f32 {
            let u01 = i.clamp(0, n - 1) as f32 / (n - 1) as f32;
            let v01 = j.clamp(0, n - 1) as f32 / (n - 1) as f32;
            if i < 0
                && let Some(nb) = neighbors.neg_x
            {
                return Self::sample_neighbor_height(nb, u01, v01, (-1, 0));
            }
            if i >= n
                && let Some(nb) = neighbors.pos_x
            {
                return Self::sample_neighbor_height(nb, u01, v01, (1, 0));
            }
            if j < 0
                && let Some(nb) = neighbors.neg_z
            {
                return Self::sample_neighbor_height(nb, u01, v01, (0, -1));
            }
            if j >= n
                && let Some(nb) = neighbors.pos_z
            {
                return Self::sample_neighbor_height(nb, u01, v01, (0, 1));
            }
            self.sample(i.clamp(0, n - 1), j.clamp(0, n - 1))
        };
        for gj in 0..grid_n {
            let j = gj * step;
            for gi in 0..grid_n {
                let i = gi * step;
                g.positions.push(Vec3::new(i as f32 * dx, self.sample(i, j), j as f32 * dz));
                // Central differences across full-resolution samples preserve crisp lighting across LODs and seams.
                let nrm = Vec3::new(
                    (h_at(i - 1, j) - h_at(i + 1, j)) * dz,
                    2.0 * dx * dz,
                    (h_at(i, j - 1) - h_at(i, j + 1)) * dx,
                );
                g.normals.push(nrm.normalize());
                let u01 = i as f32 / (n - 1) as f32;
                let v01 = j as f32 / (n - 1) as f32;
                g.uvs.push(Vec2::new(u01 * self.uv_repeat, v01 * self.uv_repeat));
                g.uv1.push(Vec2::new(u01, v01));
            }
        }
        g
    }

    /// Bilinear sample in local space (world units).
    pub fn height_at_local(&mut self, x: f32, z: f32) -> f32 {
        self.ensure_data();
        let n = self.resolution;
        let fx = clamp(x / self.size.x, 0.0, 1.0) * (n - 1) as f32;
        let fz = clamp(z / self.size.z, 0.0, 1.0) * (n - 1) as f32;
        let i = (fx as i32).min(n - 2);
        let j = (fz as i32).min(n - 2);
        let tx = fx - i as f32;
        let tz = fz - j as f32;
        let h0 = lerp(self.sample(i, j), self.sample(i + 1, j), tx);
        let h1 = lerp(self.sample(i, j + 1), self.sample(i + 1, j + 1), tx);
        lerp(h0, h1, tz)
    }

    /// Brush in local space. `mode`: 0 raise (amount > 0) / lower, 1 smooth, 2 flatten to `target` (world units).
    pub fn brush(&mut self, x: f32, z: f32, radius: f32, amount: f32, mode: i32, target: f32) {
        self.ensure_data();
        let n = self.resolution;
        let dx = self.size.x / (n - 1) as f32;
        let dz = self.size.z / (n - 1) as f32;
        let i0 = 0.max(((x - radius) / dx).floor() as i32);
        let i1 = (n - 1).min(((x + radius) / dx).ceil() as i32);
        let j0 = 0.max(((z - radius) / dz).floor() as i32);
        let j1 = (n - 1).min(((z + radius) / dz).ceil() as i32);
        let size_y = self.size.y;
        let src = self.data.clone(); // smoothing reads the unmodified heights
        let at = |i: i32, j: i32| src[j as usize * n as usize + i as usize] as f32 / 65535.0 * size_y;
        for j in j0..=j1 {
            for i in i0..=i1 {
                let px = i as f32 * dx - x;
                let pz = j as f32 * dz - z;
                let d = (px * px + pz * pz).sqrt();
                if d > radius {
                    continue;
                }
                let mut falloff = 1.0 - d / radius;
                falloff = falloff * falloff * (3.0 - 2.0 * falloff); // smoothstep
                let cur = at(i, j);
                let mut next = if mode == 0 {
                    cur + amount * falloff
                } else if mode == 1 {
                    let mut sum = 0.0;
                    let mut count = 0;
                    for b in -1..=1 {
                        for a in -1..=1 {
                            sum += at((i + a).clamp(0, n - 1), (j + b).clamp(0, n - 1));
                            count += 1;
                        }
                    }
                    lerp(cur, sum / count as f32, clamp(amount.abs() * falloff, 0.0, 1.0))
                } else {
                    lerp(cur, target, clamp(amount.abs() * falloff, 0.0, 1.0))
                };
                next = clamp(next, 0.0, size_y);
                self.data[j as usize * n as usize + i as usize] =
                    (next / size_y.max(1e-4) * 65535.0).round() as i64 as u16;
            }
        }
        self.mesh_dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }
}

/// Builds a geomipmap index buffer for a terrain of `resolution` samples per side at `lod`, stitching any boundary
/// facing a coarser neighbor (`neighbor_lods`: `[neg_x, pos_x, neg_z, pos_z]`) to eliminate T-junction cracks.
pub fn build_geomipmap_indices(resolution: i32, lod: u32, neighbor_lods: [u32; 4]) -> Vec<u32> {
    let cells = (resolution - 1).max(0) as u32;
    if cells == 0 {
        return Vec::new();
    }
    let mut eff_lod = lod;
    while eff_lod > 0 && (!cells.is_multiple_of(1u32 << eff_lod) || cells / (1u32 << eff_lod) < 2) {
        eff_lod -= 1;
    }
    let step = 1u32 << eff_lod;
    let last = cells / step;
    let grid_n = last + 1;
    let v = |gi: u32, gj: u32| gj * grid_n + gi;

    let ratio_of = |nb_lod: u32| -> u32 {
        if nb_lod <= eff_lod {
            return 1;
        }
        let mut r = 1u32 << (nb_lod - eff_lod).min(16);
        while r > 1 && (r > last || !last.is_multiple_of(r)) {
            r /= 2;
        }
        r
    };
    let r_neg_x = ratio_of(neighbor_lods[TERRAIN_EDGE_NEG_X]);
    let r_pos_x = ratio_of(neighbor_lods[TERRAIN_EDGE_POS_X]);
    let r_neg_z = ratio_of(neighbor_lods[TERRAIN_EDGE_NEG_Z]);
    let r_pos_z = ratio_of(neighbor_lods[TERRAIN_EDGE_POS_Z]);
    let s_neg_x = r_neg_x >= 2;
    let s_pos_x = r_pos_x >= 2;
    let s_neg_z = r_neg_z >= 2;
    let s_pos_z = r_pos_z >= 2;

    let gi0 = u32::from(s_neg_x);
    let gi1 = if s_pos_x { last.saturating_sub(1) } else { last };
    let gj0 = u32::from(s_neg_z);
    let gj1 = if s_pos_z { last.saturating_sub(1) } else { last };

    let mut indices = Vec::with_capacity((last * last * 6) as usize);

    // Interior quads.
    for gj in gj0..gj1 {
        for gi in gi0..gi1 {
            let p00 = v(gi, gj);
            let p10 = p00 + 1;
            let p01 = v(gi, gj + 1);
            let p11 = p01 + 1;
            // Front faces point up (+Y): clockwise as seen from above (LH).
            indices.extend_from_slice(&[p00, p01, p10, p10, p01, p11]);
        }
    }

    // Stitched -Z border (gj = 0, inner row gj = 1).
    if s_neg_z {
        let r = r_neg_z;
        let mid_off = r / 2;
        let mut k = 0;
        while k < last {
            let m = k + mid_off;
            let start = if k == 0 && s_neg_x { 1 } else { k };
            let end = if k + r == last && s_pos_x { last - 1 } else { k + r };
            for gi in start..m {
                indices.extend_from_slice(&[v(k, 0), v(gi, 1), v(gi + 1, 1)]);
            }
            indices.extend_from_slice(&[v(k, 0), v(m, 1), v(k + r, 0)]);
            for gi in m..end {
                indices.extend_from_slice(&[v(k + r, 0), v(gi, 1), v(gi + 1, 1)]);
            }
            k += r;
        }
    }

    // Stitched +Z border (gj = last, inner row gj = last - 1).
    if s_pos_z {
        let r = r_pos_z;
        let mid_off = r / 2;
        let mut k = 0;
        while k < last {
            let m = k + mid_off;
            let start = if k == 0 && s_neg_x { 1 } else { k };
            let end = if k + r == last && s_pos_x { last - 1 } else { k + r };
            for gi in start..m {
                indices.extend_from_slice(&[v(k, last), v(gi + 1, last - 1), v(gi, last - 1)]);
            }
            indices.extend_from_slice(&[v(k, last), v(k + r, last), v(m, last - 1)]);
            for gi in m..end {
                indices.extend_from_slice(&[v(k + r, last), v(gi + 1, last - 1), v(gi, last - 1)]);
            }
            k += r;
        }
    }

    // Stitched -X border (gi = 0, inner col gi = 1).
    if s_neg_x {
        let r = r_neg_x;
        let mid_off = r / 2;
        let mut k = 0;
        while k < last {
            let m = k + mid_off;
            let start = if k == 0 && s_neg_z { 1 } else { k };
            let end = if k + r == last && s_pos_z { last - 1 } else { k + r };
            for gj in start..m {
                indices.extend_from_slice(&[v(0, k), v(1, gj + 1), v(1, gj)]);
            }
            indices.extend_from_slice(&[v(0, k), v(0, k + r), v(1, m)]);
            for gj in m..end {
                indices.extend_from_slice(&[v(0, k + r), v(1, gj + 1), v(1, gj)]);
            }
            k += r;
        }
    }

    // Stitched +X border (gi = last, inner col gi = last - 1).
    if s_pos_x {
        let r = r_pos_x;
        let mid_off = r / 2;
        let mut k = 0;
        while k < last {
            let m = k + mid_off;
            let start = if k == 0 && s_neg_z { 1 } else { k };
            let end = if k + r == last && s_pos_z { last - 1 } else { k + r };
            for gj in start..m {
                indices.extend_from_slice(&[v(last, k), v(last - 1, gj), v(last - 1, gj + 1)]);
            }
            indices.extend_from_slice(&[v(last, k), v(last - 1, m), v(last, k + r)]);
            for gj in m..end {
                indices.extend_from_slice(&[v(last, k + r), v(last - 1, gj), v(last - 1, gj + 1)]);
            }
            k += r;
        }
    }

    indices
}
