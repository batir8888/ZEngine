//! Baked lighting of a scene (a `.lighting` file next to it): probe grids and lightmaps.
//!
//! A probe holds the ambient light of its point as the shaders use it, a linear function of the surface normal per
//! colour channel: `c(n) = a + b . n` (the first two bands of spherical harmonics of the incoming light, convolved
//! with the cosine lobe and divided by pi).

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};

use serde::de::{self, DeserializeSeed, Deserializer as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, json};
use zengine_core::{Json, base64};
use zengine_math::{Aabb, Vec3};

/// Coefficients of one probe: per channel r, g, b the constant and the x, y, z of the normal.
pub type ProbeCoeffs = [f32; 12];

type RawV3Atlas = (u32, u32, u8, Vec<u8>);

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

/// Where a renderer's lightmap is: atlas, pixel rectangle and the UV transform (lightmap UV * xy + zw).
#[derive(Clone, Debug, PartialEq)]
pub struct LightmapEntry {
    pub object: zengine_core::ObjectId,
    pub mesh_ref: String,
    pub atlas: u32,
    pub rect: [u32; 4],
    pub scale_offset: [f32; 4],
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
    pub renderers: Vec<LightmapEntry>,
    pub mesh_uvs: Vec<LightmapUvs>,
}

/// The start of the legacy packed form of a `.lighting` file (single zlib stream).
pub const PACKED_MAGIC: &[u8; 8] = b"ZENGLGT2";
/// Per-atlas packed form of a `.lighting` file (metadata chunk + independent zlib stream per atlas).
pub const PACKED_MAGIC_V3: &[u8; 8] = b"ZENGLGT3";

/// Whether `bytes` begin with a packed `.lighting` magic (`ZENGLGT2` or `ZENGLGT3`).
pub fn is_packed_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(PACKED_MAGIC) || bytes.starts_with(PACKED_MAGIC_V3)
}

#[derive(Clone, Copy, Debug)]
struct V3Atlas {
    width: u32,
    height: u32,
    format: u8,
    offset: u64,
    zlen: u32,
}

fn read_v3_table(r: &mut impl Read) -> Option<(u32, Vec<V3Atlas>)> {
    let mut hdr = [0u8; 8];
    r.read_exact(&mut hdr).ok()?;
    let meta_zlen = u32::from_le_bytes(hdr[0..4].try_into().ok()?);
    let count = u32::from_le_bytes(hdr[4..8].try_into().ok()?) as usize;
    let mut buf = Vec::new();
    buf.try_reserve_exact(count.checked_mul(24)?).ok()?;
    buf.resize(count * 24, 0);
    r.read_exact(&mut buf).ok()?;
    let mut atlases = Vec::with_capacity(count);
    let mut min_offset = 16u64 + count as u64 * 24 + meta_zlen as u64;
    for chunk in buf.as_chunks::<24>().0 {
        let width = u32::from_le_bytes(chunk[0..4].try_into().ok()?);
        let height = u32::from_le_bytes(chunk[4..8].try_into().ok()?);
        let format = chunk[8];
        let offset = u64::from_le_bytes(chunk[12..20].try_into().ok()?);
        let zlen = u32::from_le_bytes(chunk[20..24].try_into().ok()?);
        if width == 0 || height == 0 || format > 1 || offset < min_offset {
            return None;
        }
        min_offset = offset.checked_add(zlen as u64)?;
        atlases.push(V3Atlas { width, height, format, offset, zlen });
    }
    Some((meta_zlen, atlases))
}

fn zlib_compress(raw: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(raw).and_then(|_| z.finish()).unwrap_or_default()
}

fn zlib_decompress(compressed: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(compressed).read_to_end(&mut out).ok()?;
    Some(out)
}

fn emit_atlas(width: u32, height: u32, format: u8, raw: &[u8], f: &mut dyn FnMut(u32, u32, Atlas) -> bool) -> bool {
    let n = width as u64 * height as u64 * 3;
    let bc6h_bytes = width.div_ceil(4) as u64 * height.div_ceil(4) as u64 * 16;
    match format {
        0 => raw.len() as u64 == n * 2 && f(width, height, Atlas::Halfs(Halfs(raw))),
        1 => raw.len() as u64 == bc6h_bytes && f(width, height, Atlas::Bc6h(raw)),
        _ => false,
    }
}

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

/// `[offset, length]` of a binary field in the packed form.
fn span(j: &[Json]) -> Option<(u64, u64)> {
    match j {
        [at, len] => Some((at.as_u64()?, len.as_u64()?)),
        _ => None,
    }
}

/// The byte area binary fields point into: all of it in memory, or the packed form's decompressor read front to back
/// as the fields ask for them. They are asked in the order [`LightingData::to_packed`] wrote them; what lies between
/// is decompressed and dropped, so a read that skips the lightmaps never holds them.
enum Area<'a> {
    Bytes(&'a [u8]),
    Stream {
        r: &'a mut dyn Read,
        /// Bytes read so far.
        pos: u64,
        /// The end of the furthest field skipped ([`Area::len`]): the area must reach it.
        end: u64,
        /// A field could not be read (the file is cut short, or the fields are out of order).
        failed: bool,
    },
}

