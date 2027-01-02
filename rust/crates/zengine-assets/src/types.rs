//! Meshes, textures, materials and asset records.

use serde_json::Map;
use zengine_core::{Guid, Json};
use zengine_math::{Aabb, Color, Mat4, Quat, Vec2, Vec3, clamp};
use zengine_scene::components::VertexDeformer;

/// Vertex layout shared with the import cache files (8 floats, like the C++ struct).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
}

/// Per-vertex skinning data: up to four joints (indices into the skin's joint list) with weights.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkinWeight {
    pub joints: [u8; 4],
    pub weights: [f32; 4],
}

/// CPU mesh data. The renderer keeps its GPU copies itself (keyed by the shared mesh).
#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// Disjoint ranges in the shared index buffer, in model primitive order. Empty for single meshes.
    pub sub_meshes: Vec<std::ops::Range<u32>>,
    pub bounds: Aabb,
    /// Empty for rigid meshes.
    pub skin: Vec<SkinWeight>,
    /// Inverse bind matrices, one per joint of the skin.
    pub bind_poses: Vec<Mat4>,
    /// Second texture coordinates (glTF `TEXCOORD_1`), one per vertex; empty = none (maps set to read them read
    /// `uv`). Skinned meshes carry them to the GPU ([`Material::uv1_maps`]).
    pub uv1: Vec<Vec2>,
    /// Higher glTF TEXCOORD_n streams keyed by the original set number, including sparse numbering.
    pub extra_uvs: std::collections::BTreeMap<u32, Vec<Vec2>>,
    /// Source of the second material stream when a glTF primitive uses a set above TEXCOORD_1.
    pub material_uv_set: Option<u32>,
    /// Morph targets: position and normal deltas added to the rest pose before skinning, by the weights of the
    /// renderer that draws the mesh (`SkinnedMeshRenderer::blend_shape_weights`).
    pub blend_shapes: Vec<BlendShape>,
    /// Optional per-vertex tangent (`xyz` unit tangent along +U, `w` handedness `±1` for +V bitangent).
    /// When empty, renderers compute tangents via [`Mesh::compute_tangents`].
    pub tangents: Vec<[f32; 4]>,
}

/// One morph target of a mesh: the vertices it moves (ascending) with their position and normal deltas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlendShape {
    pub name: String,
    /// The weight of the mesh in the file (glTF `mesh.weights`), the renderer's until a script sets another.
    pub default_weight: f32,
    pub vertices: Vec<u32>,
    pub positions: Vec<Vec3>,
    /// Empty when the target moves no normals.
    pub normals: Vec<Vec3>,
}

impl Mesh {
    /// Standard materials may sample a second chart independently of the lightmap atlas.
    pub fn material_uvs(&self) -> &[Vec2] {
        match self.material_uv_set {
            Some(id) => self.extra_uvs.get(&id).map_or(&[], Vec::as_slice),
            None => &self.uv1,
        }
    }

    pub fn sub_mesh_count(&self) -> usize {
        self.sub_meshes.len().max(1)
    }

    pub fn sub_mesh_indices(&self, index: usize) -> std::ops::Range<u32> {
        self.sub_meshes.get(index).cloned().unwrap_or(0..self.indices.len() as u32)
    }

    pub fn is_skinned(&self) -> bool {
        !self.skin.is_empty()
    }

    /// Computes orthogonalized per-vertex tangents (`xyz` along +U, `w` handedness `±1` for +V bitangent) from
    /// triangle positions, normals and UVs. Mirrors `PerturbNormal`'s OpenGL (+Y up, v-down) convention.
    pub fn compute_tangents(&self) -> Vec<[f32; 4]> {
        self.tangent_iter(&mut Vec::new()).collect()
    }

    /// Like `compute_tangents`, with reusable accumulation storage. Consumers can pack directly into
    /// an interleaved stream without allocating a separate array for the final tangents.
    pub fn tangent_iter<'a>(&'a self, accum: &'a mut Vec<[Vec3; 2]>) -> impl ExactSizeIterator<Item = [f32; 4]> + 'a {
        let nv = self.vertices.len();
        accum.clear();
        accum.resize(nv, [Vec3::ZERO; 2]);
        for tri in self.indices.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 >= nv || i1 >= nv || i2 >= nv {
                continue;
            }
            let (v0, v1, v2) = (&self.vertices[i0], &self.vertices[i1], &self.vertices[i2]);
            let e1 = v1.position - v0.position;
            let e2 = v2.position - v0.position;
            let du1 = v1.uv.x - v0.uv.x;
            let dv1 = v1.uv.y - v0.uv.y;
            let du2 = v2.uv.x - v0.uv.x;
            let dv2 = v2.uv.y - v0.uv.y;
            let det = du1 * dv2 - du2 * dv1;
            if det.abs() < 1e-12 {
                continue;
            }
            let s = if det < 0.0 { -1.0 } else { 1.0 };
            // Weighted by triangle area (`|det|`), avoiding blowup on sliver UVs.
            let t = (e1 * dv2 - e2 * dv1) * s;
            let b = (e2 * du1 - e1 * du2) * s;
            for idx in [i0, i1, i2] {
                accum[idx][0] += t;
                accum[idx][1] += b;
            }
        }
        self.vertices.iter().zip(accum.iter()).map(|(vertex, &[tangent, bitangent])| {
            let n_raw = vertex.normal;
            let n = if n_raw.dot(n_raw) > 1e-12 { n_raw.normalize() } else { Vec3::UP };
            let t_raw = tangent - n * n.dot(tangent);
            let (t, w) = if t_raw.dot(t_raw) > 1e-12 {
                let t = t_raw.normalize();
                let w = if n.cross(t).dot(bitangent) < 0.0 { -1.0 } else { 1.0 };
                (t, w)
            } else {
                let ref_axis = if n.y.abs() < 0.99 { Vec3::UP } else { Vec3::RIGHT };
                (ref_axis.cross(n).normalize(), 1.0)
            };
            [t.x, t.y, t.z, w]
        })
    }

    /// Rebuilds the per-vertex data in a new order: new vertex `i` is old vertex `order[i]` (vertices may repeat
    /// or drop out; indices are left to the caller). Skin weights, second UVs and morph deltas follow.
    pub fn reorder_vertices(&mut self, order: &[u32]) {
        let old_count = self.vertices.len();
        self.vertices = order.iter().map(|&o| self.vertices[o as usize]).collect();
        if self.skin.len() == old_count {
            self.skin = order.iter().map(|&o| self.skin[o as usize]).collect();
        }
        if self.uv1.len() == old_count {
            self.uv1 = order.iter().map(|&o| self.uv1[o as usize]).collect();
        }
        for uvs in self.extra_uvs.values_mut() {
            if uvs.len() == old_count {
                *uvs = order.iter().map(|&o| uvs[o as usize]).collect();
            }
        }
        if self.tangents.len() == old_count {
            self.tangents = order.iter().map(|&o| self.tangents[o as usize]).collect();
        }
        let mut at = vec![u32::MAX; old_count];
        for shape in &mut self.blend_shapes {
            for (k, &v) in shape.vertices.iter().enumerate() {
                at[v as usize] = k as u32;
            }
            let (mut vertices, mut positions, mut normals) = (Vec::new(), Vec::new(), Vec::new());
            for (new, &old) in order.iter().enumerate() {
                let k = at[old as usize];
                if k != u32::MAX {
                    vertices.push(new as u32);
                    positions.push(shape.positions[k as usize]);
                    if let Some(n) = shape.normals.get(k as usize) {
                        normals.push(*n);
                    }
                }
            }
            for &v in &shape.vertices {
                at[v as usize] = u32::MAX;
            }
            if normals.len() != vertices.len() {
                normals.clear();
            }
            (shape.vertices, shape.positions, shape.normals) = (vertices, positions, normals);
        }
    }

    /// The vertices with the morph targets applied by `weights` (one per blend shape; missing ones count as 0,
    /// any sign or size) and then `deformers` (bound to this mesh): positions and normals plus their weighted
    /// deltas and node offsets, normals renormalized.
    pub fn deformed_vertices<'a>(
        &self,
        weights: &[f32],
        deformers: impl IntoIterator<Item = &'a VertexDeformer>,
        out: &mut Vec<Vertex>,
    ) {
        #[derive(Default)]
        struct DeformScratch {
            pre_pos: Vec<Vec3>,
            /// Bit 0: moved without explicit normals, Bit 1: explicit normal delta, Bit 2: touched by moved triangle.
            flags: Vec<u8>,
            rest_n: Vec<Vec3>,
            def_n: Vec<Vec3>,
        }
        thread_local! {
            static DEFORM_SCRATCH: std::cell::RefCell<DeformScratch> = std::cell::RefCell::new(DeformScratch::default());
        }

        out.clear();
        out.extend_from_slice(&self.vertices);
        let mut normals_moved = false;
        for (shape, &w) in self.blend_shapes.iter().zip(weights) {
            if w == 0.0 {
                continue;
            }
            for (k, &v) in shape.vertices.iter().enumerate() {
                let Some(o) = out.get_mut(v as usize) else { continue };
                o.position += shape.positions[k] * w;
                if let Some(n) = shape.normals.get(k) {
                    o.normal += *n * w;
                    normals_moved = true;
                }
            }
        }
        // Stack buffer for up to 8 deformers (avoids per-frame Vec allocation in the common case).
        let mut inline_buf: [Option<&'a VertexDeformer>; 8] = [None; 8];
        let mut inline_len = 0usize;
        let mut overflow: Vec<&'a VertexDeformer> = Vec::new();
        let mut has_auto_normal_deformer = false;
        for d in deformers {
            if !d.is_rest() && !d.moves_normals() {
                has_auto_normal_deformer = true;
            }
            if inline_len < inline_buf.len() {
                inline_buf[inline_len] = Some(d);
                inline_len += 1;
            } else {
                overflow.push(d);
            }
        }
        let auto_normals = !self.indices.is_empty() && has_auto_normal_deformer;
        if !auto_normals {
            for d in inline_buf[..inline_len].iter().flatten().copied().chain(overflow) {
                normals_moved |= d.moves_normals();
                d.offsets(|v, position, normal| {
                    if let Some(o) = out.get_mut(v) {
                        o.position += position;
                        o.normal += normal;
                    }
                });
            }
        } else {
            let apply_with_scratch = |s: &mut DeformScratch| {
                const FLAG_MOVED: u8 = 1;
                const FLAG_EXPLICIT: u8 = 2;
                const FLAG_TOUCHED: u8 = 4;
                let n = out.len();
                s.pre_pos.clear();
                s.pre_pos.extend(out.iter().map(|v| v.position));
                s.flags.clear();
                s.flags.resize(n, 0);
                let mut any_moved = false;
                for d in inline_buf[..inline_len].iter().flatten().copied().chain(overflow) {
                    let has_normals = d.moves_normals();
                    normals_moved |= has_normals;
                    d.offsets(|v, position, normal| {
                        if let Some(o) = out.get_mut(v) {
                            o.position += position;
                            o.normal += normal;
                            if has_normals {
                                if normal != Vec3::ZERO {
                                    s.flags[v] |= FLAG_EXPLICIT;
                                }
                            } else if position != Vec3::ZERO {
                                s.flags[v] |= FLAG_MOVED;
                                any_moved = true;
                            }
                        }
                    });
                }
                if any_moved {
                    s.rest_n.clear();
                    s.rest_n.resize(n, Vec3::ZERO);
                    s.def_n.clear();
                    s.def_n.resize(n, Vec3::ZERO);
                    for t in self.indices.as_chunks::<3>().0 {
                        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
                        if a >= n || b >= n || c >= n || ((s.flags[a] | s.flags[b] | s.flags[c]) & FLAG_MOVED) == 0 {
                            continue;
                        }
                        let rn = (s.pre_pos[b] - s.pre_pos[a]).cross(s.pre_pos[c] - s.pre_pos[a]);
                        let dn = (out[b].position - out[a].position).cross(out[c].position - out[a].position);
                        for i in [a, b, c] {
                            s.rest_n[i] += rn;
                            s.def_n[i] += dn;
                            s.flags[i] |= FLAG_TOUCHED;
                        }
                    }
                    for v in 0..n {
                        let f = s.flags[v];
                        if (f & FLAG_TOUCHED) != 0
                            && (f & FLAG_EXPLICIT) == 0
                            && s.rest_n[v] != Vec3::ZERO
                            && s.def_n[v] != Vec3::ZERO
                        {
                            out[v].normal =
                                rotate_normal(out[v].normal, s.rest_n[v].normalize(), s.def_n[v].normalize());
                            normals_moved = true;
                        }
                    }
                }
            };
            DEFORM_SCRATCH.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    apply_with_scratch(&mut guard);
                } else {
                    let mut local = DeformScratch::default();
                    apply_with_scratch(&mut local);
                }
            });
        }
        if normals_moved {
            for o in out.iter_mut() {
                let len = o.normal.length();
                if len > 1e-12 {
                    o.normal *= 1.0 / len;
                }
            }
        }
    }

    pub fn recalculate_bounds(&mut self) {
        self.bounds = Aabb::default();
        for v in &self.vertices {
            self.bounds.encapsulate_point(v.position);
        }
    }

    pub fn recalculate_normals(&mut self) {
        for v in &mut self.vertices {
            v.normal = Vec3::ZERO;
        }
        for t in self.indices.as_chunks::<3>().0 {
            let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let (pa, pb, pc) = (self.vertices[a].position, self.vertices[b].position, self.vertices[c].position);
            let n = (pb - pa).cross(pc - pa);
            self.vertices[a].normal += n;
            self.vertices[b].normal += n;
            self.vertices[c].normal += n;
        }
        for v in &mut self.vertices {
            v.normal = v.normal.normalize();
        }
    }
}

