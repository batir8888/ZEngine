// C# editor extensions (FR-EXT-01/05, FR-UI-06): [MenuItem] entries in the main and context menus with shortcuts and
// validation, EditorWindow instances drawn as dockable ImGui windows, the immediate-mode GUI backend used by
// GUILayout/EditorGUILayout, editor services ("editor.*" engine calls) and --execute-method.
#include <windows.h>
#include <shellapi.h>

#include <cfloat>
#include <cstdio>
#include <cstring>

#include "EditorApp.h"
#include "EditorUtil.h"
#include "imgui.h"
#include "prism/Assets.h"
#include "prism/Engine.h"
#include "prism/SceneSerializer.h"

namespace prism::editor {

namespace {

// ------------------------------------------------------------------ GUI backend
// Op codes mirror PrismEngine.GuiOp (managed/PrismEngine/EditorApi/Gui.cs).
enum GuiOp {
    OpLabel = 0, OpButton = 1, OpToggle = 2, OpFloatField = 3, OpIntField = 4, OpSlider = 5, OpIntSlider = 6,
    OpTextField = 7, OpTextArea = 8, OpVector = 9, OpColor = 10, OpFoldout = 11, OpHelpBox = 12, OpPopup = 13,
    OpSpace = 14, OpSeparator = 15, OpBeginHorizontal = 16, OpEndHorizontal = 17, OpBeginScroll = 18, OpEndScroll = 19,
    OpBeginDisabled = 20, OpEndDisabled = 21, OpIndent = 22, OpLabelField = 23, OpWindowInfo = 25, OpProgressBar = 26,
    OpObjectField = 27, OpNextWidth = 28, OpBeginVertical = 29, OpEndVertical = 30, OpToolbar = 31, OpBoldLabel = 32,
    OpLastText = 99,
};

struct GuiState {
    bool active = false;             // inside a GUI pass (a window or inspector is being drawn)
    int widget = 0;                  // per-pass widget counter (ImGui ids)
    struct Layout { bool horizontal; bool first; };
    std::vector<Layout> layouts;     // open BeginHorizontal/BeginVertical groups
    int scrolls = 0, disabled = 0;
    float indent = 0;
    float nextWidth = -2;            // -2 none, -1 stretch, else pixels
    std::string lastText;
    std::string text;                // edit buffer
};
GuiState g_gui;

std::vector<std::string> SplitLines(const char* s) {
    std::vector<std::string> out;
    std::string cur;
    for (const char* p = s ? s : ""; *p; ++p) {
        if (*p == '\n') { out.push_back(cur); cur.clear(); }
        else cur += *p;
    }
    if (!cur.empty() || !out.empty()) out.push_back(cur);
    return out;
}

bool InRow() { return !g_gui.layouts.empty() && g_gui.layouts.back().horizontal; }

// Starts a widget: row placement, width and a field label on the left (unless inside a horizontal group).
// Returns the ImGui label to use for the widget itself.
std::string Prepare(const char* label, bool fieldLabel) {
    if (InRow()) {
        if (!g_gui.layouts.back().first) ImGui::SameLine();
        g_gui.layouts.back().first = false;
    }
    std::string l = label ? label : "";
    if (g_gui.nextWidth >= 0) ImGui::SetNextItemWidth(g_gui.nextWidth);
    else if (g_gui.nextWidth == -1) ImGui::SetNextItemWidth(-FLT_MIN);
    bool widthSet = g_gui.nextWidth != -2;
    g_gui.nextWidth = -2;
    if (!fieldLabel) return l;
    if (!l.empty() && !InRow()) {
        BeginField(l.c_str());
        return "##f";
    }
    if (!widthSet) ImGui::SetNextItemWidth(InRow() ? 120.0f : -FLT_MIN);
    return l.empty() ? std::string("##f") : l;
}

int GuiCall(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap) {
    if (op == OpLastText) {
        if (sbuf && scap > 0) {
            size_t n = std::min<size_t>(g_gui.lastText.size(), (size_t)scap - 1);
            std::memcpy(sbuf, g_gui.lastText.data(), n);
            sbuf[n] = 0;
        }
        return (int)g_gui.lastText.size();
    }
    if (!g_gui.active || !ImGui::GetCurrentContext()) return -1;
    auto In = [&](int i, float d = 0) { return in && i < count ? in[i] : d; };
    std::string lbl = label ? label : "";
    bool labelRight = !lbl.empty() && lbl[0] == '\x02';   // GUILayout.Toggle / ToggleLeft: checkbox with the text on the right
    if (labelRight) lbl.erase(0, 1);
    ImGui::PushID(g_gui.widget++);
    int result = 0;
    switch (op) {
    case OpLabel: Prepare(nullptr, false); ImGui::TextWrapped("%s", lbl.c_str()); break;
    case OpBoldLabel:
        Prepare(nullptr, false);
        ImGui::SeparatorText(lbl.c_str());
        break;
    case OpLabelField: {
        std::string l = Prepare(label, true);
        (void)l;
        ImGui::AlignTextToFramePadding();
        ImGui::TextUnformatted(text ? text : "");
        break;
    }
    case OpButton: {
        Prepare(nullptr, false);
        bool stretch = !InRow();
        result = ImGui::Button(lbl.c_str(), ImVec2(stretch ? -FLT_MIN : 0, 0)) ? 1 : 0;
        break;
    }
    case OpToggle: {
        bool v = In(0) != 0;
        if (labelRight || lbl.empty()) { Prepare(nullptr, false); result = ImGui::Checkbox((labelRight ? lbl : std::string("##t")).c_str(), &v); }
        else { std::string l = Prepare(label, true); result = ImGui::Checkbox(l.c_str(), &v); }
        if (out) out[0] = v ? 1.0f : 0.0f;
        break;
    }
    case OpFloatField: {
        float v = In(0);
        std::string l = Prepare(label, true);
        result = ImGui::DragFloat(l.c_str(), &v, 0.05f, 0, 0, "%.3f");
        if (out) out[0] = v;
        break;
    }
    case OpIntField: {
        int v = (int)In(0);
        std::string l = Prepare(label, true);
        result = ImGui::DragInt(l.c_str(), &v, 0.2f);
        if (out) out[0] = (float)v;
        break;
    }
    case OpSlider: {
        float v = In(0);
        std::string l = Prepare(label, true);
        result = ImGui::SliderFloat(l.c_str(), &v, In(1), In(2, 1));
        if (out) out[0] = v;
        break;
    }
    case OpIntSlider: {
        int v = (int)In(0);
        std::string l = Prepare(label, true);
        result = ImGui::SliderInt(l.c_str(), &v, (int)In(1), (int)In(2, 1));
        if (out) out[0] = (float)v;
        break;
    }
    case OpTextField:
    case OpTextArea: {
        g_gui.text = text ? text : "";
        std::string l = Prepare(label, true);
        result = InputString(l.c_str(), g_gui.text, op == OpTextArea ? std::max(2, (int)In(0, 4)) : 0) ? 1 : 0;
        if (result) g_gui.lastText = g_gui.text;
        break;
    }
    case OpVector: {
        float v[4] = {In(0), In(1), In(2), In(3)};
        std::string l = Prepare(label, true);
        int n = std::clamp(count, 2, 4);
        result = (n == 2 ? ImGui::DragFloat2(l.c_str(), v, 0.05f) : n == 3 ? ImGui::DragFloat3(l.c_str(), v, 0.05f)
                                                                     : ImGui::DragFloat4(l.c_str(), v, 0.05f)) ? 1 : 0;
        if (out) for (int i = 0; i < n; ++i) out[i] = v[i];
        break;
    }
    case OpColor: {
        float c[4] = {In(0, 1), In(1, 1), In(2, 1), In(3, 1)};
        std::string l = Prepare(label, true);
        result = ImGui::ColorEdit4(l.c_str(), c, ImGuiColorEditFlags_Float) ? 1 : 0;
        if (out) for (int i = 0; i < 4; ++i) out[i] = c[i];
        break;
    }
    case OpFoldout: {
        Prepare(nullptr, false);
        ImGui::SetNextItemOpen(In(0) != 0, ImGuiCond_Always);
        result = ImGui::TreeNodeEx(lbl.c_str(), ImGuiTreeNodeFlags_NoTreePushOnOpen | ImGuiTreeNodeFlags_SpanAvailWidth) ? 1 : 0;
        break;
    }
    case OpHelpBox: {
        Prepare(nullptr, false);
        int type = (int)In(0);
        ImVec4 col = type == 3 ? ImVec4(0.95f, 0.35f, 0.3f, 1) : type == 2 ? ImVec4(0.95f, 0.75f, 0.25f, 1) : ImVec4(0.55f, 0.75f, 0.95f, 1);
        const char* icon = type == 3 ? "[!]" : type == 2 ? "[?]" : type == 1 ? "[i]" : "";
        ImGui::PushStyleColor(ImGuiCol_ChildBg, ImGui::GetStyleColorVec4(ImGuiCol_FrameBg));
        const ImGuiStyle& st = ImGui::GetStyle();
        float iconW = *icon ? ImGui::CalcTextSize(icon).x + st.ItemSpacing.x : 0.0f;
        float wrapW = ImGui::GetContentRegionAvail().x - st.WindowPadding.x * 2 - iconW - 2;
        float h = ImGui::CalcTextSize(text ? text : "", nullptr, false, wrapW).y + st.WindowPadding.y * 2 + 2;
        ImGui::BeginChild("##help", ImVec2(-FLT_MIN, h), ImGuiChildFlags_Borders, ImGuiWindowFlags_NoScrollbar);
        if (*icon) { ImGui::TextColored(col, "%s", icon); ImGui::SameLine(); }
        ImGui::TextWrapped("%s", text ? text : "");
        ImGui::EndChild();
        ImGui::PopStyleColor();
        break;
    }
    case OpPopup: {
        std::vector<std::string> items = SplitLines(text);
        int sel = (int)In(0);
        std::string l = Prepare(label, true);
        const char* preview = sel >= 0 && sel < (int)items.size() ? items[(size_t)sel].c_str() : "";
        if (ImGui::BeginCombo(l.c_str(), preview)) {
            for (int i = 0; i < (int)items.size(); ++i)
                if (ImGui::Selectable(items[(size_t)i].c_str(), i == sel) && i != sel) { sel = i; result = 1; }
            ImGui::EndCombo();
        }
        if (out) out[0] = (float)sel;
        break;
    }
    case OpToolbar: {
        std::vector<std::string> items = SplitLines(text);
        int sel = (int)In(0);
        Prepare(nullptr, false);
        for (int i = 0; i < (int)items.size(); ++i) {
            if (i) ImGui::SameLine(0, 2);
            bool on = i == sel;
            if (on) ImGui::PushStyleColor(ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
            if (ImGui::Button(items[(size_t)i].c_str()) && !on) { sel = i; result = 1; }
            if (on) ImGui::PopStyleColor();
        }
        if (out) out[0] = (float)sel;
        break;
    }
    case OpSpace:
        if (InRow()) { ImGui::SameLine(); ImGui::Dummy(ImVec2(In(0, 6), 0)); }
        else ImGui::Dummy(ImVec2(0, In(0, 6)));
        break;
    case OpSeparator: Prepare(nullptr, false); ImGui::Separator(); break;
    case OpBeginHorizontal:
    case OpBeginVertical:
        Prepare(nullptr, false);
        ImGui::BeginGroup();
        g_gui.layouts.push_back({op == OpBeginHorizontal, true});
        break;
    case OpEndHorizontal:
    case OpEndVertical:
        if (!g_gui.layouts.empty() && g_gui.layouts.back().horizontal == (op == OpEndHorizontal)) {
            g_gui.layouts.pop_back();
            ImGui::EndGroup();
        }
        break;
    case OpBeginScroll: {
        Prepare(nullptr, false);
        float h = In(2);
        ImGui::BeginChild("##scroll", ImVec2(-FLT_MIN, h > 0 ? h : -FLT_MIN), ImGuiChildFlags_None, ImGuiWindowFlags_HorizontalScrollbar);
        if (ImGui::IsWindowAppearing()) { ImGui::SetScrollX(In(0)); ImGui::SetScrollY(In(1)); }
        if (out) { out[0] = ImGui::GetScrollX(); out[1] = ImGui::GetScrollY(); }
        ++g_gui.scrolls;
        ImGui::PopID();
        return 1;   // the child window keeps its own id scope until EndScroll
    }
    case OpEndScroll:
        if (g_gui.scrolls > 0) { --g_gui.scrolls; ImGui::EndChild(); }
        break;
    case OpBeginDisabled:
        ImGui::PopID();
        ImGui::BeginDisabled(In(0, 1) != 0);
        ++g_gui.disabled;
        return 1;
    case OpEndDisabled:
        ImGui::PopID();
        if (g_gui.disabled > 0) { --g_gui.disabled; ImGui::EndDisabled(); }
        return 1;
    case OpIndent: {
        float d = In(0) * 16.0f;
        if (d > 0) ImGui::Indent(d);
        else if (d < 0) ImGui::Unindent(-d);
        g_gui.indent += d;
        break;
    }
    case OpNextWidth: g_gui.nextWidth = In(0) < 0 ? -1.0f : In(0); break;
    case OpWindowInfo:
        if (out && count >= 4) {
            ImVec2 a = ImGui::GetContentRegionAvail();
            out[0] = a.x; out[1] = a.y;
            out[2] = ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows) ? 1.0f : 0.0f;
            out[3] = ImGui::IsWindowHovered(ImGuiHoveredFlags_RootAndChildWindows) ? 1.0f : 0.0f;
        }
        break;
    case OpProgressBar:
        Prepare(nullptr, false);
        ImGui::ProgressBar(std::clamp(In(0), 0.0f, 1.0f), ImVec2(-FLT_MIN, 0), text && *text ? text : nullptr);
        break;
    case OpObjectField: {
        // A GameObject (or an object with the requested component) of the open scene; hierarchy rows can be dropped on it.
        std::string type = text ? text : "GameObject";
        ObjectId cur = (ObjectId)In(0);
        Scene& scene = Engine::Get().GetScene();
        auto matches = [&](GameObject& go) {
            if (type == "GameObject") return true;
            for (auto& c : go.Components()) {
                if (type == c->TypeName()) return true;
                if (auto* sc = dynamic_cast<ScriptComponent*>(c.get())) {
                    const std::string& st = sc->scriptType;
                    size_t dot = st.rfind('.');
                    if (st == type || (dot != std::string::npos && st.substr(dot + 1) == type)) return true;
                }
            }
            return false;
        };
        GameObject* curGo = cur ? scene.Find(cur) : nullptr;
        std::string preview = curGo ? curGo->name + " (" + type + ")" : "None (" + type + ")";
        std::string l = Prepare(label, true);
        ObjectId picked = cur;
        if (ImGui::BeginCombo(l.c_str(), preview.c_str())) {
            if (ImGui::Selectable("None", cur == 0)) picked = 0;
            for (GameObject* go : scene.Objects())
                if (go && matches(*go)) {
                    ImGui::PushID((int)go->id);
                    if (ImGui::Selectable(go->name.c_str(), go->id == cur)) picked = go->id;
                    ImGui::PopID();
                }
            ImGui::EndCombo();
        }
        if (ImGui::BeginDragDropTarget()) {
            if (const ImGuiPayload* pl = ImGui::AcceptDragDropPayload("PRISM_GO")) {
                ObjectId id = *(const ObjectId*)pl->Data;
                if (GameObject* go = scene.Find(id); go && matches(*go)) picked = id;
            }
            ImGui::EndDragDropTarget();
        }
        result = picked != cur ? 1 : 0;
        if (out) out[0] = (float)picked;
        break;
    }
    default: break;
    }
    ImGui::PopID();
    return result;
}

void BeginGuiPass() {
    g_gui.active = true;
    g_gui.widget = 0;
    g_gui.layouts.clear();
    g_gui.scrolls = g_gui.disabled = 0;
    g_gui.indent = 0;
    g_gui.nextWidth = -2;
}

// Closes whatever a script left open (exceptions in OnGUI, unbalanced Begin/End calls).
void EndGuiPass() {
    while (!g_gui.layouts.empty()) { g_gui.layouts.pop_back(); ImGui::EndGroup(); }
    while (g_gui.scrolls > 0) { --g_gui.scrolls; ImGui::EndChild(); }
    while (g_gui.disabled > 0) { --g_gui.disabled; ImGui::EndDisabled(); }
    if (g_gui.indent > 0) ImGui::Unindent(g_gui.indent);
    else if (g_gui.indent < 0) ImGui::Indent(-g_gui.indent);
    g_gui.indent = 0;
    g_gui.active = false;
}

// "%#&_" shortcut spec -> modifiers + ImGui key.
struct Shortcut { bool ctrl = false, shift = false, alt = false; ImGuiKey key = ImGuiKey_None; std::string display; };

Shortcut ParseShortcut(const std::string& spec) {
    Shortcut s;
    size_t i = 0;
    for (; i < spec.size(); ++i) {
        char c = spec[i];
        if (c == '%' || c == '^') s.ctrl = true;
        else if (c == '#') s.shift = true;
        else if (c == '&') s.alt = true;
        else if (c == '_') {}
        else break;
    }
    std::string k = spec.substr(i);
    for (auto& ch : k) ch = (char)toupper((unsigned char)ch);
    if (k.size() == 1 && k[0] >= 'A' && k[0] <= 'Z') s.key = (ImGuiKey)(ImGuiKey_A + (k[0] - 'A'));
    else if (k.size() == 1 && k[0] >= '0' && k[0] <= '9') s.key = (ImGuiKey)(ImGuiKey_0 + (k[0] - '0'));
    else if (k.size() >= 2 && k[0] == 'F' && std::isdigit((unsigned char)k[1])) {
        int n = std::atoi(k.c_str() + 1);
        if (n >= 1 && n <= 12) s.key = (ImGuiKey)(ImGuiKey_F1 + (n - 1));
    } else {
        static const std::pair<const char*, ImGuiKey> named[] = {
            {"LEFT", ImGuiKey_LeftArrow}, {"RIGHT", ImGuiKey_RightArrow}, {"UP", ImGuiKey_UpArrow}, {"DOWN", ImGuiKey_DownArrow},
            {"HOME", ImGuiKey_Home}, {"END", ImGuiKey_End}, {"PGUP", ImGuiKey_PageUp}, {"PGDN", ImGuiKey_PageDown},
            {"INS", ImGuiKey_Insert}, {"DEL", ImGuiKey_Delete}, {"TAB", ImGuiKey_Tab}, {"SPACE", ImGuiKey_Space},
            {"BACKSPACE", ImGuiKey_Backspace}};
        for (auto& [name, key] : named) if (k == name) s.key = key;
    }
    if (s.key == ImGuiKey_None) return s;
    if (s.ctrl) s.display += "Ctrl+";
    if (s.shift) s.display += "Shift+";
    if (s.alt) s.display += "Alt+";
    s.display += ImGui::GetKeyName(s.key);
    return s;
}

}  // namespace

// ------------------------------------------------------------------ hooks & services
void EditorApp::InstallEditorHooks() {
    EditorHooks hooks;
    hooks.gui = GuiCall;
    hooks.service = [this](const std::string& s, const std::string& a1, const std::string& a2, float f, float& r, std::string& out) {
        return EditorService(s, a1, a2, f, r, out);
    };
    SetEditorHooks(std::move(hooks));
}

int EditorApp::EditorService(const std::string& s, const std::string& a1, const std::string& a2, float f, float& r, std::string& out) {
    Engine& e = Engine::Get();
    auto& db = AssetDatabase::Get();
    bool editing = e.State() == PlayState::Edit;

    if (s == "editor.selection.active") { out = selected_ ? std::to_string(selected_) : ""; return 1; }
    if (s == "editor.selection.all") {
        for (GameObject* go : SelectedObjects()) out += (out.empty() ? "" : ",") + std::to_string(go->id);
        return 1;
    }
    if (s == "editor.selection.set") {
        std::vector<ObjectId> ids;
        size_t p = 0;
        while (p < a1.size()) {
            size_t q = a1.find(',', p);
            std::string tok = a1.substr(p, q == std::string::npos ? std::string::npos : q - p);
            if (!tok.empty()) {
                ObjectId id = (ObjectId)std::strtoul(tok.c_str(), nullptr, 10);
                if (id && e.GetScene().Find(id)) ids.push_back(id);
            }
            if (q == std::string::npos) break;
            p = q + 1;
        }
        Select(ids.empty() ? 0 : ids[0]);
        for (size_t i = 1; i < ids.size(); ++i) extraSelection_.push_back(ids[i]);
        return 1;
    }
    if (s == "editor.selection.asset") { out = selectedAsset_; return 1; }

    if (s == "editor.undo.record") {
        changeLabel_ = a1.empty() ? "Script Change" : a1;
        if (editing) e.MarkSceneDirty();
        changedThisFrame_ = true;
        return 1;
    }
    if (s == "editor.undo.name") { if (!a1.empty()) changeLabel_ = a1; return 1; }
    if (s == "editor.undo.undo") { DoUndo(); return 1; }
    if (s == "editor.undo.redo") { DoRedo(); return 1; }
    if (s == "editor.setDirty") { if (editing) e.MarkSceneDirty(); changedThisFrame_ = true; return 1; }

    if (s == "editor.play.enter") { pendingPlay_ = 1; return 1; }   // applied between frames, never inside a script callback
    if (s == "editor.play.exit") { pendingPlay_ = -1; return 1; }
    if (s == "editor.play.isPaused") { r = e.State() == PlayState::Paused ? 1.0f : 0.0f; return 1; }
    if (s == "editor.play.pause") { if (!editing) e.SetPaused(f != 0); return 1; }
    if (s == "editor.play.step") { if (e.State() == PlayState::Paused) e.RequestStep(); return 1; }
    if (s == "editor.time") {
        r = (float)std::chrono::duration<double>(std::chrono::steady_clock::now() - startTime_).count();
        return 1;
    }
    if (s == "editor.applicationPath") {
        wchar_t exe[MAX_PATH];
        GetModuleFileNameW(nullptr, exe, MAX_PATH);
        out = Narrow(exe);
        return 1;
    }
    if (s == "editor.exit") {
        exitCode_ = (int)f;
        exitRequested_ = true;
        if (!batch_) window_.RequestClose();
        return 1;
    }
    if (s == "editor.status") { SetStatus(a1); return 1; }
    if (s == "editor.progress") {
        progress_ = f;
        progressText_ = f < 0 ? std::string() : a1;
        return 1;
    }
    if (s == "editor.dialog") {
        // payload: message \x1f ok \x1f cancel \x1f alt
        std::vector<std::string> parts;
        size_t p = 0;
        while (true) {
            size_t q = a2.find('\x1f', p);
            parts.push_back(a2.substr(p, q == std::string::npos ? std::string::npos : q - p));
            if (q == std::string::npos) break;
            p = q + 1;
        }
        parts.resize(4);
        bool hasCancel = !parts[2].empty(), hasAlt = !parts[3].empty();
        if (batch_ || automation_ || ephemeral_ || !window_.Handle()) {
            Log::Info("Dialog '{}': {} -> {}", a1, parts[0], parts[1]);
            r = 0;
            return 1;
        }
        std::string msg = parts[0] + "\n\n[" + parts[1] + "]" + (hasCancel ? " = Yes" : "");
        if (hasCancel || hasAlt) {
            msg = parts[0] + "\n\nYes = " + parts[1];
            if (hasAlt) msg += ", No = " + parts[3];
            if (hasCancel) msg += ", Cancel = " + parts[2];
        }
        UINT type = hasAlt ? MB_YESNOCANCEL : hasCancel ? MB_OKCANCEL : MB_OK;
        int res = MessageBoxW(window_.Handle(), Widen(msg).c_str(), Widen(a1).c_str(), type | MB_ICONINFORMATION);
        r = res == IDYES || res == IDOK ? 0.0f : res == IDNO ? 2.0f : 1.0f;
        return 1;
    }
    if (s == "editor.reveal") { RevealInExplorer(db.AbsolutePath(a1)); return 1; }
    if (s == "editor.open") { OpenWithShell(fs::path(Widen(a1)).is_absolute() ? fs::path(Widen(a1)) : db.AbsolutePath(a1)); return 1; }
    if (s == "editor.pickFolder") {
        if (batch_ || automation_) return 1;
        if (auto pth = PickFolder(window_.Handle(), Widen(a1.empty() ? std::string("Select folder") : a1).c_str())) out = Narrow(pth->wstring());
        return 1;
    }

    if (s == "editor.assets.refresh") { db.Refresh(); return 1; }
    if (s == "editor.assets.save") { return 1; }
    if (s == "editor.assets.guidOf") {
        if (const AssetRecord* rec = db.FindByPath(a1)) out = rec->guid.ToString();
        return 1;
    }
    if (s == "editor.assets.pathOf") {
        if (const AssetRecord* rec = db.FindByGuid(Guid::Parse(a1))) out = rec->path;
        return 1;
    }
    if (s == "editor.assets.isFolder") {
        std::error_code ec;
        r = !a1.empty() && (a1 == "Assets" || a1.rfind("Assets/", 0) == 0) && fs::is_directory(db.AbsolutePath(a1), ec) ? 1.0f : 0.0f;
        return 1;
    }
    if (s == "editor.assets.createFolder") {
        std::string p = db.UniquePath(a1.empty() ? "Assets" : a1, a2.empty() ? "New Folder" : a2, "");
        std::error_code ec;
        if (!fs::create_directories(db.AbsolutePath(p), ec)) return 1;
        db.Refresh();
        if (const AssetRecord* rec = db.FindByPath(p)) out = rec->guid.ToString();
        return 1;
    }
    if (s == "editor.assets.all") {
        for (auto& rec : db.All()) if (!rec.isFolder) out += rec.path + "\n";
        return 1;
    }
    if (s == "editor.assets.find") {
        // "t:Type name words"; folders separated by '\n'.
        std::vector<std::string> words, types, folders = SplitLines(a2.c_str());
        std::string tok;
        auto lower = [](std::string x) { for (auto& c : x) c = (char)tolower((unsigned char)c); return x; };
        for (size_t i = 0; i <= a1.size(); ++i) {
            if (i == a1.size() || a1[i] == ' ') {
                if (!tok.empty()) {
                    if (tok.rfind("t:", 0) == 0) types.push_back(lower(tok.substr(2)));
                    else words.push_back(lower(tok));
                }
                tok.clear();
            } else tok += a1[i];
        }
        for (auto& rec : db.All()) {
            if (rec.isFolder && types.empty()) continue;
            if (!folders.empty()) {
                bool in = false;
                for (auto& fo : folders) if (!fo.empty() && rec.path.rfind(fo + "/", 0) == 0) in = true;
                if (!in) continue;
            }
            if (!types.empty()) {
                std::string tn = lower(AssetTypeName(rec.type));
                bool ok = false;
                for (auto& t : types) if (t == tn || (t == "script" && tn == "monoscript") || (t == "texture2d" && tn == "texture")) ok = true;
                if (!ok) continue;
            }
            std::string name = lower(Narrow(fs::path(Widen(rec.path)).stem().wstring()));
            bool ok = true;
            for (auto& w : words) if (name.find(w) == std::string::npos) ok = false;
            if (ok) out += rec.guid.ToString() + "\n";
        }
        return 1;
    }
    return 0;
}

// ------------------------------------------------------------------ menus
void EditorApp::RefreshScriptMenus() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == scriptMenusGen_) return;
    scriptMenusGen_ = gen;
    scriptMenus_.clear();
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "editorMenus"}})) : Json();
    if (!list.is_array()) return;
    for (auto& m : list) {
        ScriptMenuItem item;
        item.path = m.value("path", std::string());
        item.priority = m.value("priority", 1000);
        item.validate = m.value("validate", false);
        Shortcut sc = ParseShortcut(m.value("shortcut", std::string()));
        item.key = (int)sc.key;
        item.ctrl = sc.ctrl;
        item.shift = sc.shift;
        item.alt = sc.alt;
        item.shortcut = sc.display;
        if (!item.path.empty()) scriptMenus_.push_back(std::move(item));
    }
}

