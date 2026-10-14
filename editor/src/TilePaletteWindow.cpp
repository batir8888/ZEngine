// Tilemaps in the editor (FR-2D-02): the Tile Palette window (palettes, brushes, tools), painting in the Scene view,
// the tile asset inspector and tilemap creation.
#include "EditorApp.h"
#include "ImTk.h"
#include "CanvasUITK.h"
#include "DockUITK.h"
#include "EditorUtil.h"
#include "UIToolkitHost.h"
#include "imgui.h"
#include "prism/Tilemap.h"

namespace prism::editor {

namespace {
const char* kToolNames[] = {"Select", "Brush", "Box", "Fill", "Erase", "Pick"};
const char* kToolKeys[] = {"S", "B", "U", "G", "D", "I"};

// Applies a brush orientation (quarter turns, flips) to a cell offset.
void OrientOffset(int& dx, int& dy, uint8_t flags) {
    if (flags & kTileFlipX) dx = -dx;
    if (flags & kTileFlipY) dy = -dy;
    for (int i = 0; i < (flags & kTileRotMask); ++i) { int t = dx; dx = -dy; dy = t; }
}

uint8_t ComposeFlags(uint8_t cell, uint8_t brush) {
    uint8_t rot = (uint8_t)(((cell & kTileRotMask) + (brush & kTileRotMask)) & kTileRotMask);
    return (uint8_t)(rot | ((cell ^ brush) & (kTileFlipX | kTileFlipY)));
}
}  // namespace

// ------------------------------------------------------------------ helpers
Tilemap* EditorApp::TileTarget() {
    Scene& scene = Engine::Get().GetScene();
    auto* tm = dynamic_cast<Tilemap*>(scene.FindComponent(tiles_.target));
    if (!tm) {
        // Fall back to the selected object's tilemap.
        if (GameObject* sel = SelectedObject())
            if (auto* t = sel->GetComponent<Tilemap>()) { tiles_.target = t->id; return t; }
        return nullptr;
    }
    return tm;
}

bool EditorApp::DrawTileSprite(const std::string& tileRef, ImVec2 size, int frameOverride) {
    auto t = TileLibrary::Load(tileRef);
    if (!t) return false;
    int frame = frameOverride >= 0 ? frameOverride : (t->frames.empty() ? 0 : t->frames[0]);
    return DrawSheetCell(t->sprite, t->columns, t->rows, frame, size, t->color);
}

bool EditorApp::DrawSheetCell(const std::string& sheet, int columns, int rows, int frame, ImVec2 size, Color tint, ImDrawList* dl, ImVec2 at) {
    int cols = std::max(columns, 1), rws = std::max(rows, 1);
    frame = std::clamp(frame, 0, cols * rws - 1);
    ImVec2 uv0((float)(frame % cols) / cols, (float)(frame / cols) / rws), uv1(uv0.x + 1.0f / cols, uv0.y + 1.0f / rws);
    ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(tint.r, tint.g, tint.b, tint.a));
    void* srv = nullptr;
    if (!sheet.empty())
        if (auto tex = AssetDatabase::Get().LoadTexture(sheet)) srv = renderer_.TextureView(*tex);
    if (dl) {
        if (srv) dl->AddImage((ImTextureID)(intptr_t)srv, at, ImVec2(at.x + size.x, at.y + size.y), uv0, uv1, col);
        else dl->AddRectFilled(at, ImVec2(at.x + size.x, at.y + size.y), col);
        return true;
    }
    // An item (UI Toolkit or ImGui): the cell, with an optional highlight outline.
    ImU32 outline = sheetCellOutline_;
    sheetCellOutline_ = 0;
    ui::Draw("##cell", size, [srv, size, uv0, uv1, col, outline](ui::Drawing& d) {
        if (srv) d.Image((ImTextureID)(intptr_t)srv, ImVec2(0, 0), size, uv0, uv1, col);
        else d.Rect(ImVec2(0, 0), size, col);
        if (outline) d.Rect(ImVec2(0, 0), size, outline, 0, false, 2.0f);
    });
    return true;
}

std::string EditorApp::CreateTileAsset(const std::string& folder, const std::string& name, const TileAsset& t) {
    auto& db = AssetDatabase::Get();
    std::string rel = db.UniquePath(folder, name, ".tile");
    WriteTextFile(db.AbsolutePath(rel), t.ToJson().dump(2));
    db.Refresh();
    return rel;
}

std::string EditorApp::CreatePaletteAsset(const std::string& folder, const std::string& name) {
    auto& db = AssetDatabase::Get();
    std::string rel = db.UniquePath(folder, name, ".palette");
    WriteTextFile(db.AbsolutePath(rel), TilePaletteAsset{}.ToJson().dump(2));
    db.Refresh();
    return rel;
}

// Cuts a sprite sheet into one tile per cell (next to the palette) and lays them out in the palette.
int EditorApp::SliceSheetIntoPalette(const std::string& paletteRef, const std::string& sheetPath, int columns, int rows) {
    auto& db = AssetDatabase::Get();
    auto pal = TileLibrary::LoadPalette(paletteRef);
    std::string sheetRef = db.RefFromPath(sheetPath);
    if (!pal || sheetRef.empty()) return 0;
    TilePaletteAsset p = *pal;
    std::string folder = fs::path(db.PathFromRef(paletteRef)).parent_path().generic_string();
    std::string stem = fs::path(sheetPath).stem().string();
    int top = 0;   // place below the existing tiles
    for (auto& c : p.cells) top = std::min(top, c.y - 1);
    if (p.cells.empty()) top = 0;
    std::vector<std::string> made;
    for (int i = 0; i < columns * rows; ++i) {
        TileAsset t;
        t.sprite = sheetRef;
        t.columns = columns;
        t.rows = rows;
        t.frames = {i};
        std::string rel = db.UniquePath(folder, stem + "_" + std::to_string(i), ".tile");
        WriteTextFile(db.AbsolutePath(rel), t.ToJson().dump(2));
        made.push_back(rel);
    }
    db.Refresh();
    for (int i = 0; i < (int)made.size(); ++i) p.cells.push_back({i % columns, top - i / columns, db.RefFromPath(made[i])});
    TileLibrary::SavePalette(paletteRef, p);
    return (int)made.size();
}

