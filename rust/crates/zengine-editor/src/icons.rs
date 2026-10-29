//! The editor's icons (C++ `EditorIcons.h` / `.cpp`): small vector glyphs drawn with the UI Toolkit Painter, shared
//! by the Hierarchy, Inspector, Project, Console, status bar and toolbars. Icons are designed on a 16 x 16 grid and
//! scaled to fit the rectangle they are drawn in.
//!
//! One minimal line style: outlines of one stroke width in one colour per icon (the tint, or a single accent colour
//! for lights and prefabs), no shading, highlights or shadows. Only the console levels are filled badges.

use zengine_assets::AssetType;
use zengine_core::ObjectId;
use zengine_math::{Color, Vec2};
use zengine_scene::Scene;
use zengine_scene::components::{Camera, Light};
use zengine_ui::uitk::{Painter, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id {
    None,
    // Scene objects and components
    GameObject,
    Prefab,
    Camera,
    LightDirectional,
    LightPoint,
    LightSpot,
    Audio,
    Particles,
    Canvas,
    Transform,
    MeshRenderer,
    Collider,
    Rigidbody,
    Animator,
    Script,
    Component,
    // Console
    Info,
    Warning,
    Error,
    // Assets
    Folder,
    Scene,
    Material,
    Texture,
    Model,
    Shader,
    AudioClip,
    Animation,
    Controller,
    Mixer,
    Font,
    Text,
    Asset,
    // Commands
    Back,
    Forward,
    History,
    Menu,
    Plus,
    Search,
}

/// A line segment (no closed strokes: their sharp corners render badly).
pub fn line(p: &mut Painter, a: Vec2, b: Vec2, c: Color, width: f32) {
    p.begin_path();
    p.move_to(a);
    p.line_to(b);
    p.stroke(c, width);
}

pub fn tri(p: &mut Painter, a: Vec2, b: Vec2, c: Vec2, col: Color) {
    p.begin_path();
    p.move_to(a);
    p.line_to(b);
    p.line_to(c);
    p.fill(col);
}

fn rgb(r: i32, g: i32, b: i32) -> Color {
    Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}
fn alpha(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a * a)
}

/// The stroke width of every outline (16 x 16 grid units).
const STROKE: f32 = 1.25;

/// Draws on the 16 x 16 icon grid.
struct Pen<'a, 'b> {
    p: &'a mut Painter<'b>,
    ox: f32,
    oy: f32,
    s: f32,
    alpha: f32,
}

