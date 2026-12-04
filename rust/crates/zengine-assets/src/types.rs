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
    pub bounds: Aabb,
    /// Empty for rigid meshes.
    pub skin: Vec<SkinWeight>,
    /// Inverse bind matrices, one per joint of the skin.
    pub bind_poses: Vec<Mat4>,
    /// Second texture coordinates (glTF `TEXCOORD_1`), one per vertex; empty = none (maps set to read them read
    /// `uv`). Skinned meshes carry them to the GPU ([`Material::uv1_maps`]).
    pub uv1: Vec<Vec2>,
    /// Morph targets: position and normal deltas added to the rest pose before skinning, by the weights of the
    /// renderer that draws the mesh (`SkinnedMeshRenderer::blend_shape_weights`).
    pub blend_shapes: Vec<BlendShape>,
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
    pub fn is_skinned(&self) -> bool {
        !self.skin.is_empty()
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
        let mut list = Vec::new();
        list.extend(deformers);
        let auto_normals = !self.indices.is_empty() && list.iter().any(|d| !d.is_rest() && !d.moves_normals());
        if !auto_normals {
            for d in list {
                normals_moved |= d.moves_normals();
                d.offsets(|v, position, normal| {
                    if let Some(o) = out.get_mut(v) {
                        o.position += position;
                        o.normal += normal;
                    }
                });
            }
        } else {
            let pre_pos: Vec<Vec3> = out.iter().map(|v| v.position).collect();
            let mut moved = vec![false; out.len()];
            let mut explicit = vec![false; out.len()];
            for d in list {
                let has_normals = d.moves_normals();
                normals_moved |= has_normals;
                d.offsets(|v, position, normal| {
                    if let Some(o) = out.get_mut(v) {
                        o.position += position;
                        o.normal += normal;
                        if has_normals {
                            if normal != Vec3::ZERO {
                                explicit[v] = true;
                            }
                        } else if position != Vec3::ZERO {
                            moved[v] = true;
                        }
                    }
                });
            }
            if moved.iter().any(|&m| m) {
                let n = out.len();
                let mut rest_n = vec![Vec3::ZERO; n];
                let mut def_n = vec![Vec3::ZERO; n];
                let mut touched = vec![false; n];
                for t in self.indices.as_chunks::<3>().0 {
                    let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
                    if a >= n || b >= n || c >= n || !(moved[a] || moved[b] || moved[c]) {
                        continue;
                    }
                    let rn = (pre_pos[b] - pre_pos[a]).cross(pre_pos[c] - pre_pos[a]);
                    let dn = (out[b].position - out[a].position).cross(out[c].position - out[a].position);
                    for i in [a, b, c] {
                        rest_n[i] += rn;
                        def_n[i] += dn;
                        touched[i] = true;
                    }
                }
                for v in 0..n {
                    if touched[v] && !explicit[v] && rest_n[v] != Vec3::ZERO && def_n[v] != Vec3::ZERO {
                        out[v].normal = rotate_normal(out[v].normal, rest_n[v].normalize(), def_n[v].normalize());
                        normals_moved = true;
                    }
                }
            }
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    pub width: i32,
    pub height: i32,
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
    /// A render texture: no pixels here, cameras draw into its GPU target of `width` x `height`.
    pub render_target: bool,
    /// Sprites: the normal map lit by 2D lights (the secondary texture `_NormalMap` of the .meta importer, a
    /// texture reference; empty without one).
    pub normal_map: String,
    /// See [`TextureImportSettings::streaming_mipmaps`].
    pub streaming_mipmaps: bool,
    pub streaming_priority: i32,
}

impl Default for Texture {
    fn default() -> Self {
        Self {
            name: String::new(),
            width: 0,
            height: 0,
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
            render_target: false,
            normal_map: String::new(),
            streaming_mipmaps: false,
            streaming_priority: 0,
        }
    }
}

impl Texture {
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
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
    /// Legacy Blinn-Phong exponent; roughness is derived from it for old materials.
    pub shininess: f32,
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
            color: Color::WHITE,
            albedo_map: String::new(),
            normal_map: String::new(),
            normal_scale: 1.0,
            emission: Color::BLACK,
            emission_map: String::new(),
            specular: 0.25,
            shininess: 32.0,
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
    pub const UV1_ALBEDO: u32 = 1;
    pub const UV1_NORMAL: u32 = 2;
    pub const UV1_METALLIC_ROUGHNESS: u32 = 4;
    pub const UV1_OCCLUSION: u32 = 8;
    pub const UV1_EMISSION: u32 = 16;
    /// Both detail maps ([`Material::detail_albedo_map`], [`Material::detail_normal_map`]).
    pub const UV1_DETAIL: u32 = 32;

    pub fn is_custom_shader(shader: &str) -> bool {
        shader.len() == 32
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
        j.insert("specular".into(), self.specular.into());
        j.insert("shininess".into(), self.shininess.into());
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
        m.color = col("color", m.color);
        m.emission = col("emission", m.emission);
        m.emission_map = s("emissionMap");
        m.albedo_map = s("albedoMap");
        m.normal_map = s("normalMap");
        m.normal_scale = f("normalScale", 1.0);
        m.specular = f("specular", m.specular);
        m.shininess = f("shininess", m.shininess);
        m.metallic = clamp(f("metallic", 0.0), 0.0, 1.0);
        // Materials saved before physically based shading only have a Blinn-Phong exponent:
        // alpha = sqrt(2 / (n + 2)), perceptual roughness = sqrt(alpha).
        m.roughness = if o.contains_key("roughness") {
            clamp(f("roughness", 0.5), 0.0, 1.0)
        } else {
            clamp((2.0 / (m.shininess.max(0.0) + 2.0)).sqrt().sqrt(), 0.0, 1.0)
        };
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
            ".png" | ".jpg" | ".jpeg" | ".bmp" | ".tga" => Texture,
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
            Scene | Prefab | Material | Animation | Controller | AudioMixer | InputActions | Text | ScriptableObject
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
