// Prism Engine editor — the editor shell on UI Toolkit: the title bar (the window caption merged with the main menu
// and the main toolbar, like Unreal's), Safe Mode bar, Start screen and the Search popup.
#include "EditorPlatform.h"
#ifdef _WIN32
#include <windowsx.h>
#endif

#include <format>

#include "EditorApp.h"
#include "EditorIcons.h"
#include "EditorUtil.h"
#include "MenuAdapter.h"
#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kShellUss = R"USS(
.tb-root { background-color: #191919; }
.tb { flex-direction: row; align-items: center; flex-grow: 1; height: 100%; }
.tb-side { flex-grow: 1; flex-basis: 0; flex-shrink: 1; min-width: 0; flex-direction: row; align-items: center; height: 100%; overflow: hidden; }
.tb-side--right { justify-content: flex-end; }
.tb-center { flex-direction: row; align-items: center; flex-shrink: 0; margin: 0 10px; }
.tb-logo { width: 38px; height: 100%; flex-shrink: 0; }
.tb-burger { display: none; }
.tb--narrow .tb-burger { display: flex; }
.tb--narrow .tb-menus, .tb--narrow .tb-title { display: none; }
.tb--narrow .tb-side { flex-basis: auto; }
.tb-title { color: #808080; padding: 0 10px 0 6px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; min-width: 0; }
.tb .unity-button {
    min-height: 0; height: 22px; margin: 0 2px; padding: 0 8px; border-width: 0; border-radius: 3px;
    background-color: #383838; color: #C4C4C4; flex-shrink: 0;
}
.tb .unity-button:hover { background-color: #424242; }
.tb .unity-button:active { background-color: #6A6A6A; }
.tb .tb-icon { width: 28px; padding: 0; }
.tb .tb-nav { width: 24px; background-color: rgba(0, 0, 0, 0); }
.tb .tb-nav:hover { background-color: #383838; }
.tb .tb-nav:disabled { opacity: 0.35; }
.tb-group { flex-direction: row; flex-shrink: 0; }
.tb .tb-play { width: 32px; padding: 0; margin: 0 1px 0 0; border-radius: 0; }
.tb .tb-play--first { border-top-left-radius: 3px; border-bottom-left-radius: 3px; }
.tb .tb-play--last { border-top-right-radius: 3px; border-bottom-right-radius: 3px; margin-right: 0; }
.tb .tb-play--on { background-color: #46607C; }
.tb .tb-play--on:hover { background-color: #4F6D8E; }
.tb .tb-pause--on { background-color: #6A6A6A; }
.tb .tb-drop { flex-direction: row; align-items: center; padding: 0 4px 0 8px; }
.tb-arrow { width: 12px; height: 12px; margin-left: 4px; }
.tb .tb-more { width: 18px; padding: 0; margin: 0 6px 0 0; background-color: rgba(0, 0, 0, 0); }
.tb .tb-cap { width: 46px; height: 100%; margin: 0; padding: 0; border-radius: 0; background-color: rgba(0, 0, 0, 0); color: #BDBDBD; }
.tb .tb-cap:hover { background-color: #333333; color: #FFFFFF; }
.tb .tb-cap:active { background-color: #444444; }
.tb .tb-cap--close:hover { background-color: #C42B1C; }
.tb .tb-cap--close:active { background-color: #9E2418; }
.tb .mb { flex-direction: row; align-items: center; height: 100%; flex-shrink: 0; }
.tb .mb .mb-title {
    height: 24px; padding: 0 7px; margin: 0; border-radius: 3px; background-color: rgba(0, 0, 0, 0); color: #C4C4C4;
}
.tb .mb .mb-title:hover { background-color: #383838; }
.tb .mb .mb-title--open { background-color: #2C5D87; color: #FFFFFF; }
.tb .mb .mb-title:disabled { opacity: 0.45; }
.safe { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 8px; background-color: #6B2420; }
.safe .unity-button { min-height: 22px; margin: 0 3px; flex-shrink: 0; }
.safe-title { -unity-font-style: bold; padding-right: 10px; }
.start { align-items: center; padding-top: 60px; flex-grow: 1; background-color: #282828; }
.start-col { width: 640px; max-width: 95%; flex-grow: 1; }
.start-title { font-size: 30px; padding: 0; }
.start-sub { color: #8A8A8A; padding: 2px 0 18px 0; }
.start-buttons { flex-direction: row; margin-bottom: 12px; }
.start-buttons .unity-button { width: 150px; min-height: 34px; margin: 0 8px 0 0; }
.start-recent { height: 300px; flex-grow: 0; border-width: 1px; border-color: #191919; background-color: #383838; border-radius: 3px; }
.start-row { flex-direction: column; justify-content: center; padding: 0 8px; flex-grow: 1; }
.start-row__name { padding: 0; }
.start-row__path { padding: 0; color: #8C8C8C; font-size: 11.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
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
.search-detail { color: #8A8A8A; flex-shrink: 1; flex-grow: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
)USS";

void UseStyles(UITKForm& f) {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kShellUss, "builtin:shell.uss");
    f.Root()->AddStyleSheet(sheet);
}

// A toolbar button drawing a vector icon in the button's text colour.
Button* IconButton(UITKForm& f, std::function<void(Painter&, const Rect&, Color)> icon, std::function<void()> click, const char* cls = "tb-icon") {
    Button* b = f.Btn("", std::move(click), cls);
    b->generateVisualContent = [b, icon = std::move(icon)](Painter& p, const Rect& r) { icon(p, r, b->Style().color); };
    return b;
}

using icons::Line;

using icons::Tri;

// A small down arrow after a dropdown's text.
void DropArrow(UITKForm& f) {
    auto* a = f.Add<VisualElement>();
    a->AddClass("tb-arrow");
    a->pickingMode = PickingMode::Ignore;
    a->generateVisualContent = [a](Painter& p, const Rect& r) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        p.Triangles({{cx - 3.5f, cy - 2}, {cx + 3.5f, cy - 2}, {cx, cy + 2}}, {0, 1, 2}, a->Style().color);
    };
}
}  // namespace

// ------------------------------------------------------------------ title bar
void EditorApp::BuildTitleBarUI(UITKForm& f) {
    UseStyles(f);
    f.Root()->AddClass("tb-root");
    Engine& e = Engine::Get();
    f.OnSync([this] {
        if (!hasProject_) return;
        RefreshCustomTools();
        if (tool_ == Tool::Custom) {   // a component tool whose target left the selection falls back
            bool ok = false;
            for (auto& ct : customTools_) if (ct.type == customTool_ && CustomToolAvailable(ct)) ok = true;
            if (!ok) tool_ = previousTool_;
        }
    });
    f.BeginBox("tb");

    // Left: logo, main menus, project and scene.
    f.BeginBox("tb-side");
    auto* logo = f.Add<VisualElement>();
    logo->AddClass("tb-logo");
    logo->generateVisualContent = [](Painter& p, const Rect& r) {
        // A prism splitting a ray into a spectrum.
        float cx = r.w * 0.5f, cy = r.h * 0.5f + 1;
        Line(p, {cx - 15, cy + 3}, {cx - 3, cy - 0.5f}, {0.80f, 0.80f, 0.82f, 1}, 1.3f);
        const Color spectrum[3] = {{0.95f, 0.36f, 0.32f, 1}, {0.98f, 0.82f, 0.30f, 1}, {0.36f, 0.62f, 1.0f, 1}};
        for (int i = 0; i < 3; ++i) Line(p, {cx + 2, cy}, {cx + 14, cy + 1.0f + i * 2.6f}, spectrum[i], 1.4f);
        Tri(p, {cx, cy - 9}, {cx + 8, cy + 6}, {cx - 8, cy + 6}, {0.86f, 0.86f, 0.90f, 1});
        Tri(p, {cx, cy - 5.2f}, {cx + 4.9f, cy + 4}, {cx - 4.9f, cy + 4}, {0.098f, 0.098f, 0.098f, 1});
    };
    Button* burger = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, icons::Id::Menu, c);
    }, nullptr, "tb-icon tb-burger");
    burger->tooltip = "Menu";
    burger->clicked = [this, burger] {
        Rect wb = burger->WorldBound();
        OpenMenu([this] { BuildMainMenus(); }, ToScreen(burger, {wb.x, wb.Bottom() + 2}));
    };
    VisualElement* menus = f.BeginBox("tb-menus");
    menus->SetStyle("flex-direction", "row");
    menus->SetStyle("height", "100%");
    if (hasProject_) BuildMenuBarUI(f);
    f.End();
    Label* title = f.Text("", "tb-title");
    f.OnSync([this, root = f.Root()] {
        float w = root->Layout().w;
        bool narrow = hasProject_ && w > 0 && w < 960;   // below this the menus and the right-hand tools collide
        if (root->HasClass("tb--narrow") != narrow) root->EnableClass("tb--narrow", narrow);
    });
    f.OnSync([this, title, &e] {
        std::string t = "Prism Editor";
        if (hasProject_) t = Narrow(projectRoot_.filename().wstring()) + "  \xC2\xB7  " + e.GetScene().name + (e.SceneDirty() ? "*" : "");
        if (title->Text() != t) title->SetText(t);
    });
    f.End();

    // Centre: play controls.
    VisualElement* center = f.BeginBox("tb-center");
    f.ShowIf(center, [this] { return hasProject_; });
    f.BeginBox("tb-group");
    auto playing = [&e] { return e.State() != PlayState::Edit; };
    auto paused = [&e] { return e.State() == PlayState::Paused; };
    Button* play = IconButton(f, [playing](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        if (playing()) p.FillRect({cx - 5, cy - 5, 10, 10}, c);
        else p.Triangles({{cx - 4, cy - 6}, {cx - 4, cy + 6}, {cx + 6, cy}}, {0, 1, 2}, c);
    }, [this, playing] { if (playing()) ExitPlay(); else EnterPlay(); }, "tb-play tb-play--first");
    Button* pause = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        p.FillRect({cx - 5, cy - 5, 3.5f, 10}, c);
        p.FillRect({cx + 1.5f, cy - 5, 3.5f, 10}, c);
    }, [&e, paused] { e.SetPaused(!paused()); }, "tb-play");
    pause->tooltip = "Pause (Ctrl+Shift+P)";
    Button* step = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        p.Triangles({{cx - 5, cy - 5}, {cx - 5, cy + 5}, {cx + 2, cy}}, {0, 1, 2}, c);
        p.FillRect({cx + 3, cy - 5, 2.5f, 10}, c);
    }, [&e, paused] {
        if (!paused()) e.SetPaused(true);
        e.RequestStep();
    }, "tb-play tb-play--last");
    step->tooltip = "Step (Ctrl+Alt+P)";
    f.EnableIf(play, [this] { return !safeMode_; });
    f.EnableIf(pause, playing);
    f.EnableIf(step, playing);
    f.OnSync([play, pause, playing, paused, shown = -1]() mutable {
        play->EnableClass("tb-play--on", playing());
        pause->EnableClass("tb-pause--on", paused());
        if (shown == (int)playing()) return;   // the glyph changes with the state only
        shown = (int)playing();
        play->tooltip = playing() ? "Stop (Ctrl+P)" : "Play (Ctrl+P)";
        play->MarkDirtyRepaint();
    });
    f.End();
    f.End();

    // Right: undo history, search, layout, more, then the window buttons.
    f.BeginBox("tb-side tb-side--right");
    VisualElement* tools = f.BeginBox("tb-group");
    f.ShowIf(tools, [this] { return hasProject_; });
    // Selection history.
    Button* back = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, icons::Id::Back, c);
    }, [this] { SelectionStep(true); }, "tb-icon tb-nav");
    back->tooltip = "Previous selection";
    Button* forward = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, icons::Id::Forward, c);
    }, [this] { SelectionStep(false); }, "tb-icon tb-nav");
    forward->tooltip = "Next selection";
    f.EnableIf(back, [this] { return !selectionBack_.empty(); });
    f.EnableIf(forward, [this] { return !selectionForward_.empty(); });
    f.Space(4);
    Button* history = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, icons::Id::History, c);
    }, nullptr);
    history->tooltip = "Undo History";
    history->clicked = [this, history] {
        Rect wb = history->WorldBound();
        OpenMenu([this] { DrawUndoHistoryMenu(); }, ToScreen(history, {wb.x, wb.Bottom() + 2}));
    };
    Button* search = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        icons::Draw(p, {r.w * 0.5f - 7, r.h * 0.5f - 7, 14, 14}, icons::Id::Search, c);
    }, [this] { OpenSearch(); });
    search->tooltip = "Search (Ctrl+K)";
    Button* layout = f.Btn("", nullptr, "tb-drop");
    layout->tooltip = "Layout";
    f.Push(layout);
    f.Text("Layout")->pickingMode = PickingMode::Ignore;
    DropArrow(f);
    f.End();
    layout->clicked = [this, layout] {
        Rect wb = layout->WorldBound();
        OpenMenu([this] { DrawLayoutMenu(false); }, ToScreen(layout, {wb.x, wb.Bottom() + 2}));
    };
    Button* more = IconButton(f, [](Painter& p, const Rect& r, Color c) {
        float cx = r.w * 0.5f, cy = r.h * 0.5f;
        float rad[4] = {1.2f, 1.2f, 1.2f, 1.2f};
        for (int i = -1; i <= 1; ++i) p.FillRect({cx - 1.2f, cy - 1.2f + i * 5.0f, 2.4f, 2.4f}, c, rad);
    }, nullptr, "tb-more");
    more->tooltip = "More";
    more->clicked = [this, more] {
        Rect wb = more->WorldBound();
        OpenMenu([this] {
            if (menu::MenuItem("Project Settings...")) showSettings_ = true;
            if (menu::MenuItem("Preferences...")) showPrefs_ = true;
            if (menu::MenuItem("Shortcuts...")) showShortcuts_ = true;
            menu::Separator();
            if (menu::MenuItem("Background Tasks")) showTasks_ = true;
        }, ToScreen(more, {wb.x, wb.Bottom() + 2}));
    };
    f.End();

