//! Highpoly -> Lowpoly texture map baker over `TriBvh`:
//! Normal (tangent-space MikkTSpace-compatible & object-space), Ambient Occlusion, Curvature,
//! Height/Displacement, Thickness, and Material ID, with cage raycasting, closest-surface fallback,
//! and multi-pass UV island edge dilation (padding) for clean mipmaps.

use std::path::Path;

use image::{Rgb, RgbImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use zengine_math::{PI, Vec2, Vec3};

use crate::bmesh::{BMesh, triangulate_polygon_indices};
use crate::bmesh_bvh::TriBvh;
use crate::{
    EmbeddedTexture, FaceId, ModelDocument, ModelError, Result, VertId,
    document::TextureSlot,
    pbr::{self, byte, srgb},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BakeMapKind {
    Normal,
    ObjectNormal,
    #[serde(alias = "ao")]
    AmbientOcclusion,
    #[serde(alias = "base_color")]
    Albedo,
    Roughness,
    Metallic,
    #[serde(alias = "emission")]
    Emissive,
    Curvature,
    Height,
    Thickness,
    MaterialId,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BakeOpts {
    #[serde(default = "default_size")]
    pub width: u32,
    #[serde(default = "default_size")]
    pub height: u32,
    /// Outward cage offset along lowpoly normal before casting inward rays.
    #[serde(default = "default_cage")]
    pub cage_offset: f32,
    /// Maximum ray distance from cage start inward.
    #[serde(default = "default_ray_dist")]
    pub max_ray_dist: f32,
    /// Pixel dilation passes around UV islands to prevent mipmap seam bleeding.
    #[serde(default = "default_padding")]
    pub padding_px: u32,
    /// Cosine-weighted hemisphere samples per texel for AO and Thickness.
    #[serde(default = "default_ao_samples")]
    pub ao_samples: u32,
    /// AO / Thickness occlusion ray radius.
    #[serde(default = "default_ao_radius")]
    pub ao_radius: f32,
}

impl Default for BakeOpts {
    fn default() -> Self {
        Self {
            width: default_size(),
            height: default_size(),
            cage_offset: default_cage(),
            max_ray_dist: default_ray_dist(),
            padding_px: default_padding(),
            ao_samples: default_ao_samples(),
            ao_radius: default_ao_radius(),
        }
    }
}

fn default_size() -> u32 {
    512
}
fn default_cage() -> f32 {
    0.05
}
fn default_ray_dist() -> f32 {
    0.25
}
fn default_padding() -> u32 {
    8
}
fn default_ao_samples() -> u32 {
    32
}
fn default_ao_radius() -> f32 {
    0.5
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BakeReport {
    pub width: u32,
    pub height: u32,
    pub texels_baked: usize,
    pub ray_hits: usize,
    pub fallback_hits: usize,
    pub maps: Vec<String>,
    pub missed: usize,
    pub emissive_scale: f32,
}

struct LowTri {
    face: FaceId,
    ids: [VertId; 3],
    p: [Vec3; 3],
    n: [Vec3; 3],
    t: [Vec3; 3],
    b: [Vec3; 3],
    uv: [Vec2; 3],
}

/// Bakes the requested maps from `highpoly` onto `lowpoly`'s UV layout and returns RGB images per map.
pub fn bake_maps(
    lowpoly: &BMesh,
    highpoly: &BMesh,
    maps: &[BakeMapKind],
    opts: &BakeOpts,
) -> Result<(Vec<(BakeMapKind, RgbImage)>, BakeReport)> {
    if maps.iter().any(|k| {
        matches!(k, BakeMapKind::Albedo | BakeMapKind::Metallic | BakeMapKind::Roughness | BakeMapKind::Emissive)
    }) {
        return Err(ModelError::invalid("PBR channels require bake_document with source materials"));
    }
    let source = Projection {
        bvh: TriBvh::build(highpoly),
        cage: None,
        offset: opts.cage_offset,
        distance: opts.max_ray_dist,
        faces: None,
        fallback: true,
    };
    bake(lowpoly, maps, opts, &[source], None, 1.)
}
fn bake(
    lowpoly: &BMesh,
    maps: &[BakeMapKind],
    opts: &BakeOpts,
    projections: &[Projection],
    materials: Option<&pbr::Sources<'_>>,
    emissive_scale: f32,
) -> Result<(Vec<(BakeMapKind, RgbImage)>, BakeReport)> {
    if lowpoly.face_count() == 0 || projections.is_empty() || projections.iter().any(|s| s.bvh.is_empty()) {
        return Err(ModelError::invalid("bake_maps requires non-empty lowpoly and highpoly meshes"));
    }
    if maps.is_empty() {
        return Err(ModelError::invalid("bake_maps requires at least one map kind"));
    }

    let w = opts.width.clamp(32, 4096);
    let h = opts.height.clamp(32, 4096);
    let mut missed = 0;
    let low_tris = build_lowpoly_tangent_tris(lowpoly);

    let bg_of = |k: BakeMapKind| match k {
        BakeMapKind::Normal => Rgb([128, 128, 255]),
        BakeMapKind::ObjectNormal => Rgb([128, 128, 128]),
        BakeMapKind::AmbientOcclusion | BakeMapKind::Thickness => Rgb([255, 255, 255]),
        BakeMapKind::Curvature | BakeMapKind::Height => Rgb([128, 128, 128]),
        BakeMapKind::MaterialId
        | BakeMapKind::Albedo
        | BakeMapKind::Emissive
        | BakeMapKind::Metallic
        | BakeMapKind::Roughness => Rgb([0, 0, 0]),
    };

    let mut images: Vec<(BakeMapKind, RgbImage)> =
        maps.iter().map(|&k| (k, RgbImage::from_pixel(w, h, bg_of(k)))).collect();
    let mut filled = vec![false; (w * h) as usize];
    let mut texels_baked = 0usize;
    let mut ray_hits = 0usize;
    let mut fallback_hits = 0usize;

    let need_ao = maps.contains(&BakeMapKind::AmbientOcclusion);
    let need_thick = maps.contains(&BakeMapKind::Thickness);
    let need_curv = maps.contains(&BakeMapKind::Curvature);
    let hemi_dirs =
        if need_ao || need_thick { fibonacci_hemisphere(opts.ao_samples.clamp(4, 256)) } else { Vec::new() };

    let wf = w as f32;
    let hf = h as f32;

    #[derive(Clone, Copy)]
    struct BakeTask {
        idx: usize,
        px: u32,
        py: u32,
        tri_idx: usize,
        proj_idx: usize,
        w0: f32,
        w1: f32,
    }

    enum BakeOutcome {
        Hit { ray: bool, pixels: SmallVec<[Rgb<u8>; 8]> },
        Miss,
    }

    // Rasterize lowpoly triangles into primary (unique per-texel) and rare secondary overlap tasks
    // before TBN orthogonalization and parallel BVH baking.
    let mut queued = vec![false; (w * h) as usize];
    let mut primary = Vec::new();
    let mut secondary = Vec::new();

    for (tri_idx, tr) in low_tris.iter().enumerate() {
        let Some(proj_idx) = projections.iter().position(|p| p.faces.as_ref().is_none_or(|fs| fs.contains(&tr.face)))
        else {
            continue;
        };
        let s = [
            [tr.uv[0].x * wf, tr.uv[0].y * hf],
            [tr.uv[1].x * wf, tr.uv[1].y * hf],
            [tr.uv[2].x * wf, tr.uv[2].y * hf],
        ];
        let area = (s[1][0] - s[0][0]) * (s[2][1] - s[0][1]) - (s[1][1] - s[0][1]) * (s[2][0] - s[0][0]);
        if area.abs() < 1e-5 {
            continue;
        }
        let inv_area = 1.0 / area;
        let min_x = s[0][0].min(s[1][0]).min(s[2][0]).floor().max(0.0) as i32;
        let max_x = s[0][0].max(s[1][0]).max(s[2][0]).ceil().min(wf - 1.0) as i32;
        let min_y = s[0][1].min(s[1][1]).min(s[2][1]).floor().max(0.0) as i32;
        let max_y = s[0][1].max(s[1][1]).max(s[2][1]).ceil().min(hf - 1.0) as i32;

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let pt = [px as f32 + 0.5, py as f32 + 0.5];
                let w0 = ((s[1][0] - pt[0]) * (s[2][1] - pt[1]) - (s[1][1] - pt[1]) * (s[2][0] - pt[0])) * inv_area;
                let w1 = ((s[2][0] - pt[0]) * (s[0][1] - pt[1]) - (s[2][1] - pt[1]) * (s[0][0] - pt[0])) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-3 || w1 < -1e-3 || w2 < -1e-3 {
                    continue;
                }
                let idx = (py as u32 * w + px as u32) as usize;
                let task = BakeTask { idx, px: px as u32, py: py as u32, tri_idx, proj_idx, w0, w1 };
                if !queued[idx] {
                    queued[idx] = true;
                    primary.push(task);
                } else {
                    secondary.push(task);
                }
            }
        }
    }

    let eval_task = |task: BakeTask| -> BakeOutcome {
        let tr = &low_tris[task.tri_idx];
        let source = &projections[task.proj_idx];
        let bvh = &source.bvh;
        let w0 = task.w0;
        let w1 = task.w1;
        let w2 = 1.0 - w0 - w1;
        let lp = tr.p[0] * w0 + tr.p[1] * w1 + tr.p[2] * w2;
        let ln = (tr.n[0] * w0 + tr.n[1] * w1 + tr.n[2] * w2).normalize();
        let lt = (tr.t[0] * w0 + tr.t[1] * w1 + tr.t[2] * w2).normalize();
        let lb = (tr.b[0] * w0 + tr.b[1] * w1 + tr.b[2] * w2).normalize();

        // Orthogonalize TBN frame at texel.
        let t_orth = (lt - ln * lt.dot(ln)).normalize();
        let b_orth = if t_orth.length() > 1e-6 {
            let sign = if ln.cross(t_orth).dot(lb) < 0.0 { -1.0 } else { 1.0 };
            ln.cross(t_orth).normalize() * sign
        } else {
            lb
        };

        let (origin, direction) = if let Some(cage) = &source.cage {
            let [a, b, c] = tr.ids.map(|i| cage[i.0 as usize]);
            let p = a * w0 + b * w1 + c * w2;
            (p, pick_unit(lp - p, -ln))
        } else {
            (lp + ln * source.offset, -ln)
        };
        let (hp_pos, hp_n, hit_id, hp_uv, is_ray) =
            if let Some(hit) = bvh.raycast(origin, direction, 0., source.distance, None) {
                (hit.position, hit.normal, hit.tri_index, hit.uv, true)
            } else if source.fallback
                && let Some(cl) = bvh.closest_point_within(lp, source.distance)
            {
                (cl.position, cl.normal, cl.tri_index, cl.uv, false)
            } else {
                return BakeOutcome::Miss;
            };
        let hit = &bvh.tris[hit_id];
        let hp_mat = hit.material;
        let color = materials.map(|m| m.sample(hp_mat, hp_uv));
        let mapped = if let Some(sample) = &color {
            let du = hit.uv1 - hit.uv0;
            let dv = hit.uv2 - hit.uv0;
            let det = du.x * dv.y - du.y * dv.x;
            if det.abs() < 1e-10 {
                hp_n
            } else {
                let t = ((hit.p1 - hit.p0) * dv.y - (hit.p2 - hit.p0) * du.y) / det;
                let t = (t - hp_n * t.dot(hp_n)).normalize();
                let bitangent = hp_n.cross(t) * det.signum() * hp_n.dot(hit.face_normal).signum();
                pick_unit(t * sample.normal.x + bitangent * sample.normal.y + hp_n * sample.normal.z, hp_n)
            }
        } else {
            hp_n
        };

        // Precompute AO / Thickness / Curvature once per texel if requested.
        let ao_val =
            if need_ao { compute_hemisphere_occlusion(bvh, hp_pos, hp_n, &hemi_dirs, opts.ao_radius) } else { 1.0 };
        let thick_val =
            if need_thick { compute_hemisphere_occlusion(bvh, hp_pos, -hp_n, &hemi_dirs, opts.ao_radius) } else { 1.0 };
        let curv_val = if need_curv {
            compute_local_curvature(bvh, hp_pos, hp_n, (opts.cage_offset * 0.25).max(1e-3))
        } else {
            0.5
        };

        let mut pixels = SmallVec::<[Rgb<u8>; 8]>::with_capacity(maps.len());
        for &kind in maps {
            let pixel = match kind {
                BakeMapKind::Normal => {
                    let ts = Vec3::new(mapped.dot(t_orth), mapped.dot(b_orth), mapped.dot(ln)).normalize();
                    rgb_u8(ts.x * 0.5 + 0.5, ts.y * 0.5 + 0.5, ts.z * 0.5 + 0.5)
                }
                BakeMapKind::ObjectNormal => rgb_u8(mapped.x * 0.5 + 0.5, mapped.y * 0.5 + 0.5, mapped.z * 0.5 + 0.5),
                BakeMapKind::Albedo => Rgb(std::array::from_fn(|i| srgb(color.as_ref().unwrap().color[i]))),
                BakeMapKind::Roughness => Rgb([byte(color.as_ref().unwrap().roughness); 3]),
                BakeMapKind::Metallic => Rgb([byte(color.as_ref().unwrap().metallic); 3]),
                BakeMapKind::Emissive => Rgb(color.as_ref().unwrap().emission.map(|c| srgb(c / emissive_scale))),
                BakeMapKind::AmbientOcclusion => {
                    let v = (ao_val.clamp(0.0, 1.0) * 255.0) as u8;
                    Rgb([v, v, v])
                }
                BakeMapKind::Thickness => {
                    let v = (thick_val.clamp(0.0, 1.0) * 255.0) as u8;
                    Rgb([v, v, v])
                }
                BakeMapKind::Curvature => {
                    let v = (curv_val.clamp(0.0, 1.0) * 255.0) as u8;
                    Rgb([v, v, v])
                }
                BakeMapKind::Height => {
                    let signed = (hp_pos - lp).dot(ln);
                    let h01 = (signed / source.distance.max(1e-4) * 0.5 + 0.5).clamp(0.0, 1.0);
                    let v = (h01 * 255.0) as u8;
                    Rgb([v, v, v])
                }
                BakeMapKind::MaterialId => material_id_color(hp_mat),
            };
            pixels.push(pixel);
        }
        BakeOutcome::Hit { ray: is_ray, pixels }
    };

    let primary_results: Vec<BakeOutcome> = primary.par_iter().map(|&t| eval_task(t)).collect();
    for (task, outcome) in primary.iter().zip(primary_results) {
        match outcome {
            BakeOutcome::Hit { ray, pixels } => {
                filled[task.idx] = true;
                texels_baked += 1;
                if ray {
                    ray_hits += 1;
                } else {
                    fallback_hits += 1;
                }
                for ((_, img), pixel) in images.iter_mut().zip(pixels) {
                    img.put_pixel(task.px, task.py, pixel);
                }
            }
            BakeOutcome::Miss => {
                missed += 1;
            }
        }
    }

    // Handle rare secondary overlapping candidates only for texels where the primary triangle missed.
    if missed > 0 && !secondary.is_empty() {
        for task in secondary {
            if filled[task.idx] {
                continue;
            }
            match eval_task(task) {
                BakeOutcome::Hit { ray, pixels } => {
                    filled[task.idx] = true;
                    texels_baked += 1;
                    if ray {
                        ray_hits += 1;
                    } else {
                        fallback_hits += 1;
                    }
                    for ((_, img), pixel) in images.iter_mut().zip(pixels) {
                        img.put_pixel(task.px, task.py, pixel);
                    }
                }
                BakeOutcome::Miss => {
                    missed += 1;
                }
            }
        }
    }

    // Multi-pass UV gutter edge dilation so mipmaps never bleed background color into seams.
    if opts.padding_px > 0 {
        images.par_iter_mut().for_each(|(_, img)| {
            dilate_image(img, &filled, opts.padding_px);
        });
    }

    let map_names = maps.iter().map(|m| format!("{m:?}").to_lowercase()).collect();
    Ok((
        images,
        BakeReport {
            width: w,
            height: h,
            texels_baked,
            ray_hits,
            fallback_hits,
            maps: map_names,
            missed,
            emissive_scale,
        },
    ))
}

/// Encodes an RGB image into PNG bytes in memory (for embedding into `.zmodel` / `.glb`).
pub fn encode_png(img: &RgbImage) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| ModelError::io(e.to_string()))?;
    Ok(out)
}

