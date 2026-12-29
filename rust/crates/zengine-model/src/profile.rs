//! Offline character budget. Count submitted split vertices and stream
//! bytes, not editable cage vertices. Measure CPU skinning separately from
//! draw submissions and do not infer GPU timings from triangle counts.
use crate::{ModelDocument, ModelError, PartRole, Result, document::TextureSlot};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use zengine_assets::Mesh;
use zengine_math::{Mat4, Vec3};

type Capture = fn(&ModelDocument, &Profile, &Level, &[Duplicate]) -> Result<GpuCapture>;
static CAPTURE: std::sync::OnceLock<Capture> = std::sync::OnceLock::new();

pub fn register_capture(capture: Capture) {
    let _ = CAPTURE.set(capture);
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GpuCapture {
    pub device: String,
    pub passes: BTreeMap<String, usize>,
    pub pass_triangles: BTreeMap<String, usize>,
    pub median_pass_ms: BTreeMap<String, f64>,
    pub batched_draw_calls: i32,
    pub local_mb_before: Option<f64>,
    pub local_mb_after: Option<f64>,
    pub uploaded_texture_slots: Vec<usize>,
    pub duplicate_uploads: Vec<Vec<usize>>,
}
fn yes() -> bool {
    true
}
fn samples() -> usize {
    7
}
fn shadows() -> usize {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub gpu: bool,
    #[serde(default = "samples")]
    pub samples: usize,
    #[serde(default = "shadows")]
    pub shadow_views: usize,
    #[serde(default = "yes")]
    pub depth: bool,
    #[serde(default)]
    pub motion_vectors: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Level {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<GpuCapture>,
    pub level: usize,
    pub parts: Vec<String>,
    pub vertices: usize,
    pub skinned_vertices: usize,
    pub indices: usize,
    pub draws: BTreeMap<String, usize>,
    pub geometry_bytes: u64,
    pub morph_bytes: u64,
    pub texture_bytes: u64,
    pub resident_bytes: u64,
    pub cpu_skin_ns: u64,
    pub textures: Vec<usize>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Duplicate {
    pub slots: Vec<usize>,
    pub bytes_per_copy: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub levels: Vec<Level>,
    pub duplicate_textures: Vec<Duplicate>,
    pub shared_texture_bytes: u64,
    pub unresolved_textures: Vec<String>,
}
fn mip_bytes(mut w: u32, mut h: u32) -> u64 {
    let mut total = 0;
    loop {
        total += w as u64 * h as u64 * 4;
        if w == 1 && h == 1 {
            break;
        }
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    total
}

fn skin(meshes: &[Mesh], palette: &[Mat4], out: &mut [(Vec3, Vec3)]) {
    let mut idx = 0;
    for m in meshes {
        for (v, w) in m.vertices.iter().zip(&m.skin) {
            let (mut p, mut n) = (Vec3::ZERO, Vec3::ZERO);
            for k in 0..4 {
                if w.weights[k] <= 0. {
                    continue;
                }
                let matrix = palette[w.joints[k] as usize];
                p += matrix.transform_point(v.position) * w.weights[k];
                n += matrix.transform_dir(v.normal) * w.weights[k];
            }
            out[idx] = (p, n.normalize());
            idx += 1;
        }
    }
}

impl Profile {
    pub fn measure(&self, doc: &ModelDocument) -> Result<Report> {
        if !(1..=64).contains(&self.samples) || self.shadow_views > 32 {
            return Err(ModelError::invalid("use 1..64 skin samples and up to 32 shadow views"));
        }
        let mut report = Report::default();
        let base = doc
            .parts
            .iter()
            .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
            .collect::<Vec<_>>();
        let count = base.iter().filter_map(|p| doc.designs.lod_heights.get(&p.name)).map(Vec::len).max().unwrap_or(1);
        let mut maps = BTreeMap::<usize, u64>::new();
        let mut unresolved = BTreeSet::new();
        let mut identical = BTreeMap::<(u32, u32, u64), Vec<usize>>::new();
        let bind = doc.skeleton.bind_poses();
        let palette = doc
            .skeleton
            .bones
            .iter()
            .zip(&bind)
            .map(|(b, m)| *m * Mat4::trs(crate::surface_tools::v(b.head), zengine_math::Quat::IDENTITY, Vec3::ONE))
            .collect::<Vec<_>>();
        for index in 0..count {
            let mut level = Level { level: index, ..Default::default() };
            let mut primitives = 0;
            let mut meshes = Vec::new();
            let mut slots = BTreeSet::new();
            for p in &base {
                let i = doc.designs.lod_heights.get(&p.name).map_or(0, |h| index.min(h.len().saturating_sub(1)));
                let name = if i == 0 { p.name.clone() } else { format!("{}_LOD{i}", p.name) };
                let part = doc.part_or_default(Some(&name))?;
                let src = doc.evaluate_part_mesh(part);
                level.parts.push(name);
                let mut part_count = 0;
                let mut morph_count = 0;
                for (slot, mesh) in src.to_render_meshes(&p.name, doc.auto_smooth_deg, &bind) {
                    slots.insert(slot);
                    primitives += 1;
                    let vertices = mesh.vertices.len();
                    level.vertices += vertices;
                    level.indices += mesh.indices.len();
                    part_count += vertices;
                    morph_count = morph_count.max(mesh.blend_shapes.len());
                    let extra = if mesh.is_skinned() {
                        28
                    } else if !mesh.uv1.is_empty() {
                        8
                    } else {
                        0
                    };
                    level.geometry_bytes += (vertices * (32 + extra) + mesh.indices.len() * 4) as u64;
                    if mesh.is_skinned() {
                        if mesh
                            .skin
                            .iter()
                            .any(|s| (0..4).any(|k| s.weights[k] > 0. && s.joints[k] as usize >= palette.len()))
                        {
                            return Err(ModelError::topology("out of range joint in skin"));
                        }
                        level.skinned_vertices += vertices;
                        meshes.push(mesh);
                    }
                }
                // Desktop dense GPU morph input, base and output streams.
                if morph_count > 0 {
                    let streams =
                        if morph_count <= 64 && morph_count * part_count <= 1_000_000 { morph_count + 2 } else { 1 };
                    level.morph_bytes += (32 * part_count * streams) as u64;
                }
            }
            let mut visible = BTreeSet::new();
            for slot in slots {
                let m = doc.materials.get(slot as usize).ok_or_else(|| ModelError::invalid("invalid material slot"))?;
                for texture in [
                    &m.albedo_texture,
                    &m.normal_texture,
                    &m.metallic_roughness_texture,
                    &m.occlusion_texture,
                    &m.emissive_texture,
                ]
                .into_iter()
                .flatten()
                {
                    match texture {
                        TextureSlot::Embedded(i) => {
                            visible.insert(*i);
                        }
                        TextureSlot::Path(p) => {
                            unresolved.insert(p.clone());
                        }
                    }
                }
            }
            for i in visible {
                let bytes = if let Some(&size) = maps.get(&i) {
                    size
                } else {
                    use std::hash::{Hash, Hasher};
                    let tex = doc.textures.get(i).ok_or_else(|| ModelError::invalid("missing embedded profile map"))?;
                    let img =
                        image::load_from_memory(&tex.png_bytes).map_err(|e| ModelError::io(e.to_string()))?.to_rgba8();
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    img.as_raw().hash(&mut hasher);
                    identical.entry((img.width(), img.height(), hasher.finish())).or_default().push(i);
                    let size = mip_bytes(img.width(), img.height());
                    maps.insert(i, size);
                    size
                };
                level.textures.push(i);
                level.texture_bytes += bytes;
            }
            level.resident_bytes = level.geometry_bytes + level.morph_bytes + level.texture_bytes;
            level.draws = BTreeMap::from([
                ("color".into(), primitives),
                ("depth".into(), primitives * usize::from(self.depth)),
                ("shadow".into(), primitives * self.shadow_views),
                ("motion_vectors".into(), primitives * usize::from(self.motion_vectors)),
            ]);
            if !meshes.is_empty() {
                let mut out = vec![(Vec3::ZERO, Vec3::ZERO); level.skinned_vertices];
                skin(&meshes, &palette, &mut out);
                let mut times = Vec::new();
                for _ in 0..self.samples {
                    let start = Instant::now();
                    skin(std::hint::black_box(&meshes), std::hint::black_box(&palette), &mut out);
                    std::hint::black_box(&out);
                    times.push(start.elapsed().as_nanos() as u64);
                }
                times.sort_unstable();
                level.cpu_skin_ns = times[self.samples / 2];
            }
            report.levels.push(level);
        }
        report.shared_texture_bytes = maps.values().sum();
        report.unresolved_textures = unresolved.into_iter().collect();
        report.duplicate_textures = identical
            .into_values()
            .filter(|ids| ids.len() > 1)
            .map(|slots| Duplicate { bytes_per_copy: maps[&slots[0]], slots })
            .collect();
        if self.gpu {
            let capture =
                CAPTURE.get().ok_or_else(|| ModelError::invalid("GPU profiling requires zengine-model-gpu"))?;
            for level in &mut report.levels {
                level.capture = Some(capture(doc, self, level, &report.duplicate_textures)?);
            }
        }
        Ok(report)
    }
}