#ifdef _WIN32
    // Window buttons (the caption is ours: WM_NCCALCSIZE gives the whole window to the client area).
    HWND hwnd = window_.Handle();
    IconButton(f, [](Painter& p, const Rect& r, Color c) {
        float cx = std::floor(r.w * 0.5f), cy = std::floor(r.h * 0.5f) + 0.5f;
        Line(p, {cx - 5, cy}, {cx + 5, cy}, c, 1.0f);
    }, [hwnd] { PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE, 0); }, "tb-cap")->tooltip = "Minimize";
    Button* max = IconButton(f, [hwnd](Painter& p, const Rect& r, Color c) {
        float cx = std::floor(r.w * 0.5f) + 0.5f, cy = std::floor(r.h * 0.5f) + 0.5f;
        auto box = [&](float x, float y, float s) {
            p.BeginPath();
            p.MoveTo({x, y}); p.LineTo({x + s, y}); p.LineTo({x + s, y + s}); p.LineTo({x, y + s});
            p.ClosePath();
            p.Stroke(c, 1.0f);
        };
        if (IsZoomed(hwnd)) {
            box(cx - 5, cy - 3, 8);
            Line(p, {cx - 3, cy - 3}, {cx - 3, cy - 5}, c, 1.0f);
            Line(p, {cx - 3, cy - 5}, {cx + 5, cy - 5}, c, 1.0f);
            Line(p, {cx + 5, cy - 5}, {cx + 5, cy + 3}, c, 1.0f);
            Line(p, {cx + 5, cy + 3}, {cx + 3, cy + 3}, c, 1.0f);
        } else {
            box(cx - 5, cy - 5, 10);
        }
    }, [hwnd] { PostMessageW(hwnd, WM_SYSCOMMAND, IsZoomed(hwnd) ? SC_RESTORE : SC_MAXIMIZE, 0); }, "tb-cap");
    f.OnSync([max, hwnd, shown = -1]() mutable {
        int z = IsZoomed(hwnd) != 0;
        if (z == shown) return;
        shown = z;
        max->tooltip = z ? "Restore Down" : "Maximize";
        max->MarkDirtyRepaint();
    });
    IconButton(f, [](Painter& p, const Rect& r, Color c) {
        float cx = std::floor(r.w * 0.5f) + 0.5f, cy = std::floor(r.h * 0.5f) + 0.5f;
        Line(p, {cx - 5, cy - 5}, {cx + 5, cy + 5}, c, 1.1f);
        Line(p, {cx + 5, cy - 5}, {cx - 5, cy + 5}, c, 1.1f);
    }, [hwnd] { PostMessageW(hwnd, WM_SYSCOMMAND, SC_CLOSE, 0); }, "tb-cap tb-cap--close")->tooltip = "Close";
