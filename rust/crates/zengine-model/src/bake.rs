//! Highpoly -> Lowpoly texture map baker over `TriBvh`:
//! Normal (tangent-space MikkTSpace-compatible & object-space), Ambient Occlusion, Curvature,
//! Height/Displacement, Thickness, and Material ID, with cage raycasting, closest-surface fallback,
//! and multi-pass UV island edge dilation (padding) for clean mipmaps.

use std::path::Path;

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use zengine_math::{PI, Vec2, Vec3};

use crate::bmesh::{BMesh, triangulate_polygon_indices};
use crate::bmesh_bvh::TriBvh;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BakeMapKind {
    Normal,
    ObjectNormal,
    AmbientOcclusion,
    Curvature,
    Height,
    Thickness,
    MaterialId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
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
}

struct LowTri {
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
    if lowpoly.face_count() == 0 || highpoly.face_count() == 0 {
        return Err(ModelError::invalid("bake_maps requires non-empty lowpoly and highpoly meshes"));
    }
    if maps.is_empty() {
        return Err(ModelError::invalid("bake_maps requires at least one map kind"));
    }

    let w = opts.width.clamp(32, 4096);
    let h = opts.height.clamp(32, 4096);
    let bvh = TriBvh::build(highpoly);
    let low_tris = build_lowpoly_tangent_tris(lowpoly);

    let bg_of = |k: BakeMapKind| match k {
        BakeMapKind::Normal => Rgb([128, 128, 255]),
        BakeMapKind::ObjectNormal => Rgb([128, 128, 128]),
        BakeMapKind::AmbientOcclusion | BakeMapKind::Thickness => Rgb([255, 255, 255]),
        BakeMapKind::Curvature | BakeMapKind::Height => Rgb([128, 128, 128]),
        BakeMapKind::MaterialId => Rgb([0, 0, 0]),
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

    for tr in &low_tris {
        let s = [
            [tr.uv[0].x * wf, (1.0 - tr.uv[0].y) * hf],
            [tr.uv[1].x * wf, (1.0 - tr.uv[1].y) * hf],
            [tr.uv[2].x * wf, (1.0 - tr.uv[2].y) * hf],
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

                // Cast cage ray from `lp + ln * cage_offset` inward along `-ln`.
                let ray_origin = lp + ln * opts.cage_offset;
                let (hp_pos, hp_n, hp_mat) =
                    if let Some(hit) = bvh.raycast(ray_origin, -ln, 0.0, opts.max_ray_dist, None) {
                        ray_hits += 1;
                        (hit.position, hit.normal, hit.material)
                    } else if let Some(cl) = bvh.closest_point(lp) {
                        fallback_hits += 1;
                        (cl.position, cl.normal, bvh.tris[cl.tri_index].material)
                    } else {
                        continue;
                    };

                filled[idx] = true;
                texels_baked += 1;

                // Precompute AO / Thickness / Curvature once per texel if requested.
                let ao_val = if need_ao {
                    compute_hemisphere_occlusion(&bvh, hp_pos, hp_n, &hemi_dirs, opts.ao_radius)
                } else {
                    1.0
                };
                let thick_val = if need_thick {
                    compute_hemisphere_occlusion(&bvh, hp_pos, -hp_n, &hemi_dirs, opts.ao_radius)
                } else {
                    1.0
                };
                let curv_val = if need_curv {
                    compute_local_curvature(&bvh, hp_pos, hp_n, (opts.cage_offset * 0.25).max(1e-3))
                } else {
                    0.5
                };

                for (kind, img) in &mut images {
                    let pixel = match kind {
                        BakeMapKind::Normal => {
                            let ts = Vec3::new(hp_n.dot(t_orth), hp_n.dot(b_orth), hp_n.dot(ln)).normalize();
                            rgb_u8(ts.x * 0.5 + 0.5, ts.y * 0.5 + 0.5, ts.z * 0.5 + 0.5)
                        }
                        BakeMapKind::ObjectNormal => rgb_u8(hp_n.x * 0.5 + 0.5, hp_n.y * 0.5 + 0.5, hp_n.z * 0.5 + 0.5),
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
                            let h01 = (signed / opts.max_ray_dist.max(1e-4) * 0.5 + 0.5).clamp(0.0, 1.0);
                            let v = (h01 * 255.0) as u8;
                            Rgb([v, v, v])
                        }
                        BakeMapKind::MaterialId => material_id_color(hp_mat),
                    };
                    img.put_pixel(px as u32, py as u32, pixel);
                }
            }
        }
    }

    // Multi-pass UV gutter edge dilation so mipmaps never bleed background color into seams.
    if opts.padding_px > 0 {
        for (_, img) in &mut images {
            dilate_image(img, &filled, opts.padding_px);
        }
    }

    let map_names = maps.iter().map(|m| format!("{m:?}").to_lowercase()).collect();
    Ok((images, BakeReport { width: w, height: h, texels_baked, ray_hits, fallback_hits, maps: map_names }))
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
                | BakeMapKind::Thickness => ("SingleChannel", false),
                BakeMapKind::ObjectNormal => ("Default", false),
                BakeMapKind::MaterialId => ("Default", true),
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
            out.push(LowTri { p, n, t, b: bt, uv: [face.loops[a].uv, face.loops[b].uv, face.loops[c].uv] });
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
    let mut div = 0.0f32;
    let mut count = 0;
    for dir in probes {
        if let Some(hit) = bvh.closest_point(pos + dir * step) {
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

pub(crate) fn dilate_image(img: &mut RgbImage, initial_mask: &[bool], passes: u32) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut mask = initial_mask.to_vec();
    let mut next_mask = mask.clone();
    for _ in 0..passes {
        let prev = img.clone();
        let mut any = false;
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as usize;
                if mask[idx] {
                    continue;
                }
                let mut r = 0u32;
                let mut g = 0u32;
                let mut b = 0u32;
                let mut cnt = 0u32;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && nx < w && ny < h {
                            let nidx = (ny * w + nx) as usize;
                            if mask[nidx] {
                                let p = prev.get_pixel(nx as u32, ny as u32);
                                r += p[0] as u32;
                                g += p[1] as u32;
                                b += p[2] as u32;
                                cnt += 1;
                            }
                        }
                    }
                }
                if let Some(nr) = r.checked_div(cnt) {
                    img.put_pixel(
                        x as u32,
                        y as u32,
                        Rgb([nr as u8, g.checked_div(cnt).unwrap_or(0) as u8, b.checked_div(cnt).unwrap_or(0) as u8]),
                    );
                    next_mask[idx] = true;
                    any = true;
                }
            }
        }
        mask.copy_from_slice(&next_mask);
        if !any {
            break;
        }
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