/// Saves baked map PNGs into `out_dir` with prefix `<stem>_<kind>.png` and writes ZEngine `.meta` files
/// with proper linear / `NormalMap` / `SingleChannel` importer settings when `write_meta` is true.
pub fn save_baked_maps(
    maps: &[(BakeMapKind, RgbImage)],
    out_dir: &Path,
    stem: &str,
    write_meta: bool,
) -> Result<Vec<String>> {
    std::fs::create_dir_all(out_dir).map_err(|e| ModelError::io(e.to_string()))?;
    let mut paths = Vec::with_capacity(maps.len());
    for (kind, img) in maps {
        let suffix = match kind {
            BakeMapKind::Normal => "normal",
            BakeMapKind::Albedo => "albedo",
            BakeMapKind::Metallic => "metallic",
            BakeMapKind::Roughness => "roughness",
            BakeMapKind::Emissive => "emissive",
            BakeMapKind::ObjectNormal => "object_normal",
            BakeMapKind::AmbientOcclusion => "ao",
            BakeMapKind::Curvature => "curvature",
            BakeMapKind::Height => "height",
            BakeMapKind::Thickness => "thickness",
            BakeMapKind::MaterialId => "mat_id",
        };
        let file_path = out_dir.join(format!("{stem}_{suffix}.png"));
        img.save(&file_path).map_err(|e| ModelError::io(e.to_string()))?;
        if write_meta {
            let (tex_type, srgb) = match kind {
                BakeMapKind::Normal => ("NormalMap", false),
                BakeMapKind::AmbientOcclusion
                | BakeMapKind::Curvature
                | BakeMapKind::Height
                | BakeMapKind::Thickness
                | BakeMapKind::Roughness
                | BakeMapKind::Metallic => ("SingleChannel", false),
                BakeMapKind::ObjectNormal => ("Default", false),
                BakeMapKind::MaterialId | BakeMapKind::Albedo | BakeMapKind::Emissive => ("Default", true),
            };
            let meta_path = out_dir.join(format!("{stem}_{suffix}.png.meta"));
            let guid = zengine_core::Guid::generate().to_string();
            let meta_json = serde_json::json!({
                "fileFormatVersion": 1,
                "guid": guid,
                "importer": {
                    "textureType": tex_type,
                    "sRGB": srgb,
                    "generateMipMaps": true,
                    "wrapMode": "Repeat",
                    "filterMode": "Trilinear",
                    "anisoLevel": 8,
                    "maxSize": 8192,
                    "compression": "Normal"
                }
            });
            let text = serde_json::to_string_pretty(&meta_json).unwrap_or_default() + "\n";
            std::fs::write(&meta_path, text).map_err(|e| ModelError::io(e.to_string()))?;
        }
        paths.push(file_path.to_string_lossy().into_owned());
    }
    Ok(paths)
}