void EditorApp::CreateTilemapObject(int layout) {
    static const char* kNames[] = {"Tilemap", "Tilemap (Hexagon)", "Tilemap (Isometric)", "Tilemap (Hexagon flat)"};
    GameObject* sel = SelectedObject();
    GameObject* gridGo = sel && sel->GetComponent<Grid>() && sel->GetComponent<Grid>()->cellLayout == layout ? sel : nullptr;
    if (!gridGo) {
        gridGo = CreateObject("Grid");
        auto* g = static_cast<Grid*>(gridGo->AddComponent("Grid"));
        g->cellLayout = layout;
        if (layout == (int)GridLayout::Isometric) g->cellSize = {1, 0.5f, 0};
        if (layout == (int)GridLayout::Hexagon) g->cellSize = {1, 1.1547f, 0};
        if (layout == (int)GridLayout::HexagonFlat) g->cellSize = {1.1547f, 1, 0};
    }
    GameObject* map = Engine::Get().GetScene().Create(kNames[std::clamp(layout, 0, 3)]);
    map->transform->SetParent(gridGo->transform, false);
    map->AddComponent("Tilemap");
    map->AddComponent("TilemapRenderer");
    Select(map->id);
    tiles_.target = map->GetComponent<Tilemap>()->id;
    showTilePalette_ = true;
    if (tiles_.tool == 0) tiles_.tool = 1;
    MarkChanged("Create Tilemap");
}

// ------------------------------------------------------------------ painting
void EditorApp::PaintBrushAt(Tilemap& tm, int x, int y) {
    for (auto& b : tiles_.brush) {
        int dx = b.dx, dy = b.dy;
        OrientOffset(dx, dy, tiles_.flags);
        tm.SetTile(x + dx, y + dy, b.tile, ComposeFlags(b.flags, tiles_.flags));
    }
}

void EditorApp::EraseBrushAt(Tilemap& tm, int x, int y) {
    if (tiles_.brush.empty()) { tm.SetTile(x, y, ""); return; }
    for (auto& b : tiles_.brush) {
        int dx = b.dx, dy = b.dy;
        OrientOffset(dx, dy, tiles_.flags);
        tm.SetTile(x + dx, y + dy, "");
    }
}

void EditorApp::BoxFillBrush(Tilemap& tm, int x0, int y0, int x1, int y1, bool erase) {
    if (x0 > x1) std::swap(x0, x1);
    if (y0 > y1) std::swap(y0, y1);
    if (erase || tiles_.brush.empty()) { tm.BoxFill(x0, y0, x1, y1, ""); return; }
    // The brush pattern repeats over the box.
    int bx0 = INT32_MAX, by0 = INT32_MAX, bx1 = INT32_MIN, by1 = INT32_MIN;
    std::vector<TilesState::BrushCell> cells = tiles_.brush;
    for (auto& b : cells) {
        OrientOffset(b.dx, b.dy, tiles_.flags);
        bx0 = std::min(bx0, b.dx); by0 = std::min(by0, b.dy); bx1 = std::max(bx1, b.dx); by1 = std::max(by1, b.dy);
    }
    int bw = bx1 - bx0 + 1, bh = by1 - by0 + 1;
    for (int y = y0; y <= y1; ++y)
        for (int x = x0; x <= x1; ++x) {
            int ox = ((x - x0) % bw) + bx0, oy = ((y - y0) % bh) + by0;
            for (auto& b : cells)
                if (b.dx == ox && b.dy == oy) tm.SetTile(x, y, b.tile, ComposeFlags(b.flags, tiles_.flags));
        }
}

bool EditorApp::TilemapSceneTool(const Ray& ray) {
    if (!showTilePalette_ || tiles_.tool == 0 || Engine::Get().State() != PlayState::Edit) return false;
    Tilemap* tm = TileTarget();
    Grid* grid = tm ? tm->GetGrid() : nullptr;
    if (!tm || !grid) return false;
    ImGuiIO& io = ImGui::GetIO();
    if (sceneHovered_ && !io.WantTextInput) {
        for (int i = 0; i < 6; ++i)
            if (ImGui::IsKeyPressed((ImGuiKey)(ImGuiKey_A + (kToolKeys[i][0] - 'A')), false) && !io.KeyCtrl) tiles_.tool = i;
        if (ImGui::IsKeyPressed(ImGuiKey_LeftBracket, false)) tiles_.flags = (uint8_t)((tiles_.flags & ~kTileRotMask) | ((tiles_.flags + 1) & kTileRotMask));
        if (ImGui::IsKeyPressed(ImGuiKey_RightBracket, false)) tiles_.flags = (uint8_t)((tiles_.flags & ~kTileRotMask) | ((tiles_.flags + 3) & kTileRotMask));
        if (tiles_.tool == 0) return false;
    }
    // Mouse ray against the tilemap plane (z = 0 in the tilemap's space).
    const Mat4& world = tm->gameObject->transform->LocalToWorld();
    Mat4 inv = world.Inverse();
    Vec3 o = inv.TransformPoint(ray.origin), d = inv.TransformDir(ray.dir);
    if (std::fabs(d.z) < 1e-6f) return false;
    float t = -o.z / d.z;
    if (t < 0) return false;
    Vec3 hit = o + d * t;
    int cx = 0, cy = 0;
    grid->LocalToCell(hit, cx, cy);
    tiles_.hoverX = cx;
    tiles_.hoverY = cy;

    // Context grid around the cursor and the brush footprint.
    auto outline = [&](int x, int y, Color c) {
        std::vector<Vec2> s = grid->CellShape(x, y);
        for (size_t i = 0; i < s.size(); ++i) {
            Vec2 a = s[i], b = s[(i + 1) % s.size()];
            renderer_.DrawLine(world.TransformPoint({a.x, a.y, 0}), world.TransformPoint({b.x, b.y, 0}), c, false);
        }
    };
    for (int y = cy - 6; y <= cy + 6; ++y)
        for (int x = cx - 6; x <= cx + 6; ++x) {
            float dd = std::sqrt((float)((x - cx) * (x - cx) + (y - cy) * (y - cy)));
            if (dd <= 6.0f) outline(x, y, {1, 1, 1, 0.22f * (1.0f - dd / 6.5f)});
        }
    Color hot = tiles_.tool == 4 ? Color{1.0f, 0.35f, 0.3f, 1} : Color{0.35f, 0.85f, 1.0f, 1};
    if (tiles_.boxing) {
        int x0 = std::min(tiles_.boxX, cx), x1 = std::max(tiles_.boxX, cx), y0 = std::min(tiles_.boxY, cy), y1 = std::max(tiles_.boxY, cy);
        for (int y = y0; y <= y1; ++y)
            for (int x = x0; x <= x1; ++x) outline(x, y, hot);
    } else if ((tiles_.tool == 1 || tiles_.tool == 4) && !tiles_.brush.empty()) {
        for (auto& b : tiles_.brush) {
            int dx = b.dx, dy = b.dy;
            OrientOffset(dx, dy, tiles_.flags);
            outline(cx + dx, cy + dy, hot);
        }
    } else {
        outline(cx, cy, hot);
    }

    if (!sceneHovered_ || cameraDrag_ != 0 || io.KeyAlt) return true;
    bool changed = false;
    if (ImGui::IsMouseClicked(0)) {
        tiles_.stroking = true;
        tiles_.lastX = INT32_MIN;
        if (tiles_.tool == 2) { tiles_.boxing = true; tiles_.boxX = cx; tiles_.boxY = cy; }
        if (tiles_.tool == 3 && !tiles_.brush.empty()) {
            changed = tm->FloodFill(cx, cy, tiles_.brush[0].tile, ComposeFlags(tiles_.brush[0].flags, tiles_.flags)) > 0;
        }
        if (tiles_.tool == 5) {
            tiles_.brush.clear();
            if (const Tilemap::Cell* c = tm->GetCell(cx, cy)) tiles_.brush.push_back({0, 0, tm->GetTile(cx, cy), c->flags});
            tiles_.flags = 0;
            tiles_.tool = 1;
        }
    }
    if (tiles_.stroking && ImGui::IsMouseDown(0) && (cx != tiles_.lastX || cy != tiles_.lastY)) {
        if (tiles_.tool == 1 && !tiles_.brush.empty()) { PaintBrushAt(*tm, cx, cy); changed = true; }
        if (tiles_.tool == 4) { EraseBrushAt(*tm, cx, cy); changed = true; }
        tiles_.lastX = cx;
        tiles_.lastY = cy;
    }
    if (ImGui::IsMouseReleased(0)) {
        if (tiles_.boxing) {
            BoxFillBrush(*tm, tiles_.boxX, tiles_.boxY, cx, cy, io.KeyShift);
            changed = true;
        }
        tiles_.boxing = false;
        tiles_.stroking = false;
    }
    if (changed) MarkChanged("Paint Tiles");
    return true;
}

