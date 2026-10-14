// Prism Engine editor — hosts a UI Toolkit panel inside an ImGui window: forwards input, paints the panel's draw
// list into the window's ImDrawList and runs IMGUIContainer regions (existing ImGui code inside toolkit layouts).
#pragma once

#include <imgui.h>

#include <memory>
#include <unordered_map>

#include "prism/Renderer.h"
#include "prism/UIToolkitControls.h"

namespace prism::editor {

// A container filled by immediate-mode code (script OnGUI): `build` runs every frame after the panel received its
// input and before it is laid out, so elements created or changed by the pass are shown in the same frame.
class ImmediateGui : public uitk::VisualElement {
public:
    const char* TypeName() const override { return "ImmediateGUI"; }
    ImmediateGui() { AddClass("prism-immediate-gui"); }
    explicit ImmediateGui(std::function<void(ImmediateGui*)> b) : ImmediateGui() { build = std::move(b); }
    std::function<void(ImmediateGui*)> build;
};

class UIToolkitHost {
public:
    explicit UIToolkitHost(Renderer& renderer, const std::string& debugName = "Editor Panel");
    uitk::Panel& Panel() { return *panel_; }
    uitk::VisualElement* Root() { return panel_->Root(); }

    // Lays out, handles input for and draws the panel in a `size` region at the cursor (0: all available space).
    void Draw(const char* id, ImVec2 size = ImVec2(0, 0));
    bool HasFocus() const { return focused_; }
    ImVec2 Origin() const { return origin_; }   // screen position of the panel at the last Draw
    // Editor-wide style sheet (font, sizes) shared by every hosted panel.
    static std::shared_ptr<uitk::StyleSheet> EditorSheet();

    // ImGui drag & drop from toolkit elements: called when a drag starts on `pressed`; fill the payload
    // ("PRISM_GO" with an ObjectId, "PRISM_ASSET" with a NUL-terminated path) or return false.
    struct DragPayload { std::string type; std::vector<uint8_t> data; std::string label; };
    std::function<bool(uitk::VisualElement* pressed, DragPayload& out)> dragSource;
    // Runs after the panel received this frame's input and before it is laid out and painted (immediate canvases).
    std::function<void()> beforePaint;
    // Tooltips and drag labels of all panels, shown by a UI Toolkit layer above everything (DrawTooltipLayer, once
    // per frame after the windows). ShowTooltip may be called by any code during the frame.
    static void ShowTooltip(const std::string& text);
    static void ShowDragLabel(const std::string& text);
    static void DrawTooltipLayer(Renderer& renderer);
    // Placeholder textures that paint a GPU view directly (render targets drawn by toolkit elements).
    static std::unordered_map<const Texture*, void*>& ExternalViews();

    // UI Toolkit Debugger support: the element outlined in its panel, and "pick an element" mode across panels.
    static uint32_t highlight;                                           // element handle (0: none)
    static bool pickMode;
    static std::function<void(uitk::Panel*, uitk::VisualElement*)> onPick;

private:
    void Input(ImVec2 origin, bool hovered, bool active);
    void Emit(ImDrawList* dl, ImVec2 origin);
    void RunIMGUI(ImVec2 origin);
    void DrawDebugOverlay(ImVec2 origin, bool hovered);

    Renderer& renderer_;
    std::unique_ptr<uitk::Panel> panel_;
    uitk::DrawList list_;
    std::unordered_map<std::string, std::shared_ptr<Texture>> textures_;
    bool focused_ = false, wasHovered_ = false;
    ImVec2 lastMouse_{-1e9f, -1e9f};
    uint32_t dragPressed_ = 0;
    bool dragOwn_ = false;
    int overlayFrames_ = 0;
    uint32_t overlayFirst_ = 0;      // first popup of the overlay (a new popup restarts overlayFrames_)
    ImVec2 origin_{0, 0};          // frames the current popups have been shown (a popup ignores the click that opened it)           // a drag this panel started (ImGui does not drop onto the source item)
    DragPayload drag_;
};

}  // namespace prism::editor