bool EditorApp::InvokeScriptMenu(const std::string& path, uint32_t contextComp) {
    Engine& e = Engine::Get();
    Json cmd = Json::object({{"cmd", "menuInvoke"}, {"path", path}});
    if (contextComp) cmd["context"] = contextComp;
    Json r = e.Scripts().Call(cmd);
    return r.is_object() && r.value("ok", false);
}

bool EditorApp::DrawScriptMenuItems(const std::string& prefix, uint32_t contextComp, bool separatorFirst) {
    RefreshScriptMenus();
    Engine& e = Engine::Get();
    bool any = false;
    int lastPriority = INT32_MIN;
    std::vector<std::string> submenus;
    for (auto& item : scriptMenus_) {
        if (item.path.size() <= prefix.size() || item.path.compare(0, prefix.size(), prefix) != 0) continue;
        std::string rest = item.path.substr(prefix.size());
        size_t slash = rest.find('/');
        std::string sub = slash == std::string::npos ? std::string() : rest.substr(0, slash);
        if (!sub.empty() && std::find(submenus.begin(), submenus.end(), sub) != submenus.end()) continue;
        if (!any && separatorFirst) ImGui::Separator();
        else if (any && item.priority - lastPriority > 10) ImGui::Separator();   // priority gap = group separator
        any = true;
        lastPriority = item.priority;
        if (!sub.empty()) {
            submenus.push_back(sub);
            if (ImGui::BeginMenu(sub.c_str())) {
                DrawScriptMenuItems(prefix + sub + "/", contextComp, false);
                ImGui::EndMenu();
            }
            continue;
        }
        bool enabled = true;
        if (item.validate) {
            Json cmd = Json::object({{"cmd", "menuValidate"}, {"path", item.path}});
            if (contextComp) cmd["context"] = contextComp;
            Json r = e.Scripts().Call(cmd);
            enabled = r.is_object() && r.value("ok", false);
        }
        if (ImGui::MenuItem(rest.c_str(), item.shortcut.empty() ? nullptr : item.shortcut.c_str(), false, enabled))
            pendingMenu_.push_back({item.path, contextComp});   // run after the menu closes (scripts may open windows)
    }
    return any;
}

