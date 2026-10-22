//! Baked lighting of a scene (a `.lighting` file next to it): probe grids now, lightmaps later.
//!
//! A probe holds the ambient light of its point as the shaders use it, a linear function of the surface normal per
//! colour channel: `c(n) = a + b . n` (the first two bands of spherical harmonics of the incoming light, convolved
//! with the cosine lobe and divided by pi).

use serde_json::{Map, json};
use zengine_core::{Json, base64};
use zengine_math::{Aabb, Vec3};

/// Coefficients of one probe: per channel r, g, b the constant and the x, y, z of the normal.
pub type ProbeCoeffs = [f32; 12];

/// A regular grid of probes over a box (one ProbeVolume).
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeGrid {
    pub bounds: Aabb,
    /// Probes along x, y, z (at least 2 each); probe (i, j, k) sits at `bounds.min + (i, j, k) * spacing`.
    pub counts: [u32; 3],
    /// x fastest, then y, then z.
    pub probes: Vec<ProbeCoeffs>,
}

impl ProbeGrid {
    pub fn spacing(&self) -> Vec3 {
        let d = self.bounds.max - self.bounds.min;
        Vec3::new(
            d.x / (self.counts[0] - 1).max(1) as f32,
            d.y / (self.counts[1] - 1).max(1) as f32,
            d.z / (self.counts[2] - 1).max(1) as f32,
        )
    }

    pub fn position(&self, i: u32, j: u32, k: u32) -> Vec3 {
        let s = self.spacing();
        self.bounds.min + Vec3::new(i as f32 * s.x, j as f32 * s.y, k as f32 * s.z)
    }

    pub fn index(&self, i: u32, j: u32, k: u32) -> usize {
        ((k * self.counts[1] + j) * self.counts[0] + i) as usize
    }

    /// The ambient light at `p` for normal `n` (trilinear between the probes; clamped to the grid).
    pub fn sample(&self, p: Vec3, n: Vec3) -> [f32; 3] {
        let s = self.spacing();
        let g = |a: usize| {
            let t = ((p[a] - self.bounds.min[a]) / s[a].max(1e-6)).clamp(0.0, (self.counts[a] - 1) as f32);
            let i = (t.floor() as u32).min(self.counts[a].saturating_sub(2));
            (i, t - i as f32)
        };
        let ((i, fx), (j, fy), (k, fz)) = (g(0), g(1), g(2));
        let mut c = [0.0f32; 12];
        for (dk, wz) in [(0, 1.0 - fz), (1, fz)] {
            for (dj, wy) in [(0, 1.0 - fy), (1, fy)] {
                for (di, wx) in [(0, 1.0 - fx), (1, fx)] {
                    let q = &self.probes[self.index(i + di, j + dj, k + dk)];
                    for (x, v) in c.iter_mut().zip(q) {
                        *x += v * wx * wy * wz;
                    }
                }
            }
        }
        [0, 1, 2].map(|ch| (c[ch * 4] + c[ch * 4 + 1] * n.x + c[ch * 4 + 2] * n.y + c[ch * 4 + 3] * n.z).max(0.0))
    }
}

/// Everything baked for a scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightingData {
    pub probe_grids: Vec<ProbeGrid>,
}

fn floats_to_b64(v: impl Iterator<Item = f32>) -> String {
    let bytes: Vec<u8> = v.flat_map(f32::to_le_bytes).collect();
    base64::encode(&bytes)
}

fn b64_to_floats(s: &str) -> Vec<f32> {
    base64::decode(s).as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn vec3(v: Vec3) -> Json {
    json!([v.x, v.y, v.z])
}

fn read_vec3(j: Option<&Json>) -> Option<Vec3> {
    let a = j?.as_array()?;
    let f = |i: usize| a.get(i).and_then(Json::as_f64).map(|x| x as f32);
    Some(Vec3::new(f(0)?, f(1)?, f(2)?))
}

impl LightingData {
    pub fn to_json(&self) -> Json {
        let grids: Vec<Json> = self
            .probe_grids
            .iter()
            .map(|g| {
                json!({
                    "min": vec3(g.bounds.min),
                    "max": vec3(g.bounds.max),
                    "counts": g.counts,
                    "probes": floats_to_b64(g.probes.iter().flatten().copied()),
                })
            })
            .collect();
        let mut j = Map::new();
        j.insert("format".into(), "zengine.lighting".into());
        j.insert("version".into(), 1.into());
        j.insert("probeGrids".into(), grids.into());
        Json::Object(j)
    }

    pub fn from_json(j: &Json) -> Option<LightingData> {
        if j.get("format").and_then(Json::as_str) != Some("zengine.lighting") {
            return None;
        }
        let mut data = LightingData::default();
        for g in j.get("probeGrids").and_then(Json::as_array).into_iter().flatten() {
            let (Some(min), Some(max)) = (read_vec3(g.get("min")), read_vec3(g.get("max"))) else { continue };
            let counts: Vec<u32> = g
                .get("counts")
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(Json::as_u64).map(|c| c as u32).collect())
                .unwrap_or_default();
            if counts.len() != 3 || counts.iter().any(|&c| c < 2) {
                continue;
            }
            let floats = b64_to_floats(g.get("probes").and_then(Json::as_str).unwrap_or(""));
            let n = (counts[0] * counts[1] * counts[2]) as usize;
            if floats.len() != n * 12 {
                continue;
            }
            let probes = floats.as_chunks::<12>().0.to_vec();
            data.probe_grids.push(ProbeGrid {
                bounds: Aabb { min, max },
                counts: [counts[0], counts[1], counts[2]],
                probes,
            });
        }
        Some(data)
    }
}

/// Lighting data by asset reference, read again when its file changes.
static CACHE: std::sync::Mutex<Option<(String, u64, std::sync::Arc<LightingData>)>> = std::sync::Mutex::new(None);

/// The lighting data of asset `r` (a `.lighting` file), cached until the file changes.
pub fn load(db: &zengine_assets::AssetDatabase, r: &str) -> Option<std::sync::Arc<LightingData>> {
    if r.is_empty() {
        return None;
    }
    let path = db.absolute_path(&db.path_from_ref(r));
    let stamp = zengine_assets::import::file_stamp(&path);
    if stamp == 0 {
        return None;
    }
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cr, cs, d)) = c.as_ref()
        && cr == r
        && *cs == stamp
    {
        return Some(d.clone());
    }
    let text = zengine_core::files::read_text_file(&path).ok()?;
    let data = std::sync::Arc::new(LightingData::from_json(&serde_json::from_str(&text).ok()?)?);
    *c = Some((r.to_owned(), stamp, data.clone()));
    Some(data)
}
