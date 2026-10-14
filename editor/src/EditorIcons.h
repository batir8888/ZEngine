// Prism Engine editor — the editor's icons: small vector glyphs (Unity-like) drawn with the UI Toolkit Painter, shared
// by the Hierarchy, Inspector, Project, Console, status bar and toolbars. Icons are designed on a 16 x 16 grid and
// scaled to fit the rectangle they are drawn in.
#pragma once

#include <string>

#include "prism/Assets.h"
#include "prism/UIToolkit.h"

namespace prism {
class GameObject;
}

namespace prism::editor::icons {

enum class Id {
    None,
    // Scene objects and components
    GameObject, Prefab, Camera, LightDirectional, LightPoint, LightSpot, Audio, Particles, Canvas, Transform, MeshRenderer,
    Collider, Rigidbody, Animator, Script, Component,
    // Console
    Info, Warning, Error,
    // Assets
    Folder, Scene, Material, Texture, Model, Shader, AudioClip, Animation, Controller, Mixer, Font, Text, Asset,
    // Commands
    Back, Forward, History, Menu, Plus, Search,
};

// Draws an icon centred in `r` (square, the smaller side). `tint` colours the line-art icons; coloured icons (lights,
// prefab, console levels, ...) keep their own colours and take `tint`'s alpha.
void Draw(uitk::Painter& p, const uitk::Rect& r, Id id, Color tint = {0.77f, 0.77f, 0.77f, 1});

Id ForComponent(const std::string& typeName);
Id ForGameObject(const GameObject& go);   // camera, light, audio, particles, UI, prefab instance, else a cube
Id ForAsset(AssetType type, bool folder);

// Drawing helpers for glyphs elsewhere (no closed strokes: their sharp corners render badly).
void Line(uitk::Painter& p, Vec2 a, Vec2 b, Color c, float width = 1.2f);
void Tri(uitk::Painter& p, Vec2 a, Vec2 b, Vec2 c, Color col);

}  // namespace prism::editor::icons