/// Rotates `n` by the shortest arc from unit `from` to unit `to`.
fn rotate_normal(n: Vec3, from: Vec3, to: Vec3) -> Vec3 {
    if from == Vec3::ZERO || to == Vec3::ZERO {
        return n;
    }
    let d = from.dot(to);
    if d < -0.999_999 {
        let orth = if from.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP };
        let axis = from.cross(orth).normalize();
        return Quat::new(axis.x, axis.y, axis.z, 0.0).rotate(n);
    }
    let c = from.cross(to);
    Quat::new(c.x, c.y, c.z, 1.0 + d).normalized().rotate(n)
}

/// Import settings of a texture file, stored in its .meta under "importer" (FR-AST-04).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureImportSettings {
    /// 0 Default, 1 NormalMap, 2 Sprite, 3 SingleChannel.
    pub texture_type: i32,
    /// Color data; normal maps and single-channel masks are always linear.
    pub srgb: bool,
    pub mipmaps: bool,
    /// 0 repeat, 1 clamp, 2 mirror.
    pub wrap: i32,
    /// 0 point, 1 bilinear, 2 trilinear.
    pub filter: i32,
    /// Anisotropy for trilinear filtering (1 = off).
    pub aniso: i32,
    /// Larger images are downscaled by halving on import.
    pub max_size: i32,
    /// Optional cap for web builds (`0` uses `max_size`).
    pub web_max_size: i32,
    /// 0 none (RGBA8), 1 normal (BC7 color / BC5 normal / BC4 mask; web ETC1S / UASTC normal),
    /// 2 high (BC7/BC5/BC4 high; web UASTC + RDO), 3 low (BC1/BC3 color / BC5 normal / BC4 mask; web ETC1S).
    pub compression: i32,
    /// Sprites: the 9-slice border in source pixels, left, bottom, right, top (Unity's `spriteBorder`).
    pub sprite_border: [i32; 4],
    /// Mipmap streaming: the GPU holds only the mip levels the visible objects need (when the project streams
    /// textures); textures with a higher priority keep their detail first under the memory budget.
    pub streaming_mipmaps: bool,
    pub streaming_priority: i32,
    /// Whether alpha represents transparency (true) or a general mask/data channel.
    pub alpha_is_transparency: bool,
    /// Mipmap selection bias (-4..=4; negative = sharper, positive = blurrier).
    pub mipmap_bias: f32,
    /// Keep a CPU-readable copy of the decoded texture pixels.
    pub readable: bool,
    /// Encoder quality hint (0..=100, default 50).
    pub compression_quality: i32,
    /// Scale applied to decoded normal map XY gradients (default 1.0).
    pub normal_map_strength: f32,
}

impl Default for TextureImportSettings {
    fn default() -> Self {
        Self {
            texture_type: 0,
            srgb: true,
            mipmaps: true,
            wrap: 0,
            filter: 2,
            aniso: 8,
            max_size: 8192,
            web_max_size: 0,
            compression: 0,
            sprite_border: [0; 4],
            streaming_mipmaps: false,
            streaming_priority: 0,
            alpha_is_transparency: true,
            mipmap_bias: 0.0,
            readable: false,
            compression_quality: 50,
            normal_map_strength: 1.0,
        }
    }
}

const TEXTURE_TYPES: [&str; 4] = ["Default", "NormalMap", "Sprite", "SingleChannel"];
const WRAPS: [&str; 3] = ["Repeat", "Clamp", "Mirror"];
const FILTERS: [&str; 3] = ["Point", "Bilinear", "Trilinear"];
const COMPRESSIONS: [&str; 4] = ["None", "Normal", "High", "Low"];

impl TextureImportSettings {
    pub const NORMAL_MAP: i32 = 1;
    pub const SPRITE: i32 = 2;
    pub const SINGLE_CHANNEL: i32 = 3;

    pub const COMPRESSION_NONE: i32 = 0;
    pub const COMPRESSION_NORMAL: i32 = 1;
    pub const COMPRESSION_HIGH: i32 = 2;
    pub const COMPRESSION_LOW: i32 = 3;

