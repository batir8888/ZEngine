//! M-94 (multi-view impostor baking: grid, cross-card, and hemi-octahedral atlas for distant objects / `InstanceBatch`) &
//! M-96 (environment check: silhouette, scale, PBR material ranges, and detail readability from a game camera).

use image::{ImageBuffer, Rgba};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, triangulate_polygon_indices};
use crate::document::{AlphaMode, EmbeddedTexture, ModelDocument, ModelMaterial, ModelPart, PartRole, TextureSlot};
use crate::pbr::{self, srgb};
use crate::proc_tex::encode_rgba_png;
use crate::{ModelError, Result};

// ------------------------------------------------------------------ M-94: Impostor baking

/// Representation produced by `bake_impostor`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImpostorMode {
    /// Latitude/longitude view grid mapped onto a billboard quad (default M-94 mode).
    #[default]
    Grid,
    /// Orthogonal crossed cutout cards (front + side + optional horizontal canopy card).
    CrossCard,
    /// Upper-hemisphere octahedral atlas mapped onto a billboard quad with `ZENGINE_impostors` metadata.
    Octahedral,
}

/// Metadata recorded in `ModelDocument::designs.impostors` and exported under glTF `extras.ZENGINE_impostors`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImpostorMeta {
    pub mode: ImpostorMode,
    pub part: String,
    pub material: usize,
    pub texture: usize,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub tile_size: u32,
    pub center: [f32; 3],
    pub radius: f32,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub alpha_cutoff: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ImpostorOpts {
    #[serde(default)]
    pub mode: ImpostorMode,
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
    /// Cutout alpha threshold written to the impostor material and used when rasterizing cutout source geometry.
    #[serde(default = "default_cutoff")]
    pub alpha_cutoff: f32,
    /// When `false` (default), creates a dedicated cutout `double_sided` material slot instead of overwriting `material`.
    #[serde(default)]
    pub reuse_material: bool,
    /// Optional explicit LOD index assigned to the output part (`PartRole::Lod(n)`). Defaults to `3`.
    #[serde(default)]
    pub lod_level: Option<u8>,
    /// When `mode == CrossCard`, include a horizontal canopy card for top-down views.
    #[serde(default = "default_true")]
    pub cross_card_horizontal: bool,
}