impl<'a> Area<'a> {
    /// The bytes of a binary field (either form; empty when it is missing or cannot be read).
    fn bytes(&mut self, j: Option<&Json>) -> Cow<'a, [u8]> {
        let empty = Cow::Borrowed(&[][..]);
        let (at, len) = match j {
            Some(Json::String(s)) => return Cow::Owned(base64::decode(s)),
            Some(Json::Array(a)) => match span(a) {
                Some(s) => s,
                None => return empty,
            },
            _ => return empty,
        };
        match self {
            Area::Bytes(area) => {
                let area: &'a [u8] = area;
                let range = usize::try_from(at).ok().zip(usize::try_from(at.saturating_add(len)).ok());
                Cow::Borrowed(range.and_then(|(a, b)| area.get(a..b)).unwrap_or(&[]))
            }
            Area::Stream { r, pos, failed, .. } => {
                let mut v = Vec::new();
                let read = at >= *pos
                    && std::io::copy(&mut (&mut **r).take(at - *pos), &mut std::io::sink()).ok() == Some(at - *pos)
                    && usize::try_from(len).is_ok_and(|n| v.try_reserve_exact(n).is_ok())
                    && (&mut **r).take(len).read_to_end(&mut v).is_ok();
                if read && v.len() as u64 == len {
                    *pos = at + len;
                    Cow::Owned(v)
                } else {
                    *failed = true;
                    empty
                }
            }
        }
    }

    /// The length of a binary field, without reading it (0 when it is missing or outside the area).
    fn len(&mut self, j: Option<&Json>) -> u64 {
        match (j, self) {
            (Some(Json::String(s)), _) => {
                let pad = s.bytes().rev().take_while(|&c| c == b'=').count();
                ((s.len() / 4 * 3).saturating_sub(pad)) as u64
            }
            (Some(Json::Array(a)), Area::Bytes(area)) => {
                span(a).filter(|&(at, len)| at.saturating_add(len) <= area.len() as u64).map_or(0, |(_, len)| len)
            }
            (Some(Json::Array(a)), Area::Stream { end, .. }) => span(a).map_or(0, |(at, len)| {
                *end = (*end).max(at.saturating_add(len));
                len
            }),
            _ => 0,
        }
    }

    /// Whether every field read so far could be read.
    fn ok(&self) -> bool {
        !matches!(self, Area::Stream { failed: true, .. })
    }

    /// Whether every field could be read, and a streamed area reaches the end of each field skipped and ends whole.
    fn finish(&mut self) -> bool {
        match self {
            Area::Bytes(_) => true,
            Area::Stream { r, pos, end, failed } => {
                let rest = end.saturating_sub(*pos);
                let sink = &mut std::io::sink();
                !*failed
                    && std::io::copy(&mut (&mut **r).take(rest), sink).ok() == Some(rest)
                    && std::io::copy(&mut **r, sink).is_ok()
            }
        }
    }
}

/// What [`LightingData::from_json_with`] does with the lightmaps' texels.
enum Texels<'f> {
    /// Reads them into the lightmaps.
    Keep,
    /// Leaves them in the file: the lightmaps keep only their sizes.
    Skip,
    /// Hands them to the function, one atlas at a time (it returns false to stop), and reads nothing after them.
    Each(&'f mut dyn FnMut(u32, u32, Atlas) -> bool),
}

/// One lightmap atlas as a packed `.lighting` file holds it: planar half floats (web builds) or BC6H UF16 blocks
/// (desktop builds, 16 bytes per 4x4 block).
pub enum Atlas<'a> {
    Halfs(Halfs<'a>),
    Bc6h(&'a [u8]),
}

/// The texels of one lightmap atlas as half floats, as the packed form holds them.
pub struct Halfs<'a>(&'a [u8]);

impl Halfs<'_> {
    /// R, g, b of each texel, rows from the top.
    pub fn texels(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        let (lo, hi) = self.0.split_at(self.0.len() / 2);
        let half = |l: u8, h: u8| zengine_math::f32_from_f16(u16::from_le_bytes([l, h]));
        lo.as_chunks::<3>().0.iter().zip(hi.as_chunks::<3>().0).map(move |(l, h)| [0, 1, 2].map(|c| half(l[c], h[c])))
    }

    /// The texels as RGB9E5, four little-endian bytes each, rows from the top. A plain loop into a buffer of the
    /// final size: collecting a flat_map of `texels` took 0.6 s of a Norilsk web start for its 16 atlases.
    pub fn rgb9e5_bytes(&self) -> Vec<u8> {
        let (lo, hi) = self.0.split_at(self.0.len() / 2);
        let (lo, hi) = (lo.as_chunks::<3>().0, hi.as_chunks::<3>().0);
        let mut out = vec![0u8; lo.len() * 4];
        for ((o, l), h) in out.as_chunks_mut::<4>().0.iter_mut().zip(lo).zip(hi) {
            let t = [0, 1, 2].map(|c| zengine_math::f32_from_f16(u16::from_le_bytes([l[c], h[c]])));
            *o = zengine_math::rgb9e5(t).to_le_bytes();
        }
        out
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
    let (hint, _) = v.size_hint();
    let mut lo = Vec::with_capacity(hint);
    let mut hi = Vec::with_capacity(hint);
    for f in v {
        let bits = zengine_math::f16_bits(f);
        lo.push(bits as u8);
        hi.push((bits >> 8) as u8);
    }
    lo.extend_from_slice(&hi);
    lo
}

fn from_planar_halfs_rgb(b: &[u8]) -> Vec<[f32; 3]> {
    let n = b.len() / 2;
    let (lo, hi) = b.split_at(n);
    let count = n / 3;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let k = i * 3;
        out.push([
            zengine_math::f32_from_f16(u16::from_le_bytes([lo[k], hi[k]])),
            zengine_math::f32_from_f16(u16::from_le_bytes([lo[k + 1], hi[k + 1]])),
            zengine_math::f32_from_f16(u16::from_le_bytes([lo[k + 2], hi[k + 2]])),
        ]);
    }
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

