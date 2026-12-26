//! Binary import cache for 3D models (`Library/Imported/<guid>/model.pmdl`, magic `PMDL` or `PMDZ`).
//!
//! Stores post-import [`ModelData`] (after [`crate::apply_model_import_settings`]):
//! - Compact JSON metadata for hierarchy, skins, materials, LODs, character and dynamics.
//! - Binary SoA + 4-byte shuffled streams for vertices, normals, UVs, skin weights, bind poses,
//!   sparse blend shapes (delta-varint vertex indices + shuffled deltas) and animation clip curves.
//! - Original encoded image bytes (PNG/JPEG/WebP) for embedded textures so they never bloat into RGBA8.
//!
//! Storing meshes and sparse blend shapes in byte-shuffled SoA layout makes raw-deflate (either in
//! `PMDZ` or in `game.pak` `ZENGPAK2`) shrink large glTF `.bin` files dramatically while remaining
//! 100% lossless and fast to load.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use zengine_assets::import::{decode_image_bytes, encode_png, source_stamp};
use zengine_assets::{BlendShape, Material, Mesh, SkinWeight, Texture, Vertex};
use zengine_core::{Json, files};
use zengine_math::{Aabb, Mat4, Quat, Vec2, Vec3};

use crate::clip::{
    AnimationBinding, AnimationClip, AnimationCurve, AnimationEvent, Keyframe, ObjectBinding, ObjectCurve,
    ObjectKeyframe,
};
use crate::model::{
    ModelClips, ModelData, ModelImportSettings, ModelLods, ModelMesh, ModelNode, ModelPrimitive, ModelSkin,
    gltf_external_buffers, model_external_images,
};

/// File name inside `Library/Imported/<guid>/`.
pub const MODEL_CACHE_FILE: &str = "model.pmdl";

const MODEL_CACHE_VERSION: u32 = 2;
const MODEL_HEADER: usize = 4 + 4 + 8 + 8;

const FLAG_HAS_SKIN: u32 = 1 << 0;
const FLAG_HAS_UV1: u32 = 1 << 1;
const FLAG_HAS_SUBMESHES: u32 = 1 << 2;
const FLAG_HAS_BIND_POSES: u32 = 1 << 3;
const FLAG_HAS_BLEND_SHAPES: u32 = 1 << 4;
const FLAG_HAS_TANGENTS: u32 = 1 << 5;
const FLAG_HAS_EXTRA_UVS: u32 = 1 << 6;

fn fnv_u64(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    h
}

/// Combined source stamp of a model file and its external `.bin` buffers / images (`0` when the model file is absent).
pub fn model_source_stamp(file: &Path) -> u64 {
    let base = source_stamp(file);
    if base == 0 {
        return 0;
    }
    let mut h = fnv_u64(1469598103934665603, base);
    for ext in gltf_external_buffers(file).into_iter().chain(model_external_images(file)) {
        h = fnv_u64(h, source_stamp(&ext));
    }
    h.max(1)
}

