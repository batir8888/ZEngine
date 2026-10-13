// Prism Engine — crash reports (FR-DIA-07): minidump + text report written locally; nothing is sent anywhere.
#pragma once

#include "prism/Core.h"

namespace prism {

struct CrashReport {
    fs::path folder;        // <dir>/<yyyy-mm-dd_hh-mm-ss>
    std::string summary;    // first lines of crash.txt
};

// Installs the process-wide handler. Reports go to `dir` (created on demand); `app` names the program in the report.
// `lastChance` (optional) runs inside the handler before the process ends, e.g. to back up unsaved work.
void InstallCrashHandler(const fs::path& dir, const std::string& app, void (*lastChance)() = nullptr);
// Reports not yet acknowledged by the user (shown once, then marked as seen).
std::vector<CrashReport> PendingCrashReports(const fs::path& dir);
void AcknowledgeCrashReports(const fs::path& dir);
// Writes a report for the current process without crashing (used by tests and "report a problem").
CrashReport WriteCrashReport(const fs::path& dir, const std::string& app, const std::string& reason);

}  // namespace prism
