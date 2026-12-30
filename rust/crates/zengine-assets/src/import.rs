//! Import of source files: OBJ meshes, texture decoding / downscaling / block compression, and the import
//! cache in `Library/Imported/<guid>/` (`mesh.pmesh`, `texture.ptex`, same binary layout as the C++ engine).
//!
//! Everything here is free of AssetDatabase state, so texture jobs run on worker threads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use zengine_core::{JobSystem, files};
use zengine_math::{Vec2, Vec3};

use crate::types::{Mesh, Texture, TextureFormat, TextureImportSettings, Vertex};

/// Changes when the file is written or resized (0 when it does not exist).
pub fn source_stamp(p: &Path) -> u64 {
    files::source_stamp(p)
}

/// Last write time in nanoseconds since `UNIX_EPOCH` (`0` if unavailable or before epoch).
pub fn file_time(meta: &std::fs::Metadata) -> u64 {
    files::metadata_time(meta)
}

/// [`file_time`] of a path; 0 when it does not exist.
pub fn file_stamp(p: &Path) -> u64 {
    files::file_stamp(p)
}

// ------------------------------------------------------------------------------------------------ OBJ

/// Leading integer like C `atoi` (0 when there is none).
fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let (sign, digits) = match s.as_bytes().first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let end = digits.bytes().position(|c| !c.is_ascii_digit()).unwrap_or(digits.len());
    digits[..end].parse::<i64>().map_or(0, |v| (sign * v) as i32)
}

/// Wavefront OBJ (positions, normals, uvs, polygon faces). Converted from right- to left-handed by mirroring X.
pub fn parse_obj(text: &str, name: &str) -> Option<Mesh> {
    let mut pos: Vec<Vec3> = Vec::new();
    let mut nrm: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<Vec2> = Vec::new();
    let mut mesh = Mesh { name: name.to_owned(), ..Default::default() };
    let mut cache: BTreeMap<(i32, i32, i32), u32> = BTreeMap::new();
    let mut has_normals = false;
    let resolve = |idx: i32, n: usize| if idx > 0 { idx - 1 } else { n as i32 + idx };
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        let mut nums = || it.next().and_then(|t| t.parse::<f32>().ok()).unwrap_or(0.0);
        match tag {
            "v" => {
                let (x, y, z) = (nums(), nums(), nums());
                pos.push(Vec3::new(-x, y, z)); // RH -> LH
            }
            "vn" => {
                let (x, y, z) = (nums(), nums(), nums());
                nrm.push(Vec3::new(-x, y, z));
            }
            "vt" => {
                let (u, v) = (nums(), nums());
                uvs.push(Vec2::new(u, 1.0 - v));
            }
            "f" => {
                let mut face = Vec::new();
                for tok in line.split_whitespace().skip(1) {
                    let mut parts = [0i32; 3];
                    for (i, s) in tok.split('/').take(3).enumerate() {
                        parts[i] = if s.is_empty() { 0 } else { atoi(s) };
                    }
                    let vi = resolve(parts[0], pos.len());
                    let ti = if parts[1] != 0 { resolve(parts[1], uvs.len()) } else { -1 };
                    let ni = if parts[2] != 0 { resolve(parts[2], nrm.len()) } else { -1 };
                    if vi < 0 || vi as usize >= pos.len() {
                        continue;
                    }
                    let idx = *cache.entry((vi, ti, ni)).or_insert_with(|| {
                        let mut v = Vertex { position: pos[vi as usize], ..Default::default() };
                        if ti >= 0 && (ti as usize) < uvs.len() {
                            v.uv = uvs[ti as usize];
                        }
                        if ni >= 0 && (ni as usize) < nrm.len() {
                            v.normal = nrm[ni as usize];
                            has_normals = true;
                        }
                        mesh.vertices.push(v);
                        mesh.vertices.len() as u32 - 1
                    });
                    face.push(idx);
                }
                // Fan triangulation; X was mirrored so reverse the winding.
                for i in 1..face.len().saturating_sub(1) {
                    mesh.indices.extend([face[0], face[i + 1], face[i]]);
                }
            }
            _ => {}
        }
    }
    if mesh.vertices.is_empty() {
        return None;
    }
    if !has_normals {
        mesh.recalculate_normals();
    }
    mesh.recalculate_bounds();
    Some(mesh)
}

// ------------------------------------------------------------------------------------------------ mesh cache

const MESH_CACHE_VERSION: u32 = 1;
const MESH_HEADER: usize = 4 + 4 + 8 + 8 + 8 + 24;
const VERTEX_BYTES: usize = std::mem::size_of::<Vertex>();

fn put<const N: usize>(out: &mut Vec<u8>, b: [u8; N]) {
    out.extend_from_slice(&b);
}

fn rd<const N: usize>(d: &[u8], off: usize) -> [u8; N] {
    d.get(off..off + N).and_then(|s| s.try_into().ok()).unwrap_or([0; N])
}

fn vertex_bytes(v: &Vertex, out: &mut Vec<u8>) {
    for f in [v.position.x, v.position.y, v.position.z, v.normal.x, v.normal.y, v.normal.z, v.uv.x, v.uv.y] {
        put(out, f.to_le_bytes());
    }
}

/// The first `n` bytes of a file (fewer when it is shorter).
fn read_head(file: &Path, n: usize) -> Option<Vec<u8>> {
    files::read_head(file, n).ok()
}

/// Raw-deflate compresses `payload` and returns it if it saves at least 10% over the original size.
fn deflate_if_smaller(payload: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if payload.len() < 256 {
        return None;
    }
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(payload).ok()?;
    let packed = z.finish().ok()?;
    (packed.len() * 10 <= payload.len() * 9).then_some(packed)
}

fn inflate_raw(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(data).read_to_end(&mut out).ok()?;
    Some(out)
}

/// Whether the mesh cache `file` was made from the source whose [`source_stamp`] is `stamp` (header only).
pub fn mesh_cache_current(file: &Path, stamp: u64) -> bool {
    read_head(file, MESH_HEADER).is_some_and(|d| {
        d.len() == MESH_HEADER
            && (&d[0..4] == b"PMSH" || &d[0..4] == b"PMSZ")
            && u32::from_le_bytes(rd(&d, 4)) == MESH_CACHE_VERSION
            && u64::from_le_bytes(rd(&d, 8)) == stamp
    })
}

/// Compresses an uncompressed `PMSH` mesh cache into `PMSZ` (raw-deflated payload) when it shrinks by at least 10%.
pub fn compress_mesh_cache(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() <= MESH_HEADER || &bytes[0..4] != b"PMSH" {
        return None;
    }
    let packed = deflate_if_smaller(&bytes[MESH_HEADER..])?;
    let mut out = Vec::with_capacity(MESH_HEADER + packed.len());
    out.extend_from_slice(b"PMSZ");
    out.extend_from_slice(&bytes[4..MESH_HEADER]);
    out.extend_from_slice(&packed);
    Some(out)
}