/// FNV-1a hash of the model's import settings and GUID (cache key alongside [`model_source_stamp`]).
pub fn model_settings_hash(settings: &ModelImportSettings, guid: &str) -> u64 {
    let mut h = 1469598103934665603u64;
    for b in guid.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    h = (h ^ 0xFF).wrapping_mul(1099511628211);
    let text = serde_json::to_string(&settings.to_json()).unwrap_or_default();
    for b in text.bytes() {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    h
}

fn rd<const N: usize>(d: &[u8], off: usize) -> [u8; N] {
    d.get(off..off + N).and_then(|s| s.try_into().ok()).unwrap_or([0; N])
}

/// Whether `file` is a valid model import cache built from `(stamp, settings_hash)` (header only).
pub fn model_cache_current(file: &Path, stamp: u64, settings_hash: u64) -> bool {
    files::read_head(file, MODEL_HEADER).ok().is_some_and(|d| {
        d.len() == MODEL_HEADER
            && (&d[0..4] == b"PMDL" || &d[0..4] == b"PMDZ")
            && u32::from_le_bytes(rd(&d, 4)) == MODEL_CACHE_VERSION
            && u64::from_le_bytes(rd(&d, 8)) == stamp
            && u64::from_le_bytes(rd(&d, 16)) == settings_hash
    })
}

/// Compresses an uncompressed `PMDL` model cache into `PMDZ` (raw-deflated payload) when it shrinks by at least 10%.
pub fn compress_model_cache(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() <= MODEL_HEADER + 256 || &bytes[0..4] != b"PMDL" {
        return None;
    }
    let payload = &bytes[MODEL_HEADER..];
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(payload).ok()?;
    let packed = z.finish().ok()?;
    if packed.len() * 10 > payload.len() * 9 {
        return None;
    }
    let mut out = Vec::with_capacity(MODEL_HEADER + packed.len());
    out.extend_from_slice(b"PMDZ");
    out.extend_from_slice(&bytes[4..MODEL_HEADER]);
    out.extend_from_slice(&packed);
    Some(out)
}

// ------------------------------------------------------------------------------------------------ JSON metadata

#[derive(Serialize, Deserialize)]
struct CachedNode {
    name: String,
    parent: Option<usize>,
    children: Vec<usize>,
    t: [f32; 3],
    r: [f32; 4],
    s: [f32; 3],
    mesh: Option<usize>,
    skin: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    weights: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    light: Option<usize>,
}

#[derive(Serialize, Deserialize)]
struct CachedPrimitive {
    mesh: Option<usize>,
    material: Option<usize>,
}

#[derive(Serialize, Deserialize)]
struct CachedModelMesh {
    name: String,
    primitives: Vec<CachedPrimitive>,
}

#[derive(Serialize, Deserialize)]
struct CachedMaterial {
    name: String,
    data: Json,
}

#[derive(Serialize, Deserialize)]
struct CachedMeta {
    name: String,
    nodes: Vec<CachedNode>,
    roots: Vec<usize>,
    meshes: Vec<CachedModelMesh>,
    skins: Vec<Vec<usize>>,
    materials: Vec<Option<CachedMaterial>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    height_maps: Vec<Option<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    character: Option<crate::character::Character>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lod_groups: Vec<ModelLods>,
    #[serde(default)]
    dynamics: crate::dynamics::Setup,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cameras: Vec<crate::model::ModelCamera>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lights: Vec<crate::model::ModelLight>,
}

// ------------------------------------------------------------------------------------------------ binary helpers

fn put_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn put_delta_u32s(out: &mut Vec<u8>, vals: &[u32]) {
    let mut prev = 0i64;
    for &v in vals {
        let d = v as i64 - prev;
        let zz = ((d << 1) ^ (d >> 63)) as u64;
        put_varint(out, zz);
        prev = v as i64;
    }
}

/// Writes `vals` as 4 separate byte planes (`b0[n]`, `b1[n]`, `b2[n]`, `b3[n]`) so deflate/zstd compresses
/// float exponent/sign bytes together cleanly (lossless).
fn put_f32_shuffled(out: &mut Vec<u8>, vals: &[f32]) {
    let n = vals.len();
    if n == 0 {
        return;
    }
    let base = out.len();
    out.resize(base + n * 4, 0);
    let dst = &mut out[base..];
    for (i, &v) in vals.iter().enumerate() {
        let b = v.to_le_bytes();
        dst[i] = b[0];
        dst[n + i] = b[1];
        dst[2 * n + i] = b[2];
        dst[3 * n + i] = b[3];
    }
}

fn put_vec3_shuffled(out: &mut Vec<u8>, vals: &[Vec3]) {
    let n = vals.len();
    let mut tmp = Vec::with_capacity(n);
    for axis in 0..3 {
        tmp.clear();
        for v in vals {
            tmp.push(match axis {
                0 => v.x,
                1 => v.y,
                _ => v.z,
            });
        }
        put_f32_shuffled(out, &tmp);
    }
}

fn put_vec2_shuffled(out: &mut Vec<u8>, vals: &[Vec2]) {
    let n = vals.len();
    let mut tmp = Vec::with_capacity(n);
    for axis in 0..2 {
        tmp.clear();
        for v in vals {
            tmp.push(if axis == 0 { v.x } else { v.y });
        }
        put_f32_shuffled(out, &tmp);
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.buf.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes).ok().map(str::to_owned)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0u32;
        for _ in 0..10 {
            let b = self.u8()?;
            out |= ((b & 0x7F) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(out);
            }
            shift += 7;
        }
        None
    }

    fn delta_u32s(&mut self, n: usize) -> Option<Vec<u32>> {
        let mut out = Vec::with_capacity(n);
        let mut prev = 0i64;
        for _ in 0..n {
            let zz = self.varint()?;
            let d = ((zz >> 1) as i64) ^ (-((zz & 1) as i64));
            let val = prev.checked_add(d)?;
            let u = u32::try_from(val).ok()?;
            out.push(u);
            prev = val;
        }
        Some(out)
    }

    fn f32_shuffled(&mut self, n: usize) -> Option<Vec<f32>> {
        if n == 0 {
            return Some(Vec::new());
        }
        let raw = self.take(n.checked_mul(4)?)?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(f32::from_le_bytes([raw[i], raw[n + i], raw[2 * n + i], raw[3 * n + i]]));
        }
        Some(out)
    }

    fn vec3_shuffled(&mut self, n: usize) -> Option<Vec<Vec3>> {
        let xs = self.f32_shuffled(n)?;
        let ys = self.f32_shuffled(n)?;
        let zs = self.f32_shuffled(n)?;
        Some((0..n).map(|i| Vec3::new(xs[i], ys[i], zs[i])).collect())
    }

    fn vec2_shuffled(&mut self, n: usize) -> Option<Vec<Vec2>> {
        let xs = self.f32_shuffled(n)?;
        let ys = self.f32_shuffled(n)?;
        Some((0..n).map(|i| Vec2::new(xs[i], ys[i])).collect())
    }
}

