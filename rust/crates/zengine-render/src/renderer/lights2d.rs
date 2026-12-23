//! 2D lights (FR-GFX-16): the Light2D components of a view as the light list of the sprite shader (b5), the cookies
//! of sprite lights and the shadow maps of point lights. A shadow map row holds, per angle around its light, the
//! distance to the nearest ShadowCaster2D edge (over the light's outer radius) and that caster's id; it is made on
//! the CPU from the casters' polygons.

use std::f32::consts::{PI, TAU};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bytemuck::Zeroable;
use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Frustum, Mat4, Vec2, Vec3};
use zengine_scene::components::{Light2DType, SpriteRenderer};

use super::ViewParams;
use super::sprite_quads::SpriteQuads;
use super::world::{RenderWorld, WorldLight2d};
use crate::cb::{
    self, LIGHT2D_COOKIE_SLOTS, LIGHT2D_POLY_TEX_WIDTH, LIGHT2D_TEXELS_PER_LIGHT, Light2dCb, SpriteLitVertex,
};

/// World-space shadow caster with precomputed AABB `[min_x, min_y, max_x, max_y]` for O(1) light-circle culling.
struct Caster2dBounded {
    id: f32,
    aabb: [f32; 4],
    poly: Vec<Vec2>,
}

type ShadowRowKey = (u32, u32, u32);
type ShadowRowMiss = (usize, ShadowRowKey, Vec2, f32);

/// Persistent static-frame cache for 2D polar shadow rows (backlog G-15.3).
#[derive(Default)]
pub(crate) struct Lights2dCache {
    casters_hash: u64,
    rows: FastMap<ShadowRowKey, Vec<[f32; 2]>>,
}

/// Angle bins of a shadow map row.
pub(super) const SHADOW_BINS: u32 = 512;
/// Distinct cookie texture slots in one view (lights sharing the same cookie reuse a slot).
pub(super) const COOKIE_SLOTS: usize = LIGHT2D_COOKIE_SLOTS;
/// Sprite light cookies are sized at this many pixels per world unit (Unity's default for sprites).
const COOKIE_PIXELS_PER_UNIT: f32 = 100.0;

/// The 2D lighting of a view, with the texture views `V` of a backend.
pub(super) struct Lights2dFrame<V> {
    pub cb: Light2dCb,
    /// Per-light data rows (`LIGHT2D_TEXELS_PER_LIGHT` float4s per light, uploaded to `t25` Rgba32Float).
    pub light_data: Vec<[f32; 4]>,
    pub light_count: u32,
    pub light_data_view: Option<V>,
    /// Freeform polygon world-XY points (padded to a multiple of `LIGHT2D_POLY_TEX_WIDTH`, uploaded to `t26` Rg32Float).
    pub poly_points: Vec<[f32; 2]>,
    pub poly_rows: u32,
    pub poly_view: Option<V>,
    pub cookies: [Option<V>; COOKIE_SLOTS],
    /// Flattened shadow map rows (`row_count * SHADOW_BINS` texels, uploaded directly without `concat()`, G-15.3).
    pub rows: Vec<[f32; 2]>,
    pub row_count: u32,
    pub shadow: Option<V>,
    /// The caster id of each object whose ShadowCaster2D does not shadow itself.
    pub no_self_shadow: FastMap<ObjectId, f32>,
    /// Additive volumetric light beam quads (6 vertices per volumetric light; `axis.x = light index`,
    /// `axis.y = volume_intensity`, `axis.z = shadow_volume_intensity`).
    pub volumetric_verts: Vec<SpriteLitVertex>,
    /// World-XY occluder line segments `[ax, ay, bx, by]` for screen-space 2D Radiance Cascades (empty unless enabled).
    pub occluder_segments: Vec<[f32; 4]>,
    /// Resolved screen-space 2D Radiance Cascades GI texture (`t36`), if enabled and computed.
    pub rc2d_gi: Option<V>,
}

/// Sets bit `layer` of a mask with 8 bits per float.
fn set_bit(mask: &mut [f32; 4], layer: usize) {
    if layer < 32 {
        let c = &mut mask[layer / 8];
        *c = ((*c as u32) | 1 << (layer % 8)) as f32;
    }
}

