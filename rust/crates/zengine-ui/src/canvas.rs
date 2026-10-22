//! Runtime canvas UI (C++ UI.h / UI.cpp `UISystem`): layout of RectTransforms below screen-space canvases,
//! draw data for images, text, toggles and sliders, and pointer interaction (buttons, toggles, sliders).
//!
//! The components live in zengine-scene (`Canvas`, `RectTransform`, `UIImage`, ...). UI Toolkit documents
//! ([`UiDocumentSystem`]) are drawn after the canvases and take the pointer first.

use std::collections::HashMap;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::ObjectId;
use zengine_math::{Color, DEG2RAD, Vec2, clamp, lerp};
use zengine_render::{UiBatch, UiDrawData, UiVertex};
use zengine_scene::Scene;
use zengine_scene::components::{
    Canvas, CanvasScaleMode, RectTransform, UIButton, UIImage, UISlider, UIText, UIToggle,
};

use crate::font::{FontLibrary, GlyphInfo, next_codepoint};
use crate::uidocument::UiDocumentSystem;

/// C++ `UIEventKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiEventKind {
    Click = 0,
    ValueChanged = 1,
}

/// A button click or a toggle / slider change (C++ `UIEvent`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiEvent {
    /// The UIButton / UIToggle / UISlider component.
    pub component: ObjectId,
    pub kind: UiEventKind,
    pub value: f32,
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

#[derive(Clone, Copy, Debug, Default)]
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
    /// Target height in pixels (for the y flip).
    height: i32,
}

