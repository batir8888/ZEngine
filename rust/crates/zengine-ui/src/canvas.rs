//! Runtime canvas UI (C++ UI.h / UI.cpp `UISystem`): layout of RectTransforms below canvases
//! (ScreenSpaceOverlay, ScreenSpaceCamera, WorldSpace), layout groups, ContentSizeFitter, CanvasGroup,
//! RectMask2D / Mask, ScrollRect, Rich Text / Outline / Shadow / inline sprite icons, draw data for
//! images, text, toggles and sliders, pointer events (enter/exit/down/up/click) and keyboard/gamepad focus.
//!
//! The components live in zengine-scene (`Canvas`, `RectTransform`, `UIImage`, ...). UI Toolkit documents
//! ([`UiDocumentSystem`]) are drawn after the canvases and take the pointer first.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use zengine_assets::{AssetDatabase, Texture, UiBatch, UiDrawData, UiVertex};
use zengine_core::{FastMap, ObjectId};
use zengine_math::{Color, DEG2RAD, Mat4, Vec2, Vec3, clamp, lerp};
use zengine_scene::Scene;
use zengine_scene::components::{
    Camera, Canvas, CanvasGroup, CanvasRenderMode, CanvasScaleMode, CanvasScreenMatchMode, ContentSizeFitter, FitMode,
    HorizontalLayoutGroup, LayoutElement, LayoutGroupBase, Mask, RectMask2D, RectTransform, ScrollMovementType,
    ScrollRect, UIButton, UIImage, UINavigationMode, UIOutline, UIShadow, UISlider, UIText, UIToggle,
    VerticalLayoutGroup, camera_view,
};

use crate::font::{FontAtlas, FontLibrary, GlyphInfo, next_codepoint, quantize_world_pixel_size};
use crate::uidocument::UiDocumentSystem;

/// Canvas UI event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum UiEventKind {
    Click = 0,
    ValueChanged = 1,
    PointerEnter = 2,
    PointerExit = 3,
    PointerDown = 4,
    PointerUp = 5,
}

/// A button click, toggle/slider value change, or pointer transition on a UI element.
///
/// For `Click` and `ValueChanged`, `component` is the `UIButton` / `UIToggle` / `UISlider` component id.
/// For `PointerEnter` / `PointerExit` / `PointerDown` / `PointerUp`, `component` is the target `GameObject` id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiEvent {
    pub component: ObjectId,
    pub kind: UiEventKind,
    pub value: f32,
}

/// Frame input for canvas UI interaction (pointer, scroll wheel, keyboard and gamepad focus navigation).
#[derive(Clone, Copy, Debug, Default)]
pub struct UiInput {
    pub mouse: Vec2,
    pub mouse_down: bool,
    pub wheel: f32,
    /// Discrete navigation step (-1, 0, +1) along X (left/right arrows, D-pad, stick).
    pub nav_x: i32,
    /// Discrete navigation step (-1, 0, +1) along Y (+1 up, -1 down).
    pub nav_y: i32,
    pub tab_next: bool,
    pub tab_prev: bool,
    pub submit: bool,
    pub cancel: bool,
    pub enabled: bool,
}

/// 2D affine map: (x, y) -> (a x + c y + tx, b x + d y + ty).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    tx: f32,
    ty: f32,
}

impl Default for Affine {
    fn default() -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 }
    }
}

impl Affine {
    fn apply(&self, p: Vec2) -> Vec2 {
        Vec2::new(self.a * p.x + self.c * p.y + self.tx, self.b * p.x + self.d * p.y + self.ty)
    }
    /// `self` first, then `o`.
    fn then(&self, o: &Affine) -> Affine {
        Affine {
            a: o.a * self.a + o.c * self.b,
            b: o.b * self.a + o.d * self.b,
            c: o.a * self.c + o.c * self.d,
            d: o.b * self.c + o.d * self.d,
            tx: o.a * self.tx + o.c * self.ty + o.tx,
            ty: o.b * self.tx + o.d * self.ty + o.ty,
        }
    }
    fn invert(&self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return None;
        }
        let id = 1.0 / det;
        let (a, b, c, d) = (self.d * id, -self.b * id, -self.c * id, self.a * id);
        Some(Affine { a, b, c, d, tx: -(a * self.tx + c * self.ty), ty: -(b * self.tx + d * self.ty) })
    }
}

/// Perspective/orthographic screen projection for a `WorldSpace` canvas.
/// Maps canvas `(cx, cy, 1)` -> homogeneous screen pixel `(px*w, py*w, w)` via a 3x3 row-vector matrix `h`.
#[derive(Clone, Copy, Debug)]
struct WorldProj {
    /// Row-vector homography: `[cx, cy, 1] * h = [px*w, py*w, w]`.
    h: [[f32; 3]; 3],
    /// Inverse of `h` for screen pixel -> canvas point hit-testing.
    inv: Option<[[f32; 3]; 3]>,
    /// Approximate pixels per canvas unit at canvas center (for font raster size).
    approx_scale: f32,
}

impl WorldProj {
    fn from_mvp(mvp: Mat4, vp: [f32; 4], center: Vec2) -> Self {
        let [vx, vy, vw, vh] = vp;
        let hw = 0.5 * vw;
        let hh = 0.5 * vh;
        let cx0 = vx + hw;
        let cy0 = vy + hh;
        let m = mvp.m;
        let row = |r: usize| [m[r][0] * hw + m[r][3] * cx0, -m[r][1] * hh + m[r][3] * cy0, m[r][3]];
        let h = [row(0), row(1), row(3)];
        let inv = invert_3x3(h);
        let mut s = Self { h, inv, approx_scale: 1.0 };
        if let (Some(p0), Some(px), Some(py)) = (
            s.project(center),
            s.project(Vec2::new(center.x + 1.0, center.y)),
            s.project(Vec2::new(center.x, center.y + 1.0)),
        ) {
            let dx = ((px.x - p0.x).powi(2) + (px.y - p0.y).powi(2)).sqrt();
            let dy = ((py.x - p0.x).powi(2) + (py.y - p0.y).powi(2)).sqrt();
            s.approx_scale = ((dx + dy) * 0.5).max(0.01);
        }
        s
    }

    fn project(&self, c: Vec2) -> Option<Vec2> {
        let w = c.x * self.h[0][2] + c.y * self.h[1][2] + self.h[2][2];
        if w <= 1e-4 {
            return None;
        }
        let x = (c.x * self.h[0][0] + c.y * self.h[1][0] + self.h[2][0]) / w;
        let y = (c.x * self.h[0][1] + c.y * self.h[1][1] + self.h[2][1]) / w;
        Some(Vec2::new(x, y))
    }

    fn unproject(&self, px: Vec2) -> Option<Vec2> {
        let inv = self.inv?;
        let w = px.x * inv[0][2] + px.y * inv[1][2] + inv[2][2];
        if w.abs() < 1e-6 {
            return None;
        }
        let cx = (px.x * inv[0][0] + px.y * inv[1][0] + inv[2][0]) / w;
        let cy = (px.x * inv[0][1] + px.y * inv[1][1] + inv[2][1]) / w;
        // Reject points that map behind the camera.
        let cw = cx * self.h[0][2] + cy * self.h[1][2] + self.h[2][2];
        if cw <= 1e-4 {
            return None;
        }
        Some(Vec2::new(cx, cy))
    }
}

