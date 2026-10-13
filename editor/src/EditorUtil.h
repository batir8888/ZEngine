#pragma once

#include <optional>

#include "prism/Core.h"

namespace prism::editor {

// ImGui text field bound to a std::string of any length (multi-line when `lines` > 0).
bool InputString(const char* id, std::string& s, int lines = 0);
// Label on the left, the next widget fills the rest of the row (Inspector layout).
void BeginField(const char* label, float labelWidth = 150.0f);

std::optional<fs::path> PickFolder(void* ownerHwnd, const wchar_t* title);
void OpenWithShell(const fs::path& path);
void RevealInExplorer(const fs::path& path);
fs::path UserDataDir();                 // %APPDATA%\PrismEngine
fs::path DefaultProjectsDir();          // Documents\Prism Projects
bool LaunchSelf(const std::wstring& args);

}  // namespace prism::editor