impl Node {
    /// Canvas-space point -> screen pixels (top-left origin).
    fn corner(&self, x: f32, y: f32) -> Vec2 {
        let c = self.world.apply(Vec2::new(x, y));
        Vec2::new(c.x * self.scale, self.height as f32 - c.y * self.scale)
    }
    /// Corners of a rect in element space: top-left, top-right, bottom-right, bottom-left (pixels).
    fn rect_corners(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> [Vec2; 4] {
        [self.corner(x0, y1), self.corner(x1, y1), self.corner(x1, y0), self.corner(x0, y0)]
    }
    /// Screen pixel -> element space.
    fn local_point(&self, pixel: Vec2) -> Option<Vec2> {
        let canvas = Vec2::new(pixel.x / self.scale, (self.height as f32 - pixel.y) / self.scale);
        Some(self.world.invert()?.apply(canvas))
    }
}

fn mul(a: Vec2, b: Vec2) -> Vec2 {
    Vec2::new(a.x * b.x, a.y * b.y)
}

fn to_linear(c: f32) -> f32 {
    c.max(0.0).powf(2.2)
}

fn same_texture(a: &Option<Arc<Texture>>, b: &Option<Arc<Texture>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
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
) {
    let color = [to_linear(c.r), to_linear(c.g), to_linear(c.b), c.a];
    let v = |pos: Vec2, u: f32, vv: f32| UiVertex { pos: [pos.x, pos.y], uv: [u, vv], color };
    let q = [v(p[0], u0, v0), v(p[1], u1, v0), v(p[2], u1, v1), v(p[3], u0, v1)];
    let first = out.vertices.len() as u32;
    out.vertices.extend([0, 1, 2, 0, 2, 3].map(|i| q[i]));
    if let Some(last) = out.batches.last_mut()
        && same_texture(&last.texture, &tex)
        && last.view.is_none()
        && last.clip.is_none()
    {
        last.count += 6;
    } else {
        out.batches.push(UiBatch { first, count: 6, texture: tex, view: None, clip: None });
    }
}

fn tint(c: Color, t: Color) -> Color {
    Color::rgba(c.r * t.r, c.g * t.g, c.b * t.b, c.a * t.a)
}

/// Most quads a tiled image makes; beyond that its tiles stretch instead (a tiny sprite on a huge rect).
const MAX_TILES: usize = 4096;

/// Spans of `start..end` covered by tiles of `size`, from the start, with the fraction of a tile each one shows (the
/// last one may be cut). A non-positive `size` gives one stretched span.
fn tile_spans(start: f32, end: f32, size: f32) -> Vec<(f32, f32, f32)> {
    if size <= 1e-6 || end - start <= size {
        return vec![(start, end, if size > 1e-6 { (end - start) / size } else { 1.0 })];
    }
    let mut spans = Vec::new();
    let mut a = start;
    while a < end - 1e-4 {
        let b = (a + size).min(end);
        spans.push((a, b, (b - a) / size));
        a = b;
    }
    spans
}

/// A sliced or tiled image (Unity's `Image.Type.Sliced` / `Tiled`): the sprite's border (texture import settings, in
/// source pixels) keeps the corners at their size; sliced stretches the edges and the middle, tiled repeats them at
/// the sprite's size. Borders larger than the rect shrink to fit it. `rect` is x0, y0, x1, y1 in element space.
fn emit_bordered(n: &Node, out: &mut UiDrawData, tex: &Arc<Texture>, img: &UIImage, rect: [f32; 4], color: Color) {
    let [x0, y0, x1, y1] = rect;
    let (sw, sh) = (
        if tex.source_width > 0 { tex.source_width } else { tex.width }.max(1) as f32,
        if tex.source_height > 0 { tex.source_height } else { tex.height }.max(1) as f32,
    );
    let [l, b, r, t] = tex.sprite_border.map(|v| v.max(0) as f32);
    let (l, r) = if l + r > sw { (l * sw / (l + r), r * sw / (l + r)) } else { (l, r) };
    let (b, t) = if b + t > sh { (b * sh / (b + t), t * sh / (b + t)) } else { (b, t) };
    let ppu = img.pixels_per_unit_multiplier.max(0.01);
    // Borders in element units, shrunk together when the rect is smaller than they are.
    let fit = |lo: f32, hi: f32, size: f32| {
        let (lo, hi) = (lo / ppu, hi / ppu);
        if lo + hi > size && lo + hi > 0.0 { (lo * size / (lo + hi), hi * size / (lo + hi)) } else { (lo, hi) }
    };
    let (bl, br) = fit(l, r, (x1 - x0).max(0.0));
    let (bb, bt) = fit(b, t, (y1 - y0).max(0.0));
    let xs = [x0, x0 + bl, x1 - br, x1];
    let ys = [y0, y0 + bb, y1 - bt, y1];
    // Texture coordinates at those lines (v = 0 is the top row of the image).
    let us = [0.0, l / sw, 1.0 - r / sw, 1.0];
    let vs = [1.0, 1.0 - b / sh, t / sh, 0.0];
    let mut tiled = img.image_type == UIImage::TILED;
    let (tile_w, tile_h) = ((sw - l - r) / ppu, (sh - b - t) / ppu);
    if tiled {
        let count = |len: f32, size: f32| if size > 1e-6 { (len / size).ceil().max(1.0) as usize } else { 1 };
        let (nx, ny) = (count(xs[2] - xs[1], tile_w), count(ys[2] - ys[1], tile_h));
        tiled = nx.saturating_mul(ny) + 2 * (nx + ny) <= MAX_TILES;
    }
    for j in 0..3 {
        for i in 0..3 {
            if i == 1 && j == 1 && !img.fill_center {
                continue;
            }
            if xs[i + 1] - xs[i] <= 1e-6 || ys[j + 1] - ys[j] <= 1e-6 {
                continue;
            }
            let x_spans =
                if tiled && i == 1 { tile_spans(xs[1], xs[2], tile_w) } else { vec![(xs[i], xs[i + 1], 1.0)] };
            let y_spans =
                if tiled && j == 1 { tile_spans(ys[1], ys[2], tile_h) } else { vec![(ys[j], ys[j + 1], 1.0)] };
            for &(ya, yb, fy) in &y_spans {
                // Tiles grow from the bottom: a cut tile shows its lower part.
                let v_bottom = vs[j];
                let v_top = vs[j] + (vs[j + 1] - vs[j]) * fy;
                for &(xa, xb, fx) in &x_spans {
                    let u_right = us[i] + (us[i + 1] - us[i]) * fx;
                    let p = n.rect_corners(xa, ya, xb, yb);
                    add_quad(out, Some(tex.clone()), &p, us[i], v_top, u_right, v_bottom, color);
                }
            }
        }
    }
}

/// Lays out canvases, produces their draw data and handles pointer interaction (C++ `UISystem`).
#[derive(Default)]
pub struct UiSystem {
    nodes: HashMap<ObjectId, Node>,
    draw_order: Vec<ObjectId>,
    events: Vec<UiEvent>,
    hovered: ObjectId,
    pressed: ObjectId,
    pointer_over: bool,
    prev_down: bool,
    /// Identity of the scene of the last build.
    scene: usize,
    build_count: u64,
    built_w: i32,
    built_h: i32,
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
        parent: ObjectId,
        pmin: Vec2,
        psize: Vec2,
        pworld: &Affine,
        scale: f32,
        canvas: ObjectId,
        height: i32,
    ) {
        for &child in scene.transform(parent).children() {
            let Some(rt) = scene.get_component::<RectTransform>(child) else { continue };
            let amin = pmin + mul(rt.anchor_min, psize);
            let amax = pmin + mul(rt.anchor_max, psize);
            let size = (amax - amin) + rt.size_delta;
            let reference = amin + mul(amax - amin, rt.pivot);
            let pivot_pos = reference + rt.anchored_position;
            let min = pivot_pos - mul(rt.pivot, size);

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

            self.nodes.insert(child, Node { min, size, world, parent_size: psize, scale, canvas, height });
            let Some(go) = scene.get(child) else { continue };
            if go.active_self() {
                if scene.active_in_hierarchy(child) {
                    self.draw_order.push(child);
                }
                self.layout_children(scene, child, min, size, &world, scale, canvas, height);
            }
        }
    }