/// Local bounding rectangle `[x0, y0, x1, y1]` of a sprite in world units before scaling.
pub(super) fn sprite_rect(tex: Option<&Arc<Texture>>, sp: &SpriteRenderer) -> [f32; 4] {
    zengine_assets::resolve_sprite_metrics(tex.map(Arc::as_ref), sp).local_rect
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Precomputed unit direction vectors `(cos(phi), sin(phi))` for all `SHADOW_BINS` angle bins.
fn shadow_bin_dirs() -> &'static [[f32; 2]; SHADOW_BINS as usize] {
    static DIRS: std::sync::OnceLock<[[f32; 2]; SHADOW_BINS as usize]> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        let n = SHADOW_BINS as usize;
        std::array::from_fn(|bin| {
            let phi = ((bin as f32 + 0.5) / n as f32 - 0.5) * TAU;
            let (s, c) = phi.sin_cos();
            [c, s]
        })
    })
}

/// Distance along the ray from the origin in unit direction `dir` to segment a-b (None when it misses).
#[inline]
fn ray_segment_dir(dir: Vec2, a: Vec2, b: Vec2) -> Option<f32> {
    let e = b - a;
    let denom = cross(dir, e);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = cross(a, e) / denom;
    let s = cross(a, dir) / denom;
    (t >= 0.0 && (-1e-4..=1.0 + 1e-4).contains(&s)).then_some(t)
}

/// Squared distance from the origin to segment a-b (avoids per-edge `sqrt`, backlog G-15.3).
#[inline]
fn segment_distance_sq(a: Vec2, b: Vec2) -> f32 {
    let e = b - a;
    let t = (-(a.x * e.x + a.y * e.y) / (e.x * e.x + e.y * e.y).max(1e-12)).clamp(0.0, 1.0);
    let p = a + e * t;
    p.x * p.x + p.y * p.y
}

