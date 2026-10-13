// Editing support for the runtime UI: creation menu and rectangle manipulation in the Game view.
#include <imgui.h>

#include "EditorApp.h"
#include "prism/UI.h"

namespace prism::editor {

namespace {

bool HasCanvasAbove(GameObject* go) {
    for (Transform* t = go->transform; t; t = t->Parent())
        if (t->gameObject->GetComponent<Canvas>()) return true;
    return false;
}

}  // namespace

GameObject* EditorApp::CreateUIElement(const std::string& kind) {
    Scene& scene = Engine::Get().GetScene();

    // Find the target canvas: the selection's canvas, otherwise the first canvas, otherwise a new one.
    GameObject* canvas = nullptr;
    if (GameObject* sel = SelectedObject()) {
        for (Transform* t = sel->transform; t; t = t->Parent())
            if (t->gameObject->GetComponent<Canvas>()) canvas = t->gameObject;   // outermost wins
    }
    if (!canvas)
        for (GameObject* g : scene.Objects())
            if (g->GetComponent<Canvas>() && !g->transform->Parent()) { canvas = g; break; }

    GameObject* created = nullptr;
    if (kind == "Canvas") {
        GameObject* c = scene.Create("Canvas");
        c->AddComponent("Canvas");
        created = c;
    } else {
        if (!canvas) {
            canvas = scene.Create("Canvas");
            canvas->AddComponent("Canvas");
        }
        // Nest under the selected container (a Panel or any plain rect); leaves like buttons add a sibling.
        GameObject* parent = canvas;
        if (GameObject* sel = SelectedObject()) {
            if (sel != canvas && HasCanvasAbove(sel) && sel->GetComponent<RectTransform>()) {
                bool leaf = sel->GetComponent<UIButton>() || sel->GetComponent<UIText>() || sel->GetComponent<UIToggle>() ||
                            sel->GetComponent<UISlider>();
                if (!leaf) parent = sel;
                else if (Transform* p = sel->transform->Parent()) parent = p->gameObject;
            }
        }

        GameObject* go = scene.Create(kind, parent->transform);
        auto* rt = static_cast<RectTransform*>(go->AddComponent("RectTransform"));
        if (kind == "Panel") {
            auto* img = static_cast<UIImage*>(go->AddComponent("UIImage"));
            img->color = {0.08f, 0.1f, 0.14f, 0.7f};
            rt->sizeDelta = {320, 220};
        } else if (kind == "Image") {
            go->AddComponent("UIImage");
            rt->sizeDelta = {100, 100};
        } else if (kind == "Text") {
            go->AddComponent("UIText");
            rt->sizeDelta = {240, 50};
        } else if (kind == "Button") {
            auto* img = static_cast<UIImage*>(go->AddComponent("UIImage"));
            img->color = {0.25f, 0.32f, 0.45f, 1};
            go->AddComponent("UIButton");
            rt->sizeDelta = {180, 44};
            GameObject* label = scene.Create("Text", go->transform);
            auto* lrt = static_cast<RectTransform*>(label->AddComponent("RectTransform"));
            lrt->anchorMin = {0, 0};
            lrt->anchorMax = {1, 1};
            lrt->sizeDelta = {0, 0};
            auto* t = static_cast<UIText*>(label->AddComponent("UIText"));
            t->text = "Button";
            t->alignment = (int)TextAlign::MiddleCenter;
        } else if (kind == "Toggle") {
            go->AddComponent("UIToggle");
            rt->sizeDelta = {32, 32};
        } else if (kind == "Slider") {
            go->AddComponent("UISlider");
            rt->sizeDelta = {240, 26};
        }
        created = go;
    }
    Select(created->id);
    MarkChanged("Create UI");
    return created;
}

void EditorApp::UpdateUIEditing(ImVec2 imgMin, int iw, int ih, float s) {
    Engine& e = Engine::Get();
    if (e.State() != PlayState::Edit) { uiDragMode_ = 0; return; }
    Scene& scene = e.GetScene();
    UISystem& ui = e.UI();
    ImGuiIO& io = ImGui::GetIO();
    ImDrawList* dl = ImGui::GetWindowDrawList();
    s = std::max(s, 1e-3f);   // display pixels per render-target pixel
    Vec2 mouse{(io.MousePos.x - imgMin.x) / s, (io.MousePos.y - imgMin.y) / s};
    const bool inside = gameHovered_ && mouse.x >= 0 && mouse.y >= 0 && mouse.x < (float)iw && mouse.y < (float)ih;

    GameObject* sel = SelectedObject();
    auto* rt = sel ? sel->GetComponent<RectTransform>() : nullptr;
    Vec2 corners[4];
    bool haveRect = rt && ui.ScreenCorners(sel->id, corners);

    // Handles: 8 points (corners + edge midpoints) as (hx, hy) in {-1,0,1}.
    struct Handle { int hx, hy; ImVec2 pos; };
    std::vector<Handle> handles;
    if (haveRect) {
        // corners: 0 top-left, 1 top-right, 2 bottom-right, 3 bottom-left (pixels, y down)
        auto P = [&](Vec2 v) { return ImVec2(imgMin.x + v.x * s, imgMin.y + v.y * s); };
        auto mid = [&](Vec2 a, Vec2 b) { return Vec2{(a.x + b.x) * 0.5f, (a.y + b.y) * 0.5f}; };
        handles = {{-1, 1, P(corners[0])},  {1, 1, P(corners[1])},  {1, -1, P(corners[2])},  {-1, -1, P(corners[3])},
                   {0, 1, P(mid(corners[0], corners[1]))},  {1, 0, P(mid(corners[1], corners[2]))},
                   {0, -1, P(mid(corners[2], corners[3]))}, {-1, 0, P(mid(corners[3], corners[0]))}};
        ImU32 col = IM_COL32(255, 210, 70, 255);
        for (int i = 0; i < 4; ++i) dl->AddLine(P(corners[i]), P(corners[(i + 1) % 4]), col, 1.5f);
        for (auto& h : handles) dl->AddRectFilled(ImVec2(h.pos.x - 4, h.pos.y - 4), ImVec2(h.pos.x + 4, h.pos.y + 4), col);
    }

    if (uiDragMode_ == 0 && inside && ImGui::IsMouseClicked(0)) {
        int hit = -1;
        for (size_t i = 0; i < handles.size(); ++i) {
            float dx = io.MousePos.x - handles[i].pos.x, dy = io.MousePos.y - handles[i].pos.y;
            if (dx * dx + dy * dy < 8 * 8) { hit = (int)i; break; }
        }
        if (hit >= 0) {
            uiDragMode_ = 2;
            uiHandleX_ = handles[(size_t)hit].hx;
            uiHandleY_ = handles[(size_t)hit].hy;
        } else {
            GameObject* picked = ui.Pick(scene, mouse);
            if (picked) {
                Select(picked->id);
                uiDragMode_ = 1;
            }
        }
    }

    if (uiDragMode_ != 0) {
        if (!ImGui::IsMouseDown(0) || !rt) {
            uiDragMode_ = 0;
        } else if (io.MouseDelta.x != 0 || io.MouseDelta.y != 0) {
            float ppu = std::max(ui.PixelsPerUnit(sel->id), 1e-4f);
            float dx = io.MouseDelta.x / (ppu * s), dy = -io.MouseDelta.y / (ppu * s);   // canvas units, y up
            if (uiDragMode_ == 1) {
                rt->anchoredPosition.x += dx;
                rt->anchoredPosition.y += dy;
            } else {
                if (uiHandleX_ < 0) { rt->sizeDelta.x -= dx; rt->anchoredPosition.x += dx * (1 - rt->pivot.x); }
                if (uiHandleX_ > 0) { rt->sizeDelta.x += dx; rt->anchoredPosition.x += dx * rt->pivot.x; }
                if (uiHandleY_ < 0) { rt->sizeDelta.y -= dy; rt->anchoredPosition.y += dy * (1 - rt->pivot.y); }
                if (uiHandleY_ > 0) { rt->sizeDelta.y += dy; rt->anchoredPosition.y += dy * rt->pivot.y; }
            }
            MarkChanged(uiDragMode_ == 1 ? "Move UI Element" : "Resize UI Element");
        }
    }
}

}  // namespace prism::editor