impl Default for ImpostorOpts {
    fn default() -> Self {
        Self {
            mode: ImpostorMode::Grid,
            grid_cols: default_cols(),
            grid_rows: default_rows(),
            tile_size: default_tile(),
            output_part: default_impostor_part(),
            material: 0,
            alpha_cutoff: default_cutoff(),
            reuse_material: false,
            lod_level: None,
            cross_card_horizontal: true,
        }
    }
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
fn default_cutoff() -> f32 {
    0.45
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ImpostorReport {
    #[serde(default)]
    pub mode: ImpostorMode,
    #[serde(default)]
    pub part_name: String,
    #[serde(default)]
    pub material_index: usize,
    pub atlas_texture_index: usize,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub views: u32,
    pub filled_pixels: usize,
}

struct RenderTri {
    p: [Vec3; 3],
    n: Vec3,
    uv: [Vec2; 3],
    mat: u16,
    color: [f32; 3],
    alpha_mode: AlphaMode,
    alpha_cutoff: f32,
}

fn collect_render_tris(doc: &ModelDocument) -> (Vec<RenderTri>, Vec3, Vec3, Vec3, f32, BTreeSet<u16>) {
    let mut tris = Vec::new();
    let mut used_mats = BTreeSet::new();
    let mut mn = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut mx = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);

    for p in &doc.parts {
        if !p.visible || !matches!(p.role, PartRole::Main | PartRole::Lowpoly) {
            continue;
        }
        let mesh = doc.world_mesh(p, true);
        for f in mesh.face_ids() {
            let Some(face) = mesh.face(f) else { continue };
            if face.verts.len() < 3 {
                continue;
            }
            let fnrm = mesh.face_normal(f);
            let mat = doc.materials.get(face.material as usize);
            let col = mat.map_or([0.75, 0.75, 0.75], |m| [m.base_color[0], m.base_color[1], m.base_color[2]]);
            let alpha_mode = mat.map_or(AlphaMode::Opaque, |m| m.alpha_mode);
            let alpha_cutoff = mat.map_or(0.5, |m| m.alpha_cutoff);
            used_mats.insert(face.material);
            for [i0, i1, i2] in triangulate_polygon_indices(&mesh, &face.verts, fnrm) {
                let (Some(v0), Some(v1), Some(v2)) =
                    (mesh.vert(face.verts[i0]), mesh.vert(face.verts[i1]), mesh.vert(face.verts[i2]))
                else {
                    continue;
                };
                let uv = [face.loops[i0].uv, face.loops[i1].uv, face.loops[i2].uv];
                for &pt in &[v0.pos, v1.pos, v2.pos] {
                    mn = Vec3::new(mn.x.min(pt.x), mn.y.min(pt.y), mn.z.min(pt.z));
                    mx = Vec3::new(mx.x.max(pt.x), mx.y.max(pt.y), mx.z.max(pt.z));
                }
                tris.push(RenderTri {
                    p: [v0.pos, v1.pos, v2.pos],
                    n: fnrm,
                    uv,
                    mat: face.material,
                    color: col,
                    alpha_mode,
                    alpha_cutoff,
                });
            }
        }
    }
    if tris.is_empty() {
        return (tris, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 1.0, used_mats);
    }
    let center = (mn + mx) * 0.5;
    let radius = ((mx - mn).length() * 0.5).max(1e-3);
    (tris, mn, mx, center, radius, used_mats)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_ortho_dir(
    tris: &[RenderTri],
    sources: Option<&pbr::Sources<'_>>,
    center: Vec3,
    radius: f32,
    dir: Vec3,
    tile: u32,
    out: &mut ImageBuffer<Rgba<u8>, Vec<u8>>,
    ox: u32,
    oy: u32,
) -> usize {
    let dir = dir.normalize();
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
        let n_view = if tri.n.dot(dir) < 0.0 { tri.n * -1.0 } else { tri.n };
        let ndl = (n_view.dot(light_dir).max(0.0) * 0.72 + 0.28).clamp(0.0, 1.0);
        let flat_rgba = Rgba([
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
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = s0.z * w0 + s1.z * w1 + s2.z * w2;
                let idx = (py * tile + px) as usize;
                if z <= depth[idx] {
                    continue;
                }
                let rgba = if let Some(src) = sources {
                    let uv = tri.uv[0] * w0 + tri.uv[1] * w1 + tri.uv[2] * w2;
                    let sample = src.sample(tri.mat, uv);
                    match tri.alpha_mode {
                        AlphaMode::Mask if sample.color[3] < tri.alpha_cutoff => continue,
                        AlphaMode::Blend if sample.color[3] < 0.05 => continue,
                        _ => {}
                    }
                    Rgba([
                        srgb((sample.color[0] * ndl).clamp(0.0, 1.0)),
                        srgb((sample.color[1] * ndl).clamp(0.0, 1.0)),
                        srgb((sample.color[2] * ndl).clamp(0.0, 1.0)),
                        255,
                    ])
                } else {
                    flat_rgba
                };
                if depth[idx] == f32::NEG_INFINITY {
                    filled += 1;
                }
                depth[idx] = z;
                out.put_pixel(ox + px, oy + py, rgba);
            }
        }
    }
    filled
}

/// Dilates RGB values into adjacent transparent texels (keeping alpha = 0) so bilinear filtering
/// and mipmaps never bleed black fringes around cutout impostor silhouettes.
fn dilate_tile_edges(img: &mut ImageBuffer<Rgba<u8>, Vec<u8>>, ox: u32, oy: u32, tile: u32, passes: u32) {
    let mut rgb_buf = vec![[0u8; 3]; (tile * tile) as usize];
    let mut alpha_buf = vec![0u8; (tile * tile) as usize];
    for py in 0..tile {
        for px in 0..tile {
            let p = img.get_pixel(ox + px, oy + py);
            let i = (py * tile + px) as usize;
            rgb_buf[i] = [p[0], p[1], p[2]];
            alpha_buf[i] = p[3];
        }
    }
    let mut next_rgb = rgb_buf.clone();
    let mut has_color = alpha_buf.iter().map(|&a| a > 0).collect::<Vec<_>>();
    let mut next_has = has_color.clone();
    for _ in 0..passes {
        for py in 0..tile as i32 {
            for px in 0..tile as i32 {
                let i = (py as u32 * tile + px as u32) as usize;
                if has_color[i] {
                    continue;
                }
                let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let nx = px + dx;
                        let ny = py + dy;
                        if nx < 0 || ny < 0 || nx >= tile as i32 || ny >= tile as i32 {
                            continue;
                        }
                        let ni = (ny as u32 * tile + nx as u32) as usize;
                        if has_color[ni] {
                            sr += rgb_buf[ni][0] as u32;
                            sg += rgb_buf[ni][1] as u32;
                            sb += rgb_buf[ni][2] as u32;
                            n += 1;
                        }
                    }
                }
                if let (Some(r), Some(g), Some(b)) = (sr.checked_div(n), sg.checked_div(n), sb.checked_div(n)) {
                    next_rgb[i] = [r as u8, g as u8, b as u8];
                    next_has[i] = true;
                }
            }
        }
        rgb_buf.copy_from_slice(&next_rgb);
        has_color.copy_from_slice(&next_has);
    }
    for py in 0..tile {
        for px in 0..tile {
            let i = (py * tile + px) as usize;
            if alpha_buf[i] == 0 && has_color[i] {
                img.put_pixel(ox + px, oy + py, Rgba([rgb_buf[i][0], rgb_buf[i][1], rgb_buf[i][2], 0]));
            }
        }
    }
}

