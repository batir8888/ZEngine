// C# editor extensions (FR-EXT-01/05, FR-UI-06): [MenuItem] entries in the main and context menus with shortcuts and
// validation, EditorWindow instances drawn as dockable ImGui windows, the immediate-mode GUI backend used by
// GUILayout/EditorGUILayout, editor services ("editor.*" engine calls) and --execute-method.
#include <windows.h>
#include <shellapi.h>

#include <cfloat>
#include <cstdio>
#include <cstring>

#include "EditorApp.h"
#include "CanvasUITK.h"
#include "DockUITK.h"
#include "MenuAdapter.h"
#include "UIToolkitHost.h"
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

// ------------------------------------------------------------------ GUI backend on UI Toolkit
// The same ops can build UI Toolkit elements instead of ImGui widgets. A pass walks the containers in call order and
// reuses the element at the same position when its op and key (label, choices) match; the rest of a container is
// rebuilt. Edits made by the user are kept on the element (userJson "changed") and reported to the script by the
// next pass: the op returns 1 with the element's value, as an IMGUI control does on the frame of the edit.
struct TkFrame { uitk::VisualElement* parent; int next; bool horizontal; };
struct TkGui {
    uitk::VisualElement* root = nullptr;
    std::vector<TkFrame> stack;
    int disabled = 0;
    float indent = 0, nextWidth = -2;
    bool focused = false, hovered = false;
};
TkGui* g_tk = nullptr;                      // set: ops build toolkit elements
uitk::VisualElement* g_tkInto = nullptr;    // set: the next GUI passes build into this container

