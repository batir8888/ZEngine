// Test Runner window: Edit Mode / Play Mode tests of the project scripts (FR-PLY-06).
#include <regex>

#include "EditorApp.h"
#include "DockUITK.h"

namespace prism::editor {

namespace {

ImVec4 StatusColor(const std::string& status) {
    if (status == "Passed") return ImVec4(0.35f, 0.82f, 0.40f, 1);
    if (status == "Failed") return ImVec4(0.95f, 0.36f, 0.33f, 1);
    if (status == "Inconclusive") return ImVec4(0.95f, 0.80f, 0.30f, 1);
    if (status == "Skipped") return ImVec4(0.60f, 0.60f, 0.65f, 1);
    return ImVec4(0.45f, 0.45f, 0.50f, 1);   // not run
}

void StatusDot(const std::string& status) {
    ImVec2 p = ImGui::GetCursorScreenPos();
    float h = ImGui::GetTextLineHeight();
    ImDrawList* dl = ImGui::GetWindowDrawList();
    ImU32 col = ImGui::GetColorU32(StatusColor(status));
    if (status.empty()) dl->AddCircle(ImVec2(p.x + 6, p.y + h * 0.5f + 2), 4.5f, col, 12, 1.5f);
    else dl->AddCircleFilled(ImVec2(p.x + 6, p.y + h * 0.5f + 2), 5.0f, col, 12);
    ImGui::Dummy(ImVec2(14, h));
    ImGui::SameLine();
}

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
    ImGui::SetNextWindowSize(ImVec2(620, 520), ImGuiCond_FirstUseEver);
    if (!DockBegin("Test Runner", &showTestRunner_)) { ImGui::End(); return; }
    ToolkitWindow("Test Runner", [this](UITKForm& f) { BuildTestRunnerUI(f); });
    ImGui::End();
}

}  // namespace prism::editor
