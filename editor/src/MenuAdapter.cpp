// Prism Engine editor — menu adapter: ImGui-style menu code drawn directly, recorded as toolkit menus or replayed.
#include "MenuAdapter.h"

#include <imgui.h>


#include <map>
#include <set>

namespace prism::editor::menu {

namespace {
enum class Mode { Direct, Record, Activate, Titles };

struct State {
    Mode mode = Mode::Direct;
    // Record: the item lists being filled (one per open submenu) and the current path of indices.
    std::vector<std::vector<uitk::MenuItem>*> lists;
    std::vector<int> path;          // index of the next item at each depth (Record / Activate)
    std::function<void(const std::vector<int>&)> activate;
    // Activate: the chosen path; `depth` counts submenus entered along it.
    std::vector<int> target;
    int depth = 0;                  // menus entered (all modes)
    int matched = 0;                // Activate: how many leading path entries the entered menus match
    bool done = false;
    std::vector<std::pair<std::string, bool>> titles;
};
State* g = nullptr;   // non-null while recording / activating (Direct otherwise)

std::string Text(const char* label) {
    // ImGui IDs after "##" are not shown.
    std::string s = label ? label : "";
    size_t h = s.find("##");
    return h == std::string::npos ? s : s.substr(0, h);
}

// Index of the next item at the current depth (separators and captions take none).
int NextIndex() {
    int& n = g->path.back();
    return n++;
}

std::vector<int> PathTo(int index) {
    // The counters of the enclosing levels have moved past their submenu (NextIndex post-increments).
    std::vector<int> p;
    for (size_t i = 0; i + 1 < g->path.size(); ++i) p.push_back(g->path[i] - 1);
    p.push_back(index);
    return p;
}

bool AtTarget(int index) {
    // The item is chosen when all enclosing menus are on the target path and it is the last entry.
    return !g->done && g->matched == g->depth && (int)g->target.size() == g->depth + 1 && g->target[(size_t)g->depth] == index;
}

bool Leaf(const char* label, const char* shortcut, bool checked, bool enabled, bool* toggle) {
    if (!g) {
        if (toggle) return ImGui::MenuItem(label, shortcut, toggle, enabled);
        return ImGui::MenuItem(label, shortcut, checked, enabled);
    }
    if (g->mode == Mode::Titles) return false;
    int index = NextIndex();
    if (g->mode == Mode::Record) {
        uitk::MenuItem it;
        it.text = Text(label);
        it.shortcut = shortcut ? shortcut : "";
        it.checked = toggle ? *toggle : checked;
        it.enabled = enabled;
        auto activate = g->activate;
        std::vector<int> p = PathTo(index);
        it.action = [activate, p] { if (activate) activate(p); };
        g->lists.back()->push_back(std::move(it));
        return false;
    }
    if (AtTarget(index) && enabled) {
        g->done = true;
        if (toggle) *toggle = !*toggle;
        return true;
    }
    return false;
}
}  // namespace

bool Direct() { return g == nullptr; }

namespace {
std::function<bool()> g_toolkit;
std::function<void(std::vector<uitk::MenuItem>)> g_show;
std::set<ImGuiID> g_openRequests;
std::map<ImGuiID, std::vector<int>> g_pending;
struct PopupFrame { State* prev; std::unique_ptr<State> st; std::vector<uitk::MenuItem> root; bool recording; };
std::vector<std::unique_ptr<PopupFrame>> g_popups;
bool Toolkit() { return g_toolkit && g_toolkit(); }
}  // namespace

void SetToolkitPopups(std::function<bool()> enabled, std::function<void(std::vector<uitk::MenuItem>)> show) {
    g_toolkit = std::move(enabled);
    g_show = std::move(show);
}

void OpenPopup(const char* id) {
    if (!Toolkit()) { ImGui::OpenPopup(id); return; }
    g_openRequests.insert(ImGui::GetID(id));
}

bool BeginPopup(const char* id) {
    if (!Toolkit()) return ImGui::BeginPopup(id);
    ImGuiID key = ImGui::GetID(id);
    auto frame = std::make_unique<PopupFrame>();
    frame->st = std::make_unique<State>();
    if (g_openRequests.erase(key)) {
        // Record the body as a toolkit menu; choosing an item queues its path for this popup.
        frame->recording = true;
        frame->st->mode = Mode::Record;
        frame->st->lists.push_back(&frame->root);
        frame->st->path.push_back(0);
        frame->st->activate = [key](const std::vector<int>& path) { g_pending[key] = path; };
    } else if (auto it = g_pending.find(key); it != g_pending.end()) {
        frame->recording = false;
        frame->st->mode = Mode::Activate;
        frame->st->path.push_back(0);
        frame->st->target = it->second;
        g_pending.erase(it);
    } else {
        return false;
    }
    frame->prev = g;
    g = frame->st.get();
    g_popups.push_back(std::move(frame));
    return true;
}

bool BeginPopupContextItem(const char* id) {
    if (!Toolkit()) return ImGui::BeginPopupContextItem(id);
    if (ImGui::IsItemClicked(ImGuiMouseButton_Right)) OpenPopup(id);
    return BeginPopup(id);
}

void EndPopup() {
    if (g_popups.empty()) { ImGui::EndPopup(); return; }
    std::unique_ptr<PopupFrame> frame = std::move(g_popups.back());
    g_popups.pop_back();
    g = frame->prev;
    if (frame->recording) {
        while (!frame->root.empty() && frame->root.back().separator) frame->root.pop_back();
        if (!frame->root.empty() && g_show) g_show(std::move(frame->root));
    }
}

bool BeginMenu(const char* label, bool enabled) {
    if (!g) return ImGui::BeginMenu(label, enabled);
    if (g->mode == Mode::Titles) {
        if (g->depth == 0) g->titles.push_back({Text(label), enabled});
        return false;
    }
    int index = NextIndex();
    if (g->mode == Mode::Record) {
        uitk::MenuItem it;
        it.text = Text(label);
        it.enabled = enabled;
        g->lists.back()->push_back(std::move(it));
        if (!enabled) return false;
        g->lists.push_back(&g->lists.back()->back().children);
        g->path.push_back(0);
        ++g->depth;
        return true;
    }
    // Activate: enter only the menus on the chosen path.
    bool onPath = g->matched == g->depth && g->depth < (int)g->target.size() && g->target[(size_t)g->depth] == index;
    if (!onPath || !enabled || g->done) return false;
    ++g->matched;
    g->path.push_back(0);
    ++g->depth;
    return true;
}

void EndMenu() {
    if (!g) { ImGui::EndMenu(); return; }
    if (g->mode == Mode::Titles) return;
    if (g->mode == Mode::Record) g->lists.pop_back();
    g->path.pop_back();
    --g->depth;
    if (g->mode == Mode::Activate && g->matched > g->depth) g->matched = g->depth;
}

bool MenuItem(const char* label, const char* shortcut, bool selected, bool enabled) { return Leaf(label, shortcut, selected, enabled, nullptr); }
bool MenuItem(const char* label, const char* shortcut, bool* selected, bool enabled) { return Leaf(label, shortcut, false, enabled, selected); }

bool Checkbox(const char* label, bool* value) {
    if (!g) return ImGui::Checkbox(label, value);
    return Leaf(label, nullptr, false, true, value);
}

void Separator() {
    if (!g) { ImGui::Separator(); return; }
    if (g->mode != Mode::Record) return;
    auto& list = *g->lists.back();
    if (!list.empty() && !list.back().separator) {
        uitk::MenuItem sep;
        sep.separator = true;
        list.push_back(std::move(sep));
    }
}

void Caption(const std::string& text) {
    if (!g) { ImGui::TextDisabled("%s", text.c_str()); return; }
    if (g->mode != Mode::Record) return;
    uitk::MenuItem it;
    it.text = text;
    it.enabled = false;
    g->lists.back()->push_back(std::move(it));
}

std::vector<uitk::MenuItem> Record(const std::function<void()>& build, const std::function<void(const std::vector<int>&)>& activate) {
    std::vector<uitk::MenuItem> root;
    State st;
    st.mode = Mode::Record;
    st.lists.push_back(&root);
    st.path.push_back(0);
    st.activate = activate;
    State* prev = g;
    g = &st;
    build();
    g = prev;
    // No trailing separators.
    std::function<void(std::vector<uitk::MenuItem>&)> trim = [&](std::vector<uitk::MenuItem>& l) {
        while (!l.empty() && l.back().separator) l.pop_back();
        for (auto& i : l) trim(i.children);
    };
    trim(root);
    return root;
}

void Activate(const std::function<void()>& build, const std::vector<int>& path) {
    State st;
    st.mode = Mode::Activate;
    st.path.push_back(0);
    st.target = path;
    State* prev = g;
    g = &st;
    build();
    g = prev;
}

std::vector<std::pair<std::string, bool>> Titles(const std::function<void()>& build) {
    State st;
    st.mode = Mode::Titles;
    State* prev = g;
    g = &st;
    build();
    g = prev;
    return st.titles;
}

}  // namespace prism::editor::menu