/// Callback that encodes one lightmap atlas's HDR RGB texels to BC6H UF16 blocks.
type Bc6hEncoder<'a> = &'a mut dyn FnMut(&[[f32; 3]], u32, u32) -> Option<Vec<u8>>;

impl LightingData {
    /// The JSON form (binary fields as base64, lightmaps as 32-bit floats), what the bake writes.
    pub fn to_json(&self) -> Json {
        self.to_json_with(&mut Blobs::Base64, None, None)
    }

    /// The per-atlas packed form builds ship ([`PACKED_MAGIC_V3`]): independent zlib metadata header + per-atlas
    /// zlib payloads (half floats for web builds) so players can stream individual atlases by distance.
    pub fn to_packed(&self) -> Vec<u8> {
        self.pack_with_v3(None)
    }

    /// Like [`to_packed`](Self::to_packed), but desktop builds encode each lightmap whose dimensions are multiples of
    /// 4 as BC6H UF16 blocks (`bc6h`, 16 bytes per 4x4 block — a quarter of RGB9E5's VRAM) via `encode`; atlases the
    /// encoder declines fall back to `halfs`.
    pub fn to_packed_bc6h(&self, mut encode: impl FnMut(&[[f32; 3]], u32, u32) -> Option<Vec<u8>>) -> Vec<u8> {
        self.pack_with_v3(Some(&mut encode))
    }

    /// Legacy single-stream packed form ([`PACKED_MAGIC`], v2).
    pub fn to_packed_v2(&self) -> Vec<u8> {
        self.pack_with_v2(None)
    }

    fn pack_with_v2(&self, bc6h: Option<Bc6hEncoder<'_>>) -> Vec<u8> {
        use std::io::Write;
        let mut area = Vec::new();
        let header = self.to_json_with(&mut Blobs::Area(&mut area), bc6h, None).to_string();
        let mut z = flate2::write::ZlibEncoder::new(PACKED_MAGIC.to_vec(), flate2::Compression::default());
        let written = z
            .write_all(&(header.len() as u32).to_le_bytes())
            .and_then(|_| z.write_all(header.as_bytes()))
            .and_then(|_| z.write_all(&area));
        written.and_then(|_| z.finish()).unwrap_or_default() // writing to memory does not fail
    }

    fn pack_with_v3(&self, bc6h: Option<Bc6hEncoder<'_>>) -> Vec<u8> {
        let mut area = Vec::new();
        let mut atlases: Vec<(u32, u32, u8, Vec<u8>)> = Vec::with_capacity(self.lightmaps.len());
        let header = self.to_json_with(&mut Blobs::Area(&mut area), bc6h, Some(&mut atlases)).to_string();
        let mut meta_raw = Vec::with_capacity(4 + header.len() + area.len());
        meta_raw.extend_from_slice(&(header.len() as u32).to_le_bytes());
        meta_raw.extend_from_slice(header.as_bytes());
        meta_raw.extend_from_slice(&area);
        let meta_z = zlib_compress(&meta_raw);

        let header_size = 16usize + atlases.len() * 24;
        let total_atlas_bytes: usize = atlases.iter().map(|a| a.3.len()).sum();
        let mut out = Vec::with_capacity(header_size + meta_z.len() + total_atlas_bytes);
        out.extend_from_slice(PACKED_MAGIC_V3);
        out.extend_from_slice(&(meta_z.len() as u32).to_le_bytes());
        out.extend_from_slice(&(atlases.len() as u32).to_le_bytes());
        let mut cursor = (header_size + meta_z.len()) as u64;
        for &(w, h, fmt, ref zbytes) in &atlases {
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.push(fmt);
            out.extend_from_slice(&[0u8; 3]);
            out.extend_from_slice(&cursor.to_le_bytes());
            out.extend_from_slice(&(zbytes.len() as u32).to_le_bytes());
            cursor += zbytes.len() as u64;
        }
        out.extend_from_slice(&meta_z);
        for (_, _, _, zbytes) in atlases {
            out.extend_from_slice(&zbytes);
        }
        out
    }

