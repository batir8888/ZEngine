//! M-67: Advanced UV operations — vertex pinning, seam stitching, strip straightening,
//! pinned Laplacian relaxation, texel-density equalization, island packing, and
//! PBR texture transfer across UV changes with missed-pixel coverage reporting.

use std::collections::{HashMap, HashSet, VecDeque};

use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use zengine_math::Vec2;

use crate::bmesh::{BMesh, FaceId, VertId, triangulate_polygon_indices};
use crate::bmesh_bvh::TriBvh;
use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UvOpKind {
    /// Stitches split UV coordinates of shared 3D vertices within `max_uv_dist`.
    Stitch {
        #[serde(default = "default_stitch_dist")]
        max_uv_dist: f32,
    },
    /// Straightens quad UV islands by snapping nearly horizontal/vertical UV edges to grid lines.
    Straighten {
        #[serde(default = "default_strength")]
        strength: f32,
    },
    /// Laplacian UV relaxation while keeping `pinned_verts` fixed.
    Relax {
        #[serde(default = "default_iters")]
        iterations: u32,
        #[serde(default = "default_strength")]
        strength: f32,
        #[serde(default)]
        pinned_verts: Vec<u32>,
    },
    /// Equalizes UV island scale to match a uniform texel density.
    EqualizeDensity {
        #[serde(default = "default_tpm")]
        target_texels_per_meter: f32,
        #[serde(default = "default_tex_size")]
        texture_size: u32,
    },
    /// Packs UV islands into `[0, 1]^2` without overlap using shelf packing.
    PackIslands {
        #[serde(default = "default_padding")]
        padding: f32,
    },
    /// Transfers existing PBR textures from `source_part` (old UVs) to `part` (new UVs) via 3D BVH lookup.
    TransferTextures {
        source_part: String,
        #[serde(default)]
        material: usize,
        #[serde(default = "default_res")]
        resolution: u32,
    },
}

