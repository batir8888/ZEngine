//! Multi-part `.zmodel` source document: parts, modifier stacks, materials, embedded textures,
//! skeleton, and optional declarative recipe.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};
use zengine_assets::Mesh;
use zengine_core::base64;
use zengine_math::{Mat4, Quat, Vec2, Vec3};

use crate::bmesh::{BMesh, EdgeId, FaceId, LoopData, MorphTarget, VertId};
use crate::ops::Axis;
use crate::recipe::Recipe;
use crate::{ModelError, Result};

pub const ZMODEL_FORMAT_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    #[default]
    Main,
    Highpoly,
    Lowpoly,
    Cage,
    Cutter,
    Lod(u8),
}

/// Non-destructive modifier stack entries (evaluated in Stage 2 `modifiers.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Modifier {
    Multires {
        #[serde(flatten)]
        stack: crate::multires::Stack,
    },
    Mirror {
        #[serde(default = "default_axis_x")]
        axis: Axis,
        #[serde(default = "default_true")]
        clip: bool,
        #[serde(default = "default_merge_dist")]
        merge_dist: f32,
    },
    Subdivision {
        #[serde(default = "default_subdiv_levels")]
        levels: u32,
        #[serde(default = "default_true")]
        use_creases: bool,
    },
    Solidify {
        thickness: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default = "default_true")]
        fill_rim: bool,
    },
    Bevel {
        width: f32,
        #[serde(default = "default_two_u32")]
        segments: u32,
        #[serde(default = "default_half")]
        profile: f32,
        #[serde(default = "default_angle_30")]
        angle_deg: f32,
        #[serde(default)]
        edge_tag: Option<String>,
    },
    Array {
        count: u32,
        #[serde(default)]
        offset: [f32; 3],
        #[serde(default)]
        rotate_deg: [f32; 3],
        #[serde(default)]
        pivot: [f32; 3],
        #[serde(default)]
        merge_dist: f32,
    },
    Decimate {
        /// Target triangle ratio in `(0, 1]` or explicit `target_tris`.
        #[serde(default = "default_half")]
        ratio: f32,
        #[serde(default)]
        target_tris: Option<usize>,
        #[serde(default = "default_true")]
        preserve_boundaries: bool,
        #[serde(default = "default_true")]
        preserve_uv_seams: bool,
    },
    WeightedNormals {
        #[serde(default = "default_angle_60")]
        auto_smooth_deg: f32,
    },
}