/// Decodes a normalized `(u, v)` in `[0, 1]^2` into an upper-hemisphere octahedral direction (`y >= 0`).
pub fn hemi_octahedral_dir(u: f32, v: f32) -> Vec3 {
    let ox = u * 2.0 - 1.0;
    let oy = v * 2.0 - 1.0;
    let x = (ox + oy) * 0.5;
    let z = (ox - oy) * 0.5;
    let y = (1.0 - x.abs() - z.abs()).max(0.0);
    Vec3::new(x, y, z).normalize()
}

fn tile_uv_rect(col: u32, row: u32, cols: u32, rows: u32, aw: u32, ah: u32) -> (f32, f32, f32, f32) {
    let hu = 0.5 / aw as f32;
    let hv = 0.5 / ah as f32;
    let u0 = col as f32 / cols as f32 + hu;
    let u1 = (col + 1) as f32 / cols as f32 - hu;
    let v0 = row as f32 / rows as f32 + hv;
    let v1 = (row + 1) as f32 / rows as f32 - hv;
    (u0, v0, u1, v1)
}

fn ensure_impostor_material(
    doc: &mut ModelDocument,
    name: &str,
    atlas_idx: usize,
    cutoff: f32,
    reuse_material: bool,
    fallback_idx: usize,
) -> usize {
    if reuse_material && let Some(m) = doc.materials.get_mut(fallback_idx) {
        m.albedo_texture = Some(TextureSlot::Embedded(atlas_idx));
        m.alpha_mode = AlphaMode::Mask;
        m.alpha_cutoff = cutoff;
        m.double_sided = true;
        return fallback_idx;
    }
    let mat_name = format!("{name}_Mat");
    let mat = ModelMaterial {
        name: mat_name.clone(),
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness: 0.85,
        metallic: 0.0,
        alpha_mode: AlphaMode::Mask,
        alpha_cutoff: cutoff,
        double_sided: true,
        albedo_texture: Some(TextureSlot::Embedded(atlas_idx)),
        ..Default::default()
    };
    if let Some(idx) = doc.materials.iter().position(|m| m.name == mat_name) {
        doc.materials[idx] = mat;
        idx
    } else {
        let idx = doc.materials.len();
        doc.materials.push(mat);
        idx
    }
}

fn add_billboard_quad(mesh: &mut BMesh, center: Vec3, radius: f32, uv_rect: (f32, f32, f32, f32), mat: u16) {
    let (u0, v_top, u1, v_bot) = uv_rect;
    let v0 = mesh.add_vert(center + Vec3::new(-radius, -radius, 0.0));
    let v1 = mesh.add_vert(center + Vec3::new(radius, -radius, 0.0));
    let v2 = mesh.add_vert(center + Vec3::new(radius, radius, 0.0));
    let v3 = mesh.add_vert(center + Vec3::new(-radius, radius, 0.0));
    let loops = [
        LoopData { uv: Vec2::new(u0, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_top), ..Default::default() },
        LoopData { uv: Vec2::new(u0, v_top), ..Default::default() },
    ];
    let _ = mesh.add_face(&[v0, v1, v2, v3], Some(&loops), mat, false);
}