void EditorApp::DrawScriptTopMenus() {
    RefreshScriptMenus();
    static const char* builtin[] = {"File", "Edit", "Assets", "GameObject", "Window", "Help", "CONTEXT"};
    std::vector<std::string> tops;
    for (auto& item : scriptMenus_) {
        size_t slash = item.path.find('/');
        if (slash == std::string::npos) continue;
        std::string top = item.path.substr(0, slash);
        bool isBuiltin = false;
        for (const char* b : builtin) if (top == b) isBuiltin = true;
        if (!isBuiltin && std::find(tops.begin(), tops.end(), top) == tops.end()) tops.push_back(top);
    }
    for (auto& top : tops)
        if (ImGui::BeginMenu(top.c_str())) {
            DrawScriptMenuItems(top + "/", 0, false);
            ImGui::EndMenu();
        }
}

void EditorApp::HandleScriptShortcuts() {
    RefreshScriptMenus();
    ImGuiIO& io = ImGui::GetIO();
    if (io.WantTextInput) return;
    for (auto& item : scriptMenus_) {
        if (item.key == 0 || item.path.rfind("CONTEXT/", 0) == 0) continue;
        if (item.ctrl != io.KeyCtrl || item.shift != io.KeyShift || item.alt != io.KeyAlt) continue;
        if (ImGui::IsKeyPressed((ImGuiKey)item.key, false)) pendingMenu_.push_back({item.path, 0});
    }
}

