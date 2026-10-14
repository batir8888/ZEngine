// UI Toolkit smoke test (FR-UIS-02): USS parsing and cascade, flex layout, events, controls, transitions, UXML,
// data binding and painting.
#include <cmath>
#include <map>
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Font.h"
#include "prism/UIToolkitControls.h"

using namespace prism;
using namespace prism::uitk;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static bool Near(float a, float b, float eps = 0.5f) { return std::fabs(a - b) <= eps; }
static bool SameColor(Color a, Color b) { return Near(a.r, b.r, 0.01f) && Near(a.g, b.g, 0.01f) && Near(a.b, b.b, 0.01f) && Near(a.a, b.a, 0.01f); }

static void TestStyles() {
    auto sheet = StyleSheet::Parse(R"(
        /* comment */
        .panel { --accent: #ff0000; color: #00ff00; font-size: 14px; }
        Label { color: blue; }
        .title { color: var(--accent); }
        #main .title { color: rgb(0, 0, 255); }
        .box > .child:hover { background-color: rgba(255, 255, 255, 0.5); }
        .bad { colr: red; }
        .short { margin: 1px 2px 3px; border-radius: 4px; border: 2px #112233; flex: 2; }
    )", "Assets/UI/test.uss");
    CHECK(sheet->rules.size() == 7);
    CHECK(sheet->errors.size() == 1);   // unknown property 'colr'
    CHECK(sheet->rules[3].selectors[0].specificity == 110);

    Panel panel;
    panel.SetSize(400, 300);
    VisualElement* root = panel.Root();
    root->AddStyleSheet(sheet);
    auto* panelEl = root->AddNew<VisualElement>();
    panelEl->AddClass("panel");
    panelEl->name = "main";
    auto* plain = panelEl->AddNew<Label>("plain");
    auto* title = panelEl->AddNew<Label>("title");
    title->AddClass("title");
    auto* other = root->AddNew<Label>("other");
    other->AddClass("title");
    auto* sh = root->AddNew<VisualElement>();
    sh->AddClass("short");
    panel.Update(0);
    CHECK(SameColor(plain->Style().color, {0, 0, 1, 1}));       // type selector beats inherited colour
    CHECK(SameColor(title->Style().color, {0, 0, 1, 1}));       // #main .title (110) beats .title (10)
    CHECK(SameColor(other->Style().color, {0, 0, 1, 1}));       // .title with no --accent outside .panel: var() fallback -> invalid, Label rule stays
    CHECK(Near(plain->Style().fontSize, 14));                    // inherited
    title->SetStyle("color", "#FFFF00");                         // inline wins
    panel.Update(0);
    CHECK(SameColor(title->Style().color, {1, 1, 0, 1}));
    // Shorthands.
    const ComputedStyle& s = sh->Style();
    CHECK(s.margin[1].v == 1 && s.margin[2].v == 2 && s.margin[3].v == 3 && s.margin[0].v == 2);
    CHECK(s.radius[0].v == 4 && s.radius[3].v == 4 && s.borderWidth[2] == 2 && SameColor(s.borderColor[0], {0x11 / 255.0f, 0x22 / 255.0f, 0x33 / 255.0f, 1}));
    CHECK(s.flexGrow == 2 && s.flexBasis.unit == Unit::Percent);
    // Inline declarations parse.
    auto decls = ParseDeclarations("width: 50%; height: 20px; --x: 3");
    CHECK(decls.size() == 3 && decls[0].prop == Prop::Width);
}

static void TestLayout() {
    Panel panel;
    panel.SetSize(300, 200);
    auto* row = panel.Root()->AddNew<VisualElement>();
    row->SetInlineStyle("flex-direction: row; height: 50px; padding: 10px; border-width: 2px; margin: 5px");
    auto* a = row->AddNew<VisualElement>();
    a->SetInlineStyle("flex-grow: 1");
    auto* b = row->AddNew<VisualElement>();
    b->SetInlineStyle("flex-grow: 2");
    auto* c = row->AddNew<VisualElement>();
    c->SetInlineStyle("width: 30px");
    auto* abs = panel.Root()->AddNew<VisualElement>();
    abs->SetInlineStyle("position: absolute; right: 10px; bottom: 10%; width: 25%; height: 20px");
    auto* lbl = panel.Root()->AddNew<Label>("Hello, world");
    panel.Update(0);
    // Row: 300 - 2*5 margin - 2*10 padding - 2*2 border = 266 inner; 266 - 30 = 236 split 1:2.
    CHECK(Near(row->Layout().w, 290) && Near(row->Layout().h, 50) && Near(row->Layout().x, 5));
    CHECK(Near(a->Layout().w, 236.0f / 3) && Near(b->Layout().w, 236.0f * 2 / 3, 1.0f) && Near(c->Layout().w, 30));
    CHECK(Near(a->Layout().x, 12) && Near(a->Layout().h, 26));
    Rect wb = b->WorldBound();
    CHECK(Near(wb.x, 5 + 12 + a->Layout().w, 1.0f));
    CHECK(Near(abs->Layout().x, 300 - 10 - 75) && Near(abs->Layout().y, 200 - 20 - 20));
    CHECK(lbl->Layout().h > 8 && lbl->Layout().w > 50);   // measured text (column stretch gives full width)
    // Wrapping text in a narrow box grows in height.
    auto* narrow = panel.Root()->AddNew<Label>("one two three four five six seven eight nine ten");
    narrow->SetInlineStyle("width: 60px");
    panel.Update(0);
    CHECK(narrow->Layout().h > lbl->Layout().h * 2.5f);
    // Transforms: translate + scale move the world bound, not the layout.
    abs->SetStyle("translate", "5px 7px");
    abs->SetStyle("scale", "2");
    panel.Update(0);
    CHECK(Near(abs->Layout().x, 215));
    Rect tb = abs->WorldBound();
    CHECK(Near(tb.w, 150) && Near(tb.x, 215 + 5 - 37.5f, 1.0f));
    // display: none removes from layout.
    b->SetStyle("display", "none");
    panel.Update(0);
    CHECK(Near(a->Layout().w, 236));
}

static void TestEvents() {
    Panel panel;
    panel.SetSize(300, 200);
    panel.AddThemeSheet(DefaultTheme("dark"));
    std::vector<std::string> order;
    auto* outer = panel.Root()->AddNew<VisualElement>();
    outer->name = "outer";
    outer->SetInlineStyle("width: 200px; height: 100px");
    int clicks = 0;
    auto* btn = outer->AddNew<Button>("Press", [&] { ++clicks; });
    btn->SetInlineStyle("width: 80px; height: 30px");
    outer->RegisterCallback(EventType::PointerDown, [&](Event&) { order.push_back("outer-trickle"); }, true);
    outer->RegisterCallback(EventType::PointerDown, [&](Event&) { order.push_back("outer-bubble"); });
    btn->RegisterCallback(EventType::PointerDown, [&](Event&) { order.push_back("target"); });
    panel.Update(0);
    Vec2 p{20, 10};
    CHECK(panel.Pick(p) == btn);
    panel.PointerMove(p);
    CHECK(btn->PseudoStates() & kHover);
    CHECK(outer->PseudoStates() & kHover);
    Color hoverBg = (panel.Update(0), btn->Style().background);
    panel.PointerDown(p, 0);
    CHECK((order == std::vector<std::string>{"outer-trickle", "target", "outer-bubble"}));
    CHECK(btn->PseudoStates() & kActive);
    CHECK(panel.Focused() == btn);
    panel.PointerUp(p, 0);
    CHECK(clicks == 1);
    // Release outside: no click.
    panel.PointerDown(p, 0);
    panel.PointerUp({250, 150}, 0);
    CHECK(clicks == 1);
    // Keyboard on the focused button.
    panel.KeyDown(Key::Enter, 0);
    CHECK(clicks == 2);
    // Disabled elements ignore input.
    btn->SetEnabled(false);
    panel.PointerDown(p, 0);
    panel.PointerUp(p, 0);
    CHECK(clicks == 2);
    CHECK(btn->PseudoStates() & kDisabled);
    btn->SetEnabled(true);
    // StopPropagation in trickle-down stops the rest.
    order.clear();
    int id = outer->RegisterCallback(EventType::PointerDown, [&](Event& e) { e.StopPropagation(); }, true);
    panel.PointerDown(p, 0);
    panel.PointerUp(p, 0);
    CHECK((order == std::vector<std::string>{"outer-trickle"}));
    outer->UnregisterCallback(id);
    // Leaving the panel clears hover.
    panel.PointerLeftPanel();
    panel.Update(0);
    CHECK(!(btn->PseudoStates() & kHover));
    CHECK(!SameColor(btn->Style().background, hoverBg));
    // Tab moves focus between focusable elements.
    auto* tf = panel.Root()->AddNew<TextField>("Name");
    panel.Update(0);
    panel.SetFocus(btn);
    panel.KeyDown(Key::Tab, 0);
    CHECK(panel.Focused() == tf->input);
}

static void TestTransitions() {
    Panel panel;
    panel.SetSize(100, 100);
    auto sheet = StyleSheet::Parse(".fade { opacity: 1; transition: opacity 1s linear; } .fade.out { opacity: 0; }");
    panel.Root()->AddStyleSheet(sheet);
    auto* e = panel.Root()->AddNew<VisualElement>();
    e->AddClass("fade");
    panel.Update(0);
    CHECK(e->Style().opacity == 1);
    e->AddClass("out");
    panel.Update(0);
    CHECK(Near(e->Style().opacity, 1, 0.01f));
    panel.Update(0.5f);
    CHECK(Near(e->Style().opacity, 0.5f, 0.02f));
    panel.Update(0.6f);
    CHECK(Near(e->Style().opacity, 0, 0.001f));
    // Width transitions re-run layout.
    auto* w = panel.Root()->AddNew<VisualElement>();
    w->SetInlineStyle("width: 10px; height: 5px; transition: width 0.2s linear");
    panel.Update(0);
    w->SetStyle("width", "50px");
    panel.Update(0);
    panel.Update(0.1f);
    CHECK(Near(w->Layout().w, 30, 1.0f));
    panel.Update(0.2f);
    CHECK(Near(w->Layout().w, 50));
}

static void TestControls() {
    Panel panel;
    panel.SetSize(400, 400);
    panel.AddThemeSheet(DefaultTheme("dark"));
    std::string clip;
    panel.getClipboard = [&] { return clip; };
    panel.setClipboard = [&](const std::string& s) { clip = s; };
    auto* tf = panel.Root()->AddNew<TextField>("Name");
    std::vector<std::string> changes;
    tf->RegisterCallback(EventType::Change, [&](Event& e) { changes.push_back(e.newValue.get<std::string>()); });
    auto* tg = panel.Root()->AddNew<Toggle>("Enabled");
    auto* sl = panel.Root()->AddNew<Slider>("Volume", 0.0f, 10.0f);
    auto* fo = panel.Root()->AddNew<Foldout>("Advanced");
    auto* inner = fo->AddNew<Label>("inside");
    auto* num = panel.Root()->AddNew<IntegerField>("Count");
    auto* dd = panel.Root()->AddNew<DropdownField>("Mode", std::vector<std::string>{"Low", "Medium", "High"}, 0);
    panel.Update(0);
    CHECK(inner->GetPanel() == &panel && inner->Parent() == fo->content);

    // Text editing.
    Rect r = tf->input->WorldBound();
    Vec2 at{r.x + 5, r.y + r.h * 0.5f};
    panel.PointerDown(at, 0);
    panel.PointerUp(at, 0);
    CHECK(panel.Focused() == tf->input && panel.WantsTextInput());
    for (char ch : std::string("Hello")) panel.TextInput((uint32_t)ch);
    CHECK(tf->Value() == "Hello" && changes.size() == 5 && changes.back() == "Hello");
    panel.KeyDown(Key::Backspace, 0);
    CHECK(tf->Value() == "Hell");
    panel.KeyDown(Key::A, kCtrl);
    panel.KeyDown(Key::C, kCtrl);
    CHECK(clip == "Hell");
    for (uint32_t ch : {0x41Fu, 0x440u, 0x438u}) panel.TextInput(ch);   // "При" replaces the selection
    CHECK(tf->Value() == "\xD0\x9F\xD1\x80\xD0\xB8");
    panel.KeyDown(Key::Left, 0);
    panel.KeyDown(Key::V, kCtrl);
    CHECK(tf->Value() == "\xD0\x9F\xD1\x80Hell\xD0\xB8");
    // Numeric field: typing parses, focus loss reformats.
    panel.SetFocus(num->input);
    num->input->SelectAll();
    for (char ch : std::string("42")) panel.TextInput((uint32_t)ch);
    CHECK(num->Value() == 42);
    panel.SetFocus(nullptr);
    CHECK(num->input->text == "42");

    // Toggle and foldout.
    Rect tr = tg->checkmark->WorldBound();
    Vec2 tc{tr.x + 3, tr.y + 3};
    panel.PointerDown(tc, 0);
    panel.PointerUp(tc, 0);
    CHECK(tg->Value() && (tg->PseudoStates() & kChecked));
    float before = fo->Layout().h;
    Rect fr = fo->toggle->WorldBound();
    panel.PointerDown({fr.x + 5, fr.y + 5}, 0);
    panel.PointerUp({fr.x + 5, fr.y + 5}, 0);
    panel.Update(0);
    CHECK(!fo->Value() && fo->Layout().h < before);

    // Slider drag to 3/4 of the track.
    Rect sr = sl->inputElement->WorldBound();
    float dw = sl->dragger->Layout().w;
    float x = sr.x + dw * 0.5f + (sr.w - dw) * 0.75f;
    panel.PointerDown({x, sr.y + 8}, 0);
    panel.PointerMove({x, sr.y + 8});
    panel.PointerUp({x, sr.y + 8}, 0);
    CHECK(Near(sl->Value(), 7.5f, 0.1f));
    panel.Update(0);
    CHECK(Near(sl->dragger->WorldBound().x, sr.x + (sr.w - dw) * 0.75f, 1.0f));

    // Dropdown opens a menu in the overlay; choosing an item changes the value and closes it.
    Rect dr = dd->inputElement->WorldBound();
    panel.PointerDown({dr.x + 5, dr.y + 5}, 0);
    panel.PointerUp({dr.x + 5, dr.y + 5}, 0);
    panel.Update(0);
    CHECK(panel.Overlay()->ChildCount() == 1);
    std::vector<VisualElement*> items;
    panel.Overlay()->Query("", "unity-base-dropdown__item", "", items);
    CHECK(items.size() == 3);
    if (items.size() == 3) {
        Rect ir = items[2]->WorldBound();
        panel.PointerMove({ir.x + 10, ir.y + 5});
        panel.PointerDown({ir.x + 10, ir.y + 5}, 0);
        panel.PointerUp({ir.x + 10, ir.y + 5}, 0);
    }
    panel.Update(0);
    CHECK(dd->Value() == "High" && panel.Overlay()->ChildCount() == 0);
}


// A bound Vector3Field edited by typing: the bound source and the field must agree.
static void TestBoundVectorTyping() {
    Panel panel;
    panel.SetSize(300, 100);
    panel.AddThemeSheet(DefaultTheme("dark"));
    auto* vf = panel.Root()->AddNew<VectorField>(3);
    vf->SetLabel("Position");
    vf->bindingPath = "position";
    struct Src : BindingSource {
        Json v = Json::array({-2.0, 0.5, 0.0});
        int sets = 0;
        Json Get(const std::string&) override { return v; }
        bool Set(const std::string&, const Json& n) override { v = n; ++sets; return true; }
    };
    auto src = std::make_shared<Src>();
    panel.Bind(panel.Root(), src);
    panel.Update(0);
    CHECK(vf->fields[0]->input->text == "-2");
    Rect r = vf->fields[0]->input->WorldBound();
    Vec2 at{r.x + 4, r.y + r.h * 0.5f};
    panel.PointerMove(at);
    panel.PointerDown(at, 0);
    panel.PointerUp(at, 0);
    panel.Update(0.016f);
    panel.KeyDown(Key::A, kCtrl);
    panel.Update(0.016f);
    for (char ch : std::string("3.5")) { panel.TextInput((uint32_t)ch); panel.Update(0.016f); }
    panel.KeyDown(Key::Enter, 0);
    panel.Update(0.016f);
    std::printf("typed: text '%s', value %g, source %s, sets %d\n", vf->fields[0]->input->text.c_str(), vf->fields[0]->Value(),
                src->v.dump().c_str(), src->sets);
    CHECK(vf->fields[0]->input->text == "3.5");
    CHECK(Near(src->v[0].get<float>(), 3.5f, 1e-4f));
}


// TreeView: flattening, collapse / expand (arrow and keys), selection by id, reveal.
static void TestTreeView() {
    Panel panel;
    panel.SetSize(300, 200);
    panel.AddThemeSheet(DefaultTheme("dark"));
    // 1 -> {2 -> {4, 5}, 3}; 6 (root siblings 1 and 6)
    std::map<uint64_t, std::vector<uint64_t>> kids = {{0, {1, 6}}, {1, {2, 3}}, {2, {4, 5}}};
    std::map<uint64_t, uint64_t> parent = {{1, 0}, {6, 0}, {2, 1}, {3, 1}, {4, 2}, {5, 2}};
    auto* tree = panel.Root()->AddNew<TreeView>();
    tree->SetInlineStyle("height: 180px");
    tree->children = [&](uint64_t id) { auto it = kids.find(id); return it == kids.end() ? std::vector<uint64_t>{} : it->second; };
    tree->parentOf = [&](uint64_t id) { return parent[id]; };
    tree->bindItem = [](VisualElement* e, uint64_t id, int) { static_cast<Label*>(e)->SetText("node " + std::to_string(id)); };
    std::vector<uint64_t> selected;
    tree->onSelectionChanged = [&](const std::vector<uint64_t>& ids) { selected = ids; };
    tree->Rebuild();
    panel.Update(0);
    CHECK(tree->Rows().size() == 6);
    CHECK(tree->Rows()[1].id == 2 && tree->Rows()[1].depth == 1 && tree->Rows()[1].hasChildren && tree->Rows()[2].id == 4);
    tree->SetExpanded(2, false);
    CHECK(tree->Rows().size() == 4 && !tree->IsExpanded(2));
    // Click the arrow of node 1 to collapse it.
    panel.Update(0);
    VisualElement* row1 = nullptr;
    tree->Visit([&](VisualElement* v) { if (v->HasClass("unity-tree-view__item") && v->userJson.value("id", (uint64_t)0) == 1) row1 = v; });
    CHECK(row1 != nullptr);
    if (row1) {
        Rect ab = row1->ChildAt(0)->WorldBound();
        Vec2 c{ab.x + ab.w * 0.5f, ab.y + ab.h * 0.5f};
        panel.PointerDown(c, 0);
        panel.PointerUp(c, 0);
        CHECK(tree->Rows().size() == 2 && selected.empty());   // the arrow toggles without selecting
        // Click the label to select; Right expands, Left goes back to the parent.
        panel.Update(0);
        Rect lb = row1->ChildAt(1)->WorldBound();
        Vec2 lc{lb.x + 4, lb.y + lb.h * 0.5f};
        panel.PointerDown(lc, 0);
        panel.PointerUp(lc, 0);
        CHECK(selected == std::vector<uint64_t>{1});
        // A selected row keeps its selection colour while hovered.
        panel.PointerMove(lc);
        panel.Update(0);
        CHECK(row1->Parent()->Style().background.a > 0.5f && (row1->Parent()->PseudoStates() & kHover));
        panel.KeyDown(Key::Right, 0);
        CHECK(tree->IsExpanded(1) && tree->Rows().size() == 4);
        panel.KeyDown(Key::Down, 0);
        CHECK(selected == std::vector<uint64_t>{2});
        panel.KeyDown(Key::Left, 0);
        CHECK(selected == std::vector<uint64_t>{1});
    }
    // Reveal a hidden node and select it by id.
    tree->SetExpanded(1, false);
    tree->ExpandTo(5);
    CHECK(tree->IsExpanded(1) && tree->IsExpanded(2) && tree->Rows().size() == 6);
    tree->SetSelectionType(ListView::Multiple);
    tree->SetSelectedIds({5, 6});
    CHECK((tree->SelectedIds() == std::vector<uint64_t>{5, 6}));
}


// Menus: submenus open on hover, keyboard navigation, shortcut column, close callback.
static void TestMenus() {
    Panel panel;
    panel.SetSize(600, 400);
    panel.AddThemeSheet(DefaultTheme("dark"));
    std::string chosen;
    bool closed = false;
    std::vector<MenuItem> items = {
        {"New", [&] { chosen = "New"; }, true, false, false, "Ctrl+N"},
        {"", nullptr, true, false, true},
        {"Create", nullptr},
        {"Off", [&] { chosen = "Off"; }, false},
    };
    items[2].children = {{"Cube", [&] { chosen = "Cube"; }}, {"Sphere", [&] { chosen = "Sphere"; }}};
    VisualElement* menu = ShowMenu(panel, {10, 10}, items);
    OnMenuClosed(menu, [&] { closed = true; });
    panel.Update(0);
    CHECK(menu->ChildCount() == 4);
    VisualElement* create = menu->ChildAt(2);
    Rect cr = create->WorldBound();
    panel.PointerMove({cr.x + 10, cr.y + cr.h * 0.5f});
    panel.Update(0);
    VisualElement* layer = menu->Parent();
    CHECK(layer->ChildCount() == 2);   // the submenu opened beside the row
    if (layer->ChildCount() == 2) {
        VisualElement* sub = layer->ChildAt(1);
        CHECK(sub->WorldBound().x >= cr.Right());
        Rect sr = sub->ChildAt(1)->WorldBound();
        Vec2 c{sr.x + 10, sr.y + sr.h * 0.5f};
        panel.PointerMove(c);
        panel.PointerDown(c, 0);
        panel.PointerUp(c, 0);
        CHECK(chosen == "Sphere");
    }
    panel.Update(0.1f);
    CHECK(panel.Overlay()->ChildCount() == 0 && closed);
    // Keyboard: Down skips the separator and the disabled item, Right opens the submenu, Enter chooses.
    chosen.clear();
    ShowMenu(panel, {10, 10}, items);
    panel.Update(0);
    panel.KeyDown(Key::Down, 0);   // New
    panel.KeyDown(Key::Down, 0);   // Create (separator skipped)
    panel.KeyDown(Key::Right, 0);  // opens Create, Cube is hot
    panel.KeyDown(Key::Enter, 0);
    CHECK(chosen == "Cube");
    panel.Update(0.1f);
    CHECK(panel.Overlay()->ChildCount() == 0);
    // Closing and reopening in one handler keeps the new menu.
    ShowMenu(panel, {10, 10}, items);
    panel.Update(0);
    CloseMenus(panel);
    ShowMenu(panel, {40, 10}, items);
    panel.Update(0.1f);
    CHECK(panel.Overlay()->ChildCount() == 1);
    CloseMenus(panel);
    panel.Update(0.1f);
    // Escape closes without choosing.
    chosen.clear();
    ShowMenu(panel, {10, 10}, items);
    panel.Update(0);
    panel.KeyDown(Key::Escape, 0);
    panel.Update(0.1f);
    CHECK(panel.Overlay()->ChildCount() == 0 && chosen.empty());
}

static void TestScrollAndList() {
    Panel panel;
    panel.SetSize(200, 200);
    panel.AddThemeSheet(DefaultTheme("dark"));
    auto* sv = panel.Root()->AddNew<ScrollView>();
    sv->SetInlineStyle("height: 100px");
    for (int i = 0; i < 20; ++i) sv->AddNew<Label>("row " + std::to_string(i))->SetInlineStyle("height: 20px");
    panel.Update(0);
    CHECK(sv->content->ChildCount() == 20);
    CHECK(Near(sv->MaxOffset().y, 300));
    CHECK(!sv->verticalScroller->Style().displayNone);
    Rect vr = sv->viewport->WorldBound();
    panel.Wheel({vr.x + 10, vr.y + 10}, {0, 3});
    panel.Update(0);
    CHECK(Near(sv->ScrollOffset().y, 54));
    VisualElement* hit = panel.Pick({vr.x + 10, vr.y + 10});
    CHECK(hit && hit->Parent() == sv->content && static_cast<Label*>(hit)->Text() == "row 3");   // 54 + 10 px into 20 px rows

    // Virtualised list.
    auto* lv = panel.Root()->AddNew<ListView>();
    lv->SetInlineStyle("height: 90px");
    lv->fixedItemHeight = 20;
    lv->selectionType = ListView::Multiple;
    int binds = 0;
    lv->bindItem = [&](VisualElement* e, int i) { static_cast<Label*>(e)->SetText("item " + std::to_string(i)); ++binds; };
    lv->SetItemCount(10000);
    panel.Update(0);
    std::vector<VisualElement*> rows;
    lv->scrollView->content->Query("", "unity-list-view__item", "", rows);
    CHECK(rows.size() <= 7 && rows.size() >= 5);
    CHECK(Near(lv->scrollView->MaxOffset().y, 10000 * 20 - lv->scrollView->viewport->Layout().h, 1.0f));
    lv->ScrollToItem(5000);
    panel.Update(0);
    Rect lr = lv->scrollView->viewport->WorldBound();
    VisualElement* last = panel.Pick({lr.x + 10, lr.Bottom() - 5});
    CHECK(last && last->HasClass("unity-label") && static_cast<Label*>(last)->Text() == "item 5000");
    std::vector<int> selected;
    lv->onSelectionChanged = [&](const std::vector<int>& s) { selected = s; };
    panel.PointerDown({lr.x + 10, lr.Bottom() - 5}, 0);
    panel.PointerUp({lr.x + 10, lr.Bottom() - 5}, 0);
    CHECK(selected == std::vector<int>{5000});
    panel.KeyDown(Key::Up, 0);
    CHECK(lv->SelectedIndex() == 4999);
    panel.KeyDown(Key::Down, kShift);
    CHECK(lv->SelectedIndex() == 5000);
    CHECK(binds < 100);
}

static void TestUxmlAndBinding() {
    fs::path project = fs::current_path() / "uitk_smoke";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets" / "UI" / "Parts", ec);
    WriteTextFile(project / "Assets" / "UI" / "Main.uss", ".card { padding: 4px; background-color: #333; } .card Label { color: #ff8800; }");
    WriteTextFile(project / "Assets" / "UI" / "Parts" / "Row.uxml",
                  R"(<ui:UXML xmlns:ui="UnityEngine.UIElements"><ui:Label name="caption" text="Row" /></ui:UXML>)");
    WriteTextFile(project / "Assets" / "UI" / "Main.uxml", R"(<?xml version="1.0" encoding="utf-8"?>
<ui:UXML xmlns:ui="UnityEngine.UIElements" xmlns:uie="UnityEditor.UIElements">
    <ui:Style src="Main.uss" />
    <ui:Template name="Row" src="Parts/Row.uxml" />
    <!-- a comment -->
    <ui:VisualElement name="card" class="card big" style="width: 200px;">
        <ui:Label name="title">Settings &amp; more</ui:Label>
        <ui:TextField name="player" label="Player" binding-path="player.name" />
        <ui:Toggle label="Sound" binding-path="sound" value="true" />
        <ui:Slider label="Speed" low-value="1" high-value="5" value="2" binding-path="speed" />
        <ui:DropdownField label="Quality" choices="Low, High" index="1" />
        <ui:Instance template="Row" name="row1">
            <ui:AttributeOverrides element-name="caption" text="First row" />
        </ui:Instance>
        <ui:Bogus />
    </ui:VisualElement>
</ui:UXML>)");
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    auto doc = VisualTreeAsset::Load("Assets/UI/Main.uxml");
    CHECK(doc && doc->errors.empty() && doc->styleSheets.size() == 1 && doc->templates.count("Row"));
    Panel panel;
    panel.SetSize(400, 400);
    panel.AddThemeSheet(DefaultTheme("dark"));
    VisualElement* first = doc->CloneTree(panel.Root());
    panel.Update(0);
    CHECK(first && first->name == "card" && first->HasClass("big") && Near(first->Layout().w, 200));
    auto* title = panel.Root()->Q<Label>("title");
    CHECK(title && title->Text() == "Settings & more" && SameColor(title->Style().color, {1, 0x88 / 255.0f, 0, 1}));
    auto* caption = panel.Root()->Q<Label>("caption");
    CHECK(caption && caption->Text() == "First row" && caption->Parent()->TypeName() == std::string("TemplateContainer"));
    auto* toggle = panel.Root()->Q<Toggle>();
    CHECK(toggle && toggle->Value());
    auto* dd = panel.Root()->Q<DropdownField>();
    CHECK(dd && dd->Value() == "High");
    CHECK(first->ChildCount() == 7);   // the unknown element becomes a plain VisualElement
    // Round trip: serialize and parse again.
    auto again = VisualTreeAsset::Parse(doc->Serialize(), doc->path);
    CHECK(again->errors.empty() && again->root.children.size() == doc->root.children.size());
    CHECK(again->Serialize() == doc->Serialize());

    // Binding to a JSON source.
    struct Source : BindingSource {
        Json data = {{"player", {{"name", "Ada"}}}, {"sound", false}, {"speed", 4.0}};
        Json Get(const std::string& path) override {
            Json* j = &data;
            size_t i = 0;
            while (i <= path.size()) {
                size_t e = path.find('.', i);
                std::string k = path.substr(i, e == std::string::npos ? std::string::npos : e - i);
                if (!j->contains(k)) return Json();
                j = &(*j)[k];
                if (e == std::string::npos) break;
                i = e + 1;
            }
            return *j;
        }
        bool Set(const std::string& path, const Json& v) override {
            if (path == "player.name") data["player"]["name"] = v;
            else data[path] = v;
            return true;
        }
    };
    auto src = std::make_shared<Source>();
    panel.Bind(first, src);
    panel.Update(0);
    auto* player = panel.Root()->Q<TextField>("player");
    auto* speed = panel.Root()->Q<Slider>();
    CHECK(player->Value() == "Ada" && !toggle->Value() && Near(speed->Value(), 4));
    src->data["speed"] = 2.5;
    panel.Update(0);
    CHECK(Near(speed->Value(), 2.5f, 0.01f));
    toggle->SetValue(true);
    CHECK(src->data["sound"] == true);
    player->SetValue("Grace");
    CHECK(src->data["player"]["name"] == "Grace");

    // Painting produces geometry and text.
    DrawList dl;
    panel.Paint(dl);
    CHECK(!dl.vertices.empty() && !dl.commands.empty());
    bool hasText = false;
    for (auto& c : dl.commands) if (c.texture) hasText = true;
    CHECK(hasText);
    size_t idx = 0;
    for (auto& c : dl.commands) idx += c.indexCount;
    CHECK(idx == dl.indices.size());

    panel.Unbind(first);
    db.SetProjectRoot({});
    fs::remove_all(project, ec);
}

int main(int, char** argv) {
    fs::path exeDir = fs::absolute(argv[0]).parent_path();
    FontLibrary::Get().SetDefaultFont(exeDir / "fonts" / "DefaultFont.ttf");
    TestStyles();
    TestLayout();
    TestEvents();
    TestTransitions();
    TestControls();
    TestScrollAndList();
    TestTreeView();
    TestMenus();
    TestBoundVectorTyping();
    TestUxmlAndBinding();
    if (g_failures == 0) std::printf("ui toolkit smoke test: OK\n");
    else std::printf("ui toolkit smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