impl Pen<'_, '_> {
    fn pt(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new(self.ox + x * self.s, self.oy + y * self.s)
    }
    fn w(&self, w: f32) -> f32 {
        (w * self.s).max(1.0)
    }
    fn a(&self, c: Color) -> Color {
        alpha(c, self.alpha)
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, w: f32) {
        let (a, b, c, w) = (self.pt(x0, y0), self.pt(x1, y1), self.a(c), self.w(w));
        line(self.p, a, b, c, w);
    }
    fn l(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color) {
        self.line(x0, y0, x1, y1, c, STROKE);
    }
    /// A closed outline through the points (one segment per side).
    fn outline(&mut self, pts: &[(f32, f32)], c: Color) {
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            self.l(a.0, a.1, b.0, b.1, c);
        }
    }
    fn poly(&mut self, pts: &[(f32, f32)], c: Color) {
        self.p.begin_path();
        for (i, &(x, y)) in pts.iter().enumerate() {
            let v = self.pt(x, y);
            if i == 0 {
                self.p.move_to(v);
            } else {
                self.p.line_to(v);
            }
        }
        let c = self.a(c);
        self.p.fill(c);
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color, radius: f32) {
        let s = self.s;
        let rad = [radius * s; 4];
        let c = self.a(c);
        self.p.fill_rect(Rect::new(self.ox + x * s, self.oy + y * s, w * s, h * s), c, (radius > 0.0).then_some(&rad));
    }
    /// Outline as four segments.
    fn bx(&mut self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        let lw = STROKE;
        let hw = lw * 0.5;
        self.line(x - hw, y, x + w + hw, y, c, lw);
        self.line(x - hw, y + h, x + w + hw, y + h, c, lw);
        self.line(x, y, x, y + h, c, lw);
        self.line(x + w, y, x + w, y + h, c, lw);
    }
    fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        self.rect(cx - r, cy - r, r * 2.0, r * 2.0, c, r);
    }
    #[allow(clippy::too_many_arguments)]
    fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, c: Color, w: f32) {
        self.p.begin_path();
        let center = self.pt(cx, cy);
        self.p.arc_to(center, r * self.s, a0, a1);
        let (c, w) = (self.a(c), self.w(w));
        self.p.stroke(c, w);
    }
    fn ring(&mut self, cx: f32, cy: f32, r: f32, c: Color, w: f32) {
        self.arc(cx, cy, r, 0.0, 360.0, c, w);
    }
    /// A page with a folded corner (documents, scripts, shaders).
    fn page(&mut self, c: Color) {
        self.l(3.0, 1.0, 10.0, 1.0, c);
        self.l(10.0, 1.0, 13.0, 4.0, c);
        self.l(13.0, 4.0, 13.0, 15.0, c);
        self.l(13.0, 15.0, 3.0, 15.0, c);
        self.l(3.0, 15.0, 3.0, 1.0, c);
        self.l(10.0, 1.0, 10.0, 4.0, c);
        self.l(10.0, 4.0, 13.0, 4.0, c);
    }
    fn wire_cube(&mut self, c: Color) {
        self.l(8.0, 1.5, 14.5, 4.8, c);
        self.l(14.5, 4.8, 8.0, 8.1, c);
        self.l(8.0, 8.1, 1.5, 4.8, c);
        self.l(1.5, 4.8, 8.0, 1.5, c);
        self.l(1.5, 4.8, 1.5, 11.2, c);
        self.l(8.0, 8.1, 8.0, 14.5, c);
        self.l(14.5, 4.8, 14.5, 11.2, c);
        self.l(1.5, 11.2, 8.0, 14.5, c);
        self.l(8.0, 14.5, 14.5, 11.2, c);
    }
    fn arrow(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, w: f32) {
        let (mut dx, mut dy) = (x1 - x0, y1 - y0);
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 0.0 {
            return;
        }
        dx /= len;
        dy /= len;
        let (bx, by, nx, ny) = (x1 - dx * 3.2, y1 - dy * 3.2, -dy * 2.6, dx * 2.6);
        self.line(x0, y0, bx, by, c, w);
        self.poly(&[(x1, y1), (bx + nx, by + ny), (bx - nx, by - ny)], c);
    }
    /// The "!" or "i" mark of the console icons.
    fn mark(&mut self, info: bool, c: Color) {
        if info {
            self.rect(7.2, 3.6, 1.6, 1.6, c, 0.8);
            self.rect(7.2, 6.4, 1.6, 6.0, c, 0.3);
        } else {
            self.rect(7.2, 4.5, 1.6, 5.5, c, 0.3);
            self.rect(7.2, 11.2, 1.6, 1.6, c, 0.8);
        }
    }
}

fn yellow() -> Color {
    theme_color("warn")
}

fn theme_color(name: &str) -> Color {
    crate::gui::to_color(crate::theme::color(name))
}

/// The default tint of line-art icons: the text colour of the editor's look.
pub fn default_tint() -> Color {
    theme_color("text")
}

