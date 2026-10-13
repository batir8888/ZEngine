// Prism Engine — C# project files for external IDEs: <Project>.sln, <Project>.slnx and Assembly-CSharp.csproj.
#pragma once

#include "prism/Core.h"

namespace prism {

struct ScriptSolutionFiles {
    fs::path sln;       // classic Visual Studio solution (every IDE understands it)
    fs::path slnx;      // XML solution (Visual Studio 17.10+/2026, Rider 2024.3+)
    fs::path csproj;    // SDK-style project that compiles Assets/**/*.cs against PrismEngine.dll
};

// Writes the three files into `projectRoot`. Files are only rewritten when their content changes, so an IDE that has
// them open does not reload needlessly. `managedDir` is the folder with PrismEngine.dll (the scripting API).
// Returns the paths; `ok` is false when the project root is not writable.
ScriptSolutionFiles WriteScriptSolution(const fs::path& projectRoot, const fs::path& managedDir, bool* ok = nullptr);

// Name used for the solution files: the project folder name with unsafe characters replaced.
std::string ScriptSolutionName(const fs::path& projectRoot);

// Contents, exposed for tests.
std::string BuildCsproj(const fs::path& managedDir);
std::string BuildSln(const std::string& csprojFile, const std::string& projectGuid);
std::string BuildSlnx(const std::string& csprojFile);

}  // namespace prism