    pub fn to_json(&self) -> Json {
        fn pick(names: &[&'static str], v: i32) -> &'static str {
            names[v.clamp(0, names.len() as i32 - 1) as usize]
        }
        let mut j = Map::new();
        j.insert("textureType".into(), pick(&TEXTURE_TYPES, self.texture_type).into());
        j.insert("sRGB".into(), self.srgb.into());
        j.insert("generateMipMaps".into(), self.mipmaps.into());
        j.insert("wrapMode".into(), pick(&WRAPS, self.wrap).into());
        j.insert("filterMode".into(), pick(&FILTERS, self.filter).into());
        j.insert("anisoLevel".into(), self.aniso.into());
        j.insert("maxSize".into(), self.max_size.into());
        // Only when set so textures using max_size keep their desktop settings hash.
        if self.web_max_size > 0 {
            j.insert("webMaxSize".into(), self.web_max_size.into());
        }
        j.insert("compression".into(), pick(&COMPRESSIONS, self.compression).into());
        // Only when set: the settings hash keys the import cache, and textures without a border keep theirs.
        if self.sprite_border != [0; 4] {
            j.insert("spriteBorder".into(), self.sprite_border.to_vec().into());
        }
        if self.streaming_mipmaps {
            j.insert("streamingMipmaps".into(), true.into());
            j.insert("streamingMipmapsPriority".into(), self.streaming_priority.into());
        }
        if !self.alpha_is_transparency {
            j.insert("alphaIsTransparency".into(), false.into());
        }
        if self.mipmap_bias.abs() > 1e-4 {
            j.insert("mipmapBias".into(), self.mipmap_bias.clamp(-4.0, 4.0).into());
        }
        if self.readable {
            j.insert("readable".into(), true.into());
        }
        if self.compression_quality != 50 {
            j.insert("compressionQuality".into(), self.compression_quality.clamp(0, 100).into());
        }
        if (self.normal_map_strength - 1.0).abs() > 1e-4 {
            j.insert("normalMapStrength".into(), self.normal_map_strength.clamp(0.0, 4.0).into());
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json) -> Self {
        let mut s = Self::default();
        let Some(o) = j.as_object() else { return s };
        let pick = |key: &str, names: &[&str], def: i32| {
            let v = o.get(key).and_then(Json::as_str).unwrap_or("");
            names.iter().position(|n| *n == v).map_or(def, |i| i as i32)
        };
        let int = |key: &str, def: i32| o.get(key).and_then(Json::as_i64).map_or(def, |v| v as i32);
        let flag = |key: &str, def: bool| o.get(key).and_then(Json::as_bool).unwrap_or(def);
        s.texture_type = pick("textureType", &TEXTURE_TYPES, s.texture_type);
        s.srgb = flag("sRGB", s.srgb);
        s.mipmaps = flag("generateMipMaps", s.mipmaps);
        s.wrap = pick("wrapMode", &WRAPS, s.wrap);
        s.filter = pick("filterMode", &FILTERS, s.filter);
        s.aniso = int("anisoLevel", s.aniso).clamp(1, 16);
        s.max_size = int("maxSize", s.max_size).clamp(32, 16384);
        let raw_web_max = int("webMaxSize", 0);
        s.web_max_size = if raw_web_max > 0 { raw_web_max.clamp(32, 16384) } else { 0 };
        s.compression = pick("compression", &COMPRESSIONS, s.compression);
        if let Some(b) = o.get("spriteBorder").and_then(Json::as_array) {
            for (i, v) in b.iter().take(4).enumerate() {
                s.sprite_border[i] = v.as_i64().map_or(0, |v| v.clamp(0, 1 << 16) as i32);
            }
        }
        s.streaming_mipmaps = flag("streamingMipmaps", false);
        s.streaming_priority = int("streamingMipmapsPriority", 0).clamp(-128, 127);
        s.alpha_is_transparency = flag("alphaIsTransparency", true);
        s.mipmap_bias = o.get("mipmapBias").and_then(Json::as_f64).map_or(0.0, |v| (v as f32).clamp(-4.0, 4.0));
        s.readable = flag("readable", false);
        s.compression_quality = int("compressionQuality", 50).clamp(0, 100);
        s.normal_map_strength =
            o.get("normalMapStrength").and_then(Json::as_f64).map_or(1.0, |v| (v as f32).clamp(0.0, 4.0));
        s
    }

    /// Effective texture max size for web builds (`web_max_size` when positive, otherwise `max_size`).
    pub fn effective_web_max_size(&self) -> i32 {
        if self.web_max_size > 0 { self.web_max_size } else { self.max_size }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum TextureFormat {
    #[default]
    Rgba8 = 0,
    Bc1 = 1,
    Bc3 = 2,
    /// A Basis Universal KTX2 file (ETC1S or UASTC) in `mips[0]` (web builds' cache files only: loading transcodes
    /// it to what the GPU samples).
    Basis = 3,
    /// ETC2 RGB8 (ETC1 blocks transcoded from Basis, phones and tablets), sampled with alpha 1.
    Etc2Rgb = 4,
    /// ETC2 RGBA8 (EAC alpha).
    Etc2Rgba = 5,
    /// ASTC 4x4 (LDR).
    Astc4x4 = 6,
    /// High-quality BC7 (LDR RGB or RGBA, 16 bytes per 4x4 block).
    Bc7 = 7,
    /// Two-channel BC5 (linear RG, 16 bytes per 4x4 block; tangent-space normal maps).
    Bc5 = 8,
    /// Single-channel BC4 (linear R, 8 bytes per 4x4 block; single-channel masks).
    Bc4 = 9,
    /// Single-channel ETC2 EAC R11 unsigned (8 bytes per 4x4 block).
    EacR = 10,
    /// Two-channel ETC2 EAC RG11 unsigned (16 bytes per 4x4 block; mobile normal maps).
    EacRg = 11,
    /// A Basis Universal KTX2 normal map in `mips[0]`, encoded with RRRG swizzle (X in RGB, Y in A); transcodes to
    /// BC5, EAC RG11, or unswizzled RGBA8.
    BasisNormal = 12,
    /// A Basis Universal KTX2 single-channel mask in `mips[0]`; transcodes to BC4, EAC R11, or RGBA8.
    BasisSingle = 13,
    /// Uncompressed HDR half-float RGBA (`Rgba16Float` mip chain in `mips`, linear).
    Rgba16Float = 14,
    /// Single-channel linear 8-bit data in `mips[0]` (e.g. font glyph coverage atlases, 4x smaller than RGBA8).
    R8 = 15,
}

impl TextureFormat {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => TextureFormat::Bc1,
            2 => TextureFormat::Bc3,
            3 => TextureFormat::Basis,
            4 => TextureFormat::Etc2Rgb,
            5 => TextureFormat::Etc2Rgba,
            6 => TextureFormat::Astc4x4,
            7 => TextureFormat::Bc7,
            8 => TextureFormat::Bc5,
            9 => TextureFormat::Bc4,
            10 => TextureFormat::EacR,
            11 => TextureFormat::EacRg,
            12 => TextureFormat::BasisNormal,
            13 => TextureFormat::BasisSingle,
            14 => TextureFormat::Rgba16Float,
            15 => TextureFormat::R8,
            _ => TextureFormat::Rgba8,
        }
    }

    pub fn is_basis(self) -> bool {
        matches!(self, TextureFormat::Basis | TextureFormat::BasisNormal | TextureFormat::BasisSingle)
    }

    pub fn is_bc(self) -> bool {
        matches!(
            self,
            TextureFormat::Bc1 | TextureFormat::Bc3 | TextureFormat::Bc4 | TextureFormat::Bc5 | TextureFormat::Bc7
        )
    }
}

/// A named sprite subregion inside a sprite-sheet texture (`.meta` -> `importer.sprites`).
#[derive(Clone, Debug, PartialEq)]
pub struct SpriteSubRegion {
    pub name: String,
    /// Pixel rectangle `[x, y, width, height]` in source texture pixels (bottom-left origin, Unity convention).
    pub rect: [f32; 4],
    /// Normalized pivot `[px, py]` in `0..1` relative to the rect's bottom-left (`[0.5, 0.5]` = center).
    pub pivot: [f32; 2],
    /// 9-slice border `[left, bottom, right, top]` in source pixels.
    pub border: [f32; 4],
    /// Pixels per unit (`0.0` = inherit from texture or SpriteRenderer).
    pub pixels_per_unit: f32,
    /// Custom physics shapes: list of polygon outlines in pixels relative to the rect's bottom-left.
    pub physics_shape: Vec<Vec<[f32; 2]>>,
}

impl Default for SpriteSubRegion {
    fn default() -> Self {
        Self {
            name: String::new(),
            rect: [0.0, 0.0, 0.0, 0.0],
            pivot: [0.5, 0.5],
            border: [0.0; 4],
            pixels_per_unit: 0.0,
            physics_shape: Vec::new(),
        }
    }
}

fn parse_f32(v: &Json) -> Option<f32> {
    v.as_f64().map(|f| f as f32)
}

fn parse_physics_shapes(v: &Json) -> Vec<Vec<[f32; 2]>> {
    let Some(polys) = v.as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for poly in polys {
        let Some(pts) = poly.as_array() else { continue };
        let mut ring = Vec::with_capacity(pts.len());
        for pt in pts {
            if let Some(a) = pt.as_array()
                && a.len() >= 2
                && let (Some(x), Some(y)) = (parse_f32(&a[0]), parse_f32(&a[1]))
            {
                ring.push([x, y]);
            } else if let Some(o) = pt.as_object()
                && let (Some(x), Some(y)) = (o.get("x").and_then(parse_f32), o.get("y").and_then(parse_f32))
            {
                ring.push([x, y]);
            }
        }
        if ring.len() >= 2 {
            out.push(ring);
        }
    }
    out
}

fn physics_shapes_to_json(shapes: &[Vec<[f32; 2]>]) -> Json {
    Json::Array(
        shapes
            .iter()
            .map(|ring| Json::Array(ring.iter().map(|&[x, y]| Json::Array(vec![x.into(), y.into()])).collect()))
            .collect(),
    )
}

impl SpriteSubRegion {
    pub fn from_json(j: &Json) -> Option<Self> {
        let o = j.as_object()?;
        let name = o.get("name").and_then(Json::as_str).unwrap_or("").to_owned();
        if name.is_empty() {
            return None;
        }
        let mut s = Self { name, ..Default::default() };
        if let Some(r) = o.get("rect") {
            if let Some(a) = r.as_array() {
                for (i, v) in a.iter().take(4).enumerate() {
                    s.rect[i] = parse_f32(v).unwrap_or(0.0);
                }
            } else if let Some(ro) = r.as_object() {
                s.rect[0] = ro.get("x").and_then(parse_f32).unwrap_or(0.0);
                s.rect[1] = ro.get("y").and_then(parse_f32).unwrap_or(0.0);
                s.rect[2] = ro.get("width").or_else(|| ro.get("w")).and_then(parse_f32).unwrap_or(0.0);
                s.rect[3] = ro.get("height").or_else(|| ro.get("h")).and_then(parse_f32).unwrap_or(0.0);
            }
        }
        if let Some(p) = o.get("pivot") {
            if let Some(a) = p.as_array()
                && a.len() >= 2
            {
                s.pivot[0] = parse_f32(&a[0]).unwrap_or(0.5);
                s.pivot[1] = parse_f32(&a[1]).unwrap_or(0.5);
            } else if let Some(po) = p.as_object() {
                s.pivot[0] = po.get("x").and_then(parse_f32).unwrap_or(0.5);
                s.pivot[1] = po.get("y").and_then(parse_f32).unwrap_or(0.5);
            }
        }
        if let Some(b) = o.get("border").and_then(Json::as_array) {
            for (i, v) in b.iter().take(4).enumerate() {
                s.border[i] = parse_f32(v).unwrap_or(0.0).max(0.0);
            }
        }
        s.pixels_per_unit = o.get("pixelsPerUnit").and_then(parse_f32).unwrap_or(0.0).max(0.0);
        if let Some(ps) = o.get("physicsShape") {
            s.physics_shape = parse_physics_shapes(ps);
        }
        Some(s)
    }

    pub fn to_json(&self) -> Json {
        let mut o = Map::new();
        o.insert("name".into(), self.name.clone().into());
        o.insert("rect".into(), Json::Array(self.rect.iter().map(|&v| v.into()).collect()));
        if self.pivot != [0.5, 0.5] {
            o.insert("pivot".into(), Json::Array(self.pivot.iter().map(|&v| v.into()).collect()));
        }
        if self.border != [0.0; 4] {
            o.insert("border".into(), Json::Array(self.border.iter().map(|&v| v.into()).collect()));
        }
        if self.pixels_per_unit > 0.0 {
            o.insert("pixelsPerUnit".into(), self.pixels_per_unit.into());
        }
        if !self.physics_shape.is_empty() {
            o.insert("physicsShape".into(), physics_shapes_to_json(&self.physics_shape));
        }
        Json::Object(o)
    }
}

/// Sprite sheet and single-sprite metadata stored in a texture's `.meta` under `"importer"` (outside the binary
/// pixel cache hash, like `secondaryTextures`).
#[derive(Clone, Debug, PartialEq)]
pub struct SpriteMeta {
    /// Default normalized pivot for single-sprite usage (`[0.5, 0.5]` = center).
    pub pivot: [f32; 2],
    /// Default pixels per unit (`0.0` = use SpriteRenderer's `pixels_per_unit`).
    pub pixels_per_unit: f32,
    /// Single-sprite custom physics shapes in pixels relative to texture bottom-left.
    pub physics_shape: Vec<Vec<[f32; 2]>>,
    /// Named subregions for multi-sprite sheets (`SpriteMode = Multiple`).
    pub sprites: Vec<SpriteSubRegion>,
}

impl Default for SpriteMeta {
    fn default() -> Self {
        Self { pivot: [0.5, 0.5], pixels_per_unit: 0.0, physics_shape: Vec::new(), sprites: Vec::new() }
    }
}

impl SpriteMeta {
    pub fn from_importer_json(j: &Json) -> Self {
        let mut m = Self::default();
        let Some(o) = j.as_object() else { return m };
        if let Some(p) = o.get("spritePivot") {
            if let Some(a) = p.as_array()
                && a.len() >= 2
            {
                m.pivot[0] = parse_f32(&a[0]).unwrap_or(0.5);
                m.pivot[1] = parse_f32(&a[1]).unwrap_or(0.5);
            } else if let Some(po) = p.as_object() {
                m.pivot[0] = po.get("x").and_then(parse_f32).unwrap_or(0.5);
                m.pivot[1] = po.get("y").and_then(parse_f32).unwrap_or(0.5);
            }
        }
        m.pixels_per_unit = o.get("spritePixelsPerUnit").and_then(parse_f32).unwrap_or(0.0).max(0.0);
        if let Some(ps) = o.get("spritePhysicsShape") {
            m.physics_shape = parse_physics_shapes(ps);
        }
        if let Some(arr) = o.get("sprites").and_then(Json::as_array) {
            m.sprites = arr.iter().filter_map(SpriteSubRegion::from_json).collect();
        }
        m
    }

    pub fn apply_to_importer_json(&self, o: &mut Map<String, Json>) {
        if self.pivot != [0.5, 0.5] {
            o.insert("spritePivot".into(), Json::Array(self.pivot.iter().map(|&v| v.into()).collect()));
        } else {
            o.remove("spritePivot");
        }
        if self.pixels_per_unit > 0.0 {
            o.insert("spritePixelsPerUnit".into(), self.pixels_per_unit.into());
        } else {
            o.remove("spritePixelsPerUnit");
        }
        if !self.physics_shape.is_empty() {
            o.insert("spritePhysicsShape".into(), physics_shapes_to_json(&self.physics_shape));
        } else {
            o.remove("spritePhysicsShape");
        }
        if !self.sprites.is_empty() {
            o.insert("sprites".into(), Json::Array(self.sprites.iter().map(SpriteSubRegion::to_json).collect()));
        } else {
            o.remove("sprites");
        }
    }
}

/// Resolved geometry and UV metrics for a `SpriteRenderer` (handles subregions, uniform grids, pivot,
/// `drawMode` Simple/Sliced/Tiled, and `flipX`/`flipY`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpriteMetrics {
    /// Local bounding rectangle `[x0, y0, x1, y1]` in object space (world units before Transform scale).
    pub local_rect: [f32; 4],
    /// Natural (un-stretched) size of one sprite tile in object space.
    pub natural_size: [f32; 2],
    /// UV rectangle `[u0, v0, u1, v1]` in top-left-origin texture coordinates (before flipX/flipY).
    pub uv: [f32; 4],
    /// Pixel rectangle `[x, y, w, h]` in source texture pixels (bottom-left origin).
    pub pixel_rect: [f32; 4],
    /// Normalized pivot `[px, py]` in 0..1 (bottom-left origin, before flip).
    pub pivot: [f32; 2],
    /// 9-slice border `[left, bottom, right, top]` in source pixels.
    pub border: [f32; 4],
    /// Effective pixels per unit.
    pub pixels_per_unit: f32,
    /// Whether the sprite samples a sub-rect of a larger texture (needs 0.5-texel inset when bilinear).
    pub is_subrect: bool,
}

/// Resolves geometry, UV, pivot, and border metrics for a `SpriteRenderer` and its optional `Texture`.
pub fn resolve_sprite_metrics(tex: Option<&Texture>, sp: &zengine_scene::components::SpriteRenderer) -> SpriteMetrics {
    use zengine_scene::components::SpriteDrawMode;
    let sub_name = crate::database::split_sub_ref(&sp.sprite).map(|(_, sub)| sub);
    let (uv, pixel_rect, natural_size, pivot, border, ppu, is_subrect) = match tex {
        None => {
            let ppu = sp.pixels_per_unit.max(0.001);
            ([0.0, 0.0, 1.0, 1.0], [0.0, 0.0, ppu, ppu], [1.0, 1.0], [0.5, 0.5], [0.0; 4], ppu, false)
        }
        Some(t) => {
            let src_w = if t.source_width > 0 { t.source_width } else { t.width }.max(1) as f32;
            let src_h = if t.source_height > 0 { t.source_height } else { t.height }.max(1) as f32;
            if let Some(sub) = sub_name.and_then(|name| t.sprite_region(name)) {
                let rx = sub.rect[0].clamp(0.0, src_w);
                let ry = sub.rect[1].clamp(0.0, src_h);
                let rw = sub.rect[2].max(0.0).min(src_w - rx);
                let rh = sub.rect[3].max(0.0).min(src_h - ry);
                let u0 = rx / src_w;
                let u1 = (rx + rw) / src_w;
                let v0 = 1.0 - (ry + rh) / src_h;
                let v1 = 1.0 - ry / src_h;
                let ppu = if sub.pixels_per_unit > 0.0 {
                    sub.pixels_per_unit
                } else if t.sprite_pixels_per_unit > 0.0 {
                    t.sprite_pixels_per_unit
                } else {
                    sp.pixels_per_unit
                }
                .max(0.001);
                let is_sub = rw < src_w - 0.5 || rh < src_h - 0.5;
                ([u0, v0, u1, v1], [rx, ry, rw, rh], [rw / ppu, rh / ppu], sub.pivot, sub.border, ppu, is_sub)
            } else {
                let cols = sp.columns.max(1);
                let rows = sp.rows.max(1);
                let frame = sp.frame.clamp(0, cols * rows - 1);
                let col = frame % cols;
                let row = frame / cols;
                let u0 = col as f32 / cols as f32;
                let u1 = (col + 1) as f32 / cols as f32;
                let v0 = row as f32 / rows as f32;
                let v1 = (row + 1) as f32 / rows as f32;
                let ppu = sp.pixels_per_unit.max(0.001);
                let cell_w = t.width.max(1) as f32 / cols as f32;
                let cell_h = t.height.max(1) as f32 / rows as f32;
                let px_w = src_w / cols as f32;
                let px_h = src_h / rows as f32;
                let px_x = col as f32 * px_w;
                let px_y = (rows - 1 - row) as f32 * px_h;
                let border = [
                    t.sprite_border[0] as f32,
                    t.sprite_border[1] as f32,
                    t.sprite_border[2] as f32,
                    t.sprite_border[3] as f32,
                ];
                (
                    [u0, v0, u1, v1],
                    [px_x, px_y, px_w, px_h],
                    [cell_w / ppu, cell_h / ppu],
                    t.sprite_pivot,
                    border,
                    ppu,
                    cols > 1 || rows > 1,
                )
            }
        }
    };
    let (w, h) = if sp.draw_mode == SpriteDrawMode::Sliced as i32 || sp.draw_mode == SpriteDrawMode::Tiled as i32 {
        (
            if sp.size.x > 0.0 { sp.size.x } else { natural_size[0] },
            if sp.size.y > 0.0 { sp.size.y } else { natural_size[1] },
        )
    } else {
        (natural_size[0], natural_size[1])
    };
    let px = if sp.flip_x { 1.0 - pivot[0] } else { pivot[0] };
    let py = if sp.flip_y { 1.0 - pivot[1] } else { pivot[1] };
    let x0 = -w * px;
    let y0 = -h * py;
    SpriteMetrics {
        local_rect: [x0, y0, x0 + w, y0 + h],
        natural_size,
        uv,
        pixel_rect,
        pivot,
        border,
        pixels_per_unit: ppu,
        is_subrect,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    pub width: i32,
    pub height: i32,
    /// Depth slices for 3D volume textures (`1` for 2D textures).
    pub depth: i32,
    /// True when this asset represents a 3D volume texture (`Texture3D`), even when `depth == 1`.
    pub is_3d: bool,
    /// Size of the image file before `max_size` was applied.
    pub source_width: i32,
    pub source_height: i32,
    pub srgb: bool,
    pub mipmaps: bool,
    /// See [`TextureImportSettings`].
    pub wrap_mode: i32,
    pub filter_mode: i32,
    pub aniso_level: i32,
    /// RGBA8, row-major, top row first (empty for compressed textures).
    pub rgba: Vec<u8>,
    pub format: TextureFormat,
    /// Compressed textures: the mip chain (level 0 first; mipmaps were made on import).
    pub mips: Vec<Vec<u8>>,
    /// 9-slice border in source pixels (left, bottom, right, top), from the import settings.
    pub sprite_border: [i32; 4],
    /// Single-sprite normalized pivot `[px, py]` in 0..1 (bottom-left origin), from `.meta`.
    pub sprite_pivot: [f32; 2],
    /// Single-sprite default pixels per unit (`0.0` = inherit from renderer), from `.meta`.
    pub sprite_pixels_per_unit: f32,
    /// Single-sprite custom physics shapes in source pixels (bottom-left origin), from `.meta`.
    pub sprite_physics_shape: Vec<Vec<[f32; 2]>>,
    /// Multi-sprite sheet subregions (`SpriteMode = Multiple`), from `.meta`.
    pub sprites: Vec<SpriteSubRegion>,
    /// A render texture: no pixels here, cameras draw into its GPU target of `width` x `height`.
    pub render_target: bool,
    /// Sprites: the normal map lit by 2D lights (the secondary texture `_NormalMap` of the .meta importer, a
    /// texture reference; empty without one).
    pub normal_map: String,
    /// See [`TextureImportSettings::streaming_mipmaps`].
    pub streaming_mipmaps: bool,
    pub streaming_priority: i32,
    /// Per-texture mipmap LOD bias applied in texture samplers (`-4.0..=4.0`).
    pub mipmap_bias: f32,
    /// Whether CPU pixel readback is permitted (from [`TextureImportSettings::readable`]).
    pub readable: bool,
}

impl Default for Texture {
    fn default() -> Self {
        Self {
            name: String::new(),
            width: 0,
            height: 0,
            depth: 1,
            is_3d: false,
            source_width: 0,
            source_height: 0,
            srgb: true,
            mipmaps: true,
            wrap_mode: 0,
            filter_mode: 2,
            aniso_level: 8,
            rgba: Vec::new(),
            format: TextureFormat::Rgba8,
            mips: Vec::new(),
            sprite_border: [0; 4],
            sprite_pivot: [0.5, 0.5],
            sprite_pixels_per_unit: 0.0,
            sprite_physics_shape: Vec::new(),
            sprites: Vec::new(),
            render_target: false,
            normal_map: String::new(),
            streaming_mipmaps: false,
            streaming_priority: 0,
            mipmap_bias: 0.0,
            readable: true,
        }
    }
}

impl Texture {
    /// Looks up a named sprite subregion (or falls back to numeric index if `sub` is an integer).
    pub fn sprite_region(&self, sub: &str) -> Option<&SpriteSubRegion> {
        self.sprites
            .iter()
            .find(|s| s.name == sub)
            .or_else(|| sub.parse::<usize>().ok().and_then(|i| self.sprites.get(i)))
    }

    /// Returns the custom physics shapes (in source pixels relative to the sprite rect's bottom-left)
    /// and the pixel rect `[x, y, w, h]` for either a named subregion or the whole texture.
    pub fn sprite_physics_shapes(&self, sub: Option<&str>) -> (&[Vec<[f32; 2]>], [f32; 4]) {
        let src_w = if self.source_width > 0 { self.source_width } else { self.width }.max(1) as f32;
        let src_h = if self.source_height > 0 { self.source_height } else { self.height }.max(1) as f32;
        if let Some(reg) = sub.and_then(|s| self.sprite_region(s)) {
            (&reg.physics_shape, reg.rect)
        } else {
            (&self.sprite_physics_shape, [0.0, 0.0, src_w, src_h])
        }
    }
    /// A render texture of `width` x `height` (filter and wrap as in [`TextureImportSettings`]).
    pub fn render_texture(name: &str, width: i32, height: i32, filter_mode: i32, wrap_mode: i32) -> Texture {
        let (w, h) = (width.clamp(1, 8192), height.clamp(1, 8192));
        Texture {
            name: name.to_owned(),
            width: w,
            height: h,
            source_width: w,
            source_height: h,
            mipmaps: false,
            filter_mode,
            wrap_mode,
            render_target: true,
            ..Default::default()
        }
    }

    /// A `.renderTexture` asset: `{"width", "height", "filterMode", "wrapMode"}` (defaults 256 x 256, bilinear,
    /// clamp).
    pub fn render_texture_from_json(name: &str, j: &zengine_core::Json) -> Texture {
        let int = |k: &str, d: i64| j.get(k).and_then(zengine_core::Json::as_i64).unwrap_or(d) as i32;
        Texture::render_texture(name, int("width", 256), int("height", 256), int("filterMode", 1), int("wrapMode", 1))
    }

    /// Returns true if this texture is a 3D volume texture (`Texture3D`).
    pub fn is_volume(&self) -> bool {
        self.is_3d || self.depth > 1
    }

    /// Bytes per voxel for uncompressed 3D texture formats (`Rgba8` = 4, `R8` = 1, `Rgba16Float` = 8).
    pub fn bytes_per_texel(&self) -> usize {
        match self.format {
            TextureFormat::R8 => 1,
            TextureFormat::Rgba16Float => 8,
            _ => 4,
        }
    }

    /// Raw volume voxel bytes (`rgba` for `Rgba8`, `mips[0]` for `R8` / `Rgba16Float`).
    pub fn volume_bytes(&self) -> &[u8] {
        match self.format {
            TextureFormat::Rgba8 => &self.rgba,
            _ => self.mips.first().map_or(&[], Vec::as_slice),
        }
    }

    /// Creates a 3D volume texture (`Texture3D`) from raw voxel bytes (Z-major: `((z * height + y) * width + x)`).
    #[allow(clippy::too_many_arguments)]
    pub fn volume_3d(
        name: &str,
        width: i32,
        height: i32,
        depth: i32,
        format: TextureFormat,
        srgb: bool,
        filter_mode: i32,
        wrap_mode: i32,
        data: Vec<u8>,
    ) -> Texture {
        let (w, h, d) = (width.clamp(1, 2048), height.clamp(1, 2048), depth.clamp(1, 2048));
        let fmt = match format {
            TextureFormat::R8 | TextureFormat::Rgba16Float => format,
            _ => TextureFormat::Rgba8,
        };
        let bpp = match fmt {
            TextureFormat::R8 => 1usize,
            TextureFormat::Rgba16Float => 8,
            _ => 4,
        };
        let need = (w as usize).saturating_mul(h as usize).saturating_mul(d as usize).saturating_mul(bpp);
        let mut payload = data;
        if payload.len() < need {
            payload.resize(need, 0);
        } else {
            payload.truncate(need);
        }
        let (rgba, mips) =
            if fmt == TextureFormat::Rgba8 { (payload, Vec::new()) } else { (Vec::new(), vec![payload]) };
        Texture {
            name: name.to_owned(),
            width: w,
            height: h,
            depth: d,
            is_3d: true,
            source_width: w,
            source_height: h,
            srgb: srgb && fmt == TextureFormat::Rgba8,
            mipmaps: false,
            wrap_mode: wrap_mode.clamp(0, 2),
            filter_mode: filter_mode.clamp(0, 2),
            aniso_level: 1,
            rgba,
            format: fmt,
            mips,
            ..Default::default()
        }
    }

    /// Serializes a 3D texture into compact binary `.tex3d` (`Z3DT`) bytes.
    pub fn to_tex3d_bytes(&self) -> Vec<u8> {
        let payload = self.volume_bytes();
        let mut out = Vec::with_capacity(24 + payload.len());
        out.extend_from_slice(b"Z3DT");
        out.extend_from_slice(&(self.width.max(1) as u32).to_le_bytes());
        out.extend_from_slice(&(self.height.max(1) as u32).to_le_bytes());
        out.extend_from_slice(&(self.depth.max(1) as u32).to_le_bytes());
        out.extend_from_slice(&(self.format as i32 as u32).to_le_bytes());
        let flags = (u32::from(self.srgb))
            | (((self.wrap_mode.clamp(0, 2) as u32) & 3) << 1)
            | (((self.filter_mode.clamp(0, 2) as u32) & 3) << 3);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    /// Decodes a `.tex3d` asset from either binary `Z3DT` bytes or JSON (`width`, `height`, `depth`, `format`,
    /// `data` base64 or `procedural` `"perlin"` / `"worley"` / `"curl"`).
    pub fn from_tex3d_bytes(name: &str, bytes: &[u8]) -> Option<Texture> {
        if bytes.len() >= 24 && &bytes[0..4] == b"Z3DT" {
            let ru32 = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
            let w = ru32(4) as i32;
            let h = ru32(8) as i32;
            let d = ru32(12) as i32;
            if w <= 0 || h <= 0 || d <= 0 || w > 2048 || h > 2048 || d > 2048 {
                return None;
            }
            let fmt = TextureFormat::from_i32(ru32(16) as i32);
            let flags = ru32(20);
            let srgb = (flags & 1) != 0;
            let wrap = ((flags >> 1) & 3) as i32;
            let filter = ((flags >> 3) & 3) as i32;
            return Some(Texture::volume_3d(name, w, h, d, fmt, srgb, filter, wrap, bytes[24..].to_vec()));
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let j: Json = serde_json::from_str(text).ok()?;
        let o = j.as_object()?;
        let w = o.get("width").and_then(Json::as_i64).unwrap_or(32).clamp(1, 2048) as i32;
        let h = o.get("height").and_then(Json::as_i64).unwrap_or(w as i64).clamp(1, 2048) as i32;
        let d = o.get("depth").and_then(Json::as_i64).unwrap_or(w as i64).clamp(1, 2048) as i32;
        let srgb = o.get("sRGB").and_then(Json::as_bool).unwrap_or(false);
        let filter = o.get("filterMode").and_then(Json::as_i64).unwrap_or(1) as i32;
        let wrap = o.get("wrapMode").and_then(Json::as_i64).unwrap_or(0) as i32;
        if let Some(kind) = o.get("procedural").and_then(Json::as_str) {
            let mut t = Texture::procedural_noise_3d(name, w.min(256), kind);
            t.filter_mode = filter.clamp(0, 2);
            t.wrap_mode = wrap.clamp(0, 2);
            t.srgb = srgb;
            return Some(t);
        }
        let fmt = match o.get("format").and_then(Json::as_str).unwrap_or("Rgba8") {
            "R8" | "Alpha8" => TextureFormat::R8,
            "Rgba16Float" | "RGBAHalf" => TextureFormat::Rgba16Float,
            _ => TextureFormat::Rgba8,
        };
        let data = o.get("data").and_then(Json::as_str).map(zengine_core::base64::decode).unwrap_or_default();
        Some(Texture::volume_3d(name, w, h, d, fmt, srgb, filter, wrap, data))
    }

    /// Generates a tileable 3D procedural volume texture (`"perlin"`, `"worley"`, `"curl"`, or combined `"noise"`).
    pub fn procedural_noise_3d(name: &str, size: i32, kind: &str) -> Texture {
        let n = size.clamp(4, 128) as usize;
        let nf = n as f32;
        let hash3 = |x: i32, y: i32, z: i32, p: i32, seed: u32| -> f32 {
            let ix = x.rem_euclid(p) as u32;
            let iy = y.rem_euclid(p) as u32;
            let iz = z.rem_euclid(p) as u32;
            let mut h = ix
                .wrapping_mul(374_761_393)
                .wrapping_add(iy.wrapping_mul(668_265_263))
                .wrapping_add(iz.wrapping_mul(2_147_483_647))
                .wrapping_add(seed.wrapping_mul(1_597_334_677));
            h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            ((h ^ (h >> 16)) & 0xFFFF) as f32 / 65535.0
        };
        let smooth_noise = |fx: f32, fy: f32, fz: f32, period: i32, seed: u32| -> f32 {
            let x0 = fx.floor() as i32;
            let y0 = fy.floor() as i32;
            let z0 = fz.floor() as i32;
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let tz = fz - z0 as f32;
            let u = tx * tx * (3.0 - 2.0 * tx);
            let v = ty * ty * (3.0 - 2.0 * ty);
            let w = tz * tz * (3.0 - 2.0 * tz);
            let c000 = hash3(x0, y0, z0, period, seed);
            let c100 = hash3(x0 + 1, y0, z0, period, seed);
            let c010 = hash3(x0, y0 + 1, z0, period, seed);
            let c110 = hash3(x0 + 1, y0 + 1, z0, period, seed);
            let c001 = hash3(x0, y0, z0 + 1, period, seed);
            let c101 = hash3(x0 + 1, y0, z0 + 1, period, seed);
            let c011 = hash3(x0, y0 + 1, z0 + 1, period, seed);
            let c111 = hash3(x0 + 1, y0 + 1, z0 + 1, period, seed);
            let x00 = c000 + (c100 - c000) * u;
            let x10 = c010 + (c110 - c010) * u;
            let x01 = c001 + (c101 - c001) * u;
            let x11 = c011 + (c111 - c011) * u;
            let y0v = x00 + (x10 - x00) * v;
            let y1v = x01 + (x11 - x01) * v;
            y0v + (y1v - y0v) * w
        };
        let fbm = |u: f32, v: f32, w: f32, seed: u32| -> f32 {
            let mut sum = 0.0f32;
            let mut amp = 0.5f32;
            let mut freq = 4i32;
            for o in 0..3u32 {
                let f = freq as f32;
                sum += amp * smooth_noise(u * f, v * f, w * f, freq, seed.wrapping_add(o * 17));
                freq *= 2;
                amp *= 0.5;
            }
            clamp(sum / 0.875, 0.0, 1.0)
        };
        let worley = |u: f32, v: f32, w: f32, cells: i32, seed: u32| -> f32 {
            let cf = cells as f32;
            let px = u * cf;
            let py = v * cf;
            let pz = w * cf;
            let cx = px.floor() as i32;
            let cy = py.floor() as i32;
            let cz = pz.floor() as i32;
            let mut min_d2 = 1e9f32;
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let gx = cx + dx;
                        let gy = cy + dy;
                        let gz = cz + dz;
                        let rx = gx as f32 + hash3(gx, gy, gz, cells, seed);
                        let ry = gy as f32 + hash3(gx, gy, gz, cells, seed + 13);
                        let rz = gz as f32 + hash3(gx, gy, gz, cells, seed + 29);
                        let d2 = (rx - px).powi(2) + (ry - py).powi(2) + (rz - pz).powi(2);
                        min_d2 = min_d2.min(d2);
                    }
                }
            }
            clamp(1.0 - min_d2.sqrt(), 0.0, 1.0)
        };
        let mut rgba = vec![0u8; n * n * n * 4];
        let curl_mode = kind.eq_ignore_ascii_case("curl");
        let worley_mode = kind.eq_ignore_ascii_case("worley");
        let eps = 1.0 / nf;
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    let (u, v, w) = ((x as f32 + 0.5) / nf, (y as f32 + 0.5) / nf, (z as f32 + 0.5) / nf);
                    let px = if curl_mode {
                        let px_dy = fbm(u, v + eps, w, 11) - fbm(u, v - eps, w, 11);
                        let px_dz = fbm(u, v, w + eps, 11) - fbm(u, v, w - eps, 11);
                        let py_dx = fbm(u + eps, v, w, 37) - fbm(u - eps, v, w, 37);
                        let py_dz = fbm(u, v, w + eps, 37) - fbm(u, v, w - eps, 37);
                        let pz_dx = fbm(u + eps, v, w, 73) - fbm(u - eps, v, w, 73);
                        let pz_dy = fbm(u, v + eps, w, 73) - fbm(u, v - eps, w, 73);
                        let v3 = Vec3::new(pz_dy - py_dz, px_dz - pz_dx, py_dx - px_dy);
                        let len = v3.length();
                        let dir = if len > 1e-5 { v3 * (1.0 / len) } else { Vec3::UP };
                        [
                            ((dir.x * 0.5 + 0.5) * 255.0).round() as u8,
                            ((dir.y * 0.5 + 0.5) * 255.0).round() as u8,
                            ((dir.z * 0.5 + 0.5) * 255.0).round() as u8,
                            255,
                        ]
                    } else if worley_mode {
                        let w0 = worley(u, v, w, 4, 5);
                        let w1 = worley(u, v, w, 8, 19);
                        let w2 = worley(u, v, w, 16, 43);
                        let d = clamp(w0 * 0.625 + w1 * 0.25 + w2 * 0.125, 0.0, 1.0);
                        [
                            (d * 255.0).round() as u8,
                            (w0 * 255.0).round() as u8,
                            (w1 * 255.0).round() as u8,
                            (w2 * 255.0).round() as u8,
                        ]
                    } else {
                        let p = fbm(u, v, w, 3);
                        let w0 = worley(u, v, w, 4, 17);
                        let w1 = worley(u, v, w, 8, 53);
                        let combined = clamp(p * 0.6 + w0 * 0.4, 0.0, 1.0);
                        [
                            (combined * 255.0).round() as u8,
                            (p * 255.0).round() as u8,
                            (w0 * 255.0).round() as u8,
                            (w1 * 255.0).round() as u8,
                        ]
                    };
                    let idx = ((z * n + y) * n + x) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&px);
                }
            }
        }
        Texture::volume_3d(name, n as i32, n as i32, n as i32, TextureFormat::Rgba8, false, 1, 0, rgba)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    pub style: Option<crate::ArtStyle>,
    /// "Standard" (physically based, metallic/roughness), "Unlit", or the GUID of a .shader asset.
    pub shader: String,
    pub color: Color,
    /// Texture asset reference, empty = none.
    pub albedo_map: String,
    /// Tangent-space normal map (+Y up), empty = none.
    pub normal_map: String,
    pub normal_scale: f32,
    pub emission: Color,
    /// Colour texture multiplied with `emission`, empty = none.
    pub emission_map: String,
    /// Dielectric reflectance scale: F0 = 0.16 * specular (0.25 -> 4%).
    pub specular: f32,
    pub metallic: f32,
    /// Perceptual roughness (0 mirror .. 1 diffuse).
    pub roughness: f32,
    /// glTF layout: G = roughness, B = metallic (linear), empty = none.
    pub metallic_roughness_map: String,
    /// R = ambient occlusion (linear), empty = none.
    pub occlusion_map: String,
    pub occlusion_strength: f32,
    pub tiling: Vec2,
    pub double_sided: bool,
    /// 0 opaque, 1 cutout (alpha test), 2 transparent (alpha blend).
    pub blend_mode: i32,
    /// Alpha threshold for cutout.
    pub cutoff: f32,
    /// Custom shaders: property values by name (number, \[x,y,z,w\] or a texture reference).
    pub shader_properties: Json,
    /// Enabled keywords of a custom shader.
    pub keywords: Vec<String>,
    /// Maps that read the second texture coordinates of the mesh ([`Mesh::uv1`]), as [`Material::UV1_ALBEDO`]
    /// and the other `UV1_*` bits; 0 = all read the first. Meshes without them read the first anyway.
    pub uv1_maps: u32,
    /// Detail albedo/normal mask (Standard shader): blended by `r * a`, modulating detail albedo and normal; empty = none.
    pub detail_mask: String,
    /// Detail colour over the albedo (Standard shader): multiplied by twice its linear value, so 0.5 grey (128)
    /// leaves the albedo as it is; empty = none.
    pub detail_albedo_map: String,
    /// Detail tangent-space normal map, applied over the normal map (seams, stitches, pores); empty = none.
    pub detail_normal_map: String,
    pub detail_normal_scale: f32,
    /// Tiling of the detail maps, on top of the coordinates they read ([`Material::UV1_DETAIL`] picks the set).
    pub detail_tiling: Vec2,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: String::new(),
            shader: "Standard".into(),
            style: None,
            color: Color::WHITE,
            albedo_map: String::new(),
            normal_map: String::new(),
            normal_scale: 1.0,
            emission: Color::BLACK,
            emission_map: String::new(),
            specular: 0.25,
            metallic: 0.0,
            roughness: 0.5,
            metallic_roughness_map: String::new(),
            occlusion_map: String::new(),
            occlusion_strength: 1.0,
            tiling: Vec2::new(1.0, 1.0),
            double_sided: false,
            blend_mode: 0,
            cutoff: 0.5,
            shader_properties: Json::Object(Map::new()),
            keywords: Vec::new(),
            uv1_maps: 0,
            detail_mask: String::new(),
            detail_albedo_map: String::new(),
            detail_normal_map: String::new(),
            detail_normal_scale: 1.0,
            detail_tiling: Vec2::new(1.0, 1.0),
        }
    }
}