void EditorApp::RunPendingScriptMenus() {
    auto work = std::move(pendingMenu_);
    pendingMenu_.clear();
    for (auto& [path, ctx] : work) {
        if (!InvokeScriptMenu(path, ctx)) continue;
        if (Engine::Get().State() == PlayState::Edit) { changedThisFrame_ = true; if (changeLabel_.empty()) changeLabel_ = path; }
    }
}

// ------------------------------------------------------------------ windows
void EditorApp::UpdateScriptWindows() {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return;
    RunPendingScriptMenus();
    if (pendingPlay_ > 0 && e.State() == PlayState::Edit) EnterPlay();
    else if (pendingPlay_ < 0 && e.State() != PlayState::Edit) ExitPlay();
    pendingPlay_ = 0;

    // Change notifications for Selection.selectionChanged, OnHierarchyChange and OnProjectChange.
    size_t selHash = std::hash<std::string>()(selectedAsset_) ^ (size_t)selected_ * 31;
    for (ObjectId id : extraSelection_) selHash = selHash * 131 + id;
    size_t objects = e.GetScene().Objects().size();
    size_t assets = AssetDatabase::Get().All().size();
    Json tick = Json::object({{"cmd", "editorTick"}});
    if (selHash != lastSelectionHash_) tick["selectionChanged"] = true;
    if (objects != lastObjectCount_ || hierarchyDirty_) tick["hierarchyChanged"] = true;
    if (assets != lastAssetCount_) tick["projectChanged"] = true;
    lastSelectionHash_ = selHash;
    lastObjectCount_ = objects;
    lastAssetCount_ = assets;
    hierarchyDirty_ = false;
    Json reply = e.Scripts().Call(tick);
    scriptWindows_.clear();
    if (reply.is_object() && reply.contains("windows"))
        for (auto& w : reply["windows"]) {
            ScriptWindow sw;
            sw.id = w.value("id", 0);
            sw.title = w.value("title", std::string("Window"));
            sw.type = w.value("type", std::string());
            sw.index = w.value("index", 0);
            sw.minW = w.value("minW", 100.0f);
            sw.minH = w.value("minH", 100.0f);
            sw.focus = w.value("focus", false);
            if (w.contains("rect") && w["rect"].is_array() && w["rect"].size() == 4) {
                sw.hasRect = true;
                for (int i = 0; i < 4; ++i) sw.rect[i] = w["rect"][(size_t)i].get<float>();
            }
            scriptWindows_.push_back(sw);
        }
    if (!imguiReady_) return;

    for (auto& w : scriptWindows_) {
        std::string name = w.title + "###ew_" + w.type + "_" + std::to_string(w.index);
        ImGuiViewport* vp = ImGui::GetMainViewport();
        ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + vp->WorkSize.y * 0.45f), ImGuiCond_FirstUseEver, ImVec2(0.5f, 0.5f));
        ImGui::SetNextWindowSize(ImVec2(std::max(w.minW, 440.0f), std::max(w.minH, 480.0f)), ImGuiCond_FirstUseEver);
        ImGui::SetNextWindowSizeConstraints(ImVec2(w.minW, w.minH), ImVec2(FLT_MAX, FLT_MAX));
        if (w.hasRect) {
            ImGui::SetNextWindowPos(ImVec2(w.rect[0], w.rect[1]), ImGuiCond_Always);
            ImGui::SetNextWindowSize(ImVec2(w.rect[2], w.rect[3]), ImGuiCond_Always);
        }
        if (w.focus) ImGui::SetNextWindowFocus();
        bool open = true;
        if (ImGui::Begin(name.c_str(), &open)) {
            ImVec2 pos = ImGui::GetWindowPos(), size = ImGui::GetWindowSize();
            Json cmd = Json::object({{"cmd", "windowGUI"}, {"id", w.id},
                                     {"rect", Json::array({pos.x, pos.y, size.x, size.y})},
                                     {"focused", ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows)}});
            BeginGuiPass();
            e.Scripts().Call(cmd);
            EndGuiPass();
        }
        ImGui::End();
        if (!open) e.Scripts().Call(Json::object({{"cmd", "windowClose"}, {"id", w.id}}));
    }

    if (progress_ >= 0) {   // EditorUtility.DisplayProgressBar
        ImGuiViewport* vp = ImGui::GetMainViewport();
        ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + vp->WorkSize.y * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
        ImGui::SetNextWindowSize(ImVec2(420, 0));
        ImGui::Begin("##scriptprogress", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoDocking);
        ImGui::TextUnformatted(progressText_.c_str());
        ImGui::ProgressBar(progress_, ImVec2(-FLT_MIN, 0));
        ImGui::End();
    }
}

