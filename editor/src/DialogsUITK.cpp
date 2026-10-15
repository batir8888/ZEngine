// Prism Engine editor — modal dialogs (unsaved changes, delete asset, new project, build, save layout, Safe Mode,
// unsaved prefab), the script progress bar and the Game view statistics on UI Toolkit. Dialogs are modal windows
// (they block the editor and centre themselves) with a title strip; their content is a toolkit panel.
#include <format>

#include "EditorApp.h"
#include "EditorIcons.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kDialogUss = R"USS(
.dlg { padding: 10px 12px; flex-grow: 1; }
.dlg-text { white-space: normal; padding: 0 0 4px 0; }
.dlg-warn { color: #FFCC59; padding: 2px 0; }
.dlg-mono { white-space: pre; padding: 0; }
.dlg-buttons { flex-direction: row; justify-content: flex-end; margin-top: 10px; flex-shrink: 0; }
.dlg-buttons .unity-button { min-width: 100px; min-height: 24px; margin: 0 0 0 6px; }
.dlg .unity-base-field__label { width: 110px; min-width: 60px; }
.dlg-path { flex-direction: row; align-items: center; flex-shrink: 0; }
.dlg-path > .unity-base-field { flex-grow: 1; flex-shrink: 1; }
.dlg-path .unity-button { min-height: 20px; margin: 0 0 0 4px; }
.dlg-scroll { flex-grow: 1; }
.stats { padding: 6px 10px; flex-grow: 1; background-color: rgba(30, 30, 33, 0.85); }
.stats .unity-label { padding: 0; white-space: nowrap; }
.stats-row { margin: 0; }
.stats-label { width: 84px; color: #A8A8A8; }
.stats-title { -unity-font-style: bold; border-bottom-width: 1px; border-color: #4A4A4A; margin-bottom: 3px; }
.progress { padding: 8px 10px; flex-grow: 1; }
.sb { flex-direction: row; align-items: center; flex-grow: 1; background-color: #191919; padding: 0 4px; }
.sb-log { flex-grow: 1; flex-shrink: 1; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #C4C4C4; border-radius: 2px; }
.sb-log:hover { background-color: #2B2B2B; }
.sb-log--icon { padding-left: 21px; }
.sb-log--warn { color: #F4BC02; }
.sb-log--error { color: #FF6B60; }
.sb-right { flex-shrink: 0; padding: 0 6px; white-space: nowrap; color: #8F8F8F; }
.sb-btn {
    flex-direction: row; align-items: center; flex-shrink: 0; min-height: 0; height: 18px; margin: 0 2px 0 0; padding: 0 8px;
    border-width: 0; border-radius: 2px; background-color: rgba(0, 0, 0, 0); color: #C4C4C4;
}
.sb-btn:hover { background-color: #2B2B2B; }
.sb-btn--on { background-color: #383838; }
.sb-btn--icon { padding-left: 25px; }
.sb-count { padding: 0 0 0 17px; margin-left: 6px; }
.sb-sep { width: 1px; height: 12px; margin: 0 6px 0 4px; background-color: #383838; flex-shrink: 0; }
.toast-root { flex-direction: column; align-items: flex-end; justify-content: flex-end; background-color: rgba(0, 0, 0, 0); }
.toast {
    flex-direction: row; align-items: center; min-width: 240px; max-width: 420px; height: 32px; margin-top: 6px; padding: 0 12px 0 34px;
    background-color: #2B2B2B; border-width: 1px; border-color: #191919; border-radius: 4px;
}
.toast:hover { background-color: #333333; }
.toast__text { padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; color: #DADADA; flex-shrink: 1; }
.sb-right--error { color: #FF6B60; }
.sb-task { flex-direction: row; align-items: center; flex-shrink: 0; padding: 0 6px; border-radius: 2px; }
.sb-task:hover { background-color: #2B2B2B; }
.sb-task__icon { width: 14px; height: 14px; margin-right: 6px; }
.sb-task__name { width: 160px; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sb-task__bar { width: 100px; height: 6px; border-radius: 3px; background-color: #383838; }
.dlg-list { padding: 2px 0 2px 10px; }
.ed-modal > .dlg { flex-grow: 0; }
.dlg-list .unity-label { padding: 0; }
.progress .unity-progress-bar { margin: 6px 0 0 0; }
.dlg-title { flex-grow: 1; padding: 0 10px; -unity-text-align: middle-left; -unity-font-style: bold; background-color: #373737;
             border-bottom-width: 1px; border-color: #191919; white-space: nowrap; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kDialogUss, "builtin:dialogs.uss");
    f.Root()->AddStyleSheet(sheet);
}

std::string Buf(const char* b) { return b; }
}  // namespace

void EditorApp::DrawDialogsUITK() {
    const char* name = "##Dialog";
    Vec2 size(460, 150);
    switch (dialog_) {
        case Dialog::UnsavedChanges: name = "Unsaved Changes##dlg"; size = {440, 84}; break;
        case Dialog::DeleteAsset: name = "Delete Asset##dlg"; size = {460, 106}; break;
        case Dialog::NewProject: name = "New Project##dlg"; size = {560, 136}; break;
        case Dialog::BuildResult: name = "Build Player##dlg"; size = dialogText_.empty() ? Vec2(560, 140) : Vec2(600, 300); break;
        case Dialog::Rename: name = "Rename##dlg"; break;
        case Dialog::SaveLayout: name = "Save Layout##dlg"; size = {440, 112}; break;
        case Dialog::SafeMode: name = "Script Compilation Errors##dlg"; size = {600, 140}; break;
        case Dialog::PrefabUnsaved: name = "Unsaved Prefab##dlg"; size = {460, 84}; break;
        default: break;
    }
    BeginModal(name, size);
    ToolkitWindow("Dialog", [this](UITKForm& f) { BuildDialogUI(f); });
    gui::End();
}

// A modal window centred on the main window above the dimmed editor, with a title strip (the text before "##").
// The caller fills it at the cursor and ends it with gui::End().
void EditorApp::BeginModal(const char* title, Vec2 contentSize) {
    const float titleH = 26.0f;
    const gui::Viewport* vp = gui::GetMainViewport();
    gui::SetNextWindowPos(vp->Pos);
    gui::SetNextWindowSize(vp->Size);
    gui::Begin("##modaldim", gui::WindowNoInputs | gui::WindowTopmost);
    gui::BringWindowToDisplayFront(gui::GetCurrentWindow());
    gui::AddRectFilled(vp->Pos, Vec2(vp->Pos.x + vp->Size.x, vp->Pos.y + vp->Size.y), gui::Rgba(0, 0, 0, 100));
    gui::End();
    Vec2 size(contentSize.x, contentSize.y + titleH);
    Vec2 c = vp->GetCenter();
    gui::SetNextWindowPos(Vec2(std::floor(c.x - size.x * 0.5f), std::floor(c.y - size.y * 0.5f)));
    gui::SetNextWindowSize(size);
    gui::Begin(title, gui::WindowModal | gui::WindowTopmost);
    gui::BringWindowToDisplayFront(gui::GetCurrentWindow());
    std::string text = title;
    if (size_t h = text.find("##"); h != std::string::npos) text.resize(h);
    ToolkitWindow(("Modal Title " + text).c_str(), [text](UITKForm& f) { UseStyles(f); f.Text(text, "dlg-title"); }, nullptr, titleH);
}

void EditorApp::BuildDialogUI(UITKForm& f) {
    UseStyles(f);
    // The content follows the open dialog (and, for Build, whether the build has run).
    f.Rebuilding([this] { return std::to_string((int)dialog_) + "|" + std::to_string(dialogText_.empty()); }, [this](UITKForm& b) {
        Engine& e = Engine::Get();
        auto close = [this] { dialog_ = Dialog::None; };
        b.BeginBox("dlg");
        switch (dialog_) {
            case Dialog::UnsavedChanges:
                b.Text("The scene has unsaved changes. Save them?", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Save", [this, &e] {
                    SaveCurrentScene(false);
                    if (!e.SceneDirty()) ProceedAfterUnsaved();
                });
                b.Btn("Don't Save", [this, &e] { e.ClearSceneDirty(); ProceedAfterUnsaved(); });
                b.Btn("Cancel", [this] {
                    pendingOpenScene_.clear();
                    pendingExit_ = false;
                    dialog_ = Dialog::None;
                });
                b.End();
                break;
            case Dialog::PrefabUnsaved:
                b.Dyn([this] { return "The prefab '" + stage_.path + "' has unsaved changes."; }, "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Save", [this] { SavePrefabStage(); dialog_ = Dialog::None; ClosePrefabStage(true); });
                b.Btn("Discard", [this] { dialog_ = Dialog::None; ClosePrefabStage(true); });
                b.Btn("Cancel", close);
                b.End();
                break;
            case Dialog::SafeMode:
                b.Text("This project's scripts have compilation errors.", "dlg-text");
                b.Text("Safe Mode opens only the Console, Project and Inspector and runs no project code, so you can fix the errors. "
                       "It ends by itself once the scripts compile.", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Enter Safe Mode", [this] { EnterSafeMode(); dialog_ = Dialog::None; });
                b.Btn("Ignore", close);
                b.Btn("Quit", [this] { dialog_ = Dialog::None; window_.RequestClose(); });
                b.End();
                break;
            case Dialog::SaveLayout: {
                auto get = [this] { return Buf(nameBuf_); };
                auto set = [this](const std::string& v) { std::snprintf(nameBuf_, sizeof(nameBuf_), "%s", v.c_str()); };
                TextField* name = b.TextIn("Name", get, set, false);
                name->input->onCommit = [this] {
                    if (dialog_ == Dialog::SaveLayout && nameBuf_[0]) { SaveLayout(nameBuf_); dialog_ = Dialog::None; }
                };
                auto focused = std::make_shared<bool>(false);
                b.OnSync([name, focused] { if (!*focused) { name->input->Focus(); name->input->SelectAll(); *focused = true; } });
                b.ShowIf(b.Text("A layout with this name is replaced.", "dlg-warn"), [this] {
                    auto users = UserLayouts();
                    return std::find(users.begin(), users.end(), std::string(nameBuf_)) != users.end();
                });
                b.BeginBox("dlg-buttons");
                b.EnableIf(b.Btn("Save", [this] { SaveLayout(nameBuf_); dialog_ = Dialog::None; }), [this] { return nameBuf_[0] != 0; });
                b.Btn("Cancel", close);
                b.End();
                break;
            }
            case Dialog::DeleteAsset:
                b.Text("Delete '" + dialogText_ + "'?", "dlg-text");
                b.Text("It is moved to the Recycle Bin.", "dlg-text");
                b.BeginBox("dlg-buttons");
                b.Btn("Delete", [this] { DeleteDialogAsset(); });
                b.Btn("Cancel", close);
                b.End();
                break;
            case Dialog::NewProject: {
                b.TextIn("Name", [this] { return Buf(nameBuf_); }, [this](const std::string& v) { std::snprintf(nameBuf_, sizeof(nameBuf_), "%s", v.c_str()); }, false);
                b.BeginBox("dlg-path");
                b.TextIn("Location", [this] { return Buf(pathBuf_); }, [this](const std::string& v) { std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", v.c_str()); }, false);
                b.Btn("...", [this] {
                    if (auto p = PickFolder(window_.Handle(), L"Select the parent folder")) std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", Narrow(p->wstring()).c_str());
                });
                b.End();
                auto target = [this] { return fs::path(Widen(pathBuf_)) / Widen(nameBuf_); };
                b.Dyn([target] { return Narrow(target().wstring()); }, "ed-note");
                b.BeginBox("dlg-buttons");
                Button* create = b.Btn("Create", [this, target] {
                    fs::path t = target();
                    if (CreateProjectOnDisk(t, nameBuf_)) {
                        dialog_ = Dialog::None;
                        RelaunchWithProject(t);
                    } else {
                        SetStatus("Failed to create project");
                    }
                });
                b.EnableIf(create, [this, target] { return nameBuf_[0] && pathBuf_[0] && !fs::exists(target()); });
                b.Btn("Cancel", close);
                b.End();
                break;
            }
            case Dialog::BuildResult:
                if (dialogText_.empty()) {
                    b.BeginBox("dlg-path");
                    b.TextIn("Output folder", [this] { return Buf(pathBuf_); },
                             [this](const std::string& v) { std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", v.c_str()); }, false);
                    b.Btn("...", [this] {
                        if (auto p = PickFolder(window_.Handle(), L"Select the output folder")) std::snprintf(pathBuf_, sizeof(pathBuf_), "%s", Narrow(p->wstring()).c_str());
                    });
                    b.End();
                    b.Note("The folder is replaced. Scripts are compiled into the player assembly.");
                    b.BeginBox("dlg-buttons");
                    b.Btn("Build", [this] { BuildFromDialog(); });
                    b.Btn("Cancel", close);
                    b.End();
                } else {
                    b.BeginScroll("dlg-scroll");
                    b.Text(dialogText_, "dlg-mono");
                    b.End();
                    b.BeginBox("dlg-buttons");
                    b.Btn("Run", [this] { if (!lastBuildExe_.empty()) OpenWithShell(lastBuildExe_); });
                    b.Btn("Open Folder", [this] { OpenWithShell(fs::path(Widen(pathBuf_))); });
                    b.Btn("Close", [this] { dialog_ = Dialog::None; dialogText_.clear(); });
                    b.End();
                }
                break;
            default:
                b.BeginBox("dlg-buttons");
                b.Btn("Close", close);
                b.End();
                break;
        }
        b.End();
    });
}

void EditorApp::ToolkitModal(const char* title, Vec2 size, const std::function<void(UITKForm&)>& build, const std::function<bool()>& open) {
    (void)open;   // the caller stops calling when the modal closes
    // Content height from the last frame's layout (the first frame uses a guess).
    float h = size.y > 0 ? size.y : (modalHeights_.count(title) ? modalHeights_[title] : 120.0f);
    BeginModal(title, Vec2(size.x, h));
    std::string key = std::string("Modal ") + title;
    ToolkitWindow(key.c_str(), build);
    if (size.y <= 0)
        if (UITKWindow* w = uitkWindows_[key].get(); w && w->Host() && w->Host()->Root()->ChildCount() > 0) {
            // Measured: the content box's natural height (the root fills the window).
            w->Host()->Root()->AddClass("ed-modal");
            uitk::VisualElement* content = w->Host()->Root()->ChildAt(0);
            float want = std::ceil(content->Layout().h * w->Host()->Panel().scale);
            if (want > 0) modalHeights_[title] = want;
        }
    gui::End();
}

// ------------------------------------------------------------------ Content Drawer
void EditorApp::ToggleContentDrawer() {
    drawerOpen_ = !drawerOpen_;
    if (drawerOpen_) drawerOpenFrame_ = gui::GetFrameCount();
}

void EditorApp::DrawContentDrawer() {
    float target = drawerOpen_ ? 1.0f : 0.0f;
    float step = gui::GetIO().DeltaTime * 7.0f;
    drawerT_ = drawerT_ < target ? std::min(target, drawerT_ + step) : std::max(target, drawerT_ - step);
    if (drawerT_ <= 0) return;
    const gui::Viewport* vp = gui::GetMainViewport();
    float h = std::max(180.0f, std::round(vp->WorkSize.y * 0.42f));
    float ease = 1.0f - (1.0f - drawerT_) * (1.0f - drawerT_);
    Vec2 pos(vp->WorkPos.x, vp->WorkPos.y + vp->WorkSize.y - h * ease);
    gui::SetNextWindowPos(pos);
    gui::SetNextWindowSize(Vec2(vp->WorkSize.x, h));
    gui::Begin("##ContentDrawer", gui::WindowNoBringToFrontOnFocus);
    gui::BringWindowToDisplayFront(gui::GetCurrentWindow());
    gui::AddRectFilled(pos, Vec2(pos.x + vp->WorkSize.x, pos.y + h), gui::Rgba(56, 56, 56));
    ToolkitWindow("Content Drawer Header", [this](UITKForm& f) {
        f.BeginBox("drawer-head")->SetInlineStyle("flex-direction: row; align-items: center; flex-grow: 1; background-color: #282828; "
                                                  "border-top-width: 1px; border-color: #191919; padding: 0 4px");
        f.Text("Content Drawer")->SetInlineStyle("-unity-font-style: bold; padding: 0 6px");
        f.Flex();
        f.Btn("Dock in Layout", [this] {
            drawerOpen_ = false;
            drawerT_ = 0;
            showProject_ = true;
            pendingFocusWindow_ = "Project";
        })->tooltip = "Show the Project window in the layout";
        f.Btn("Close", [this] { drawerOpen_ = false; })->tooltip = "Close (Escape)";
        f.End();
    }, nullptr, 24);
    DrawUITKProject();
    gui::End();
    if (!drawerOpen_ || gui::GetFrameCount() == drawerOpenFrame_) return;
    // Close on Escape or a click outside, unless a menu, popup or rename field of the browser is open.
    bool overlays = (menuPopups_ && menuPopups_->Panel().Overlay()->ChildCount() > 0) ||
                    (uitkProject_ && uitkProject_->Panel().Overlay()->ChildCount() > 0);
    if (overlays || gui::GetIO().WantTextInput) return;
    Vec2 m = gui::GetIO().MousePos;
    bool inside = m.x >= pos.x && m.y >= pos.y && m.y < pos.y + h;
    if (gui::IsKeyPressed(gui::KeyEscape, false) || ((gui::IsMouseClicked(0) || gui::IsMouseClicked(1)) && !inside && !gui::GetDragPayload()))
        drawerOpen_ = false;
}

// Toasts: short editor messages stacked above the status bar's right end; they fade out after a few seconds and a
// click opens the Console.
void EditorApp::DrawToasts() {
    const double now = gui::GetTime(), life = 4.5;
    std::erase_if(toasts_, [&](const Toast& t) { return now - t.t0 > life; });
    if (toasts_.empty()) return;
    if (!toastHost_) {
        toastHost_ = std::make_unique<UIToolkitHost>(renderer_, "Toasts");
        static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kDialogUss, "builtin:dialogs.uss");
        toastHost_->Root()->AddStyleSheet(sheet);
        toastHost_->Root()->AddClass("toast-root");
    }
    VisualElement* root = toastHost_->Root();
    std::string sig;
    for (auto& t : toasts_) sig += std::to_string(t.level) + t.text + "\n";
    if (sig != toastSig_) {
        toastSig_ = sig;
        root->Clear();
        for (auto& t : toasts_) {
            auto* box = root->AddNew<VisualElement>();
            box->AddClass("toast");
            int level = t.level;
            box->generateVisualContent = [level](Painter& p, const Rect& r) {
                icons::Draw(p, {11, (r.h - 16) * 0.5f, 16, 16}, level >= 2 ? icons::Id::Error : level == 1 ? icons::Id::Warning : icons::Id::Info);
            };
            box->RegisterCallback(EventType::Click, [this](Event&) {
                showConsole_ = true;
                pendingFocusWindow_ = "Console";
            });
            box->AddNew<Label>(t.text)->AddClass("toast__text");
        }
    }
    // Fade in quickly, out over the last second.
    for (size_t i = 0; i < toasts_.size() && i < (size_t)root->ChildCount(); ++i) {
        double age = now - toasts_[i].t0;
        float a = (float)std::clamp(std::min(age / 0.15, (life - age) / 1.0), 0.0, 1.0);
        char b[16];
        std::snprintf(b, sizeof(b), "%.2f", a);
        root->ChildAt((int)i)->SetStyle("opacity", b);
    }
    const gui::Viewport* vp = gui::GetMainViewport();
    float w = 440, h = (float)toasts_.size() * 38.0f + 4;
    gui::SetNextWindowPos(Vec2(vp->Pos.x + vp->Size.x - w - 10, vp->Pos.y + vp->Size.y - kStatusBarHeight - h - 8));
    gui::SetNextWindowSize(Vec2(w, h));
    gui::Begin("##Toasts", gui::WindowTopmost | gui::WindowNoFocusOnAppearing | gui::WindowNoBringToFrontOnFocus);
    toastHost_->Draw("toasts", Vec2(w, h));
    gui::End();
}

void EditorApp::BuildStatusBarUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("sb");
    // Content Drawer button.
    Button* drawer = f.Btn("", [this] { ToggleContentDrawer(); }, "sb-btn sb-btn--icon");
    drawer->tooltip = "Content Drawer (Ctrl+Space)";
    f.Push(drawer);
    f.Text("Content Drawer")->pickingMode = PickingMode::Ignore;
    f.End();
    drawer->generateVisualContent = [](Painter& p, const Rect& r) { icons::Draw(p, {6, (r.h - 14) * 0.5f, 14, 14}, icons::Id::Folder, {0.84f, 0.68f, 0.36f, 1}); };
    f.OnSync([this, drawer] { drawer->EnableClass("sb-btn--on", drawerOpen_); });
    // Console button with the warning and error counts (like Unreal's Output Log button).
    Button* console = f.Btn("", [this] {
        showConsole_ = true;
        pendingFocusWindow_ = "Console";
    }, "sb-btn");
    console->tooltip = "Console";
    f.Push(console);
    f.Text("Console")->pickingMode = PickingMode::Ignore;
    Label* warns = f.Text("0", "sb-count");
    Label* errs = f.Text("0", "sb-count");
    warns->pickingMode = errs->pickingMode = PickingMode::Ignore;
    auto countIcon = [](Label* l, icons::Id id) {
        l->generateVisualContent = [id](Painter& p, const Rect& r) { icons::Draw(p, {1, (r.h - 13) * 0.5f, 13, 13}, id); };
    };
    countIcon(warns, icons::Id::Warning);
    countIcon(errs, icons::Id::Error);
    f.End();
    f.OnSync([this, warns, errs] {
        std::string w = std::to_string(logWarnings_), e = std::to_string(logErrors_);
        if (warns->Text() != w) warns->SetText(w);
        if (errs->Text() != e) errs->SetText(e);
    });
    f.Add<VisualElement>()->AddClass("sb-sep");
    // Last console message (click: open the Console).
    Label* log = f.Dyn([this] { return lastLog_; }, "sb-log");
    log->RegisterCallback(EventType::Click, [this](Event&) {
        showConsole_ = true;
        pendingFocusWindow_ = "Console";
    });
    log->generateVisualContent = [this](Painter& p, const Rect& r) {
        if (lastLog_.empty()) return;
        icons::Id id = lastLogLevel_ >= 2 ? icons::Id::Error : lastLogLevel_ == 1 ? icons::Id::Warning : icons::Id::Info;
        icons::Draw(p, {4, (r.h - 14) * 0.5f, 14, 14}, id);
    };
    f.OnSync([this, log, shown = -2]() mutable {
        log->EnableClass("sb-log--warn", lastLogLevel_ == 1);
        log->EnableClass("sb-log--error", lastLogLevel_ >= 2);
        log->EnableClass("sb-log--icon", !lastLog_.empty());
        int state = lastLog_.empty() ? -1 : lastLogLevel_;   // what the icon shows
        if (state != shown) { shown = state; log->MarkDirtyRepaint(); }
    });
    // Tasks summary (click: Background Tasks window).
    auto main = [this]() -> const BackgroundTask* {
        if (tasks_.empty()) return nullptr;
        for (auto& t : tasks_) if (t.status == 0) return &t;
        return &tasks_.front();
    };
    auto running = [this] { int n = 0; for (auto& t : tasks_) n += t.status == 0; return n; };
    VisualElement* task = f.BeginBox("sb-task");
    f.ShowIf(task, [this] { return !tasks_.empty(); });
    task->RegisterCallback(EventType::Click, [this](Event&) { showTasks_ = true; });
    auto* icon = f.Add<VisualElement>();
    icon->AddClass("sb-task__icon");
    icon->liveContent = true;   // spinner
    icon->generateVisualContent = [running](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        if (running() > 0) {   // spinner
            float a0 = (float)gui::GetTime() * 6.0f;
            p.BeginPath();
            for (int i = 0; i <= 12; ++i) {
                float a = a0 + i * 0.4f;
                Vec2 pt{cx + std::cos(a) * 5.5f, cy + std::sin(a) * 5.5f};
                if (i == 0) p.MoveTo(pt); else p.LineTo(pt);
            }
            p.Stroke({0.45f, 0.7f, 1.0f, 1}, 2.0f);
        } else {
            float rad[4] = {4, 4, 4, 4};
            p.FillRect({cx - 4, cy - 4, 8, 8}, {0.43f, 0.78f, 0.43f, 1}, rad);
        }
    };
    f.Dyn([main, running] {
        const BackgroundTask* t = main();
        int n = running();
        return t ? t->name + (n > 1 ? " (+" + std::to_string(n - 1) + ")" : std::string()) : std::string();
    }, "sb-task__name");
    auto* bar = f.Add<VisualElement>();
    bar->AddClass("sb-task__bar");
    bar->liveContent = true;    // progress
    bar->generateVisualContent = [main](Painter& p, const Rect& r) {
        const BackgroundTask* t = main();
        if (!t) return;
        float rad[4] = {3, 3, 3, 3};
        Color c{0.3f, 0.55f, 0.95f, 1};
        if (t->progress < 0 && t->status == 0) {   // indeterminate: a sliding segment
            float frac = std::fmod((float)gui::GetTime() * 0.6f, 1.0f);
            float x0 = std::max(0.0f, frac - 0.3f) * r.w, x1 = std::min(1.0f, frac) * r.w;
            p.FillRect({x0, 0, x1 - x0, r.h}, c, rad);
        } else {
            float v = t->status == 0 ? std::clamp(t->progress, 0.0f, 1.0f) : 1.0f;
            p.FillRect({0, 0, r.w * v, r.h}, c, rad);
        }
    };
    f.End();   // icon and bar are liveContent: repainted every frame while the task box shows
    // Editor status (short messages, script errors) or the frame rate.
    Label* right = f.Text("", "sb-right");
    f.OnSync([this, right, shownAt = -1.0]() mutable {
        Engine& e = Engine::Get();
        std::string text;
        if (!e.ScriptsOk()) text = "Script errors — fix them to enter Play Mode";
        else {
            // The frame rate is shown 4 times a second (a label changing every frame repaints the bar every frame).
            double t = gui::GetTime();
            if (t - shownAt < 0.25 && right->Text().ends_with(" FPS")) return;
            shownAt = t;
            text = std::format("{:.0f} FPS", fpsSmooth_);
        }
        if (right->Text() != text) right->SetText(text);
        right->EnableClass("sb-right--error", !e.ScriptsOk());
    });
    f.End();
}

void EditorApp::BuildVcsRevertUI(UITKForm& f) {
    UseStyles(f);
    f.Rebuilding([this] { std::string k; for (auto& p : vcs_.confirmRevert) k += p + "\n"; return k; }, [this](UITKForm& b) {
        b.BeginBox("dlg");
        b.Text(std::format("Discard local changes to {} file(s)? This cannot be undone.", vcs_.confirmRevert.size()), "dlg-text");
        b.BeginBox("dlg-list");
        for (size_t i = 0; i < vcs_.confirmRevert.size() && i < 8; ++i) b.Text("• " + vcs_.confirmRevert[i]);
        if (vcs_.confirmRevert.size() > 8) b.Note("...");
        b.End();
        b.BeginBox("dlg-buttons");
        b.Btn("Revert", [this] { VcsConfirmRevert(); });
        b.Btn("Cancel", [this] { vcs_.confirmRevert.clear(); });
        b.End();
        b.End();
    });
}

void EditorApp::BuildSliceSheetUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("dlg");
    f.Dyn([this] { return tiles_.slicePath; }, "dlg-text");
    f.Int("Columns", tiles_.sliceCols, {}, 1, 64);
    f.Int("Rows", tiles_.sliceRows, {}, 1, 64);
    f.BeginBox("dlg-buttons");
    f.Btn("Create Tiles", [this] {
        int n = SliceSheetIntoPalette(tiles_.palette, tiles_.slicePath, tiles_.sliceCols, tiles_.sliceRows);
        SetStatus("Created " + std::to_string(n) + " tiles from " + tiles_.slicePath);
        tiles_.sliceOpen = false;
    });
    f.Btn("Cancel", [this] { tiles_.sliceOpen = false; });
    f.End();
    f.End();
}

void EditorApp::BuildScriptProgressUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("progress");
    f.Dyn([this] { return progressText_; });
    f.Progress([this] { return std::clamp(progress_, 0.0f, 1.0f); }, [this] { return std::format("{:.0f}%", std::clamp(progress_, 0.0f, 1.0f) * 100); });
    f.End();
}

void EditorApp::BuildGameStatsUI(UITKForm& f) {
    UseStyles(f);
    f.BeginBox("stats");
    f.Text("Statistics", "stats-title");
    auto row = [&f](const char* label, std::function<std::string()> value) {
        f.BeginRow("stats-row");
        f.Text(label, "stats-label");
        f.Dyn(std::move(value));
        f.End();
    };
    row("FPS", [this] { return std::format("{:.0f} ({:.1f} ms)", fpsSmooth_, 1000.0f / std::max(fpsSmooth_, 1.0f)); });
    row("Draw calls", [this] { return std::to_string(renderer_.Stats().drawCalls); });
    row("Triangles", [this] { return std::to_string(renderer_.Stats().triangles); });
    row("Lights", [this] { return std::to_string(renderer_.Stats().lights); });
    row("Screen", [this] { return std::format("{}x{} (x{:.2f})", gameStatsScreen_.first, gameStatsScreen_.second, gameStatsScale_); });
    row("Objects", [] { return std::to_string(Engine::Get().GetScene().Objects().size()); });
    row("Audio", [this] { return std::string(muteAudio_ ? "muted" : "on"); });
    f.End();
}

}  // namespace prism::editor