const char* kScriptGuiUss = R"USS(
.sg-root { padding: 2px 2px 6px 2px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; }
.sg-row > .unity-button { flex-shrink: 0; }
.sg-col { flex-shrink: 0; }
.sg-label { white-space: normal; padding: 1px 3px; flex-shrink: 0; }
.sg-row > .sg-label { white-space: nowrap; }
.sg-bold { -unity-font-style: bold; padding: 6px 3px 2px 3px; border-bottom-width: 1px; border-color: #3A3A40; margin-bottom: 2px; }
.sg-separator { height: 1px; background-color: #3A3A40; margin: 4px 0; flex-shrink: 0; }
.sg-info { flex-direction: row; align-items: center; min-height: 20px; margin: 1px 3px; flex-shrink: 0; }
.sg-info__label { width: 42%; min-width: 90px; max-width: 280px; color: #B8B8C0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-info__value { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-toolbar { flex-direction: row; flex-shrink: 0; margin: 2px 3px; }
.sg-toolbar > .unity-button { flex-grow: 1; margin: 0 1px; border-radius: 0; }
.sg-toolbar > .sg-toolbar__on { background-color: var(--button-pressed); }
.sg-foldout { flex-shrink: 0; }
.sg-scroll { flex-shrink: 1; }
.unity-base-field.sg-nolabel > .unity-base-field__label { display: none; }
)USS";

std::shared_ptr<uitk::StyleSheet> ScriptGuiSheet() {
    static std::shared_ptr<uitk::StyleSheet> s = uitk::StyleSheet::Parse(kScriptGuiUss, "builtin:script-gui.uss");
    return s;
}

void TkBegin(TkGui& t, uitk::VisualElement* root) {
    t.root = root;
    t.stack.clear();
    t.stack.push_back({root->ContentContainer(), 0, false});
    t.disabled = 0;
    t.indent = 0;
    t.nextWidth = -2;
    if (!root->HasClass("sg-root")) {
        root->AddClass("sg-root");
        root->AddClass("ed-window");
        root->AddStyleSheet(FormSheet());
        root->AddStyleSheet(ScriptGuiSheet());
    }
}

// Removes the children of a container that this pass did not reach.
void TkTrim(const TkFrame& f) {
    while (f.parent->ChildCount() > f.next) f.parent->ChildAt(f.parent->ChildCount() - 1)->RemoveFromHierarchy();
}

void TkEnd(TkGui& t) {
    while (!t.stack.empty()) { TkTrim(t.stack.back()); t.stack.pop_back(); }
}

// The element at the current position of the open container: reused when op and key match, else created by `make`.
template <class T>
T* TkTake(int op, const std::string& key, const std::function<std::unique_ptr<T>()>& make) {
    TkGui& t = *g_tk;
    TkFrame& f = t.stack.back();
    uitk::VisualElement* e = nullptr;
    if (f.next < f.parent->ChildCount()) {
        uitk::VisualElement* c = f.parent->ChildAt(f.next);
        if (c->userJson.is_object() && c->userJson.value("op", -1) == op && c->userJson.value("key", std::string()) == key) e = c;
        else while (f.parent->ChildCount() > f.next) f.parent->ChildAt(f.parent->ChildCount() - 1)->RemoveFromHierarchy();
    }
    if (!e) {
        std::unique_ptr<T> made = make();
        made->userJson = Json::object({{"op", op}, {"key", key}});
        if (t.nextWidth >= 0) {
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", t.nextWidth);
            made->SetStyle("width", b);
            made->SetStyle("flex-grow", "0");
        }
        if (t.indent != 0 && !f.horizontal) {
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", t.indent);
            made->SetStyle("margin-left", b);
        }
        e = f.parent->Add(std::move(made));
    }
    ++f.next;
    e->SetEnabled(t.disabled == 0);
    t.nextWidth = -2;
    return static_cast<T*>(e);
}

// A change the user made since the last pass (cleared when reported).
bool TkChanged(uitk::VisualElement* e) {
    if (!e->userJson.value("changed", false)) return false;
    e->userJson["changed"] = false;
    return true;
}

void TkWatch(uitk::VisualElement* e) {
    if (e->userJson.value("watched", false)) return;
    e->userJson["watched"] = true;
    e->RegisterCallback(uitk::EventType::Change, [e](uitk::Event& ev) { if (ev.target == e) e->userJson["changed"] = true; });
}

template <class T, class... A>
std::function<std::unique_ptr<T>()> Make(A... a) {
    return [=] { return std::make_unique<T>(a...); };
}

void TkLabelled(uitk::BaseField* f, const std::string& label) {
    if (label.empty()) f->AddClass("sg-nolabel");
    else f->SetLabel(label);
}

int TkCall(int op, const std::string& label, bool labelRight, const char* text, const float* in, int count, float* out) {
    using namespace uitk;
    TkGui& t = *g_tk;
    auto In = [&](int i, float d = 0) { return in && i < count ? in[i] : d; };
    int result = 0;
    switch (op) {
    case OpLabel: {
        auto* l = TkTake<Label>(op, "", Make<Label>());
        l->AddClass("sg-label");
        if (l->Text() != label) l->SetText(label);
        break;
    }
    case OpBoldLabel: {
        auto* l = TkTake<Label>(op, "", Make<Label>());
        l->AddClass("sg-bold");
        if (l->Text() != label) l->SetText(label);
        break;
    }
    case OpLabelField: {
        auto* row = TkTake<VisualElement>(op, label, [label] {
            auto r = std::make_unique<VisualElement>();
            r->AddClass("sg-info");
            r->AddNew<Label>(label)->AddClass("sg-info__label");
            r->AddNew<Label>()->AddClass("sg-info__value");
            return r;
        });
        auto* v = static_cast<Label*>(row->ChildAt(1));
        std::string s = text ? text : "";
        if (v->Text() != s) v->SetText(s);
        break;
    }
    case OpButton: {
        auto* b = TkTake<Button>(op, label, [label] {
            auto btn = std::make_unique<Button>(label);
            Button* raw = btn.get();
            btn->clicked = [raw] { raw->userJson["changed"] = true; };
            return btn;
        });
        result = TkChanged(b) ? 1 : 0;
        break;
    }
    case OpToggle: {
        auto* tg = TkTake<Toggle>(op, label + (labelRight ? "\x02" : ""), [label, labelRight] {
            auto x = std::make_unique<Toggle>();
            if (labelRight) { x->AddClass("unity-toggle--no-label"); x->SetText(label); }
            else TkLabelled(x.get(), label);
            return x;
        });
        TkWatch(tg);
        if (TkChanged(tg)) result = 1;
        else if (!UITKForm::Editing(tg) && tg->Value() != (In(0) != 0)) tg->SetValue(In(0) != 0, false);
        if (out) out[0] = tg->Value() ? 1.0f : 0.0f;
        break;
    }
    case OpFloatField:
    case OpIntField: {
        bool integer = op == OpIntField;
        auto* f = TkTake<NumericField>(op, label, [label, integer] {
            auto x = std::make_unique<NumericField>(integer);
            TkLabelled(x.get(), label);
            return x;
        });
        TkWatch(f);
        if (TkChanged(f)) result = 1;
        else if (!UITKForm::Editing(f) && f->Value() != (double)In(0)) f->SetValue(In(0), false);
        if (out) out[0] = (float)f->Value();
        break;
    }
    case OpSlider:
    case OpIntSlider: {
        bool integer = op == OpIntSlider;
        auto* s = TkTake<Slider>(op, label, [label, integer] {
            auto x = std::make_unique<Slider>(integer);
            TkLabelled(x.get(), label);
            x->ShowInputField(true);
            return x;
        });
        s->lowValue = In(1);
        s->highValue = In(2, 1);
        TkWatch(s);
        if (TkChanged(s)) result = 1;
        else if (!UITKForm::Editing(s) && s->Value() != In(0)) s->SetValue(In(0), false);
        if (out) out[0] = s->Value();
        break;
    }
    case OpTextField:
    case OpTextArea: {
        bool area = op == OpTextArea;
        int lines = area ? std::max(2, (int)In(0, 4)) : 0;
        auto* f = TkTake<TextField>(op, label, [label, area, lines] {
            auto x = std::make_unique<TextField>();
            TkLabelled(x.get(), label);
            if (area) {
                x->input->multiline = true;
                char b[32];
                std::snprintf(b, sizeof(b), "%dpx", lines * 16 + 6);
                x->input->SetStyle("height", b);
            }
            return x;
        });
        TkWatch(f);
        std::string cur = text ? text : "";
        if (TkChanged(f)) {
            result = 1;
            g_gui.lastText = f->Value();
        } else if (!UITKForm::Editing(f) && f->Value() != cur) {
            f->SetValue(cur, false);
        }
        break;
    }
    case OpVector: {
        int n = std::clamp(count, 2, 4);
        auto* f = TkTake<VectorField>(op, label + std::to_string(n), [label, n] {
            auto x = std::make_unique<VectorField>(n);
            TkLabelled(x.get(), label);
            return x;
        });
        TkWatch(f);
        if (TkChanged(f)) {
            result = 1;
        } else if (!UITKForm::Editing(f)) {
            Json a = Json::array();
            for (int i = 0; i < n; ++i) a.push_back(In(i));
            if (a != f->GetValueJson()) f->SetValueJson(a, false);
        }
        Json a = f->GetValueJson();
        if (out) for (int i = 0; i < n && i < (int)a.size(); ++i) out[i] = a[(size_t)i].get<float>();
        break;
    }
    case OpColor: {
        auto* f = TkTake<ColorField>(op, label, [label] {
            auto x = std::make_unique<ColorField>();
            TkLabelled(x.get(), label);
            return x;
        });
        TkWatch(f);
        Color c{In(0, 1), In(1, 1), In(2, 1), In(3, 1)};
        if (TkChanged(f)) result = 1;
        else if (!UITKForm::Editing(f)) {
            Color v = f->Value();
            if (v.r != c.r || v.g != c.g || v.b != c.b || v.a != c.a) f->SetValue(c, false);
        }
        Color v = f->Value();
        if (out) { out[0] = v.r; out[1] = v.g; out[2] = v.b; out[3] = v.a; }
        break;
    }
    case OpFoldout: {
        auto* f = TkTake<Foldout>(op, label, [label] {
            auto x = std::make_unique<Foldout>(label);
            x->AddClass("sg-foldout");
            return x;
        });
        TkWatch(f);
        bool open = In(0) != 0;
        if (TkChanged(f)) open = f->Value();
        else if (f->Value() != open) f->SetValue(open, false);
        result = open ? 1 : 0;
        break;
    }
    case OpHelpBox: {
        auto* h = TkTake<HelpBox>(op, "", Make<HelpBox>());
        int type = std::clamp((int)In(0), 0, 3);
        if (h->type != (HelpBox::Type)type) h->SetType((HelpBox::Type)type);
        std::string s = text ? text : "";
        if (h->label->Text() != s) h->SetText(s);
        break;
    }
    case OpPopup: {
        std::vector<std::string> items = SplitLines(text);
        auto* d = TkTake<DropdownField>(op, label, [label] {
            auto x = std::make_unique<DropdownField>();
            TkLabelled(x.get(), label);
            return x;
        });
        if (d->choices != items) { d->choices = items; d->SetIndex(-1, false); }
        TkWatch(d);
        int sel = (int)In(0);
        if (TkChanged(d)) { result = d->Index() != sel ? 1 : 0; sel = d->Index(); }
        else if (!UITKForm::Editing(d) && d->Index() != sel) d->SetIndex(sel, false);
        if (out) out[0] = (float)sel;
        break;
    }
    case OpToolbar: {
        std::vector<std::string> items = SplitLines(text);
        std::string key;
        for (auto& s : items) key += s + "\n";
        auto* row = TkTake<VisualElement>(op, key, [items] {
            auto r = std::make_unique<VisualElement>();
            r->AddClass("sg-toolbar");
            VisualElement* raw = r.get();
            for (int i = 0; i < (int)items.size(); ++i)
                r->AddNew<Button>(items[(size_t)i], [raw, i] { raw->userJson["changed"] = true; raw->userJson["pick"] = i; });
            return r;
        });
        int sel = (int)In(0);
        if (TkChanged(row)) {
            int pick = row->userJson.value("pick", sel);
            if (pick != sel) { sel = pick; result = 1; }
        }
        for (int i = 0; i < row->ChildCount(); ++i) row->ChildAt(i)->EnableClass("sg-toolbar__on", i == sel);
        if (out) out[0] = (float)sel;
        break;
    }
    case OpSpace: {
        float px = In(0, 6);
        char key[32];
        std::snprintf(key, sizeof(key), "%g", px);
        bool h = t.stack.back().horizontal;
        TkTake<VisualElement>(op, key, [px, h] {
            auto s = std::make_unique<VisualElement>();
            char b[64];
            std::snprintf(b, sizeof(b), "%s: %gpx; flex-shrink: 0", h ? "width" : "height", px);
            s->SetInlineStyle(b);
            return s;
        });
        break;
    }
    case OpSeparator:
        TkTake<VisualElement>(op, "", [] { auto s = std::make_unique<VisualElement>(); s->AddClass("sg-separator"); return s; });
        break;
    case OpBeginHorizontal:
    case OpBeginVertical: {
        bool h = op == OpBeginHorizontal;
        auto* box = TkTake<VisualElement>(op, "", [h] {
            auto b = std::make_unique<VisualElement>();
            b->AddClass(h ? "sg-row" : "sg-col");
            return b;
        });
        t.stack.push_back({box->ContentContainer(), 0, h});
        break;
    }
    case OpEndHorizontal:
    case OpEndVertical:
        if (t.stack.size() > 1 && t.stack.back().horizontal == (op == OpEndHorizontal)) {
            TkTrim(t.stack.back());
            t.stack.pop_back();
        }
        break;
    case OpBeginScroll: {
        float h = In(2);
        char key[32];
        std::snprintf(key, sizeof(key), "%g", h);
        Vec2 start{In(0), In(1)};
        auto* sv = TkTake<ScrollView>(op, key, [h, start] {
            auto s = std::make_unique<ScrollView>(ScrollView::VerticalAndHorizontal);
            s->AddClass("sg-scroll");
            if (h > 0) {
                char b[32];
                std::snprintf(b, sizeof(b), "%gpx", h);
                s->SetStyle("height", b);
            } else {
                s->SetStyle("flex-grow", "1");
            }
            s->userData = nullptr;
            return s;
        });
        if (!sv->userJson.value("placed", false)) { sv->userJson["placed"] = true; sv->SetScrollOffset(start); }
        Vec2 o = sv->ScrollOffset();
        if (out) { out[0] = o.x; out[1] = o.y; }
        t.stack.push_back({sv->ContentContainer(), 0, false});
        return 1;
    }
    case OpEndScroll:
        if (t.stack.size() > 1) {
            TkTrim(t.stack.back());
            t.stack.pop_back();
        }
        break;
    case OpBeginDisabled: ++t.disabled; return 1;
    case OpEndDisabled: if (t.disabled > 0) --t.disabled; return 1;
    case OpIndent: t.indent = std::max(0.0f, t.indent + In(0) * 15.0f); break;
    case OpNextWidth: t.nextWidth = In(0) < 0 ? -2.0f : In(0); break;
    case OpWindowInfo:
        if (out && count >= 4) {
            Rect r = t.root->Layout();
            out[0] = r.w; out[1] = r.h;
            out[2] = t.focused ? 1.0f : 0.0f;
            out[3] = t.hovered ? 1.0f : 0.0f;
        }
        break;
    case OpProgressBar: {
        auto* p = TkTake<ProgressBar>(op, "", [] {
            auto x = std::make_unique<ProgressBar>();
            x->lowValue = 0;
            x->highValue = 1;
            return x;
        });
        p->SetValue(std::clamp(In(0), 0.0f, 1.0f));
        p->SetTitle(text ? text : "");
        break;
    }
    case OpObjectField: {
        // A GameObject (or an object with the requested component) of the open scene; hierarchy rows can be dropped on it.
        std::string type = text ? text : "GameObject";
        auto matches = [type](GameObject& go) {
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
        auto* of = TkTake<ObjectField>(op, label + "|" + type, [label, type, matches] {
            auto x = std::make_unique<ObjectField>();
            TkLabelled(x.get(), label);
            x->describe = [type](const Json& v) {
                GameObject* g = v.is_number() ? Engine::Get().GetScene().Find(v.get<ObjectId>()) : nullptr;
                return g ? g->name + " (" + type + ")" : std::string();
            };
            x->choices = [matches] {
                std::vector<std::pair<std::string, Json>> o;
                for (GameObject* g : Engine::Get().GetScene().Objects()) if (g && matches(*g)) o.push_back({g->name, g->id});
                return o;
            };
            x->acceptDrop = [matches](const Json& p) -> Json {
                if (p.value("type", "") != "gameObject") return Json();
                GameObject* g = Engine::Get().GetScene().Find(p.value("id", (ObjectId)0));
                return g && matches(*g) ? Json(g->id) : Json();
            };
            return x;
        });
        TkWatch(of);
        ObjectId cur = (ObjectId)In(0), picked = cur;
        Json v = of->GetValueJson();
        if (TkChanged(of)) picked = v.is_number() ? v.get<ObjectId>() : 0;
        else if ((v.is_number() ? v.get<ObjectId>() : 0) != cur) of->SetValueJson(cur ? Json(cur) : Json(), false);
        else of->Refresh();
        result = picked != cur ? 1 : 0;
        if (out) out[0] = (float)picked;
        break;
    }
    default: break;
    }
    return result;
}

// ------------------------------------------------------------------ Scene view handles (Handles.* in C#)
struct SceneCtx {
    bool active = false;
    Mat4 viewProj;
    Vec3 camPos, camFwd, camRight, camUp;
    bool ortho = false;
    ImVec2 min, size;
    UITKCanvas* dl = nullptr;   // the Scene view canvas (drawing and input)
    uitk::VisualElement* guiBox = nullptr;   // Handles.BeginGUI content (UI Toolkit, over the view)
    TkGui guiTk;
    TkGui* outerTk = nullptr;
    bool guiUsed = false;
    bool canInteract = false;   // mouse over the view, no camera drag or built-in gizmo
    int counter = 0;            // control ids, in call order
    // Interaction state (kept across frames).
    int hotId = 0, nextHot = 0;
    float nextHotDist = 1e9f;
    int activeId = 0;
    bool activeSeen = false;
    ImVec2 startMouse;
    Vec3 startPos;
    float startRadius = 0, lastAngle = 0, pxPerUnit = 1;
    ImVec2 dragScreenDir;
    bool guiOpen = false, guiHovered = false;
};
SceneCtx g_scene;

ImU32 ColorAt(const float* in, int i, float alphaMul = 1.0f) {
    auto c = [&](int k) { return (int)std::clamp(in[i + k] * 255.0f, 0.0f, 255.0f); };
    return IM_COL32(c(0), c(1), c(2), (int)std::clamp(in[i + 3] * alphaMul * 255.0f, 0.0f, 255.0f));
}
Vec3 V3(const float* in, int i) { return {in[i], in[i + 1], in[i + 2]}; }

float Depth(const Vec3& p) { return Dot(p - g_scene.camPos, g_scene.camFwd); }

bool ToScreen(const Vec3& p, ImVec2& s) {
    if (!g_scene.ortho && Depth(p) < 0.02f) return false;
    Vec3 n = g_scene.viewProj.Project(p);
    s = ImVec2(g_scene.min.x + (n.x * 0.5f + 0.5f) * g_scene.size.x, g_scene.min.y + (0.5f - n.y * 0.5f) * g_scene.size.y);
    return true;
}

// Pixels per world unit at `p` (screen-parallel).
float PxPerUnit(const Vec3& p) {
    ImVec2 a, b;
    if (!ToScreen(p, a) || !ToScreen(p + g_scene.camRight, b)) return 1.0f;
    float d = std::sqrt((b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y));
    return d > 1e-4f ? d : 1.0f;
}

float HandleSizeAt(const Vec3& p) { return 80.0f / PxPerUnit(p); }

void Segment(Vec3 a, Vec3 b, ImU32 col, float thickness) {
    if (!g_scene.ortho) {
        const float nearD = 0.02f;
        float da = Depth(a), db = Depth(b);
        if (da < nearD && db < nearD) return;
        if (da < nearD) a = a + (b - a) * ((nearD - da) / (db - da));
        else if (db < nearD) b = b + (a - b) * ((nearD - db) / (da - db));
    }
    ImVec2 sa, sb;
    if (ToScreen(a, sa) && ToScreen(b, sb)) g_scene.dl->AddLine(sa, sb, col, std::max(1.0f, thickness));
}

void Basis(const Vec3& n, Vec3& u, Vec3& v) {
    Vec3 nn = Normalize(n);
    u = Normalize(Cross(nn, std::fabs(nn.y) < 0.99f ? Vec3{0, 1, 0} : Vec3{1, 0, 0}));
    v = Cross(nn, u);
}

std::vector<Vec3> ArcPoints(const Vec3& c, const Vec3& n, const Vec3& from, float angle, float r, int segments) {
    std::vector<Vec3> pts;
    Vec3 f = from - Normalize(n) * Dot(from, Normalize(n));
    f = Normalize(f);
    if (Length(f) < 1e-6f) { Vec3 v; Basis(n, f, v); }
    for (int i = 0; i <= segments; ++i) pts.push_back(c + Quat::AngleAxis(angle * (float)i / (float)segments, n).Rotate(f) * r);
    return pts;
}

std::vector<Vec3> CirclePoints(const Vec3& c, const Vec3& n, float r, int segments = 48) {
    Vec3 u, v;
    Basis(n, u, v);
    return ArcPoints(c, n, u, 360.0f, r, segments);
}

void Polyline(const std::vector<Vec3>& pts, ImU32 col, float thickness) {
    for (size_t i = 0; i + 1 < pts.size(); ++i) Segment(pts[i], pts[i + 1], col, thickness);
}

void FilledFan(const Vec3& c, const std::vector<Vec3>& rim, ImU32 col) {
    ImVec2 sc;
    if (!ToScreen(c, sc)) return;
    for (size_t i = 0; i + 1 < rim.size(); ++i) {
        ImVec2 a, b;
        if (ToScreen(rim[i], a) && ToScreen(rim[i + 1], b)) g_scene.dl->AddTriangleFilled(sc, a, b, col);
    }
}

float DistToSegment(ImVec2 p, ImVec2 a, ImVec2 b) {
    float vx = b.x - a.x, vy = b.y - a.y, wx = p.x - a.x, wy = p.y - a.y;
    float l2 = vx * vx + vy * vy;
    float t = l2 > 1e-6f ? std::clamp((wx * vx + wy * vy) / l2, 0.0f, 1.0f) : 0.0f;
    float dx = a.x + vx * t - p.x, dy = a.y + vy * t - p.y;
    return std::sqrt(dx * dx + dy * dy);
}

float DistToPolyline(ImVec2 m, const std::vector<Vec3>& pts) {
    float best = 1e9f;
    for (size_t i = 0; i + 1 < pts.size(); ++i) {
        ImVec2 a, b;
        if (ToScreen(pts[i], a) && ToScreen(pts[i + 1], b)) best = std::min(best, DistToSegment(m, a, b));
    }
    return best;
}

// Hover bookkeeping: the nearest candidate of a frame becomes hot for the next one.
bool Hover(int id, float dist, float threshold) {
    if (g_scene.canInteract && g_scene.activeId == 0 && dist < threshold && dist < g_scene.nextHotDist) {
        g_scene.nextHot = id;
        g_scene.nextHotDist = dist;
    }
    return g_scene.hotId == id || g_scene.activeId == id;
}

bool BeginDrag(int id) {
    if (g_scene.activeId == 0 && g_scene.hotId == id && g_scene.canInteract && g_scene.dl->Clicked(0)) {
        g_scene.activeId = id;
        g_scene.startMouse = g_scene.dl->mouse;
        return true;
    }
    return false;
}

bool Dragging(int id) {
    if (g_scene.activeId != id) return false;
    g_scene.activeSeen = true;
    if (!g_scene.dl->Down(0)) { g_scene.activeId = 0; return false; }
    return true;
}

void DrawCap(int kind, ImVec2 s, float px, ImU32 col) {
    float h = std::max(3.0f, px * 0.5f);
    UITKCanvas* dl = g_scene.dl;
    switch (kind) {
    case 1: dl->AddRect(ImVec2(s.x - h, s.y - h), ImVec2(s.x + h, s.y + h), col, 0, 0, 1.5f); break;
    case 2: dl->AddCircle(s, h, col, 24, 1.5f); break;
    case 3: case 6: dl->AddCircleFilled(s, h, col, 20); break;
    default: dl->AddRectFilled(ImVec2(s.x - h, s.y - h), ImVec2(s.x + h, s.y + h), col); break;
    }
}

const ImU32 kHotColor = IM_COL32(255, 220, 80, 255);
const ImU32 kAxisColors[3] = {IM_COL32(220, 64, 56, 255), IM_COL32(140, 210, 74, 255), IM_COL32(60, 135, 235, 255)};

// One axis slider: line from p along dir (world length `len`) with a cap. Writes the dragged position to `out`.
bool SliderHandle(int id, const Vec3& p, const Vec3& dir, float len, ImU32 col, int cap, float* out) {
    Vec3 tip = p + dir * len;
    ImVec2 sp, st;
    bool vis = ToScreen(p, sp) && ToScreen(tip, st);
    ImVec2 m = g_scene.dl->mouse;
    bool hot = vis && Hover(id, DistToSegment(m, sp, st), 7.0f);
    if (BeginDrag(id) && vis) {
        g_scene.startPos = p;
        float dx = st.x - sp.x, dy = st.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
        g_scene.dragScreenDir = l > 1e-4f ? ImVec2(dx / l, dy / l) : ImVec2(1, 0);
        g_scene.pxPerUnit = l > 1e-4f ? l / len : PxPerUnit(p);
    }
    bool changed = false;
    if (Dragging(id)) {
        ImVec2 cur = g_scene.dl->mouse;
        float along = ((cur.x - g_scene.startMouse.x) * g_scene.dragScreenDir.x + (cur.y - g_scene.startMouse.y) * g_scene.dragScreenDir.y) / g_scene.pxPerUnit;
        Vec3 r = g_scene.startPos + dir * along;
        out[0] = r.x; out[1] = r.y; out[2] = r.z;
        changed = true;
    }
    if (vis) {
        ImU32 c = hot ? kHotColor : col;
        Segment(p, tip, c, 2.0f);
        if (cap == 5 || cap == 6 || cap == 0) {   // arrow head as a small filled triangle
            float dx = st.x - sp.x, dy = st.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
            if (l > 1e-3f) {
                dx /= l; dy /= l;
                g_scene.dl->AddTriangleFilled(ImVec2(st.x + dx * 10, st.y + dy * 10), ImVec2(st.x - dy * 5, st.y + dx * 5), ImVec2(st.x + dy * 5, st.y - dx * 5), c);
            }
        } else {
            DrawCap(cap, st, 9.0f, c);
        }
    }
    return changed;
}

int SceneOp(int op, const char* text, const float* in, int count, float* out) {
    if (!g_scene.active) {
        if (op == 216 && out) out[0] = 1.0f;
        return -1;
    }
    auto need = [&](int n) { return in && count >= n; };
    UITKCanvas& io = *g_scene.dl;
    int id = ++g_scene.counter;
    switch (op) {
    case 200:   // Line: rgba a b thickness
        if (need(10)) Segment(V3(in, 4), V3(in, 7), ColorAt(in, 0), count > 10 ? in[10] : 1.0f);
        return 0;
    case 201:   // WireDisc: rgba c n r thickness
        if (need(11)) Polyline(CirclePoints(V3(in, 4), V3(in, 7), in[10]), ColorAt(in, 0), count > 11 ? in[11] : 1.0f);
        return 0;
    case 202:   // WireArc: rgba c n from angle r thickness
        if (need(15)) Polyline(ArcPoints(V3(in, 4), V3(in, 7), V3(in, 10), in[13], in[14], std::max(4, (int)std::fabs(in[13]) / 6)), ColorAt(in, 0), count > 15 ? in[15] : 1.0f);
        return 0;
    case 203:   // SolidDisc: rgba c n r
        if (need(11)) FilledFan(V3(in, 4), CirclePoints(V3(in, 4), V3(in, 7), in[10]), ColorAt(in, 0));
        return 0;
    case 204:   // SolidArc: rgba c n from angle r
        if (need(15)) FilledFan(V3(in, 4), ArcPoints(V3(in, 4), V3(in, 7), V3(in, 10), in[13], in[14], std::max(4, (int)std::fabs(in[13]) / 6)), ColorAt(in, 0));
        return 0;
    case 205: {   // Label: rgba p
        ImVec2 s;
        if (need(7) && ToScreen(V3(in, 4), s) && text) {
            g_scene.dl->AddText(ImVec2(s.x + 7, s.y - 7), IM_COL32(0, 0, 0, 180), text);
            g_scene.dl->AddText(ImVec2(s.x + 6, s.y - 8), ColorAt(in, 0), text);
        }
        return 0;
    }
    case 206: {   // DottedLine: rgba a b dash
        ImVec2 a, b;
        if (!need(10) || !ToScreen(V3(in, 4), a) || !ToScreen(V3(in, 7), b)) return 0;
        float dash = std::max(2.0f, count > 10 ? in[10] : 4.0f);
        float dx = b.x - a.x, dy = b.y - a.y, l = std::sqrt(dx * dx + dy * dy);
        for (float t = 0; t < l; t += dash * 2) {
            float t1 = std::min(l, t + dash);
            g_scene.dl->AddLine(ImVec2(a.x + dx * t / l, a.y + dy * t / l), ImVec2(a.x + dx * t1 / l, a.y + dy * t1 / l), ColorAt(in, 0), 1.0f);
        }
        return 0;
    }
    case 207: {   // Polyline: rgba width points...
        if (!need(11)) return 0;
        std::vector<Vec3> pts;
        for (int i = 5; i + 2 < count; i += 3) pts.push_back(V3(in, i));
        Polyline(pts, ColorAt(in, 0), in[4]);
        return 0;
    }
    case 210: {   // FreeMoveHandle: rgba p size cap -> p
        if (!need(9)) return 0;
        Vec3 p = V3(in, 4);
        ImVec2 s;
        if (!ToScreen(p, s)) return 0;
        float ppu = PxPerUnit(p), px = std::max(8.0f, in[7] * ppu);
        ImVec2 m = io.mouse;
        float d = std::sqrt((m.x - s.x) * (m.x - s.x) + (m.y - s.y) * (m.y - s.y));
        bool hot = Hover(id, d, std::max(7.0f, px * 0.6f));
        if (BeginDrag(id)) { g_scene.startPos = p; g_scene.pxPerUnit = ppu; }
        int changed = 0;
        if (Dragging(id)) {
            float dx = (io.mouse.x - g_scene.startMouse.x) / g_scene.pxPerUnit, dy = (io.mouse.y - g_scene.startMouse.y) / g_scene.pxPerUnit;
            Vec3 r = g_scene.startPos + g_scene.camRight * dx - g_scene.camUp * dy;
            if (out) { out[0] = r.x; out[1] = r.y; out[2] = r.z; }
            changed = 1;
        }
        DrawCap((int)in[8], s, px, hot ? kHotColor : ColorAt(in, 0));
        return changed;
    }
    case 211: {   // Slider: rgba p dir size cap -> p
        if (!need(12)) return 0;
        float tmp[3] = {in[4], in[5], in[6]};
        bool changed = SliderHandle(id, V3(in, 4), Normalize(V3(in, 7)), in[10], ColorAt(in, 0), (int)in[11], tmp);
        if (changed && out) { out[0] = tmp[0]; out[1] = tmp[1]; out[2] = tmp[2]; }
        return changed ? 1 : 0;
    }
    case 212: {   // PositionHandle: p q -> p
        if (!need(7)) return 0;
        Vec3 p = V3(in, 0);
        Quat q{in[3], in[4], in[5], in[6]};
        float len = HandleSizeAt(p);
        const Vec3 axes[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
        float tmp[3] = {p.x, p.y, p.z};
        bool changed = false;
        for (int a = 0; a < 3; ++a) {
            int aid = a == 0 ? id : ++g_scene.counter;
            if (SliderHandle(aid, p, Normalize(q.Rotate(axes[a])), len, kAxisColors[a], 5, tmp)) changed = true;
        }
        // Centre: free move in the view plane.
        int cid = ++g_scene.counter;
        ImVec2 s;
        if (ToScreen(p, s)) {
            ImVec2 m = io.mouse;
            float d = std::max(std::fabs(m.x - s.x), std::fabs(m.y - s.y));
            bool hot = Hover(cid, d, 7.0f);
            if (BeginDrag(cid)) { g_scene.startPos = p; g_scene.pxPerUnit = PxPerUnit(p); }
            if (Dragging(cid)) {
                float dx = (io.mouse.x - g_scene.startMouse.x) / g_scene.pxPerUnit, dy = (io.mouse.y - g_scene.startMouse.y) / g_scene.pxPerUnit;
                Vec3 r = g_scene.startPos + g_scene.camRight * dx - g_scene.camUp * dy;
                tmp[0] = r.x; tmp[1] = r.y; tmp[2] = r.z;
                changed = true;
            }
            g_scene.dl->AddRect(ImVec2(s.x - 5, s.y - 5), ImVec2(s.x + 5, s.y + 5), hot ? kHotColor : IM_COL32(220, 220, 220, 230), 0, 0, 1.5f);
        }
        if (changed && out) { out[0] = tmp[0]; out[1] = tmp[1]; out[2] = tmp[2]; }
        return changed ? 1 : 0;
    }
    case 213: {   // RotationHandle: p q -> axis, delta degrees
        if (!need(7)) return 0;
        Vec3 p = V3(in, 0);
        Quat q{in[3], in[4], in[5], in[6]};
        float r = HandleSizeAt(p);
        const Vec3 axes[3] = {{1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
        ImVec2 c;
        bool vis = ToScreen(p, c);
        int result = 0;
        for (int a = 0; a < 3; ++a) {
            int aid = a == 0 ? id : ++g_scene.counter;
            Vec3 axis = Normalize(q.Rotate(axes[a]));
            std::vector<Vec3> ring = CirclePoints(p, axis, r, 64);
            bool hot = vis && Hover(aid, DistToPolyline(io.mouse, ring), 6.0f);
            if (BeginDrag(aid) && vis) g_scene.lastAngle = std::atan2(io.mouse.y - c.y, io.mouse.x - c.x);
            if (Dragging(aid) && vis) {
                float ang = std::atan2(io.mouse.y - c.y, io.mouse.x - c.x);
                float delta = ang - g_scene.lastAngle;
                while (delta > kPi) delta -= 2 * kPi;
                while (delta < -kPi) delta += 2 * kPi;
                g_scene.lastAngle = ang;
                float deg = delta * 180.0f / kPi * (Dot(axis, g_scene.camFwd) > 0 ? 1.0f : -1.0f);
                if (deg != 0 && out) { out[0] = (float)a; out[1] = deg; result = 1; }
            }
            Polyline(ring, hot ? kHotColor : kAxisColors[a], 2.0f);
        }
        if (vis) g_scene.dl->AddCircle(c, 80.0f * 1.1f, IM_COL32(200, 200, 200, 120), 64, 1.0f);
        return result;
    }
    case 214: {   // RadiusHandle: rgba p q r -> r
        if (!need(12)) return 0;
        Vec3 p = V3(in, 4);
        Quat q{in[7], in[8], in[9], in[10]};
        float radius = std::max(in[11], 0.0f);
        ImU32 col = ColorAt(in, 0);
        Polyline(CirclePoints(p, q.Rotate({1, 0, 0}), radius), col, 1.0f);
        Polyline(CirclePoints(p, q.Rotate({0, 1, 0}), radius), col, 1.0f);
        Polyline(CirclePoints(p, q.Rotate({0, 0, 1}), radius), col, 1.0f);
        Polyline(CirclePoints(p, g_scene.camFwd, radius), col, 1.5f);
        const Vec3 dirs[4] = {g_scene.camRight, g_scene.camRight * -1.0f, g_scene.camUp, g_scene.camUp * -1.0f};
        int result = 0;
        ImVec2 sp;
        bool visP = ToScreen(p, sp);
        for (int k = 0; k < 4; ++k) {
            int hid = k == 0 ? id : ++g_scene.counter;
            Vec3 h = p + dirs[k] * radius;
            ImVec2 sh;
            if (!visP || !ToScreen(h, sh)) continue;
            float d = std::sqrt((io.mouse.x - sh.x) * (io.mouse.x - sh.x) + (io.mouse.y - sh.y) * (io.mouse.y - sh.y));
            bool hot = Hover(hid, d, 7.0f);
            if (BeginDrag(hid)) {
                g_scene.startRadius = radius;
                float dx = sh.x - sp.x, dy = sh.y - sp.y, l = std::sqrt(dx * dx + dy * dy);
                g_scene.dragScreenDir = l > 1e-3f ? ImVec2(dx / l, dy / l) : ImVec2(1, 0);
                g_scene.pxPerUnit = l > 1e-3f && radius > 1e-4f ? l / radius : PxPerUnit(p);
            }
            if (Dragging(hid)) {
                float along = ((io.mouse.x - g_scene.startMouse.x) * g_scene.dragScreenDir.x + (io.mouse.y - g_scene.startMouse.y) * g_scene.dragScreenDir.y) / g_scene.pxPerUnit;
                if (out) out[0] = std::max(0.0f, g_scene.startRadius + along);
                result = 1;
            }
            DrawCap(0, sh, 7.0f, hot ? kHotColor : col);
        }
        return result;
    }
    case 215: {   // Button: rgba p size pickSize cap -> clicked
        if (!need(10)) return 0;
        Vec3 p = V3(in, 4);
        ImVec2 s;
        if (!ToScreen(p, s)) return 0;
        float ppu = PxPerUnit(p), px = std::max(6.0f, in[7] * ppu), pick = std::max(6.0f, in[8] * ppu);
        float d = std::sqrt((io.mouse.x - s.x) * (io.mouse.x - s.x) + (io.mouse.y - s.y) * (io.mouse.y - s.y));
        bool hot = Hover(id, d, pick);
        BeginDrag(id);
        int clicked = 0;
        if (g_scene.activeId == id) {
            g_scene.activeSeen = true;
            if (!g_scene.dl->Down(0)) { clicked = hot && d < pick ? 1 : 0; g_scene.activeId = 0; }
        }
        DrawCap((int)in[9], s, px, hot ? kHotColor : ColorAt(in, 0));
        return clicked;
    }
    case 216:   // HandleSize: p -> size
        if (need(3) && out) out[0] = HandleSizeAt(V3(in, 0));
        return 0;
    case 217: {   // WorldToGUIPoint: p -> xy
        ImVec2 s(0, 0);
        if (need(3) && ToScreen(V3(in, 0), s) && out) { out[0] = s.x - g_scene.min.x; out[1] = s.y - g_scene.min.y; }
        return 0;
    }
    case 219: {   // Cap: rgba p size kind
        ImVec2 s;
        if (need(9) && ToScreen(V3(in, 4), s)) DrawCap((int)in[8], s, std::max(6.0f, in[7] * PxPerUnit(V3(in, 4))), ColorAt(in, 0));
        return 0;
    }
    case 230:   // BeginGUI: the following GUI calls build UI Toolkit elements in a box over the view
        if (!g_scene.guiOpen && g_scene.guiBox) {
            g_scene.guiOpen = g_scene.guiUsed = true;
            g_scene.outerTk = g_tk;
            TkBegin(g_scene.guiTk, g_scene.guiBox);
            g_tk = &g_scene.guiTk;
        }
        return 0;
    case 231:   // EndGUI
        if (g_scene.guiOpen) {
            TkEnd(g_scene.guiTk);
            g_tk = g_scene.outerTk;
            g_scene.guiOpen = false;
        }
        return 0;
    default: return 0;
    }
}

int GuiCall(int op, const char* label, const char* text, const float* in, int count, float* out, char* sbuf, int scap) {
    if (op >= 200 && op < 300) return SceneOp(op, text, in, count, out);
    if (op == OpLastText) {
        if (sbuf && scap > 0) {
            size_t n = std::min<size_t>(g_gui.lastText.size(), (size_t)scap - 1);
            std::memcpy(sbuf, g_gui.lastText.data(), n);
            sbuf[n] = 0;
        }
        return (int)g_gui.lastText.size();
    }
    if (g_tk) {
        std::string tl = label ? label : "";
        bool right = !tl.empty() && tl[0] == '\x02';
        if (right) tl.erase(0, 1);
        return TkCall(op, tl, right, text, in, count, out);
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

TkGui g_passTk;
bool g_passFocused = false, g_passHovered = false;

void BeginGuiPass() {
    if (g_tkInto && !g_tk) {   // a toolkit pass (script windows, inspectors, settings pages)
        TkBegin(g_passTk, g_tkInto);
        g_passTk.focused = g_passFocused;
        g_passTk.hovered = g_passHovered;
        g_tk = &g_passTk;
        g_gui.active = true;
        return;
    }
    g_gui.active = true;
    g_gui.widget = 0;
    g_gui.layouts.clear();
    g_gui.scrolls = g_gui.disabled = 0;
    g_gui.indent = 0;
    g_gui.nextWidth = -2;
}

// Closes whatever a script left open (exceptions in OnGUI, unbalanced Begin/End calls).
void EndGuiPass() {
    if (g_tk == &g_passTk) {
        TkEnd(g_passTk);
        g_tk = nullptr;
        g_gui.active = false;
        return;
    }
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
    if (s == "editor.window.root") {   // EditorWindow.rootVisualElement
        uitk::VisualElement* root = ScriptWindowRoot(std::atoi(a1.c_str()));
        r = root ? (float)root->Handle() : 0.0f;
        return 1;
    }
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
    if (s == "editor.tool.get") { out = tool_ == Tool::Custom ? customTool_ : std::string(); return 1; }
    if (s == "editor.tool.set") { SetCustomTool(a1); return 1; }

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
        if (!any && separatorFirst) menu::Separator();
        else if (any && item.priority - lastPriority > 10) menu::Separator();   // priority gap = group separator
        any = true;
        lastPriority = item.priority;
        if (!sub.empty()) {
            submenus.push_back(sub);
            if (menu::BeginMenu(sub.c_str())) {
                DrawScriptMenuItems(prefix + sub + "/", contextComp, false);
                menu::EndMenu();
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
        if (menu::MenuItem(rest.c_str(), ShortcutText("Menu/" + item.path), false, enabled))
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
        if (menu::BeginMenu(top.c_str())) {
            DrawScriptMenuItems(top + "/", 0, false);
            menu::EndMenu();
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
    // Panels of closed windows go away with them.
    for (auto it = scriptWindowPanels_.begin(); it != scriptWindowPanels_.end();)
        it = std::any_of(scriptWindows_.begin(), scriptWindows_.end(), [&](auto& w) { return w.id == it->first; }) ? std::next(it) : scriptWindowPanels_.erase(it);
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
        ScriptWindowRoot(w.id);   // every script window is a UI Toolkit panel
        auto panel = scriptWindowPanels_.find(w.id);
        ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(0, 0));
        bool visible = DockBegin(name.c_str(), &open);
        ImGui::PopStyleVar();
        if (visible) {
            ImVec2 pos = ImGui::GetWindowPos(), size = ImGui::GetWindowSize();
            Json cmd = Json::object({{"cmd", "windowGUI"}, {"id", w.id},
                                     {"rect", Json::array({pos.x, pos.y, size.x, size.y})},
                                     {"focused", ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows)}});
            // OnGUI builds UI Toolkit elements at the top of the root (above CreateGUI's content).
            scriptWindowCmd_ = cmd;
            g_passHovered = ImGui::IsWindowHovered(ImGuiHoveredFlags_RootAndChildWindows);
            panel->second->Draw(name.c_str());
            scriptWindowCmd_ = Json();
        }
        ImGui::End();
        if (!open) e.Scripts().Call(Json::object({{"cmd", "windowClose"}, {"id", w.id}}));
    }

    if (progress_ >= 0) {   // EditorUtility.DisplayProgressBar
        ImGuiViewport* vp = ImGui::GetMainViewport();
        ImGui::SetNextWindowPos(ImVec2(vp->WorkPos.x + vp->WorkSize.x * 0.5f, vp->WorkPos.y + vp->WorkSize.y * 0.5f), ImGuiCond_Always, ImVec2(0.5f, 0.5f));
        ImGui::SetNextWindowSize(ImVec2(420, uitkWindowsEnabled_ ? 70.0f : 0.0f));
        ImGui::Begin("##scriptprogress", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoDocking);
        if (!ToolkitWindow("Progress", [this](UITKForm& f) { BuildScriptProgressUI(f); })) {
            ImGui::TextUnformatted(progressText_.c_str());
            ImGui::ProgressBar(progress_, ImVec2(-FLT_MIN, 0));
        }
        ImGui::End();
    }
}

uitk::VisualElement* EditorApp::ScriptWindowRoot(int id) {
    Engine& e = Engine::Get();
    // Code reloads recreate the windows (and their managed callbacks): drop the old panels.
    if (scriptWindowPanelsGen_ != e.Scripts().CodeGeneration()) {
        scriptWindowPanels_.clear();
        scriptWindowPanelsGen_ = e.Scripts().CodeGeneration();
    }
    auto& host = scriptWindowPanels_[id];
    if (!host) {
        std::string title = "Script Window";
        for (auto& w : scriptWindows_) if (w.id == id) title = w.title;
        host = std::make_unique<UIToolkitHost>(renderer_, title);
        host->Root()->AddClass("ed-window");
        UIToolkitHost* hp = host.get();
        auto* gui = host->Root()->AddNew<ImmediateGui>([this, hp](ImmediateGui* self) {
            if (scriptWindowCmd_.is_null()) return;
            g_passFocused = hp->HasFocus() || scriptWindowCmd_.value("focused", false);
            RunToolkitGui(self, [this] {
                BeginGuiPass();
                Engine::Get().Scripts().Call(scriptWindowCmd_);
                EndGuiPass();
            });
        });
        gui->name = "imgui";
        gui->SetInlineStyle("padding: 4px 6px 0 6px; flex-shrink: 0");
    }
    return host->Root();
}

void EditorApp::DrawScriptWindowMenu() {
    if (scriptWindows_.empty()) return;
    menu::Separator();
    for (auto& w : scriptWindows_) {
        std::string label = w.title + "##ewm" + std::to_string(w.id);
        if (menu::MenuItem(label.c_str())) {
            std::string name = w.title + "###ew_" + w.type + "_" + std::to_string(w.index);
            FocusWindow(name);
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

void EditorApp::BeginScriptGuiPass() { BeginGuiPass(); }

// Runs `pass` (code that makes GUI passes: OnGUI, OnInspectorGUI, settings pages) so that it builds UI Toolkit
// elements in `into` instead of ImGui widgets.
void EditorApp::RunToolkitGui(uitk::VisualElement* into, const std::function<void()>& pass) {
    uitk::VisualElement* saved = g_tkInto;
    g_tkInto = into;
    pass();
    g_tkInto = saved;
}
void EditorApp::EndScriptGuiPass() { EndGuiPass(); }

// ------------------------------------------------------------------ settings pages and shortcuts from scripts
void EditorApp::RefreshScriptExtras() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == scriptExtrasGen_) return;
    scriptExtrasGen_ = gen;
    scriptSettings_ = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "settingsProviders"}})) : Json::array();
    // [Shortcut] methods become commands of the shortcut manager ("Scripts/<id>").
    commands_.erase(std::remove_if(commands_.begin(), commands_.end(), [](const Command& c) { return c.id.rfind("Scripts/", 0) == 0; }),
                    commands_.end());
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "scriptShortcuts"}})) : Json();
    if (list.is_array())
        for (auto& s : list) {
            std::string id = s.value("id", std::string());
            AddCommand("Scripts/" + id, "Global", s.value("key", std::string()), [id] {
                Engine::Get().Scripts().Call(Json::object({{"cmd", "runShortcut"}, {"id", id}}));
            });
        }
}

void EditorApp::DrawScriptSettings(int scope) {
    RefreshScriptExtras();
    if (!scriptSettings_.is_array()) return;
    for (auto& p : scriptSettings_) {
        if (p.value("scope", 1) != scope) continue;
        std::string label = p.value("label", std::string("Settings")) + "##sp" + std::to_string(p.value("index", 0));
        if (!ImGui::CollapsingHeader(label.c_str())) continue;
        BeginGuiPass();
        Engine::Get().Scripts().Call(Json::object({{"cmd", "settingsGUI"}, {"index", p.value("index", 0)}, {"search", ""}}));
        EndGuiPass();
    }
}

// ------------------------------------------------------------------ custom tools
void EditorApp::RefreshCustomTools() {
    Engine& e = Engine::Get();
    int gen = e.Scripts().CodeGeneration();
    if (gen == customToolsGen_) return;
    customToolsGen_ = gen;
    customTools_.clear();
    Json list = e.Scripts().Ready() ? e.Scripts().Call(Json::object({{"cmd", "editorTools"}})) : Json();
    if (list.is_array())
        for (auto& t : list) customTools_.push_back({t.value("type", std::string()), t.value("name", std::string()), t.value("target", std::string())});
    if (tool_ == Tool::Custom) {
        bool still = false;
        for (auto& t : customTools_) if (t.type == customTool_) still = true;
        if (!still) tool_ = previousTool_;
    }
}

bool EditorApp::CustomToolAvailable(const CustomTool& t) {
    if (t.target.empty()) return true;
    for (GameObject* go : SelectedObjects())
        for (auto& c : go->Components()) {
            if (t.target == c->TypeName()) return true;
            if (auto* sc = dynamic_cast<ScriptComponent*>(c.get())) {
                size_t dot = sc->scriptType.rfind('.');
                if (sc->scriptType == t.target || (dot != std::string::npos && sc->scriptType.substr(dot + 1) == t.target)) return true;
            }
        }
    return false;
}

void EditorApp::SetCustomTool(const std::string& type) {
    if (type.empty()) { if (tool_ == Tool::Custom) tool_ = previousTool_; return; }
    if (tool_ != Tool::Custom) previousTool_ = tool_;
    tool_ = Tool::Custom;
    customTool_ = type;
}

// ------------------------------------------------------------------ scene view: gizmos and handles
void EditorApp::ApplyScriptChanges(const Json& changes) {
    Engine& e = Engine::Get();
    if (!changes.is_array()) return;
    for (auto& ch : changes) {
        ObjectId compId = ch.value("comp", 0u);
        auto* dst = dynamic_cast<ScriptComponent*>(e.GetScene().FindComponent(compId));
        if (!dst || !ch.contains("fields")) continue;
        for (auto& [name, value] : ch["fields"].items()) {
            dst->fields[name] = value;
            if (dst->managedHandle) e.Scripts().ApplyLiveField(*dst, name, value);
        }
        MarkChanged("Edit Script Field");
    }
}

void EditorApp::UpdateScriptGizmos() {
    Engine& e = Engine::Get();
    e.GizmoLines().clear();
    if (!e.Scripts().Ready() || !(showGizmos_ || gameGizmos_) || !gizmoCats_.scripts) return;
    int gen = e.Scripts().CodeGeneration();
    if (gen != gizmoTypesGen_) {
        gizmoTypesGen_ = gen;
        gizmoTypes_.clear();
        Json t = e.Scripts().Call(Json::object({{"cmd", "gizmoTypes"}}));
        if (t.is_array()) for (auto& n : t) gizmoTypes_.push_back(n.get<std::string>());
    }
    if (gizmoTypes_.empty()) return;
    Scene& scene = e.GetScene();
    Json items = Json::array();
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy() || IsSceneHidden(go->id)) continue;
        bool inSelection = false;
        for (Transform* t = go->transform; t && !inSelection; t = t->Parent()) inSelection = IsSelected(t->gameObject->id);
        for (auto& c : go->Components()) {
            auto* sc = dynamic_cast<ScriptComponent*>(c.get());
            if (!sc || !sc->enabled || gizmoCats_.hiddenScripts.count(sc->scriptType)) continue;
            if (std::find(gizmoTypes_.begin(), gizmoTypes_.end(), sc->scriptType) == gizmoTypes_.end()) continue;
            items.push_back(Json::object({{"comp", sc->id}, {"go", go->id}, {"selected", IsSelected(go->id)},
                                          {"active", go->id == selected_}, {"inSelection", inSelection}}));
        }
    }
    if (!items.empty()) e.Scripts().Call(Json::object({{"cmd", "drawGizmos"}, {"items", items}}));
}