fn invert_3x3(m: [[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let a = m[0][0];
    let b = m[0][1];
    let c = m[0][2];
    let d = m[1][0];
    let e = m[1][1];
    let f = m[1][2];
    let g = m[2][0];
    let h = m[2][1];
    let i = m[2][2];
    let c00 = e * i - f * h;
    let c01 = -(d * i - f * g);
    let c02 = d * h - e * g;
    let det = a * c00 + b * c01 + c * c02;
    if det.abs() < 1e-12 {
        return None;
    }
    let id = 1.0 / det;
    let c10 = -(b * i - c * h);
    let c11 = a * i - c * g;
    let c12 = -(a * h - b * g);
    let c20 = b * f - c * e;
    let c21 = -(a * f - c * d);
    let c22 = a * e - b * d;
    Some([[c00 * id, c10 * id, c20 * id], [c01 * id, c11 * id, c21 * id], [c02 * id, c12 * id, c22 * id]])
}

#[derive(Clone, Copy, Debug)]
struct Node {
    /// Element rect in its parent's space (canvas units, y up).
    min: Vec2,
    size: Vec2,
    /// Parent space -> canvas space.
    world: Affine,
    parent_size: Vec2,
    /// Canvas pixels per unit.
    scale: f32,
    canvas: ObjectId,
    /// Viewport origin in screen pixels (top-left).
    vp_origin: Vec2,
    /// Viewport height in pixels (for the y flip).
    vp_height: f32,
    /// Present for `WorldSpace` canvases.
    world_proj: Option<WorldProj>,
    /// Inherited CanvasGroup opacity.
    alpha: f32,
    /// Inherited CanvasGroup interactability.
    interactable: bool,
    /// Inherited CanvasGroup raycast blocking.
    blocks_raycasts: bool,
    /// Active pixel clip rectangle `[x0, y0, x1, y1]` from ancestor `RectMask2D`/`Mask`/camera viewport.
    clip: Option<[f32; 4]>,
    /// Precomputed screen-space AABB `[x0, y0, x1, y1]` for fast pointer hit-test rejection before `Affine::invert`.
    screen_bounds: Option<[f32; 4]>,
    /// True when the node has no perspective projection or rotation/shear (screen AABB equals exact hit region).
    axis_aligned: bool,
}

impl Default for Node {
    fn default() -> Self {
        Self {
            min: Vec2::new(0.0, 0.0),
            size: Vec2::new(0.0, 0.0),
            world: Affine::default(),
            parent_size: Vec2::new(0.0, 0.0),
            scale: 1.0,
            canvas: 0,
            vp_origin: Vec2::new(0.0, 0.0),
            vp_height: 0.0,
            world_proj: None,
            alpha: 1.0,
            interactable: true,
            blocks_raycasts: true,
            clip: None,
            screen_bounds: None,
            axis_aligned: true,
        }
    }
}

impl Node {
    /// Canvas-space point -> screen pixels (top-left origin).
    fn corner_opt(&self, x: f32, y: f32) -> Option<Vec2> {
        let c = self.world.apply(Vec2::new(x, y));
        if let Some(wp) = &self.world_proj {
            wp.project(c)
        } else {
            Some(Vec2::new(self.vp_origin.x + c.x * self.scale, self.vp_origin.y + self.vp_height - c.y * self.scale))
        }
    }

    /// Corners of a rect in element space: top-left, top-right, bottom-right, bottom-left (pixels).
    /// Returns `None` if any corner lies behind the camera in `WorldSpace`.
    fn rect_corners_opt(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<[Vec2; 4]> {
        Some([self.corner_opt(x0, y1)?, self.corner_opt(x1, y1)?, self.corner_opt(x1, y0)?, self.corner_opt(x0, y0)?])
    }

    /// Screen pixel -> element space.
    fn local_point(&self, pixel: Vec2) -> Option<Vec2> {
        let canvas = if let Some(wp) = &self.world_proj {
            wp.unproject(pixel)?
        } else {
            Vec2::new(
                (pixel.x - self.vp_origin.x) / self.scale,
                (self.vp_origin.y + self.vp_height - pixel.y) / self.scale,
            )
        };
        Some(self.world.invert()?.apply(canvas))
    }

    /// Screen-space axis-aligned bounding box `[x0, y0, x1, y1]` of an element-space rect.
    fn screen_aabb(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Option<[f32; 4]> {
        let c = self.rect_corners_opt(x0, y0, x1, y1)?;
        let (mut mn_x, mut mn_y, mut mx_x, mut mx_y) = (c[0].x, c[0].y, c[0].x, c[0].y);
        for p in &c[1..] {
            mn_x = mn_x.min(p.x);
            mn_y = mn_y.min(p.y);
            mx_x = mx_x.max(p.x);
            mx_y = mx_y.max(p.y);
        }
        Some([mn_x, mn_y, mx_x, mx_y])
    }
}

fn intersect_clip(a: Option<[f32; 4]>, b: [f32; 4]) -> [f32; 4] {
    match a {
        Some(p) => [p[0].max(b[0]), p[1].max(b[1]), p[2].min(b[2]), p[3].min(b[3])],
        None => b,
    }
}

fn clip_contains(clip: Option<[f32; 4]>, p: Vec2) -> bool {
    match clip {
        Some([x0, y0, x1, y1]) => p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1,
        None => true,
    }
}

fn mul(a: Vec2, b: Vec2) -> Vec2 {
    Vec2::new(a.x * b.x, a.y * b.y)
}

static SRGB_TO_LIN_LUT: LazyLock<[f32; 257]> = LazyLock::new(|| {
    let mut t = [0.0f32; 257];
    for (i, slot) in t.iter_mut().enumerate() {
        *slot = (i as f32 / 255.0).powf(2.2);
    }
    t
});

#[inline]
fn to_linear(c: f32) -> f32 {
    if c <= 0.0 {
        return 0.0;
    }
    if c > 1.0 {
        return c.powf(2.2);
    }
    let scaled = c * 255.0;
    let idx = scaled as usize;
    let frac = scaled - idx as f32;
    let lut = &*SRGB_TO_LIN_LUT;
    lut[idx] + (lut[idx + 1] - lut[idx]) * frac
}

#[inline]
fn color_to_linear(c: Color) -> [f32; 4] {
    [to_linear(c.r), to_linear(c.g), to_linear(c.b), c.a]
}

fn same_texture(a: &Option<Arc<Texture>>, b: &Option<Arc<Texture>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

/// `p`: top-left, top-right, bottom-right, bottom-left (pixels), with pre-linearised `[r, g, b, a]`.
#[allow(clippy::too_many_arguments)]
fn add_quad_linear(
    out: &mut UiDrawData,
    tex: Option<Arc<Texture>>,
    p: &[Vec2; 4],
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    color: [f32; 4],
    clip: Option<[f32; 4]>,
) {
    if let Some([cx0, cy0, cx1, cy1]) = clip
        && (cx1 <= cx0 || cy1 <= cy0)
    {
        return;
    }
    let v = |pos: Vec2, u: f32, vv: f32| UiVertex { pos: [pos.x, pos.y], uv: [u, vv], color };
    let q = [v(p[0], u0, v0), v(p[1], u1, v0), v(p[2], u1, v1), v(p[3], u0, v1)];
    let first = out.vertices.len() as u32;
    out.vertices.extend([0, 1, 2, 0, 2, 3].map(|i| q[i]));
    if let Some(last) = out.batches.last_mut()
        && same_texture(&last.texture, &tex)
        && last.view.is_none()
        && last.clip == clip
    {
        last.count += 6;
    } else {
        out.batches.push(UiBatch { first, count: 6, texture: tex, view: None, clip });
    }
}

/// `p`: top-left, top-right, bottom-right, bottom-left (pixels).
#[allow(clippy::too_many_arguments)]
fn add_quad(
    out: &mut UiDrawData,
    tex: Option<Arc<Texture>>,
    p: &[Vec2; 4],
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    c: Color,
    clip: Option<[f32; 4]>,
) {
    add_quad_linear(out, tex, p, u0, v0, u1, v1, color_to_linear(c), clip);
}

fn tint(c: Color, t: Color) -> Color {
    Color::rgba(c.r * t.r, c.g * t.g, c.b * t.b, c.a * t.a)
}

fn apply_alpha(c: Color, alpha: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a * alpha)
}

/// Most quads a tiled image makes; beyond that its tiles stretch instead (a tiny sprite on a huge rect).
const MAX_TILES: usize = 4096;

/// Spans of `start..end` covered by tiles of `size`, from the start, with the fraction of a tile each one shows (the
/// last one may be cut). A non-positive `size` gives one stretched span.
fn tile_spans(start: f32, end: f32, size: f32) -> impl Iterator<Item = (f32, f32, f32)> + Clone {
    let mut a = start;
    std::iter::from_fn(move || {
        if a >= end || (a != start && a >= end - 1e-4) {
            return None;
        }
        let next = a + size;
        // A tiny step at large coordinates may round back to a. Stretch the remainder.
        let tiled = size > 1e-6 && next > a;
        let b = if tiled { next.min(end) } else { end };
        let span = (a, b, if tiled { (b - a) / size } else { 1.0 });
        a = b;
        Some(span)
    })
    .take(MAX_TILES)
}

/// A sliced or tiled image (Unity's `Image.Type.Sliced` / `Tiled`): the sprite's border (texture import settings, in
/// source pixels) keeps the corners at their size; sliced stretches the edges and the middle, tiled repeats them at
/// the sprite's size. Borders larger than the rect shrink to fit it. `rect` is x0, y0, x1, y1 in element space.
fn emit_bordered(n: &Node, out: &mut UiDrawData, tex: &Arc<Texture>, img: &UIImage, rect: [f32; 4], color: Color) {
    let [x0, y0, x1, y1] = rect;
    let tex_w = if tex.source_width > 0 { tex.source_width } else { tex.width }.max(1) as f32;
    let tex_h = if tex.source_height > 0 { tex.source_height } else { tex.height }.max(1) as f32;
    let (u0, v_top, u1, v_bot, sw, sh, raw_border) = if let Some((_, sub)) = zengine_assets::split_sub_ref(&img.sprite)
        && let Some(reg) = tex.sprite_region(sub)
    {
        let rx = reg.rect[0].clamp(0.0, tex_w);
        let ry = reg.rect[1].clamp(0.0, tex_h);
        let rw = reg.rect[2].max(0.0).min(tex_w - rx);
        let rh = reg.rect[3].max(0.0).min(tex_h - ry);
        if rw <= 0.0 || rh <= 0.0 {
            return;
        }
        (
            rx / tex_w,
            1.0 - (ry + rh) / tex_h,
            (rx + rw) / tex_w,
            1.0 - ry / tex_h,
            rw,
            rh,
            reg.border.map(|v| v.max(0.0)),
        )
    } else {
        (0.0, 0.0, 1.0, 1.0, tex_w, tex_h, tex.sprite_border.map(|v| v.max(0) as f32))
    };
    let [l, b, r, t] = raw_border;
    let (l, r) = if l + r > sw { (l * sw / (l + r), r * sw / (l + r)) } else { (l, r) };
    let (b, t) = if b + t > sh { (b * sh / (b + t), t * sh / (b + t)) } else { (b, t) };
    let ppu = img.pixels_per_unit_multiplier.max(0.01);
    let fit = |lo: f32, hi: f32, size: f32| {
        let (lo, hi) = (lo / ppu, hi / ppu);
        if lo + hi > size && lo + hi > 0.0 { (lo * size / (lo + hi), hi * size / (lo + hi)) } else { (lo, hi) }
    };
    let (bl, br) = fit(l, r, (x1 - x0).max(0.0));
    let (bb, bt) = fit(b, t, (y1 - y0).max(0.0));
    let xs = [x0, x0 + bl, x1 - br, x1];
    let ys = [y0, y0 + bb, y1 - bt, y1];
    let us = [u0, u0 + l / tex_w, u1 - r / tex_w, u1];
    let vs = [v_bot, v_bot - b / tex_h, v_top + t / tex_h, v_top];
    let mut tiled = img.image_type == UIImage::TILED;
    let (tile_w, tile_h) = ((sw - l - r) / ppu, (sh - b - t) / ppu);
    if tiled {
        let count = |len: f32, size: f32| if size > 1e-6 { (len / size).ceil().max(1.0) as usize } else { 1 };
        let (nx, ny) = (count(xs[2] - xs[1], tile_w), count(ys[2] - ys[1], tile_h));
        tiled = nx <= MAX_TILES && ny <= MAX_TILES && nx * ny + 2 * (nx + ny) <= MAX_TILES;
    }
    for j in 0..3 {
        for i in 0..3 {
            if i == 1 && j == 1 && !img.fill_center {
                continue;
            }
            if xs[i + 1] - xs[i] <= 1e-6 || ys[j + 1] - ys[j] <= 1e-6 {
                continue;
            }
            let x_spans = tile_spans(xs[i], xs[i + 1], if tiled && i == 1 { tile_w } else { 0.0 });
            let y_spans = tile_spans(ys[j], ys[j + 1], if tiled && j == 1 { tile_h } else { 0.0 });
            for (ya, yb, fy) in y_spans {
                let v_bottom = vs[j];
                let v_top = vs[j] + (vs[j + 1] - vs[j]) * fy;
                for (xa, xb, fx) in x_spans.clone() {
                    let u_right = us[i] + (us[i + 1] - us[i]) * fx;
                    if let Some(p) = n.rect_corners_opt(xa, ya, xb, yb) {
                        add_quad(out, Some(tex.clone()), &p, us[i], v_top, u_right, v_bottom, color, n.clip);
                    }
                }
            }
        }
    }
}

/// Intrinsic / preferred layout metrics for a UI element along one axis: `(min, preferred, flexible)`.
#[derive(Clone, Copy, Debug, Default)]
struct AxisMetrics {
    min: f32,
    preferred: f32,
    flexible: f32,
}

fn measure_text_size(tx: &UIText, db: &AssetDatabase, max_w: f32) -> Vec2 {
    if tx.text.is_empty() || tx.font_size <= 0.5 {
        return Vec2::new(0.0, 0.0);
    }
    let px = (tx.font_size.round() as i32).max(6);
    let Some(atlas) = FontLibrary::get().atlas(Some(db), &tx.font, px) else {
        return Vec2::new(0.0, tx.font_size);
    };
    let k = tx.font_size / atlas.pixel_size as f32;
    let tokens = tokenize_rich_text(&tx.text, tx.color, tx.font_size, tx.rich_text);
    let mut width = 0.0f32;
    let mut line_count = 1;
    let mut pen = 0.0f32;
    let mut prev = 0u32;
    let limit = if tx.wrap && max_w > 0.0 { max_w } else { 1e30 };
    for tok in tokens {
        match tok {
            RichToken::Newline => {
                width = width.max(pen);
                line_count += 1;
                pen = 0.0;
                prev = 0;
            }
            RichToken::Glyph { cp, size_scale, .. } => {
                let Some(gi) = atlas.glyph(cp) else { continue };
                let sk = k * size_scale;
                let adv = gi.advance * sk;
                if prev != 0 {
                    pen += atlas.kerning(prev, cp) * sk;
                }
                if pen + adv > limit && pen > 0.0 {
                    width = width.max(pen);
                    line_count += 1;
                    pen = 0.0;
                }
                pen += adv;
                prev = cp;
            }
            RichToken::Sprite { size_scale, .. } => {
                let sz = atlas.line_height * k * size_scale * 0.9;
                if pen + sz > limit && pen > 0.0 {
                    width = width.max(pen);
                    line_count += 1;
                    pen = 0.0;
                }
                pen += sz;
                prev = 0;
            }
        }
    }
    Vec2::new(width.max(pen), atlas.line_height * k * line_count as f32)
}

fn is_layout_ignored(scene: &Scene, go: ObjectId) -> bool {
    scene.get_component::<LayoutElement>(go).is_some_and(|le| {
        scene.find_component::<LayoutElement>(go).and_then(|c| scene.component(c)).is_some_and(|e| e.enabled)
            && le.ignore_layout
    })
}

fn active_layout_group(scene: &Scene, go: ObjectId) -> Option<(bool, LayoutGroupBase)> {
    if let Some(cid) = scene.find_component::<VerticalLayoutGroup>(go)
        && scene.component(cid).is_some_and(|e| e.enabled)
        && let Some(v) = scene.get_as::<VerticalLayoutGroup>(cid)
    {
        return Some((true, v.base.clone()));
    }
    if let Some(cid) = scene.find_component::<HorizontalLayoutGroup>(go)
        && scene.component(cid).is_some_and(|e| e.enabled)
        && let Some(h) = scene.get_as::<HorizontalLayoutGroup>(cid)
    {
        return Some((false, h.base.clone()));
    }
    None
}

fn measure_axis(
    scene: &Scene,
    db: &AssetDatabase,
    go: ObjectId,
    vertical: bool,
    depth: u32,
    memo: &mut FastMap<(ObjectId, bool), AxisMetrics>,
) -> AxisMetrics {
    if depth > 32 {
        return AxisMetrics::default();
    }
    if let Some(&cached) = memo.get(&(go, vertical)) {
        return cached;
    }
    let mut m = if let Some((is_vert, base)) = active_layout_group(scene, go) {
        let mut kids: Vec<AxisMetrics> = Vec::new();
        for &child in scene.transform(go).children() {
            if !scene.get(child).is_some_and(|g| g.active_self()) {
                continue;
            }
            if scene.get_component::<RectTransform>(child).is_none() || is_layout_ignored(scene, child) {
                continue;
            }
            kids.push(measure_axis(scene, db, child, vertical, depth + 1, memo));
        }
        let pad =
            if vertical { base.padding_top + base.padding_bottom } else { base.padding_left + base.padding_right };
        let along = is_vert == vertical;
        if along {
            let mut min_sum = pad;
            let mut pref_sum = pad;
            let mut flex_sum = 0.0f32;
            for (idx, km) in kids.iter().enumerate() {
                if idx > 0 {
                    min_sum += base.spacing;
                    pref_sum += base.spacing;
                }
                min_sum += km.min;
                pref_sum += km.preferred.max(km.min);
                flex_sum += km.flexible.max(0.0);
            }
            AxisMetrics { min: min_sum, preferred: pref_sum, flexible: flex_sum }
        } else {
            let mut min_max = 0.0f32;
            let mut pref_max = 0.0f32;
            let mut flex_max = 0.0f32;
            for km in &kids {
                min_max = min_max.max(km.min);
                pref_max = pref_max.max(km.preferred.max(km.min));
                flex_max = flex_max.max(km.flexible);
            }
            AxisMetrics { min: min_max + pad, preferred: pref_max + pad, flexible: flex_max }
        }
    } else if let Some(tx) = scene.get_component::<UIText>(go) {
        let wrap_w = scene.get_component::<RectTransform>(go).map_or(0.0, |rt| rt.size_delta.x.max(0.0));
        let sz = measure_text_size(tx, db, if vertical { wrap_w } else { 0.0 });
        let v = if vertical { sz.y } else { sz.x };
        AxisMetrics { min: 0.0, preferred: v, flexible: 0.0 }
    } else if let Some(rt) = scene.get_component::<RectTransform>(go) {
        let v = if vertical { rt.size_delta.y.max(0.0) } else { rt.size_delta.x.max(0.0) };
        AxisMetrics { min: v, preferred: v, flexible: 0.0 }
    } else {
        AxisMetrics::default()
    };

    if let Some(cid) = scene.find_component::<LayoutElement>(go)
        && scene.component(cid).is_some_and(|e| e.enabled)
        && let Some(le) = scene.get_as::<LayoutElement>(cid)
    {
        let (mn, pr, fl) = if vertical {
            (le.min_height, le.preferred_height, le.flexible_height)
        } else {
            (le.min_width, le.preferred_width, le.flexible_width)
        };
        if mn >= 0.0 {
            m.min = mn;
        }
        if pr >= 0.0 {
            m.preferred = pr;
        }
        if fl >= 0.0 {
            m.flexible = fl;
        }
    }
    m.preferred = m.preferred.max(m.min);
    memo.insert((go, vertical), m);
    m
}

/// Computes `(min, size)` overrides in parent space for all non-ignored children of a layout group.
#[allow(clippy::too_many_arguments)]
fn layout_group_rects(
    scene: &Scene,
    db: &AssetDatabase,
    parent: ObjectId,
    pmin: Vec2,
    psize: Vec2,
    is_vert: bool,
    base: &LayoutGroupBase,
    memo: &mut FastMap<(ObjectId, bool), AxisMetrics>,
) -> HashMap<ObjectId, (Vec2, Vec2)> {
    let mut children: Vec<ObjectId> = scene
        .transform(parent)
        .children()
        .iter()
        .copied()
        .filter(|&c| {
            scene.get(c).is_some_and(|g| g.active_self())
                && scene.get_component::<RectTransform>(c).is_some()
                && !is_layout_ignored(scene, c)
        })
        .collect();
    if base.reverse_arrangement {
        children.reverse();
    }
    let mut out = HashMap::with_capacity(children.len());
    if children.is_empty() {
        return out;
    }

    let inner_x = pmin.x + base.padding_left;
    let inner_y = pmin.y + base.padding_bottom;
    let inner_w = (psize.x - base.padding_left - base.padding_right).max(0.0);
    let inner_h = (psize.y - base.padding_top - base.padding_bottom).max(0.0);

    let (vert_align, horiz_align) = (base.child_alignment / 3, base.child_alignment % 3);
    let n = children.len();
    let total_spacing = base.spacing * (n.saturating_sub(1) as f32);

    // Measure each child along main and cross axes.
    let mut main_sizes: Vec<f32> = Vec::with_capacity(n);
    let mut cross_sizes: Vec<f32> = Vec::with_capacity(n);
    let mut main_flex: Vec<f32> = Vec::with_capacity(n);
    let mut min_sum = 0.0f32;
    let mut pref_sum = 0.0f32;
    let mut flex_sum = 0.0f32;

    let ctrl_main = if is_vert { base.child_control_height } else { base.child_control_width };
    let ctrl_cross = if is_vert { base.child_control_width } else { base.child_control_height };
    let exp_main = if is_vert { base.child_force_expand_height } else { base.child_force_expand_width };
    let exp_cross = if is_vert { base.child_force_expand_width } else { base.child_force_expand_height };
    let avail_main = (if is_vert { inner_h } else { inner_w } - total_spacing).max(0.0);
    let avail_cross = if is_vert { inner_w } else { inner_h };

    let mut metrics_main: Vec<AxisMetrics> = Vec::with_capacity(n);
    for &c in &children {
        let Some(rt) = scene.get_component::<RectTransform>(c) else { continue };
        let mm = if ctrl_main {
            measure_axis(scene, db, c, is_vert, 0, memo)
        } else {
            let s = if is_vert { rt.size_delta.y.max(0.0) } else { rt.size_delta.x.max(0.0) };
            AxisMetrics { min: s, preferred: s, flexible: 0.0 }
        };
        let cm = if ctrl_cross {
            measure_axis(scene, db, c, !is_vert, 0, memo)
        } else {
            let s = if is_vert { rt.size_delta.x.max(0.0) } else { rt.size_delta.y.max(0.0) };
            AxisMetrics { min: s, preferred: s, flexible: 0.0 }
        };
        let fl = if exp_main { mm.flexible.max(1.0) } else { mm.flexible };
        min_sum += mm.min;
        pref_sum += mm.preferred;
        flex_sum += fl;
        metrics_main.push(mm);
        main_flex.push(fl);

        let cross_sz = if !ctrl_cross {
            cm.preferred
        } else if exp_cross || cm.flexible > 0.0 {
            avail_cross.max(cm.min)
        } else {
            cm.preferred.clamp(cm.min, avail_cross.max(cm.min))
        };
        cross_sizes.push(cross_sz);
    }

    // Distribute available main-axis space between min, preferred, and flexible.
    let extra_for_pref = (avail_main - min_sum).max(0.0);
    let pref_span = (pref_sum - min_sum).max(0.0);
    let pref_t = if pref_span > 1e-4 { (extra_for_pref / pref_span).clamp(0.0, 1.0) } else { 1.0 };
    let extra_for_flex = (avail_main - pref_sum).max(0.0);
    let mut used_main = total_spacing;
    for i in 0..n {
        let base_sz = if !ctrl_main {
            metrics_main[i].preferred
        } else {
            let mut s = lerp(metrics_main[i].min, metrics_main[i].preferred, pref_t);
            if flex_sum > 1e-4 && extra_for_flex > 0.0 {
                s += extra_for_flex * (main_flex[i] / flex_sum);
            }
            s
        };
        main_sizes.push(base_sz);
        used_main += base_sz;
    }

    let spare_main = (if is_vert { inner_h } else { inner_w } - used_main).max(0.0);
    let main_offset = match if is_vert { vert_align } else { horiz_align } {
        0 => 0.0,
        1 => spare_main * 0.5,
        _ => spare_main,
    };

    let mut cursor = main_offset;
    for (i, &c) in children.iter().enumerate() {
        let msz = main_sizes[i];
        let csz = cross_sizes[i];
        let spare_cross = (avail_cross - csz).max(0.0);
        let cross_off = match if is_vert { horiz_align } else { vert_align } {
            0 => 0.0,
            1 => spare_cross * 0.5,
            _ => spare_cross,
        };
        let (cmin, csize) = if is_vert {
            // Vertical layout fills top-down (canvas y is up).
            let y_top = inner_y + inner_h - cursor;
            (Vec2::new(inner_x + cross_off, y_top - msz), Vec2::new(csz, msz))
        } else {
            // Horizontal layout fills left-to-right; cross_off=0 is top in TextAlign (Upper*).
            let y_top = inner_y + inner_h - cross_off;
            (Vec2::new(inner_x + cursor, y_top - csz), Vec2::new(msz, csz))
        };
        out.insert(c, (cmin, csize));
        cursor += msz + base.spacing;
    }
    out
}

/// Stamp identifying all inputs that affect Canvas UI layout and vertex generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanvasCacheKey {
    scene_uid: u64,
    scene_ptr: usize,
    width: i32,
    height: i32,
    structure_version: u64,
    active_version: u64,
    db_version: u64,
    db_resolve_epoch: u64,
    font_generation: u64,
    hovered: ObjectId,
    pressed: ObjectId,
    selected: ObjectId,
    component_versions: [u64; 18],
    world_tf_hash: u64,
}

fn hash_transform_chain(scene: &Scene, mut go: ObjectId, mut h: u64) -> u64 {
    let mut depth = 0u32;
    while depth < 64 {
        h ^= u64::from(go).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h = h.wrapping_mul(0x1000_0000_01B3);
        h ^= scene.transform_version(go);
        h = h.wrapping_mul(0x1000_0000_01B3);
        let Some(parent) = scene.transform(go).parent() else { break };
        go = parent;
        depth += 1;
    }
    h
}

/// Lays out canvases, produces their draw data and handles pointer & keyboard/gamepad interaction.
#[derive(Default)]
pub struct UiSystem {
    nodes: HashMap<ObjectId, Node>,
    draw_order: Vec<ObjectId>,
    events: Vec<UiEvent>,
    pointer_events: Vec<UiEvent>,
    /// Interactable button/toggle/slider currently under pointer.
    hovered: ObjectId,
    /// Raw topmost raycast-target GameObject currently under pointer (for IPointerEnter/Exit).
    pointer_target: ObjectId,
    /// Raw target GameObject that received PointerDown.
    pointer_down_target: ObjectId,
    /// Interactable button/toggle/slider currently held down.
    pressed: ObjectId,
    /// Currently selected / focused selectable GameObject (`EventSystem.currentSelectedGameObject`).
    selected: ObjectId,
    /// Active ScrollRect being dragged by pointer.
    dragging_scroll: ObjectId,
    last_mouse: Vec2,
    pointer_over: bool,
    prev_down: bool,
    /// Identity of the scene of the last build.
    scene: usize,
    build_count: u64,
    canvas_rebuild_count: u64,
    built_w: i32,
    built_h: i32,
    layout_structure_version: u64,
    /// Memoisation table for `measure_axis` during a single layout pass (avoids O(2^D) on nested groups).
    measure_memo: FastMap<(ObjectId, bool), AxisMetrics>,
    /// Cached canvas geometry for steady frames where neither scene UI state nor interaction changed.
    canvas_cache_key: Option<CanvasCacheKey>,
    cached_canvas_draw: UiDrawData,
    cached_canvas_atlases: Vec<(Arc<FontAtlas>, u64)>,
    cached_has_pending_textures: bool,
    /// Lazily indexed lowercase file stem -> texture GUID for `<sprite=name>` inline rich-text icons.
    inline_sprite_db_ver: u64,
    inline_sprite_index: FastMap<String, String>,
    text_scratch: TextScratch,
    /// UI Toolkit documents, drawn after the canvases.
    documents: UiDocumentSystem,
}

impl UiSystem {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds so far.
    pub fn build_count(&self) -> u64 {
        self.build_count
    }
    /// Full canvas layout + geometry rebuilds so far (excludes dirty-cache hits).
    pub fn canvas_rebuild_count(&self) -> u64 {
        self.canvas_rebuild_count
    }
    /// Whether the last build was of `scene` at this size (the engine skips its own layout pass when a view was
    /// already built at the screen size since the previous tick).
    pub fn last_build_matches(&self, scene: &Scene, width: i32, height: i32) -> bool {
        self.scene == scene as *const Scene as usize && self.built_w == width && self.built_h == height
    }
    pub fn pointer_over_ui(&self) -> bool {
        self.pointer_over
    }
    pub fn hovered(&self) -> ObjectId {
        self.hovered
    }
    pub fn pressed(&self) -> ObjectId {
        self.pressed
    }
    /// Currently focused selectable GameObject (`EventSystem.currentSelectedGameObject`), or 0 when none.
    pub fn selected(&self) -> ObjectId {
        self.selected
    }
    /// Sets the currently focused UI GameObject (`EventSystem.SetSelectedGameObject`).
    pub fn set_selected(&mut self, go: ObjectId) {
        self.selected = go;
    }
    /// The UI Toolkit documents (C++ `Documents()`).
    pub fn documents(&self) -> &UiDocumentSystem {
        &self.documents
    }
    pub fn documents_mut(&mut self) -> &mut UiDocumentSystem {
        &mut self.documents
    }

    // ------------------------------------------------------------------ layout

    #[allow(clippy::too_many_arguments)]
    fn layout_children(
        &mut self,
        scene: &Scene,
        db: &AssetDatabase,
        parent: ObjectId,
        pmin: Vec2,
        psize: Vec2,
        pworld: &Affine,
        scale: f32,
        canvas: ObjectId,
        vp_origin: Vec2,
        vp_height: f32,
        world_proj: Option<WorldProj>,
        parent_alpha: f32,
        parent_interactable: bool,
        parent_blocks_raycasts: bool,
        parent_clip: Option<[f32; 4]>,
        memo: &mut FastMap<(ObjectId, bool), AxisMetrics>,
    ) {
        let overrides = active_layout_group(scene, parent)
            .map(|(is_vert, base)| layout_group_rects(scene, db, parent, pmin, psize, is_vert, &base, memo));

        for &child in scene.transform(parent).children() {
            let Some(rt) = scene.get_component::<RectTransform>(child) else { continue };
            let (mut min, mut size) = if let Some((omin, osize)) = overrides.as_ref().and_then(|m| m.get(&child)) {
                (*omin, *osize)
            } else {
                let amin = pmin + mul(rt.anchor_min, psize);
                let amax = pmin + mul(rt.anchor_max, psize);
                let size = (amax - amin) + rt.size_delta;
                let reference = amin + mul(amax - amin, rt.pivot);
                let pivot_pos = reference + rt.anchored_position;
                let min = pivot_pos - mul(rt.pivot, size);
                (min, size)
            };

            // ContentSizeFitter adjusts width/height around the pivot when not already overridden by a parent group.
            if overrides.as_ref().and_then(|m| m.get(&child)).is_none()
                && let Some(cid) = scene.find_component::<ContentSizeFitter>(child)
                && scene.component(cid).is_some_and(|e| e.enabled)
                && let Some(csf) = scene.get_as::<ContentSizeFitter>(cid)
            {
                let old_pivot_pos = min + mul(rt.pivot, size);
                if csf.horizontal_fit == FitMode::MinSize as i32 || csf.horizontal_fit == FitMode::PreferredSize as i32
                {
                    let mx = measure_axis(scene, db, child, false, 0, memo);
                    size.x = if csf.horizontal_fit == FitMode::MinSize as i32 { mx.min } else { mx.preferred };
                }
                if csf.vertical_fit == FitMode::MinSize as i32 || csf.vertical_fit == FitMode::PreferredSize as i32 {
                    let my = measure_axis(scene, db, child, true, 0, memo);
                    size.y = if csf.vertical_fit == FitMode::MinSize as i32 { my.min } else { my.preferred };
                }
                min = old_pivot_pos - mul(rt.pivot, size);
            }

            let pivot_pos = min + mul(rt.pivot, size);

            // Rotation / scale about the pivot.
            let rad = rt.rotation * DEG2RAD;
            let (sn, cs) = rad.sin_cos();
            let mut local = Affine {
                a: cs * rt.scale.x,
                b: sn * rt.scale.x,
                c: -sn * rt.scale.y,
                d: cs * rt.scale.y,
                tx: 0.0,
                ty: 0.0,
            };
            local.tx = pivot_pos.x - (local.a * pivot_pos.x + local.c * pivot_pos.y);
            local.ty = pivot_pos.y - (local.b * pivot_pos.x + local.d * pivot_pos.y);
            let world = local.then(pworld);

            // CanvasGroup propagation.
            let (mut alpha, mut interactable, mut blocks_raycasts) =
                (parent_alpha, parent_interactable, parent_blocks_raycasts);
            if let Some(cid) = scene.find_component::<CanvasGroup>(child)
                && scene.component(cid).is_some_and(|e| e.enabled)
                && let Some(cg) = scene.get_as::<CanvasGroup>(cid)
            {
                if cg.ignore_parent_groups {
                    alpha = clamp(cg.alpha, 0.0, 1.0);
                    interactable = cg.interactable;
                    blocks_raycasts = cg.blocks_raycasts;
                } else {
                    alpha *= clamp(cg.alpha, 0.0, 1.0);
                    interactable &= cg.interactable;
                    blocks_raycasts &= cg.blocks_raycasts;
                }
            }

            let axis_aligned = world_proj.is_none() && world.b.abs() < 1e-6 && world.c.abs() < 1e-6;
            let mut node = Node {
                min,
                size,
                world,
                parent_size: psize,
                scale,
                canvas,
                vp_origin,
                vp_height,
                world_proj,
                alpha,
                interactable,
                blocks_raycasts,
                clip: parent_clip,
                screen_bounds: None,
                axis_aligned,
            };
            node.screen_bounds = node.screen_aabb(min.x, min.y, min.x + size.x, min.y + size.y);
            self.nodes.insert(child, node);

            let Some(go) = scene.get(child) else { continue };
            if go.active_self() {
                if scene.active_in_hierarchy(child) {
                    self.draw_order.push(child);
                }

                // Compute child clip if this element carries an enabled RectMask2D or Mask.
                let mut child_clip = parent_clip;
                if let Some(cid) = scene.find_component::<RectMask2D>(child)
                    && scene.component(cid).is_some_and(|e| e.enabled)
                    && let Some(rm) = scene.get_as::<RectMask2D>(cid)
                    && let Some(r) = node.screen_aabb(
                        min.x + rm.padding_left,
                        min.y + rm.padding_bottom,
                        min.x + size.x - rm.padding_right,
                        min.y + size.y - rm.padding_top,
                    )
                {
                    child_clip = Some(intersect_clip(child_clip, r));
                }
                if let Some(cid) = scene.find_component::<Mask>(child)
                    && scene.component(cid).is_some_and(|e| e.enabled)
                    && let Some(r) = node.screen_aabb(min.x, min.y, min.x + size.x, min.y + size.y)
                {
                    child_clip = Some(intersect_clip(child_clip, r));
                }

                self.layout_children(
                    scene,
                    db,
                    child,
                    min,
                    size,
                    &world,
                    scale,
                    canvas,
                    vp_origin,
                    vp_height,
                    world_proj,
                    alpha,
                    interactable,
                    blocks_raycasts,
                    child_clip,
                    memo,
                );
            }
        }
    }

    fn resolve_camera(scene: &Scene, explicit: ObjectId) -> Option<(ObjectId, Camera)> {
        if explicit != 0
            && scene.is_alive(explicit)
            && scene.active_in_hierarchy(explicit)
            && let Some(cid) = scene.find_component::<Camera>(explicit)
            && scene.component(cid).is_some_and(|e| e.enabled)
            && let Some(cam) = scene.get_as::<Camera>(cid)
        {
            return Some((explicit, cam.clone()));
        }
        // Fallback: first enabled active camera without a render target texture (lowest depth or main).
        let mut best: Option<(i32, ObjectId, Camera)> = None;
        for (go, cid) in scene.first_of_each::<Camera>() {
            if !scene.active_in_hierarchy(go) || !scene.component(cid).is_some_and(|e| e.enabled) {
                continue;
            }
            let Some(cam) = scene.get_as::<Camera>(cid) else { continue };
            if !cam.target_texture.is_empty() {
                continue;
            }
            if best.as_ref().is_none_or(|(d, _, _)| cam.depth < *d) {
                best = Some((cam.depth, go, cam.clone()));
            }
        }
        best.map(|(_, go, cam)| (go, cam))
    }

    fn canvas_scale(cv: &Canvas, width: f32, height: f32) -> f32 {
        if cv.scale_mode == CanvasScaleMode::ConstantPixelSize as i32 {
            cv.scale_factor.max(0.01)
        } else {
            let rw = cv.reference_resolution.x.max(1.0);
            let rh = cv.reference_resolution.y.max(1.0);
            let sx = width / rw;
            let sy = height / rh;
            if cv.screen_match_mode == CanvasScreenMatchMode::Expand as i32 {
                sx.min(sy).max(1e-4)
            } else if cv.screen_match_mode == CanvasScreenMatchMode::Shrink as i32 {
                sx.max(sy).max(1e-4)
            } else {
                let lw = sx.max(1e-6).log2();
                let lh = sy.max(1e-6).log2();
                lerp(lw, lh, clamp(cv.match_, 0.0, 1.0)).exp2()
            }
        }
    }

    fn layout_canvas(
        &mut self,
        scene: &Scene,
        db: &AssetDatabase,
        cgo: ObjectId,
        width: i32,
        height: i32,
        memo: &mut FastMap<(ObjectId, bool), AxisMetrics>,
    ) {
        let Some(cv) = scene.get_component::<Canvas>(cgo) else { return };

        // CanvasGroup on the Canvas root itself.
        let (root_alpha, root_interactable, root_blocks) = if let Some(cid) = scene.find_component::<CanvasGroup>(cgo)
            && scene.component(cid).is_some_and(|e| e.enabled)
            && let Some(cg) = scene.get_as::<CanvasGroup>(cid)
        {
            (clamp(cg.alpha, 0.0, 1.0), cg.interactable, cg.blocks_raycasts)
        } else {
            (1.0, true, true)
        };

        if cv.render_mode == CanvasRenderMode::WorldSpace as i32 {
            let Some((cam_go, cam)) = Self::resolve_camera(scene, cv.world_camera) else { return };
            let [vx, vy, vw, vh] = cam.pixel_rect(width.max(1) as u32, height.max(1) as u32);
            if vw == 0 || vh == 0 {
                return;
            }
            let aspect = vw as f32 / vh as f32;
            let rt_size = scene
                .get_component::<RectTransform>(cgo)
                .map_or(Vec2::new(100.0, 100.0), |rt| Vec2::new(rt.size_delta.x.max(1.0), rt.size_delta.y.max(1.0)));
            let pivot = scene.get_component::<RectTransform>(cgo).map_or(Vec2::new(0.5, 0.5), |rt| rt.pivot);
            let origin = mul(rt_size, pivot);
            // Local canvas point (cx, cy) -> (cx - origin.x, cy - origin.y, 0) in object space -> world -> clip.
            let canvas_to_world =
                Mat4::from_translation(Vec3::new(-origin.x, -origin.y, 0.0)) * scene.local_to_world(cgo);
            let mvp = canvas_to_world * (camera_view(scene, cam_go) * cam.projection(aspect));
            let vp = [vx as f32, vy as f32, vw as f32, vh as f32];
            let wp = WorldProj::from_mvp(mvp, vp, origin);
            let clip = Some([vx as f32, vy as f32, (vx + vw) as f32, (vy + vh) as f32]);
            let mut node = Node {
                min: Vec2::new(0.0, 0.0),
                size: rt_size,
                world: Affine::default(),
                parent_size: rt_size,
                scale: wp.approx_scale,
                canvas: cgo,
                vp_origin: Vec2::new(vx as f32, vy as f32),
                vp_height: vh as f32,
                world_proj: Some(wp),
                alpha: root_alpha,
                interactable: root_interactable,
                blocks_raycasts: root_blocks,
                clip,
                screen_bounds: None,
                axis_aligned: false,
            };
            node.screen_bounds = node.screen_aabb(0.0, 0.0, rt_size.x, rt_size.y);
            self.nodes.insert(cgo, node);
            self.layout_children(
                scene,
                db,
                cgo,
                Vec2::new(0.0, 0.0),
                rt_size,
                &Affine::default(),
                wp.approx_scale,
                cgo,
                Vec2::new(vx as f32, vy as f32),
                vh as f32,
                Some(wp),
                root_alpha,
                root_interactable,
                root_blocks,
                clip,
                memo,
            );
            return;
        }

        // ScreenSpaceOverlay or ScreenSpaceCamera.
        let (vp_origin, vp_w, vp_h, root_clip) = if cv.render_mode == CanvasRenderMode::ScreenSpaceCamera as i32
            && let Some((_, cam)) = Self::resolve_camera(scene, cv.world_camera)
        {
            let [vx, vy, vw, vh] = cam.pixel_rect(width.max(1) as u32, height.max(1) as u32);
            if vw == 0 || vh == 0 {
                return;
            }
            let sub = vx > 0 || vy > 0 || vw < width as u32 || vh < height as u32;
            let clip = sub.then_some([vx as f32, vy as f32, (vx + vw) as f32, (vy + vh) as f32]);
            (Vec2::new(vx as f32, vy as f32), vw as f32, vh as f32, clip)
        } else {
            (Vec2::new(0.0, 0.0), width as f32, height as f32, None)
        };

        let scale = Self::canvas_scale(cv, vp_w, vp_h);
        let size = Vec2::new(vp_w / scale, vp_h / scale);
        let mut root_node = Node {
            min: Vec2::new(0.0, 0.0),
            size,
            world: Affine::default(),
            parent_size: size,
            scale,
            canvas: cgo,
            vp_origin,
            vp_height: vp_h,
            world_proj: None,
            alpha: root_alpha,
            interactable: root_interactable,
            blocks_raycasts: root_blocks,
            clip: root_clip,
            screen_bounds: None,
            axis_aligned: true,
        };
        root_node.screen_bounds = root_node.screen_aabb(0.0, 0.0, size.x, size.y);
        self.nodes.insert(cgo, root_node);
        self.layout_children(
            scene,
            db,
            cgo,
            Vec2::new(0.0, 0.0),
            size,
            &Affine::default(),
            scale,
            cgo,
            vp_origin,
            vp_h,
            None,
            root_alpha,
            root_interactable,
            root_blocks,
            root_clip,
            memo,
        );
    }

    // ------------------------------------------------------------------ drawing

    fn emit_node(&mut self, scene: &Scene, db: &mut AssetDatabase, go: ObjectId, out: &mut UiDrawData) {
        let Some(&n) = self.nodes.get(&go) else { return };
        if n.alpha <= 1e-4 {
            return;
        }
        let Some(obj) = scene.get(go) else { return };
        let (x0, y0, x1, y1) = (n.min.x, n.min.y, n.min.x + n.size.x, n.min.y + n.size.y);

        // If an enabled Mask has `show_mask_graphic == false`, skip drawing UIImage on this node.
        let hide_mask_graphic = scene
            .find_component::<Mask>(go)
            .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
            .and_then(|cid| scene.get_as::<Mask>(cid))
            .is_some_and(|m| !m.show_mask_graphic);

        let mut tint_color = Color::rgba(1.0, 1.0, 1.0, 1.0);
        if let Some(button) = scene.get_component::<UIButton>(go) {
            tint_color = if !button.interactable || !n.interactable {
                button.disabled_color
            } else if self.pressed == go {
                button.pressed_color
            } else if self.hovered == go {
                button.hover_color
            } else if self.selected == go {
                button.selected_color
            } else {
                button.normal_color
            };
        }

        // Collect optional UIOutline / UIShadow components attached to the same GameObject.
        let comp_outline = scene
            .find_component::<UIOutline>(go)
            .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
            .and_then(|cid| scene.get_as::<UIOutline>(cid))
            .map(|o| (o.effect_color, o.effect_distance));
        let comp_shadow = scene
            .find_component::<UIShadow>(go)
            .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
            .and_then(|cid| scene.get_as::<UIShadow>(cid))
            .map(|s| (s.effect_color, s.effect_distance));

        for &cid in obj.components() {
            let Some(entry) = scene.component(cid) else { continue };
            if !entry.enabled {
                continue;
            }
            let data = &entry.data;
            if let Some(img) = data.downcast_ref::<UIImage>() {
                if hide_mask_graphic {
                    continue;
                }
                let tex = if img.sprite.is_empty() {
                    None
                } else {
                    let loaded = db.load_texture(&img.sprite);
                    if loaded.is_none() {
                        self.cached_has_pending_textures = true;
                    }
                    loaded
                };
                let col = apply_alpha(tint(img.color, tint_color), n.alpha);
                if matches!(img.image_type, UIImage::SLICED | UIImage::TILED)
                    && let Some(t) = &tex
                {
                    emit_bordered(&n, out, t, img, [x0, y0, x1, y1], col);
                    continue;
                }
                let fill = clamp(img.fill_amount, 0.0, 1.0);
                if fill <= 0.0 {
                    continue;
                }
                // Support sprite subregions ("guid#subname") on Simple UIImage.
                let (u0, v0, u1, v1) = if let Some(t) = &tex
                    && let Some((_, sub)) = zengine_assets::split_sub_ref(&img.sprite)
                    && let Some(reg) = t.sprite_region(sub)
                {
                    let sw = t.source_width.max(t.width).max(1) as f32;
                    let sh = t.source_height.max(t.height).max(1) as f32;
                    let ru0 = reg.rect[0] / sw;
                    let ru1 = (reg.rect[0] + reg.rect[2]) / sw;
                    let rv_top = 1.0 - (reg.rect[1] + reg.rect[3]) / sh;
                    let rv_bot = 1.0 - reg.rect[1] / sh;
                    (ru0, rv_top, ru0 + (ru1 - ru0) * fill, rv_bot)
                } else {
                    (0.0, 0.0, fill, 1.0)
                };
                if let Some(p) = n.rect_corners_opt(x0, y0, x0 + (x1 - x0) * fill, y1) {
                    add_quad(out, tex, &p, u0, v0, u1, v1, col, n.clip);
                }
            } else if let Some(tg) = data.downcast_ref::<UIToggle>() {
                if let Some(p) = n.rect_corners_opt(x0, y0, x1, y1) {
                    let mut bg = tg.background_color;
                    if !tg.interactable || !n.interactable {
                        bg.a *= 0.5;
                    }
                    if self.pressed == go {
                        bg = Color::rgba(bg.r * 0.8, bg.g * 0.8, bg.b * 0.8, bg.a);
                    } else if self.hovered == go || self.selected == go {
                        bg = Color::rgba((bg.r * 1.25).min(1.0), (bg.g * 1.25).min(1.0), (bg.b * 1.25).min(1.0), bg.a);
                    }
                    add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, apply_alpha(bg, n.alpha), n.clip);
                    if tg.is_on
                        && let Some(cp) = n.rect_corners_opt(
                            x0 + n.size.x * 0.2,
                            y0 + n.size.y * 0.2,
                            x1 - n.size.x * 0.2,
                            y1 - n.size.y * 0.2,
                        )
                    {
                        add_quad(out, None, &cp, 0.0, 0.0, 1.0, 1.0, apply_alpha(tg.check_color, n.alpha), n.clip);
                    }
                }
            } else if let Some(sl) = data.downcast_ref::<UISlider>() {
                let range = sl.max_value - sl.min_value;
                let t = if range != 0.0 { clamp((sl.value - sl.min_value) / range, 0.0, 1.0) } else { 0.0 };
                let (track_h, cy) = (n.size.y * 0.3, (y0 + y1) * 0.5);
                let hw = (n.size.x * 0.5).min(n.size.y * 0.8);
                if let Some(p) = n.rect_corners_opt(x0, cy - track_h * 0.5, x1, cy + track_h * 0.5) {
                    add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, apply_alpha(sl.background_color, n.alpha), n.clip);
                }
                let hx = x0 + hw * 0.5 + (n.size.x - hw) * t;
                if let Some(p) = n.rect_corners_opt(x0, cy - track_h * 0.5, hx, cy + track_h * 0.5) {
                    add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, apply_alpha(sl.fill_color, n.alpha), n.clip);
                }
                let mut hc = sl.handle_color;
                if self.pressed == go {
                    hc = Color::rgba(hc.r * 0.8, hc.g * 0.8, hc.b * 0.8, hc.a);
                } else if self.selected == go {
                    hc = Color::rgba((hc.r * 1.1).min(1.0), (hc.g * 1.1).min(1.0), (hc.b * 1.1).min(1.0), hc.a);
                }
                if let Some(p) =
                    n.rect_corners_opt(hx - hw * 0.5, cy - n.size.y * 0.5, hx + hw * 0.5, cy + n.size.y * 0.5)
                {
                    add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, apply_alpha(hc, n.alpha), n.clip);
                }
            } else if let Some(tx) = data.downcast_ref::<UIText>()
                && let Some((atlas, missing_sprite)) = emit_text(
                    &n,
                    tx,
                    db,
                    out,
                    comp_shadow,
                    comp_outline,
                    &mut self.inline_sprite_db_ver,
                    &mut self.inline_sprite_index,
                    &mut self.text_scratch,
                )
            {
                let rv = atlas.repack_version();
                if !self.cached_canvas_atlases.iter().any(|(a, _)| Arc::ptr_eq(a, &atlas)) {
                    self.cached_canvas_atlases.push((atlas, rv));
                }
                if missing_sprite {
                    self.cached_has_pending_textures = true;
                }
            }
        }
    }

    fn canvas_cache_key(&self, scene: &Scene, db: &AssetDatabase, width: i32, height: i32) -> CanvasCacheKey {
        let mut world_tf_hash = 0xcbf2_9ce4_8422_2325u64;
        for (go, cid) in scene.first_of_each::<Canvas>() {
            let Some(cv) = scene.get_as::<Canvas>(cid) else { continue };
            if !scene.active_in_hierarchy(go) || !scene.component(cid).is_some_and(|e| e.enabled) {
                continue;
            }
            if cv.render_mode == CanvasRenderMode::WorldSpace as i32
                || cv.render_mode == CanvasRenderMode::ScreenSpaceCamera as i32
            {
                world_tf_hash = hash_transform_chain(scene, go, world_tf_hash);
                if let Some((cam_go, _)) = Self::resolve_camera(scene, cv.world_camera) {
                    world_tf_hash = hash_transform_chain(scene, cam_go, world_tf_hash);
                }
            }
        }
        CanvasCacheKey {
            scene_uid: scene.uid(),
            scene_ptr: scene as *const Scene as usize,
            width,
            height,
            structure_version: scene.structure_version(),
            active_version: scene.active_version(),
            db_version: db.version(),
            db_resolve_epoch: db.binding_epoch(),
            font_generation: FontLibrary::generation(),
            hovered: self.hovered,
            pressed: self.pressed,
            selected: self.selected,
            component_versions: [
                scene.component_type_version::<Canvas>(),
                scene.component_type_version::<RectTransform>(),
                scene.component_type_version::<CanvasGroup>(),
                scene.component_type_version::<LayoutElement>(),
                scene.component_type_version::<VerticalLayoutGroup>(),
                scene.component_type_version::<HorizontalLayoutGroup>(),
                scene.component_type_version::<ContentSizeFitter>(),
                scene.component_type_version::<RectMask2D>(),
                scene.component_type_version::<Mask>(),
                scene.component_type_version::<ScrollRect>(),
                scene.component_type_version::<UIImage>(),
                scene.component_type_version::<UIText>(),
                scene.component_type_version::<UIButton>(),
                scene.component_type_version::<UIToggle>(),
                scene.component_type_version::<UISlider>(),
                scene.component_type_version::<UIOutline>(),
                scene.component_type_version::<UIShadow>(),
                scene.component_type_version::<Camera>(),
            ],
            world_tf_hash,
        }
    }

    /// Lays out every canvas for a `width` x `height` target and produces draw data, then appends the UI Toolkit
    /// documents.
    pub fn build(&mut self, scene: &Scene, db: &mut AssetDatabase, width: i32, height: i32, out: &mut UiDrawData) {
        if self.build_canvases(scene, db, width, height, out) {
            self.documents.build(scene, db, width, height, out);
        }
    }

    fn layout_all_canvases(&mut self, scene: &Scene, db: &AssetDatabase, width: i32, height: i32) {
        self.scene = scene as *const Scene as usize;
        self.built_w = width;
        self.built_h = height;
        self.layout_structure_version = scene.structure_version();
        self.nodes.clear();
        self.draw_order.clear();
        if width <= 0 || height <= 0 {
            return;
        }

        // Root canvases (a Canvas below another Canvas is part of the parent's tree).
        // Draw order: WorldSpace first, then ScreenSpaceCamera, then ScreenSpaceOverlay; within each by sort_order.
        let mut canvases: Vec<(i32, i32, ObjectId)> = Vec::new();
        for (go, cid) in scene.first_of_each::<Canvas>() {
            let Some(cv) = scene.get_as::<Canvas>(cid) else { continue };
            if !scene.active_in_hierarchy(go) || !scene.component(cid).is_some_and(|e| e.enabled) {
                continue;
            }
            let mut nested = false;
            let mut t = scene.transform(go).parent();
            while let Some(p) = t {
                if scene.get_component::<Canvas>(p).is_some() {
                    nested = true;
                    break;
                }
                t = scene.transform(p).parent();
            }
            if !nested {
                let bucket = match cv.render_mode {
                    2 => 0, // WorldSpace
                    1 => 1, // ScreenSpaceCamera
                    _ => 2, // ScreenSpaceOverlay
                };
                canvases.push((bucket, cv.sort_order, go));
            }
        }
        canvases.sort_by_key(|c| (c.0, c.1)); // stable
        let mut memo = std::mem::take(&mut self.measure_memo);
        memo.clear();
        for &(_, _, c) in &canvases {
            self.layout_canvas(scene, db, c, width, height, &mut memo);
        }
        self.measure_memo = memo;
    }

    fn ensure_layout(&mut self, scene: &Scene, db: &AssetDatabase, width: i32, height: i32, go: ObjectId) {
        if !self.last_build_matches(scene, width, height)
            || self.layout_structure_version != scene.structure_version()
            || !self.nodes.contains_key(&go)
        {
            self.canvas_cache_key = None;
            self.layout_all_canvases(scene, db, width, height);
        }
    }

    /// [`Self::build`] without the documents (a host that must not hold its borrows while document callbacks run
    /// builds them itself through [`Self::documents_mut`]). False for an empty target (nothing to draw).
    pub fn build_canvases(
        &mut self,
        scene: &Scene,
        db: &mut AssetDatabase,
        width: i32,
        height: i32,
        out: &mut UiDrawData,
    ) -> bool {
        self.build_count += 1;
        out.width = width.max(0) as u32;
        out.height = height.max(0) as u32;
        out.vertices.clear();
        out.indices.clear();
        out.batches.clear();
        if width <= 0 || height <= 0 {
            self.canvas_cache_key = None;
            self.layout_all_canvases(scene, db, width, height);
            return false;
        }
        let key = self.canvas_cache_key(scene, db, width, height);
        let atlases_clean = !self.cached_has_pending_textures
            && self.cached_canvas_atlases.iter().all(|(a, v)| a.repack_version() == *v);
        if self.canvas_cache_key == Some(key) && atlases_clean {
            out.vertices.extend_from_slice(&self.cached_canvas_draw.vertices);
            out.indices.extend_from_slice(&self.cached_canvas_draw.indices);
            out.batches.extend(self.cached_canvas_draw.batches.iter().cloned());
            return true;
        }
        self.canvas_rebuild_count += 1;
        self.cached_canvas_atlases.clear();
        self.cached_has_pending_textures = false;
        {
            let _layout = zengine_platform::profile!("UI.Canvas.Layout");
            self.layout_all_canvases(scene, db, width, height);
        }
        let _geometry = zengine_platform::profile!("UI.Canvas.Geometry");
        let draw_order = std::mem::take(&mut self.draw_order);
        for &id in &draw_order {
            if scene.is_alive(id) {
                self.emit_node(scene, db, id, out);
            }
        }
        self.draw_order = draw_order;
        self.cached_canvas_draw.width = out.width;
        self.cached_canvas_draw.height = out.height;
        self.cached_canvas_draw.vertices.clear();
        self.cached_canvas_draw.vertices.extend_from_slice(&out.vertices);
        self.cached_canvas_draw.indices.clear();
        self.cached_canvas_draw.indices.extend_from_slice(&out.indices);
        self.cached_canvas_draw.batches.clear();
        self.cached_canvas_draw.batches.extend(out.batches.iter().cloned());
        self.canvas_cache_key = Some(key);
        true
    }

    // ------------------------------------------------------------------ interaction

    fn contains(n: &Node, pixel: Vec2) -> bool {
        if !clip_contains(n.clip, pixel) {
            return false;
        }
        let Some([x0, y0, x1, y1]) = n.screen_bounds else {
            return false;
        };
        if pixel.x < x0 || pixel.x > x1 || pixel.y < y0 || pixel.y > y1 {
            return false;
        }
        if n.axis_aligned && n.size.x >= 0.0 && n.size.y >= 0.0 && n.world.a.abs() >= 1e-6 && n.world.d.abs() >= 1e-6 {
            return true;
        }
        let Some(l) = n.local_point(pixel) else { return false };
        l.x >= n.min.x && l.x <= n.min.x + n.size.x && l.y >= n.min.y && l.y <= n.min.y + n.size.y
    }

    fn pick_internal(&self, scene: &Scene, p: Vec2, only_raycast: bool) -> Option<ObjectId> {
        for &id in self.draw_order.iter().rev() {
            let Some(n) = self.nodes.get(&id) else { continue };
            if only_raycast && !n.blocks_raycasts {
                continue;
            }
            let Some(go) = scene.get(id) else { continue };
            let mut target = !only_raycast;
            for &cid in go.components() {
                let Some(e) = scene.component(cid) else { continue };
                if !e.enabled {
                    continue;
                }
                let d = &e.data;
                if let Some(i) = d.downcast_ref::<UIImage>() {
                    target |= i.raycast_target;
                } else if let Some(t) = d.downcast_ref::<UIText>() {
                    target |= t.raycast_target;
                } else if d.is::<UIToggle>() || d.is::<UISlider>() || d.is::<UIButton>() || d.is::<ScrollRect>() {
                    target = true;
                }
            }
            if !target {
                continue;
            }
            if Self::contains(n, p) {
                return Some(id);
            }
        }
        None
    }

    /// Topmost element under `p` (any element with a Graphic).
    pub fn pick(&self, scene: &Scene, p: Vec2) -> Option<ObjectId> {
        self.pick_internal(scene, p, false)
    }

    /// The closest object (`id` or an ancestor) with an interactable button, toggle or slider; 0 when none.
    fn handler_for(&self, scene: &Scene, id: ObjectId) -> ObjectId {
        let mut cur = Some(id).filter(|&g| scene.is_alive(g));
        while let Some(g) = cur {
            if self.nodes.get(&g).is_some_and(|n| !n.interactable) {
                return 0;
            }
            let Some(go) = scene.get(g) else { break };
            for &cid in go.components() {
                let Some(e) = scene.component(cid) else { continue };
                if !e.enabled {
                    continue;
                }
                let d = &e.data;
                let interactable = if let Some(b) = d.downcast_ref::<UIButton>() {
                    Some(b.interactable)
                } else if let Some(t) = d.downcast_ref::<UIToggle>() {
                    Some(t.interactable)
                } else {
                    d.downcast_ref::<UISlider>().map(|s| s.interactable)
                };
                if interactable == Some(true) {
                    return g;
                }
            }
            cur = scene.transform(g).parent();
        }
        0
    }

    /// Finds the closest ancestor (or self) with an enabled `ScrollRect`.
    fn scroll_rect_for(&self, scene: &Scene, id: ObjectId) -> Option<ObjectId> {
        let mut cur = Some(id).filter(|&g| scene.is_alive(g));
        while let Some(g) = cur {
            if let Some(cid) = scene.find_component::<ScrollRect>(g)
                && scene.component(cid).is_some_and(|e| e.enabled)
            {
                return Some(g);
            }
            cur = scene.transform(g).parent();
        }
        None
    }

    fn apply_scroll_delta(&self, scene: &mut Scene, sr_go: ObjectId, delta_canvas: Vec2) {
        let Some(cid) = scene.find_component::<ScrollRect>(sr_go) else { return };
        let Some(sr) = scene.get_as::<ScrollRect>(cid).cloned() else { return };
        let content_go = sr.content;
        if content_go == 0 || !scene.is_alive(content_go) {
            return;
        }
        let vp_go = if sr.viewport != 0 && scene.is_alive(sr.viewport) { sr.viewport } else { sr_go };
        let Some(vp_node) = self.nodes.get(&vp_go) else { return };
        let Some(content_node) = self.nodes.get(&content_go) else { return };
        let excess_x = (content_node.size.x - vp_node.size.x).max(0.0);
        let excess_y = (content_node.size.y - vp_node.size.y).max(0.0);

        let Some(rt_cid) = scene.find_component::<RectTransform>(content_go) else { return };
        let Some(rt) = scene.get_as_mut::<RectTransform>(rt_cid) else { return };
        if sr.horizontal {
            rt.anchored_position.x += delta_canvas.x;
            if sr.movement_type != ScrollMovementType::Unrestricted as i32 {
                rt.anchored_position.x = clamp(rt.anchored_position.x, -excess_x, 0.0);
            }
        }
        if sr.vertical {
            rt.anchored_position.y += delta_canvas.y;
            if sr.movement_type != ScrollMovementType::Unrestricted as i32 {
                rt.anchored_position.y = clamp(rt.anchored_position.y, 0.0, excess_y);
            }
        }
        let nx = if excess_x > 1e-4 { clamp(-rt.anchored_position.x / excess_x, 0.0, 1.0) } else { 0.0 };
        let ny = if excess_y > 1e-4 { clamp(1.0 - rt.anchored_position.y / excess_y, 0.0, 1.0) } else { 1.0 };
        if let Some(sr_mut) = scene.get_as_mut::<ScrollRect>(cid) {
            sr_mut.normalized_position = Vec2::new(nx, ny);
        }
    }

    /// Sets `ScrollRect.normalized_position` and immediately updates its `content` `RectTransform.anchored_position`.
    pub fn set_scroll_normalized(&self, scene: &mut Scene, sr_go: ObjectId, pos: Vec2) {
        let Some(cid) = scene.find_component::<ScrollRect>(sr_go) else { return };
        let pos = Vec2::new(clamp(pos.x, 0.0, 1.0), clamp(pos.y, 0.0, 1.0));
        let (content_go, vp_raw, horiz, vert) = match scene.get_as_mut::<ScrollRect>(cid) {
            Some(sr) => {
                sr.normalized_position = pos;
                (sr.content, sr.viewport, sr.horizontal, sr.vertical)
            }
            None => return,
        };
        let vp_go = if vp_raw != 0 && scene.is_alive(vp_raw) { vp_raw } else { sr_go };
        if content_go == 0 || !scene.is_alive(content_go) {
            return;
        }
        if let (Some(vp_node), Some(content_node)) = (self.nodes.get(&vp_go), self.nodes.get(&content_go))
            && let Some(rt_cid) = scene.find_component::<RectTransform>(content_go)
            && let Some(rt) = scene.get_as_mut::<RectTransform>(rt_cid)
        {
            let excess_x = (content_node.size.x - vp_node.size.x).max(0.0);
            let excess_y = (content_node.size.y - vp_node.size.y).max(0.0);
            if horiz {
                rt.anchored_position.x = -pos.x * excess_x;
            }
            if vert {
                rt.anchored_position.y = (1.0 - pos.y) * excess_y;
            }
        }
    }

    fn is_selectable(&self, scene: &Scene, go: ObjectId) -> bool {
        if !scene.is_alive(go) || !scene.active_in_hierarchy(go) {
            return false;
        }
        let Some(n) = self.nodes.get(&go) else { return false };
        if !n.interactable || n.alpha <= 1e-4 {
            return false;
        }
        if let Some(cid) = scene.find_component::<UIButton>(go)
            && scene.component(cid).is_some_and(|e| e.enabled)
            && let Some(b) = scene.get_as::<UIButton>(cid)
        {
            return b.interactable && b.navigation_mode != UINavigationMode::None as i32;
        }
        if let Some(cid) = scene.find_component::<UIToggle>(go)
            && scene.component(cid).is_some_and(|e| e.enabled)
            && let Some(t) = scene.get_as::<UIToggle>(cid)
        {
            return t.interactable;
        }
        if let Some(cid) = scene.find_component::<UISlider>(go)
            && scene.component(cid).is_some_and(|e| e.enabled)
            && let Some(s) = scene.get_as::<UISlider>(cid)
        {
            return s.interactable;
        }
        false
    }

    fn navigate_focus(&mut self, scene: &mut Scene, inp: &UiInput) {
        if self.selected != 0 && !self.is_selectable(scene, self.selected) {
            self.selected = 0;
        }

        // Slider left/right adjustment when a slider has focus.
        if self.selected != 0
            && inp.nav_x != 0
            && let Some(sid) = scene.find_component::<UISlider>(self.selected)
            && scene.component(sid).is_some_and(|e| e.enabled)
            && let Some(sl) = scene.get_as_mut::<UISlider>(sid)
            && sl.interactable
        {
            let step = if sl.whole_numbers { 1.0 } else { (sl.max_value - sl.min_value).abs() * 0.05 };
            let next = clamp(sl.value + inp.nav_x as f32 * step, sl.min_value, sl.max_value);
            let next = if sl.whole_numbers { next.round() } else { next };
            if (next - sl.value).abs() > 1e-6 {
                sl.value = next;
                self.events.push(UiEvent { component: sid, kind: UiEventKind::ValueChanged, value: next });
            }
            return;
        }

        if !inp.tab_next && !inp.tab_prev && inp.nav_x == 0 && inp.nav_y == 0 && !inp.submit {
            return;
        }

        let selectables: Vec<ObjectId> =
            self.draw_order.iter().copied().filter(|&go| self.is_selectable(scene, go)).collect();
        if selectables.is_empty() {
            return;
        }

        // Tab / Shift+Tab cycling.
        if inp.tab_next || inp.tab_prev {
            if self.selected == 0 {
                self.selected = selectables[0];
            } else if let Some(idx) = selectables.iter().position(|&id| id == self.selected) {
                let next = if inp.tab_prev {
                    (idx + selectables.len() - 1) % selectables.len()
                } else {
                    (idx + 1) % selectables.len()
                };
                self.selected = selectables[next];
            } else {
                self.selected = selectables[0];
            }
            return;
        }

        // Directional navigation (arrow keys / D-pad / gamepad stick).
        if inp.nav_x != 0 || inp.nav_y != 0 {
            if self.selected == 0 {
                self.selected = selectables[0];
                return;
            }
            // Check explicit navigation links on UIButton first.
            if let Some(btn) = scene.get_component::<UIButton>(self.selected) {
                let explicit_target = if inp.nav_y > 0 {
                    btn.select_on_up
                } else if inp.nav_y < 0 {
                    btn.select_on_down
                } else if inp.nav_x < 0 {
                    btn.select_on_left
                } else {
                    btn.select_on_right
                };
                if explicit_target != 0 && self.is_selectable(scene, explicit_target) {
                    self.selected = explicit_target;
                    return;
                }
                if btn.navigation_mode == UINavigationMode::Explicit as i32
                    || (btn.navigation_mode == UINavigationMode::Horizontal as i32 && inp.nav_x == 0)
                    || (btn.navigation_mode == UINavigationMode::Vertical as i32 && inp.nav_y == 0)
                {
                    return;
                }
            }

            // Screen-space center search (screen Y is down, so nav_y > 0 means screen dy < 0).
            let Some((mn, mx)) = self.screen_rect(self.selected) else { return };
            let cur_center = Vec2::new((mn.x + mx.x) * 0.5, (mn.y + mx.y) * 0.5);
            let dir = {
                let dx = inp.nav_x as f32;
                let dy = -(inp.nav_y as f32);
                let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                Vec2::new(dx / len, dy / len)
            };
            let mut best: Option<(f32, ObjectId)> = None;
            for &cand in &selectables {
                if cand == self.selected {
                    continue;
                }
                let Some((cmn, cmx)) = self.screen_rect(cand) else { continue };
                let cc = Vec2::new((cmn.x + cmx.x) * 0.5, (cmn.y + cmx.y) * 0.5);
                let delta = cc - cur_center;
                let proj = delta.x * dir.x + delta.y * dir.y;
                if proj <= 1.0 {
                    continue;
                }
                let perp = (delta.x * dir.y - delta.y * dir.x).abs();
                let score = proj + perp * 2.5;
                if best.is_none_or(|(s, _)| score < s) {
                    best = Some((score, cand));
                }
            }
            if let Some((_, next)) = best {
                self.selected = next;
            }
        }

        // Submit activates the focused control.
        if inp.submit && self.selected != 0 {
            let go = self.selected;
            if let Some(bid) = scene.find_component::<UIButton>(go) {
                self.events.push(UiEvent { component: bid, kind: UiEventKind::Click, value: 0.0 });
            } else if let Some(tid) = scene.find_component::<UIToggle>(go)
                && let Some(t) = scene.get_as_mut::<UIToggle>(tid)
            {
                t.is_on = !t.is_on;
                let value = if t.is_on { 1.0 } else { 0.0 };
                self.events.push(UiEvent { component: tid, kind: UiEventKind::ValueChanged, value });
            }
        }
    }

    fn slider_value_from_mouse(&self, scene: &Scene, id: ObjectId, mouse: Vec2) -> Option<f32> {
        let n = self.nodes.get(&id)?;
        let sl = scene.get_component::<UISlider>(id)?;
        let l = n.local_point(mouse)?;
        let hw = (n.size.x * 0.5).min(n.size.y * 0.8);
        let span = (n.size.x - hw).max(1e-3);
        let t = clamp((l.x - n.min.x - hw * 0.5) / span, 0.0, 1.0);
        let mut v = sl.min_value + (sl.max_value - sl.min_value) * t;
        if sl.whole_numbers {
            v = v.round();
        }
        Some(v)
    }

    pub fn reset(&mut self) {
        self.documents.reset();
        self.built_w = 0;
        self.built_h = 0;
        self.canvas_cache_key = None;
        self.cached_canvas_draw.vertices.clear();
        self.cached_canvas_draw.indices.clear();
        self.cached_canvas_draw.batches.clear();
        self.cached_canvas_atlases.clear();
        self.cached_has_pending_textures = false;
        self.events.clear();
        self.pointer_events.clear();
        self.hovered = 0;
        self.pointer_target = 0;
        self.pointer_down_target = 0;
        self.pressed = 0;
        self.selected = 0;
        self.dragging_scroll = 0;
        self.pointer_over = false;
        self.prev_down = false;
    }

    /// Pointer interaction against the layout from the last build (play mode).
    pub fn update(&mut self, scene: &mut Scene, mouse: Vec2, mouse_down: bool, enabled: bool) {
        let over_document = self.documents.update(mouse, enabled);
        self.update_canvases(scene, mouse, mouse_down, enabled, over_document);
    }

    /// [`Self::update`] after the documents had the pointer (`over_document`: what
    /// [`UiDocumentSystem::update`] returned).
    pub fn update_canvases(
        &mut self,
        scene: &mut Scene,
        mouse: Vec2,
        mouse_down: bool,
        enabled: bool,
        over_document: bool,
    ) {
        self.update_canvases_with_input(
            scene,
            &UiInput { mouse, mouse_down, enabled, ..UiInput::default() },
            over_document,
        );
    }

    /// Full canvas UI update with pointer, scroll wheel, and keyboard/gamepad navigation.
    pub fn update_canvases_with_input(&mut self, scene: &mut Scene, inp: &UiInput, over_document: bool) {
        if over_document {
            // UI Toolkit documents are drawn on top: they take the pointer first.
            if self.pointer_target != 0 {
                self.pointer_events.push(UiEvent {
                    component: self.pointer_target,
                    kind: UiEventKind::PointerExit,
                    value: 0.0,
                });
                self.pointer_target = 0;
            }
            self.pointer_over = true;
            self.hovered = 0;
            self.dragging_scroll = 0;
            self.prev_down = inp.mouse_down && inp.enabled;
            self.last_mouse = inp.mouse;
            return;
        }
        let mouse = inp.mouse;
        let down = inp.mouse_down && inp.enabled;
        let hit = if inp.enabled { self.pick_internal(scene, mouse, true) } else { None };
        let new_target = hit.unwrap_or(0);

        // Emit PointerExit / PointerEnter transitions on raw raycast target.
        if new_target != self.pointer_target {
            if self.pointer_target != 0 && scene.is_alive(self.pointer_target) {
                self.pointer_events.push(UiEvent {
                    component: self.pointer_target,
                    kind: UiEventKind::PointerExit,
                    value: 0.0,
                });
            }
            if new_target != 0 {
                self.pointer_events.push(UiEvent {
                    component: new_target,
                    kind: UiEventKind::PointerEnter,
                    value: 0.0,
                });
            }
            self.pointer_target = new_target;
        }

        self.pointer_over = hit.is_some() || self.pressed != 0 || self.dragging_scroll != 0;
        self.hovered = hit.map(|h| self.handler_for(scene, h)).unwrap_or(0);

        let press_edge = down && !self.prev_down;
        let release_edge = !down && self.prev_down;
        let mouse_delta = mouse - self.last_mouse;
        self.prev_down = down;
        self.last_mouse = mouse;

        // Mouse wheel scrolling on ScrollRect.
        if inp.enabled
            && inp.wheel.abs() > 1e-4
            && let Some(h) = hit
            && let Some(sr_go) = self.scroll_rect_for(scene, h)
            && let Some(sr) = scene.get_component::<ScrollRect>(sr_go).cloned()
        {
            let step = inp.wheel * sr.scroll_sensitivity;
            let delta = if sr.vertical {
                Vec2::new(0.0, -step)
            } else if sr.horizontal {
                Vec2::new(step, 0.0)
            } else {
                Vec2::new(0.0, 0.0)
            };
            self.apply_scroll_delta(scene, sr_go, delta);
        }

        if press_edge {
            self.pressed = self.hovered;
            self.pointer_down_target = new_target;
            if new_target != 0 {
                self.pointer_events.push(UiEvent { component: new_target, kind: UiEventKind::PointerDown, value: 0.0 });
            }
            if self.hovered != 0 {
                self.selected = self.hovered;
            }
            // Start ScrollRect drag when not pressing a slider.
            let is_slider = self.pressed != 0 && scene.find_component::<UISlider>(self.pressed).is_some();
            if !is_slider && let Some(h) = hit {
                self.dragging_scroll = self.scroll_rect_for(scene, h).unwrap_or(0);
            }
        }

        if down && self.dragging_scroll != 0 && (mouse_delta.x.abs() > 1e-4 || mouse_delta.y.abs() > 1e-4) {
            let scale = self.pixels_per_unit(self.dragging_scroll).max(1e-3);
            let delta = Vec2::new(mouse_delta.x / scale, -mouse_delta.y / scale);
            self.apply_scroll_delta(scene, self.dragging_scroll, delta);
        }

        if self.pressed != 0 {
            if !scene.is_alive(self.pressed) {
                self.pressed = 0;
            } else if let Some(sid) = scene.find_component::<UISlider>(self.pressed)
                && down
                && let Some(v) = self.slider_value_from_mouse(scene, self.pressed, mouse)
                && let Some(sl) = scene.get_as_mut::<UISlider>(sid)
                && v != sl.value
            {
                sl.value = v;
                self.events.push(UiEvent { component: sid, kind: UiEventKind::ValueChanged, value: v });
            }
        }

        if release_edge {
            if self.pointer_down_target != 0 && scene.is_alive(self.pointer_down_target) {
                self.pointer_events.push(UiEvent {
                    component: self.pointer_down_target,
                    kind: UiEventKind::PointerUp,
                    value: 0.0,
                });
            }
            self.pointer_down_target = 0;
            self.dragging_scroll = 0;

            if self.pressed != 0 {
                let go = self.pressed;
                if scene.is_alive(go) && go == self.hovered {
                    if let Some(bid) = scene.find_component::<UIButton>(go) {
                        self.events.push(UiEvent { component: bid, kind: UiEventKind::Click, value: 0.0 });
                    } else if let Some(tid) = scene.find_component::<UIToggle>(go)
                        && let Some(t) = scene.get_as_mut::<UIToggle>(tid)
                    {
                        t.is_on = !t.is_on;
                        let value = if t.is_on { 1.0 } else { 0.0 };
                        self.events.push(UiEvent { component: tid, kind: UiEventKind::ValueChanged, value });
                    }
                }
                self.pressed = 0;
            }
        }

        if inp.enabled {
            self.navigate_focus(scene, inp);
        }
    }

    pub fn take_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.events)
    }

    /// Pointer transition events (`PointerEnter`, `PointerExit`, `PointerDown`, `PointerUp`) targeting GameObjects.
    pub fn take_pointer_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.pointer_events)
    }

    // ------------------------------------------------------------------ queries

    /// Four corners (top-left, top-right, bottom-right, bottom-left) in pixels; None if `go` is not laid out.
    pub fn screen_corners(&self, go: ObjectId) -> Option<[Vec2; 4]> {
        let n = self.nodes.get(&go)?;
        n.rect_corners_opt(n.min.x, n.min.y, n.min.x + n.size.x, n.min.y + n.size.y)
    }

    /// Bounding rectangle (min, max) of an element in screen pixels (top-left origin).
    pub fn screen_rect(&self, go: ObjectId) -> Option<(Vec2, Vec2)> {
        let c = self.screen_corners(go)?;
        let (mut mn, mut mx) = (c[0], c[0]);
        for p in &c[1..] {
            mn = Vec2::new(mn.x.min(p.x), mn.y.min(p.y));
            mx = Vec2::new(mx.x.max(p.x), mx.y.max(p.y));
        }
        Some((mn, mx))
    }

    /// Pixels per canvas unit for the canvas that contains `go` (1 when none).
    pub fn pixels_per_unit(&self, go: ObjectId) -> f32 {
        self.nodes.get(&go).map_or(1.0, |n| n.scale)
    }

    /// Canvas-space size of the parent of `go`, used by editor drag tools.
    pub fn parent_size(&self, go: ObjectId) -> Option<Vec2> {
        self.nodes.get(&go).map(|n| n.parent_size)
    }

    /// The canvas object that contains `go`.
    pub fn canvas_of(&self, go: ObjectId) -> Option<ObjectId> {
        self.nodes.get(&go).map(|n| n.canvas)
    }

    /// Computed local rectangle `[x, y, width, height]` of `go` relative to its pivot (Unity `RectTransform.rect`).
    pub fn rect_of(
        &mut self,
        scene: &Scene,
        db: &AssetDatabase,
        go: ObjectId,
        width: i32,
        height: i32,
    ) -> Option<[f32; 4]> {
        if !scene.is_alive(go) {
            return None;
        }
        self.ensure_layout(scene, db, width, height, go);
        let rt = scene.get_component::<RectTransform>(go);
        let pivot = rt.map_or(Vec2::new(0.5, 0.5), |r| r.pivot);
        let size = if let Some(n) = self.nodes.get(&go) {
            if n.canvas == go {
                n.size
            } else if let Some(r) = rt {
                let parent_group =
                    scene.transform(go).parent().is_some_and(|p| active_layout_group(scene, p).is_some());
                let has_fitter = scene
                    .find_component::<ContentSizeFitter>(go)
                    .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
                    .and_then(|cid| scene.get_as::<ContentSizeFitter>(cid))
                    .is_some_and(|csf| {
                        csf.horizontal_fit == FitMode::MinSize as i32
                            || csf.horizontal_fit == FitMode::PreferredSize as i32
                            || csf.vertical_fit == FitMode::MinSize as i32
                            || csf.vertical_fit == FitMode::PreferredSize as i32
                    });
                if parent_group || has_fitter {
                    n.size
                } else {
                    mul(r.anchor_max - r.anchor_min, n.parent_size) + r.size_delta
                }
            } else {
                n.size
            }
        } else {
            rt?.size_delta
        };
        Some([-pivot.x * size.x, -pivot.y * size.y, size.x, size.y])
    }

    /// Converts a screen point in bottom-left pixel coordinates (matching `Input.mousePosition` and
    /// `Camera.WorldToScreenPoint`) into `go`'s pivot-relative local space (Unity
    /// `RectTransformUtility.ScreenPointToLocalPointInRectangle`).
    ///
    /// Pass `cam_go = 0` for `ScreenSpaceOverlay` or to use the canvas's own camera.
    #[allow(clippy::too_many_arguments)]
    pub fn screen_to_local_point(
        &mut self,
        scene: &Scene,
        db: &AssetDatabase,
        go: ObjectId,
        screen_point: Vec2,
        cam_go: ObjectId,
        width: i32,
        height: i32,
    ) -> Option<Vec2> {
        if !scene.is_alive(go) || width <= 0 || height <= 0 {
            return None;
        }
        self.ensure_layout(scene, db, width, height, go);
        let n = *self.nodes.get(&go)?;
        let pixel = Vec2::new(screen_point.x, height as f32 - screen_point.y);
        let canvas_pt = if n.world_proj.is_some() {
            let wp = if cam_go != 0 {
                let cam = scene
                    .find_component::<Camera>(cam_go)
                    .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
                    .and_then(|cid| scene.get_as::<Camera>(cid))?;
                let [vx, vy, vw, vh] = cam.pixel_rect(width as u32, height as u32);
                if vw == 0 || vh == 0 {
                    return None;
                }
                let aspect = vw as f32 / vh as f32;
                let rt_size = scene.get_component::<RectTransform>(n.canvas).map_or(Vec2::new(100.0, 100.0), |rt| {
                    Vec2::new(rt.size_delta.x.max(1.0), rt.size_delta.y.max(1.0))
                });
                let cpivot = scene.get_component::<RectTransform>(n.canvas).map_or(Vec2::new(0.5, 0.5), |rt| rt.pivot);
                let origin = mul(rt_size, cpivot);
                let canvas_to_world =
                    Mat4::from_translation(Vec3::new(-origin.x, -origin.y, 0.0)) * scene.local_to_world(n.canvas);
                let mvp = canvas_to_world * (camera_view(scene, cam_go) * cam.projection(aspect));
                WorldProj::from_mvp(mvp, [vx as f32, vy as f32, vw as f32, vh as f32], origin)
            } else {
                n.world_proj?
            };
            wp.unproject(pixel)?
        } else {
            let (vp_origin, vp_height, scale) = if cam_go != 0
                && let Some(cv) = scene.get_component::<Canvas>(n.canvas)
                && cv.render_mode == CanvasRenderMode::ScreenSpaceCamera as i32
                && let Some(cam) = scene
                    .find_component::<Camera>(cam_go)
                    .filter(|&cid| scene.component(cid).is_some_and(|e| e.enabled))
                    .and_then(|cid| scene.get_as::<Camera>(cid))
            {
                let [vx, vy, vw, vh] = cam.pixel_rect(width as u32, height as u32);
                if vw == 0 || vh == 0 {
                    return None;
                }
                (Vec2::new(vx as f32, vy as f32), vh as f32, Self::canvas_scale(cv, vw as f32, vh as f32))
            } else {
                (n.vp_origin, n.vp_height, n.scale)
            };
            Vec2::new((pixel.x - vp_origin.x) / scale, (vp_origin.y + vp_height - pixel.y) / scale)
        };
        let elem = n.world.invert()?.apply(canvas_pt);
        let pivot = scene.get_component::<RectTransform>(go).map_or(Vec2::new(0.5, 0.5), |rt| rt.pivot);
        let pivot_pos = n.min + mul(pivot, n.size);
        Some(elem - pivot_pos)
    }
}

