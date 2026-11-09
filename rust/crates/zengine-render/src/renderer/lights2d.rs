//! 2D lights (FR-GFX-16): the Light2D components of a view as the light list of the sprite shader (b5), the cookies
//! of sprite lights and the shadow maps of point lights. A shadow map row holds, per angle around its light, the
//! distance to the nearest ShadowCaster2D edge (over the light's outer radius) and that caster's id; it is made on
//! the CPU from the casters' polygons.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use bytemuck::Zeroable;
#[cfg(target_os = "emscripten")]
use smallvec::smallvec;
use zengine_assets::{AssetDatabase, Texture};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Frustum, Mat4, Vec2, Vec3};
use zengine_scene::Scene;
use zengine_scene::components::{Light2D, Light2DType, ShadowCaster2D, SpriteRenderer};

use super::ViewParams;
use super::sprite_quads::SpriteQuads;
#[cfg(target_os = "emscripten")]
use super::{Binds, Prepared, WgpuState};
#[cfg(target_os = "emscripten")]
use crate::capture::sprite_event;
use crate::cb;
#[cfg(target_os = "emscripten")]
use crate::cb::ObjectCb;
use crate::cb::{Light2dCb, MAX_FREEFORM_POINTS_2D, MAX_LIGHTS_2D, SpriteLitVertex, SpriteVertex};
#[cfg(target_os = "emscripten")]
use crate::program::{Blend, DepthMode, PipelineKey, VertexKind};
#[cfg(target_os = "emscripten")]
use crate::resources::View;
#[cfg(target_os = "emscripten")]
use crate::rhi;
use crate::sprites::sorting_layer_index;
#[cfg(target_os = "emscripten")]
use crate::target::DEPTH_FORMAT;
#[cfg(target_os = "emscripten")]
use crate::uniforms::UniformRef;

/// A shadow caster: its id and world polygon.
type Caster2d = (f32, Vec<Vec2>);

/// Angle bins of a shadow map row.
pub(super) const SHADOW_BINS: u32 = 512;
/// Sprite lights with a cookie in one view.
const COOKIE_SLOTS: usize = 4;
/// Sprite light cookies are sized at this many pixels per world unit (Unity's default for sprites).
const COOKIE_PIXELS_PER_UNIT: f32 = 100.0;

/// The 2D lighting of a view, with the texture views `V` of a backend.
pub(super) struct Lights2dFrame<V> {
    pub cb: Light2dCb,
    pub cookies: [Option<V>; COOKIE_SLOTS],
    /// The rows of the shadow map, [`SHADOW_BINS`] texels each; the backend writes them and sets `shadow`.
    pub rows: Vec<Vec<[f32; 2]>>,
    pub shadow: Option<V>,
    /// The caster id of each object whose ShadowCaster2D does not shadow itself.
    pub no_self_shadow: FastMap<ObjectId, f32>,
}

/// The shadow map texture (rows of [`SHADOW_BINS`] RG32Float texels) and its row count.
#[cfg(target_os = "emscripten")]
pub(super) struct ShadowMap2d {
    texture: wgpu::Texture,
    view: View,
    rows: u32,
}

/// Sets bit `layer` of a mask with 8 bits per float.
fn set_bit(mask: &mut [f32; 4], layer: usize) {
    if layer < 32 {
        let c = &mut mask[layer / 8];
        *c = ((*c as u32) | 1 << (layer % 8)) as f32;
    }
}