fn default_stitch_dist() -> f32 {
    0.05
}
fn default_strength() -> f32 {
    0.5
}
fn default_iters() -> u32 {
    8
}
fn default_tpm() -> f32 {
    512.0
}
fn default_tex_size() -> u32 {
    1024
}
fn default_padding() -> f32 {
    0.01
}
fn default_res() -> u32 {
    256
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UvOpStep {
    pub part: String,
    #[serde(flatten)]
    pub kind: UvOpKind,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UvOpReport {
    pub islands: usize,
    pub modified_loops: usize,
    pub transferred_maps: usize,
    pub missed_pixels: usize,
    pub coverage_pct: f32,
}

fn collect_uv_islands(mesh: &BMesh) -> Vec<Vec<FaceId>> {
    let mut visited = HashSet::new();
    let mut islands = Vec::new();
    for start in mesh.face_ids() {
        if !visited.insert(start) {
            continue;
        }
        let mut comp = Vec::new();
        let mut q = VecDeque::new();
        q.push_back(start);
        while let Some(f) = q.pop_front() {
            comp.push(f);
            for nb in mesh.face_neighbors(f) {
                // Only merge across non-seam edges.
                let shared_seam = mesh
                    .face_edges(f)
                    .iter()
                    .any(|&e| mesh.edge_faces(e).contains(&nb) && mesh.edge(e).is_some_and(|edge| edge.seam));
                if !shared_seam && visited.insert(nb) {
                    q.push_back(nb);
                }
            }
        }
        islands.push(comp);
    }
    islands
}

fn uv_area_of_face(mesh: &BMesh, fid: FaceId) -> f32 {
    let Some(face) = mesh.face(fid) else { return 0.0 };
    if face.loops.len() < 3 {
        return 0.0;
    }
    let mut area = 0.0f32;
    let p0 = face.loops[0].uv;
    for i in 1..(face.loops.len() - 1) {
        let a = face.loops[i].uv - p0;
        let b = face.loops[i + 1].uv - p0;
        area += 0.5 * (a.x * b.y - a.y * b.x);
    }
    area.abs()
}

fn bary_2d(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> Option<[f32; 3]> {
    let v0 = Vec2::new(b.x - a.x, b.y - a.y);
    let v1 = Vec2::new(c.x - a.x, c.y - a.y);
    let v2 = Vec2::new(p.x - a.x, p.y - a.y);
    let denom = v0.x * v1.y - v1.x * v0.y;
    if denom.abs() < 1e-10 {
        return None;
    }
    let inv = 1.0 / denom;
    let v = (v2.x * v1.y - v1.x * v2.y) * inv;
    let w = (v0.x * v2.y - v2.x * v0.y) * inv;
    let u = 1.0 - v - w;
    if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 { Some([u, v, w]) } else { None }
}

fn sample_rgba_bilinear(img: &RgbaImage, uv: Vec2) -> Rgba<u8> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Rgba([0, 0, 0, 255]);
    }
    let u = uv.x.rem_euclid(1.0);
    let v = (1.0 - uv.y.rem_euclid(1.0)).clamp(0.0, 0.999999);
    let px = ((u * w as f32) as u32).min(w - 1);
    let py = ((v * h as f32) as u32).min(h - 1);
    *img.get_pixel(px, py)
}

fn transfer_single_map(dst_mesh: &BMesh, src_bvh: &TriBvh, src_img: &RgbaImage, res: u32) -> (RgbaImage, usize, usize) {
    let mut out = ImageBuffer::from_pixel(res, res, Rgba([0, 0, 0, 0]));
    let mut covered = 0usize;
    let mut missed = 0usize;

    // Precompute source face UVs for quick lookup on BVH hit.
    for f in dst_mesh.face_ids() {
        let Some(face) = dst_mesh.face(f) else { continue };
        if face.verts.len() < 3 {
            continue;
        }
        let fnrm = dst_mesh.face_normal(f);
        for [i0, i1, i2] in triangulate_polygon_indices(dst_mesh, &face.verts, fnrm) {
            let (v0, v1, v2) = (face.verts[i0], face.verts[i1], face.verts[i2]);
            let (Some(p0), Some(p1), Some(p2)) = (dst_mesh.vert(v0), dst_mesh.vert(v1), dst_mesh.vert(v2)) else {
                continue;
            };
            let uv0 = face.loops.get(i0).map_or(Vec2::default(), |l| l.uv);
            let uv1 = face.loops.get(i1).map_or(Vec2::default(), |l| l.uv);
            let uv2 = face.loops.get(i2).map_or(Vec2::default(), |l| l.uv);

            let min_x = (uv0.x.min(uv1.x).min(uv2.x) * res as f32).floor().max(0.0) as u32;
            let max_x = (uv0.x.max(uv1.x).max(uv2.x) * res as f32).ceil().min((res - 1) as f32) as u32;
            let min_y = ((1.0 - uv0.y.max(uv1.y).max(uv2.y)) * res as f32).floor().max(0.0) as u32;
            let max_y = ((1.0 - uv0.y.min(uv1.y).min(uv2.y)) * res as f32).ceil().min((res - 1) as f32) as u32;

            for py in min_y..=max_y {
                let tv = 1.0 - (py as f32 + 0.5) / res as f32;
                for px in min_x..=max_x {
                    let tu = (px as f32 + 0.5) / res as f32;
                    let Some([b0, b1, b2]) = bary_2d(Vec2::new(tu, tv), uv0, uv1, uv2) else { continue };
                    let pos3d = p0.pos * b0 + p1.pos * b1 + p2.pos * b2;
                    if let Some(hit) = src_bvh.closest_point(pos3d) {
                        out.put_pixel(px, py, sample_rgba_bilinear(src_img, hit.uv));
                        covered += 1;
                    } else {
                        missed += 1;
                    }
                }
            }
        }
    }

    (out, covered, missed)
}

/// Applies an extended UV operation (`M-67`) to `step.part` in `doc`.
pub fn apply_uv_op(doc: &mut ModelDocument, step: &UvOpStep) -> Result<UvOpReport> {
    let part_idx = doc
        .parts
        .iter()
        .position(|p| p.name == step.part)
        .ok_or_else(|| ModelError::not_found(format!("part '{}' not found", step.part)))?;

    match &step.kind {
        UvOpKind::Stitch { max_uv_dist } => {
            let mesh = &mut doc.parts[part_idx].mesh;
            let max_d = max_uv_dist.max(1e-5);
            let mut per_vert: HashMap<VertId, Vec<(FaceId, usize, Vec2)>> = HashMap::new();
            for f in mesh.face_ids() {
                if let Some(face) = mesh.face(f) {
                    for (li, &v) in face.verts.iter().enumerate() {
                        if let Some(l) = face.loops.get(li) {
                            per_vert.entry(v).or_default().push((f, li, l.uv));
                        }
                    }
                }
            }
            let mut modified = 0usize;
            for entries in per_vert.values() {
                if entries.len() < 2 {
                    continue;
                }
                let mut sum = Vec2::default();
                for &(_, _, uv) in entries {
                    sum = sum + uv;
                }
                let avg = Vec2::new(sum.x / entries.len() as f32, sum.y / entries.len() as f32);
                let all_close = entries.iter().all(|&(_, _, uv)| {
                    let dx = uv.x - avg.x;
                    let dy = uv.y - avg.y;
                    (dx * dx + dy * dy).sqrt() <= max_d
                });
                if all_close {
                    for &(f, li, _) in entries {
                        if let Some(face) = mesh.face_mut(f)
                            && let Some(l) = face.loops.get_mut(li)
                        {
                            l.uv = avg;
                            modified += 1;
                        }
                    }
                }
            }
            Ok(UvOpReport { islands: collect_uv_islands(mesh).len(), modified_loops: modified, ..Default::default() })
        }
        UvOpKind::Straighten { strength } => {
            let mesh = &mut doc.parts[part_idx].mesh;
            let s = strength.clamp(0.0, 1.0);
            let mut modified = 0usize;
            let fids: Vec<_> = mesh.face_ids().collect();
            for f in fids {
                if let Some(face) = mesh.face_mut(f)
                    && face.loops.len() == 4
                {
                    let u_avg0 = 0.5 * (face.loops[0].uv.x + face.loops[3].uv.x);
                    let u_avg1 = 0.5 * (face.loops[1].uv.x + face.loops[2].uv.x);
                    let v_avg0 = 0.5 * (face.loops[0].uv.y + face.loops[1].uv.y);
                    let v_avg1 = 0.5 * (face.loops[2].uv.y + face.loops[3].uv.y);
                    let targets = [
                        Vec2::new(u_avg0, v_avg0),
                        Vec2::new(u_avg1, v_avg0),
                        Vec2::new(u_avg1, v_avg1),
                        Vec2::new(u_avg0, v_avg1),
                    ];
                    for (l, t) in face.loops.iter_mut().zip(targets) {
                        l.uv = Vec2::new(l.uv.x + (t.x - l.uv.x) * s, l.uv.y + (t.y - l.uv.y) * s);
                        modified += 1;
                    }
                }
            }
            Ok(UvOpReport { islands: collect_uv_islands(mesh).len(), modified_loops: modified, ..Default::default() })
        }
        UvOpKind::Relax { iterations, strength, pinned_verts } => {
            let mesh = &mut doc.parts[part_idx].mesh;
            let pinned: HashSet<u32> = pinned_verts.iter().copied().collect();
            let s = strength.clamp(0.0, 1.0);
            let mut modified = 0usize;
            for _ in 0..(*iterations).clamp(1, 64) {
                // Average UV per vertex across its incident loops, then relax toward neighbor averages.
                let mut vert_uv: HashMap<VertId, Vec2> = HashMap::new();
                let mut vert_cnt: HashMap<VertId, usize> = HashMap::new();
                for f in mesh.face_ids() {
                    if let Some(face) = mesh.face(f) {
                        for (li, &v) in face.verts.iter().enumerate() {
                            if let Some(l) = face.loops.get(li) {
                                *vert_uv.entry(v).or_default() = *vert_uv.get(&v).unwrap_or(&Vec2::default()) + l.uv;
                                *vert_cnt.entry(v).or_insert(0) += 1;
                            }
                        }
                    }
                }
                for (v, uv) in vert_uv.iter_mut() {
                    let c = vert_cnt[v].max(1) as f32;
                    *uv = Vec2::new(uv.x / c, uv.y / c);
                }
                let mut target_uv: HashMap<VertId, Vec2> = HashMap::new();
                for (&v, &uv) in &vert_uv {
                    if pinned.contains(&v.0) {
                        target_uv.insert(v, uv);
                        continue;
                    }
                    let nbs = mesh.vert_neighbors(v);
                    if nbs.is_empty() {
                        target_uv.insert(v, uv);
                        continue;
                    }
                    let mut sum = Vec2::default();
                    let mut cnt = 0usize;
                    for nb in nbs {
                        if let Some(&nuv) = vert_uv.get(&nb) {
                            sum = sum + nuv;
                            cnt += 1;
                        }
                    }
                    if cnt > 0 {
                        let avg = Vec2::new(sum.x / cnt as f32, sum.y / cnt as f32);
                        target_uv.insert(v, Vec2::new(uv.x + (avg.x - uv.x) * s, uv.y + (avg.y - uv.y) * s));
                    }
                }
                let fids: Vec<_> = mesh.face_ids().collect();
                for f in fids {
                    if let Some(face) = mesh.face_mut(f) {
                        let verts = face.verts.clone();
                        for (li, v) in verts.into_iter().enumerate() {
                            if !pinned.contains(&v.0)
                                && let Some(&nuv) = target_uv.get(&v)
                                && let Some(l) = face.loops.get_mut(li)
                            {
                                l.uv = nuv;
                                modified += 1;
                            }
                        }
                    }
                }
            }
            Ok(UvOpReport { islands: collect_uv_islands(mesh).len(), modified_loops: modified, ..Default::default() })
        }
        UvOpKind::EqualizeDensity { target_texels_per_meter, texture_size } => {
            let mesh = &mut doc.parts[part_idx].mesh;
            let islands = collect_uv_islands(mesh);
            let target_uv_per_m = target_texels_per_meter.max(1.0) / (*texture_size).max(16) as f32;
            let mut modified = 0usize;
            for island in &islands {
                let mut area_3d = 0.0f32;
                let mut area_uv = 0.0f32;
                let mut uv_min = Vec2::new(f32::INFINITY, f32::INFINITY);
                for &f in island {
                    area_3d += mesh.face_area(f);
                    area_uv += uv_area_of_face(mesh, f);
                    if let Some(face) = mesh.face(f) {
                        for l in &face.loops {
                            uv_min.x = uv_min.x.min(l.uv.x);
                            uv_min.y = uv_min.y.min(l.uv.y);
                        }
                    }
                }
                if area_3d <= 1e-8 || area_uv <= 1e-8 {
                    continue;
                }
                let cur_uv_per_m = (area_uv / area_3d).sqrt();
                let scale = (target_uv_per_m / cur_uv_per_m).clamp(0.05, 20.0);
                for &f in island {
                    if let Some(face) = mesh.face_mut(f) {
                        for l in &mut face.loops {
                            l.uv = Vec2::new(
                                uv_min.x + (l.uv.x - uv_min.x) * scale,
                                uv_min.y + (l.uv.y - uv_min.y) * scale,
                            );
                            modified += 1;
                        }
                    }
                }
            }
            Ok(UvOpReport { islands: islands.len(), modified_loops: modified, ..Default::default() })
        }
        UvOpKind::PackIslands { padding } => {
            let mesh = &mut doc.parts[part_idx].mesh;
            let islands = collect_uv_islands(mesh);
            if islands.is_empty() {
                return Ok(UvOpReport::default());
            }
            let pad = padding.clamp(0.0, 0.05);
            let mut bboxes: Vec<(usize, Vec2, Vec2)> = Vec::with_capacity(islands.len());
            for (idx, island) in islands.iter().enumerate() {
                let mut mn = Vec2::new(f32::INFINITY, f32::INFINITY);
                let mut mx = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
                for &f in island {
                    if let Some(face) = mesh.face(f) {
                        for l in &face.loops {
                            mn.x = mn.x.min(l.uv.x);
                            mn.y = mn.y.min(l.uv.y);
                            mx.x = mx.x.max(l.uv.x);
                            mx.y = mx.y.max(l.uv.y);
                        }
                    }
                }
                bboxes.push((idx, mn, mx));
            }
            bboxes.sort_by(|a, b| (b.2.y - b.1.y).total_cmp(&(a.2.y - a.1.y)));

            let total_w: f32 = bboxes.iter().map(|(_, mn, mx)| (mx.x - mn.x).max(1e-4) + pad).sum();
            let target_row_w = total_w.sqrt().max(1.0);
            let mut cursor_x = pad;
            let mut cursor_y = pad;
            let mut row_h = 0.0f32;
            let mut placements: Vec<(usize, Vec2, Vec2)> = Vec::with_capacity(bboxes.len());
            let mut max_extent = 1.0f32;

            for (idx, mn, mx) in bboxes {
                let w = (mx.x - mn.x).max(1e-4);
                let h = (mx.y - mn.y).max(1e-4);
                if cursor_x + w + pad > target_row_w && cursor_x > pad {
                    cursor_x = pad;
                    cursor_y += row_h + pad;
                    row_h = 0.0;
                }
                placements.push((idx, mn, Vec2::new(cursor_x, cursor_y)));
                cursor_x += w + pad;
                row_h = row_h.max(h);
                max_extent = max_extent.max(cursor_x).max(cursor_y + row_h + pad);
            }

            let inv = 1.0 / max_extent.max(1e-4);
            let mut modified = 0usize;
            for (idx, mn, dst) in placements {
                for &f in &islands[idx] {
                    if let Some(face) = mesh.face_mut(f) {
                        for l in &mut face.loops {
                            l.uv = Vec2::new((dst.x + (l.uv.x - mn.x)) * inv, (dst.y + (l.uv.y - mn.y)) * inv);
                            modified += 1;
                        }
                    }
                }
            }
            Ok(UvOpReport { islands: islands.len(), modified_loops: modified, ..Default::default() })
        }
        UvOpKind::TransferTextures { source_part, material, resolution } => {
            let src_part = doc
                .part(source_part)
                .ok_or_else(|| ModelError::not_found(format!("source part '{source_part}' not found")))?;
            let src_mesh = doc.evaluate_part_mesh(src_part);
            let dst_mesh = doc.evaluate_part_mesh(&doc.parts[part_idx]);
            let src_bvh = TriBvh::build(&src_mesh);
            let mat = doc
                .materials
                .get(*material)
                .ok_or_else(|| ModelError::not_found(format!("material {material} not found")))?
                .clone();

            let res = (*resolution).clamp(16, 2048);
            let mut transferred = 0usize;
            let mut total_covered = 0usize;
            let mut total_missed = 0usize;

            let slots = [
                ("albedo", mat.albedo_texture.clone()),
                ("normal", mat.normal_texture.clone()),
                ("metallic_roughness", mat.metallic_roughness_texture.clone()),
                ("occlusion", mat.occlusion_texture.clone()),
                ("height", mat.height_texture.clone()),
                ("emissive", mat.emissive_texture.clone()),
            ];
            let mut new_indices: [Option<usize>; 6] = [None; 6];

            for (si, (label, slot)) in slots.iter().enumerate() {
                let Some(TextureSlot::Embedded(tex_idx)) = slot else { continue };
                let Some(tex) = doc.textures.get(*tex_idx) else { continue };
                let Ok(img) = image::load_from_memory(&tex.png_bytes).map(|i| i.to_rgba8()) else { continue };
                let (baked, cov, miss) = transfer_single_map(&dst_mesh, &src_bvh, &img, res);
                let new_idx = doc.textures.len();
                doc.textures.push(EmbeddedTexture {
                    name: format!("{}_{label}_transferred", step.part),
                    mime: "image/png".into(),
                    png_bytes: encode_rgba_png(&baked)?,
                });
                new_indices[si] = Some(new_idx);
                transferred += 1;
                total_covered += cov;
                total_missed += miss;
            }

            if let Some(m) = doc.materials.get_mut(*material) {
                if let Some(i) = new_indices[0] {
                    m.albedo_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[1] {
                    m.normal_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[2] {
                    m.metallic_roughness_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[3] {
                    m.occlusion_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[4] {
                    m.height_texture = Some(TextureSlot::Embedded(i));
                }
                if let Some(i) = new_indices[5] {
                    m.emissive_texture = Some(TextureSlot::Embedded(i));
                }
            }

            let denom = (total_covered + total_missed).max(1) as f32;
            Ok(UvOpReport {
                islands: collect_uv_islands(&dst_mesh).len(),
                modified_loops: 0,
                transferred_maps: transferred,
                missed_pixels: total_missed,
                coverage_pct: (total_covered as f32 / denom) * 100.0,
            })
        }
    }
}