// ------------------------------------------------------------------ window
void EditorApp::DrawTilePaletteWindow() {
    ImGui::SetNextWindowSize(ImVec2(420, 460), ImGuiCond_FirstUseEver);
    if (!DockBegin("Tile Palette", &showTilePalette_)) { ImGui::End(); return; }
    auto& db = AssetDatabase::Get();
    Scene& scene = Engine::Get().GetScene();

    // Header: a UI Toolkit strip (below, the IMGUI version).
    const bool uitk = uitkWindowsEnabled_;
    if (uitk) {
        ToolkitWindow("Tile Palette Header", [this](UITKForm& f) { BuildTilePaletteHeaderUI(f); }, nullptr, TilePaletteHeaderHeight());
    } else {
        // Tools.
        for (int i = 0; i < 6; ++i) {
            if (i) ImGui::SameLine(0, 3);
            bool on = tiles_.tool == i;
            if (on) ImGui::PushStyleColor(ImGuiCol_Button, ImGui::GetStyleColorVec4(ImGuiCol_ButtonActive));
            if (ImGui::Button(kToolNames[i])) tiles_.tool = i;
            if (on) ImGui::PopStyleColor();
            if (ImGui::IsItemHovered()) ImGui::SetTooltip("%s (%s)", kToolNames[i], kToolKeys[i]);
        }
        ImGui::SameLine(0, 10);
        if (ImGui::Button("Rot")) tiles_.flags = (uint8_t)((tiles_.flags & ~kTileRotMask) | ((tiles_.flags + 1) & kTileRotMask));
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Rotate the brush 90 degrees ([ / ])");
        ImGui::SameLine(0, 3);
        bool fx = tiles_.flags & kTileFlipX, fy = tiles_.flags & kTileFlipY;
        if (ImGui::Checkbox("X", &fx)) tiles_.flags ^= kTileFlipX;
        ImGui::SameLine(0, 3);
        if (ImGui::Checkbox("Y", &fy)) tiles_.flags ^= kTileFlipY;

        // Active tilemap.
        Tilemap* target = TileTarget();
        ImGui::SetNextItemWidth(-90);
        std::string tname = target ? target->gameObject->name : std::string("(none)");
        if (ImGui::BeginCombo("Tilemap", tname.c_str())) {
            for (Tilemap* t : scene.FindAll<Tilemap>())
                if (ImGui::Selectable((t->gameObject->name + "##" + std::to_string(t->id)).c_str(), target == t)) tiles_.target = t->id;
            ImGui::EndCombo();
        }
        if (!target) ImGui::TextDisabled("Create one: GameObject > 2D Object > Tilemap");

        // Palette.
        std::string palPath = db.PathFromRef(tiles_.palette);
        std::string pname = palPath.empty() ? std::string("(none)") : fs::path(palPath).stem().string();
        ImGui::SetNextItemWidth(-90);
        if (ImGui::BeginCombo("Palette", pname.c_str())) {
            for (auto& r : db.All())
                if (r.type == AssetType::TilePalette && ImGui::Selectable(fs::path(r.path).stem().string().c_str(), r.guid.ToString() == tiles_.palette))
                    tiles_.palette = r.guid.ToString();
            ImGui::Separator();
            if (ImGui::Selectable("Create New Palette...")) tiles_.palette = db.RefFromPath(CreatePaletteAsset(currentFolder_, "New Palette"));
            ImGui::EndCombo();
        }
    }
    Tilemap* target = TileTarget();
    (void)target;
    auto pal = TileLibrary::LoadPalette(tiles_.palette);
    if (!uitk) {
        ImGui::SameLine();
        ImGui::Checkbox("Edit", &tiles_.editPalette);
        if (ImGui::IsItemHovered()) ImGui::SetTooltip("Edit the palette: drop tiles or sprite sheets, right-click a tile to remove it");
    }

    // Palette canvas (a UI Toolkit canvas).
    ImVec2 avail = ImGui::GetContentRegionAvail();
    float infoH = 54;
    ImVec2 c0 = ImGui::GetCursorScreenPos();
    ImVec2 csz(std::max(avail.x, 50.0f), std::max(avail.y - infoH, 60.0f));
    ImVec2 c1(c0.x + csz.x, c0.y + csz.y);
    bool openSlice = false;
    static UITKCanvas* palette = new UITKCanvas("Tile Palette");
    palette->Draw(renderer_, "##palcanvas", csz, [&](UITKCanvas& dl) {
        const bool hovered = dl.hovered;
        const ImVec2 p0 = dl.Origin(), p1 = dl.Max();
        dl.AddRectFilled(p0, p1, IM_COL32(32, 33, 37, 255));
        dl.PushClipRect(p0, p1);
        float z = tiles_.zoom;
        if (hovered && dl.wheel != 0) tiles_.zoom = std::clamp(z * (dl.wheel > 0 ? 1.15f : 1 / 1.15f), 16.0f, 128.0f);
        if (dl.Dragging(2)) {
            tiles_.pan.x += dl.mouseDelta.x;
            tiles_.pan.y += dl.mouseDelta.y;
        }
        ImVec2 origin(p0.x + 12 + tiles_.pan.x, p0.y + 12 + tiles_.pan.y);
        auto cellPos = [&](int x, int y) { return ImVec2(origin.x + x * z, origin.y + (-y) * z); };   // palette y grows upwards
        ImVec2 m = dl.mouse;
        int mx = (int)std::floor((m.x - origin.x) / z), my = -(int)std::floor((m.y - origin.y) / z);
        // One cell of a sprite sheet (the tile's first frame), or its tint when it has no sheet.
        auto sheetCell = [&](const TileAsset& t, ImVec2 at, ImVec2 size) {
            int cols = std::max(t.columns, 1), rws = std::max(t.rows, 1);
            int frame = std::clamp(t.frames.empty() ? 0 : t.frames[0], 0, cols * rws - 1);
            ImVec2 uv0((float)(frame % cols) / cols, (float)(frame / cols) / rws), uv1(uv0.x + 1.0f / cols, uv0.y + 1.0f / rws);
            ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(t.color.r, t.color.g, t.color.b, t.color.a));
            std::shared_ptr<Texture> tex = t.sprite.empty() ? nullptr : db.LoadTexture(t.sprite);
            if (tex) dl.AddImage(tex.get(), at, ImVec2(at.x + size.x, at.y + size.y), uv0, uv1, col);
            else dl.AddRectFilled(at, ImVec2(at.x + size.x, at.y + size.y), col);
        };
        if (pal) {
            for (auto& c : pal->cells) {
                ImVec2 p = cellPos(c.x, c.y);
                auto t = TileLibrary::Load(c.tile);
                if (t) sheetCell(*t, ImVec2(p.x + 1, p.y + 1), ImVec2(z - 2, z - 2));
                else dl.AddRect(p, ImVec2(p.x + z, p.y + z), IM_COL32(200, 80, 80, 255));
                if (t && t->kind != TileAsset::Simple)
                    dl.AddText(ImVec2(p.x + 3, p.y + 2), IM_COL32(255, 255, 255, 220), t->kind == TileAsset::Rule ? "R" : "A");
            }
            // Brush highlight.
            for (auto& c : pal->cells)
                for (auto& b : tiles_.brush)
                    if (b.tile == c.tile && tiles_.brushFromPalette) {
                        ImVec2 p = cellPos(c.x, c.y);
                        dl.AddRect(p, ImVec2(p.x + z, p.y + z), IM_COL32(90, 200, 255, 255), 0, 2.0f);
                    }
            // Hovered cell.
            if (hovered && !tiles_.palDrag) dl.AddRect(cellPos(mx, my), ImVec2(cellPos(mx, my).x + z, cellPos(mx, my).y + z), IM_COL32(255, 255, 255, 60));
        } else {
            dl.AddText(ImVec2(p0.x + 12, p0.y + 12), IM_COL32(170, 170, 170, 255), "No palette. Choose or create one above,");
            dl.AddText(ImVec2(p0.x + 12, p0.y + 30), IM_COL32(170, 170, 170, 255), "then drop a sprite sheet or tiles here.");
        }
        // Selection: click picks one tile, drag picks a block (the brush keeps its layout).
        if (pal && dl.Clicked(0)) { tiles_.palDrag = true; tiles_.palX0 = mx; tiles_.palY0 = my; }
        if (tiles_.palDrag) {
            int x0 = std::min(tiles_.palX0, mx), x1 = std::max(tiles_.palX0, mx), y0 = std::min(tiles_.palY0, my), y1 = std::max(tiles_.palY0, my);
            dl.AddRect(cellPos(x0, y1), ImVec2(cellPos(x1, y0).x + z, cellPos(x1, y0).y + z), IM_COL32(255, 220, 90, 255), 0, 1.5f);
            if (!dl.Down(0) || !pal) {
                tiles_.palDrag = false;
                std::vector<TilesState::BrushCell> brush;
                if (pal)
                    for (auto& c : pal->cells)
                        if (c.x >= x0 && c.x <= x1 && c.y >= y0 && c.y <= y1) brush.push_back({c.x - x0, c.y - y0, c.tile, 0});
                if (!brush.empty()) {
                    tiles_.brush = brush;
                    tiles_.brushFromPalette = true;
                    tiles_.flags = 0;
                    if (tiles_.tool == 0 || tiles_.tool == 4 || tiles_.tool == 5) tiles_.tool = 1;
                    if (brush.size() == 1) { selectedAsset_ = db.PathFromRef(brush[0].tile); selected_ = 0; }
                }
            }
        }
        // Editing the palette: right-click removes, drops add.
        if (pal && tiles_.editPalette && dl.Clicked(1)) {
            TilePaletteAsset p = *pal;
            p.cells.erase(std::remove_if(p.cells.begin(), p.cells.end(), [&](auto& c) { return c.x == mx && c.y == my; }), p.cells.end());
            TileLibrary::SavePalette(tiles_.palette, p);
        }
        if (pal && dl.DragOver().is_object()) dl.AddRect(cellPos(mx, my), ImVec2(cellPos(mx, my).x + z, cellPos(mx, my).y + z), IM_COL32(90, 200, 255, 200), 0, 2.0f);
        dl.PopClipRect();
        const Json& drop = dl.Dropped();
        if (pal && drop.is_object() && drop.value("type", std::string()) == "asset") {
            std::string path = drop.value("path", std::string());
            const AssetRecord* r = db.FindByPath(path);
            if (r && r->type == AssetType::Tile) {
                TilePaletteAsset p = *pal;
                p.cells.erase(std::remove_if(p.cells.begin(), p.cells.end(), [&](auto& c) { return c.x == mx && c.y == my; }), p.cells.end());
                p.cells.push_back({mx, my, r->guid.ToString()});
                TileLibrary::SavePalette(tiles_.palette, p);
            } else if (r && r->type == AssetType::Texture) {
                // Ask how to cut the sheet; default: 32 px cells when the size allows.
                tiles_.slicePath = path;
                if (auto tex = db.LoadTexture(r->guid.ToString())) {
                    tiles_.sliceCols = tex->width % 32 == 0 ? std::max(1, tex->width / 32) : 1;
                    tiles_.sliceRows = tex->height % 32 == 0 ? std::max(1, tex->height / 32) : 1;
                }
                openSlice = true;
            }
        }
    });
    if (openSlice) {
        if (uitk) tiles_.sliceOpen = true;
        else ImGui::OpenPopup("Slice Sprite Sheet");
    }
    if (uitk && tiles_.sliceOpen)
        ToolkitModal("Slice Sprite Sheet", ImVec2(460, 0), [this](UITKForm& f) { BuildSliceSheetUI(f); }, [this] { return tiles_.sliceOpen; });
    if (!uitk && ImGui::BeginPopupModal("Slice Sprite Sheet", nullptr, ImGuiWindowFlags_AlwaysAutoResize)) {
        ImGui::TextUnformatted(tiles_.slicePath.c_str());
        ImGui::InputInt("Columns", &tiles_.sliceCols);
        ImGui::InputInt("Rows", &tiles_.sliceRows);
        tiles_.sliceCols = std::clamp(tiles_.sliceCols, 1, 64);
        tiles_.sliceRows = std::clamp(tiles_.sliceRows, 1, 64);
        if (ImGui::Button("Create Tiles")) {
            int n = SliceSheetIntoPalette(tiles_.palette, tiles_.slicePath, tiles_.sliceCols, tiles_.sliceRows);
            SetStatus("Created " + std::to_string(n) + " tiles from " + tiles_.slicePath);
            ImGui::CloseCurrentPopup();
        }
        ImGui::SameLine();
        if (ImGui::Button("Cancel")) ImGui::CloseCurrentPopup();
        ImGui::EndPopup();
    }

    // Status line: brush and hovered cell.
    ImGui::SetCursorScreenPos(ImVec2(c0.x, c1.y + 4));
    if (uitk) {
        ToolkitWindow("Tile Palette Status", [this](UITKForm& f) { BuildTilePaletteStatusUI(f); }, nullptr, std::max(20.0f, ImGui::GetContentRegionAvail().y), csz.x);
    } else {
        if (!tiles_.brush.empty()) {
            DrawTileSprite(tiles_.brush[0].tile, ImVec2(36, 36), -1);
            ImGui::SameLine();
            std::string bp = db.PathFromRef(tiles_.brush[0].tile);
            ImGui::BeginGroup();
            ImGui::Text("%s%s", bp.empty() ? "(runtime tile)" : fs::path(bp).stem().string().c_str(),
                        tiles_.brush.size() > 1 ? (" +" + std::to_string(tiles_.brush.size() - 1)).c_str() : "");
            ImGui::TextDisabled("rot %d%s%s   cell (%d, %d)", (tiles_.flags & kTileRotMask) * 90, (tiles_.flags & kTileFlipX) ? " flipX" : "",
                                (tiles_.flags & kTileFlipY) ? " flipY" : "", tiles_.hoverX, tiles_.hoverY);
            ImGui::EndGroup();
        } else {
            ImGui::TextDisabled("Pick a tile in the palette, then paint in the Scene view.");
        }
    }
    ImGui::End();
}