#endif   // on Linux the window manager draws the frame and its buttons
    f.End();
    f.End();
}

// Undo History (main toolbar): the scene's undo steps, oldest first; choosing one undoes or redoes up to it.
void EditorApp::DrawUndoHistoryMenu() {
    const std::vector<std::string>& u = undo_.UndoLabels();
    const std::vector<std::string>& r = undo_.RedoLabels();
    bool editing = Engine::Get().State() == PlayState::Edit;
    if (u.empty() && r.empty()) {
        menu::MenuItem("Nothing to undo", nullptr, false, false);
        return;
    }
    const int cur = (int)u.size(), total = (int)(u.size() + r.size());
    auto label = [&](int i) -> std::string {
        if (i == 0) return "Scene loaded";
        return i <= cur ? u[(size_t)i - 1] : r[r.size() - (size_t)(i - cur)];
    };
    const int kShown = 40;
    int first = std::max(0, total - kShown);
    if (first > 0) menu::MenuItem(std::format("({} older steps)", first).c_str(), nullptr, false, false);
    for (int i = first; i <= total; ++i) {
        std::string text = std::format("{}##{}", label(i), i);
        if (menu::MenuItem(text.c_str(), nullptr, i == cur, editing && i != cur)) {
            for (int k = cur; k > i; --k) DoUndo();
            for (int k = cur; k < i; ++k) DoRedo();
        }
    }
}

