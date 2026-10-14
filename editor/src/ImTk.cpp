// Prism Engine editor — immediate-mode GUI on UI Toolkit (see ImTk.h).
#include "ImTk.h"

#include <imgui_internal.h>

#include <algorithm>
#include <cmath>
#include <cstdarg>
#include <cstring>
#include <unordered_map>

#include "EditorUtil.h"
#include "UIToolkitHost.h"
#include "prism/Assets.h"
#include "prism/Engine.h"

namespace prism::editor {

using namespace uitk;

namespace imtk {

Gui* g_tk = nullptr;
VisualElement* g_into = nullptr;

namespace {
const char* kUss = R"USS(
.sg-root { padding: 2px 2px 6px 2px; }
.sg-row { flex-direction: row; align-items: center; flex-shrink: 0; }
.sg-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 30px; }
.sg-row > .unity-button { flex-shrink: 0; }
.sg-col { flex-shrink: 0; }
.sg-label { white-space: normal; padding: 1px 3px; flex-shrink: 0; }
.sg-row > .sg-label { white-space: nowrap; }
.sg-bold { -unity-font-style: bold; padding: 6px 3px 2px 3px; border-bottom-width: 1px; border-color: #3A3A40; margin-bottom: 2px; }
.sg-separator { height: 1px; background-color: #3A3A40; margin: 4px 0; flex-shrink: 0; }
.imtk-line > .sg-bold, .imtk-line > .sg-separator { flex-grow: 1; }
.sg-info { flex-direction: row; align-items: center; min-height: 20px; margin: 1px 3px; flex-shrink: 0; }
.sg-info__label { width: 42%; min-width: 90px; max-width: 280px; color: #B8B8C0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-info__value { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.sg-toolbar { flex-direction: row; flex-shrink: 0; margin: 2px 3px; }
.sg-toolbar > .unity-button { flex-grow: 1; margin: 0 1px; border-radius: 0; }
.sg-toolbar > .sg-toolbar__on { background-color: var(--button-pressed); }
.sg-foldout { flex-shrink: 0; }
.sg-scroll { flex-shrink: 1; }
.unity-base-field.sg-nolabel > .unity-base-field__label { display: none; }
.imtk-line { flex-direction: row; align-items: center; flex-shrink: 0; min-height: 20px; flex-wrap: nowrap; }
.imtk-line > .unity-base-field { flex-grow: 1; flex-shrink: 1; min-width: 40px; }
.unity-base-field.imtk-inline > .unity-base-field__label { width: auto; min-width: 0; padding-right: 4px; }
.imtk-line > .unity-button { flex-shrink: 0; margin: 1px 2px; }
.imtk-line > .sg-label { white-space: nowrap; flex-shrink: 1; overflow: hidden; text-overflow: ellipsis; }
.imtk-wrap { white-space: normal; flex-shrink: 1; flex-grow: 1; }
.imtk-dim { color: #8A8A94; }
.imtk-field-label { width: 42%; min-width: 110px; max-width: 280px; padding: 0 4px 0 3px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 0; }
.imtk-small { min-height: 18px; padding: 0 6px; }
.imtk-selectable { padding: 1px 4px; flex-grow: 1; border-radius: 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.imtk-selectable:hover { background-color: #34343A; }
.imtk-selectable--on { background-color: #2C5D87; }
.imtk-combo { flex-grow: 1; flex-shrink: 1; min-width: 60px; }
.imtk-combo__button { flex-direction: row; align-items: center; background-color: var(--input); border-width: 1px; border-color: var(--input-border); border-radius: 3px; padding: 0 4px 0 6px; min-height: 18px; flex-grow: 1; }
.imtk-combo__button:hover { border-color: var(--input-hover); }
.imtk-combo__text { flex-grow: 1; flex-shrink: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; padding: 0; }
.imtk-combo__arrow { width: 10px; height: 10px; flex-shrink: 0; }
.imtk-group { flex-direction: column; flex-shrink: 1; }
.imtk-tree { flex-shrink: 0; flex-grow: 1; }
.imtk-tree > .unity-foldout__content { margin-left: 12px; }
.imtk-header { flex-grow: 1; flex-shrink: 0; margin: 2px 0; }
.imtk-header > .unity-foldout__toggle { background-color: #2C2C31; padding: 1px 2px; min-height: 22px; }
.imtk-tabs { flex-grow: 1; flex-shrink: 0; }
.imtk-tabs__bar { flex-direction: row; border-bottom-width: 1px; border-color: #3A3A40; margin-bottom: 4px; flex-shrink: 0; }
.imtk-tabs__bar > .unity-button { margin: 0 1px 0 0; border-radius: 3px 3px 0 0; min-height: 20px; }
.imtk-tabs__bar > .imtk-tab--on { background-color: var(--button-pressed); }
.imtk-table { flex-grow: 1; flex-shrink: 0; }
.imtk-table__row { flex-direction: row; align-items: center; flex-shrink: 0; min-height: 20px; }
.imtk-table__row--odd { background-color: rgba(255, 255, 255, 0.03); }
.imtk-table__head { -unity-font-style: bold; color: #C8C8D0; }
.imtk-cell { flex-grow: 1; flex-basis: 0; flex-shrink: 1; min-width: 0; overflow: hidden; }
.imtk-swatch { border-width: 1px; border-color: #1A1A1C; border-radius: 2px; flex-shrink: 0; }
.imtk-image { flex-shrink: 0; }
.imtk-mask { flex-grow: 1; flex-shrink: 1; }
)USS";
}  // namespace

std::shared_ptr<StyleSheet> Sheet() {
    static std::shared_ptr<StyleSheet> s = StyleSheet::Parse(kUss, "builtin:immediate-gui.uss");
    return s;
}

std::string& LastText() {
    static std::string s;
    return s;
}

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

void Begin(Gui& t, VisualElement* root, bool imguiLayout) {
    t.root = root;
    t.stack.clear();
    Frame f{root->ContentContainer(), 0, false};
    f.lines = imguiLayout;
    t.stack.push_back(f);
    t.disabled = 0;
    t.indent = 0;
    t.nextWidth = -2;
    t.imgui = imguiLayout;
    t.sameLine = false;
    t.last = nullptr;
    t.fieldLabel.clear();
    if (!root->HasClass("sg-root")) {
        root->AddClass("sg-root");
        root->AddClass("ed-window");
        root->AddStyleSheet(FormSheet());
        root->AddStyleSheet(Sheet());
    }
}

namespace {
void TrimFrom(VisualElement* parent, int keep) {
    while (parent->ChildCount() > keep) parent->ChildAt(parent->ChildCount() - 1)->RemoveFromHierarchy();
}
// Removes the children of a container (and of its open line) that this pass did not reach.
void Trim(const Frame& f) {
    if (f.lines && f.line) TrimFrom(f.line, f.lineNext);
    TrimFrom(f.parent, f.next);
}

VisualElement* Slot(VisualElement* parent, int& next, int op, const std::string& key, const std::function<std::unique_ptr<VisualElement>()>& make, bool& made) {
    VisualElement* e = nullptr;
    made = false;
    if (next < parent->ChildCount()) {
        VisualElement* c = parent->ChildAt(next);
        if (c->userJson.is_object() && c->userJson.value("op", -1) == op && c->userJson.value("key", std::string()) == key) e = c;
        else TrimFrom(parent, next);
    }
    if (!e) {
        std::unique_ptr<VisualElement> m = make();
        m->userJson = Json::object({{"op", op}, {"key", key}});
        e = parent->Add(std::move(m));
        made = true;
    }
    ++next;
    return e;
}
}  // namespace

void End(Gui& t) {
    while (!t.stack.empty()) { Trim(t.stack.back()); t.stack.pop_back(); }
}

void Push(VisualElement* container, bool lines, bool horizontal) {
    Frame f{container, 0, horizontal};
    f.lines = lines;
    g_tk->stack.push_back(f);
    g_tk->sameLine = false;
}

void Pop() {
    Gui& t = *g_tk;
    if (t.stack.size() <= 1) return;
    Trim(t.stack.back());
    t.stack.pop_back();
    t.sameLine = false;
}

VisualElement* Take(int op, const std::string& key, const std::function<std::unique_ptr<VisualElement>()>& make) {
    Gui& t = *g_tk;
    Frame& f = t.stack.back();
    VisualElement* parent = f.parent;
    int* next = &f.next;
    bool made = false;
    bool inLine = false;
    if (f.lines && !f.horizontal) {
        if (!t.sameLine || !f.line) {
            if (f.line) TrimFrom(f.line, f.lineNext);
            char k[32];
            std::snprintf(k, sizeof(k), "%g", t.indent);
            float indent = t.indent;
            f.line = Slot(f.parent, f.next, -100, k, [indent] {
                auto l = std::make_unique<VisualElement>();
                l->AddClass("imtk-line");
                if (indent > 0) {
                    char b[32];
                    std::snprintf(b, sizeof(b), "%gpx", indent);
                    l->SetStyle("margin-left", b);
                }
                return l;
            }, made);
            f.lineNext = 0;
        }
        inLine = f.lineNext > 0;
        parent = f.line;
        next = &f.lineNext;
    }
    t.sameLine = false;
    VisualElement* e = Slot(parent, *next, op, key, make, made);
    if (made) {
        auto* field = dynamic_cast<BaseField*>(e);
        bool labelled = field && field->labelElement && !field->HasClass("sg-nolabel") && !field->labelElement->Text().empty();
        if (t.nextWidth >= 0 && labelled) {
            // ImGui's item width is the input's: the label keeps its own width.
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", t.nextWidth);
            field->inputElement->SetStyle("width", b);
            field->inputElement->SetStyle("flex-grow", "0");
            field->AddClass("imtk-inline");
            e->SetStyle("flex-grow", "0");
        } else if (t.nextWidth >= 0) {
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", t.nextWidth);
            e->SetStyle("width", b);
            e->SetStyle("flex-grow", "0");
            e->SetStyle("flex-shrink", "0");
        } else if (t.nextWidth == -1) {
            e->SetStyle("flex-grow", "1");
        }
        if (inLine) e->AddClass("imtk-inline");
        if (t.indent != 0 && !f.lines && !f.horizontal) {
            char b[32];
            std::snprintf(b, sizeof(b), "%gpx", t.indent);
            e->SetStyle("margin-left", b);
        }
    }
    e->SetEnabled(t.disabled == 0);
    t.nextWidth = -2;
    t.last = e;
    return e;
}

bool Changed(VisualElement* e) {
    if (!e->userJson.value("changed", false)) return false;
    e->userJson["changed"] = false;
    return true;
}

void Watch(VisualElement* e) {
    if (e->userJson.value("watched", false)) return;
    e->userJson["watched"] = true;
    e->RegisterCallback(EventType::Change, [e](Event& ev) { if (ev.target == e) e->userJson["changed"] = true; });
}

namespace {
template <class T, class... A>
std::function<std::unique_ptr<T>()> Make(A... a) {
    return [=] { return std::make_unique<T>(a...); };
}

void Labelled(BaseField* f, const std::string& label) {
    if (label.empty()) f->AddClass("sg-nolabel");
    else f->SetLabel(label);
}
}  // namespace

int Call(int op, const std::string& label, bool labelRight, const char* text, const float* in, int count, float* out) {
    Gui& t = *g_tk;
    auto In = [&](int i, float d = 0) { return in && i < count ? in[i] : d; };
    int result = 0;
    switch (op) {
    case OpLabel: {
        auto* l = Take<Label>(op, "", Make<Label>());
        l->AddClass("sg-label");
        if (l->Text() != label) l->SetText(label);
        break;
    }
    case OpBoldLabel: {
        auto* l = Take<Label>(op, "", Make<Label>());
        l->AddClass("sg-bold");
        if (l->Text() != label) l->SetText(label);
        break;
    }
    case OpLabelField: {
        auto* row = Take<VisualElement>(op, label, [label] {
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
        auto* b = Take<Button>(op, label, [label] {
            auto btn = std::make_unique<Button>(label);
            Button* raw = btn.get();
            btn->clicked = [raw] { raw->userJson["changed"] = true; };
            return btn;
        });
        result = Changed(b) ? 1 : 0;
        break;
    }
    case OpToggle: {
        auto* tg = Take<Toggle>(op, label + (labelRight ? "\x02" : ""), [label, labelRight] {
            auto x = std::make_unique<Toggle>();
            if (labelRight) { x->AddClass("unity-toggle--no-label"); x->SetText(label); }
            else Labelled(x.get(), label);
            return x;
        });
        Watch(tg);
        if (Changed(tg)) result = 1;
        else if (!UITKForm::Editing(tg) && tg->Value() != (In(0) != 0)) tg->SetValue(In(0) != 0, false);
        if (out) out[0] = tg->Value() ? 1.0f : 0.0f;
        break;
    }
    case OpFloatField:
    case OpIntField: {
        bool integer = op == OpIntField;
        auto* f = Take<NumericField>(op, label, [label, integer] {
            auto x = std::make_unique<NumericField>(integer);
            Labelled(x.get(), label);
            return x;
        });
        Watch(f);
        if (Changed(f)) result = 1;
        else if (!UITKForm::Editing(f) && f->Value() != (double)In(0)) f->SetValue(In(0), false);
        if (out) out[0] = (float)f->Value();
        break;
    }
    case OpSlider:
    case OpIntSlider: {
        bool integer = op == OpIntSlider;
        auto* s = Take<Slider>(op, label, [label, integer] {
            auto x = std::make_unique<Slider>(integer);
            Labelled(x.get(), label);
            x->ShowInputField(true);
            return x;
        });
        s->lowValue = In(1);
        s->highValue = In(2, 1);
        Watch(s);
        if (Changed(s)) result = 1;
        else if (!UITKForm::Editing(s) && s->Value() != In(0)) s->SetValue(In(0), false);
        if (out) out[0] = s->Value();
        break;
    }
    case OpTextField:
    case OpTextArea: {
        bool area = op == OpTextArea;
        int lines = area ? std::max(2, (int)In(0, 4)) : 0;
        auto* f = Take<TextField>(op, label, [label, area, lines] {
            auto x = std::make_unique<TextField>();
            Labelled(x.get(), label);
            if (area) {
                x->input->multiline = true;
                char b[32];
                std::snprintf(b, sizeof(b), "%dpx", lines * 16 + 6);
                x->input->SetStyle("height", b);
            }
            return x;
        });
        Watch(f);
        std::string cur = text ? text : "";
        if (Changed(f)) {
            result = 1;
            LastText() = f->Value();
        } else if (!UITKForm::Editing(f) && f->Value() != cur) {
            f->SetValue(cur, false);
        }
        break;
    }
    case OpVector: {
        int n = std::clamp(count, 2, 4);
        auto* f = Take<VectorField>(op, label + std::to_string(n), [label, n] {
            auto x = std::make_unique<VectorField>(n);
            Labelled(x.get(), label);
            return x;
        });
        Watch(f);
        if (Changed(f)) {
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
        auto* f = Take<ColorField>(op, label, [label] {
            auto x = std::make_unique<ColorField>();
            Labelled(x.get(), label);
            return x;
        });
        Watch(f);
        Color c{In(0, 1), In(1, 1), In(2, 1), In(3, 1)};
        if (Changed(f)) result = 1;
        else if (!UITKForm::Editing(f)) {
            Color v = f->Value();
            if (v.r != c.r || v.g != c.g || v.b != c.b || v.a != c.a) f->SetValue(c, false);
        }
        Color v = f->Value();
        if (out) { out[0] = v.r; out[1] = v.g; out[2] = v.b; out[3] = v.a; }
        break;
    }
    case OpFoldout: {
        auto* f = Take<Foldout>(op, label, [label] {
            auto x = std::make_unique<Foldout>(label);
            x->AddClass("sg-foldout");
            return x;
        });
        Watch(f);
        bool open = In(0) != 0;
        if (Changed(f)) open = f->Value();
        else if (f->Value() != open) f->SetValue(open, false);
        result = open ? 1 : 0;
        break;
    }
    case OpHelpBox: {
        auto* h = Take<HelpBox>(op, "", Make<HelpBox>());
        int type = std::clamp((int)In(0), 0, 3);
        if (h->type != (HelpBox::Type)type) h->SetType((HelpBox::Type)type);
        std::string s = text ? text : "";
        if (h->label->Text() != s) h->SetText(s);
        break;
    }
    case OpPopup: {
        std::vector<std::string> items = SplitLines(text);
        auto* d = Take<DropdownField>(op, label, [label] {
            auto x = std::make_unique<DropdownField>();
            Labelled(x.get(), label);
            return x;
        });
        if (d->choices != items) { d->choices = items; d->SetIndex(-1, false); }
        Watch(d);
        int sel = (int)In(0);
        if (Changed(d)) { result = d->Index() != sel ? 1 : 0; sel = d->Index(); }
        else if (!UITKForm::Editing(d) && d->Index() != sel) d->SetIndex(sel, false);
        if (out) out[0] = (float)sel;
        break;
    }
    case OpToolbar: {
        std::vector<std::string> items = SplitLines(text);
        std::string key;
        for (auto& s : items) key += s + "\n";
        auto* row = Take<VisualElement>(op, key, [items] {
            auto r = std::make_unique<VisualElement>();
            r->AddClass("sg-toolbar");
            VisualElement* raw = r.get();
            for (int i = 0; i < (int)items.size(); ++i)
                r->AddNew<Button>(items[(size_t)i], [raw, i] { raw->userJson["changed"] = true; raw->userJson["pick"] = i; });
            return r;
        });
        int sel = (int)In(0);
        if (Changed(row)) {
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
        Take<VisualElement>(op, key, [px, h] {
            auto s = std::make_unique<VisualElement>();
            char b[64];
            std::snprintf(b, sizeof(b), "%s: %gpx; flex-shrink: 0", h ? "width" : "height", px);
            s->SetInlineStyle(b);
            return s;
        });
        break;
    }
    case OpSeparator:
        Take<VisualElement>(op, "", [] { auto s = std::make_unique<VisualElement>(); s->AddClass("sg-separator"); return s; });
        break;
    case OpBeginHorizontal:
    case OpBeginVertical: {
        bool h = op == OpBeginHorizontal;
        auto* box = Take<VisualElement>(op, "", [h] {
            auto b = std::make_unique<VisualElement>();
            b->AddClass(h ? "sg-row" : "sg-col");
            return b;
        });
        Push(box->ContentContainer(), false, h);
        break;
    }
    case OpEndHorizontal:
    case OpEndVertical:
        if (t.stack.size() > 1 && t.stack.back().horizontal == (op == OpEndHorizontal)) Pop();
        break;
    case OpBeginScroll: {
        float h = In(2);
        char key[32];
        std::snprintf(key, sizeof(key), "%g", h);
        Vec2 start{In(0), In(1)};
        auto* sv = Take<ScrollView>(op, key, [h, start] {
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
        Push(sv->ContentContainer(), false);
        return 1;
    }
    case OpEndScroll:
        Pop();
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
        auto* p = Take<ProgressBar>(op, "", [] {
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
        auto* of = Take<ObjectField>(op, label + "|" + type, [label, type, matches] {
            auto x = std::make_unique<ObjectField>();
            Labelled(x.get(), label);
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
        Watch(of);
        ObjectId cur = (ObjectId)In(0), picked = cur;
        Json v = of->GetValueJson();
        if (Changed(of)) picked = v.is_number() ? v.get<ObjectId>() : 0;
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


}  // namespace imtk

// ============================================================================ ui:: (ImGui signatures)
namespace ui {

using imtk::g_tk;
using imtk::Take;

namespace {
// Item kinds of the ui:: calls (GuiOp values are used where the GUILayout backend builds the element).
enum Kind { KText = 1000, KButton, KSelectable, KFieldLabel, KSwatch, KHeader, KTree, KTabs, KTable, KRow, KCell, KGroup,
            KSpacer, KCombo, KImage, KDraw, KObject, KMask };

std::string Display(const char* label) {
    std::string s = label ? label : "";
    size_t p = s.find("##");
    return p == std::string::npos ? s : s.substr(0, p);
}

std::string Format(const char* fmt, va_list args) {
    char buf[2048];
    std::vsnprintf(buf, sizeof(buf), fmt, args);
    return buf;
}

struct ComboState {
    VisualElement* el = nullptr;
    std::vector<MenuItem> items;
    int pick = -1, index = 0;
};
std::vector<ComboState> g_combos;
bool Recording() { return !g_combos.empty(); }

// Menus of combos and the draw functions of Draw items, by element handle.
std::unordered_map<uint32_t, std::vector<MenuItem>>& ComboMenus() {
    static auto* m = new std::unordered_map<uint32_t, std::vector<MenuItem>>();
    return *m;
}
std::unordered_map<uint32_t, std::function<void(Drawing&)>>& DrawFns() {
    static auto* m = new std::unordered_map<uint32_t, std::function<void(Drawing&)>>();
    return *m;
}
void Prune() {
    static int frame = 0;
    if (++frame % 300) return;
    for (auto* m : {&ComboMenus()}) for (auto it = m->begin(); it != m->end();) it = VisualElement::FromHandle(it->first) ? std::next(it) : m->erase(it);
    for (auto it = DrawFns().begin(); it != DrawFns().end();) it = VisualElement::FromHandle(it->first) ? std::next(it) : DrawFns().erase(it);
}

const Texture* ViewTexture(void* srv) {
    static auto* views = new std::unordered_map<void*, std::unique_ptr<Texture>>();
    auto& t = (*views)[srv];
    if (!t) {
        t = std::make_unique<Texture>();
        t->name = "external view";
        t->width = t->height = 1;
        UIToolkitHost::ExternalViews()[t.get()] = srv;
    }
    return t.get();
}

Color Col(ImU32 c) {
    return {(float)((c >> IM_COL32_R_SHIFT) & 0xFF) / 255.0f, (float)((c >> IM_COL32_G_SHIFT) & 0xFF) / 255.0f,
            (float)((c >> IM_COL32_B_SHIFT) & 0xFF) / 255.0f, (float)((c >> IM_COL32_A_SHIFT) & 0xFF) / 255.0f};
}

std::string Px(float v) {
    char b[32];
    std::snprintf(b, sizeof(b), "%gpx", v);
    return b;
}

Label* TextItem(const std::string& text, const char* cls, const ImVec4* color = nullptr) {
    auto* l = Take<Label>(KText, cls, [cls] {
        auto x = std::make_unique<Label>();
        x->AddClass("sg-label");
        std::string c = cls;
        size_t i = 0;
        while (i < c.size()) {
            size_t j = c.find(' ', i);
            if (j == std::string::npos) j = c.size();
            if (j > i) x->AddClass(c.substr(i, j - i));
            i = j + 1;
        }
        return x;
    });
    if (l->Text() != text) l->SetText(text);
    if (color) {
        char b[64];
        std::snprintf(b, sizeof(b), "rgba(%d, %d, %d, %g)", (int)(color->x * 255), (int)(color->y * 255), (int)(color->z * 255), color->w);
        l->SetStyle("color", b);
    }
    return l;
}

// A menu item recorded inside a combo.
void RecordItem(const std::string& text, bool checked, bool enabled = true, bool separator = false) {
    ComboState& c = g_combos.back();
    MenuItem it;
    it.text = text;
    it.checked = checked;
    it.enabled = enabled;
    it.separator = separator;
    VisualElement* el = c.el;
    int index = c.index;
    if (!separator && enabled) it.action = [el, index] { el->userJson["pick"] = index; el->userJson["changed"] = true; };
    c.items.push_back(std::move(it));
}

// A field-looking button that opens a menu (combos, masks).
VisualElement* MenuField(int kind, const std::string& key, const std::string& label, const std::string& text,
                         std::function<std::vector<MenuItem>()> items) {
    auto* f = Take<VisualElement>(kind, key, [label] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("unity-base-field");
        x->AddClass("imtk-combo");
        x->SetInlineStyle("flex-direction: row; align-items: center");
        if (!label.empty()) x->AddNew<Label>(label)->AddClass("unity-base-field__label");
        auto* b = x->AddNew<VisualElement>();
        b->AddClass("imtk-combo__button");
        b->name = "button";
        b->AddNew<Label>()->AddClass("imtk-combo__text");
        auto* arrow = b->AddNew<VisualElement>();
        arrow->AddClass("imtk-combo__arrow");
        arrow->generateVisualContent = [](Painter& p, const uitk::Rect& r) {
            p.BeginPath();
            p.MoveTo({r.w * 0.15f, r.h * 0.3f});
            p.LineTo({r.w * 0.85f, r.h * 0.3f});
            p.LineTo({r.w * 0.5f, r.h * 0.75f});
            p.ClosePath();
            p.Fill({0.75f, 0.75f, 0.8f, 1});
        };
        return x;
    });
    VisualElement* button = f->ChildAt(f->ChildCount() - 1);
    auto* t = static_cast<Label*>(button->ChildAt(0));
    if (t->Text() != text) t->SetText(text);
    if (!f->userJson.value("menuHooked", false)) {
        f->userJson["menuHooked"] = true;
        uint32_t h = f->Handle();
        button->RegisterCallback(EventType::PointerDown, [button, h](Event& e) {
            if (e.button != 0 || !button->GetPanel()) return;
            auto it = ComboMenus().find(h);
            if (it == ComboMenus().end() || it->second.empty()) return;
            uitk::Rect wb = button->WorldBound();
            ShowMenu(*button->GetPanel(), {wb.x, wb.Bottom() + 1}, it->second, wb.w);
            e.StopPropagation();
        });
    }
    if (items) ComboMenus()[f->Handle()] = items();
    return f;
}

// Watches clicks of an element (IsItemClicked).
void HookClicks(VisualElement* e) {
    if (e->userJson.value("clickHooked", false)) return;
    e->userJson["clickHooked"] = true;
    e->RegisterCallback(EventType::PointerDown, [e](Event& ev) {
        if (ev.button >= 0 && ev.button < 3) e->userJson["clicked" + std::to_string(ev.button)] = true;
    });
}

struct TabState { VisualElement* bar = nullptr; VisualElement* content = nullptr; VisualElement* el = nullptr; int index = 0, selected = 0; };
std::vector<TabState> g_tabs;
struct TableState { int cols = 0, row = -1; bool inRow = false, inCell = false; std::vector<std::string> headers; };
std::vector<TableState> g_tables;
std::vector<bool> g_disabledStack;

// Painter-backed drawing of Draw items (local coordinates).
struct PainterDrawing : Drawing {
    Painter* p = nullptr;
    std::string font;
    float fontSize = 13, scale = 1;
    void Rect(ImVec2 a, ImVec2 b, ImU32 col, float rounding, bool filled, float thickness) override {
        uitk::Rect r{std::min(a.x, b.x), std::min(a.y, b.y), std::fabs(b.x - a.x), std::fabs(b.y - a.y)};
        float radii[4] = {rounding, rounding, rounding, rounding};
        if (filled) { p->FillRect(r, Col(col), rounding > 0 ? radii : nullptr); return; }
        float w[4] = {thickness, thickness, thickness, thickness};
        Color c = Col(col), cs[4] = {c, c, c, c};
        p->Border(r, w, cs, radii);
    }
    void Line(ImVec2 a, ImVec2 b, ImU32 col, float thickness) override {
        p->BeginPath();
        p->MoveTo({a.x, a.y});
        p->LineTo({b.x, b.y});
        p->Stroke(Col(col), thickness);
    }
    void Text(ImVec2 at, ImU32 col, const std::string& text) override {
        TextLayout t = LayoutText(text, font, fontSize, scale, 0, false, TextAnchor::UpperLeft, 0);
        p->Text(t, {at.x, at.y}, Col(col));
    }
    void Image(ImTextureID tex, ImVec2 a, ImVec2 b, ImVec2 uv0, ImVec2 uv1, ImU32 tint) override {
        if (!tex) return;
        p->Image({a.x, a.y, b.x - a.x, b.y - a.y}, ViewTexture((void*)(intptr_t)tex), {uv0.x, uv0.y, uv1.x - uv0.x, uv1.y - uv0.y}, Col(tint));
    }
};

// ImDrawList-backed drawing (screen coordinates = origin + local).
struct ListDrawing : Drawing {
    ImDrawList* dl = nullptr;
    ImVec2 S(ImVec2 v) const { return ImVec2(origin.x + v.x, origin.y + v.y); }
    void Rect(ImVec2 a, ImVec2 b, ImU32 col, float rounding, bool filled, float thickness) override {
        if (filled) dl->AddRectFilled(S(a), S(b), col, rounding);
        else dl->AddRect(S(a), S(b), col, rounding, 0, thickness);
    }
    void Line(ImVec2 a, ImVec2 b, ImU32 col, float thickness) override { dl->AddLine(S(a), S(b), col, thickness); }
    void Text(ImVec2 p, ImU32 col, const std::string& text) override { dl->AddText(S(p), col, text.c_str()); }
    void Image(ImTextureID tex, ImVec2 a, ImVec2 b, ImVec2 uv0, ImVec2 uv1, ImU32 tint) override {
        if (tex) dl->AddImage(ImTextureRef(tex), S(a), S(b), uv0, uv1, tint);
    }
};

void SetSize(VisualElement* e, ImVec2 size) {
    if (size.x > 0) { e->SetStyle("width", Px(size.x)); e->SetStyle("flex-grow", "0"); }
    else if (size.x < 0) e->SetStyle("flex-grow", "1");
    if (size.y > 0) e->SetStyle("height", Px(size.y));
}
}  // namespace

bool Active() { return g_tk && g_tk->imgui; }

void Pass(VisualElement* into, const std::function<void()>& gui) {
    imtk::Gui* saved = g_tk;
    auto savedCombos = std::move(g_combos);
    auto savedTabs = std::move(g_tabs);
    auto savedTables = std::move(g_tables);
    auto savedDisabled = std::move(g_disabledStack);
    g_combos.clear(); g_tabs.clear(); g_tables.clear(); g_disabledStack.clear();
    imtk::Gui t;
    imtk::Begin(t, into, true);
    g_tk = &t;
    gui();
    while (!g_tables.empty()) EndTable();
    imtk::End(t);
    g_tk = saved;
    g_combos = std::move(savedCombos);
    g_tabs = std::move(savedTabs);
    g_tables = std::move(savedTables);
    g_disabledStack = std::move(savedDisabled);
    Prune();
}

VisualElement* AddImmediate(VisualElement* parent, std::function<void()> gui) {
    auto* e = parent->AddNew<ImmediateGui>([gui](ImmediateGui* self) { Pass(self, gui); });
    e->SetStyle("flex-shrink", "0");
    return e;
}

// ---------------------------------------------------------------- text
void Text(const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::TextV(fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    if (Recording()) { RecordItem(s, false, false); return; }
    TextItem(s, "");
}

void TextDisabled(const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::TextDisabledV(fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    if (Recording()) { RecordItem(s, false, false); return; }
    TextItem(s, "imtk-dim");
}

void TextColored(const ImVec4& col, const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::TextColoredV(col, fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    if (Recording()) { RecordItem(s, false, false); return; }
    TextItem(s, "colored", &col);
}

void TextWrapped(const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::TextWrappedV(fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    TextItem(s, "imtk-wrap");
}

void TextUnformatted(const char* text, const char* end) {
    if (!Active()) { ImGui::TextUnformatted(text, end); return; }
    std::string s = end ? std::string(text, end) : std::string(text ? text : "");
    if (Recording()) { RecordItem(s, false, false); return; }
    TextItem(s, "");
}

void BulletText(const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::BulletTextV(fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    TextItem("\xE2\x80\xA2 " + s, "");
}

void SeparatorText(const char* label) {
    if (!Active()) { ImGui::SeparatorText(label); return; }
    TextItem(Display(label), "sg-bold");
}

void Separator() {
    if (!Active()) { ImGui::Separator(); return; }
    if (Recording()) { RecordItem("", false, true, true); return; }
    Take<VisualElement>(KSpacer, "sep", [] { auto s = std::make_unique<VisualElement>(); s->AddClass("sg-separator"); return s; });
}

void Spacing() {
    if (!Active()) { ImGui::Spacing(); return; }
    Dummy(ImVec2(0, 4));
}

void NewLine() {
    if (!Active()) { ImGui::NewLine(); return; }
    g_tk->sameLine = false;
    Dummy(ImVec2(0, 6));
}

void SameLine(float offset, float spacing) {
    if (!Active()) { ImGui::SameLine(offset, spacing); return; }
    g_tk->sameLine = true;
}

void Indent(float w) {
    if (!Active()) { ImGui::Indent(w); return; }
    g_tk->indent += w > 0 ? w : 16.0f;
}

void Unindent(float w) {
    if (!Active()) { ImGui::Unindent(w); return; }
    g_tk->indent = std::max(0.0f, g_tk->indent - (w > 0 ? w : 16.0f));
}

void AlignTextToFramePadding() {
    if (!Active()) ImGui::AlignTextToFramePadding();
}

void Dummy(const ImVec2& size) {
    if (!Active()) { ImGui::Dummy(size); return; }
    char key[48];
    std::snprintf(key, sizeof(key), "%gx%g", size.x, size.y);
    ImVec2 s = size;
    Take<VisualElement>(KSpacer, key, [s] {
        auto e = std::make_unique<VisualElement>();
        e->SetStyle("width", Px(s.x));
        e->SetStyle("height", Px(s.y));
        e->SetStyle("flex-shrink", "0");
        return e;
    });
}

// ---------------------------------------------------------------- buttons and choices
bool Button(const char* label, const ImVec2& size) {
    if (!Active()) return ImGui::Button(label, size);
    std::string d = Display(label);
    auto* b = Take<uitk::Button>(KButton, label, [d] {
        auto x = std::make_unique<uitk::Button>(d);
        uitk::Button* raw = x.get();
        x->clicked = [raw] { raw->userJson["changed"] = true; };
        return x;
    });
    SetSize(b, size);
    return imtk::Changed(b);
}

bool SmallButton(const char* label) {
    if (!Active()) return ImGui::SmallButton(label);
    bool r = Button(label);
    g_tk->last->AddClass("imtk-small");
    return r;
}

bool Checkbox(const char* label, bool* v) {
    if (!Active()) return ImGui::Checkbox(label, v);
    if (Recording()) {
        ComboState& c = g_combos.back();
        bool hit = c.index == c.pick;
        RecordItem(Display(label), *v);
        ++c.index;
        if (hit) { *v = !*v; return true; }
        return false;
    }
    float in = *v ? 1.0f : 0.0f, out = in;
    int r = imtk::Call(OpToggle, Display(label), false, nullptr, &in, 1, &out);
    if (r) *v = out != 0;
    return r != 0;
}

bool CheckboxRight(const char* label, bool* v) {
    if (!Active() || Recording()) return Checkbox(label, v);
    float in = *v ? 1.0f : 0.0f, out = in;
    int r = imtk::Call(OpToggle, Display(label), true, nullptr, &in, 1, &out);
    if (r) *v = out != 0;
    return r != 0;
}

bool Combo(const char* label, int* current, const char* const items[], int count, int) {
    if (!Active()) return ImGui::Combo(label, current, items, count);
    std::string text;
    for (int i = 0; i < count; ++i) { if (i) text += "\n"; text += items[i]; }
    float in = (float)*current, out = in;
    int r = imtk::Call(OpPopup, Display(label), false, text.c_str(), &in, 1, &out);
    if (r) *current = (int)out;
    return r != 0;
}

bool BeginCombo(const char* label, const char* preview, ImGuiComboFlags flags) {
    if (!Active()) return ImGui::BeginCombo(label, preview, flags);
    VisualElement* f = MenuField(KCombo, label, Display(label), preview ? preview : "", nullptr);
    ComboState c;
    c.el = f;
    if (imtk::Changed(f)) c.pick = f->userJson.value("pick", -1);
    g_combos.push_back(std::move(c));
    return true;   // the body is recorded as the combo's menu (and runs the picked item)
}

void EndCombo() {
    if (!Active()) { ImGui::EndCombo(); return; }
    if (g_combos.empty()) return;
    ComboState c = std::move(g_combos.back());
    g_combos.pop_back();
    while (!c.items.empty() && c.items.back().separator) c.items.pop_back();
    ComboMenus()[c.el->Handle()] = std::move(c.items);
    g_tk->last = c.el;
}

bool Selectable(const char* label, bool selected, ImGuiSelectableFlags flags, const ImVec2& size) {
    if (!Active()) return ImGui::Selectable(label, selected, flags, size);
    if (Recording()) {
        ComboState& c = g_combos.back();
        bool hit = c.index == c.pick;
        RecordItem(Display(label), selected);
        ++c.index;
        return hit;
    }
    std::string d = Display(label);
    auto* l = Take<Label>(KSelectable, label, [d] {
        auto x = std::make_unique<Label>(d);
        x->AddClass("imtk-selectable");
        Label* raw = x.get();
        x->RegisterCallback(EventType::PointerDown, [raw](Event& e) { if (e.button == 0) raw->userJson["changed"] = true; });
        return x;
    });
    l->EnableClass("imtk-selectable--on", selected);
    return imtk::Changed(l);
}

void CloseCurrentPopup() {
    if (!Active()) ImGui::CloseCurrentPopup();
}

// ---------------------------------------------------------------- numbers and text
namespace {
bool Numeric(int op, const char* label, float* v, int n, float lo, float hi) {
    float in[4] = {0, 0, 0, 0}, out[4] = {0, 0, 0, 0};
    for (int i = 0; i < n; ++i) in[i] = out[i] = v[i];
    int r;
    if (op == OpSlider || op == OpIntSlider) {
        float args[3] = {v[0], lo, hi};
        r = imtk::Call(op, Display(label), false, nullptr, args, 3, out);
    } else {
        r = imtk::Call(op, Display(label), false, nullptr, in, n, out);
    }
    if (!r) return false;
    for (int i = 0; i < n; ++i) v[i] = hi > lo && op != OpSlider && op != OpIntSlider ? std::clamp(out[i], lo, hi) : out[i];
    return true;
}
}  // namespace

bool DragFloat(const char* label, float* v, float speed, float min, float max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::DragFloat(label, v, speed, min, max, format, flags);
    return Numeric(OpFloatField, label, v, 1, min, max);
}
bool DragFloat2(const char* label, float v[2], float speed, float min, float max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::DragFloat2(label, v, speed, min, max, format, flags);
    return Numeric(OpVector, label, v, 2, min, max);
}
bool DragFloat3(const char* label, float v[3], float speed, float min, float max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::DragFloat3(label, v, speed, min, max, format, flags);
    return Numeric(OpVector, label, v, 3, min, max);
}
bool DragFloat4(const char* label, float v[4], float speed, float min, float max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::DragFloat4(label, v, speed, min, max, format, flags);
    return Numeric(OpVector, label, v, 4, min, max);
}
bool DragInt(const char* label, int* v, float speed, int min, int max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::DragInt(label, v, speed, min, max, format, flags);
    float f = (float)*v;
    if (!Numeric(OpIntField, label, &f, 1, (float)min, (float)max)) return false;
    *v = (int)std::lround(f);
    return true;
}
bool SliderFloat(const char* label, float* v, float min, float max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::SliderFloat(label, v, min, max, format, flags);
    return Numeric(OpSlider, label, v, 1, min, max);
}
bool SliderInt(const char* label, int* v, int min, int max, const char* format, ImGuiSliderFlags flags) {
    if (!Active()) return ImGui::SliderInt(label, v, min, max, format, flags);
    float f = (float)*v;
    if (!Numeric(OpIntSlider, label, &f, 1, (float)min, (float)max)) return false;
    *v = (int)std::lround(f);
    return true;
}
bool InputInt(const char* label, int* v, int step, int stepFast, ImGuiInputTextFlags flags) {
    if (!Active()) return ImGui::InputInt(label, v, step, stepFast, flags);
    return DragInt(label, v);
}
bool InputInt2(const char* label, int v[2], ImGuiInputTextFlags flags) {
    if (!Active()) return ImGui::InputInt2(label, v, flags);
    float f[2] = {(float)v[0], (float)v[1]};
    if (!Numeric(OpVector, label, f, 2, 0, 0)) return false;
    v[0] = (int)std::lround(f[0]);
    v[1] = (int)std::lround(f[1]);
    return true;
}
bool InputFloat(const char* label, float* v, float step, float stepFast, const char* format, ImGuiInputTextFlags flags) {
    if (!Active()) return ImGui::InputFloat(label, v, step, stepFast, format, flags);
    return Numeric(OpFloatField, label, v, 1, 0, 0);
}

bool InputText(const char* label, char* buf, size_t size, ImGuiInputTextFlags flags) {
    if (!Active()) return ImGui::InputText(label, buf, size, flags);
    int r = imtk::Call(OpTextField, Display(label), false, buf, nullptr, 0, nullptr);
    if (!r) return false;
    std::snprintf(buf, size, "%s", imtk::LastText().c_str());
    return true;
}

bool InputTextWithHint(const char* label, const char* hint, char* buf, size_t size, ImGuiInputTextFlags flags) {
    if (!Active()) return ImGui::InputTextWithHint(label, hint, buf, size, flags);
    bool r = InputText(label, buf, size, flags);
    if (auto* f = dynamic_cast<TextField*>(g_tk->last); f && hint && f->input->placeholder != hint) f->input->placeholder = hint;
    return r;
}

bool InputString(const char* label, std::string& s, int lines) {
    if (!Active()) return editor::InputString(label, s, lines);
    float in = (float)std::max(lines, 2);
    int r = imtk::Call(lines > 0 ? OpTextArea : OpTextField, Display(label), false, s.c_str(), &in, 1, nullptr);
    if (r) s = imtk::LastText();
    return r != 0;
}

void BeginField(const char* label, float labelWidth) {
    if (!Active()) { editor::BeginField(label, labelWidth); return; }
    TextItem(Display(label), "imtk-field-label");
    g_tk->sameLine = true;
}

bool ColorEdit3(const char* label, float col[3], ImGuiColorEditFlags flags) {
    if (!Active()) return ImGui::ColorEdit3(label, col, flags);
    float in[4] = {col[0], col[1], col[2], 1}, out[4];
    int r = imtk::Call(OpColor, Display(label), false, nullptr, in, 4, out);
    if (auto* f = dynamic_cast<ColorField*>(g_tk->last)) f->showAlpha = false;
    if (r) { col[0] = out[0]; col[1] = out[1]; col[2] = out[2]; }
    return r != 0;
}

bool ColorEdit4(const char* label, float col[4], ImGuiColorEditFlags flags) {
    if (!Active()) return ImGui::ColorEdit4(label, col, flags);
    float out[4];
    int r = imtk::Call(OpColor, Display(label), false, nullptr, col, 4, out);
    if (r) for (int i = 0; i < 4; ++i) col[i] = out[i];
    return r != 0;
}

bool ColorButton(const char* id, const ImVec4& col, ImGuiColorEditFlags flags, const ImVec2& size) {
    if (!Active()) return ImGui::ColorButton(id, col, flags, size);
    auto* e = Take<VisualElement>(KSwatch, id, [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-swatch");
        VisualElement* raw = x.get();
        x->RegisterCallback(EventType::PointerDown, [raw](Event& ev) { if (ev.button == 0) raw->userJson["changed"] = true; });
        return x;
    });
    ImVec2 s(size.x > 0 ? size.x : 16, size.y > 0 ? size.y : 16);
    e->SetStyle("width", Px(s.x));
    e->SetStyle("height", Px(s.y));
    char b[64];
    std::snprintf(b, sizeof(b), "rgba(%d, %d, %d, %g)", (int)(col.x * 255), (int)(col.y * 255), (int)(col.z * 255), col.w);
    e->SetStyle("background-color", b);
    return imtk::Changed(e);
}

// ---------------------------------------------------------------- sections
bool CollapsingHeader(const char* label, ImGuiTreeNodeFlags flags) {
    if (!Active()) return ImGui::CollapsingHeader(label, flags);
    std::string d = Display(label);
    bool open0 = (flags & ImGuiTreeNodeFlags_DefaultOpen) != 0;
    auto* f = Take<Foldout>(KHeader, label, [d, open0] {
        auto x = std::make_unique<Foldout>(d);
        x->AddClass("imtk-header");
        x->SetValue(open0, false);
        return x;
    });
    if (g_tk->stack.back().lines) g_tk->stack.back().line->SetStyle("flex-grow", "0");
    return f->Value();
}

bool TreeNodeEx(const char* id, ImGuiTreeNodeFlags flags, const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    std::string text = Format(fmt, a);
    va_end(a);
    if (!Active()) return ImGui::TreeNodeEx(id, flags, "%s", text.c_str());
    return TreeNodeEx((text + "##" + id).c_str(), flags);
}

bool TreeNodeEx(const char* label, ImGuiTreeNodeFlags flags) {
    if (!Active()) return ImGui::TreeNodeEx(label, flags);
    std::string d = Display(label);
    bool open0 = (flags & ImGuiTreeNodeFlags_DefaultOpen) != 0;
    auto* f = Take<Foldout>(KTree, label, [d, open0] {
        auto x = std::make_unique<Foldout>(d);
        x->AddClass("imtk-tree");
        x->SetValue(open0, false);
        return x;
    });
    bool open = f->Value();
    if (open && !(flags & ImGuiTreeNodeFlags_NoTreePushOnOpen)) imtk::Push(f->ContentContainer(), true);
    return open;
}

bool TreeNode(const char* label) { return TreeNodeEx(label, 0); }

void TreePop() {
    if (!Active()) { ImGui::TreePop(); return; }
    imtk::Pop();
}

bool BeginTabBar(const char* id, ImGuiTabBarFlags flags) {
    if (!Active()) return ImGui::BeginTabBar(id, flags);
    auto* e = Take<VisualElement>(KTabs, id, [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-tabs");
        x->AddNew<VisualElement>()->AddClass("imtk-tabs__bar");
        x->AddNew<VisualElement>()->AddClass("imtk-tabs__content");
        return x;
    });
    TabState s;
    s.el = e;
    s.bar = e->ChildAt(0);
    s.content = e->ChildAt(1);
    s.selected = e->userJson.value("tab", 0);
    g_tabs.push_back(s);
    return true;
}

void EndTabBar() {
    if (!Active()) { ImGui::EndTabBar(); return; }
    if (g_tabs.empty()) return;
    TabState s = g_tabs.back();
    g_tabs.pop_back();
    while (s.bar->ChildCount() > s.index) s.bar->ChildAt(s.bar->ChildCount() - 1)->RemoveFromHierarchy();
    if (s.selected >= s.index && s.index > 0) s.el->userJson["tab"] = 0;
}

bool BeginTabItem(const char* label, bool* open, ImGuiTabItemFlags flags) {
    if (!Active()) return ImGui::BeginTabItem(label, open, flags);
    if (g_tabs.empty()) return false;
    TabState& s = g_tabs.back();
    int idx = s.index++;
    std::string d = Display(label);
    uitk::Button* b = nullptr;
    if (idx < s.bar->ChildCount()) {
        b = static_cast<uitk::Button*>(s.bar->ChildAt(idx));
        if (b->Text() != d) b->SetText(d);
    } else {
        VisualElement* el = s.el;
        b = s.bar->AddNew<uitk::Button>(d, [el, idx] { el->userJson["tab"] = idx; });
    }
    b->EnableClass("imtk-tab--on", idx == s.selected);
    if (idx != s.selected) return false;
    imtk::Push(s.content, true);
    return true;
}

void EndTabItem() {
    if (!Active()) { ImGui::EndTabItem(); return; }
    imtk::Pop();
}

bool BeginTable(const char* id, int columns, ImGuiTableFlags flags, const ImVec2& outerSize, float innerWidth) {
    if (!Active()) return ImGui::BeginTable(id, columns, flags, outerSize, innerWidth);
    auto* e = Take<VisualElement>(KTable, std::string(id) + std::to_string(columns), [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-table");
        return x;
    });
    imtk::Push(e, false);
    TableState s;
    s.cols = columns;
    g_tables.push_back(s);
    return true;
}

void TableSetupColumn(const char* label, ImGuiTableColumnFlags flags, float initWidth, ImGuiID userId) {
    if (!Active()) { ImGui::TableSetupColumn(label, flags, initWidth, userId); return; }
    if (!g_tables.empty()) g_tables.back().headers.push_back(Display(label));
}

void TableNextRow(ImGuiTableRowFlags flags, float minHeight) {
    if (!Active()) { ImGui::TableNextRow(flags, minHeight); return; }
    if (g_tables.empty()) return;
    TableState& s = g_tables.back();
    if (s.inCell) { imtk::Pop(); s.inCell = false; }
    if (s.inRow) { imtk::Pop(); s.inRow = false; }
    ++s.row;
    auto* r = Take<VisualElement>(KRow, "", [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-table__row");
        return x;
    });
    r->EnableClass("imtk-table__row--odd", s.row & 1);
    imtk::Push(r, false, true);
    s.inRow = true;
}

bool TableNextColumn() {
    if (!Active()) return ImGui::TableNextColumn();
    if (g_tables.empty()) return false;
    TableState& s = g_tables.back();
    if (s.inCell) { imtk::Pop(); s.inCell = false; }
    if (!s.inRow) TableNextRow();
    auto* c = Take<VisualElement>(KCell, "", [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-cell");
        return x;
    });
    imtk::Push(c, true);
    g_tables.back().inCell = true;
    return true;
}

void TableHeadersRow() {
    if (!Active()) { ImGui::TableHeadersRow(); return; }
    if (g_tables.empty()) return;
    std::vector<std::string> headers = g_tables.back().headers;
    TableNextRow();
    for (auto& h : headers) {
        TableNextColumn();
        TextItem(h, "imtk-table__head");
    }
}

void EndTable() {
    if (!Active()) { ImGui::EndTable(); return; }
    if (g_tables.empty()) return;
    TableState& s = g_tables.back();
    if (s.inCell) imtk::Pop();
    if (s.inRow) imtk::Pop();
    imtk::Pop();
    g_tables.pop_back();
}

void BeginGroup() {
    if (!Active()) { ImGui::BeginGroup(); return; }
    auto* e = Take<VisualElement>(KGroup, "", [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-group");
        return x;
    });
    imtk::Push(e, true);
}

void EndGroup() {
    if (!Active()) { ImGui::EndGroup(); return; }
    VisualElement* group = g_tk->stack.back().parent;
    imtk::Pop();
    g_tk->last = group;
}

void BeginDisabled(bool disabled) {
    if (!Active()) { ImGui::BeginDisabled(disabled); return; }
    g_disabledStack.push_back(disabled);
    if (disabled) ++g_tk->disabled;
}

void EndDisabled() {
    if (!Active()) { ImGui::EndDisabled(); return; }
    if (g_disabledStack.empty()) return;
    if (g_disabledStack.back()) --g_tk->disabled;
    g_disabledStack.pop_back();
}

// ---------------------------------------------------------------- items
void SetNextItemWidth(float w) {
    if (!Active()) { ImGui::SetNextItemWidth(w); return; }
    g_tk->nextWidth = w < 0 ? -1.0f : w;
}

bool IsItemHovered(ImGuiHoveredFlags flags) {
    if (!Active()) return ImGui::IsItemHovered(flags);
    return g_tk->last && (g_tk->last->PseudoStates() & kHover);
}

bool IsItemClicked(ImGuiMouseButton button) {
    if (!Active()) return ImGui::IsItemClicked(button);
    VisualElement* e = g_tk->last;
    if (!e) return false;
    HookClicks(e);
    std::string k = "clicked" + std::to_string((int)button);
    bool c = e->userJson.value(k, false);
    if (c) e->userJson[k] = false;
    return c;
}

void SetTooltip(const char* fmt, ...) {
    va_list a;
    va_start(a, fmt);
    if (!Active()) { ImGui::SetTooltipV(fmt, a); va_end(a); return; }
    std::string s = Format(fmt, a);
    va_end(a);
    if (g_tk->last && g_tk->last->tooltip != s) g_tk->last->tooltip = s;
}

ImVec2 GetContentRegionAvail() {
    if (!Active()) return ImGui::GetContentRegionAvail();
    uitk::Rect r = g_tk->stack.back().parent->Layout();
    if (r.w <= 0) r = g_tk->root->Layout();
    return ImVec2(std::max(r.w - 8, 40.0f), std::max(r.h, 0.0f));
}

bool BeginDragDropTarget() {
    if (!Active()) return ImGui::BeginDragDropTarget();
    VisualElement* e = g_tk->last;
    if (!e) return false;
    if (!e->userJson.value("dropHooked", false)) {
        e->userJson["dropHooked"] = true;
        e->RegisterCallback(EventType::DragPerform, [e](Event& ev) { e->userJson["drop"] = ev.newValue; ev.StopPropagation(); });
    }
    return e->userJson.contains("drop") && !e->userJson["drop"].is_null();
}

const ImGuiPayload* AcceptDragDropPayload(const char* type, ImGuiDragDropFlags flags) {
    if (!Active()) return ImGui::AcceptDragDropPayload(type, flags);
    VisualElement* e = g_tk->last;
    if (!e || !e->userJson.contains("drop")) return nullptr;
    const Json& d = e->userJson["drop"];
    static ImGuiPayload payload;
    static std::vector<char> data;
    std::string t = d.value("type", std::string());
    if (std::strcmp(type, "PRISM_ASSET") == 0 && t == "asset") {
        std::string p = d.value("path", std::string());
        data.assign(p.begin(), p.end());
        data.push_back(0);
    } else if (std::strcmp(type, "PRISM_GO") == 0 && t == "gameObject") {
        ObjectId id = d.value("id", (ObjectId)0);
        data.resize(sizeof(ObjectId));
        std::memcpy(data.data(), &id, sizeof(id));
    } else if (std::strcmp(type, "SG_PROPERTY") == 0 && t == "sgProperty") {
        std::string p = d.value("name", std::string());
        data.assign(p.begin(), p.end());
        data.push_back(0);
    } else {
        return nullptr;
    }
    e->userJson.erase("drop");
    payload = ImGuiPayload();
    payload.Data = data.data();
    payload.DataSize = (int)data.size();
    std::snprintf(payload.DataType, sizeof(payload.DataType), "%s", type);
    payload.Delivery = true;
    return &payload;
}

void EndDragDropTarget() {
    if (!Active()) ImGui::EndDragDropTarget();
}

void Image(ImTextureID tex, const ImVec2& size, const ImVec2& uv0, const ImVec2& uv1) {
    if (!Active()) { ImGui::Image(ImTextureRef(tex), size, uv0, uv1); return; }
    ImVec2 a = uv0, b = uv1;
    Draw("##image", size, [tex, size, a, b](Drawing& d) { d.Image(tex, ImVec2(0, 0), size, a, b, IM_COL32_WHITE); });
}

ImVec2 DragImage(const char* id, ImTextureID tex, const ImVec2& size) {
    if (!Active()) {
        ImVec2 at = ImGui::GetCursorScreenPos();
        ImGui::Image(ImTextureRef(tex), size);
        ImGui::SetCursorScreenPos(at);
        ImGui::InvisibleButton(id, size);
        if (ImGui::IsItemActive() && ImGui::IsMouseDragging(0, 0)) return ImGui::GetIO().MouseDelta;
        return ImVec2(0, 0);
    }
    Draw(id, size, [tex, size](Drawing& d) { d.Image(tex, ImVec2(0, 0), size, ImVec2(0, 0), ImVec2(1, 1), IM_COL32_WHITE); });
    VisualElement* e = g_tk->last;
    if (!e->userJson.value("dragHooked", false)) {
        e->userJson["dragHooked"] = true;
        e->SetStyle("cursor", "move-arrow");
        e->RegisterCallback(EventType::PointerDown, [e](Event& ev) {
            if (ev.button != 0 || !e->GetPanel()) return;
            e->GetPanel()->CapturePointer(e);
            e->userJson["dragAt"] = Json::array({ev.position.x, ev.position.y});
            ev.StopPropagation();
        });
        e->RegisterCallback(EventType::PointerMove, [e](Event& ev) {
            if (!e->GetPanel() || e->GetPanel()->PointerCapture() != e || !e->userJson.contains("dragAt")) return;
            float px = e->userJson["dragAt"][0].get<float>(), py = e->userJson["dragAt"][1].get<float>();
            float dx = e->userJson.value("dx", 0.0f) + ev.position.x - px, dy = e->userJson.value("dy", 0.0f) + ev.position.y - py;
            e->userJson["dx"] = dx;
            e->userJson["dy"] = dy;
            e->userJson["dragAt"] = Json::array({ev.position.x, ev.position.y});
        });
        e->RegisterCallback(EventType::PointerUp, [e](Event&) {
            if (e->GetPanel() && e->GetPanel()->PointerCapture() == e) e->GetPanel()->CapturePointer(nullptr);
            e->userJson.erase("dragAt");
        });
    }
    ImVec2 d(e->userJson.value("dx", 0.0f), e->userJson.value("dy", 0.0f));
    e->userJson["dx"] = 0.0f;
    e->userJson["dy"] = 0.0f;
    return d;
}

void Draw(const char* id, const ImVec2& size, const std::function<void(Drawing&)>& draw, bool* clicked) {
    if (!Active()) {
        ListDrawing d;
        d.dl = ImGui::GetWindowDrawList();
        d.origin = ImGui::GetCursorScreenPos();
        draw(d);
        ImGui::InvisibleButton(id, ImVec2(std::max(size.x, 1.0f), std::max(size.y, 1.0f)));
        if (clicked) *clicked = ImGui::IsItemClicked();
        return;
    }
    auto* e = Take<VisualElement>(KDraw, id, [] {
        auto x = std::make_unique<VisualElement>();
        x->AddClass("imtk-image");
        VisualElement* raw = x.get();
        x->generateVisualContent = [raw](Painter& p, const uitk::Rect&) {
            auto it = DrawFns().find(raw->Handle());
            if (it == DrawFns().end()) return;
            PainterDrawing d;
            d.p = &p;
            d.font = raw->Style().font;
            d.fontSize = raw->Style().fontSize > 0 ? raw->Style().fontSize : 13.0f;
            d.scale = raw->GetPanel() ? raw->GetPanel()->scale : 1.0f;
            it->second(d);
        };
        x->RegisterCallback(EventType::PointerDown, [raw](Event& ev) { if (ev.button == 0) raw->userJson["changed"] = true; });
        return x;
    });
    if (size.x > 0) e->SetStyle("width", Px(size.x));
    else e->SetStyle("flex-grow", "1");
    e->SetStyle("height", Px(std::max(size.y, 1.0f)));
    DrawFns()[e->Handle()] = draw;
    e->MarkDirtyRepaint();
    bool c = imtk::Changed(e);
    if (clicked) *clicked = c;
}

bool MaskField(const char* label, int& mask, const std::vector<std::string>& names, const std::string& preview) {
    if (!Active()) {
        bool changed = false;
        if (ImGui::BeginCombo(label, preview.c_str())) {
            if (ImGui::Selectable("Nothing", mask == 0)) { mask = 0; changed = true; }
            if (ImGui::Selectable("Everything", mask == -1)) { mask = -1; changed = true; }
            ImGui::Separator();
            for (int i = 0; i < (int)names.size() && i < 32; ++i) {
                if (names[(size_t)i].empty()) continue;
                bool bit = ((mask >> i) & 1) != 0;
                std::string l = std::to_string(i) + ": " + names[(size_t)i];
                if (ImGui::Checkbox(l.c_str(), &bit)) {
                    mask = bit ? (int)((unsigned)mask | (1u << i)) : (int)((unsigned)mask & ~(1u << i));
                    changed = true;
                }
            }
            ImGui::EndCombo();
        }
        return changed;
    }
    VisualElement* f = MenuField(KMask, label, Display(label), preview, nullptr);
    f->AddClass("imtk-mask");
    bool changed = false;
    if (imtk::Changed(f)) {
        int m = f->userJson.value("mask", mask);
        if (m != mask) { mask = m; changed = true; }
    }
    // The menu: Nothing, Everything, then one checkable entry per named bit.
    std::vector<MenuItem> items;
    int cur = mask;
    auto set = [f](int m) { f->userJson["mask"] = m; f->userJson["changed"] = true; };
    MenuItem none;
    none.text = "Nothing";
    none.checked = cur == 0;
    none.action = [set] { set(0); };
    items.push_back(none);
    MenuItem all;
    all.text = "Everything";
    all.checked = cur == -1;
    all.action = [set] { set(-1); };
    items.push_back(all);
    MenuItem sep;
    sep.separator = true;
    items.push_back(sep);
    for (int i = 0; i < (int)names.size() && i < 32; ++i) {
        if (names[(size_t)i].empty()) continue;
        MenuItem it;
        it.text = std::to_string(i) + ": " + names[(size_t)i];
        it.checked = ((cur >> i) & 1) != 0;
        it.action = [set, cur, i] { set(((cur >> i) & 1) ? (int)((unsigned)cur & ~(1u << i)) : (int)((unsigned)cur | (1u << i))); };
        items.push_back(it);
    }
    ComboMenus()[f->Handle()] = std::move(items);
    return changed;
}

bool ObjectPicker(const char* label, Json& value, const std::function<std::vector<std::pair<std::string, Json>>()>& choices,
                  const std::function<std::string(const Json&)>& describe, const std::function<Json(const Json&)>& acceptDrop) {
    if (!Active()) return false;
    std::string d = Display(label);
    auto* of = Take<ObjectField>(KObject, label, [d] {
        auto x = std::make_unique<ObjectField>();
        if (d.empty()) x->AddClass("sg-nolabel");
        else x->SetLabel(d);
        return x;
    });
    of->choices = choices;
    of->describe = describe;
    of->acceptDrop = acceptDrop;
    imtk::Watch(of);
    if (imtk::Changed(of)) {
        value = of->GetValueJson();
        return true;
    }
    if (of->GetValueJson() != value) of->SetValueJson(value, false);
    else of->Refresh();
    return false;
}

}  // namespace ui
}  // namespace prism::editor
