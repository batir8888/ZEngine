// Prism Engine editor — windows built with UI Toolkit: the control samples gallery.
#include "EditorApp.h"
#include "DockUITK.h"
#include "UIToolkitHost.h"

namespace prism::editor {

namespace {
const char* kSamplesUxml = R"UXML(<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <ui:Style>
        .samples { padding: 6px; }
        .section { margin: 6px 0 2px 2px; -unity-font-style: bold; color: #9CB8E0; }
        .row { flex-direction: row; flex-wrap: wrap; }
        .chip { margin: 2px; padding: 4px 10px; border-radius: 10px; background-color: #4A5568; }
        .chip:hover { background-color: #5B6B85; scale: 1.06; }
        .chip { transition: background-color 0.15s, scale 0.15s; }
        .card { margin: 4px 2px; padding: 8px; border-radius: 6px; background-color: #2F3237; border-width: 1px; border-color: #1E2024; }
        .swatch { width: 28px; height: 28px; margin: 3px; border-radius: 14px; border-width: 2px; border-color: #1E2024; }
        .spin { width: 24px; height: 24px; margin: 6px; border-width: 3px; border-color: #3A79BB; border-top-color: rgba(0, 0, 0, 0); border-radius: 12px; }
    </ui:Style>
    <ui:ScrollView name="scroll" style="flex-grow: 1;">
        <ui:VisualElement class="samples">
            <ui:Label class="section" text="Buttons and labels" />
            <ui:VisualElement class="row">
                <ui:Button name="hello" text="Click me" />
                <ui:Button text="Disabled" enabled="false" />
                <ui:Label name="counter" text="Clicked 0 times" style="-unity-text-align: middle-left;" />
            </ui:VisualElement>
            <ui:Label class="section" text="Fields" />
            <ui:TextField label="Name" value="Prism" />
            <ui:TextField label="Password" password="true" value="secret" />
            <ui:TextField label="Notes" multiline="true" value="Multi-line text&#10;wraps and grows." />
            <ui:IntegerField label="Count (drag label)" value="42" />
            <ui:FloatField label="Weight" value="1.5" />
            <ui:Toggle label="Enabled" value="true" />
            <ui:Slider name="slider" label="Volume" low-value="0" high-value="100" value="35" show-input-field="true" />
            <ui:SliderInt label="Quality" low-value="0" high-value="5" value="3" />
            <ui:DropdownField label="Mode" choices="Fast, Balanced, High quality" index="1" />
            <ui:RadioButtonGroup label="Align" choices="Left, Center, Right" value="1" />
            <ui:Vector3Field label="Position" value="[1, 2.5, -3]" />
            <ui:ColorField label="Tint" value="[0.9, 0.55, 0.2, 1]" />
            <ui:ProgressBar name="progress" title="Loading..." value="35" />
            <ui:Label class="section" text="Containers" />
            <ui:Foldout text="Foldout">
                <ui:Label text="Content inside a foldout." />
                <ui:HelpBox text="Info: help boxes show messages." message-type="Info" />
                <ui:HelpBox text="Warning: something needs attention." message-type="Warning" />
            </ui:Foldout>
            <ui:TabView style="height: 90px;">
                <ui:Tab label="First"><ui:Label text="The first tab." /></ui:Tab>
                <ui:Tab label="Second"><ui:Label text="The second tab." /></ui:Tab>
            </ui:TabView>
            <ui:Label class="section" text="Styles: hover transitions, rounded corners, transforms" />
            <ui:VisualElement class="row">
                <ui:Label class="chip" text="flex" />
                <ui:Label class="chip" text="USS" />
                <ui:Label class="chip" text="UXML" />
                <ui:Label class="chip" text="transitions" />
                <ui:VisualElement name="spinner" class="spin" />
            </ui:VisualElement>
            <ui:VisualElement class="row card">
                <ui:VisualElement class="swatch" style="background-color: #E05A47;" />
                <ui:VisualElement class="swatch" style="background-color: #F2B03D;" />
                <ui:VisualElement class="swatch" style="background-color: #5DBB63;" />
                <ui:VisualElement class="swatch" style="background-color: #3A79BB;" />
                <ui:VisualElement name="chart" style="flex-grow: 1; height: 40px; margin-left: 8px;" />
            </ui:VisualElement>
            <ui:Label class="section" text="List view (10 000 virtualised rows)" />
            <ui:ListView name="list" fixed-item-height="20" show-alternating-row-backgrounds="All" style="height: 140px;" />
        </ui:VisualElement>
    </ui:ScrollView>
</ui:UXML>)UXML";
}  // namespace

void EditorApp::DrawUIToolkitSamples() {
    ImGui::SetNextWindowSize(ImVec2(460, 640), ImGuiCond_FirstUseEver);
    if (!DockBegin("UI Toolkit Samples", &showUitkSamples_)) { ImGui::End(); return; }
    if (!uitkSamples_) {
        uitkSamples_ = std::make_unique<UIToolkitHost>(renderer_, "UI Toolkit Samples");
        auto doc = uitk::VisualTreeAsset::Parse(kSamplesUxml, "builtin:samples.uxml");
        for (auto& e : doc->errors) Log::Warn("samples.uxml: {}", e);
        uitk::VisualElement* root = uitkSamples_->Root();
        doc->CloneTree(root);
        root->Q("scroll")->SetStyle("flex-grow", "1");
        auto* counter = root->Q<uitk::Label>("counter");
        int* clicks = new int(0);
        root->Q<uitk::Button>("hello")->clicked = [counter, clicks] {
            ++*clicks;
            counter->SetText("Clicked " + std::to_string(*clicks) + (*clicks == 1 ? " time" : " times"));
        };
        auto* slider = root->Q<uitk::Slider>("slider");
        auto* progress = root->Q<uitk::ProgressBar>("progress");
        slider->RegisterCallback(uitk::EventType::Change, [slider, progress](uitk::Event& e) {
            if (e.target != slider) return;
            progress->SetValue(slider->Value());
            progress->SetTitle(std::to_string((int)slider->Value()) + "%");
        });
        // Animated spinner through the scheduler and a custom-drawn chart via generateVisualContent.
        uitk::VisualElement* spinner = root->Q("spinner");
        auto* angle = new float(0);
        spinner->Schedule([spinner, angle] {
            *angle = std::fmod(*angle + 12.0f, 360.0f);
            spinner->SetStyle("rotate", std::to_string(*angle) + "deg");
        }, 0, 33);
        root->Q("chart")->generateVisualContent = [](uitk::Painter& p, const uitk::Rect& r) {
            p.BeginPath();
            for (int i = 0; i <= 24; ++i) {
                float x = r.w * i / 24.0f, y = r.h * (0.5f - 0.4f * std::sin(i * 0.5f));
                if (i == 0) p.MoveTo({x, y}); else p.LineTo({x, y});
            }
            p.Stroke({0.36f, 0.73f, 0.39f, 1}, 2);
        };
        auto* list = root->Q<uitk::ListView>("list");
        list->bindItem = [](uitk::VisualElement* e, int i) { static_cast<uitk::Label*>(e)->SetText("Row " + std::to_string(i)); };
        list->selectionType = uitk::ListView::Multiple;
        list->SetItemCount(10000);
    }
    uitkSamples_->Draw("samples");
    ImGui::End();
}

}  // namespace prism::editor
