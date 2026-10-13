// Prism Engine — project format versions and upgrades (FR-PRJ-04).
#pragma once

#include "prism/Core.h"

namespace prism {

inline constexpr const char* kEditorVersion = "0.5.0";   // version written into ProjectSettings/ProjectVersion.json
inline constexpr int kProjectFormat = 2;                 // bumped whenever stored data needs an upgrade step

struct ProjectVersionInfo {
    std::string editorVersion;   // empty: the project predates version files
    int format = 1;
};

enum class VersionCheck {
    Same,       // nothing to do
    Older,      // saved by an older editor: upgrade on open
    Newer,      // saved by a newer editor: opening may lose data
};

ProjectVersionInfo ReadProjectVersion(const fs::path& projectRoot);
bool WriteProjectVersion(const fs::path& projectRoot);
VersionCheck CheckProjectVersion(const ProjectVersionInfo& v);
// Compares dotted versions ("0.4.0" < "0.10.0"); returns -1, 0 or 1.
int CompareVersions(const std::string& a, const std::string& b);

// Runs every upgrade step from the project's format to kProjectFormat and records the new version.
// `log` receives one line per step. Returns false when a step fails (the version file is then left untouched).
bool UpgradeProject(const fs::path& projectRoot, std::vector<std::string>& log);

}  // namespace prism