// WM_NCHITTEST in the title bar: its empty parts move the window like a native caption.
int EditorApp::TitleBarHitTest(int x, int y) {
    auto it = uitkWindows_.find("Title Bar");
    if (it == uitkWindows_.end() || !it->second || !it->second->Host()) return HTCAPTION;
    UIToolkitHost* host = it->second->Host();
    Panel& p = host->Panel();
    Vec2 o = host->Origin();
    Vec2 ratio = gui::GetPixelRatio();   // x, y: client pixels; the panel works in UI units
    float ux = x / ratio.x, uy = y / ratio.y;
    // Buttons (menus, play controls, window buttons) and open menus keep the mouse; everything else is caption.
    for (VisualElement* e = p.Pick({(ux - o.x) / p.scale, (uy - o.y) / p.scale}); e; e = e->Parent())
        if (dynamic_cast<Button*>(e) || e->HasClass("unity-menu-layer")) return HTCLIENT;
    return HTCAPTION;
}

// The custom window frame: no system caption (the title bar is ours), native resize borders, snapping and the
// system menu stay.
bool EditorApp::FrameMessage(void* hwndPtr, unsigned msg, uintptr_t wp, intptr_t lp, intptr_t& result) {
#ifndef _WIN32
    // The window manager draws the frame (title bar, resize borders) on Linux.
    (void)hwndPtr; (void)msg; (void)wp; (void)lp; (void)result;
    return false;
#else
    HWND hwnd = (HWND)hwndPtr;
    switch (msg) {
        case WM_NCCALCSIZE: {
            if (!wp) return false;
            auto* params = reinterpret_cast<NCCALCSIZE_PARAMS*>(lp);
            LONG top = params->rgrc[0].top;
            DefWindowProcW(hwnd, msg, wp, lp);   // left, right and bottom borders
            params->rgrc[0].top = top;
            if (IsZoomed(hwnd)) {
                UINT dpi = GetDpiForWindow(hwnd);
                params->rgrc[0].top += GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            }
            result = 0;
            return true;
        }
        case WM_NCHITTEST: {
            LRESULT hit = DefWindowProcW(hwnd, msg, wp, lp);
            if (hit != HTCLIENT) { result = hit; return true; }
            POINT pt{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            ScreenToClient(hwnd, &pt);
            if (!IsZoomed(hwnd)) {
                UINT dpi = GetDpiForWindow(hwnd);
                int frame = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                RECT rc;
                GetClientRect(hwnd, &rc);
                if (pt.y < frame) {
                    result = pt.x < frame * 2 ? HTTOPLEFT : pt.x >= rc.right - frame * 2 ? HTTOPRIGHT : HTTOP;
                    return true;
                }
            }
            result = pt.y < (LONG)(kMenuBarHeight * gui::GetPixelRatio().y) ? TitleBarHitTest(pt.x, pt.y) : HTCLIENT;
            return true;
        }
        case WM_NCMOUSEMOVE:
        case WM_NCMOUSELEAVE:
            gui::AddMousePosEvent(-1e6f, -1e6f);   // over the caption: nothing in the window is hovered
            return false;
        default:
            return false;
    }
#endif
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
    f.ShowIf(f.Dyn([this] { return status_; }, "start-status"), [this] { return gui::GetTime() < statusUntil_; });
    f.End();
    f.End();
}

// ------------------------------------------------------------------ Search
void EditorApp::DrawSearchUITK() {
    const gui::Viewport* vp = gui::GetMainViewport();
    searchHits_ = SearchHits();
    float listH = searchHits_.empty() ? (searchText_.empty() ? 0.0f : 24.0f) : std::min((float)searchHits_.size() * 20.0f + 8, vp->WorkSize.y * 0.55f);
    float w = std::min(640.0f, vp->WorkSize.x - 40);
    gui::SetNextWindowPos(Vec2(vp->WorkPos.x + (vp->WorkSize.x - w) * 0.5f, vp->WorkPos.y + 70));
    gui::SetNextWindowSize(Vec2(w, 46 + listH));
    gui::SetNextWindowFocus();
    gui::Begin("##search", gui::WindowTopmost);
    bool appearing = !searchShown_;
    searchShown_ = true;

    // Keyboard: arrows move the selection, Enter opens it, Escape closes.
    int activate = -1;
    if (!searchHits_.empty()) {
        if (gui::IsKeyPressed(gui::KeyDown)) searchSelected_ = std::min(searchSelected_ + 1, (int)searchHits_.size() - 1);
        if (gui::IsKeyPressed(gui::KeyUp)) searchSelected_ = std::max(searchSelected_ - 1, 0);
    }
    searchSelected_ = std::clamp(searchSelected_, 0, std::max(0, (int)searchHits_.size() - 1));
    if (gui::IsKeyPressed(gui::KeyEnter, false)) activate = searchSelected_;
    if (gui::IsKeyPressed(gui::KeyEscape, false)) showSearch_ = false;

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
    if (!appearing && !gui::IsWindowHovered() && gui::IsMouseClicked(0)) showSearch_ = false;
    if (!showSearch_) searchShown_ = false;
    gui::End();
    if (activate >= 0 && activate < (int)searchHits_.size()) ActivateSearchHit(searchHits_[(size_t)activate]);
}

}  // namespace prism::editor
