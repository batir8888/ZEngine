// Prism Engine editor — menu adapter: ImGui-style menu code drawn directly, recorded as toolkit menus or replayed.
#include "MenuAdapter.h"

#include <imgui.h>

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
    std::vector<int> p(g->path.begin(), g->path.end() - 1);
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
