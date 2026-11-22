//! Import of source files: OBJ meshes, texture decoding / downscaling / block compression, and the import
//! cache in `Library/Imported/<guid>/` (`mesh.pmesh`, `texture.ptex`, same binary layout as the C++ engine).
//!
//! Everything here is free of AssetDatabase state, so texture jobs run on worker threads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

use zengine_core::files;
use zengine_math::{Vec2, Vec3};

use crate::types::{Mesh, Texture, TextureFormat, TextureImportSettings, Vertex};

/// Changes when the file is written or resized (0 when it does not exist).
pub fn source_stamp(p: &Path) -> u64 {
    let Ok(meta) = std::fs::metadata(p) else { return 0 };
    file_time(&meta) ^ meta.len().wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Last write time in the units of the C++ `file_time_type` (100 ns ticks since 1601 on Windows).
pub fn file_time(meta: &std::fs::Metadata) -> u64 {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.last_write_time()
    }
    #[cfg(not(windows))]
    {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64)
    }
}

/// [`file_time`] of a path; 0 when it does not exist.
pub fn file_stamp(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| file_time(&m))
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
    d[off..off + N].try_into().expect("bounds checked")
}

fn vertex_bytes(v: &Vertex, out: &mut Vec<u8>) {
    for f in [v.position.x, v.position.y, v.position.z, v.normal.x, v.normal.y, v.normal.z, v.uv.x, v.uv.y] {
        put(out, f.to_le_bytes());
    }
}