// ------------------------------------------------------------------------------------------------ encode / decode

fn write_mesh(out: &mut Vec<u8>, m: &Mesh) {
    put_str(out, &m.name);
    for f in [m.bounds.min.x, m.bounds.min.y, m.bounds.min.z, m.bounds.max.x, m.bounds.max.y, m.bounds.max.z] {
        put_f32(out, f);
    }
    let nv = m.vertices.len();
    let ni = m.indices.len();
    let mut flags = 0u32;
    if m.skin.len() == nv && nv > 0 {
        flags |= FLAG_HAS_SKIN;
    }
    if m.uv1.len() == nv && nv > 0 {
        flags |= FLAG_HAS_UV1;
    }
    if !m.extra_uvs.is_empty() || m.material_uv_set.is_some() {
        flags |= FLAG_HAS_EXTRA_UVS;
    }
    if !m.sub_meshes.is_empty() {
        flags |= FLAG_HAS_SUBMESHES;
    }
    if !m.bind_poses.is_empty() {
        flags |= FLAG_HAS_BIND_POSES;
    }
    if !m.blend_shapes.is_empty() {
        flags |= FLAG_HAS_BLEND_SHAPES;
    }
    if m.tangents.len() == nv && nv > 0 {
        flags |= FLAG_HAS_TANGENTS;
    }
    put_u32(out, nv as u32);
    put_u32(out, ni as u32);
    put_u32(out, flags);

    // Vertices: SoA + byte-shuffled floats.
    let mut tmp = Vec::with_capacity(nv);
    for get in [
        |v: &Vertex| v.position.x,
        |v: &Vertex| v.position.y,
        |v: &Vertex| v.position.z,
        |v: &Vertex| v.normal.x,
        |v: &Vertex| v.normal.y,
        |v: &Vertex| v.normal.z,
        |v: &Vertex| v.uv.x,
        |v: &Vertex| v.uv.y,
    ] {
        tmp.clear();
        tmp.extend(m.vertices.iter().map(get));
        put_f32_shuffled(out, &tmp);
    }
    if flags & FLAG_HAS_UV1 != 0 {
        put_vec2_shuffled(out, &m.uv1);
    }
    if flags & FLAG_HAS_EXTRA_UVS != 0 {
        put_u32(out, m.material_uv_set.unwrap_or(1));
        let streams = m.extra_uvs.iter().filter(|(index, uvs)| **index >= 2 && uvs.len() == nv);
        put_u32(out, streams.clone().count() as u32);
        for (&index, uvs) in streams {
            put_u32(out, index);
            put_vec2_shuffled(out, uvs);
        }
    }
    // Indices: zigzag + varint delta-coded.
    put_delta_u32s(out, &m.indices);

    if flags & FLAG_HAS_SUBMESHES != 0 {
        put_u32(out, m.sub_meshes.len() as u32);
        for r in &m.sub_meshes {
            put_u32(out, r.start);
            put_u32(out, r.end);
        }
    }
    if flags & FLAG_HAS_SKIN != 0 {
        for k in 0..4 {
            for s in &m.skin {
                put_u8(out, s.joints[k]);
            }
        }
        for k in 0..4 {
            tmp.clear();
            tmp.extend(m.skin.iter().map(|s| s.weights[k]));
            put_f32_shuffled(out, &tmp);
        }
    }
    if flags & FLAG_HAS_BIND_POSES != 0 {
        put_u32(out, m.bind_poses.len() as u32);
        let mut flat = Vec::with_capacity(m.bind_poses.len() * 16);
        for bp in &m.bind_poses {
            for row in &bp.m {
                flat.extend_from_slice(row);
            }
        }
        put_f32_shuffled(out, &flat);
    }
    if flags & FLAG_HAS_BLEND_SHAPES != 0 {
        put_u32(out, m.blend_shapes.len() as u32);
        for bs in &m.blend_shapes {
            put_str(out, &bs.name);
            put_f32(out, bs.default_weight);
            let n = bs.vertices.len().min(bs.positions.len());
            let has_normals = bs.normals.len() == n && n > 0;
            put_u32(out, n as u32);
            put_u8(out, u8::from(has_normals));
            put_delta_u32s(out, &bs.vertices[..n]);
            put_vec3_shuffled(out, &bs.positions[..n]);
            if has_normals {
                put_vec3_shuffled(out, &bs.normals[..n]);
            }
        }
    }
    if flags & FLAG_HAS_TANGENTS != 0 {
        let mut flat = Vec::with_capacity(m.tangents.len() * 4);
        for t in &m.tangents {
            flat.extend_from_slice(t);
        }
        put_f32_shuffled(out, &flat);
    }
}

