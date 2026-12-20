//! M-65: Texture projections — planar, cylindrical, spherical, triplanar, and angle/visibility-blended
//! multi-view projection with stencil rotation and seam preview.

use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::triangulate_polygon_indices;
use crate::bmesh_bvh::TriBvh;
use crate::document::{EmbeddedTexture, ModelDocument, TextureSlot};
use crate::ops::Axis;
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectionView {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub texture_index: usize,
    #[serde(default = "default_one")]
    pub scale: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProjectionMode {
    Planar {
        #[serde(default = "default_axis_z")]
        axis: Axis,
        #[serde(default = "default_one")]
        scale: f32,
    },
    Cylindrical {
        #[serde(default = "default_axis_y")]
        axis: Axis,
        #[serde(default = "default_one")]
        scale_v: f32,
    },
    Spherical {
        #[serde(default)]
        center: [f32; 3],
    },
    Triplanar {
        #[serde(default = "default_one")]
        scale: f32,
        #[serde(default = "default_sharpness")]
        sharpness: f32,
    },
    MultiView {
        views: Vec<ProjectionView>,
        #[serde(default = "default_two")]
        angle_power: f32,
        #[serde(default = "default_true")]
        check_visibility: bool,
    },
}

fn default_one() -> f32 {
    1.0
}
fn default_two() -> f32 {
    2.0
}
fn default_sharpness() -> f32 {
    4.0
}
fn default_true() -> bool {
    true
}
fn default_axis_y() -> Axis {
    Axis::Y
}
fn default_axis_z() -> Axis {
    Axis::Z
}
fn default_res() -> u32 {
    256
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectionOpts {
    pub part: String,
    #[serde(default)]
    pub material: usize,
    /// Source embedded texture index (used by Planar/Cylindrical/Spherical/Triplanar).
    #[serde(default)]
    pub source_texture: usize,
    pub mode: ProjectionMode,
    #[serde(default)]
    pub stencil_angle_deg: f32,
    #[serde(default = "default_res")]
    pub resolution: u32,
    /// When true, also embeds a seam-preview texture highlighting projection blend transitions.
    #[serde(default)]
    pub preview_seams: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectionReport {
    pub texture_index: usize,
    pub seam_preview_index: Option<usize>,
    pub seam_pixels: usize,
}

fn rotate_uv(uv: Vec2, angle_deg: f32) -> Vec2 {
    if angle_deg.abs() < 1e-4 {
        return uv;
    }
    let rad = angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let dx = uv.x - 0.5;
    let dy = uv.y - 0.5;
    Vec2::new(dx * c - dy * s + 0.5, dx * s + dy * c + 0.5)
}

fn sample_rgba(img: &RgbaImage, uv: Vec2) -> [f32; 4] {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return [1.0, 0.0, 1.0, 1.0];
    }
    let u = uv.x.rem_euclid(1.0);
    let v = (1.0 - uv.y.rem_euclid(1.0)).clamp(0.0, 0.999999);
    let px = ((u * w as f32) as u32).min(w - 1);
    let py = ((v * h as f32) as u32).min(h - 1);
    let p = img.get_pixel(px, py);
    [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0]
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

/// Projects source texture(s) onto `opts.part`'s UV map using `opts.mode`.
pub fn apply_projection(doc: &mut ModelDocument, opts: &ProjectionOpts) -> Result<ProjectionReport> {
    let part = doc.part(&opts.part).ok_or_else(|| ModelError::not_found(format!("part '{}' not found", opts.part)))?;
    let mesh = doc.evaluate_part_mesh(part);
    let bvh = TriBvh::build(&mesh);

    let load_tex = |idx: usize| -> Result<RgbaImage> {
        let tex = doc.textures.get(idx).ok_or_else(|| ModelError::not_found(format!("texture {idx} not found")))?;
        image::load_from_memory(&tex.png_bytes)
            .map(|i| i.to_rgba8())
            .map_err(|e| ModelError::io(format!("cannot decode texture {idx}: {e}")))
    };

    let primary_img = match &opts.mode {
        ProjectionMode::MultiView { .. } => None,
        _ => Some(load_tex(opts.source_texture)?),
    };
    let view_imgs: Vec<RgbaImage> = match &opts.mode {
        ProjectionMode::MultiView { views, .. } => {
            let mut imgs = Vec::with_capacity(views.len());
            for v in views {
                imgs.push(load_tex(v.texture_index)?);
            }
            imgs
        }
        _ => Vec::new(),
    };

    let w = opts.resolution.clamp(16, 2048);
    let h = w;
    let mut out = ImageBuffer::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    let mut seam_img =
        if opts.preview_seams { Some(ImageBuffer::from_pixel(w, h, Rgba([0, 0, 0, 255]))) } else { None };
    let mut seam_pixels = 0usize;

    for f in mesh.face_ids() {
        let Some(face) = mesh.face(f) else { continue };
        if face.verts.len() < 3 {
            continue;
        }
        let fnrm = mesh.face_normal(f);
        for [i0, i1, i2] in triangulate_polygon_indices(&mesh, &face.verts, fnrm) {
            let vs = [face.verts[i0], face.verts[i1], face.verts[i2]];
            let (Some(p0), Some(p1), Some(p2)) = (mesh.vert(vs[0]), mesh.vert(vs[1]), mesh.vert(vs[2])) else {
                continue;
            };
            let uv0 = face.loops.get(i0).map_or(Vec2::default(), |l| l.uv);
            let uv1 = face.loops.get(i1).map_or(Vec2::default(), |l| l.uv);
            let uv2 = face.loops.get(i2).map_or(Vec2::default(), |l| l.uv);
            let n0 = mesh.vert_normal(vs[0]);
            let n1 = mesh.vert_normal(vs[1]);
            let n2 = mesh.vert_normal(vs[2]);

            let min_x = (uv0.x.min(uv1.x).min(uv2.x) * w as f32).floor().max(0.0) as u32;
            let max_x = (uv0.x.max(uv1.x).max(uv2.x) * w as f32).ceil().min((w - 1) as f32) as u32;
            let min_y = ((1.0 - uv0.y.max(uv1.y).max(uv2.y)) * h as f32).floor().max(0.0) as u32;
            let max_y = ((1.0 - uv0.y.min(uv1.y).min(uv2.y)) * h as f32).ceil().min((h - 1) as f32) as u32;

            for py in min_y..=max_y {
                let tv = 1.0 - (py as f32 + 0.5) / h as f32;
                for px in min_x..=max_x {
                    let tu = (px as f32 + 0.5) / w as f32;
                    let Some([b0, b1, b2]) = bary_2d(Vec2::new(tu, tv), uv0, uv1, uv2) else { continue };
                    let pos = p0.pos * b0 + p1.pos * b1 + p2.pos * b2;
                    let nrm = (n0 * b0 + n1 * b1 + n2 * b2).normalize();

                    let (rgba, is_seam) = match &opts.mode {
                        ProjectionMode::Planar { axis, scale } => {
                            let s = (*scale).max(1e-4);
                            let raw = match axis {
                                Axis::X => Vec2::new(pos.z * s + 0.5, pos.y * s + 0.5),
                                Axis::Y => Vec2::new(pos.x * s + 0.5, pos.z * s + 0.5),
                                Axis::Z => Vec2::new(pos.x * s + 0.5, pos.y * s + 0.5),
                            };
                            (sample_rgba(primary_img.as_ref().unwrap(), rotate_uv(raw, opts.stencil_angle_deg)), false)
                        }
                        ProjectionMode::Cylindrical { axis, scale_v } => {
                            let (a, b, h_coord) = match axis {
                                Axis::X => (pos.z, pos.y, pos.x),
                                Axis::Y => (pos.x, pos.z, pos.y),
                                Axis::Z => (pos.x, pos.y, pos.z),
                            };
                            let u_cyl = b.atan2(a) / std::f32::consts::TAU + 0.5;
                            let v_cyl = h_coord * (*scale_v).max(1e-4) + 0.5;
                            let seam = u_cyl < 0.02 || u_cyl > 0.98;
                            (
                                sample_rgba(
                                    primary_img.as_ref().unwrap(),
                                    rotate_uv(Vec2::new(u_cyl, v_cyl), opts.stencil_angle_deg),
                                ),
                                seam,
                            )
                        }
                        ProjectionMode::Spherical { center } => {
                            let d = (pos - Vec3::new(center[0], center[1], center[2])).normalize();
                            let u_sph = d.z.atan2(d.x) / std::f32::consts::TAU + 0.5;
                            let v_sph = d.y.clamp(-1.0, 1.0).asin() / std::f32::consts::PI + 0.5;
                            let seam = u_sph < 0.02 || u_sph > 0.98;
                            (
                                sample_rgba(
                                    primary_img.as_ref().unwrap(),
                                    rotate_uv(Vec2::new(u_sph, v_sph), opts.stencil_angle_deg),
                                ),
                                seam,
                            )
                        }
                        ProjectionMode::Triplanar { scale, sharpness } => {
                            let s = (*scale).max(1e-4);
                            let sh = (*sharpness).max(0.5);
                            let wx = nrm.x.abs().powf(sh);
                            let wy = nrm.y.abs().powf(sh);
                            let wz = nrm.z.abs().powf(sh);
                            let wsum = (wx + wy + wz).max(1e-6);
                            let (wx, wy, wz) = (wx / wsum, wy / wsum, wz / wsum);
                            let img = primary_img.as_ref().unwrap();
                            let cx =
                                sample_rgba(img, rotate_uv(Vec2::new(pos.z * s, pos.y * s), opts.stencil_angle_deg));
                            let cy =
                                sample_rgba(img, rotate_uv(Vec2::new(pos.x * s, pos.z * s), opts.stencil_angle_deg));
                            let cz =
                                sample_rgba(img, rotate_uv(Vec2::new(pos.x * s, pos.y * s), opts.stencil_angle_deg));
                            let seam = wx.max(wy).max(wz) < 0.72;
                            (
                                [
                                    cx[0] * wx + cy[0] * wy + cz[0] * wz,
                                    cx[1] * wx + cy[1] * wy + cz[1] * wz,
                                    cx[2] * wx + cy[2] * wy + cz[2] * wz,
                                    1.0,
                                ],
                                seam,
                            )
                        }
                        ProjectionMode::MultiView { views, angle_power, check_visibility } => {
                            let mut acc = [0.0f32; 4];
                            let mut wsum = 0.0f32;
                            let mut max_w = 0.0f32;
                            for (vi, view) in views.iter().enumerate() {
                                let vdir =
                                    Vec3::new(view.direction[0], view.direction[1], view.direction[2]).normalize();
                                let facing = (-vdir).dot(nrm).max(0.0);
                                if facing <= 1e-4 {
                                    continue;
                                }
                                if *check_visibility {
                                    let orig = Vec3::new(view.origin[0], view.origin[1], view.origin[2]);
                                    let to_view = orig - pos;
                                    let dist = to_view.length();
                                    if dist > 1e-3 {
                                        let ray_dir = to_view / dist;
                                        if let Some(hit) =
                                            bvh.raycast(pos + nrm * 1e-3, ray_dir, 1e-4, dist - 2e-3, None)
                                            && hit.t < dist - 2e-3
                                        {
                                            continue;
                                        }
                                    }
                                }
                                let w_view = facing.powf((*angle_power).max(0.25));
                                let up = if vdir.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
                                let right = up.cross(vdir).normalize();
                                let cam_up = vdir.cross(right).normalize();
                                let rel = pos - Vec3::new(view.origin[0], view.origin[1], view.origin[2]);
                                let s = view.scale.max(1e-4);
                                let uv = rotate_uv(
                                    Vec2::new(rel.dot(right) * s + 0.5, rel.dot(cam_up) * s + 0.5),
                                    opts.stencil_angle_deg,
                                );
                                let c = sample_rgba(&view_imgs[vi], uv);
                                acc[0] += c[0] * w_view;
                                acc[1] += c[1] * w_view;
                                acc[2] += c[2] * w_view;
                                wsum += w_view;
                                max_w = max_w.max(w_view);
                            }
                            if wsum > 1e-5 {
                                let seam = (max_w / wsum) < 0.75;
                                ([acc[0] / wsum, acc[1] / wsum, acc[2] / wsum, 1.0], seam)
                            } else {
                                ([0.5, 0.5, 0.5, 1.0], false)
                            }
                        }
                    };

                    out.put_pixel(
                        px,
                        py,
                        Rgba([
                            (rgba[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (rgba[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (rgba[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                            255,
                        ]),
                    );
                    if let Some(ref mut si) = seam_img {
                        if is_seam {
                            seam_pixels += 1;
                            si.put_pixel(px, py, Rgba([255, 40, 200, 255]));
                        } else {
                            si.put_pixel(px, py, Rgba([40, 40, 40, 255]));
                        }
                    }
                }
            }
        }
    }

    let tex_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_projected", opts.part),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&out)?,
    });
    if let Some(mat) = doc.materials.get_mut(opts.material) {
        mat.albedo_texture = Some(TextureSlot::Embedded(tex_idx));
    }

    let seam_preview_index = if let Some(si) = seam_img {
        let idx = doc.textures.len();
        doc.textures.push(EmbeddedTexture {
            name: format!("{}_projection_seams", opts.part),
            mime: "image/png".into(),
            png_bytes: encode_rgba_png(&si)?,
        });
        Some(idx)
    } else {
        None
    };

    Ok(ProjectionReport { texture_index: tex_idx, seam_preview_index, seam_pixels })
}
