//! The editor's icons (C++ `EditorIcons.h` / `.cpp`): small vector glyphs (Unity-like) drawn with the UI Toolkit
//! Painter, shared by the Hierarchy, Inspector, Project, Console, status bar and toolbars. Icons are designed on a
//! 16 x 16 grid and scaled to fit the rectangle they are drawn in.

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
fn rgba(r: i32, g: i32, b: i32, a: f32) -> Color {
    Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}
fn alpha(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a * a)
}
fn shade(c: Color, k: f32) -> Color {
    Color::rgba(c.r * k, c.g * k, c.b * k, c.a)
}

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
        self.line(x0, y0, x1, y1, c, 1.2);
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
        let lw = 1.1;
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
        self.line(10.0, 1.0, 10.0, 4.0, c, 1.0);
        self.line(10.0, 4.0, 13.0, 4.0, c, 1.0);
    }
    /// An isometric cube with shaded faces.
    fn cube(&mut self, top: Color, left: Color, right: Color) {
        self.poly(&[(8.0, 1.5), (14.5, 4.8), (8.0, 8.1), (1.5, 4.8)], top);
        self.poly(&[(1.5, 4.8), (8.0, 8.1), (8.0, 14.5), (1.5, 11.2)], left);
        self.poly(&[(8.0, 8.1), (14.5, 4.8), (14.5, 11.2), (8.0, 14.5)], right);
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
    rgb(242, 210, 75)
}

