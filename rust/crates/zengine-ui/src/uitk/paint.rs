//! Drawing: the backend-neutral draw list, the painter (rectangles, borders, images, text, vector paths) and
//! text layout (UIToolkit.h `DrawList`, `Painter`, `TextLayout`; UITKElement.cpp).

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, OnceLock};

use zengine_assets::Texture;
use zengine_assets::{UiBatch, UiDrawData, UiVertex};
use zengine_core::FastMap;
use zengine_math::{Color, DEG2RAD, Vec2};

use crate::font::{FontAtlas, FontLibrary};

use super::element::{Element, Node, node_of};
use super::geometry::{Affine, Rect};
use super::style::TextAnchor;
use super::util::next_cp;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawVertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    /// sRGB colour, straight alpha.
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

#[derive(Clone, Debug, Default)]
pub struct DrawCommand {
    /// None: solid colour.
    pub texture: Option<Arc<Texture>>,
    /// Panel pixels.
    pub clip: Rect,
    pub first_index: u32,
    pub index_count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct DrawList {
    pub vertices: Vec<DrawVertex>,
    pub indices: Vec<u32>,
    pub commands: Vec<DrawCommand>,
}

static SRGB_TO_LIN_LUT: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| (i as f32 / 255.0).powf(2.2)));

#[inline]
fn srgb_to_linear_fast(c: f32) -> f32 {
    if c <= 0.0 {
        return 0.0;
    }
    if c >= 1.0 {
        return if c == 1.0 { 1.0 } else { c.powf(2.2) };
    }
    let lut = &*SRGB_TO_LIN_LUT;
    let scaled = c * 255.0;
    let i = (scaled as usize).min(254);
    let f = scaled - i as f32;
    lut[i] + (lut[i + 1] - lut[i]) * f
}

impl DrawList {
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.commands.clear();
    }

    /// Appends the list to the UI renderer's indexed draw data, one batch per command.
    /// `linear`: colours are converted from sRGB to linear (game UI drawn into the HDR frame);
    /// otherwise they stay gamma-space (editor UI, `Renderer::draw_ui_gamma`).
    pub fn append_to(&self, out: &mut UiDrawData, linear: bool) {
        if self.commands.is_empty() || self.vertices.is_empty() {
            return;
        }
        if !out.vertices.is_empty() && out.indices.is_empty() {
            out.indices.extend(0..out.vertices.len() as u32);
        }
        let base_v = out.vertices.len() as u32;
        out.vertices.reserve(self.vertices.len());
        if linear {
            // Runs of vertices share a colour (a quad, a whole line of text): converted once per run via LUT.
            let mut last = ([f32::NAN; 3], [0.0; 3]);
            for v in &self.vertices {
                let rgb = [v.r, v.g, v.b];
                if rgb != last.0 {
                    last = (rgb, rgb.map(srgb_to_linear_fast));
                }
                out.vertices.push(UiVertex {
                    pos: [v.x, v.y],
                    uv: [v.u, v.v],
                    color: [last.1[0], last.1[1], last.1[2], v.a],
                });
            }
        } else {
            for v in &self.vertices {
                out.vertices.push(UiVertex { pos: [v.x, v.y], uv: [v.u, v.v], color: [v.r, v.g, v.b, v.a] });
            }
        }
        let total_idx: usize = self.commands.iter().map(|c| c.index_count as usize).sum();
        out.indices.reserve(total_idx);
        out.batches.reserve(self.commands.len());
        for c in &self.commands {
            if c.index_count == 0 {
                continue;
            }
            let first = out.indices.len() as u32;
            let start = c.first_index as usize;
            let end = start + c.index_count as usize;
            out.indices.extend(self.indices[start..end].iter().map(|&idx| base_v + idx));
            out.batches.push(UiBatch {
                first,
                count: c.index_count,
                texture: c.texture.clone(),
                view: None,
                clip: Some([c.clip.x, c.clip.y, c.clip.right(), c.clip.bottom()]),
            });
        }
    }

    /// The list as UI draw data for a target of `width` x `height` pixels.
    pub fn to_ui_draw_data(&self, width: u32, height: u32, linear: bool) -> UiDrawData {
        let mut out = UiDrawData { width, height, ..Default::default() };
        self.append_to(&mut out, linear);
        out
    }
}

// ------------------------------------------------------------------ text layout

pub type FontResolver = Rc<dyn Fn(&str) -> Option<PathBuf>>;

thread_local! {
    static FONT_RESOLVER: RefCell<Option<FontResolver>> = const { RefCell::new(None) };
}

/// Maps the font references of styles (`-unity-font: url(...)` gives a project path, scripts may give a font
/// asset GUID) to font files. The C++ font library resolved them through the asset database singleton; here
/// the host that owns the database (UIDocument, the editor) installs a resolver, e.g. one built from
/// `AssetDatabase::path_from_ref` + `absolute_path`. Without one, such fonts fall back to the default font.
/// "", "builtin:..." and "file:..." references never go through the resolver.
pub fn set_font_resolver(f: Option<FontResolver>) {
    FONT_RESOLVER.with(|r| *r.borrow_mut() = f);
    ATLASES.with(|a| a.borrow_mut().1.clear());
    LAST_ATLAS.with(|c| c.borrow_mut().0 = u64::MAX);
}

type AtlasCache = (u64, FastMap<String, FastMap<i32, Option<Arc<FontAtlas>>>>);

thread_local! {
    /// Atlases of fonts that need no resolver, by reference and pixel size, for the current
    /// `FontLibrary::generation` (the library sits behind a process-wide lock and keys atlases by formatted strings).
    static ATLASES: RefCell<AtlasCache> = RefCell::new((u64::MAX, FastMap::default()));
    /// Last-hit fast path for `with_atlas` (avoids map hashing and Arc ref-count traffic during layout/measure).
    static LAST_ATLAS: RefCell<(u64, String, i32, Option<Arc<FontAtlas>>)> =
        const { RefCell::new((u64::MAX, String::new(), 0, None)) };
}

fn atlas_for(font: &str, px: i32) -> Option<Arc<FontAtlas>> {
    let generation = FontLibrary::generation();
    if let Some(hit) = LAST_ATLAS.with(|c| {
        let c = c.borrow();
        (c.0 == generation && c.2 == px && c.1 == font).then(|| c.3.clone())
    }) {
        return hit;
    }
    let hit = ATLASES.with(|a| {
        let mut a = a.borrow_mut();
        if a.0 != generation {
            a.0 = generation;
            a.1.clear();
        }
        a.1.get(font).and_then(|m| m.get(&px)).cloned()
    });
    let atlas = match hit {
        Some(a) => a,
        None => {
            let resolved = resolve_font(font);
            let atlas = FontLibrary::get().atlas(None, &resolved, px);
            ATLASES.with(|a| a.borrow_mut().1.entry(font.to_string()).or_default().insert(px, atlas.clone()));
            atlas
        }
    };
    LAST_ATLAS.with(|c| {
        let mut c = c.borrow_mut();
        c.0 = generation;
        c.1.clear();
        c.1.push_str(font);
        c.2 = px;
        c.3 = atlas.clone();
    });
    atlas
}