    fn layout_canvas(&mut self, scene: &Scene, cgo: ObjectId, width: i32, height: i32) {
        let Some(cv) = scene.get_component::<Canvas>(cgo) else { return };
        let scale = if cv.scale_mode == CanvasScaleMode::ConstantPixelSize as i32 {
            cv.scale_factor.max(0.01)
        } else {
            let lw = (width as f32 / cv.reference_resolution.x.max(1.0)).log2();
            let lh = (height as f32 / cv.reference_resolution.y.max(1.0)).log2();
            lerp(lw, lh, clamp(cv.match_, 0.0, 1.0)).exp2()
        };
        let size = Vec2::new(width as f32 / scale, height as f32 / scale);
        self.nodes.insert(
            cgo,
            Node {
                min: Vec2::new(0.0, 0.0),
                size,
                world: Affine::default(),
                parent_size: size,
                scale,
                canvas: cgo,
                height,
            },
        );
        self.layout_children(scene, cgo, Vec2::new(0.0, 0.0), size, &Affine::default(), scale, cgo, height);
    }

    // ------------------------------------------------------------------ drawing

    fn emit_node(&self, scene: &Scene, db: &mut AssetDatabase, go: ObjectId, out: &mut UiDrawData) {
        let Some(n) = self.nodes.get(&go) else { return };
        let Some(obj) = scene.get(go) else { return };
        let (x0, y0, x1, y1) = (n.min.x, n.min.y, n.min.x + n.size.x, n.min.y + n.size.y);

        let mut tint_color = Color::rgba(1.0, 1.0, 1.0, 1.0);
        if let Some(button) = scene.get_component::<UIButton>(go) {
            tint_color = if !button.interactable {
                button.disabled_color
            } else if self.pressed == go {
                button.pressed_color
            } else if self.hovered == go {
                button.hover_color
            } else {
                button.normal_color
            };
        }

        for &cid in obj.components() {
            let Some(entry) = scene.component(cid) else { continue };
            if !entry.enabled {
                continue;
            }
            let data = &entry.data;
            if let Some(img) = data.downcast_ref::<UIImage>() {
                let tex = if img.sprite.is_empty() { None } else { db.load_texture(&img.sprite) };
                if matches!(img.image_type, UIImage::SLICED | UIImage::TILED)
                    && let Some(t) = &tex
                {
                    emit_bordered(n, out, t, img, [x0, y0, x1, y1], tint(img.color, tint_color));
                    continue;
                }
                let fill = clamp(img.fill_amount, 0.0, 1.0);
                if fill <= 0.0 {
                    continue;
                }
                let p = n.rect_corners(x0, y0, x0 + (x1 - x0) * fill, y1);
                add_quad(out, tex, &p, 0.0, 0.0, fill, 1.0, tint(img.color, tint_color));
            } else if let Some(tg) = data.downcast_ref::<UIToggle>() {
                let p = n.rect_corners(x0, y0, x1, y1);
                let mut bg = tg.background_color;
                if !tg.interactable {
                    bg.a *= 0.5;
                }
                if self.pressed == go {
                    bg = Color::rgba(bg.r * 0.8, bg.g * 0.8, bg.b * 0.8, bg.a);
                } else if self.hovered == go {
                    bg = Color::rgba((bg.r * 1.25).min(1.0), (bg.g * 1.25).min(1.0), (bg.b * 1.25).min(1.0), bg.a);
                }
                add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, bg);
                if tg.is_on {
                    let (ix, iy) = (n.size.x * 0.2, n.size.y * 0.2);
                    let p = n.rect_corners(x0 + ix, y0 + iy, x1 - ix, y1 - iy);
                    add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, tg.check_color);
                }
            } else if let Some(sl) = data.downcast_ref::<UISlider>() {
                let range = sl.max_value - sl.min_value;
                let t = if range != 0.0 { clamp((sl.value - sl.min_value) / range, 0.0, 1.0) } else { 0.0 };
                let (track_h, cy) = (n.size.y * 0.3, (y0 + y1) * 0.5);
                let hw = (n.size.x * 0.5).min(n.size.y * 0.8);
                let p = n.rect_corners(x0, cy - track_h * 0.5, x1, cy + track_h * 0.5);
                add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, sl.background_color);
                let hx = x0 + hw * 0.5 + (n.size.x - hw) * t;
                let p = n.rect_corners(x0, cy - track_h * 0.5, hx, cy + track_h * 0.5);
                add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, sl.fill_color);
                let mut hc = sl.handle_color;
                if self.pressed == go {
                    hc = Color::rgba(hc.r * 0.8, hc.g * 0.8, hc.b * 0.8, hc.a);
                }
                let p = n.rect_corners(hx - hw * 0.5, cy - n.size.y * 0.5, hx + hw * 0.5, cy + n.size.y * 0.5);
                add_quad(out, None, &p, 0.0, 0.0, 1.0, 1.0, hc);
            } else if let Some(tx) = data.downcast_ref::<UIText>() {
                emit_text(n, tx, db, out);
            }
        }
    }

    /// Lays out every canvas for a `width` x `height` target and produces draw data, then appends the UI Toolkit
    /// documents.
    pub fn build(&mut self, scene: &Scene, db: &mut AssetDatabase, width: i32, height: i32, out: &mut UiDrawData) {
        if self.build_canvases(scene, db, width, height, out) {
            self.documents.build(scene, db, width, height, out);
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
        self.scene = scene as *const Scene as usize;
        self.build_count += 1;
        self.built_w = width;
        self.built_h = height;
        self.nodes.clear();
        self.draw_order.clear();
        out.width = width.max(0) as u32;
        out.height = height.max(0) as u32;
        out.vertices.clear();
        out.batches.clear();
        if width <= 0 || height <= 0 {
            return false;
        }

        // Root canvases (a Canvas below another Canvas is part of the parent's tree).
        let mut canvases: Vec<(i32, ObjectId)> = Vec::new();
        for (go, cid) in scene.first_of_each::<Canvas>() {
            let Some(cv) = scene.get_as::<Canvas>(cid) else { continue };
            if !scene.active_in_hierarchy(go) {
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
                canvases.push((cv.sort_order, go));
            }
        }
        canvases.sort_by_key(|c| c.0); // stable
        for &(_, c) in &canvases {
            self.layout_canvas(scene, c, width, height);
        }
        for &id in &self.draw_order {
            if scene.is_alive(id) {
                self.emit_node(scene, db, id, out);
            }
        }
        true
    }

    // ------------------------------------------------------------------ interaction

    fn contains(n: &Node, pixel: Vec2) -> bool {
        let Some(l) = n.local_point(pixel) else { return false };
        l.x >= n.min.x && l.x <= n.min.x + n.size.x && l.y >= n.min.y && l.y <= n.min.y + n.size.y
    }

    fn pick_internal(&self, scene: &Scene, p: Vec2, only_raycast: bool) -> Option<ObjectId> {
        for &id in self.draw_order.iter().rev() {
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
                } else if d.is::<UIToggle>() || d.is::<UISlider>() || d.is::<UIButton>() {
                    target = true;
                }
            }
            if !target {
                continue;
            }
            if self.nodes.get(&id).is_some_and(|n| Self::contains(n, p)) {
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
    fn handler_for(scene: &Scene, id: ObjectId) -> ObjectId {
        let mut cur = Some(id).filter(|&g| scene.is_alive(g));
        while let Some(g) = cur {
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
        self.events.clear();
        self.hovered = 0;
        self.pressed = 0;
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
        if over_document {
            // UI Toolkit documents are drawn on top: they take the pointer first.
            self.pointer_over = true;
            self.hovered = 0;
            self.prev_down = mouse_down && enabled;
            return;
        }
        let down = mouse_down && enabled;
        let hit = if enabled { self.pick_internal(scene, mouse, true) } else { None };
        self.pointer_over = hit.is_some() || self.pressed != 0;
        self.hovered = hit.map(|h| Self::handler_for(scene, h)).unwrap_or(0);

        let press_edge = down && !self.prev_down;
        let release_edge = !down && self.prev_down;
        self.prev_down = down;

        if press_edge {
            self.pressed = self.hovered;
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

        if release_edge && self.pressed != 0 {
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

    pub fn take_events(&mut self) -> Vec<UiEvent> {
        std::mem::take(&mut self.events)
    }

    // ------------------------------------------------------------------ queries

    /// Four corners (top-left, top-right, bottom-right, bottom-left) in pixels; None if `go` is not laid out.
    pub fn screen_corners(&self, go: ObjectId) -> Option<[Vec2; 4]> {
        let n = self.nodes.get(&go)?;
        Some(n.rect_corners(n.min.x, n.min.y, n.min.x + n.size.x, n.min.y + n.size.y))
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
}

/// A glyph placed on a line.
#[derive(Clone, Copy)]
struct PlacedGlyph {
    gi: GlyphInfo,
    x: f32,
    cp: u32,
}

fn emit_text(n: &Node, tx: &UIText, db: &AssetDatabase, out: &mut UiDrawData) {
    if tx.text.is_empty() || tx.font_size <= 0.5 {
        return;
    }
    let world_scale = (n.world.a * n.world.d - n.world.b * n.world.c).abs().sqrt();
    let px = (tx.font_size * n.scale * world_scale).round() as i32;
    let Some(atlas) = FontLibrary::get().atlas(Some(db), &tx.font, px.max(6)) else { return };
    let k = tx.font_size / atlas.pixel_size as f32; // atlas pixels -> canvas units

    let mut lines: Vec<Vec<PlacedGlyph>> = vec![Vec::new()];
    let mut pen = 0.0f32;
    let mut last_space: Option<usize> = None;
    let mut prev = 0u32;
    let max_w = if tx.wrap { n.size.x } else { 1e30 };
    let mut i = 0;
    while i < tx.text.len() {
        let cp = next_codepoint(&tx.text, &mut i);
        if cp == '\r' as u32 {
            continue;
        }
        if cp == '\n' as u32 {
            lines.push(Vec::new());
            pen = 0.0;
            last_space = None;
            prev = 0;
            continue;
        }
        let Some(gi) = atlas.glyph(cp).copied() else { continue };
        let adv = gi.advance * k;
        if prev != 0 {
            pen += atlas.kerning(prev, cp) * k;
        }
        let line = lines.last_mut().expect("at least one line");
        if pen + adv > max_w && !line.is_empty() {
            let mut carry = Vec::new();
            if let Some(ls) = last_space {
                carry = line.split_off(ls + 1);
                line.truncate(ls); // drop the space
            }
            let shift = carry.first().map_or(pen, |g| g.x);
            for g in &mut carry {
                g.x -= shift;
            }
            pen -= shift;
            if carry.is_empty() {
                pen = 0.0;
            }
            lines.push(carry);
            last_space = None;
        }
        let cur = lines.last_mut().expect("at least one line");
        cur.push(PlacedGlyph { gi, x: pen, cp });
        if cp == ' ' as u32 {
            last_space = Some(cur.len() - 1);
        }
        pen += adv;
        prev = cp;
    }

    let line_h = atlas.line_height * k;
    let total = line_h * lines.len() as f32;
    let (vert, horiz) = (tx.alignment / 3, tx.alignment % 3);
    let top = match vert {
        0 => 0.0,
        1 => (n.size.y - total) * 0.5,
        _ => n.size.y - total,
    };
    let y1 = n.min.y + n.size.y;
    let axis_aligned = n.world.b.abs() < 1e-4 && n.world.c.abs() < 1e-4;
    for (li, line) in lines.iter().enumerate() {
        let Some(last) = line.last() else { continue };
        let w = last.x + last.gi.advance * k;
        let left = match horiz {
            0 => 0.0,
            1 => (n.size.x - w) * 0.5,
            _ => n.size.x - w,
        };
        let baseline = top + li as f32 * line_h + atlas.ascent * k;
        for g in line {
            if g.cp == ' ' as u32 {
                continue;
            }
            let (gx0, gx1) = (left + g.x + g.gi.x0 * k, left + g.x + g.gi.x1 * k);
            let (gy0, gy1) = (baseline + g.gi.y0 * k, baseline + g.gi.y1 * k); // y down from the rect top
            // To canvas space (y up).
            let (cx0, cx1) = (n.min.x + gx0, n.min.x + gx1);
            let (cy_t, cy_b) = (y1 - gy0, y1 - gy1);
            let mut p = [n.corner(cx0, cy_t), n.corner(cx1, cy_t), n.corner(cx1, cy_b), n.corner(cx0, cy_b)];
            if axis_aligned {
                let (ox, oy) = (p[0].x.round() - p[0].x, p[0].y.round() - p[0].y);
                for q in &mut p {
                    q.x += ox;
                    q.y += oy;
                }
            }
            add_quad(out, Some(atlas.texture.clone()), &p, g.gi.u0, g.gi.v0, g.gi.u1, g.gi.v1, tx.color);
        }
    }
}