/// The cached mesh made from the source whose [`source_stamp`] is `stamp`. A `stamp` of 0 (no source file: a
/// player build ships the cache in its place) takes the cache whatever it was made from.
pub fn read_mesh_cache(file: &Path, stamp: u64, name: &str) -> Option<Mesh> {
    // Validate the 56-byte header first so stale/corrupt caches are rejected without reading megabytes of geometry.
    let head = read_head(file, MESH_HEADER)?;
    if head.len() < MESH_HEADER || (&head[0..4] != b"PMSH" && &head[0..4] != b"PMSZ") {
        return None;
    }
    let version = u32::from_le_bytes(rd(&head, 4));
    let st = u64::from_le_bytes(rd(&head, 8));
    if version != MESH_CACHE_VERSION || (stamp != 0 && st != stamp) {
        return None;
    }
    let d = files::read_binary_file(file).ok()?;
    if d.len() < MESH_HEADER || (&d[0..4] != b"PMSH" && &d[0..4] != b"PMSZ") {
        return None;
    }
    let compressed = &d[0..4] == b"PMSZ";
    let version = u32::from_le_bytes(rd(&d, 4));
    let st = u64::from_le_bytes(rd(&d, 8));
    let nv = u64::from_le_bytes(rd(&d, 16)) as usize;
    let ni = u64::from_le_bytes(rd(&d, 24)) as usize;
    if version != MESH_CACHE_VERSION || (stamp != 0 && st != stamp) {
        return None;
    }
    let expected = nv.checked_mul(VERTEX_BYTES)?.checked_add(ni.checked_mul(4)?)?;
    let inflated;
    let body: &[u8] = if compressed {
        inflated = inflate_raw(&d[MESH_HEADER..])?;
        &inflated
    } else {
        &d[MESH_HEADER..]
    };
    if body.len() != expected {
        return None;
    }
    let f = |buf: &[u8], off: usize| f32::from_le_bytes(rd(buf, off));
    let mut m = Mesh { name: name.to_owned(), ..Default::default() };
    m.bounds.min = Vec3::new(f(&d, 32), f(&d, 36), f(&d, 40));
    m.bounds.max = Vec3::new(f(&d, 44), f(&d, 48), f(&d, 52));
    m.vertices = (0..nv)
        .map(|i| {
            let o = i * VERTEX_BYTES;
            Vertex {
                position: Vec3::new(f(body, o), f(body, o + 4), f(body, o + 8)),
                normal: Vec3::new(f(body, o + 12), f(body, o + 16), f(body, o + 20)),
                uv: Vec2::new(f(body, o + 24), f(body, o + 28)),
            }
        })
        .collect();
    let base = nv * VERTEX_BYTES;
    m.indices = (0..ni).map(|i| u32::from_le_bytes(rd(body, base + i * 4))).collect();
    Some(m)
}

pub fn write_mesh_cache(file: &Path, stamp: u64, m: &Mesh) {
    if m.is_skinned() {
        return; // skinned meshes come from models, not from this path
    }
    let mut out = Vec::with_capacity(MESH_HEADER + m.vertices.len() * VERTEX_BYTES + m.indices.len() * 4);
    out.extend_from_slice(b"PMSH");
    put(&mut out, MESH_CACHE_VERSION.to_le_bytes());
    put(&mut out, stamp.to_le_bytes());
    put(&mut out, (m.vertices.len() as u64).to_le_bytes());
    put(&mut out, (m.indices.len() as u64).to_le_bytes());
    for f in [m.bounds.min.x, m.bounds.min.y, m.bounds.min.z, m.bounds.max.x, m.bounds.max.y, m.bounds.max.z] {
        put(&mut out, f.to_le_bytes());
    }
    for v in &m.vertices {
        vertex_bytes(v, &mut out);
    }
    for i in &m.indices {
        put(&mut out, i.to_le_bytes());
    }
    let _ = write_binary(file, &out);
}

fn write_binary(file: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, data)?;
    if std::fs::rename(&tmp, file).is_err() {
        std::fs::copy(&tmp, file)?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ textures

/// A texture to import: decoded on a worker thread, through the cache when it is up to date.
#[derive(Clone, Debug, Default)]
pub struct TextureJob {
    pub reference: String,
    pub name: String,
    pub file: PathBuf,
    /// `Library/Imported/<guid>/texture.ptex` (empty: no cache).
    pub cache: PathBuf,
    pub settings: TextureImportSettings,
    /// Parsed `.meta` `"importer"` JSON (read once alongside `settings` to avoid re-reading `.meta` for sprite info).
    pub importer_json: Option<zengine_core::Json>,
    pub tex: Option<Texture>,
    pub error: String,
}

/// FNV-1a of the compact settings JSON (part of the cache key).
pub fn settings_hash(s: &TextureImportSettings) -> u64 {
    let text = serde_json::to_string(&s.to_json()).unwrap_or_default();
    text.bytes().fold(1469598103934665603u64, |h, c| (h ^ c as u64).wrapping_mul(1099511628211))
}

/// Halves an RGBA8 image (2x2 box filter; odd edges reuse the last row/column).
pub fn halve_image(px: &mut Vec<u8>, w: &mut i32, h: &mut i32) {
    halve_image_with(px, w, h, false, false);
}

/// Halves an RGBA8 image (2x2 box filter; sRGB color averaged in linear space, normal maps renormalized).
pub fn halve_image_with(px: &mut Vec<u8>, w: &mut i32, h: &mut i32, srgb: bool, normal_map: bool) {
    let (ow, oh) = (*w as usize, *h as usize);
    let (out, nw, nh) = if normal_map { next_mip_normal(px, ow, oh) } else { next_mip(px, ow, oh, srgb) };
    *px = out;
    *w = nw as i32;
    *h = nh as i32;
}

static TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| (i as f32 / 255.0).powf(2.2)));

/// Linear `[0, 1]` -> sRGB byte LUT indexed by `sqrt(linear) * 4095`: `x^(1/2.2) = sqrt(x)^(10/11)` has nearly
/// constant derivative across the whole range, giving <= 1 LSB accuracy including dark values with zero `powf`.
const FROM_LINEAR_LEN: usize = 4096;
static FROM_LINEAR_SQRT: LazyLock<[u8; FROM_LINEAR_LEN]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let u = i as f32 / (FROM_LINEAR_LEN - 1) as f32;
        ((u.powf(2.0 / 2.2) * 255.0).round() as i32).clamp(0, 255) as u8
    })
});

#[inline]
fn linear_to_srgb_u8(v: f32, lut: &[u8; FROM_LINEAR_LEN]) -> u8 {
    let idx = ((v.clamp(0.0, 1.0).sqrt() * (FROM_LINEAR_LEN - 1) as f32) + 0.5) as usize;
    lut[idx.min(FROM_LINEAR_LEN - 1)]
}

/// Next mip level (2x2 box filter; colour averaged in linear space for sRGB images, as the GPU does).
pub fn next_mip(src: &[u8], w: usize, h: usize, srgb: bool) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut dst = vec![0u8; nw * nh * 4];
    let lin = &*TO_LINEAR;
    let from_lin = &*FROM_LINEAR_SQRT;
    for y in 0..nh {
        let y0 = (y * 2).min(h - 1);
        let y1 = (y * 2 + 1).min(h - 1);
        let row0 = y0 * w;
        let row1 = y1 * w;
        let dst_row = y * nw;
        for x in 0..nw {
            let x0 = (x * 2).min(w - 1);
            let x1 = (x * 2 + 1).min(w - 1);
            let p0 = (row0 + x0) * 4;
            let p1 = (row0 + x1) * 4;
            let p2 = (row1 + x0) * 4;
            let p3 = (row1 + x1) * 4;
            let o = (dst_row + x) * 4;
            if srgb {
                for c in 0..3 {
                    let v = (lin[src[p0 + c] as usize]
                        + lin[src[p1 + c] as usize]
                        + lin[src[p2 + c] as usize]
                        + lin[src[p3 + c] as usize])
                        * 0.25;
                    dst[o + c] = linear_to_srgb_u8(v, from_lin);
                }
                dst[o + 3] = ((src[p0 + 3] as u32 + src[p1 + 3] as u32 + src[p2 + 3] as u32 + src[p3 + 3] as u32 + 2)
                    >> 2) as u8;
            } else {
                for c in 0..4 {
                    dst[o + c] =
                        ((src[p0 + c] as u32 + src[p1 + c] as u32 + src[p2 + c] as u32 + src[p3 + c] as u32 + 2) >> 2)
                            as u8;
                }
            }
        }
    }
    (dst, nw, nh)
}

