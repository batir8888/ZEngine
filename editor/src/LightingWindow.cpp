// Lighting window: ambient light, sky and fog of the open scene.
#include <imgui.h>

#include "EditorApp.h"
#include "DockUITK.h"

namespace prism::editor {

void EditorApp::DrawLighting() {
    ImGui::SetNextWindowSize(ImVec2(380, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Lighting", &showLighting_)) {
        ImGui::End();
        return;
    }
    if (ToolkitWindow("Lighting", [this](UITKForm& f) { BuildLightingUI(f); })) { ImGui::End(); return; }
    Scene& scene = Engine::Get().GetScene();
    SceneSettings& s = scene.settings;
    bool changed = false;
    auto color = [&](const char* label, Color& c) {
        changed |= ImGui::ColorEdit3(label, &c.r, ImGuiColorEditFlags_NoInputs);
    };

    if (ImGui::CollapsingHeader("Environment", ImGuiTreeNodeFlags_DefaultOpen)) {
        color("Ambient colour", s.ambient);
        changed |= ImGui::SliderFloat("Ambient intensity", &s.ambientIntensity, 0.0f, 3.0f);
        ImGui::Separator();
        std::string sky = s.skyTexture;
        if (AssetPicker("Sky panorama", sky, "Texture")) { s.skyTexture = sky; changed = true; }
        if (s.skyTexture.empty()) {
            color("Sky top", s.skyTop);
            color("Sky horizon", s.skyHorizon);
            color("Ground", s.skyGround);
        } else {
            changed |= ImGui::SliderFloat("Exposure", &s.skyExposure, 0.0f, 4.0f);
        }
    }
    if (ImGui::CollapsingHeader("Fog", ImGuiTreeNodeFlags_DefaultOpen)) {
        const char* modes[] = {"Off", "Linear", "Exponential"};
        changed |= ImGui::Combo("Mode", &s.fogMode, modes, 3);
        if (s.fogMode != 0) {
            color("Fog colour", s.fogColor);
            if (s.fogMode == 1) {
                changed |= ImGui::DragFloat("Start", &s.fogStart, 0.5f, 0.0f, 10000.0f);
                changed |= ImGui::DragFloat("End", &s.fogEnd, 0.5f, 0.0f, 10000.0f);
            } else {
                changed |= ImGui::DragFloat("Density", &s.fogDensity, 0.001f, 0.0f, 1.0f, "%.4f");
            }
        }
    }
    ImGui::TextDisabled("Settings are stored in the scene file.");
    if (changed) MarkChanged("Edit Lighting");
    ImGui::End();
}

}  // namespace prism::editor
