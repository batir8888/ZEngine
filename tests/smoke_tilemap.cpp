// Tilemap smoke test (FR-2D-02): grid layouts, editing and fills, rule / animated tiles, assets, serialization and
// the TilemapCollider2D in the 2D physics world.
#include <cmath>
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Components.h"
#include "prism/SceneSerializer.h"
#include "prism/Tilemap.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static void TestLayouts() {
    for (int layout = 0; layout < 4; ++layout) {
        Grid g;
        g.cellLayout = layout;
        g.cellSize = layout == 2 ? Vec3{1, 0.5f, 0} : Vec3{1, 1, 0};
        bool ok = true;
        for (int y = -4; y <= 4; ++y)
            for (int x = -4; x <= 4; ++x) {
                Vec3 c = g.CellCenterLocal(x, y);
                // The centre and points part-way towards each corner of the cell shape map back to the cell.
                std::vector<Vec3> probes{c};
                for (Vec2 v : g.CellShape(x, y)) probes.push_back({c.x + (v.x - c.x) * 0.8f, c.y + (v.y - c.y) * 0.8f, 0});
                for (Vec3 p : probes) {
                    int cx = 0, cy = 0;
                    g.LocalToCell(p, cx, cy);
                    if (cx != x || cy != y) {
                        if (ok) std::printf("layout %d: (%.2f, %.2f) -> (%d, %d), expected (%d, %d)\n", layout, p.x, p.y, cx, cy, x, y);
                        ok = false;
                    }
                }
            }
        CHECK(ok);
    }
    Grid rect;
    CHECK(rect.CellCenterLocal(2, -1).x == 2.5f && rect.CellCenterLocal(2, -1).y == -0.5f);
    Grid iso;
    iso.cellLayout = 2;
    iso.cellSize = {1, 0.5f, 0};
    Vec3 c = iso.CellCenterLocal(1, 0);
    CHECK(c.x == 0.5f && c.y == 0.5f);
}

static void TestEditing() {
    TileAsset grass;
    grass.collider = TileAsset::GridCollider;
    TileAsset water;
    water.frames = {3};
    water.collider = TileAsset::NoCollider;
    std::string g = TileLibrary::RegisterTransient(grass), w = TileLibrary::RegisterTransient(water);

    Scene s;
    GameObject* gridGo = s.Create("Grid");
    gridGo->AddComponent("Grid");
    GameObject* mapGo = s.Create("Ground");
    mapGo->transform->SetParent(gridGo->transform, false);
    auto* tm = static_cast<Tilemap*>(mapGo->AddComponent("Tilemap"));
    CHECK(tm->GetGrid() != nullptr);

    tm->BoxFill(0, 0, 9, 0, g);
    CHECK(tm->CellCount() == 10 && tm->GetTile(5, 0) == g && !tm->HasTile(5, 1));
    uint64_t rev = tm->Revision();
    tm->SetTile(5, 0, g);   // no change
    CHECK(tm->Revision() == rev);
    tm->SetTile(5, 0, "");
    CHECK(!tm->HasTile(5, 0) && tm->Revision() != rev);
    // A closed 3x3 room: flood fill the inside only.
    tm->BoxFill(20, 0, 24, 4, w);
    tm->BoxFill(21, 1, 23, 3, "");
    int filled = tm->FloodFill(22, 2, g);
    CHECK(filled == 9);
    CHECK(tm->GetTile(22, 2) == g && tm->GetTile(20, 0) == w);
    // Flooding the walls replaces the ring of water.
    CHECK(tm->FloodFill(20, 0, g) == 16);
    int x0, y0, x1, y1;
    CHECK(tm->Bounds(x0, y0, x1, y1) && x0 == 0 && y0 == 0 && x1 == 24 && y1 == 4);
    CHECK(tm->SwapTile(g, w) == tm->CellCount());
    tm->SetFlags(0, 0, kTileFlipX | 1);
    tm->SetColor(0, 0, {1, 0, 0, 1});
    CHECK(tm->GetCell(0, 0)->flags == (kTileFlipX | 1) && tm->GetCell(0, 0)->color.g == 0);

    // Scene serialization round trip.
    Json doc = SceneSerializer::Save(s);
    Scene s2;
    CHECK(SceneSerializer::Load(s2, doc));
    auto* tm2 = s2.FindByName("Ground")->GetComponent<Tilemap>();
    CHECK(tm2 && tm2->CellCount() == tm->CellCount());
    CHECK(tm2->GetTile(23, 4) == w && tm2->GetCell(0, 0)->flags == (kTileFlipX | 1) && tm2->GetCell(0, 0)->color.g == 0);
    tm->ClearAll();
    CHECK(tm->CellCount() == 0 && !tm->Bounds(x0, y0, x1, y1));
}

