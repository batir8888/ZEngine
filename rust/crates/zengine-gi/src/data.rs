//! Baked lighting of a scene (a `.lighting` file next to it): probe grids and lightmaps.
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
    /// The object of the volume it was baked from (0: unknown).
    pub object: zengine_core::ObjectId,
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

/// A lightmap atlas: the light arriving at each texel's surface point (as the shaders use it, like a probe for that
/// point's normal), rows from the top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lightmap {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<[f32; 3]>,
}

/// The lightmap UVs of a mesh: vertices split where the charts meet (`remap`: original vertex of each), triangles
/// over them, UVs in 0..1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightmapUvs {
    pub mesh: String,
    pub remap: Vec<u32>,
    pub indices: Vec<u32>,
    pub uv2: Vec<[f32; 2]>,
}

/// Everything baked for a scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightingData {
    pub probe_grids: Vec<ProbeGrid>,
    pub lightmaps: Vec<Lightmap>,
    /// Where each lightmapped renderer (by object id) is.
    pub renderers: Vec<crate::lightmap::LightmapEntry>,
    pub mesh_uvs: Vec<LightmapUvs>,
}

/// The start of the packed form of a `.lighting` file ([`LightingData::to_packed`]).
pub const PACKED_MAGIC: &[u8; 8] = b"ZENGLGT2";

/// Where the binary fields go: base64 strings in the JSON form, the byte area after the header in the packed form
/// (the field is then `[offset, length]` into it).
enum Blobs<'a> {
    Base64,
    Area(&'a mut Vec<u8>),
}

impl Blobs<'_> {
    fn put(&mut self, bytes: Vec<u8>) -> Json {
        match self {
            Blobs::Base64 => base64::encode(&bytes).into(),
            Blobs::Area(area) => {
                let at = area.len();
                area.extend_from_slice(&bytes);
                json!([at, bytes.len()])
            }
        }
    }
}

/// The bytes of a binary field (either form; empty when it is missing or points outside `area`).
fn field_bytes<'a>(j: Option<&Json>, area: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
    use std::borrow::Cow;
    match j {
        Some(Json::String(s)) => Cow::Owned(base64::decode(s)),
        Some(Json::Array(a)) if a.len() == 2 => {
            let at = a[0].as_u64().unwrap_or(u64::MAX) as usize;
            let end = at.saturating_add(a[1].as_u64().unwrap_or(0) as usize);
            Cow::Borrowed(area.get(at..end).unwrap_or(&[]))
        }
        _ => Cow::Borrowed(&[]),
    }
}

fn f32_bytes(v: impl Iterator<Item = f32>) -> Vec<u8> {
    v.flat_map(f32::to_le_bytes).collect()
}