// ------------------------------------------------------------------ Rich Text & Text Rendering

#[derive(Clone, Debug)]
enum RichToken<'a> {
    Newline,
    Glyph { cp: u32, color: Color, size_scale: f32, bold: bool, italic: bool },
    Sprite { name: &'a str, color: Color, size_scale: f32 },
}

fn parse_rich_color(spec: &str, base: Color) -> Option<Color> {
    let s = spec.trim().trim_matches('"').trim_matches('\'');
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        let h = |a: &str| u8::from_str_radix(a, 16).ok().map(|v| v as f32 / 255.0);
        let h1 = |a: &str| u8::from_str_radix(a, 16).ok().map(|v| (v * 17) as f32 / 255.0);
        return match hex.len() {
            3 => Some(Color::rgba(h1(&hex[0..1])?, h1(&hex[1..2])?, h1(&hex[2..3])?, base.a)),
            4 => Some(Color::rgba(h1(&hex[0..1])?, h1(&hex[1..2])?, h1(&hex[2..3])?, h1(&hex[3..4])?)),
            6 => Some(Color::rgba(h(&hex[0..2])?, h(&hex[2..4])?, h(&hex[4..6])?, base.a)),
            8 => Some(Color::rgba(h(&hex[0..2])?, h(&hex[2..4])?, h(&hex[4..6])?, h(&hex[6..8])?)),
            _ => None,
        };
    }
    match s.to_ascii_lowercase().as_str() {
        "red" => Some(Color::rgba(1.0, 0.0, 0.0, base.a)),
        "green" => Some(Color::rgba(0.0, 1.0, 0.0, base.a)),
        "blue" => Some(Color::rgba(0.0, 0.0, 1.0, base.a)),
        "white" => Some(Color::rgba(1.0, 1.0, 1.0, base.a)),
        "black" => Some(Color::rgba(0.0, 0.0, 0.0, base.a)),
        "yellow" => Some(Color::rgba(1.0, 0.92, 0.016, base.a)),
        "cyan" | "aqua" => Some(Color::rgba(0.0, 1.0, 1.0, base.a)),
        "magenta" | "fuchsia" => Some(Color::rgba(1.0, 0.0, 1.0, base.a)),
        "gray" | "grey" => Some(Color::rgba(0.5, 0.5, 0.5, base.a)),
        "orange" => Some(Color::rgba(1.0, 0.65, 0.0, base.a)),
        "purple" => Some(Color::rgba(0.5, 0.0, 0.5, base.a)),
        "clear" => Some(Color::rgba(0.0, 0.0, 0.0, 0.0)),
        _ => None,
    }
}

