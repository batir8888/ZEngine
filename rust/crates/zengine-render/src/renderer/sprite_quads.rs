//! The quads of the sprite pass, the same for every backend: SpriteRenderers and tilemaps in their 2D order, as
//! triangle-list vertices and runs of one texture and filter. With 2D lights in view the same quads also go into a lit
//! stream with their axes, sorting layers, shadow caster ids and normal maps.

use std::sync::Arc;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Aabb, Frustum, Vec3};

use super::ViewParams;
use super::lights2d::{self, LitBatch, lit_vertex, push_lit, world_axis};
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
            let tex = self.sprite_texture(db, id, &sp.sprite);
            let (cols, rows) = (sp.columns.max(1), sp.rows.max(1));
            let (w, h) = lights2d::sprite_size(tex.as_ref(), sp);
            let frame = sp.frame.clamp(0, cols * rows - 1);
            let mut u0 = (frame % cols) as f32 / cols as f32;
            let mut u1 = u0 + 1.0 / cols as f32;
            let mut v0 = (frame / cols) as f32 / rows as f32;
            let mut v1 = v0 + 1.0 / rows as f32;
            if let Some(t) = tex.as_ref().filter(|_| cols > 1 || rows > 1) {
                // Keep filtering from bleeding into the neighbouring cells of a sheet.
                let (iu, iv) = (0.5 / t.width as f32, 0.5 / t.height as f32);
                u0 += iu;
                u1 -= iu;
                v0 += iv;
                v1 -= iv;
            }
            if sp.flip_x {
                std::mem::swap(&mut u0, &mut u1);
            }
            if sp.flip_y {
                std::mem::swap(&mut v0, &mut v1);
            }
            let q = [
                world_mat.transform_point(Vec3::new(-w * 0.5, h * 0.5, 0.0)),
                world_mat.transform_point(Vec3::new(w * 0.5, h * 0.5, 0.0)),
                world_mat.transform_point(Vec3::new(w * 0.5, -h * 0.5, 0.0)),
                world_mat.transform_point(Vec3::new(-w * 0.5, -h * 0.5, 0.0)),
            ];
            if !frustum.intersects_aabb(&Aabb::from_points(q)) {
                continue; // off screen
            }
            let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
            let c = sp.color;
            let rgb = [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b)];
            let verts = &mut self.verts;
            for k in [0, 1, 2, 0, 2, 3] {
                verts.push(SpriteVertex {
                    pos: [q[k].x, q[k].y, q[k].z],
                    uv: uv[k],
                    color: [rgb[0], rgb[1], rgb[2], c.a],
                });
            }
            let point = sp.point_filter;
            if let Some(l) = lit.as_deref_mut() {
                let flip = |f: bool| if f { -1.0 } else { 1.0 };
                let axis = world_axis(&world_mat, flip(sp.flip_x), flip(sp.flip_y));
                l.verts.extend(verts[verts.len() - 6..].iter().map(|v| lit_vertex(v, axis)));
                let layer = crate::sprites::sorting_layer_index(&vp.sorting_layers, &sp.sorting_layer) as f32;
                let caster = l.no_self_shadow.get(&go).copied().unwrap_or(0.0);
                push_lit(&mut l.batches, LitBatch::new(tex.clone(), point, 6, layer, caster));
            }
            match self.batches.last_mut() {
                Some(b) if b.1 == point && b.0.as_ref().map(Arc::as_ptr) == tex.as_ref().map(Arc::as_ptr) => b.2 += 6,
                _ => self.batches.push((tex, point, 6)),
            }
        }
    }
}