fn build_cross_card_mesh(
    center: Vec3,
    radius: f32,
    grid: (u32, u32),
    atlas_size: (u32, u32),
    mat: u16,
    include_horizontal: bool,
) -> BMesh {
    let (cols, rows) = grid;
    let (aw, ah) = atlas_size;
    let mut mesh = BMesh::new();
    // Match rasterize_ortho_dir scale (`0.45 * tile / radius` maps full `[-radius/0.45*0.5, +]` onto tile).
    let half_w = radius / 0.9;
    // Front card (XY plane, facing +Z / double-sided).
    let (u0, v_top, u1, v_bot) = tile_uv_rect(0, 0, cols, rows, aw, ah);
    let f0 = mesh.add_vert(center + Vec3::new(-half_w, -half_w, 0.0));
    let f1 = mesh.add_vert(center + Vec3::new(half_w, -half_w, 0.0));
    let f2 = mesh.add_vert(center + Vec3::new(half_w, half_w, 0.0));
    let f3 = mesh.add_vert(center + Vec3::new(-half_w, half_w, 0.0));
    let floops = [
        LoopData { uv: Vec2::new(u0, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_top), ..Default::default() },
        LoopData { uv: Vec2::new(u0, v_top), ..Default::default() },
    ];
    let _ = mesh.add_face(&[f0, f1, f2, f3], Some(&floops), mat, false);

    // Side card (YZ plane, facing +X / double-sided).
    let (u0, v_top, u1, v_bot) = tile_uv_rect(1.min(cols - 1), 0, cols, rows, aw, ah);
    let s0 = mesh.add_vert(center + Vec3::new(0.0, -half_w, -half_w));
    let s1 = mesh.add_vert(center + Vec3::new(0.0, -half_w, half_w));
    let s2 = mesh.add_vert(center + Vec3::new(0.0, half_w, half_w));
    let s3 = mesh.add_vert(center + Vec3::new(0.0, half_w, -half_w));
    let sloops = [
        LoopData { uv: Vec2::new(u0, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_bot), ..Default::default() },
        LoopData { uv: Vec2::new(u1, v_top), ..Default::default() },
        LoopData { uv: Vec2::new(u0, v_top), ..Default::default() },
    ];
    let _ = mesh.add_face(&[s0, s1, s2, s3], Some(&sloops), mat, false);

    // Optional horizontal canopy card (XZ plane at center.y).
    if include_horizontal && rows > 1 {
        let (u0, v_top, u1, v_bot) = tile_uv_rect(0, 1, cols, rows, aw, ah);
        let h0 = mesh.add_vert(center + Vec3::new(-half_w, 0.0, -half_w));
        let h1 = mesh.add_vert(center + Vec3::new(half_w, 0.0, -half_w));
        let h2 = mesh.add_vert(center + Vec3::new(half_w, 0.0, half_w));
        let h3 = mesh.add_vert(center + Vec3::new(-half_w, 0.0, half_w));
        let hloops = [
            LoopData { uv: Vec2::new(u0, v_bot), ..Default::default() },
            LoopData { uv: Vec2::new(u1, v_bot), ..Default::default() },
            LoopData { uv: Vec2::new(u1, v_top), ..Default::default() },
            LoopData { uv: Vec2::new(u0, v_top), ..Default::default() },
        ];
        let _ = mesh.add_face(&[h0, h1, h2, h3], Some(&hloops), mat, false);
    }

    mesh
}