fn build_lowpoly_tangent_tris(mesh: &BMesh) -> Vec<LowTri> {
    let vslots = mesh.vert_slots();
    let mut vnormals = vec![Vec3::ZERO; vslots];
    let mut vtangents = vec![Vec3::ZERO; vslots];
    let mut vbitangents = vec![Vec3::ZERO; vslots];

    for vid in mesh.vert_ids() {
        vnormals[vid.0 as usize] = mesh.vert_normal(vid);
    }

    // Accumulate UV-derived tangent & bitangent vectors per vertex (MikkTSpace-style basis).
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let fn_ = mesh.face_normal(fid);
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
            let (va, vb, vc) = (face.verts[a], face.verts[b], face.verts[c]);
            let (p0, p1, p2) = (mesh.pos(va), mesh.pos(vb), mesh.pos(vc));
            let (u0, u1, u2) = (face.loops[a].uv, face.loops[b].uv, face.loops[c].uv);
            let e1 = p1 - p0;
            let e2 = p2 - p0;
            let du1 = u1.x - u0.x;
            let dv1 = u1.y - u0.y;
            let du2 = u2.x - u0.x;
            let dv2 = u2.y - u0.y;
            let det = du1 * dv2 - du2 * dv1;
            if det.abs() < 1e-10 {
                continue;
            }
            let inv = 1.0 / det;
            let t = (e1 * dv2 - e2 * dv1) * inv;
            let bt = (e2 * du1 - e1 * du2) * inv;
            for vid in [va, vb, vc] {
                vtangents[vid.0 as usize] += t;
                vbitangents[vid.0 as usize] += bt;
            }
        }
    }

    let mut out = Vec::with_capacity(mesh.face_count() * 2);
    for fid in mesh.face_ids() {
        let face = mesh.face(fid).unwrap();
        let fn_ = mesh.face_normal(fid);
        if fn_.length() < 1e-8 {
            continue;
        }
        for [a, b, c] in triangulate_polygon_indices(mesh, &face.verts, fn_) {
            let ids = [face.verts[a], face.verts[b], face.verts[c]];
            let p = [mesh.pos(ids[0]), mesh.pos(ids[1]), mesh.pos(ids[2])];
            let n = if face.smooth {
                [
                    pick_unit(vnormals[ids[0].0 as usize], fn_),
                    pick_unit(vnormals[ids[1].0 as usize], fn_),
                    pick_unit(vnormals[ids[2].0 as usize], fn_),
                ]
            } else {
                [fn_, fn_, fn_]
            };
            let mut t = [Vec3::ZERO; 3];
            let mut bt = [Vec3::ZERO; 3];
            for k in 0..3 {
                let raw_t = vtangents[ids[k].0 as usize];
                let raw_b = vbitangents[ids[k].0 as usize];
                let t_orth = (raw_t - n[k] * raw_t.dot(n[k])).normalize();
                if t_orth.length() > 1e-6 {
                    t[k] = t_orth;
                    bt[k] = if raw_b.length() > 1e-6 { raw_b.normalize() } else { n[k].cross(t_orth).normalize() };
                } else {
                    let ref_v = if n[k].y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
                    t[k] = ref_v.cross(n[k]).normalize();
                    bt[k] = n[k].cross(t[k]).normalize();
                }
            }
            out.push(LowTri {
                face: fid,
                ids,
                p,
                n,
                t,
                b: bt,
                uv: [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv],
            });
        }
    }
    out
}