void EditorApp::DrawScriptWindowMenu() {
    if (scriptWindows_.empty()) return;
    ImGui::Separator();
    for (auto& w : scriptWindows_) {
        std::string label = w.title + "##ewm" + std::to_string(w.id);
        if (ImGui::MenuItem(label.c_str())) {
            std::string name = w.title + "###ew_" + w.type + "_" + std::to_string(w.index);
            ImGui::SetWindowFocus(name.c_str());
        }
    }
}

void EditorApp::SaveScriptWindows() {
    Engine& e = Engine::Get();
    if (!hasProject_ || ephemeral_ || !e.Scripts().Ready()) return;
    Json r = e.Scripts().Call(Json::object({{"cmd", "windowState"}}));
    if (!r.is_object() || !r.contains("windows")) return;
    WriteTextFile(projectRoot_ / "Library" / "EditorWindows.json", r["windows"].dump(2));
}

void EditorApp::RestoreScriptWindows() {
    Engine& e = Engine::Get();
    if (ephemeral_ || !e.Scripts().Ready()) return;
    std::string text;
    if (!ReadTextFile(projectRoot_ / "Library" / "EditorWindows.json", text)) return;
    Json w = Json::parse(text, nullptr, false);
    if (w.is_array() && !w.empty()) e.Scripts().Call(Json::object({{"cmd", "windowRestore"}, {"windows", w}}));
}