fn read_mesh(r: &mut Reader<'_>) -> Option<Mesh> {
    let name = r.string()?;
    let min = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
    let max = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
    let nv = r.u32()? as usize;
    let ni = r.u32()? as usize;
    let flags = r.u32()?;

    let px = r.f32_shuffled(nv)?;
    let py = r.f32_shuffled(nv)?;
    let pz = r.f32_shuffled(nv)?;
    let nx = r.f32_shuffled(nv)?;
    let ny = r.f32_shuffled(nv)?;
    let nz = r.f32_shuffled(nv)?;
    let ux = r.f32_shuffled(nv)?;
    let uy = r.f32_shuffled(nv)?;
    let vertices: Vec<Vertex> = (0..nv)
        .map(|i| Vertex {
            position: Vec3::new(px[i], py[i], pz[i]),
            normal: Vec3::new(nx[i], ny[i], nz[i]),
            uv: Vec2::new(ux[i], uy[i]),
        })
        .collect();
    let uv1 = if flags & FLAG_HAS_UV1 != 0 { r.vec2_shuffled(nv)? } else { Vec::new() };
    let mut extra_uvs = std::collections::BTreeMap::new();
    let mut material_uv_set = None;
    if flags & FLAG_HAS_EXTRA_UVS != 0 {
        let set = r.u32()?;
        material_uv_set = (set >= 2).then_some(set);
        for _ in 0..r.u32()? {
            let index = r.u32()?;
            if index < 2 || extra_uvs.insert(index, r.vec2_shuffled(nv)?).is_some() {
                return None;
            }
        }
    }
    let indices = r.delta_u32s(ni)?;

    let mut sub_meshes = Vec::new();
    if flags & FLAG_HAS_SUBMESHES != 0 {
        let n = r.u32()? as usize;
        sub_meshes.reserve(n);
        for _ in 0..n {
            let start = r.u32()?;
            let end = r.u32()?;
            sub_meshes.push(start..end);
        }
    }

    let mut skin = Vec::new();
    if flags & FLAG_HAS_SKIN != 0 {
        let j0 = r.take(nv)?;
        let j1 = r.take(nv)?;
        let j2 = r.take(nv)?;
        let j3 = r.take(nv)?;
        let w0 = r.f32_shuffled(nv)?;
        let w1 = r.f32_shuffled(nv)?;
        let w2 = r.f32_shuffled(nv)?;
        let w3 = r.f32_shuffled(nv)?;
        skin = (0..nv)
            .map(|i| SkinWeight { joints: [j0[i], j1[i], j2[i], j3[i]], weights: [w0[i], w1[i], w2[i], w3[i]] })
            .collect();
    }

    let mut bind_poses = Vec::new();
    if flags & FLAG_HAS_BIND_POSES != 0 {
        let n = r.u32()? as usize;
        let flat = r.f32_shuffled(n.checked_mul(16)?)?;
        bind_poses.reserve(n);
        for chunk in flat.as_chunks::<16>().0 {
            bind_poses.push(Mat4 {
                m: [
                    [chunk[0], chunk[1], chunk[2], chunk[3]],
                    [chunk[4], chunk[5], chunk[6], chunk[7]],
                    [chunk[8], chunk[9], chunk[10], chunk[11]],
                    [chunk[12], chunk[13], chunk[14], chunk[15]],
                ],
            });
        }
    }

    let mut blend_shapes = Vec::new();
    if flags & FLAG_HAS_BLEND_SHAPES != 0 {
        let n_shapes = r.u32()? as usize;
        blend_shapes.reserve(n_shapes);
        for _ in 0..n_shapes {
            let bs_name = r.string()?;
            let default_weight = r.f32()?;
            let n = r.u32()? as usize;
            let has_normals = r.u8()? != 0;
            let vertices = r.delta_u32s(n)?;
            let positions = r.vec3_shuffled(n)?;
            let normals = if has_normals { r.vec3_shuffled(n)? } else { Vec::new() };
            blend_shapes.push(BlendShape { name: bs_name, default_weight, vertices, positions, normals });
        }
    }

    let mut tangents = Vec::new();
    if flags & FLAG_HAS_TANGENTS != 0 {
        let flat = r.f32_shuffled(nv * 4)?;
        tangents = flat.as_chunks::<4>().0.to_vec();
    }

    Some(Mesh {
        name,
        vertices,
        indices,
        sub_meshes,
        bounds: Aabb { min, max },
        skin,
        bind_poses,
        uv1,
        extra_uvs,
        material_uv_set,
        blend_shapes,
        tangents,
    })
}

fn write_clip(out: &mut Vec<u8>, clip: &AnimationClip) {
    put_str(out, &clip.name);
    put_u8(out, u8::from(clip.looping));
    put_f32(out, clip.length);
    put_u32(out, clip.bindings.len() as u32);
    let mut times = Vec::new();
    let mut values = Vec::new();
    for b in &clip.bindings {
        put_str(out, &b.path);
        put_str(out, &b.component);
        put_str(out, &b.property);
        let nk = b.curve.keys.len();
        put_u32(out, nk as u32);
        times.clear();
        values.clear();
        times.extend(b.curve.keys.iter().map(|k| k.time));
        values.extend(b.curve.keys.iter().map(|k| k.value));
        put_f32_shuffled(out, &times);
        put_f32_shuffled(out, &values);
        for k in &b.curve.keys {
            put_u8(out, k.mode.clamp(0, 255) as u8);
        }
    }
    put_u32(out, clip.object_bindings.len() as u32);
    for ob in &clip.object_bindings {
        put_str(out, &ob.path);
        put_str(out, &ob.component);
        put_str(out, &ob.property);
        put_u32(out, ob.curve.keys.len() as u32);
        for k in &ob.curve.keys {
            put_f32(out, k.time);
            put_str(out, &k.value);
        }
    }
    put_u32(out, clip.events.len() as u32);
    for ev in &clip.events {
        put_f32(out, ev.time);
        put_str(out, &ev.function);
        put_str(out, &ev.string_parameter);
        put_f32(out, ev.float_parameter);
        put_i32(out, ev.int_parameter);
    }
}

