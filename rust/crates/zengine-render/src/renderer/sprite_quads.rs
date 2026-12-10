//! The quads of the sprite pass, the same for every backend: SpriteRenderers and tilemaps in their 2D order, as
//! triangle-list vertices and runs of one texture and filter. With 2D lights in view the same quads also go into a lit
//! stream with their axes, sorting layers, shadow caster ids and normal maps.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, Frustum, Vec3};

use super::ViewParams;
use super::lights2d::{LitBatch, lit_vertex, push_lit, world_axis};
use super::world::{RenderWorld, World2dKind};
use crate::cb::{self, SpriteLitVertex, SpriteVertex};
use crate::tilemaps::{self, SpriteBatch, TilemapCaches};

/// A SpriteRenderer's sprite reference and its texture.
type SpriteTexture = (String, Option<Arc<Texture>>);

#[derive(Default)]
pub(crate) struct SpriteQuads {
    /// The quads of the last [`SpriteQuads::gather`], six vertices each.
    pub verts: Vec<SpriteVertex>,
    /// Those vertices by runs of one texture and filter.
    pub batches: Vec<SpriteBatch>,
    /// Sprite textures by SpriteRenderer component: (asset resolve epoch, component -> (reference, texture)).
    textures: (u64, FastMap<ObjectId, SpriteTexture>),
    tilemaps: TilemapCaches,
}

/// The lit stream of a view with 2D lights.
pub(super) struct LitQuads<'a> {
    /// The caster id of each object whose ShadowCaster2D does not shadow itself.
    no_self_shadow: &'a FastMap<ObjectId, f32>,
    pub verts: Vec<SpriteLitVertex>,
    pub batches: Vec<LitBatch>,
}

impl<'a> LitQuads<'a> {
    pub fn new(no_self_shadow: &'a FastMap<ObjectId, f32>) -> Self {
        LitQuads { no_self_shadow, verts: Vec::new(), batches: Vec::new() }
    }
}

impl SpriteQuads {
    /// Called once per rendered view, with the number of its sprites: drops the caches of what is gone.
    pub fn begin_view(&mut self, db: &AssetDatabase, sprites: usize) {
        self.tilemaps.begin_frame();
        let epoch = db.resolve_epoch();
        if self.textures.0 != epoch || self.textures.1.len() > 2 * sprites + 1024 {
            self.textures.0 = epoch;
            self.textures.1.clear();
        }
    }

    /// The texture of SpriteRenderer `id` showing `sprite` (looked up again when the reference changes).
    pub fn sprite_texture(&mut self, db: &mut AssetDatabase, id: ObjectId, sprite: &str) -> Option<Arc<Texture>> {
        if sprite.is_empty() {
            return None;
        }
        let map = &mut self.textures.1;
        if let Some((r, t)) = map.get(&id)
            && r == sprite
        {
            return t.clone();
        }
        let t = db.load_texture(sprite);
        map.insert(id, (sprite.to_owned(), t.clone()));
        t
    }

