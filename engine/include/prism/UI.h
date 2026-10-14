// Prism Engine — runtime UI: screen-space canvases, rect layout, images, text, buttons, toggles and sliders.
// Elements are ordinary GameObjects with a RectTransform below a Canvas; the Transform component only
// provides the hierarchy for them.
#pragma once

#include "prism/UIDocument.h"

#include "prism/Components.h"
#include "prism/Font.h"

namespace prism {

enum class CanvasScaleMode : int { ConstantPixelSize = 0, ScaleWithScreenSize = 1 };

class Canvas final : public Component {
public:
    const char* TypeName() const override { return "Canvas"; }
    void Describe(IArchive& ar) override;

    int sortOrder = 0;
    int scaleMode = (int)CanvasScaleMode::ConstantPixelSize;
    float scaleFactor = 1.0f;
    Vec2 referenceResolution{1920, 1080};
    float match = 0.5f;    // 0 = match width, 1 = match height
};

class RectTransform final : public Component {
public:
    const char* TypeName() const override { return "RectTransform"; }
    void Describe(IArchive& ar) override;
    bool CanDisable() const override { return false; }

    Vec2 anchorMin{0.5f, 0.5f};
    Vec2 anchorMax{0.5f, 0.5f};
    Vec2 pivot{0.5f, 0.5f};
    Vec2 anchoredPosition{0, 0};
    Vec2 sizeDelta{100, 100};
    float rotation = 0;           // degrees, counter-clockwise
    Vec2 scale{1, 1};
};

class UIImage final : public Component {
public:
    const char* TypeName() const override { return "UIImage"; }
    void Describe(IArchive& ar) override;

    std::string sprite;           // texture asset reference, empty = solid colour
    Color color{1, 1, 1, 1};
    bool raycastTarget = true;
    float fillAmount = 1.0f;      // horizontal fill 0..1
};

enum class TextAlign : int { UpperLeft, UpperCenter, UpperRight, MiddleLeft, MiddleCenter, MiddleRight, LowerLeft, LowerCenter, LowerRight };

class UIText final : public Component {
public:
    const char* TypeName() const override { return "UIText"; }
    void Describe(IArchive& ar) override;

    std::string text = "New Text";
    std::string font;             // font asset reference, empty = default font
    float fontSize = 24.0f;       // canvas units
    Color color{1, 1, 1, 1};
    int alignment = (int)TextAlign::UpperLeft;
    bool wrap = true;
    bool raycastTarget = false;
};

class UIButton final : public Component {
public:
    const char* TypeName() const override { return "UIButton"; }
    void Describe(IArchive& ar) override;

    bool interactable = true;
    Color normalColor{1, 1, 1, 1};
    Color hoverColor{0.85f, 0.85f, 0.85f, 1};
    Color pressedColor{0.65f, 0.65f, 0.65f, 1};
    Color disabledColor{0.5f, 0.5f, 0.5f, 0.6f};
};

class UIToggle final : public Component {
public:
    const char* TypeName() const override { return "UIToggle"; }
    void Describe(IArchive& ar) override;

    bool isOn = true;
    bool interactable = true;
    Color backgroundColor{0.25f, 0.27f, 0.32f, 1};
    Color checkColor{0.35f, 0.7f, 1.0f, 1};
};

class UISlider final : public Component {
public:
    const char* TypeName() const override { return "UISlider"; }
    void Describe(IArchive& ar) override;

