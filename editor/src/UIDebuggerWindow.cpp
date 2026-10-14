// Prism Engine editor — UI Toolkit Debugger (FR-UIS-04), built with UI Toolkit: live panels, the element tree,
// picking elements in other windows, layout / box model, classes, inline style (editable), matched USS rules and
// computed style of the selected element.
#include <set>

#include "EditorApp.h"
#include "DockUITK.h"
#include "UIToolkitHost.h"
#include "prism/Font.h"

namespace prism::editor {

namespace {
using namespace uitk;

const char* kDebuggerUss = R"USS(
.dbg-toolbar { flex-direction: row; align-items: center; padding: 3px; border-bottom-width: 1px; border-color: #1A1A1C; flex-shrink: 0; }
.dbg-toolbar .unity-dropdown-field { flex-grow: 1; }
.dbg-toolbar .unity-dropdown-field .unity-base-field__label { width: 48px; min-width: 48px; }
.dbg-pick--on { background-color: #4770B8; }
.dbg-split { flex-direction: row; flex-grow: 1; }
.dbg-tree { width: 44%; min-width: 160px; border-right-width: 1px; border-color: #1A1A1C; }
.dbg-tree .unity-list-view { flex-grow: 1; }
.dbg-row { flex-direction: row; align-items: center; height: 20px; }
.dbg-arrow { width: 14px; height: 14px; color: #A8A8B0; flex-shrink: 0; }
.dbg-row__label { padding: 0; white-space: nowrap; }
.dbg-details { flex-grow: 1; }
.dbg-details__content { padding: 4px 6px; }
.dbg-title { -unity-font-style: bold; font-size: 15px; padding: 2px 0 4px 0; }
.dbg-line { padding: 0 0 0 2px; white-space: nowrap; }
.dbg-dim { color: #8A8A94; }
.dbg-rule { margin: 2px 0 6px 0; padding: 3px 5px; background-color: #2C2C31; border-radius: 3px; }
.dbg-rule__selector { -unity-font-style: bold; color: #8CC2FF; padding: 0; }
.dbg-boxmodel { height: 150px; margin: 4px 0; }
)USS";

struct Row { uint32_t handle; int depth; bool hasChildren; };

struct DebuggerState {
    Panel* target = nullptr;
    uint32_t selected = 0;
    std::set<uint32_t> expanded;
    std::vector<Row> rows;
    uint64_t version = 0;
    bool rowsDirty = true;
    double lastDetails = -1;
    uint32_t detailsFor = 0;
    std::unordered_map<std::string, bool> folds;
    std::vector<Panel*> panels;
};
DebuggerState g_dbg;

bool PanelAlive(Panel* p) {
    const auto& all = Panel::All();
    return p && std::find(all.begin(), all.end(), p) != all.end();
}

std::string Describe(VisualElement* e) {
    std::string s = e->TypeName();
    if (!e->name.empty()) s += " #" + e->name;
    for (auto& c : e->Classes()) s += " ." + c;
    return s;
}

void Flatten(VisualElement* e, int depth, std::vector<Row>& out) {
    out.push_back({e->Handle(), depth, e->ChildCount() > 0});
    if (!g_dbg.expanded.contains(e->Handle())) return;
    for (int i = 0; i < e->ChildCount(); ++i) Flatten(e->ChildAt(i), depth + 1, out);
}

std::string Num(float v) {
    char b[32];
    std::snprintf(b, sizeof(b), "%g", std::round(v * 100.0f) / 100.0f);
    return b;
}

std::string Len(const uitk::Length& l) {
    switch (l.unit) {
        case Unit::Px: return Num(l.v) + "px";
        case Unit::Percent: return Num(l.v) + "%";
        case Unit::Auto: return "auto";
        case Unit::None: return "none";
        default: return "-";
    }
}

std::string Col(const Color& c) {
    char b[48];
    std::snprintf(b, sizeof(b), "rgba(%d, %d, %d, %.2f)", (int)std::lround(c.r * 255), (int)std::lround(c.g * 255), (int)std::lround(c.b * 255), c.a);
    return b;
}
}  // namespace

void EditorApp::DrawUIToolkitDebugger() {
    ImGui::SetNextWindowPos(ImVec2(520, 90), ImGuiCond_FirstUseEver);
    ImGui::SetNextWindowSize(ImVec2(760, 560), ImGuiCond_FirstUseEver);
    if (!DockBegin("UI Toolkit Debugger", &showUitkDebugger_)) { ImGui::End(); return; }
    bool fresh = !uitkDebugger_;
    if (fresh) {
        uitkDebugger_ = std::make_unique<UIToolkitHost>(renderer_, "UI Toolkit Debugger");
        uitkDebugger_->Panel().AddThemeSheet(StyleSheet::Parse(kDebuggerUss, "builtin:debugger.uss"));
        VisualElement* root = uitkDebugger_->Root();
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("dbg-toolbar");
        auto* panels = bar->AddNew<DropdownField>();
        panels->name = "panels";
        panels->SetLabel("Panel");
        auto* pick = bar->AddNew<Button>("Pick Element");
        pick->name = "pick";
        pick->tooltip = "Click an element in any UI Toolkit window";
        auto* split = root->AddNew<VisualElement>();
        split->AddClass("dbg-split");
        auto* treeBox = split->AddNew<VisualElement>();
        treeBox->AddClass("dbg-tree");
        auto* tree = treeBox->AddNew<ListView>();
        tree->name = "tree";
        tree->fixedItemHeight = 20;
        auto* details = split->AddNew<ScrollView>();
        details->name = "details";
        details->AddClass("dbg-details");
        details->content->AddClass("dbg-details__content");

        panels->RegisterCallback(EventType::Change, [panels](Event&) {
            int i = panels->Index();
            if (i >= 0 && i < (int)g_dbg.panels.size()) {
                g_dbg.target = g_dbg.panels[(size_t)i];
                g_dbg.selected = 0;
                g_dbg.expanded = {g_dbg.target->Root()->Handle()};
                g_dbg.rowsDirty = true;
            }
        });
        pick->clicked = [pick] {
            UIToolkitHost::pickMode = !UIToolkitHost::pickMode;
            pick->EnableClass("dbg-pick--on", UIToolkitHost::pickMode);
        };
        UIToolkitHost::onPick = [pick, tree](Panel* p, VisualElement* e) {
            pick->RemoveClass("dbg-pick--on");
            g_dbg.target = p;
            g_dbg.selected = e->Handle();
            for (VisualElement* a = e->Parent(); a; a = a->Parent()) g_dbg.expanded.insert(a->Handle());
            g_dbg.rowsDirty = true;
            g_dbg.detailsFor = 0;
            (void)tree;
        };
        tree->makeItem = [] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("dbg-row");
            auto* arrow = row->AddNew<VisualElement>();
            arrow->AddClass("dbg-arrow");
            row->AddNew<Label>()->AddClass("dbg-row__label");
            return row;
        };
        tree->bindItem = [](VisualElement* row, int i) {
            if (i >= (int)g_dbg.rows.size()) return;
            const Row& r = g_dbg.rows[(size_t)i];
            VisualElement* e = VisualElement::FromHandle(r.handle);
            row->userJson["handle"] = r.handle;
            char b[32];
            std::snprintf(b, sizeof(b), "%dpx", 4 + r.depth * 12);
            row->SetStyle("padding-left", b);
            VisualElement* arrow = row->ChildAt(0);
            bool open = g_dbg.expanded.contains(r.handle), kids = r.hasChildren;
            arrow->generateVisualContent = [open, kids, arrow](Painter& p, const Rect& rc) {
                if (!kids) return;
                Color c = arrow->Style().color;
                float cx = rc.w * 0.5f, cy = rc.h * 0.5f, s = 3.5f;
                if (open) p.Triangles({{cx - s, cy - s * 0.5f}, {cx + s, cy - s * 0.5f}, {cx, cy + s * 0.7f}}, {0, 1, 2}, c);
                else p.Triangles({{cx - s * 0.5f, cy - s}, {cx + s * 0.7f, cy}, {cx - s * 0.5f, cy + s}}, {0, 1, 2}, c);
            };
            arrow->MarkDirtyRepaint();
            static_cast<Label*>(row->ChildAt(1))->SetText(e ? Describe(e) : "(destroyed)");
        };
        tree->onSelectionChanged = [](const std::vector<int>& sel) {
            if (sel.empty() || sel[0] >= (int)g_dbg.rows.size()) return;
            g_dbg.selected = g_dbg.rows[(size_t)sel[0]].handle;
            g_dbg.detailsFor = 0;
        };
        tree->RegisterCallback(EventType::PointerDown, [](Event& e) {
            // A press on the arrow expands / collapses the row.
            for (VisualElement* a = e.target; a; a = a->Parent()) {
                if (!a->HasClass("dbg-row")) continue;
                uint32_t h = a->userJson.value("handle", 0u);
                VisualElement* arrow = a->ChildAt(0);
                Rect ab = arrow->WorldBound();
                if (h && e.position.x >= ab.x - 2 && e.position.x <= ab.Right() + 2) {
                    if (g_dbg.expanded.contains(h)) g_dbg.expanded.erase(h); else g_dbg.expanded.insert(h);
                    g_dbg.rowsDirty = true;
                }
                break;
            }
        }, true);
    }
    VisualElement* root = uitkDebugger_->Root();
    auto* panels = root->Q<DropdownField>("panels");
    auto* tree = root->Q<ListView>("tree");
    auto* details = root->Q<ScrollView>("details");

    // Panels: every live panel except the debugger's own.
    std::vector<Panel*> live;
    for (Panel* p : Panel::All())
        if (p != &uitkDebugger_->Panel()) live.push_back(p);
    if (live != g_dbg.panels) {
        g_dbg.panels = live;
        panels->choices.clear();
        for (Panel* p : live) panels->choices.push_back(p->debugName.empty() ? std::string("Panel") : p->debugName);
    }
    if (!PanelAlive(g_dbg.target)) {
        g_dbg.target = live.empty() ? nullptr : live[0];
        g_dbg.selected = 0;
        g_dbg.expanded.clear();
        if (g_dbg.target) g_dbg.expanded.insert(g_dbg.target->Root()->Handle());
        g_dbg.rowsDirty = true;
    }
    int ti = (int)(std::find(live.begin(), live.end(), g_dbg.target) - live.begin());
    if (ti < (int)live.size() && panels->Index() != ti) panels->SetIndex(ti, false);

    // Tree rows.
    if (g_dbg.target && (g_dbg.rowsDirty || g_dbg.version != g_dbg.target->StructureVersion())) {
        g_dbg.version = g_dbg.target->StructureVersion();
        g_dbg.rowsDirty = false;
        g_dbg.rows.clear();
        Flatten(g_dbg.target->Root(), 0, g_dbg.rows);
        tree->SetItemCount((int)g_dbg.rows.size());
        tree->RefreshItems();
        int sel = -1;
        for (size_t i = 0; i < g_dbg.rows.size(); ++i) if (g_dbg.rows[i].handle == g_dbg.selected) sel = (int)i;
        tree->SetSelection(sel >= 0 ? std::vector<int>{sel} : std::vector<int>{}, false);
        if (sel >= 0) tree->ScrollToItem(sel);
    }
    VisualElement* sel = VisualElement::FromHandle(g_dbg.selected);
    if (sel && sel->GetPanel() != g_dbg.target) sel = nullptr;
    UIToolkitHost::highlight = sel ? sel->Handle() : 0;

    // Details (rebuilt on selection change and twice a second for live values).
    double now = ImGui::GetTime();
    if (g_dbg.detailsFor != g_dbg.selected || now - g_dbg.lastDetails > 0.5) {
        g_dbg.detailsFor = g_dbg.selected;
        g_dbg.lastDetails = now;
        Vec2 keep = details->ScrollOffset();
        // Keep the inline style editor while it is being edited.
        bool editing = false;
        if (VisualElement* f = uitkDebugger_->Panel().Focused()) editing = details->IsAncestorOf(f);
        if (!editing) {
            details->Clear();
            auto line = [&](VisualElement* parent, const std::string& t, bool dim = false) {
                auto* l = parent->AddNew<Label>(t);
                l->AddClass("dbg-line");
                if (dim) l->AddClass("dbg-dim");
            };
            auto section = [&](const std::string& title) {
                auto* f = details->AddNew<Foldout>(title);
                bool open = !g_dbg.folds.contains(title) || g_dbg.folds[title];
                f->SetValue(open, false);
                f->RegisterCallback(EventType::Change, [title, f](Event& e) { if (e.target == f) g_dbg.folds[title] = f->Value(); });
                return f;
            };
            if (!sel) {
                line(details, g_dbg.target ? "Select an element in the tree, or use Pick Element." : "No UI Toolkit panels are open.", true);
            } else {
                details->AddNew<Label>(Describe(sel))->AddClass("dbg-title");
                const ComputedStyle& s = sel->Style();
                Rect l = sel->Layout(), wb = sel->WorldBound(), cr = sel->ContentRect();
                Foldout* lay = section("Layout");
                line(lay, "layout: x " + Num(l.x) + ", y " + Num(l.y) + ", " + Num(l.w) + " x " + Num(l.h));
                line(lay, "world: x " + Num(wb.x) + ", y " + Num(wb.y) + ", " + Num(wb.w) + " x " + Num(wb.h));
                line(lay, "content: " + Num(cr.w) + " x " + Num(cr.h));
                // Box model: margin, border, padding, content.
                auto* bm = lay->AddNew<VisualElement>();
                bm->AddClass("dbg-boxmodel");
                float m[4], b[4], pd[4];
                for (int i = 0; i < 4; ++i) {
                    m[i] = s.margin[i].Resolve(l.w);
                    b[i] = s.borderWidth[i];
                    pd[i] = s.padding[i].Resolve(l.w);
                }
                std::string size = Num(cr.w) + " x " + Num(cr.h);
                bm->generateVisualContent = [m = std::vector<float>(m, m + 4), b = std::vector<float>(b, b + 4), pd = std::vector<float>(pd, pd + 4), size,
                                             bm](Painter& p, const Rect& r) {
                    const Color fills[4] = {{0.85f, 0.6f, 0.3f, 0.35f}, {0.95f, 0.85f, 0.4f, 0.35f}, {0.45f, 0.75f, 0.45f, 0.35f}, {0.35f, 0.6f, 0.9f, 0.45f}};
                    const char* names[3] = {"margin", "border", "padding"};
                    const std::vector<float>* vals[3] = {&m, &b, &pd};
                    float scale = bm->GetPanel() ? bm->GetPanel()->scale : 1.0f;
                    Rect cur{2, 2, r.w - 4, r.h - 4};
                    auto text = [&](const std::string& t, float x, float y, bool center) {
                        TextLayout tl = LayoutText(t, "", 11, scale, 0, false, TextAnchor::UpperLeft, 0);
                        p.Text(tl, {center ? x - tl.width * 0.5f : x, y - tl.lineHeight * 0.5f}, {0.9f, 0.9f, 0.92f, 1});
                    };
                    for (int k = 0; k < 3; ++k) {
                        p.FillRect(cur, fills[k]);
                        text(names[k], cur.x + 4, cur.y + 8, false);
                        const auto& v = *vals[k];
                        text(Num(v[1]), cur.x + cur.w * 0.5f, cur.y + 8, true);
                        text(Num(v[3]), cur.x + cur.w * 0.5f, cur.Bottom() - 8, true);
                        text(Num(v[0]), cur.x + 12, cur.y + cur.h * 0.5f, true);
                        text(Num(v[2]), cur.Right() - 12, cur.y + cur.h * 0.5f, true);
                        cur = {cur.x + 24, cur.y + 16, std::max(0.0f, cur.w - 48), std::max(0.0f, cur.h - 32)};
                    }
                    p.FillRect(cur, fills[3]);
                    text(size, cur.x + cur.w * 0.5f, cur.y + cur.h * 0.5f, true);
                };
                Foldout* cls = section("Classes and states");
                std::string classes;
                for (auto& c : sel->Classes()) classes += (classes.empty() ? "." : "  .") + c;
                line(cls, classes.empty() ? "(no classes)" : classes, classes.empty());
                std::string ps;
                const std::pair<uint32_t, const char*> kP[] = {{kHover, ":hover"}, {kActive, ":active"}, {kFocus, ":focus"}, {kChecked, ":checked"},
                                                              {kDisabled, ":disabled"}, {kRoot, ":root"}, {kSelected, ":selected"}};
                for (auto& [bit, n] : kP) if (sel->PseudoStates() & bit) ps += std::string(n) + " ";
                line(cls, ps.empty() ? "(no pseudo states)" : ps, ps.empty());
                Foldout* inl = section("Inline style");
                auto* tf = inl->AddNew<TextField>();
                tf->input->multiline = true;
                tf->SetValue(sel->InlineStyleText(), false);
                uint32_t h = sel->Handle();
                tf->RegisterCallback(EventType::Change, [h, tf](Event& e) {
                    if (e.target != tf) return;
                    if (VisualElement* t = VisualElement::FromHandle(h)) t->SetInlineStyle(tf->Value());
                });
                Foldout* rules = section("Matched rules");
                for (const MatchedRule& r : MatchedRules(*sel)) {
                    auto* box = rules->AddNew<VisualElement>();
                    box->AddClass("dbg-rule");
                    box->AddNew<Label>(r.selector)->AddClass("dbg-rule__selector");
                    if (!r.sheet.empty()) line(box, r.sheet + ":" + std::to_string(r.line) + "  (specificity " + std::to_string(r.specificity) + ")", true);
                    for (auto& d : r.declarations) line(box, "  " + d + ";");
                }
                Foldout* comp = section("Computed style");
                static const char* kDir[] = {"row", "row-reverse", "column", "column-reverse"};
                line(comp, std::string("display: ") + (s.displayNone ? "none" : "flex") + "; visibility: " + (s.hidden ? "hidden" : "visible") +
                               "; position: " + (s.absolute ? "absolute" : "relative"));
                line(comp, std::string("flex-direction: ") + kDir[std::min<int>(s.flexDirection, 3)] + "; grow " + Num(s.flexGrow) + ", shrink " +
                               Num(s.flexShrink) + ", basis " + Len(s.flexBasis));
                line(comp, "width: " + Len(s.width) + "; height: " + Len(s.height) + "; min " + Len(s.minWidth) + " x " + Len(s.minHeight) + "; max " +
                               Len(s.maxWidth) + " x " + Len(s.maxHeight));
                line(comp, "margin: " + Len(s.margin[1]) + " " + Len(s.margin[2]) + " " + Len(s.margin[3]) + " " + Len(s.margin[0]));
                line(comp, "padding: " + Len(s.padding[1]) + " " + Len(s.padding[2]) + " " + Len(s.padding[3]) + " " + Len(s.padding[0]));
                line(comp, "border-width: " + Num(s.borderWidth[1]) + " " + Num(s.borderWidth[2]) + " " + Num(s.borderWidth[3]) + " " + Num(s.borderWidth[0]));
                line(comp, "background-color: " + Col(s.background));
                line(comp, "color: " + Col(s.color) + "; font-size: " + Num(s.fontSize) + "px");
                line(comp, "opacity: " + Num(s.opacity) + "; rotate: " + Num(s.rotate) + "deg; scale: " + Num(s.scale.x) + " " + Num(s.scale.y));
                if (!s.backgroundImage.empty()) line(comp, "background-image: " + s.backgroundImage);
                if (s.variables && !s.variables->empty()) {
                    Foldout* vars = section("Variables");
                    std::vector<std::string> names;
                    for (auto& [k, v] : *s.variables) names.push_back(k + ": " + TokensText(v));
                    std::sort(names.begin(), names.end());
                    for (auto& n : names) line(vars, n);
                }
            }
            details->SetScrollOffset(keep);
        }
    }
    uitkDebugger_->Draw("debugger");
    ImGui::End();
}

}  // namespace prism::editor