fn tokenize_rich_text(
    text: &str,
    base_color: Color,
    base_size: f32,
    rich: bool,
) -> impl Iterator<Item = RichToken<'_>> {
    let mut color_stack = Vec::new();
    let mut size_stack = Vec::new();
    let mut bold_depth = 0u32;
    let mut italic_depth = 0u32;

    let bytes = text.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() {
            if rich
                && bytes[i] == b'<'
                && let Some(rel_end) = text[i + 1..].find('>')
            {
                let tag = text[i + 1..i + 1 + rel_end].trim();
                let low = tag.to_ascii_lowercase();
                let mut consumed = true;
                if low == "b" {
                    bold_depth += 1;
                } else if low == "/b" {
                    bold_depth = bold_depth.saturating_sub(1);
                } else if low == "i" {
                    italic_depth += 1;
                } else if low == "/i" {
                    italic_depth = italic_depth.saturating_sub(1);
                } else if low == "/color" {
                    color_stack.pop();
                } else if let Some(rest) = tag.strip_prefix("color=").or_else(|| tag.strip_prefix("COLOR=")) {
                    if let Some(c) = parse_rich_color(rest, *color_stack.last().unwrap_or(&base_color)) {
                        color_stack.push(c);
                    } else {
                        consumed = false;
                    }
                } else if low == "/size" {
                    size_stack.pop();
                } else if let Some(rest) = tag.strip_prefix("size=").or_else(|| tag.strip_prefix("SIZE=")) {
                    if let Ok(px) = rest.trim().trim_end_matches("px").parse::<f32>()
                        && px > 0.5
                        && base_size > 0.5
                    {
                        size_stack.push((px / base_size).clamp(0.25, 4.0));
                    } else {
                        consumed = false;
                    }
                } else if low.starts_with("sprite") {
                    // Supports `<sprite=name>` and `<sprite name="name">`.
                    let name = if let Some(v) = tag[6..].trim().strip_prefix('=') {
                        Some(v.trim().trim_matches('"').trim_matches('\''))
                    } else if let Some(pos) = low.find("name=") {
                        let after = tag[pos + 5..].trim();
                        let s = after.trim_matches('"').trim_matches('\'');
                        Some(s.split_whitespace().next().unwrap_or(s).trim_matches('"').trim_matches('\''))
                    } else {
                        None
                    };
                    if let Some(name) = name.filter(|s| !s.is_empty()) {
                        i += rel_end + 2;
                        return Some(RichToken::Sprite {
                            name,
                            color: *color_stack.last().unwrap_or(&base_color),
                            size_scale: *size_stack.last().unwrap_or(&1.0),
                        });
                    } else {
                        consumed = false;
                    }
                } else {
                    consumed = false;
                }
                if consumed {
                    i += rel_end + 2;
                    continue;
                }
            }
            let cp = next_codepoint(text, &mut i);
            if cp == '\r' as u32 {
                continue;
            }
            if cp == '\n' as u32 {
                return Some(RichToken::Newline);
            } else {
                return Some(RichToken::Glyph {
                    cp,
                    color: *color_stack.last().unwrap_or(&base_color),
                    size_scale: *size_stack.last().unwrap_or(&1.0),
                    bold: bold_depth > 0,
                    italic: italic_depth > 0,
                });
            }
        }
        None
    })
}