/// The first `n` bytes of a file (fewer when it is shorter).
fn read_head(file: &Path, n: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::with_capacity(n);
    std::fs::File::open(file).ok()?.take(n as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

/// Whether the mesh cache `file` was made from the source whose [`source_stamp`] is `stamp` (header only).
pub fn mesh_cache_current(file: &Path, stamp: u64) -> bool {
    read_head(file, MESH_HEADER).is_some_and(|d| {
        d.len() == MESH_HEADER
            && &d[0..4] == b"PMSH"
            && u32::from_le_bytes(rd(&d, 4)) == MESH_CACHE_VERSION
            && u64::from_le_bytes(rd(&d, 8)) == stamp
    })
}

/// The cached mesh made from the source whose [`source_stamp`] is `stamp`. A `stamp` of 0 (no source file: a
/// player build ships the cache in its place) takes the cache whatever it was made from.
pub fn read_mesh_cache(file: &Path, stamp: u64, name: &str) -> Option<Mesh> {
    let d = files::read_binary_file(file).ok()?;
    if d.len() < MESH_HEADER || &d[0..4] != b"PMSH" {
        return None;
    }
    let version = u32::from_le_bytes(rd(&d, 4));
    let st = u64::from_le_bytes(rd(&d, 8));
    let nv = u64::from_le_bytes(rd(&d, 16)) as usize;
    let ni = u64::from_le_bytes(rd(&d, 24)) as usize;
    if version != MESH_CACHE_VERSION
        || (stamp != 0 && st != stamp)
        || d.len() != MESH_HEADER + nv * VERTEX_BYTES + ni * 4
    {
        return None;
    }
    let f = |off: usize| f32::from_le_bytes(rd(&d, off));
    let mut m = Mesh { name: name.to_owned(), ..Default::default() };
    m.bounds.min = Vec3::new(f(32), f(36), f(40));
    m.bounds.max = Vec3::new(f(44), f(48), f(52));
    m.vertices = (0..nv)
        .map(|i| {
            let o = MESH_HEADER + i * VERTEX_BYTES;
            Vertex {
                position: Vec3::new(f(o), f(o + 4), f(o + 8)),
                normal: Vec3::new(f(o + 12), f(o + 16), f(o + 20)),
                uv: Vec2::new(f(o + 24), f(o + 28)),
            }
        })
        .collect();
    let base = MESH_HEADER + nv * VERTEX_BYTES;
    m.indices = (0..ni).map(|i| u32::from_le_bytes(rd(&d, base + i * 4))).collect();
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
    let (ow, oh) = (*w as usize, *h as usize);
    let (nw, nh) = ((ow / 2).max(1), (oh / 2).max(1));
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let (x0, x1) = ((x * 2).min(ow - 1), (x * 2 + 1).min(ow - 1));
            let (y0, y1) = ((y * 2).min(oh - 1), (y * 2 + 1).min(oh - 1));
            for c in 0..4 {
                let sum = px[(y0 * ow + x0) * 4 + c] as u32
                    + px[(y0 * ow + x1) * 4 + c] as u32
                    + px[(y1 * ow + x0) * 4 + c] as u32
                    + px[(y1 * ow + x1) * 4 + c] as u32;
                out[(y * nw + x) * 4 + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    *px = out;
    *w = nw as i32;
    *h = nh as i32;
}

static TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| (i as f32 / 255.0).powf(2.2)));

/// Next mip level (2x2 box filter; colour averaged in linear space for sRGB images, as the GPU does).
pub fn next_mip(src: &[u8], w: usize, h: usize, srgb: bool) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut dst = vec![0u8; nw * nh * 4];
    let lin = &*TO_LINEAR;
    for y in 0..nh {
        for x in 0..nw {
            let (x0, x1, y0, y1) =
                ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1), (y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
            let p = [(y0 * w + x0) * 4, (y0 * w + x1) * 4, (y1 * w + x0) * 4, (y1 * w + x1) * 4];
            let o = (y * nw + x) * 4;
            for c in 0..4 {
                dst[o + c] = if srgb && c < 3 {
                    let v = (lin[src[p[0] + c] as usize]
                        + lin[src[p[1] + c] as usize]
                        + lin[src[p[2] + c] as usize]
                        + lin[src[p[3] + c] as usize])
                        * 0.25;
                    ((v.powf(1.0 / 2.2) * 255.0).round() as i32).clamp(0, 255) as u8
                } else {
                    ((src[p[0] + c] as u32 + src[p[1] + c] as u32 + src[p[2] + c] as u32 + src[p[3] + c] as u32 + 2)
                        / 4) as u8
                };
            }
        }
    }
    (dst, nw, nh)
}

/// BC1 (8 bytes per 4x4 block) or BC3 (16 bytes, with alpha) blocks of one level; edges are clamped.
pub fn compress_level(rgba: &[u8], w: usize, h: usize, alpha: bool) -> Vec<u8> {
    let (bx, by) = (w.div_ceil(4), h.div_ceil(4));
    let format = if alpha { texpresso::Format::Bc3 } else { texpresso::Format::Bc1 };
    let bytes = format.block_size();
    let params = texpresso::Params { algorithm: texpresso::Algorithm::IterativeClusterFit, ..Default::default() };
    let mut out = vec![0u8; bx * by * bytes];
    for y in 0..by {
        for x in 0..bx {
            let mut block = [[0u8; 4]; 16];
            for j in 0..4 {
                for i in 0..4 {
                    let (sx, sy) = ((x * 4 + i).min(w - 1), (y * 4 + j).min(h - 1));
                    let s = (sy * w + sx) * 4;
                    block[j * 4 + i].copy_from_slice(&rgba[s..s + 4]);
                }
            }
            let o = (y * bx + x) * bytes;
            format.compress_block_masked(block, 0xFFFF, params, &mut out[o..o + bytes]);
        }
    }
    out
}

/// RGBA8 -> BC1/BC3 mip chain (only for sizes that are multiples of 4, which block formats need).
pub fn compress_texture(t: &mut Texture) {
    if t.width % 4 != 0 || t.height % 4 != 0 {
        return;
    }
    let alpha = t.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
    let mut level = std::mem::take(&mut t.rgba);
    let (mut w, mut h) = (t.width as usize, t.height as usize);
    t.mips.clear();
    loop {
        t.mips.push(compress_level(&level, w, h, alpha));
        if !t.mipmaps || (w == 1 && h == 1) {
            break;
        }
        let (next, nw, nh) = next_mip(&level, w, h, t.srgb);
        level = next;
        w = nw;
        h = nh;
    }
    t.format = if alpha { TextureFormat::Bc3 } else { TextureFormat::Bc1 };
}

/// Decodes the job's file and applies its import settings.
/// Decodes an encoded image (PNG, JPEG, ...) held in memory to RGBA8: (width, height, pixels).
pub fn decode_image_bytes(bytes: &[u8]) -> Result<(i32, i32, Vec<u8>), String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    Ok((img.width() as i32, img.height() as i32, img.into_raw()))
}

