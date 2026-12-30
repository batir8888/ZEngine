//! The quads of the sprite pass, the same for every backend: SpriteRenderers (dynamic stream) and Tilemaps (cached
//! local-space chunks with retained GPU buffers) in exact 2D sorting order. Under 2D lights, sprites emit directly
//! into the lit stream without duplicating the unlit vertex buffer (backlog G-15.3 / G-15.4).

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, Frustum, Mat4, Vec3};

use super::ViewParams;
use super::lights2d::{Lights2dCache, LitBatch, push_lit, world_axis};
use super::world::{RenderWorld, Sort2dKey, World2dKind};
use crate::cb::{self, SpriteLitVertex, SpriteVertex};
use crate::tilemaps::{self, TilemapCaches, VisibleTileChunk};

/// A SpriteRenderer's sprite reference and its texture.
type SpriteTexture = (String, Option<Arc<Texture>>);

/// Key identifying a cached local-space tilemap chunk in a backend's retained GPU vertex-buffer cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TileChunkId {
    pub tr: ObjectId,
    pub chunk_key: i64,
    pub lit: bool,
}

/// One unlit 2D draw item in exact back-to-front 2D order: either a run from [`SpriteQuads::verts`] or a retained
/// local-space tilemap chunk batch.
pub(crate) enum UnlitDrawItem {
    Dynamic { tex: Option<Arc<Texture>>, point: bool, first: u32, count: u32 },
    TileChunk { chunk: TileChunkId, world: Mat4, tex: Option<Arc<Texture>>, point: bool, first: u32, count: u32 },
}

/// One 2D-lit draw item in exact back-to-front 2D order: either a run from [`LitQuads::verts`] or a retained
/// local-space tilemap chunk batch.
pub(super) enum LitDrawItem {
    Dynamic { first: u32, batch: LitBatch },
    TileChunk { chunk: TileChunkId, world: Mat4, first: u32, batch: LitBatch },
}

#[derive(Default)]
pub(crate) struct SpriteQuads {
    /// Dynamic sprite quads of the last unlit [`SpriteQuads::gather`], six vertices each (empty when 2D lights are on).
    pub verts: Vec<SpriteVertex>,
    /// Unlit draw sequence in exact 2D order (sprites and tilemap chunks interleaved).
    pub items: Vec<UnlitDrawItem>,
    /// Sprite textures by SpriteRenderer component: (asset resolve epoch, component -> (reference, texture)).
    textures: (u64, FastMap<ObjectId, SpriteTexture>),
    /// Cached sprite materials by reference: (asset resolve epoch, ref -> material).
    materials: (u64, FastMap<String, Option<Arc<Material>>>),
    /// Cached `sorting_layer_name -> index` lookup rebuilt only when project sorting layers change.
    sorting_layers: (Vec<String>, FastMap<String, i32>),
    order: Vec<Sort2dKey>,
    /// Persistent static-frame cache for 2D polar shadow rows.
    pub(super) lights2d_cache: Lights2dCache,
    tilemaps: TilemapCaches,
}

/// The lit stream of a view with 2D lights.
pub(super) struct LitQuads<'a> {
    /// The caster id of each object whose ShadowCaster2D does not shadow itself.
    no_self_shadow: &'a FastMap<ObjectId, f32>,
    pub verts: Vec<SpriteLitVertex>,
    pub items: Vec<LitDrawItem>,
    /// Pending consecutive dynamic batches before merging/flushing into `items`.
    pending_batches: Vec<LitBatch>,
    pending_base: u32,
}

impl<'a> LitQuads<'a> {
    pub fn new(no_self_shadow: &'a FastMap<ObjectId, f32>) -> Self {
        LitQuads { no_self_shadow, verts: Vec::new(), items: Vec::new(), pending_batches: Vec::new(), pending_base: 0 }
    }

    fn flush_dynamic(&mut self) {
        let mut cursor = self.pending_base;
        for b in self.pending_batches.drain(..) {
            let count = b.count;
            self.items.push(LitDrawItem::Dynamic { first: cursor, batch: b });
            cursor += count;
        }
        self.pending_base = self.verts.len() as u32;
    }

    pub fn finish(&mut self) {
        self.flush_dynamic();
    }
}

