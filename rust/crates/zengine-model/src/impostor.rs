//! M-94 (multi-view impostor atlas baking for distant objects) &
//! M-96 (environment check: silhouette, scale, PBR material ranges, and detail readability from a game camera).

use image::{ImageBuffer, Rgba};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, triangulate_polygon_indices};
use crate::document::{EmbeddedTexture, ModelDocument, ModelPart, PartRole, TextureSlot};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

// ------------------------------------------------------------------ M-94: Impostor baking

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ImpostorOpts {
    #[serde(default = "default_cols")]
    pub grid_cols: u32,
    #[serde(default = "default_rows")]
    pub grid_rows: u32,
    #[serde(default = "default_tile")]
    pub tile_size: u32,
    #[serde(default = "default_impostor_part")]
    pub output_part: String,
    #[serde(default)]
    pub material: usize,
}

fn default_cols() -> u32 {
    4
}
fn default_rows() -> u32 {
    2
}
fn default_tile() -> u32 {
    64
}
fn default_impostor_part() -> String {
    "Impostor_LOD".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ImpostorReport {
    pub atlas_texture_index: usize,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub views: u32,
    pub filled_pixels: usize,
}

struct RenderTri {
    p: [Vec3; 3],
    n: Vec3,
    color: [f32; 3],
}

fn collect_render_tris(doc: &ModelDocument) -> (Vec<RenderTri>, Vec3, f32) {
    let mut tris = Vec::new();
    let mut mn = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut mx = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);

    for p in &doc.parts {
        if !p.visible || !matches!(p.role, PartRole::Main | PartRole::Lowpoly) {
            continue;
        }
        let mesh = doc.evaluate_part_mesh(p);
        for f in mesh.face_ids() {
            let Some(face) = mesh.face(f) else { continue };
            if face.verts.len() < 3 {
                continue;
            }
            let fnrm = mesh.face_normal(f);
            let col = doc
                .materials
                .get(face.material as usize)
                .map_or([0.75, 0.75, 0.75], |m| [m.base_color[0], m.base_color[1], m.base_color[2]]);
            for [i0, i1, i2] in triangulate_polygon_indices(&mesh, &face.verts, fnrm) {
                let (Some(v0), Some(v1), Some(v2)) =
                    (mesh.vert(face.verts[i0]), mesh.vert(face.verts[i1]), mesh.vert(face.verts[i2]))
                else {
                    continue;
                };
                for &pt in &[v0.pos, v1.pos, v2.pos] {
                    mn = Vec3::new(mn.x.min(pt.x), mn.y.min(pt.y), mn.z.min(pt.z));
                    mx = Vec3::new(mx.x.max(pt.x), mx.y.max(pt.y), mx.z.max(pt.z));
                }
                tris.push(RenderTri { p: [v0.pos, v1.pos, v2.pos], n: fnrm, color: col });
            }
        }
    }
    if tris.is_empty() {
        return (tris, Vec3::ZERO, 1.0);
    }
    let center = (mn + mx) * 0.5;
    let radius = ((mx - mn).length() * 0.5).max(1e-3);
    (tris, center, radius)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_ortho_view(
    tris: &[RenderTri],
    center: Vec3,
    radius: f32,
    yaw_rad: f32,
    pitch_rad: f32,
    tile: u32,
    out: &mut ImageBuffer<Rgba<u8>, Vec<u8>>,
    ox: u32,
    oy: u32,
) -> usize {
    let dir = Vec3::new(pitch_rad.cos() * yaw_rad.sin(), pitch_rad.sin(), pitch_rad.cos() * yaw_rad.cos()).normalize();
    let up_ref = if dir.y.abs() < 0.95 { Vec3::UP } else { Vec3::FORWARD };
    let right = up_ref.cross(dir).normalize();
    let up = dir.cross(right).normalize();
    let light_dir = Vec3::new(0.4, 0.8, 0.5).normalize();

    let mut depth = vec![f32::NEG_INFINITY; (tile * tile) as usize];
    let mut filled = 0usize;
    let scale = 0.45 * tile as f32 / radius;
    let half = tile as f32 * 0.5;

    let project = |p: Vec3| -> Vec3 {
        let rel = p - center;
        Vec3::new(rel.dot(right) * scale + half, half - rel.dot(up) * scale, rel.dot(dir))
    };

    for tri in tris {
        let s0 = project(tri.p[0]);
        let s1 = project(tri.p[1]);
        let s2 = project(tri.p[2]);
        let min_x = s0.x.min(s1.x).min(s2.x).floor().max(0.0) as u32;
        let max_x = s0.x.max(s1.x).max(s2.x).ceil().min((tile - 1) as f32) as u32;
        let min_y = s0.y.min(s1.y).min(s2.y).floor().max(0.0) as u32;
        let max_y = s0.y.max(s1.y).max(s2.y).ceil().min((tile - 1) as f32) as u32;

        let denom = (s1.y - s2.y) * (s0.x - s2.x) + (s2.x - s1.x) * (s0.y - s2.y);
        if denom.abs() < 1e-5 {
            continue;
        }
        let inv = 1.0 / denom;
        let ndl = (tri.n.dot(light_dir).max(0.0) * 0.75 + 0.25).clamp(0.0, 1.0);
        let rgba = Rgba([
            (tri.color[0] * ndl * 255.0).round().clamp(0.0, 255.0) as u8,
            (tri.color[1] * ndl * 255.0).round().clamp(0.0, 255.0) as u8,
            (tri.color[2] * ndl * 255.0).round().clamp(0.0, 255.0) as u8,
            255,
        ]);

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let w0 = ((s1.y - s2.y) * (fx - s2.x) + (s2.x - s1.x) * (fy - s2.y)) * inv;
                let w1 = ((s2.y - s0.y) * (fx - s2.x) + (s0.x - s2.x) * (fy - s2.y)) * inv;
                let w2 = 1.0 - w0 - w1;
                if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                    let z = s0.z * w0 + s1.z * w1 + s2.z * w2;
                    let idx = (py * tile + px) as usize;
                    if z > depth[idx] {
                        if depth[idx] == f32::NEG_INFINITY {
                            filled += 1;
                        }
                        depth[idx] = z;
                        out.put_pixel(ox + px, oy + py, rgba);
                    }
                }
            }
        }
    }
    filled
}

