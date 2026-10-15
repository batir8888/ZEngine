// Prism Engine editor — hosts a UI Toolkit panel in a window of the editor's window layer (Gui.h): forwards input to
// the panel and adds its triangles to the window.
#pragma once

#include "Gui.h"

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
    void Draw(const char* id, Vec2 size = Vec2(0, 0));
    bool HasFocus() const { return focused_; }
    Vec2 Origin() const { return origin_; }   // screen position of the panel at the last Draw
    // Editor-wide style sheet (font, sizes) shared by every hosted panel.
    static std::shared_ptr<uitk::StyleSheet> EditorSheet();

    // Drag & drop from toolkit elements: called when a drag starts on `pressed`; fill the payload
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
    static bool playMode;   // the editor is in Play mode: panel roots get the "play-mode" class (chrome tint)
    static std::function<void(uitk::Panel*, uitk::VisualElement*)> onPick;

private:
    void Input(Vec2 origin, bool hovered, bool active);
    // The panel's draw list converted to gui vertices at `origin`, one batch per draw command.
    struct EmitBatch {
        Vec2 clipMin, clipMax;
        const Texture* texture = nullptr;
        std::vector<gui::Vertex> vertices;
    };
    static void BuildBatches(const uitk::DrawList& list, Vec2 origin, std::vector<EmitBatch>& out);
    static void SubmitBatches(const std::vector<EmitBatch>& batches);
    void DrawDebugOverlay(Vec2 origin, bool hovered);

    Renderer& renderer_;
    std::unique_ptr<uitk::Panel> panel_;
    // The root's paint is kept between frames: an unchanged panel is not painted or converted again.
    uitk::DrawList list_, overlayList_;
    std::vector<EmitBatch> batches_, overlayBatches_;
    Vec2 batchOrigin_{-1e9f, -1e9f};
    bool batchesValid_ = false;
    // ImmediateGui containers of the panel, collected at hierarchy version immVersion_.
    std::vector<uint32_t> immHandles_, immBuild_;
    uint64_t immVersion_ = ~0ull;
    std::unordered_map<std::string, std::shared_ptr<Texture>> textures_;
    bool focused_ = false, wasHovered_ = false;
    Vec2 lastMouse_{-1e9f, -1e9f};
    uint32_t dragPressed_ = 0;
    bool dragOwn_ = false;
    int overlayFrames_ = 0;
    uint32_t overlayFirst_ = 0;      // first popup of the overlay (a new popup restarts overlayFrames_)
    Vec2 origin_{0, 0};
    DragPayload drag_;
};

}  // namespace prism::editor