// ------------------------------------------------------------------ custom inspectors
bool EditorApp::HasManagedInspector(const std::string& scriptType) {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen != managedInspectorGen_) { managedInspector_.clear(); managedInspectorGen_ = gen; }
    auto it = managedInspector_.find(scriptType);
    if (it != managedInspector_.end()) return it->second;
    Json r = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "inspectorInfo"}, {"type", scriptType}})) : Json();
    bool custom = r.is_object() && r.value("custom", false);
    managedInspector_[scriptType] = custom;
    return custom;
}

// [CustomEditor] / property drawers: the selected objects carrying the same script are edited together.
void EditorApp::DrawManagedInspector(ScriptComponent& sc) {
    Engine& e = Engine::Get();
    auto target = [](ScriptComponent& s) {
        return Json::object({{"comp", s.id}, {"go", s.gameObject ? s.gameObject->id : 0}, {"fields", s.fields}});
    };
    Json targets = Json::array({target(sc)});
    if (sc.gameObject && IsSelected(sc.gameObject->id))
        for (GameObject* go : SelectedObjects()) {
            if (go == sc.gameObject) continue;
            for (auto& c : go->Components())
                if (auto* other = dynamic_cast<ScriptComponent*>(c.get()); other && other->scriptType == sc.scriptType) {
                    targets.push_back(target(*other));
                    break;
                }
        }
    Json cmd = Json::object({{"cmd", "inspectorGUI"}, {"type", sc.scriptType}, {"targets", targets}});
    BeginGuiPass();
    Json r = e.Scripts().Call(cmd);
    if (r.is_object() && r.contains("multi") && !r.value("multi", true)) {   // editor without [CanEditMultipleObjects]
        ImGui::TextDisabled("Multi-object editing is not supported by this inspector.");
        cmd["targets"] = Json::array({target(sc)});
        r = e.Scripts().Call(cmd);
    }
    EndGuiPass();
    if (!r.is_object() || !r.contains("changes")) return;
    for (auto& ch : r["changes"]) {
        ObjectId compId = ch.value("comp", 0u);
        ScriptComponent* dst = nullptr;
        for (GameObject* go : e.GetScene().Objects())
            for (auto& c : go->Components())
                if (c->id == compId) dst = dynamic_cast<ScriptComponent*>(c.get());
        if (!dst) continue;
        for (auto& [name, value] : ch["fields"].items()) {
            dst->fields[name] = value;
            if (dst->managedHandle) e.Scripts().ApplyLiveField(*dst, name, value);
        }
        MarkChanged("Edit Script Field");
    }
}