pub fn decode_texture_file(job: &mut TextureJob) -> bool {
    let Ok(bytes) = files::read_binary_file(&job.file) else { return false };
    let img = match image::load_from_memory(&bytes) {
        Ok(i) => i.into_rgba8(),
        Err(e) => {
            job.error = e.to_string();
            return false;
        }
    };
    let s = job.settings;
    let (mut w, mut h) = (img.width() as i32, img.height() as i32);
    let mut tex = Texture {
        name: job.name.clone(),
        source_width: w,
        source_height: h,
        rgba: img.into_raw(),
        ..Default::default()
    };
    while w > s.max_size || h > s.max_size {
        halve_image(&mut tex.rgba, &mut w, &mut h);
    }
    tex.width = w;
    tex.height = h;
    tex.srgb = s.texture_type != TextureImportSettings::NORMAL_MAP && s.srgb;
    tex.mipmaps = s.mipmaps;
    tex.wrap_mode = s.wrap;
    tex.filter_mode = s.filter;
    tex.aniso_level = s.aniso;
    tex.sprite_border = s.sprite_border;
    tex.streaming_mipmaps = s.streaming_mipmaps;
    tex.streaming_priority = s.streaming_priority;
    if s.compression == 1 {
        compress_texture(&mut tex);
    }
    job.tex = Some(tex);
    true
}

/// Texture-compression families the GPU samples ([`set_gpu_compression`]): Basis textures are transcoded to one of
/// them at load, and BC textures are decoded to RGBA8 where BC is missing.
pub const GPU_BC: u8 = 1;
pub const GPU_ETC2: u8 = 2;
pub const GPU_ASTC: u8 = 4;

static GPU_COMPRESSION: AtomicU8 = AtomicU8::new(GPU_BC);