/// A glyph or inline sprite placed on a line.
#[derive(Clone)]
enum PlacedItem {
    Glyph { gi: GlyphInfo, x: f32, cp: u32, color: Color, size_scale: f32, bold: bool, italic: bool },
    Sprite { tex: Option<Arc<Texture>>, uv: [f32; 4], x: f32, width: f32, height: f32, color: Color },
}

/// One reusable glyph stream. Wrapped lines are ranges into it, excluding the breaking space.
#[derive(Default)]
struct TextScratch {
    items: Vec<PlacedItem>,
    lines: Vec<std::ops::Range<usize>>,
    start: usize,
    last_space: Option<usize>,
}

impl TextScratch {
    fn newline(&mut self) {
        self.lines.push(self.start..self.items.len());
        self.start = self.items.len();
        self.last_space = None;
    }

    fn wrap(&mut self, pen: &mut f32) {
        let Some(space) = self.last_space.take() else {
            self.newline();
            *pen = 0.0;
            return;
        };
        self.lines.push(self.start..space);
        self.start = space + 1;
        let carry = &mut self.items[self.start..];
        let shift = carry.first().map_or(*pen, PlacedItem::x);
        for g in carry {
            *g.x_mut() -= shift;
        }
        *pen -= shift;
    }

    fn clear(&mut self) {
        self.items.clear();
        self.lines.clear();
        self.start = 0;
        self.last_space = None;
    }
}

