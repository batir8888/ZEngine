// Prism Engine editor — form builder and window wrapper for editor windows made with UI Toolkit.
#include "UITKForm.h"

#include <algorithm>
#include <cmath>

#include "UIToolkitHost.h"

namespace prism::editor {

using namespace uitk;

namespace {
const char* kFormUss = R"USS(
.ed-window { flex-grow: 1; }
.ed-scroll { flex-grow: 1; }
.ed-scroll > .unity-scroll-view__viewport > .unity-scroll-view__content-container { padding: 3px 4px 12px 2px; }
.ed-window .unity-base-field__label { width: 42%; min-width: 110px; max-width: 280px; }
.ed-window .unity-composite-field__field > .unity-base-field__label { width: auto; min-width: 12px; max-width: 40px; }
.ed-window .unity-toggle--no-label .unity-toggle__input { flex-grow: 0; }
.ed-section { margin: 1px 0 3px 0; }
.ed-section > .unity-foldout__toggle {
    background-color: #3E3E3E; margin: 0; padding: 0 2px; min-height: 20px; border-top-width: 1px; border-bottom-width: 1px; border-color: #1A1A1A;
}
.ed-section > .unity-foldout__toggle:hover { background-color: #474747; }
.ed-section > .unity-foldout__content { margin-left: 8px; padding: 3px 0 2px 0; }
.ed-row { flex-direction: row; align-items: center; flex-shrink: 0; margin: 1px 0; }
.ed-row > .unity-base-field { flex-grow: 1; }
.ed-row > .unity-base-field, .ed-footer > .unity-base-field, .ed-toolbar > .unity-base-field { flex-shrink: 1; min-width: 40px; }
.ed-row > .unity-button, .ed-footer > .unity-button, .ed-toolbar > .unity-button { flex-shrink: 0; }
.ed-row > .unity-button { margin: 1px 2px; }
.ed-toolbar {
    flex-direction: row; align-items: center; padding: 1px 3px; border-bottom-width: 1px; border-color: #232323;
    flex-shrink: 0; background-color: #3C3C3C; flex-wrap: wrap; min-height: 21px;
}
.ed-toolbar .unity-button { min-height: 18px; margin: 1px 2px; padding: 0 8px; }
.ed-toolbar .unity-base-field { margin: 1px 3px; }
.ed-toolbar .unity-base-field__label { width: auto; min-width: 0; max-width: none; }
.ed-toolbar .unity-toggle__input { flex-grow: 0; }
.ed-tool-toggle { margin: 1px 2px; }
.ed-tool-toggle .unity-toggle__checkmark { width: 0; height: 0; border-width: 0; margin: 0; }
.ed-tool-toggle .unity-toggle__input {
    background-color: var(--button); border-radius: 3px; padding: 0 8px; min-height: 18px; border-width: 1px; border-color: #232323;
}
.ed-tool-toggle .unity-toggle__input:hover { background-color: var(--button-hover); }
.ed-tool-toggle:checked .unity-toggle__input { background-color: var(--button-pressed); }
.ed-tool-toggle .unity-toggle__text { margin: 0; padding: 0; }
.ed-flex { flex-grow: 1; }
.ed-popup { background-color: var(--menu); border-width: 1px; border-color: var(--border); border-radius: 3px; padding: 6px; }
.ed-block { flex-shrink: 0; }
.ed-note { color: #8A8A8A; white-space: normal; padding: 2px 4px; }
.ed-header { -unity-font-style: bold; padding: 4px 4px 2px 4px; }
.ed-info { flex-direction: row; align-items: center; margin: 1px 3px; min-height: 18px; flex-shrink: 0; }
.ed-info__label { width: 42%; min-width: 110px; max-width: 280px; padding: 0 4px 0 2px; color: #B8B8B8; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-info__value { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-split { flex-direction: row; flex-grow: 1; }
.ed-side { width: 220px; flex-shrink: 0; border-right-width: 1px; border-color: #232323; }
.ed-main { flex-grow: 1; flex-shrink: 1; }
.ed-list { flex-grow: 1; }
.ed-list-row { flex-direction: row; align-items: center; flex-grow: 1; padding-right: 4px; }
.ed-cell { padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 0; }
.ed-cell--grow { flex-grow: 1; flex-shrink: 1; }
.ed-cell--right { -unity-text-align: middle-right; }
.ed-cell--dim { color: #8A8A8A; }
.ed-table-header { flex-direction: row; align-items: center; background-color: #3E3E3E; border-bottom-width: 1px; border-color: #232323; min-height: 20px; flex-shrink: 0; padding: 0 14px 0 4px; margin: 0; }
.ed-toolbar .unity-dropdown-field { min-width: 160px; }
.ed-table-header .ed-cell { -unity-font-style: bold; color: #C8C8C8; }
.ed-ok { color: #7BD88F; }
.ed-warn { color: #FFD966; }
.ed-error { color: #FF7B76; }
.ed-mini { min-height: 18px; padding: 0 6px; margin: 0 2px; }
.ed-footer { flex-direction: row; align-items: center; padding: 4px; border-top-width: 1px; border-color: #232323; flex-shrink: 0; }
.ed-matrix-head, .ed-matrix-row { flex-direction: row; align-items: center; flex-shrink: 0; }
.ed-matrix-name { width: 120px; flex-shrink: 0; padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ed-matrix-col { width: 58px; flex-shrink: 0; font-size: 10.5px; color: #A8A8A8; padding: 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; -unity-text-align: middle-center; }
.ed-window .ed-matrix-cell { width: 58px; flex-grow: 0; margin: 0; justify-content: center; }
.ed-matrix-cell .unity-toggle__input { flex-grow: 0; }
.ed-footer .unity-button { min-height: 20px; padding: 0 12px; }
.prism-object-field__input {
    flex-direction: row; align-items: center; background-color: var(--input); border-width: 1px; border-color: var(--input-border);
    border-radius: 3px; padding: 0 0 0 5px; min-height: 18px;
}
.prism-object-field__input:hover { border-color: var(--input-hover); }
.prism-object-field--drop .prism-object-field__input { border-color: var(--focus); background-color: #2A3A55; }
.prism-object-field__value { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
.prism-object-field__value--none { color: #8A8A8A; }
.prism-object-field__picker { width: 20px; height: 18px; flex-shrink: 0; border-left-width: 1px; border-color: var(--input-border); }
.prism-object-field__picker:hover { background-color: var(--button-hover); }
.prism-search-popup { background-color: var(--menu); border-width: 1px; border-color: var(--border); border-radius: 3px; padding: 4px; }
.prism-search-popup .unity-text-field { margin: 0 0 4px 0; }
.prism-search-popup .unity-list-view { height: 220px; }
)USS";

// Adds space-separated classes.
void AddClasses(VisualElement* e, const std::string& cls) {
    size_t i = 0;
    while (i < cls.size()) {
        size_t j = cls.find(' ', i);
        if (j == std::string::npos) j = cls.size();
        if (j > i) e->AddClass(cls.substr(i, j - i));
        i = j + 1;
    }
}

double ClampD(double v, double lo, double hi) { return std::min(hi, std::max(lo, v)); }
}  // namespace

// Searchable list popup in the panel overlay.
void ShowSearchPopup(Panel& panel, Vec2 pos, float width, std::vector<std::pair<std::string, Json>> items, std::function<void(const Json&)> pick) {
    auto layer = std::make_unique<VisualElement>();
    layer->AddClass("unity-menu-layer");
    layer->SetInlineStyle("position: absolute; left: 0; top: 0; right: 0; bottom: 0");
    Panel* pp = &panel;
    layer->RegisterCallback(EventType::PointerDown, [pp](Event& e) { if (e.target == e.currentTarget) { CloseMenus(*pp); e.StopPropagation(); } });
    auto box = std::make_unique<VisualElement>();
    box->AddClass("prism-search-popup");
    Rect area = panel.PopupArea();
    float w = std::max(width, 220.0f), h = 262;
    float x = std::max(area.x, std::min(pos.x, area.Right() - w)), y = pos.y + h > area.Bottom() ? std::max(area.y, pos.y - h - 22) : pos.y;
    char b[160];
    std::snprintf(b, sizeof(b), "position: absolute; left: %gpx; top: %gpx; width: %gpx", x, y, w);
    box->SetInlineStyle(b);
    auto* filter = static_cast<TextField*>(box->HierarchyAdd(std::make_unique<TextField>()));
    filter->input->placeholder = "Search";
    auto* list = static_cast<ListView*>(box->HierarchyAdd(std::make_unique<ListView>()));
    auto shown = std::make_shared<std::vector<int>>();
    auto all = std::make_shared<std::vector<std::pair<std::string, Json>>>(std::move(items));
    auto refilter = [shown, all, list, filter] {
        shown->clear();
        std::string f = filter->Value();
        std::transform(f.begin(), f.end(), f.begin(), ::tolower);
        for (int i = 0; i < (int)all->size(); ++i) {
            std::string l = (*all)[(size_t)i].first;
            std::transform(l.begin(), l.end(), l.begin(), ::tolower);
            if (f.empty() || l.find(f) != std::string::npos) shown->push_back(i);
        }
        list->SetItemCount((int)shown->size());
        list->SetSelection(shown->empty() ? std::vector<int>{} : std::vector<int>{0}, false);
    };
    list->bindItem = [shown, all](VisualElement* e, int i) { static_cast<Label*>(e)->SetText((*all)[(size_t)(*shown)[(size_t)i]].first); };
    auto choose = [pp, shown, all, pick](const std::vector<int>& sel) {
        if (sel.empty()) return;
        Json v = (*all)[(size_t)(*shown)[(size_t)sel[0]]].second;
        CloseMenus(*pp);
        if (pick) pick(v);
    };
    list->onItemsChosen = choose;
    list->RegisterCallback(EventType::Click, [list, choose](Event&) { choose(list->SelectedIndices()); });
    filter->RegisterCallback(EventType::Change, [refilter](Event& e) { e.StopPropagation(); refilter(); });
    filter->RegisterCallback(EventType::KeyDown, [list, choose, pp](Event& e) {
        if (e.key == Key::Enter) { choose(list->SelectedIndices()); e.PreventDefault(); e.StopPropagation(); }
        if (e.key == Key::Escape) { CloseMenus(*pp); e.PreventDefault(); e.StopPropagation(); }
        if (e.key == Key::Down || e.key == Key::Up) {
            int n = list->itemCount, cur = list->SelectedIndex();
            if (n > 0) {
                int next = std::clamp(cur + (e.key == Key::Down ? 1 : -1), 0, n - 1);
                list->SetSelection({next}, false);
                list->ScrollToItem(next);
            }
            e.PreventDefault();
            e.StopPropagation();
        }
    }, true);
    layer->HierarchyAdd(std::move(box));
    panel.Overlay()->HierarchyAdd(std::move(layer));
    refilter();
    filter->input->Focus();
}

void ObjectField::HandleEvent(Event& e) {
    if (e.currentTarget != this) return;
    if (e.type == EventType::PointerDown && e.button == 0 && (e.target == picker || picker->IsAncestorOf(e.target)) && GetPanel()) {
        Rect wb = inputElement->WorldBound();
        std::vector<std::pair<std::string, Json>> items{{"None", Json()}};
        if (choices) for (auto& c : choices()) items.push_back(c);
        ShowSearchPopup(*GetPanel(), {wb.x, wb.Bottom() + 1}, wb.w, std::move(items), [this](const Json& v) { SetValueJson(v, true); });
        e.StopPropagation();
    } else if (e.type == EventType::PointerDown && e.button == 0 && (e.target == inputElement || inputElement->IsAncestorOf(e.target))) {
        if (ping) ping(value_);
        e.StopPropagation();
    } else if (e.type == EventType::DragUpdated) {
        bool ok = acceptDrop && !acceptDrop(e.newValue).is_null();
        EnableClass("prism-object-field--drop", ok);
        if (GetPanel()) {
            // Clear the highlight shortly after the drag leaves.
            Schedule([this] { RemoveClass("prism-object-field--drop"); }, 120);
        }
    } else if (e.type == EventType::DragPerform) {
        RemoveClass("prism-object-field--drop");
        Json v = acceptDrop ? acceptDrop(e.newValue) : Json();
        if (!v.is_null()) SetValueJson(v, true);
        e.StopPropagation();
    }
}

std::shared_ptr<StyleSheet> FormSheet() {
    static std::shared_ptr<StyleSheet> sheet = StyleSheet::Parse(kFormUss, "builtin:editor-forms.uss");
    return sheet;
}

UITKForm::UITKForm(VisualElement* root) : root_(root) { stack_.push_back(root); }

bool UITKForm::Editing(VisualElement* e) {
    Panel* p = e ? e->GetPanel() : nullptr;
    if (!p) return false;
    VisualElement* f = p->Focused();
    VisualElement* c = p->PointerCapture();
    return (f && (f == e || e->IsAncestorOf(f))) || (c && (c == e || e->IsAncestorOf(c)));
}

// ------------------------------------------------------------------ structure
Foldout* UITKForm::BeginSection(const std::string& title, bool open) {
    auto* f = Add<Foldout>(title);
    f->AddClass("ed-section");
    f->SetValue(open, false);
    stack_.push_back(f);
    return f;
}

VisualElement* UITKForm::BeginRow(const std::string& cls) {
    auto* r = Add<VisualElement>();
    r->AddClass("ed-row");
    AddClasses(r, cls);
    stack_.push_back(r);
    return r;
}

VisualElement* UITKForm::BeginToolbar() {
    auto* r = Add<VisualElement>();
    r->AddClass("ed-toolbar");
    stack_.push_back(r);
    return r;
}

VisualElement* UITKForm::BeginBox(const std::string& cls) {
    auto* r = Add<VisualElement>();
    AddClasses(r, cls);
    stack_.push_back(r);
    return r;
}

ScrollView* UITKForm::BeginScroll(const std::string& cls) {
    auto* s = Add<ScrollView>();
    s->AddClass("ed-scroll");
    AddClasses(s, cls);
    stack_.push_back(s);
    return s;
}

void UITKForm::End() {
    if (stack_.size() > 1) stack_.pop_back();
}

// ------------------------------------------------------------------ decorations
Label* UITKForm::Text(const std::string& text, const std::string& cls) {
    auto* l = Add<Label>(text);
    AddClasses(l, cls);
    return l;
}

Label* UITKForm::Dyn(std::function<std::string()> text, const std::string& cls) {
    auto* l = Text(text(), cls);
    syncers_.push_back([l, text] {
        std::string t = text();
        if (t != l->Text()) l->SetText(t);
    });
    return l;
}

Label* UITKForm::Info(const std::string& label, std::function<std::string()> value) {
    auto* row = Add<VisualElement>();
    row->AddClass("ed-info");
    row->AddNew<Label>(label)->AddClass("ed-info__label");
    auto* v = row->AddNew<Label>(value());
    v->AddClass("ed-info__value");
    syncers_.push_back([v, value] {
        std::string t = value();
        if (t != v->Text()) v->SetText(t);
    });
    last_ = row;
    return v;
}

HelpBox* UITKForm::Help(const std::string& text, int type) { return Add<HelpBox>(text, (HelpBox::Type)type); }

Button* UITKForm::Btn(const std::string& text, std::function<void()> click, const std::string& cls) {
    auto* b = Add<Button>(text, std::move(click));
    AddClasses(b, cls);
    return b;
}

Toggle* UITKForm::ToolToggle(const std::string& text, std::function<bool()> get, std::function<void(bool)> set) {
    auto* t = Add<Toggle>();
    t->AddClass("ed-tool-toggle");
    t->AddClass("unity-toggle--no-label");
    t->SetText(text);
    t->SetValue(get(), false);
    t->RegisterCallback(EventType::Change, [t, set](Event& e) { if (e.target == t) set(t->Value()); });
    syncers_.push_back([t, get] { if (t->Value() != get()) t->SetValue(get(), false); });
    return t;
}

VisualElement* UITKForm::Space(float px) {
    auto* s = Add<VisualElement>();
    char b[64];
    std::snprintf(b, sizeof(b), "width: %gpx; height: %gpx; flex-shrink: 0", px, px);
    s->SetInlineStyle(b);
    return s;
}

VisualElement* UITKForm::Flex() {
    auto* s = Add<VisualElement>();
    s->AddClass("ed-flex");
    return s;
}

IMGUIContainer* UITKForm::Imgui(std::function<void()> gui) { return Add<IMGUIContainer>(std::move(gui)); }

// ------------------------------------------------------------------ bound fields
Toggle* UITKForm::Bool(const std::string& label, std::function<bool()> get, std::function<void(bool)> set) {
    auto* t = Add<Toggle>();
    if (label.empty()) t->AddClass("unity-toggle--no-label");
    else t->SetLabel(label);
    t->SetValue(get(), false);
    t->RegisterCallback(EventType::Change, [t, set](Event& e) { if (e.target == t) set(t->Value()); });
    syncers_.push_back([t, get] { if (!Editing(t) && t->Value() != get()) t->SetValue(get(), false); });
    return t;
}

Toggle* UITKForm::Bool(const std::string& label, bool& v, std::function<void()> changed) {
    bool* p = &v;
    return Bool(label, [p] { return *p; }, [p, changed](bool x) { *p = x; if (changed) changed(); });
}

NumericField* UITKForm::Number(const std::string& label, bool integer, std::function<double()> get, std::function<void(double)> set) {
    auto* f = Add<NumericField>(integer);
    if (!label.empty()) f->SetLabel(label);
    f->SetValue(get(), false);
    f->RegisterCallback(EventType::Change, [f, set](Event& e) { if (e.target == f) set(f->Value()); });
    syncers_.push_back([f, get] {
        double v = get();
        if (!Editing(f) && v != f->Value()) f->SetValue(v, false);
    });
    return f;
}

NumericField* UITKForm::Float(const std::string& label, float& v, std::function<void()> changed, float lo, float hi) {
    float* p = &v;
    return Number(label, false, [p] { return (double)*p; }, [p, changed, lo, hi](double x) {
        *p = (float)ClampD(x, lo, hi);
        if (changed) changed();
    });
}

NumericField* UITKForm::Int(const std::string& label, int& v, std::function<void()> changed, int lo, int hi) {
    int* p = &v;
    return Number(label, true, [p] { return (double)*p; }, [p, changed, lo, hi](double x) {
        *p = (int)ClampD(std::round(x), lo, hi);
        if (changed) changed();
    });
}

Slider* UITKForm::Range(const std::string& label, float lo, float hi, std::function<float()> get, std::function<void(float)> set, bool integer) {
    auto* s = Add<Slider>(integer);
    if (!label.empty()) s->SetLabel(label);
    s->lowValue = lo;
    s->highValue = hi;
    s->ShowInputField(true);
    s->SetValue(get(), false);
    s->RegisterCallback(EventType::Change, [s, set](Event& e) { if (e.target == s) set(s->Value()); });
    syncers_.push_back([s, get] {
        float v = get();
        if (!Editing(s) && v != s->Value()) s->SetValue(v, false);
    });
    return s;
}

Slider* UITKForm::Range(const std::string& label, float& v, float lo, float hi, std::function<void()> changed) {
    float* p = &v;
    return Range(label, lo, hi, [p] { return *p; }, [p, changed](float x) { *p = x; if (changed) changed(); });
}

Slider* UITKForm::RangeInt(const std::string& label, int& v, int lo, int hi, std::function<void()> changed) {
    int* p = &v;
    return Range(label, (float)lo, (float)hi, [p] { return (float)*p; },
                 [p, changed](float x) { *p = (int)std::lround(x); if (changed) changed(); }, true);
}

DropdownField* UITKForm::Choice(const std::string& label, std::function<std::vector<std::string>()> choices, std::function<int()> get,
                                std::function<void(int)> set) {
    auto* d = Add<DropdownField>();
    if (!label.empty()) d->SetLabel(label);
    d->choices = choices();
    d->SetIndex(get(), false);
    d->RegisterCallback(EventType::Change, [d, set](Event& e) { if (e.target == d) set(d->Index()); });
    syncers_.push_back([d, choices, get] {
        if (Editing(d)) return;
        std::vector<std::string> c = choices();
        int i = get();
        if (c != d->choices) { d->choices = std::move(c); d->SetIndex(-1, false); }
        if (i != d->Index()) d->SetIndex(i, false);
        if (d->Index() < 0 && d->textElement->Text().empty()) d->textElement->SetText("(none)");
    });
    return d;
}

DropdownField* UITKForm::Choice(const std::string& label, std::vector<std::string> choices, int& v, std::function<void()> changed) {
    int* p = &v;
    auto* d = Add<DropdownField>(label, std::move(choices), v);
    d->RegisterCallback(EventType::Change, [d, p, changed](Event& e) {
        if (e.target != d) return;
        *p = d->Index();
        if (changed) changed();
    });
    syncers_.push_back([d, p] { if (!Editing(d) && d->Index() != *p) d->SetIndex(*p, false); });
    return d;
}

TextField* UITKForm::TextIn(const std::string& label, std::function<std::string()> get, std::function<void(const std::string&)> set, bool delayed) {
    auto* t = Add<TextField>();
    if (!label.empty()) t->SetLabel(label);
    t->isDelayed = delayed;
    t->SetValue(get(), false);
    t->RegisterCallback(EventType::Change, [t, set](Event& e) { if (e.target == t) set(t->Value()); });
    syncers_.push_back([t, get] {
        if (Editing(t)) return;
        std::string v = get();
        if (v != t->Value()) t->SetValue(v, false);
    });
    return t;
}

TextField* UITKForm::TextIn(const std::string& label, std::string& v, std::function<void()> changed, bool delayed) {
    std::string* p = &v;
    return TextIn(label, [p] { return *p; }, [p, changed](const std::string& x) { *p = x; if (changed) changed(); }, delayed);
}

VectorField* UITKForm::Vector(const std::string& label, int n, float* v, std::function<void()> changed) {
    return VectorAt(label, n, [v] { return v; }, std::move(changed));
}

VectorField* UITKForm::VectorAt(const std::string& label, int n, std::function<float*()> r, Changed changed) {
    auto* f = Add<VectorField>(n);
    if (!label.empty()) f->SetLabel(label);
    auto value = [r, n] {
        float* v = r();
        Json a = Json::array();
        for (int i = 0; i < n; ++i) a.push_back(v[i]);
        return a;
    };
    f->SetValueJson(value(), false);
    f->RegisterCallback(EventType::Change, [f, r, n, changed](Event& e) {
        if (e.target != f) return;
        Json a = f->GetValueJson();
        float* v = r();
        for (int i = 0; i < n && i < (int)a.size(); ++i) v[i] = a[(size_t)i].get<float>();
        if (changed) changed();
    });
    syncers_.push_back([f, value] {
        if (Editing(f)) return;
        Json a = value();
        if (a != f->GetValueJson()) f->SetValueJson(a, false);
    });
    return f;
}

ColorField* UITKForm::ColorIn(const std::string& label, float* rgba, bool alpha, std::function<void()> changed) {
    return ColorAt(label, [rgba] { return rgba; }, alpha, std::move(changed));
}

ColorField* UITKForm::ColorAt(const std::string& label, std::function<float*()> r, bool alpha, Changed changed) {
    auto* f = Add<ColorField>();
    if (!label.empty()) f->SetLabel(label);
    f->showAlpha = alpha;
    auto value = [r, alpha] {
        float* c = r();
        return Color{c[0], c[1], c[2], alpha ? c[3] : 1.0f};
    };
    f->SetValue(value(), false);
    f->RegisterCallback(EventType::Change, [f, r, alpha, changed](Event& e) {
        if (e.target != f) return;
        Color c = f->Value();
        float* v = r();
        v[0] = c.r; v[1] = c.g; v[2] = c.b;
        if (alpha) v[3] = c.a;
        if (changed) changed();
    });
    syncers_.push_back([f, value] {
        Color c = value(), cur = f->Value();
        if (!Editing(f) && (c.r != cur.r || c.g != cur.g || c.b != cur.b || c.a != cur.a)) f->SetValue(c, false);
    });
    return f;
}

Toggle* UITKForm::BoolAt(const std::string& label, std::function<bool&()> r, Changed changed) {
    return Bool(label, [r] { return r(); }, [r, changed](bool x) { r() = x; if (changed) changed(); });
}

NumericField* UITKForm::FloatAt(const std::string& label, std::function<float&()> r, Changed changed, float lo, float hi) {
    return Number(label, false, [r] { return (double)r(); }, [r, changed, lo, hi](double x) {
        r() = (float)ClampD(x, lo, hi);
        if (changed) changed();
    });
}

NumericField* UITKForm::IntAt(const std::string& label, std::function<int&()> r, Changed changed, int lo, int hi) {
    return Number(label, true, [r] { return (double)r(); }, [r, changed, lo, hi](double x) {
        r() = (int)ClampD(std::round(x), lo, hi);
        if (changed) changed();
    });
}

Slider* UITKForm::RangeAt(const std::string& label, std::function<float&()> r, float lo, float hi, Changed changed) {
    return Range(label, lo, hi, [r] { return r(); }, [r, changed](float x) { r() = x; if (changed) changed(); });
}

Slider* UITKForm::RangeIntAt(const std::string& label, std::function<int&()> r, int lo, int hi, Changed changed) {
    return Range(label, (float)lo, (float)hi, [r] { return (float)r(); },
                 [r, changed](float x) { r() = (int)std::lround(x); if (changed) changed(); }, true);
}

DropdownField* UITKForm::ChoiceAt(const std::string& label, std::vector<std::string> choices, std::function<int&()> r, Changed changed) {
    auto c = std::make_shared<std::vector<std::string>>(std::move(choices));
    return Choice(label, [c] { return *c; }, [r] { return r(); }, [r, changed](int i) { r() = i; if (changed) changed(); });
}

TextField* UITKForm::TextAt(const std::string& label, std::function<std::string&()> r, Changed changed, bool delayed) {
    return TextIn(label, [r] { return r(); }, [r, changed](const std::string& x) { r() = x; if (changed) changed(); }, delayed);
}

ProgressBar* UITKForm::Progress(std::function<float()> value01, std::function<std::string()> title) {
    auto* p = Add<ProgressBar>();
    p->lowValue = 0;
    p->highValue = 1;
    syncers_.push_back([p, value01, title] {
        float v = value01();
        if (v != p->Value()) p->SetValue(v);
        if (title) {
            std::string t = title();
            if (t != p->title->Text()) p->SetTitle(t);
        }
    });
    return p;
}

ListView* UITKForm::List(std::function<int()> count, std::function<std::unique_ptr<VisualElement>()> makeRow,
                         std::function<void(VisualElement*, int)> bindRow, const std::string& cls) {
    auto* list = Add<ListView>();
    AddClasses(list, cls);
    list->fixedItemHeight = 20;   // editor list rows (Unity's density)
    list->makeItem = std::move(makeRow);
    list->bindItem = [bindRow](VisualElement* row, int i) {
        row->userJson["i"] = i;
        bindRow(row, i);
    };
    list->SetItemCount(count());
    syncers_.push_back([list, count] {
        int n = count();
        if (n != list->itemCount) list->SetItemCount(n);
        else list->RefreshItems();
    });
    return list;
}

int UITKForm::RowIndex(VisualElement* e) {
    for (; e; e = e->Parent())
        if (e->userJson.is_object() && e->userJson.contains("i")) return e->userJson["i"].get<int>();
    return -1;
}

// ------------------------------------------------------------------ conditions and blocks
void UITKForm::ShowIf(VisualElement* e, std::function<bool()> pred) {
    auto state = std::make_shared<int>(-1);
    auto apply = [e, pred, state] {
        int show = pred() ? 1 : 0;
        if (show == *state) return;
        *state = show;
        e->SetStyle("display", show ? "" : "none");
    };
    apply();
    syncers_.push_back(apply);
}

void UITKForm::EnableIf(VisualElement* e, std::function<bool()> pred) {
    e->SetEnabled(pred());
    syncers_.push_back([e, pred] {
        bool on = pred();
        if (on != e->enabledSelf) e->SetEnabled(on);
    });
}

VisualElement* UITKForm::Rebuilding(std::function<std::string()> key, std::function<void(UITKForm&)> build, const std::string& cls) {
    auto* c = Add<VisualElement>();
    c->AddClass("ed-block");
    AddClasses(c, cls);
    auto b = std::make_unique<Block>();
    b->container = c;
    b->key = std::move(key);
    b->build = std::move(build);
    blocks_.push_back(std::move(b));
    Sync();   // builds it now so the layout is complete on the first frame
    return c;
}

void UITKForm::Sync() {
    for (auto& s : syncers_) s();
    for (auto& b : blocks_) {
        std::string k = b->key();
        if (!b->built || k != b->last) {
            // Keep the text being typed: a block whose field has focus is rebuilt once editing ends.
            if (b->built && Editing(b->container)) continue;
            b->container->Clear();
            b->form = std::make_unique<UITKForm>(b->container);
            b->build(*b->form);
            b->last = k;
            b->built = true;
        }
        b->form->Sync();
    }
}

// ------------------------------------------------------------------ window
void UITKWindow::Draw(Renderer& renderer, const char* name, const std::function<void(UITKForm&)>& build, const char* uss, float height, float width) {
    if (!host_) {
        host_ = std::make_unique<UIToolkitHost>(renderer, name);
        if (uss) host_->Panel().AddThemeSheet(StyleSheet::Parse(uss, std::string("builtin:") + name + ".uss"));
        host_->Root()->AddClass("ed-window");
        form_ = std::make_unique<UITKForm>(host_->Root());
        build(*form_);
    }
    form_->Sync();
    host_->Draw(name, Vec2(width, height));
}

void UITKWindow::Reset() {
    form_.reset();
    host_.reset();
}

}  // namespace prism::editor