/// Tells texture loading which compressed families the GPU samples (a bit set of [`GPU_BC`], [`GPU_ETC2`] and
/// [`GPU_ASTC`]; desktops have BC, which is the default). Set by the renderer when it makes the device, before any
/// texture loads: a texture already loaded keeps what it was transcoded to.
pub fn set_gpu_compression(families: u8) {
    GPU_COMPRESSION.store(families, Ordering::Relaxed);
    let names: Vec<&str> = [(GPU_BC, "BC"), (GPU_ETC2, "ETC2"), (GPU_ASTC, "ASTC")]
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

/// What a Basis texture becomes on a GPU with the compressed `families`, by whether it has alpha: BC where there
/// is BC (desktop browsers), else ETC2 (phones, opaque ETC1 blocks read as ETC2 RGB8), else ASTC, else RGBA8.
fn basis_target(families: u8, alpha: bool) -> (zengine_basisu::Target, TextureFormat) {
    use zengine_basisu::Target;
    match (families, alpha) {
        (f, false) if f & GPU_BC != 0 => (Target::Bc1, TextureFormat::Bc1),
        (f, true) if f & GPU_BC != 0 => (Target::Bc3, TextureFormat::Bc3),
        (f, false) if f & GPU_ETC2 != 0 => (Target::Etc1, TextureFormat::Etc2Rgb),
        (f, true) if f & GPU_ETC2 != 0 => (Target::Etc2Rgba, TextureFormat::Etc2Rgba),
        (f, _) if f & GPU_ASTC != 0 => (Target::Astc4x4, TextureFormat::Astc4x4),
        _ => (Target::Rgba8, TextureFormat::Rgba8),
    }
}

/// Transcodes a [`TextureFormat::Basis`] texture (its KTX2 file in `mips[0]`) to what a GPU with the compressed
/// `families` samples: every level of the file in `mips`, or only the largest in `rgba` for RGBA8 (the renderer
/// makes the mips of those). False when the file is broken or does not match the texture.
pub fn transcode_basis(tex: &mut Texture, families: u8) -> bool {
    if tex.format != TextureFormat::Basis || tex.mips.len() != 1 {
        return false;
    }
    let file = std::mem::take(&mut tex.mips).pop().unwrap_or_default();
    let Some(k) = zengine_basisu::Ktx2::open(&file) else { return false };
    if (k.width as i32, k.height as i32) != (tex.width, tex.height) || k.levels == 0 {
        return false;
    }
    let (target, format) = basis_target(families, k.alpha);
    let levels = if format == TextureFormat::Rgba8 { 1 } else { k.levels };
    let mut out = Vec::with_capacity(levels as usize);
    for level in 0..levels {
        let Some(data) = k.transcode(level, target) else { return false };
        out.push(data);
    }
    if format == TextureFormat::Rgba8 {
        tex.rgba = out.pop().unwrap_or_default();
    } else {
        tex.mips = out;
    }
    tex.format = format;
    true
}

/// BC1/BC3 levels decoded to RGBA8 (the largest only; the renderer makes the mips), for a GPU without BC; false
/// for other formats and broken levels.
pub fn decode_bc(tex: &mut Texture) -> bool {
    let format = match tex.format {
        TextureFormat::Bc1 => texpresso::Format::Bc1,
        TextureFormat::Bc3 => texpresso::Format::Bc3,
        _ => return false,
    };
    let (w, h) = (tex.width.max(0) as usize, tex.height.max(0) as usize);
    let Some(level) = tex.mips.first() else { return false };
    if level.len() != w.div_ceil(4) * h.div_ceil(4) * format.block_size() {
        return false;
    }
    let mut rgba = vec![0u8; w * h * 4];
    format.decompress(level, w, h, &mut rgba);
    tex.rgba = rgba;
    tex.mips.clear();
    tex.format = TextureFormat::Rgba8;
    true
}

const TEXTURE_CACHE_VERSION: u32 = 1;
/// The C++ header struct: 68 bytes of fields padded to 72.
const TEXTURE_HEADER: usize = 72;

/// Whether the texture cache `file` was made from the source whose [`source_stamp`] is `stamp` with the import
/// settings whose [`settings_hash`] is `settings` (header only).
pub fn texture_cache_current(file: &Path, stamp: u64, settings: u64) -> bool {
    read_head(file, TEXTURE_HEADER).is_some_and(|d| {
        d.len() == TEXTURE_HEADER
            && &d[0..4] == b"PTEX"
            && u32::from_le_bytes(rd(&d, 4)) == TEXTURE_CACHE_VERSION
            && u64::from_le_bytes(rd(&d, 8)) == stamp
            && u64::from_le_bytes(rd(&d, 16)) == settings
    })
}

/// The format of the texture cache `file` (header only); None when it is not one.
pub fn texture_cache_format(file: &Path) -> Option<TextureFormat> {
    let d = read_head(file, TEXTURE_HEADER)?;
    (d.len() == TEXTURE_HEADER && &d[0..4] == b"PTEX" && u32::from_le_bytes(rd(&d, 4)) == TEXTURE_CACHE_VERSION)
        .then(|| TextureFormat::from_i32(i32::from_le_bytes(rd(&d, 40))))
}

/// Fills `job.tex` from its cache when that was made from the source whose [`source_stamp`] is `stamp` with the
/// settings whose [`settings_hash`] is `settings`. A `stamp` of 0 (no source file: a player build ships the cache in
/// its place) takes the cache whatever it was made from. A Basis texture (web builds) is transcoded to what the GPU
/// samples ([`set_gpu_compression`]), and a BC texture is decoded where the GPU has no BC.
pub fn read_texture_cache(job: &mut TextureJob, stamp: u64, settings: u64) -> bool {
    if job.cache.as_os_str().is_empty() {
        return false;
    }
    let Ok(d) = files::read_binary_file(&job.cache) else { return false };
    if d.len() < TEXTURE_HEADER || &d[0..4] != b"PTEX" {
        return false;
    }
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
        ..Default::default()
    };
    let levels = u32_at(64);
    let mut off = TEXTURE_HEADER;
    for _ in 0..levels {
        if off + 8 > d.len() {
            return false;
        }
        let size = u64_at(off) as usize;
        off += 8;
        if off + size > d.len() {
            return false;
        }
        let level = d[off..off + size].to_vec();
        off += size;
        if tex.format == TextureFormat::Rgba8 {
            tex.rgba = level;
        } else {
            tex.mips.push(level);
        }
    }
    let families = gpu_compression();
    let usable = match tex.format {
        TextureFormat::Basis => transcode_basis(&mut tex, families),
        TextureFormat::Bc1 | TextureFormat::Bc3 if families & GPU_BC == 0 => decode_bc(&mut tex),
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
fn texture_cache_bytes(t: &Texture, stamp: u64, settings: u64) -> Vec<u8> {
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

/// basisu's quality and effort for web builds' ETC1S textures (quality barely changes the size or the look of
/// ETC1S; effort 2 takes a second or a few per texture). [`BASIS_PARAMS`] names them.
#[cfg(feature = "basis-encoder")]
const BASIS_QUALITY: i32 = 75;
#[cfg(feature = "basis-encoder")]
const BASIS_EFFORT: i32 = 2;
/// The encoder settings a Basis texture cache was made with (web builds keep their caches in a folder of this
/// name: other settings make other files).
#[cfg(feature = "basis-encoder")]
pub const BASIS_PARAMS: &str = "etc1s-q75-e2";

/// The texture cache of `job` as web builds ship it: its mip chain in an ETC1S KTX2 file ([`TextureFormat::Basis`],
/// one level), with the stamp and settings of the source, so that the player takes it as it takes the BC cache.
/// Only for the textures whose import cache is BC (compressed textures of sizes that are multiples of 4); None for
/// the others and when the source does not decode.
#[cfg(feature = "basis-encoder")]
pub fn basis_texture_cache(job: &TextureJob) -> Option<Vec<u8>> {
    if !matches!(texture_cache_format(&job.cache), Some(TextureFormat::Bc1 | TextureFormat::Bc3)) {
        return None;
    }
    let (stamp, settings) = (source_stamp(&job.file), settings_hash(&job.settings));
    let mut plain = TextureJob { cache: PathBuf::new(), tex: None, ..job.clone() };
    plain.settings.compression = 0;
    if stamp == 0 || !decode_texture_file(&mut plain) {
        return None;
    }
    let mut t = plain.tex?;
    let (w, h) = (t.width as usize, t.height as usize);
    if w % 4 != 0 || h % 4 != 0 {
        return None;
    }
    let mut levels = vec![(std::mem::take(&mut t.rgba), w, h)];
    while t.mipmaps && levels.last().is_some_and(|l| l.1 > 1 || l.2 > 1) {
        let (px, w, h) = levels.last()?;
        levels.push(next_mip(px, *w, *h, t.srgb));
    }
    let refs: Vec<(&[u8], u32, u32)> = levels.iter().map(|(px, w, h)| (px.as_slice(), *w as u32, *h as u32)).collect();
    let file = zengine_basisu::encode_etc1s(&refs, t.srgb, BASIS_QUALITY, BASIS_EFFORT)?;
    t.format = TextureFormat::Basis;
    t.mips = vec![file];
    Some(texture_cache_bytes(&t, stamp, settings))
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

/// Writes an RGBA8 image as PNG.
pub fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> bool {
    image::save_buffer(path, rgba, width, height, image::ExtendedColorType::Rgba8).is_ok()
}