/// The size of a sprite in world units before scaling (its texture's cell at its pixels per unit; 1x1 without).
pub(super) fn sprite_size(tex: Option<&Arc<Texture>>, sp: &SpriteRenderer) -> (f32, f32) {
    let Some(t) = tex else { return (1.0, 1.0) };
    let ppu = sp.pixels_per_unit.max(0.001);
    (t.width as f32 / sp.columns.max(1) as f32 / ppu, t.height as f32 / sp.rows.max(1) as f32 / ppu)
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// Distance along the ray from the origin at angle `phi` to segment a-b (None when it misses).
fn ray_segment(phi: f32, a: Vec2, b: Vec2) -> Option<f32> {
    let dir = Vec2::new(phi.cos(), phi.sin());
    let e = b - a;
    let denom = cross(dir, e);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = cross(a, e) / denom;
    let s = cross(a, dir) / denom;
    (t >= 0.0 && (-1e-4..=1.0 + 1e-4).contains(&s)).then_some(t)
}

/// Distance from the origin to segment a-b.
fn segment_distance(a: Vec2, b: Vec2) -> f32 {
    let e = b - a;
    let t = (-(a.x * e.x + a.y * e.y) / (e.x * e.x + e.y * e.y).max(1e-12)).clamp(0.0, 1.0);
    let p = a + e * t;
    (p.x * p.x + p.y * p.y).sqrt()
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

/// A shadow map row of the light at `light` with `outer` radius: per angle bin the nearest caster edge (distance /
/// outer, 2 when none within reach) and the caster's id. Casters the light is inside of do not block it.
pub fn shadow_row(light: Vec2, outer: f32, casters: &[Caster2d]) -> Vec<[f32; 2]> {
    let n = SHADOW_BINS as usize;
    let mut row = vec![[2.0f32, 0.0]; n];
    for (id, poly) in casters {
        if poly.len() < 2 || (poly.len() > 2 && point_in_polygon(light, poly)) {
            continue;
        }
        for i in 0..poly.len() {
            let (a, b) = (poly[i] - light, poly[(i + 1) % poly.len()] - light);
            if segment_distance(a, b) > outer {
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
            let u0 = (start / TAU + 0.5) * n as f32;
            let u1 = u0 + delta.abs() / TAU * n as f32;
            for k in u0.floor() as i64..=u1.ceil() as i64 {
                let bin = k.rem_euclid(n as i64) as usize;
                let phi = ((bin as f32 + 0.5) / n as f32 - 0.5) * TAU;
                if let Some(t) = ray_segment(phi, a, b) {
                    let d = t / outer.max(1e-4);
                    if d < row[bin][0] {
                        row[bin] = [d, *id];
                    }
                }
            }
        }
    }
    row
}

/// The 2D lights of a view (at most [`MAX_LIGHTS_2D`]: global lights first, then the nearest to the camera of
/// those in view), their cookies and shadow maps; None without any enabled Light2D.
/// `cookie` gives a texture's view.
pub(super) fn gather_lights2d<V>(
    db: &mut AssetDatabase,
    scene: &Scene,
    vp: &ViewParams<'_>,
    frustum: &Frustum,
    sprites: &mut SpriteQuads,
    mut cookie: impl FnMut(&Arc<Texture>) -> Option<V>,
) -> Option<Lights2dFrame<V>> {
    let mut lights: Vec<(f32, ObjectId, Light2D)> = Vec::new();
    for &cid in scene.view::<Light2D>().iter() {
        let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
        let Some(l) = e.data.downcast_ref::<Light2D>() else { continue };
        if !e.enabled || !scene.active_in_hierarchy(go) {
            continue;
        }
        let pos = scene.position(go);
        let reach = match l.light_type {
            t if t == Light2DType::Global as i32 => -1.0,
            t if t == Light2DType::Point as i32 => l.outer_radius.max(0.0),
            _ => 1e6, // sprite lights: their cookie's size is known later
        };
        if (0.0..1e6).contains(&reach) && !frustum.intersects_sphere(pos, reach) {
            continue;
        }
        let rank = if reach < 0.0 { -1.0 } else { (pos - vp.camera_pos).length() };
        lights.push((rank, go, l.clone()));
    }
    if lights.is_empty() {
        return None;
    }
    lights.sort_by(|a, b| a.0.total_cmp(&b.0));
    lights.truncate(MAX_LIGHTS_2D);

    let mut f = Light2dCb::zeroed();
    let mut cookies: [Option<V>; COOKIE_SLOTS] = [const { None }; COOKIE_SLOTS];
    let mut slots = 0;
    let (casters, no_self_shadow) = shadow_casters_2d(db, scene, sprites);
    let mut rows: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut poly_points = 0usize;
    for (k, (_, go, l)) in lights.iter().enumerate() {
        let world = scene.local_to_world(*go);
        let origin = world.transform_point(Vec3::ZERO);
        let axis = |v: Vec3| {
            let a = world.transform_point(v) - origin;
            (Vec2::new(a.x, a.y), Vec3::new(a.x, a.y, 0.0).length())
        };
        let (right, right_len) = axis(Vec3::RIGHT);
        let (up, _) = axis(Vec3::UP);
        let c = l.color;
        let lin = [cb::gamma_to_linear(c.r), cb::gamma_to_linear(c.g), cb::gamma_to_linear(c.b)];
        f.color[k] = [lin[0] * l.intensity, lin[1] * l.intensity, lin[2] * l.intensity, -1.0];
        let height = if l.normal_map_quality == 2 { 0.0 } else { l.normal_map_distance.max(0.01) };
        f.pos[k] = [origin.x, origin.y, height, l.light_type as f32];
        // Target sorting layers.
        let mut mask = [0.0f32; 4];
        let all = l.target_sorting_layers.trim();
        if all.is_empty() || all.eq_ignore_ascii_case("All") {
            mask = [255.0; 4];
        } else {
            for name in l.target_sorting_layers.split(',') {
                set_bit(&mut mask, sorting_layer_index(&vp.sorting_layers, name.trim()) as usize);
            }
        }
        f.layers[k] = mask;
        for (lit, m) in f.lit_layers.iter_mut().zip(mask) {
            *lit = ((*lit as u32) | m as u32) as f32;
        }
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
                f.shape[k] = [inner, outer, ci, co];
                let up_len = (up.x * up.x + up.y * up.y).sqrt();
                let dir = if up_len > 1e-6 { up * (1.0 / up_len) } else { Vec2::new(0.0, 1.0) };
                let falloff = 0.5 + 3.0 * l.falloff_intensity.clamp(0.0, 1.0);
                f.dir[k] = [dir.x, dir.y, falloff, l.shadow_intensity.clamp(0.0, 1.0)];
                if l.shadows_enabled && l.shadow_intensity > 0.0 && !casters.is_empty() {
                    f.color[k][3] = rows.len() as f32;
                    rows.push(shadow_row(Vec2::new(origin.x, origin.y), outer, &casters));
                }
            }
            t if t == Light2DType::Freeform as i32 => {
                // The polygon in world space; lit inside, fading over the falloff size outside.
                let pts: Vec<Vec2> = l
                    .points()
                    .iter()
                    .map(|p| {
                        let w = world.transform_point(Vec3::new(p[0], p[1], 0.0));
                        Vec2::new(w.x, w.y)
                    })
                    .collect();
                if pts.len() < 3 || poly_points + pts.len() > MAX_FREEFORM_POINTS_2D {
                    f.color[k] = [0.0; 4];
                    continue;
                }
                for (i, p) in pts.iter().enumerate() {
                    let e = poly_points + i;
                    let slot = &mut f.poly[e / 2];
                    slot[(e % 2) * 2] = p.x;
                    slot[(e % 2) * 2 + 1] = p.y;
                }
                let falloff_size = l.shape_light_falloff_size.max(0.0);
                f.shape[k] = [poly_points as f32, pts.len() as f32, falloff_size, 0.0];
                poly_points += pts.len();
                // Shadows: from the object's position over the polygon's reach.
                let o = Vec2::new(origin.x, origin.y);
                let outer = pts.iter().map(|p| (p.x - o.x).hypot(p.y - o.y)).fold(0.0f32, f32::max) + falloff_size;
                let falloff = 0.5 + 3.0 * l.falloff_intensity.clamp(0.0, 1.0);
                f.dir[k] = [outer.max(0.001), 0.0, falloff, l.shadow_intensity.clamp(0.0, 1.0)];
                if l.shadows_enabled && l.shadow_intensity > 0.0 && !casters.is_empty() {
                    f.color[k][3] = rows.len() as f32;
                    rows.push(shadow_row(o, outer.max(0.001), &casters));
                }
            }
            t if t == Light2DType::Sprite as i32 => {
                let tex = db.load_texture(&l.light_cookie_sprite);
                let view = tex.as_ref().and_then(&mut cookie);
                let (Some(t), Some(view)) = (tex, view) else {
                    f.color[k] = [0.0; 4]; // nothing to draw without a cookie
                    continue;
                };
                if slots >= COOKIE_SLOTS {
                    f.color[k] = [0.0; 4];
                    continue;
                }
                cookies[slots] = Some(view);
                let half = Vec2::new(t.width as f32, t.height as f32) * (0.5 / COOKIE_PIXELS_PER_UNIT);
                let up_len = (up.x * up.x + up.y * up.y).sqrt();
                let dir = if right_len > 1e-6 { right * (1.0 / right_len) } else { Vec2::new(1.0, 0.0) };
                f.shape[k] = [half.x * right_len.max(1e-4), half.y * up_len.max(1e-4), slots as f32, 0.0];
                f.dir[k] = [dir.x, dir.y, 1.0, 0.0];
                slots += 1;
            }
            _ => {}
        }
    }
    f.count = [lights.len() as f32, SHADOW_BINS as f32, rows.len() as f32, 0.0];
    Some(Lights2dFrame { cb: f, cookies, rows, shadow: None, no_self_shadow })
}

/// The world polygons of the enabled ShadowCaster2D components (id = 1 + index), and the ids of those that do
/// not shadow themselves by object.
fn shadow_casters_2d(
    db: &mut AssetDatabase,
    scene: &Scene,
    sprites: &mut SpriteQuads,
) -> (Vec<Caster2d>, FastMap<ObjectId, f32>) {
    let (mut out, mut own) = (Vec::new(), FastMap::default());
    for &cid in scene.view::<ShadowCaster2D>().iter() {
        let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
        let Some(sc) = e.data.downcast_ref::<ShadowCaster2D>() else { continue };
        if !e.enabled || !sc.casts_shadows || !scene.active_in_hierarchy(go) {
            continue;
        }
        let mut local: Vec<[f32; 2]> = sc.points();
        if local.len() < 2 {
            // The rectangle of the object's sprite.
            let Some(sid) = scene.find_component::<SpriteRenderer>(go) else { continue };
            let sp = scene.get_as::<SpriteRenderer>(sid).expect("found").clone();
            let tex = sprites.sprite_texture(db, sid, &sp.sprite);
            let (w, h) = sprite_size(tex.as_ref(), &sp);
            local = vec![[-w * 0.5, -h * 0.5], [w * 0.5, -h * 0.5], [w * 0.5, h * 0.5], [-w * 0.5, h * 0.5]];
        }
        let world = scene.local_to_world(go);
        let poly: Vec<Vec2> = local
            .iter()
            .map(|p| {
                let w = world.transform_point(Vec3::new(p[0], p[1], 0.0));
                Vec2::new(w.x, w.y)
            })
            .collect();
        let id = out.len() as f32 + 1.0;
        if !sc.self_shadows {
            own.insert(go, id);
        }
        out.push((id, poly));
    }
    (out, own)
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The view's 2D lights with their shadow map written; None without any enabled Light2D.
    pub(super) fn prepare_lights2d(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        frustum: &Frustum,
    ) -> Option<Lights2dFrame<View>> {
        // The cookies need `self`, the shadow casters the texture cache of the sprites.
        let mut sprites = std::mem::take(&mut self.sprites);
        let cookie = |t: &Arc<Texture>| self.gpu_texture(t).map(|g| g.view.clone());
        let lights = gather_lights2d(db, scene, vp, frustum, &mut sprites, cookie);
        self.sprites = sprites;
        let mut lights = lights?;
        if !lights.rows.is_empty() {
            lights.shadow = Some(self.upload_shadow_rows(&lights.rows));
        }
        Some(lights)
    }

    /// Writes the shadow map rows into the 2D shadow texture (made larger when needed).
    #[cfg(target_os = "emscripten")]
    fn upload_shadow_rows(&mut self, rows: &[Vec<[f32; 2]>]) -> View {
        let n = rows.len() as u32;
        if self.shadow_2d.as_ref().is_none_or(|s| s.rows < n) {
            let rows_cap = n.next_power_of_two().max(4);
            let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("2D shadow maps"),
                size: wgpu::Extent3d { width: SHADOW_BINS, height: rows_cap, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = View::new(texture.create_view(&Default::default()));
            self.shadow_2d = Some(ShadowMap2d { texture, view, rows: rows_cap });
        }
        let s = self.shadow_2d.as_ref().expect("created");
        let data: Vec<f32> = rows.iter().flatten().flat_map(|t| [t[0], t[1]]).collect();
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &s.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SHADOW_BINS * 8), rows_per_image: Some(n) },
            wgpu::Extent3d { width: SHADOW_BINS, height: n, depth_or_array_layers: 1 },
        );
        s.view.clone()
    }
}

