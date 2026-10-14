// Prism Engine editor — the main menu bar and context menus on UI Toolkit. Menu code goes through the menu adapter
// (MenuAdapter.h): it is recorded into toolkit menus when shown, and the chosen item is run by replaying the code at
// the start of the next frame (so actions run outside event dispatch and may open windows, dialogs and pickers).
#include "EditorApp.h"
#include "MenuAdapter.h"
#include "UIToolkitHost.h"

#include <imgui_internal.h>

namespace prism::editor {

using namespace uitk;

namespace {
const char* kMenuBarUss = R"USS(
.mb { flex-direction: row; align-items: center; flex-grow: 1; background-color: #1E1E21; padding: 0 2px; }
.mb-title { min-height: 0; height: 100%; padding: 0 9px; margin: 0; border-width: 0; border-radius: 0; background-color: rgba(0, 0, 0, 0); }
.mb-title:hover { background-color: #3B3B42; }
.mb-title--open { background-color: #3B5E9C; }
.mb-title:disabled { opacity: 0.45; }
.mb-scene { color: #8A8A94; padding: 0 12px; }
)USS";
}  // namespace

void EditorApp::BuildMenuBarUI(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kMenuBarUss, "builtin:menubar.uss");
    f.Root()->AddStyleSheet(sheet);
    f.BeginBox("mb");
    // Titles follow the menus (scripts may add top-level menus).
    auto titles = std::make_shared<std::vector<std::pair<std::string, bool>>>();
    f.Rebuilding([this, titles] {
        *titles = menu::Titles([this] { BuildMainMenus(); });
        std::string k;
        for (auto& [t, on] : *titles) k += t + (on ? "1" : "0") + "|";
        return k;
    }, [this, titles](UITKForm& b) {
        b.Current()->SetStyle("flex-direction", "row");
        b.Current()->SetStyle("height", "100%");
        auto buttons = std::make_shared<std::vector<Button*>>();
        auto open = std::make_shared<std::function<void(int)>>();
        // Opens a title's menu under it (the whole bar is recorded so paths include the title index).
        *open = [this, buttons, open](int index) {
            if (index < 0 || index >= (int)buttons->size()) return;
            Button* t = (*buttons)[(size_t)index];
            Panel* panel = t->GetPanel();
            if (!panel) return;
            CloseMenus(*panel);
            for (Button* o : *buttons) o->RemoveClass("mb-title--open");
            std::vector<MenuItem> tree = menu::Record([this] { BuildMainMenus(); }, [this](const std::vector<int>& path) {
                menuActivations_.push_back({[this] { BuildMainMenus(); }, path});
            });
            if (index >= (int)tree.size() || tree[(size_t)index].children.empty()) return;
            Rect wb = t->WorldBound();
            VisualElement* m = ShowMenu(*panel, {wb.x, wb.Bottom()}, tree[(size_t)index].children, 0);
            menuBarOpen_ = index;
            t->AddClass("mb-title--open");
            OnMenuClosed(m, [this, t, index] {
                t->RemoveClass("mb-title--open");
                if (menuBarOpen_ == index) menuBarOpen_ = -1;
            });
        };
        // Like a desktop menu bar: while a menu is open, moving onto another title switches to it (polled: the open
        // menu's layer covers the bar).
        b.OnSync([this, buttons, open, titleAt = [buttons](Vec2 p) {
            for (size_t i = 0; i < buttons->size(); ++i) {
                Rect r = (*buttons)[i]->WorldBound();
                if ((*buttons)[i]->EnabledInHierarchy() && p.x >= r.x && p.x < r.Right() && p.y >= r.y && p.y < r.Bottom()) return (int)i;
            }
            return -1;
        }] {
            if (menuBarOpen_ < 0) return;
            ImVec2 m = ImGui::GetIO().MousePos;
            int i = titleAt({m.x - menuBarOrigin_.x, m.y - menuBarOrigin_.y});
            if (i >= 0 && i != menuBarOpen_) (*open)(i);
        });
        for (size_t i = 0; i < titles->size(); ++i) {
            Button* t = b.Btn((*titles)[i].first, nullptr, "mb-title");
            t->SetEnabled((*titles)[i].second);
            buttons->push_back(t);
            int index = (int)i;
            t->clicked = [open, index] { (*open)(index); };
        }
    });
    f.Flex();
    f.Dyn([] {
        Engine& e = Engine::Get();
        return e.GetScene().name + (e.SceneDirty() ? "*" : "");
    }, "mb-scene");
    f.End();
}

UIToolkitHost& EditorApp::MenuPopupHost() {
    if (!menuPopups_) {
        menuPopups_ = std::make_unique<UIToolkitHost>(renderer_, "Menus");
        menuPopups_->Root()->SetInlineStyle("background-color: rgba(0, 0, 0, 0)");
    }
    ImGuiViewport* vp = ImGui::GetMainViewport();
    Panel& p = menuPopups_->Panel();
    p.SetSize(vp->Size.x / p.scale, vp->Size.y / p.scale);
    return *menuPopups_;
}

void EditorApp::OpenMenu(std::function<void()> build, ImVec2 screenPos) {
    std::vector<MenuItem> items = menu::Record(build, [this, build](const std::vector<int>& path) { menuActivations_.push_back({build, path}); });
    ShowMenuItems(std::move(items), screenPos);
}

void EditorApp::ShowMenuItems(std::vector<MenuItem> items, ImVec2 screenPos) {
    if (items.empty()) return;
    ImGuiViewport* vp = ImGui::GetMainViewport();
    if (screenPos.x < 0) screenPos = ImGui::GetIO().MousePos;
    Panel& p = MenuPopupHost().Panel();
    CloseMenus(p);
    ShowMenu(p, {(screenPos.x - vp->Pos.x) / p.scale, (screenPos.y - vp->Pos.y) / p.scale}, items);
    menuPopupFocus_ = true;
}

void EditorApp::OpenPopupForm(std::function<void(UITKForm&)> build, ImVec2 screenPos, float width) {
    Panel& p = MenuPopupHost().Panel();
    CloseMenus(p);
    ImGuiViewport* vp = ImGui::GetMainViewport();
    auto layer = std::make_unique<VisualElement>();
    layer->AddClass("unity-menu-layer");
    layer->SetInlineStyle("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    layer->focusable = true;
    Panel* pp = &p;
    layer->RegisterCallback(EventType::PointerDown, [pp](Event& e) {
        if (e.target == e.currentTarget) { CloseMenus(*pp); e.StopPropagation(); }
    });
    layer->RegisterCallback(EventType::KeyDown, [pp](Event& e) {
        if (e.key == Key::Escape) { CloseMenus(*pp); e.StopPropagation(); }
    });
    auto box = std::make_unique<VisualElement>();
    box->AddClass("ed-popup");
    box->AddClass("ed-window");
    float x = std::min((screenPos.x - vp->Pos.x) / p.scale, p.Size().x - width - 4);
    char b[128];
    std::snprintf(b, sizeof(b), "position: absolute; left: %gpx; top: %gpx; width: %gpx", std::max(0.0f, x), (screenPos.y - vp->Pos.y) / p.scale, width);
    box->SetInlineStyle(b);
    VisualElement* bp = layer->HierarchyAdd(std::move(box));
    VisualElement* lp = p.Overlay()->HierarchyAdd(std::move(layer));
    popupForm_ = std::make_unique<UITKForm>(bp);
    build(*popupForm_);
    popupFormLayer_ = lp->Handle();
    lp->Focus();
    menuPopupFocus_ = true;
}

void EditorApp::OpenSearchList(std::vector<std::pair<std::string, Json>> items, std::function<void(const Json&)> pick, ImVec2 screenPos, float width) {
    Panel& p = MenuPopupHost().Panel();
    CloseMenus(p);
    ImGuiViewport* vp = ImGui::GetMainViewport();
    ShowSearchPopup(p, {(screenPos.x - vp->Pos.x) / p.scale, (screenPos.y - vp->Pos.y) / p.scale}, width, std::move(items),
                    [this, pick](const Json& v) { menuDeferred_.push_back([pick, v] { pick(v); }); });
    menuPopupFocus_ = true;
}

void EditorApp::RunMenuActivations() {
    static bool installed = false;
    if (!installed) {
        installed = true;
        // Popup menus of canvases (menu::BeginPopup) become toolkit menus when toolkit windows are on.
        menu::SetToolkitPopups([this] { return uitkWindowsEnabled_; },
                               [this](std::vector<MenuItem> items) { ShowMenuItems(std::move(items), ImVec2(-1, -1)); });
    }
    // Run after the menu closed: actions may open windows, dialogs and file pickers.
    auto pending = std::move(menuActivations_);
    menuActivations_.clear();
    for (auto& [build, path] : pending) menu::Activate(build, path);
    auto deferred = std::move(menuDeferred_);
    menuDeferred_.clear();
    for (auto& fn : deferred) fn();
}

void EditorApp::DrawMenuPopups() {
    if (!menuPopups_) return;
    Panel& p = menuPopups_->Panel();
    // A popup form lives as long as its layer; its fields follow the data every frame.
    if (popupForm_) {
        VisualElement* layer = VisualElement::FromHandle(popupFormLayer_);
        if (layer && layer->Parent()) popupForm_->Sync();
        else popupForm_.reset();
    }
    // Closing is deferred by a frame: keep drawing until the overlay is empty.
    if (p.Overlay()->ChildCount() == 0) {
        p.Update(ImGui::GetIO().DeltaTime);
        return;
    }
    ImGuiViewport* vp = ImGui::GetMainViewport();
    ImGui::SetNextWindowPos(vp->Pos);
    ImGui::SetNextWindowSize(vp->Size);
    ImGui::SetNextWindowViewport(vp->ID);
    if (menuPopupFocus_) { ImGui::SetNextWindowFocus(); menuPopupFocus_ = false; }
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::Begin("##menupopups", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoBackground | ImGuiWindowFlags_NoSavedSettings |
                                              ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoNav);
    ImGui::PopStyleVar(2);
    ImGui::BringWindowToDisplayFront(ImGui::GetCurrentWindow());
    menuPopups_->Draw("menus");
    ImGui::End();
}

}  // namespace prism::editor
