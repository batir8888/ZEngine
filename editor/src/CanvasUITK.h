// Prism Engine editor — immediate-mode canvases on UI Toolkit (dope sheet, curves, state and node graphs, timeline
// tracks, tile palette, Scene and Game views). A canvas is a toolkit element in its own panel: each frame the canvas
// code runs between the panel's input and its paint, reads the input the element received through toolkit events
// (pointer with capture, wheel, keys, drag & drop) and records shapes that the element paints with the toolkit
// Painter (like generateVisualContent / Painter2D in Unity). The shape and input calls mirror ImDrawList and ImGui
// (screen coordinates, ImU32 colours), so canvas code reads the same in both versions of the editor.
#pragma once

#include <imgui.h>

#include <cstdio>
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "prism/Core.h"
#include "prism/UIToolkit.h"

namespace prism {
class Renderer;
}

namespace prism::editor {

class UIToolkitHost;

class UITKCanvas {
public:
    explicit UITKCanvas(const char* debugName = "Canvas");
    ~UITKCanvas();

    // Shows the canvas in a `size` region at the ImGui cursor (0: the available space); `draw` runs this frame.
    void Draw(Renderer& renderer, const char* id, ImVec2 size, const std::function<void(UITKCanvas&)>& draw);

    // ---- input of this frame (screen coordinates)
    ImVec2 Origin() const { return origin_; }
    ImVec2 Size() const { return size_; }
    ImVec2 Max() const { return ImVec2(origin_.x + size_.x, origin_.y + size_.y); }
    ImVec2 mouse{0, 0}, mouseDelta{0, 0};
    bool hovered = false, focused = false;
    float wheel = 0;                 // + away from the user (ImGui's MouseWheel)
    bool ctrl = false, shift = false, alt = false;
    bool Clicked(int b) const { return clicked_[b]; }
    bool DoubleClicked(int b) const { return double_[b]; }
    bool Released(int b) const { return released_[b]; }
    bool Down(int b) const { return down_[b]; }
    // Held and moved more than `threshold` pixels since the press (ImGui::IsMouseDragging).
    bool Dragging(int b, float threshold = 6.0f) const;
    ImVec2 PressPos(int b) const { return press_[b]; }
    bool KeyPressed(uitk::Key k) const;
    bool KeyHeld(uitk::Key k) const;   // held down while the canvas has the keyboard
    // Host drag & drop over the canvas ({"type":"asset","path"} or {"type":"gameObject","id"}): hovering and dropped.
    const Json& DragOver() const { return dragOver_; }
    const Json& Dropped() const { return dropped_; }

    // ---- shapes (screen coordinates)
    void AddLine(ImVec2 a, ImVec2 b, ImU32 col, float thickness = 1.0f);
    void AddPolyline(const std::vector<ImVec2>& pts, ImU32 col, float thickness = 1.0f);
    void AddRectFilled(ImVec2 a, ImVec2 b, ImU32 col, float rounding = 0.0f);
    void AddRect(ImVec2 a, ImVec2 b, ImU32 col, float rounding = 0.0f, float thickness = 1.0f);
    void AddRect(ImVec2 a, ImVec2 b, ImU32 col, float rounding, int /*ImDrawFlags*/, float thickness) { AddRect(a, b, col, rounding, thickness); }
    void AddTriangleFilled(ImVec2 a, ImVec2 b, ImVec2 c, ImU32 col);
    void AddQuadFilled(ImVec2 a, ImVec2 b, ImVec2 c, ImVec2 d, ImU32 col);
    void AddQuad(ImVec2 a, ImVec2 b, ImVec2 c, ImVec2 d, ImU32 col, float thickness = 1.0f);
    void AddCircleFilled(ImVec2 c, float r, ImU32 col);
    void AddCircle(ImVec2 c, float r, ImU32 col, float thickness = 1.0f);
    // ImDrawList signatures with a segment count (the canvas tessellates by itself).
    void AddCircle(ImVec2 c, float r, ImU32 col, int /*segments*/, float thickness) { AddCircle(c, r, col, thickness); }
    void AddCircleFilled(ImVec2 c, float r, ImU32 col, int /*segments*/) { AddCircleFilled(c, r, col); }
    void PushClipRect(ImVec2 a, ImVec2 b, bool /*intersect*/) { PushClipRect(a, b); }
    void AddBezierCubic(ImVec2 p0, ImVec2 p1, ImVec2 p2, ImVec2 p3, ImU32 col, float thickness = 1.0f);
    void AddText(ImVec2 p, ImU32 col, const std::string& text, float fontSize = 0);
    ImVec2 CalcTextSize(const std::string& text, float fontSize = 0) const;
    // A GPU texture (a render target's shader resource view) or an asset texture.
    void AddImage(void* srv, ImVec2 a, ImVec2 b, ImVec2 uv0 = ImVec2(0, 0), ImVec2 uv1 = ImVec2(1, 1), ImU32 tint = IM_COL32_WHITE);
    void AddImage(const Texture* tex, ImVec2 a, ImVec2 b, ImVec2 uv0 = ImVec2(0, 0), ImVec2 uv1 = ImVec2(1, 1), ImU32 tint = IM_COL32_WHITE);
    void PushClipRect(ImVec2 a, ImVec2 b);
    void PopClipRect();

    // ---- feedback
    void SetTooltip(const std::string& text) { tooltip_ = text; }
    void SetCursor(uitk::Cursor c) { cursor_ = c; }
    UIToolkitHost& Host() { return *host_; }
    // True while a canvas has the keyboard (its element and window are focused): plain keys (no Ctrl / Alt) belong
    // to the canvas, not to the editor's global shortcuts.
    static bool AnyHasKeyboard();
    uitk::VisualElement* Element() { return element_; }

private:
    using Cmd = std::function<void(uitk::Painter&)>;
    Vec2 L(ImVec2 p) const;                  // screen -> element-local logical pixels
    float S(float v) const;                  // screen length -> logical
    void Reset();
    void Paint(uitk::Painter& p);

    std::unique_ptr<UIToolkitHost> host_;
    uitk::VisualElement* element_ = nullptr;
    std::vector<Cmd> cmds_;
    std::vector<uitk::Rect> clipStack_;
    ImVec2 origin_{0, 0}, size_{0, 0}, lastMouse_{0, 0};
    bool haveMouse_ = false;
    // Raw input gathered from the element's events since the last frame.
    bool clicked_[3] = {}, double_[3] = {}, released_[3] = {}, down_[3] = {};
    ImVec2 press_[3] = {};
    std::vector<uitk::Key> keys_, held_;
    float wheelAcc_ = 0;
    Json dragOver_, dropped_, dragOverAcc_, droppedAcc_;
    std::string tooltip_;
    uitk::Cursor cursor_ = uitk::Cursor::Arrow, shownCursor_ = uitk::Cursor::Arrow;
    float fontSize_ = 13;
    std::string font_;
};

}  // namespace prism::editor

namespace prism::editor {
// ImGui::SetTooltip for canvases (printf-style).
template <class... A>
void CanvasTooltip(UITKCanvas& c, const char* fmt, A... args) {
    char b[512];
    if constexpr (sizeof...(A) == 0) std::snprintf(b, sizeof(b), "%s", fmt);
    else std::snprintf(b, sizeof(b), fmt, args...);
    c.SetTooltip(b);
}
}  // namespace prism::editor