fn pick_unit(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.length() > 1e-6 { v.normalize() } else { fallback }
}

fn fibonacci_hemisphere(n: u32) -> Vec<Vec3> {
    let golden = PI * (3.0 - 5.0f32.sqrt());
    (0..n)
        .map(|i| {
            // Cosine-weighted distribution on +Z hemisphere
            let u = (i as f32 + 0.5) / n as f32;
            let r = u.sqrt();
            let theta = golden * i as f32;
            let z = (1.0 - u).max(0.0).sqrt();
            Vec3::new(r * theta.cos(), r * theta.sin(), z).normalize()
        })
        .collect()
}

fn compute_hemisphere_occlusion(bvh: &TriBvh, pos: Vec3, normal: Vec3, dirs: &[Vec3], radius: f32) -> f32 {
    if dirs.is_empty() {
        return 1.0;
    }
    let ref_v = if normal.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let u = ref_v.cross(normal).normalize();
    let v = normal.cross(u).normalize();
    let origin = pos + normal * 1e-3;
    let mut unoccluded = 0u32;
    for &d in dirs {
        let wd = (u * d.x + v * d.y + normal * d.z).normalize();
        if !bvh.raycast_any(origin, wd, 1e-4, radius) {
            unoccluded += 1;
        }
    }
    unoccluded as f32 / dirs.len() as f32
}