// ------------------------------------------------------------------ inspectors
void EditorApp::DrawTilemapInspector(Tilemap& tm) {
    ui::TextDisabled("%zu tiles, %zu tile assets", tm.CellCount(), tm.TileRefs().size());
    if (!tm.GetGrid()) ui::TextColored(ImVec4(1, 0.6f, 0.3f, 1), "Needs a Grid on this object or a parent.");
    if (ui::Button("Open Tile Palette")) { showTilePalette_ = true; tiles_.target = tm.id; if (tiles_.tool == 0) tiles_.tool = 1; }
    ui::SameLine();
    if (ui::Button("Clear All Tiles")) { tm.ClearAll(); MarkChanged("Clear Tiles"); }
}

void EditorApp::DrawTileAssetInspector(const std::string& ref) {
    auto cur = TileLibrary::Load(ref);
    if (!cur) { ui::TextDisabled("Could not read this tile."); return; }
    TileAsset t = *cur;
    bool changed = false;
    // Preview.
    DrawTileSprite(ref, ImVec2(64, 64), -1);
    ui::Spacing();
    static const char* kKinds[] = {"Tile", "Rule Tile", "Animated Tile"};
    ui::BeginField("Kind");
    if (ui::Combo("##kind", &t.kind, kKinds, 3)) changed = true;
    changed |= AssetPicker("Sprite Sheet", t.sprite, "Texture");
    ui::BeginField("Sheet Cells");
    int cr[2] = {t.columns, t.rows};
    if (ui::InputInt2("##cr", cr)) { t.columns = std::clamp(cr[0], 1, 64); t.rows = std::clamp(cr[1], 1, 64); changed = true; }
    ui::BeginField("Color");
    if (ui::ColorEdit4("##col", &t.color.r, ImGuiColorEditFlags_NoInputs)) changed = true;
    static const char* kColliders[] = {"None", "Sprite", "Grid"};
    ui::BeginField("Collider");
    if (ui::Combo("##coll", &t.collider, kColliders, 3)) changed = true;

    // Frame picker: the sheet with its cell grid; click selects (animated: click toggles frames in order).
    auto frameList = [](const std::vector<int>& f) {
        std::string s;
        for (int v : f) s += std::to_string(v) + " ";
        return s;
    };
    auto parseList = [](const std::string& s) {
        std::vector<int> out;
        std::istringstream is(s);
        int v;
        while (is >> v) out.push_back(v);
        return out;
    };
    auto sheetPicker = [&](std::vector<int>& frames, bool multi, const char* id) {
        float cell = std::clamp(ui::GetContentRegionAvail().x / std::max(t.columns, 1), 14.0f, 40.0f);
        ImGui::PushID(id);
        for (int i = 0; i < t.columns * t.rows; ++i) {
            if (i % t.columns) ui::SameLine(0, 2);
            bool sel = std::find(frames.begin(), frames.end(), i) != frames.end();
            if (sel) sheetCellOutline_ = IM_COL32(90, 200, 255, 255);
            DrawSheetCell(t.sprite, t.columns, t.rows, i, ImVec2(cell, cell), {1, 1, 1, 1});
            if (ui::IsItemClicked()) {
                if (!multi) frames = {i};
                else if (sel && frames.size() > 1) frames.erase(std::find(frames.begin(), frames.end(), i));
                else if (!sel) frames.push_back(i);
                changed = true;
            }
        }
        ImGui::PopID();
    };
    ui::SeparatorText(t.kind == TileAsset::Animated ? "Frames" : "Sprite");
    sheetPicker(t.frames, t.kind == TileAsset::Animated, "main");
    if (t.kind == TileAsset::Animated) {
        std::string fl = frameList(t.frames);
        ui::BeginField("Frame Order");
        if (ui::InputString("##fo", fl)) { auto v = parseList(fl); if (!v.empty()) { t.frames = v; changed = true; } }
        ui::BeginField("Speed (fps)");
        if (ui::DragFloat("##spd", &t.speed, 0.1f, 0.0f, 120.0f)) changed = true;
        ui::BeginField("Start Time");
        if (ui::DragFloat("##st", &t.startTime, 0.01f, 0.0f, 100.0f)) changed = true;
    }
    if (t.kind == TileAsset::Rule) {
        ui::SeparatorText("Rules (first match wins)");
        static const char* kTf[] = {"Fixed", "Rotated", "Mirror X", "Mirror Y", "Mirror XY"};
        static const char* kOut[] = {"Single", "Random", "Animation"};
        static const char* kRuleColl[] = {"(tile)", "None", "Sprite", "Grid"};
        int remove = -1, up = -1;
        for (size_t ri = 0; ri < t.rules.size(); ++ri) {
            auto& r = t.rules[ri];
            ImGui::PushID((int)ri);
            ui::BeginGroup();
            // 3x3 neighbour grid: green arrow = this tile, red cross = not this, empty = any.
            const int order[9] = {0, 1, 2, 3, -1, 4, 5, 6, 7};
            for (int g = 0; g < 9; ++g) {
                if (g % 3) ui::SameLine(0, 2);
                if (order[g] < 0) {
                    DrawSheetCell(t.sprite, t.columns, t.rows, r.frames.empty() ? 0 : r.frames[0], ImVec2(22, 22), {1, 1, 1, 1});
                    continue;
                }
                int& n = r.neighbors[order[g]];
                ImGui::PushID(g);
                // Neighbour cell: click cycles any / this / not this, right-click resets.
                int state = n;
                bool clicked = false;
                ui::Draw("##n", ImVec2(22, 22), [state](ui::Drawing& d) {
                    d.Rect(ImVec2(0, 0), ImVec2(22, 22), IM_COL32(52, 54, 60, 255), 3);
                    if (state == TileAsset::This) d.Rect(ImVec2(6, 6), ImVec2(16, 16), IM_COL32(90, 220, 120, 255), 5);
                    if (state == TileAsset::NotThis) {
                        d.Line(ImVec2(6, 6), ImVec2(16, 16), IM_COL32(240, 90, 80, 255), 2);
                        d.Line(ImVec2(16, 6), ImVec2(6, 16), IM_COL32(240, 90, 80, 255), 2);
                    }
                }, &clicked);
                if (clicked) { n = (n + 1) % 3; changed = true; }
                if (ui::IsItemClicked(1)) { n = 0; changed = true; }
                ImGui::PopID();
            }
            ui::EndGroup();
            ui::SameLine(0, 12);
            ui::BeginGroup();
            ui::SetNextItemWidth(110);
            if (ui::Combo("Transform", &r.transform, kTf, 5)) changed = true;
            ui::SetNextItemWidth(110);
            if (ui::Combo("Output", &r.output, kOut, 3)) changed = true;
            std::string fl = frameList(r.frames);
            ui::SetNextItemWidth(110);
            if (ui::InputString("Frames", fl)) { auto v = parseList(fl); if (!v.empty()) { r.frames = v; changed = true; } }
            if (r.output == TileAsset::Animation) {
                ui::SetNextItemWidth(110);
                if (ui::DragFloat("Speed", &r.speed, 0.1f, 0.0f, 120.0f)) changed = true;
            }
            int rc = r.collider + 1;
            ui::SetNextItemWidth(110);
            if (ui::Combo("Collider", &rc, kRuleColl, 4)) { r.collider = rc - 1; changed = true; }
            if (ui::SmallButton("Up") && ri > 0) up = (int)ri;
            ui::SameLine();
            if (ui::SmallButton("Remove")) remove = (int)ri;
            ui::EndGroup();
            ui::Separator();
            ImGui::PopID();
        }
        if (up > 0) { std::swap(t.rules[up], t.rules[up - 1]); changed = true; }
        if (remove >= 0) { t.rules.erase(t.rules.begin() + remove); changed = true; }
        if (ui::Button("Add Rule")) { t.rules.push_back({}); t.rules.back().frames = {t.frames.empty() ? 0 : t.frames[0]}; changed = true; }
        ui::TextDisabled("Neighbours: click cycles any / this tile / not this tile.");
    }
    if (changed) TileLibrary::Save(ref, t);
}