static void TestRulesAndAnimation() {
    // Platform rule tile: ends and middle of a horizontal run; a lone tile keeps the default.
    TileAsset plat;
    plat.kind = TileAsset::Rule;
    plat.frames = {0};
    TileAsset::TileRule left, right, mid;
    left.neighbors[3] = TileAsset::NotThis; left.neighbors[4] = TileAsset::This; left.frames = {1};
    right.neighbors[3] = TileAsset::This; right.neighbors[4] = TileAsset::NotThis; right.frames = {3};
    mid.neighbors[3] = TileAsset::This; mid.neighbors[4] = TileAsset::This; mid.frames = {2};
    plat.rules = {left, right, mid};
    std::string p = TileLibrary::RegisterTransient(plat);

    // Corner rule with rotation: matches "neighbours up and right" in any of the 4 orientations.
    TileAsset corner;
    corner.kind = TileAsset::Rule;
    TileAsset::TileRule cr;
    cr.neighbors[1] = TileAsset::This;   // up
    cr.neighbors[4] = TileAsset::This;   // right
    cr.neighbors[3] = TileAsset::NotThis;
    cr.neighbors[6] = TileAsset::NotThis;
    cr.transform = TileAsset::Rotated;
    cr.frames = {7};
    corner.rules = {cr};
    std::string c = TileLibrary::RegisterTransient(corner);

    TileAsset anim;
    anim.kind = TileAsset::Animated;
    anim.frames = {4, 5, 6};
    anim.speed = 2;
    std::string a = TileLibrary::RegisterTransient(anim);

    Scene s;
    GameObject* gridGo = s.Create("Grid");
    gridGo->AddComponent("Grid");
    auto* tm = static_cast<Tilemap*>(gridGo->AddComponent("Tilemap"));
    tm->BoxFill(0, 0, 3, 0, p);
    tm->SetTile(10, 0, p);
    auto frameAt = [&](int x, int y, float t = 0) { const Tilemap::Resolved* r = tm->Resolve(x, y); return r ? tm->FrameAt(*r, t) : -1; };
    CHECK(frameAt(0, 0) == 1 && frameAt(1, 0) == 2 && frameAt(2, 0) == 2 && frameAt(3, 0) == 3);
    CHECK(frameAt(10, 0) == 0);
    // Removing a cell re-evaluates its neighbours.
    tm->SetTile(2, 0, "");
    CHECK(frameAt(1, 0) == 3 && frameAt(3, 0) == 0);

    // An L of corner tiles: (20,20) has up + right -> rotation 0; (20,22) has down + right -> rotated.
    for (int i = 0; i < 3; ++i) { tm->SetTile(20, 20 + i, c); tm->SetTile(20 + i, 20, c); }
    const Tilemap::Resolved* r0 = tm->Resolve(20, 20);
    CHECK(r0 && (*r0->frames)[0] == 7 && (r0->flags & kTileRotMask) == 0);
    tm->SetTile(21, 22, c);   // (20,22): up empty, right filled, down filled -> matches rotated by 270 degrees
    const Tilemap::Resolved* r1 = tm->Resolve(20, 22);
    CHECK(r1 && (*r1->frames)[0] == 7 && (r1->flags & kTileRotMask) == 3);

    tm->SetTile(30, 0, a);
    CHECK(frameAt(30, 0, 0.0f) == 4 && frameAt(30, 0, 0.6f) == 5 && frameAt(30, 0, 1.2f) == 6 && frameAt(30, 0, 1.6f) == 4);
    tm->animationFrameRate = 2;
    CHECK(frameAt(30, 0, 0.3f) == 5);
}