/// Bakes a multi-view impostor atlas and billboard quad part (`M-94`).
pub fn bake_impostor(doc: &mut ModelDocument, opts: &ImpostorOpts) -> Result<ImpostorReport> {
    let (tris, center, radius) = collect_render_tris(doc);
    if tris.is_empty() {
        return Err(ModelError::invalid("impostor bake found no visible geometry"));
    }
    let cols = opts.grid_cols.clamp(1, 16);
    let rows = opts.grid_rows.clamp(1, 16);
    let tile = opts.tile_size.clamp(16, 512);
    let aw = cols * tile;
    let ah = rows * tile;
    let mut atlas = ImageBuffer::from_pixel(aw, ah, Rgba([0, 0, 0, 0]));
    let mut filled_pixels = 0usize;

    for r in 0..rows {
        let pitch = if rows == 1 { 0.0 } else { (r as f32 / (rows - 1) as f32) * 60.0f32.to_radians() };
        for c in 0..cols {
            let yaw = std::f32::consts::TAU * c as f32 / cols as f32;
            filled_pixels +=
                rasterize_ortho_view(&tris, center, radius, yaw, pitch, tile, &mut atlas, c * tile, r * tile);
        }
    }

    let atlas_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_impostor_atlas", doc.name),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&atlas)?,
    });
    if let Some(m) = doc.materials.get_mut(opts.material) {
        m.albedo_texture = Some(TextureSlot::Embedded(atlas_idx));
    }

    // Create billboard quad representing the distant impostor LOD.
    let mut quad = BMesh::new();
    let v0 = quad.add_vert(center + Vec3::new(-radius, -radius, 0.0));
    let v1 = quad.add_vert(center + Vec3::new(radius, -radius, 0.0));
    let v2 = quad.add_vert(center + Vec3::new(radius, radius, 0.0));
    let v3 = quad.add_vert(center + Vec3::new(-radius, radius, 0.0));
    let loops = [
        LoopData { uv: Vec2::new(0.0, 0.0), ..Default::default() },
        LoopData { uv: Vec2::new(1.0 / cols as f32, 0.0), ..Default::default() },
        LoopData { uv: Vec2::new(1.0 / cols as f32, 1.0 / rows as f32), ..Default::default() },
        LoopData { uv: Vec2::new(0.0, 1.0 / rows as f32), ..Default::default() },
    ];
    let _ = quad.add_face(&[v0, v1, v2, v3], Some(&loops), opts.material as u16, false);

    let mut part = ModelPart::new(opts.output_part.clone(), quad);
    part.role = PartRole::Lod(3);
    if let Some(existing) = doc.part_mut(&opts.output_part) {
        *existing = part;
    } else {
        doc.parts.push(part);
    }

    Ok(ImpostorReport {
        atlas_texture_index: atlas_idx,
        atlas_width: aw,
        atlas_height: ah,
        views: cols * rows,
        filled_pixels,
    })
}

