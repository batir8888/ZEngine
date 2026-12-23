//! Lightmaps: static renderers get a rectangle of an atlas sized by their surface area (texels per unit), their
//! triangles are rasterized into it through the lightmap UVs, and every covered texel is a point on a surface the
//! baker gathers light for. After tracing, the noisy bounced light is smoothed (edge-aware) and empty texels next
//! to covered ones take their neighbours' light, so filtering never reads black.

use std::collections::HashMap;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Mesh};
use zengine_core::{Json, ObjectId, files};
use zengine_math::{Mat4, Vec2, Vec3};
use zengine_scene::components::MeshRenderer;
use zengine_scene::{Scene, static_flags};

use crate::unwrap::{Unwrap, unwrap};

/// A static renderer to give a lightmap.
#[derive(Clone)]
pub struct LightmapTarget {
    pub object: ObjectId,
    pub mesh_ref: String,
    pub mesh: Arc<Mesh>,
    pub world: Mat4,
    /// Unity's Scale In Lightmap: more (or fewer) texels than its area gives.
    pub scale: f32,
}

fn strip_hlsl_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                while chars.peek().is_some_and(|&c| c != '\n') {
                    chars.next();
                }
                out.push(' ');
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

fn shader_takes_lightmap(db: &AssetDatabase, shader_ref: &str, cache: &mut HashMap<String, bool>) -> bool {
    if shader_ref == "Unlit" {
        return false;
    }
    if !Material::is_custom_shader(shader_ref) {
        return true;
    }
    if let Some(&cached) = cache.get(shader_ref) {
        return cached;
    }
    let path = db.path_from_ref(shader_ref);
    let takes = if path.is_empty() {
        true
    } else if let Ok(text) = files::read_text_file(db.absolute_path(&path)) {
        if path.to_ascii_lowercase().ends_with(".shadergraph") {
            serde_json::from_str::<Json>(&text).is_ok_and(|j| {
                j.get("subgraph").and_then(Json::as_bool) != Some(true)
                    && j.get("target").and_then(Json::as_str) != Some("Unlit")
            })
        } else {
            strip_hlsl_comments(&text).contains("ZENGINE_TRANSFER_LIGHTMAP")
        }
    } else {
        true
    };
    cache.insert(shader_ref.to_owned(), takes);
    takes
}

/// The renderers of `scene` that get lightmaps: MeshRenderers on objects marked Contribute GI (enabled, active, rigid
/// meshes, Scale In Lightmap above 0) whose material supports lightmaps.
pub fn lightmap_targets(db: &mut AssetDatabase, scene: &Scene) -> Vec<LightmapTarget> {
    let mut out = Vec::new();
    let mut shader_lm: HashMap<String, bool> = HashMap::new();
    for (id, mr) in scene.iter::<MeshRenderer>() {
        let Some(go) = scene.component_owner(id) else { continue };
        let static_gi = scene.get(go).is_some_and(|g| g.static_flags & static_flags::CONTRIBUTE_GI != 0);
        if !static_gi
            || mr.lightmap_scale <= 0.0
            || !scene.component(id).is_some_and(|e| e.enabled)
            || !scene.active_in_hierarchy(go)
        {
            continue;
        }
        if !mr.material.is_empty()
            && let Some(mat) = db.load_material(&mr.material)
            && !shader_takes_lightmap(db, &mat.shader, &mut shader_lm)
        {
            continue;
        }
        let Some(mesh) = db.load_mesh(&mr.mesh) else { continue };
        if mesh.is_skinned() || mesh.indices.is_empty() {
            continue;
        }
        out.push(LightmapTarget {
            object: go,
            mesh_ref: mr.mesh.clone(),
            mesh,
            world: scene.local_to_world(go),
            scale: mr.lightmap_scale,
        });
    }
    out
}

pub use zengine_gi_data::LightmapEntry;

/// A point of a surface a texel stands for.
#[derive(Clone, Copy, Debug)]
pub struct Texel {
    pub atlas: u32,
    pub x: u32,
    pub y: u32,
    pub position: Vec3,
    pub normal: Vec3,
    /// World size of the texel (smoothing distances).
    pub size: f32,
}

/// The atlases, where every renderer is, the UVs of every mesh, and the texels to bake.
pub struct LightmapLayout {
    pub sizes: Vec<[u32; 2]>,
    pub entries: Vec<LightmapEntry>,
    pub unwraps: HashMap<String, Unwrap>,
    pub texels: Vec<Texel>,
}