// ------------------------------------------------------------------ automation
bool EditorApp::TileTestCommand(const std::string& c) {
    auto& db = AssetDatabase::Get();
    Scene& scene = Engine::Get().GetScene();
    auto ints = [](const std::string& s) {
        std::vector<int> v;
        std::istringstream is(s);
        int x;
        while (is >> x) v.push_back(x);
        return v;
    };
    if (c == "tile-palette") { showTilePalette_ = true; return true; }
    if (c == "new-scene") { Engine::Get().NewScene("Untitled"); Select(0); tiles_.target = 0; return true; }
    if (c.rfind("scene-2d:", 0) == 0) {   // scene-2d:x y halfHeight — 2D scene view framing (x, y)
        float x = 0, y = 0, h = 5;
        std::sscanf(c.c_str() + 9, "%f %f %f", &x, &y, &h);
        if (!cam_.mode2D) { cam_.ortho3D = cam_.ortho; cam_.ortho = true; }
        cam_.mode2D = true;
        cam_.yaw = cam_.pitch = 0;
        cam_.pivotDistance = h / std::tan(cam_.fov * 0.5f * kDeg2Rad);
        cam_.position = {x, y, -50};
        return true;
    }
    if (c.rfind("create-tilemap:", 0) == 0) { CreateTilemapObject(std::atoi(c.c_str() + 15)); return true; }
    if (c.rfind("tile-target:", 0) == 0) {   // tile-target:<object name>
        GameObject* go = scene.FindByName(c.substr(12));
        if (go && go->GetComponent<Tilemap>()) { tiles_.target = go->GetComponent<Tilemap>()->id; showTilePalette_ = true; }
        return true;
    }
    if (c.rfind("create-palette:", 0) == 0) {   // create-palette:<folder>|<name>
        std::string a = c.substr(15);
        size_t bar = a.find('|');
        tiles_.palette = db.RefFromPath(CreatePaletteAsset(a.substr(0, bar), bar == std::string::npos ? "New Palette" : a.substr(bar + 1)));
        showTilePalette_ = true;
        return true;
    }
    if (c.rfind("palette-select:", 0) == 0) { tiles_.palette = db.RefFromPath(c.substr(15)); showTilePalette_ = true; return true; }
    if (c.rfind("palette-slice:", 0) == 0) {   // palette-slice:<sheet path>|columns rows
        std::string a = c.substr(14);
        size_t bar = a.find('|');
        auto v = ints(a.substr(bar + 1));
        if (v.size() >= 2) SliceSheetIntoPalette(tiles_.palette, a.substr(0, bar), v[0], v[1]);
        return true;
    }
    if (c.rfind("tile-brush:", 0) == 0) {   // tile-brush:<tile path>  or  tile-brush:palette x0 y0 x1 y1
        std::string a = c.substr(11);
        tiles_.brush.clear();
        tiles_.flags = 0;
        if (a.rfind("palette ", 0) == 0) {
            auto v = ints(a.substr(8));
            if (auto pal = TileLibrary::LoadPalette(tiles_.palette); pal && v.size() >= 4)
                for (auto& pc : pal->cells)
                    if (pc.x >= v[0] && pc.x <= v[2] && pc.y >= v[1] && pc.y <= v[3]) tiles_.brush.push_back({pc.x - v[0], pc.y - v[1], pc.tile, 0});
            tiles_.brushFromPalette = true;
        } else {
            tiles_.brush.push_back({0, 0, db.RefFromPath(a), 0});
            tiles_.brushFromPalette = false;
            selectedAsset_ = a;   // shows the tile in the Inspector
            selected_ = 0;
        }
        if (tiles_.tool == 0) tiles_.tool = 1;
        return true;
    }
    if (c.rfind("tile-flags:", 0) == 0) { tiles_.flags = (uint8_t)std::atoi(c.c_str() + 11); return true; }
    if (c.rfind("tile-tool:", 0) == 0) { tiles_.tool = std::clamp(std::atoi(c.c_str() + 10), 0, 5); return true; }
    Tilemap* tm = TileTarget();
    if (c.rfind("tile-paint:", 0) == 0) {   // tile-paint:x y
        auto v = ints(c.substr(11));
        if (tm && v.size() >= 2) { PaintBrushAt(*tm, v[0], v[1]); MarkChanged("Paint Tiles"); }
        return true;
    }
    if (c.rfind("tile-box:", 0) == 0) {   // tile-box:x0 y0 x1 y1
        auto v = ints(c.substr(9));
        if (tm && v.size() >= 4) { BoxFillBrush(*tm, v[0], v[1], v[2], v[3], false); MarkChanged("Paint Tiles"); }
        return true;
    }
    if (c.rfind("tile-erase:", 0) == 0) {
        auto v = ints(c.substr(11));
        if (tm && v.size() >= 2) { EraseBrushAt(*tm, v[0], v[1]); MarkChanged("Paint Tiles"); }
        return true;
    }
    if (c.rfind("tile-flood:", 0) == 0) {
        auto v = ints(c.substr(11));
        if (tm && v.size() >= 2 && !tiles_.brush.empty()) { tm->FloodFill(v[0], v[1], tiles_.brush[0].tile, tiles_.flags); MarkChanged("Paint Tiles"); }
        return true;
    }
    if (c.rfind("tile-edit:", 0) == 0) {   // tile-edit:<tile path>|<json merged into the tile>
        std::string a = c.substr(10);
        size_t bar = a.find('|');
        std::string ref = db.RefFromPath(a.substr(0, bar));
        if (auto t = TileLibrary::Load(ref)) {
            Json j = t->ToJson();
            Json patch = Json::parse(a.substr(bar + 1), nullptr, false);
            if (patch.is_object()) j.update(patch);
            TileAsset n;
            if (TileAsset::Parse(j, n)) TileLibrary::Save(ref, n);
        }
        return true;
    }
    return false;
}