// ------------------------------------------------------------------ M-96: Environment check

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EnvCheckOpts {
    #[serde(default = "default_cam_dist")]
    pub camera_distance: f32,
    #[serde(default = "default_fov")]
    pub camera_fov_deg: f32,
    #[serde(default = "default_viewport_h")]
    pub viewport_height_px: u32,
    /// Reference height in meters (e.g. 1.8m human scale) to evaluate relative scale.
    #[serde(default = "default_ref_h")]
    pub reference_height_m: f32,
}

fn default_cam_dist() -> f32 {
    5.0
}
fn default_fov() -> f32 {
    60.0
}
fn default_viewport_h() -> u32 {
    1080
}
fn default_ref_h() -> f32 {
    1.8
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EnvCheckReport {
    pub height_m: f32,
    pub scale_vs_reference: f32,
    pub silhouette_fill_pct: f32,
    pub screen_height_px: f32,
    pub min_part_screen_px: f32,
    pub warnings: Vec<String>,
    pub passed: bool,
}

/// Evaluates silhouette readability, scale, PBR material bounds, and detail size from a game camera (`M-96`).
pub fn check_in_environment(doc: &ModelDocument, opts: &EnvCheckOpts) -> Result<EnvCheckReport> {
    let (tris, center, radius) = collect_render_tris(doc);
    if tris.is_empty() {
        return Err(ModelError::invalid("environment check found no visible geometry"));
    }

    // Compute world height & per-part minimum screen size.
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_part_dim = f32::INFINITY;
    for p in &doc.parts {
        if !p.visible || !matches!(p.role, PartRole::Main | PartRole::Lowpoly) || p.mesh.vert_count() == 0 {
            continue;
        }
        let b = p.mesh.bounds();
        min_y = min_y.min(b.min.y);
        max_y = max_y.max(b.max.y);
        let d = (b.max - b.min).length();
        min_part_dim = min_part_dim.min(d);
    }
    let height_m = (max_y - min_y).max(0.0);
    let scale_vs_reference = height_m / opts.reference_height_m.max(0.01);

    let dist = opts.camera_distance.max(0.2);
    let fov_rad = opts.camera_fov_deg.clamp(15.0, 120.0).to_radians();
    let frustum_h = 2.0 * dist * (fov_rad * 0.5).tan();
    let px_per_m = opts.viewport_height_px.max(120) as f32 / frustum_h.max(1e-4);
    let screen_height_px = height_m * px_per_m;
    let min_part_screen_px = if min_part_dim.is_finite() { min_part_dim * px_per_m } else { 0.0 };

    // Rasterize a 64x64 front silhouette to measure frame fill.
    let tile = 64u32;
    let mut img = ImageBuffer::from_pixel(tile, tile, Rgba([0, 0, 0, 0]));
    let filled = rasterize_ortho_view(&tris, center, radius, 0.0, 0.0, tile, &mut img, 0, 0);
    let silhouette_fill_pct = (filled as f32 / (tile * tile) as f32) * 100.0;

    let mut warnings = Vec::new();
    if height_m < 0.02 || height_m > 200.0 {
        warnings.push(format!("Unusual model height {height_m:.3} m (check unit scale)"));
    }
    if silhouette_fill_pct < 5.0 {
        warnings.push(format!("Thin/sparse silhouette ({silhouette_fill_pct:.1}% coverage)"));
    }
    if min_part_screen_px < 4.0 {
        warnings.push(format!("Sub-pixel detail part ({min_part_screen_px:.1} px at {dist:.1} m)"));
    }
    for m in &doc.materials {
        let luma = 0.2126 * m.base_color[0] + 0.7152 * m.base_color[1] + 0.0722 * m.base_color[2];
        if luma < 0.02 {
            warnings.push(format!("Material '{}' albedo too dark for PBR ({luma:.3})", m.name));
        } else if luma > 0.95 {
            warnings.push(format!("Material '{}' albedo too bright for PBR ({luma:.3})", m.name));
        }
    }

    let passed = warnings.is_empty();
    Ok(EnvCheckReport {
        height_m,
        scale_vs_reference,
        silhouette_fill_pct,
        screen_height_px,
        min_part_screen_px,
        warnings,
        passed,
    })
}