fn point_in_polygon(p: Vec2, poly: &[Vec2]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn poly_aabb(poly: &[Vec2]) -> [f32; 4] {
    let (mut min_x, mut min_y, mut max_x, mut max_y) =
        (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in poly {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    [min_x, min_y, max_x, max_y]
}

fn fill_shadow_row_bounded(light: Vec2, outer: f32, casters: &[Caster2dBounded], row: &mut [[f32; 2]]) {
    let n = row.len();
    row.fill([2.0f32, 0.0]);
    let inv_outer = 1.0 / outer.max(1e-4);
    let outer_sq = outer * outer;
    let (lmin_x, lmin_y, lmax_x, lmax_y) = (light.x - outer, light.y - outer, light.x + outer, light.y + outer);
    let dirs = shadow_bin_dirs();
    let n_f = n as f32;
    let n_i = n as i64;
    for caster in casters {
        let [cmin_x, cmin_y, cmax_x, cmax_y] = caster.aabb;
        if cmax_x < lmin_x || cmin_x > lmax_x || cmax_y < lmin_y || cmin_y > lmax_y {
            continue;
        }
        let poly = &caster.poly;
        if poly.len() < 2
            || (poly.len() > 2
                && light.x >= cmin_x
                && light.x <= cmax_x
                && light.y >= cmin_y
                && light.y <= cmax_y
                && point_in_polygon(light, poly))
        {
            continue;
        }
        let id = caster.id;
        for i in 0..poly.len() {
            let (pa, pb) = (poly[i], poly[(i + 1) % poly.len()]);
            if pa.x.max(pb.x) < lmin_x || pa.x.min(pb.x) > lmax_x || pa.y.max(pb.y) < lmin_y || pa.y.min(pb.y) > lmax_y
            {
                continue;
            }
            let (a, b) = (pa - light, pb - light);
            if segment_distance_sq(a, b) > outer_sq {
                continue;
            }
            let (ta, tb) = (a.y.atan2(a.x), b.y.atan2(b.x));
            let mut delta = tb - ta;
            if delta > PI {
                delta -= TAU;
            } else if delta < -PI {
                delta += TAU;
            }
            // Bins over the edge's angular span (from either end, across the -pi / pi seam).
            let start = if delta >= 0.0 { ta } else { tb };
            let u0 = (start / TAU + 0.5) * n_f;
            let u1 = u0 + delta.abs() / TAU * n_f;
            for k in u0.floor() as i64..=u1.ceil() as i64 {
                let bin = k.rem_euclid(n_i) as usize;
                let [cx, sy] = dirs[bin];
                if let Some(t) = ray_segment_dir(Vec2::new(cx, sy), a, b) {
                    let d = t * inv_outer;
                    if d < row[bin][0] {
                        row[bin] = [d, id];
                    }
                }
            }
        }
    }
}

/// The 2D lights of a view (unlimited count via data textures: global lights first, then nearest to the camera
/// of those in view), their cookies, shadow maps, and volumetric light quads; None without any enabled Light2D.
/// `cookie` gives a texture's view.
pub(super) fn gather_lights2d<V>(
    db: &mut AssetDatabase,
    world: &RenderWorld,
    vp: &ViewParams<'_>,
    frustum: &Frustum,
    sprites: &mut SpriteQuads,
    mut cookie: impl FnMut(&Arc<Texture>) -> Option<V>,
) -> Option<Lights2dFrame<V>> {
    let mut lights: Vec<(f32, &WorldLight2d, Option<Vec<Vec2>>, f32)> = Vec::new();
    for entry in &world.lights_2d {
        let l = &entry.light;
        let pos = entry.pos;
        match l.light_type {
            t if t == Light2DType::Global as i32 => {
                lights.push((-1.0, entry, None, 0.0));
            }
            t if t == Light2DType::Point as i32 => {
                let reach = l.outer_radius.max(0.0);
                if !frustum.intersects_sphere(pos, reach) {
                    continue;
                }
                lights.push(((pos - vp.camera_pos).length(), entry, None, reach));
            }
            t if t == Light2DType::Freeform as i32 => {
                let origin = entry.world.transform_point(Vec3::ZERO);
                let o = Vec2::new(origin.x, origin.y);
                let pts: Vec<Vec2> = l
                    .points()
                    .iter()
                    .map(|p| {
                        let w = entry.world.transform_point(Vec3::new(p[0], p[1], 0.0));
                        Vec2::new(w.x, w.y)
                    })
                    .collect();
                if pts.len() < 3 {
                    continue;
                }
                let falloff = l.shape_light_falloff_size.max(0.0);
                let reach = pts.iter().map(|p| (p.x - o.x).hypot(p.y - o.y)).fold(0.0f32, f32::max) + falloff;
                if !frustum.intersects_sphere(origin, reach) {
                    continue;
                }
                lights.push(((pos - vp.camera_pos).length(), entry, Some(pts), reach));
            }
            _ => {
                // Sprite light: cookie size resolved below.
                lights.push(((pos - vp.camera_pos).length(), entry, None, 0.0));
            }
        }
    }
    if lights.is_empty() {
        return None;
    }
    lights.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Practical GPU texture height cap (8192 lights per view).
    lights.truncate(8192);

    let mut f = Light2dCb::zeroed();
    let mut cookies: [Option<V>; COOKIE_SLOTS] = [const { None }; COOKIE_SLOTS];
    let mut cookie_ptrs: [usize; COOKIE_SLOTS] = [0; COOKIE_SLOTS];
    let mut slots = 0usize;
    let (casters, casters_hash, no_self_shadow) = shadow_casters_2d(db, world, sprites);
    let mut shadow_requests: Vec<(Vec2, f32)> = Vec::new();
    let mut light_data: Vec<[f32; 4]> = Vec::with_capacity(lights.len() * LIGHT2D_TEXELS_PER_LIGHT as usize);
    let mut poly_points: Vec<[f32; 2]> = Vec::new();
    let mut volumetric_verts: Vec<SpriteLitVertex> = Vec::new();
    let mut light_count = 0u32;
    let layer_map: FastMap<&str, i32> =
        vp.sorting_layers.iter().enumerate().map(|(i, s)| (s.as_str(), i as i32 + 1)).collect();

    for (_, entry, pre_pts, pre_reach) in lights {
        let (world_mat, l) = (entry.world, &entry.light);
        let origin = world_mat.transform_point(Vec3::ZERO);
        let axis = |v: Vec3| {
            let a = world_mat.transform_point(v) - origin;
            (Vec2::new(a.x, a.y), Vec3::new(a.x, a.y, 0.0).length())
        };
        let (right, right_len) = axis(Vec3::RIGHT);
        let (up, _) = axis(Vec3::UP);
        let c = l.color;
        let lin = [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b)];
        let mut color4 = [lin[0] * l.intensity, lin[1] * l.intensity, lin[2] * l.intensity, -1.0];
        let height = if l.normal_map_quality == 2 { 0.0 } else { l.normal_map_distance.max(0.01) };
        let pos4 = [origin.x, origin.y, height, l.light_type as f32];
        let mut shape4 = [0.0f32; 4];
        let mut dir4 = [0.0f32; 4];
        let bound_radius;
        let mut vol_bounds: Option<[f32; 4]> = None; // [x0, y0, x1, y1] in world XY

        let mut mask = [0.0f32; 4];
        let all = l.target_sorting_layers.trim();
        if all.is_empty() || all.eq_ignore_ascii_case("All") {
            mask = [255.0; 4];
        } else {
            for name in l.target_sorting_layers.split(',') {
                let idx = layer_map.get(name.trim()).copied().unwrap_or(0) as usize;
                set_bit(&mut mask, idx);
            }
        }
        let want_shadows = (l.shadows_enabled && l.shadow_intensity > 0.0)
            || (l.volumetric_enabled && l.shadow_volume_intensity > 0.0);

        match l.light_type {
            t if t == Light2DType::Point as i32 => {
                let outer = l.outer_radius.max(0.001);
                let inner = l.inner_radius.clamp(0.0, outer);
                let (mut ci, mut co) = (-2.0, -2.0);
                if l.outer_angle < 359.9 {
                    let outer_a = l.outer_angle.clamp(0.0, 360.0);
                    let inner_a = l.inner_angle.clamp(0.0, outer_a);
                    (ci, co) = ((inner_a.to_radians() * 0.5).cos(), (outer_a.to_radians() * 0.5).cos());
                    if ci - co < 1e-4 {
                        ci = co + 1e-4;
                    }
                }
                shape4 = [inner, outer, ci, co];
                let up_len = (up.x * up.x + up.y * up.y).sqrt();
                let dir = if up_len > 1e-6 { up * (1.0 / up_len) } else { Vec2::new(0.0, 1.0) };
                let falloff = 0.5 + 3.0 * l.falloff_intensity.clamp(0.0, 1.0);
                dir4 =
                    [dir.x, dir.y, falloff, if l.shadows_enabled { l.shadow_intensity.clamp(0.0, 1.0) } else { 0.0 }];
                bound_radius = outer;
                if want_shadows && !casters.is_empty() {
                    color4[3] = shadow_requests.len() as f32;
                    shadow_requests.push((Vec2::new(origin.x, origin.y), outer));
                }
                if l.volumetric_enabled && l.volume_intensity > 0.0 {
                    vol_bounds = Some([origin.x - outer, origin.y - outer, origin.x + outer, origin.y + outer]);
                }
            }
            t if t == Light2DType::Freeform as i32 => {
                let Some(pts) = pre_pts else { continue };
                if pts.len() < 3 {
                    continue;
                }
                let first_pt = poly_points.len();
                let (mut min_x, mut min_y, mut max_x, mut max_y) =
                    (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
                for p in &pts {
                    poly_points.push([p.x, p.y]);
                    min_x = min_x.min(p.x);
                    min_y = min_y.min(p.y);
                    max_x = max_x.max(p.x);
                    max_y = max_y.max(p.y);
                }
                let falloff_size = l.shape_light_falloff_size.max(0.0);
                shape4 = [first_pt as f32, pts.len() as f32, falloff_size, 0.0];
                let o = Vec2::new(origin.x, origin.y);
                let outer = pre_reach.max(0.001);
                let falloff = 0.5 + 3.0 * l.falloff_intensity.clamp(0.0, 1.0);
                dir4 = [outer, 0.0, falloff, if l.shadows_enabled { l.shadow_intensity.clamp(0.0, 1.0) } else { 0.0 }];
                bound_radius = outer;
                if want_shadows && !casters.is_empty() {
                    color4[3] = shadow_requests.len() as f32;
                    shadow_requests.push((o, outer));
                }
                if l.volumetric_enabled && l.volume_intensity > 0.0 {
                    vol_bounds =
                        Some([min_x - falloff_size, min_y - falloff_size, max_x + falloff_size, max_y + falloff_size]);
                }
            }
            t if t == Light2DType::Sprite as i32 => {
                let Some(t) = db.load_texture(&l.light_cookie_sprite) else { continue };
                let half = Vec2::new(t.width as f32, t.height as f32) * (0.5 / COOKIE_PIXELS_PER_UNIT);
                let up_len = (up.x * up.x + up.y * up.y).sqrt();
                let hx = half.x * right_len.max(1e-4);
                let hy = half.y * up_len.max(1e-4);
                let reach = hx.hypot(hy);
                if !frustum.intersects_sphere(origin, reach) {
                    continue;
                }
                // Deduplicate identical cookie textures across Sprite lights so they share a slot.
                let ptr = Arc::as_ptr(&t) as usize;
                let slot = if let Some(existing) = cookie_ptrs[..slots].iter().position(|&p| p == ptr) {
                    existing
                } else {
                    if slots >= COOKIE_SLOTS {
                        continue;
                    }
                    let Some(view) = cookie(&t) else { continue };
                    let s = slots;
                    cookies[s] = Some(view);
                    cookie_ptrs[s] = ptr;
                    slots += 1;
                    s
                };
                let dir = if right_len > 1e-6 { right * (1.0 / right_len) } else { Vec2::new(1.0, 0.0) };
                shape4 = [hx, hy, slot as f32, 0.0];
                dir4 = [dir.x, dir.y, 1.0, 0.0];
                bound_radius = reach;
                if l.volumetric_enabled && l.volume_intensity > 0.0 {
                    vol_bounds = Some([origin.x - reach, origin.y - reach, origin.x + reach, origin.y + reach]);
                }
            }
            _ => {
                bound_radius = 0.0; // Global light has no spatial bound
            }
        }

        for (lit, m) in f.lit_layers.iter_mut().zip(mask) {
            *lit = ((*lit as u32) | m as u32) as f32;
        }
        let vol_int = if l.volumetric_enabled { l.volume_intensity.max(0.0) } else { 0.0 };
        let vol_shd = if l.volumetric_enabled { l.shadow_volume_intensity.clamp(0.0, 1.0) } else { 0.0 };
        let vol4 = [vol_int, vol_shd, bound_radius, 0.0];
        let k = light_count;
        light_data.push(pos4);
        light_data.push(color4);
        light_data.push(shape4);
        light_data.push(dir4);
        light_data.push(mask);
        light_data.push(vol4);
        light_count += 1;

        if let Some([x0, y0, x1, y1]) = vol_bounds {
            let z = origin.z;
            let axis = [k as f32, vol_int, vol_shd, 0.0];
            let pts = [[x0, y1, z], [x1, y1, z], [x1, y0, z], [x0, y0, z]];
            let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            for idx in [0, 1, 2, 0, 2, 3] {
                volumetric_verts.push(SpriteLitVertex {
                    pos: pts[idx],
                    uv: uvs[idx],
                    color: [1.0, 1.0, 1.0, 1.0],
                    axis,
                });
            }
        }
    }

    if light_count == 0 {
        return None;
    }

    // Compute/retrieve polar shadow map rows into one flat buffer (cached for static scenes, parallelized on misses).
    let bins = SHADOW_BINS as usize;
    let row_count = shadow_requests.len() as u32;
    let mut rows: Vec<[f32; 2]> = Vec::new();
    if !shadow_requests.is_empty() {
        let cache = &mut sprites.lights2d_cache;
        if cache.casters_hash != casters_hash || cache.rows.len() > 2048 {
            cache.casters_hash = casters_hash;
            cache.rows.clear();
        }
        rows.resize(shadow_requests.len() * bins, [2.0f32, 0.0]);
        let mut misses: Vec<ShadowRowMiss> = Vec::new();
        for (idx, &(pos, outer)) in shadow_requests.iter().enumerate() {
            let key = (pos.x.to_bits(), pos.y.to_bits(), outer.to_bits());
            if let Some(cached) = cache.rows.get(&key) {
                rows[idx * bins..(idx + 1) * bins].copy_from_slice(cached);
            } else {
                misses.push((idx, key, pos, outer));
            }
        }
        if misses.len() >= 4 {
            let mut computed: Vec<Vec<[f32; 2]>> = (0..misses.len()).map(|_| vec![[2.0f32, 0.0]; bins]).collect();
            let ptr = computed.as_mut_ptr() as usize;
            let casters_ref = &casters;
            let misses_ref = &misses;
            zengine_platform::JobSystem::get().parallel_for(misses_ref.len(), move |m| {
                let (_, _, pos, outer) = misses_ref[m];
                // SAFETY: each worker writes strictly to its own disjoint element `m` in `computed`.
                let slot = unsafe { &mut *(ptr as *mut Vec<[f32; 2]>).add(m) };
                fill_shadow_row_bounded(pos, outer, casters_ref, slot);
            });
            for ((idx, key, _, _), built) in misses.into_iter().zip(computed) {
                rows[idx * bins..(idx + 1) * bins].copy_from_slice(&built);
                cache.rows.insert(key, built);
            }
        } else {
            for (idx, key, pos, outer) in misses {
                let dst = &mut rows[idx * bins..(idx + 1) * bins];
                fill_shadow_row_bounded(pos, outer, &casters, dst);
                cache.rows.insert(key, dst.to_vec());
            }
        }
    }

    // Pad polygon point data to full rows of LIGHT2D_POLY_TEX_WIDTH (at least 1 row so texture is always valid).
    let poly_rows = (poly_points.len() as u32).div_ceil(LIGHT2D_POLY_TEX_WIDTH).max(1);
    poly_points.resize((poly_rows * LIGHT2D_POLY_TEX_WIDTH) as usize, [0.0, 0.0]);

    f.count = [light_count as f32, SHADOW_BINS as f32, row_count as f32, slots as f32];
    let mut occluder_segments = Vec::new();
    if vp.config.rc2d_enabled {
        for c in &casters {
            let poly = &c.poly;
            if poly.len() < 2 {
                continue;
            }
            let edges = if poly.len() == 2 { 1 } else { poly.len() };
            for i in 0..edges {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                occluder_segments.push([a.x, a.y, b.x, b.y]);
            }
        }
    }
    Some(Lights2dFrame {
        cb: f,
        light_data,
        light_count,
        light_data_view: None,
        poly_points,
        poly_rows,
        poly_view: None,
        cookies,
        rows,
        row_count,
        shadow: None,
        no_self_shadow,
        volumetric_verts,
        occluder_segments,
        rc2d_gi: None,
    })
}

/// The world polygons of the enabled ShadowCaster2D components (id = 1 + index) with AABBs and content hash, and the
/// ids of those that do not shadow themselves by object.
fn shadow_casters_2d(
    db: &mut AssetDatabase,
    world: &RenderWorld,
    sprites: &mut SpriteQuads,
) -> (Vec<Caster2dBounded>, u64, FastMap<ObjectId, f32>) {
    let (mut out, mut own) = (Vec::new(), FastMap::default());
    let mut h = rustc_hash::FxHasher::default();
    let mut next_id = 1.0f32;
    for entry in &world.shadow_casters_2d {
        let sc = &entry.caster;
        let explicit: Vec<[f32; 2]> = sc.points();
        let mut polys: Vec<Vec<[f32; 2]>> = Vec::new();
        if explicit.len() >= 2 {
            polys.push(explicit);
        } else if !entry.fallback_tilemap_polygons.is_empty() {
            polys.extend(entry.fallback_tilemap_polygons.iter().cloned());
        } else if let Some((sid, sp)) = &entry.fallback_sprite {
            // The rectangle of the object's sprite (honouring subregion, pivot and Sliced/Tiled size).
            let tex = sprites.sprite_texture(db, *sid, &sp.sprite);
            let [x0, y0, x1, y1] = sprite_rect(tex.as_ref(), sp);
            polys.push(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
        }
        if polys.is_empty() {
            continue;
        }
        let id = next_id;
        next_id += 1.0;
        if !sc.self_shadows {
            own.insert(entry.go, id);
        }
        for local in polys {
            let poly: Vec<Vec2> = local
                .iter()
                .map(|p| {
                    let w = entry.world.transform_point(Vec3::new(p[0], p[1], 0.0));
                    Vec2::new(w.x, w.y)
                })
                .collect();
            let aabb = poly_aabb(&poly);
            id.to_bits().hash(&mut h);
            poly.len().hash(&mut h);
            for v in &poly {
                v.x.to_bits().hash(&mut h);
                v.y.to_bits().hash(&mut h);
            }
            out.push(Caster2dBounded { id, aabb, poly });
        }
    }
    (out, h.finish(), own)
}

/// The world x axis of a sprite (xy) and its flips (-1 flipped), for its lit vertices.
pub(super) fn world_axis(world: &Mat4, flip_x: f32, flip_y: f32) -> [f32; 4] {
    let a = world.transform_point(Vec3::RIGHT) - world.transform_point(Vec3::ZERO);
    [a.x, a.y, flip_x, flip_y]
}

/// A run of lit quads with one texture, filter, sorting layer, shadow caster id, normal map and unlit flag.
pub(super) struct LitBatch {
    pub tex: Option<Arc<Texture>>,
    pub point: bool,
    pub count: u32,
    pub layer: f32,
    pub caster: f32,
    pub normal: String,
    pub unlit: bool,
}

impl LitBatch {
    pub(super) fn new(tex: Option<Arc<Texture>>, point: bool, count: u32, layer: f32, caster: f32) -> Self {
        let normal = tex.as_ref().map(|t| t.normal_map.clone()).unwrap_or_default();
        LitBatch { tex, point, count, layer, caster, normal, unlit: false }
    }

    pub(super) fn with_material(mut self, normal_override: Option<&str>, unlit: bool) -> Self {
        if self.normal.is_empty()
            && let Some(n) = normal_override
            && !n.is_empty()
        {
            self.normal = n.to_owned();
        }
        self.unlit = unlit;
        self
    }
}

/// Appends `b`, merged with the last batch when it draws the same way.
pub(super) fn push_lit(batches: &mut Vec<LitBatch>, b: LitBatch) {
    if let Some(last) = batches.last_mut()
        && last.point == b.point
        && last.layer == b.layer
        && last.caster == b.caster
        && last.unlit == b.unlit
        && last.normal == b.normal
        && last.tex.as_ref().map(Arc::as_ptr) == b.tex.as_ref().map(Arc::as_ptr)
    {
        last.count += b.count;
        return;
    }
    batches.push(b);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::world::WorldLight2d;
    use zengine_scene::components::{Light2D, Light2DType};

    #[test]
    fn supports_over_143_lights_and_over_256_freeform_points_and_volumetrics() {
        let mut db = AssetDatabase::new();
        let mut world = RenderWorld::default();

        // 1 global light.
        world.lights_2d.push(WorldLight2d {
            world: Mat4::IDENTITY,
            pos: Vec3::ZERO,
            light: Light2D { light_type: Light2DType::Global as i32, ..Default::default() },
        });

        // 115 freeform lights with 4 points each (= 460 polygon points > old 256 limit).
        for i in 0..115 {
            let pos = Vec3::new((i % 15) as f32, (i / 15) as f32, 0.0);
            world.lights_2d.push(WorldLight2d {
                world: Mat4::from_translation(pos),
                pos,
                light: Light2D {
                    light_type: Light2DType::Freeform as i32,
                    shape_path: serde_json::json!([[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]]),
                    shape_light_falloff_size: 0.5,
                    ..Default::default()
                },
            });
        }

        // 34 point lights (2 with volumetric enabled).
        for i in 0..34 {
            let pos = Vec3::new(i as f32 * 0.5, -2.0, 0.0);
            world.lights_2d.push(WorldLight2d {
                world: Mat4::from_translation(pos),
                pos,
                light: Light2D {
                    light_type: Light2DType::Point as i32,
                    outer_radius: 4.0,
                    volumetric_enabled: i < 2,
                    volume_intensity: 0.75,
                    ..Default::default()
                },
            });
        }

        let vp = ViewParams {
            camera_pos: Vec3::new(5.0, 3.0, -20.0),
            view: Mat4::look_at_lh(Vec3::new(5.0, 3.0, -20.0), Vec3::new(5.0, 3.0, 0.0), Vec3::UP),
            proj: Mat4::ortho_lh(60.0, 60.0, 0.1, 100.0),
            ..Default::default()
        };
        let frustum = Frustum::from_view_proj(&(vp.view * vp.proj));
        let mut sprites = SpriteQuads::default();
        let frame =
            gather_lights2d::<()>(&mut db, &world, &vp, &frustum, &mut sprites, |_| None).expect("lights gathered");
        assert_eq!(frame.light_count, 150, "all 150 lights packed without old 16-light cap");
        assert_eq!(frame.light_data.len(), 150 * LIGHT2D_TEXELS_PER_LIGHT as usize);
        assert!(frame.poly_points.len() >= 460, "all 460 freeform points packed without old 256 cap");
        assert_eq!(frame.volumetric_verts.len(), 12, "2 volumetric lights emit 2 quads (12 verts)");
    }
}