    /// The data of a `.lighting` file in either form.
    pub fn from_bytes(bytes: &[u8]) -> Option<LightingData> {
        if bytes.starts_with(PACKED_MAGIC_V3) {
            let mut rest = &bytes[PACKED_MAGIC_V3.len()..];
            let (meta_zlen, table) = read_v3_table(&mut rest)?;
            let meta_start = 16usize.checked_add(table.len() * 24)?;
            let meta_end = meta_start.checked_add(meta_zlen as usize)?;
            let raw_meta = zlib_decompress(bytes.get(meta_start..meta_end)?)?;
            let len = u32::from_le_bytes(*raw_meta.first_chunk::<4>()?) as usize;
            let header: Json = serde_json::from_slice(raw_meta.get(4..4 + len)?).ok()?;
            let mut data = Self::from_json_with(&header, &mut Area::Bytes(&raw_meta[4 + len..]), Texels::Skip)?;
            if data.lightmaps.len() != table.len() {
                return None;
            }
            for (i, entry) in table.iter().enumerate() {
                let start = usize::try_from(entry.offset).ok()?;
                let end = start.checked_add(entry.zlen as usize)?;
                let raw = zlib_decompress(bytes.get(start..end)?)?;
                let lm = &mut data.lightmaps[i];
                let n = entry.width as u64 * entry.height as u64 * 3;
                let bc6h_bytes = entry.width.div_ceil(4) as u64 * entry.height.div_ceil(4) as u64 * 16;
                match entry.format {
                    0 => {
                        if raw.len() as u64 != n * 2 {
                            return None;
                        }
                        lm.texels = from_planar_halfs_rgb(&raw);
                    }
                    1 => {
                        if raw.len() as u64 != bc6h_bytes {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
            return Some(data);
        }
        if let Some(z) = bytes.strip_prefix(PACKED_MAGIC) {
            let mut raw = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(z), &mut raw).ok()?;
            let len = u32::from_le_bytes(*raw.first_chunk::<4>()?) as usize;
            let header = raw.get(4..4 + len)?;
            let header = serde_json::from_slice(header).ok()?;
            return Self::from_json_with(&header, &mut Area::Bytes(&raw[4 + len..]), Texels::Keep);
        }
        let text = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        Self::from_json(&serde_json::from_slice(text).ok()?)
    }

    /// The data of a `.lighting` file in either form, of the packed form without the lightmaps' texels (their sizes
    /// only; [`read_atlases`](Self::read_atlases) gives them). Never holds them: the packed form is decompressed as
    /// it is read.
    pub fn from_reader_light(mut r: impl Read) -> Option<LightingData> {
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic).ok()?;
        if magic == *PACKED_MAGIC_V3 {
            let (meta_zlen, table) = read_v3_table(&mut r)?;
            let mut meta_z = Vec::new();
            meta_z.try_reserve_exact(meta_zlen as usize).ok()?;
            if (&mut r).take(meta_zlen as u64).read_to_end(&mut meta_z).ok()? != meta_zlen as usize {
                return None;
            }
            let raw_meta = zlib_decompress(&meta_z)?;
            let len = u32::from_le_bytes(*raw_meta.first_chunk::<4>()?) as usize;
            let header = serde_json::from_slice(raw_meta.get(4..4 + len)?).ok()?;
            let data = Self::from_json_with(&header, &mut Area::Bytes(&raw_meta[4 + len..]), Texels::Skip)?;
            if data.lightmaps.len() != table.len() {
                return None;
            }
            return Some(data);
        }
        if magic != *PACKED_MAGIC {
            return Self::from_json_reader(ChainReader::new(&magic, &mut r), Texels::Skip);
        }
        Self::from_packed_stream(&mut flate2::read::ZlibDecoder::new(r), Texels::Skip)
    }

    /// The lightmap atlases of a `.lighting` file in either form one at a time, to `f` (width, height, halfs; returns
    /// false to stop). Fails if an atlas is stored as BC6H — use [`read_atlases_any`](Self::read_atlases_any) for
    /// both formats.
    pub fn read_atlases(r: impl Read, mut f: impl FnMut(u32, u32, Halfs) -> bool) -> bool {
        Self::read_atlases_any(r, |w, h, atlas| match atlas {
            Atlas::Halfs(halfs) => f(w, h, halfs),
            Atlas::Bc6h(_) => false,
        })
    }

    /// The lightmap atlases of a `.lighting` file in either form (half floats or BC6H blocks) one at a time, to `f`
    /// (width, height, atlas; returns false to stop). False when the file has no lightmaps or they cannot all be read.
    pub fn read_atlases_any(mut r: impl Read, mut f: impl FnMut(u32, u32, Atlas) -> bool) -> bool {
        let mut magic = [0u8; 8];
        if r.read_exact(&mut magic).is_err() {
            return false;
        }
        if magic == *PACKED_MAGIC_V3 {
            let Some((meta_zlen, table)) = read_v3_table(&mut r) else { return false };
            if table.is_empty() {
                return false;
            }
            let meta_start = 16u64 + table.len() as u64 * 24;
            let mut cursor = meta_start + meta_zlen as u64;
            if std::io::copy(&mut (&mut r).take(meta_zlen as u64), &mut std::io::sink()).ok() != Some(meta_zlen as u64)
            {
                return false;
            }
            for entry in table {
                let skip = entry.offset.saturating_sub(cursor);
                if skip > 0 && std::io::copy(&mut (&mut r).take(skip), &mut std::io::sink()).ok() != Some(skip) {
                    return false;
                }
                let mut zbytes = Vec::new();
                if zbytes.try_reserve_exact(entry.zlen as usize).is_err()
                    || (&mut r).take(entry.zlen as u64).read_to_end(&mut zbytes).ok() != Some(entry.zlen as usize)
                {
                    return false;
                }
                cursor = entry.offset + entry.zlen as u64;
                let Some(raw) = zlib_decompress(&zbytes) else { return false };
                if !emit_atlas(entry.width, entry.height, entry.format, &raw, &mut f) {
                    return false;
                }
            }
            return true;
        }
        let data = if magic == *PACKED_MAGIC {
            Self::from_packed_stream(&mut flate2::read::ZlibDecoder::new(r), Texels::Each(&mut f))
        } else {
            Self::from_json_reader(ChainReader::new(&magic, &mut r), Texels::Each(&mut f))
        };
        data.is_some_and(|d| !d.lightmaps.is_empty())
    }

    /// Reads and decodes only atlas `index` from a seekable `.lighting` source without decompressing other atlases
    /// when stored in [`PACKED_MAGIC_V3`].
    pub fn read_atlas_at<R: Read + Seek>(mut r: R, index: usize, mut f: impl FnMut(u32, u32, Atlas) -> bool) -> bool {
        let mut magic = [0u8; 8];
        if r.read_exact(&mut magic).is_err() {
            return false;
        }
        if magic == *PACKED_MAGIC_V3 {
            let mut hdr = [0u8; 8];
            if r.read_exact(&mut hdr).is_err() {
                return false;
            }
            let count = u32::from_le_bytes(hdr[4..8].try_into().unwrap_or([0; 4])) as usize;
            if index >= count || r.seek(SeekFrom::Start(16 + index as u64 * 24)).is_err() {
                return false;
            }
            let mut row = [0u8; 24];
            if r.read_exact(&mut row).is_err() {
                return false;
            }
            let width = u32::from_le_bytes(row[0..4].try_into().unwrap_or([0; 4]));
            let height = u32::from_le_bytes(row[4..8].try_into().unwrap_or([0; 4]));
            let format = row[8];
            let offset = u64::from_le_bytes(row[12..20].try_into().unwrap_or([0; 8]));
            let zlen = u32::from_le_bytes(row[20..24].try_into().unwrap_or([0; 4]));
            if width == 0 || height == 0 || format > 1 || r.seek(SeekFrom::Start(offset)).is_err() {
                return false;
            }
            let mut zbytes = Vec::new();
            if zbytes.try_reserve_exact(zlen as usize).is_err()
                || (&mut r).take(zlen as u64).read_to_end(&mut zbytes).ok() != Some(zlen as usize)
            {
                return false;
            }
            let Some(raw) = zlib_decompress(&zbytes) else { return false };
            return emit_atlas(width, height, format, &raw, &mut f);
        }
        if r.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        let mut cur = 0usize;
        let mut found = false;
        Self::read_atlases_any(r, |w, h, atlas| {
            let match_idx = cur == index;
            cur += 1;
            if match_idx {
                found = f(w, h, atlas);
                false
            } else {
                true
            }
        });
        found
    }

    /// Streams the JSON `.lighting` format without building a DOM in memory, discarding or forwarding texels as
    /// directed by `texels`.
    fn from_json_reader(r: impl Read, mut texels: Texels<'_>) -> Option<LightingData> {
        struct RootSeed<'a, 'f> {
            data: LightingData,
            format_ok: bool,
            texels: &'a mut Texels<'f>,
        }
        impl<'de> Visitor<'de> for RootSeed<'_, '_> {
            type Value = (LightingData, bool);
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a .lighting JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Self::Value, A::Error> {
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "format" => {
                            let v: Option<String> = map.next_value()?;
                            if v.as_deref() != Some("zengine.lighting") {
                                return Err(de::Error::custom("unexpected .lighting format"));
                            }
                            self.format_ok = true;
                        }
                        "probeGrids" if matches!(self.texels, Texels::Skip) => {
                            map.next_value_seed(ProbeGridsSeed(&mut self.data.probe_grids))?;
                        }
                        "lightmaps" => {
                            map.next_value_seed(LightmapsSeed { out: &mut self.data.lightmaps, texels: self.texels })?;
                        }
                        "renderers" if matches!(self.texels, Texels::Skip) => {
                            map.next_value_seed(RenderersSeed(&mut self.data.renderers))?;
                        }
                        "meshUvs" if matches!(self.texels, Texels::Skip) => {
                            map.next_value_seed(MeshUvsSeed(&mut self.data.mesh_uvs))?;
                        }
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok((self.data, self.format_ok))
            }
        }
        let mut de = serde_json::Deserializer::from_reader(r);
        let seed = RootSeed { data: LightingData::default(), format_ok: false, texels: &mut texels };
        let (mut data, format_ok) = de.deserialize_map(seed).ok()?;
        de.end().ok()?;
        if !format_ok {
            return None;
        }
        let n_lm = data.lightmaps.len();
        data.renderers.retain(|e| (e.atlas as usize) < n_lm);
        Some(data)
    }

    /// The packed form after its magic: the length of the header, the header, the area read as its fields ask.
    fn from_packed_stream(r: &mut dyn Read, texels: Texels) -> Option<LightingData> {
        let mut len = [0u8; 4];
        r.read_exact(&mut len).ok()?;
        let len = u32::from_le_bytes(len) as u64;
        let mut header = Vec::new();
        if (&mut *r).take(len).read_to_end(&mut header).ok()? as u64 != len {
            return None;
        }
        let header = serde_json::from_slice(&header).ok()?;
        Self::from_json_with(&header, &mut Area::Stream { r, pos: 0, end: 0, failed: false }, texels)
    }

    fn to_json_with(
        &self,
        blobs: &mut Blobs,
        mut bc6h: Option<Bc6hEncoder<'_>>,
        mut v3_atlases: Option<&mut Vec<RawV3Atlas>>,
    ) -> Json {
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
                let (fmt, key, bytes) = if packed {
                    let expected = l.width.div_ceil(4) as usize * l.height.div_ceil(4) as usize * 16;
                    if l.width % 4 == 0
                        && l.height % 4 == 0
                        && let Some(enc) = bc6h.as_deref_mut()
                        && let Some(blocks) = enc(&l.texels, l.width, l.height)
                        && blocks.len() == expected
                    {
                        (1u8, "bc6h", blocks)
                    } else {
                        (0u8, "halfs", planar_halfs(l.texels.iter().flatten().copied()))
                    }
                } else {
                    (0u8, "texels", f32_bytes(l.texels.iter().flatten().copied()))
                };
                if let Some(out) = v3_atlases.as_deref_mut() {
                    out.push((l.width, l.height, fmt, zlib_compress(&bytes)));
                    json!({"width": l.width, "height": l.height, "format": key})
                } else {
                    json!({"width": l.width, "height": l.height, key: blobs.put(bytes)})
                }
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
        j.insert(
            "version".into(),
            if v3_atlases.is_some() {
                3
            } else if packed {
                2
            } else {
                1
            }
            .into(),
        );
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
        Self::from_json_with(j, &mut Area::Bytes(&[]), Texels::Keep)
    }

    fn from_json_with(j: &Json, area: &mut Area, mut texels: Texels) -> Option<LightingData> {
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
            let floats = floats(&area.bytes(g.get("probes")));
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
            // Renderers point into the atlases by index: all or nothing.
            let n = width as u64 * height as u64 * 3;
            if n == 0 {
                return None;
            }
            let bc6h_bytes = width.div_ceil(4) as u64 * height.div_ceil(4) as u64 * 16;
            enum Kind<'j> {
                Bc6h(&'j Json),
                Halfs(&'j Json),
                Floats(Option<&'j Json>),
            }
            let kind = if let Some(b) = l.get("bc6h") {
                Kind::Bc6h(b)
            } else if let Some(h) = l.get("halfs") {
                Kind::Halfs(h)
            } else if l.get("format").and_then(Json::as_str).is_some() && matches!(texels, Texels::Skip) {
                data.lightmaps.push(Lightmap { width, height, texels: Vec::new() });
                continue;
            } else {
                Kind::Floats(l.get("texels"))
            };
            let texels = match (&mut texels, kind) {
                (Texels::Keep, Kind::Bc6h(b)) => {
                    if area.len(Some(b)) != bc6h_bytes {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Keep, Kind::Halfs(h)) => {
                    let floats = from_planar_halfs(&area.bytes(Some(h)));
                    if floats.len() as u64 != n {
                        return None;
                    }
                    floats.as_chunks::<3>().0.to_vec()
                }
                (Texels::Keep, Kind::Floats(field)) => {
                    let floats = floats(&area.bytes(field));
                    if floats.len() as u64 != n {
                        return None;
                    }
                    floats.as_chunks::<3>().0.to_vec()
                }
                (Texels::Skip, Kind::Bc6h(b)) => {
                    if area.len(Some(b)) != bc6h_bytes {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Skip, Kind::Halfs(h)) => {
                    if area.len(Some(h)) != n * 2 {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Skip, Kind::Floats(field)) => {
                    if area.len(field) != n * 4 {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Each(f), Kind::Bc6h(b)) => {
                    let bytes = area.bytes(Some(b));
                    if bytes.len() as u64 != bc6h_bytes || !f(width, height, Atlas::Bc6h(&bytes)) {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Each(f), Kind::Halfs(h)) => {
                    let bytes = area.bytes(Some(h));
                    if bytes.len() as u64 != n * 2 || !f(width, height, Atlas::Halfs(Halfs(&bytes))) {
                        return None;
                    }
                    Vec::new()
                }
                (Texels::Each(f), Kind::Floats(field)) => {
                    let bytes = planar_halfs(floats(&area.bytes(field)).into_iter());
                    if bytes.len() as u64 != n * 2 || !f(width, height, Atlas::Halfs(Halfs(&bytes))) {
                        return None;
                    }
                    Vec::new()
                }
            };
            data.lightmaps.push(Lightmap { width, height, texels });
        }
        if matches!(texels, Texels::Each(_)) {
            return area.ok().then_some(data);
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
            data.renderers.push(LightmapEntry {
                object: e.get("object").and_then(Json::as_u64).unwrap_or(0) as zengine_core::ObjectId,
                mesh_ref: e.get("mesh").and_then(Json::as_str).unwrap_or("").to_owned(),
                atlas: atlas as u32,
                rect: [rect[0], rect[1], rect[2], rect[3]],
                scale_offset,
            });
        }
        for u in j.get("meshUvs").and_then(Json::as_array).into_iter().flatten() {
            // In the order they were written (a streamed area reads front to back).
            let remap = u32s(&area.bytes(u.get("remap")));
            let indices = u32s(&area.bytes(u.get("indices")));
            let uv2: Vec<[f32; 2]> = floats(&area.bytes(u.get("uv2"))).as_chunks::<2>().0.to_vec();
            if uv2.len() != remap.len() {
                continue;
            }
            data.mesh_uvs.push(LightmapUvs {
                mesh: u.get("mesh").and_then(Json::as_str).unwrap_or("").to_owned(),
                remap,
                indices,
                uv2,
            });
        }
        area.finish().then_some(data)
    }
}

/// Lighting data by asset reference, read again when its file changes.
static CACHE: std::sync::Mutex<Option<(String, u64, std::sync::Arc<LightingData>)>> = std::sync::Mutex::new(None);

/// The lighting data of asset `r` (a `.lighting` file in either form), cached until the file changes. Of the packed
/// form (builds) the lightmaps come without their texels, which only the GPU needs: [`atlases`] reads them from the
/// file one at a time.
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
    let open = || zengine_core::files::open_reader(&path).ok().map(std::io::BufReader::new);
    // A packed file whose fields are out of order cannot be streamed: read whole.
    let data = LightingData::from_reader_light(open()?)
        .or_else(|| LightingData::from_bytes(&zengine_core::files::read_binary_file(&path).ok()?))
        .map(std::sync::Arc::new)?;
    *c = Some((r.to_owned(), stamp, data.clone()));
    Some(data)
}

/// The lightmap atlases of asset `r` one at a time ([`LightingData::read_atlases`]).
pub fn atlases(db: &zengine_assets::AssetDatabase, r: &str, f: impl FnMut(u32, u32, Halfs) -> bool) -> bool {
    let path = db.absolute_path(&db.path_from_ref(r));
    zengine_core::files::open_reader(path)
        .is_ok_and(|file| LightingData::read_atlases(std::io::BufReader::new(file), f))
}

/// The lightmap atlases of asset `r` (half floats or BC6H blocks) one at a time ([`LightingData::read_atlases_any`]).
pub fn atlases_any(db: &zengine_assets::AssetDatabase, r: &str, f: impl FnMut(u32, u32, Atlas) -> bool) -> bool {
    let path = db.absolute_path(&db.path_from_ref(r));
    zengine_core::files::open_reader(path)
        .is_ok_and(|file| LightingData::read_atlases_any(std::io::BufReader::new(file), f))
}

/// Reads and decodes a single lightmap atlas `index` from asset `r` without decompressing other atlases in v3 files.
pub fn atlas_at(
    db: &zengine_assets::AssetDatabase,
    r: &str,
    index: usize,
    f: impl FnMut(u32, u32, Atlas) -> bool,
) -> bool {
    let path = db.absolute_path(&db.path_from_ref(r));
    zengine_core::files::open_reader(path)
        .is_ok_and(|file| LightingData::read_atlas_at(std::io::BufReader::new(file), index, f))
}

/// Whether asset `r` uses the per-atlas compressed `ZENGLGT3` container.
pub fn is_packed_v3(db: &zengine_assets::AssetDatabase, r: &str) -> bool {
    let path = db.absolute_path(&db.path_from_ref(r));
    zengine_core::files::read_head(path, 8).is_ok_and(|head| head.as_slice() == PACKED_MAGIC_V3)
}

struct ChainReader<'a, R> {
    head: &'a [u8],
    pos: usize,
    tail: &'a mut R,
}

impl<'a, R: Read> ChainReader<'a, R> {
    fn new(magic: &'a [u8; 8], tail: &'a mut R) -> Self {
        let head = magic.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(magic);
        Self { head, pos: 0, tail }
    }
}

impl<R: Read> Read for ChainReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos < self.head.len() {
            let n = (self.head.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.head[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        self.tail.read(buf)
    }
}

fn base64_decoded_len(s: &str) -> u64 {
    let b = s.as_bytes();
    let count = b.iter().filter(|c| !c.is_ascii_whitespace()).count();
    if count == 0 {
        return 0;
    }
    if count % 4 != 0 {
        return base64::decode(s).len() as u64;
    }
    let pad = b.iter().rev().filter(|c| !c.is_ascii_whitespace()).take(2).filter(|&&c| c == b'=').count() as u64;
    (count as u64 / 4) * 3 - pad
}

#[derive(Clone, Copy)]
enum LmPayloadKind {
    Bc6h,
    Halfs,
    Floats,
}

struct ProbeGridsSeed<'a>(&'a mut Vec<ProbeGrid>);
impl<'de> DeserializeSeed<'de> for ProbeGridsSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct Seq<'a>(&'a mut Vec<ProbeGrid>);
        impl<'de> Visitor<'de> for Seq<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("probeGrids array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                #[derive(serde::Deserialize)]
                struct GridDto {
                    #[serde(default)]
                    object: u64,
                    min: Option<[f32; 3]>,
                    max: Option<[f32; 3]>,
                    #[serde(default)]
                    counts: Vec<u32>,
                    #[serde(default)]
                    probes: Option<String>,
                }
                while let Some(g) = seq.next_element::<GridDto>()? {
                    let (Some(min), Some(max)) = (g.min, g.max) else { continue };
                    if g.counts.len() != 3 || g.counts.iter().any(|&c| c < 2) {
                        continue;
                    }
                    let floats = floats(&g.probes.map(|s| base64::decode(&s)).unwrap_or_default());
                    let n = (g.counts[0] * g.counts[1] * g.counts[2]) as usize;
                    if floats.len() != n * 12 {
                        continue;
                    }
                    self.0.push(ProbeGrid {
                        object: g.object as zengine_core::ObjectId,
                        bounds: Aabb { min: Vec3::new(min[0], min[1], min[2]), max: Vec3::new(max[0], max[1], max[2]) },
                        counts: [g.counts[0], g.counts[1], g.counts[2]],
                        probes: floats.as_chunks::<12>().0.to_vec(),
                    });
                }
                Ok(())
            }
        }
        deserializer.deserialize_seq(Seq(self.0))
    }
}

struct LightmapsSeed<'a, 'f> {
    out: &'a mut Vec<Lightmap>,
    texels: &'a mut Texels<'f>,
}
impl<'de> DeserializeSeed<'de> for LightmapsSeed<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct Seq<'a, 'f> {
            out: &'a mut Vec<Lightmap>,
            texels: &'a mut Texels<'f>,
        }
        impl<'de> Visitor<'de> for Seq<'_, '_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("lightmaps array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                struct AtlasSeed<'a, 'f> {
                    texels: &'a mut Texels<'f>,
                }
                impl<'de> DeserializeSeed<'de> for AtlasSeed<'_, '_> {
                    type Value = Lightmap;
                    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Lightmap, D::Error> {
                        deserializer.deserialize_map(self)
                    }
                }
                impl<'de> Visitor<'de> for AtlasSeed<'_, '_> {
                    type Value = Lightmap;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("lightmap atlas object")
                    }
                    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Lightmap, M::Error> {
                        let (mut width, mut height) = (0u32, 0u32);
                        let mut kind: Option<LmPayloadKind> = None;
                        let mut skipped_len = 0u64;
                        let mut decoded: Option<Vec<u8>> = None;
                        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                            match key.as_ref() {
                                "width" => width = map.next_value()?,
                                "height" => height = map.next_value()?,
                                "bc6h" | "halfs" | "texels" => {
                                    let k = match key.as_ref() {
                                        "bc6h" => LmPayloadKind::Bc6h,
                                        "halfs" => LmPayloadKind::Halfs,
                                        _ => LmPayloadKind::Floats,
                                    };
                                    kind = Some(k);
                                    let s: String = map.next_value()?;
                                    match self.texels {
                                        Texels::Skip => skipped_len = base64_decoded_len(&s),
                                        _ => decoded = Some(base64::decode(&s)),
                                    }
                                }
                                _ => {
                                    map.next_value::<IgnoredAny>()?;
                                }
                            }
                        }
                        let n = width as u64 * height as u64 * 3;
                        if n == 0 {
                            return Err(de::Error::custom("empty lightmap dimensions"));
                        }
                        let kind = kind.unwrap_or(LmPayloadKind::Floats);
                        let bc6h_bytes = width.div_ceil(4) as u64 * height.div_ceil(4) as u64 * 16;
                        match self.texels {
                            Texels::Skip => {
                                let want = match kind {
                                    LmPayloadKind::Bc6h => bc6h_bytes,
                                    LmPayloadKind::Halfs => n * 2,
                                    LmPayloadKind::Floats => n * 4,
                                };
                                if skipped_len != want {
                                    return Err(de::Error::custom("lightmap payload size mismatch"));
                                }
                            }
                            Texels::Each(f) => {
                                let bytes = decoded.unwrap_or_default();
                                let ok = match kind {
                                    LmPayloadKind::Bc6h => {
                                        bytes.len() as u64 == bc6h_bytes && f(width, height, Atlas::Bc6h(&bytes))
                                    }
                                    LmPayloadKind::Halfs => {
                                        bytes.len() as u64 == n * 2 && f(width, height, Atlas::Halfs(Halfs(&bytes)))
                                    }
                                    LmPayloadKind::Floats => {
                                        if bytes.len() as u64 != n * 4 {
                                            false
                                        } else {
                                            let halfs = planar_halfs(floats(&bytes).into_iter());
                                            halfs.len() as u64 == n * 2 && f(width, height, Atlas::Halfs(Halfs(&halfs)))
                                        }
                                    }
                                };
                                if !ok {
                                    return Err(de::Error::custom("lightmap atlas callback stopped or invalid"));
                                }
                            }
                            Texels::Keep => unreachable!("from_json_reader does not use Texels::Keep"),
                        }
                        Ok(Lightmap { width, height, texels: Vec::new() })
                    }
                }
                while let Some(lm) = seq.next_element_seed(AtlasSeed { texels: self.texels })? {
                    self.out.push(lm);
                }
                Ok(())
            }
        }
        deserializer.deserialize_seq(Seq { out: self.out, texels: self.texels })
    }
}

