// Test Runner window: Edit Mode / Play Mode tests of the project scripts (FR-PLY-06).
#include <regex>

#include "EditorApp.h"
#include "DockUITK.h"

namespace prism::editor {

namespace {


// Worst status of a group: failed > inconclusive > passed > skipped > not run.
std::string Aggregate(const std::vector<std::string>& statuses) {
    auto has = [&](const char* s) { return std::find(statuses.begin(), statuses.end(), s) != statuses.end(); };
    if (has("Failed")) return "Failed";
    if (has("Inconclusive")) return "Inconclusive";
    bool allRun = std::find(statuses.begin(), statuses.end(), std::string()) == statuses.end();
    if (has("Passed")) return allRun ? "Passed" : "";
    if (!statuses.empty() && allRun) return "Skipped";
    return "";
}

}  // namespace

void EditorApp::RefreshTestList() {
    testList_ = TestSession::List(Engine::Get());
    std::error_code ec;
    testListStamp_ = fs::last_write_time(Engine::Get().ScriptAssemblyPath().parent_path() / "Assemblies.json", ec);
}

void EditorApp::StartTests(const std::vector<std::string>& ids) {
    std::string err;
    if (!testSession_.Start(Engine::Get(), testTab_ == 0 ? "edit" : "play", ids, err)) {
        SetStatus("Cannot run tests: " + err);
        Log::Warn("Cannot run tests: {}", err);
        return;
    }
    for (auto& id : ids) testResults_.erase(id);
    if (ids.empty())
        for (auto& t : testList_) if (t.value("mode", "") == (testTab_ == 0 ? "edit" : "play")) testResults_.erase(t.value("id", ""));
    SetStatus(std::format("Running {} test(s)...", testSession_.Total()));
}

void EditorApp::UpdateTests() {
    if (!testSession_.Running()) return;
    size_t before = testSession_.Results().size();
    testSession_.Update(Engine::Get(), deltaTime_);
    for (size_t i = before; i < testSession_.Results().size(); ++i) testResults_[testSession_.Results()[i].id] = testSession_.Results()[i];
    if (!testSession_.Running())
        SetStatus(std::format("Tests: {} passed, {} failed, {} skipped", testSession_.Count("Passed"), testSession_.Count("Failed"),
                              testSession_.Count("Skipped")));
}

void EditorApp::DrawTestRunner() {
    gui::SetNextWindowSize(Vec2(620, 520));
    if (!DockBegin("Test Runner", &showTestRunner_)) { gui::End(); return; }
    ToolkitWindow("Test Runner", [this](UITKForm& f) { BuildTestRunnerUI(f); });
    gui::End();
}

}  // namespace prism::editor
