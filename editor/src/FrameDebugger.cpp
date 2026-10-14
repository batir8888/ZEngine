// Frame Debugger (FR-GFX-13): the Game view frame as a list of passes and draws with their state; selecting an event
// renders the frame only up to it. External tools (PIX, RenderDoc) see the same passes as named event markers.
#include <map>

#include "EditorApp.h"
#include "DockUITK.h"
#include "imgui.h"
#include "prism/Engine.h"

namespace prism::editor {

void EditorApp::DrawFrameDebugger() {
    ImGui::SetNextWindowSize(ImVec2(760, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Frame Debugger", &showFrameDebugger_)) { ImGui::End(); return; }
    if (ToolkitWindow("Frame Debugger", [this](UITKForm& f) { BuildFrameDebuggerUI(f); })) { ImGui::End(); return; }
    Engine& e = Engine::Get();
    const auto& events = renderer_.FrameEvents();
    if (!frameDebugEnabled_) {
        if (ImGui::Button("Enable")) {
            frameDebugEnabled_ = true;
            frameDebugSelected_ = -1;
            showGame_ = true;
            pendingFocusWindow_ = "Game";
            if (e.State() == PlayState::Playing) e.SetPaused(true);   // inspect a still frame
        }
        ImGui::SameLine();
        ImGui::TextDisabled("Captures the Game view. PIX / RenderDoc captures show the same passes as event markers.");
        ImGui::End();
        return;
    }
    if (ImGui::Button("Disable")) { frameDebugEnabled_ = false; renderer_.SetFrameCapture(false); }
    ImGui::SameLine();
    int total = (int)events.size();
    int shown = frameDebugSelected_ < 0 ? total : frameDebugSelected_ + 1;
    ImGui::SetNextItemWidth(220);
    if (total > 0) {
        int v = shown;
        std::string fmt = "%d of " + std::to_string(total) + " events";
        if (ImGui::SliderInt("##evt", &v, 1, total, fmt.c_str())) frameDebugSelected_ = v >= total ? -1 : v - 1;
        ImGui::SameLine();
        if (ImGui::ArrowButton("##prev", ImGuiDir_Left)) frameDebugSelected_ = std::max(0, shown - 2);
        ImGui::SameLine();
        if (ImGui::ArrowButton("##next", ImGuiDir_Right)) frameDebugSelected_ = shown >= total ? -1 : (shown >= total - 1 ? -1 : shown);
    }
    // Pipeline summary.
    std::map<std::string, std::pair<int, int>> perPass;   // pass -> (events, triangles)
    for (auto& ev : events) { perPass[ev.pass].first++; perPass[ev.pass].second += ev.triangles; }
    std::string summary;
    for (auto& [p, c] : perPass) summary += p + " " + std::to_string(c.first) + "   ";
    ImGui::TextDisabled("%s", summary.c_str());
    ImGui::Separator();

    ImGui::BeginChild("##events", ImVec2(ImGui::GetContentRegionAvail().x * 0.45f, 0), ImGuiChildFlags_Borders);
    std::string pass;
    bool open = true;
    for (int i = 0; i < total; ++i) {
        const FrameEvent& ev = events[(size_t)i];
        if (ev.pass != pass) {
            if (!pass.empty() && open) ImGui::TreePop();
            pass = ev.pass;
            ImGui::SetNextItemOpen(true, ImGuiCond_Once);
            open = ImGui::TreeNodeEx(pass.c_str(), ImGuiTreeNodeFlags_SpanAvailWidth, "%s  (%d)", pass.c_str(), perPass[pass].first);
        }
        if (!open) continue;
        ImGui::PushID(i);
        bool sel = (frameDebugSelected_ < 0 ? total - 1 : frameDebugSelected_) == i;
        bool past = frameDebugSelected_ >= 0 && i > frameDebugSelected_;
        if (past) ImGui::PushStyleColor(ImGuiCol_Text, ImGui::GetStyleColorVec4(ImGuiCol_TextDisabled));
        std::string label = std::to_string(i + 1) + "  " + ev.name;
        if (ImGui::Selectable(label.c_str(), sel)) frameDebugSelected_ = i == total - 1 ? -1 : i;
        if (past) ImGui::PopStyleColor();
        ImGui::PopID();
    }
    if (!pass.empty() && open) ImGui::TreePop();
    if (total == 0) ImGui::TextDisabled("No events yet (is the Game view visible?)");
    ImGui::EndChild();
    ImGui::SameLine();
    ImGui::BeginChild("##details", ImVec2(0, 0), ImGuiChildFlags_Borders);
    int cur = frameDebugSelected_ < 0 ? total - 1 : frameDebugSelected_;
    if (cur >= 0 && cur < total) {
        const FrameEvent& ev = events[(size_t)cur];
        auto row = [](const char* k, const std::string& v) {
            ImGui::TextDisabled("%s", k);
            ImGui::SameLine(110);
            ImGui::TextWrapped("%s", v.empty() ? "-" : v.c_str());
        };
        ImGui::Text("Event %d: %s", cur + 1, ev.name.c_str());
        ImGui::Separator();
        row("Pass", ev.pass);
        row("Mesh", ev.mesh);
        row("Material", ev.material);
        row("Shader", ev.shader);
        row("Blend", ev.blend);
        row("Depth", ev.depth);
        row("Raster", ev.raster);
        row("Triangles", std::to_string(ev.triangles));
        row("Vertices", std::to_string(ev.vertices));
    }
    ImGui::EndChild();
    ImGui::End();
}

}  // namespace prism::editor
