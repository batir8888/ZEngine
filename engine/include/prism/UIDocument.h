// Prism Engine — UI Toolkit in games: the UIDocument component shows a UXML document (with USS) on screen,
// scaled like Unity's PanelSettings, drawn over the scene by the UI system and driven by mouse and keyboard.
#pragma once

#include <map>
#include <memory>

#include "prism/Scene.h"
#include "prism/UIToolkit.h"

namespace prism {

struct UIDrawData;

class UIDocument final : public Component {
public:
    const char* TypeName() const override { return "UIDocument"; }
    void Describe(IArchive& ar) override;
    std::string sourceAsset;          // .uxml
    std::string styleSheet;           // optional extra .uss
    int sortingOrder = 0;             // higher draws on top and gets input first
    int scaleMode = 1;                // 0 constant pixel size, 1 scale with screen size
    float scaleFactor = 1;            // constant pixel size
    Vec2 referenceResolution{1920, 1080};
    float match = 0.5f;               // 0 width, 1 height
    int theme = 0;                    // 0 runtime (light), 1 dark
};

class UIDocumentSystem {
public:
    // Updates every document for a `width` x `height` target and appends its geometry.
    void Build(Scene& scene, int width, int height, UIDrawData& out);
    // Mouse (target pixels), buttons, wheel and keyboard. Returns true when the pointer is over a document element.
    bool Update(Scene& scene, Vec2 mouse, bool enabled);
    void Reset();
    uitk::Panel* PanelFor(ObjectId documentComponent);
    bool HasKeyboardFocus() const;

private:
    struct Doc {
        UIDocument* comp = nullptr;
        std::unique_ptr<uitk::Panel> panel;
        std::shared_ptr<uitk::VisualTreeAsset> tree;
        std::shared_ptr<uitk::StyleSheet> sheet;
        std::string treeRef, sheetRef;
        int theme = -1;
        float scale = 1;
        std::unordered_map<std::string, std::shared_ptr<class Texture>> textures;
        bool hovered = false;
    };
    Doc* Ensure(UIDocument& d);
    std::map<ObjectId, Doc> docs_;
    ObjectId pressed_ = 0, focused_ = 0;
    double lastTime_ = 0;
    uitk::DrawList list_;
};

void RegisterUIDocumentComponents();

}  // namespace prism