static void TestAssetsAndCollider() {
    fs::path project = fs::current_path() / "tilemap_smoke";
    std::error_code ec;
    fs::remove_all(project, ec);
    fs::create_directories(project / "Assets" / "Tiles", ec);
    TileAsset solid;
    solid.sprite = "";
    solid.columns = 4;
    solid.rows = 2;
    solid.frames = {5};
    solid.collider = TileAsset::SpriteCollider;
    WriteTextFile(project / "Assets" / "Tiles" / "Solid.tile", solid.ToJson().dump(2));
    TilePaletteAsset pal;
    pal.cells = {{0, 0, ""}, {1, 0, ""}};
    WriteTextFile(project / "Assets" / "Tiles" / "Main.palette", pal.ToJson().dump(2));
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    std::string ref = db.RefFromPath("Assets/Tiles/Solid.tile");
    CHECK(!ref.empty() && db.FindByPath("Assets/Tiles/Solid.tile")->type == AssetType::Tile);
    CHECK(db.FindByPath("Assets/Tiles/Main.palette")->type == AssetType::TilePalette);
    auto t = TileLibrary::Load(ref);
    CHECK(t && t->columns == 4 && t->frames.size() == 1 && t->frames[0] == 5 && t->collider == TileAsset::SpriteCollider);
    // Saving through the library updates every user.
    TileAsset edited = *t;
    edited.collider = TileAsset::NoCollider;
    uint64_t gen = TileLibrary::Generation();
    CHECK(TileLibrary::Save(ref, edited));
    CHECK(TileLibrary::Generation() != gen && TileLibrary::Load(ref)->collider == TileAsset::NoCollider);
    CHECK(TileLibrary::Save(ref, solid));
    auto p = TileLibrary::LoadPalette(db.RefFromPath("Assets/Tiles/Main.palette"));
    CHECK(p && p->cells.size() == 2);

    // A floor of solid tiles with a gap; a ladder of non-colliding tiles.
    TileAsset deco;
    deco.collider = TileAsset::NoCollider;
    std::string d = TileLibrary::RegisterTransient(deco);
    Scene s;
    GameObject* gridGo = s.Create("Grid");
    gridGo->AddComponent("Grid");
    GameObject* mapGo = s.Create("Level");
    mapGo->transform->SetParent(gridGo->transform, false);
    auto* tm = static_cast<Tilemap*>(mapGo->AddComponent("Tilemap"));
    mapGo->AddComponent("TilemapRenderer");
    auto* col = static_cast<TilemapCollider2D*>(mapGo->AddComponent("TilemapCollider2D"));
    tm->BoxFill(-10, -2, 10, -1, ref);   // 21 x 2 floor
    tm->BoxFill(3, -2, 4, -1, "");       // pit
    tm->BoxFill(-5, 0, -5, 5, d);
    std::vector<std::vector<Vec2>> polys;
    col->BuildPolygons(polys);
    CHECK(polys.size() == 2);            // two merged rectangles either side of the pit
    std::string key = col->ShapeKey();

    GameObject* box = s.Create("Box");
    box->transform->localPosition = {0, 3, 0};
    box->AddComponent("BoxCollider2D");
    box->AddComponent("Rigidbody2D");
    GameObject* faller = s.Create("Faller");
    faller->transform->localPosition = {4, 3, 0};
    static_cast<BoxCollider2D*>(faller->AddComponent("BoxCollider2D"))->size = {0.8f, 0.8f};
    faller->AddComponent("Rigidbody2D");
    Physics2DWorld w;
    std::array<uint32_t, 32> m;
    m.fill(0xFFFFFFFFu);
    w.BeginPlay(s, {0, -9.81f}, m);
    std::vector<PhysicsEvent> ev;
    for (int i = 0; i < 120; ++i) { ev.clear(); w.Step(s, 1.0f / 60.0f, ev); }
    std::printf("box y %.2f, faller y %.2f\n", box->transform->Position().y, faller->transform->Position().y);
    CHECK(std::fabs(box->transform->Position().y - 0.5f) < 0.05f);   // on the floor (top at y 0)
    CHECK(faller->transform->Position().y < -2.5f);                  // through the pit
    // Filling the pit at runtime rebuilds the collider.
    tm->BoxFill(3, -2, 4, -1, ref);
    CHECK(col->ShapeKey() != key);
    faller->transform->localPosition = {3.5f, 3, 0};
    faller->transform->MarkDirty();
    for (int i = 0; i < 120; ++i) { ev.clear(); w.Step(s, 1.0f / 60.0f, ev); }
    std::printf("faller y after filling %.2f\n", faller->transform->Position().y);
    CHECK(std::fabs(faller->transform->Position().y - 0.4f) < 0.05f);
    RaycastHit2D h = w.Raycast({-5, 10}, {0, -1}, 50, 0xFFFFFFFFu);
    CHECK(h.hit && h.gameObject == mapGo->id && std::fabs(h.point.y) < 0.01f);   // the ladder does not collide
    w.Shutdown();

    db.SetProjectRoot({});
    fs::remove_all(project, ec);
}

int main() {
    RegisterBuiltinComponents();
    TestLayouts();
    TestEditing();
    TestRulesAndAnimation();
    TestAssetsAndCollider();
    if (g_failures == 0) std::printf("tilemap smoke test: OK\n");
    else std::printf("tilemap smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
