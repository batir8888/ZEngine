// Prism Engine editor — immediate-mode menu code (BeginMenu / MenuItem / Separator, the ImGui signatures) that can be
// drawn three ways: directly with ImGui (IMGUI windows and fallbacks), recorded into a uitk::MenuItem tree (UI Toolkit
// menus), or replayed to activate the item the user chose in a recorded menu (its path of item indices).
#pragma once

#include <functional>
#include <string>
#include <vector>

#include "prism/UIToolkitControls.h"

namespace prism::editor::menu {

bool BeginMenu(const char* label, bool enabled = true);
void EndMenu();
bool MenuItem(const char* label, const char* shortcut = nullptr, bool selected = false, bool enabled = true);
bool MenuItem(const char* label, const char* shortcut, bool* selected, bool enabled = true);
// A checkbox row (toggles `value` when chosen).
bool Checkbox(const char* label, bool* value);
void Separator();
// Grey caption row (not selectable).
void Caption(const std::string& text);

// True when the menu code draws with ImGui (not recording or replaying).
bool Direct();

// Records `build` (which uses the functions above) as menu items. `activate` is called with the chosen item's path;
// replay it with Activate().
std::vector<uitk::MenuItem> Record(const std::function<void()>& build, const std::function<void(const std::vector<int>&)>& activate);
// Runs `build` so that only the item at `path` reports a click (and checkboxes on it toggle).
void Activate(const std::function<void()>& build, const std::vector<int>& path);
// Top-level menu titles of a menu bar built by `build` (BeginMenu calls at depth 0), with their enabled state.
std::vector<std::pair<std::string, bool>> Titles(const std::function<void()>& build);

}  // namespace prism::editor::menu