fn resolve_font(font: &str) -> Cow<'_, str> {
    if font.is_empty() || font.starts_with("builtin:") || font.starts_with("file:") {
        return Cow::Borrowed(font);
    }
    let f = FONT_RESOLVER.with(|r| r.borrow().clone());
    match f.and_then(|f| f(font)) {
        Some(p) => Cow::Owned(format!("file:{}", p.to_string_lossy())),
        None => Cow::Borrowed(font),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glyph {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    /// Byte offset of the glyph's code point.
    pub index: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextLine {
    /// Byte range of the line.
    pub begin: usize,
    pub end: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

/// Laid-out text (logical pixels, origin at the top-left of the text box).
#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    pub glyphs: Vec<Glyph>,
    /// x of the caret before each byte-offset boundary, per line (see `lines`).
    pub caret_x: Vec<f32>,
    pub lines: Vec<TextLine>,
    pub width: f32,
    pub height: f32,
    pub line_height: f32,
    pub ascent: f32,
    pub atlas: Option<Arc<FontAtlas>>,
    /// Atlas pixels per logical pixel.
    pub scale: f32,
}

/// Line breaks of `text` (byte ranges): explicit newlines, and word wrap at spaces when `wrap` and a width limit
/// apply. `k`: logical units per atlas pixel.
fn break_lines(
    text: &str,
    a: &FontAtlas,
    k: f32,
    max_width: f32,
    wrap: bool,
    letter_spacing: f32,
    lines: &mut Vec<(usize, usize)>,
) {
    let advance_of = |cp: u32, prev: u32| {
        let mut adv = a.glyph(cp).map_or(0.0, |g| g.advance * k);
        if prev != 0 {
            adv += a.kerning(prev, cp) * k;
        }
        adv + letter_spacing
    };
    let (mut line_start, mut i) = (0usize, 0usize);
    let mut last_space: Option<usize> = None;
    let (mut x, mut x_at_space) = (0.0f32, 0.0f32);
    let mut prev = 0u32;
    while i < text.len() {
        let at = i;
        let cp = next_cp(text, &mut i);
        if cp == '\n' as u32 {
            lines.push((line_start, at));
            line_start = i;
            x = 0.0;
            prev = 0;
            last_space = None;
            continue;
        }
        let mut adv = advance_of(cp, prev);
        if wrap && max_width > 0.0 && x + adv > max_width + 0.01 && at > line_start {
            if cp == ' ' as u32 {
                // wrap at this space
                lines.push((line_start, at));
                line_start = i;
                x = 0.0;
                prev = 0;
                last_space = None;
                continue;
            }
            match last_space {
                Some(sp) if sp > line_start => {
                    lines.push((line_start, sp));
                    line_start = sp + 1;
                    x -= x_at_space;
                    last_space = None;
                }
                _ => {
                    lines.push((line_start, at));
                    line_start = at;
                    x = 0.0;
                }
            }
            adv = advance_of(cp, 0);
        }
        if cp == ' ' as u32 {
            last_space = Some(at);
            x_at_space = x + adv;
        }
        x += adv;
        prev = cp;
    }
    lines.push((line_start, text.len()));
}

#[allow(clippy::too_many_arguments)]
pub fn layout_text(
    text: &str,
    font: &str,
    font_size: f32,
    scale: f32,
    max_width: f32,
    wrap: bool,
    align: TextAnchor,
    box_width: f32,
    letter_spacing: f32,
) -> TextLayout {
    let s = scale.max(0.01);
    let mut out = TextLayout { scale: s, ..Default::default() };
    let px = ((font_size * s).round() as i32).max(1);
    out.atlas = atlas_for(font, px);
    out.caret_x = vec![0.0; text.len() + 1];
    let Some(a) = out.atlas.clone() else {
        out.line_height = font_size * 1.2;
        out.height = out.line_height;
        out.lines.push(TextLine { begin: 0, end: text.len(), x: 0.0, y: 0.0, width: 0.0 });
        return out;
    };
    // Draw rasterised glyphs 1:1 with physical pixels when the rounded atlas size matches.
    let k = if font_size * s >= 0.5 { 1.0 / s } else { font_size.max(0.01) / a.pixel_size as f32 };
    out.line_height = (a.line_height * k).ceil();
    out.ascent = a.ascent * k;
    let mut lines: Vec<(usize, usize)> = Vec::new();
    break_lines(text, &a, k, max_width, wrap, letter_spacing, &mut lines);
    // Place glyphs on the physical pixel grid so bilinear sampling hits texel centres.
    let mut y = 0.0;
    for (lb, le) in lines {
        let mut lx = 0.0f32;
        let mut pv = 0u32;
        let mut j = lb;
        let glyph_start = out.glyphs.len();
        let base = ((y + out.ascent) * s).round() / s;
        while j < le {
            let at = j;
            let cp = next_cp(text, &mut j);
            if pv != 0 {
                lx += a.kerning(pv, cp) * k;
            }
            out.caret_x[at] = lx;
            let g = a.glyph(cp);
            if let Some(g) = g.filter(|_| cp != ' ' as u32) {
                let gx = (lx * s).round() / s;
                out.glyphs.push(Glyph {
                    x0: gx + g.x0 * k,
                    y0: base + g.y0 * k,
                    x1: gx + g.x1 * k,
                    y1: base + g.y1 * k,
                    u0: g.u0,
                    v0: g.v0,
                    u1: g.u1,
                    v1: g.v1,
                    index: at as u32,
                });
            }
            lx += g.map_or(0.0, |g| g.advance * k) + letter_spacing;
            pv = cp;
        }
        out.caret_x[le] = lx;
        let mut ox = 0.0;
        let bw = box_width.max(0.0);
        let col = align as usize % 3;
        if bw > 0.0 && col == 1 {
            ox = (((bw - lx) * 0.5) * s).floor() / s;
        }
        if bw > 0.0 && col == 2 {
            ox = ((bw - lx) * s).round() / s;
        }
        if ox != 0.0 {
            for g in &mut out.glyphs[glyph_start..] {
                g.x0 += ox;
                g.x1 += ox;
            }
            for c in &mut out.caret_x[lb..=le] {
                *c += ox;
            }
        }
        out.lines.push(TextLine { begin: lb, end: le, x: ox, y, width: lx });
        out.width = out.width.max(lx);
        y += out.line_height;
    }
    out.height = y;
    out
}

/// The size `layout_text` would give (without placing glyphs), computed in a single pass without allocations.
pub fn measure_text(
    text: &str,
    font: &str,
    font_size: f32,
    scale: f32,
    max_width: f32,
    wrap: bool,
    letter_spacing: f32,
) -> Vec2 {
    let s = scale.max(0.01);
    let px = ((font_size * s).round() as i32).max(1);
    let Some(a) = atlas_for(font, px) else {
        return Vec2::new(0.0, font_size * 1.2);
    };
    let k = if font_size * s >= 0.5 { 1.0 / s } else { font_size.max(0.01) / a.pixel_size as f32 };
    let line_height = (a.line_height * k).ceil();
    let bytes = text.as_bytes();
    let do_wrap = wrap && max_width > 0.0;
    let mut line_start = 0usize;
    let mut i = 0usize;
    let mut last_space: Option<usize> = None;
    let mut x = 0.0f32;
    let mut x_before_space = 0.0f32;
    let mut x_at_space = 0.0f32;
    let mut kern_after_space = 0.0f32;
    let mut max_w = 0.0f32;
    let mut line_count = 1usize;
    let mut prev = 0u32;

    while i < bytes.len() {
        let at = i;
        let cp = if bytes[i] < 0x80 {
            let b = bytes[i] as u32;
            i += 1;
            b
        } else {
            next_cp(text, &mut i)
        };
        if cp == '\n' as u32 {
            max_w = max_w.max(x);
            line_count += 1;
            line_start = i;
            x = 0.0;
            prev = 0;
            last_space = None;
            continue;
        }
        let glyph_adv = a.glyph(cp).map_or(0.0, |g| g.advance * k) + letter_spacing;
        let mut kern = if prev != 0 { a.kerning(prev, cp) * k } else { 0.0 };
        let mut adv = glyph_adv + kern;
        if do_wrap && x + adv > max_width + 0.01 && at > line_start {
            if cp == ' ' as u32 {
                max_w = max_w.max(x);
                line_count += 1;
                line_start = i;
                x = 0.0;
                prev = 0;
                last_space = None;
                continue;
            }
            match last_space {
                Some(sp) if sp > line_start => {
                    max_w = max_w.max(x_before_space);
                    line_count += 1;
                    line_start = sp + 1;
                    x = (x - x_at_space - kern_after_space).max(0.0);
                    last_space = None;
                    kern_after_space = 0.0;
                    if at == line_start {
                        kern = 0.0;
                        adv = glyph_adv;
                    }
                }
                _ => {
                    max_w = max_w.max(x);
                    line_count += 1;
                    line_start = at;
                    x = 0.0;
                    kern = 0.0;
                    adv = glyph_adv;
                }
            }
        }
        if last_space.is_some_and(|sp| at == sp + 1) {
            kern_after_space = kern;
        }
        if cp == ' ' as u32 {
            last_space = Some(at);
            x_before_space = x;
            x_at_space = x + adv;
            kern_after_space = 0.0;
        }
        x += adv;
        prev = cp;
    }
    max_w = max_w.max(x);
    Vec2::new(max_w.ceil(), line_count as f32 * line_height)
}

// ------------------------------------------------------------------ painter

fn rounded_contour(r: &Rect, rx: &[f32; 4], ry: &[f32; 4], seg: i32, out: &mut Vec<Vec2>) {
    // Corners: top-left (180..270), top-right (270..360), bottom-right (0..90), bottom-left (90..180), y down.
    let cx = [r.x + rx[0], r.right() - rx[1], r.right() - rx[2], r.x + rx[3]];
    let cy = [r.y + ry[0], r.y + ry[1], r.bottom() - ry[2], r.bottom() - ry[3]];
    let arc = quarter_arc(seg);
    out.reserve(arc.len() * 4);
    for c in 0..4 {
        // (cos, sin) of the corner's start angle plus t, from those of t.
        for &(co, si) in arc {
            let (x, y) = match c {
                0 => (-co, -si),
                1 => (si, -co),
                2 => (co, si),
                _ => (-si, co),
            };
            out.push(Vec2::new(cx[c] + x * rx[c], cy[c] + y * ry[c]));
        }
    }
}

const MAX_SEGMENTS: i32 = 16;

fn segments_for(physical_radius: f32) -> i32 {
    ((physical_radius / 2.5).ceil() as i32).clamp(2, MAX_SEGMENTS)
}

/// (cos, sin) of `seg + 1` steps over 0..90 degrees, computed once per segment count (no trigonometry per corner).
fn quarter_arc(seg: i32) -> &'static [(f32, f32)] {
    static ARCS: OnceLock<Vec<Vec<(f32, f32)>>> = OnceLock::new();
    let arcs = ARCS.get_or_init(|| {
        (0..=MAX_SEGMENTS)
            .map(|n| {
                (0..=n.max(1))
                    .map(|i| match i {
                        0 => (1.0, 0.0),
                        _ if i == n.max(1) => (0.0, 1.0),
                        _ => {
                            let a = (90.0 * i as f32 / n as f32) * DEG2RAD;
                            (a.cos(), a.sin())
                        }
                    })
                    .collect()
            })
            .collect()
    });
    &arcs[seg.clamp(1, MAX_SEGMENTS) as usize]
}

fn push_vertex(dl: &mut DrawList, p: Vec2, u: f32, v: f32, c: Color) {
    dl.vertices.push(DrawVertex { x: p.x, y: p.y, u, v, r: c.r, g: c.g, b: c.b, a: c.a });
}

/// Outward miter vector at vertex `p1` of a positively wound (CCW in y-down screen space) polygon, clamped by
/// `max_k` so sharp corners do not shoot off.
fn miter_outward(p0: Vec2, p1: Vec2, p2: Vec2, max_k: f32) -> Vec2 {
    let mut d0 = Vec2::new(p1.x - p0.x, p1.y - p0.y);
    let mut d1 = Vec2::new(p2.x - p1.x, p2.y - p1.y);
    let l0 = (d0.x * d0.x + d0.y * d0.y).sqrt();
    let l1 = (d1.x * d1.x + d1.y * d1.y).sqrt();
    if l0 > 1e-6 {
        d0 = Vec2::new(d0.x / l0, d0.y / l0);
    }
    if l1 > 1e-6 {
        d1 = Vec2::new(d1.x / l1, d1.y / l1);
    }
    let (n0, n1) = (Vec2::new(d0.y, -d0.x), Vec2::new(d1.y, -d1.x));
    let nm = Vec2::new((n0.x + n1.x) * 0.5, (n0.y + n1.y) * 0.5);
    let d2 = nm.x * nm.x + nm.y * nm.y;
    if d2 > 1e-6 {
        let k = (1.0 / d2).min(max_k);
        Vec2::new(nm.x * k, nm.y * k)
    } else {
        n1
    }
}

/// Paints into a [`DrawList`] with a transform, clip rectangle and opacity. Also the vector API used by
/// generateVisualContent (paths, fill, stroke), like Unity's Painter2D.
pub struct Painter<'a> {
    dl: &'a mut DrawList,
    pub transform: Affine,
    pub opacity: f32,
    pub clip: Rect,
    /// Device pixels per painted unit (Panel::render_scale): text origins snap to this grid.
    pub pixel_ratio: f32,
    path: Vec<Vec2>,
    /// Points, closed.
    subpaths: Vec<(Vec<Vec2>, bool)>,
    /// Reused contour buffers of rounded rectangles and borders (no allocation per element).
    contour: Vec<Vec2>,
    contour2: Vec<Vec2>,
    /// Bounds (x0, y0, x1, y1) of what was painted since the element being painted started, clipping ignored.
    ink: [f32; 4],
    /// The panel's epoch of kept painted bounds (0: none are trusted).
    pub(crate) ink_epoch: u64,
}

