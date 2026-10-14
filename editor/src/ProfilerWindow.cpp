// Profiler window: frame time graph, per-scope timings and basic counters.
#include <imgui.h>

#include "EditorApp.h"
#include "DockUITK.h"
#include "prism/Profiler.h"

namespace prism::editor {

void EditorApp::DrawProfiler() {
    ImGui::SetNextWindowSize(ImVec2(560, 380), ImGuiCond_FirstUseEver);
    if (!DockBegin("Profiler", &showProfiler_)) {
        ImGui::End();
        return;
    }
    if (ToolkitWindow("Profiler", [this](UITKForm& f) { BuildProfilerUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    Profiler& prof = Profiler::Get();

    ImGui::Text("%.1f FPS  (%.2f ms)", fpsSmooth_, 1000.0f / std::max(fpsSmooth_, 1.0f));
    ImGui::SameLine(0, 24);
    ImGui::Text("Memory: %.0f MB", ProcessMemoryMB());
    ImGui::SameLine(0, 24);
    const RendererStats& rs = renderer_.Stats();
    ImGui::Text("Draw calls: %d   Triangles: %d   Lights: %d", rs.drawCalls, rs.triangles, rs.lights);
    ImGui::Text("Scene objects: %zu   Physics: %s   State: %s", e.GetScene().Objects().size(), e.Physics().Active() ? "active" : "idle",
                e.State() == PlayState::Edit ? "Edit" : e.State() == PlayState::Playing ? "Playing" : "Paused");
    if (ImGui::Button("Reset")) prof.Reset();
    ImGui::SameLine();
    ImGui::Checkbox("Pause", &profilerPaused_);

    const Profiler::Track* frame = nullptr;
    for (const Profiler::Track* t : prof.Tracks())
        if (t->name == "Frame") frame = t;
    if (frame) {
        // Ring buffer -> linear order (oldest first).
        static std::vector<float> lin;
        lin.resize(Profiler::kHistory);
        int w = prof.WriteIndex();
        for (int i = 0; i < Profiler::kHistory; ++i) lin[(size_t)i] = frame->history[(size_t)((w + i) % Profiler::kHistory)];
        float peak = 1.0f;
        for (float v : lin) peak = std::max(peak, v);
        char overlay[64];
        std::snprintf(overlay, sizeof(overlay), "Frame time (peak %.1f ms)", peak);
        ImGui::PlotLines("##frame", lin.data(), (int)lin.size(), 0, overlay, 0.0f, peak * 1.2f, ImVec2(-FLT_MIN, 90));
    }

    ImGui::Separator();
    if (ImGui::BeginTable("##scopes", 5, ImGuiTableFlags_RowBg | ImGuiTableFlags_Resizable | ImGuiTableFlags_ScrollY)) {
        ImGui::TableSetupColumn("Scope", ImGuiTableColumnFlags_WidthStretch);
        ImGui::TableSetupColumn("Last", ImGuiTableColumnFlags_WidthFixed, 60);
        ImGui::TableSetupColumn("Average", ImGuiTableColumnFlags_WidthFixed, 70);
        ImGui::TableSetupColumn("Peak", ImGuiTableColumnFlags_WidthFixed, 60);
        ImGui::TableSetupColumn("", ImGuiTableColumnFlags_WidthFixed, 140);
        ImGui::TableHeadersRow();
        float frameAvg = frame ? std::max(frame->average, 0.01f) : 16.0f;
        for (const Profiler::Track* t : prof.Tracks()) {
            ImGui::TableNextRow();
            ImGui::TableSetColumnIndex(0);
            ImGui::TextUnformatted(t->name.c_str());
            ImGui::TableSetColumnIndex(1);
            ImGui::Text("%.2f", t->last);
            ImGui::TableSetColumnIndex(2);
            ImGui::Text("%.2f", t->average);
            ImGui::TableSetColumnIndex(3);
            ImGui::Text("%.2f", t->peak);
            ImGui::TableSetColumnIndex(4);
            ImGui::ProgressBar(Clamp(t->average / frameAvg, 0.0f, 1.0f), ImVec2(-FLT_MIN, 0), "");
        }
        ImGui::EndTable();
    }
    ImGui::End();
}

}  // namespace prism::editor