fn read_clip(r: &mut Reader<'_>) -> Option<AnimationClip> {
    let name = r.string()?;
    let looping = r.u8()? != 0;
    let length = r.f32()?;
    let nb = r.u32()? as usize;
    let mut bindings = Vec::with_capacity(nb);
    for _ in 0..nb {
        let path = r.string()?;
        let component = r.string()?;
        let property = r.string()?;
        let nk = r.u32()? as usize;
        let times = r.f32_shuffled(nk)?;
        let values = r.f32_shuffled(nk)?;
        let modes = r.take(nk)?;
        let keys = (0..nk).map(|i| Keyframe { time: times[i], value: values[i], mode: modes[i] as i32 }).collect();
        bindings.push(AnimationBinding { path, component, property, curve: AnimationCurve { keys } });
    }
    let nob = r.u32()? as usize;
    let mut object_bindings = Vec::with_capacity(nob);
    for _ in 0..nob {
        let path = r.string()?;
        let component = r.string()?;
        let property = r.string()?;
        let nk = r.u32()? as usize;
        let mut keys = Vec::with_capacity(nk);
        for _ in 0..nk {
            keys.push(ObjectKeyframe { time: r.f32()?, value: r.string()? });
        }
        object_bindings.push(ObjectBinding { path, component, property, curve: ObjectCurve { keys } });
    }
    let nev = r.u32()? as usize;
    let mut events = Vec::with_capacity(nev);
    for _ in 0..nev {
        events.push(AnimationEvent {
            time: r.f32()?,
            function: r.string()?,
            string_parameter: r.string()?,
            float_parameter: r.f32()?,
            int_parameter: r.i32()?,
        });
    }
    Some(AnimationClip { name, looping, length, bindings, object_bindings, events })
}

/// Serializes `model` into an uncompressed `PMDL` buffer.
pub fn model_cache_bytes(model: &ModelData, stamp: u64, settings_hash: u64) -> Option<Vec<u8>> {
    // Deduplicate shared Arc<Mesh> handles across primitives.
    let mut unique_meshes: Vec<Arc<Mesh>> = Vec::new();
    let mut cached_meshes = Vec::with_capacity(model.meshes.len());
    for mm in &model.meshes {
        let mut prims = Vec::with_capacity(mm.primitives.len());
        for p in &mm.primitives {
            let mesh_idx = p.mesh.as_ref().map(|arc| {
                if let Some(i) = unique_meshes.iter().position(|u| Arc::ptr_eq(u, arc)) {
                    i
                } else {
                    unique_meshes.push(Arc::clone(arc));
                    unique_meshes.len() - 1
                }
            });
            prims.push(CachedPrimitive { mesh: mesh_idx, material: p.material });
        }
        cached_meshes.push(CachedModelMesh { name: mm.name.clone(), primitives: prims });
    }

    let meta = CachedMeta {
        name: model.name.clone(),
        nodes: model
            .nodes
            .iter()
            .map(|n| CachedNode {
                name: n.name.clone(),
                parent: n.parent,
                children: n.children.clone(),
                t: [n.translation.x, n.translation.y, n.translation.z],
                r: [n.rotation.x, n.rotation.y, n.rotation.z, n.rotation.w],
                s: [n.scale.x, n.scale.y, n.scale.z],
                mesh: n.mesh,
                skin: n.skin,
                weights: n.weights.clone(),
                camera: n.camera,
                light: n.light,
            })
            .collect(),
        roots: model.roots.clone(),
        meshes: cached_meshes,
        skins: model.skins.iter().map(|s| s.joints.clone()).collect(),
        materials: model
            .materials
            .iter()
            .map(|m| m.as_ref().map(|mat| CachedMaterial { name: mat.name.clone(), data: mat.to_json() }))
            .collect(),
        height_maps: model.height_maps.clone(),
        character: model.character.as_deref().cloned(),
        lod_groups: model.lod_groups.clone(),
        dynamics: model.dynamics.clone(),
        cameras: model.cameras.clone(),
        lights: model.lights.clone(),
    };
    let meta_json = serde_json::to_vec(&meta).ok()?;

    let mut out = Vec::with_capacity(MODEL_HEADER + meta_json.len() + 1024);
    out.extend_from_slice(b"PMDL");
    put_u32(&mut out, MODEL_CACHE_VERSION);
    out.extend_from_slice(&stamp.to_le_bytes());
    out.extend_from_slice(&settings_hash.to_le_bytes());

    // 1. Metadata JSON
    put_u32(&mut out, meta_json.len() as u32);
    out.extend_from_slice(&meta_json);

    // 2. Unique meshes
    put_u32(&mut out, unique_meshes.len() as u32);
    for m in &unique_meshes {
        write_mesh(&mut out, m);
    }

    // 3. Animation clips
    put_u32(&mut out, model.clips.0.len() as u32);
    for slot in &model.clips.0 {
        if let Some(clip) = slot {
            put_u8(&mut out, 1);
            write_clip(&mut out, clip);
        } else {
            put_u8(&mut out, 0);
        }
    }

    // 4. Embedded textures (prefer original encoded PNG/JPEG/WebP bytes, fall back to PNG encoding)
    put_u32(&mut out, model.textures.len() as u32);
    for (i, slot) in model.textures.iter().enumerate() {
        let Some(tex) = slot else {
            put_u8(&mut out, 0);
            continue;
        };
        if let Some(Some(raw)) = model.texture_sources.get(i) {
            put_u8(&mut out, 1);
            put_str(&mut out, &tex.name);
            put_u32(&mut out, raw.len() as u32);
            out.extend_from_slice(raw);
        } else if tex.width > 0
            && tex.height > 0
            && let Some(png) = encode_png(tex.width as u32, tex.height as u32, &tex.rgba)
        {
            put_u8(&mut out, 1);
            put_str(&mut out, &tex.name);
            put_u32(&mut out, png.len() as u32);
            out.extend_from_slice(&png);
        } else {
            put_u8(&mut out, 2);
            put_str(&mut out, &tex.name);
            put_i32(&mut out, tex.width);
            put_i32(&mut out, tex.height);
            put_u32(&mut out, tex.rgba.len() as u32);
            out.extend_from_slice(&tex.rgba);
        }
    }

    Some(out)
}