fn default_axis_x() -> Axis {
    Axis::X
}
fn default_true() -> bool {
    true
}
fn default_merge_dist() -> f32 {
    1e-4
}
fn default_subdiv_levels() -> u32 {
    2
}
fn default_two_u32() -> u32 {
    2
}
fn default_half() -> f32 {
    0.5
}
fn default_angle_30() -> f32 {
    30.0
}
fn default_angle_60() -> f32 {
    60.0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask,
    Blend,
}
fn cutoff() -> f32 {
    0.5
}
fn full() -> f32 {
    1.
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModelMaterial {
    #[serde(default)]
    pub alpha_mode: AlphaMode,
    #[serde(default = "cutoff")]
    pub alpha_cutoff: f32,
    #[serde(default = "full")]
    pub normal_scale: f32,
    #[serde(default = "full")]
    pub occlusion_strength: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<zengine_assets::ArtStyle>,
    pub name: String,
    #[serde(default = "default_white4")]
    pub base_color: [f32; 4],
    #[serde(default)]
    pub metallic: f32,
    #[serde(default = "default_roughness")]
    pub roughness: f32,
    #[serde(default)]
    pub emissive: [f32; 3],
    #[serde(default)]
    pub double_sided: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub albedo_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive_texture: Option<TextureSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<crate::material_stack::MaterialStack>,
}

impl Default for ModelMaterial {
    fn default() -> Self {
        Self {
            name: "Default".to_owned(),
            style: None,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            normal_scale: 1.,
            occlusion_strength: 1.,
            base_color: default_white4(),
            metallic: 0.0,
            roughness: default_roughness(),
            emissive: [0.0; 3],
            double_sided: false,
            albedo_texture: None,
            normal_texture: None,
            metallic_roughness_texture: None,
            occlusion_texture: None,
            height_texture: None,
            emissive_texture: None,
            layers: None,
        }
    }
}

fn default_white4() -> [f32; 4] {
    [0.8, 0.8, 0.8, 1.0]
}
fn default_roughness() -> f32 {
    0.5
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum TextureSlot {
    Embedded(usize),
    Path(String),
}

#[derive(Clone, Debug)]
pub struct EmbeddedTexture {
    pub name: String,
    pub mime: String,
    pub png_bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SkeletonBone {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    pub head: [f32; 3],
    pub tail: [f32; 3],
    #[serde(default)]
    pub roll_deg: f32,
    /// Optional explicit inverse bind matrix (row-major 4x4, ZEngine convention); computed from `head` if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_bind_matrix: Option<[f32; 16]>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Skeleton {
    #[serde(default)]
    pub bones: Vec<SkeletonBone>,
}

impl Skeleton {
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn find_bone(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    /// Computes inverse bind matrices for all bones (ZEngine row-vector `v * M`).
    pub fn bind_poses(&self) -> Vec<Mat4> {
        self.bones
            .iter()
            .map(|b| {
                if let Some(m) = b.inverse_bind_matrix {
                    Mat4 {
                        m: [
                            [m[0], m[1], m[2], m[3]],
                            [m[4], m[5], m[6], m[7]],
                            [m[8], m[9], m[10], m[11]],
                            [m[12], m[13], m[14], m[15]],
                        ],
                    }
                } else {
                    // Rest pose bone at `head` with identity rotation: inverse bind translates by `-head`.
                    let mut m = Mat4::IDENTITY;
                    m.m[3][0] = -b.head[0];
                    m.m[3][1] = -b.head[1];
                    m.m[3][2] = -b.head[2];
                    m
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ModelPart {
    pub name: String,
    pub parent: Option<String>,
    pub position: Vec3,
    pub rotation_deg: Vec3,
    pub scale: Vec3,
    pub visible: bool,
    pub role: PartRole,
    pub mesh: BMesh,
    pub modifiers: Vec<Modifier>,
}

impl ModelPart {
    pub fn new(name: impl Into<String>, mesh: BMesh) -> Self {
        Self {
            name: name.into(),
            parent: None,
            position: Vec3::ZERO,
            rotation_deg: Vec3::ZERO,
            scale: Vec3::ONE,
            visible: true,
            role: PartRole::Main,
            mesh,
            modifiers: Vec::new(),
        }
    }

    pub fn rotation_quat(&self) -> Quat {
        Quat::euler(self.rotation_deg)
    }
}

/// Authoring data for generators that can be edited in a later operation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Designs {
    #[serde(skip_serializing_if = "crate::assembly::Assembly::is_empty")]
    pub assembly: crate::assembly::Assembly,
    pub stacks: BTreeMap<String, crate::hardware::Stack>,
    pub sketches: BTreeMap<String, crate::sketch::Sketch>,
    pub dynamics: zengine_anim::dynamics::Setup,
    pub grooms: BTreeMap<String, crate::groom::Groom>,
    pub anatomy: BTreeMap<String, crate::anatomy::Base>,
    pub atlases: BTreeSet<String>,
    pub lod_heights: BTreeMap<String, Vec<f32>>,
    pub patterns: BTreeMap<String, crate::garment::Pattern>,
    pub trims: BTreeMap<String, crate::trim::Trim>,
    pub impostors: BTreeMap<String, crate::impostor::ImpostorMeta>,
}
impl Designs {
    fn is_empty(&self) -> bool {
        self.assembly.is_empty()
            && self.stacks.is_empty()
            && self.sketches.is_empty()
            && self.dynamics.is_empty()
            && self.anatomy.is_empty()
            && self.grooms.is_empty()
            && self.lod_heights.is_empty()
            && self.atlases.is_empty()
            && self.patterns.is_empty()
            && self.trims.is_empty()
            && self.impostors.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct ModelDocument {
    pub history: crate::history::History,
    pub version: u32,
    pub name: String,
    pub auto_smooth_deg: f32,
    pub parts: Vec<ModelPart>,
    pub materials: Vec<ModelMaterial>,
    pub textures: Vec<EmbeddedTexture>,
    pub skeleton: Skeleton,
    pub motion: crate::motion::Library,
    pub curves: Vec<crate::curve::Curve>,
    pub designs: Designs,
    pub recipe: Option<Recipe>,
}

impl Default for ModelDocument {
    fn default() -> Self {
        Self {
            version: ZMODEL_FORMAT_VERSION,
            history: Default::default(),
            name: "Model".to_owned(),
            auto_smooth_deg: 60.0,
            parts: Vec::new(),
            materials: vec![ModelMaterial::default()],
            textures: Vec::new(),
            skeleton: Skeleton::default(),
            motion: Default::default(),
            curves: Vec::new(),
            designs: Default::default(),
            recipe: None,
        }
    }
}

impl ModelDocument {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    pub fn part(&self, name: &str) -> Option<&ModelPart> {
        self.parts.iter().find(|p| p.name == name)
    }

    pub fn part_mut(&mut self, name: &str) -> Option<&mut ModelPart> {
        self.parts.iter_mut().find(|p| p.name == name)
    }

    /// Same hierarchy as exported GLB nodes. Bound traversal even for malformed cyclic input.
    pub(crate) fn world_transform(&self, part: &ModelPart) -> (Mat4, f32) {
        let mut current = Some(part);
        let mut world = Mat4::IDENTITY;
        let mut orientation = 1.0;
        for _ in 0..self.parts.len() {
            let Some(p) = current else {
                break;
            };
            world = world * Mat4::trs(p.position, p.rotation_quat(), p.scale);
            let det = p.scale.x * p.scale.y * p.scale.z;
            orientation *= if det == 0.0 { 0.0 } else { det.signum() };
            current = p
                .parent
                .as_deref()
                .and_then(|name| self.part(name))
                .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly));
        }
        (world, orientation)
    }

    pub(crate) fn world_mesh(&self, part: &ModelPart, evaluated: bool) -> BMesh {
        let mesh = if evaluated { self.evaluate_part_mesh(part) } else { part.mesh.clone() };
        self.mesh_in_model_space(part, mesh)
    }

    pub fn mesh_in_model_space(&self, part: &ModelPart, mut mesh: BMesh) -> BMesh {
        let (world, orientation) = self.world_transform(part);
        if world != Mat4::IDENTITY {
            for id in mesh.vert_ids().collect::<Vec<_>>() {
                let v = mesh.vert_mut(id).unwrap();
                v.pos = world.transform_point(v.pos);
            }
            for target in &mut mesh.morphs {
                for d in target.deltas.values_mut() {
                    *d = world.transform_dir(*d);
                }
            }
            if orientation < 0.0 {
                for f in mesh.face_ids().collect::<Vec<_>>() {
                    mesh.flip_face(f);
                }
            }
        }
        mesh
    }

    pub fn part_or_default(&self, name: Option<&str>) -> Result<&ModelPart> {
        match name {
            Some(n) => self.part(n).ok_or_else(|| ModelError::not_found(format!("part '{n}' not found"))),
            None => self.parts.first().ok_or_else(|| ModelError::not_found("model has no parts")),
        }
    }

    pub fn part_or_default_mut(&mut self, name: Option<&str>) -> Result<&mut ModelPart> {
        match name {
            Some(n) => self.part_mut(n).ok_or_else(|| ModelError::not_found(format!("part '{n}' not found"))),
            None => self.parts.first_mut().ok_or_else(|| ModelError::not_found("model has no parts")),
        }
    }

    /// Evaluates a part's mesh through its non-destructive modifier stack.
    pub fn evaluate_part_mesh(&self, part: &ModelPart) -> BMesh {
        if part.modifiers.is_empty() {
            return part.mesh.clone();
        }
        crate::modifiers::evaluate_modifiers(&part.mesh, &part.modifiers).unwrap_or_else(|_| part.mesh.clone())
    }

    /// Produces evaluated triangulated render meshes for all visible exportable parts (`Main` and `Lowpoly`).
    pub fn to_evaluated_render_parts(&self) -> Vec<(String, Vec<(u16, Mesh)>)> {
        let bind_poses = self.skeleton.bind_poses();
        let mut out = Vec::new();
        for part in &self.parts {
            if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
                continue;
            }
            let eval = self.evaluate_part_mesh(part);
            let meshes = eval.to_render_meshes(&part.name, self.auto_smooth_deg, &bind_poses);
            if !meshes.is_empty() {
                out.push((part.name.clone(), meshes));
            }
        }
        out
    }

    pub fn save_file(&self, path: &Path) -> Result<()> {
        let json = self.to_json_string()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| ModelError::io(e.to_string()))?;
        }
        std::fs::write(path, json).map_err(|e| ModelError::io(e.to_string()))
    }

    pub fn load_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| ModelError::io(format!("{}: {e}", path.display())))?;
        Self::from_json_str(&text)
    }

    pub fn to_json_string(&self) -> Result<String> {
        let wire = WireDocument::from_doc(self)?;
        serde_json::to_string_pretty(&wire)
            .map(|mut s| {
                s.push('\n');
                s
            })
            .map_err(|e| ModelError::io(e.to_string()))
    }

    pub fn from_json_str(s: &str) -> Result<Self> {
        let wire: WireDocument =
            serde_json::from_str(s).map_err(|e| ModelError::invalid(format!("invalid .zmodel JSON: {e}")))?;
        wire.into_doc()
    }
}

// ------------------------------------------------------------------ compact JSON wire format

#[derive(Serialize, Deserialize)]
struct WireDocument {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    brush_masks: Vec<String>,
    #[serde(default, skip_serializing_if = "crate::history::History::is_empty")]
    history: crate::history::History,
    version: u32,
    name: String,
    #[serde(default = "default_angle_60")]
    auto_smooth_deg: f32,
    parts: Vec<WirePart>,
    #[serde(default)]
    materials: Vec<ModelMaterial>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    textures: Vec<WireTexture>,
    #[serde(default)]
    skeleton: Skeleton,
    #[serde(default, skip_serializing_if = "crate::motion::Library::is_empty")]
    motion: crate::motion::Library,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    curves: Vec<crate::curve::Curve>,
    #[serde(default, skip_serializing_if = "Designs::is_empty")]
    designs: Designs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recipe: Option<Recipe>,
}

#[derive(Serialize, Deserialize)]
struct WireTexture {
    name: String,
    mime: String,
    data_base64: String,
}

#[derive(Serialize, Deserialize)]
struct WirePart {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    #[serde(default)]
    position: [f32; 3],
    #[serde(default)]
    rotation_deg: [f32; 3],
    #[serde(default = "default_one3")]
    scale: [f32; 3],
    #[serde(default = "default_true")]
    visible: bool,
    #[serde(default)]
    role: PartRole,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    modifiers: Vec<Modifier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mesh: Option<WireMesh>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mesh_deflate_base64: Option<String>,
}

fn default_one3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

#[derive(Serialize, Deserialize)]
struct WireMesh {
    verts: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    weights: BTreeMap<u32, Vec<(u16, f32)>>,
    faces: Vec<WireFace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    edge_flags: Vec<WireEdgeFlag>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    face_tags: BTreeMap<String, Vec<u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    edge_tags: BTreeMap<String, Vec<[u32; 2]>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    vert_tags: BTreeMap<String, Vec<u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    morphs: Vec<WireMorph>,
}

#[derive(Serialize, Deserialize)]
struct WireFace {
    v: Vec<u32>,
    /// Imported shading in triangle order, or in quad order with the original 0-2 diagonal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    normals: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    uv: Vec<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    uv1: Vec<[f32; 2]>,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    mat: u16,
    #[serde(default = "default_true")]
    smooth: bool,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

#[derive(Serialize, Deserialize)]
struct WireEdgeFlag {
    v: [u32; 2],
    #[serde(default)]
    crease: f32,
    #[serde(default)]
    sharp: bool,
    #[serde(default)]
    seam: bool,
}

#[derive(Serialize, Deserialize)]
struct WireMorph {
    name: String,
    #[serde(default)]
    default_weight: f32,
    deltas: Vec<(u32, [f32; 3])>,
}

impl WireMesh {
    fn from_bmesh(src: &BMesh) -> Self {
        let mut compacted = src.clone();
        compacted.compact();

        let mut verts = Vec::with_capacity(compacted.vert_count());
        let mut weights = BTreeMap::new();
        for vid in compacted.vert_ids() {
            let v = compacted.vert(vid).unwrap();
            verts.push([v.pos.x, v.pos.y, v.pos.z]);
            if !v.weights.is_empty() {
                weights.insert(vid.0, v.weights.clone());
            }
        }

        let mut faces = Vec::with_capacity(compacted.face_count());
        for fid in compacted.face_ids() {
            let f = compacted.face(fid).unwrap();
            let has_uv = f.loops.iter().any(|l| l.uv != Vec2::default());
            let has_uv1 = f.loops.iter().any(|l| l.uv1 != Vec2::default());
            faces.push(WireFace {
                v: f.verts.iter().map(|id| id.0).collect(),
                normals: compacted.imported_normals(fid).unwrap_or_default().iter().map(|n| [n.x, n.y, n.z]).collect(),
                uv: if has_uv { f.loops.iter().map(|l| [l.uv.x, l.uv.y]).collect() } else { Vec::new() },
                uv1: if has_uv1 { f.loops.iter().map(|l| [l.uv1.x, l.uv1.y]).collect() } else { Vec::new() },
                mat: f.material,
                smooth: f.smooth,
            });
        }

        let mut edge_flags = Vec::new();
        for eid in compacted.edge_ids() {
            let e = compacted.edge(eid).unwrap();
            if e.crease != 0.0 || e.sharp || e.seam {
                edge_flags.push(WireEdgeFlag {
                    v: [e.verts[0].0, e.verts[1].0],
                    crease: e.crease,
                    sharp: e.sharp,
                    seam: e.seam,
                });
            }
        }

        let face_tags =
            compacted.face_tags.iter().map(|(k, s)| (k.clone(), s.iter().map(|id| id.0).collect())).collect();
        let vert_tags =
            compacted.vert_tags.iter().map(|(k, s)| (k.clone(), s.iter().map(|id| id.0).collect())).collect();
        let edge_tags = compacted
            .edge_tags
            .iter()
            .map(|(k, s)| {
                let pairs =
                    s.iter().filter_map(|&eid| compacted.edge(eid).map(|e| [e.verts[0].0, e.verts[1].0])).collect();
                (k.clone(), pairs)
            })
            .collect();

        let morphs = compacted
            .morphs
            .iter()
            .map(|m| WireMorph {
                name: m.name.clone(),
                default_weight: m.default_weight,
                deltas: m.deltas.iter().map(|(id, d)| (id.0, [d.x, d.y, d.z])).collect(),
            })
            .collect();

        Self { verts, weights, faces, edge_flags, face_tags, edge_tags, vert_tags, morphs }
    }

    fn into_bmesh(self) -> Result<BMesh> {
        let mut m = BMesh::new();
        for (i, p) in self.verts.iter().enumerate() {
            let w = self.weights.get(&(i as u32)).cloned().unwrap_or_default();
            m.add_vert_with_weights(Vec3::new(p[0], p[1], p[2]), w);
        }
        let mut normals = Vec::new();
        for wf in self.faces {
            let vs: Vec<VertId> = wf.v.iter().map(|&id| VertId(id)).collect();
            if !wf.normals.is_empty() {
                if wf.normals.len() != vs.len() || wf.normals.len() > 4 {
                    return Err(ModelError::invalid("invalid imported face normal count"));
                }
                let mut frame = [Vec3::ZERO; 4];
                for (n, [x, y, z]) in frame.iter_mut().zip(wf.normals) {
                    *n = Vec3::new(x, y, z);
                }
                normals.push(frame);
            }
            let ls: Vec<LoopData> = (0..vs.len())
                .map(|i| LoopData {
                    uv: wf.uv.get(i).map_or(Vec2::default(), |u| Vec2::new(u[0], u[1])),
                    uv1: wf.uv1.get(i).map_or(Vec2::default(), |u| Vec2::new(u[0], u[1])),
                })
                .collect();
            m.add_face(&vs, Some(&ls), wf.mat, wf.smooth)?;
        }
        for ef in self.edge_flags {
            let eid = m.ensure_edge(VertId(ef.v[0]), VertId(ef.v[1]));
            if let Some(e) = m.edge_mut(eid) {
                e.crease = ef.crease;
                e.sharp = ef.sharp;
                e.seam = ef.seam;
            }
        }
        for (k, ids) in self.face_tags {
            let fs: Vec<FaceId> = ids.into_iter().map(FaceId).collect();
            m.tag_faces(&k, &fs);
        }
        for (k, ids) in self.vert_tags {
            let vs: Vec<VertId> = ids.into_iter().map(VertId).collect();
            m.tag_verts(&k, &vs);
        }
        for (k, pairs) in self.edge_tags {
            let es: Vec<EdgeId> =
                pairs.into_iter().filter_map(|p| m.edge_between(VertId(p[0]), VertId(p[1]))).collect();
            m.tag_edges(&k, &es);
        }
        for wm in self.morphs {
            let deltas = wm.deltas.into_iter().map(|(id, d)| (VertId(id), Vec3::new(d[0], d[1], d[2]))).collect();
            m.morphs.push(MorphTarget { name: wm.name, default_weight: wm.default_weight, deltas });
        }
        if !normals.is_empty() {
            m.set_imported_normals(normals)?;
        }
        Ok(m)
    }
}

impl WireDocument {
    fn from_doc(doc: &ModelDocument) -> Result<Self> {
        let mut parts = Vec::with_capacity(doc.parts.len());
        for p in &doc.parts {
            crate::multires::validate_part(p)?;
            let wm = WireMesh::from_bmesh(&p.mesh);
            let (mesh, mesh_deflate_base64) = if wm.verts.len() > 8192 {
                let raw = serde_json::to_vec(&wm).map_err(|e| ModelError::io(e.to_string()))?;
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
                enc.write_all(&raw).map_err(|e| ModelError::io(e.to_string()))?;
                let compressed = enc.finish().map_err(|e| ModelError::io(e.to_string()))?;
                (None, Some(base64::encode(&compressed)))
            } else {
                (Some(wm), None)
            };
            parts.push(WirePart {
                name: p.name.clone(),
                parent: p.parent.clone(),
                position: [p.position.x, p.position.y, p.position.z],
                rotation_deg: [p.rotation_deg.x, p.rotation_deg.y, p.rotation_deg.z],
                scale: [p.scale.x, p.scale.y, p.scale.z],
                visible: p.visible,
                role: p.role,
                modifiers: p.modifiers.clone(),
                mesh,
                mesh_deflate_base64,
            });
        }
        let textures = doc
            .textures
            .iter()
            .map(|t| WireTexture {
                name: t.name.clone(),
                mime: t.mime.clone(),
                data_base64: base64::encode(&t.png_bytes),
            })
            .collect();
        let mut recipe = doc.recipe.clone();
        let mut history = doc.history.clone();
        let brush_masks = crate::brush::pool::pack(&mut recipe, &mut history)?;
        Ok(Self {
            version: doc.version,
            brush_masks,
            history,
            name: doc.name.clone(),
            auto_smooth_deg: doc.auto_smooth_deg,
            parts,
            materials: doc.materials.clone(),
            textures,
            skeleton: doc.skeleton.clone(),
            motion: doc.motion.clone(),
            curves: doc.curves.clone(),
            designs: doc.designs.clone(),
            recipe,
        })
    }

    fn into_doc(mut self) -> Result<ModelDocument> {
        self.history.validate()?;
        crate::brush::pool::unpack(&mut self.recipe, &mut self.history, &self.brush_masks)?;
        let mut parts = Vec::with_capacity(self.parts.len());
        for wp in self.parts {
            let wm = if let Some(m) = wp.mesh {
                m
            } else if let Some(b64) = wp.mesh_deflate_base64 {
                let compressed = base64::decode(&b64);
                let mut dec = DeflateDecoder::new(&compressed[..]);
                let mut raw = Vec::new();
                dec.read_to_end(&mut raw)
                    .map_err(|e| ModelError::invalid(format!("corrupt deflate mesh blob: {e}")))?;
                serde_json::from_slice(&raw).map_err(|e| ModelError::invalid(format!("corrupt mesh json: {e}")))?
            } else {
                WireMesh {
                    verts: Vec::new(),
                    weights: BTreeMap::new(),
                    faces: Vec::new(),
                    edge_flags: Vec::new(),
                    face_tags: BTreeMap::new(),
                    edge_tags: BTreeMap::new(),
                    vert_tags: BTreeMap::new(),
                    morphs: Vec::new(),
                }
            };
            parts.push(ModelPart {
                name: wp.name,
                parent: wp.parent,
                position: Vec3::new(wp.position[0], wp.position[1], wp.position[2]),
                rotation_deg: Vec3::new(wp.rotation_deg[0], wp.rotation_deg[1], wp.rotation_deg[2]),
                scale: Vec3::new(wp.scale[0], wp.scale[1], wp.scale[2]),
                visible: wp.visible,
                role: wp.role,
                mesh: wm.into_bmesh()?,
                modifiers: wp.modifiers,
            });
        }
        let textures = self
            .textures
            .into_iter()
            .map(|t| {
                let bytes = base64::decode(&t.data_base64);
                EmbeddedTexture { name: t.name, mime: t.mime, png_bytes: bytes }
            })
            .collect();
        let materials = if self.materials.is_empty() { vec![ModelMaterial::default()] } else { self.materials };
        for part in &parts {
            crate::multires::validate_part(part)?;
        }
        // Dedup check not needed; return document.
        let _ = BTreeSet::<String>::new();
        Ok(ModelDocument {
            history: self.history,
            version: self.version,
            name: self.name,
            auto_smooth_deg: self.auto_smooth_deg,
            parts,
            materials,
            textures,
            skeleton: self.skeleton,
            motion: self.motion,
            curves: self.curves,
            designs: self.designs,
            recipe: self.recipe,
        })
    }
}
