//! Height-field terrain.

use zengine_core::base64;
use zengine_math::{Vec2, Vec3, clamp, lerp};

use crate::{Archive, Component, p, p_asset};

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
    fn describe(&mut self, ar: &mut dyn Archive) {
        let old_res = self.resolution;
        ar.int(&p("resolution"), &mut self.resolution);
        ar.vector(&p("size"), &mut self.size);
        ar.asset_ref(&p_asset("material", "Material"), &mut self.material);
        ar.asset_ref(&p_asset("heightmap", "Texture"), &mut self.heightmap);
        ar.float(&p("uvRepeat"), &mut self.uv_repeat);
        ar.asset_ref(&p_asset("splatmap", "Texture"), &mut self.splatmap);
        const ALBEDO_KEYS: [&str; 4] = ["layer0Albedo", "layer1Albedo", "layer2Albedo", "layer3Albedo"];
        const NORMAL_KEYS: [&str; 4] = ["layer0Normal", "layer1Normal", "layer2Normal", "layer3Normal"];
        const TILE_KEYS: [&str; 4] = ["layer0Tile", "layer1Tile", "layer2Tile", "layer3Tile"];
        const ROUGH_KEYS: [&str; 4] = ["layer0Roughness", "layer1Roughness", "layer2Roughness", "layer3Roughness"];
        const METAL_KEYS: [&str; 4] = ["layer0Metallic", "layer1Metallic", "layer2Metallic", "layer3Metallic"];
        for i in 0..4 {
            ar.asset_ref(&p_asset(ALBEDO_KEYS[i], "Texture"), &mut self.layer_albedo[i]);
            ar.asset_ref(&p_asset(NORMAL_KEYS[i], "Texture"), &mut self.layer_normal[i]);
            ar.float(&p(TILE_KEYS[i]), &mut self.layer_tile[i]);
            ar.float(&p(ROUGH_KEYS[i]), &mut self.layer_roughness[i]);
            ar.float(&p(METAL_KEYS[i]), &mut self.layer_metallic[i]);
        }
        if !ar.reading() && self.encoded_revision != self.revision && !self.data.is_empty() {
            let bytes: Vec<u8> = self.data.iter().flat_map(|v| v.to_le_bytes()).collect();
            self.heights = base64::encode(&bytes);
            self.encoded_revision = self.revision;
        }
        ar.text(&p("heights").hidden(), &mut self.heights);
        if ar.reading() {
            self.resolution = self.resolution.clamp(3, 513);
            if self.resolution != old_res || !self.heights.is_empty() {
                // New serialized data: rebuild from it on next use.
                self.data.clear();
                self.encoded_revision = u32::MAX;
            }
            self.mesh_dirty = true;
            self.revision = self.revision.wrapping_add(1);
        }
    }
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

    /// (Re)builds the render + collision geometry (C++ `GetMesh`); clears `mesh_dirty`.
    pub fn build_geometry(&mut self) -> TerrainGeometry {
        self.ensure_data();
        let n = self.resolution;
        let count = self.n();
        let mut g = TerrainGeometry {
            positions: Vec::with_capacity(count),
            normals: Vec::with_capacity(count),
            uvs: Vec::with_capacity(count),
            uv1: Vec::with_capacity(count),
            indices: Vec::with_capacity((n - 1) as usize * (n - 1) as usize * 6),
        };
        let h = |i: i32, j: i32| self.sample(i.clamp(0, n - 1), j.clamp(0, n - 1));
        let dx = self.size.x / (n - 1) as f32;
        let dz = self.size.z / (n - 1) as f32;
        for j in 0..n {
            for i in 0..n {
                g.positions.push(Vec3::new(i as f32 * dx, h(i, j), j as f32 * dz));
                // Central differences scaled to world units (dx == dz for square cells; handles the general case).
                let nrm = Vec3::new((h(i - 1, j) - h(i + 1, j)) * dz, 2.0 * dx * dz, (h(i, j - 1) - h(i, j + 1)) * dx);
                g.normals.push(nrm.normalize());
                let u01 = i as f32 / (n - 1) as f32;
                let v01 = j as f32 / (n - 1) as f32;
                g.uvs.push(Vec2::new(u01 * self.uv_repeat, v01 * self.uv_repeat));
                g.uv1.push(Vec2::new(u01, v01));
            }
        }
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let p00 = (j * n + i) as u32;
                let p10 = p00 + 1;
                let p01 = ((j + 1) * n + i) as u32;
                let p11 = p01 + 1;
                // Front faces point up (+Y): clockwise as seen from above.
                g.indices.extend_from_slice(&[p00, p01, p10, p10, p01, p11]);
            }
        }
        self.mesh_dirty = false;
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
