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
    if (ToolkitWindow("Test Runner", [this](UITKForm& f) { BuildTestRunnerUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    std::error_code ec;
    auto stamp = fs::last_write_time(e.ScriptAssemblyPath().parent_path() / "Assemblies.json", ec);
    if (!testSession_.Running() && (testList_.is_null() || stamp != testListStamp_)) RefreshTestList();
    bool running = testSession_.Running();
    const char* mode = testTab_ == 0 ? "edit" : "play";

    // ---- mode tabs and toolbar ----------------------------------------------------------------------------
    ImGui::BeginDisabled(running);
    for (int tab = 0; tab < 2; ++tab) {
        if (tab) ImGui::SameLine();
        bool on = testTab_ == tab;
        if (on) ImGui::PushStyleColor(ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
        if (ImGui::Button(tab == 0 ? "Edit Mode" : "Play Mode")) { testTab_ = tab; selectedTest_.clear(); }
        if (on) ImGui::PopStyleColor();
    }
    ImGui::SameLine(0, 16);
    if (ImGui::Button("Run All")) StartTests({});
    ImGui::SameLine();
    ImGui::BeginDisabled(selectedTest_.empty());
    if (ImGui::Button("Run Selected")) {
        // A selected class or assembly runs every test below it.
        std::vector<std::string> ids;
        for (auto& t : testList_) {
            std::string id = t.value("id", "");
            if (t.value("mode", "") == mode && (id == selectedTest_ || id.rfind(selectedTest_ + ".", 0) == 0 ||
                                                 id.rfind(selectedTest_ + "::", 0) == 0))
                ids.push_back(id);
        }
        if (!ids.empty()) StartTests(ids);
    }
    ImGui::EndDisabled();
    ImGui::SameLine();
    {
        std::vector<std::string> failed;
        for (auto& [id, r] : testResults_) if (r.status == "Failed") failed.push_back(id);
        ImGui::BeginDisabled(failed.empty());
        if (ImGui::Button("Run Failed")) StartTests(failed);
        ImGui::EndDisabled();
    }
    ImGui::SameLine();
    if (ImGui::Button("Refresh")) RefreshTestList();
    ImGui::EndDisabled();
    if (running) {
        ImGui::SameLine();
        if (ImGui::Button("Cancel")) testSession_.Cancel(e);
    }
    ImGui::SameLine();
    ImGui::SetNextItemWidth(-FLT_MIN);
    char buf[128];
    std::snprintf(buf, sizeof(buf), "%s", testFilter_.c_str());
    if (ImGui::InputTextWithHint("##tfilter", "Filter tests...", buf, sizeof(buf))) testFilter_ = buf;

    if (running) {
        float frac = testSession_.Total() ? (float)testSession_.Done() / (float)testSession_.Total() : 0.0f;
        std::string cur = testSession_.Current();
        ImGui::ProgressBar(frac, ImVec2(-FLT_MIN, 0), std::format("{}/{}  {}", testSession_.Done(), testSession_.Total(), cur).c_str());
    }
    ImGui::Separator();

    // ---- tree: assembly > class > test ----------------------------------------------------------------------
    std::string needle = testFilter_;
    std::transform(needle.begin(), needle.end(), needle.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    std::map<std::string, std::map<std::string, std::vector<const Json*>>> tree;
    int shown = 0;
    for (auto& t : testList_) {
        if (t.value("mode", "") != mode) continue;
        std::string full = t.value("fullName", "");
        std::string lower = full;
        std::transform(lower.begin(), lower.end(), lower.begin(), [](unsigned char c) { return (char)std::tolower(c); });
        if (!needle.empty() && lower.find(needle) == std::string::npos) continue;
        tree[t.value("assembly", "")][t.value("className", "")].push_back(&t);
        ++shown;
    }
    auto statusOf = [&](const std::string& id) {
        auto it = testResults_.find(id);
        return it == testResults_.end() ? std::string() : it->second.status;
    };

    float detailH = selectedTest_.empty() ? 0.0f : 170.0f;
    ImGui::BeginChild("##tests", ImVec2(0, detailH > 0 ? -detailH - 6 : 0));
    if (shown == 0) {
        ImGui::TextDisabled(testTab_ == 0 ? "No Edit Mode tests. Put tests in an editor-only assembly:\n"
                                            "an .asmdef with \"includePlatforms\": [\"Editor\"]."
                                          : "No Play Mode tests. Tests in other script assemblies run in Play Mode.");
        ImGui::TextDisabled("Use [Test], [TestCase], [PrismTest] from PrismEngine.Testing.");
    }
    for (auto& [asmName, classes] : tree) {
        std::vector<std::string> asmStatuses;
        for (auto& [cls, tests] : classes) for (auto* t : tests) asmStatuses.push_back(statusOf(t->value("id", "")));
        StatusDot(Aggregate(asmStatuses));
        std::string asmKey = asmName;
        ImGuiTreeNodeFlags af = ImGuiTreeNodeFlags_DefaultOpen | ImGuiTreeNodeFlags_SpanAvailWidth | ImGuiTreeNodeFlags_OpenOnArrow;
        if (selectedTest_ == asmKey) af |= ImGuiTreeNodeFlags_Selected;
        bool asmOpen = ImGui::TreeNodeEx(asmName.c_str(), af, "%s", asmName.c_str());
        if (ImGui::IsItemClicked() && !ImGui::IsItemToggledOpen()) selectedTest_ = asmKey;
        if (!asmOpen) continue;
        for (auto& [cls, tests] : classes) {
            std::vector<std::string> st;
            for (auto* t : tests) st.push_back(statusOf(t->value("id", "")));
            StatusDot(Aggregate(st));
            std::string clsKey = asmName + "::" + cls;
            ImGuiTreeNodeFlags cf = ImGuiTreeNodeFlags_DefaultOpen | ImGuiTreeNodeFlags_SpanAvailWidth | ImGuiTreeNodeFlags_OpenOnArrow;
            if (selectedTest_ == clsKey) cf |= ImGuiTreeNodeFlags_Selected;
            bool clsOpen = ImGui::TreeNodeEx(clsKey.c_str(), cf, "%s", cls.c_str());
            if (ImGui::IsItemClicked() && !ImGui::IsItemToggledOpen()) selectedTest_ = clsKey;
            if (!clsOpen) continue;
            for (auto* t : tests) {
                std::string id = t->value("id", "");
                std::string status = statusOf(id);
                StatusDot(status);
                std::string label = t->value("name", "");
                if (t->contains("ignored")) label += "  (ignored)";
                auto rit = testResults_.find(id);
                if (rit != testResults_.end()) label += std::format("  {:.3f}s", rit->second.duration);
                ImGui::PushID(id.c_str());
                if (ImGui::Selectable(label.c_str(), selectedTest_ == id, ImGuiSelectableFlags_AllowDoubleClick)) {
                    selectedTest_ = id;
                    if (ImGui::IsMouseDoubleClicked(0) && !running) StartTests({id});
                }
                ImGui::PopID();
            }
            ImGui::TreePop();
        }
        ImGui::TreePop();
    }
    ImGui::EndChild();

    // ---- details of the selected test -----------------------------------------------------------------------
    if (detailH > 0) {
        ImGui::BeginChild("##tdetail", ImVec2(0, detailH), true, ImGuiWindowFlags_HorizontalScrollbar);
        auto it = testResults_.find(selectedTest_);
        ImGui::TextUnformatted(selectedTest_.c_str());
        if (it == testResults_.end()) {
            ImGui::TextDisabled("Not run yet. Double-click a test to run it.");
        } else {
            const TestResult& r = it->second;
            ImGui::TextColored(StatusColor(r.status), "%s", r.status.c_str());
            ImGui::SameLine();
            ImGui::TextDisabled("(%.3f s)", r.duration);
            if (!r.message.empty()) ImGui::TextWrapped("%s", r.message.c_str());
            static const std::regex loc(R"((Assets/[^\s(:]+\.cs):(\d+))");
            std::stringstream ss(r.stack);
            int n = 0;
            for (std::string line; std::getline(ss, line); ++n) {
                std::smatch m;
                ImGui::PushID(n);
                if (std::regex_search(line, m, loc)) {
                    ImGui::PushStyleColor(ImGuiCol_Text, ImVec4(0.55f, 0.75f, 1.0f, 1));
                    if (ImGui::Selectable(line.c_str())) OpenScript(projectRoot_ / fs::path(Widen(m[1].str())), std::atoi(m[2].str().c_str()));
                    ImGui::PopStyleColor();
                } else {
                    ImGui::TextUnformatted(line.c_str());
                }
                ImGui::PopID();
            }
            for (auto& g : r.performance)
                ImGui::Text("%s: median %.4f, min %.4f, max %.4f, avg %.4f %s (%d samples)", g.value("name", "").c_str(),
                            g.value("median", 0.0), g.value("min", 0.0), g.value("max", 0.0), g.value("average", 0.0),
                            g.value("unit", "").c_str(), g.value("samples", 0));
            if (!r.output.empty()) {
                ImGui::SeparatorText("Output");
                ImGui::TextUnformatted(r.output.c_str());
            }
        }
        ImGui::EndChild();
    }
    ImGui::End();
}

}  // namespace prism::editor
