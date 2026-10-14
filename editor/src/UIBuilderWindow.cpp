// Prism Engine editor — UI Builder (FR-UIS-03), built with UI Toolkit: edits .uxml documents visually.
// Library of elements, hierarchy, a live preview (click to select), an inspector for attributes and inline styles,
// the document's style sheet as text, undo, and saving back to the .uxml / .uss files.
#include <map>

#include "EditorApp.h"
#include "DockUITK.h"
#include "UIToolkitHost.h"

namespace prism::editor {

namespace {
using namespace uitk;
using Node = VisualTreeAsset::Node;

const char* kBuilderUss = R"USS(
.ub-toolbar { flex-direction: row; align-items: center; padding: 3px; border-bottom-width: 1px; border-color: #232323; flex-shrink: 0; }
.ub-toolbar .unity-button { min-height: 22px; }
.ub-file { flex-grow: 1; padding: 0 6px; -unity-font-style: bold; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.ub-dirty { color: #FFD166; }
.ub-toolbar .unity-dropdown-field { width: 170px; }
.ub-toolbar .unity-dropdown-field .unity-base-field__label { width: 50px; min-width: 50px; }
.ub-main { flex-direction: row; flex-grow: 1; }
.ub-left { width: 230px; border-right-width: 1px; border-color: #232323; }
.ub-right { width: 300px; border-left-width: 1px; border-color: #232323; }
.ub-header { -unity-font-style: bold; padding: 4px 6px; background-color: #3E3E3E; border-bottom-width: 1px; border-color: #232323; flex-shrink: 0; }
.ub-library-scroll { height: 38%; flex-shrink: 0; border-bottom-width: 1px; border-color: #232323; }
.ub-library { flex-direction: row; flex-wrap: wrap; padding: 3px; }
.ub-library .unity-button { margin: 1px; min-height: 20px; padding: 0 6px; }
.ub-hier-tools { flex-direction: row; padding: 2px 4px; flex-shrink: 0; }
.ub-hier-tools .unity-button { min-height: 20px; padding: 0 6px; margin: 1px; }
.ub-hierarchy { flex-grow: 1; min-height: 80px; }
.ub-row { flex-direction: row; align-items: center; height: 20px; }
.ub-row__label { padding: 0; white-space: nowrap; }
.ub-center { flex-grow: 1; background-color: #1C1C1F; }
.ub-canvas-scroll { flex-grow: 1; }
.ub-canvas-host { padding: 24px; align-items: flex-start; }
.ub-canvas { overflow: hidden; border-width: 1px; border-color: #3A3A42; }
.ub-canvas--dark { background-color: #383838; }
.ub-canvas--runtime { background-color: #C8C8C8; }
.ub-inspector { flex-grow: 1; }
.ub-inspector-content { padding: 4px; }
.ub-inspector .unity-base-field__label { width: 42%; min-width: 70px; }
.ub-note { color: #8A8A8A; padding: 4px 6px; white-space: normal; }
.ub-uss { min-height: 160px; }
)USS";

const char* kLibrary[] = {"VisualElement", "Label", "Button", "Image", "Toggle", "TextField", "IntegerField", "FloatField", "Slider",
                          "SliderInt", "ProgressBar", "DropdownField", "RadioButtonGroup", "Foldout", "ScrollView", "ListView",
                          "GroupBox", "Box", "HelpBox", "TabView", "Tab", "Vector2Field", "Vector3Field", "ColorField"};

// Attributes offered in the inspector by element type (generic ones apply to every element).
std::vector<std::string> AttributesFor(const std::string& type) {
    std::vector<std::string> a{"name", "class", "tooltip", "binding-path", "picking-mode", "focusable"};
    auto add = [&](std::initializer_list<const char*> l) { for (auto* x : l) a.push_back(x); };
    if (type == "Label" || type == "Button" || type == "TextElement") add({"text"});
    if (type == "Toggle") add({"label", "text", "value"});
    if (type == "TextField") add({"label", "value", "multiline", "password", "max-length", "placeholder-text", "is-delayed"});
    if (type == "IntegerField" || type == "FloatField" || type == "Vector2Field" || type == "Vector3Field" || type == "ColorField") add({"label", "value"});
    if (type == "Slider" || type == "SliderInt") add({"label", "low-value", "high-value", "value", "show-input-field"});
    if (type == "ProgressBar") add({"low-value", "high-value", "value", "title"});
    if (type == "DropdownField") add({"label", "choices", "index"});
    if (type == "RadioButtonGroup") add({"label", "choices", "value"});
    if (type == "Foldout") add({"text", "value"});
    if (type == "ScrollView") add({"mode"});
    if (type == "ListView") add({"fixed-item-height", "selection-type", "show-alternating-row-backgrounds"});
    if (type == "Image") add({"source", "scale-mode"});
    if (type == "HelpBox") add({"text", "message-type"});
    if (type == "GroupBox") add({"text"});
    if (type == "Tab") add({"label"});
    if (type == "Instance") add({"template"});
    return a;
}

const char* kStyleProps[] = {"display", "position", "left", "top", "right", "bottom", "width", "height", "min-width", "min-height",
                             "max-width", "max-height", "flex-direction", "flex-grow", "flex-shrink", "flex-basis", "flex-wrap",
                             "align-items", "align-self", "justify-content", "margin", "padding", "border-width", "border-color",
                             "border-radius", "background-color", "background-image", "color", "font-size", "-unity-font-style",
                             "-unity-text-align", "white-space", "opacity", "overflow", "rotate", "scale", "translate", "transition"};

std::string Attr(const Node& n, const std::string& k) {
    for (auto& [a, v] : n.attributes) if (a == k) return v;
    return "";
}

void SetAttr(Node& n, const std::string& k, const std::string& v) {
    for (auto it = n.attributes.begin(); it != n.attributes.end(); ++it)
        if (it->first == k) {
            if (v.empty()) n.attributes.erase(it);
            else it->second = v;
            return;
        }
    if (!v.empty()) n.attributes.push_back({k, v});
}

// Inline style "a: b; c: d" <-> ordered pairs.
std::vector<std::pair<std::string, std::string>> ParseInline(const std::string& s) {
    std::vector<std::pair<std::string, std::string>> out;
    size_t i = 0;
    while (i < s.size()) {
        size_t semi = s.find(';', i);
        std::string d = s.substr(i, semi == std::string::npos ? std::string::npos : semi - i);
        size_t c = d.find(':');
        if (c != std::string::npos) {
            auto trim = [](std::string t) {
                size_t a = t.find_first_not_of(" \t\r\n"), b = t.find_last_not_of(" \t\r\n");
                return a == std::string::npos ? std::string() : t.substr(a, b - a + 1);
            };
            std::string k = trim(d.substr(0, c)), v = trim(d.substr(c + 1));
            if (!k.empty()) out.push_back({k, v});
        }
        if (semi == std::string::npos) break;
        i = semi + 1;
    }
    return out;
}

std::string JoinInline(const std::vector<std::pair<std::string, std::string>>& p) {
    std::string s;
    for (auto& [k, v] : p) if (!v.empty()) s += (s.empty() ? "" : " ") + k + ": " + v + ";";
    return s;
}

bool IsElementNode(const Node& n) { return n.type != "Style" && n.type != "Template" && n.type != "AttributeOverrides"; }

// Pre-order list of element nodes with their paths.
void Collect(Node& n, std::vector<int>& path, std::vector<std::pair<std::vector<int>, Node*>>& out) {
    for (size_t i = 0; i < n.children.size(); ++i) {
        if (!IsElementNode(n.children[i])) continue;
        path.push_back((int)i);
        out.push_back({path, &n.children[i]});
        Collect(n.children[i], path, out);
        path.pop_back();
    }
}

Node* AtPath(Node& root, const std::vector<int>& path) {
    Node* n = &root;
    for (int i : path) {
        if (i < 0 || i >= (int)n->children.size()) return nullptr;
        n = &n->children[(size_t)i];
    }
    return n;
}

// Copy with "data-ub" ids (pre-order index) on element nodes, for mapping preview elements back to nodes.
void Annotate(Node& n, int& counter) {
    for (auto& c : n.children) {
        if (!IsElementNode(c)) continue;
        c.attributes.push_back({"data-ub", std::to_string(counter++)});
        Annotate(c, counter);
    }
}

struct BuilderState {
    std::string path;                   // project path of the .uxml
    std::shared_ptr<VisualTreeAsset> doc;
    std::vector<Node> undo;
    bool dirty = false;
    std::vector<int> selected;          // path of the selected node (empty: none)
    bool rebuildPreview = true, rebuildHierarchy = true, rebuildInspector = true;
    int canvasW = 600, canvasH = 400;
    bool runtimeTheme = true;
    std::string ussPath, ussText;
    bool ussDirty = false;
    std::vector<std::pair<std::vector<int>, Node*>> flat;
};
BuilderState g_ub;

void Snapshot() {
    if (!g_ub.doc) return;
    g_ub.undo.push_back(g_ub.doc->root);
    if (g_ub.undo.size() > 100) g_ub.undo.erase(g_ub.undo.begin());
}

void Changed(bool hierarchy = true) {
    g_ub.dirty = true;
    g_ub.rebuildPreview = true;
    if (hierarchy) g_ub.rebuildHierarchy = true;
}
}  // namespace

void EditorApp::OpenUIBuilder(const std::string& uxmlPath) {
    auto& db = AssetDatabase::Get();
    std::string text;
    if (!ReadTextFile(db.AbsolutePath(uxmlPath), text)) { SetStatus("Cannot read " + uxmlPath); return; }
    g_ub = BuilderState{};
    g_ub.path = uxmlPath;
    g_ub.doc = VisualTreeAsset::Parse(text, uxmlPath);
    // The first <Style src> is the sheet edited in the builder.
    for (auto& c : g_ub.doc->root.children)
        if (c.type == "Style" && !Attr(c, "src").empty()) {
            g_ub.ussPath = ResolveAssetPath(uxmlPath, Attr(c, "src"));
            ReadTextFile(db.AbsolutePath(g_ub.ussPath), g_ub.ussText);
            break;
        }
    showUIBuilder_ = true;
    uiBuilder_.reset();   // rebuild the window for the new document
}

std::string EditorApp::CreateUIDocumentAsset(const std::string& folder) {
    auto& db = AssetDatabase::Get();
    std::string uxml = db.UniquePath(folder, "NewUIDocument", ".uxml");
    std::string stem = fs::path(uxml).stem().string();
    std::string uss = fs::path(uxml).parent_path().generic_string() + "/" + stem + ".uss";
    WriteTextFile(db.AbsolutePath(uss), ".root {\n    flex-grow: 1;\n    padding: 10px;\n}\n");
    WriteTextFile(db.AbsolutePath(uxml), "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n    <ui:Style src=\"" + stem +
                                             ".uss\" />\n    <ui:VisualElement name=\"root\" class=\"root\" />\n</ui:UXML>\n");
    db.Refresh();
    return uxml;
}

void EditorApp::SaveUIBuilder() {
    if (!g_ub.doc) return;
    auto& db = AssetDatabase::Get();
    bool ok = WriteTextFile(db.AbsolutePath(g_ub.path), g_ub.doc->Serialize());
    if (!g_ub.ussPath.empty() && g_ub.ussDirty) ok &= WriteTextFile(db.AbsolutePath(g_ub.ussPath), g_ub.ussText);
    if (ok) { g_ub.dirty = g_ub.ussDirty = false; SetStatus("Saved " + g_ub.path); }
    else SetStatus("Could not save " + g_ub.path);
    db.Refresh();
}

void EditorApp::DrawUIBuilder() {
    gui::SetNextWindowSize(Vec2(1100, 680));
    std::string title = "UI Builder###UIBuilder";
    if (!DockBegin(title.c_str(), &showUIBuilder_)) { gui::End(); return; }
    if (!g_ub.doc) {
        ToolkitPanel("UI Builder Empty", [this](UITKForm& f) {
            f.Note("Open a .uxml document (double-click it in the Project window) or create one:");
            f.Btn("Create UI Document", [this] { OpenUIBuilder(CreateUIDocumentAsset(currentFolder_)); })->SetStyle("align-self", "flex-start");
        });
        gui::End();
        return;
    }
    if (!uiBuilder_) {
        uiBuilder_ = std::make_unique<UIToolkitHost>(renderer_, "UI Builder");
        uiBuilder_->Panel().AddThemeSheet(StyleSheet::Parse(kBuilderUss, "builtin:builder.uss"));
        VisualElement* root = uiBuilder_->Root();
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("ub-toolbar");
        bar->AddNew<Label>()->name = "file";
        root->Q("file")->AddClass("ub-file");
        bar->AddNew<Button>("Undo", [this] {
            if (g_ub.undo.empty()) return;
            g_ub.doc->root = g_ub.undo.back();
            g_ub.undo.pop_back();
            g_ub.selected.clear();
            Changed();
            g_ub.rebuildInspector = true;
        });
        bar->AddNew<Button>("Save", [this] { SaveUIBuilder(); });
        auto* size = bar->AddNew<DropdownField>("Canvas", std::vector<std::string>{"600 x 400", "800 x 600", "1280 x 720", "1920 x 1080", "400 x 700"}, 0);
        size->RegisterCallback(EventType::Change, [size](Event&) {
            std::sscanf(size->Value().c_str(), "%d x %d", &g_ub.canvasW, &g_ub.canvasH);
            g_ub.rebuildPreview = true;
        });
        auto* theme = bar->AddNew<DropdownField>("Theme", std::vector<std::string>{"Runtime", "Dark"}, g_ub.runtimeTheme ? 0 : 1);
        theme->RegisterCallback(EventType::Change, [theme](Event&) { g_ub.runtimeTheme = theme->Index() == 0; g_ub.rebuildPreview = true; });

        auto* main = root->AddNew<VisualElement>();
        main->AddClass("ub-main");
        // Left: library + hierarchy.
        auto* left = main->AddNew<VisualElement>();
        left->AddClass("ub-left");
        left->AddNew<Label>("Library")->AddClass("ub-header");
        auto* libScroll = left->AddNew<ScrollView>();
        libScroll->AddClass("ub-library-scroll");
        auto* lib = libScroll->AddNew<VisualElement>();
        lib->AddClass("ub-library");
        for (const char* type : kLibrary) {
            std::string t = type;
            auto* b = lib->AddNew<Button>(t, [t] {
                // Adds the element inside the selected one (or the document root).
                Snapshot();
                Node n;
                n.type = t;
                if (t == "Label" || t == "Button") n.attributes.push_back({"text", t});
                if (t == "Toggle" || t == "TextField" || t == "Slider" || t == "SliderInt" || t == "IntegerField" || t == "FloatField" ||
                    t == "DropdownField" || t == "Vector2Field" || t == "Vector3Field" || t == "ColorField")
                    n.attributes.push_back({"label", t});
                if (t == "Foldout" || t == "GroupBox") n.attributes.push_back({"text", t});
                if (t == "Tab") n.attributes.push_back({"label", "Tab"});
                Node* parent = g_ub.selected.empty() ? &g_ub.doc->root : AtPath(g_ub.doc->root, g_ub.selected);
                if (!parent) parent = &g_ub.doc->root;
                parent->children.push_back(n);
                g_ub.selected.push_back((int)parent->children.size() - 1);
                if (parent == &g_ub.doc->root) g_ub.selected = {(int)parent->children.size() - 1};
                Changed();
                g_ub.rebuildInspector = true;
            });
            b->tooltip = "Add " + t + " to the selected element";
        }
        left->AddNew<Label>("Hierarchy")->AddClass("ub-header");
        auto* tools = left->AddNew<VisualElement>();
        tools->AddClass("ub-hier-tools");
        auto move = [](int delta) {
            if (g_ub.selected.empty()) return;
            std::vector<int> parentPath(g_ub.selected.begin(), g_ub.selected.end() - 1);
            Node* parent = AtPath(g_ub.doc->root, parentPath);
            int i = g_ub.selected.back(), j = i + delta;
            if (!parent || j < 0 || j >= (int)parent->children.size()) return;
            Snapshot();
            std::swap(parent->children[(size_t)i], parent->children[(size_t)j]);
            g_ub.selected.back() = j;
            Changed();
        };
        tools->AddNew<Button>("Up", [move] { move(-1); });
        tools->AddNew<Button>("Down", [move] { move(+1); });
        tools->AddNew<Button>("Duplicate", [] {
            if (g_ub.selected.empty()) return;
            std::vector<int> parentPath(g_ub.selected.begin(), g_ub.selected.end() - 1);
            Node* parent = AtPath(g_ub.doc->root, parentPath);
            if (!parent) return;
            Snapshot();
            Node copy = parent->children[(size_t)g_ub.selected.back()];
            parent->children.insert(parent->children.begin() + g_ub.selected.back() + 1, copy);
            g_ub.selected.back() += 1;
            Changed();
            g_ub.rebuildInspector = true;
        });
        tools->AddNew<Button>("Delete", [] {
            if (g_ub.selected.empty()) return;
            std::vector<int> parentPath(g_ub.selected.begin(), g_ub.selected.end() - 1);
            Node* parent = AtPath(g_ub.doc->root, parentPath);
            if (!parent) return;
            Snapshot();
            parent->children.erase(parent->children.begin() + g_ub.selected.back());
            g_ub.selected = parentPath;
            Changed();
            g_ub.rebuildInspector = true;
        });
        auto* hier = left->AddNew<ListView>();
        hier->name = "hierarchy";
        hier->AddClass("ub-hierarchy");
        hier->fixedItemHeight = 20;
        hier->makeItem = [] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("ub-row");
            row->AddNew<Label>()->AddClass("ub-row__label");
            return row;
        };
        hier->bindItem = [](VisualElement* row, int i) {
            if (i >= (int)g_ub.flat.size()) return;
            const auto& [path, n] = g_ub.flat[(size_t)i];
            char b[32];
            std::snprintf(b, sizeof(b), "%dpx", 4 + (int)(path.size() - 1) * 12);
            row->SetStyle("padding-left", b);
            std::string label = n->type;
            if (!Attr(*n, "name").empty()) label += " #" + Attr(*n, "name");
            std::string cls = Attr(*n, "class");
            if (!cls.empty()) label += " ." + cls;
            if (!Attr(*n, "text").empty()) label += "  \"" + Attr(*n, "text") + "\"";
            static_cast<Label*>(row->ChildAt(0))->SetText(label);
        };
        hier->onSelectionChanged = [](const std::vector<int>& sel) {
            if (sel.empty() || sel[0] >= (int)g_ub.flat.size()) return;
            if (g_ub.selected != g_ub.flat[(size_t)sel[0]].first) {
                g_ub.selected = g_ub.flat[(size_t)sel[0]].first;
                g_ub.rebuildInspector = true;
            }
        };
        // Center: the preview canvas.
        auto* center = main->AddNew<VisualElement>();
        center->AddClass("ub-center");
        auto* cscroll = center->AddNew<ScrollView>(ScrollView::VerticalAndHorizontal);
        cscroll->AddClass("ub-canvas-scroll");
        cscroll->content->AddClass("ub-canvas-host");
        auto* canvas = cscroll->AddNew<VisualElement>();
        canvas->name = "canvas";
        canvas->AddClass("ub-canvas");
        canvas->RegisterCallback(EventType::PointerDown, [canvas](Event& e) {
            // Select the node of the clicked preview element; the preview itself does not react to the click.
            for (VisualElement* a = e.target; a && a != canvas; a = a->Parent()) {
                if (!a->userJson.is_object() || !a->userJson.contains("uxml") || !a->userJson["uxml"].contains("data-ub")) continue;
                int id = std::atoi(a->userJson["uxml"]["data-ub"].get<std::string>().c_str());
                if (id >= 0 && id < (int)g_ub.flat.size()) {
                    g_ub.selected = g_ub.flat[(size_t)id].first;
                    g_ub.rebuildInspector = true;
                    g_ub.rebuildHierarchy = true;
                }
                break;
            }
            e.StopPropagation();
        }, true);
        // Right: inspector and style sheet.
        auto* right = main->AddNew<VisualElement>();
        right->AddClass("ub-right");
        auto* tabs = right->AddNew<TabView>();
        Tab* inspTab = tabs->AddTab("Inspector");
        auto* insp = inspTab->AddNew<ScrollView>();
        insp->name = "inspector";
        insp->AddClass("ub-inspector");
        insp->content->AddClass("ub-inspector-content");
        Tab* ussTab = tabs->AddTab("Style Sheet");
        auto* ussNote = ussTab->AddNew<Label>(g_ub.ussPath.empty() ? "This document has no <Style src> sheet." : g_ub.ussPath);
        ussNote->AddClass("ub-note");
        auto* uss = ussTab->AddNew<TextField>();
        uss->name = "uss";
        uss->AddClass("ub-uss");
        uss->input->multiline = true;
        uss->SetValue(g_ub.ussText, false);
        uss->SetEnabled(!g_ub.ussPath.empty());
        uss->RegisterCallback(EventType::Change, [uss](Event& e) {
            if (e.target != uss) return;
            g_ub.ussText = uss->Value();
            g_ub.ussDirty = true;
        });
        ussTab->AddNew<Button>("Apply Style Sheet", [] {
            if (g_ub.ussPath.empty()) return;
            WriteTextFile(AssetDatabase::Get().AbsolutePath(g_ub.ussPath), g_ub.ussText);
            g_ub.ussDirty = false;
            g_ub.rebuildPreview = true;
        });
        g_ub.rebuildPreview = g_ub.rebuildHierarchy = g_ub.rebuildInspector = true;
    }
    VisualElement* root = uiBuilder_->Root();
    auto* fileLabel = root->Q<Label>("file");
    fileLabel->SetText(g_ub.path + (g_ub.dirty || g_ub.ussDirty ? "  *" : ""));
    fileLabel->EnableClass("ub-dirty", g_ub.dirty || g_ub.ussDirty);

    g_ub.flat.clear();
    {
        std::vector<int> p;
        Collect(g_ub.doc->root, p, g_ub.flat);
    }
    auto* hier = root->Q<ListView>("hierarchy");
    if (g_ub.rebuildHierarchy) {
        g_ub.rebuildHierarchy = false;
        hier->SetItemCount((int)g_ub.flat.size());
        hier->RefreshItems();
    }
    int selIndex = -1;
    for (size_t i = 0; i < g_ub.flat.size(); ++i) if (g_ub.flat[i].first == g_ub.selected) selIndex = (int)i;
    if (hier->SelectedIndex() != selIndex) {
        hier->SetSelection(selIndex >= 0 ? std::vector<int>{selIndex} : std::vector<int>{}, false);
        if (selIndex >= 0) hier->ScrollToItem(selIndex);
    }

    // Preview: re-parse the annotated document so styles and templates resolve exactly as at runtime.
    auto* canvas = root->Q("canvas");
    if (g_ub.rebuildPreview) {
        g_ub.rebuildPreview = false;
        canvas->Clear();
        for (auto& s : std::vector<std::shared_ptr<StyleSheet>>(canvas->StyleSheets())) canvas->RemoveStyleSheet(s);
        char b[96];
        std::snprintf(b, sizeof(b), "width: %dpx; height: %dpx", g_ub.canvasW, g_ub.canvasH);
        canvas->SetInlineStyle(b);
        // The theme applies to the canvas subtree; "unity-panel" gives the preview the theme's variables and font.
        canvas->AddClass("unity-panel");
        canvas->EnableClass("ub-canvas--runtime", g_ub.runtimeTheme);
        canvas->EnableClass("ub-canvas--dark", !g_ub.runtimeTheme);
        canvas->AddStyleSheet(DefaultTheme(g_ub.runtimeTheme ? "runtime" : "dark"));
        Node annotated = g_ub.doc->root;
        int counter = 0;
        Annotate(annotated, counter);
        VisualTreeAsset tmp;
        tmp.root = annotated;
        auto preview = VisualTreeAsset::Parse(tmp.Serialize(), g_ub.path);
        preview->CloneTree(canvas);
    }
    // Outline the selected element in the preview.
    UIToolkitHost::highlight = 0;
    if (selIndex >= 0)
        canvas->Visit([&](VisualElement* e) {
            if (e->userJson.is_object() && e->userJson.contains("uxml") && e->userJson["uxml"].contains("data-ub") &&
                e->userJson["uxml"]["data-ub"] == std::to_string(selIndex))
                UIToolkitHost::highlight = e->Handle();
        });

    // Inspector of the selected node.
    auto* insp = root->Q<ScrollView>("inspector");
    bool editing = false;
    if (VisualElement* f = uiBuilder_->Panel().Focused()) editing = insp->IsAncestorOf(f);
    if (g_ub.rebuildInspector && !editing) {
        g_ub.rebuildInspector = false;
        insp->Clear();
        Node* n = g_ub.selected.empty() ? nullptr : AtPath(g_ub.doc->root, g_ub.selected);
        if (!n) {
            insp->AddNew<Label>("Select an element in the hierarchy or the canvas. Library buttons add elements to the selection.")->AddClass("ub-note");
        } else {
            std::vector<int> path = g_ub.selected;
            auto node = [path]() { return AtPath(g_ub.doc->root, path); };
            insp->AddNew<Label>(n->type)->AddClass("ub-header");
            auto* attrs = insp->AddNew<Foldout>("Attributes");
            for (const std::string& a : AttributesFor(n->type)) {
                auto* f = attrs->AddNew<TextField>(a);
                f->isDelayed = true;
                f->SetValue(Attr(*n, a), false);
                f->RegisterCallback(EventType::Change, [node, a, f](Event& e) {
                    if (e.target != f) return;
                    if (Node* nn = node()) { Snapshot(); SetAttr(*nn, a, f->Value()); Changed(); }
                });
            }
            if (!n->children.empty() || n->type == "Label" || n->type == "Button") {
                auto* tf = attrs->AddNew<TextField>("inner text");
                tf->isDelayed = true;
                tf->SetValue(n->text, false);
                tf->RegisterCallback(EventType::Change, [node, tf](Event& e) {
                    if (e.target != tf) return;
                    if (Node* nn = node()) { Snapshot(); nn->text = tf->Value(); Changed(); }
                });
            }
            auto* styles = insp->AddNew<Foldout>("Inline Styles");
            auto props = ParseInline(Attr(*n, "style"));
            for (const char* p : kStyleProps) {
                std::string prop = p, value;
                for (auto& [k, v] : props) if (k == prop) value = v;
                auto* f = styles->AddNew<TextField>(prop);
                f->isDelayed = true;
                f->input->placeholder = "-";
                f->SetValue(value, false);
                f->RegisterCallback(EventType::Change, [node, prop, f](Event& e) {
                    if (e.target != f) return;
                    Node* nn = node();
                    if (!nn) return;
                    Snapshot();
                    auto list = ParseInline(Attr(*nn, "style"));
                    bool found = false;
                    for (auto& [k, v] : list) if (k == prop) { v = f->Value(); found = true; }
                    if (!found) list.push_back({prop, f->Value()});
                    SetAttr(*nn, "style", JoinInline(list));
                    Changed(false);
                });
            }
        }
    }
    uiBuilder_->Draw("builder");
    // Keyboard shortcuts.
    if (gui::IsWindowFocused() && !uiBuilder_->Panel().WantsTextInput()) {
        if (gui::GetIO().KeyCtrl && gui::IsKeyPressed(gui::Letter('S'), false)) SaveUIBuilder();
        if (gui::GetIO().KeyCtrl && gui::IsKeyPressed(gui::Letter('Z'), false) && !g_ub.undo.empty()) {
            g_ub.doc->root = g_ub.undo.back();
            g_ub.undo.pop_back();
            g_ub.selected.clear();
            Changed();
            g_ub.rebuildInspector = true;
        }
    }
    gui::End();
}

// Automation (tests): ub-open:<path>, ub-select:<preorder index>, ub-add:<type>, ub-attr:<name>=<value>,
// ub-style:<prop>=<value>, ub-save.
bool EditorApp::UIBuilderTestCommand(const std::string& c) {
    if (c.rfind("ub-open:", 0) == 0) { OpenUIBuilder(c.substr(8)); return true; }
    if (!g_ub.doc) return false;
    if (c.rfind("ub-select:", 0) == 0) {
        std::vector<std::pair<std::vector<int>, Node*>> flat;
        std::vector<int> p;
        Collect(g_ub.doc->root, p, flat);
        int i = std::atoi(c.c_str() + 10);
        if (i >= 0 && i < (int)flat.size()) { g_ub.selected = flat[(size_t)i].first; g_ub.rebuildInspector = true; }
        return true;
    }
    if (c.rfind("ub-add:", 0) == 0) {
        Snapshot();
        Node n;
        n.type = c.substr(7);
        if (n.type == "Label" || n.type == "Button") n.attributes.push_back({"text", n.type});
        Node* parent = g_ub.selected.empty() ? &g_ub.doc->root : AtPath(g_ub.doc->root, g_ub.selected);
        if (!parent) parent = &g_ub.doc->root;
        parent->children.push_back(n);
        if (parent == &g_ub.doc->root) g_ub.selected = {(int)parent->children.size() - 1};
        else g_ub.selected.push_back((int)parent->children.size() - 1);
        Changed();
        g_ub.rebuildInspector = true;
        return true;
    }
    auto kv = [&](size_t off, std::string& k, std::string& v) {
        std::string a = c.substr(off);
        size_t eq = a.find('=');
        k = a.substr(0, eq);
        v = eq == std::string::npos ? "" : a.substr(eq + 1);
    };
    if (c.rfind("ub-attr:", 0) == 0) {
        std::string k, v;
        kv(8, k, v);
        if (Node* n = AtPath(g_ub.doc->root, g_ub.selected)) { Snapshot(); SetAttr(*n, k, v); Changed(); g_ub.rebuildInspector = true; }
        return true;
    }
    if (c.rfind("ub-style:", 0) == 0) {
        std::string k, v;
        kv(9, k, v);
        if (Node* n = AtPath(g_ub.doc->root, g_ub.selected)) {
            Snapshot();
            auto list = ParseInline(Attr(*n, "style"));
            bool found = false;
            for (auto& [pk, pv] : list) if (pk == k) { pv = v; found = true; }
            if (!found) list.push_back({k, v});
            SetAttr(*n, "style", JoinInline(list));
            Changed(false);
            g_ub.rebuildInspector = true;
        }
        return true;
    }
    if (c == "ub-save") { SaveUIBuilder(); return true; }
    return false;
}

}  // namespace prism::editor