fn color_json(c: Color) -> Json {
    Json::Array(vec![c.r.into(), c.g.into(), c.b.into(), c.a.into()])
}

/// JSON names of the [`Material::uv1_maps`] bits, lowest first.
const UV1_MAP_NAMES: [&str; 6] =
    ["albedoMap", "normalMap", "metallicRoughnessMap", "occlusionMap", "emissionMap", "detailMaps"];

impl Material {
    // Material uniforms use the power curve in zengine.hlsl::ToLinear.
    // glTF factors are already linear. Texture sampling has a separate sRGB
    // transfer function. Leave alpha linear and preserve HDR emission.
    const FACTOR_GAMMA: f32 = 2.2;

    pub fn from_linear_factor(rgb: [f32; 3], alpha: f32) -> Color {
        let [r, g, b] = rgb.map(|c| c.max(0.).powf(1. / Self::FACTOR_GAMMA));
        Color::rgba(r, g, b, alpha)
    }

    pub fn linear_factor(color: Color) -> [f32; 3] {
        [color.r, color.g, color.b].map(|c| c.max(0.).powf(Self::FACTOR_GAMMA))
    }

    pub const UV1_ALBEDO: u32 = 1;
    pub const UV1_NORMAL: u32 = 2;
    pub const UV1_METALLIC_ROUGHNESS: u32 = 4;
    pub const UV1_OCCLUSION: u32 = 8;
    pub const UV1_EMISSION: u32 = 16;
    /// Both detail maps ([`Material::detail_albedo_map`], [`Material::detail_normal_map`]).
    pub const UV1_DETAIL: u32 = 32;