/// Pixels between rectangles of an atlas (bilinear filtering and dilation stay inside a renderer).
const GAP: u32 = 2;

fn surface_area(mesh: &Mesh, world: &Mat4) -> f32 {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let p = t.map(|i| world.transform_point(mesh.vertices[i as usize].position));
            (p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5
        })
        .sum()
}

/// Lays out lightmaps for `targets`: `texels_per_unit` texels along a world unit, atlases up to `max_size`.
pub fn layout(targets: &[LightmapTarget], texels_per_unit: f32, max_size: u32) -> LightmapLayout {
    let max_size = max_size.clamp(64, 4096);
    // Unwrap each unique mesh in parallel (backlog G-18.2).
    let mut unique_meshes: Vec<(String, &Arc<Mesh>)> = Vec::new();
    let mut seen_meshes: zengine_core::FastSet<&str> = zengine_core::FastSet::default();
    for t in targets {
        if seen_meshes.insert(t.mesh_ref.as_str()) {
            unique_meshes.push((t.mesh_ref.clone(), &t.mesh));
        }
    }
    let unwrapped: Vec<std::sync::Mutex<Option<Unwrap>>> =
        (0..unique_meshes.len()).map(|_| std::sync::Mutex::new(None)).collect();
    if unique_meshes.len() > 1 {
        zengine_platform::JobSystem::get().parallel_for(unique_meshes.len(), |idx| {
            let u = unwrap(unique_meshes[idx].1, 0.01);
            *unwrapped[idx].lock().unwrap_or_else(|e| e.into_inner()) = Some(u);
        });
    } else if let Some((_, mesh)) = unique_meshes.first() {
        *unwrapped[0].lock().unwrap_or_else(|e| e.into_inner()) = Some(unwrap(mesh, 0.01));
    }
    let mut unwraps: HashMap<String, Unwrap> = HashMap::with_capacity(unique_meshes.len());
    for ((mesh_ref, _), slot) in unique_meshes.into_iter().zip(unwrapped) {
        if let Some(u) = slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            unwraps.insert(mesh_ref, u);
        }
    }
    // (target, side in pixels)
    let mut rects: Vec<(usize, u32)> = Vec::with_capacity(targets.len());
    for (i, t) in targets.iter().enumerate() {
        let uw = &unwraps[&t.mesh_ref];
        let area = surface_area(&t.mesh, &t.world);
        // The charts cover `coverage` of the square: the square needs area / coverage texels' worth of space.
        let texels = area / uw.coverage.max(0.05) * (texels_per_unit * t.scale.max(0.0)).powi(2);
        let side = (texels.sqrt().ceil() as u32).clamp(8, max_size - 2 * GAP);
        rects.push((i, side));
    }
    // Shelves, largest first, into as many atlases as it takes.
    rects.sort_by_key(|r| std::cmp::Reverse(r.1));
    let mut sizes: Vec<[u32; 2]> = Vec::new();
    let mut entries: Vec<LightmapEntry> = Vec::new();
    let (mut x, mut y, mut shelf) = (GAP, GAP, 0u32);
    for &(i, side) in &rects {
        if sizes.is_empty() {
            sizes.push([max_size, max_size]);
        }
        if x + side + GAP > max_size {
            x = GAP;
            y += shelf + GAP;
            shelf = 0;
        }
        if y + side + GAP > max_size {
            sizes.push([max_size, max_size]);
            (x, y, shelf) = (GAP, GAP, 0);
        }
        let atlas = sizes.len() as u32 - 1;
        let s = max_size as f32;
        // Half a texel inside the rectangle on each side: texel centres at the chart edges.
        entries.push(LightmapEntry {
            object: targets[i].object,
            mesh_ref: targets[i].mesh_ref.clone(),
            atlas,
            rect: [x, y, side, side],
            scale_offset: [
                (side as f32 - 1.0) / s,
                (side as f32 - 1.0) / s,
                (x as f32 + 0.5) / s,
                (y as f32 + 0.5) / s,
            ],
        });
        x += side + GAP;
        shelf = shelf.max(side);
    }
    // Shrink the last atlas to what it uses (a power of two).
    if let Some(a) = sizes.len().checked_sub(1) {
        let used = entries
            .iter()
            .filter(|e| e.atlas as usize == a)
            .map(|e| (e.rect[0] + e.rect[2]).max(e.rect[1] + e.rect[3]) + GAP)
            .max()
            .unwrap_or(0);
        let side = used.next_power_of_two().clamp(64, max_size);
        if side < sizes[a][0] {
            let k = sizes[a][0] as f32 / side as f32;
            sizes[a] = [side, side];
            for e in entries.iter_mut().filter(|e| e.atlas as usize == a) {
                for v in &mut e.scale_offset {
                    *v *= k;
                }
            }
        }
    }
    let target_by_obj: zengine_core::FastMap<ObjectId, usize> =
        targets.iter().enumerate().map(|(i, t)| (t.object, i)).collect();
    // Rasterize entries in parallel into per-entry buffers, then concatenate in deterministic `entries` order (G-18.2).
    let texels = if entries.len() > 1 {
        let per_entry: Vec<std::sync::Mutex<Vec<Texel>>> =
            (0..entries.len()).map(|_| std::sync::Mutex::new(Vec::new())).collect();
        zengine_platform::JobSystem::get().parallel_for(entries.len(), |idx| {
            let e = &entries[idx];
            let t = &targets[target_by_obj[&e.object]];
            let mut local = Vec::new();
            rasterize(t, &unwraps[&t.mesh_ref], e, sizes[e.atlas as usize], &mut local);
            *per_entry[idx].lock().unwrap_or_else(|e| e.into_inner()) = local;
        });
        let total: usize = per_entry.iter().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).len()).sum();
        let mut flat = Vec::with_capacity(total);
        for slot in per_entry {
            flat.extend(slot.into_inner().unwrap_or_else(|e| e.into_inner()));
        }
        flat
    } else {
        let mut flat = Vec::new();
        for e in &entries {
            let t = &targets[target_by_obj[&e.object]];
            rasterize(t, &unwraps[&t.mesh_ref], e, sizes[e.atlas as usize], &mut flat);
        }
        flat
    };
    LightmapLayout { sizes, entries, unwraps, texels }
}