/// Writes `model` to `file` atomically.
pub fn write_model_cache(file: &Path, stamp: u64, settings_hash: u64, model: &ModelData) -> bool {
    let Some(data) = model_cache_bytes(model, stamp, settings_hash) else { return false };
    if let Some(dir) = file.parent()
        && std::fs::create_dir_all(dir).is_err()
    {
        return false;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    if std::fs::write(&tmp, &data).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, file).is_err() {
        let ok = std::fs::copy(&tmp, file).is_ok();
        let _ = std::fs::remove_file(&tmp);
        return ok;
    }
    true
}

/// Reads a `PMDL`/`PMDZ` model cache from `file`. A `stamp` of 0 (source file omitted in a player build)
/// accepts the cache regardless of its recorded source stamp and settings hash.
pub fn read_model_cache(file: &Path, stamp: u64, settings_hash: u64) -> Option<ModelData> {
    let d = files::read_binary_file(file).ok()?;
    decode_model_cache(&d, stamp, settings_hash)
}

/// Decodes a `PMDL`/`PMDZ` buffer into [`ModelData`].
pub fn decode_model_cache(d: &[u8], stamp: u64, settings_hash: u64) -> Option<ModelData> {
    decode_import(d, stamp, settings_hash, false)
}

// The player cannot regenerate an editable .zmodel. Its two UV channels fit the v1
// format. Still require the exact stamp and settings when running a source project.
pub(crate) fn decode_import(d: &[u8], stamp: u64, settings_hash: u64, player_zmodel: bool) -> Option<ModelData> {
    if d.len() < MODEL_HEADER || (&d[0..4] != b"PMDL" && &d[0..4] != b"PMDZ") {
        return None;
    }
    let compressed = &d[0..4] == b"PMDZ";
    let version = u32::from_le_bytes(rd(d, 4));
    let st = u64::from_le_bytes(rd(d, 8));
    let sh = u64::from_le_bytes(rd(d, 16));
    let legacy_player = version == 1 && (stamp == 0 || player_zmodel);
    if (!legacy_player && version != MODEL_CACHE_VERSION) || (stamp != 0 && (st != stamp || sh != settings_hash)) {
        return None;
    }
    let inflated;
    let body: &[u8] = if compressed {
        let mut buf = Vec::new();
        flate2::read::DeflateDecoder::new(&d[MODEL_HEADER..]).read_to_end(&mut buf).ok()?;
        inflated = buf;
        &inflated
    } else {
        &d[MODEL_HEADER..]
    };

    let mut r = Reader::new(body);
    let meta_len = r.u32()? as usize;
    let meta_bytes = r.take(meta_len)?;
    let meta: CachedMeta = serde_json::from_slice(meta_bytes).ok()?;

    let n_meshes = r.u32()? as usize;
    let mut unique_meshes = Vec::with_capacity(n_meshes);
    for _ in 0..n_meshes {
        unique_meshes.push(Arc::new(read_mesh(&mut r)?));
    }

    let n_clips = r.u32()? as usize;
    let mut clips = Vec::with_capacity(n_clips);
    for _ in 0..n_clips {
        let present = r.u8()? != 0;
        if present {
            clips.push(Some(Arc::new(read_clip(&mut r)?)));
        } else {
            clips.push(None);
        }
    }

    let n_tex = r.u32()? as usize;
    let mut textures = Vec::with_capacity(n_tex);
    let mut texture_sources = Vec::with_capacity(n_tex);
    for _ in 0..n_tex {
        match r.u8()? {
            0 => {
                textures.push(None);
                texture_sources.push(None);
            }
            1 => {
                let name = r.string()?;
                let len = r.u32()? as usize;
                let raw = r.take(len)?;
                let (width, height, rgba) = decode_image_bytes(raw).ok()?;
                textures.push(Some(Arc::new(Texture { name, width, height, rgba, ..Default::default() })));
                texture_sources.push(Some(Arc::from(raw)));
            }
            2 => {
                let name = r.string()?;
                let width = r.i32()?;
                let height = r.i32()?;
                let len = r.u32()? as usize;
                let rgba = r.take(len)?.to_vec();
                textures.push(Some(Arc::new(Texture { name, width, height, rgba, ..Default::default() })));
                texture_sources.push(None);
            }
            _ => return None,
        }
    }

    let meshes = meta
        .meshes
        .into_iter()
        .map(|mm| ModelMesh {
            name: mm.name,
            primitives: mm
                .primitives
                .into_iter()
                .map(|p| ModelPrimitive {
                    mesh: p.mesh.and_then(|i| unique_meshes.get(i).cloned()),
                    material: p.material,
                })
                .collect(),
        })
        .collect();

    let nodes = meta
        .nodes
        .into_iter()
        .map(|n| ModelNode {
            name: n.name,
            parent: n.parent,
            children: n.children,
            translation: Vec3::new(n.t[0], n.t[1], n.t[2]),
            rotation: Quat::new(n.r[0], n.r[1], n.r[2], n.r[3]),
            scale: Vec3::new(n.s[0], n.s[1], n.s[2]),
            mesh: n.mesh,
            skin: n.skin,
            weights: n.weights,
            camera: n.camera,
            light: n.light,
        })
        .collect();

    let materials =
        meta.materials.into_iter().map(|m| m.map(|cm| Arc::new(Material::from_json(&cm.data, &cm.name)))).collect();

    Some(ModelData {
        name: meta.name,
        nodes,
        roots: meta.roots,
        meshes,
        skins: meta.skins.into_iter().map(|joints| ModelSkin { joints }).collect(),
        materials,
        height_maps: meta.height_maps,
        textures,
        texture_sources,
        clips: ModelClips(clips),
        character: meta.character.map(Arc::new),
        lod_groups: meta.lod_groups,
        dynamics: meta.dynamics,
        cameras: meta.cameras,
        lights: meta.lights,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_project_zmodel_still_checks_the_stamp_and_import_settings() {
        let model = ModelData { name: "Tree".into(), ..ModelData::default() };
        // Without any extra UV streams the two payload formats are identical.
        let mut v1 = model_cache_bytes(&model, 123, 456).unwrap();
        v1[4..8].copy_from_slice(&1_u32.to_le_bytes());
        assert_eq!(decode_import(&v1, 123, 456, true).unwrap().name, "Tree");
        assert!(decode_import(&v1, 124, 456, true).is_none());
        assert!(decode_import(&v1, 123, 457, true).is_none());
        assert!(decode_model_cache(&v1, 123, 456).is_none());
        assert!(decode_model_cache(&v1, 0, 0).is_some());
    }

    #[test]
    fn model_cache_roundtrip_with_skin_morphs_clips_and_compression() {
        // Build a synthetic skinned mesh with 400 vertices and 12 sparse morph targets.
        let mut vertices = Vec::new();
        let mut uv1 = Vec::new();
        let mut skin = Vec::new();
        for i in 0..400u32 {
            let f = i as f32 * 0.05;
            vertices.push(Vertex {
                position: Vec3::new(f, (f * 0.5).sin(), (f * 0.25).cos()),
                normal: Vec3::new(0.0, 1.0, 0.0),
                uv: Vec2::new(f * 0.01, 1.0 - f * 0.01),
            });
            uv1.push(Vec2::new(f * 0.02, f * 0.03));
            skin.push(SkinWeight {
                joints: [(i % 4) as u8, ((i + 1) % 4) as u8, 0, 0],
                weights: [0.75, 0.25, 0.0, 0.0],
            });
        }
        let mut indices = Vec::new();
        for i in 0..398u32 {
            indices.extend([i, i + 1, i + 2]);
        }
        let mut blend_shapes = Vec::new();
        for k in 0..12 {
            let mut bs =
                BlendShape { name: format!("Morph{k}"), default_weight: k as f32 * 0.05, ..Default::default() };
            for v in (k * 20..k * 20 + 60).map(|v| v as u32) {
                bs.vertices.push(v);
                bs.positions.push(Vec3::new(0.01 * k as f32, 0.02, -0.005));
                if k % 2 == 0 {
                    bs.normals.push(Vec3::new(0.0, 0.1, 0.0));
                }
            }
            blend_shapes.push(bs);
        }
        let mut mesh = Mesh {
            name: "HeroMesh".into(),
            vertices,
            indices,
            sub_meshes: vec![0..600, 600..1194],
            skin,
            bind_poses: vec![Mat4::IDENTITY; 4],
            extra_uvs: [(3, uv1.clone()), (12, vec![Vec2::new(0.25, 0.75); uv1.len()])].into(),
            material_uv_set: Some(12),
            uv1,
            blend_shapes,
            ..Default::default()
        };
        mesh.recalculate_bounds();

        let mut clip = AnimationClip { name: "Walk".into(), looping: true, length: 1.0, ..Default::default() };
        let b = clip.get_or_add("Root/Hip", "Transform", "localPosition.y");
        b.curve.keys = vec![
            Keyframe { time: 0.0, value: 0.0, mode: 1 },
            Keyframe { time: 0.5, value: 0.25, mode: 1 },
            Keyframe { time: 1.0, value: 0.0, mode: 1 },
        ];
        clip.events.push(AnimationEvent {
            time: 0.5,
            function: "OnStep".into(),
            string_parameter: "left".into(),
            float_parameter: 1.0,
            int_parameter: 2,
        });

        let rgba = vec![128u8; 8 * 8 * 4];
        let png = encode_png(8, 8, &rgba).unwrap();
        let model = ModelData {
            name: "Hero".into(),
            nodes: vec![ModelNode {
                name: "Root".into(),
                mesh: Some(0),
                skin: Some(0),
                weights: vec![0.1; 12],
                ..Default::default()
            }],
            roots: vec![0],
            meshes: vec![ModelMesh {
                name: "HeroMesh".into(),
                primitives: vec![ModelPrimitive { mesh: Some(Arc::new(mesh)), material: Some(0) }],
            }],
            skins: vec![ModelSkin { joints: vec![0] }],
            materials: vec![Some(Arc::new(Material {
                name: "Skin".into(),
                albedo_map: "abcd#tex0".into(),
                roughness: 0.4,
                double_sided: true,
                ..Default::default()
            }))],
            height_maps: vec![None],
            textures: vec![Some(Arc::new(Texture {
                name: "Albedo".into(),
                width: 8,
                height: 8,
                rgba,
                ..Default::default()
            }))],
            texture_sources: vec![Some(Arc::from(png))],
            clips: ModelClips(vec![Some(Arc::new(clip)), None]),
            character: None,
            lod_groups: Vec::new(),
            dynamics: Default::default(),
            cameras: Vec::new(),
            lights: Vec::new(),
        };

        let raw = model_cache_bytes(&model, 12345, 67890).expect("encode PMDL");
        assert_eq!(&raw[0..4], b"PMDL");
        let packed = compress_model_cache(&raw).expect("compress PMDZ");
        assert_eq!(&packed[0..4], b"PMDZ");
        assert!(packed.len() * 2 < raw.len(), "expected >2x compression: raw={} packed={}", raw.len(), packed.len());

        // Exact lossless roundtrip from both PMDL and PMDZ, and stamp=0 cache-only mode.
        for buf in [&raw, &packed] {
            assert!(decode_model_cache(buf, 99999, 67890).is_none(), "stale stamp rejected");
            assert!(decode_model_cache(buf, 12345, 11111).is_none(), "stale settings rejected");
            let back = decode_model_cache(buf, 0, 0).expect("cache-only decode");
            assert_eq!(back.name, model.name);
            assert_eq!(back.roots, model.roots);
            assert_eq!(back.nodes.len(), 1);
            assert_eq!(back.nodes[0].weights, model.nodes[0].weights);
            let m0 = model.meshes[0].primitives[0].mesh.as_ref().unwrap();
            let m1 = back.meshes[0].primitives[0].mesh.as_ref().unwrap();
            assert_eq!(m1.vertices, m0.vertices);
            assert_eq!(m1.indices, m0.indices);
            assert_eq!(m1.sub_meshes, m0.sub_meshes);
            assert_eq!(m1.skin, m0.skin);
            assert_eq!(m1.bind_poses, m0.bind_poses);
            assert_eq!(m1.uv1, m0.uv1);
            assert_eq!(m1.extra_uvs, m0.extra_uvs);
            assert_eq!(m1.material_uv_set, Some(12));
            assert_eq!(m1.material_uvs(), m0.material_uvs());
            assert_eq!(m1.blend_shapes, m0.blend_shapes);
            assert_eq!(back.materials[0].as_ref().unwrap().albedo_map, "abcd#tex0");
            assert_eq!(back.textures[0].as_ref().unwrap().width, 8);
            assert_eq!(back.clips.0.len(), 2);
            assert!(back.clips.0[1].is_none());
            assert_eq!(back.clips.get(0).unwrap().as_ref(), model.clips.get(0).unwrap().as_ref());
        }
    }
}
