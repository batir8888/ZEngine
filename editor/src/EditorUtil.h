#pragma once

#include <optional>

#include "prism/Core.h"

namespace prism::editor {

std::optional<fs::path> PickFolder(void* ownerHwnd, const wchar_t* title);
void OpenWithShell(const fs::path& path);
void RevealInExplorer(const fs::path& path);
fs::path UserDataDir();                 // %APPDATA%\PrismEngine
fs::path DefaultProjectsDir();          // Documents\Prism Projects
bool LaunchSelf(const std::wstring& args);

}  // namespace prism::editor