fn u32_bytes(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn floats(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn u32s(b: &[u8]) -> Vec<u32> {
    b.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}

/// Half floats, all the low bytes and then all the high bytes (deflate packs that far better than interleaved). The
/// renderer uploads lightmaps as half floats, so this loses nothing it shows.
fn planar_halfs(v: impl Iterator<Item = f32>) -> Vec<u8> {
    let h: Vec<u16> = v.map(zengine_math::f16_bits).collect();
    let mut out = Vec::with_capacity(h.len() * 2);
    out.extend(h.iter().map(|&x| x as u8));
    out.extend(h.iter().map(|&x| (x >> 8) as u8));
    out
}

fn from_planar_halfs(b: &[u8]) -> Vec<f32> {
    let (lo, hi) = b.split_at(b.len() / 2);
    lo.iter().zip(hi).map(|(&l, &h)| zengine_math::f32_from_f16(u16::from_le_bytes([l, h]))).collect()
}

fn floats4(j: Option<&Json>) -> Option<[f32; 4]> {
    let a = j?.as_array()?;
    let f = |i: usize| a.get(i).and_then(Json::as_f64).map(|x| x as f32);
    Some([f(0)?, f(1)?, f(2)?, f(3)?])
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
    /// The JSON form (binary fields as base64, lightmaps as 32-bit floats), what the bake writes.
    pub fn to_json(&self) -> Json {
        self.to_json_with(&mut Blobs::Base64)
    }

    /// The packed form, what builds ship: [`PACKED_MAGIC`], then zlib of a little-endian u32 length, the JSON of
    /// [`to_json`](Self::to_json) with the binary fields in the bytes after it and the lightmaps as half floats
    /// (`halfs`), and those bytes.
    pub fn to_packed(&self) -> Vec<u8> {
        use std::io::Write;
        let mut area = Vec::new();
        let header = self.to_json_with(&mut Blobs::Area(&mut area)).to_string();
        let mut z = flate2::write::ZlibEncoder::new(PACKED_MAGIC.to_vec(), flate2::Compression::default());
        let written = z
            .write_all(&(header.len() as u32).to_le_bytes())
            .and_then(|_| z.write_all(header.as_bytes()))
            .and_then(|_| z.write_all(&area));
        written.and_then(|_| z.finish()).unwrap_or_default() // writing to memory does not fail
    }

    /// The data of a `.lighting` file in either form.
    pub fn from_bytes(bytes: &[u8]) -> Option<LightingData> {
        if let Some(z) = bytes.strip_prefix(PACKED_MAGIC) {
            let mut raw = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(z), &mut raw).ok()?;
            let len = u32::from_le_bytes(*raw.first_chunk::<4>()?) as usize;
            let header = raw.get(4..4 + len)?;
            return Self::from_json_with(&serde_json::from_slice(header).ok()?, &raw[4 + len..]);
        }
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        Self::from_json(&serde_json::from_slice(text).ok()?)
    }

    fn to_json_with(&self, blobs: &mut Blobs) -> Json {
        let packed = matches!(blobs, Blobs::Area(_));
        let grids: Vec<Json> = self
            .probe_grids
            .iter()
            .map(|g| {
                json!({
                    "object": g.object,
                    "min": vec3(g.bounds.min),
                    "max": vec3(g.bounds.max),
                    "counts": g.counts,
                    "probes": blobs.put(f32_bytes(g.probes.iter().flatten().copied())),
                })
            })
            .collect();
        let lightmaps: Vec<Json> = self
            .lightmaps
            .iter()
            .map(|l| {
                let texels = l.texels.iter().flatten().copied();
                let (key, bytes) = if packed { ("halfs", planar_halfs(texels)) } else { ("texels", f32_bytes(texels)) };
                json!({"width": l.width, "height": l.height, key: blobs.put(bytes)})
            })
            .collect();
        let renderers: Vec<Json> = self
            .renderers
            .iter()
            .map(|e| {
                json!({"object": e.object, "mesh": e.mesh_ref, "atlas": e.atlas, "rect": e.rect, "scaleOffset": e.scale_offset})
            })
            .collect();
        let uvs: Vec<Json> = self
            .mesh_uvs
            .iter()
            .map(|u| {
                json!({
                    "mesh": u.mesh,
                    "remap": blobs.put(u32_bytes(&u.remap)),
                    "indices": blobs.put(u32_bytes(&u.indices)),
                    "uv2": blobs.put(f32_bytes(u.uv2.iter().flatten().copied())),
                })
            })
            .collect();
        let mut j = Map::new();
        j.insert("format".into(), "zengine.lighting".into());
        j.insert("version".into(), if packed { 2 } else { 1 }.into());
        j.insert("probeGrids".into(), grids.into());
        if !self.lightmaps.is_empty() {
            j.insert("lightmaps".into(), lightmaps.into());
            j.insert("renderers".into(), renderers.into());
            j.insert("meshUvs".into(), uvs.into());
        }
        Json::Object(j)
    }

    /// The data of the JSON form.
    pub fn from_json(j: &Json) -> Option<LightingData> {
        Self::from_json_with(j, &[])
    }

    fn from_json_with(j: &Json, area: &[u8]) -> Option<LightingData> {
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
            let floats = floats(&field_bytes(g.get("probes"), area));
            let n = (counts[0] * counts[1] * counts[2]) as usize;
            if floats.len() != n * 12 {
                continue;
            }
            let probes = floats.as_chunks::<12>().0.to_vec();
            data.probe_grids.push(ProbeGrid {
                object: g.get("object").and_then(Json::as_u64).unwrap_or(0) as zengine_core::ObjectId,
                bounds: Aabb { min, max },
                counts: [counts[0], counts[1], counts[2]],
                probes,
            });
        }
        for l in j.get("lightmaps").and_then(Json::as_array).into_iter().flatten() {
            let size = |k: &str| l.get(k).and_then(Json::as_u64).unwrap_or(0) as u32;
            let (width, height) = (size("width"), size("height"));
            let floats = match l.get("halfs") {
                Some(h) => from_planar_halfs(&field_bytes(Some(h), area)),
                None => floats(&field_bytes(l.get("texels"), area)),
            };
            if width == 0 || height == 0 || floats.len() != (width * height * 3) as usize {
                return None; // renderers point into the atlases by index: all or nothing
            }
            data.lightmaps.push(Lightmap { width, height, texels: floats.as_chunks::<3>().0.to_vec() });
        }
        for e in j.get("renderers").and_then(Json::as_array).into_iter().flatten() {
            let rect: Vec<u32> = e
                .get("rect")
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(Json::as_u64).map(|v| v as u32).collect())
                .unwrap_or_default();
            let (Some(scale_offset), Some(atlas)) =
                (floats4(e.get("scaleOffset")), e.get("atlas").and_then(Json::as_u64))
            else {
                continue;
            };
            if rect.len() != 4 || atlas as usize >= data.lightmaps.len() {
                continue;
            }
            data.renderers.push(crate::lightmap::LightmapEntry {
                object: e.get("object").and_then(Json::as_u64).unwrap_or(0) as zengine_core::ObjectId,
                mesh_ref: e.get("mesh").and_then(Json::as_str).unwrap_or("").to_owned(),
                atlas: atlas as u32,
                rect: [rect[0], rect[1], rect[2], rect[3]],
                scale_offset,
            });
        }
        for u in j.get("meshUvs").and_then(Json::as_array).into_iter().flatten() {
            let bytes = |k: &str| field_bytes(u.get(k), area);
            let uv2: Vec<[f32; 2]> = floats(&bytes("uv2")).as_chunks::<2>().0.to_vec();
            let remap = u32s(&bytes("remap"));
            if uv2.len() != remap.len() {
                continue;
            }
            data.mesh_uvs.push(LightmapUvs {
                mesh: u.get("mesh").and_then(Json::as_str).unwrap_or("").to_owned(),
                remap,
                indices: u32s(&bytes("indices")),
                uv2,
            });
        }
        Some(data)
    }
}

/// Lighting data by asset reference, read again when its file changes.
static CACHE: std::sync::Mutex<Option<(String, u64, std::sync::Arc<LightingData>)>> = std::sync::Mutex::new(None);

/// The lighting data of asset `r` (a `.lighting` file in either form), cached until the file changes.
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
    let data = std::sync::Arc::new(LightingData::from_bytes(&std::fs::read(&path).ok()?)?);
    *c = Some((r.to_owned(), stamp, data.clone()));
    Some(data)
}
