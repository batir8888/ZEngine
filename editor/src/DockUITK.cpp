// Prism Engine editor — window docking on UI Toolkit (see DockUITK.h).
#include "DockUITK.h"

#include <imgui_internal.h>

#include <algorithm>
#include <cmath>

#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const float kTabBarH = 24.0f, kSplitter = 4.0f;
const float kTitleH = 24.0f, kBorder = 4.0f, kMinW = 160.0f, kMinH = 90.0f;   // floating frames
bool g_enabled = true;

const char* kDockUss = R"USS(
.dock-root { background-color: #19191B; }
.dock-bar { position: absolute; flex-direction: row; align-items: flex-end; background-color: #202023; overflow: hidden; }
.dock-tab {
    flex-direction: row; align-items: center; height: 22px; padding: 0 4px 0 10px; margin: 0 1px 0 0; flex-shrink: 1;
    background-color: #29292D; border-radius: 4px 4px 0 0; min-width: 40px;
}
.dock-tab:hover { background-color: #34343A; }
.dock-tab--active { background-color: #2E2E33; border-top-width: 2px; border-color: #4C8BF5; }
.dock-tab__title { padding: 0 4px 0 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; color: #A8A8B0; }
.dock-tab--active .dock-tab__title { color: #E8E8EE; }
.dock-tab__close { width: 16px; height: 16px; border-radius: 3px; flex-shrink: 0; color: #8A8A94; }
.dock-tab__close:hover { background-color: #4A4A52; color: #F0F0F2; }
.dock-splitter { position: absolute; }
.dock-splitter:hover { background-color: #3B5E9C; }
.dock-splitter--h { cursor: resize-horizontal; }
.dock-splitter--v { cursor: resize-vertical; }
.dock-drop { position: absolute; background-color: rgba(76, 139, 245, 0.28); border-width: 2px; border-color: #4C8BF5; border-radius: 3px; }
.dock-ghost { position: absolute; background-color: #3B5E9C; border-radius: 3px; padding: 2px 8px; color: #F0F0F2; }
.float-frame { background-color: #202023; border-width: 1px; border-color: #3A3A40; }
.float-frame--focused { border-color: #4C8BF5; }
.float-title {
    position: absolute; flex-direction: row; align-items: center; padding: 0 4px 0 10px; background-color: #26262A;
}
.float-frame--focused .float-title { background-color: #2B3448; }
.float-title__text { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #A8A8B0; }
.float-frame--focused .float-title__text { color: #E8E8EE; }
.float-edge { position: absolute; }
.float-edge--h { cursor: resize-horizontal; }
.float-edge--v { cursor: resize-vertical; }
.float-edge--nwse { cursor: resize-up-left; }
.float-edge--nesw { cursor: resize-up-right; }
)USS";

std::string Px(float v) {
    char b[32];
    std::snprintf(b, sizeof(b), "%gpx", std::round(v));
    return b;
}

void CloseGlyph(VisualElement* close) {
    close->generateVisualContent = [close](Painter& p, const Rect& r) {
        Color c = close->Style().color;
        float cx = r.w * 0.5f, cy = r.h * 0.5f, s = 3.5f;
        p.BeginPath(); p.MoveTo({cx - s, cy - s}); p.LineTo({cx + s, cy + s}); p.Stroke(c, 1.4f);
        p.BeginPath(); p.MoveTo({cx + s, cy - s}); p.LineTo({cx - s, cy + s}); p.Stroke(c, 1.4f);
    };
}

// The frame's own ImGui window ("###" in a key would make it the content window's ID).
std::string FrameWindowName(const std::string& key) {
    std::string n = "##Float_" + key;
    std::replace(n.begin() + 8, n.end(), '#', '_');
    return n;
}

void Place(VisualElement* e, float x, float y, float w, float h) {
    e->SetStyle("left", Px(x));
    e->SetStyle("top", Px(y));
    e->SetStyle("width", Px(std::max(0.0f, w)));
    e->SetStyle("height", Px(std::max(0.0f, h)));
}
}  // namespace

DockManager& Dock() {
    static DockManager* d = new DockManager();   // leaked: outlives the toolkit statics at exit
    return *d;
}
void SetToolkitDocking(bool on) { g_enabled = on; }
bool ToolkitDocking() { return g_enabled; }

bool DockBegin(const char* name, bool* open, ImGuiWindowFlags flags) {
    if (!g_enabled) return ImGui::Begin(name, open, flags);
    return Dock().Begin(name, open, flags);
}

std::string DockManager::KeyOf(const std::string& name) {
    size_t p = name.find("###");
    return p == std::string::npos ? name : name.substr(p);
}

std::string DockManager::TitleOf(const std::string& name) {
    size_t p = name.find("##");
    return p == std::string::npos ? name : name.substr(0, p);
}

// ------------------------------------------------------------------ tree
std::unique_ptr<DockManager::Node> DockManager::FromJson(const Json& j, Node* parent) const {
    if (!j.is_object()) return nullptr;
    auto n = std::make_unique<Node>();
    n->parent = parent;
    if (j.contains("split")) {
        n->split = true;
        n->vertical = j.value("split", std::string("h")) == "v";
        n->ratio = std::clamp(j.value("ratio", 0.5f), 0.02f, 0.98f);
        n->a = FromJson(j.value("a", Json()), n.get());
        n->b = FromJson(j.value("b", Json()), n.get());
        if (!n->a || !n->b) return n->a ? std::move(n->a) : std::move(n->b);
        return n;
    }
    for (auto& t : j.value("tabs", Json::array())) if (t.is_string()) n->tabs.push_back(t.get<std::string>());
    n->active = j.value("active", n->tabs.empty() ? std::string() : n->tabs[0]);
    return n;
}

Json DockManager::ToJson(const Node* n) const {
    if (!n) return Json();
    if (n->split)
        return Json::object({{"split", n->vertical ? "v" : "h"}, {"ratio", n->ratio}, {"a", ToJson(n->a.get())}, {"b", ToJson(n->b.get())}});
    return Json::object({{"tabs", n->tabs}, {"active", n->active}});
}

void DockManager::Load(const Json& j) {
    root_ = FromJson(j, nullptr);
    if (root_) root_->parent = nullptr;
    if (root_ && !root_->split && root_->tabs.empty()) root_.reset();
    if (j.is_object() && j.contains("floating") && j["floating"].is_object())
        for (auto& [k, r] : j["floating"].items()) {
            if (!r.is_array() || r.size() != 4) continue;
            WindowInfo& w = windows_[k];
            w.hasFrame = true;
            w.framePos = ImVec2(r[0].get<float>(), r[1].get<float>());
            w.frameSize = ImVec2(r[2].get<float>(), r[3].get<float>());
        }
    splitDrag_ = nullptr;
    dropLeaf_ = nullptr;
    chromeSig_.clear();
}

Json DockManager::Save() const {
    Json j = ToJson(root_.get());
    if (!j.is_object()) j = Json::object({{"tabs", Json::array()}});
    Json fl = Json::object();
    for (auto& [k, w] : windows_)
        if (w.hasFrame && !FindLeaf(root_.get(), k))
            fl[k] = Json::array({w.framePos.x, w.framePos.y, w.frameSize.x, w.frameSize.y});
    if (!fl.empty()) j["floating"] = fl;
    return j;
}

DockManager::Node* DockManager::FindLeaf(Node* n, const std::string& key) const {
    if (!n) return nullptr;
    if (!n->split) return std::find(n->tabs.begin(), n->tabs.end(), key) != n->tabs.end() ? n : nullptr;
    if (Node* r = FindLeaf(n->a.get(), key)) return r;
    return FindLeaf(n->b.get(), key);
}

bool DockManager::IsDocked(const std::string& name) const { return FindLeaf(root_.get(), KeyOf(name)) != nullptr; }

bool DockManager::Visible(const std::string& key) const {
    auto it = windows_.find(key);
    return it != windows_.end() && it->second.lastFrame >= frame_ - 1;
}

// Removes a window from its group; an empty group goes away and its sibling takes the parent's place.
void DockManager::Remove(const std::string& key) {
    Node* leaf = FindLeaf(root_.get(), key);
    if (!leaf) return;
    leaf->tabs.erase(std::remove(leaf->tabs.begin(), leaf->tabs.end(), key), leaf->tabs.end());
    if (leaf->active == key) leaf->active = leaf->tabs.empty() ? std::string() : leaf->tabs[0];
    if (!leaf->tabs.empty()) return;
    Node* parent = leaf->parent;
    if (!parent) { root_.reset(); return; }
    std::unique_ptr<Node> sibling = parent->a.get() == leaf ? std::move(parent->b) : std::move(parent->a);
    Node* grand = parent->parent;
    sibling->parent = grand;
    if (!grand) root_ = std::move(sibling);
    else if (grand->a.get() == parent) grand->a = std::move(sibling);
    else grand->b = std::move(sibling);
    if (splitDrag_ == parent) splitDrag_ = nullptr;
}

void DockManager::Dock(const std::string& name, const std::string& target, Zone zone) {
    std::string key = KeyOf(name), tkey = KeyOf(target);
    if (zone == None) return;
    if (zone == Float) {
        Remove(key);
        WindowInfo& w = windows_[key];
        w.floatRequest = true;
        w.floatPos = ImGui::GetIO().MousePos;
        dirty = true;
        return;
    }
    if (key == tkey && zone == Center) return;
    Node* targetLeaf = FindLeaf(root_.get(), tkey);
    // Docking next to itself as the only tab of its group would remove the target: nothing to do.
    if (targetLeaf && targetLeaf->tabs.size() == 1 && targetLeaf->tabs[0] == key) return;
    Remove(key);
    targetLeaf = FindLeaf(root_.get(), tkey);
    if (!targetLeaf) {
        if (!root_) {
            root_ = std::make_unique<Node>();
            root_->tabs = {key};
            root_->active = key;
            dirty = true;
        }
        return;
    }
    if (zone == Center) {
        targetLeaf->tabs.push_back(key);
        targetLeaf->active = key;
    } else {
        // The leaf becomes a split of (old content, new group) in the right order.
        auto old = std::make_unique<Node>();
        old->tabs = std::move(targetLeaf->tabs);
        old->active = targetLeaf->active;
        auto fresh = std::make_unique<Node>();
        fresh->tabs = {key};
        fresh->active = key;
        targetLeaf->tabs.clear();
        targetLeaf->active.clear();
        targetLeaf->split = true;
        targetLeaf->vertical = zone == Top || zone == Bottom;
        targetLeaf->ratio = (zone == Left || zone == Top) ? 0.35f : 0.65f;
        old->parent = fresh->parent = targetLeaf;
        if (zone == Left || zone == Top) { targetLeaf->a = std::move(fresh); targetLeaf->b = std::move(old); }
        else { targetLeaf->a = std::move(old); targetLeaf->b = std::move(fresh); }
    }
    dirty = true;
}

void DockManager::Focus(const std::string& name) {
    std::string key = KeyOf(name);
    if (Node* leaf = FindLeaf(root_.get(), key)) {
        leaf->active = key;
        auto it = windows_.find(key);
        ImGui::SetWindowFocus(it != windows_.end() ? it->second.name.c_str() : name.c_str());
        return;
    }
    auto it = windows_.find(key);
    ImGui::SetWindowFocus(it != windows_.end() ? it->second.name.c_str() : name.c_str());
}

// ------------------------------------------------------------------ layout
void DockManager::Layout(Node* n, float x, float y, float w, float h) {
    n->x = x; n->y = y; n->w = w; n->h = h;
    if (!n->split) {
        n->visible = false;
        for (auto& t : n->tabs) if (Visible(t)) n->visible = true;
        if (n->visible && !Visible(n->active))
            for (auto& t : n->tabs) if (Visible(t)) { n->active = t; break; }
        return;
    }
    // Lay out with the children's visibility of this frame: a side with nothing open gives its space away.
    Layout(n->a.get(), x, y, w, h);
    Layout(n->b.get(), x, y, w, h);
    bool av = n->a->visible, bv = n->b->visible;
    n->visible = av || bv;
    if (av && bv) {
        if (n->vertical) {
            float ha = std::round((h - kSplitter) * n->ratio);
            Layout(n->a.get(), x, y, w, ha);
            Layout(n->b.get(), x, y + ha + kSplitter, w, h - ha - kSplitter);
        } else {
            float wa = std::round((w - kSplitter) * n->ratio);
            Layout(n->a.get(), x, y, wa, h);
            Layout(n->b.get(), x + wa + kSplitter, y, w - wa - kSplitter, h);
        }
    }
}

DockManager::Node* DockManager::LeafAt(Node* n, float x, float y) const {
    if (!n || !n->visible) return nullptr;
    if (x < n->x || y < n->y || x >= n->x + n->w || y >= n->y + n->h) return nullptr;
    if (!n->split) return n;
    if (Node* r = LeafAt(n->a.get(), x, y)) return r;
    return LeafAt(n->b.get(), x, y);
}

// ------------------------------------------------------------------ chrome
std::string DockManager::Signature() const {
    std::string s;
    std::function<void(const Node*)> walk = [&](const Node* n) {
        if (!n || !n->visible) return;
        char b[96];
        std::snprintf(b, sizeof(b), "%d %g %g %g %g|", (int)n->split, n->x, n->y, n->w, n->h);
        s += b;
        if (n->split) { walk(n->a.get()); walk(n->b.get()); return; }
        s += n->active + ":";
        for (auto& t : n->tabs)
            if (Visible(t)) {
                auto it = windows_.find(t);
                s += (it != windows_.end() ? it->second.title : t) + (it != windows_.end() && it->second.open ? "x" : "") + ",";
            }
    };
    walk(root_.get());
    return s;
}

void DockManager::BuildChrome() {
    VisualElement* root = chrome_->Root();
    root->Clear();
    std::function<void(Node*)> walk = [&](Node* n) {
        if (!n || !n->visible) return;
        if (n->split) {
            if (n->a->visible && n->b->visible) {
                auto* sp = root->AddNew<VisualElement>();
                sp->AddClass("dock-splitter");
                sp->AddClass(n->vertical ? "dock-splitter--v" : "dock-splitter--h");
                if (n->vertical) Place(sp, n->x, n->b->y - kSplitter, n->w, kSplitter);
                else Place(sp, n->b->x - kSplitter, n->y, kSplitter, n->h);
                sp->RegisterCallback(EventType::PointerDown, [this, n](Event& e) {
                    if (e.button == 0) splitDrag_ = n;
                    e.StopPropagation();
                });
            }
            walk(n->a.get());
            walk(n->b.get());
            return;
        }
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("dock-bar");
        Place(bar, n->x, n->y, n->w, kTabBarH);
        for (auto& key : n->tabs) {
            if (!Visible(key)) continue;
            WindowInfo& info = windows_[key];
            auto* tab = bar->AddNew<VisualElement>();
            tab->AddClass("dock-tab");
            tab->EnableClass("dock-tab--active", key == n->active);
            tab->tooltip = info.title;
            tab->AddNew<Label>(info.title)->AddClass("dock-tab__title");
            std::string k = key;
            tab->RegisterCallback(EventType::PointerDown, [this, n, k](Event& e) {
                if (e.button == 0) {
                    n->active = k;
                    auto it = windows_.find(k);
                    if (it != windows_.end()) ImGui::SetWindowFocus(it->second.name.c_str());
                    tabPress_ = k;
                    pressAt_ = ImGui::GetIO().MousePos;
                    chromeSig_.clear();
                } else if (e.button == 2) {   // middle click closes
                    auto it = windows_.find(k);
                    if (it != windows_.end() && it->second.open) *it->second.open = false;
                }
            });
            if (info.open) {
                auto* close = tab->AddNew<VisualElement>();
                close->AddClass("dock-tab__close");
                close->tooltip = "Close";
                CloseGlyph(close);
                close->RegisterCallback(EventType::PointerDown, [this, k](Event& e) {
                    e.StopPropagation();
                    if (e.button != 0) return;
                    auto it = windows_.find(k);
                    if (it != windows_.end() && it->second.open) *it->second.open = false;
                });
            }
        }
    };
    walk(root_.get());
}

void DockManager::BeginFrame(Renderer& renderer, ImVec2 pos, ImVec2 size) {
    ++frame_;
    renderer_ = &renderer;
    pos_ = pos;
    size_ = size;
    if (!chrome_) {
        chrome_ = std::make_unique<UIToolkitHost>(renderer, "Dock");
        chrome_->Panel().AddThemeSheet(StyleSheet::Parse(kDockUss, "builtin:dock.uss"));
        chrome_->Root()->AddClass("dock-root");
        overlay_ = std::make_unique<UIToolkitHost>(renderer, "Dock Overlay");
        overlay_->Panel().AddThemeSheet(StyleSheet::Parse(kDockUss, "builtin:dock.uss"));
        overlay_->Root()->SetInlineStyle("background-color: rgba(0, 0, 0, 0)");
    }
    if (root_) Layout(root_.get(), 0, 0, size.x, size.y);
    std::string sig = Signature();
    if (sig != chromeSig_) {
        chromeSig_ = sig;
        BuildChrome();
    }
    // The chrome lives in a background window behind the docked windows.
    ImGui::SetNextWindowPos(pos);
    ImGui::SetNextWindowSize(size);
    ImGui::SetNextWindowViewport(ImGui::GetMainViewport()->ID);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 0.0f);
    ImGui::Begin("##DockHost", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoBringToFrontOnFocus |
                                            ImGuiWindowFlags_NoNavFocus | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoSavedSettings);
    ImGui::PopStyleVar(3);
    ImGui::BringWindowToDisplayBack(ImGui::GetCurrentWindow());
    chrome_->Draw("dock");
    ImGui::End();
}

bool DockManager::Begin(const char* name, bool* open, ImGuiWindowFlags flags) {
    std::string key = KeyOf(name);
    WindowInfo& info = windows_[key];
    info.name = name;
    info.title = TitleOf(name);
    info.open = open;
    bool firstSeen = info.lastFrame < frame_ - 1;
    info.lastFrame = frame_;
    // Windows that open for the first time next to a known one (e.g. Animation next to Project).
    if (!info.placed) {
        info.placed = true;
        auto it = defaultNextTo.find(key);
        if (!FindLeaf(root_.get(), key) && it != defaultNextTo.end() && FindLeaf(root_.get(), it->second)) Dock(key, it->second, Center);
    }
    Node* leaf = FindLeaf(root_.get(), key);
    const ImGuiWindowFlags dockedFlags = ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoCollapse |
                                         ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoBringToFrontOnFocus | ImGuiWindowFlags_NoSavedSettings;
    if (leaf) {
        bool shown = leaf->visible && leaf->active == key && leaf->w > 0 && !firstSeen;
        if (!shown) {
            // Inactive tab (or just opened: laid out next frame): a collapsed window off-screen, Begin returns false.
            ImGui::SetNextWindowPos(ImVec2(-30000, -30000), ImGuiCond_Always);
            ImGui::SetNextWindowCollapsed(true, ImGuiCond_Always);
            ImGuiWindowFlags hidden = (flags & ~(ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoCollapse | ImGuiWindowFlags_MenuBar)) |
                                      ImGuiWindowFlags_NoNav | ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoFocusOnAppearing |
                                      ImGuiWindowFlags_NoBringToFrontOnFocus | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoSavedSettings;
            return ImGui::Begin(name, nullptr, hidden);
        }
        ImVec2 p(pos_.x + leaf->x, pos_.y + leaf->y + kTabBarH);
        ImVec2 s(leaf->w, std::max(1.0f, leaf->h - kTabBarH));
        ImGui::SetNextWindowPos(p, ImGuiCond_Always);
        ImGui::SetNextWindowSize(s, ImGuiCond_Always);
        ImGui::SetNextWindowCollapsed(false, ImGuiCond_Always);
        info.lastSize = s;
        ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 0.0f);
        bool r = ImGui::Begin(name, nullptr, flags | dockedFlags);
        ImGui::PopStyleVar();
        return r;
    }
    // Floating: the toolkit frame in its own window, the content window inside it and drawn right above it.
    if (info.floatRequest) {
        info.hasFrame = true;
        info.framePos = ImVec2(info.floatPos.x - 60, info.floatPos.y - kTitleH * 0.5f);
        info.frameSize = ImVec2(std::min(info.lastSize.x + kBorder * 2, size_.x * 0.6f), std::min(info.lastSize.y + kTitleH + kBorder, size_.y * 0.7f));
        // Fully inside the viewport where possible.
        ImGuiViewport* vp = ImGui::GetMainViewport();
        info.framePos.x = std::max(vp->Pos.x, std::min(info.framePos.x, vp->Pos.x + vp->Size.x - info.frameSize.x));
        info.framePos.y = std::max(vp->Pos.y, std::min(info.framePos.y, vp->Pos.y + vp->Size.y - info.frameSize.y));
    } else if (!info.hasFrame) {
        info.hasFrame = true;
        ImGuiWindow* old = ImGui::FindWindowByName(name);
        if (old && old->Pos.x > -10000 && old->Size.x > 50) {
            info.framePos = ImVec2(old->Pos.x - kBorder, old->Pos.y - kTitleH);
            info.frameSize = ImVec2(old->Size.x + kBorder * 2, old->Size.y + kTitleH + kBorder);
        } else {
            // A size the window asked for (SetNextWindowSize before DockBegin), else the last known one.
            ImGuiContext& gc = *ImGui::GetCurrentContext();
            ImVec2 want = (gc.NextWindowData.HasFlags & ImGuiNextWindowDataFlags_HasSize) ? gc.NextWindowData.SizeVal : info.lastSize;
            want.x = std::min(want.x, size_.x * 0.9f);
            want.y = std::min(want.y, size_.y * 0.9f);
            info.frameSize = ImVec2(want.x + kBorder * 2, want.y + kTitleH + kBorder);
            info.framePos = ImVec2(pos_.x + (size_.x - info.frameSize.x) * 0.5f, pos_.y + (size_.y - info.frameSize.y) * 0.4f);
        }
    }
    // A window that just became floating starts above the docked windows (it may keep a docked window's place).
    bool raise = false;
    if (info.floatRequest || firstSeen || !info.frame) raise = true;
    info.floatRequest = false;
    BeginFloatFrame(key, info);
    ImGuiWindow* frameWin = ImGui::FindWindowByName(FrameWindowName(key).c_str());
    ImVec2 cp(info.framePos.x + kBorder, info.framePos.y + kTitleH);
    ImVec2 cs(std::max(1.0f, info.frameSize.x - kBorder * 2), std::max(1.0f, info.frameSize.y - kTitleH - kBorder));
    ImGui::SetNextWindowPos(cp, ImGuiCond_Always);
    ImGui::SetNextWindowSize(cs, ImGuiCond_Always);
    ImGui::SetNextWindowCollapsed(false, ImGuiCond_Always);
    const ImGuiWindowFlags floatFlags = ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoMove |
                                        ImGuiWindowFlags_NoCollapse | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoSavedSettings;
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 0.0f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    bool r = ImGui::Begin(name, nullptr, flags | floatFlags);
    ImGui::PopStyleVar(2);
    ImGuiWindow* content = ImGui::GetCurrentWindow();
    if (raise) ImGui::BringWindowToDisplayFront(content);
    if (frameWin && frameWin != content) ImGui::BringWindowToDisplayBehind(frameWin, content);
    // A click on the frame focuses the frame window: hand the focus to the content.
    if (frameWin && ImGui::GetCurrentContext()->NavWindow == frameWin) ImGui::FocusWindow(content);
    info.focused = ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows);
    info.lastSize = cs;
    return r;
}

void DockManager::BuildFrame(const std::string& key, WindowInfo& info) {
    VisualElement* root = info.frame->Root();
    root->Clear();
    root->AddClass("float-frame");
    root->EnableClass("float-frame--focused", info.focused);
    float w = info.frameSize.x, h = info.frameSize.y;
    std::string k = key;
    auto* title = root->AddNew<VisualElement>();
    title->AddClass("float-title");
    Place(title, 0, 0, w - 2, kTitleH - 1);
    title->AddNew<Label>(info.title)->AddClass("float-title__text");
    title->tooltip = info.title;
    title->RegisterCallback(EventType::PointerDown, [this, k](Event& e) {
        if (e.button != 0) return;
        WindowInfo& wi = windows_[k];
        ImGui::SetWindowFocus(wi.name.c_str());
        moveDrag_ = k;
        pressAt_ = ImGui::GetIO().MousePos;
        moveOffset_ = ImVec2(pressAt_.x - wi.framePos.x, pressAt_.y - wi.framePos.y);
    });
    if (info.open) {
        auto* close = title->AddNew<VisualElement>();
        close->AddClass("dock-tab__close");
        close->tooltip = "Close";
        CloseGlyph(close);
        close->RegisterCallback(EventType::PointerDown, [this, k](Event& e) {
            e.StopPropagation();
            if (e.button != 0) return;
            auto it = windows_.find(k);
            if (it != windows_.end() && it->second.open) *it->second.open = false;
        });
    }
    // Resize edges and corners (on top of the title's upper edge).
    const float b = kBorder, c = 10.0f;
    struct Edge { int edges; float x, y, w, h; const char* cls; };
    const Edge edges[] = {
        {1, 0, c, b, h - 2 * c, "float-edge--h"},       {2, w - b, c, b, h - 2 * c, "float-edge--h"},
        {4, c, 0, w - 2 * c, 3, "float-edge--v"},       {8, c, h - b, w - 2 * c, b, "float-edge--v"},
        {5, 0, 0, c, 3, "float-edge--nwse"},            {10, w - c, h - c, c, c, "float-edge--nwse"},
        {6, w - c, 0, c, 3, "float-edge--nesw"},        {9, 0, h - c, c, c, "float-edge--nesw"},
    };
    for (const Edge& ed : edges) {
        auto* e = root->AddNew<VisualElement>();
        e->AddClass("float-edge");
        e->AddClass(ed.cls);
        Place(e, ed.x, ed.y, ed.w, ed.h);
        int mask = ed.edges;
        e->RegisterCallback(EventType::PointerDown, [this, k, mask](Event& ev) {
            ev.StopPropagation();
            if (ev.button != 0) return;
            WindowInfo& wi = windows_[k];
            ImGui::SetWindowFocus(wi.name.c_str());
            resizeDrag_ = k;
            resizeEdges_ = mask;
            resizeMouse_ = ImGui::GetIO().MousePos;
            resizePos_ = wi.framePos;
            resizeSize_ = wi.frameSize;
        });
    }
    // A click anywhere on the frame brings the window to the front.
    root->RegisterCallback(EventType::PointerDown, [this, k](Event&) {
        auto it = windows_.find(k);
        if (it != windows_.end()) ImGui::SetWindowFocus(it->second.name.c_str());
    });
}

void DockManager::BeginFloatFrame(const std::string& key, WindowInfo& info) {
    // Keep the title bar reachable inside the main viewport.
    ImGuiViewport* vp = ImGui::GetMainViewport();
    info.frameSize.x = std::max(info.frameSize.x, kMinW);
    info.frameSize.y = std::max(info.frameSize.y, kMinH);
    info.framePos.x = std::clamp(info.framePos.x, vp->Pos.x - info.frameSize.x + 80, vp->Pos.x + vp->Size.x - 80);
    info.framePos.y = std::clamp(info.framePos.y, vp->Pos.y, vp->Pos.y + vp->Size.y - kTitleH);
    if (!info.frame && renderer_) {
        info.frame = std::make_shared<UIToolkitHost>(*renderer_, "Floating Window Frame");
        info.frame->Panel().AddThemeSheet(StyleSheet::Parse(kDockUss, "builtin:dock.uss"));
    }
    if (!info.frame) return;
    char b[160];
    std::snprintf(b, sizeof(b), "|%g %g|%d%d", info.frameSize.x, info.frameSize.y, (int)info.focused, (int)(info.open != nullptr));
    std::string sig = info.title + b;
    if (sig != info.frameSig) {
        info.frameSig = sig;
        BuildFrame(key, info);
    }
    ImGui::SetNextWindowPos(info.framePos, ImGuiCond_Always);
    ImGui::SetNextWindowSize(info.frameSize, ImGuiCond_Always);
    ImGui::SetNextWindowViewport(vp->ID);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 0.0f);
    ImGui::Begin(FrameWindowName(key).c_str(), nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings |
                                                         ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoBringToFrontOnFocus | ImGuiWindowFlags_NoNav |
                                                         ImGuiWindowFlags_NoScrollWithMouse | ImGuiWindowFlags_NoFocusOnAppearing);
    ImGui::PopStyleVar(3);
    info.frame->Draw("frame", info.frameSize);
    ImGui::End();
}

// ------------------------------------------------------------------ drag & drop
// A window of the drop group other than the dragged one (it identifies the group after the dragged one leaves).
std::string DockManager::TargetIn(const Node* leaf) const {
    for (auto& t : leaf->tabs) if (t != dragging_) return t;
    return leaf->tabs.empty() ? std::string() : leaf->tabs.front();
}


void DockManager::ComputeDrop(ImVec2 mouse) {
    float x = mouse.x - pos_.x, y = mouse.y - pos_.y;
    dropZone_ = None;
    dropLeaf_ = nullptr;
    bool inside = x >= 0 && y >= 0 && x < size_.x && y < size_.y;
    if (!inside) {
        dropZone_ = draggingFloating_ ? None : Float;
        return;
    }
    if (!root_ || !root_->visible) {   // empty dock area: the window becomes its only group
        dropZone_ = Center;
        dropRect_[0] = 0; dropRect_[1] = 0; dropRect_[2] = size_.x; dropRect_[3] = size_.y;
        return;
    }
    Node* leaf = LeafAt(root_.get(), x, y);
    if (!leaf) { dropZone_ = draggingFloating_ ? None : Float; return; }
    dropLeaf_ = leaf;
    float lx = (x - leaf->x) / leaf->w, ly = (y - leaf->y) / leaf->h;
    // A floating window moved over a group docks only on its tab bar or near its sides (elsewhere it just moves).
    float band = draggingFloating_ ? 0.12f : 0.25f;
    if (y - leaf->y < kTabBarH) dropZone_ = Center;
    else if (lx < band) dropZone_ = Left;
    else if (lx > 1 - band) dropZone_ = Right;
    else if (ly < band) dropZone_ = Top;
    else if (ly > 1 - band) dropZone_ = Bottom;
    else dropZone_ = draggingFloating_ ? None : Center;
    if (dropZone_ == None) { dropLeaf_ = nullptr; return; }
    // A tab dropped on its own group's content undocks the window (on its tab bar: nothing changes).
    if (!draggingFloating_ && std::find(leaf->tabs.begin(), leaf->tabs.end(), dragging_) != leaf->tabs.end()) {
        bool onBar = y - leaf->y < kTabBarH;
        dropZone_ = onBar ? None : Float;
        dropLeaf_ = nullptr;
        return;
    }
    float rx = leaf->x, ry = leaf->y, rw = leaf->w, rh = leaf->h;
    switch (dropZone_) {
        case Left: rw *= 0.5f; break;
        case Right: rx += rw * 0.5f; rw *= 0.5f; break;
        case Top: rh *= 0.5f; break;
        case Bottom: ry += rh * 0.5f; rh *= 0.5f; break;
        default: break;
    }
    dropRect_[0] = rx; dropRect_[1] = ry; dropRect_[2] = rw; dropRect_[3] = rh;
}

void DockManager::EndFrame() {
    ImGuiIO& io = ImGui::GetIO();
    // Splitters.
    if (splitDrag_) {
        if (!ImGui::IsMouseDown(0)) {
            splitDrag_ = nullptr;
            dirty = true;
        } else {
            Node* n = splitDrag_;
            float m = n->vertical ? io.MousePos.y - pos_.y - n->y : io.MousePos.x - pos_.x - n->x;
            float len = (n->vertical ? n->h : n->w) - kSplitter;
            if (len > 1) n->ratio = std::clamp(m / len, 0.05f, 0.95f);
        }
    }
    // A pressed tab becomes a drag after a few pixels.
    if (!tabPress_.empty()) {
        if (!ImGui::IsMouseDown(0)) tabPress_.clear();
        else if (std::fabs(io.MousePos.x - pressAt_.x) + std::fabs(io.MousePos.y - pressAt_.y) > 8) {
            dragging_ = tabPress_;
            draggingFloating_ = false;
            tabPress_.clear();
        }
    }
    // Floating frames: moved by the title (a drag over the dock area docks after a few pixels), resized by the edges.
    if (!moveDrag_.empty()) {
        WindowInfo& w = windows_[moveDrag_];
        if (!ImGui::IsMouseDown(0)) {
            moveDrag_.clear();
            dirty = true;
        } else {
            w.framePos = ImVec2(io.MousePos.x - moveOffset_.x, io.MousePos.y - moveOffset_.y);
            if (dragging_.empty() && std::fabs(io.MousePos.x - pressAt_.x) + std::fabs(io.MousePos.y - pressAt_.y) > 6) {
                dragging_ = moveDrag_;
                draggingFloating_ = true;
            }
        }
    }
    if (!resizeDrag_.empty()) {
        if (!ImGui::IsMouseDown(0)) {
            resizeDrag_.clear();
            dirty = true;
        } else {
            WindowInfo& w = windows_[resizeDrag_];
            float dx = io.MousePos.x - resizeMouse_.x, dy = io.MousePos.y - resizeMouse_.y;
            ImVec2 p = resizePos_, s = resizeSize_;
            if (resizeEdges_ & 1) { float nw = std::max(kMinW, s.x - dx); p.x += s.x - nw; s.x = nw; }
            if (resizeEdges_ & 2) s.x = std::max(kMinW, s.x + dx);
            if (resizeEdges_ & 4) { float nh = std::max(kMinH, s.y - dy); p.y += s.y - nh; s.y = nh; }
            if (resizeEdges_ & 8) s.y = std::max(kMinH, s.y + dy);
            w.framePos = p;
            w.frameSize = s;
        }
    }
    if (draggingFloating_ && !dragging_.empty()) {
        bool moving = !moveDrag_.empty();
        if (!moving && !ImGui::IsMouseDown(0)) {
            // Released: dock where it was dropped (a floating window needs a zone over a group).
            ComputeDrop(io.MousePos);
            if (dropZone_ != None && dropZone_ != Float) {
                    if (dropLeaf_) Dock(dragging_, TargetIn(dropLeaf_), dropZone_);
                else Dock(dragging_, dragging_, Center);
            }
            dragging_.clear();
            draggingFloating_ = false;
        } else if (!moving) {
            dragging_.clear();
            draggingFloating_ = false;
        }
    }
    if (!draggingFloating_ && !dragging_.empty() && !ImGui::IsMouseDown(0)) {
        ComputeDrop(io.MousePos);
        if (dropZone_ == Float) Dock(dragging_, "", Float);
        else if (dropZone_ != None && dropLeaf_) Dock(dragging_, TargetIn(dropLeaf_), dropZone_);
        dragging_.clear();
    }

    // Drop overlay above every window while dragging.
    if (dragging_.empty()) return;
    ComputeDrop(io.MousePos);
    VisualElement* root = overlay_->Root();
    root->Clear();
    if (dropZone_ != None && dropZone_ != Float) {
        auto* d = root->AddNew<VisualElement>();
        d->AddClass("dock-drop");
        Place(d, dropRect_[0], dropRect_[1], dropRect_[2], dropRect_[3]);
    }
    auto it = windows_.find(dragging_);
    auto* ghost = root->AddNew<Label>(it != windows_.end() ? it->second.title : dragging_);
    ghost->AddClass("dock-ghost");
    ghost->SetStyle("left", Px(io.MousePos.x - pos_.x + 12));
    ghost->SetStyle("top", Px(io.MousePos.y - pos_.y + 12));
    if (draggingFloating_) ghost->SetStyle("display", "none");
    ImGui::SetNextWindowPos(pos_);
    ImGui::SetNextWindowSize(size_);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0.0f);
    ImGui::Begin("##DockOverlay", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs | ImGuiWindowFlags_NoBackground |
                                               ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoNav |
                                               ImGuiWindowFlags_NoFocusOnAppearing);
    ImGui::PopStyleVar(2);
    ImGui::BringWindowToDisplayFront(ImGui::GetCurrentWindow());
    overlay_->Draw("dockoverlay");
    ImGui::End();
}

}  // namespace prism::editor