// prism_editor --project <dir> --execute-method Namespace.Class.Method
// Exit code: the value passed to EditorApplication.Exit, else 0 (1 when the method is missing or throws).
int EditorApp::RunExecuteMethodBatch(const fs::path& project) {
    batch_ = true;
    if (project.empty() || !OpenProject(project)) {
        Log::Error("--execute-method requires --project <dir> pointing to a valid project");
        return 2;
    }
    Engine& e = Engine::Get();
    int code = 0;
    if (!e.ScriptsOk()) {
        Log::Error("Scripts have compile errors:\n{}", e.ScriptDiagnostics());
        code = 3;
    } else {
        Json r = e.Scripts().Call(Json::object({{"cmd", "executeMethod"}, {"method", executeMethod_}}));
        if (!r.is_object() || !r.value("ok", false)) {
            Log::Error("--execute-method {} failed: {}", executeMethod_, r.is_object() ? r.value("error", std::string("?")) : std::string("no reply"));
            code = 1;
        } else {
            // EditorApplication.delayCall / update work queued by the method.
            for (int i = 0; i < 3 && !exitRequested_; ++i) e.Scripts().Call(Json::object({{"cmd", "editorTick"}}));
            Log::Info("--execute-method {} finished", executeMethod_);
        }
        if (exitCode_ >= 0) code = exitCode_;
    }
    if (e.SceneDirty() && code == 0) Log::Info("The open scene has unsaved changes made by the method (not saved)");
    e.Shutdown();
    return code;
}

}  // namespace prism::editor
