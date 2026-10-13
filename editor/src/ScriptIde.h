// Opening scripts in an external IDE through the generated .sln / .slnx.
#pragma once

#include "prism/Core.h"

namespace prism::editor {

enum class SolutionFormat { Auto = 0, Sln = 1, Slnx = 2 };

SolutionFormat ParseSolutionFormat(const std::string& s);
const char* SolutionFormatName(SolutionFormat f);

// Opens `file` (a script, or empty to only open the project) in the IDE with the project's solution loaded, so that
// IntelliSense sees every script and the Prism API. Visual Studio (including an instance that is already running with
// that solution), Rider and VS Code are recognised; without one the file/solution is opened with the system default.
// Returns immediately: waiting for a freshly started IDE happens on a background thread. `line` is 1-based, 0 = none.
void OpenInIde(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format, const fs::path& file, int line);

// The solution file that `format` resolves to for this machine (Auto picks .slnx when the installed Visual Studio
// supports it). Generates the project files first.
fs::path ResolveSolution(const fs::path& projectRoot, const fs::path& managedDir, SolutionFormat format);

}  // namespace prism::editor