    /// The quads of the view's sprites and tilemaps: `order` (indices into [`RenderWorld::items_2d`]) without the
    /// objects `hidden` tells and what is off screen. [`SpriteQuads::begin_view`] came first.
    #[allow(clippy::too_many_arguments)]
    pub fn gather(
        &mut self,
        db: &mut AssetDatabase,
        world: &RenderWorld,
        vp: &ViewParams<'_>,
        order: &[usize],
        frustum: &Frustum,
        hidden: impl Fn(ObjectId, i32) -> bool,
        mut lit: Option<&mut LitQuads<'_>>,
    ) {
        self.verts.clear();
        self.batches.clear();
        let now = tilemaps::now();
        for &idx in order {
            let item = &world.items_2d[idx];
            let (go, id, world_mat) = (item.go, item.cid, item.world);
            if hidden(go, item.layer) {
                continue;
            }
            let sp = match &item.kind {
                World2dKind::Tilemap(tm) => {
                    // Tilemap: one quad per cell, batched by texture.
                    let layer = crate::sprites::sorting_layer_index(&vp.sorting_layers, &item.sorting_layer) as f32;
                    let (v0, b0) = (self.verts.len(), self.batches.len());
                    let (verts, batches) = (&mut self.verts, &mut self.batches);
                    tilemaps::append_tilemap(&mut self.tilemaps, db, id, world_mat, tm, now, frustum, verts, batches);
                    if let Some(l) = lit.as_deref_mut().filter(|_| verts.len() > v0) {
                        let axis = world_axis(&world_mat, 1.0, 1.0);
                        // The new vertices by batch (the first may continue the batch before).
                        let mut start: usize = batches[..b0.saturating_sub(1)].iter().map(|b| b.2 as usize).sum();
                        for (tex, point, count) in batches[b0.saturating_sub(1)..].iter().cloned() {
                            let (a, b) = (start.max(v0), start + count as usize);
                            start = b;
                            if a >= b {
                                continue;
                            }
                            l.verts.extend(verts[a..b].iter().map(|v| lit_vertex(v, axis)));
                            push_lit(&mut l.batches, LitBatch::new(tex, point, (b - a) as u32, layer, 0.0));
                        }
                    }
                    continue;
                }
                World2dKind::Sprite(sp) => sp,
            };
            let mut tex = self.sprite_texture(db, id, &sp.sprite);
            let mut color = sp.color;
            let mut is_unlit = sp.unlit;
            let mut mat_normal: Option<String> = None;
            if !sp.material.is_empty()
                && let Some(mat) = db.load_material(&sp.material)
            {
                if mat.shader.eq_ignore_ascii_case("Unlit") {
                    is_unlit = true;
                }
                color.r *= mat.color.r;
                color.g *= mat.color.g;
                color.b *= mat.color.b;
                color.a *= mat.color.a;
                if tex.is_none() && !mat.albedo_map.is_empty() {
                    tex = db.load_texture(&mat.albedo_map);
                }
                if !mat.normal_map.is_empty() {
                    mat_normal = Some(mat.normal_map.clone());
                }
            }
            let metrics = zengine_assets::resolve_sprite_metrics(tex.as_deref(), sp);
            let [x0, y0, x1, y1] = metrics.local_rect;
            let corners = [
                world_mat.transform_point(Vec3::new(x0, y1, 0.0)),
                world_mat.transform_point(Vec3::new(x1, y1, 0.0)),
                world_mat.transform_point(Vec3::new(x1, y0, 0.0)),
                world_mat.transform_point(Vec3::new(x0, y0, 0.0)),
            ];
            if !frustum.intersects_aabb(&Aabb::from_points(corners)) {
                continue; // off screen
            }
            let [mut u0, mut v0, mut u1, mut v1] = metrics.uv;
            if let Some(t) = tex.as_ref().filter(|_| metrics.is_subrect) {
                // Keep filtering from bleeding into the neighbouring cells of a sheet.
                let (iu, iv) = (0.5 / t.width.max(1) as f32, 0.5 / t.height.max(1) as f32);
                if u1 - u0 > 2.0 * iu {
                    u0 += iu;
                    u1 -= iu;
                }
                if v1 - v0 > 2.0 * iv {
                    v0 += iv;
                    v1 -= iv;
                }
            }
            let rgb = [cb::gamma_to_linear(color.r), cb::gamma_to_linear(color.g), cb::gamma_to_linear(color.b)];
            let lin = [rgb[0], rgb[1], rgb[2], color.a];
            let v_start = self.verts.len();
            emit_sprite_quads(
                &mut self.verts,
                &world_mat,
                &metrics,
                [u0, v0, u1, v1],
                sp.draw_mode,
                sp.flip_x,
                sp.flip_y,
                lin,
            );
            let added = (self.verts.len() - v_start) as u32;
            if added == 0 {
                continue;
            }
            let point = sp.point_filter;
            if let Some(l) = lit.as_deref_mut() {
                let flip = |f: bool| if f { -1.0 } else { 1.0 };
                let axis = world_axis(&world_mat, flip(sp.flip_x), flip(sp.flip_y));
                l.verts.extend(self.verts[v_start..].iter().map(|v| lit_vertex(v, axis)));
                let layer = crate::sprites::sorting_layer_index(&vp.sorting_layers, &sp.sorting_layer) as f32;
                let caster = l.no_self_shadow.get(&go).copied().unwrap_or(0.0);
                let batch = LitBatch::new(tex.clone(), point, added, layer, caster)
                    .with_material(mat_normal.as_deref(), is_unlit);
                push_lit(&mut l.batches, batch);
            }
            match self.batches.last_mut() {
                Some(b) if b.1 == point && b.0.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) => {
                    b.2 += added;
                }
                _ => self.batches.push((tex, point, added)),
            }
        }
    }
}

