// Prism Engine editor — the Hierarchy built with UI Toolkit: a virtualised TreeView of the scene with search,
// multi-selection synced with the editor, rename in place, drag & drop (reparent, prefabs, materials), context
// menus, Scene-view visibility / picking toggles and the prefab stage bar.
#include "EditorApp.h"
#include "EditorIcons.h"
#include "UIToolkitHost.h"
#include "ImTk.h"
#include "prism/Prefab.h"

namespace prism::editor {

namespace {
// Children of a Hierarchy row.
enum { kRowIcon, kRowName, kRowEye, kRowPick };
using namespace uitk;

const char* kHierarchyUss = R"USS(
.hier-toolbar { flex-direction: row; align-items: center; padding: 1px 3px; flex-shrink: 0; background-color: #3C3C3C; border-bottom-width: 1px; border-color: #232323; }
.hier-search { flex-grow: 1; margin: 0 4px 0 0; }
.hier-add { min-height: 19px; width: 26px; padding: 0; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.hier-add:hover { background-color: #464646; }
.hier-tree { flex-grow: 1; }
.hier-empty { position: absolute; left: 8px; right: 8px; top: 40px; -unity-text-align: upper-center; color: #7F7F7F; white-space: normal; }
.hier-row { flex-direction: row; align-items: center; flex-grow: 1; }
.hier-name { flex-grow: 1; flex-shrink: 1; padding: 0 0 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.hier-row--inactive .hier-name { color: #7F7F7F; }
.hier-row--prefab .hier-name { color: #7BAEFA; }
.hier-row--inactive.hier-row--prefab .hier-name { color: #5C7C9C; }
.hier-row--drop { background-color: rgba(76, 139, 245, 0.35); border-radius: 3px; }
.hier-toggle { width: 18px; height: 16px; flex-shrink: 0; opacity: 0; }
.hier-icon { width: 16px; height: 16px; flex-shrink: 0; margin-right: 3px; }
.hier-toggle--visible { opacity: 1; }
.hier-rename { position: absolute; }
)USS";

struct HierState {
    uint64_t structure = 0;
    Scene* scene = nullptr;
    std::string filter;
    std::vector<ObjectId> lastSelection;
    bool pendingContext = false, pendingCreate = false;
    ObjectId contextObject = 0;
    TextField* renameField = nullptr;
    ObjectId renaming = 0;
    uint32_t hoveredRow = 0;
    uint64_t rowsSignature = 0;   // what the visible rows showed when they were last bound
};
HierState g_h;

void DrawEye(Painter& p, const Rect& r, bool hidden, Color c) {
    float cx = r.w * 0.5f, cy = r.h * 0.5f;
    p.BeginPath();
    p.ArcTo({cx, cy + 6}, 8.5f, 222, 318);
    p.ArcTo({cx, cy - 6}, 8.5f, 42, 138);
    p.ClosePath();
    p.Stroke(c, 1.3f);
    if (!hidden) {
        float rad[4] = {2.2f, 2.2f, 2.2f, 2.2f};
        p.FillRect({cx - 2.2f, cy - 2.2f, 4.4f, 4.4f}, c, rad);
    } else {
        p.BeginPath();
        p.MoveTo({cx - 6, cy + 5});
        p.LineTo({cx + 6, cy - 5});
        p.Stroke(c, 1.5f);
    }
}

void DrawPick(Painter& p, const Rect& r, bool locked, Color c) {
    float x = r.w * 0.5f - 3, y = r.h * 0.5f - 6;
    p.BeginPath();
    p.MoveTo({x, y});
    p.LineTo({x, y + 11});
    p.LineTo({x + 8, y + 8});
    p.ClosePath();
    p.Stroke(c, 1.3f);
    if (locked) {
        p.BeginPath();
        p.MoveTo({x - 4, y + 12});
        p.LineTo({x + 10, y - 1});
        p.Stroke(c, 1.5f);
    }
}
}  // namespace

void EditorApp::DrawUITKHierarchy() {
    Engine& e = Engine::Get();
    Scene& scene = e.GetScene();
    if (!uitkHierarchy_) {
        uitkHierarchy_ = std::make_unique<UIToolkitHost>(renderer_, "Hierarchy");
        UIToolkitHost& host = *uitkHierarchy_;
        host.Panel().AddThemeSheet(StyleSheet::Parse(kHierarchyUss, "builtin:hierarchy.uss"));
        VisualElement* root = host.Root();
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("hier-toolbar");
        auto* search = bar->AddNew<TextField>();
        search->name = "search";
        search->AddClass("hier-search");
        search->input->placeholder = "Search...";
        search->RegisterCallback(EventType::Change, [this, search](Event& ev) { if (ev.target == search) hierarchyFilter_ = search->Value(); });
        auto* add = bar->AddNew<Button>("+", [] { g_h.pendingCreate = true; });
        add->AddClass("hier-add");
        add->tooltip = "Create";
        ui::AddImmediate(root, [this] { DrawStageBar(true); })->name = "stagebar";

        auto* empty = root->AddNew<Label>();
        empty->name = "empty";
        empty->AddClass("hier-empty");
        empty->pickingMode = PickingMode::Ignore;
        empty->SetStyle("display", "none");
        auto* tree = root->AddNew<TreeView>();
        tree->name = "tree";
        tree->AddClass("hier-tree");
        tree->SetItemHeight(18);
        tree->SetSelectionType(ListView::Multiple);
        tree->children = [this](uint64_t parent) {
            std::vector<uint64_t> out;
            Scene& sc = Engine::Get().GetScene();
            if (!hierarchyFilter_.empty()) {   // search: a flat list of matches
                if (parent) return out;
                std::string f = hierarchyFilter_;
                std::transform(f.begin(), f.end(), f.begin(), ::tolower);
                for (GameObject* go : sc.Objects()) {
                    std::string n = go->name;
                    std::transform(n.begin(), n.end(), n.begin(), ::tolower);
                    if (n.find(f) != std::string::npos) out.push_back(go->id);
                }
                return out;
            }
            if (!parent) {
                for (Transform* r : sc.Roots())
                    if (!(stage_.active && r->gameObject->id == stage_.light)) out.push_back(r->gameObject->id);
                return out;
            }
            if (GameObject* go = sc.Find((ObjectId)parent))
                for (Transform* c : go->transform->Children()) out.push_back(c->gameObject->id);
            return out;
        };
        tree->parentOf = [](uint64_t id) -> uint64_t {
            GameObject* go = Engine::Get().GetScene().Find((ObjectId)id);
            Transform* p = go ? go->transform->Parent() : nullptr;
            return p ? p->gameObject->id : 0;
        };
        tree->makeItem = [this] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("hier-row");
            auto* icon = row->AddNew<VisualElement>();
            icon->AddClass("hier-icon");
            row->AddNew<Label>()->AddClass("hier-name");
            auto* eye = row->AddNew<VisualElement>();
            eye->AddClass("hier-toggle");
            eye->name = "eye";
            auto* pick = row->AddNew<VisualElement>();
            pick->AddClass("hier-toggle");
            pick->name = "pick";
            VisualElement* rowRaw = row.get();
            icon->generateVisualContent = [rowRaw](Painter& p, const Rect& r) {
                GameObject* go = Engine::Get().GetScene().Find(rowRaw->userJson.value("id", 0u));
                if (go) icons::Draw(p, r, icons::ForGameObject(*go), {0.77f, 0.77f, 0.77f, go->ActiveInHierarchy() ? 1.0f : 0.45f});
            };
            eye->generateVisualContent = [this, eye, rowRaw](Painter& p, const Rect& r) {
                ObjectId id = rowRaw->userJson.value("id", 0u);
                bool hidden = IsSceneHidden(id);
                DrawEye(p, r, hidden, eye->PseudoStates() & kHover ? Color{1, 1, 1, 1} : hidden ? Color{0.9f, 0.75f, 0.43f, 1} : Color{0.67f, 0.67f, 0.7f, 0.85f});
            };
            pick->generateVisualContent = [this, pick, rowRaw](Painter& p, const Rect& r) {
                ObjectId id = rowRaw->userJson.value("id", 0u);
                bool locked = scenePickLocked_.count(id) != 0;
                DrawPick(p, r, locked, pick->PseudoStates() & kHover ? Color{1, 1, 1, 1} : locked ? Color{0.9f, 0.75f, 0.43f, 1} : Color{0.67f, 0.67f, 0.7f, 0.85f});
            };
            auto toggleFlag = [this, rowRaw](bool eyeToggle) {
                GameObject* go = Engine::Get().GetScene().Find(rowRaw->userJson.value("id", 0u));
                if (!go) return;
                bool alt = gui::GetIO().KeyAlt;
                if (eyeToggle) SetSceneFlag(sceneHidden_, *go, !IsSceneHidden(go->id), !alt);
                else SetSceneFlag(scenePickLocked_, *go, scenePickLocked_.count(go->id) == 0, !alt);
                SaveSceneVisibility();
            };
            eye->tooltip = "Hide / show in the Scene view (Alt: only this object)";
            pick->tooltip = "Disable / enable picking in the Scene view (Alt: only this object)";
            eye->RegisterCallback(EventType::PointerDown, [toggleFlag](Event& ev) { if (ev.button == 0) { toggleFlag(true); ev.StopPropagation(); } });
            pick->RegisterCallback(EventType::PointerDown, [toggleFlag](Event& ev) { if (ev.button == 0) { toggleFlag(false); ev.StopPropagation(); } });
            // The toggles show while the row is hovered (and always when set).
            row->RegisterCallback(EventType::PointerEnter, [rowRaw](Event&) { g_h.hoveredRow = rowRaw->Handle(); });
            row->RegisterCallback(EventType::PointerLeave, [rowRaw](Event&) { if (g_h.hoveredRow == rowRaw->Handle()) g_h.hoveredRow = 0; });
            row->RegisterCallback(EventType::DragUpdated, [rowRaw](Event&) {
                rowRaw->AddClass("hier-row--drop");
                rowRaw->Schedule([rowRaw] { rowRaw->RemoveClass("hier-row--drop"); }, 120);
            });
            row->RegisterCallback(EventType::DragPerform, [this, rowRaw](Event& ev) {
                rowRaw->RemoveClass("hier-row--drop");
                GameObject* go = Engine::Get().GetScene().Find(rowRaw->userJson.value("id", 0u));
                std::string type = ev.newValue.value("type", "");
                if (type == "gameObject") DropOnHierarchyObject(go, "PRISM_GO", std::to_string(ev.newValue.value("id", 0u)));
                else if (type == "asset") DropOnHierarchyObject(go, "PRISM_ASSET", ev.newValue.value("path", ""));
                ev.StopPropagation();
            });
            return row;
        };
        tree->bindItem = [this](VisualElement* row, uint64_t id, int) {
            GameObject* go = Engine::Get().GetScene().Find((ObjectId)id);
            row->userJson["id"] = (ObjectId)id;
            if (!go) return;
            static_cast<Label*>(row->ChildAt(kRowName))->SetText(go->name);
            row->ChildAt(kRowIcon)->MarkDirtyRepaint();
            row->EnableClass("hier-row--inactive", !go->ActiveInHierarchy());
            row->EnableClass("hier-row--prefab", PrefabSystem::IsInstance(*go));
            bool hovered = g_h.hoveredRow == row->Handle();
            row->ChildAt(kRowEye)->EnableClass("hier-toggle--visible", hovered || IsSceneHidden(go->id));
            row->ChildAt(kRowPick)->EnableClass("hier-toggle--visible", hovered || scenePickLocked_.count(go->id) != 0);
            row->ChildAt(kRowEye)->MarkDirtyRepaint();
        };
        tree->onSelectionChanged = [this](const std::vector<uint64_t>& ids) {
            // The most recently added id becomes the primary selection.
            ObjectId primary = 0;
            for (uint64_t id : ids)
                if (std::find(g_h.lastSelection.begin(), g_h.lastSelection.end(), (ObjectId)id) == g_h.lastSelection.end()) primary = (ObjectId)id;
            if (!primary && !ids.empty()) primary = (ObjectId)ids.front();
            selected_ = primary;
            selectedAsset_.clear();
            extraSelection_.clear();
            for (uint64_t id : ids) if ((ObjectId)id != primary) extraSelection_.push_back((ObjectId)id);
            g_h.lastSelection.clear();
            for (uint64_t id : ids) g_h.lastSelection.push_back((ObjectId)id);
        };
        tree->onItemsChosen = [this](const std::vector<uint64_t>&) { FocusSelection(); };
        tree->RegisterCallback(EventType::ContextClick, [this, tree](Event& ev) {
            VisualElement* rowEl = ev.target;
            while (rowEl && !rowEl->HasClass("hier-row")) rowEl = rowEl->Parent();
            if (rowEl) {
                ObjectId id = rowEl->userJson.value("id", 0u);
                if (!IsSelected(id)) { Select(id); tree->SetSelectedIds({id}); }
                g_h.contextObject = id;
                g_h.pendingContext = true;
            } else {
                g_h.pendingCreate = true;
            }
        });
        // Empty area: click clears the selection, drops unparent / instantiate at the root.
        tree->RegisterCallback(EventType::PointerDown, [this](Event& ev) {
            VisualElement* rowEl = ev.target;
            while (rowEl && !rowEl->HasClass("hier-row")) rowEl = rowEl->Parent();
            if (!rowEl && ev.button == 0) { selected_ = 0; extraSelection_.clear(); }
        });
        tree->RegisterCallback(EventType::DragPerform, [this](Event& ev) {
            std::string type = ev.newValue.value("type", "");
            if (type == "gameObject") DropOnHierarchyObject(nullptr, "PRISM_GO", std::to_string(ev.newValue.value("id", 0u)));
            else if (type == "asset") DropOnHierarchyObject(nullptr, "PRISM_ASSET", ev.newValue.value("path", ""));
        });
        host.dragSource = [](VisualElement* pressed, UIToolkitHost::DragPayload& out) {
            VisualElement* rowEl = pressed;
            while (rowEl && !rowEl->HasClass("hier-row")) rowEl = rowEl->Parent();
            if (!rowEl || pressed->HasClass("hier-toggle")) return false;
            ObjectId id = rowEl->userJson.value("id", 0u);
            GameObject* go = Engine::Get().GetScene().Find(id);
            if (!go) return false;
            out.type = "PRISM_GO";
            out.data.resize(sizeof(ObjectId));
            std::memcpy(out.data.data(), &id, sizeof(ObjectId));
            out.label = go->name;
            return true;
        };
    }
    SyncSceneVisibility();
    VisualElement* root = uitkHierarchy_->Root();
    auto* tree = root->Q<TreeView>("tree");
    auto* search = root->Q<TextField>("search");
    // The prefab stage bar only takes space while a prefab stage is open.
    VisualElement* stageBar = root->Q<VisualElement>("stagebar");
    if (stageBar->Style().displayNone == stage_.active) stageBar->SetStyle("display", stage_.active ? "" : "none");
    if (!search->HasFocus() && search->input->text != hierarchyFilter_) search->SetValue(hierarchyFilter_, false);

    // Rebuild when the scene structure or the search changes; rebind visible rows every frame (names, states).
    if (g_h.scene != &scene || g_h.structure != scene.StructureVersion() || g_h.filter != hierarchyFilter_) {
        g_h.scene = &scene;
        g_h.structure = scene.StructureVersion();
        g_h.filter = hierarchyFilter_;
        tree->Rebuild();
        auto* empty = root->Q<Label>("empty");
        bool none = tree->children ? tree->children(0).empty() : false;
        empty->SetText(hierarchyFilter_.empty() ? "The scene is empty. Use + to create objects." : "No objects match the search");
        empty->SetStyle("display", none ? "" : "none");
        g_h.rowsSignature = 0;
    } else {
        // Rebind the visible rows only when what they show changed (name, active state, prefab link, the Scene view
        // flags, the hovered row, scrolling): rebinding repaints the whole panel.
        ListView* lv = tree->list;
        float rowH = std::max(lv->fixedItemHeight, 1.0f);
        int first = std::max(0, (int)std::floor(lv->scrollView->ScrollOffset().y / rowH));
        int count = (int)std::ceil(lv->scrollView->viewport->Layout().h / rowH) + 1;
        uint64_t sig = 1469598103934665603ull;
        auto mix = [&sig](uint64_t v) { sig = (sig ^ v) * 1099511628211ull; };
        mix((uint64_t)first);
        mix((uint64_t)count);
        mix(g_h.hoveredRow);
        const auto& rows = tree->Rows();
        for (int i = first; i < first + count && i < (int)rows.size(); ++i) {
            ObjectId id = (ObjectId)rows[(size_t)i].id;
            mix(id);
            if (GameObject* go = scene.Find(id)) {
                mix(std::hash<std::string_view>{}(go->name));
                mix((uint64_t)go->ActiveInHierarchy() | (uint64_t)PrefabSystem::IsInstance(*go) << 1 | (uint64_t)IsSceneHidden(id) << 2 |
                    (uint64_t)(scenePickLocked_.count(id) != 0) << 3);
            }
        }
        if (sig != g_h.rowsSignature) {
            g_h.rowsSignature = sig;
            tree->RefreshItems();
        }
    }
    // Selection made elsewhere (Scene view, scripts): reflect it, reveal and scroll to the primary object.
    std::vector<ObjectId> want;
    if (selected_) want.push_back(selected_);
    for (ObjectId id : extraSelection_) want.push_back(id);
    std::vector<ObjectId> have = g_h.lastSelection;
    std::sort(want.begin(), want.end());
    std::sort(have.begin(), have.end());
    if (want != have) {
        if (selected_) tree->ExpandTo(selected_);
        std::vector<uint64_t> ids(want.begin(), want.end());
        tree->SetSelectedIds(ids);
        if (selected_) tree->ScrollToId(selected_);
        g_h.lastSelection.assign(want.begin(), want.end());
    }
    hierarchyOrderPrev_.clear();
    for (auto& r : tree->Rows()) hierarchyOrderPrev_.push_back((ObjectId)r.id);

    // Rename in place: a text field over the row (F2, context menu "Rename").
    if (renamingObject_ && g_h.renaming != renamingObject_) {
        if (g_h.renameField) { g_h.renameField->RemoveFromHierarchy(); g_h.renameField = nullptr; }
        tree->ExpandTo(renamingObject_);
        tree->ScrollToId(renamingObject_);
        uitkHierarchy_->Panel().Update(0);
        VisualElement* rowEl = nullptr;
        tree->Visit([&](VisualElement* v) { if (v->HasClass("hier-row") && v->userJson.value("id", 0u) == renamingObject_ && !v->Style().displayNone) rowEl = v; });
        GameObject* go = scene.Find(renamingObject_);
        if (rowEl && go) {
            Rect wb = rowEl->ChildAt(kRowName)->WorldBound();
            auto field = std::make_unique<TextField>();
            field->AddClass("hier-rename");
            char b[128];
            std::snprintf(b, sizeof(b), "left: %gpx; top: %gpx; width: %gpx", wb.x - 4, wb.y - 2, std::max(80.0f, wb.w + 8));
            field->SetInlineStyle(b);
            field->SetValue(go->name, false);
            TextField* raw = field.get();
            ObjectId target = renamingObject_;
            raw->input->onCommit = [this, raw, target] {
                if (g_h.renameField != raw) return;
                if (GameObject* g = Engine::Get().GetScene().Find(target); g && !raw->Value().empty() && raw->Value() != g->name) {
                    g->name = raw->Value();
                    MarkChanged("Rename");
                }
                renamingObject_ = 0;
                g_h.renaming = 0;
                g_h.renameField = nullptr;
                raw->Schedule([raw] { raw->RemoveFromHierarchy(); }, 0);
            };
            uitkHierarchy_->Panel().Overlay()->HierarchyAdd(std::move(field));
            raw->input->Focus();
            raw->input->SelectAll();
            g_h.renameField = raw;
            g_h.renaming = renamingObject_;
        } else {
            renamingObject_ = 0;
        }
    }

    uitkHierarchy_->Draw("hierarchy");

    // Menus: toolkit menus recorded from the shared menu code (it includes script-registered items).
    if (g_h.pendingCreate) {
        g_h.pendingCreate = false;
        OpenMenu([this] { DrawHierarchyCreateItems(); });
    }
    if (g_h.pendingContext) {
        g_h.pendingContext = false;
        ObjectId id = g_h.contextObject;
        OpenMenu([this, id] {
            if (GameObject* go = Engine::Get().GetScene().Find(id)) DrawHierarchyContextItems(*go);
        });
    }
    if (gui::IsWindowFocused() && !uitkHierarchy_->Panel().WantsTextInput()) {
        if (gui::IsKeyPressed(gui::Function(2)) && selected_) { renamingObject_ = selected_; focusRename_ = true; }
        if (gui::IsKeyPressed(gui::Letter('F')) && selected_) FocusSelection();
    }
}

}  // namespace prism::editor