const NO_INK: [f32; 4] = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];

fn ink_union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

impl<'a> Painter<'a> {
    pub fn new(dl: &'a mut DrawList) -> Self {
        Self {
            dl,
            transform: Affine::IDENTITY,
            opacity: 1.0,
            clip: Rect::new(-1e6, -1e6, 2e6, 2e6),
            pixel_ratio: 1.0,
            path: Vec::new(),
            subpaths: Vec::new(),
            contour: Vec::new(),
            contour2: Vec::new(),
            ink: NO_INK,
            ink_epoch: 0,
        }
    }

    /// Adds panel-space bounds `b` (plus the anti-aliasing fringe) to the painted bounds.
    fn add_ink(&mut self, b: Rect) {
        self.ink = ink_union(self.ink, [b.x - 1.0, b.y - 1.0, b.right() + 1.0, b.bottom() + 1.0]);
    }

    pub fn list(&mut self) -> &mut DrawList {
        self.dl
    }

    fn emit(&mut self, tex: Option<&Arc<Texture>>) {
        let same = self.dl.commands.last().is_some_and(|c| {
            let same_tex = match (&c.texture, tex) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            };
            same_tex && c.clip == self.clip
        });
        if !same {
            self.dl.commands.push(DrawCommand {
                texture: tex.cloned(),
                clip: self.clip,
                first_index: self.dl.indices.len() as u32,
                index_count: 0,
            });
        }
    }

    fn finish(&mut self) {
        let n = self.dl.indices.len() as u32;
        if let Some(c) = self.dl.commands.last_mut() {
            c.index_count = n - c.first_index;
        }
    }

    /// Half of a device pixel in painted units: how far anti-aliased edges reach to each side.
    fn half_pixel(&self) -> f32 {
        0.5 / self.pixel_ratio.max(0.01)
    }

    /// A filled convex polygon with anti-aliased edges ([`Painter::triangles`] leaves them hard, for meshes whose
    /// triangles share edges).
    pub fn convex_polygon(&mut self, pts: &[Vec2], c: Color) {
        let mut c = c;
        c.a *= self.opacity;
        let mut tp = std::mem::take(&mut self.contour);
        tp.clear();
        tp.extend(pts.iter().map(|&p| self.transform.apply(p)));
        self.fill_polygon_aa(&tp, c);
        self.contour = tp;
    }

    /// Painted-space convex polygon with a one pixel anti-aliased fringe (like ImGui).
    fn fill_polygon_aa(&mut self, input: &[Vec2], c: Color) {
        if input.len() < 3 || c.a <= 0.0 {
            return;
        }
        // Square corners of a partly rounded contour repeat their point: a zero-length edge has no normal, which
        // pushed the fringe a pixel out and folded the fan over itself (a light seam under translucent fills).
        let same = |a: Vec2, b: Vec2| (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3;
        let mut pts = std::mem::take(&mut self.contour2);
        pts.clear();
        for &p in input {
            if !pts.last().is_some_and(|&q| same(p, q)) {
                pts.push(p);
            }
        }
        while pts.len() > 1 && same(pts[0], pts[pts.len() - 1]) {
            pts.pop();
        }
        let n = pts.len();
        if n < 3 {
            self.contour2 = pts;
            return;
        }
        let area: f32 = pts.iter().zip(pts.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
        if area < 0.0 {
            pts.reverse();
        }
        self.emit(None);
        let base = self.dl.vertices.len() as u32;
        let clear = Color::rgba(c.r, c.g, c.b, 0.0);
        let h = self.half_pixel();
        for i in 0..n {
            let (p0, p1, p2) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            let mut d0 = Vec2::new(p1.x - p0.x, p1.y - p0.y);
            let mut d1 = Vec2::new(p2.x - p1.x, p2.y - p1.y);
            let l0 = (d0.x * d0.x + d0.y * d0.y).sqrt();
            let l1 = (d1.x * d1.x + d1.y * d1.y).sqrt();
            if l0 > 1e-6 {
                d0 = Vec2::new(d0.x / l0, d0.y / l0);
            }
            if l1 > 1e-6 {
                d1 = Vec2::new(d1.x / l1, d1.y / l1);
            }
            // Outward normal (counter-clockwise in y-down screen space means normals (dy, -dx)).
            let (n0, n1) = (Vec2::new(d0.y, -d0.x), Vec2::new(d1.y, -d1.x));
            let mut nm = Vec2::new((n0.x + n1.x) * 0.5, (n0.y + n1.y) * 0.5);
            let d2 = nm.x * nm.x + nm.y * nm.y;
            if d2 > 1e-6 {
                let k = (1.0 / d2).min(100.0);
                nm = Vec2::new(nm.x * k, nm.y * k);
            }
            push_vertex(self.dl, Vec2::new(p1.x - nm.x * h, p1.y - nm.y * h), 0.0, 0.0, c);
            push_vertex(self.dl, Vec2::new(p1.x + nm.x * h, p1.y + nm.y * h), 0.0, 0.0, clear);
        }
        let n32 = n as u32;
        for i in 2..n32 {
            self.dl.indices.extend_from_slice(&[base, base + (i - 1) * 2, base + i * 2]);
        }
        for i in 0..n32 {
            let j = (i + 1) % n32;
            let (ii, io, ji, jo) = (base + i * 2, base + i * 2 + 1, base + j * 2, base + j * 2 + 1);
            self.dl.indices.extend_from_slice(&[ii, io, jo, ii, jo, ji]);
        }
        self.finish();
        self.contour2 = pts;
    }

    fn phys_scale(&self) -> f32 {
        let t = &self.transform;
        (t.a * t.d - t.b * t.c).abs().sqrt()
    }

    /// Panel-space bounds of the local rectangle `r` under `xf`.
    fn bounds(xf: &Affine, r: Rect) -> Rect {
        let p = [
            xf.apply(Vec2::new(r.x, r.y)),
            xf.apply(Vec2::new(r.right(), r.y)),
            xf.apply(Vec2::new(r.x, r.bottom())),
            xf.apply(Vec2::new(r.right(), r.bottom())),
        ];
        let (mut x0, mut y0, mut x1, mut y1) = (p[0].x, p[0].y, p[0].x, p[0].y);
        for q in &p[1..] {
            x0 = x0.min(q.x);
            y0 = y0.min(q.y);
            x1 = x1.max(q.x);
            y1 = y1.max(q.y);
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Nothing of panel-space bounds `b` (plus the anti-aliasing fringe) is inside the clip rectangle.
    fn clipped_out(&self, b: Rect) -> bool {
        let c = &self.clip;
        c.w <= 0.0
            || c.h <= 0.0
            || b.right() < c.x - 1.0
            || b.bottom() < c.y - 1.0
            || b.x > c.right() + 1.0
            || b.y > c.bottom() + 1.0
    }

    /// The local rectangle `r` would be clipped away entirely. Counts it as painted either way (subtree culling
    /// needs the bounds regardless of the clip).
    fn culled(&mut self, r: Rect) -> bool {
        let b = Self::bounds(&self.transform, r);
        self.add_ink(b);
        self.clipped_out(b)
    }

    /// Two-stop gradient in local coordinates, using the same untextured batch as solid fills.
    pub(super) fn gradient_rect(&mut self, r: Rect, mut start: Color, mut end: Color, vertical: bool) {
        if r.w <= 0.0 || r.h <= 0.0 || self.culled(r) {
            return;
        }
        start.a *= self.opacity;
        end.a *= self.opacity;
        self.rect_quad(r, if vertical { [start, start, end, end] } else { [start, end, end, start] });
    }

    fn rect_quad(&mut self, r: Rect, colors: [Color; 4]) {
        self.emit(None);
        let base = self.dl.vertices.len() as u32;
        let corners = [
            Vec2::new(r.x, r.y),
            Vec2::new(r.right(), r.y),
            Vec2::new(r.right(), r.bottom()),
            Vec2::new(r.x, r.bottom()),
        ];
        for (p, c) in corners.into_iter().zip(colors) {
            push_vertex(self.dl, self.transform.apply(p), 0.0, 0.0, c);
        }
        self.dl.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        self.finish();
    }

    /// A rectangle, rounded when `radii` (top-left, top-right, bottom-right, bottom-left) are given.
    pub fn fill_rect(&mut self, r: Rect, c: Color, radii: Option<&[f32; 4]>) {
        let mut c = c;
        c.a *= self.opacity;
        if c.a <= 0.0 || r.w <= 0.0 || r.h <= 0.0 || self.culled(r) {
            return;
        }
        let round = radii.is_some_and(|rd| rd.iter().any(|&x| x > 0.0));
        // A square box along the pixel grid stays a hard quad; rounded or rotated ones are anti-aliased.
        if !round && self.transform.b == 0.0 && self.transform.c == 0.0 {
            self.rect_quad(r, [c; 4]);
            return;
        }
        let radii = radii.copied().unwrap_or_default();
        let lim = r.w.min(r.h) * 0.5;
        let rr = radii.map(|x| x.clamp(0.0, lim));
        let seg = segments_for(rr.iter().copied().fold(0.0, f32::max) * self.phys_scale());
        let mut pts = std::mem::take(&mut self.contour);
        pts.clear();
        rounded_contour(&r, &rr, &rr, seg, &mut pts);
        for p in &mut pts {
            *p = self.transform.apply(*p);
        }
        self.fill_polygon_aa(&pts, c);
        self.contour = pts;
    }

    /// A soft drop shadow of the rounded rectangle `r`: `shadow` is offset x, offset y, blur and spread.
    /// Emits a solid core + 2-ring Gaussian-like fade strip (1 draw call, ~20x fewer vertices than 12 stacked AA
    /// `fill_rect` passes) with matched `4 * (seg + 1)` contours across all rings.
    pub fn shadow(&mut self, r: Rect, radii: &[f32; 4], shadow: [f32; 4], c: Color) {
        let [dx, dy, blur, spread] = shadow;
        let blur = blur.max(0.0);
        let base = Rect::new(r.x + dx - spread, r.y + dy - spread, r.w + spread * 2.0, r.h + spread * 2.0);
        if base.w <= 0.0 || base.h <= 0.0 {
            return;
        }
        if blur <= 0.5 {
            let rad = radii.map(|x| (x + spread).max(0.0));
            self.fill_rect(base, c, Some(&rad));
            return;
        }
        let mut core_c = c;
        core_c.a *= self.opacity;
        if core_c.a <= 0.0 {
            return;
        }
        let outer_rect = Rect::new(base.x - blur, base.y - blur, base.w + blur * 2.0, base.h + blur * 2.0);
        if self.culled(outer_rect) {
            return;
        }
        let inset = (blur * 0.25).min(base.w * 0.45).min(base.h * 0.45);
        let mid_pad = blur * 0.45;
        let inner_rect =
            Rect::new(base.x + inset, base.y + inset, (base.w - inset * 2.0).max(0.0), (base.h - inset * 2.0).max(0.0));
        let mid_rect = Rect::new(base.x - mid_pad, base.y - mid_pad, base.w + mid_pad * 2.0, base.h + mid_pad * 2.0);

        let clamp_rad = |rect: Rect, delta: f32| {
            let lim = rect.w.min(rect.h) * 0.5;
            radii.map(|x| (x + spread + delta).clamp(0.0, lim))
        };
        let inner_rad = clamp_rad(inner_rect, -inset);
        let mid_rad = clamp_rad(mid_rect, mid_pad);
        let outer_rad = clamp_rad(outer_rect, blur);
        let max_r = outer_rad.iter().copied().fold(0.0, f32::max);
        let seg = segments_for(max_r * self.phys_scale()).clamp(2, 6);

        let sample_ring = |rect: Rect, rad: [f32; 4], out: &mut Vec<Vec2>| {
            out.clear();
            let corners = [
                (rect.x + rad[0], rect.y + rad[0], std::f32::consts::PI, 1.5 * std::f32::consts::PI, rad[0]),
                (
                    rect.right() - rad[1],
                    rect.y + rad[1],
                    1.5 * std::f32::consts::PI,
                    2.0 * std::f32::consts::PI,
                    rad[1],
                ),
                (rect.right() - rad[2], rect.bottom() - rad[2], 0.0, 0.5 * std::f32::consts::PI, rad[2]),
                (rect.x + rad[3], rect.bottom() - rad[3], 0.5 * std::f32::consts::PI, std::f32::consts::PI, rad[3]),
            ];
            for (cx, cy, a0, a1, rr) in corners {
                for s in 0..=seg {
                    let a = a0 + (a1 - a0) * (s as f32 / seg as f32);
                    out.push(Vec2::new(cx + a.cos() * rr, cy + a.sin() * rr));
                }
            }
        };

        let mut inner = std::mem::take(&mut self.contour);
        let mut mid = std::mem::take(&mut self.contour2);
        let mut outer = Vec::with_capacity((4 * (seg + 1)) as usize);
        sample_ring(inner_rect, inner_rad, &mut inner);
        sample_ring(mid_rect, mid_rad, &mut mid);
        sample_ring(outer_rect, outer_rad, &mut outer);
        let n = inner.len();
        if n >= 3 {
            self.emit(None);
            let base_v = self.dl.vertices.len() as u32;
            let c_inner = Color::rgba(core_c.r, core_c.g, core_c.b, core_c.a * 0.85);
            let c_mid = Color::rgba(core_c.r, core_c.g, core_c.b, core_c.a * 0.30);
            let c_outer = Color::rgba(core_c.r, core_c.g, core_c.b, 0.0);
            for i in 0..n {
                push_vertex(self.dl, self.transform.apply(inner[i]), 0.0, 0.0, c_inner);
                push_vertex(self.dl, self.transform.apply(mid[i]), 0.0, 0.0, c_mid);
                push_vertex(self.dl, self.transform.apply(outer[i]), 0.0, 0.0, c_outer);
            }
            let n32 = n as u32;
            // Core polygon fan.
            for i in 2..n32 {
                self.dl.indices.extend_from_slice(&[base_v, base_v + (i - 1) * 3, base_v + i * 3]);
            }
            // Inner -> mid -> outer fade strips.
            for i in 0..n32 {
                let j = (i + 1) % n32;
                let (i0, i1, i2) = (base_v + i * 3, base_v + i * 3 + 1, base_v + i * 3 + 2);
                let (j0, j1, j2) = (base_v + j * 3, base_v + j * 3 + 1, base_v + j * 3 + 2);
                self.dl.indices.extend_from_slice(&[i0, i1, j1, i0, j1, j0, i1, i2, j2, i1, j2, j1]);
            }
            self.finish();
        }
        self.contour = inner;
        self.contour2 = mid;
    }

    /// Borders with per-side widths (left, top, right, bottom) and colours, following the corner radii.
    pub fn border(&mut self, r: Rect, w: &[f32; 4], colors: &[Color; 4], radii: Option<&[f32; 4]>) {
        if w.iter().all(|&x| x <= 0.0) || self.culled(r) {
            return;
        }
        let col = colors.map(|c| Color::rgba(c.r, c.g, c.b, c.a * self.opacity));
        let lim = r.w.min(r.h) * 0.5;
        let ro = radii.map_or([0.0; 4], |rd| rd.map(|x| x.clamp(0.0, lim)));
        // Inner radii per corner: (x from the vertical side, y from the horizontal side).
        let side_x = [0, 2, 2, 0];
        let side_y = [1, 1, 3, 3];
        let mut irx = [0.0; 4];
        let mut iry = [0.0; 4];
        for c in 0..4 {
            irx[c] = (ro[c] - w[side_x[c]]).max(0.0);
            iry[c] = (ro[c] - w[side_y[c]]).max(0.0);
        }
        let seg = segments_for(ro.iter().copied().fold(1.0, f32::max) * self.phys_scale());
        let mut outer = std::mem::take(&mut self.contour);
        let mut inner = std::mem::take(&mut self.contour2);
        outer.clear();
        inner.clear();
        rounded_contour(&r, &ro, &ro, seg, &mut outer);
        let inr = Rect::new(r.x + w[0], r.y + w[1], (r.w - w[0] - w[2]).max(0.0), (r.h - w[1] - w[3]).max(0.0));
        rounded_contour(&inr, &irx, &iry, seg, &mut inner);
        // Side of each contour sample: first half of a corner belongs to the previous side.
        let before = [0, 1, 2, 3];
        let after = [1, 2, 3, 0];
        let segs = seg as usize;
        let side = |k: usize| {
            let (c, i) = (k / (segs + 1), k % (segs + 1));
            if i * 2 < segs { before[c] } else { after[c] }
        };
        let t = self.transform;
        if ro.iter().any(|&x| x > 0.0) || t.b != 0.0 || t.c != 0.0 {
            // Anti-aliased: contours transparent outside the outer edge and inside the inner one, around the solid
            // part (two contours, or one where no side is wider than a pixel and they would coincide).
            outer.clear();
            let h = self.half_pixel() / self.phys_scale().max(1e-3);
            // Solid edges of a side thinner than a pixel meet in its middle, and the side fades instead.
            let hs = w.map(|w| h.min(w.max(0.0) * 0.5));
            let cover = w.map(|w| (w / (2.0 * h)).clamp(0.0, 1.0));
            // `base` moved in by `d` per side (left, top, right, bottom); square corners stay square.
            let mut ring = |base: Rect, rx: [f32; 4], ry: [f32; 4], d: [f32; 4]| {
                let moved = Rect::new(
                    base.x + d[0],
                    base.y + d[1],
                    (base.w - d[0] - d[2]).max(0.0),
                    (base.h - d[1] - d[3]).max(0.0),
                );
                let radius = |r: f32, d: f32| if r > 0.0 { (r - d).max(0.0) } else { 0.0 };
                let rx = std::array::from_fn(|c| radius(rx[c], d[side_x[c]]));
                let ry = std::array::from_fn(|c| radius(ry[c], d[side_y[c]]));
                rounded_contour(&moved, &rx, &ry, seg, &mut outer);
            };
            ring(r, ro, ro, [-h; 4]);
            ring(r, ro, ro, hs);
            let thin = w.iter().all(|&w| w <= 2.0 * h + 1e-4);
            if !thin {
                ring(inr, irx, iry, hs.map(|d| -d));
            }
            ring(inr, irx, iry, [h; 4]);
            let rings = if thin { 3 } else { 4 };
            let n = outer.len() / rings;
            self.emit(None);
            let base = self.dl.vertices.len() as u32;
            for k in 0..n {
                let s = side(k);
                let mut solid = col[s];
                solid.a *= cover[s];
                let clear = Color::rgba(solid.r, solid.g, solid.b, 0.0);
                for ring in 0..rings {
                    let vc = if ring == 0 || ring == rings - 1 { clear } else { solid };
                    push_vertex(self.dl, t.apply(outer[ring * n + k]), 0.0, 0.0, vc);
                }
            }
            let (n32, rings) = (n as u32, rings as u32);
            for k in 0..n32 {
                let j = (k + 1) % n32;
                for ring in 0..rings - 1 {
                    let (ka, kb) = (base + k * rings + ring, base + k * rings + ring + 1);
                    let (ja, jb) = (base + j * rings + ring, base + j * rings + ring + 1);
                    self.dl.indices.extend_from_slice(&[ka, kb, jb, ka, jb, ja]);
                }
            }
            self.finish();
            self.contour = outer;
            self.contour2 = inner;
            return;
        }
        self.emit(None);
        let base = self.dl.vertices.len() as u32;
        let n = outer.len();
        for k in 0..n {
            let vc = col[side(k)];
            let (pi, po) = (self.transform.apply(inner[k]), self.transform.apply(outer[k]));
            push_vertex(self.dl, pi, 0.0, 0.0, vc);
            push_vertex(self.dl, po, 0.0, 0.0, vc);
        }
        let n32 = n as u32;
        for k in 0..n32 {
            let j = (k + 1) % n32;
            let (ki, ko, ji, jo) = (base + k * 2, base + k * 2 + 1, base + j * 2, base + j * 2 + 1);
            self.dl.indices.extend_from_slice(&[ki, ko, jo, ki, jo, ji]);
        }
        self.finish();
        self.contour = outer;
        self.contour2 = inner;
    }

    /// A textured quad (`tex` None: solid colour) with the uv rectangle `uv`. Axis-aligned quads stay crisp on
    /// the pixel grid; rotated or sheared quads get a one-pixel anti-aliased fringe.
    pub fn image(&mut self, r: Rect, tex: Option<&Arc<Texture>>, uv: Rect, tint: Color) {
        let mut tint = tint;
        tint.a *= self.opacity;
        if tint.a <= 0.0 || r.w <= 0.0 || r.h <= 0.0 || self.culled(r) {
            return;
        }
        let t = self.transform;
        if t.b == 0.0 && t.c == 0.0 {
            self.emit(tex);
            let base = self.dl.vertices.len() as u32;
            push_vertex(self.dl, t.apply(Vec2::new(r.x, r.y)), uv.x, uv.y, tint);
            push_vertex(self.dl, t.apply(Vec2::new(r.right(), r.y)), uv.x + uv.w, uv.y, tint);
            push_vertex(self.dl, t.apply(Vec2::new(r.right(), r.bottom())), uv.x + uv.w, uv.y + uv.h, tint);
            push_vertex(self.dl, t.apply(Vec2::new(r.x, r.bottom())), uv.x, uv.y + uv.h, tint);
            self.dl.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            self.finish();
            return;
        }
        let mut pts = [
            t.apply(Vec2::new(r.x, r.y)),
            t.apply(Vec2::new(r.right(), r.y)),
            t.apply(Vec2::new(r.right(), r.bottom())),
            t.apply(Vec2::new(r.x, r.bottom())),
        ];
        let mut uvs = [
            Vec2::new(uv.x, uv.y),
            Vec2::new(uv.x + uv.w, uv.y),
            Vec2::new(uv.x + uv.w, uv.y + uv.h),
            Vec2::new(uv.x, uv.y + uv.h),
        ];
        let area: f32 = (0..4).map(|i| pts[i].x * pts[(i + 1) % 4].y - pts[(i + 1) % 4].x * pts[i].y).sum();
        if area.abs() < 1e-6 {
            return;
        }
        if area < 0.0 {
            pts.reverse();
            uvs.reverse();
        }
        let mut min_edge = f32::MAX;
        for i in 0..4 {
            let d = Vec2::new(pts[(i + 1) % 4].x - pts[i].x, pts[(i + 1) % 4].y - pts[i].y);
            min_edge = min_edge.min((d.x * d.x + d.y * d.y).sqrt());
        }
        let h = self.half_pixel();
        let h_in = h.min(min_edge * 0.45);
        let inv = t.inverse();
        let clear = Color::rgba(tint.r, tint.g, tint.b, 0.0);
        self.emit(tex);
        let base = self.dl.vertices.len() as u32;
        for i in 0..4 {
            let (p0, p1, p2) = (pts[(i + 3) % 4], pts[i], pts[(i + 1) % 4]);
            let nm = miter_outward(p0, p1, p2, 4.0);
            let inner = Vec2::new(p1.x - nm.x * h_in, p1.y - nm.y * h_in);
            let outer = Vec2::new(p1.x + nm.x * h, p1.y + nm.y * h);
            let lp = inv.apply(inner);
            let iu = uv.x + ((lp.x - r.x) / r.w).clamp(0.0, 1.0) * uv.w;
            let iv = uv.y + ((lp.y - r.y) / r.h).clamp(0.0, 1.0) * uv.h;
            push_vertex(self.dl, inner, iu, iv, tint);
            push_vertex(self.dl, outer, uvs[i].x, uvs[i].y, clear);
        }
        self.dl.indices.extend_from_slice(&[base, base + 2, base + 4, base, base + 4, base + 6]);
        for i in 0..4u32 {
            let j = (i + 1) % 4;
            let (ii, io, ji, jo) = (base + i * 2, base + i * 2 + 1, base + j * 2, base + j * 2 + 1);
            self.dl.indices.extend_from_slice(&[ii, io, jo, ii, jo, ji]);
        }
        self.finish();
    }

    pub fn text(&mut self, t: &TextLayout, origin: Vec2, c: Color) {
        let mut c = c;
        c.a *= self.opacity;
        let Some(atlas) = &t.atlas else { return };
        if t.glyphs.is_empty() || c.a <= 0.0 {
            return;
        }
        // Keep text crisp: snap the origin to whole physical pixels when the transform has no rotation.
        let mut xf = self.transform;
        if xf.b == 0.0 && xf.c == 0.0 {
            let o = xf.apply(origin);
            let pr = self.pixel_ratio.max(0.01);
            xf.tx += (o.x * pr).round() / pr - o.x;
            xf.ty += (o.y * pr).round() / pr - o.y;
        }
        // Bounds of the glyph quads: nothing to do when clipped away, per-glyph culling when partly visible.
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for g in &t.glyphs {
            x0 = x0.min(g.x0);
            y0 = y0.min(g.y0);
            x1 = x1.max(g.x1);
            y1 = y1.max(g.y1);
        }
        let b = Self::bounds(&xf, Rect::new(origin.x + x0, origin.y + y0, x1 - x0, y1 - y0));
        self.add_ink(b);
        if self.clipped_out(b) {
            return;
        }
        let c_ = &self.clip;
        let partial = b.x < c_.x || b.y < c_.y || b.right() > c_.right() || b.bottom() > c_.bottom();
        let tex = atlas.current_texture();
        self.emit(Some(&tex));
        for g in &t.glyphs {
            if partial
                && self.clipped_out(Self::bounds(
                    &xf,
                    Rect::new(origin.x + g.x0, origin.y + g.y0, g.x1 - g.x0, g.y1 - g.y0),
                ))
            {
                continue;
            }
            let base = self.dl.vertices.len() as u32;
            push_vertex(self.dl, xf.apply(Vec2::new(origin.x + g.x0, origin.y + g.y0)), g.u0, g.v0, c);
            push_vertex(self.dl, xf.apply(Vec2::new(origin.x + g.x1, origin.y + g.y0)), g.u1, g.v0, c);
            push_vertex(self.dl, xf.apply(Vec2::new(origin.x + g.x1, origin.y + g.y1)), g.u1, g.v1, c);
            push_vertex(self.dl, xf.apply(Vec2::new(origin.x + g.x0, origin.y + g.y1)), g.u0, g.v1, c);
            self.dl.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        self.finish();
    }

    pub fn triangles(&mut self, pts: &[Vec2], idx: &[u32], c: Color) {
        let mut c = c;
        c.a *= self.opacity;
        if pts.is_empty() || c.a <= 0.0 {
            return;
        }
        self.emit(None);
        let base = self.dl.vertices.len() as u32;
        for &p in pts {
            let tp = self.transform.apply(p);
            push_vertex(self.dl, tp, 0.0, 0.0, c);
        }
        self.dl.indices.extend(idx.iter().map(|i| base + i));
        self.finish();
    }

    // -------------------------------------------------------------- paths

    pub fn begin_path(&mut self) {
        self.path.clear();
        self.subpaths.clear();
    }
    pub fn move_to(&mut self, p: Vec2) {
        if self.path.len() > 1 {
            self.subpaths.push((std::mem::take(&mut self.path), false));
        }
        self.path.clear();
        self.path.push(p);
    }
    pub fn line_to(&mut self, p: Vec2) {
        self.path.push(p);
    }
    pub fn arc_to(&mut self, center: Vec2, radius: f32, start_deg: f32, end_deg: f32) {
        let n = (((end_deg - start_deg).abs() / 10.0) as i32 + 2).clamp(2, 64);
        for i in 0..=n {
            let a = (start_deg + (end_deg - start_deg) * i as f32 / n as f32) * DEG2RAD;
            self.line_to(Vec2::new(center.x + a.cos() * radius, center.y + a.sin() * radius));
        }
    }
    pub fn bezier_to(&mut self, c1: Vec2, c2: Vec2, p: Vec2) {
        let p0 = self.path.last().copied().unwrap_or(c1);
        for i in 1..=16 {
            let t = i as f32 / 16.0;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.line_to(Vec2::new(a * p0.x + b * c1.x + c * c2.x + d * p.x, a * p0.y + b * c1.y + c * c2.y + d * p.y));
        }
    }
    pub fn close_path(&mut self) {
        if self.path.len() > 1 {
            self.subpaths.push((std::mem::take(&mut self.path), true));
        }
        self.path.clear();
    }

    /// Fills the path with anti-aliased edges (convex polygons use a fan; non-convex polygons are ear-clipped
    /// and fringed along their boundary).
    pub fn fill(&mut self, c: Color) {
        if self.path.len() > 2 {
            self.subpaths.push((std::mem::take(&mut self.path), true));
        }
        let mut c = c;
        c.a *= self.opacity;
        if c.a <= 0.0 {
            self.subpaths.clear();
            return;
        }
        let subpaths = std::mem::take(&mut self.subpaths);
        let same = |a: Vec2, b: Vec2| (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3;
        for (pts, _) in &subpaths {
            if pts.len() < 3 {
                continue;
            }
            let mut tp: Vec<Vec2> = Vec::with_capacity(pts.len());
            for &p in pts {
                let q = self.transform.apply(p);
                if !tp.last().is_some_and(|&prev| same(q, prev)) {
                    tp.push(q);
                }
            }
            while tp.len() > 1 && same(tp[0], tp[tp.len() - 1]) {
                tp.pop();
            }
            let n = tp.len();
            if n < 3 {
                continue;
            }
            let area: f32 = tp.iter().zip(tp.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum();
            if area.abs() < 1e-6 {
                continue;
            }
            if area < 0.0 {
                tp.reverse();
            }
            let mut convex = true;
            let mut sign = 0;
            for i in 0..n {
                if !convex {
                    break;
                }
                let (a, b, cc) = (tp[i], tp[(i + 1) % n], tp[(i + 2) % n]);
                let cr = (b.x - a.x) * (cc.y - b.y) - (b.y - a.y) * (cc.x - b.x);
                let s = if cr > 1e-5 {
                    1
                } else if cr < -1e-5 {
                    -1
                } else {
                    0
                };
                if s != 0 && sign != 0 && s != sign {
                    convex = false;
                }
                if s != 0 {
                    sign = s;
                }
            }
            if convex {
                self.fill_polygon_aa(&tp, c);
                continue;
            }
            let mut idx: Vec<u32> = Vec::new();
            let mut poly: Vec<u32> = (0..n as u32).collect();
            let cross = |a: u32, b: u32, d: u32| {
                let (a, b, d) = (tp[a as usize], tp[b as usize], tp[d as usize]);
                (b.x - a.x) * (d.y - a.y) - (b.y - a.y) * (d.x - a.x)
            };
            let mut guard = 0;
            while poly.len() > 3 && guard < 10000 {
                guard += 1;
                let mut cut = false;
                for i in 0..poly.len() {
                    let pl = poly.len();
                    let (a, b, d) = (poly[(i + pl - 1) % pl], poly[i], poly[(i + 1) % pl]);
                    if cross(a, b, d) <= 0.0 {
                        continue;
                    }
                    let inside = poly.iter().any(|&q| {
                        q != a
                            && q != b
                            && q != d
                            && cross(a, b, q) > 0.0
                            && cross(b, d, q) > 0.0
                            && cross(d, a, q) > 0.0
                    });
                    if inside {
                        continue;
                    }
                    idx.extend_from_slice(&[a, b, d]);
                    poly.remove(i);
                    cut = true;
                    break;
                }
                if !cut {
                    break;
                }
            }
            if poly.len() == 3 {
                idx.extend_from_slice(&[poly[0], poly[1], poly[2]]);
            }
            if idx.is_empty() {
                continue;
            }
            let h = self.half_pixel();
            let normals: Vec<Vec2> =
                (0..n).map(|i| miter_outward(tp[(i + n - 1) % n], tp[i], tp[(i + 1) % n], 4.0)).collect();
            // Inset by half a pixel when every ear-clipped triangle keeps its winding (matches convex AA);
            // otherwise keep the exact interior and feather outward so thin spikes never invert.
            let inset_ok = idx.as_chunks::<3>().0.iter().all(|tri| {
                let p = |k: u32| {
                    let i = k as usize;
                    Vec2::new(tp[i].x - normals[i].x * h, tp[i].y - normals[i].y * h)
                };
                let (a, b, d) = (p(tri[0]), p(tri[1]), p(tri[2]));
                (b.x - a.x) * (d.y - a.y) - (b.y - a.y) * (d.x - a.x) > 0.0
            });
            let h_in = if inset_ok { h } else { 0.0 };
            let clear = Color::rgba(c.r, c.g, c.b, 0.0);
            self.emit(None);
            let base = self.dl.vertices.len() as u32;
            for i in 0..n {
                let (p, nm) = (tp[i], normals[i]);
                push_vertex(self.dl, Vec2::new(p.x - nm.x * h_in, p.y - nm.y * h_in), 0.0, 0.0, c);
                push_vertex(self.dl, Vec2::new(p.x + nm.x * h, p.y + nm.y * h), 0.0, 0.0, clear);
            }
            self.dl.indices.extend(idx.iter().map(|&i| base + i * 2));
            let n32 = n as u32;
            for i in 0..n32 {
                let j = (i + 1) % n32;
                let (ii, io, ji, jo) = (base + i * 2, base + i * 2 + 1, base + j * 2, base + j * 2 + 1);
                self.dl.indices.extend_from_slice(&[ii, io, jo, ii, jo, ji]);
            }
            self.finish();
        }
    }

    pub fn stroke(&mut self, c: Color, width: f32) {
        if self.path.len() > 1 {
            self.subpaths.push((std::mem::take(&mut self.path), false));
        }
        let mut c = c;
        c.a *= self.opacity;
        let hw = (width * self.phys_scale()).max(1.0) * 0.5;
        let subpaths = std::mem::take(&mut self.subpaths);
        for (pts, closed) in &subpaths {
            let mut tp: Vec<Vec2> = pts.iter().map(|&p| self.transform.apply(p)).collect();
            let same = |a: Vec2, b: Vec2| (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3;
            tp.dedup_by(|a, b| same(*a, *b));
            if *closed && tp.len() > 1 && same(tp[0], tp[tp.len() - 1]) {
                tp.pop();
            }
            let n = tp.len();
            if n < 2 {
                continue;
            }
            // Horizontal and vertical lines stay hard (crisp grid lines); anything slanted is anti-aliased.
            let along_grid = |a: Vec2, b: Vec2| (a.x - b.x).abs() < 1e-3 || (a.y - b.y).abs() < 1e-3;
            let hard = tp.windows(2).all(|s| along_grid(s[0], s[1])) && (!*closed || along_grid(tp[n - 1], tp[0]));
            if !hard {
                self.stroke_aa(&tp, *closed, c, hw);
                continue;
            }
            self.emit(None);
            let base = self.dl.vertices.len() as u32;
            for i in 0..n {
                let prev = if i > 0 {
                    tp[i - 1]
                } else if *closed {
                    tp[n - 1]
                } else {
                    tp[i]
                };
                let next = if i + 1 < n {
                    tp[i + 1]
                } else if *closed {
                    tp[0]
                } else {
                    tp[i]
                };
                let mut d = Vec2::new(next.x - prev.x, next.y - prev.y);
                let l = (d.x * d.x + d.y * d.y).sqrt();
                d = if l < 1e-6 { Vec2::new(1.0, 0.0) } else { Vec2::new(d.x / l, d.y / l) };
                let nrm = Vec2::new(-d.y * hw, d.x * hw);
                push_vertex(self.dl, Vec2::new(tp[i].x + nrm.x, tp[i].y + nrm.y), 0.0, 0.0, c);
                push_vertex(self.dl, Vec2::new(tp[i].x - nrm.x, tp[i].y - nrm.y), 0.0, 0.0, c);
            }
            let segs = if *closed { n } else { n - 1 } as u32;
            for i in 0..segs {
                let j = (i + 1) % n as u32;
                let (a, b, cc, d) = (base + i * 2, base + i * 2 + 1, base + j * 2, base + j * 2 + 1);
                self.dl.indices.extend_from_slice(&[a, b, d, a, d, cc]);
            }
            self.finish();
        }
    }

    /// A painted-space polyline of half width `hw` with anti-aliased sides and mitred joints.
    fn stroke_aa(&mut self, tp: &[Vec2], closed: bool, c: Color, hw: f32) {
        let n = tp.len();
        let h = self.half_pixel();
        let (core, outer) = ((hw - h).max(0.0), hw + h);
        let clear = Color::rgba(c.r, c.g, c.b, 0.0);
        // Unit normal of the segment from `a` to `b` (distinct points).
        let normal = |a: Vec2, b: Vec2| {
            let d = Vec2::new(b.x - a.x, b.y - a.y);
            let l = (d.x * d.x + d.y * d.y).sqrt().max(1e-6);
            Vec2::new(-d.y / l, d.x / l)
        };
        self.emit(None);
        let base = self.dl.vertices.len() as u32;
        for i in 0..n {
            let into = (i > 0 || closed).then(|| normal(tp[(i + n - 1) % n], tp[i]));
            let out = (i + 1 < n || closed).then(|| normal(tp[i], tp[(i + 1) % n]));
            let (n0, n1) = (into.or(out).unwrap_or_default(), out.or(into).unwrap_or_default());
            let mut m = Vec2::new((n0.x + n1.x) * 0.5, (n0.y + n1.y) * 0.5);
            let d2 = m.x * m.x + m.y * m.y;
            if d2 < 1e-4 {
                m = n1; // the line turns back on itself
            } else {
                let k = (1.0 / d2).min(4.0); // mitre limit
                m = Vec2::new(m.x * k, m.y * k);
            }
            for (d, vc) in [(outer, clear), (core, c), (-core, c), (-outer, clear)] {
                push_vertex(self.dl, Vec2::new(tp[i].x + m.x * d, tp[i].y + m.y * d), 0.0, 0.0, vc);
            }
        }
        let segs = if closed { n } else { n - 1 } as u32;
        for i in 0..segs {
            let j = (i + 1) % n as u32;
            for ring in 0..3 {
                let (a, b) = (base + i * 4 + ring, base + i * 4 + ring + 1);
                let (cc, d) = (base + j * 4 + ring, base + j * 4 + ring + 1);
                self.dl.indices.extend_from_slice(&[a, b, d, a, d, cc]);
            }
        }
        self.finish();
    }
}

// ------------------------------------------------------------------ element painting

/// Paints `e` and its subtree: background, background image, border, content, generateVisualContent, children
/// (C++ `VisualElement::Paint`).
pub(crate) fn paint_element(e: Element, p: &mut Painter) {
    let node = node_of(e);
    paint_node(e, &node, p);
}

/// [`paint_element`] with the node looked up. Keeps the subtree's painted bounds on the node (children whose kept
/// bounds miss the clip are skipped whole) and returns whether they can be trusted next time.
fn paint_node(e: Element, node: &Node, p: &mut Painter) -> bool {
    let (s, layout, world, gvc, live, count, panel) = {
        let d = node.d.borrow();
        (d.style.clone(), d.layout, d.world, d.gvc.clone(), d.live_content, d.children.len(), d.panel.upgrade())
    };
    if s.display_none || layout.w < 0.0 {
        return true; // paints nothing; showing it again restyles it
    }
    let saved_xf = p.transform;
    let saved_op = p.opacity;
    let saved_clip = p.clip;
    let saved_ink = std::mem::replace(&mut p.ink, NO_INK);
    let scale = panel.as_ref().map_or(1.0, |p| p.scale.get());
    p.transform = Affine::scale(scale, scale) * world;
    p.opacity *= s.opacity;
    // Live content changes by itself; bounds painted at no opacity are not the subtree's.
    let mut valid = !live && p.opacity > 0.001;
    let r = Rect::new(0.0, 0.0, layout.w, layout.h);
    // The box counts even when nothing is painted in it yet (content that appears there later without saying so).
    let own_box = Painter::bounds(&p.transform, r);
    p.add_ink(own_box);
    let first_vertex = p.dl.vertices.len();
    if !s.hidden && p.opacity > 0.001 {
        let radii: [f32; 4] = std::array::from_fn(|i| s.radius[i].resolve(r.w.min(r.h)));
        if s.shadow_color.a > 0.0 {
            p.shadow(r, &radii, s.shadow, s.shadow_color);
        }
        p.fill_rect(r, s.background, Some(&radii));
        if !s.background_image.is_empty()
            && let Some(tex) = panel.as_ref().and_then(|pn| pn.load_texture(&s.background_image))
        {
            let tw = tex.width.max(1) as f32;
            let th = tex.height.max(1) as f32;
            if s.slice.iter().any(|&x| x > 0.0) {
                // 9-slice: corners keep their pixel size, edges and centre stretch.
                let xs = [0.0, s.slice[0], r.w - s.slice[2], r.w];
                let ys = [0.0, s.slice[1], r.h - s.slice[3], r.h];
                let us = [0.0, s.slice[0] / tw, 1.0 - s.slice[2] / tw, 1.0];
                let vs = [0.0, s.slice[1] / th, 1.0 - s.slice[3] / th, 1.0];
                for yi in 0..3 {
                    for xi in 0..3 {
                        p.image(
                            Rect::new(xs[xi], ys[yi], xs[xi + 1] - xs[xi], ys[yi + 1] - ys[yi]),
                            Some(&tex),
                            Rect::new(us[xi], vs[yi], us[xi + 1] - us[xi], vs[yi + 1] - vs[yi]),
                            s.image_tint,
                        );
                    }
                }
            } else {
                let mut dst = r;
                let mut uv = Rect::new(0.0, 0.0, 1.0, 1.0);
                let ar = tw / th;
                let rr = r.w / r.h.max(1e-3);
                if s.scale_mode == 2 {
                    // scale-to-fit
                    if ar > rr {
                        let h = r.w / ar;
                        dst = Rect::new(0.0, (r.h - h) * 0.5, r.w, h);
                    } else {
                        let w = r.h * ar;
                        dst = Rect::new((r.w - w) * 0.5, 0.0, w, r.h);
                    }
                } else if s.scale_mode == 1 {
                    // scale-and-crop
                    if ar > rr {
                        let u = rr / ar;
                        uv = Rect::new((1.0 - u) * 0.5, 0.0, u, 1.0);
                    } else {
                        let v = ar / rr;
                        uv = Rect::new(0.0, (1.0 - v) * 0.5, 1.0, v);
                    }
                }
                p.image(dst, Some(&tex), uv, s.image_tint);
            }
        }
        p.border(r, &s.border_width, &s.border_color, Some(&radii));
        node.kind.paint_content(e, p);
        if let Some(f) = gvc {
            f(p, r);
            if live && let Some(pn) = &panel {
                pn.note_live_content();
            }
        }
    }
    // What the element painted itself, vector paths included (they are not tested against the clip).
    for v in &p.dl.vertices[first_vertex..] {
        p.ink = ink_union(p.ink, [v.x, v.y, v.x, v.y]);
    }
    let own_ink = std::mem::replace(&mut p.ink, NO_INK);
    if s.overflow_hidden {
        p.clip = p.clip.intersect(&own_box);
    }
    // Everything below is clipped away when the clip is empty.
    if p.clip.w > 0.0 && p.clip.h > 0.0 {
        let epoch = p.ink_epoch;
        for i in 0..count {
            let c = node.d.borrow().children.get(i).copied();
            let Some(c) = c else { continue };
            let cn = node_of(c);
            // A child whose kept bounds (moved with it) miss the clip is skipped with everything under it.
            let kept = {
                let d = cn.d.borrow();
                let t = Affine::scale(scale, scale) * d.world;
                (epoch != 0 && d.ink_epoch == epoch && d.ink_lin == [t.a, t.b, t.c, t.d])
                    .then(|| [d.ink[0] + t.tx, d.ink[1] + t.ty, d.ink[2] + t.tx, d.ink[3] + t.ty])
            };
            if let Some(k) = kept
                && (k[0] > k[2] || p.clipped_out(Rect::new(k[0], k[1], k[2] - k[0], k[3] - k[1])))
            {
                p.ink = ink_union(p.ink, k);
                continue;
            }
            valid &= paint_node(c, &cn, p);
        }
    } else if s.overflow_hidden {
        // Not visited: whatever the children paint stays inside the element.
        p.ink = [own_box.x, own_box.y, own_box.right(), own_box.bottom()];
    } else {
        valid = false;
    }
    if s.overflow_hidden {
        let b = own_box;
        p.ink = [p.ink[0].max(b.x), p.ink[1].max(b.y), p.ink[2].min(b.right()), p.ink[3].min(b.bottom())];
    }
    let ink = ink_union(own_ink, p.ink);
    {
        let t = p.transform;
        let mut d = node.d.borrow_mut();
        d.ink = [ink[0] - t.tx, ink[1] - t.ty, ink[2] - t.tx, ink[3] - t.ty];
        d.ink_lin = [t.a, t.b, t.c, t.d];
        d.ink_epoch = if valid { p.ink_epoch } else { 0 };
    }
    p.ink = ink_union(saved_ink, ink);
    p.transform = saved_xf;
    p.opacity = saved_op;
    p.clip = saved_clip;
    valid
}