/// Draws an icon centred in `r` (square, the smaller side). `tint` colours the line-art icons; coloured icons
/// (lights, prefab, console levels, ...) keep their own colours and take `tint`'s alpha.
pub fn draw(p: &mut Painter, r: Rect, id: Id, tint: Color) {
    let side = r.w.min(r.h);
    if side <= 0.0 || id == Id::None {
        return;
    }
    let mut d = Pen { p, ox: r.x + (r.w - side) * 0.5, oy: r.y + (r.h - side) * 0.5, s: side / 16.0, alpha: tint.a };
    let t = Color::rgba(tint.r, tint.g, tint.b, 1.0);
    match id {
        Id::GameObject | Id::Model => d.wire_cube(t),
        Id::Prefab => d.wire_cube(theme_color("accent-strong")),
        Id::Collider => d.wire_cube(theme_color("ok")),
        Id::MeshRenderer => {
            // A subdivided triangle: a mesh.
            d.outline(&[(8.0, 2.0), (14.5, 13.5), (1.5, 13.5)], t);
            d.outline(&[(4.75, 7.75), (11.25, 7.75), (8.0, 13.5)], t);
        }
        Id::Camera => {
            d.bx(1.5, 5.0, 9.0, 7.0, t);
            d.outline(&[(10.5, 7.5), (14.5, 5.0), (14.5, 12.0), (10.5, 9.5)], t);
            d.ring(4.0, 3.0, 1.6, t, STROKE);
            d.ring(8.0, 3.0, 1.6, t, STROKE);
        }
        Id::LightDirectional => {
            let y = yellow();
            d.ring(8.0, 8.0, 3.0, y, STROKE);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0;
                let (c, s) = (a.cos(), a.sin());
                d.l(8.0 + c * 5.0, 8.0 + s * 5.0, 8.0 + c * 7.0, 8.0 + s * 7.0, y);
            }
        }
        Id::LightPoint => {
            let y = yellow();
            d.arc(8.0, 6.5, 4.6, 140.0, 400.0, y, STROKE);
            d.l(5.0, 9.6, 5.8, 11.5, y);
            d.l(11.0, 9.6, 10.2, 11.5, y);
            d.l(5.8, 11.5, 10.2, 11.5, y);
            d.l(6.3, 13.8, 9.7, 13.8, y);
        }
        Id::LightSpot => {
            let y = yellow();
            d.ring(8.0, 3.0, 1.6, y, STROKE);
            d.outline(&[(6.6, 4.4), (2.5, 14.0), (13.5, 14.0), (9.4, 4.4)], y);
        }
        Id::Audio | Id::AudioClip => {
            d.outline(&[(1.5, 6.0), (4.5, 6.0), (9.0, 2.0), (9.0, 14.0), (4.5, 10.0), (1.5, 10.0)], t);
            d.arc(9.0, 8.0, 3.0, -50.0, 50.0, t, STROKE);
            d.arc(9.0, 8.0, 5.5, -50.0, 50.0, t, STROKE);
        }
        Id::Particles => {
            let o = rgb(240, 160, 90);
            d.ring(6.0, 7.0, 3.2, o, STROKE);
            d.disc(12.5, 4.0, 1.3, o);
            d.disc(12.0, 10.5, 1.6, o);
            d.disc(4.0, 13.0, 1.1, o);
            d.disc(8.5, 13.5, 0.9, o);
        }
        Id::Canvas => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.bx(4.0, 5.0, 4.5, 2.5, t);
            d.l(4.0, 9.8, 12.0, 9.8, t);
            d.l(4.0, 11.6, 9.5, 11.6, t);
        }
        Id::Transform => {
            d.arrow(4.0, 12.0, 4.0, 1.5, t, STROKE);
            d.arrow(4.0, 12.0, 14.5, 12.0, t, STROKE);
            d.arrow(4.0, 12.0, 11.5, 4.5, t, STROKE);
        }
        Id::Rigidbody => {
            d.ring(8.0, 7.0, 5.0, t, STROKE);
            d.l(2.5, 14.0, 13.5, 14.0, t);
        }
        Id::Animator => {
            d.bx(1.5, 2.0, 5.5, 4.0, t);
            d.bx(9.0, 10.0, 5.5, 4.0, t);
            d.arrow(4.25, 6.0, 4.25, 12.0, t, STROKE);
            d.arrow(4.25, 12.0, 9.0, 12.0, t, STROKE);
        }
        Id::Script => {
            d.page(t);
            d.l(7.0, 7.0, 5.0, 9.5, t);
            d.l(5.0, 9.5, 7.0, 12.0, t);
            d.l(9.0, 7.0, 11.0, 9.5, t);
            d.l(11.0, 9.5, 9.0, 12.0, t);
        }
        Id::Component => {
            d.bx(2.5, 2.5, 11.0, 11.0, t);
            d.l(5.0, 5.8, 11.0, 5.8, t);
            d.l(5.0, 8.4, 11.0, 8.4, t);
            d.l(5.0, 11.0, 9.0, 11.0, t);
        }
        Id::Info => {
            d.disc(8.0, 8.0, 7.0, rgb(180, 180, 180));
            d.mark(true, rgb(56, 56, 56));
        }
        Id::Warning => {
            d.poly(&[(8.0, 1.0), (15.5, 14.5), (0.5, 14.5)], rgb(244, 188, 2));
            d.mark(false, rgb(40, 40, 40));
        }
        Id::Error => {
            d.disc(8.0, 8.0, 7.0, rgb(222, 64, 56));
            d.mark(false, rgb(255, 255, 255));
        }
        Id::Folder => {
            d.outline(&[(1.5, 3.0), (6.0, 3.0), (7.5, 4.8), (14.5, 4.8), (14.5, 13.5), (1.5, 13.5)], t);
            d.l(1.5, 6.8, 14.5, 6.8, t);
        }
        Id::Scene => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.l(2.5, 12.0, 6.5, 7.0, t);
            d.l(6.5, 7.0, 9.0, 10.0, t);
            d.l(9.0, 10.0, 11.0, 8.0, t);
            d.l(11.0, 8.0, 13.5, 11.0, t);
            d.ring(11.0, 5.3, 1.3, t, STROKE);
        }
        Id::Texture => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.l(2.5, 12.0, 6.5, 6.5, t);
            d.l(6.5, 6.5, 10.5, 12.0, t);
            d.l(8.8, 9.6, 11.0, 7.5, t);
            d.l(11.0, 7.5, 13.5, 10.5, t);
            d.ring(11.2, 5.0, 1.2, t, STROKE);
        }
        Id::Material => {
            // A sphere: its outline and the equator (the far half fainter).
            d.ring(8.0, 8.0, 6.3, t, STROKE);
            let (w, front, back) = (d.w(STROKE), d.a(t), d.a(alpha(t, 0.4)));
            for (bulge, c) in [(2.6, front), (-2.6, back)] {
                let (a, b, e, f) = (d.pt(1.7, 8.0), d.pt(1.7, 8.0 + bulge), d.pt(14.3, 8.0 + bulge), d.pt(14.3, 8.0));
                d.p.begin_path();
                d.p.move_to(a);
                d.p.bezier_to(b, e, f);
                d.p.stroke(c, w);
            }
        }
        Id::Shader => {
            d.page(t);
            d.p.begin_path();
            let (a, b, c, e) = (d.pt(5.0, 11.0), d.pt(6.5, 5.0), d.pt(9.5, 13.5), d.pt(11.0, 7.0));
            d.p.move_to(a);
            d.p.bezier_to(b, c, e);
            let (col, w) = (d.a(t), d.w(STROKE));
            d.p.stroke(col, w);
        }
        Id::Animation => {
            d.l(1.0, 8.0, 15.0, 8.0, t);
            for x in [3.5, 8.0, 12.5] {
                d.outline(&[(x, 5.5), (x + 2.5, 8.0), (x, 10.5), (x - 2.5, 8.0)], t);
            }
        }
        Id::Controller => {
            d.bx(1.5, 2.0, 5.5, 3.5, t);
            d.bx(9.0, 6.25, 5.5, 3.5, t);
            d.bx(1.5, 10.5, 5.5, 3.5, t);
            d.l(7.0, 3.75, 9.0, 8.0, t);
            d.l(9.0, 8.0, 7.0, 12.25, t);
        }
        Id::Mixer => {
            for i in 0..3 {
                let x = 3.5 + i as f32 * 4.5;
                let k = match i {
                    1 => 4.0,
                    0 => 9.5,
                    _ => 7.0,
                };
                d.l(x, 1.5, x, k, t);
                d.l(x, k + 2.4, x, 14.5, t);
                d.bx(x - 1.8, k, 3.6, 2.4, t);
            }
        }
        Id::Font => {
            d.l(2.5, 14.0, 8.0, 2.0, t);
            d.l(8.0, 2.0, 13.5, 14.0, t);
            d.l(4.8, 9.5, 11.2, 9.5, t);
        }
        Id::Text | Id::Asset => {
            d.page(t);
            if id == Id::Text {
                d.l(5.0, 7.0, 11.0, 7.0, t);
                d.l(5.0, 9.5, 11.0, 9.5, t);
                d.l(5.0, 12.0, 9.0, 12.0, t);
            }
        }
        Id::Back | Id::Forward => {
            let k = if id == Id::Back { -1.0 } else { 1.0 };
            d.line(8.0 - 5.5 * k, 8.0, 8.0 + 5.5 * k, 8.0, t, 1.5);
            d.line(8.0 + 5.5 * k, 8.0, 8.0 + k, 3.5, t, 1.5);
            d.line(8.0 + 5.5 * k, 8.0, 8.0 + k, 12.5, t, 1.5);
        }
        Id::History => {
            d.arc(8.0, 8.0, 6.0, -150.0, 170.0, t, 1.3);
            d.poly(&[(0.5, 2.0), (6.0, 2.5), (2.0, 7.5)], t);
            d.l(8.0, 4.5, 8.0, 8.0, t);
            d.l(8.0, 8.0, 10.5, 9.5, t);
        }
        Id::Menu => {
            for i in 0..3 {
                d.l(2.0, 4.25 + i as f32 * 4.0, 14.0, 4.25 + i as f32 * 4.0, t);
            }
        }
        Id::Plus => {
            d.l(8.0, 2.0, 8.0, 14.0, t);
            d.l(2.0, 8.0, 14.0, 8.0, t);
        }
        Id::Search => {
            d.ring(6.5, 6.5, 4.5, t, 1.4);
            d.line(9.8, 9.8, 14.0, 14.0, t, 1.8);
        }
        Id::None => {}
    }
}