/// The texels of renderer `t` in its rectangle: pixel centres inside its triangles (in lightmap UVs).
fn rasterize(t: &LightmapTarget, uw: &Unwrap, e: &LightmapEntry, size: [u32; 2], out: &mut Vec<Texel>) {
    let normal_m = t.world.inverse().transposed();
    // Size the coverage bitmask to this renderer's rectangle (+1px guard band) instead of the entire atlas (G-18.2).
    let bx = e.rect[0].saturating_sub(1);
    let by = e.rect[1].saturating_sub(1);
    let max_x = (e.rect[0] + e.rect[2]).min(size[0].saturating_sub(1));
    let max_y = (e.rect[1] + e.rect[3]).min(size[1].saturating_sub(1));
    let bw = (max_x - bx + 1) as usize;
    let bh = (max_y - by + 1) as usize;
    let mut covered = vec![0u64; (bw * bh).div_ceil(64)];
    let so = e.scale_offset;
    let to_px = |uv: Vec2| Vec2::new((uv.x * so[0] + so[2]) * size[0] as f32, (uv.y * so[1] + so[3]) * size[1] as f32);
    for tri in uw.indices.as_chunks::<3>().0 {
        let v = tri.map(|i| (uw.uv2[i as usize], &t.mesh.vertices[uw.remap[i as usize] as usize]));
        let px = v.map(|(uv, _)| to_px(uv));
        let wp = v.map(|(_, vx)| t.world.transform_point(vx.position));
        let wn = v.map(|(_, vx)| normal_m.transform_dir(vx.normal));
        let geo = (wp[1] - wp[0]).cross(wp[2] - wp[0]);
        let texel_area = {
            let a2 = ((px[1].x - px[0].x) * (px[2].y - px[0].y) - (px[2].x - px[0].x) * (px[1].y - px[0].y)).abs();
            if a2 < 1e-9 { continue } else { geo.length() / a2 }
        };
        let (lo_x, hi_x) =
            (px.iter().map(|p| p.x).fold(f32::MAX, f32::min), px.iter().map(|p| p.x).fold(f32::MIN, f32::max));
        let (lo_y, hi_y) =
            (px.iter().map(|p| p.y).fold(f32::MAX, f32::min), px.iter().map(|p| p.y).fold(f32::MIN, f32::max));
        let d = (px[1].x - px[0].x) * (px[2].y - px[0].y) - (px[2].x - px[0].x) * (px[1].y - px[0].y);
        let y0 = (lo_y.floor().max(0.0) as u32).max(by);
        let y1 = (hi_y.ceil().min(size[1] as f32 - 1.0) as u32).min(max_y);
        let x0 = (lo_x.floor().max(0.0) as u32).max(bx);
        let x1 = (hi_x.ceil().min(size[0] as f32 - 1.0) as u32).min(max_x);
        if y0 > y1 || x0 > x1 {
            continue;
        }
        for y in y0..=y1 {
            let row_bit = (y - by) as usize * bw;
            for x in x0..=x1 {
                let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w1 = ((c.x - px[0].x) * (px[2].y - px[0].y) - (px[2].x - px[0].x) * (c.y - px[0].y)) / d;
                let w2 = ((px[1].x - px[0].x) * (c.y - px[0].y) - (c.x - px[0].x) * (px[1].y - px[0].y)) / d;
                let w0 = 1.0 - w1 - w2;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let bit = row_bit + (x - bx) as usize;
                let mask = 1u64 << (bit & 63);
                if covered[bit >> 6] & mask != 0 {
                    continue;
                }
                covered[bit >> 6] |= mask;
                let mut n = (wn[0] * w0 + wn[1] * w1 + wn[2] * w2).normalize();
                if !n.x.is_finite() || n.length() < 0.5 {
                    n = geo.normalize();
                }
                out.push(Texel {
                    atlas: e.atlas,
                    x,
                    y,
                    position: wp[0] * w0 + wp[1] * w1 + wp[2] * w2,
                    normal: n,
                    size: texel_area.sqrt(),
                });
            }
        }
    }
}