/// Cap on tiles emitted by one Tiled sprite (guards against huge `size` with tiny sprites).
const MAX_SPRITE_TILES: usize = 4096;

#[allow(clippy::too_many_arguments)]
fn push_quad(
    verts: &mut Vec<SpriteVertex>,
    world_mat: &zengine_math::Mat4,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    color: [f32; 4],
) {
    if (x1 - x0).abs() <= 1e-6 || (y1 - y0).abs() <= 1e-6 {
        return;
    }
    let q = [
        world_mat.transform_point(Vec3::new(x0, y1, 0.0)),
        world_mat.transform_point(Vec3::new(x1, y1, 0.0)),
        world_mat.transform_point(Vec3::new(x1, y0, 0.0)),
        world_mat.transform_point(Vec3::new(x0, y0, 0.0)),
    ];
    let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    for k in [0, 1, 2, 0, 2, 3] {
        verts.push(SpriteVertex { pos: [q[k].x, q[k].y, q[k].z], uv: uv[k], color });
    }
}

/// Breaks `[a, b]` into tiles of length `step` with UV running `t0 -> t1` (clipped on the final partial tile).
fn tile_axis(a: f32, b: f32, step: f32, t0: f32, t1: f32, cap: usize) -> Vec<(f32, f32, f32, f32)> {
    let span = b - a;
    if span <= 1e-6 {
        return Vec::new();
    }
    let step = if step > 1e-6 { step } else { span };
    let mut out = Vec::new();
    let mut p = a;
    while p < b - 1e-5 && out.len() < cap {
        let next = (p + step).min(b);
        let frac = ((next - p) / step).clamp(0.0, 1.0);
        out.push((p, next, t0, t0 + (t1 - t0) * frac));
        p = next;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn emit_sprite_quads(
    verts: &mut Vec<SpriteVertex>,
    world_mat: &zengine_math::Mat4,
    m: &zengine_assets::SpriteMetrics,
    uv: [f32; 4],
    draw_mode: i32,
    flip_x: bool,
    flip_y: bool,
    color: [f32; 4],
) {
    use zengine_scene::components::SpriteDrawMode;
    let [x0, y0, x1, y1] = m.local_rect;
    let [mut u0, mut v0, mut u1, mut v1] = uv;
    if flip_x {
        std::mem::swap(&mut u0, &mut u1);
    }
    if flip_y {
        std::mem::swap(&mut v0, &mut v1);
    }
    if draw_mode == SpriteDrawMode::Simple as i32 {
        push_quad(verts, world_mat, x0, y0, x1, y1, u0, v0, u1, v1, color);
        return;
    }
    let w = (x1 - x0).max(0.0);
    let h = (y1 - y0).max(0.0);
    if w <= 1e-6 || h <= 1e-6 {
        return;
    }
    let tiled = draw_mode == SpriteDrawMode::Tiled as i32;
    let [bl_px, bb_px, br_px, bt_px] = m.border;
    let has_border = bl_px > 0.0 || bb_px > 0.0 || br_px > 0.0 || bt_px > 0.0;
    if !has_border {
        if tiled {
            let nat_w = m.natural_size[0].max(1e-4);
            let nat_h = m.natural_size[1].max(1e-4);
            let xs = tile_axis(x0, x1, nat_w, u0, u1, MAX_SPRITE_TILES);
            let y_cap = (MAX_SPRITE_TILES / xs.len().max(1)).max(1);
            // Bottom-to-top tiling: v runs from v1 (bottom) toward v0 (top).
            let ys = tile_axis(y0, y1, nat_h, v1, v0, y_cap);
            for &(ya, yb, vb, vt) in &ys {
                for &(xa, xb, ua, ub) in &xs {
                    push_quad(verts, world_mat, xa, ya, xb, yb, ua, vt, ub, vb, color);
                }
            }
        } else {
            push_quad(verts, world_mat, x0, y0, x1, y1, u0, v0, u1, v1, color);
        }
        return;
    }
    // 9-slice (Sliced or Tiled with borders). Flip swaps left/right and bottom/top borders.
    let ppu = m.pixels_per_unit.max(0.001);
    let (l_px, r_px) = if flip_x { (br_px, bl_px) } else { (bl_px, br_px) };
    let (b_px, t_px) = if flip_y { (bt_px, bb_px) } else { (bb_px, bt_px) };
    let pw = m.pixel_rect[2].max(1.0);
    let ph = m.pixel_rect[3].max(1.0);
    let mut bl = l_px / ppu;
    let mut br = r_px / ppu;
    let mut bb = b_px / ppu;
    let mut bt = t_px / ppu;
    if bl + br > w {
        let s = w / (bl + br);
        bl *= s;
        br *= s;
    }
    if bb + bt > h {
        let s = h / (bb + bt);
        bb *= s;
        bt *= s;
    }
    let du = u1 - u0;
    let dv = v1 - v0;
    let ul = u0 + du * (l_px / pw).clamp(0.0, 1.0);
    let ur = u1 - du * (r_px / pw).clamp(0.0, 1.0);
    let vt = v0 + dv * (t_px / ph).clamp(0.0, 1.0);
    let vb = v1 - dv * (b_px / ph).clamp(0.0, 1.0);
    let xs = [x0, x0 + bl, x1 - br, x1];
    let ys = [y0, y0 + bb, y1 - bt, y1];
    let us = [u0, ul, ur, u1];
    // y runs bottom -> top (y0 -> y1), while v runs bottom -> top (v1 -> vb -> vt -> v0).
    let vs = [v1, vb, vt, v0];
    let mid_w = ((pw - l_px - r_px).max(1.0)) / ppu;
    let mid_h = ((ph - b_px - t_px).max(1.0)) / ppu;
    let mut emitted = 0usize;
    for row in 0..3 {
        for col in 0..3 {
            let (xa, xb) = (xs[col], xs[col + 1]);
            let (ya, yb) = (ys[row], ys[row + 1]);
            if xb - xa <= 1e-6 || yb - ya <= 1e-6 {
                continue;
            }
            let tile_x = tiled && col == 1;
            let tile_y = tiled && row == 1;
            if !tile_x && !tile_y {
                push_quad(verts, world_mat, xa, ya, xb, yb, us[col], vs[row + 1], us[col + 1], vs[row], color);
                emitted += 1;
            } else {
                let budget = MAX_SPRITE_TILES.saturating_sub(emitted);
                if budget == 0 {
                    return;
                }
                let x_seg = if tile_x {
                    tile_axis(xa, xb, mid_w, us[col], us[col + 1], budget)
                } else {
                    vec![(xa, xb, us[col], us[col + 1])]
                };
                let y_cap = (budget / x_seg.len().max(1)).max(1);
                let y_seg = if tile_y {
                    tile_axis(ya, yb, mid_h, vs[row], vs[row + 1], y_cap)
                } else {
                    vec![(ya, yb, vs[row], vs[row + 1])]
                };
                for &(y_a, y_b, v_bot, v_top) in &y_seg {
                    for &(x_a, x_b, u_l, u_r) in &x_seg {
                        push_quad(verts, world_mat, x_a, y_a, x_b, y_b, u_l, v_top, u_r, v_bot, color);
                        emitted += 1;
                    }
                }
            }
        }
    }
}