impl SpriteQuads {
    /// Called once per rendered view, with the number of its sprites: drops the caches of what is gone.
    pub fn begin_view(&mut self, db: &AssetDatabase, sprites: usize) {
        self.tilemaps.begin_frame();
        let epoch = db.binding_epoch();
        if self.textures.0 != epoch || self.textures.1.len() > 2 * sprites + 1024 {
            self.textures.0 = epoch;
            self.textures.1.clear();
        }
        if self.materials.0 != epoch {
            self.materials.0 = epoch;
            self.materials.1.clear();
        }
    }

    pub fn tilemap_frame(&self) -> u64 {
        self.tilemaps.frame()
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

    fn sprite_material(&mut self, db: &mut AssetDatabase, mat_ref: &str) -> Option<Arc<Material>> {
        if mat_ref.is_empty() {
            return None;
        }
        if let Some(m) = self.materials.1.get(mat_ref) {
            return m.clone();
        }
        let m = db.load_material(mat_ref);
        self.materials.1.insert(mat_ref.to_owned(), m.clone());
        m
    }

    fn ensure_sorting_layers(&mut self, layers: &[String]) {
        if self.sorting_layers.0.as_slice() != layers {
            self.sorting_layers.0.clear();
            self.sorting_layers.0.extend_from_slice(layers);
            self.sorting_layers.1.clear();
            for (i, name) in layers.iter().enumerate() {
                self.sorting_layers.1.insert(name.clone(), i as i32 + 1);
            }
        }
    }

    #[inline]
    fn sorting_layer_idx(&self, name: &str) -> i32 {
        self.sorting_layers.1.get(name).copied().unwrap_or(0)
    }

    /// Gathers sprites and visible tilemap chunks in the view's back-to-front order.
    /// `upload_chunk` receives each visible tilemap chunk `(chunk_id, version, vertex_bytes)` so the backend can
    /// retain/update its GPU vertex buffer with zero per-frame copies when unchanged (backlog G-15.4).
    #[allow(clippy::too_many_arguments)]
    pub fn gather(
        &mut self,
        db: &mut AssetDatabase,
        world: &RenderWorld,
        vp: &ViewParams<'_>,
        frustum: &Frustum,
        hidden: impl Fn(ObjectId, i32) -> bool,
        mut lit: Option<&mut LitQuads<'_>>,
        mut upload_chunk: impl FnMut(TileChunkId, u64, &[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        self.verts.clear();
        self.items.clear();
        self.ensure_sorting_layers(&vp.sorting_layers);
        let cam_fwd = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]);
        world.sort_2d_into(vp.camera_pos, cam_fwd, vp, &self.sorting_layers.1, &mut self.order);
        let now = tilemaps::now();
        let mut upload_err: Option<String> = None;

        for at in 0..self.order.len() {
            let idx = self.order[at].5;
            let item = &world.items_2d[idx];
            let (go, id, world_mat) = (item.go, item.cid, item.world);
            if hidden(go, item.layer) {
                continue;
            }
            let sp = match &item.kind {
                World2dKind::Tilemap(tm) => {
                    let is_lit = lit.is_some();
                    let layer = self.sorting_layer_idx(&tm.sorting_layer) as f32;
                    if let Some(l) = lit.as_deref_mut() {
                        l.flush_dynamic();
                    }
                    tilemaps::visit_visible_chunks(
                        &mut self.tilemaps,
                        db,
                        id,
                        world_mat,
                        tm,
                        now,
                        frustum,
                        is_lit,
                        |ch: VisibleTileChunk<'_>| {
                            if upload_err.is_some() {
                                return;
                            }
                            let chunk_id = TileChunkId { tr: id, chunk_key: ch.chunk_key, lit: is_lit };
                            let bytes: &[u8] = if is_lit {
                                bytemuck::cast_slice(ch.lit_verts)
                            } else {
                                bytemuck::cast_slice(ch.verts)
                            };
                            if let Err(e) = upload_chunk(chunk_id, ch.version, bytes) {
                                upload_err = Some(e);
                                return;
                            }
                            let mut cursor = 0u32;
                            if let Some(l) = lit.as_deref_mut() {
                                for (tex, point, count) in ch.batches {
                                    l.items.push(LitDrawItem::TileChunk {
                                        chunk: chunk_id,
                                        world: world_mat,
                                        first: cursor,
                                        batch: LitBatch::new(tex.clone(), *point, *count, layer, 0.0),
                                    });
                                    cursor += *count;
                                }
                            } else {
                                for (tex, point, count) in ch.batches {
                                    self.items.push(UnlitDrawItem::TileChunk {
                                        chunk: chunk_id,
                                        world: world_mat,
                                        tex: tex.clone(),
                                        point: *point,
                                        first: cursor,
                                        count: *count,
                                    });
                                    cursor += *count;
                                }
                            }
                        },
                    );
                    if let Some(e) = upload_err {
                        return Err(e);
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
                && let Some(mat) = self.sprite_material(db, &sp.material)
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
            let point = sp.point_filter;
            if let Some(l) = lit.as_deref_mut() {
                // Emit directly into `lit.verts` without touching `self.verts` (backlog G-15.3).
                let flip = |f: bool| if f { -1.0 } else { 1.0 };
                let axis = world_axis(&world_mat, flip(sp.flip_x), flip(sp.flip_y));
                let v_start = l.verts.len();
                let mut sink = LitSink { verts: &mut l.verts, axis };
                emit_sprite_quads(
                    &mut sink,
                    &world_mat,
                    &metrics,
                    [u0, v0, u1, v1],
                    sp.draw_mode,
                    sp.flip_x,
                    sp.flip_y,
                    lin,
                );
                let added = (l.verts.len() - v_start) as u32;
                if added == 0 {
                    continue;
                }
                let layer = self.sorting_layer_idx(&sp.sorting_layer) as f32;
                let caster = l.no_self_shadow.get(&go).copied().unwrap_or(0.0);
                let batch =
                    LitBatch::new(tex, point, added, layer, caster).with_material(mat_normal.as_deref(), is_unlit);
                push_lit(&mut l.pending_batches, batch);
            } else {
                let v_start = self.verts.len();
                let mut sink = UnlitSink { verts: &mut self.verts };
                emit_sprite_quads(
                    &mut sink,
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
                match self.items.last_mut() {
                    Some(UnlitDrawItem::Dynamic { tex: last_tex, point: last_pt, count, .. })
                        if *last_pt == point && last_tex.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) =>
                    {
                        *count += added;
                    }
                    _ => self.items.push(UnlitDrawItem::Dynamic { tex, point, first: v_start as u32, count: added }),
                }
            }
        }
        if let Some(l) = lit {
            l.finish();
        }
        Ok(())
    }
}

/// Cap on tiles emitted by one Tiled sprite (guards against huge `size` with tiny sprites).
const MAX_SPRITE_TILES: usize = 4096;

trait QuadSink {
    fn push(&mut self, pos: [f32; 3], uv: [f32; 2], color: [f32; 4]);
}

struct UnlitSink<'a> {
    verts: &'a mut Vec<SpriteVertex>,
}

impl QuadSink for UnlitSink<'_> {
    #[inline]
    fn push(&mut self, pos: [f32; 3], uv: [f32; 2], color: [f32; 4]) {
        self.verts.push(SpriteVertex { pos, uv, color });
    }
}

struct LitSink<'a> {
    verts: &'a mut Vec<SpriteLitVertex>,
    axis: [f32; 4],
}

impl QuadSink for LitSink<'_> {
    #[inline]
    fn push(&mut self, pos: [f32; 3], uv: [f32; 2], color: [f32; 4]) {
        self.verts.push(SpriteLitVertex { pos, uv, color, axis: self.axis });
    }
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    sink: &mut impl QuadSink,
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
        sink.push([q[k].x, q[k].y, q[k].z], uv[k], color);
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
    sink: &mut impl QuadSink,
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
        push_quad(sink, world_mat, x0, y0, x1, y1, u0, v0, u1, v1, color);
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
                    push_quad(sink, world_mat, xa, ya, xb, yb, ua, vt, ub, vb, color);
                }
            }
        } else {
            push_quad(sink, world_mat, x0, y0, x1, y1, u0, v0, u1, v1, color);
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
                push_quad(sink, world_mat, xa, ya, xb, yb, us[col], vs[row + 1], us[col + 1], vs[row], color);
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
                        push_quad(sink, world_mat, x_a, y_a, x_b, y_b, u_l, v_top, u_r, v_bot, color);
                        emitted += 1;
                    }
                }
            }
        }
    }
}