pub fn for_component(n: &str) -> Id {
    match n {
        "Transform" | "RectTransform" => Id::Transform,
        "Camera" => Id::Camera,
        "Light" => Id::LightPoint,
        "AudioSource" | "AudioListener" | "AudioReverbZone" => Id::Audio,
        "ParticleSystem" => Id::Particles,
        "MeshRenderer" | "SkinnedMeshRenderer" | "SpriteRenderer" | "TilemapRenderer" => Id::MeshRenderer,
        "Rigidbody" | "Rigidbody2D" => Id::Rigidbody,
        "Animator" | "PlayableDirector" => Id::Animator,
        "Script" => Id::Script,
        _ if n == "Canvas" || n.starts_with("UI") => Id::Canvas,
        _ if n.contains("Collider") || n == "CharacterController" => Id::Collider,
        _ => Id::Component,
    }
}

/// Camera, light, audio, particles, UI, prefab instance, else a cube.
pub fn for_game_object(scene: &Scene, go: ObjectId) -> Id {
    if zengine_assets::prefab::is_instance(scene, go) {
        return Id::Prefab;
    }
    if scene.get_component::<Camera>(go).is_some() {
        return Id::Camera;
    }
    if let Some(l) = scene.get_component::<Light>(go) {
        return match l.light_type {
            0 => Id::LightDirectional,
            2 => Id::LightSpot,
            _ => Id::LightPoint,
        };
    }
    let Some(o) = scene.get(go) else { return Id::GameObject };
    for &c in o.components() {
        match scene.component(c).map(|e| e.data.type_name()) {
            Some("AudioSource") => return Id::Audio,
            Some("ParticleSystem") => return Id::Particles,
            Some("Canvas") => return Id::Canvas,
            _ => {}
        }
    }
    Id::GameObject
}

pub fn for_asset(t: AssetType, folder: bool) -> Id {
    if folder {
        return Id::Folder;
    }
    match t {
        AssetType::Folder => Id::Folder,
        AssetType::Scene => Id::Scene,
        AssetType::Prefab => Id::Prefab,
        AssetType::Mesh | AssetType::Model => Id::Model,
        AssetType::Texture | AssetType::Tile | AssetType::TilePalette => Id::Texture,
        AssetType::Material => Id::Material,
        AssetType::Script => Id::Script,
        AssetType::Shader | AssetType::ComputeShader => Id::Shader,
        AssetType::Audio => Id::AudioClip,
        AssetType::Text => Id::Text,
        AssetType::Animation | AssetType::Timeline => Id::Animation,
        AssetType::Controller => Id::Controller,
        AssetType::AudioMixer => Id::Mixer,
        AssetType::Font => Id::Font,
        AssetType::VisualTreeAsset | AssetType::StyleSheet => Id::Canvas,
        AssetType::ScriptableObject => Id::Script,
        _ => Id::Asset,
    }
}