/// The default tint of line-art icons.
pub const DEFAULT_TINT: Color = Color { r: 0.77, g: 0.77, b: 0.77, a: 1.0 };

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
        Id::GameObject => d.cube(rgb(200, 200, 200), rgb(150, 150, 150), rgb(118, 118, 118)),
        Id::Prefab => d.cube(rgb(143, 194, 255), rgb(74, 144, 226), rgb(47, 109, 181)),
        Id::Model => d.cube(rgb(150, 210, 230), rgb(90, 160, 190), rgb(62, 124, 152)),
        Id::MeshRenderer => d.wire_cube(t),
        Id::Collider => d.wire_cube(rgb(126, 209, 126)),
        Id::Camera => {
            d.rect(1.0, 5.5, 10.0, 7.0, t, 1.5);
            d.poly(&[(10.5, 9.0), (15.0, 5.5), (15.0, 12.5)], t);
            d.disc(3.8, 3.6, 1.9, t);
            d.disc(8.2, 3.6, 1.9, t);
        }
        Id::LightDirectional => {
            d.disc(8.0, 8.0, 3.2, yellow());
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0;
                let (c, s) = (a.cos(), a.sin());
                d.line(8.0 + c * 5.0, 8.0 + s * 5.0, 8.0 + c * 7.2, 8.0 + s * 7.2, yellow(), 1.3);
            }
        }
        Id::LightPoint => {
            d.disc(8.0, 6.5, 4.8, yellow());
            d.rect(5.8, 11.0, 4.4, 3.6, t, 0.8);
        }
        Id::LightSpot => {
            d.poly(&[(8.0, 3.0), (2.5, 14.0), (13.5, 14.0)], alpha(yellow(), 0.55));
            d.disc(8.0, 3.2, 2.2, yellow());
        }
        Id::Audio | Id::AudioClip => {
            d.rect(1.5, 6.0, 3.5, 4.0, t, 0.5);
            d.poly(&[(4.5, 6.0), (9.0, 2.0), (9.0, 14.0), (4.5, 10.0)], t);
            d.arc(9.0, 8.0, 3.0, -50.0, 50.0, t, 1.2);
            d.arc(9.0, 8.0, 5.5, -50.0, 50.0, t, 1.2);
        }
        Id::Particles => {
            let pts = [
                (4.0, 4.0, 1.6),
                (10.0, 3.0, 1.2),
                (13.0, 8.0, 1.5),
                (7.0, 8.0, 2.1),
                (3.0, 11.5, 1.3),
                (9.5, 12.5, 1.7),
                (13.5, 13.5, 1.0),
            ];
            for (x, y, r) in pts {
                d.disc(x, y, r, rgb(240, 160, 90));
            }
        }
        Id::Canvas => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.rect(3.5, 4.5, 5.0, 3.0, t, 0.5);
            d.rect(3.5, 9.0, 9.0, 1.4, t, 0.0);
            d.rect(3.5, 11.2, 6.0, 1.4, t, 0.0);
        }
        Id::Transform => {
            d.arrow(4.0, 12.0, 4.0, 1.5, t, 1.3);
            d.arrow(4.0, 12.0, 14.5, 12.0, t, 1.3);
            d.arrow(4.0, 12.0, 11.5, 4.5, t, 1.3);
        }
        Id::Rigidbody => {
            d.disc(8.0, 7.0, 5.5, t);
            d.disc(6.3, 5.3, 1.6, rgba(255, 255, 255, 0.6));
            d.rect(3.0, 14.0, 10.0, 1.3, t, 0.0);
        }
        Id::Animator => {
            d.rect(1.0, 2.0, 6.0, 4.0, t, 1.0);
            d.rect(9.0, 10.0, 6.0, 4.0, t, 1.0);
            d.arrow(4.0, 6.0, 4.0, 12.0, t, 1.1);
            d.arrow(4.0, 12.0, 9.0, 12.0, t, 1.1);
        }
        Id::Script => {
            d.page(t);
            let b = rgb(122, 167, 240);
            d.line(7.0, 7.0, 5.0, 9.5, b, 1.3);
            d.line(5.0, 9.5, 7.0, 12.0, b, 1.3);
            d.line(9.0, 7.0, 11.0, 9.5, b, 1.3);
            d.line(11.0, 9.5, 9.0, 12.0, b, 1.3);
        }
        Id::Component => {
            d.bx(2.5, 2.5, 11.0, 11.0, t);
            d.rect(5.0, 5.0, 6.0, 1.4, t, 0.0);
            d.rect(5.0, 7.8, 6.0, 1.4, t, 0.0);
            d.rect(5.0, 10.6, 4.0, 1.4, t, 0.0);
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
            d.rect(1.0, 2.5, 6.0, 3.0, shade(t, 0.85), 1.0);
            d.rect(1.0, 4.0, 14.0, 10.0, t, 1.0);
        }
        Id::Scene => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.poly(&[(2.5, 12.5), (6.5, 7.0), (9.0, 10.0), (11.0, 8.0), (13.5, 12.5)], rgb(110, 190, 130));
            d.disc(11.0, 5.3, 1.5, yellow());
        }
        Id::Texture => {
            d.bx(1.5, 2.5, 13.0, 11.0, t);
            d.poly(&[(2.5, 12.5), (6.5, 6.5), (10.5, 12.5)], rgb(120, 200, 210));
            d.poly(&[(8.5, 12.5), (11.0, 9.0), (13.5, 12.5)], rgb(90, 160, 175));
            d.disc(11.2, 5.3, 1.4, yellow());
        }
        Id::Material => {
            d.disc(8.0, 8.0, 7.0, shade(t, 0.55));
            d.disc(8.0, 8.0, 6.2, t);
            d.disc(5.8, 5.8, 2.0, rgba(255, 255, 255, 0.45));
        }
        Id::Shader => {
            d.page(t);
            d.p.begin_path();
            let (a, b, c, e) = (d.pt(5.0, 11.0), d.pt(6.5, 5.0), d.pt(9.5, 13.5), d.pt(11.0, 7.0));
            d.p.move_to(a);
            d.p.bezier_to(b, c, e);
            let (col, w) = (d.a(rgb(210, 190, 90)), d.w(1.4));
            d.p.stroke(col, w);
        }
        Id::Animation => {
            d.line(1.0, 8.0, 15.0, 8.0, t, 1.0);
            for x in [3.5, 8.0, 12.5] {
                d.poly(&[(x, 5.0), (x + 3.0, 8.0), (x, 11.0), (x - 3.0, 8.0)], rgb(240, 150, 80));
            }
        }
        Id::Controller => {
            let g = rgb(120, 210, 150);
            d.rect(1.0, 1.5, 6.0, 4.0, g, 1.0);
            d.rect(9.0, 6.0, 6.0, 4.0, g, 1.0);
            d.rect(1.0, 10.5, 6.0, 4.0, g, 1.0);
            d.line(7.0, 3.5, 9.0, 8.0, t, 1.1);
            d.line(9.0, 8.0, 7.0, 12.5, t, 1.1);
        }
        Id::Mixer => {
            for i in 0..3 {
                let x = 3.5 + i as f32 * 4.5;
                let k = match i {
                    1 => 4.0,
                    0 => 9.5,
                    _ => 7.0,
                };
                d.line(x, 1.5, x, 14.5, t, 1.1);
                d.rect(x - 2.0, k, 4.0, 2.4, rgb(230, 170, 90), 0.6);
            }
        }
        Id::Font => {
            d.line(2.5, 14.0, 8.0, 2.0, t, 1.6);
            d.line(8.0, 2.0, 13.5, 14.0, t, 1.6);
            d.line(4.8, 9.5, 11.2, 9.5, t, 1.4);
        }
        Id::Text | Id::Asset => {
            d.page(t);
            if id == Id::Text {
                for i in 0..3 {
                    d.rect(5.0, 6.5 + i as f32 * 2.5, if i == 2 { 4.0 } else { 6.0 }, 1.1, t, 0.0);
                }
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
                d.rect(2.0, 3.5 + i as f32 * 4.0, 12.0, 1.5, t, 0.5);
            }
        }
        Id::Plus => {
            d.rect(7.3, 2.0, 1.4, 12.0, t, 0.0);
            d.rect(2.0, 7.3, 12.0, 1.4, t, 0.0);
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
        _ => Id::Asset,
    }
}