/// Bakes a multi-view impostor atlas (grid, cross-card, or hemi-octahedral) and cutout mesh LOD (`M-94`).
pub fn bake_impostor(doc: &mut ModelDocument, opts: &ImpostorOpts) -> Result<ImpostorReport> {
    let (tris, mn, mx, center, radius, used_mats) = collect_render_tris(doc);
    if tris.is_empty() {
        return Err(ModelError::invalid("impostor bake found no visible geometry"));
    }
    let sources = pbr::Sources::new(doc, used_mats.iter().copied()).ok();
    let tile = opts.tile_size.clamp(16, 512);
    let cutoff = opts.alpha_cutoff.clamp(0.05, 0.95);

    let (cols, rows) = match opts.mode {
        ImpostorMode::Grid => (opts.grid_cols.clamp(1, 16), opts.grid_rows.clamp(1, 16)),
        ImpostorMode::CrossCard => (2, if opts.cross_card_horizontal { 2 } else { 1 }),
        ImpostorMode::Octahedral => (opts.grid_cols.clamp(2, 16), opts.grid_rows.clamp(2, 16)),
    };
    let aw = cols * tile;
    let ah = rows * tile;
    let mut atlas = ImageBuffer::from_pixel(aw, ah, Rgba([0, 0, 0, 0]));
    let mut filled_pixels = 0usize;
    let mut views = 0u32;

    match opts.mode {
        ImpostorMode::Grid => {
            for r in 0..rows {
                let pitch = if rows == 1 { 0.0 } else { (r as f32 / (rows - 1) as f32) * 60.0f32.to_radians() };
                for c in 0..cols {
                    let yaw = std::f32::consts::TAU * c as f32 / cols as f32;
                    let dir = Vec3::new(pitch.cos() * yaw.sin(), pitch.sin(), pitch.cos() * yaw.cos()).normalize();
                    filled_pixels += rasterize_ortho_dir(
                        &tris,
                        sources.as_ref(),
                        center,
                        radius,
                        dir,
                        tile,
                        &mut atlas,
                        c * tile,
                        r * tile,
                    );
                    dilate_tile_edges(&mut atlas, c * tile, r * tile, tile, 2);
                    views += 1;
                }
            }
        }
        ImpostorMode::CrossCard => {
            // Front (+Z), Side (+X), and optional Top (+Y).
            let mut dirs = vec![(0u32, 0u32, Vec3::new(0.0, 0.0, 1.0)), (1, 0, Vec3::new(1.0, 0.0, 0.0))];
            if opts.cross_card_horizontal {
                dirs.push((0, 1, Vec3::new(0.0, 1.0, 0.0)));
            }
            for (c, r, dir) in dirs {
                filled_pixels += rasterize_ortho_dir(
                    &tris,
                    sources.as_ref(),
                    center,
                    radius,
                    dir,
                    tile,
                    &mut atlas,
                    c * tile,
                    r * tile,
                );
                dilate_tile_edges(&mut atlas, c * tile, r * tile, tile, 2);
                views += 1;
            }
        }
        ImpostorMode::Octahedral => {
            for r in 0..rows {
                let v = (r as f32 + 0.5) / rows as f32;
                for c in 0..cols {
                    let u = (c as f32 + 0.5) / cols as f32;
                    let dir = hemi_octahedral_dir(u, v);
                    filled_pixels += rasterize_ortho_dir(
                        &tris,
                        sources.as_ref(),
                        center,
                        radius,
                        dir,
                        tile,
                        &mut atlas,
                        c * tile,
                        r * tile,
                    );
                    dilate_tile_edges(&mut atlas, c * tile, r * tile, tile, 2);
                    views += 1;
                }
            }
        }
    }

    let atlas_idx = doc.textures.len();
    doc.textures.push(EmbeddedTexture {
        name: format!("{}_impostor_atlas", opts.output_part),
        mime: "image/png".into(),
        png_bytes: encode_rgba_png(&atlas)?,
    });

    let mat_idx =
        ensure_impostor_material(doc, &opts.output_part, atlas_idx, cutoff, opts.reuse_material, opts.material);

    let mesh = match opts.mode {
        ImpostorMode::Grid => {
            let mut quad = BMesh::new();
            let rect = tile_uv_rect(0, 0, cols, rows, aw, ah);
            add_billboard_quad(&mut quad, center, radius / 0.9, rect, mat_idx as u16);
            quad
        }
        ImpostorMode::CrossCard => {
            build_cross_card_mesh(center, radius, (cols, rows), (aw, ah), mat_idx as u16, opts.cross_card_horizontal)
        }
        ImpostorMode::Octahedral => {
            // Map default static UVs to the `+Z` horizon tile (`col = cols - 1, row = 0`).
            let mut quad = BMesh::new();
            let rect = tile_uv_rect(cols - 1, 0, cols, rows, aw, ah);
            add_billboard_quad(&mut quad, center, radius / 0.9, rect, mat_idx as u16);
            quad
        }
    };

    let mut part = ModelPart::new(opts.output_part.clone(), mesh);
    part.role = PartRole::Lod(opts.lod_level.unwrap_or(3));
    if let Some(existing) = doc.part_mut(&opts.output_part) {
        *existing = part;
    } else {
        doc.parts.push(part);
    }

    doc.designs.impostors.insert(
        opts.output_part.clone(),
        ImpostorMeta {
            mode: opts.mode,
            part: opts.output_part.clone(),
            material: mat_idx,
            texture: atlas_idx,
            grid_cols: cols,
            grid_rows: rows,
            tile_size: tile,
            center: [center.x, center.y, center.z],
            radius,
            bounds_min: [mn.x, mn.y, mn.z],
            bounds_max: [mx.x, mx.y, mx.z],
            alpha_cutoff: cutoff,
        },
    );

    Ok(ImpostorReport {
        mode: opts.mode,
        part_name: opts.output_part.clone(),
        material_index: mat_idx,
        atlas_texture_index: atlas_idx,
        atlas_width: aw,
        atlas_height: ah,
        views,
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
    let (tris, _mn, _mx, center, radius, used_mats) = collect_render_tris(doc);
    if tris.is_empty() {
        return Err(ModelError::invalid("environment check found no visible geometry"));
    }
    let sources = pbr::Sources::new(doc, used_mats.iter().copied()).ok();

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
    let filled =
        rasterize_ortho_dir(&tris, sources.as_ref(), center, radius, Vec3::new(0.0, 0.0, 1.0), tile, &mut img, 0, 0);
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
        if m.albedo_texture.is_some() {
            continue;
        }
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