/// The world x axis of a sprite (xy) and its flips (-1 flipped), for its lit vertices.
pub(super) fn world_axis(world: &Mat4, flip_x: f32, flip_y: f32) -> [f32; 4] {
    let a = world.transform_point(Vec3::RIGHT) - world.transform_point(Vec3::ZERO);
    [a.x, a.y, flip_x, flip_y]
}

pub(super) fn lit_vertex(v: &SpriteVertex, axis: [f32; 4]) -> SpriteLitVertex {
    SpriteLitVertex { pos: v.pos, uv: v.uv, color: v.color, axis }
}

/// A run of lit quads with one texture, filter, sorting layer, shadow caster id and normal map.
pub(super) struct LitBatch {
    pub tex: Option<Arc<Texture>>,
    pub point: bool,
    pub count: u32,
    pub layer: f32,
    pub caster: f32,
    pub normal: String,
}

impl LitBatch {
    pub(super) fn new(tex: Option<Arc<Texture>>, point: bool, count: u32, layer: f32, caster: f32) -> Self {
        let normal = tex.as_ref().map(|t| t.normal_map.clone()).unwrap_or_default();
        LitBatch { tex, point, count, layer, caster, normal }
    }
}

/// Appends `b`, merged with the last batch when it draws the same way.
pub(super) fn push_lit(batches: &mut Vec<LitBatch>, b: LitBatch) {
    if let Some(last) = batches.last_mut()
        && last.point == b.point
        && last.layer == b.layer
        && last.caster == b.caster
        && last.tex.as_ref().map(Arc::as_ptr) == b.tex.as_ref().map(Arc::as_ptr)
    {
        last.count += b.count;
        return;
    }
    batches.push(b);
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The sprite and tile quads lit by the view's 2D lights: one draw per batch.
    #[allow(clippy::too_many_arguments)]
    #[cfg(target_os = "emscripten")]
    pub(super) fn draw_lit_sprites(
        &mut self,
        db: &mut AssetDatabase,
        out: &mut Vec<Prepared>,
        frame_ref: UniformRef,
        format: wgpu::TextureFormat,
        l2d: &Lights2dFrame<View>,
        verts: &[SpriteLitVertex],
        batches: Vec<LitBatch>,
    ) {
        let stream = self.push_stream(bytemuck::cast_slice(verts));
        let program = self.programs.sprite.clone();
        let mut key = PipelineKey::new(&program, VertexKind::Sprite, Some(format), Some(DEPTH_FORMAT));
        key.cull = rhi::Cull::None;
        key.depth_mode = DepthMode::Test;
        key.blend = Blend::Alpha;
        let pipeline = self.pipeline(&program, &key);
        let lights_ref = self.push_cb(&l2d.cb);
        let mut first = 0;
        for b in batches {
            let count = b.count;
            let name = b.tex.as_ref().map_or_else(|| "untextured".to_owned(), |t| t.name.clone());
            if !self.capture.record(|| sprite_event("Sprite (2D lights)", &name, count)) {
                first += count;
                continue;
            }
            let view = b
                .tex
                .as_ref()
                .and_then(|t| self.gpu_texture(t))
                .map_or_else(|| self.fallbacks.white.clone(), |g| g.view.clone());
            let point = b.point || b.tex.as_ref().is_some_and(|t| t.filter_mode == 0);
            let sampler = if point { self.samplers.point.clone() } else { self.samplers.ui.clone() };
            // Normal maps hold directions: read without the sRGB curve.
            let normal = (!b.normal.is_empty())
                .then(|| db.load_texture(&b.normal))
                .flatten()
                .and_then(|t| self.gpu_texture(&t))
                .map(|g| g.view_linear.clone());
            let mut o = ObjectCb::zeroed();
            o.tint = [b.layer, b.caster, if normal.is_some() { 1.0 } else { 0.0 }, 0.0];
            let obj = self.push_cb(&o);
            let mut binds =
                Binds::default().cb(0, frame_ref).cb(1, obj).cb(5, lights_ref).tex(0, &view).sam(2, &sampler);
            if let Some(n) = &normal {
                binds = binds.tex(2, n);
            }
            if let Some(s) = &l2d.shadow {
                binds = binds.tex(27, s);
            }
            for (i, c) in l2d.cookies.iter().enumerate() {
                if let Some(c) = c {
                    binds = binds.tex(28 + i as u32, c);
                }
            }
            let (bind_group, offsets) = self.bind(&program, &binds);
            out.push(Prepared {
                stencil: 0,
                indirect: None,
                pipeline: pipeline.clone(),
                bind_group,
                offsets,
                vbs: smallvec![stream.clone()],
                ib: None,
                count,
                first,
                instances: 0..1,
                scissor: None,
            });
            self.stats.draw_calls += 1;
            first += count;
        }
    }
}