/// Edge-aware 3x3 firefly rejection: clamps isolated single-texel Monte Carlo spikes that exceed the local
/// same-surface median by more than 4x (plus 0.5 floor), while preserving real bright patches (e.g. a lamp near
/// a ceiling where neighboring texels are also bright).
fn despike_fireflies(size: [u32; 2], light: &mut [[f32; 3]], valid: &[bool], points: &[Option<(Vec3, Vec3, f32)>]) {
    let (w, h) = (size[0] as i32, size[1] as i32);
    let src = light.to_vec();
    let (wu, hu) = (w as usize, h as usize);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(hu / 32).max(1);
    if threads <= 1 {
        despike_rows(0, hu, w, h, &src, valid, points, light);
    } else {
        let rows_per = hu.div_ceil(threads);
        std::thread::scope(|scope| {
            for (ti, chunk) in light.chunks_mut(rows_per * wu).enumerate() {
                let y0 = ti * rows_per;
                let y1 = (y0 + chunk.len() / wu).min(hu);
                let src_ref = &src;
                scope.spawn(move || {
                    despike_rows(y0, y1, w, h, src_ref, valid, points, chunk);
                });
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn despike_rows(
    y0: usize,
    y1: usize,
    w: i32,
    h: i32,
    src: &[[f32; 3]],
    valid: &[bool],
    points: &[Option<(Vec3, Vec3, f32)>],
    out: &mut [[f32; 3]],
) {
    let wu = w as usize;
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let mut nbrs = [0.0f32; 8];
    for yu in y0..y1 {
        let y = yu as i32;
        let row = (y * w) as usize;
        let out_row = &mut out[(yu - y0) * wu..(yu - y0 + 1) * wu];
        for x in 0..w {
            let i = row + x as usize;
            let Some((p, n, s)) = points[i].filter(|_| valid[i]) else { continue };
            let self_l = luma(src[i]);
            if self_l <= 0.5 {
                continue;
            }
            let max_dist2 = (4.0 * s.max(1e-4)).powi(2);
            let mut count = 0usize;
            for dy in -1..=1 {
                let qy = y + dy;
                if qy < 0 || qy >= h {
                    continue;
                }
                let qrow = (qy * w) as usize;
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let qx = x + dx;
                    if qx < 0 || qx >= w {
                        continue;
                    }
                    let j = qrow + qx as usize;
                    let Some((q, m, _)) = points[j].filter(|_| valid[j]) else { continue };
                    let d = q - p;
                    if n.dot(m) > 0.7 && d.dot(d) <= max_dist2 {
                        nbrs[count] = luma(src[j]);
                        count += 1;
                    }
                }
            }
            if count >= 4 {
                let slice = &mut nbrs[..count];
                slice.sort_by(f32::total_cmp);
                let med = slice[count / 2];
                let cap = (med * 4.0).max(med + 0.5);
                if self_l > cap {
                    let scale = cap / self_l;
                    out_row[x as usize] = [src[i][0] * scale, src[i][1] * scale, src[i][2] * scale];
                }
            }
        }
    }
}

/// Edge-aware smoothing of a lightmap's bounced light (firefly despike + 5x5 by distance, normal and position).
/// `light` / `valid` are row-major `size`; `points` has the position, normal and texel size of each covered texel.
pub fn smooth(size: [u32; 2], light: &mut [[f32; 3]], valid: &[bool], points: &[Option<(Vec3, Vec3, f32)>]) {
    despike_fireflies(size, light, valid, points);
    let (w, h) = (size[0] as i32, size[1] as i32);
    let src = light.to_vec();
    // Precompute the constant 5x5 spatial Gaussian kernel `exp(-(dx^2 + dy^2) / 4.5)`.
    let mut wd_lut = [[0.0f32; 5]; 5];
    for dy in -2i32..=2 {
        for dx in -2i32..=2 {
            wd_lut[(dy + 2) as usize][(dx + 2) as usize] = (-((dx * dx + dy * dy) as f32) / 4.5).exp();
        }
    }
    let wu = w as usize;
    let hu = h as usize;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(hu / 16).max(1);
    if threads <= 1 {
        smooth_rows(0, hu, w, h, &wd_lut, &src, valid, points, light);
    } else {
        let rows_per = hu.div_ceil(threads);
        std::thread::scope(|scope| {
            for (ti, chunk) in light.chunks_mut(rows_per * wu).enumerate() {
                let y0 = ti * rows_per;
                let y1 = (y0 + chunk.len() / wu).min(hu);
                let src_ref = &src;
                let wd_ref = &wd_lut;
                scope.spawn(move || {
                    smooth_rows(y0, y1, w, h, wd_ref, src_ref, valid, points, chunk);
                });
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn smooth_rows(
    y0: usize,
    y1: usize,
    w: i32,
    h: i32,
    wd_lut: &[[f32; 5]; 5],
    src: &[[f32; 3]],
    valid: &[bool],
    points: &[Option<(Vec3, Vec3, f32)>],
    out: &mut [[f32; 3]],
) {
    let wu = w as usize;
    for yu in y0..y1 {
        let y = yu as i32;
        let row = &mut out[(yu - y0) * wu..(yu - y0 + 1) * wu];
        for x in 0..w {
            let i = (y * w + x) as usize;
            let Some((p, n, s)) = points[i].filter(|_| valid[i]) else { continue };
            let denom = 2.0 * s.max(1e-4);
            let inv_denom2 = 1.0 / (denom * denom);
            let mut acc = [0.0f32; 3];
            let mut wsum = 0.0;
            for dy in -2..=2 {
                let qy = y + dy;
                if qy < 0 || qy >= h {
                    continue;
                }
                let wd_row = &wd_lut[(dy + 2) as usize];
                let qy_base = (qy * w) as usize;
                for dx in -2..=2 {
                    let qx = x + dx;
                    if qx < 0 || qx >= w {
                        continue;
                    }
                    let j = qy_base + qx as usize;
                    let Some((q, m, _)) = points[j].filter(|_| valid[j]) else { continue };
                    let wd = wd_row[(dx + 2) as usize];
                    let wn = n.dot(m).max(0.0).powi(8);
                    let diff = q - p;
                    let wp = (-(diff.dot(diff) * inv_denom2)).exp();
                    let wgt = wd * wn * wp;
                    for k in 0..3 {
                        acc[k] += src[j][k] * wgt;
                    }
                    wsum += wgt;
                }
            }
            if wsum > 0.0 {
                let inv_w = 1.0 / wsum;
                row[x as usize] = [acc[0] * inv_w, acc[1] * inv_w, acc[2] * inv_w];
            }
        }
    }
}

/// Empty texels next to covered ones take their neighbours' average (3 rings): bilinear filtering at chart
/// edges never reads black.
pub fn dilate(size: [u32; 2], light: &mut [[f32; 3]], valid: &mut [bool]) {
    dilate_rings(size, light, valid, 3);
}

/// Runs `rings` passes of 8-neighbor dilation.
pub fn dilate_rings(size: [u32; 2], light: &mut [[f32; 3]], valid: &mut [bool], rings: usize) {
    let (w, h) = (size[0] as i32, size[1] as i32);
    let wu = w as usize;
    let hu = h as usize;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(hu / 32).max(1);
    let mut scratch_light = light.to_vec();
    let mut scratch_valid = valid.to_vec();
    for _ in 0..rings {
        scratch_light.copy_from_slice(light);
        scratch_valid.copy_from_slice(valid);
        let cur: &[[f32; 3]] = &scratch_light;
        let was: &[bool] = &scratch_valid;
        if threads <= 1 {
            dilate_rows(0, hu, w, h, cur, was, light, valid);
        } else {
            let rows_per = hu.div_ceil(threads);
            std::thread::scope(|scope| {
                for (ti, (lchunk, vchunk)) in
                    light.chunks_mut(rows_per * wu).zip(valid.chunks_mut(rows_per * wu)).enumerate()
                {
                    let y0 = ti * rows_per;
                    let y1 = (y0 + lchunk.len() / wu).min(hu);
                    scope.spawn(move || {
                        dilate_rows(y0, y1, w, h, cur, was, lchunk, vchunk);
                    });
                }
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dilate_rows(
    y0: usize,
    y1: usize,
    w: i32,
    h: i32,
    cur: &[[f32; 3]],
    was: &[bool],
    light_out: &mut [[f32; 3]],
    valid_out: &mut [bool],
) {
    let wu = w as usize;
    for yu in y0..y1 {
        let y = yu as i32;
        let lrow = &mut light_out[(yu - y0) * wu..(yu - y0 + 1) * wu];
        let vrow = &mut valid_out[(yu - y0) * wu..(yu - y0 + 1) * wu];
        for x in 0..w {
            let i = (y * w + x) as usize;
            if was[i] {
                continue;
            }
            let mut acc = [0.0f32; 3];
            let mut n = 0;
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                let (qx, qy) = (x + dx, y + dy);
                if qx < 0 || qy < 0 || qx >= w || qy >= h {
                    continue;
                }
                let j = (qy * w + qx) as usize;
                if was[j] {
                    for k in 0..3 {
                        acc[k] += cur[j][k];
                    }
                    n += 1;
                }
            }
            if n > 0 {
                let inv = 1.0 / n as f32;
                lrow[x as usize] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                vrow[x as usize] = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_removes_isolated_fireflies_and_keeps_bright_spots() {
        let size = [9u32, 9u32];
        let n = (size[0] * size[1]) as usize;
        let valid = vec![true; n];
        let points: Vec<Option<(Vec3, Vec3, f32)>> = (0..n)
            .map(|i| {
                let x = (i % 9) as f32 * 0.1;
                let y = (i / 9) as f32 * 0.1;
                Some((Vec3::new(x, 0.0, y), Vec3::UP, 0.1))
            })
            .collect();

        // 1. Single-texel firefly of 100.0 on a 0.5 flat surface is clamped before 5x5 smoothing.
        let mut firefly = vec![[0.5f32; 3]; n];
        firefly[4 * 9 + 4] = [100.0, 100.0, 100.0];
        smooth(size, &mut firefly, &valid, &points);
        assert!(firefly[4 * 9 + 4][0] < 1.2, "isolated firefly was not suppressed: {}", firefly[4 * 9 + 4][0]);

        // 2. Real 3x3 bright lamp patch (10.0) is left completely untouched by despike_fireflies (median is 10.0).
        let mut patch = vec![[0.5f32; 3]; n];
        for y in 3..=5 {
            for x in 3..=5 {
                patch[y * 9 + x] = [10.0, 10.0, 10.0];
            }
        }
        despike_fireflies(size, &mut patch, &valid, &points);
        assert!((patch[4 * 9 + 4][0] - 10.0).abs() < 1e-5, "real bright spot was clamped: {}", patch[4 * 9 + 4][0]);
        smooth(size, &mut patch, &valid, &points);
        assert!(
            patch[4 * 9 + 4][0] > 5.0,
            "real bright spot dimmed too much after 5x5 smooth: {}",
            patch[4 * 9 + 4][0]
        );
    }
}
