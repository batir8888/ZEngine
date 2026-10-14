// Prism Engine editor — the Project window built with UI Toolkit: folder tree, breadcrumb, search, tile size,
// asset tiles with thumbnails (textures, material colours, type glyphs, version-control badges), selection,
// double-click to open, rename in place, drag & drop (assets out, moves into folders), context menus.
#include "EditorApp.h"
#include "UIToolkitHost.h"
#include "prism/Vcs.h"

namespace prism::editor {

namespace {
using namespace uitk;

const char* kProjectUss = R"USS(
.proj-toolbar { flex-direction: row; align-items: center; padding: 3px; flex-shrink: 0; border-bottom-width: 1px; border-color: #1A1A1C; }
.proj-toolbar .unity-button { min-height: 20px; margin: 0 2px; }
.proj-crumbs { flex-direction: row; align-items: center; flex-grow: 1; flex-shrink: 1; overflow: hidden; margin-left: 6px; }
.proj-crumb { min-height: 18px; padding: 0 5px; margin: 0; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.proj-crumb:hover { background-color: var(--button-hover); }
.proj-sep { padding: 0 1px; color: #7A7A84; }
.proj-search { width: 140px; margin: 0 4px; }
.proj-size { width: 100px; margin: 0; }
.proj-main { flex-direction: row; flex-grow: 1; }
.proj-folders { width: 190px; flex-grow: 0; flex-shrink: 0; border-right-width: 1px; border-color: #1A1A1C; }
.proj-folder { flex-direction: row; align-items: center; flex-grow: 1; }
.proj-folder-icon { width: 14px; height: 11px; margin-right: 4px; flex-shrink: 0; }
.proj-folder-name { padding: 0; white-space: nowrap; }
.proj-folder--drop { background-color: rgba(76, 139, 245, 0.35); }
.proj-grid-scroll { flex-grow: 1; }
.proj-grid { flex-direction: row; flex-wrap: wrap; padding: 6px; }
.proj-tile { margin: 3px; border-radius: 4px; }
.proj-tile:hover { background-color: rgba(255, 255, 255, 0.06); }
.proj-tile--selected { background-color: rgba(60, 95, 150, 0.8); }
.proj-tile--selected:hover { background-color: rgba(70, 110, 170, 0.85); }
.proj-tile--drop { background-color: rgba(76, 139, 245, 0.45); }
.proj-icon { margin: 6px 6px 0 6px; flex-grow: 1; }
.proj-label { -unity-text-align: upper-center; padding: 2px 2px 3px 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 13px; }
.proj-empty { color: #7A7A84; padding: 12px; }
.proj-rename { position: absolute; }
)USS";

struct ProjState {
    std::string folder, filter;
    uint64_t dbVersion = ~0ull;
    float tile = 0;
    std::unordered_map<std::string, uint64_t> folderIds;
    std::vector<std::string> folderPaths{""};   // id -> path (id 0 is the invisible root)
    bool pendingCreate = false, pendingContext = false, pendingBackground = false;
    std::string contextPath, selectedShown;
    TextField* renameField = nullptr;
    std::string renaming;
    std::string vcsSig;
};
ProjState g_p;

uint64_t FolderId(const std::string& path) {
    auto it = g_p.folderIds.find(path);
    if (it != g_p.folderIds.end()) return it->second;
    g_p.folderPaths.push_back(path);
    return g_p.folderIds[path] = g_p.folderPaths.size() - 1;
}

std::string ParentOf(const std::string& p) { return fs::path(p).parent_path().generic_string(); }

Color ToColor(ImU32 c) {
    return {((c >> IM_COL32_R_SHIFT) & 0xFF) / 255.0f, ((c >> IM_COL32_G_SHIFT) & 0xFF) / 255.0f, ((c >> IM_COL32_B_SHIFT) & 0xFF) / 255.0f,
            ((c >> IM_COL32_A_SHIFT) & 0xFF) / 255.0f};
}

void DrawFolderShape(Painter& p, const Rect& r, Color c) {
    float rad[4] = {3, 3, 3, 3}, tab[4] = {2, 2, 0, 0};
    p.FillRect({r.x, r.y + r.h * 0.18f, r.w, r.h * 0.82f}, c, rad);
    p.FillRect({r.x, r.y, r.w * 0.45f, r.h * 0.3f}, c, tab);
}
}  // namespace

// Colour and glyph per asset type (Panels.cpp).
ImU32 ProjectAssetColor(AssetType t);
const char* ProjectAssetGlyph(AssetType t);

void EditorApp::DrawUITKProject() {
    auto& db = AssetDatabase::Get();
    if (!uitkProject_) {
        uitkProject_ = std::make_unique<UIToolkitHost>(renderer_, "Project");
        UIToolkitHost& host = *uitkProject_;
        host.Panel().AddThemeSheet(StyleSheet::Parse(kProjectUss, "builtin:project.uss"));
        VisualElement* root = host.Root();
        auto* bar = root->AddNew<VisualElement>();
        bar->AddClass("proj-toolbar");
        bar->AddNew<Button>("+ Create", [] { g_p.pendingCreate = true; });
        auto* crumbs = bar->AddNew<VisualElement>();
        crumbs->name = "crumbs";
        crumbs->AddClass("proj-crumbs");
        auto* search = bar->AddNew<TextField>();
        search->name = "search";
        search->AddClass("proj-search");
        search->input->placeholder = "Search";
        search->RegisterCallback(EventType::Change, [this, search](Event& e) { if (e.target == search) projectFilter_ = search->Value(); });
        auto* size = bar->AddNew<Slider>("", 48.0f, 120.0f);
        size->name = "size";
        size->AddClass("proj-size");
        size->SetValue(tileSize_, false);
        size->tooltip = "Tile size";
        size->RegisterCallback(EventType::Change, [this, size](Event& e) { if (e.target == size) tileSize_ = size->Value(); });

        auto* main = root->AddNew<VisualElement>();
        main->AddClass("proj-main");
        auto* folders = main->AddNew<TreeView>();
        folders->name = "folders";
        folders->AddClass("proj-folders");
        folders->children = [](uint64_t parent) {
            std::vector<uint64_t> out;
            auto& adb = AssetDatabase::Get();
            if (parent == 0) {
                out.push_back(FolderId("Assets"));
                if (adb.FindByPath("Packages")) out.push_back(FolderId("Packages"));
                return out;
            }
            const std::string path = g_p.folderPaths[(size_t)parent];
            std::vector<std::string> subs;
            for (auto& r : adb.All())
                if (r.isFolder && r.path != path && ParentOf(r.path) == path) subs.push_back(r.path);
            std::sort(subs.begin(), subs.end());
            for (auto& s : subs) out.push_back(FolderId(s));
            return out;
        };
        folders->parentOf = [](uint64_t id) -> uint64_t {
            if (id == 0 || id >= g_p.folderPaths.size()) return 0;
            std::string p = ParentOf(g_p.folderPaths[(size_t)id]);
            return p.empty() ? 0 : FolderId(p);
        };
        folders->makeItem = [] {
            auto row = std::make_unique<VisualElement>();
            row->AddClass("proj-folder");
            auto* icon = row->AddNew<VisualElement>();
            icon->AddClass("proj-folder-icon");
            icon->generateVisualContent = [](Painter& p, const Rect& r) { DrawFolderShape(p, r, ToColor(IM_COL32(222, 178, 80, 255))); };
            row->AddNew<Label>()->AddClass("proj-folder-name");
            VisualElement* raw = row.get();
            row->RegisterCallback(EventType::DragUpdated, [raw](Event&) {
                raw->AddClass("proj-folder--drop");
                raw->Schedule([raw] { raw->RemoveClass("proj-folder--drop"); }, 120);
            });
            return row;
        };
        folders->bindItem = [](VisualElement* row, uint64_t id, int) {
            row->userJson["path"] = g_p.folderPaths[(size_t)id];
            static_cast<Label*>(row->ChildAt(1))->SetText(fs::path(g_p.folderPaths[(size_t)id]).filename().string());
        };
        folders->onSelectionChanged = [this](const std::vector<uint64_t>& ids) {
            if (!ids.empty() && ids[0] < g_p.folderPaths.size()) currentFolder_ = g_p.folderPaths[(size_t)ids[0]];
        };
        folders->RegisterCallback(EventType::DragPerform, [this](Event& e) {
            VisualElement* row = e.target;
            while (row && !row->HasClass("proj-folder")) row = row->Parent();
            if (!row || e.newValue.value("type", "") != "asset") return;
            row->RemoveClass("proj-folder--drop");
            MoveAssetToFolder(e.newValue.value("path", ""), row->userJson.value("path", ""));
        });

        auto* gridScroll = main->AddNew<ScrollView>();
        gridScroll->name = "gridScroll";
        gridScroll->AddClass("proj-grid-scroll");
        auto* grid = gridScroll->AddNew<VisualElement>();
        grid->name = "grid";
        grid->AddClass("proj-grid");
        // Tiles: select, open, context menu, drop into folders.
        auto tileOf = [](VisualElement* e) {
            while (e && !e->HasClass("proj-tile")) e = e->Parent();
            return e;
        };
        gridScroll->RegisterCallback(EventType::PointerDown, [this, tileOf](Event& e) {
            VisualElement* t = tileOf(e.target);
            if (!t) { if (e.button == 0) selectedAsset_.clear(); return; }
            std::string path = t->userJson.value("path", "");
            if (e.button == 0 || e.button == 1) { selectedAsset_ = path; selected_ = 0; }
            if (e.button == 0 && e.clickCount == 2)
                if (const AssetRecord* r = AssetDatabase::Get().FindByPath(path)) OpenAsset(*r);
        });
        gridScroll->RegisterCallback(EventType::ContextClick, [tileOf](Event& e) {
            VisualElement* t = tileOf(e.target);
            if (t) { g_p.contextPath = t->userJson.value("path", ""); g_p.pendingContext = true; }
            else g_p.pendingBackground = true;
        });
        gridScroll->RegisterCallback(EventType::DragUpdated, [tileOf](Event& e) {
            VisualElement* t = tileOf(e.target);
            if (!t || !t->userJson.value("folder", false)) return;
            t->AddClass("proj-tile--drop");
            t->Schedule([t] { t->RemoveClass("proj-tile--drop"); }, 120);
        });
        gridScroll->RegisterCallback(EventType::DragPerform, [this, tileOf](Event& e) {
            VisualElement* t = tileOf(e.target);
            if (!t || !t->userJson.value("folder", false) || e.newValue.value("type", "") != "asset") return;
            t->RemoveClass("proj-tile--drop");
            MoveAssetToFolder(e.newValue.value("path", ""), t->userJson.value("path", ""));
        });
        host.dragSource = [tileOf](VisualElement* pressed, UIToolkitHost::DragPayload& out) {
            VisualElement* t = tileOf(pressed);
            if (!t) return false;
            std::string path = t->userJson.value("path", "");
            out.type = "PRISM_ASSET";
            out.data.assign(path.begin(), path.end());
            out.data.push_back(0);
            out.label = fs::path(path).filename().string();
            return true;
        };
    }
    UIToolkitHost& host = *uitkProject_;
    VisualElement* root = host.Root();
    auto* folders = root->Q<TreeView>("folders");
    auto* grid = root->Q("grid");
    auto* search = root->Q<TextField>("search");
    if (!search->HasFocus() && search->input->text != projectFilter_) search->SetValue(projectFilter_, false);

    // Version-control states change the badges: part of the rebuild key.
    std::string vcsSig = std::to_string(vcs_.locks.size());
    for (auto& r : db.All()) if (const VcsState* s = VcsStateOf(r.path)) vcsSig += r.path + (char)('0' + (int)*s);
    bool dbChanged = g_p.dbVersion != db.Version();
    if (dbChanged) folders->Rebuild();
    if (folders->SelectedIds() != std::vector<uint64_t>{FolderId(currentFolder_)}) {
        folders->ExpandTo(FolderId(currentFolder_));
        folders->SetSelectedIds({FolderId(currentFolder_)});
        folders->ScrollToId(FolderId(currentFolder_));
    }

    // Breadcrumb.
    if (g_p.folder != currentFolder_ || dbChanged) {
        VisualElement* crumbs = root->Q("crumbs");
        crumbs->Clear();
        std::string acc;
        int i = 0;
        for (auto& part : fs::path(currentFolder_)) {
            acc += (acc.empty() ? "" : "/") + part.string();
            if (i++) crumbs->AddNew<Label>("/")->AddClass("proj-sep");
            std::string target = acc;
            crumbs->AddNew<Button>(part.string(), [this, target] { currentFolder_ = target; })->AddClass("proj-crumb");
        }
    }

    // Tiles (rebuilt when the folder, the filter, the database, the tile size or VCS states change).
    if (g_p.folder != currentFolder_ || g_p.filter != projectFilter_ || dbChanged || g_p.tile != tileSize_ || g_p.vcsSig != vcsSig) {
        g_p.folder = currentFolder_;
        g_p.filter = projectFilter_;
        g_p.dbVersion = db.Version();
        g_p.tile = tileSize_;
        g_p.vcsSig = vcsSig;
        g_p.selectedShown.clear();
        grid->Clear();
        std::string f = projectFilter_;
        std::transform(f.begin(), f.end(), f.begin(), ::tolower);
        std::vector<const AssetRecord*> items;
        for (auto& r : db.All()) {
            if (r.path == "Assets" || r.path == "Packages" || ParentOf(r.path) != currentFolder_) continue;
            if (!f.empty()) {
                std::string n = fs::path(r.path).filename().string();
                std::transform(n.begin(), n.end(), n.begin(), ::tolower);
                if (n.find(f) == std::string::npos) continue;
            }
            items.push_back(&r);
        }
        std::sort(items.begin(), items.end(), [](auto* a, auto* b) { return a->isFolder != b->isFolder ? a->isFolder : a->path < b->path; });
        char sz[96];
        std::snprintf(sz, sizeof(sz), "width: %gpx; height: %gpx", tileSize_, tileSize_ + 22);
        for (const AssetRecord* r : items) {
            auto* tile = grid->AddNew<VisualElement>();
            tile->AddClass("proj-tile");
            tile->SetInlineStyle(sz);
            tile->userJson["path"] = r->path;
            tile->userJson["folder"] = r->isFolder;
            tile->tooltip = r->path;
            std::string label = r->isFolder ? fs::path(r->path).filename().string() : fs::path(r->path).stem().string();
            if (r->type == AssetType::Texture) {
                auto* img = tile->AddNew<Image>();
                img->AddClass("proj-icon");
                img->source = r->path;
            } else {
                auto* icon = tile->AddNew<VisualElement>();
                icon->AddClass("proj-icon");
                AssetType type = r->type;
                bool folder = r->isFolder;
                Color col = ToColor(ProjectAssetColor(type));
                Color matColor{0, 0, 0, 0};
                if (type == AssetType::Material)
                    if (auto m = db.LoadMaterial(r->guid.ToString())) matColor = {std::clamp(m->color.r, 0.0f, 1.0f), std::clamp(m->color.g, 0.0f, 1.0f), std::clamp(m->color.b, 0.0f, 1.0f), 1};
                std::string glyph = ProjectAssetGlyph(type);
                icon->generateVisualContent = [folder, type, col, matColor, glyph](Painter& p, const Rect& r0) {
                    float s = std::min(r0.w, r0.h);
                    Rect r{(r0.w - s) * 0.5f, (r0.h - s) * 0.5f, s, s};
                    if (folder) { DrawFolderShape(p, r, col); return; }
                    if (type == AssetType::Material) {
                        float a = s * 0.42f, b = s * 0.34f, ra[4] = {a, a, a, a}, rb[4] = {b, b, b, b};
                        p.FillRect({r.x + s * 0.5f - a, r.y + s * 0.5f - a, a * 2, a * 2}, col, ra);
                        p.FillRect({r.x + s * 0.5f - b, r.y + s * 0.5f - b, b * 2, b * 2}, matColor, rb);
                        return;
                    }
                    float rad[4] = {6, 6, 6, 6}, w[4] = {2, 2, 2, 2};
                    Color cs[4] = {col, col, col, col};
                    p.FillRect(r, {0.157f, 0.165f, 0.188f, 1}, rad);
                    p.Border(r, w, cs, rad);
                    TextLayout t = LayoutText(glyph, "", std::max(11.0f, s * 0.22f), 1.0f, 0, false, TextAnchor::UpperLeft, 0);
                    p.Text(t, {r.x + (s - t.width) * 0.5f, r.y + (s - t.height) * 0.5f}, col);
                };
            }
            // Version-control badge.
            const VcsState* vs = VcsStateOf(r->path);
            bool locked = vcs_.locks.contains(r->path);
            if (vs || locked) {
                const char* g = "M";
                Color bc = ToColor(IM_COL32(240, 170, 60, 255));
                if (locked) { g = "L"; bc = ToColor(IM_COL32(220, 90, 90, 255)); }
                else switch (*vs) {
                    case VcsState::Added: g = "+"; bc = ToColor(IM_COL32(90, 200, 110, 255)); break;
                    case VcsState::Untracked: g = "?"; bc = ToColor(IM_COL32(150, 150, 160, 255)); break;
                    case VcsState::Deleted: g = "-"; bc = ToColor(IM_COL32(230, 80, 80, 255)); break;
                    case VcsState::Conflicted: g = "!"; bc = ToColor(IM_COL32(230, 80, 220, 255)); break;
                    case VcsState::Renamed: g = "R"; bc = ToColor(IM_COL32(110, 170, 240, 255)); break;
                    default: break;
                }
                std::string glyph = g;
                auto* badge = tile->AddNew<VisualElement>();
                char bs[96];
                std::snprintf(bs, sizeof(bs), "position: absolute; left: %gpx; top: %gpx; width: 16px; height: 16px", tileSize_ - 18, tileSize_ - 18);
                badge->SetInlineStyle(bs);
                badge->pickingMode = PickingMode::Ignore;
                badge->generateVisualContent = [bc, glyph](Painter& p, const Rect& r) {
                    float rad[4] = {8, 8, 8, 8};
                    p.FillRect(r, bc, rad);
                    TextLayout t = LayoutText(glyph, "", 11, 1.0f, 0, false, TextAnchor::UpperLeft, 0);
                    p.Text(t, {(r.w - t.width) * 0.5f, (r.h - t.height) * 0.5f}, {0.08f, 0.08f, 0.1f, 1});
                };
            }
            tile->AddNew<Label>(label)->AddClass("proj-label");
        }
        if (items.empty()) grid->AddNew<Label>(projectFilter_.empty() ? "This folder is empty." : "No assets match the search.")->AddClass("proj-empty");
    }
    if (g_p.selectedShown != selectedAsset_) {
        g_p.selectedShown = selectedAsset_;
        for (int i = 0; i < grid->ChildCount(); ++i) {
            VisualElement* t = grid->ChildAt(i);
            t->EnableClass("proj-tile--selected", t->userJson.is_object() && t->userJson.value("path", "") == selectedAsset_ && !selectedAsset_.empty());
        }
    }

    // Rename in place (F2, context menu "Rename", new folders).
    if (!renamingAsset_.empty() && g_p.renaming != renamingAsset_) {
        if (g_p.renameField) { g_p.renameField->RemoveFromHierarchy(); g_p.renameField = nullptr; }
        host.Panel().Update(0);
        VisualElement* tile = nullptr;
        for (int i = 0; i < grid->ChildCount(); ++i)
            if (grid->ChildAt(i)->userJson.is_object() && grid->ChildAt(i)->userJson.value("path", "") == renamingAsset_) tile = grid->ChildAt(i);
        if (tile) {
            Rect wb = tile->WorldBound();
            auto field = std::make_unique<TextField>();
            field->AddClass("proj-rename");
            char b[128];
            std::snprintf(b, sizeof(b), "left: %gpx; top: %gpx; width: %gpx", wb.x - 6, wb.Bottom() - 22, wb.w + 12);
            field->SetInlineStyle(b);
            bool folder = tile->userJson.value("folder", false);
            field->SetValue(folder ? fs::path(renamingAsset_).filename().string() : fs::path(renamingAsset_).stem().string(), false);
            TextField* raw = field.get();
            std::string target = renamingAsset_;
            raw->input->onCommit = [this, raw, target] {
                if (g_p.renameField != raw) return;
                RenameAsset(target, raw->Value());
                renamingAsset_.clear();
                g_p.renaming.clear();
                g_p.renameField = nullptr;
                raw->Schedule([raw] { raw->RemoveFromHierarchy(); }, 0);
            };
            host.Panel().Overlay()->HierarchyAdd(std::move(field));
            raw->input->Focus();
            raw->input->SelectAll();
            g_p.renameField = raw;
            g_p.renaming = renamingAsset_;
        } else {
            renamingAsset_.clear();
        }
    }

    host.Draw("project");

    // Menus (immediate-mode popups, they include script-registered items).
    if (g_p.pendingCreate) { ImGui::OpenPopup("##uitkprojcreate"); g_p.pendingCreate = false; }
    if (ImGui::BeginPopup("##uitkprojcreate")) { DrawProjectCreateItems(); ImGui::EndPopup(); }
    if (g_p.pendingContext) { ImGui::OpenPopup("##uitkprojctx"); g_p.pendingContext = false; }
    std::string deleteRequest;
    if (ImGui::BeginPopup("##uitkprojctx")) {
        if (const AssetRecord* r = db.FindByPath(g_p.contextPath)) DrawAssetContextItems(*r, deleteRequest);
        ImGui::EndPopup();
    }
    if (g_p.pendingBackground) { ImGui::OpenPopup("##uitkprojbg"); g_p.pendingBackground = false; }
    if (ImGui::BeginPopup("##uitkprojbg")) { DrawProjectBackgroundItems(); ImGui::EndPopup(); }
    if (!deleteRequest.empty()) {
        dialogText_ = deleteRequest;
        dialog_ = Dialog::DeleteAsset;
    }
    if (ImGui::IsWindowFocused(ImGuiFocusedFlags_RootAndChildWindows) && !host.Panel().WantsTextInput() && ImGui::IsKeyPressed(ImGuiKey_F2) &&
        !selectedAsset_.empty()) {
        renamingAsset_ = selectedAsset_;
        focusRename_ = true;
    }
}

}  // namespace prism::editor