// Editor.OnSceneGUI of the selected objects' scripts and SceneView.duringSceneGui. True when a handle or the
// scene GUI owns the mouse (the Scene view then skips picking).
bool EditorApp::DrawSceneHandles(UITKCanvas& view, const ImVec2& imgMin, int w, int h, bool builtinHot) {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return false;
    UITKCanvas& io = view;
    g_scene.active = true;
    g_scene.viewProj = sceneView_ * sceneProj_;
    g_scene.camPos = cam_.position;
    g_scene.camFwd = cam_.Forward();
    g_scene.camRight = cam_.Right();
    g_scene.camUp = cam_.Up();
    g_scene.ortho = cam_.ortho;
    g_scene.min = imgMin;
    g_scene.size = ImVec2((float)w, (float)h);
    g_scene.dl = &view;
    if (!g_scene.guiBox) {
        auto box = std::make_unique<uitk::VisualElement>();
        box->name = "scene-gui";
        box->SetInlineStyle("position: absolute; left: 110px; top: 8px; width: 270px; background-color: rgba(30, 31, 36, 0.9); "
                            "border-width: 1px; border-color: #3A3A40; border-radius: 4px; padding: 4px");
        g_scene.guiBox = view.Host().Root()->Add(std::move(box));
    }
    g_scene.guiUsed = false;
    g_scene.canInteract = sceneHovered_ && cameraDrag_ == 0 && !builtinHot && !io.alt;
    g_scene.counter = 0;
    g_scene.guiHovered = false;
    g_scene.activeSeen = false;
    g_scene.dl->PushClipRect(imgMin, ImVec2(imgMin.x + (float)w, imgMin.y + (float)h));

    Json comps = Json::array();
    for (GameObject* go : SelectedObjects())
        for (auto& c : go->Components())
            if (auto* sc = dynamic_cast<ScriptComponent*>(c.get()); sc && HasManagedInspector(sc->scriptType))
                comps.push_back(Json::object({{"comp", sc->id}, {"go", go->id}, {"type", sc->scriptType}, {"fields", sc->fields}}));
    int type = 7;   // Repaint
    if (sceneHovered_) {
        for (int b = 0; b < 3; ++b) if (io.Clicked(b)) type = 0;
        if (type == 7) for (int b = 0; b < 3; ++b) if (io.Released(b)) type = 1;
        if (type == 7 && io.Dragging(0)) type = 3;
        else if (type == 7 && (io.mouseDelta.x != 0 || io.mouseDelta.y != 0)) type = 2;
    }
    int button = io.Clicked(1) || io.Released(1) ? 1 : io.Clicked(2) || io.Released(2) ? 2 : 0;
    Vec3 pivot = cam_.Pivot();
    Json selection = Json::array();
    for (GameObject* go : SelectedObjects()) selection.push_back(go->id);
    Json cmd = Json::object({
        {"cmd", "sceneGUI"}, {"comps", comps}, {"tool", tool_ == Tool::Custom ? customTool_ : std::string()}, {"selection", selection},
        {"view", Json::array({cam_.position.x, cam_.position.y, cam_.position.z, g_scene.camFwd.x, g_scene.camFwd.y, g_scene.camFwd.z,
                              pivot.x, pivot.y, pivot.z, cam_.ortho ? 1 : 0})},
        {"event", Json::object({{"type", type}, {"mouse", Json::array({io.mouse.x - imgMin.x, io.mouse.y - imgMin.y})},
                                {"delta", Json::array({io.mouseDelta.x, io.mouseDelta.y})}, {"button", button},
                                {"shift", io.shift}, {"ctrl", io.ctrl}, {"alt", io.alt}})}});
    BeginGuiPass();
    Json r = e.Scripts().Call(cmd);
    if (g_scene.guiOpen) SceneOp(231, nullptr, nullptr, 0, nullptr);
    // The GUI box shows while the script draws into it; the pointer over it belongs to the box, not to the handles.
    g_scene.guiBox->SetStyle("display", g_scene.guiUsed ? "" : "none");
    if (g_scene.guiUsed) {
        uitk::Rect r = g_scene.guiBox->WorldBound();
        float sc = view.Host().Panel().scale;
        ImVec2 o = view.Origin();
        g_scene.guiHovered = io.mouse.x >= o.x + r.x * sc && io.mouse.y >= o.y + r.y * sc && io.mouse.x < o.x + r.Right() * sc && io.mouse.y < o.y + r.Bottom() * sc;
    }
    EndGuiPass();
    g_scene.dl->PopClipRect();
    g_scene.active = false;

    if (g_scene.activeId != 0 && !g_scene.activeSeen) g_scene.activeId = 0;   // the handle is gone
    g_scene.hotId = g_scene.nextHot;
    g_scene.nextHot = 0;
    g_scene.nextHotDist = 1e9f;
    if (r.is_object()) ApplyScriptChanges(r.value("changes", Json::array()));
    bool used = r.is_object() && r.value("used", false);
    return used || g_scene.guiHovered || g_scene.hotId != 0 || g_scene.activeId != 0;
}