struct RenderersSeed<'a>(&'a mut Vec<LightmapEntry>);
impl<'de> DeserializeSeed<'de> for RenderersSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct Seq<'a>(&'a mut Vec<LightmapEntry>);
        impl<'de> Visitor<'de> for Seq<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("renderers array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                #[derive(serde::Deserialize)]
                struct EntryDto {
                    #[serde(default)]
                    object: u64,
                    #[serde(default)]
                    mesh: String,
                    atlas: Option<u64>,
                    #[serde(default)]
                    rect: Vec<u32>,
                    #[serde(rename = "scaleOffset")]
                    scale_offset: Option<[f32; 4]>,
                }
                while let Some(e) = seq.next_element::<EntryDto>()? {
                    let (Some(scale_offset), Some(atlas)) = (e.scale_offset, e.atlas) else { continue };
                    if e.rect.len() != 4 {
                        continue;
                    }
                    self.0.push(LightmapEntry {
                        object: e.object as zengine_core::ObjectId,
                        mesh_ref: e.mesh,
                        atlas: atlas as u32,
                        rect: [e.rect[0], e.rect[1], e.rect[2], e.rect[3]],
                        scale_offset,
                    });
                }
                Ok(())
            }
        }
        deserializer.deserialize_seq(Seq(self.0))
    }
}

struct MeshUvsSeed<'a>(&'a mut Vec<LightmapUvs>);
impl<'de> DeserializeSeed<'de> for MeshUvsSeed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct Seq<'a>(&'a mut Vec<LightmapUvs>);
        impl<'de> Visitor<'de> for Seq<'_> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("meshUvs array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                #[derive(serde::Deserialize)]
                struct UvDto {
                    #[serde(default)]
                    mesh: String,
                    remap: Option<String>,
                    indices: Option<String>,
                    uv2: Option<String>,
                }
                while let Some(u) = seq.next_element::<UvDto>()? {
                    let remap = u32s(&u.remap.map(|s| base64::decode(&s)).unwrap_or_default());
                    let indices = u32s(&u.indices.map(|s| base64::decode(&s)).unwrap_or_default());
                    let uv2: Vec<[f32; 2]> =
                        floats(&u.uv2.map(|s| base64::decode(&s)).unwrap_or_default()).as_chunks::<2>().0.to_vec();
                    if uv2.len() != remap.len() {
                        continue;
                    }
                    self.0.push(LightmapUvs { mesh: u.mesh, remap, indices, uv2 });
                }
                Ok(())
            }
        }
        deserializer.deserialize_seq(Seq(self.0))
    }
}