/// Next mip level of a tangent-space normal map: averages the four unit vectors and renormalizes so mip levels
/// keep their slope instead of flattening toward (0, 0, 1).
pub fn next_mip_normal(src: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut dst = vec![0u8; nw * nh * 4];
    let unpack = |v: u8| v as f32 * (2.0 / 255.0) - 1.0;
    let pack = |v: f32| ((v * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
    for y in 0..nh {
        for x in 0..nw {
            let (x0, x1, y0, y1) =
                ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1), (y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
            let p = [(y0 * w + x0) * 4, (y0 * w + x1) * 4, (y1 * w + x0) * 4, (y1 * w + x1) * 4];
            let (mut nx, mut ny, mut nz) = (0.0f32, 0.0f32, 0.0f32);
            for i in p {
                let x = unpack(src[i]);
                let y = unpack(src[i + 1]);
                let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                nx += x;
                ny += y;
                nz += z;
            }
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            if len > 1e-6 {
                nx /= len;
                ny /= len;
                nz /= len;
            } else {
                (nx, ny, nz) = (0.0, 0.0, 1.0);
            }
            let o = (y * nw + x) * 4;
            dst[o] = pack(nx);
            dst[o + 1] = pack(ny);
            dst[o + 2] = pack(nz);
            dst[o + 3] = 255;
        }
    }
    (dst, nw, nh)
}

/// External desktop BC block encoder hook: `zengine-basisu-encode` registers its BC1/BC3/BC4/BC5 (SPMD) and BC7
/// (`bc7e_scalar`) encoders here in the editor and CLI, keeping players free of the encoder crate.
pub type BlockEncoder =
    fn(format: TextureFormat, rgba: &[u8], w: usize, h: usize, srgb: bool, high_quality: bool) -> Option<Vec<u8>>;

static BLOCK_ENCODER: OnceLock<BlockEncoder> = OnceLock::new();

/// Registers the external desktop BC block encoder (idempotent; first registration wins).
pub fn set_block_encoder(encoder: BlockEncoder) {
    let _ = BLOCK_ENCODER.set(encoder);
}

/// Whether an external high-quality block encoder (BC7/BC5/BC4/BC1/BC3) has been registered.
pub fn has_block_encoder() -> bool {
    BLOCK_ENCODER.get().is_some()
}

/// Encodes one 4x4 single-channel BC4 block (8 bytes, 8-value interpolation mode).
fn encode_bc4_block(vals: [u8; 16]) -> [u8; 8] {
    let (mut lo, mut hi) = (255u8, 0u8);
    for v in vals {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    let mut out = [0u8; 8];
    out[0] = hi;
    out[1] = lo;
    if hi == lo {
        return out;
    }
    let (a, b) = (hi as i32, lo as i32);
    let pal = [
        a,
        b,
        (6 * a + b + 3) / 7,
        (5 * a + 2 * b + 3) / 7,
        (4 * a + 3 * b + 3) / 7,
        (3 * a + 4 * b + 3) / 7,
        (2 * a + 5 * b + 3) / 7,
        (a + 6 * b + 3) / 7,
    ];
    let mut bits = 0u64;
    for (i, v) in vals.into_iter().enumerate() {
        let v = v as i32;
        let (mut best_k, mut best_d) = (0u64, i32::MAX);
        for (k, &p) in pal.iter().enumerate() {
            let d = (v - p).abs();
            if d < best_d {
                best_d = d;
                best_k = k as u64;
            }
        }
        bits |= best_k << (i * 3);
    }
    out[2..8].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

/// Fallback BC4/BC5 encoder when no external encoder is registered.
fn compress_rgtc_fallback(rgba: &[u8], w: usize, h: usize, two_channels: bool) -> Vec<u8> {
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let stride = if two_channels { 16 } else { 8 };
    let encode_rows = |y_start: usize, y_end: usize, dst: &mut [u8]| {
        for y in y_start..y_end {
            for x in 0..bx {
                let mut r = [0u8; 16];
                let mut g = [0u8; 16];
                for j in 0..4 {
                    for i in 0..4 {
                        let (sx, sy) = ((x * 4 + i).min(w - 1), (y * 4 + j).min(h - 1));
                        let s = (sy * w + sx) * 4;
                        r[j * 4 + i] = rgba[s];
                        g[j * 4 + i] = rgba[s + 1];
                    }
                }
                let o = ((y - y_start) * bx + x) * stride;
                dst[o..o + 8].copy_from_slice(&encode_bc4_block(r));
                if two_channels {
                    dst[o + 8..o + 16].copy_from_slice(&encode_bc4_block(g));
                }
            }
        }
    };
    if bx * by >= 256 && by >= 8 {
        let bands = (by / 4).clamp(2, 16);
        let rows_per = by.div_ceil(bands);
        let parts: Vec<Mutex<Vec<u8>>> = (0..bands).map(|_| Mutex::new(Vec::new())).collect();
        JobSystem::get().parallel_for(bands, |b| {
            let y0 = b * rows_per;
            let y1 = (y0 + rows_per).min(by);
            if y0 < y1 {
                let mut buf = vec![0u8; (y1 - y0) * bx * stride];
                encode_rows(y0, y1, &mut buf);
                *parts[b].lock().unwrap_or_else(|e| e.into_inner()) = buf;
            }
        });
        let mut out = Vec::with_capacity(bx * by * stride);
        for p in parts {
            out.extend_from_slice(&p.into_inner().unwrap_or_else(|e| e.into_inner()));
        }
        return out;
    }
    let mut out = vec![0u8; bx * by * stride];
    encode_rows(0, by, &mut out);
    out
}

/// BC1 (8 bytes per 4x4 block) or BC3 (16 bytes, with alpha) blocks of one level; edges are clamped.
pub fn compress_level(rgba: &[u8], w: usize, h: usize, alpha: bool) -> Vec<u8> {
    let target = if alpha { TextureFormat::Bc3 } else { TextureFormat::Bc1 };
    compress_level_format(target, rgba, w, h, true, false)
}

/// Packs 8-bit RGB into RGB565.
fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
}

/// Unpacks RGB565 back to 8-bit RGB matching GPU / DXT1 bit replication.
fn unpack_rgb565(c: u16) -> [i32; 3] {
    let r5 = ((c >> 11) & 0x1F) as i32;
    let g6 = ((c >> 5) & 0x3F) as i32;
    let b5 = (c & 0x1F) as i32;
    [(r5 << 3) | (r5 >> 2), (g6 << 2) | (g6 >> 4), (b5 << 3) | (b5 >> 2)]
}

/// Fallback 4x4 opaque BC1 block encoder (8 bytes) when no external encoder is registered.
fn encode_bc1_block(block: &[[u8; 4]; 16]) -> [u8; 8] {
    let (mut min_rgb, mut max_rgb) = ([255u8; 3], [0u8; 3]);
    for px in block {
        for c in 0..3 {
            min_rgb[c] = min_rgb[c].min(px[c]);
            max_rgb[c] = max_rgb[c].max(px[c]);
        }
    }
    // Inset bounding box endpoints by 1/16 of the span (standard stb_dxt heuristic).
    let mut lo = [0u8; 3];
    let mut hi = [0u8; 3];
    for c in 0..3 {
        let inset = (max_rgb[c] - min_rgb[c]) >> 4;
        lo[c] = min_rgb[c].saturating_add(inset);
        hi[c] = max_rgb[c].saturating_sub(inset);
    }
    let mut c0 = pack_rgb565(hi[0], hi[1], hi[2]);
    let mut c1 = pack_rgb565(lo[0], lo[1], lo[2]);
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        return out;
    }
    let p0 = unpack_rgb565(c0);
    let p1 = unpack_rgb565(c1);
    let p2 = [(2 * p0[0] + p1[0] + 1) / 3, (2 * p0[1] + p1[1] + 1) / 3, (2 * p0[2] + p1[2] + 1) / 3];
    let p3 = [(p0[0] + 2 * p1[0] + 1) / 3, (p0[1] + 2 * p1[1] + 1) / 3, (p0[2] + 2 * p1[2] + 1) / 3];
    let pal = [p0, p1, p2, p3];
    let mut bits = 0u32;
    for (i, px) in block.iter().enumerate() {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        let (mut best_k, mut best_d) = (0u32, i32::MAX);
        for (k, p) in pal.iter().enumerate() {
            let (dr, dg, db) = (r - p[0], g - p[1], b - p[2]);
            let d = dr * dr + dg * dg + db * db;
            if d < best_d {
                best_d = d;
                best_k = k as u32;
            }
        }
        bits |= best_k << (i * 2);
    }
    out[4..8].copy_from_slice(&bits.to_le_bytes());
    out
}

/// Fallback 4x4 BC3 block encoder (16 bytes: BC4 alpha + BC1 RGB) when no external encoder is registered.
fn encode_bc3_block(block: &[[u8; 4]; 16]) -> [u8; 16] {
    let mut alpha = [0u8; 16];
    for (dst, px) in alpha.iter_mut().zip(block.iter()) {
        *dst = px[3];
    }
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&encode_bc4_block(alpha));
    out[8..16].copy_from_slice(&encode_bc1_block(block));
    out
}

/// Compresses one RGBA8 mip level to a desktop BC format (`Bc1`, `Bc3`, `Bc4`, `Bc5`, `Bc7`); edges are clamped.
pub fn compress_level_format(
    format: TextureFormat,
    rgba: &[u8],
    w: usize,
    h: usize,
    srgb: bool,
    high_quality: bool,
) -> Vec<u8> {
    if let Some(enc) = BLOCK_ENCODER.get()
        && let Some(blocks) = enc(format, rgba, w, h, srgb, high_quality)
    {
        return blocks;
    }
    match format {
        TextureFormat::Bc4 => compress_rgtc_fallback(rgba, w, h, false),
        TextureFormat::Bc5 => compress_rgtc_fallback(rgba, w, h, true),
        _ => {
            let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
            let is_bc1 = format == TextureFormat::Bc1;
            let bytes = if is_bc1 { 8 } else { 16 };
            let encode_rows = |y_start: usize, y_end: usize, dst: &mut [u8]| {
                for y in y_start..y_end {
                    for x in 0..bx {
                        let mut block = [[0u8; 4]; 16];
                        for j in 0..4 {
                            for i in 0..4 {
                                let (sx, sy) = ((x * 4 + i).min(w - 1), (y * 4 + j).min(h - 1));
                                let s = (sy * w + sx) * 4;
                                block[j * 4 + i].copy_from_slice(&rgba[s..s + 4]);
                            }
                        }
                        let o = ((y - y_start) * bx + x) * bytes;
                        if is_bc1 {
                            dst[o..o + 8].copy_from_slice(&encode_bc1_block(&block));
                        } else {
                            dst[o..o + 16].copy_from_slice(&encode_bc3_block(&block));
                        }
                    }
                }
            };
            if bx * by >= 256 && by >= 8 {
                let bands = (by / 4).clamp(2, 16);
                let rows_per = by.div_ceil(bands);
                let parts: Vec<Mutex<Vec<u8>>> = (0..bands).map(|_| Mutex::new(Vec::new())).collect();
                JobSystem::get().parallel_for(bands, |b| {
                    let y0 = b * rows_per;
                    let y1 = (y0 + rows_per).min(by);
                    if y0 < y1 {
                        let mut buf = vec![0u8; (y1 - y0) * bx * bytes];
                        encode_rows(y0, y1, &mut buf);
                        *parts[b].lock().unwrap_or_else(|e| e.into_inner()) = buf;
                    }
                });
                let mut out = Vec::with_capacity(bx * by * bytes);
                for p in parts {
                    out.extend_from_slice(&p.into_inner().unwrap_or_else(|e| e.into_inner()));
                }
                return out;
            }
            let mut out = vec![0u8; bx * by * bytes];
            encode_rows(0, by, &mut out);
            out
        }
    }
}

/// RGBA8 -> desktop BC mip chain (default color texture, Normal compression).
pub fn compress_texture(t: &mut Texture) {
    compress_texture_with(t, 0, TextureImportSettings::COMPRESSION_NORMAL);
}

/// Scales tangent-space normal XY slope components by `strength` and renormalizes.
pub fn apply_normal_strength(rgba: &mut [u8], strength: f32) {
    let s = strength.clamp(0.0, 4.0);
    if (s - 1.0).abs() <= 1e-4 {
        return;
    }
    for px in rgba.as_chunks_mut::<4>().0 {
        let x = (px[0] as f32 * (2.0 / 255.0) - 1.0) * s;
        let y = (px[1] as f32 * (2.0 / 255.0) - 1.0) * s;
        let z = (px[2] as f32 * (2.0 / 255.0) - 1.0).max(0.0);
        let len = (x * x + y * y + z * z).sqrt();
        let (nx, ny, nz) = if len > 1e-6 { (x / len, y / len, z / len) } else { (0.0, 0.0, 1.0) };
        px[0] = ((nx * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        px[1] = ((ny * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        px[2] = ((nz * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Dilates RGB from opaque pixels into adjacent zero-alpha pixels to prevent dark fringes under mipmapping.
/// Uses an 8-wave frontier BFS starting from transparent pixels bordering opaque pixels, touching only the
/// boundary band instead of scanning the entire image 8 times.
pub fn bleed_transparent_rgb(rgba: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let count = w * h;
    // 0 = unvisited transparent, 1 = queued in frontier, 2 = filled (opaque or dilated)
    let mut state = vec![0u8; count];
    let mut opaque = 0usize;
    for (i, st) in state.iter_mut().enumerate() {
        if rgba[i * 4 + 3] > 0 {
            *st = 2;
            opaque += 1;
        }
    }
    if opaque == 0 || opaque == count {
        return;
    }

    let mut frontier: Vec<u32> = Vec::new();
    let wi = w as isize;
    let hi = h as isize;
    if opaque <= count - opaque {
        // Fewer opaque pixels: seed transparent neighbors around each opaque pixel.
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                if state[row + x] != 2 {
                    continue;
                }
                let (xi, yi) = (x as isize, y as isize);
                for dy in -1..=1 {
                    let ny = yi + dy;
                    if ny < 0 || ny >= hi {
                        continue;
                    }
                    let nrow = ny as usize * w;
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = xi + dx;
                        if nx >= 0 && nx < wi {
                            let ni = nrow + nx as usize;
                            if state[ni] == 0 {
                                state[ni] = 1;
                                frontier.push(ni as u32);
                            }
                        }
                    }
                }
            }
        }
    } else {
        // Fewer transparent pixels: seed transparent pixels bordering any opaque pixel.
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let idx = row + x;
                if state[idx] != 0 {
                    continue;
                }
                let (xi, yi) = (x as isize, y as isize);
                let mut touches = false;
                'search: for dy in -1..=1 {
                    let ny = yi + dy;
                    if ny < 0 || ny >= hi {
                        continue;
                    }
                    let nrow = ny as usize * w;
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = xi + dx;
                        if nx >= 0 && nx < wi && state[nrow + nx as usize] == 2 {
                            touches = true;
                            break 'search;
                        }
                    }
                }
                if touches {
                    state[idx] = 1;
                    frontier.push(idx as u32);
                }
            }
        }
    }

    let mut next_frontier: Vec<u32> = Vec::new();
    let mut wave_rgb: Vec<(u32, [u8; 3])> = Vec::new();
    for wave in 0..8 {
        if frontier.is_empty() {
            break;
        }
        wave_rgb.clear();
        next_frontier.clear();
        let expand = wave + 1 < 8;
        for &idx_u32 in &frontier {
            let idx = idx_u32 as usize;
            let x = (idx % w) as isize;
            let y = (idx / w) as isize;
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for dy in -1..=1 {
                let ny = y + dy;
                if ny < 0 || ny >= hi {
                    continue;
                }
                let nrow = ny as usize * w;
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    if nx < 0 || nx >= wi {
                        continue;
                    }
                    let ni = nrow + nx as usize;
                    match state[ni] {
                        2 => {
                            r += rgba[ni * 4] as u32;
                            g += rgba[ni * 4 + 1] as u32;
                            b += rgba[ni * 4 + 2] as u32;
                            n += 1;
                        }
                        0 if expand => {
                            state[ni] = 1;
                            next_frontier.push(ni as u32);
                        }
                        _ => {}
                    }
                }
            }
            if let (Some(rn), Some(gn), Some(bn)) = (r.checked_div(n), g.checked_div(n), b.checked_div(n)) {
                wave_rgb.push((idx_u32, [rn as u8, gn as u8, bn as u8]));
            }
        }
        for &(idx_u32, rgb) in &wave_rgb {
            let idx = idx_u32 as usize;
            rgba[idx * 4] = rgb[0];
            rgba[idx * 4 + 1] = rgb[1];
            rgba[idx * 4 + 2] = rgb[2];
            state[idx] = 2;
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

/// RGBA8 -> desktop BC mip chain chosen by `texture_type` and `compression` (only for sizes that are multiples of 4):
/// - `NormalMap` -> BC5 (independent RG channels, mip normals renormalized)
/// - `SingleChannel` -> BC4 (single R channel)
/// - `Low` compression -> BC1 (opaque) / BC3 (alpha)
/// - `Normal` / `High` compression -> BC7 when the BC7 encoder is registered, else BC1/BC3.
pub fn compress_texture_with(t: &mut Texture, texture_type: i32, compression: i32) {
    compress_texture_with_quality(t, texture_type, compression, 50);
}

/// Same as [`compress_texture_with`], applying an explicit `quality` (`0..=100`): values `<= 25` force fast BC1/BC3
/// with low encoder effort, while `>= 75` enable high-quality encoding (for formats/encoders that support it).
pub fn compress_texture_with_quality(t: &mut Texture, texture_type: i32, compression: i32, quality: i32) {
    if t.width % 4 != 0 || t.height % 4 != 0 || compression == TextureImportSettings::COMPRESSION_NONE {
        return;
    }
    let q = quality.clamp(0, 100);
    let normal_map = texture_type == TextureImportSettings::NORMAL_MAP;
    let single_channel = texture_type == TextureImportSettings::SINGLE_CHANNEL;
    let high_quality = q > 25 && (compression == TextureImportSettings::COMPRESSION_HIGH || q >= 75);
    let alpha = !normal_map && !single_channel && t.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
    let format = if normal_map {
        TextureFormat::Bc5
    } else if single_channel {
        TextureFormat::Bc4
    } else if compression == TextureImportSettings::COMPRESSION_LOW || q <= 25 {
        if alpha { TextureFormat::Bc3 } else { TextureFormat::Bc1 }
    } else if has_block_encoder() {
        TextureFormat::Bc7
    } else if alpha {
        TextureFormat::Bc3
    } else {
        TextureFormat::Bc1
    };
    let mut level = std::mem::take(&mut t.rgba);
    let (mut w, mut h) = (t.width as usize, t.height as usize);
    t.mips.clear();
    loop {
        t.mips.push(compress_level_format(format, &level, w, h, t.srgb, high_quality));
        if !t.mipmaps || (w == 1 && h == 1) {
            break;
        }
        let (next, nw, nh) = if normal_map { next_mip_normal(&level, w, h) } else { next_mip(&level, w, h, t.srgb) };
        level = next;
        w = nw;
        h = nh;
    }
    t.format = format;
}

/// Decodes the job's file and applies its import settings.
/// Decodes an encoded image (PNG, JPEG, ...) held in memory to RGBA8: (width, height, pixels).
pub fn decode_image_bytes(bytes: &[u8]) -> Result<(i32, i32, Vec<u8>), String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    Ok((img.width() as i32, img.height() as i32, img.into_raw()))
}

pub fn decode_texture_file(job: &mut TextureJob) -> bool {
    let Ok(bytes) = files::read_binary_file(&job.file) else { return false };
    let is_hdr = job.file.extension().is_some_and(|e| e.eq_ignore_ascii_case("hdr"));
    if is_hdr {
        let img = match image::load_from_memory_with_format(&bytes, image::ImageFormat::Hdr) {
            Ok(i) => i.into_rgb32f(),
            Err(e) => {
                job.error = e.to_string();
                return false;
            }
        };
        let s = job.settings;
        let (mut w, mut h) = (img.width() as usize, img.height() as usize);
        let mut pixels: Vec<[f32; 4]> =
            img.pixels().map(|p| [p[0].max(0.0), p[1].max(0.0), p[2].max(0.0), 1.0]).collect();
        let src_w = w as i32;
        let src_h = h as i32;
        let max_size = s.max_size.max(1) as usize;
        let downsample_f32 = |src: &[[f32; 4]], sw: usize, sh: usize| -> (Vec<[f32; 4]>, usize, usize) {
            let (nw, nh) = ((sw / 2).max(1), (sh / 2).max(1));
            let mut dst = Vec::with_capacity(nw * nh);
            for y in 0..nh {
                let y0 = (y * 2).min(sh - 1);
                let y1 = (y0 + 1).min(sh - 1);
                for x in 0..nw {
                    let x0 = (x * 2).min(sw - 1);
                    let x1 = (x0 + 1).min(sw - 1);
                    let a = src[y0 * sw + x0];
                    let b = src[y0 * sw + x1];
                    let c = src[y1 * sw + x0];
                    let d = src[y1 * sw + x1];
                    dst.push([0, 1, 2, 3].map(|k| 0.25 * (a[k] + b[k] + c[k] + d[k])));
                }
            }
            (dst, nw, nh)
        };
        while w > max_size || h > max_size {
            (pixels, w, h) = downsample_f32(&pixels, w, h);
        }
        let pack_f16 = |src: &[[f32; 4]]| -> Vec<u8> {
            let mut out = Vec::with_capacity(src.len() * 8);
            for p in src {
                for v in *p {
                    out.extend_from_slice(&zengine_math::f16_bits(v.min(65504.0)).to_le_bytes());
                }
            }
            out
        };
        let mut mips = Vec::new();
        let (mut lw, mut lh, mut level) = (w, h, pixels);
        loop {
            mips.push(pack_f16(&level));
            if !s.mipmaps || (lw == 1 && lh == 1) {
                break;
            }
            (level, lw, lh) = downsample_f32(&level, lw, lh);
        }
        let tex = Texture {
            name: job.name.clone(),
            width: w as i32,
            height: h as i32,
            source_width: src_w,
            source_height: src_h,
            srgb: false,
            mipmaps: s.mipmaps,
            wrap_mode: s.wrap,
            filter_mode: s.filter,
            aniso_level: s.aniso,
            rgba: Vec::new(),
            format: TextureFormat::Rgba16Float,
            mips,
            sprite_border: s.sprite_border,
            streaming_mipmaps: false,
            streaming_priority: s.streaming_priority,
            mipmap_bias: s.mipmap_bias,
            readable: s.readable,
            ..Default::default()
        };
        job.tex = Some(tex);
        return true;
    }
    let img = match image::load_from_memory(&bytes) {
        Ok(i) => i.into_rgba8(),
        Err(e) => {
            job.error = e.to_string();
            return false;
        }
    };
    let s = job.settings;
    let normal_map = s.texture_type == TextureImportSettings::NORMAL_MAP;
    let single_channel = s.texture_type == TextureImportSettings::SINGLE_CHANNEL;
    let srgb = !normal_map && !single_channel && s.srgb;
    let (mut w, mut h) = (img.width() as i32, img.height() as i32);
    let mut tex = Texture {
        name: job.name.clone(),
        source_width: w,
        source_height: h,
        rgba: img.into_raw(),
        ..Default::default()
    };
    if normal_map {
        apply_normal_strength(&mut tex.rgba, s.normal_map_strength);
    } else if s.alpha_is_transparency && !single_channel {
        bleed_transparent_rgb(&mut tex.rgba, w as usize, h as usize);
    }
    while w > s.max_size || h > s.max_size {
        halve_image_with(&mut tex.rgba, &mut w, &mut h, srgb, normal_map);
    }
    tex.width = w;
    tex.height = h;
    tex.srgb = srgb;
    tex.mipmaps = s.mipmaps;
    tex.wrap_mode = s.wrap;
    tex.filter_mode = s.filter;
    tex.aniso_level = s.aniso;
    tex.sprite_border = s.sprite_border;
    tex.streaming_mipmaps = s.streaming_mipmaps;
    tex.streaming_priority = s.streaming_priority;
    tex.mipmap_bias = s.mipmap_bias;
    tex.readable = s.readable;
    if s.compression != TextureImportSettings::COMPRESSION_NONE {
        compress_texture_with_quality(&mut tex, s.texture_type, s.compression, s.compression_quality);
    }
    job.tex = Some(tex);
    true
}

/// Texture-compression families the GPU samples ([`set_gpu_compression`]): Basis textures are transcoded to one of
/// them at load, and BC textures are decoded to RGBA8 where the matching family is missing.
pub const GPU_BC: u8 = 1;
pub const GPU_ETC2: u8 = 2;
pub const GPU_ASTC: u8 = 4;
/// BC7 and BC6H (BPTC): always available on desktop D3D12/Vulkan and WebGPU with `texture-compression-bc`;
/// `EXT_texture_compression_bptc` on WebGL 2.
pub const GPU_BPTC: u8 = 8;
/// BC4 and BC5 (RGTC): always available on desktop D3D12/Vulkan and WebGPU with `texture-compression-bc`;
/// `EXT_texture_compression_rgtc` on WebGL 2.
pub const GPU_RGTC: u8 = 16;
/// All desktop BC families (BC1-BC7).
pub const GPU_BC_ALL: u8 = GPU_BC | GPU_BPTC | GPU_RGTC;

static GPU_COMPRESSION: AtomicU8 = AtomicU8::new(GPU_BC_ALL);

/// Tells texture loading which compressed families the GPU samples (a bit set of [`GPU_BC`], [`GPU_ETC2`],
/// [`GPU_ASTC`], [`GPU_BPTC`] and [`GPU_RGTC`]; desktops default to [`GPU_BC_ALL`]). Set by the renderer when it
/// makes the device, before any texture loads: a texture already loaded keeps what it was transcoded to.
pub fn set_gpu_compression(families: u8) {
    GPU_COMPRESSION.store(families, Ordering::Relaxed);
    let names: Vec<&str> =
        [(GPU_BC, "BC"), (GPU_BPTC, "BPTC"), (GPU_RGTC, "RGTC"), (GPU_ETC2, "ETC2"), (GPU_ASTC, "ASTC")]
            .into_iter()
            .filter(|&(bit, _)| families & bit != 0)
            .map(|(_, name)| name)
            .collect();
    let target = if names.is_empty() { "RGBA8, none compressed".to_owned() } else { names.join(", ") };
    zengine_core::log_info!("Compressed textures: {target}");
}

pub fn gpu_compression() -> u8 {
    GPU_COMPRESSION.load(Ordering::Relaxed)
}

/// What a Basis texture becomes on a GPU with the compressed `families`:
/// - `BasisNormal` (RRRG swizzled): BC5 -> EAC RG11 -> RGBA8 (unswizzled)
/// - `BasisSingle`: BC4 -> EAC R11 -> RGBA8
/// - `Basis` (UASTC): BC7 -> ASTC 4x4 (lossless) -> BC1/BC3 -> ETC2 -> RGBA8
/// - `Basis` (ETC1S): BC1 (opaque) / BC7 or BC3 (alpha) -> ETC2 -> ASTC 4x4 -> RGBA8.
fn basis_target(
    families: u8,
    alpha: bool,
    is_uastc: bool,
    basis_format: TextureFormat,
) -> (zengine_basisu::Target, TextureFormat) {
    use zengine_basisu::Target;
    match basis_format {
        TextureFormat::BasisNormal => {
            if families & GPU_RGTC != 0 {
                (Target::Bc5, TextureFormat::Bc5)
            } else if families & GPU_ETC2 != 0 {
                (Target::EacRg, TextureFormat::EacRg)
            } else {
                (Target::Rgba8, TextureFormat::Rgba8)
            }
        }
        TextureFormat::BasisSingle => {
            if families & GPU_RGTC != 0 {
                (Target::Bc4, TextureFormat::Bc4)
            } else if families & GPU_ETC2 != 0 {
                (Target::EacR, TextureFormat::EacR)
            } else {
                (Target::Rgba8, TextureFormat::Rgba8)
            }
        }
        _ if is_uastc => {
            if families & GPU_BPTC != 0 {
                (Target::Bc7, TextureFormat::Bc7)
            } else if families & GPU_ASTC != 0 {
                (Target::Astc4x4, TextureFormat::Astc4x4)
            } else if families & GPU_BC != 0 {
                if alpha { (Target::Bc3, TextureFormat::Bc3) } else { (Target::Bc1, TextureFormat::Bc1) }
            } else if families & GPU_ETC2 != 0 {
                if alpha { (Target::Etc2Rgba, TextureFormat::Etc2Rgba) } else { (Target::Etc1, TextureFormat::Etc2Rgb) }
            } else {
                (Target::Rgba8, TextureFormat::Rgba8)
            }
        }
        _ => match (families, alpha) {
            (f, false) if f & GPU_BC != 0 => (Target::Bc1, TextureFormat::Bc1),
            (f, true) if f & GPU_BPTC != 0 => (Target::Bc7, TextureFormat::Bc7),
            (f, true) if f & GPU_BC != 0 => (Target::Bc3, TextureFormat::Bc3),
            (f, false) if f & GPU_ETC2 != 0 => (Target::Etc1, TextureFormat::Etc2Rgb),
            (f, true) if f & GPU_ETC2 != 0 => (Target::Etc2Rgba, TextureFormat::Etc2Rgba),
            (f, _) if f & GPU_ASTC != 0 => (Target::Astc4x4, TextureFormat::Astc4x4),
            _ => (Target::Rgba8, TextureFormat::Rgba8),
        },
    }
}

/// Unswizzles RRRG normal-map RGBA8 pixels (X in R, Y in A) back to RGB normal map with reconstructed Z.
fn unswizzle_rrrg_normal(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let rx = px[0];
        let gy = px[3];
        let x = rx as f32 * (2.0 / 255.0) - 1.0;
        let y = gy as f32 * (2.0 / 255.0) - 1.0;
        let z = (1.0 - x * x - y * y).max(0.0).sqrt();
        px[0] = rx;
        px[1] = gy;
        px[2] = ((z * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8;
        px[3] = 255;
    }
}

/// Transcodes a Basis texture (`Basis`, `BasisNormal`, `BasisSingle`, its KTX2 file in `mips[0]`) to what a GPU with
/// the compressed `families` samples: every level of the file in `mips`, or only the largest in `rgba` for RGBA8
/// (the renderer makes the mips of those). False when the file is broken or does not match the texture.
pub fn transcode_basis(tex: &mut Texture, families: u8) -> bool {
    if !tex.format.is_basis() || tex.mips.len() != 1 {
        return false;
    }
    let file = std::mem::take(&mut tex.mips).pop().unwrap_or_default();
    transcode_basis_bytes(tex, &file, families)
}

fn transcode_basis_bytes(tex: &mut Texture, file: &[u8], families: u8) -> bool {
    let basis_format = tex.format;
    if !basis_format.is_basis() {
        return false;
    }
    let Some(k) = zengine_basisu::Ktx2::open(file) else { return false };
    if (k.width as i32, k.height as i32) != (tex.width, tex.height) || k.levels == 0 {
        return false;
    }
    let (target, format) = basis_target(families, k.alpha, k.is_uastc, basis_format);
    let levels = if format == TextureFormat::Rgba8 { 1 } else { k.levels };
    let Some(mut out) = k.transcode_levels(levels, target) else { return false };
    if format == TextureFormat::Rgba8 {
        let mut rgba = out.pop().unwrap_or_default();
        if basis_format == TextureFormat::BasisNormal {
            unswizzle_rrrg_normal(&mut rgba);
        }
        tex.rgba = rgba;
    } else {
        tex.mips = out;
    }
    tex.format = format;
    true
}

/// BC1/BC3/BC4/BC5/BC7 levels decoded to RGBA8 (the largest only; the renderer makes the mips), for a GPU without
/// the matching BC family or CPU pixel readers (e.g. cloth paint maps); false for other formats and broken levels.
pub fn decode_bc(tex: &mut Texture) -> bool {
    let format = match tex.format {
        TextureFormat::Bc1 => zengine_basisu::BcFormat::Bc1,
        TextureFormat::Bc3 => zengine_basisu::BcFormat::Bc3,
        TextureFormat::Bc4 => zengine_basisu::BcFormat::Bc4,
        TextureFormat::Bc5 => zengine_basisu::BcFormat::Bc5,
        TextureFormat::Bc7 => zengine_basisu::BcFormat::Bc7,
        _ => return false,
    };
    let (w, h) = (tex.width.max(0) as usize, tex.height.max(0) as usize);
    let Some(level) = tex.mips.first() else { return false };
    if level.len() != w.div_ceil(4) * h.div_ceil(4) * format.block_bytes() {
        return false;
    }
    let Some(rgba) = zengine_basisu::decode_bc_image(format, level, w, h) else { return false };
    tex.rgba = rgba;
    tex.mips.clear();
    tex.format = TextureFormat::Rgba8;
    true
}

/// Decodes Basis KTX2 or any 4x4 block-compressed texture (BC1/3/4/5/7, ETC2 RGB/RGBA, ASTC 4x4) to RGBA8 on CPU.
pub fn decode_compressed(tex: &mut Texture) -> bool {
    if tex.format.is_basis() {
        return transcode_basis(tex, 0);
    }
    let format = match tex.format {
        TextureFormat::Bc1 => zengine_basisu::BlockFormat::Bc1,
        TextureFormat::Bc3 => zengine_basisu::BlockFormat::Bc3,
        TextureFormat::Bc4 => zengine_basisu::BlockFormat::Bc4,
        TextureFormat::Bc5 => zengine_basisu::BlockFormat::Bc5,
        TextureFormat::Bc7 => zengine_basisu::BlockFormat::Bc7,
        TextureFormat::Etc2Rgb => zengine_basisu::BlockFormat::Etc2Rgb,
        TextureFormat::Etc2Rgba => zengine_basisu::BlockFormat::Etc2Rgba,
        TextureFormat::Astc4x4 => zengine_basisu::BlockFormat::Astc4x4,
        _ => return false,
    };
    let (w, h) = (tex.width.max(0) as usize, tex.height.max(0) as usize);
    let Some(level) = tex.mips.first() else { return false };
    if level.len() != w.div_ceil(4) * h.div_ceil(4) * format.block_bytes() {
        return false;
    }
    let Some(rgba) = zengine_basisu::decode_image(format, level, w, h) else { return false };
    tex.rgba = rgba;
    tex.mips.clear();
    tex.format = TextureFormat::Rgba8;
    true
}

const TEXTURE_CACHE_VERSION: u32 = 2;
/// The C++ header struct: 68 bytes of fields padded to 72.
const TEXTURE_HEADER: usize = 72;

/// Whether the texture cache `file` was made from the source whose [`source_stamp`] is `stamp` with the import
/// settings whose [`settings_hash`] is `settings` (header only).
pub fn texture_cache_current(file: &Path, stamp: u64, settings: u64) -> bool {
    read_head(file, TEXTURE_HEADER).is_some_and(|d| {
        d.len() == TEXTURE_HEADER
            && (&d[0..4] == b"PTEX" || &d[0..4] == b"PTXZ")
            && u32::from_le_bytes(rd(&d, 4)) == TEXTURE_CACHE_VERSION
            && u64::from_le_bytes(rd(&d, 8)) == stamp
            && u64::from_le_bytes(rd(&d, 16)) == settings
    })
}

/// The format of the texture cache `file` (header only); None when it is not one.
pub fn texture_cache_format(file: &Path) -> Option<TextureFormat> {
    let d = read_head(file, TEXTURE_HEADER)?;
    (d.len() == TEXTURE_HEADER
        && (&d[0..4] == b"PTEX" || &d[0..4] == b"PTXZ")
        && u32::from_le_bytes(rd(&d, 4)) == TEXTURE_CACHE_VERSION)
        .then(|| TextureFormat::from_i32(i32::from_le_bytes(rd(&d, 40))))
}

/// Compresses an uncompressed `PTEX` texture cache into `PTXZ` (raw-deflated mip payload) when it shrinks by at least
/// 10%. Preserves the 72-byte header intact so header-only queries (`texture_cache_format`, `texture_cache_current`)
/// work without decompressing.
pub fn compress_texture_cache(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() <= TEXTURE_HEADER || &bytes[0..4] != b"PTEX" {
        return None;
    }
    let packed = deflate_if_smaller(&bytes[TEXTURE_HEADER..])?;
    let mut out = Vec::with_capacity(TEXTURE_HEADER + packed.len());
    out.extend_from_slice(b"PTXZ");
    out.extend_from_slice(&bytes[4..TEXTURE_HEADER]);
    out.extend_from_slice(&packed);
    Some(out)
}

/// Fills `job.tex` from its cache when that was made from the source whose [`source_stamp`] is `stamp` with the
/// settings whose [`settings_hash`] is `settings`. A `stamp` of 0 (no source file: a player build ships the cache in
/// its place) takes the cache whatever it was made from. A Basis texture (web builds) is transcoded to what the GPU
/// samples ([`set_gpu_compression`]), and a BC texture is decoded where the GPU has no BC.
pub fn read_texture_cache(job: &mut TextureJob, stamp: u64, settings: u64) -> bool {
    if job.cache.as_os_str().is_empty() {
        return false;
    }
    // Validate the 72-byte header before reading the full payload so stale/corrupt caches skip multi-MB disk reads.
    let Some(head) = read_head(&job.cache, TEXTURE_HEADER) else { return false };
    if head.len() < TEXTURE_HEADER || (&head[0..4] != b"PTEX" && &head[0..4] != b"PTXZ") {
        return false;
    }
    if u32::from_le_bytes(rd(&head, 4)) != TEXTURE_CACHE_VERSION
        || (stamp != 0 && (u64::from_le_bytes(rd(&head, 8)) != stamp || u64::from_le_bytes(rd(&head, 16)) != settings))
    {
        return false;
    }
    let Ok(d) = files::read_binary_file(&job.cache) else { return false };
    if d.len() < TEXTURE_HEADER || (&d[0..4] != b"PTEX" && &d[0..4] != b"PTXZ") {
        return false;
    }
    let compressed = &d[0..4] == b"PTXZ";
    let u32_at = |o: usize| u32::from_le_bytes(rd(&d, o));
    let i32_at = |o: usize| i32::from_le_bytes(rd(&d, o));
    let u64_at = |o: usize| u64::from_le_bytes(rd(&d, o));
    if u32_at(4) != TEXTURE_CACHE_VERSION || (stamp != 0 && (u64_at(8) != stamp || u64_at(16) != settings)) {
        return false;
    }
    let mut tex = Texture {
        name: job.name.clone(),
        width: i32_at(24),
        height: i32_at(28),
        source_width: i32_at(32),
        source_height: i32_at(36),
        format: TextureFormat::from_i32(i32_at(40)),
        srgb: i32_at(44) != 0,
        mipmaps: i32_at(48) != 0,
        wrap_mode: i32_at(52),
        filter_mode: i32_at(56),
        aniso_level: i32_at(60),
        // Not in the cache file: the settings it was made with are the job's (their hash is part of the key).
        sprite_border: job.settings.sprite_border,
        streaming_mipmaps: job.settings.streaming_mipmaps,
        streaming_priority: job.settings.streaming_priority,
        mipmap_bias: job.settings.mipmap_bias,
        readable: job.settings.readable,
        ..Default::default()
    };
    let levels = u32_at(64);
    let inflated;
    let body: &[u8] = if compressed {
        let Some(v) = inflate_raw(&d[TEXTURE_HEADER..]) else { return false };
        inflated = v;
        &inflated
    } else {
        &d[TEXTURE_HEADER..]
    };
    let body_u64 = |o: usize| u64::from_le_bytes(rd(body, o));
    let mut off = 0usize;
    let families = gpu_compression();
    if tex.format.is_basis() && levels == 1 {
        if off + 8 > body.len() {
            return false;
        }
        let size = body_u64(off) as usize;
        off += 8;
        if off + size > body.len() {
            return false;
        }
        if !transcode_basis_bytes(&mut tex, &body[off..off + size], families) {
            job.error = "the texture cache does not decode".into();
            return false;
        }
        job.tex = Some(tex);
        return true;
    }
    for _ in 0..levels {
        if off + 8 > body.len() {
            return false;
        }
        let size = body_u64(off) as usize;
        off += 8;
        if off + size > body.len() {
            return false;
        }
        let level = body[off..off + size].to_vec();
        off += size;
        if tex.format == TextureFormat::Rgba8 {
            tex.rgba = level;
        } else {
            tex.mips.push(level);
        }
    }
    let usable = match tex.format {
        f if f.is_basis() => transcode_basis(&mut tex, families),
        TextureFormat::Bc1 | TextureFormat::Bc3 if families & GPU_BC == 0 => decode_bc(&mut tex),
        TextureFormat::Bc4 | TextureFormat::Bc5 if families & GPU_RGTC == 0 => decode_bc(&mut tex),
        TextureFormat::Bc7 if families & GPU_BPTC == 0 => decode_bc(&mut tex),
        _ => true,
    };
    if !usable {
        job.error = "the texture cache does not decode".into();
        return false;
    }
    job.tex = Some(tex);
    true
}

pub fn write_texture_cache(job: &TextureJob, stamp: u64, settings: u64) {
    let (false, Some(t)) = (job.cache.as_os_str().is_empty(), job.tex.as_ref()) else { return };
    let _ = write_binary(&job.cache, &texture_cache_bytes(t, stamp, settings));
}

/// The texture cache file of `t` (see [`read_texture_cache`] for `stamp` and `settings`).
pub fn texture_cache_bytes(t: &Texture, stamp: u64, settings: u64) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"PTEX");
    put(&mut out, TEXTURE_CACHE_VERSION.to_le_bytes());
    put(&mut out, stamp.to_le_bytes());
    put(&mut out, settings.to_le_bytes());
    for v in [
        t.width,
        t.height,
        t.source_width,
        t.source_height,
        t.format as i32,
        t.srgb as i32,
        t.mipmaps as i32,
        t.wrap_mode,
        t.filter_mode,
        t.aniso_level,
    ] {
        put(&mut out, v.to_le_bytes());
    }
    let levels: Vec<&Vec<u8>> = if t.format == TextureFormat::Rgba8 { vec![&t.rgba] } else { t.mips.iter().collect() };
    put(&mut out, (levels.len() as u32).to_le_bytes());
    out.resize(TEXTURE_HEADER, 0);
    for l in levels {
        put(&mut out, (l.len() as u64).to_le_bytes());
        out.extend_from_slice(l);
    }
    out
}

/// Cache, else decode (and cache the result). Returns whether the file had to be decoded.
pub fn run_texture_job(job: &mut TextureJob) -> bool {
    // Without the source file (stamp 0) the cache is all there is: a player build leaves out the images it ships
    // the cache of.
    let (stamp, settings) = (source_stamp(&job.file), settings_hash(&job.settings));
    if read_texture_cache(job, stamp, settings) {
        return false;
    }
    if decode_texture_file(job) && stamp != 0 {
        write_texture_cache(job, stamp, settings);
    }
    true
}

/// Encodes an RGBA8 image as PNG bytes in memory.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

/// Writes an RGBA8 image as PNG.
pub fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> bool {
    image::save_buffer(path, rgba, width, height, image::ExtendedColorType::Rgba8).is_ok()
}

#[cfg(test)]
mod compressed_cache_tests {
    use super::*;

    #[test]
    fn texture_and_mesh_cache_deflate_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        // Texture PTEX -> PTXZ roundtrip.
        let mut tex = Texture {
            name: "T".into(),
            width: 32,
            height: 32,
            source_width: 32,
            source_height: 32,
            format: TextureFormat::Rgba8,
            rgba: vec![42u8; 32 * 32 * 4],
            ..Default::default()
        };
        let raw = texture_cache_bytes(&tex, 1234, 5678);
        let packed = compress_texture_cache(&raw).expect("uniform RGBA8 should compress");
        assert_eq!(&packed[0..4], b"PTXZ");
        assert!(packed.len() < raw.len() / 2);
        let ptex = dir.path().join("texture.ptex");
        std::fs::write(&ptex, &packed).unwrap();
        assert!(texture_cache_current(&ptex, 1234, 5678));
        assert_eq!(texture_cache_format(&ptex), Some(TextureFormat::Rgba8));
        let mut job = TextureJob {
            name: "T".into(),
            cache: ptex,
            settings: TextureImportSettings::default(),
            ..Default::default()
        };
        assert!(read_texture_cache(&mut job, 0, 0));
        let back = job.tex.unwrap();
        assert_eq!(back.rgba, tex.rgba);
        tex.rgba.clear();

        // Mesh PMSH -> PMSZ roundtrip.
        let mut mesh = Mesh { name: "M".into(), ..Default::default() };
        for i in 0..64u32 {
            mesh.vertices.push(Vertex {
                position: Vec3::new(i as f32, 0.0, 0.0),
                normal: Vec3::new(0.0, 1.0, 0.0),
                uv: Vec2::new(0.0, 0.0),
            });
            mesh.indices.push(i);
        }
        let pmesh = dir.path().join("mesh.pmesh");
        write_mesh_cache(&pmesh, 999, &mesh);
        let raw_mesh = std::fs::read(&pmesh).unwrap();
        let packed_mesh = compress_mesh_cache(&raw_mesh).expect("mesh should compress");
        assert_eq!(&packed_mesh[0..4], b"PMSZ");
        assert!(packed_mesh.len() < raw_mesh.len());
        std::fs::write(&pmesh, &packed_mesh).unwrap();
        assert!(mesh_cache_current(&pmesh, 999));
        let back_mesh = read_mesh_cache(&pmesh, 0, "M").unwrap();
        assert_eq!(back_mesh.vertices.len(), 64);
        assert_eq!(back_mesh.indices, mesh.indices);
    }

    #[test]
    fn texture_import_strength_alpha_bleed_quality_and_cache_fields() {
        // Normal strength scales XY slope and renormalizes.
        let mut nrm = vec![192, 128, 220, 255];
        apply_normal_strength(&mut nrm, 0.0);
        assert_eq!(nrm, vec![128, 128, 255, 255]);
        let mut strong = vec![160, 128, 240, 255];
        let before_x = strong[0];
        apply_normal_strength(&mut strong, 2.0);
        assert!(strong[0] > before_x);

        // Alpha bleed copies opaque RGB into adjacent transparent pixels without touching alpha.
        let mut img = vec![255, 0, 0, 255, 0, 0, 0, 0];
        bleed_transparent_rgb(&mut img, 2, 1);
        assert_eq!(&img[4..8], &[255, 0, 0, 0]);

        // Quality <= 25 forces fast BC1 for opaque textures.
        let mut tex = Texture {
            width: 4,
            height: 4,
            srgb: true,
            mipmaps: false,
            rgba: [200u8, 150, 100, 255].repeat(16),
            ..Default::default()
        };
        compress_texture_with_quality(&mut tex, 0, TextureImportSettings::COMPRESSION_NORMAL, 10);
        assert_eq!(tex.format, TextureFormat::Bc1);

        // Cache hit restores mipmap_bias and readable from job settings.
        let dir = tempfile::tempdir().unwrap();
        let src = Texture {
            name: "T".into(),
            width: 2,
            height: 2,
            srgb: true,
            mipmaps: false,
            rgba: vec![128u8; 2 * 2 * 4],
            ..Default::default()
        };
        let ptex = dir.path().join("t.ptex");
        std::fs::write(&ptex, texture_cache_bytes(&src, 11, 22)).unwrap();
        let mut job = TextureJob {
            name: "T".into(),
            cache: ptex,
            settings: TextureImportSettings { mipmap_bias: -0.75, readable: false, ..Default::default() },
            ..Default::default()
        };
        assert!(read_texture_cache(&mut job, 11, 22));
        let loaded = job.tex.unwrap();
        assert!((loaded.mipmap_bias - -0.75).abs() < 1e-6);
        assert!(!loaded.readable);
    }
}