/// Estimates mean surface curvature at `pos` from normal divergence at 4 tangent-plane probe offsets.
fn compute_local_curvature(bvh: &TriBvh, pos: Vec3, normal: Vec3, step: f32) -> f32 {
    let ref_v = if normal.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let u = ref_v.cross(normal).normalize();
    let v = normal.cross(u).normalize();
    let probes = [u, -u, v, -v];
    // `pos` lies on the highpoly surface, so the true closest point to `pos + dir * step` is
    // guaranteed to be within `<= step` of the probe (2x margin guards floating-point rounding).
    let max_dist = step * 2.0 + 1e-5;
    let mut div = 0.0f32;
    let mut count = 0;
    for dir in probes {
        if let Some(hit) = bvh.closest_point_within(pos + dir * step, max_dist) {
            // Convex edge: neighbor normal leans in `+dir` direction -> positive dot!
            div += (hit.normal - normal).dot(dir);
            count += 1;
        }
    }
    if count == 0 {
        return 0.5;
    }
    let avg = div / count as f32;
    (0.5 + avg * 0.8).clamp(0.0, 1.0)
}

/// Multi-pass UV gutter edge dilation using a BFS border frontier with zero full-image clones.
pub(crate) fn dilate_image(img: &mut RgbImage, initial_mask: &[bool], passes: u32) {
    if passes == 0 {
        return;
    }
    let (w, h) = (img.width() as i32, img.height() as i32);
    if w <= 0 || h <= 0 {
        return;
    }
    let mut mask = initial_mask.to_vec();
    let mut queued = initial_mask.to_vec();
    let mut frontier: Vec<(i32, i32)> = Vec::new();

    // Seed initial frontier: all unfilled pixels adjacent (8-connected) to an initially filled pixel.
    for y in 0..h {
        let row = (y * w) as usize;
        for x in 0..w {
            if !mask[row + x as usize] {
                continue;
            }
            let y0 = (y - 1).max(0);
            let y1 = (y + 1).min(h - 1);
            let x0 = (x - 1).max(0);
            let x1 = (x + 1).min(w - 1);
            for ny in y0..=y1 {
                let nrow = (ny * w) as usize;
                for nx in x0..=x1 {
                    let nidx = nrow + nx as usize;
                    if !queued[nidx] {
                        queued[nidx] = true;
                        frontier.push((nx, ny));
                    }
                }
            }
        }
    }

    let mut updates: Vec<(i32, i32, usize, Rgb<u8>)> = Vec::new();
    let mut next_frontier: Vec<(i32, i32)> = Vec::new();
    for _ in 0..passes {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &(x, y) in &frontier {
            let idx = (y * w + x) as usize;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut cnt = 0u32;
            let y0 = (y - 1).max(0);
            let y1 = (y + 1).min(h - 1);
            let x0 = (x - 1).max(0);
            let x1 = (x + 1).min(w - 1);
            for ny in y0..=y1 {
                let nrow = (ny * w) as usize;
                for nx in x0..=x1 {
                    if mask[nrow + nx as usize] {
                        let p = img.get_pixel(nx as u32, ny as u32);
                        r += p[0] as u32;
                        g += p[1] as u32;
                        b += p[2] as u32;
                        cnt += 1;
                    }
                }
            }
            if let Some(nr) = r.checked_div(cnt) {
                let ng = g.checked_div(cnt).unwrap_or(0);
                let nb = b.checked_div(cnt).unwrap_or(0);
                updates.push((x, y, idx, Rgb([nr as u8, ng as u8, nb as u8])));
            }
        }
        if updates.is_empty() {
            break;
        }
        for &(x, y, idx, rgb) in &updates {
            img.put_pixel(x as u32, y as u32, rgb);
            mask[idx] = true;
        }
        for &(x, y, _, _) in &updates {
            let y0 = (y - 1).max(0);
            let y1 = (y + 1).min(h - 1);
            let x0 = (x - 1).max(0);
            let x1 = (x + 1).min(w - 1);
            for ny in y0..=y1 {
                let nrow = (ny * w) as usize;
                for nx in x0..=x1 {
                    let nidx = nrow + nx as usize;
                    if !queued[nidx] {
                        queued[nidx] = true;
                        next_frontier.push((nx, ny));
                    }
                }
            }
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

/// Runs `passes` of dilation strictly inside the `[x0..x0+sw, y0..y0+sh]` subregion using a BFS
/// frontier with zero per-pass image clones (M-108 / M-112).
pub(crate) fn dilate_image_subregion(
    img: &mut RgbImage,
    initial_sub_mask: &[bool],
    passes: u32,
    x0: u32,
    y0: u32,
    sw: u32,
    sh: u32,
) {
    if passes == 0 || sw == 0 || sh == 0 {
        return;
    }
    let mut sub = RgbImage::new(sw, sh);
    for sy in 0..sh {
        for sx in 0..sw {
            sub.put_pixel(sx, sy, *img.get_pixel(x0 + sx, y0 + sy));
        }
    }
    dilate_image(&mut sub, initial_sub_mask, passes);
    for sy in 0..sh {
        for sx in 0..sw {
            let idx = (sy * sw + sx) as usize;
            if !initial_sub_mask[idx] {
                let p = *sub.get_pixel(sx, sy);
                if p != *img.get_pixel(x0 + sx, y0 + sy) {
                    img.put_pixel(x0 + sx, y0 + sy, p);
                }
            }
        }
    }
}

/// Runs `passes` of dilation strictly inside the `[x0..x0+sw, y0..y0+sh]` subregion on a single
/// interleaved byte channel (`channel < stride`, e.g. G=1/B=2 in RGB or A=3 in RGBA) using a BFS
/// frontier with zero full-image clones (M-112.3).
#[allow(clippy::too_many_arguments)]
pub(crate) fn dilate_channel_subregion(
    data: &mut [u8],
    img_w: u32,
    stride: usize,
    channel: usize,
    initial_sub_mask: &[bool],
    passes: u32,
    x0: u32,
    y0: u32,
    sw: u32,
    sh: u32,
) {
    if passes == 0 || sw == 0 || sh == 0 {
        return;
    }
    let (w, h) = (sw as i32, sh as i32);
    let mut sub = vec![0u8; (sw * sh) as usize];
    for sy in 0..sh {
        let row_src = ((y0 + sy) * img_w + x0) as usize;
        let row_dst = (sy * sw) as usize;
        for sx in 0..sw {
            sub[row_dst + sx as usize] = data[(row_src + sx as usize) * stride + channel];
        }
    }

    let mut mask = initial_sub_mask.to_vec();
    let mut queued = initial_sub_mask.to_vec();
    let mut frontier: Vec<(i32, i32)> = Vec::new();
    for y in 0..h {
        let row = (y * w) as usize;
        for x in 0..w {
            if !mask[row + x as usize] {
                continue;
            }
            for ny in (y - 1).max(0)..=(y + 1).min(h - 1) {
                let nrow = (ny * w) as usize;
                for nx in (x - 1).max(0)..=(x + 1).min(w - 1) {
                    let nidx = nrow + nx as usize;
                    if !queued[nidx] {
                        queued[nidx] = true;
                        frontier.push((nx, ny));
                    }
                }
            }
        }
    }

    let mut updates: Vec<(i32, i32, usize, u8)> = Vec::new();
    let mut next_frontier: Vec<(i32, i32)> = Vec::new();
    for _ in 0..passes {
        if frontier.is_empty() {
            break;
        }
        updates.clear();
        next_frontier.clear();
        for &(x, y) in &frontier {
            let idx = (y * w + x) as usize;
            let mut sum = 0u32;
            let mut cnt = 0u32;
            for ny in (y - 1).max(0)..=(y + 1).min(h - 1) {
                let nrow = (ny * w) as usize;
                for nx in (x - 1).max(0)..=(x + 1).min(w - 1) {
                    let nidx = nrow + nx as usize;
                    if mask[nidx] {
                        sum += sub[nidx] as u32;
                        cnt += 1;
                    }
                }
            }
            if let Some(avg) = sum.checked_div(cnt) {
                updates.push((x, y, idx, avg as u8));
            }
        }
        if updates.is_empty() {
            break;
        }
        for &(x, y, idx, val) in &updates {
            sub[idx] = val;
            mask[idx] = true;
            let dst_idx = ((y0 + y as u32) * img_w + (x0 + x as u32)) as usize * stride + channel;
            data[dst_idx] = val;
        }
        for &(x, y, _, _) in &updates {
            for ny in (y - 1).max(0)..=(y + 1).min(h - 1) {
                let nrow = (ny * w) as usize;
                for nx in (x - 1).max(0)..=(x + 1).min(w - 1) {
                    let nidx = nrow + nx as usize;
                    if !queued[nidx] {
                        queued[nidx] = true;
                        next_frontier.push((nx, ny));
                    }
                }
            }
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
    }
}

#[inline]
fn rgb_u8(r: f32, g: f32, b: f32) -> Rgb<u8> {
    Rgb([(r.clamp(0.0, 1.0) * 255.0) as u8, (g.clamp(0.0, 1.0) * 255.0) as u8, (b.clamp(0.0, 1.0) * 255.0) as u8])
}

fn material_id_color(mat: u16) -> Rgb<u8> {
    const PALETTE: [[u8; 3]; 8] = [
        [230, 80, 70],
        [70, 190, 95],
        [70, 130, 235],
        [240, 195, 55],
        [185, 85, 225],
        [60, 210, 215],
        [240, 130, 50],
        [210, 210, 220],
    ];
    Rgb(PALETTE[(mat as usize) % PALETTE.len()])
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Cage {
    pub source: String,
    #[serde(default)]
    pub target_faces: Option<String>,
    #[serde(default)]
    pub source_faces: Option<String>,
    /// An artist-authored shell in matching vertex order. A scalar offset
    /// along target normals is used when no shell is supplied.
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub offset: Option<f32>,
    #[serde(default)]
    pub distance: Option<f32>,
    #[serde(default)]
    pub fallback: bool,
}

struct Projection {
    bvh: TriBvh,
    faces: Option<BTreeSet<FaceId>>,
    cage: Option<Vec<Vec3>>,
    offset: f32,
    distance: f32,
    fallback: bool,
}

fn pbr_maps() -> Vec<BakeMapKind> {
    use BakeMapKind::*;
    vec![Albedo, Normal, Roughness, Metallic, Emissive]
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Transfer {
    pub part: String,
    pub cages: Vec<Cage>,
    #[serde(default = "pbr_maps")]
    pub maps: Vec<BakeMapKind>,
    #[serde(default)]
    pub options: BakeOpts,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub allow_misses: bool,
}
impl Transfer {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<BTreeMap<String, usize>> {
        let (images, report) =
            bake_document(doc, &self.part, Some(self.material), &self.cages, &self.maps, &self.options)?;
        if report.missed > 0 && !self.allow_misses {
            return Err(ModelError::selection(format!("{} projection misses; check the cages", report.missed)));
        }
        let slot = embed(doc, &self.part, self.material, &images, report.emissive_scale)?;
        Ok(BTreeMap::from([
            ("material".into(), slot as usize),
            ("texels".into(), report.texels_baked),
            ("missed".into(), report.missed),
            ("ray_hits".into(), report.ray_hits),
            ("fallback_hits".into(), report.fallback_hits),
        ]))
    }
}

/// Each target triangle belongs to exactly one projection group, with an
/// independent source BVH. A nearest-point fallback never crosses groups.
pub fn bake_document(
    doc: &ModelDocument,
    part: &str,
    slot: Option<u16>,
    cages: &[Cage],
    maps: &[BakeMapKind],
    opts: &BakeOpts,
) -> Result<(Vec<(BakeMapKind, RgbImage)>, BakeReport)> {
    if !(1..=64).contains(&cages.len()) || opts.padding_px > 64 || maps.len() > 16 {
        return Err(ModelError::invalid("use 1..64 cages, padding <=64 and up to 16 maps"));
    }
    let low = doc.world_mesh(doc.part_or_default(Some(part))?, true);
    let active =
        low.face_ids().filter(|&id| slot.is_none_or(|s| low.face(id).unwrap().material == s)).collect::<BTreeSet<_>>();
    if active.is_empty() {
        return Err(ModelError::selection("no target faces for material"));
    }
    let mut selected = BTreeSet::new();
    let mut projections = Vec::new();
    let mut slots = BTreeSet::new();
    for c in cages {
        let src = doc.world_mesh(doc.part_or_default(Some(&c.source))?, true);
        let mut bvh = TriBvh::build(&src);
        if let Some(tag) = &c.source_faces {
            let set = src.face_tags.get(tag).ok_or_else(|| ModelError::selection("unknown highpoly face tag"))?;
            bvh = TriBvh::from_tris(bvh.tris.into_iter().filter(|t| set.contains(&t.face)).collect());
        }
        slots.extend(bvh.tris.iter().map(|t| t.material));
        let faces = if let Some(tag) = &c.target_faces {
            low.face_tags
                .get(tag)
                .ok_or_else(|| ModelError::selection("unknown lowpoly face tag"))?
                .intersection(&active)
                .copied()
                .collect()
        } else {
            active.clone()
        };
        if faces.is_empty() || faces.iter().any(|&id| !selected.insert(id)) {
            return Err(ModelError::selection("projection groups must be nonempty and disjoint"));
        }
        let cage = if let Some(name) = &c.shell {
            let shell = doc.world_mesh(doc.part_or_default(Some(name))?, true);
            if shell.vert_count() != low.vert_count() || shell.face_count() != low.face_count() || c.offset.is_some() {
                return Err(ModelError::invalid("shell must match the target topology and replaces offset"));
            }
            let mut points = vec![Vec3::ZERO; low.vert_slots()];
            let mut order = vec![VertId(0); low.vert_slots()];
            for (a, b) in low.vert_ids().zip(shell.vert_ids()) {
                points[a.0 as usize] = shell.pos(b);
                order[a.0 as usize] = b;
            }
            for (a, b) in low.face_ids().zip(shell.face_ids()) {
                if !low.face(a).unwrap().verts.iter().map(|i| order[i.0 as usize]).eq(shell
                    .face(b)
                    .unwrap()
                    .verts
                    .iter()
                    .copied())
                {
                    return Err(ModelError::topology("shell vertex order must agree with the target"));
                }
            }
            Some(points)
        } else {
            None
        };
        let distance = c.distance.unwrap_or(opts.max_ray_dist);
        let offset = c.offset.unwrap_or(opts.cage_offset);
        if !offset.is_finite() || !distance.is_finite() || distance <= 0. {
            return Err(ModelError::invalid("invalid projection shell limits"));
        }
        projections.push(Projection { bvh, faces: Some(faces), cage, offset, distance, fallback: c.fallback });
    }
    if selected != active {
        return Err(ModelError::selection("every target face needs a projection group"));
    }
    let emissive_scale =
        slots.iter().filter_map(|&i| doc.materials.get(i as usize)).flat_map(|m| m.emissive).fold(1., f32::max);
    let sources = pbr::Sources::new(doc, slots)?;
    let result = bake(&low, maps, opts, &projections, Some(&sources), emissive_scale)?;
    if result.1.texels_baked == 0 {
        return Err(ModelError::selection("no hits inside the projection cages"));
    }
    Ok(result)
}

pub(crate) fn texture(name: String, img: &RgbImage) -> Result<EmbeddedTexture> {
    Ok(EmbeddedTexture { name, mime: "image/png".into(), png_bytes: encode_png(img)? })
}

/// Embed the new maps in a private material if the target shares its source
/// slot. Pack metallic and roughness only once, preserving an untouched channel.
pub fn embed(
    doc: &mut ModelDocument,
    part: &str,
    material: u16,
    images: &[(BakeMapKind, RgbImage)],
    emissive_scale: f32,
) -> Result<u16> {
    let mut mat =
        doc.materials.get(material as usize).ok_or_else(|| ModelError::invalid("missing output material"))?.clone();
    let target = doc.part_or_default(Some(part))?;
    if !target.mesh.face_ids().any(|f| target.mesh.face(f).unwrap().material == material) {
        return Err(ModelError::selection("bake material not assigned to lowpoly mesh"));
    }
    let shared = doc
        .parts
        .iter()
        .any(|p| p.name != part && p.mesh.face_ids().any(|i| p.mesh.face(i).unwrap().material == material));
    let out = if shared {
        u16::try_from(doc.materials.len()).map_err(|_| ModelError::invalid("too many material slots"))?
    } else {
        material
    };
    let diagnostic = |kind: &BakeMapKind| {
        matches!(
            kind,
            BakeMapKind::ObjectNormal | BakeMapKind::Thickness | BakeMapKind::Curvature | BakeMapKind::MaterialId
        )
    };
    if images.iter().all(|(kind, _)| diagnostic(kind)) {
        return Err(ModelError::invalid("no material channels to embed; save diagnostic maps to files"));
    }
    let mut pending = Vec::new();
    let mut packed: Option<RgbImage> = None;
    for (kind, img) in images {
        if matches!(kind, BakeMapKind::Metallic | BakeMapKind::Roughness) {
            if packed.is_none() {
                let (w, h) = img.dimensions();
                let source = if let Some(TextureSlot::Embedded(i)) = mat.metallic_roughness_texture {
                    let bytes = &doc
                        .textures
                        .get(i)
                        .ok_or_else(|| ModelError::invalid("missing source metallic map"))?
                        .png_bytes;
                    let old = image::load_from_memory(bytes).map_err(|e| ModelError::io(e.to_string()))?.to_rgb8();
                    image::imageops::resize(&old, w, h, image::imageops::FilterType::Triangle)
                } else {
                    RgbImage::from_pixel(w, h, Rgb([255; 3]))
                };
                packed = Some(source);
            }
            let idx = if *kind == BakeMapKind::Metallic {
                mat.metallic = 1.;
                2
            } else {
                mat.roughness = 1.;
                1
            };
            let output = packed.as_mut().unwrap();
            if output.dimensions() != img.dimensions() {
                return Err(ModelError::invalid("packed map size mismatch"));
            }
            for (dst, s) in output.pixels_mut().zip(img.pixels()) {
                dst[idx] = s[0];
            }
            continue;
        }
        if diagnostic(kind) {
            continue;
        }
        let id = Some(TextureSlot::Embedded(doc.textures.len() + pending.len()));
        pending.push(texture(format!("{part}_{kind:?}"), img)?);
        match kind {
            BakeMapKind::Normal => {
                mat.normal_texture = id;
                mat.normal_scale = 1.;
            }
            BakeMapKind::Height => mat.height_texture = id,
            BakeMapKind::AmbientOcclusion => {
                mat.occlusion_texture = id;
                mat.occlusion_strength = 1.;
            }
            BakeMapKind::Albedo => {
                mat.albedo_texture = id;
                mat.base_color[..3].fill(1.);
            }
            BakeMapKind::Emissive => {
                mat.emissive_texture = id;
                mat.emissive = [emissive_scale; 3];
            }
            _ => {}
        }
    }
    if let Some(img) = packed {
        mat.metallic_roughness_texture = Some(TextureSlot::Embedded(doc.textures.len() + pending.len()));
        pending.push(texture(format!("{part}_metallic_roughness"), &img)?);
    }
    if shared {
        mat.name = format!("{}_{}", mat.name, part);
        doc.materials.push(mat);
        let mesh = &mut doc.part_mut(part).unwrap().mesh;
        for fid in mesh.face_ids().collect::<Vec<_>>() {
            let face = mesh.face_mut(fid).unwrap();
            if face.material == material {
                face.material = out;
            }
        }
    } else {
        doc.materials[out as usize] = mat;
    }
    doc.textures.extend(pending);
    Ok(out)
}
