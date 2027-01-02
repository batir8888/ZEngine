//! 3D model import (port of Model.h / Model.cpp): glTF 2.0 / GLB parsing into a node hierarchy, meshes, skins,
//! materials, textures and animation clips; model import settings; instantiation into a scene.
//!
//! Sub-assets of a model are addressed with references of the form `"<model guid>#<kind><index>"`:
//!   `#m<mesh>.<primitive>` mesh primitive, `#m<mesh>` combined skinned mesh, `#mat<i>` material, `#tex<i>` texture, `#anim<i>` animation clip.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Map;
use zengine_assets::import::decode_image_bytes;
use zengine_assets::{AssetDatabase, AssetType, BlendShape, Material, Mesh, SkinWeight, Texture, Vertex};
use zengine_core::{Json, ObjectId, files};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, RAD2DEG, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Animator, Camera, Light, LodGroup, MeshCollider, MeshRenderer, SkinnedMeshRenderer};

use crate::clip::{AnimationClip, KeyMode, Keyframe, get_bool, get_f32, get_i32, get_str};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelCamera {
    pub orthographic: bool,
    /// Vertical field of view in degrees (perspective).
    pub field_of_view: f32,
    /// Half-height (orthographic).
    pub ortho_size: f32,
    pub near_clip: f32,
    pub far_clip: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelLight {
    /// 0 directional, 1 point, 2 spot (`LightType`).
    pub light_type: i32,
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    /// Outer cone full angle in degrees (spot).
    pub spot_angle: f32,
    /// Inner cone full angle in degrees (spot, `< 0` uses default).
    pub inner_spot_angle: f32,
}

#[derive(Clone, Debug)]
pub struct ModelNode {
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
    pub camera: Option<usize>,
    pub light: Option<usize>,
    /// Morph target weights of this node's mesh instance (glTF `node.weights`); empty = the mesh's own.
    pub weights: Vec<f32>,
}

impl Default for ModelNode {
    fn default() -> Self {
        Self {
            name: String::new(),
            parent: None,
            children: Vec::new(),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            mesh: None,
            skin: None,
            camera: None,
            light: None,
            weights: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ModelSkin {
    /// Node indices; vertex joint indices address this list. Invalid entries of the file are kept (as
    /// `usize::MAX`) so the list stays aligned with the bind poses; they bind to no bone.
    pub joints: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelPrimitive {
    pub mesh: Option<Arc<Mesh>>,
    pub material: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelMesh {
    pub name: String,
    pub primitives: Vec<ModelPrimitive>,
}

/// Append channels after the vertex stream. Each primitive can map its own material's
/// secondary chart into the common rendering slot. Missing charts fall back to UV0.
fn append_uvs(combined: &mut Mesh, part: &Mesh) {
    let start = combined.vertices.len() - part.vertices.len();
    let prefix = &combined.vertices[..start];
    let append = |dst: &mut Vec<Vec2>, src: &[Vec2]| {
        if dst.is_empty() {
            dst.extend(prefix.iter().map(|v| v.uv));
        }
        if src.len() == part.vertices.len() {
            dst.extend_from_slice(src);
        } else {
            dst.extend(part.vertices.iter().map(|v| v.uv));
        }
    };
    if !combined.uv1.is_empty() || !part.material_uvs().is_empty() {
        append(&mut combined.uv1, part.material_uvs());
    }
    for &set in part.extra_uvs.keys() {
        combined.extra_uvs.entry(set).or_default();
    }
    for (set, dst) in &mut combined.extra_uvs {
        append(dst, part.extra_uvs.get(set).map_or(&[], Vec::as_slice));
    }
}

impl ModelMesh {
    /// Keep the old per-primitive objects for rigid meshes and mixed or incomplete skins.
    pub fn shared_skin(&self) -> bool {
        self.primitives.len() > 1 && self.primitives.iter().all(|p| p.mesh.as_ref().is_some_and(|m| m.is_skinned()))
    }

    /// Concatenate after import settings (including welding). Each original primitive keeps a contiguous
    /// range. Bones and morph weights address the whole glTF mesh, sparse morph deltas address its vertices.
    pub(crate) fn combined_skin(&self) -> Option<Mesh> {
        if !self.shared_skin() {
            return None;
        }
        let first = self.primitives.first()?.mesh.as_ref()?;
        let mut mesh = Mesh { name: self.name.clone(), bind_poses: first.bind_poses.clone(), ..Default::default() };
        for p in &self.primitives {
            let part = p.mesh.as_ref()?;
            let base = u32::try_from(mesh.vertices.len()).ok()?;
            let start = u32::try_from(mesh.indices.len()).ok()?;
            mesh.vertices.extend_from_slice(&part.vertices);
            mesh.skin.extend_from_slice(&part.skin);
            mesh.indices.extend(part.indices.iter().map(|&i| base + i));
            mesh.sub_meshes.push(start..u32::try_from(mesh.indices.len()).ok()?);
            append_uvs(&mut mesh, part);
            for (i, src) in part.blend_shapes.iter().enumerate() {
                if i == mesh.blend_shapes.len() {
                    mesh.blend_shapes.push(BlendShape {
                        name: src.name.clone(),
                        default_weight: src.default_weight,
                        ..Default::default()
                    });
                }
                let dst = &mut mesh.blend_shapes[i];
                if !src.normals.is_empty() || !dst.normals.is_empty() {
                    dst.normals.resize(dst.vertices.len(), Vec3::ZERO);
                    dst.normals.extend_from_slice(&src.normals);
                    dst.normals.resize(dst.vertices.len() + src.vertices.len(), Vec3::ZERO);
                }
                dst.vertices.extend(src.vertices.iter().map(|&v| base + v));
                dst.positions.extend_from_slice(&src.positions);
            }
        }
        mesh.recalculate_bounds();
        Some(mesh)
    }
}

/// Animation clips of a model by index (`"#anim<i>"`). Clips left out by the import settings are empty slots so the
/// others keep their indices (sub-asset references). [`ModelClips::get`] skips empty slots; the slot vector is
/// reachable through `Deref`.
#[derive(Clone, Debug, Default)]
pub struct ModelClips(pub Vec<Option<Arc<AnimationClip>>>);

impl ModelClips {
    /// The clip in slot `i` (`None` when out of range or left out).
    pub fn get(&self, i: usize) -> Option<&Arc<AnimationClip>> {
        self.0.get(i)?.as_ref()
    }
}

impl Deref for ModelClips {
    type Target = Vec<Option<Arc<AnimationClip>>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ModelClips {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ModelLods {
    pub nodes: Vec<usize>,
    pub heights: Vec<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelData {
    pub name: String,
    pub nodes: Vec<ModelNode>,
    /// Scene root nodes.
    pub roots: Vec<usize>,
    pub meshes: Vec<ModelMesh>,
    pub skins: Vec<ModelSkin>,
    pub materials: Vec<Option<Arc<Material>>>,
    /// Optional embedded displacement-map indices for editable GLB round trips.
    pub height_maps: Vec<Option<usize>>,
    pub textures: Vec<Option<Arc<Texture>>>,
    /// Original encoded bytes (PNG/JPEG/WebP) corresponding to `textures`, kept so `model.pmdl` cache
    /// does not re-encode JPEGs into bloated PNGs.
    pub texture_sources: Vec<Option<Arc<[u8]>>>,
    /// Curve paths are relative to the instantiated root object.
    pub clips: ModelClips,
    pub character: Option<Arc<crate::character::Character>>,
    pub lod_groups: Vec<ModelLods>,
    pub dynamics: crate::dynamics::Setup,
    pub cameras: Vec<ModelCamera>,
    pub lights: Vec<ModelLight>,
}

impl ModelData {
    /// Path of a node below the instantiated container ("Armature/Hips/Spine").
    /// The rest rotation of each node by its [`node_path`](Self::node_path), for
    /// [`AnimationClip::continuous_rotations`].
    pub fn rest_rotations(&self) -> HashMap<String, Quat> {
        (0..self.nodes.len()).map(|i| (self.node_path(i), self.nodes[i].rotation)).collect()
    }

    pub fn node_path(&self, node: usize) -> String {
        let mut parts = Vec::new();
        let mut n = Some(node);
        while let Some(i) = n {
            parts.push(self.nodes[i].name.as_str());
            n = self.nodes[i].parent;
        }
        parts.reverse();
        parts.join("/")
    }

    /// Unique, non-empty names among siblings (roots, then each node's children) so that animation paths resolve
    /// unambiguously.
    pub fn unique_node_names(&mut self) {
        let fix = |nodes: &mut [ModelNode], siblings: &[usize]| {
            let mut used = std::collections::HashSet::new();
            for &idx in siblings {
                let n = &mut nodes[idx];
                if n.name.is_empty() {
                    n.name = format!("Node{idx}");
                }
                let base = n.name.clone();
                let mut k = 1;
                while used.contains(&n.name) {
                    n.name = format!("{base}_{k}");
                    k += 1;
                }
                used.insert(n.name.clone());
            }
        };
        fix(&mut self.nodes, &self.roots);
        for i in 0..self.nodes.len() {
            let children = self.nodes[i].children.clone();
            fix(&mut self.nodes, &children);
        }
    }

    /// Combines all rigid LOD0 mesh primitives of the model into one static mesh in model space.
    /// Used when a bare model asset (without `#m<mesh>.<prim>`) is bound directly to a `MeshRenderer`
    /// or `MeshCollider`.
    pub fn combined_static_mesh(&self) -> Option<Arc<Mesh>> {
        let mut excluded = vec![false; self.nodes.len()];
        let mut stack = Vec::new();
        for family in &self.lod_groups {
            for &ni in family.nodes.iter().skip(1) {
                if ni < excluded.len() && !excluded[ni] {
                    excluded[ni] = true;
                    stack.push(ni);
                }
            }
        }
        while let Some(ni) = stack.pop() {
            for &child in &self.nodes[ni].children {
                if child < excluded.len() && !excluded[child] {
                    excluded[child] = true;
                    stack.push(child);
                }
            }
        }

        let mut worlds = vec![Mat4::IDENTITY; self.nodes.len()];
        let mut computed = vec![false; self.nodes.len()];
        fn compute_world(
            nodes: &[ModelNode],
            ni: usize,
            worlds: &mut [Mat4],
            computed: &mut [bool],
            visiting: &mut [bool],
        ) -> Mat4 {
            if computed[ni] {
                return worlds[ni];
            }
            if visiting[ni] {
                return Mat4::IDENTITY;
            }
            visiting[ni] = true;
            let n = &nodes[ni];
            let local = Mat4::trs(n.translation, n.rotation, n.scale);
            let world = match n.parent {
                Some(p) if p < nodes.len() => local * compute_world(nodes, p, worlds, computed, visiting),
                _ => local,
            };
            visiting[ni] = false;
            worlds[ni] = world;
            computed[ni] = true;
            world
        }
        let mut visiting = vec![false; self.nodes.len()];
        for ni in 0..self.nodes.len() {
            compute_world(&self.nodes, ni, &mut worlds, &mut computed, &mut visiting);
        }

        let mut parts: Vec<(Mat4, &Arc<Mesh>)> = Vec::new();
        for (ni, n) in self.nodes.iter().enumerate() {
            if excluded[ni] {
                continue;
            }
            let Some(mi) = n.mesh else { continue };
            let Some(mm) = self.meshes.get(mi) else { continue };
            for prim in &mm.primitives {
                if let Some(m) = &prim.mesh
                    && !m.vertices.is_empty()
                {
                    parts.push((worlds[ni], m));
                }
            }
        }
        if parts.is_empty() {
            for mm in &self.meshes {
                for prim in &mm.primitives {
                    if let Some(m) = &prim.mesh
                        && !m.vertices.is_empty()
                    {
                        parts.push((Mat4::IDENTITY, m));
                    }
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        if parts.len() == 1 && parts[0].0 == Mat4::IDENTITY {
            return Some(Arc::clone(parts[0].1));
        }

        let mut combined = Mesh { name: self.name.clone(), ..Default::default() };
        for (world, part) in parts {
            let base = u32::try_from(combined.vertices.len()).ok()?;
            let normal_mat = world.inverse().transposed();
            let r0 = Vec3::new(world.m[0][0], world.m[0][1], world.m[0][2]);
            let r1 = Vec3::new(world.m[1][0], world.m[1][1], world.m[1][2]);
            let r2 = Vec3::new(world.m[2][0], world.m[2][1], world.m[2][2]);
            let flipped = r0.cross(r1).dot(r2) < 0.0;

            combined.vertices.reserve(part.vertices.len());
            for v in &part.vertices {
                let position = world.transform_point(v.position);
                let n = normal_mat.transform_dir(v.normal);
                let normal = if n.length() > 1e-12 { n.normalize() } else { v.normal };
                combined.vertices.push(Vertex { position, normal, uv: v.uv });
            }
            append_uvs(&mut combined, part);
            combined.indices.reserve(part.indices.len());
            if flipped {
                let (tris, rem) = part.indices.as_chunks::<3>();
                for tri in tris {
                    combined.indices.push(base + tri[0]);
                    combined.indices.push(base + tri[2]);
                    combined.indices.push(base + tri[1]);
                }
                for &idx in rem {
                    combined.indices.push(base + idx);
                }
            } else {
                combined.indices.extend(part.indices.iter().map(|&idx| base + idx));
            }
        }
        combined.recalculate_bounds();
        Some(Arc::new(combined))
    }
}

// ------------------------------------------------------------------------------------------------ JSON helpers

fn obj(j: &Json) -> &Map<String, Json> {
    static EMPTY: std::sync::LazyLock<Map<String, Json>> = std::sync::LazyLock::new(Map::new);
    j.as_object().unwrap_or(&EMPTY)
}

/// Integer value of `k` (C++ `j.value(k, def)` with an int default).
fn int(j: &Json, k: &str, def: i64) -> i64 {
    j.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(def)
}

/// Index value of `k`; negative or missing values are `None`.
fn index(j: &Json, k: &str) -> Option<usize> {
    usize::try_from(int(j, k, -1)).ok()
}

fn float(j: &Json, k: &str, def: f32) -> f32 {
    get_f32(obj(j), k, def)
}

fn array<'a>(j: &'a Json, k: &str) -> &'a [Json] {
    j.get(k).and_then(Json::as_array).map_or(&[], Vec::as_slice)
}

/// The floats of array `k` when it has at least `n` elements (non-numbers read as 0).
fn floats(j: &Json, k: &str, n: usize) -> Option<Vec<f32>> {
    let a = array(j, k);
    (a.len() >= n).then(|| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
}

// ------------------------------------------------------------------------------------------------ decoding

fn decode_base64(s: &str) -> Vec<u8> {
    const CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut table = [-1i8; 256];
    for (i, &c) in CHARS.iter().enumerate() {
        table[c as usize] = i as i8;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0);
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let v = table[c as usize];
        if v < 0 {
            continue;
        }
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
}

/// "%XX" escapes of a URI (strtol semantics: the leading hex digits of the two characters, 0 if none).
fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let mut v = 0u8;
            for &c in &b[i + 1..i + 3] {
                let Some(d) = (c as char).to_digit(16) else { break };
                v = v.wrapping_mul(16).wrapping_add(d as u8);
            }
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The data of a "data:...;base64,..." URI (`None` when malformed).
fn data_uri(uri: &str) -> Option<Vec<u8>> {
    uri.find(',').map(|comma| decode_base64(&uri[comma + 1..]))
}

/// Decodes an encoded image held in memory to RGBA8.
fn decode_image(data: &[u8]) -> Option<(i32, i32, Vec<u8>)> {
    decode_image_bytes(data).ok()
}

// ------------------------------------------------------------------------------------------------ glTF reader

/// One accessor component at the start of `q` as a float (glTF component type `ct`).
fn component(q: &[u8], ct: i64, normalized: bool) -> f32 {
    match ct {
        5126 => f32::from_le_bytes([q[0], q[1], q[2], q[3]]),
        5121 => {
            if normalized {
                q[0] as f32 / 255.0
            } else {
                q[0] as f32
            }
        }
        5120 => {
            let s = q[0] as i8;
            if normalized { (s as f32 / 127.0).max(-1.0) } else { s as f32 }
        }
        5123 => {
            let s = u16::from_le_bytes([q[0], q[1]]);
            if normalized { s as f32 / 65535.0 } else { s as f32 }
        }
        5122 => {
            let s = i16::from_le_bytes([q[0], q[1]]);
            if normalized { (s as f32 / 32767.0).max(-1.0) } else { s as f32 }
        }
        5125 => u32::from_le_bytes([q[0], q[1], q[2], q[3]]) as f32,
        _ => 0.0,
    }
}

struct GltfReader {
    doc: Json,
    buffers: Vec<Vec<u8>>,
    base_dir: PathBuf,
}

impl GltfReader {
    fn load_buffers(&mut self, glb_bin: Option<&[u8]>) -> Result<(), String> {
        self.buffers.clear();
        for b in array(&self.doc, "buffers") {
            let data = if let Some(uri) = b.get("uri").and_then(Json::as_str) {
                if uri.starts_with("data:") {
                    data_uri(uri).ok_or("malformed data URI")?
                } else {
                    files::read_binary_file(self.base_dir.join(url_decode(uri)))
                        .map_err(|_| format!("cannot read buffer '{uri}'"))?
                }
            } else if let Some(bin) = glb_bin {
                bin.to_vec()
            } else {
                return Err("buffer without data".into());
            };
            self.buffers.push(data);
        }
        Ok(())
    }

    /// Raw bytes and byte stride (0 = tightly packed) of a buffer view.
    fn view(&self, index: i64) -> Option<(&[u8], usize)> {
        let v = array(&self.doc, "bufferViews").get(usize::try_from(index).ok()?)?;
        let buf = self.buffers.get(usize::try_from(int(v, "buffer", 0)).ok()?)?;
        let off = int(v, "byteOffset", 0).max(0) as usize;
        let len = int(v, "byteLength", 0).max(0) as usize;
        let data = buf.get(off..off.checked_add(len)?)?;
        Some((data, int(v, "byteStride", 0).max(0) as usize))
    }

    /// Reads an accessor into floats (normalized integer types are converted to 0..1 / -1..1), with its sparse
    /// substitutions (Blender writes shape keys that way) over the dense values or zeros. Returns the values, the
    /// component count per element and the element count.
    fn read_floats(&self, accessor: i64) -> Option<(Vec<f32>, usize, usize)> {
        let a = array(&self.doc, "accessors").get(usize::try_from(accessor).ok()?)?;
        let comps = match get_str(obj(a), "type", "SCALAR").as_str() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            "MAT3" => 9,
            _ => 4,
        };
        let n = int(a, "count", 0).max(0) as usize;
        let ct = int(a, "componentType", 5126);
        let normalized = get_bool(obj(a), "normalized", false);
        let csize = match ct {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            _ => 4,
        };
        let elem = csize * comps;
        let mut out = vec![0.0f32; n * comps];
        if let Some(bv) = a.get("bufferView") {
            let (p, stride) = self.view(bv.as_i64().unwrap_or(-1))?;
            let base = int(a, "byteOffset", 0).max(0) as usize;
            let step = if stride > 0 { stride } else { elem };
            if n > 0 && base.checked_add(step.checked_mul(n - 1)?)?.checked_add(elem)? > p.len() {
                return None;
            }
            for i in 0..n {
                let e = base + step * i;
                for c in 0..comps {
                    out[i * comps + c] = component(&p[e + csize * c..], ct, normalized);
                }
            }
        } // without one, all zeros (before the sparse values)
        if let Some(sp) = a.get("sparse") {
            let count = int(sp, "count", 0).max(0) as usize;
            let (ij, vj) = (sp.get("indices")?, sp.get("values")?);
            let (ip, _) = self.view(int(ij, "bufferView", -1))?;
            let (vp, _) = self.view(int(vj, "bufferView", -1))?;
            let (ibase, vbase) = (int(ij, "byteOffset", 0).max(0) as usize, int(vj, "byteOffset", 0).max(0) as usize);
            let isize: usize = match int(ij, "componentType", 5125) {
                5121 => 1,
                5123 => 2,
                _ => 4,
            };
            if ibase.checked_add(isize.checked_mul(count)?)? > ip.len()
                || vbase.checked_add(elem.checked_mul(count)?)? > vp.len()
            {
                return None;
            }
            for k in 0..count {
                let q = &ip[ibase + isize * k..];
                let i = match isize {
                    1 => q[0] as usize,
                    2 => u16::from_le_bytes([q[0], q[1]]) as usize,
                    _ => u32::from_le_bytes([q[0], q[1], q[2], q[3]]) as usize,
                };
                if i >= n {
                    return None;
                }
                for c in 0..comps {
                    out[i * comps + c] = component(&vp[vbase + elem * k + csize * c..], ct, normalized);
                }
            }
        }
        Some((out, comps, n))
    }

    /// Integer indices are read as integers (through f32, 32-bit indices above 2^24 would lose precision).
    fn read_indices(&self, accessor: i64) -> Option<Vec<u32>> {
        let a = array(&self.doc, "accessors").get(usize::try_from(accessor).ok()?)?;
        let ct = int(a, "componentType", 5126);
        let csize = match ct {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => {
                let (f, comps, _) = self.read_floats(accessor)?;
                return (comps == 1).then(|| f.iter().map(|&v| v as u32).collect());
            }
        };
        if get_str(obj(a), "type", "SCALAR") != "SCALAR" {
            return None;
        }
        let n = int(a, "count", 0).max(0) as usize;
        let Some(bv) = a.get("bufferView") else { return Some(vec![0; n]) }; // all zeros
        let (p, stride) = self.view(bv.as_i64().unwrap_or(-1))?;
        let base = int(a, "byteOffset", 0).max(0) as usize;
        let step = if stride > 0 { stride } else { csize };
        if n > 0 && base.checked_add(step.checked_mul(n - 1)?)?.checked_add(csize)? > p.len() {
            return None;
        }
        Some(
            (0..n)
                .map(|i| {
                    let q = &p[base + step * i..];
                    match csize {
                        1 => q[0] as u32,
                        2 => u16::from_le_bytes([q[0], q[1]]) as u32,
                        _ => u32::from_le_bytes([q[0], q[1], q[2], q[3]]),
                    }
                })
                .collect(),
        )
    }
}

// Right-handed (glTF) to left-handed (engine): mirror X.
#[doc(hidden)]
pub fn flip_pos(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(-x, y, z)
}
#[doc(hidden)]
pub fn flip_rot(x: f32, y: f32, z: f32, w: f32) -> Quat {
    Quat::new(x, -y, -z, w)
}

#[doc(hidden)]
pub fn flip_matrix(col_major: &[f32]) -> Mat4 {
    // Columns of M become rows: the row-vector form of M.
    let f = [-1.0, 1.0, 1.0, 1.0];
    let mut m = Mat4::ZERO;
    for i in 0..4 {
        for j in 0..4 {
            m.m[i][j] = col_major[i * 4 + j] * f[i] * f[j];
        }
    }
    m
}

/// Splits a GLB container into its JSON text and first BIN chunk.
fn read_glb(bytes: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    let (mut json, mut bin) = (Vec::new(), None);
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let len = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let ty = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]);
        pos += 8;
        if pos + len > bytes.len() {
            break;
        }
        if ty == 0x4E4F534A {
            json = bytes[pos..pos + len].to_vec();
        } else if ty == 0x004E4942 && bin.is_none() {
            bin = Some(bytes[pos..pos + len].to_vec());
        }
        pos += (len + 3) & !3;
    }
    (json, bin)
}

fn load_texture_slot(r: &GltfReader, im: &Json) -> Option<(Arc<Texture>, Arc<[u8]>)> {
    let mut data = Vec::new();
    if let Some(uri) = im.get("uri").and_then(Json::as_str) {
        if uri.starts_with("data:") {
            data = data_uri(uri).unwrap_or_default();
        } else {
            data = files::read_binary_file(r.base_dir.join(url_decode(uri))).unwrap_or_default();
        }
    } else if let Some(bv) = im.get("bufferView")
        && let Some((p, _)) = r.view(bv.as_i64().unwrap_or(-1))
    {
        data = p.to_vec();
    }
    if data.is_empty() {
        return None;
    }
    let (width, height, rgba) = decode_image(&data)?;
    if rgba.is_empty() {
        return None;
    }
    let tex = Arc::new(Texture { name: get_str(obj(im), "name", "Image"), width, height, rgba, ..Default::default() });
    Some((tex, Arc::from(data)))
}

/// External `.bin` buffer files referenced by a `.gltf` JSON file.
pub fn gltf_external_buffers(file: &Path) -> Vec<PathBuf> {
    if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
        return Vec::new();
    }
    let Ok(text) = files::read_text_file(file) else { return Vec::new() };
    let Ok(doc) = serde_json::from_str::<Json>(&text) else { return Vec::new() };
    let base = file.parent().map(Path::to_owned).unwrap_or_default();
    array(&doc, "buffers")
        .iter()
        .filter_map(|b| b.get("uri").and_then(Json::as_str))
        .filter(|uri| !uri.starts_with("data:"))
        .map(|uri| base.join(url_decode(uri)))
        .collect()
}

/// Image files a model (.gltf, .glb, .fbx) loads from disk itself: glTF images with an external `uri`, resolved
/// against the model's folder, and FBX textures it does not embed. A player build ships them as they are even when
/// their own import cache is current.
pub fn model_external_images(file: &Path) -> Vec<PathBuf> {
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbx")) {
        return crate::assets::fbx_external_images(file);
    }
    let Some(bytes) = files::read_binary_file(file).ok().filter(|b| b.len() >= 12) else { return Vec::new() };
    let doc = if bytes.starts_with(b"glTF") {
        serde_json::from_slice::<Json>(&read_glb(&bytes).0).ok()
    } else {
        serde_json::from_slice::<Json>(&bytes).ok()
    };
    let Some(doc) = doc else { return Vec::new() };
    let base = file.parent().map(Path::to_owned).unwrap_or_default();
    array(&doc, "images")
        .iter()
        .filter_map(|im| im.get("uri").and_then(Json::as_str))
        .filter(|uri| !uri.starts_with("data:"))
        .map(|uri| base.join(url_decode(uri)))
        .collect()
}

/// All external files a model (.gltf, .glb, .fbx) references on disk (external images + external glTF buffers),
/// reading and parsing the model file only once.
pub fn model_externals(file: &Path) -> Vec<PathBuf> {
    if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("fbx")) {
        return crate::assets::fbx_external_images(file);
    }
    let Some(bytes) = files::read_binary_file(file).ok().filter(|b| b.len() >= 12) else { return Vec::new() };
    let is_glb = bytes.starts_with(b"glTF");
    let doc = if is_glb {
        serde_json::from_slice::<Json>(&read_glb(&bytes).0).ok()
    } else {
        serde_json::from_slice::<Json>(&bytes).ok()
    };
    let Some(doc) = doc else { return Vec::new() };
    let base = file.parent().map(Path::to_owned).unwrap_or_default();
    let mut out: Vec<PathBuf> = array(&doc, "images")
        .iter()
        .filter_map(|im| im.get("uri").and_then(Json::as_str))
        .filter(|uri| !uri.starts_with("data:"))
        .map(|uri| base.join(url_decode(uri)))
        .collect();
    if !is_glb && file.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
        out.extend(
            array(&doc, "buffers")
                .iter()
                .filter_map(|b| b.get("uri").and_then(Json::as_str))
                .filter(|uri| !uri.starts_with("data:"))
                .map(|uri| base.join(url_decode(uri))),
        );
    }
    out
}

/// Parses a .gltf (with external or embedded buffers) or .glb file. `model_ref` is the model's asset GUID; it is
/// used to build the sub-asset references stored in materials and clips.
pub fn load_gltf(file: &Path, model_ref: &str) -> Result<ModelData, String> {
    let bytes = files::read_binary_file(file).ok().filter(|b| b.len() >= 12).ok_or("cannot read file")?;
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let base_dir = file.parent().map(Path::to_owned).unwrap_or_default();
    load_gltf_bytes(&bytes, &name, &base_dir, model_ref)
}

/// Parses glTF JSON or binary GLB bytes directly from memory.
pub fn load_gltf_bytes(bytes: &[u8], name: &str, base_dir: &Path, model_ref: &str) -> Result<ModelData, String> {
    if bytes.len() < 12 {
        return Err("glTF/GLB buffer too short".into());
    }
    let (doc, glb_bin) = if bytes.starts_with(b"glTF") {
        let (json, bin) = read_glb(bytes);
        (serde_json::from_slice::<Json>(&json).ok(), bin)
    } else {
        (serde_json::from_slice::<Json>(bytes).ok(), None)
    };
    let doc = doc.filter(Json::is_object).ok_or("not a valid glTF document")?;
    let mut r = GltfReader { doc, buffers: Vec::new(), base_dir: base_dir.to_owned() };
    r.load_buffers(glb_bin.as_deref())?;
    let doc = &r.doc;

    let mut model = ModelData { name: name.to_owned(), ..Default::default() };

    if let Some(data) = doc.pointer("/extras/ZENGINE_character") {
        let c: crate::character::Character =
            serde_json::from_value(data.clone()).map_err(|e| format!("invalid character data: {e}"))?;
        c.rig.validate(&c.joints)?;
        model.character = Some(Arc::new(c));
    }
    // ---- textures
    let images: Vec<_> = array(doc, "images").iter().map(|im| load_texture_slot(&r, im)).collect();
    for t in array(doc, "textures") {
        if let Some((tex, raw)) = index(t, "source").and_then(|s| images.get(s).cloned().flatten()) {
            model.textures.push(Some(tex));
            model.texture_sources.push(Some(raw));
        } else {
            model.textures.push(None);
            model.texture_sources.push(None);
        }
    }

    // ---- materials
    let tex_ref = |slot: Option<&Json>| -> Option<String> {
        let ti = index(slot?, "index")?;
        model.textures.get(ti)?.as_ref().map(|_| format!("{model_ref}#tex{ti}"))
    };
    let mut materials = Vec::new();
    let mut material_uv_sets = Vec::new();
    for mj in array(doc, "materials") {
        let mut m = Material { name: get_str(obj(mj), "name", "Material"), ..Default::default() };
        if let Some(style) = mj.pointer("/extras/ZENGINE_style") {
            let style: zengine_assets::ArtStyle =
                serde_json::from_value(style.clone()).map_err(|e| format!("invalid style: {e}"))?;
            if !style.valid() {
                return Err(format!("invalid style on '{}'", m.name));
            }
            m.style = Some(style);
        }
        // Standard has one secondary material chart. Preserve every imported set on Mesh,
        // prioritizing TEXCOORD_1 if several different nonzero sets are requested.
        let tex_coord = |slot: &Json| {
            slot.pointer("/extensions/KHR_texture_transform/texCoord")
                .or_else(|| slot.get("texCoord"))
                .and_then(Json::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0)
        };
        let mut charts = BTreeMap::<u32, u32>::new();
        if m.style.is_some_and(|s| s.flow_uv1) {
            charts.insert(1, 0);
        }
        let pbr_null = Json::Null;
        let pbr_j = mj.get("pbrMetallicRoughness").unwrap_or(&pbr_null);
        for (bit, slot) in [
            (Material::UV1_ALBEDO, pbr_j.get("baseColorTexture")),
            (Material::UV1_NORMAL, mj.get("normalTexture")),
            (Material::UV1_METALLIC_ROUGHNESS, pbr_j.get("metallicRoughnessTexture")),
            (Material::UV1_OCCLUSION, mj.get("occlusionTexture")),
            (Material::UV1_EMISSION, mj.get("emissiveTexture")),
        ] {
            if let Some(set) = slot.map(tex_coord).filter(|&n| n != 0) {
                *charts.entry(set).or_default() |= bit;
            }
        }
        if let Some(pbr) = mj.get("pbrMetallicRoughness") {
            if let Some(c) = floats(pbr, "baseColorFactor", 4) {
                m.color = Material::from_linear_factor([c[0], c[1], c[2]], c[3]);
            }
            if let Some(t) = tex_ref(pbr.get("baseColorTexture")) {
                m.albedo_map = t;
            }
            if let Some(t) = tex_ref(mj.get("normalTexture")) {
                m.normal_map = t;
                m.normal_scale = float(&mj["normalTexture"], "scale", 1.0);
            }
            m.metallic = float(pbr, "metallicFactor", 1.0).clamp(0.0, 1.0);
            m.roughness = float(pbr, "roughnessFactor", 1.0).clamp(0.0, 1.0);
            if let Some(t) = tex_ref(pbr.get("metallicRoughnessTexture")) {
                m.metallic_roughness_map = t;
            }
        }
        if let Some(t) = tex_ref(mj.get("occlusionTexture")) {
            m.occlusion_map = t;
            m.occlusion_strength = float(&mj["occlusionTexture"], "strength", 1.0).clamp(0.0, 1.0);
        }
        if let Some(e) = floats(mj, "emissiveFactor", 3) {
            // KHR_materials_emissive_strength scales the factor past 1 (HDR emission).
            let s = mj
                .get("extensions")
                .and_then(|x| x.get("KHR_materials_emissive_strength"))
                .map_or(1.0, |x| float(x, "emissiveStrength", 1.0));
            m.emission = Material::from_linear_factor([e[0] * s, e[1] * s, e[2] * s], 1.);
        }
        if let Some(t) = tex_ref(mj.get("emissiveTexture")) {
            m.emission_map = t;
        }
        // Detail maps from extensions (`KHR_materials_detail`, `ZENGINE_materials_detail`) or `extras`.
        let detail_src = mj
            .get("extensions")
            .and_then(|x| x.get("KHR_materials_detail").or_else(|| x.get("ZENGINE_materials_detail")))
            .or_else(|| mj.get("extras"));
        if let Some(d) = detail_src {
            let pick = |a: &str, b: &str| d.get(a).or_else(|| d.get(b));
            let mask_slot = pick("detailMaskTexture", "detailMask");
            let albedo_slot = pick("detailAlbedoTexture", "detailAlbedoMap");
            let normal_slot = pick("detailNormalTexture", "detailNormalMap");
            if let Some(t) = tex_ref(mask_slot) {
                m.detail_mask = t;
            }
            if let Some(t) = tex_ref(albedo_slot) {
                m.detail_albedo_map = t;
            }
            if let Some(t) = tex_ref(normal_slot) {
                m.detail_normal_map = t;
                m.detail_normal_scale = normal_slot
                    .and_then(|s| s.get("scale").and_then(Json::as_f64))
                    .map_or_else(|| float(d, "detailNormalScale", 1.0), |v| v as f32);
            }
            let detail_uv = u32::try_from(int(d, "detailUv", 0)).unwrap_or_default();
            for set in [albedo_slot, normal_slot, mask_slot].into_iter().flatten().map(tex_coord).chain([detail_uv]) {
                if set > 0 {
                    *charts.entry(set).or_default() |= Material::UV1_DETAIL;
                }
            }
            let khr_scale = albedo_slot.or(normal_slot).and_then(|s| {
                s.get("extensions").and_then(|x| x.get("KHR_texture_transform")).and_then(|tt| floats(tt, "scale", 2))
            });
            if let Some(sc) = floats(d, "detailTiling", 2).or(khr_scale) {
                m.detail_tiling = Vec2::new(sc[0], sc[1]);
            }
        }
        m.double_sided = get_bool(obj(mj), "doubleSided", false);
        match get_str(obj(mj), "alphaMode", "OPAQUE").as_str() {
            "MASK" => {
                m.blend_mode = 1;
                m.cutoff = float(mj, "alphaCutoff", 0.5);
            }
            "BLEND" => m.blend_mode = 2,
            _ => {}
        }
        model.height_maps.push(mj.pointer("/extras/zengineHeightTexture").and_then(|s| index(s, "index")));
        let (set, mask) = charts.into_iter().next().unwrap_or((1, 0));
        m.uv1_maps = mask;
        material_uv_sets.push((set > 1).then_some(set));
        materials.push(Some(Arc::new(m)));
    }
    model.materials = materials;

    // ---- meshes
    for (mesh_index, mj) in array(doc, "meshes").iter().enumerate() {
        let mut mm = ModelMesh { name: get_str(obj(mj), "name", &format!("Mesh{mesh_index}")), ..Default::default() };
        for pj in array(mj, "primitives") {
            if let Some(mut mesh) = load_primitive(&r, pj, mj, &mm.name) {
                let material = index(pj, "material");
                mesh.material_uv_set = material.and_then(|m| material_uv_sets.get(m).copied().flatten());
                mm.primitives.push(ModelPrimitive { mesh: Some(Arc::new(mesh)), material });
            }
        }
        model.meshes.push(mm);
    }

    // ---- cameras
    for cj in array(doc, "cameras") {
        let kind = get_str(obj(cj), "type", "perspective");
        if kind == "orthographic"
            && let Some(o) = cj.get("orthographic")
        {
            model.cameras.push(ModelCamera {
                orthographic: true,
                field_of_view: 60.0,
                ortho_size: float(o, "ymag", 5.0).abs().max(1e-3),
                near_clip: float(o, "znear", 0.1).max(1e-3),
                far_clip: float(o, "zfar", 1000.0).max(0.1),
            });
        } else if let Some(p) = cj.get("perspective") {
            let yfov = float(p, "yfov", std::f32::consts::FRAC_PI_3);
            let near = float(p, "znear", 0.1).max(1e-3);
            let far = float(p, "zfar", 1000.0).max(near + 0.1);
            model.cameras.push(ModelCamera {
                orthographic: false,
                field_of_view: (yfov * RAD2DEG).clamp(1.0, 179.0),
                ortho_size: 5.0,
                near_clip: near,
                far_clip: far,
            });
        } else {
            model.cameras.push(ModelCamera {
                orthographic: false,
                field_of_view: 60.0,
                ortho_size: 5.0,
                near_clip: 0.1,
                far_clip: 1000.0,
            });
        }
    }

    // ---- KHR_lights_punctual
    if let Some(lights) = doc.pointer("/extensions/KHR_lights_punctual/lights").and_then(Json::as_array) {
        for lj in lights {
            let light_type = match get_str(obj(lj), "type", "point").as_str() {
                "directional" => 0,
                "spot" => 2,
                _ => 1,
            };
            let color = floats(lj, "color", 3).map_or([1.0, 1.0, 1.0], |c| [c[0], c[1], c[2]]);
            let intensity = float(lj, "intensity", 1.0).max(0.0);
            let range = float(lj, "range", 10.0).max(0.01);
            let (spot_angle, inner_spot_angle) = if let Some(sp) = lj.get("spot") {
                let outer =
                    (float(sp, "outerConeAngle", std::f32::consts::FRAC_PI_4) * 2.0 * RAD2DEG).clamp(1.0, 179.0);
                let inner = (float(sp, "innerConeAngle", 0.0) * 2.0 * RAD2DEG).clamp(0.0, outer);
                (outer, inner)
            } else {
                (45.0, -1.0)
            };
            model.lights.push(ModelLight { light_type, color, intensity, range, spot_angle, inner_spot_angle });
        }
    }

    // ---- nodes
    if let Some(nodes) = doc.get("nodes").and_then(Json::as_array) {
        model.nodes = vec![ModelNode::default(); nodes.len()];
        for (i, nj) in nodes.iter().enumerate() {
            let n = &mut model.nodes[i];
            n.name = get_str(obj(nj), "name", "");
            n.mesh = index(nj, "mesh");
            n.skin = index(nj, "skin");
            n.camera = index(nj, "camera").filter(|&ci| ci < model.cameras.len());
            n.light = nj
                .get("extensions")
                .and_then(|x| x.get("KHR_lights_punctual"))
                .and_then(|x| index(x, "light"))
                .filter(|&li| li < model.lights.len());
            n.weights = array(nj, "weights").iter().map(|w| w.as_f64().unwrap_or(0.0) as f32).collect();
            if array(nj, "matrix").len() == 16 {
                let m = floats(nj, "matrix", 16).unwrap_or_default();
                (n.translation, n.rotation, n.scale) = flip_matrix(&m).decompose();
            } else {
                if array(nj, "translation").len() == 3 {
                    let t = floats(nj, "translation", 3).unwrap_or_default();
                    n.translation = flip_pos(t[0], t[1], t[2]);
                }
                if array(nj, "rotation").len() == 4 {
                    let q = floats(nj, "rotation", 4).unwrap_or_default();
                    n.rotation = flip_rot(q[0], q[1], q[2], q[3]).normalized();
                }
                if array(nj, "scale").len() == 3 {
                    let s = floats(nj, "scale", 3).unwrap_or_default();
                    n.scale = Vec3::new(s[0], s[1], s[2]);
                }
            }
            n.children = array(nj, "children")
                .iter()
                .filter_map(|c| c.as_i64().and_then(|c| usize::try_from(c).ok()))
                .filter(|&c| c < nodes.len())
                .collect();
        }
        for i in 0..model.nodes.len() {
            for c in model.nodes[i].children.clone() {
                model.nodes[c].parent = Some(i);
            }
        }

        let scene = int(doc, "scene", 0);
        let scene_nodes =
            usize::try_from(scene).ok().and_then(|s| array(doc, "scenes").get(s)).and_then(|s| s.get("nodes"));
        let roots: Vec<usize> = match scene_nodes {
            // Invalid root indices are dropped (the C++ indexes them unchecked).
            Some(list) => list
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter_map(|n| n.as_i64().and_then(|n| usize::try_from(n).ok()))
                .filter(|&n| n < model.nodes.len())
                .collect(),
            None => (0..model.nodes.len()).filter(|&i| model.nodes[i].parent.is_none()).collect(),
        };
        model.roots = roots;
        if let Some(data) = doc.pointer("/extras/ZENGINE_lodGroups") {
            let groups: Vec<ModelLods> =
                serde_json::from_value(data.clone()).map_err(|e| format!("invalid LOD groups: {e}"))?;
            let mut used = std::collections::HashSet::new();
            for group in &groups {
                if !(2..=17).contains(&group.nodes.len())
                    || group.heights.len() != group.nodes.len()
                    || group.heights.array_windows().any(|&[a, b]| a <= b)
                    || group.heights.iter().any(|h| !(0.0..=1.).contains(h))
                    || group
                        .nodes
                        .iter()
                        .any(|&i| !used.insert(i) || model.nodes.get(i).is_none_or(|n| n.mesh.is_none()))
                {
                    return Err("invalid or duplicate LOD nodes or thresholds".into());
                }
                let base = group.nodes[0];
                let parent = model.nodes[base].parent;
                for &i in &group.nodes[1..] {
                    if !model.nodes[i].children.is_empty()
                        || model.nodes[i].parent.is_some()
                        || model.roots.contains(&i)
                        || model.nodes[i].skin != model.nodes[base].skin
                    {
                        return Err("a lower LOD must be a detached leaf sharing its base skin".into());
                    }
                    model.nodes[i].parent = parent;
                    if let Some(p) = parent {
                        model.nodes[p].children.push(i);
                    } else {
                        model.roots.push(i);
                    }
                }
            }
            model.lod_groups = groups;
        }
        model.unique_node_names();
    }

    // ---- skins
    for (skin_index, sj) in array(doc, "skins").iter().enumerate() {
        let joints: Vec<usize> = array(sj, "joints")
            .iter()
            .map(|j| j.as_i64().and_then(|j| usize::try_from(j).ok()).unwrap_or(usize::MAX))
            .collect();
        // Inverse bind matrices are stored with the mesh primitives that use the skin.
        let mut bind = Vec::new();
        if let Some(acc) = sj.get("inverseBindMatrices")
            && let Some((ibm, 16, _)) = r.read_floats(acc.as_i64().unwrap_or(-1))
        {
            bind = ibm.as_chunks::<16>().0.iter().map(|m| flip_matrix(m)).collect();
        }
        bind.resize(joints.len(), Mat4::IDENTITY); // identity for missing entries
        // Attach to every mesh used by a node that references this skin.
        for n in &model.nodes {
            let Some(mi) = n.mesh.filter(|_| n.skin == Some(skin_index)) else { continue };
            let Some(mesh) = model.meshes.get_mut(mi) else { continue };
            for prim in &mut mesh.primitives {
                if let Some(m) = prim.mesh.as_mut()
                    && m.bind_poses.is_empty()
                {
                    Arc::make_mut(m).bind_poses = bind.clone();
                }
            }
        }
        model.skins.push(ModelSkin { joints });
    }

    // ---- animations
    let rests = model.rest_rotations();
    for (anim_index, aj) in array(doc, "animations").iter().enumerate() {
        let mut clip = AnimationClip {
            name: get_str(obj(aj), "name", &format!("Take {}", anim_index + 1)),
            looping: true,
            ..Default::default()
        };
        if aj.get("channels").is_some() && aj.get("samplers").is_some() {
            let samplers = array(aj, "samplers");
            for ch in array(aj, "channels") {
                let (Some(target), Some(sampler)) = (ch.get("target"), ch.get("sampler")) else { continue };
                let path = get_str(obj(target), "path", "");
                let Some(node) = index(target, "node").filter(|&n| n < model.nodes.len()) else { continue };
                let Some(sj) = sampler.as_i64().and_then(|s| usize::try_from(s).ok()).and_then(|s| samplers.get(s))
                else {
                    continue;
                };
                let (Some((times, _, _)), Some((values, vc, _))) =
                    (r.read_floats(int(sj, "input", -1)), r.read_floats(int(sj, "output", -1)))
                else {
                    continue;
                };
                let interp = get_str(obj(sj), "interpolation", "LINEAR");
                let mode = if interp == "STEP" { KeyMode::Constant } else { KeyMode::Linear } as i32;
                let cubic = interp == "CUBICSPLINE";
                if times.is_empty() {
                    continue;
                }
                let node_path = model.node_path(node);
                // CUBICSPLINE outputs hold (in-tangent, value, out-tangent) triplets; keep the values.
                let at = |k: usize, comp: usize| -> f32 {
                    let idx = if cubic { k * 3 + 1 } else { k };
                    values.get(idx * vc + comp).copied().unwrap_or(0.0)
                };
                let mut add_curve = |prop: &str, value_of: &dyn Fn(usize) -> f32| {
                    let b = clip.get_or_add(&node_path, "Transform", prop);
                    b.curve.keys =
                        (0..times.len()).map(|k| Keyframe { time: times[k], value: value_of(k), mode }).collect();
                };
                match (path.as_str(), vc) {
                    ("translation", 3) => {
                        add_curve("localPosition.x", &|k| -at(k, 0));
                        add_curve("localPosition.y", &|k| at(k, 1));
                        add_curve("localPosition.z", &|k| at(k, 2));
                    }
                    ("rotation", 4) => {
                        add_curve("localRotation.x", &|k| at(k, 0));
                        add_curve("localRotation.y", &|k| -at(k, 1));
                        add_curve("localRotation.z", &|k| -at(k, 2));
                        add_curve("localRotation.w", &|k| at(k, 3));
                    }
                    ("scale", 3) => {
                        add_curve("localScale.x", &|k| at(k, 0));
                        add_curve("localScale.y", &|k| at(k, 1));
                        add_curve("localScale.z", &|k| at(k, 2));
                    }
                    ("weights", 1) => {
                        let Some(mi) = model.nodes[node].mesh else { continue };
                        let Some(mesh) = model.meshes.get(mi) else { continue };
                        let n_weights = mesh
                            .primitives
                            .iter()
                            .filter_map(|p| p.mesh.as_ref().map(|m| m.blend_shapes.len()))
                            .max()
                            .unwrap_or(0);
                        if n_weights == 0 {
                            continue;
                        }
                        let stride = if cubic { n_weights * 3 } else { n_weights };
                        if values.len() < times.len() * stride {
                            continue;
                        }
                        let weight_at = |k: usize, w: usize| -> f32 {
                            let base = if cubic { (k * 3 + 1) * n_weights } else { k * n_weights };
                            values.get(base + w).copied().unwrap_or(0.0)
                        };
                        let combined = mesh.shared_skin() && model.nodes[node].skin.is_some();
                        for (pi, prim) in mesh.primitives.iter().enumerate() {
                            if combined && pi > 0 {
                                break;
                            }
                            let shapes = if combined {
                                n_weights
                            } else {
                                prim.mesh.as_ref().map_or(0, |m| m.blend_shapes.len())
                            };
                            if shapes == 0 {
                                continue;
                            }
                            let target_path = if !combined && mesh.primitives.len() > 1 {
                                if node_path.is_empty() {
                                    format!("{}_{pi}", mesh.name)
                                } else {
                                    format!("{node_path}/{}_{pi}", mesh.name)
                                }
                            } else {
                                node_path.clone()
                            };
                            let comp = if combined
                                || (model.nodes[node].skin.is_some()
                                    && prim.mesh.as_ref().is_some_and(|m| m.is_skinned()))
                            {
                                "SkinnedMeshRenderer"
                            } else {
                                "MeshRenderer"
                            };
                            for w in 0..shapes {
                                let b = clip.get_or_add(&target_path, comp, &format!("blendShape.{w}"));
                                b.curve.keys = (0..times.len())
                                    .map(|k| Keyframe { time: times[k], value: weight_at(k, w), mode })
                                    .collect();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        clip.continuous_rotations(|path| rests.get(path).copied());
        clip.recalculate_length();
        model.clips.push(Some(Arc::new(clip)));
    }
    if let Some(data) = doc.pointer("/extras/ZENGINE_dynamics") {
        let d: crate::dynamics::Setup =
            serde_json::from_value(data.clone()).map_err(|e| format!("invalid dynamics: {e}"))?;
        let meshes = model.nodes.iter().filter(|n| n.mesh.is_some()).map(|n| n.name.as_str()).collect::<Vec<_>>();
        let names = model.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>();
        d.validate(&meshes, &names)?;
        model.dynamics = d;
    }
    Ok(model)
}

/// One mesh primitive (triangles, strips or fans), converted to the engine's handedness, with the morph targets
/// named by its mesh `mj` (`extras.targetNames`). `None` skips it.
fn load_primitive(r: &GltfReader, pj: &Json, mj: &Json, name: &str) -> Option<Mesh> {
    let attrs = pj.get("attributes").unwrap_or(&Json::Null);
    let attr = |k: &str| attrs.get(k).map(|a| a.as_i64().unwrap_or(-1));
    let pos_acc = attr("POSITION")?;
    let mode = int(pj, "mode", 4);
    if !matches!(mode, 4..=6) {
        return None; // triangles, strips, fans only
    }
    let (pos, pc, count) = r.read_floats(pos_acc)?;
    if pc != 3 {
        return None;
    }
    let read = |k: &str, comps: usize| {
        attr(k).and_then(|a| r.read_floats(a)).filter(|f| f.1 == comps && f.2 == count).map(|f| f.0)
    };
    let nrm = read("NORMAL", 3);
    let uv = read("TEXCOORD_0", 2);
    let uv1 = read("TEXCOORD_1", 2);
    let tan = read("TANGENT", 4);
    let skin = if attrs.get("JOINTS_0").is_some() && attrs.get("WEIGHTS_0").is_some() {
        read("JOINTS_0", 4).and_then(|j| read("WEIGHTS_0", 4).map(|w| (j, w)))
    } else {
        None
    };

    let mut mesh = Mesh { name: name.to_owned(), vertices: vec![Vertex::default(); count], ..Default::default() };
    for (i, v) in mesh.vertices.iter_mut().enumerate() {
        v.position = flip_pos(pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]);
        if let Some(n) = &nrm {
            v.normal = flip_pos(n[i * 3], n[i * 3 + 1], n[i * 3 + 2]);
        }
        if let Some(t) = &uv {
            v.uv = Vec2::new(t[i * 2], t[i * 2 + 1]);
        }
    }
    if let Some(t) = &uv1 {
        mesh.uv1 = (0..count).map(|i| Vec2::new(t[i * 2], t[i * 2 + 1])).collect();
    }
    for key in obj(attrs).keys() {
        if let Some(set) = key.strip_prefix("TEXCOORD_").and_then(|s| s.parse::<u32>().ok())
            && set >= 2
            && let Some(data) = read(key, 2)
        {
            mesh.extra_uvs.insert(set, data.as_chunks::<2>().0.iter().map(|&[u, v]| Vec2::new(u, v)).collect());
        }
    }
    if let Some(t) = &tan {
        // Mirroring X flips both tangent X and bitangent handedness W.
        mesh.tangents = Vec::from_fn(count, |i| [-t[i * 4], t[i * 4 + 1], t[i * 4 + 2], -t[i * 4 + 3]]);
    }
    // Morph targets: only the vertices a target moves are kept.
    let names = mj.get("extras").map_or(&[][..], |x| array(x, "targetNames"));
    let weights = array(mj, "weights");
    for (k, tj) in array(pj, "targets").iter().enumerate() {
        let delta = |key: &str| {
            let a = tj.get(key)?.as_i64()?;
            r.read_floats(a).filter(|f| f.1 == 3 && f.2 == count).map(|f| f.0)
        };
        let (dp, dn) = (delta("POSITION"), delta("NORMAL"));
        let mut shape = BlendShape {
            name: names.get(k).and_then(Json::as_str).map_or_else(|| format!("Shape{k}"), str::to_owned),
            default_weight: weights.get(k).and_then(Json::as_f64).unwrap_or(0.0) as f32,
            ..Default::default()
        };
        let at = |f: &Option<Vec<f32>>, i: usize| {
            f.as_ref().map_or(Vec3::ZERO, |f| flip_pos(f[i * 3], f[i * 3 + 1], f[i * 3 + 2]))
        };
        for i in 0..count {
            let (p, n) = (at(&dp, i), at(&dn, i));
            if p != Vec3::ZERO || n != Vec3::ZERO {
                shape.vertices.push(i as u32);
                shape.positions.push(p);
                shape.normals.push(n);
            }
        }
        if dn.is_none() {
            shape.normals.clear();
        }
        mesh.blend_shapes.push(shape);
    }
    let src: Vec<u32> = match pj.get("indices") {
        Some(a) => r.read_indices(a.as_i64().unwrap_or(-1))?,
        None => (0..count as u32).collect(),
    };
    let mut tri = Vec::new();
    match mode {
        4 => tri = src,
        5 => {
            for i in 2..src.len() {
                if i & 1 != 0 {
                    tri.extend([src[i - 1], src[i - 2], src[i]]);
                } else {
                    tri.extend([src[i - 2], src[i - 1], src[i]]);
                }
            }
        }
        _ => {
            for i in 2..src.len() {
                tri.extend([src[0], src[i - 1], src[i]]);
            }
        }
    }
    // Mirroring X reverses the winding.
    for &[a, b, c] in tri.as_chunks::<3>().0 {
        if a as usize >= count || b as usize >= count || c as usize >= count {
            continue;
        }
        mesh.indices.extend([a, c, b]);
    }
    if nrm.is_none() {
        mesh.recalculate_normals();
    }
    mesh.recalculate_bounds();
    if let Some((jnt, wgt)) = skin {
        mesh.skin = (0..count)
            .map(|i| {
                let mut s = SkinWeight::default();
                let mut sum = 0.0;
                for k in 0..4 {
                    s.joints[k] = jnt[i * 4 + k].min(255.0) as u8;
                    s.weights[k] = wgt[i * 4 + k];
                    sum += s.weights[k];
                }
                if sum > 1e-6 {
                    for w in &mut s.weights {
                        *w /= sum;
                    }
                } else {
                    s.weights[0] = 1.0;
                }
                s
            })
            .collect();
    }
    Some(mesh)
}

// ------------------------------------------------------------------------------------------------ import settings

#[derive(Clone, Debug, PartialEq)]
pub struct ModelImportClip {
    /// Clip name in the file.
    pub name: String,
    /// Empty = keep.
    pub rename: String,
    pub import: bool,
    pub looping: bool,
}

impl Default for ModelImportClip {
    fn default() -> Self {
        Self { name: String::new(), rename: String::new(), import: true, looping: true }
    }
}

/// Import settings of a model, stored in its .meta under "importer" (FR-AST-05).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelImportSettings {
    /// Applied to vertices, node positions, bind poses and position curves.
    pub scale: f32,
    /// 0 import from the file, 1 calculate (hard edges above `smoothing_angle`).
    pub normals: i32,
    pub smoothing_angle: f32,
    /// Merge identical vertices.
    pub weld_vertices: bool,
    /// Mesh colliders on instantiated rigid meshes.
    pub generate_colliders: bool,
    /// 0 none (skinning removed), 1 generic (skinned meshes + bones).
    pub rig: i32,
    pub import_animation: bool,
    pub clips: Vec<ModelImportClip>,
    /// 0 embedded materials, 1 none (default material).
    pub materials: i32,
    /// Embedded material name -> external material reference.
    pub remap: BTreeMap<String, String>,
    /// Generate secondary lightmap UVs during import / bake preparation.
    pub generate_lightmap_uvs: bool,
    /// Reorder/optimize imported mesh indices and vertices for GPU caches.
    pub optimize_mesh: bool,
    /// 0 import from file, 1 calculate (MikkTSpace-style), 2 none.
    pub import_tangents: i32,
    pub import_cameras: bool,
    pub import_lights: bool,
    pub preserve_hierarchy: bool,
}

impl Default for ModelImportSettings {
    fn default() -> Self {
        Self {
            scale: 1.0,
            normals: 0,
            smoothing_angle: 60.0,
            weld_vertices: false,
            generate_colliders: false,
            rig: 1,
            import_animation: true,
            clips: Vec::new(),
            materials: 0,
            remap: BTreeMap::new(),
            generate_lightmap_uvs: false,
            optimize_mesh: false,
            import_tangents: 0,
            import_cameras: false,
            import_lights: false,
            preserve_hierarchy: true,
        }
    }
}

impl ModelImportSettings {
    pub fn to_json(&self) -> Json {
        let clips = self
            .clips
            .iter()
            .map(|c| {
                let mut o = Map::new();
                o.insert("name".into(), c.name.clone().into());
                o.insert("rename".into(), c.rename.clone().into());
                o.insert("import".into(), c.import.into());
                o.insert("loop".into(), c.looping.into());
                Json::Object(o)
            })
            .collect();
        let remap = self.remap.iter().map(|(k, v)| (k.clone(), Json::from(v.clone()))).collect();
        let mut j = Map::new();
        j.insert("type".into(), "model".into());
        j.insert("scale".into(), self.scale.into());
        j.insert("normals".into(), self.normals.into());
        j.insert("smoothingAngle".into(), self.smoothing_angle.into());
        j.insert("weldVertices".into(), self.weld_vertices.into());
        j.insert("generateColliders".into(), self.generate_colliders.into());
        j.insert("rig".into(), self.rig.into());
        j.insert("importAnimation".into(), self.import_animation.into());
        j.insert("clips".into(), Json::Array(clips));
        j.insert("materials".into(), self.materials.into());
        j.insert("remap".into(), Json::Object(remap));
        if self.generate_lightmap_uvs {
            j.insert("generateLightmapUVs".into(), true.into());
        }
        if self.optimize_mesh {
            j.insert("optimizeMesh".into(), true.into());
        }
        if self.import_tangents != 0 {
            j.insert("importTangents".into(), self.import_tangents.clamp(0, 2).into());
        }
        if self.import_cameras {
            j.insert("importCameras".into(), true.into());
        }
        if self.import_lights {
            j.insert("importLights".into(), true.into());
        }
        if !self.preserve_hierarchy {
            j.insert("preserveHierarchy".into(), false.into());
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json) -> Self {
        let mut s = Self::default();
        let Some(o) = j.as_object() else { return s };
        s.scale = get_f32(o, "scale", 1.0).clamp(1e-4, 1e4);
        s.normals = get_i32(o, "normals", 0).clamp(0, 1);
        s.smoothing_angle = get_f32(o, "smoothingAngle", 60.0).clamp(0.0, 180.0);
        s.weld_vertices = get_bool(o, "weldVertices", false);
        s.generate_colliders = get_bool(o, "generateColliders", false);
        s.rig = get_i32(o, "rig", 1).clamp(0, 1);
        s.import_animation = get_bool(o, "importAnimation", true);
        s.clips.extend(array(j, "clips").iter().filter_map(Json::as_object).map(|c| ModelImportClip {
            name: get_str(c, "name", ""),
            rename: get_str(c, "rename", ""),
            import: get_bool(c, "import", true),
            looping: get_bool(c, "loop", true),
        }));
        s.materials = get_i32(o, "materials", 0).clamp(0, 1);
        s.generate_lightmap_uvs = get_bool(o, "generateLightmapUVs", false);
        s.optimize_mesh = get_bool(o, "optimizeMesh", false);
        s.import_tangents = get_i32(o, "importTangents", 0).clamp(0, 2);
        s.import_cameras = get_bool(o, "importCameras", false);
        s.import_lights = get_bool(o, "importLights", false);
        s.preserve_hierarchy = get_bool(o, "preserveHierarchy", true);
        if let Some(remap) = o.get("remap").and_then(Json::as_object) {
            for (k, v) in remap {
                if let Some(v) = v.as_str().filter(|v| !v.is_empty()) {
                    s.remap.insert(k.clone(), v.to_owned());
                }
            }
        }
        s
    }
}

/// Position key for smoothing groups (1e-4 grid, like the C++ `llround(v * 1e4)` in double precision).
fn key_of(v: Vec3) -> [i64; 3] {
    let k = |x: f32| (x as f64 * 1e4).round() as i64;
    [k(v.x), k(v.y), k(v.z)]
}

/// Merges vertices with identical position, normal, uv, second uv and skinning (bitwise, like the C++ byte keys).
/// Morph deltas follow the first vertex of each group.
fn weld(m: &mut Mesh) {
    let skinned = m.is_skinned();
    let has_uv1 = m.uv1.len() == m.vertices.len();
    let mut order = Vec::new();
    let mut seen = HashMap::new();
    let mut remap = vec![0u32; m.vertices.len()];
    for (i, v) in m.vertices.iter().enumerate() {
        let uv1 = if has_uv1 { m.uv1[i] } else { Vec2::default() };
        let vk = [
            v.position.x,
            v.position.y,
            v.position.z,
            v.normal.x,
            v.normal.y,
            v.normal.z,
            v.uv.x,
            v.uv.y,
            uv1.x,
            uv1.y,
        ]
        .map(f32::to_bits);
        let sk = if skinned {
            let s = &m.skin[i];
            [
                u32::from_le_bytes(s.joints),
                s.weights[0].to_bits(),
                s.weights[1].to_bits(),
                s.weights[2].to_bits(),
                s.weights[3].to_bits(),
            ]
        } else {
            [0; 5]
        };
        let extra: Vec<_> = m.extra_uvs.values().map(|uvs| [uvs[i].x.to_bits(), uvs[i].y.to_bits()]).collect();
        remap[i] = *seen.entry((vk, sk, extra)).or_insert_with(|| {
            order.push(i as u32);
            (order.len() - 1) as u32
        });
    }
    for idx in &mut m.indices {
        *idx = remap[*idx as usize];
    }
    m.reorder_vertices(&order);
}

/// Normals from the faces around each corner; faces meeting at more than `angle` degrees keep a hard edge.
fn calculate_normals(m: &mut Mesh, angle: f32) {
    let tri_count = m.indices.len() / 3;
    let mut face_n = Vec::with_capacity(tri_count);
    let mut corners_at: HashMap<[i64; 3], Vec<u32>> = HashMap::new(); // position -> corners
    for t in 0..tri_count {
        let p = |k: usize| m.vertices[m.indices[t * 3 + k] as usize].position;
        let (a, b, c) = (p(0), p(1), p(2));
        face_n.push((b - a).cross(c - a)); // area weighted
        for k in 0..3 {
            let src = m.indices[t * 3 + k] as usize;
            corners_at.entry(key_of(m.vertices[src].position)).or_default().push((t * 3 + k) as u32);
        }
    }
    // A vertex per corner (skin, second uv and morph deltas with it), then the corners' normals.
    let corners: Vec<u32> = m.indices[..tri_count * 3].to_vec();
    m.reorder_vertices(&corners);
    let cos_limit = (angle * DEG2RAD).cos();
    for (corner, v) in m.vertices.iter_mut().enumerate() {
        let fn_ = face_n[corner / 3].normalize();
        let mut sum = Vec3::ZERO;
        for &other in corners_at.get(&key_of(v.position)).map_or(&[][..], Vec::as_slice) {
            let on = face_n[other as usize / 3];
            if on.normalize().dot(fn_) >= cos_limit - 1e-4 {
                sum += on;
            }
        }
        v.normal = if sum.length() > 1e-12 { sum.normalize() } else { fn_ };
    }
    m.indices = (0..m.vertices.len() as u32).collect();
    weld(m);
}

/// Generates a non-overlapping per-triangle box-projected UV1 atlas inside `[0, 1]^2`.
fn generate_lightmap_uvs(m: &mut Mesh) {
    let tri_count = m.indices.len() / 3;
    let nv = m.vertices.len();
    if tri_count == 0 || nv == 0 {
        return;
    }
    if m.indices[..tri_count * 3].iter().any(|&i| i as usize >= nv) {
        return;
    }
    let corners: Vec<u32> = m.indices[..tri_count * 3].to_vec();
    m.reorder_vertices(&corners);
    m.indices = (0..m.vertices.len() as u32).collect();
    let cols = (tri_count as f32).sqrt().ceil().max(1.0) as usize;
    let rows = tri_count.div_ceil(cols);
    let cell_u = 1.0 / cols as f32;
    let cell_v = 1.0 / rows as f32;
    let pad_u = cell_u * 0.05;
    let pad_v = cell_v * 0.05;
    let span_u = (cell_u - 2.0 * pad_u).max(1e-6);
    let span_v = (cell_v - 2.0 * pad_v).max(1e-6);
    m.uv1 = vec![Vec2::new(0.0, 0.0); tri_count * 3];
    for t in 0..tri_count {
        let base = t * 3;
        let p0 = m.vertices[base].position;
        let p1 = m.vertices[base + 1].position;
        let p2 = m.vertices[base + 2].position;
        let n = (p1 - p0).cross(p2 - p0);
        let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
        let proj = [p0, p1, p2].map(|p| {
            if ax >= ay && ax >= az {
                Vec2::new(p.z, p.y)
            } else if ay >= az {
                Vec2::new(p.x, p.z)
            } else {
                Vec2::new(p.x, p.y)
            }
        });
        let min_u = proj[0].x.min(proj[1].x).min(proj[2].x);
        let max_u = proj[0].x.max(proj[1].x).max(proj[2].x);
        let min_v = proj[0].y.min(proj[1].y).min(proj[2].y);
        let max_v = proj[0].y.max(proj[1].y).max(proj[2].y);
        let du = (max_u - min_u).max(1e-6);
        let dv = (max_v - min_v).max(1e-6);
        let col = (t % cols) as f32;
        let row = (t / cols) as f32;
        let u0 = col * cell_u + pad_u;
        let v0 = row * cell_v + pad_v;
        for k in 0..3 {
            m.uv1[base + k] =
                Vec2::new(u0 + ((proj[k].x - min_u) / du) * span_u, v0 + ((proj[k].y - min_v) / dv) * span_v);
        }
    }
}

/// Reorders triangles using a greedy 32-entry FIFO vertex cache and compacts unused vertices in first-use order.
fn optimize_mesh_cache(m: &mut Mesh) {
    let nv = m.vertices.len();
    let tri_count = m.indices.len() / 3;
    if nv == 0 || tri_count == 0 {
        return;
    }
    let tris: Vec<[u32; 3]> = m.indices[..tri_count * 3]
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .filter(|t| (t[0] as usize) < nv && (t[1] as usize) < nv && (t[2] as usize) < nv)
        .collect();
    if tris.is_empty() {
        m.indices.clear();
        m.vertices.clear();
        m.skin.clear();
        m.uv1.clear();
        m.extra_uvs.clear();
        m.tangents.clear();
        return;
    }
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (ti, t) in tris.iter().enumerate() {
        for &v in t {
            adj[v as usize].push(ti);
        }
    }
    const CACHE_CAP: usize = 32;
    let mut cache: std::collections::VecDeque<u32> = std::collections::VecDeque::with_capacity(CACHE_CAP);
    let mut used = vec![false; tris.len()];
    let mut out_idx = Vec::with_capacity(tris.len() * 3);
    let mut next_scan = 0usize;
    for _ in 0..tris.len() {
        let mut best = None;
        let mut best_hits = 0usize;
        for &v in &cache {
            for &ti in &adj[v as usize] {
                if used[ti] {
                    continue;
                }
                let hits = tris[ti].iter().filter(|x| cache.contains(x)).count();
                if hits > best_hits {
                    best_hits = hits;
                    best = Some(ti);
                    if hits == 3 {
                        break;
                    }
                }
            }
            if best_hits == 3 {
                break;
            }
        }
        let chosen = match best {
            Some(ti) => ti,
            None => {
                while next_scan < tris.len() && used[next_scan] {
                    next_scan += 1;
                }
                if next_scan >= tris.len() {
                    break;
                }
                next_scan
            }
        };
        used[chosen] = true;
        for &v in &tris[chosen] {
            out_idx.push(v);
            if !cache.contains(&v) {
                if cache.len() >= CACHE_CAP {
                    cache.pop_front();
                }
                cache.push_back(v);
            }
        }
    }
    // Compact unused vertices and renumber in first-use order for linear vertex fetch.
    let mut remap = vec![u32::MAX; nv];
    let mut order = Vec::with_capacity(nv);
    for idx in &mut out_idx {
        let slot = &mut remap[*idx as usize];
        if *slot == u32::MAX {
            *slot = order.len() as u32;
            order.push(*idx);
        }
        *idx = *slot;
    }
    m.indices = out_idx;
    m.reorder_vertices(&order);
}

pub fn apply_model_import_settings(model: &mut ModelData, s: &ModelImportSettings) {
    // Meshes are shared by the primitives that use them: process each once (old -> new).
    let mut done: Vec<(Arc<Mesh>, Arc<Mesh>)> = Vec::new();
    for prim in model.meshes.iter_mut().flat_map(|m| m.primitives.iter_mut()) {
        let Some(old) = prim.mesh.take() else { continue };
        if let Some((_, new)) = done.iter().find(|(o, _)| Arc::ptr_eq(o, &old)) {
            prim.mesh = Some(new.clone());
            continue;
        }
        let mut m = (*old).clone();
        if s.scale != 1.0 {
            for v in &mut m.vertices {
                v.position *= s.scale;
            }
            for d in m.blend_shapes.iter_mut().flat_map(|b| b.positions.iter_mut()) {
                *d *= s.scale;
            }
            for bp in &mut m.bind_poses {
                for t in &mut bp.m[3][..3] {
                    *t *= s.scale;
                }
            }
        }
        if s.rig == 0 {
            m.skin.clear();
            m.bind_poses.clear();
        }
        if s.normals == 1 {
            calculate_normals(&mut m, s.smoothing_angle);
        } else if s.weld_vertices {
            weld(&mut m);
        }
        if s.generate_lightmap_uvs && m.uv1.is_empty() {
            generate_lightmap_uvs(&mut m);
        }
        match s.import_tangents {
            1 => m.tangents = m.compute_tangents(),
            2 => m.tangents.clear(),
            _ => {}
        }
        if s.optimize_mesh {
            optimize_mesh_cache(&mut m);
        }
        m.recalculate_bounds();
        let new = Arc::new(m);
        prim.mesh = Some(new.clone());
        done.push((old, new));
    }
    if s.scale != 1.0 {
        model.dynamics.rescale(s.scale);
        for n in &mut model.nodes {
            n.translation *= s.scale;
        }
        for clip in model.clips.iter_mut().flatten() {
            for b in &mut Arc::make_mut(clip).bindings {
                if b.component == "Transform" && b.property.starts_with("localPosition.") {
                    for k in &mut b.curve.keys {
                        k.value *= s.scale;
                    }
                }
            }
        }
    }
    if s.rig == 0 {
        for n in &mut model.nodes {
            n.skin = None;
        }
        model.skins.clear();
    }
    // Animation clips keep their indices (sub-asset references): left-out clips become empty slots.
    for slot in model.clips.iter_mut() {
        let Some(clip) = slot else { continue };
        if !s.import_animation {
            *slot = None;
            continue;
        }
        if let Some(c) = s.clips.iter().find(|c| c.name == clip.name) {
            if !c.import {
                *slot = None;
                continue;
            }
            let clip = Arc::make_mut(clip);
            clip.looping = c.looping;
            if !c.rename.is_empty() {
                clip.name = c.rename.clone();
            }
        }
    }
}

/// The import settings in the model's .meta (defaults when it has none).
pub fn model_import_settings(db: &AssetDatabase, path: &str) -> ModelImportSettings {
    db.importer_settings(path).map(|j| ModelImportSettings::from_json(&j)).unwrap_or_default()
}

/// Rewrites the model's .meta and drops its cached import; the next load reimports with the new settings.
pub fn set_model_import_settings(db: &mut AssetDatabase, path: &str, s: &ModelImportSettings) -> bool {
    if !db.set_importer_settings(path, AssetType::Model, s.to_json()) {
        return false;
    }
    let guid = db.ref_from_path(path);
    db.invalidate_asset(&guid);
    true
}

/// Writes the embedded materials of a model as .mat files next to it (`"<folder>/<model>` Materials/") and remaps the
/// model to them. Returns the number of materials written.
pub fn extract_model_materials(db: &mut AssetDatabase, path: &str) -> usize {
    let Some(guid) = db.find_by_path(path).filter(|r| r.asset_type == AssetType::Model).map(|r| r.guid.to_string())
    else {
        return 0;
    };
    let mut s = model_import_settings(db, path);
    s.remap.clear();
    s.materials = 0;
    set_model_import_settings(db, path, &s); // extract the embedded originals, not current remaps
    let Some(model) = crate::load_model(db, &guid) else { return 0 };
    let dir = path.rfind('/').map_or("", |i| &path[..i]);
    let stem = Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = format!("{dir}/{stem} Materials");
    let _ = std::fs::create_dir_all(db.absolute_path(&folder));
    let mut written = Vec::new(); // material name -> path
    for m in model.materials.iter().flatten() {
        let name = if m.name.is_empty() { "Material" } else { &m.name };
        let out = db.unique_path(&folder, name, ".mat");
        let text = serde_json::to_string_pretty(&m.to_json()).unwrap_or_default() + "\n";
        if files::write_text_file(db.absolute_path(&out), &text).is_ok() {
            written.push((m.name.clone(), out));
        }
    }
    db.refresh();
    for (name, p) in &written {
        s.remap.insert(name.clone(), db.ref_from_path(p));
    }
    set_model_import_settings(db, path, &s);
    written.len()
}

// ------------------------------------------------------------------------------------------------ instantiation

/// Creates the object hierarchy for a model asset below `parent`. Returns the container root (`None` if the model
/// cannot be loaded). Skinned meshes get a SkinnedMeshRenderer bound to the created bone objects; when the model
/// has animations an Animator playing the first clip is added to the root.
pub fn instantiate_model(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    model_ref: &str,
    parent: Option<ObjectId>,
) -> Option<ObjectId> {
    let model = crate::load_model(db, model_ref)?;
    let settings = model_import_settings(db, &db.path_from_ref(model_ref));
    let container = scene.create(&model.name, parent);
    populate_model_container(scene, &model, &settings, model_ref, container);
    Some(container)
}

fn populate_model_container(
    scene: &mut Scene,
    model: &ModelData,
    settings: &ModelImportSettings,
    model_ref: &str,
    container: ObjectId,
) {
    let mut node_objects: Vec<Option<ObjectId>> = vec![None; model.nodes.len()];
    let flatten = !settings.preserve_hierarchy
        && model.skins.is_empty()
        && model.lod_groups.is_empty()
        && model.dynamics.layers.is_empty()
        && model.dynamics.colliders.is_empty();

    if flatten {
        fn build_flat(
            scene: &mut Scene,
            model: &ModelData,
            settings: &ModelImportSettings,
            objs: &mut [Option<ObjectId>],
            ni: usize,
            parent_world: Mat4,
            container: ObjectId,
        ) {
            if ni >= model.nodes.len() || objs[ni].is_some() {
                return;
            }
            let n = &model.nodes[ni];
            let world = Mat4::trs(n.translation, n.rotation, n.scale) * parent_world;
            let has_content = n.mesh.is_some()
                || (settings.import_cameras && n.camera.is_some())
                || (settings.import_lights && n.light.is_some());
            if has_content {
                let go = scene.create(&n.name, Some(container));
                let (pos, rot, scl) = world.decompose();
                {
                    let mut t = scene.transform_mut(go);
                    t.local_position = pos;
                    t.local_rotation = rot;
                    t.local_scale = scl;
                }
                objs[ni] = Some(go);
            }
            for &c in &n.children {
                build_flat(scene, model, settings, objs, c, world, container);
            }
        }
        for &root in &model.roots {
            build_flat(scene, model, settings, &mut node_objects, root, Mat4::IDENTITY, container);
        }
    } else {
        fn build(scene: &mut Scene, model: &ModelData, objs: &mut [Option<ObjectId>], ni: usize, parent: ObjectId) {
            if objs[ni].is_some() {
                return; // a node listed twice (malformed file)
            }
            let n = &model.nodes[ni];
            let go = scene.create(&n.name, Some(parent));
            {
                let mut t = scene.transform_mut(go);
                t.local_position = n.translation;
                t.local_rotation = n.rotation;
                t.local_scale = n.scale;
            }
            objs[ni] = Some(go);
            for &c in &n.children {
                build(scene, model, objs, c, go);
            }
        }
        for &root in &model.roots {
            build(scene, model, &mut node_objects, root, container);
        }
    }

    if settings.import_cameras || settings.import_lights {
        for (ni, n) in model.nodes.iter().enumerate() {
            let Some(go) = node_objects[ni] else { continue };
            if settings.import_cameras
                && let Some(cam) = n.camera.and_then(|ci| model.cameras.get(ci))
            {
                scene.add(
                    go,
                    Camera {
                        orthographic: cam.orthographic,
                        field_of_view: cam.field_of_view,
                        ortho_size: cam.ortho_size,
                        near_clip: cam.near_clip,
                        far_clip: cam.far_clip,
                        ..Default::default()
                    },
                );
            }
            if settings.import_lights
                && let Some(lt) = n.light.and_then(|li| model.lights.get(li))
            {
                scene.add(
                    go,
                    Light {
                        light_type: lt.light_type,
                        color: Color::rgb(lt.color[0], lt.color[1], lt.color[2]),
                        intensity: lt.intensity,
                        range: lt.range,
                        spot_angle: lt.spot_angle,
                        inner_spot_angle: lt.inner_spot_angle,
                        ..Default::default()
                    },
                );
            }
        }
    }

    let mut renderers = vec![Vec::new(); model.nodes.len()];
    // Mesh renderers (after all node objects exist so skins can reference their bones).
    for (ni, n) in model.nodes.iter().enumerate() {
        let Some(go) = node_objects[ni] else { continue };
        let Some((mi, mesh)) = n.mesh.and_then(|mi| Some((mi, model.meshes.get(mi)?))) else { continue };
        let skin = n.skin.and_then(|s| model.skins.get(s));
        let combined = skin.is_some() && mesh.shared_skin();
        let material = |p: &ModelPrimitive| {
            p.material.map_or_else(|| "builtin:Default".to_owned(), |m| format!("{model_ref}#mat{m}"))
        };
        for (pi, prim) in mesh.primitives.iter().enumerate() {
            if combined && pi > 0 {
                break;
            }
            let target = if !combined && mesh.primitives.len() > 1 {
                scene.create(&format!("{}_{pi}", mesh.name), Some(go))
            } else {
                go
            };
            renderers[ni].push(target);
            let mesh_ref = if combined { format!("{model_ref}#m{mi}") } else { format!("{model_ref}#m{mi}.{pi}") };
            let mat_ref = material(prim);
            if let Some(skin) = skin
                && prim.mesh.as_ref().is_some_and(|m| m.is_skinned())
            {
                let bones = skin
                    .joints
                    .iter()
                    .map(|&j| {
                        let id = node_objects.get(j).copied().flatten().unwrap_or(0);
                        let mut o = Map::new();
                        o.insert("$ref".into(), id.into());
                        Json::Object(o)
                    })
                    .collect();
                // The node's morph weights, else the file's weights of the mesh; none when it has no blend shapes.
                let source = if combined {
                    mesh.primitives.iter().filter_map(|p| p.mesh.as_ref()).max_by_key(|m| m.blend_shapes.len())
                } else {
                    prim.mesh.as_ref()
                };
                let shapes = source.map_or(&[][..], |m| m.blend_shapes.as_slice());
                let blend_shape_weights = if n.weights.len() == shapes.len() {
                    n.weights.clone()
                } else {
                    shapes.iter().map(|b| b.default_weight).collect()
                };
                let mut smr = SkinnedMeshRenderer {
                    mesh: mesh_ref,
                    material: mat_ref,
                    bones: Json::Array(bones),
                    blend_shape_weights,
                    ..Default::default()
                };
                if combined {
                    for (i, p) in mesh.primitives.iter().enumerate().skip(1) {
                        smr.sub_mesh_mut(i).material = material(p);
                    }
                }
                scene.add(target, smr);
            } else {
                let shapes = prim.mesh.as_ref().map_or(&[][..], |m| m.blend_shapes.as_slice());
                let blend_shape_weights = if shapes.is_empty() {
                    Vec::new()
                } else if n.weights.len() == shapes.len() {
                    n.weights.clone()
                } else {
                    shapes.iter().map(|b| b.default_weight).collect()
                };
                scene.add(
                    target,
                    MeshRenderer {
                        mesh: mesh_ref.clone(),
                        material: mat_ref,
                        blend_shape_weights,
                        ..Default::default()
                    },
                );
                if settings.generate_colliders {
                    scene.add(target, MeshCollider { mesh: mesh_ref, convex: false, ..Default::default() });
                }
            }
        }
    }

    model.dynamics.instantiate(model, scene, container, &node_objects, &renderers);
    // All levels animate under a common root. The renderer selects a level
    // without enabling/disabling the objects or rebuilding their Animator.
    for family in &model.lod_groups {
        let mut levels = Vec::new();
        for (&node, &height) in family.nodes.iter().zip(&family.heights) {
            let Some(go) = node_objects[node] else { continue };
            levels.push(serde_json::json!({"height":height,"renderers":[{"$ref":go}]}));
        }
        if levels.len() == family.nodes.len() {
            let group = if model.lod_groups.len() == 1 {
                container
            } else {
                scene.create(&format!("{} LOD", model.nodes[family.nodes[0]].name), Some(container))
            };
            scene.add(group, LodGroup { lods: Json::Array(levels), ..Default::default() });
        }
    }

    // The first imported clip plays.
    let clip = model.clips.iter().position(Option::is_some).map(|i| format!("{model_ref}#anim{i}"));
    if clip.is_some() || model.character.is_some() {
        let character = if model.character.is_some() { model_ref.to_owned() } else { String::new() };
        scene.add(container, Animator { clip: clip.unwrap_or_default(), character, ..Default::default() });
    }
}

/// Extracts the base model asset reference from a sub-asset reference (`"<guid>#m0.0"` -> `"<guid>"`).
fn model_ref_from_sub(sub: &str) -> Option<&str> {
    let (base, rest) = sub.split_once('#')?;
    if !base.is_empty() && !rest.is_empty() { Some(base) } else { None }
}

/// Returns all unique model asset references currently referenced by objects in `scene`.
pub fn referenced_model_refs(scene: &Scene) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |r: &str| {
        if !r.is_empty() && seen.insert(r.to_owned()) {
            out.push(r.to_owned());
        }
    };
    for &id in scene.objects() {
        if let Some(mr) = scene.get_component::<MeshRenderer>(id)
            && let Some(base) = model_ref_from_sub(&mr.mesh)
        {
            push(base);
        }
        if let Some(smr) = scene.get_component::<SkinnedMeshRenderer>(id)
            && let Some(base) = model_ref_from_sub(&smr.mesh)
        {
            push(base);
        }
        if let Some(anim) = scene.get_component::<Animator>(id) {
            if let Some(base) = model_ref_from_sub(&anim.clip) {
                push(base);
            }
            if !anim.character.is_empty() {
                push(&anim.character);
            }
        }
    }
    out
}

fn object_references_model(scene: &Scene, id: ObjectId, prefix: &str, model_ref: &str) -> bool {
    if let Some(mr) = scene.get_component::<MeshRenderer>(id)
        && (mr.mesh.starts_with(prefix) || mr.material.starts_with(prefix))
    {
        return true;
    }
    if let Some(smr) = scene.get_component::<SkinnedMeshRenderer>(id)
        && (smr.mesh.starts_with(prefix) || smr.material.starts_with(prefix))
    {
        return true;
    }
    if let Some(anim) = scene.get_component::<Animator>(id)
        && (anim.clip.starts_with(prefix) || anim.character == model_ref)
    {
        return true;
    }
    false
}

fn subtree_references_model(scene: &Scene, root: ObjectId, prefix: &str, model_ref: &str) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if object_references_model(scene, id, prefix, model_ref) {
            return true;
        }
        if let Some(go) = scene.get(id) {
            stack.extend_from_slice(go.children());
        }
    }
    false
}

fn collect_bone_refs_in_subtree(scene: &Scene, root: ObjectId, prefix: &str, out: &mut HashSet<ObjectId>) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let Some(smr) = scene.get_component::<SkinnedMeshRenderer>(id)
            && smr.mesh.starts_with(prefix)
            && let Some(arr) = smr.bones.as_array()
        {
            for item in arr {
                if let Some(bid) = item.get("$ref").and_then(Json::as_u64).and_then(|v| ObjectId::try_from(v).ok()) {
                    out.insert(bid);
                }
            }
        }
        if let Some(go) = scene.get(id) {
            stack.extend_from_slice(go.children());
        }
    }
}

fn subtree_contains_any(scene: &Scene, root: ObjectId, targets: &HashSet<ObjectId>) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if targets.contains(&id) {
            return true;
        }
        if let Some(go) = scene.get(id) {
            stack.extend_from_slice(go.children());
        }
    }
    false
}

/// Synchronizes all instantiated occurrences of `model_ref` in `scene` with the latest imported `ModelData`.
///
/// For each model container created by [`instantiate_model`], its Transform, name, tags, custom components,
/// and unrelated user child objects are preserved while the model's generated child hierarchy is rebuilt.
/// Standalone objects with a `MeshRenderer` / `SkinnedMeshRenderer` referencing `model_ref` are also counted
/// (their mesh/material references automatically resolve to the freshly loaded sub-assets after invalidation).
///
/// Returns the number of synced model instances / standalone objects.
pub fn sync_model_instances(db: &mut AssetDatabase, scene: &mut Scene, model_ref: &str) -> usize {
    let Some(model) = crate::load_model(db, model_ref) else {
        return 0;
    };
    let settings = model_import_settings(db, &db.path_from_ref(model_ref));
    let prefix = format!("{model_ref}#");

    // Collect every object in the scene that directly references this model.
    let mut ref_objs: Vec<ObjectId> = Vec::new();
    for &id in scene.objects() {
        if object_references_model(scene, id, &prefix, model_ref) {
            ref_objs.push(id);
        }
    }
    if ref_objs.is_empty() {
        return 0;
    }

    // Identify container roots: the highest ancestor of a model renderer that itself does not carry
    // a MeshRenderer/SkinnedMeshRenderer for this model (the container created by `instantiate_model`).
    let mut containers: Vec<ObjectId> = Vec::new();
    let mut container_set: HashSet<ObjectId> = HashSet::new();
    let mut standalone_count = 0usize;

    for &id in &ref_objs {
        let is_renderer = scene.get_component::<MeshRenderer>(id).is_some_and(|mr| mr.mesh.starts_with(&prefix))
            || scene.get_component::<SkinnedMeshRenderer>(id).is_some_and(|smr| smr.mesh.starts_with(&prefix));
        if !is_renderer {
            // Could be an Animator on the container itself; check if its children reference the model.
            if let Some(go) = scene.get(id)
                && go.children().iter().any(|&c| subtree_references_model(scene, c, &prefix, model_ref))
                && container_set.insert(id)
            {
                containers.push(id);
            }
            continue;
        }
        // Walk up to find the nearest parent that acts as a model container (no renderer of this model).
        let mut cur = scene.transform(id).parent();
        let mut found_container = None;
        while let Some(p) = cur {
            let parent_is_model_renderer =
                scene.get_component::<MeshRenderer>(p).is_some_and(|mr| mr.mesh.starts_with(&prefix))
                    || scene.get_component::<SkinnedMeshRenderer>(p).is_some_and(|smr| smr.mesh.starts_with(&prefix));
            if !parent_is_model_renderer {
                found_container = Some(p);
                break;
            }
            cur = scene.transform(p).parent();
        }
        if let Some(c) = found_container {
            if container_set.insert(c) {
                containers.push(c);
            }
        } else {
            standalone_count += 1;
        }
    }

    // Exclude any candidate container that is a descendant of another candidate container.
    let containers: Vec<ObjectId> = containers
        .into_iter()
        .filter(|&c| {
            let mut p = scene.transform(c).parent();
            while let Some(anc) = p {
                if container_set.contains(&anc) {
                    return false;
                }
                p = scene.transform(anc).parent();
            }
            true
        })
        .collect();

    let mut synced = standalone_count;
    for container in containers {
        let Some(children) = scene.get(container).map(|go| go.children().to_vec()) else {
            continue;
        };
        let mut bone_targets = HashSet::new();
        for &c in &children {
            collect_bone_refs_in_subtree(scene, c, &prefix, &mut bone_targets);
        }
        let mut to_destroy = Vec::new();
        for &c in &children {
            let is_model_child = subtree_references_model(scene, c, &prefix, model_ref)
                || (!bone_targets.is_empty() && subtree_contains_any(scene, c, &bone_targets));
            if is_model_child {
                to_destroy.push(c);
            }
        }
        for c in to_destroy {
            scene.destroy_immediate(c);
        }

        // Remove auto-generated LodGroup / Animator on the container that referenced this model before repopulating.
        let comps_to_remove: Vec<ObjectId> = scene
            .get(container)
            .map(|go| {
                go.components()
                    .iter()
                    .copied()
                    .filter(|&cid| {
                        scene.get_as::<LodGroup>(cid).is_some()
                            || scene
                                .get_as::<Animator>(cid)
                                .is_some_and(|a| a.clip.starts_with(&prefix) || a.character == model_ref)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for cid in comps_to_remove {
            scene.remove_component(cid);
        }

        populate_model_container(scene, &model, &settings, model_ref, container);
        synced += 1;
    }

    synced
}

/// Detects model assets (`.glb`, `.gltf`, `.fbx`) referenced in `scene` whose source files changed
/// on disk, invalidates their cached imports in `db`, and re-synchronizes their scene instances.
///
/// Returns the list of model asset references that were reloaded.
pub fn check_for_model_changes(
    db: &mut AssetDatabase,
    scene: &mut Scene,
    stamps: &mut HashMap<String, u64>,
) -> Vec<String> {
    let refs = referenced_model_refs(scene);
    if refs.is_empty() {
        return Vec::new();
    }
    let mut reloaded = Vec::new();
    for r in refs {
        let now = db.asset_file_stamp(&r);
        if now == 0 {
            continue;
        }
        match stamps.get(&r) {
            None => {
                stamps.insert(r, now);
                continue;
            }
            Some(&prev) if prev == now => continue,
            _ => {}
        }
        db.invalidate_asset(&r);
        sync_model_instances(db, scene, &r);
        stamps.insert(r.clone(), now);
        reloaded.push(r);
    }
    reloaded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_tri(offset_y: f32) -> Arc<Mesh> {
        let mut m = Mesh {
            name: "Tri".into(),
            vertices: vec![
                Vertex { position: Vec3::new(0.0, offset_y, 0.0), normal: Vec3::UP, uv: Vec2::default() },
                Vertex { position: Vec3::new(1.0, offset_y, 0.0), normal: Vec3::UP, uv: Vec2::new(1.0, 0.0) },
                Vertex { position: Vec3::new(0.0, offset_y, 1.0), normal: Vec3::UP, uv: Vec2::new(0.0, 1.0) },
            ],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        m.recalculate_bounds();
        Arc::new(m)
    }

    #[test]
    fn combined_static_mesh_transforms_hierarchy_and_skips_lower_lods() {
        let m0 = unit_tri(0.0);
        let m1 = unit_tri(0.0);
        let lod1 = unit_tri(10.0);
        let model = ModelData {
            name: "House".into(),
            roots: vec![0, 2],
            nodes: vec![
                ModelNode {
                    name: "Root".into(),
                    translation: Vec3::new(2.0, 0.0, 0.0),
                    children: vec![1],
                    mesh: Some(0),
                    ..Default::default()
                },
                ModelNode {
                    name: "Roof".into(),
                    parent: Some(0),
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    mesh: Some(1),
                    ..Default::default()
                },
                ModelNode { name: "House_LOD1".into(), mesh: Some(2), ..Default::default() },
            ],
            meshes: vec![
                ModelMesh { name: "Base".into(), primitives: vec![ModelPrimitive { mesh: Some(m0), material: None }] },
                ModelMesh { name: "Roof".into(), primitives: vec![ModelPrimitive { mesh: Some(m1), material: None }] },
                ModelMesh {
                    name: "Lod1".into(),
                    primitives: vec![ModelPrimitive { mesh: Some(lod1), material: None }],
                },
            ],
            lod_groups: vec![ModelLods { nodes: vec![0, 2], heights: vec![0.5, 0.1] }],
            ..Default::default()
        };

        let combined = model.combined_static_mesh().expect("combined mesh");
        assert_eq!(combined.vertices.len(), 6, "LOD1 must be excluded");
        assert_eq!(combined.indices.len(), 6);
        assert!((combined.bounds.min - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5);
        assert!((combined.bounds.max - Vec3::new(3.0, 3.0, 1.0)).length() < 1e-5);
    }

    #[test]
    fn combined_static_mesh_reuses_arc_for_single_identity_primitive() {
        let tri = unit_tri(0.0);
        let model = ModelData {
            name: "Single".into(),
            roots: vec![0],
            nodes: vec![ModelNode { name: "Mesh".into(), mesh: Some(0), ..Default::default() }],
            meshes: vec![ModelMesh {
                name: "Mesh".into(),
                primitives: vec![ModelPrimitive { mesh: Some(Arc::clone(&tri)), material: None }],
            }],
            ..Default::default()
        };
        let combined = model.combined_static_mesh().expect("combined mesh");
        assert!(Arc::ptr_eq(&combined, &tri));
    }

    #[test]
    fn sync_model_instances_rebuilds_children_preserving_root_transform_and_user_children() {
        fn test_fbx_loader(path: &Path, name: &str) -> Result<ModelData, String> {
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let count = if text.contains("v2") { 2 } else { 1 };
            let mut nodes = Vec::new();
            let mut meshes = Vec::new();
            let mut roots = Vec::new();
            for i in 0..count {
                roots.push(i);
                nodes.push(ModelNode { name: format!("Part{i}"), mesh: Some(i), ..Default::default() });
                meshes.push(ModelMesh {
                    name: format!("Mesh{i}"),
                    primitives: vec![ModelPrimitive { mesh: Some(unit_tri(i as f32)), material: None }],
                });
            }
            Ok(ModelData { name: name.to_owned(), roots, nodes, meshes, ..Default::default() })
        }
        fn no_externals(_: &Path) -> Vec<PathBuf> {
            Vec::new()
        }

        crate::register_fbx_loader(test_fbx_loader, no_externals);

        let dir = std::env::temp_dir().join(format!("zengine_m110_sync_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let assets_dir = dir.join("Assets");
        std::fs::create_dir_all(&assets_dir).unwrap();
        let model_path = assets_dir.join("prop.fbx");
        std::fs::write(&model_path, "v1").unwrap();

        let mut db = AssetDatabase::default();
        crate::install(&mut db);
        db.set_project_root(&dir);
        db.refresh();
        let guid = db.find_by_path("Assets/prop.fbx").expect("fbx record").guid.to_string();

        let mut scene = Scene::default();
        let container = instantiate_model(&mut db, &mut scene, &guid, None).expect("instantiate");
        {
            let mut t = scene.transform_mut(container);
            t.local_position = Vec3::new(3.0, 4.0, 5.0);
        }
        let user_child = scene.create("UserLight", Some(container));

        let mut stamps = HashMap::new();
        // Initial scan records baseline stamp and does not trigger reload.
        assert!(check_for_model_changes(&mut db, &mut scene, &mut stamps).is_empty());

        // Simulate external rebuild on disk with a bumped mtime.
        std::fs::write(&model_path, "v2_updated_model_contents").unwrap();
        let future = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&model_path).unwrap().set_modified(future).unwrap();

        let reloaded = check_for_model_changes(&mut db, &mut scene, &mut stamps);
        assert_eq!(reloaded, vec![guid.clone()]);

        // Root transform and user child must survive untouched.
        assert_eq!(scene.transform(container).local_position, Vec3::new(3.0, 4.0, 5.0));
        assert!(scene.get(user_child).is_some(), "unrelated user child must be preserved");

        // Model children should now reflect v2 (2 mesh renderers: Part0 and Part1).
        let mesh_refs: Vec<String> = scene
            .get(container)
            .unwrap()
            .children()
            .iter()
            .filter_map(|&cid| scene.get_component::<MeshRenderer>(cid).map(|mr| mr.mesh.clone()))
            .collect();
        assert_eq!(mesh_refs, vec![format!("{guid}#m0.0"), format!("{guid}#m1.0")]);

        // Subsequent check with no further disk edits is a no-op.
        assert!(check_for_model_changes(&mut db, &mut scene, &mut stamps).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_import_tangents_uv1_optimize_flatten_and_gltf_cameras_lights() {
        // Test tangents (0 keep, 1 compute, 2 clear), UV1 generation, and mesh optimization.
        let mut raw_mesh = (*unit_tri(0.0)).clone();
        // Add an unused stray vertex.
        raw_mesh.vertices.push(Vertex {
            position: Vec3::new(99.0, 99.0, 99.0),
            normal: Vec3::UP,
            uv: Vec2::new(0.0, 0.0),
        });
        raw_mesh.tangents = vec![[1.0, 0.0, 0.0, 1.0]; raw_mesh.vertices.len()];
        let make_model = |m: &Mesh| ModelData {
            name: "M".into(),
            roots: vec![0],
            nodes: vec![ModelNode { name: "N".into(), mesh: Some(0), ..Default::default() }],
            meshes: vec![ModelMesh {
                name: "M".into(),
                primitives: vec![ModelPrimitive { mesh: Some(Arc::new(m.clone())), material: None }],
            }],
            ..Default::default()
        };

        let mut keep = make_model(&raw_mesh);
        apply_model_import_settings(&mut keep, &ModelImportSettings { import_tangents: 0, ..Default::default() });
        assert_eq!(keep.meshes[0].primitives[0].mesh.as_ref().unwrap().tangents.len(), 4);

        let mut stripped = make_model(&raw_mesh);
        apply_model_import_settings(&mut stripped, &ModelImportSettings { import_tangents: 2, ..Default::default() });
        assert!(stripped.meshes[0].primitives[0].mesh.as_ref().unwrap().tangents.is_empty());

        let mut full = make_model(&raw_mesh);
        apply_model_import_settings(
            &mut full,
            &ModelImportSettings {
                import_tangents: 1,
                generate_lightmap_uvs: true,
                optimize_mesh: true,
                ..Default::default()
            },
        );
        let pm = full.meshes[0].primitives[0].mesh.as_ref().unwrap();
        assert_eq!(pm.vertices.len(), 3, "unused vertex should be compacted");
        assert_eq!(pm.tangents.len(), 3);
        assert_eq!(pm.uv1.len(), 3);
        assert!(pm.uv1.iter().all(|u| (0.0..=1.0).contains(&u.x) && (0.0..=1.0).contains(&u.y)));

        // Flatten hierarchy accumulates transforms directly under container.
        let mut hier = ModelData {
            name: "Hier".into(),
            roots: vec![0],
            nodes: vec![
                ModelNode {
                    name: "Parent".into(),
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    children: vec![1],
                    ..Default::default()
                },
                ModelNode {
                    name: "Child".into(),
                    parent: Some(0),
                    translation: Vec3::new(4.0, 5.0, 6.0),
                    mesh: Some(0),
                    ..Default::default()
                },
            ],
            meshes: vec![ModelMesh {
                name: "Box".into(),
                primitives: vec![ModelPrimitive { mesh: Some(unit_tri(0.0)), material: None }],
            }],
            ..Default::default()
        };
        let mut scene = Scene::default();
        let container = scene.create("Root", None);
        populate_model_container(
            &mut scene,
            &hier,
            &ModelImportSettings { preserve_hierarchy: false, ..Default::default() },
            "guid",
            container,
        );
        let children = scene.get(container).unwrap().children().to_vec();
        assert_eq!(children.len(), 1);
        assert_eq!(scene.get(children[0]).unwrap().name, "Child");
        assert!((scene.transform(children[0]).local_position - Vec3::new(5.0, 7.0, 9.0)).length() < 1e-4);

        // Parse glTF cameras & KHR_lights_punctual and spawn components when enabled.
        let gltf = serde_json::json!({
            "asset": { "version": "2.0" },
            "cameras": [{ "type": "perspective", "perspective": { "yfov": 1.0, "znear": 0.2, "zfar": 500.0 } }],
            "extensions": {
                "KHR_lights_punctual": {
                    "lights": [{ "type": "spot", "color": [1.0, 0.5, 0.25], "intensity": 3.0, "range": 15.0, "spot": { "outerConeAngle": 0.5, "innerConeAngle": 0.25 } }]
                }
            },
            "nodes": [
                { "name": "Cam", "camera": 0 },
                { "name": "Lamp", "extensions": { "KHR_lights_punctual": { "light": 0 } } }
            ],
            "scenes": [{ "nodes": [0, 1] }],
            "scene": 0
        });
        let loaded = load_gltf_bytes(gltf.to_string().as_bytes(), "CL", Path::new("."), "g").expect("parse gltf");
        assert_eq!(loaded.cameras.len(), 1);
        assert_eq!(loaded.lights.len(), 1);
        let mut s2 = Scene::default();
        let c2 = s2.create("Root", None);
        populate_model_container(
            &mut s2,
            &loaded,
            &ModelImportSettings { import_cameras: true, import_lights: true, ..Default::default() },
            "g",
            c2,
        );
        let spawned = s2.get(c2).unwrap().children().to_vec();
        assert_eq!(spawned.len(), 2);
        let cam = s2.get_component::<Camera>(spawned[0]).expect("Camera spawned");
        assert!((cam.field_of_view - 1.0 * RAD2DEG).abs() < 1e-3);
        let lt = s2.get_component::<Light>(spawned[1]).expect("Light spawned");
        assert_eq!(lt.light_type, 2);
        assert!((lt.intensity - 3.0).abs() < 1e-4);
        assert!((lt.spot_angle - 1.0 * RAD2DEG).abs() < 1e-3);
        hier.cameras = loaded.cameras;
        hier.lights = loaded.lights;
        hier.nodes[0].camera = Some(0);
        hier.nodes[1].light = Some(0);
        let mut cached_mesh = raw_mesh.clone();
        cached_mesh.tangents = vec![[0.0, 1.0, 0.0, 1.0]; cached_mesh.vertices.len()];
        hier.meshes[0].primitives[0].mesh = Some(Arc::new(cached_mesh));
        let bytes = crate::cache::model_cache_bytes(&hier, 7, 9).expect("encode");
        let back = crate::cache::decode_model_cache(&bytes, 7, 9).expect("decode");
        assert_eq!(back.cameras.len(), 1);
        assert_eq!(back.lights.len(), 1);
        assert_eq!(back.nodes[0].camera, Some(0));
        assert_eq!(back.nodes[1].light, Some(0));
        assert_eq!(back.meshes[0].primitives[0].mesh.as_ref().unwrap().tangents.len(), 4);
    }
}