// ------------------------------------------------------------------ UI Toolkit header and status strips
namespace {
const char* kTilesUss = R"USS(
.tp { flex-direction: column; flex-grow: 1; padding: 2px 4px; background-color: #26262A; }
.tp-row { flex-direction: row; align-items: center; height: 28px; flex-shrink: 0; }
.tp-row .unity-button { min-height: 20px; margin: 0 2px 0 0; padding: 0 8px; flex-shrink: 0; }
.tp-tool--on { background-color: #47709F; }
.tp-row .unity-toggle { margin: 0 6px 0 2px; flex-grow: 0; flex-shrink: 0; }
.tp-row .unity-toggle .unity-toggle__input { flex-grow: 0; }
.tp-row > .unity-base-field { flex-grow: 1; flex-shrink: 1; margin: 0 4px 0 0; }
.tp-row .unity-base-field > .unity-base-field__label { width: 70px; min-width: 0; }
.tp-dim { color: #8A8A94; padding: 0 2px; }
.tp-status { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: #26262A; }
.tp-brush { width: 36px; height: 36px; margin-right: 8px; flex-shrink: 0; }
.tp-status__text { flex-direction: column; flex-grow: 1; }
.tp-status__text .unity-label { padding: 0; }
)USS";

void UseTilesStyles(UITKForm& f) {
    static std::shared_ptr<uitk::StyleSheet> sheet = uitk::StyleSheet::Parse(kTilesUss, "builtin:tiles.uss");
    f.Root()->AddStyleSheet(sheet);
}
}  // namespace

float EditorApp::TilePaletteHeaderHeight() { return TileTarget() ? 92.0f : 112.0f; }

void EditorApp::BuildTilePaletteHeaderUI(UITKForm& f) {
    using namespace uitk;
    UseTilesStyles(f);
    auto& db = AssetDatabase::Get();
    f.BeginBox("tp");
    f.BeginRow("tp-row");
    for (int i = 0; i < 6; ++i) {
        Button* b = f.Btn(kToolNames[i], [this, i] { tiles_.tool = i; });
        b->tooltip = std::string(kToolNames[i]) + " (" + kToolKeys[i] + ")";
        f.OnSync([this, b, i] { b->EnableClass("tp-tool--on", tiles_.tool == i); });
    }
    f.Space(8);
    f.Btn("Rot", [this] { tiles_.flags = (uint8_t)((tiles_.flags & ~kTileRotMask) | ((tiles_.flags + 1) & kTileRotMask)); })->tooltip =
        "Rotate the brush 90 degrees ([ / ])";
    f.Bool("", [this] { return (tiles_.flags & kTileFlipX) != 0; }, [this](bool) { tiles_.flags ^= kTileFlipX; })->SetText("X");
    f.Bool("", [this] { return (tiles_.flags & kTileFlipY) != 0; }, [this](bool) { tiles_.flags ^= kTileFlipY; })->SetText("Y");
    f.End();

    f.BeginRow("tp-row");
    auto maps = [] { return Engine::Get().GetScene().FindAll<Tilemap>(); };
    f.Choice("Tilemap", [maps] {
        std::vector<std::string> n;
        for (Tilemap* t : maps()) n.push_back(t->gameObject->name);
        return n;
    }, [this, maps] {
        auto m = maps();
        Tilemap* t = TileTarget();
        auto it = std::find(m.begin(), m.end(), t);
        return it == m.end() ? -1 : (int)(it - m.begin());
    }, [this, maps](int i) {
        auto m = maps();
        if (i >= 0 && i < (int)m.size()) tiles_.target = m[(size_t)i]->id;
    });
    f.End();
    f.ShowIf(f.Text("Create one: GameObject > 2D Object > Tilemap", "tp-dim"), [this] { return !TileTarget(); });

    f.BeginRow("tp-row");
    auto palettes = [&db] {
        std::vector<std::pair<std::string, std::string>> out;   // name, ref
        for (auto& r : db.All())
            if (r.type == AssetType::TilePalette) out.push_back({fs::path(r.path).stem().string(), r.guid.ToString()});
        return out;
    };
    f.Choice("Palette", [palettes] {
        std::vector<std::string> n;
        for (auto& p : palettes()) n.push_back(p.first);
        n.push_back("Create New Palette...");
        return n;
    }, [this, palettes] {
        auto p = palettes();
        for (size_t i = 0; i < p.size(); ++i) if (p[i].second == tiles_.palette) return (int)i;
        return -1;
    }, [this, palettes, &db](int i) {
        auto p = palettes();
        if (i >= 0 && i < (int)p.size()) tiles_.palette = p[(size_t)i].second;
        else if (i == (int)p.size()) tiles_.palette = db.RefFromPath(CreatePaletteAsset(currentFolder_, "New Palette"));
    });
    Toggle* edit = f.BoolAt("", [this]() -> bool& { return tiles_.editPalette; });
    edit->SetText("Edit");
    edit->tooltip = "Edit the palette: drop tiles or sprite sheets, right-click a tile to remove it";
    f.End();
    f.End();
}

void EditorApp::BuildTilePaletteStatusUI(UITKForm& f) {
    using namespace uitk;
    UseTilesStyles(f);
    auto& db = AssetDatabase::Get();
    f.BeginBox("tp-status");
    auto* brush = f.Add<VisualElement>();
    brush->AddClass("tp-brush");
    brush->generateVisualContent = [this, &db](Painter& p, const Rect& r) {
        if (tiles_.brush.empty()) return;
        auto t = TileLibrary::Load(tiles_.brush[0].tile);
        if (!t) return;
        int cols = std::max(t->columns, 1), rows = std::max(t->rows, 1);
        int frame = std::clamp(t->frames.empty() ? 0 : t->frames[0], 0, cols * rows - 1);
        Color tint{t->color.r, t->color.g, t->color.b, t->color.a};
        auto tex = t->sprite.empty() ? nullptr : db.LoadTexture(t->sprite);
        if (tex) p.Image({0, 0, r.w, r.h}, tex.get(), {(float)(frame % cols) / cols, (float)(frame / cols) / rows, 1.0f / cols, 1.0f / rows}, tint);
        else p.FillRect({0, 0, r.w, r.h}, tint);
    };
    f.ShowIf(brush, [this] { return !tiles_.brush.empty(); });
    f.OnSync([brush] { brush->MarkDirtyRepaint(); });
    f.BeginBox("tp-status__text");
    f.Dyn([this, &db] {
        if (tiles_.brush.empty()) return std::string("Pick a tile in the palette, then paint in the Scene view.");
        std::string bp = db.PathFromRef(tiles_.brush[0].tile);
        return (bp.empty() ? std::string("(runtime tile)") : fs::path(bp).stem().string()) +
               (tiles_.brush.size() > 1 ? " +" + std::to_string(tiles_.brush.size() - 1) : std::string());
    });
    f.ShowIf(f.Dyn([this] {
        char b[128];
        std::snprintf(b, sizeof(b), "rot %d%s%s   cell (%d, %d)", (tiles_.flags & kTileRotMask) * 90, (tiles_.flags & kTileFlipX) ? " flipX" : "",
                      (tiles_.flags & kTileFlipY) ? " flipY" : "", tiles_.hoverX, tiles_.hoverY);
        return std::string(b);
    }, "tp-dim"), [this] { return !tiles_.brush.empty(); });
    f.End();
    f.End();
}

}  // namespace prism::editor