void EditorApp::DrawGizmoMenu() {
    bool changed = false;
    changed |= menu::Checkbox("Cameras", &gizmoCats_.cameras);
    changed |= menu::Checkbox("Lights", &gizmoCats_.lights);
    changed |= menu::Checkbox("Colliders", &gizmoCats_.colliders);
    changed |= menu::Checkbox("Audio", &gizmoCats_.audio);
    menu::Separator();
    changed |= menu::Checkbox("Scripts", &gizmoCats_.scripts);
    for (auto& t : gizmoTypes_) {
        bool on = !gizmoCats_.hiddenScripts.count(t);
        if (menu::MenuItem(("    " + t + "##gz").c_str(), nullptr, &on, gizmoCats_.scripts)) {
            if (on) gizmoCats_.hiddenScripts.erase(t);
            else gizmoCats_.hiddenScripts.insert(t);
            changed = true;
        }
    }
    if (gizmoTypes_.empty()) menu::Caption("    (no script gizmos)");
    if (changed) SaveGizmoSettings();
}

void EditorApp::LoadGizmoSettings() {
    gizmoCats_ = {};
    snap_ = {};
    std::string text;
    if (!ReadTextFile(projectRoot_ / "Library" / "GizmoSettings.json", text)) return;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return;
    gizmoCats_.cameras = j.value("cameras", true);
    gizmoCats_.lights = j.value("lights", true);
    gizmoCats_.colliders = j.value("colliders", true);
    gizmoCats_.audio = j.value("audio", true);
    gizmoCats_.scripts = j.value("scripts", true);
    if (j.contains("snap") && j["snap"].is_object()) {
        const Json& s = j["snap"];
        snap_.move = s.value("move", snap_.move);
        snap_.rotate = s.value("rotate", snap_.rotate);
        snap_.scale = s.value("scale", snap_.scale);
        snap_.grid = s.value("grid", snap_.grid);
        snap_.gridSize = s.value("gridSize", snap_.gridSize);
    }
    if (j.contains("hiddenScripts") && j["hiddenScripts"].is_array())
        for (auto& s : j["hiddenScripts"]) if (s.is_string()) gizmoCats_.hiddenScripts.insert(s.get<std::string>());
}

void EditorApp::SaveGizmoSettings() {
    if (ephemeral_) return;
    Json hidden = Json::array();
    for (auto& s : gizmoCats_.hiddenScripts) hidden.push_back(s);
    Json j = Json::object({{"cameras", gizmoCats_.cameras}, {"lights", gizmoCats_.lights}, {"colliders", gizmoCats_.colliders},
                           {"audio", gizmoCats_.audio}, {"scripts", gizmoCats_.scripts}, {"hiddenScripts", hidden},
                           {"snap", Json::object({{"move", snap_.move}, {"rotate", snap_.rotate}, {"scale", snap_.scale},
                                                  {"grid", snap_.grid}, {"gridSize", snap_.gridSize}})}});
    WriteTextFile(projectRoot_ / "Library" / "GizmoSettings.json", j.dump(2));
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
        if (!g_tk) ImGui::TextDisabled("Multi-object editing is not supported by this inspector.");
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