impl PlacedItem {
    fn x_mut(&mut self) -> &mut f32 {
        match self {
            PlacedItem::Glyph { x, .. } | PlacedItem::Sprite { x, .. } => x,
        }
    }
    fn x(&self) -> f32 {
        match self {
            PlacedItem::Glyph { x, .. } | PlacedItem::Sprite { x, .. } => *x,
        }
    }
    fn end_x(&self, k: f32) -> f32 {
        match self {
            PlacedItem::Glyph { gi, x, size_scale, .. } => *x + gi.advance * k * *size_scale,
            PlacedItem::Sprite { x, width, .. } => *x + *width,
        }
    }
}

fn resolve_inline_sprite(
    db: &mut AssetDatabase,
    name: &str,
    index_ver: &mut u64,
    index: &mut FastMap<String, String>,
) -> (Option<Arc<Texture>>, [f32; 4]) {
    // Try direct texture/sprite ref first ("guid", "guid#sub", "builtin:..."), then O(1) stem lookup.
    let mut r = name.to_owned();
    if db.load_texture(&r).is_none() {
        let cur_ver = db.version();
        if *index_ver != cur_ver || index.is_empty() {
            index.clear();
            for rec in db.all() {
                if rec.asset_type == zengine_assets::AssetType::Texture
                    && let Some(stem) = std::path::Path::new(&rec.path).file_stem().and_then(|s| s.to_str())
                {
                    index.entry(stem.to_ascii_lowercase()).or_insert_with(|| rec.guid.to_string());
                }
            }
            *index_ver = cur_ver;
        }
        if let Some(g) = index.get(&name.to_ascii_lowercase()) {
            r = g.clone();
        }
    }
    let tex = db.load_texture(&r);
    let uv = if let Some(t) = &tex
        && let Some((_, sub)) = zengine_assets::split_sub_ref(&r)
        && let Some(reg) = t.sprite_region(sub)
    {
        let sw = t.source_width.max(t.width).max(1) as f32;
        let sh = t.source_height.max(t.height).max(1) as f32;
        [
            reg.rect[0] / sw,
            1.0 - (reg.rect[1] + reg.rect[3]) / sh,
            (reg.rect[0] + reg.rect[2]) / sw,
            1.0 - reg.rect[1] / sh,
        ]
    } else {
        [0.0, 0.0, 1.0, 1.0]
    };
    (tex, uv)
}

