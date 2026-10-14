// Prism Engine editor — the editor shell on UI Toolkit: main toolbar (tools, custom tools, gizmo space, play
// controls, status), Safe Mode bar, Start screen and the Search popup.
#include <format>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kShellUss = R"USS(
.tb-root { background-color: rgba(0, 0, 0, 0); }
.tb { flex-direction: row; align-items: center; flex-grow: 1; }
.tb-side { flex-grow: 1; flex-basis: 0; flex-direction: row; align-items: center; }
.tb-side--right { justify-content: flex-end; }
.tb-center { flex-direction: row; align-items: center; flex-shrink: 0; }
.tb .unity-button { min-height: 26px; margin: 0 3px 0 0; padding: 0 10px; flex-shrink: 0; }
.tb-tool--on { background-color: #47709F; }
.tb-tool--on:hover { background-color: #5582B5; }
.tb-icon { width: 48px; padding: 0; }
.tb-play--on { background-color: #3380E6; }
.tb-pause--on { background-color: #CC8C1A; }
.tb-status { color: #B3B3BF; padding: 0 6px; white-space: nowrap; }
.tb-status--error { color: #FF7366; }
.safe { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 8px; }
.safe .unity-button { min-height: 24px; margin: 0 3px; flex-shrink: 0; }
.safe-title { -unity-font-style: bold; padding-right: 10px; }
.start { align-items: center; padding-top: 60px; flex-grow: 1; }
.start-col { width: 640px; max-width: 95%; flex-grow: 1; }
.start-title { font-size: 34px; padding: 0; }
.start-sub { color: #8A8A94; padding: 2px 0 18px 0; }
.start-buttons { flex-direction: row; margin-bottom: 12px; }
.start-buttons .unity-button { width: 150px; min-height: 34px; margin: 0 8px 0 0; }
.start-recent { height: 300px; flex-grow: 0; border-width: 1px; border-color: #1A1A1C; background-color: #1E1E21; border-radius: 3px; }
.start-row { flex-direction: column; justify-content: center; padding: 0 8px; flex-grow: 1; }
.start-row__name { padding: 0; }
.start-row__path { padding: 0; color: #8C8C96; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.start-status { color: #FF9966; padding: 6px 0; }
.search { padding: 4px; flex-grow: 1; }
.search .unity-text-field { margin: 0 0 4px 0; }
.search-row { flex-direction: row; align-items: center; flex-grow: 1; }
.search-kind { width: 76px; flex-shrink: 0; padding: 0 4px; }
.search-kind--0 { color: #8CBFFF; }
.search-kind--1 { color: #99E699; }
.search-kind--2 { color: #F2CC73; }
.search-kind--3 { color: #CCA6FF; }
.search-label { padding: 0 6px 0 0; white-space: nowrap; flex-shrink: 0; }
.search-detail { color: #8A8A94; flex-shrink: 1; flex-grow: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kShellUss, "builtin:shell.uss");
    f.Root()->AddStyleSheet(sheet);
}

// A 48 px toolbar button drawing a vector icon.
Button* IconButton(UITKForm& f, std::function<void(Painter&, const Rect&)> icon, std::function<void()> click) {
    Button* b = f.Btn("", std::move(click), "tb-icon");
    b->generateVisualContent = std::move(icon);
    return b;
}
}  // namespace

// ------------------------------------------------------------------ main toolbar
void EditorApp::BuildToolbarUI(UITKForm& f) {
    UseStyles(f);
    f.Root()->AddClass("tb-root");
    Engine& e = Engine::Get();
    f.OnSync([this] {
        RefreshCustomTools();
        if (tool_ == Tool::Custom) {   // a component tool whose target left the selection falls back
            bool ok = false;
            for (auto& ct : customTools_) if (ct.type == customTool_ && CustomToolAvailable(ct)) ok = true;
            if (!ok) tool_ = previousTool_;
        }
    });
    f.BeginBox("tb");
    f.BeginBox("tb-side");
    auto tool = [&](const char* label, Tool t, const char* tip) {
        Button* b = f.Btn(label, [this, t] { tool_ = t; });
        b->tooltip = tip;
        f.OnSync([this, b, t] { b->EnableClass("tb-tool--on", tool_ == t); });
    };
    tool("Hand", Tool::Hand, "Hand tool (Q)");
    tool("Move", Tool::Move, "Move tool (W)");
    tool("Rotate", Tool::Rotate, "Rotate tool (E)");
    tool("Scale", Tool::Scale, "Scale tool (R)");
    tool("Rect", Tool::Rect, "Rect tool (T)");
    tool("Transform", Tool::Transform, "Move, rotate and scale (Y)");
    // Custom tools from scripts ([EditorTool]); component tools appear when the selection has the component.
    f.Rebuilding([this] {
        std::string k;
        for (auto& ct : customTools_) if (CustomToolAvailable(ct)) k += ct.type + "\n";
        return k;
    }, [this](UITKForm& b) {
        b.Current()->SetStyle("flex-direction", "row");
        for (auto& ct : customTools_) {
            if (!CustomToolAvailable(ct)) continue;
            std::string type = ct.type;
            Button* btn = b.Btn(ct.name, [this, type] { SetCustomTool(type); });
            btn->tooltip = ct.target.empty() ? ct.type : ct.type + " (" + ct.target + ")";
            b.OnSync([this, btn, type] { btn->EnableClass("tb-tool--on", tool_ == Tool::Custom && customTool_ == type); });
        }
    });
    f.Space(8);
    Button* space = f.Btn("Global", [this] { localSpace_ = !localSpace_; });
    space->tooltip = "Gizmo space (hold Ctrl while dragging to snap)";
    f.OnSync([this, space] { space->SetText(localSpace_ ? "Local" : "Global"); });
    f.End();

    // Play controls, centred.
    f.BeginBox("tb-center");
    auto playing = [&e] { return e.State() != PlayState::Edit; };
    auto paused = [&e] { return e.State() == PlayState::Paused; };
    Color white{0.92f, 0.92f, 0.94f, 1};
    Button* play = IconButton(f, [playing, white](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        if (playing()) p.FillRect({cx - 6, cy - 6, 12, 12}, white);
        else p.Triangles({{cx - 5, cy - 7}, {cx - 5, cy + 7}, {cx + 7, cy}}, {0, 1, 2}, white);
    }, [this, playing] { if (playing()) ExitPlay(); else EnterPlay(); });
    Button* pause = IconButton(f, [white](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        p.FillRect({cx - 6, cy - 6, 4, 12}, white);
        p.FillRect({cx + 2, cy - 6, 4, 12}, white);
    }, [&e, paused] { e.SetPaused(!paused()); });
    pause->tooltip = "Pause";
    Button* step = IconButton(f, [white](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        p.Triangles({{cx - 6, cy - 6}, {cx - 6, cy + 6}, {cx + 3, cy}}, {0, 1, 2}, white);
        p.FillRect({cx + 4, cy - 6, 3, 12}, white);
    }, [&e, paused] {
        if (!paused()) e.SetPaused(true);
        e.RequestStep();
    });
    step->tooltip = "Step";
    f.EnableIf(pause, playing);
    f.EnableIf(step, playing);
    f.OnSync([play, pause, playing, paused] {
        play->EnableClass("tb-play--on", playing());
        pause->EnableClass("tb-pause--on", paused());
        play->tooltip = playing() ? "Stop (Ctrl+P)" : "Play (Ctrl+P)";
        play->MarkDirtyRepaint();
    });
    f.End();

    // Status, right-aligned.
    f.BeginBox("tb-side tb-side--right");
    Label* status = f.Text("", "tb-status");
    f.OnSync([this, status, &e] {
        std::string right;
        if (ImGui::GetTime() < statusUntil_) right = status_;
        else if (!e.ScriptsOk()) right = "Script errors — fix them to enter Play Mode";
        else right = std::format("{:.0f} FPS", fpsSmooth_);
        status->SetText(right);
        status->EnableClass("tb-status--error", !e.ScriptsOk());
    });
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Safe Mode bar
void EditorApp::BuildSafeModeUI(UITKForm& f) {
    UseStyles(f);
    f.Root()->AddClass("tb-root");
    Engine& e = Engine::Get();
    f.BeginBox("safe");
    f.Text("SAFE MODE", "safe-title");
    f.Text("Fix the script compilation errors (see Console). Project code does not run.", "ed-cell ed-cell--grow");
    f.Btn("Open C# Project", [this] { OpenCSharpProject(); });
    Button* recompile = f.Btn("Recompile", [&e] { e.BeginRebuildScriptsAsync(); });
    f.EnableIf(recompile, [&e] { return !e.ScriptRebuildRunning(); });
    f.OnSync([recompile, &e] { recompile->SetText(e.ScriptRebuildRunning() ? "Compiling..." : "Recompile"); });
    f.Btn("Exit Safe Mode", [this] { ExitSafeMode("closed by the user"); });
    f.End();
}

// ------------------------------------------------------------------ Start screen
void EditorApp::BuildStartUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("start");
    f.BeginBox("start-col");
    f.Text("Prism Editor", "start-title");
    f.Text("C++20 engine core  •  .NET 10 / C# 14 scripting on CoreCLR", "start-sub");
    f.BeginBox("start-buttons");
    f.Btn("New Project", [this] {
        dialog_ = Dialog::NewProject;
        std::snprintf(nameBuf_, sizeof(nameBuf_), "My Project");
        std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", Narrow(DefaultProjectsDir().wstring()).c_str());
    });
    f.Btn("Open Project...", [this] {
        if (auto p = PickFolder(window_.Handle(), L"Open Prism project folder")) {
            if (IsProjectDirectory(*p)) RelaunchWithProject(*p);
            else SetStatus("Not a Prism project");
        }
    });
    f.End();
    f.Header("Recent projects");
    ListView* recent = f.List([this] { return (int)recentProjects_.size(); }, [] {
        auto row = std::make_unique<VisualElement>();
        row->AddClass("start-row");
        row->AddNew<Label>()->AddClass("start-row__name");
        row->AddNew<Label>()->AddClass("start-row__path");
        return row;
    }, [this](VisualElement* row, int i) {
        const fs::path& p = recentProjects_[(size_t)i];
        static_cast<Label*>(row->ChildAt(0))->SetText(Narrow(p.filename().wstring()));
        static_cast<Label*>(row->ChildAt(1))->SetText(Narrow(p.wstring()));
    }, "start-recent");
    recent->fixedItemHeight = 40;
    recent->onItemsChosen = [this](const std::vector<int>& sel) {
        if (!sel.empty() && sel[0] < (int)recentProjects_.size()) RelaunchWithProject(recentProjects_[(size_t)sel[0]]);
    };
    f.ShowIf(f.Note("No recent projects yet."), [this] { return recentProjects_.empty(); });
    f.ShowIf(f.Dyn([this] { return status_; }, "start-status"), [this] { return ImGui::GetTime() < statusUntil_; });
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Search
void EditorApp::DrawSearchUITK() {
    ImGuiViewport* vp = ImGui::GetMainViewport();
    searchHits_ = SearchHits();
    float listH = searchHits_.empty() ? (searchText_.empty() ? 0.0f : 24.0f) : std::min((float)searchHits_.size() * 22.0f + 8, vp->WorkSize.y * 0.55f);
    float w = std::min(640.0f, vp->WorkSize.x - 40);
    ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + 70), ImGuiCond_Always, ImVec2(0.5f, 0));
    ImGui::SetNextWindowSize(ImVec2(w, 46 + listH));
    ImGui::SetNextWindowFocus();
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
    bool open = ImGui::Begin("##search", &showSearch_, ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoDocking | ImGuiWindowFlags_NoSavedSettings |
                                                           ImGuiWindowFlags_NoResize | ImGuiWindowFlags_NoScrollbar);
    ImGui::PopStyleVar();
    if (!open) { ImGui::End(); return; }

    // Keyboard: arrows move the selection, Enter opens it, Escape closes.
    int activate = -1;
    if (!searchHits_.empty()) {
        if (ImGui::IsKeyPressed(ImGuiKey_DownArrow)) searchSelected_ = std::min(searchSelected_ + 1, (int)searchHits_.size() - 1);
        if (ImGui::IsKeyPressed(ImGuiKey_UpArrow)) searchSelected_ = std::max(searchSelected_ - 1, 0);
    }
    searchSelected_ = std::clamp(searchSelected_, 0, std::max(0, (int)searchHits_.size() - 1));
    if (ImGui::IsKeyPressed(ImGuiKey_Enter, false) || ImGui::IsKeyPressed(ImGuiKey_KeypadEnter, false)) activate = searchSelected_;
    if (ImGui::IsKeyPressed(ImGuiKey_Escape, false)) showSearch_ = false;

    ToolkitWindow("Search", [this](UITKForm& f) {
        UseStyles(f);
        f.BeginBox("search");
        TextField* box = f.TextIn("", searchText_, [this] { searchSelected_ = 0; }, false);
        box->name = "box";
        box->input->placeholder = "Search everything   (> commands, h: scene, p: assets, s: settings, t:Type, tag:Name)";
        f.OnSync([this, box] {
            if (searchFocus_) { box->input->Focus(); searchFocus_ = false; }
        });
        ListView* list = f.List([this] { return (int)searchHits_.size(); }, [] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("search-row");
            row->AddNew<Label>()->AddClass("search-kind");
            row->AddNew<Label>()->AddClass("search-label");
            row->AddNew<Label>()->AddClass("search-detail");
            return row;
        }, [this](VisualElement* row, int i) {
            static const char* kinds[] = {"Command", "Scene", "Asset", "Settings"};
            const SearchHit& hit = searchHits_[(size_t)i];
            auto* kind = static_cast<Label*>(row->ChildAt(0));
            kind->SetText(kinds[hit.kind]);
            for (int k = 0; k < 4; ++k) kind->EnableClass("search-kind--" + std::to_string(k), k == hit.kind);
            static_cast<Label*>(row->ChildAt(1))->SetText(hit.label);
            static_cast<Label*>(row->ChildAt(2))->SetText(hit.detail);
        });
        list->name = "hits";
        f.OnSync([this, list] {
            if (list->SelectedIndex() != searchSelected_ && searchSelected_ < list->itemCount) {
                list->SetSelection({searchSelected_}, false);
                list->ScrollToItem(searchSelected_);
            }
        });
        list->onSelectionChanged = [this](const std::vector<int>& sel) { if (!sel.empty()) searchSelected_ = sel[0]; };
        list->RegisterCallback(EventType::Click, [this, list](Event&) {
            int i = list->SelectedIndex();
            if (i >= 0 && i < (int)searchHits_.size()) searchActivate_ = i;
        });
        f.ShowIf(f.Note("No results"), [this] { return searchHits_.empty() && !searchText_.empty(); });
        f.End();
    });
    if (searchActivate_ >= 0) { activate = searchActivate_; searchActivate_ = -1; }
    if (!ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows) && !ImGui::IsWindowAppearing() && ImGui::GetIO().MouseClicked[0]) showSearch_ = false;
    ImGui::End();
    if (activate >= 0 && activate < (int)searchHits_.size()) ActivateSearchHit(searchHits_[(size_t)activate]);
}

}  // namespace prism::editor