    pub fn is_custom_shader(shader: &str) -> bool {
        shader.len() == 32 || shader.starts_with("builtin:")
    }

    /// This material drawn with `shader` instead: its settings become the shader's properties (maps and values under
    /// the names Unity's shaders give them), over which the material's own properties stay.
    pub fn with_shader(&self, shader: &str) -> Material {
        let mut p = Map::new();
        let maps = [
            ("_MainTex", &self.albedo_map),
            ("_BumpMap", &self.normal_map),
            ("_MetallicGlossMap", &self.metallic_roughness_map),
            ("_OcclusionMap", &self.occlusion_map),
            ("_EmissionMap", &self.emission_map),
            ("_DetailMask", &self.detail_mask),
            ("_DetailAlbedoMap", &self.detail_albedo_map),
            ("_DetailNormalMap", &self.detail_normal_map),
        ];
        for (name, map) in maps.into_iter().filter(|(_, map)| !map.is_empty()) {
            p.insert(name.into(), map.clone().into());
        }
        let values = [
            ("_Cutoff", if self.blend_mode == 1 { self.cutoff } else { 0.0 }),
            ("_BumpScale", self.normal_scale),
            ("_Metallic", self.metallic),
            ("_Roughness", self.roughness),
            ("_Specular", self.specular),
            ("_OcclusionStrength", self.occlusion_strength),
            ("_DetailNormalMapScale", self.detail_normal_scale),
            ("_Uv1Maps", self.uv1_maps as f32),
        ];
        for (name, value) in values {
            p.insert(name.into(), value.into());
        }
        p.insert("_Color".into(), color_json(self.color));
        p.insert("_EmissionColor".into(), color_json(self.emission));
        let st = |t: Vec2| Json::Array(vec![t.x.into(), t.y.into(), 0.0.into(), 0.0.into()]);
        p.insert("_MainTex_ST".into(), st(self.tiling));
        p.insert("_DetailAlbedoMap_ST".into(), st(self.detail_tiling));
        if let Some(own) = self.shader_properties.as_object() {
            p.extend(own.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        Material { shader: shader.to_owned(), shader_properties: Json::Object(p), ..self.clone() }
    }

    pub fn to_json(&self) -> Json {
        const BLEND: [&str; 3] = ["Opaque", "Cutout", "Transparent"];
        let mut j = Map::new();
        j.insert("format".into(), "zengine.material".into());
        j.insert("version".into(), 1.into());
        j.insert("shader".into(), self.shader.clone().into());
        j.insert("color".into(), color_json(self.color));
        j.insert("albedoMap".into(), self.albedo_map.clone().into());
        j.insert("normalMap".into(), self.normal_map.clone().into());
        j.insert("normalScale".into(), self.normal_scale.into());
        j.insert("emission".into(), color_json(self.emission));
        if !self.emission_map.is_empty() {
            j.insert("emissionMap".into(), self.emission_map.clone().into());
        }
        if let Some(style) = self.style {
            j.insert("style".into(), serde_json::json!(style));
        }
        j.insert("specular".into(), self.specular.into());
        j.insert("metallic".into(), self.metallic.into());
        j.insert("roughness".into(), self.roughness.into());
        j.insert("metallicRoughnessMap".into(), self.metallic_roughness_map.clone().into());
        j.insert("occlusionMap".into(), self.occlusion_map.clone().into());
        j.insert("occlusionStrength".into(), self.occlusion_strength.into());
        j.insert("tiling".into(), Json::Array(vec![self.tiling.x.into(), self.tiling.y.into()]));
        j.insert("doubleSided".into(), self.double_sided.into());
        j.insert("blendMode".into(), BLEND[self.blend_mode.clamp(0, 2) as usize].into());
        j.insert("cutoff".into(), self.cutoff.into());
        if self.shader_properties.as_object().is_some_and(|o| !o.is_empty()) {
            j.insert("properties".into(), self.shader_properties.clone());
        }
        if !self.keywords.is_empty() {
            j.insert("keywords".into(), self.keywords.clone().into());
        }
        if self.uv1_maps != 0 {
            let names = UV1_MAP_NAMES.iter().enumerate().filter(|(i, _)| self.uv1_maps & (1 << i) != 0);
            j.insert("uv1Maps".into(), names.map(|(_, n)| Json::from(*n)).collect());
        }
        if !self.detail_albedo_map.is_empty() || !self.detail_normal_map.is_empty() || !self.detail_mask.is_empty() {
            if !self.detail_mask.is_empty() {
                j.insert("detailMask".into(), self.detail_mask.clone().into());
            }
            j.insert("detailAlbedoMap".into(), self.detail_albedo_map.clone().into());
            j.insert("detailNormalMap".into(), self.detail_normal_map.clone().into());
            j.insert("detailNormalScale".into(), self.detail_normal_scale.into());
            j.insert(
                "detailTiling".into(),
                Json::Array(vec![self.detail_tiling.x.into(), self.detail_tiling.y.into()]),
            );
        }
        Json::Object(j)
    }

    pub fn from_json(j: &Json, name: &str) -> Material {
        let mut m = Material { name: name.to_owned(), ..Default::default() };
        let Some(o) = j.as_object() else { return m };
        let f = |k: &str, d: f32| o.get(k).and_then(Json::as_f64).map_or(d, |v| v as f32);
        let s = |k: &str| o.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
        let col = |k: &str, d: Color| match o.get(k).and_then(Json::as_array) {
            Some(a) if a.len() >= 3 => {
                let n = |v: &Json| v.as_f64().unwrap_or(0.0) as f32;
                Color::rgba(n(&a[0]), n(&a[1]), n(&a[2]), a.get(3).map_or(1.0, n))
            }
            _ => d,
        };
        m.shader = o.get("shader").and_then(Json::as_str).unwrap_or("Standard").to_owned();
        m.style = o.get("style").and_then(|v| serde_json::from_value(v.clone()).ok()).filter(crate::ArtStyle::valid);
        m.color = col("color", m.color);
        m.emission = col("emission", m.emission);
        m.emission_map = s("emissionMap");
        m.albedo_map = s("albedoMap");
        m.normal_map = s("normalMap");
        m.normal_scale = f("normalScale", 1.0);
        m.specular = f("specular", m.specular);
        m.metallic = clamp(f("metallic", 0.0), 0.0, 1.0);
        m.roughness = clamp(f("roughness", 0.5), 0.0, 1.0);
        m.metallic_roughness_map = s("metallicRoughnessMap");
        m.occlusion_map = s("occlusionMap");
        m.occlusion_strength = clamp(f("occlusionStrength", 1.0), 0.0, 1.0);
        let vec2 = |k: &str, d: Vec2| match o.get(k).and_then(Json::as_array).filter(|t| t.len() >= 2) {
            Some(t) => Vec2::new(t[0].as_f64().unwrap_or(0.0) as f32, t[1].as_f64().unwrap_or(0.0) as f32),
            None => d,
        };
        m.tiling = vec2("tiling", m.tiling);
        m.detail_mask = s("detailMask");
        m.detail_albedo_map = s("detailAlbedoMap");
        m.detail_normal_map = s("detailNormalMap");
        m.detail_normal_scale = f("detailNormalScale", 1.0);
        m.detail_tiling = vec2("detailTiling", m.detail_tiling);
        m.double_sided = o.get("doubleSided").and_then(Json::as_bool).unwrap_or(false);
        m.blend_mode = match o.get("blendMode").and_then(Json::as_str).unwrap_or("Opaque") {
            "Cutout" => 1,
            "Transparent" => 2,
            _ => 0,
        };
        m.cutoff = f("cutoff", 0.5);
        if let Some(p) = o.get("properties").filter(|p| p.is_object()) {
            m.shader_properties = p.clone();
        }
        if let Some(k) = o.get("keywords").and_then(Json::as_array) {
            m.keywords = k.iter().filter_map(Json::as_str).map(str::to_owned).collect();
        }
        for n in o.get("uv1Maps").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str) {
            if let Some(i) = UV1_MAP_NAMES.iter().position(|x| *x == n) {
                m.uv1_maps |= 1 << i;
            }
        }
        m
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AssetType {
    #[default]
    Unknown,
    Folder,
    Scene,
    Prefab,
    Mesh,
    Texture,
    Material,
    Script,
    Shader,
    Audio,
    Text,
    Animation,
    Controller,
    Font,
    Model,
    AssemblyDefinition,
    AudioMixer,
    InputActions,
    /// Imported by a C# ScriptedImporter.
    Custom,
    ComputeShader,
    Timeline,
    Tile,
    TilePalette,
    /// .uxml
    VisualTreeAsset,
    /// .uss
    StyleSheet,
    /// .asset: data of a C# ScriptableObject class (`{"scriptType": "<class>", "fields": {...}}`).
    ScriptableObject,
    /// .renderTexture: a texture cameras draw into (see [`Texture::render_texture_from_json`]).
    RenderTexture,
    /// .lighting: the baked lighting of a scene (zengine-gi `LightingData`).
    LightingData,
    /// .vfx: a visual effect graph (GPU particles; zengine-render `vfx`).
    VisualEffect,
    /// .rpipeline: a customizable render pipeline asset (zengine-render `pipeline`).
    RenderPipeline,
}

impl AssetType {
    pub fn name(self) -> &'static str {
        use AssetType::*;
        match self {
            Folder => "Folder",
            Scene => "Scene",
            Prefab => "Prefab",
            Mesh => "Mesh",
            Texture => "Texture",
            Material => "Material",
            Script => "Script",
            Shader => "Shader",
            ComputeShader => "Compute Shader",
            Timeline => "Timeline",
            Tile => "Tile",
            TilePalette => "Tile Palette",
            VisualTreeAsset => "UXML Document",
            StyleSheet => "Style Sheet",
            ScriptableObject => "ScriptableObject",
            RenderTexture => "Render Texture",
            LightingData => "Lighting Data",
            VisualEffect => "Visual Effect",
            RenderPipeline => "Render Pipeline",
            Audio => "Audio",
            Text => "Text",
            Animation => "Animation",
            Controller => "Animator Controller",
            Font => "Font",
            Model => "Model",
            AssemblyDefinition => "Assembly Definition",
            AudioMixer => "Audio Mixer",
            InputActions => "Input Actions",
            Custom => "Custom",
            Unknown => "Unknown",
        }
    }

    /// The type of a file by its extension (with the dot, any case).
    pub fn from_extension(ext: &str) -> AssetType {
        use AssetType::*;
        match ext.to_ascii_lowercase().as_str() {
            ".scene" => Scene,
            ".prefab" => Prefab,
            ".obj" => Mesh,
            ".png" | ".jpg" | ".jpeg" | ".bmp" | ".tga" | ".hdr" | ".tex3d" => Texture,
            ".mat" => Material,
            ".anim" => Animation,
            ".controller" => Controller,
            ".ttf" | ".otf" => Font,
            ".gltf" | ".glb" | ".fbx" | ".zmodel" => Model,
            ".cs" => Script,
            ".hlsl" | ".shader" | ".shadergraph" | ".shadersubgraph" => Shader,
            // .raytrace: ray tracing shaders, run as compute kernels with ray queries.
            ".compute" | ".raytrace" => ComputeShader,
            ".timeline" => Timeline,
            ".tile" => Tile,
            ".palette" => TilePalette,
            ".uxml" => VisualTreeAsset,
            ".uss" => StyleSheet,
            ".asset" => ScriptableObject,
            ".rendertexture" => RenderTexture,
            ".lighting" => LightingData,
            ".vfx" => VisualEffect,
            ".rpipeline" => RenderPipeline,
            ".wav" | ".ogg" | ".mp3" => Audio,
            ".txt" | ".json" | ".md" => Text,
            ".asmdef" | ".asmref" => AssemblyDefinition,
            ".mixer" => AudioMixer,
            ".inputactions" => InputActions,
            _ => Unknown,
        }
    }

    /// Asset files whose content is text that can mention other assets' GUIDs.
    pub fn is_textual(self) -> bool {
        use AssetType::*;
        matches!(
            self,
            Scene
                | Prefab
                | Material
                | Animation
                | Controller
                | AudioMixer
                | InputActions
                | Text
                | ScriptableObject
                | RenderPipeline
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AssetRecord {
    pub guid: Guid,
    /// Project-relative, '/' separators, e.g. "Assets/Models/ship.obj".
    pub path: String,
    pub asset_type: AssetType,
    pub is_folder: bool,
}

/// One entry of a memory snapshot (FR-DIA-02).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryItem {
    pub category: String,
    pub name: String,
    pub id: String,
    /// CPU (system memory).
    pub bytes: u64,
    /// GPU copy (estimated as the C++ engine did; 0 when the renderer has none).
    pub gpu: u64,
}

/// One asset of a package file (FR-AST-12).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PackageItem {
    /// Path inside the package.
    pub path: String,
    /// GUID kept on import.
    pub guid: String,
    pub meta: String,
    pub data: Vec<u8>,
    /// Where it is written.
    pub target: String,
    /// 0 new, 1 replaces the asset with the same GUID, 2 path taken by another asset.
    pub status: i32,
    pub selected: bool,
}

#[cfg(test)]
mod sprite_meta_tests {
    use super::*;
    use zengine_scene::components::SpriteRenderer;

    #[test]
    fn sprite_subregions_roundtrip_and_metrics() {
        let meta = SpriteMeta {
            pivot: [0.25, 0.75],
            pixels_per_unit: 64.0,
            physics_shape: vec![vec![[0.0, 0.0], [32.0, 0.0], [32.0, 16.0]]],
            sprites: vec![SpriteSubRegion {
                name: "idle_0".into(),
                rect: [64.0, 32.0, 32.0, 48.0],
                pivot: [0.5, 0.0],
                border: [4.0, 4.0, 4.0, 4.0],
                pixels_per_unit: 32.0,
                physics_shape: vec![],
            }],
        };
        let mut importer = Map::new();
        meta.apply_to_importer_json(&mut importer);
        let parsed = SpriteMeta::from_importer_json(&Json::Object(importer));
        assert_eq!(parsed.pivot, [0.25, 0.75]);
        assert_eq!(parsed.pixels_per_unit, 64.0);
        assert_eq!(parsed.sprites.len(), 1);
        assert_eq!(parsed.sprites[0].name, "idle_0");
        assert_eq!(parsed.sprites[0].rect, [64.0, 32.0, 32.0, 48.0]);
        assert_eq!(parsed.sprites[0].border, [4.0, 4.0, 4.0, 4.0]);

        let tex = Texture {
            width: 128,
            height: 128,
            source_width: 128,
            source_height: 128,
            sprite_pivot: parsed.pivot,
            sprite_pixels_per_unit: parsed.pixels_per_unit,
            sprites: parsed.sprites.clone(),
            ..Default::default()
        };
        let sr = SpriteRenderer { sprite: "guid123#idle_0".into(), ..Default::default() };
        let m = resolve_sprite_metrics(Some(&tex), &sr);
        assert!((m.natural_size[0] - 1.0).abs() < 1e-4 && (m.natural_size[1] - 1.5).abs() < 1e-4, "{m:?}");
        assert!((m.uv[0] - 0.5).abs() < 1e-4 && (m.uv[2] - 0.75).abs() < 1e-4, "{:?}", m.uv);
        assert!((m.pivot[0] - 0.5).abs() < 1e-4 && m.pivot[1].abs() < 1e-4);
        assert_eq!(m.border, [4.0, 4.0, 4.0, 4.0]);
    }
}
