// Shortcut manager (FR-UI-07): every editor command has an id, a context and a default key; profiles override keys,
// conflicts are detected per context and the Shortcuts window rebinds keys interactively.
#include <algorithm>
#include <cctype>
#include <map>

#include "EditorApp.h"
#include "Gui.h"
#include "CanvasUITK.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "prism/Engine.h"

namespace prism::editor {

namespace {

const std::pair<const char*, int> kNamedKeys[] = {
    {"Delete", gui::KeyDelete}, {"Backspace", gui::KeyBackspace}, {"Enter", gui::KeyEnter}, {"Escape", gui::KeyEscape},
    {"Space", gui::KeySpace}, {"Tab", gui::KeyTab}, {"Insert", gui::KeyInsert}, {"Home", gui::KeyHome}, {"End", gui::KeyEnd},
    {"PageUp", gui::KeyPageUp}, {"PageDown", gui::KeyPageDown}, {"Left", gui::KeyLeft}, {"Right", gui::KeyRight},
    {"Up", gui::KeyUp}, {"Down", gui::KeyDown}, {"Minus", gui::KeyMinus}, {"Equal", gui::KeyEqual},
    {"Comma", gui::KeyComma}, {"Period", gui::KeyPeriod}, {"Slash", gui::KeySlash}, {"Backquote", gui::KeyGrave},
    {"LeftBracket", gui::KeyLeftBracket}, {"RightBracket", gui::KeyRightBracket}, {"Semicolon", gui::KeySemicolon},
};

std::string KeyName(int key) {
    if (key >= gui::Letter('A') && key <= gui::Letter('Z')) return std::string(1, (char)('A' + (key - gui::Letter('A'))));
    if (key >= gui::Digit(0) && key <= gui::Digit(9)) return std::string(1, (char)('0' + (key - gui::Digit(0))));
    if (key >= gui::Function(1) && key <= gui::Function(12)) return "F" + std::to_string(key - gui::Function(1) + 1);
    for (auto& [n, k] : kNamedKeys) if (k == key) return n;
    return "";
}

// Ctrl, Shift, Alt (generic, left and right) and the Windows keys (virtual-key codes).
bool IsModifierKey(int k) {
    return (k >= 0x10 && k <= 0x12) || (k >= 0xA0 && k <= 0xA5) || k == 0x5B || k == 0x5C;
}

}  // namespace

std::string KeyCombo::ToString() const {
    if (!key) return "";
    std::string s;
    if (ctrl) s += "Ctrl+";
    if (shift) s += "Shift+";
    if (alt) s += "Alt+";
    return s + KeyName(key);
}

KeyCombo KeyCombo::Parse(const std::string& text) {
    KeyCombo c;
    size_t p = 0;
    while (p <= text.size()) {
        size_t q = text.find('+', p);
        std::string part = text.substr(p, q == std::string::npos ? std::string::npos : q - p);
        // "Ctrl++" style is not used; a trailing empty part ends the loop.
        std::string low = part;
        for (auto& ch : low) ch = (char)std::tolower((unsigned char)ch);
        if (low == "ctrl" || low == "control" || low == "%") c.ctrl = true;
        else if (low == "shift" || low == "#") c.shift = true;
        else if (low == "alt" || low == "&") c.alt = true;
        else if (!part.empty()) {
            std::string up = part;
            for (auto& ch : up) ch = (char)std::toupper((unsigned char)ch);
            if (up.size() == 1 && up[0] >= 'A' && up[0] <= 'Z') c.key = gui::Letter('A') + (up[0] - 'A');
            else if (up.size() == 1 && up[0] >= '0' && up[0] <= '9') c.key = gui::Digit(0) + (up[0] - '0');
            else if (up.size() >= 2 && up[0] == 'F' && std::isdigit((unsigned char)up[1])) {
                int n = std::atoi(up.c_str() + 1);
                if (n >= 1 && n <= 12) c.key = gui::Function(1) + (n - 1);
            } else {
                for (auto& [n, k] : kNamedKeys) {
                    std::string nu = n;
                    for (auto& ch : nu) ch = (char)std::toupper((unsigned char)ch);
                    if (nu == up || (up == "DEL" && k == gui::KeyDelete) || (up == "ESC" && k == gui::KeyEscape)) c.key = k;
                }
            }
        }
        if (q == std::string::npos) break;
        p = q + 1;
    }
    return c;
}

bool KeyCombo::Pressed() const {
    if (!key) return false;
    gui::IO& io = gui::GetIO();
    return io.KeyCtrl == ctrl && io.KeyShift == shift && io.KeyAlt == alt && gui::IsKeyPressed(key, false);
}

// ------------------------------------------------------------------ registry
void EditorApp::AddCommand(const std::string& id, const std::string& context, const std::string& key, std::function<void()> run) {
    commands_.push_back({id, context, KeyCombo::Parse(key), std::move(run)});
}

void EditorApp::RegisterCommands() {
    commands_.clear();
    Engine& e = Engine::Get();
    auto editing = [&e] { return e.State() == PlayState::Edit; };
    auto panel = [this](bool& flag, const char* window) {
        return [this, &flag, window] {
            flag = true;
            pendingFocusWindow_ = window;
        };
    };
    AddCommand("File/New Scene", "Global", "Ctrl+N", [this, editing] {
        if (!editing()) return;
        if (Engine::Get().SceneDirty()) { pendingOpenScene_ = "<new>"; dialog_ = Dialog::UnsavedChanges; }
        else NewSceneWithDefaults();
    });
    AddCommand("File/Save", "Global", "Ctrl+S", [this, editing] { if (editing()) SaveCurrentScene(false); });
    AddCommand("File/Save As...", "Global", "Ctrl+Shift+S", [this, editing] { if (editing()) SaveCurrentScene(true); });
    AddCommand("File/Build Settings...", "Global", "Ctrl+Shift+B", [this] { showBuild_ = true; });
    AddCommand("File/Build And Run", "Global", "Ctrl+B", [this, editing] { if (editing()) BuildAndRun(); });
    AddCommand("Edit/Undo", "Global", "Ctrl+Z", [this] { DoUndo(); });
    AddCommand("Edit/Redo", "Global", "Ctrl+Y", [this] { DoRedo(); });
    AddCommand("Edit/Redo (Alternate)", "Global", "Ctrl+Shift+Z", [this] { DoRedo(); });
    AddCommand("Edit/Duplicate", "Global", "Ctrl+D", [this] { if (SelectedObject()) DuplicateSelection(); });
    AddCommand("Edit/Delete", "Global", "Delete", [this] {
        if (SelectedObject() && selectedAsset_.empty() && (sceneFocused_ || gui::IsWindowFocused())) DeleteSelected();
    });
    AddCommand("Edit/Play", "Global", "Ctrl+P", [this, editing] { if (editing()) EnterPlay(); else ExitPlay(); });
    AddCommand("Edit/Pause", "Global", "Ctrl+Shift+P", [&e] { if (e.State() != PlayState::Edit) e.SetPaused(e.State() != PlayState::Paused); });
    AddCommand("Edit/Step", "Global", "Ctrl+Alt+P", [&e] {
        if (e.State() == PlayState::Edit) return;
        if (e.State() != PlayState::Paused) e.SetPaused(true);
        e.RequestStep();
    });
    AddCommand("Edit/Search...", "Global", "Ctrl+K", [this] { OpenSearch(); });
    AddCommand("Edit/Project Settings...", "Global", "", [this] { showSettings_ = true; });
    AddCommand("Edit/Preferences...", "Global", "", [this] { showPrefs_ = true; });
    AddCommand("Edit/Shortcuts...", "Global", "", [this] { showShortcuts_ = true; });
    AddCommand("GameObject/Create Empty", "Global", "Ctrl+Shift+N", [this, editing] { if (editing()) CreateObject("GameObject"); });
    AddCommand("GameObject/Group Selection", "Global", "Ctrl+G", [this, editing] { if (editing()) GroupSelection(); });
    AddCommand("Window/Scene", "Global", "Ctrl+1", panel(showScene_, "Scene"));
    AddCommand("Window/Game", "Global", "Ctrl+2", panel(showGame_, "Game"));
    AddCommand("Window/Inspector", "Global", "Ctrl+3", panel(showInspector_, "Inspector"));
    AddCommand("Window/Hierarchy", "Global", "Ctrl+4", panel(showHierarchy_, "Hierarchy"));
    AddCommand("Window/Project", "Global", "Ctrl+5", panel(showProject_, "Project"));
    AddCommand("Window/Content Drawer", "Global", "Ctrl+Space", [this] { ToggleContentDrawer(); });
    AddCommand("Window/Animation", "Global", "Ctrl+6", panel(showAnimation_, "Animation"));
    AddCommand("Window/Profiler", "Global", "Ctrl+7", panel(showProfiler_, "Profiler"));
    AddCommand("Window/Console", "Global", "Ctrl+Shift+C", panel(showConsole_, "Console"));
    AddCommand("Window/Background Tasks", "Global", "", [this] { showTasks_ = true; });
    AddCommand("Tools/Hand", "Scene View", "Q", [this] { tool_ = Tool::Hand; });
    AddCommand("Tools/Move", "Scene View", "W", [this] { tool_ = Tool::Move; });
    AddCommand("Tools/Rotate", "Scene View", "E", [this] { tool_ = Tool::Rotate; });
    AddCommand("Tools/Scale", "Scene View", "R", [this] { tool_ = Tool::Scale; });
    AddCommand("Tools/Rect", "Scene View", "T", [this] { tool_ = Tool::Rect; });
    AddCommand("Tools/Transform", "Scene View", "Y", [this] { tool_ = Tool::Transform; });
    AddCommand("Tools/Toggle Pivot Space", "Scene View", "X", [this] { localSpace_ = !localSpace_; });
    AddCommand("Scene View/Frame Selected", "Scene View", "F", [this] { FocusSelection(); });
    AddCommand("Scene View/Toggle Visibility", "Scene View", "H", [this] { ToggleSelectionVisibility(); });
}

const EditorApp::Command* EditorApp::FindCommand(const std::string& id) const {
    for (auto& c : commands_) if (c.id == id) return &c;
    return nullptr;
}

KeyCombo EditorApp::ShortcutBinding(const std::string& id) const {
    auto it = shortcutOverrides_.find(id);
    if (it != shortcutOverrides_.end()) return it->second;
    if (const Command* c = FindCommand(id)) return c->defaultKey;
    if (id.rfind("Menu/", 0) == 0) {   // [MenuItem] from scripts
        std::string path = id.substr(5);
        for (auto& m : scriptMenus_)
            if (m.path == path) return KeyCombo{m.key, m.ctrl, m.shift, m.alt};
    }
    return {};
}

const char* EditorApp::ShortcutText(const std::string& id) {
    std::string& s = shortcutTextCache_[id];
    s = ShortcutBinding(id).ToString();
    return s.empty() ? nullptr : s.c_str();
}

bool EditorApp::RunCommand(const std::string& id) {
    if (const Command* c = FindCommand(id)) {
        if (c->run) c->run();
        return true;
    }
    if (id.rfind("Menu/", 0) == 0) {
        pendingMenu_.push_back({id.substr(5), 0});
        return true;
    }
    return false;
}

// Runs the command bound to a pressed key; commands of an active narrower context win over global ones.
void EditorApp::DispatchShortcuts() {
    RefreshScriptExtras();
    gui::IO& io = gui::GetIO();
    if (io.WantTextInput || capturingShortcut_ || !hasProject_ || safeMode_) return;
    bool sceneActive = (sceneHovered_ || sceneFocused_) && cameraDrag_ == 0;
    const bool canvasKeys = UITKCanvas::AnyHasKeyboard() && !sceneActive;
    const Command* best = nullptr;
    std::string bestMenu;
    for (auto& c : commands_) {
        if (c.context == "Scene View" && !sceneActive) continue;
        KeyCombo k = ShortcutBinding(c.id);
        if (!k.Pressed()) continue;
        if (canvasKeys && !k.ctrl && !k.alt) continue;   // a focused canvas (dope sheet, graph, timeline) uses plain keys
        if (!best || (best->context == "Global" && c.context != "Global")) best = &c;
    }
    if (!best) {
        RefreshScriptMenus();
        for (auto& m : scriptMenus_) {
            if (m.path.rfind("CONTEXT/", 0) == 0) continue;
            if (ShortcutBinding("Menu/" + m.path).Pressed()) { bestMenu = m.path; break; }
        }
    }
    if (best && best->run) best->run();
    else if (!bestMenu.empty()) pendingMenu_.push_back({bestMenu, 0});
}

// Commands sharing a key in the same context (Global conflicts with everything).
std::vector<std::string> EditorApp::ShortcutConflicts(const std::string& id) const {
    std::vector<std::string> out;
    KeyCombo k = ShortcutBinding(id);
    if (k.Empty()) return out;
    const Command* self = FindCommand(id);
    std::string ctx = self ? self->context : "Global";
    for (auto& c : commands_) {
        if (c.id == id) continue;
        if (!(ShortcutBinding(c.id) == k)) continue;
        if (c.context == ctx) out.push_back(c.id);
    }
    for (auto& m : scriptMenus_) {
        std::string mid = "Menu/" + m.path;
        if (mid != id && ctx == "Global" && ShortcutBinding(mid) == k && m.path.rfind("CONTEXT/", 0) != 0) out.push_back(mid);
    }
    return out;
}

// ------------------------------------------------------------------ profiles
static fs::path ShortcutDir() { return UserDataDir() / "Shortcuts"; }

std::vector<std::string> EditorApp::ShortcutProfiles() const {
    std::vector<std::string> out = {"Default"};
    std::error_code ec;
    for (auto& f : fs::directory_iterator(ShortcutDir(), ec))
        if (f.path().extension() == L".json") out.push_back(Narrow(f.path().stem().wstring()));
    return out;
}

void EditorApp::LoadShortcutProfile(const std::string& name) {
    shortcutOverrides_.clear();
    shortcutProfile_ = name.empty() ? "Default" : name;
    if (shortcutProfile_ == "Default") return;
    std::string text;
    if (!ReadTextFile(ShortcutDir() / (Widen(shortcutProfile_) + L".json"), text)) { shortcutProfile_ = "Default"; return; }
    Json j = Json::parse(text, nullptr, false);
    if (j.is_object() && j.contains("bindings") && j["bindings"].is_object())
        for (auto& [id, v] : j["bindings"].items())
            if (v.is_string()) shortcutOverrides_[id] = KeyCombo::Parse(v.get<std::string>());
}

void EditorApp::SaveShortcutProfile() {
    if (shortcutProfile_ == "Default" || ephemeral_) return;
    Json b = Json::object();
    for (auto& [id, k] : shortcutOverrides_) b[id] = k.ToString();
    std::error_code ec;
    fs::create_directories(ShortcutDir(), ec);
    WriteTextFile(ShortcutDir() / (Widen(shortcutProfile_) + L".json"), Json::object({{"bindings", b}}).dump(2));
}

void EditorApp::SetBinding(const std::string& id, const KeyCombo& k) {
    if (shortcutProfile_ == "Default") {   // the default profile is read-only: edits go to a copy
        std::string base = "Custom";
        auto profiles = ShortcutProfiles();
        std::string name = base;
        for (int n = 2; std::find(profiles.begin(), profiles.end(), name) != profiles.end(); ++n) name = base + " " + std::to_string(n);
        shortcutProfile_ = name;
        SetStatus("Shortcut profile '" + name + "' created (Default is read-only)");
    }
    shortcutOverrides_[id] = k;
    SaveShortcutProfile();
    SavePreferences();
}

// ------------------------------------------------------------------ window
// Key capture for the binding being edited (Esc cancels, Backspace clears).
void EditorApp::ShortcutCaptureTick() {
    if (capturingShortcut_) {
        gui::IO& io = gui::GetIO();
        if (gui::IsKeyPressed(gui::KeyEscape, false)) capturingShortcut_ = false;
        else if (gui::IsKeyPressed(gui::KeyBackspace, false) && !io.KeyCtrl && !io.KeyShift && !io.KeyAlt) {
            SetBinding(captureId_, {});
            capturingShortcut_ = false;
        } else {
            for (int k = 0x08; k < gui::KeyCount; ++k) {
                if (IsModifierKey(k) || !gui::IsKeyPressed(k, false) || KeyName(k).empty()) continue;
                SetBinding(captureId_, {k, io.KeyCtrl, io.KeyShift, io.KeyAlt});
                capturingShortcut_ = false;
                break;
            }
        }
    }
}

void EditorApp::DeleteShortcutProfile() {
    std::error_code ec;
    fs::remove(ShortcutDir() / (Widen(shortcutProfile_) + L".json"), ec);
    LoadShortcutProfile("Default");
    SavePreferences();
}

void EditorApp::DrawShortcutsWindow() {
    gui::SetNextWindowSize(Vec2(720, 520));
    if (!DockBegin("Shortcuts", &showShortcuts_)) { gui::End(); capturingShortcut_ = false; return; }
    ToolkitWindow("Shortcuts", [this](UITKForm& f) { BuildShortcutsUI(f); });
    gui::End();
}

}  // namespace prism::editor