    float value = 0.5f;
    float minValue = 0.0f;
    float maxValue = 1.0f;
    bool wholeNumbers = false;
    bool interactable = true;
    Color backgroundColor{0.2f, 0.22f, 0.27f, 1};
    Color fillColor{0.35f, 0.7f, 1.0f, 1};
    Color handleColor{0.95f, 0.95f, 0.97f, 1};
};

// ---- draw data ---------------------------------------------------------------------------------
struct UIVertex {
    float x, y;       // pixels, origin top-left
    float u, v;
    float r, g, b, a; // linear colour
};

struct UIBatch {
    Texture* texture = nullptr;   // null = solid white
    uint32_t first = 0, count = 0;
    bool clipped = false;         // clip to (x0, y0, x1, y1) pixels
    float clip[4] = {0, 0, 0, 0};
    void* view = nullptr;         // a GPU view (ID3D11ShaderResourceView*) used instead of `texture`
};

struct UIDrawData {
    int width = 0, height = 0;
    std::vector<UIVertex> vertices;   // triangle list
    std::vector<UIBatch> batches;
    bool Empty() const { return vertices.empty(); }
};

enum class UIEventKind : int { Click = 0, ValueChanged = 1 };
struct UIEvent {
    ObjectId component = 0;
    UIEventKind kind = UIEventKind::Click;
    float value = 0;
};

// ---- system --------------------------------------------------------------------------------------
class UISystem {
public:
    // Lays out every canvas for a `width` x `height` target and produces draw data.
    void Build(Scene& scene, int width, int height, UIDrawData& out);

    // Builds so far, and the target size of the last one (the engine skips its own layout pass when a view was
    // already built at the screen size since the previous tick).
    uint64_t BuildCount() const { return buildCount_; }
    bool LastBuildMatches(Scene& scene, int width, int height) const { return scene_ == &scene && builtW_ == width && builtH_ == height; }

    // Pointer interaction against the layout from the last Build (play mode).
    void Update(Scene& scene, Vec2 mouse, bool mouseDown, bool enabled);
    void Reset();
    std::vector<UIEvent> TakeEvents();

    bool PointerOverUI() const { return pointerOver_; }
    UIDocumentSystem& Documents() { return documents_; }
    ObjectId Hovered() const { return hovered_; }
    ObjectId Pressed() const { return pressed_; }

    // Geometry of an element in screen pixels (top-left origin); false if it is not laid out.
    bool ScreenRect(ObjectId go, Vec2& min, Vec2& max) const;
    // Four corners (top-left, top-right, bottom-right, bottom-left) in pixels.
    bool ScreenCorners(ObjectId go, Vec2 out[4]) const;
    // Topmost element under `p` (any element with a Graphic), or null.
    GameObject* Pick(Scene& scene, Vec2 p) const;
    // Pixels per canvas unit for the canvas that contains `go` (1 when none).
    float PixelsPerUnit(ObjectId go) const;
    // Canvas-space rectangle of the parent of `go`, used by editor drag tools.
    bool ParentSize(ObjectId go, Vec2& size) const;

private:
    struct Affine {
        float a = 1, b = 0, c = 0, d = 1, tx = 0, ty = 0;
        Vec2 Apply(Vec2 p) const { return {a * p.x + c * p.y + tx, b * p.x + d * p.y + ty}; }
        Affine Then(const Affine& o) const;   // this first, then `o`
        bool Invert(Affine& out) const;
    };
    struct Node {
        Vec2 min, size;       // element rect in its parent's space (canvas units, y up)
        Affine world;         // parent space -> canvas space
        Vec2 parentSize;
        float scale = 1;      // canvas pixels per unit
        ObjectId canvas = 0;
        int height = 0;       // target height in pixels (for the y flip)
    };

    void LayoutCanvas(Scene& scene, GameObject& canvasGo, int width, int height);
    void LayoutChildren(Transform& parent, Vec2 pmin, Vec2 psize, const Affine& pworld, float scale, ObjectId canvas, int height);
    void EmitNode(GameObject& go, UIDrawData& out);
    bool Contains(const Node& n, Vec2 pixel) const;
    GameObject* PickInternal(Scene& scene, Vec2 p, bool onlyRaycast) const;
    ObjectId HandlerFor(Scene& scene, ObjectId go) const;
    bool SliderValueFromMouse(Scene& scene, ObjectId slider, Vec2 mouse, float& out) const;

    std::unordered_map<ObjectId, Node> nodes_;
    std::vector<ObjectId> drawOrder_;
    std::vector<UIEvent> events_;
    ObjectId hovered_ = 0, pressed_ = 0;
    bool pointerOver_ = false;
    bool prevDown_ = false;
    Scene* scene_ = nullptr;
    uint64_t buildCount_ = 0;
    int builtW_ = 0, builtH_ = 0;
    UIDocumentSystem documents_;   // UI Toolkit documents, drawn after the canvases
};

void RegisterUIComponents();

}  // namespace prism
