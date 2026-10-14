// Prism Engine editor — the editor's vector icons (see EditorIcons.h).
#include "EditorIcons.h"

#include <algorithm>
#include <cmath>
#include <vector>

#include "prism/Components.h"
#include "prism/Prefab.h"
#include "prism/Scene.h"

namespace prism::editor::icons {

using uitk::Painter;

void Line(Painter& p, Vec2 a, Vec2 b, Color c, float width) {
    p.BeginPath();
    p.MoveTo(a);
    p.LineTo(b);
    p.Stroke(c, width);
}

void Tri(Painter& p, Vec2 a, Vec2 b, Vec2 c, Color col) {
    p.BeginPath();
    p.MoveTo(a);
    p.LineTo(b);
    p.LineTo(c);
    p.Fill(col);
}

namespace {

Color Rgb(int r, int g, int b, float a = 1) { return {r / 255.0f, g / 255.0f, b / 255.0f, a}; }
Color Alpha(Color c, float a) { return {c.r, c.g, c.b, c.a * a}; }
Color Shade(Color c, float k) { return {c.r * k, c.g * k, c.b * k, c.a}; }

// Draws on the 16 x 16 icon grid.
struct Pen {
    Painter& p;
    float ox, oy, s, alpha;
    Vec2 P(float x, float y) const { return {ox + x * s, oy + y * s}; }
    float W(float w) const { return std::max(1.0f, w * s); }
    Color A(Color c) const { return Alpha(c, alpha); }
    void line(float x0, float y0, float x1, float y1, Color c, float w = 1.2f) const { Line(p, P(x0, y0), P(x1, y1), A(c), W(w)); }
    void poly(std::initializer_list<Vec2> pts, Color c) const {
        p.BeginPath();
        bool first = true;
        for (Vec2 v : pts) {
            if (first) p.MoveTo(P(v.x, v.y)); else p.LineTo(P(v.x, v.y));
            first = false;
        }
        p.Fill(A(c));
    }
    void rect(float x, float y, float w, float h, Color c, float radius = 0) const {
        float rad[4] = {radius * s, radius * s, radius * s, radius * s};
        p.FillRect({ox + x * s, oy + y * s, w * s, h * s}, A(c), radius > 0 ? rad : nullptr);
    }
    void box(float x, float y, float w, float h, Color c, float lw = 1.1f) const {   // outline as four segments
        float hw = lw * 0.5f;
        line(x - hw, y, x + w + hw, y, c, lw);
        line(x - hw, y + h, x + w + hw, y + h, c, lw);
        line(x, y, x, y + h, c, lw);
        line(x + w, y, x + w, y + h, c, lw);
    }
    void disc(float cx, float cy, float r, Color c) const { rect(cx - r, cy - r, r * 2, r * 2, c, r); }
    void arc(float cx, float cy, float r, float a0, float a1, Color c, float w = 1.2f) const {
        p.BeginPath();
        p.ArcTo(P(cx, cy), r * s, a0, a1);
        p.Stroke(A(c), W(w));
    }
    void ring(float cx, float cy, float r, Color c, float w = 1.2f) const { arc(cx, cy, r, 0, 360, c, w); }
    // A page with a folded corner (documents, scripts, shaders).
    void page(Color c) const {
        line(3, 1, 10, 1, c);
        line(10, 1, 13, 4, c);
        line(13, 4, 13, 15, c);
        line(13, 15, 3, 15, c);
        line(3, 15, 3, 1, c);
        line(10, 1, 10, 4, c, 1.0f);
        line(10, 4, 13, 4, c, 1.0f);
    }
    // An isometric cube with shaded faces.
    void cube(Color top, Color left, Color right) const {
        poly({{8, 1.5f}, {14.5f, 4.8f}, {8, 8.1f}, {1.5f, 4.8f}}, top);
        poly({{1.5f, 4.8f}, {8, 8.1f}, {8, 14.5f}, {1.5f, 11.2f}}, left);
        poly({{8, 8.1f}, {14.5f, 4.8f}, {14.5f, 11.2f}, {8, 14.5f}}, right);
    }
    void wireCube(Color c) const {
        line(8, 1.5f, 14.5f, 4.8f, c); line(14.5f, 4.8f, 8, 8.1f, c); line(8, 8.1f, 1.5f, 4.8f, c); line(1.5f, 4.8f, 8, 1.5f, c);
        line(1.5f, 4.8f, 1.5f, 11.2f, c); line(8, 8.1f, 8, 14.5f, c); line(14.5f, 4.8f, 14.5f, 11.2f, c);
        line(1.5f, 11.2f, 8, 14.5f, c); line(8, 14.5f, 14.5f, 11.2f, c);
    }
    void arrow(float x0, float y0, float x1, float y1, Color c, float w = 1.3f) const {
        float dx = x1 - x0, dy = y1 - y0, len = std::sqrt(dx * dx + dy * dy);
        if (len <= 0) return;
        dx /= len; dy /= len;
        float bx = x1 - dx * 3.2f, by = y1 - dy * 3.2f, nx = -dy * 2.6f, ny = dx * 2.6f;
        line(x0, y0, bx, by, c, w);
        poly({{x1, y1}, {bx + nx, by + ny}, {bx - nx, by - ny}}, c);
    }
    // The "!" or "i" mark of the console icons.
    void mark(bool info, Color c) const {
        if (info) { rect(7.2f, 3.6f, 1.6f, 1.6f, c, 0.8f); rect(7.2f, 6.4f, 1.6f, 6, c, 0.3f); }
        else { rect(7.2f, 4.5f, 1.6f, 5.5f, c, 0.3f); rect(7.2f, 11.2f, 1.6f, 1.6f, c, 0.8f); }
    }
};

const Color kYellow = Rgb(242, 210, 75), kPrefabTop = Rgb(143, 194, 255), kPrefabLeft = Rgb(74, 144, 226), kPrefabRight = Rgb(47, 109, 181);
}  // namespace

void Draw(Painter& p, const uitk::Rect& r, Id id, Color tint) {
    float side = std::min(r.w, r.h);
    if (side <= 0 || id == Id::None) return;
    Pen d{p, r.x + (r.w - side) * 0.5f, r.y + (r.h - side) * 0.5f, side / 16.0f, tint.a};
    Color t{tint.r, tint.g, tint.b, 1};
    switch (id) {
        case Id::GameObject: d.cube(Rgb(200, 200, 200), Rgb(150, 150, 150), Rgb(118, 118, 118)); break;
        case Id::Prefab: d.cube(kPrefabTop, kPrefabLeft, kPrefabRight); break;
        case Id::Model: d.cube(Rgb(150, 210, 230), Rgb(90, 160, 190), Rgb(62, 124, 152)); break;
        case Id::MeshRenderer: d.wireCube(t); break;
        case Id::Collider: d.wireCube(Rgb(126, 209, 126)); break;
        case Id::Camera:
            d.rect(1, 5.5f, 10, 7, t, 1.5f);
            d.poly({{10.5f, 9}, {15, 5.5f}, {15, 12.5f}}, t);
            d.disc(3.8f, 3.6f, 1.9f, t);
            d.disc(8.2f, 3.6f, 1.9f, t);
            break;
        case Id::LightDirectional:
            d.disc(8, 8, 3.2f, kYellow);
            for (int i = 0; i < 8; ++i) {
                float a = i * 3.14159265f / 4, c = std::cos(a), s = std::sin(a);
                d.line(8 + c * 5, 8 + s * 5, 8 + c * 7.2f, 8 + s * 7.2f, kYellow, 1.3f);
            }
            break;
        case Id::LightPoint:
            d.disc(8, 6.5f, 4.8f, kYellow);
            d.rect(5.8f, 11, 4.4f, 3.6f, t, 0.8f);
            break;
        case Id::LightSpot:
            d.poly({{8, 3}, {2.5f, 14}, {13.5f, 14}}, Alpha(kYellow, 0.55f));
            d.disc(8, 3.2f, 2.2f, kYellow);
            break;
        case Id::Audio:
        case Id::AudioClip:
            d.rect(1.5f, 6, 3.5f, 4, t, 0.5f);
            d.poly({{4.5f, 6}, {9, 2}, {9, 14}, {4.5f, 10}}, t);
            d.arc(9, 8, 3, -50, 50, t, 1.2f);
            d.arc(9, 8, 5.5f, -50, 50, t, 1.2f);
            break;
        case Id::Particles: {
            const float pts[7][3] = {{4, 4, 1.6f}, {10, 3, 1.2f}, {13, 8, 1.5f}, {7, 8, 2.1f}, {3, 11.5f, 1.3f}, {9.5f, 12.5f, 1.7f}, {13.5f, 13.5f, 1}};
            for (auto& q : pts) d.disc(q[0], q[1], q[2], Rgb(240, 160, 90));
            break;
        }
        case Id::Canvas:
            d.box(1.5f, 2.5f, 13, 11, t);
            d.rect(3.5f, 4.5f, 5, 3, t, 0.5f);
            d.rect(3.5f, 9, 9, 1.4f, t);
            d.rect(3.5f, 11.2f, 6, 1.4f, t);
            break;
        case Id::Transform:
            d.arrow(4, 12, 4, 1.5f, t);
            d.arrow(4, 12, 14.5f, 12, t);
            d.arrow(4, 12, 11.5f, 4.5f, t);
            break;
        case Id::Rigidbody:
            d.disc(8, 7, 5.5f, t);
            d.disc(6.3f, 5.3f, 1.6f, Rgb(255, 255, 255, 0.6f));
            d.rect(3, 14, 10, 1.3f, t);
            break;
        case Id::Animator:
            d.rect(1, 2, 6, 4, t, 1);
            d.rect(9, 10, 6, 4, t, 1);
            d.arrow(4, 6, 4, 12, t, 1.1f);
            d.arrow(4, 12, 9, 12, t, 1.1f);
            break;
        case Id::Script:
            d.page(t);
            d.line(7, 7, 5, 9.5f, Rgb(122, 167, 240), 1.3f); d.line(5, 9.5f, 7, 12, Rgb(122, 167, 240), 1.3f);
            d.line(9, 7, 11, 9.5f, Rgb(122, 167, 240), 1.3f); d.line(11, 9.5f, 9, 12, Rgb(122, 167, 240), 1.3f);
            break;
        case Id::Component:
            d.box(2.5f, 2.5f, 11, 11, t);
            d.rect(5, 5, 6, 1.4f, t);
            d.rect(5, 7.8f, 6, 1.4f, t);
            d.rect(5, 10.6f, 4, 1.4f, t);
            break;
        case Id::Info:
            d.disc(8, 8, 7, Rgb(180, 180, 180));
            d.mark(true, Rgb(56, 56, 56));
            break;
        case Id::Warning:
            d.poly({{8, 1}, {15.5f, 14.5f}, {0.5f, 14.5f}}, Rgb(244, 188, 2));
            d.mark(false, Rgb(40, 40, 40));
            break;
        case Id::Error:
            d.disc(8, 8, 7, Rgb(222, 64, 56));
            d.mark(false, Rgb(255, 255, 255));
            break;
        case Id::Folder:
            d.rect(1, 2.5f, 6, 3, Shade(t, 0.85f), 1);
            d.rect(1, 4, 14, 10, t, 1);
            break;
        case Id::Scene:
            d.box(1.5f, 2.5f, 13, 11, t);
            d.poly({{2.5f, 12.5f}, {6.5f, 7}, {9, 10}, {11, 8}, {13.5f, 12.5f}}, Rgb(110, 190, 130));
            d.disc(11, 5.3f, 1.5f, kYellow);
            break;
        case Id::Texture:
            d.box(1.5f, 2.5f, 13, 11, t);
            d.poly({{2.5f, 12.5f}, {6.5f, 6.5f}, {10.5f, 12.5f}}, Rgb(120, 200, 210));
            d.poly({{8.5f, 12.5f}, {11, 9}, {13.5f, 12.5f}}, Rgb(90, 160, 175));
            d.disc(11.2f, 5.3f, 1.4f, kYellow);
            break;
        case Id::Material:
            d.disc(8, 8, 7, Shade(t, 0.55f));
            d.disc(8, 8, 6.2f, t);
            d.disc(5.8f, 5.8f, 2, Rgb(255, 255, 255, 0.45f));
            break;
        case Id::Shader:
            d.page(t);
            p.BeginPath();
            p.MoveTo(d.P(5, 11));
            p.BezierTo(d.P(6.5f, 5), d.P(9.5f, 13.5f), d.P(11, 7));
            p.Stroke(d.A(Rgb(210, 190, 90)), d.W(1.4f));
            break;
        case Id::Animation:
            d.line(1, 8, 15, 8, t, 1.0f);
            for (float x : {3.5f, 8.0f, 12.5f}) d.poly({{x, 5}, {x + 3, 8}, {x, 11}, {x - 3, 8}}, Rgb(240, 150, 80));
            break;
        case Id::Controller:
            d.rect(1, 1.5f, 6, 4, Rgb(120, 210, 150), 1);
            d.rect(9, 6, 6, 4, Rgb(120, 210, 150), 1);
            d.rect(1, 10.5f, 6, 4, Rgb(120, 210, 150), 1);
            d.line(7, 3.5f, 9, 8, t, 1.1f);
            d.line(9, 8, 7, 12.5f, t, 1.1f);
            break;
        case Id::Mixer:
            for (int i = 0; i < 3; ++i) {
                float x = 3.5f + i * 4.5f, k = i == 1 ? 4.0f : i == 0 ? 9.5f : 7.0f;
                d.line(x, 1.5f, x, 14.5f, t, 1.1f);
                d.rect(x - 2, k, 4, 2.4f, Rgb(230, 170, 90), 0.6f);
            }
            break;
        case Id::Font:
            d.line(2.5f, 14, 8, 2, t, 1.6f);
            d.line(8, 2, 13.5f, 14, t, 1.6f);
            d.line(4.8f, 9.5f, 11.2f, 9.5f, t, 1.4f);
            break;
        case Id::Text:
        case Id::Asset:
            d.page(t);
            if (id == Id::Text) for (int i = 0; i < 3; ++i) d.rect(5, 6.5f + i * 2.5f, i == 2 ? 4.0f : 6.0f, 1.1f, t);
            break;
        case Id::Back:
        case Id::Forward: {
            float k = id == Id::Back ? -1.0f : 1.0f;
            d.line(8 - 5.5f * k, 8, 8 + 5.5f * k, 8, t, 1.5f);
            d.line(8 + 5.5f * k, 8, 8 + 1.0f * k, 3.5f, t, 1.5f);
            d.line(8 + 5.5f * k, 8, 8 + 1.0f * k, 12.5f, t, 1.5f);
            break;
        }
        case Id::History:
            d.arc(8, 8, 6, -150, 170, t, 1.3f);
            d.poly({{0.5f, 2}, {6, 2.5f}, {2, 7.5f}}, t);
            d.line(8, 4.5f, 8, 8, t);
            d.line(8, 8, 10.5f, 9.5f, t);
            break;
        case Id::Menu:
            for (int i = 0; i < 3; ++i) d.rect(2, 3.5f + i * 4, 12, 1.5f, t, 0.5f);
            break;
        case Id::Plus:
            d.rect(7.3f, 2, 1.4f, 12, t);
            d.rect(2, 7.3f, 12, 1.4f, t);
            break;
        case Id::Search:
            d.ring(6.5f, 6.5f, 4.5f, t, 1.4f);
            d.line(9.8f, 9.8f, 14, 14, t, 1.8f);
            break;
        case Id::None: break;
    }
}

Id ForComponent(const std::string& n) {
    if (n == "Transform" || n == "RectTransform") return Id::Transform;
    if (n == "Camera") return Id::Camera;
    if (n == "Light") return Id::LightPoint;
    if (n == "AudioSource" || n == "AudioListener" || n == "AudioReverbZone") return Id::Audio;
    if (n == "ParticleSystem") return Id::Particles;
    if (n == "Canvas" || n.rfind("UI", 0) == 0) return Id::Canvas;
    if (n == "MeshRenderer" || n == "SkinnedMeshRenderer" || n == "SpriteRenderer" || n == "TilemapRenderer") return Id::MeshRenderer;
    if (n.find("Collider") != std::string::npos || n == "CharacterController") return Id::Collider;
    if (n == "Rigidbody" || n == "Rigidbody2D") return Id::Rigidbody;
    if (n == "Animator" || n == "PlayableDirector") return Id::Animator;
    if (n == "Script") return Id::Script;
    return Id::Component;
}

Id ForGameObject(const GameObject& go) {
    if (PrefabSystem::IsInstance(go)) return Id::Prefab;
    if (go.GetComponent<Camera>()) return Id::Camera;
    if (auto* l = go.GetComponent<Light>()) {
        if (l->type == (int)LightType::Directional) return Id::LightDirectional;
        return l->type == (int)LightType::Spot ? Id::LightSpot : Id::LightPoint;
    }
    for (auto& c : go.Components()) {
        std::string n = c->TypeName();
        if (n == "AudioSource") return Id::Audio;
        if (n == "ParticleSystem") return Id::Particles;
        if (n == "Canvas") return Id::Canvas;
    }
    return Id::GameObject;
}

Id ForAsset(AssetType t, bool folder) {
    if (folder) return Id::Folder;
    switch (t) {
        case AssetType::Folder: return Id::Folder;
        case AssetType::Scene: return Id::Scene;
        case AssetType::Prefab: return Id::Prefab;
        case AssetType::Mesh: case AssetType::Model: return Id::Model;
        case AssetType::Texture: case AssetType::Tile: case AssetType::TilePalette: return Id::Texture;
        case AssetType::Material: return Id::Material;
        case AssetType::Script: return Id::Script;
        case AssetType::Shader: case AssetType::ComputeShader: return Id::Shader;
        case AssetType::Audio: return Id::AudioClip;
        case AssetType::Text: return Id::Text;
        case AssetType::Animation: case AssetType::Timeline: return Id::Animation;
        case AssetType::Controller: return Id::Controller;
        case AssetType::AudioMixer: return Id::Mixer;
        case AssetType::Font: return Id::Font;
        case AssetType::VisualTreeAsset: case AssetType::StyleSheet: return Id::Canvas;
        default: return Id::Asset;
    }
}

}  // namespace prism::editor::icons