#[allow(clippy::too_many_arguments)]
fn emit_text(
    n: &Node,
    tx: &UIText,
    db: &mut AssetDatabase,
    out: &mut UiDrawData,
    comp_shadow: Option<(Color, Vec2)>,
    comp_outline: Option<(Color, Vec2)>,
    sprite_index_ver: &mut u64,
    sprite_index: &mut FastMap<String, String>,
    scratch: &mut TextScratch,
) -> Option<(Arc<FontAtlas>, bool)> {
    if tx.text.is_empty() || tx.font_size <= 0.5 {
        return None;
    }
    let world_scale = (n.world.a * n.world.d - n.world.b * n.world.c).abs().sqrt();
    let raw_px = (tx.font_size * n.scale * world_scale).round() as i32;
    let px = if n.world_proj.is_some() { quantize_world_pixel_size(raw_px) } else { raw_px.max(6) };
    let atlas = FontLibrary::get().atlas(Some(db), &tx.font, px)?;
    let k = tx.font_size / atlas.pixel_size as f32; // atlas pixels -> canvas units
    let line_h = atlas.line_height * k;

    let tokens = tokenize_rich_text(&tx.text, tx.color, tx.font_size, tx.rich_text);
    let mut pen = 0.0f32;
    let mut prev = 0u32;
    let max_w = if tx.wrap { n.size.x } else { 1e30 };
    let mut missing_sprite = false;

    for tok in tokens {
        match tok {
            RichToken::Newline => {
                scratch.newline();
                pen = 0.0;
                prev = 0;
            }
            RichToken::Glyph { cp, color, size_scale, bold, italic } => {
                let Some(gi) = atlas.glyph(cp) else { continue };
                let sk = k * size_scale;
                let adv = gi.advance * sk;
                if prev != 0 {
                    pen += atlas.kerning(prev, cp) * sk;
                }
                if pen + adv > max_w && scratch.start < scratch.items.len() {
                    scratch.wrap(&mut pen);
                }
                scratch.items.push(PlacedItem::Glyph { gi, x: pen, cp, color, size_scale, bold, italic });
                if cp == ' ' as u32 {
                    scratch.last_space = Some(scratch.items.len() - 1);
                }
                pen += adv;
                prev = cp;
            }
            RichToken::Sprite { name, color, size_scale } => {
                let sz = line_h * size_scale * 0.9;
                if pen + sz > max_w && scratch.start < scratch.items.len() {
                    scratch.wrap(&mut pen);
                }
                let (tex, uv) = resolve_inline_sprite(db, name, sprite_index_ver, sprite_index);
                if tex.is_none() {
                    missing_sprite = true;
                }
                scratch.items.push(PlacedItem::Sprite { tex, uv, x: pen, width: sz, height: sz, color });
                pen += sz;
                prev = 0;
            }
        }
    }

    scratch.newline();
    // Snapshot atlas texture AFTER all lazy glyphs in this text have been rasterised.
    let atlas_tex = atlas.current_texture();
    let total = line_h * scratch.lines.len() as f32;
    let (vert, horiz) = (tx.alignment / 3, tx.alignment % 3);
    let top = match vert {
        0 => 0.0,
        1 => (n.size.y - total) * 0.5,
        _ => n.size.y - total,
    };
    let y1 = n.min.y + n.size.y;
    let axis_aligned = n.world_proj.is_none() && n.world.b.abs() < 1e-4 && n.world.c.abs() < 1e-4;

    // Collect effect passes (shadow, then outline, then main pass).
    let shadow = if tx.shadow_enabled { Some((tx.shadow_color, tx.shadow_distance)) } else { comp_shadow };
    let outline = if tx.outline_enabled { Some((tx.outline_color, tx.outline_distance)) } else { comp_outline };
    let shadow_lin = shadow.map(|(sc, sd)| (color_to_linear(apply_alpha(sc, n.alpha)), sd));
    let outline_lin = outline.map(|(oc, od)| (color_to_linear(apply_alpha(oc, n.alpha)), od));
    let mut last_color = tx.color;
    let mut last_color_lin = color_to_linear(apply_alpha(tx.color, n.alpha));

    let emit_glyph_quad = |out: &mut UiDrawData,
                           cx0: f32,
                           cx1: f32,
                           cy_t: f32,
                           cy_b: f32,
                           gi: &GlyphInfo,
                           color_lin: [f32; 4],
                           italic: bool,
                           offset: Vec2| {
        let shear = if italic { (cy_t - cy_b) * 0.2 } else { 0.0 };
        let Some(p0) = n.corner_opt(cx0 + offset.x + shear, cy_t + offset.y) else { return };
        let Some(p1) = n.corner_opt(cx1 + offset.x + shear, cy_t + offset.y) else { return };
        let Some(p2) = n.corner_opt(cx1 + offset.x, cy_b + offset.y) else { return };
        let Some(p3) = n.corner_opt(cx0 + offset.x, cy_b + offset.y) else { return };
        let mut p = [p0, p1, p2, p3];
        if axis_aligned {
            let (ox, oy) = (p[0].x.round() - p[0].x, p[0].y.round() - p[0].y);
            for pt in &mut p {
                pt.x += ox;
                pt.y += oy;
            }
        }
        add_quad_linear(out, Some(atlas_tex.clone()), &p, gi.u0, gi.v0, gi.u1, gi.v1, color_lin, n.clip);
    };

    for (li, range) in scratch.lines.iter().enumerate() {
        let line = &scratch.items[range.clone()];
        let Some(last) = line.last() else { continue };
        let w = last.end_x(k);
        let left = match horiz {
            0 => 0.0,
            1 => (n.size.x - w) * 0.5,
            _ => n.size.x - w,
        };
        let baseline = top + li as f32 * line_h + atlas.ascent * k;

        // 1. Shadow pass.
        if let Some((sc, sd)) = shadow_lin {
            for item in line {
                if let PlacedItem::Glyph { gi, x, cp, size_scale, italic, .. } = item
                    && *cp != ' ' as u32
                {
                    let sk = k * *size_scale;
                    let (cx0, cx1) = (n.min.x + left + *x + gi.x0 * sk, n.min.x + left + *x + gi.x1 * sk);
                    let (cy_t, cy_b) = (y1 - (baseline + gi.y0 * sk), y1 - (baseline + gi.y1 * sk));
                    emit_glyph_quad(out, cx0, cx1, cy_t, cy_b, gi, sc, *italic, sd);
                }
            }
        }

        // 2. Outline pass (4 diagonal offsets).
        if let Some((oc, od)) = outline_lin {
            let offsets =
                [Vec2::new(od.x, od.y), Vec2::new(-od.x, od.y), Vec2::new(od.x, -od.y), Vec2::new(-od.x, -od.y)];
            for item in line {
                if let PlacedItem::Glyph { gi, x, cp, size_scale, italic, .. } = item
                    && *cp != ' ' as u32
                {
                    let sk = k * *size_scale;
                    let (cx0, cx1) = (n.min.x + left + *x + gi.x0 * sk, n.min.x + left + *x + gi.x1 * sk);
                    let (cy_t, cy_b) = (y1 - (baseline + gi.y0 * sk), y1 - (baseline + gi.y1 * sk));
                    for &off in &offsets {
                        emit_glyph_quad(out, cx0, cx1, cy_t, cy_b, gi, oc, *italic, off);
                    }
                }
            }
        }

        // 3. Main glyphs & inline sprites.
        let bold_dx = (0.75 / n.scale.max(0.5)).min(1.0);
        for item in line {
            match item {
                PlacedItem::Glyph { gi, x, cp, color, size_scale, bold, italic } => {
                    if *cp == ' ' as u32 {
                        continue;
                    }
                    if *color != last_color {
                        last_color = *color;
                        last_color_lin = color_to_linear(apply_alpha(*color, n.alpha));
                    }
                    let sk = k * *size_scale;
                    let (cx0, cx1) = (n.min.x + left + *x + gi.x0 * sk, n.min.x + left + *x + gi.x1 * sk);
                    let (cy_t, cy_b) = (y1 - (baseline + gi.y0 * sk), y1 - (baseline + gi.y1 * sk));
                    emit_glyph_quad(out, cx0, cx1, cy_t, cy_b, gi, last_color_lin, *italic, Vec2::new(0.0, 0.0));
                    if *bold {
                        emit_glyph_quad(
                            out,
                            cx0,
                            cx1,
                            cy_t,
                            cy_b,
                            gi,
                            last_color_lin,
                            *italic,
                            Vec2::new(bold_dx, 0.0),
                        );
                    }
                }
                PlacedItem::Sprite { tex, uv, x, width, height, color } => {
                    let cx0 = n.min.x + left + *x;
                    let cx1 = cx0 + *width;
                    let cy_b = y1 - (baseline + atlas.descent * k * 0.25);
                    let cy_t = cy_b + *height;
                    if let Some(p) = n.rect_corners_opt(cx0, cy_b, cx1, cy_t) {
                        add_quad(
                            out,
                            tex.clone(),
                            &p,
                            uv[0],
                            uv[1],
                            uv[2],
                            uv[3],
                            apply_alpha(*color, n.alpha),
                            n.clip,
                        );
                    }
                }
            }
        }
    }
    scratch.clear();
    Some((atlas, missing_sprite))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_spans_clip_the_last_tile_and_make_progress_at_large_coordinates() {
        let spans = tile_spans(2., 12., 4.);
        assert_eq!(spans.clone().collect::<Vec<_>>(), [(2., 6., 1.), (6., 10., 1.), (10., 12., 0.5)]);
        assert_eq!(spans.count(), 3);
        assert_eq!(tile_spans(2., 12., 0.).collect::<Vec<_>>(), [(2., 12., 1.)]);
        assert_eq!(tile_spans(1.0e8, 1.0e8 + 64., 0.1).count(), 1);
        assert_eq!(tile_spans(8., 8., 2.).count(), 0);
    }

    #[test]
    fn rich_text_stream_restores_nested_styles_and_borrows_unicode_names() {
        let base = Color::rgba(0., 0., 1., 0.5);
        let input = "<b><color=#f00><size=20>Я<sprite=луна></size></color></b>\r\nZ";
        let mut tokens = tokenize_rich_text(input, base, 10., true);
        let Some(RichToken::Glyph { cp, color, size_scale, bold, .. }) = tokens.next() else { panic!() };
        assert_eq!(cp, 'Я' as u32);
        assert_eq!(color, Color::rgba(1., 0., 0., 0.5));
        assert!(bold && size_scale == 2.);
        let Some(RichToken::Sprite { name, .. }) = tokens.next() else { panic!() };
        assert_eq!(name, "луна");
        assert!(input.as_bytes().as_ptr_range().contains(&name.as_ptr()));
        assert!(matches!(tokens.next(), Some(RichToken::Newline)));
        let Some(RichToken::Glyph { color, size_scale, bold, .. }) = tokens.next() else { panic!() };
        assert_eq!(color, base);
        assert!(!bold && size_scale == 1.);
        assert!(tokens.next().is_none());
        assert!(parse_rich_color("#вфя", base).is_none());
    }

    #[test]
    fn wrapping_rebases_only_the_carried_range_and_drops_sprite_references() {
        let mut scratch = TextScratch::default();
        let tex = Arc::new(Texture::default());
        for i in 0..4 {
            scratch.items.push(PlacedItem::Sprite {
                tex: Some(tex.clone()),
                uv: [0.; 4],
                x: i as f32 * 6.,
                width: 6.,
                height: 6.,
                color: Color::default(),
            });
        }
        scratch.last_space = Some(1);
        let mut pen = 24.;
        scratch.wrap(&mut pen);
        scratch.newline();
        assert_eq!(scratch.lines, [0..1, 2..4]);
        assert_eq!(scratch.items[2].x(), 0.);
        assert_eq!(scratch.items[3].x(), 6.);
        assert_eq!(pen, 12.);
        let ptr = scratch.items.as_ptr();
        scratch.clear();
        assert_eq!(scratch.items.as_ptr(), ptr);
        assert_eq!(Arc::strong_count(&tex), 1);
    }
}
