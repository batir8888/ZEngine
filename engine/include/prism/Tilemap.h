// Prism Engine — tilemaps (FR-2D-02): Grid layouts, Tilemap layers, tile assets (simple, rule, animated), palettes,
// TilemapRenderer and TilemapCollider2D.
//
// A Grid (rectangle, hexagon or isometric layout) owns Tilemap layers on child objects; cell positions are in each
// tilemap object's own space, so offsetting a layer moves its tiles. A Tilemap stores cells
// (x, y) -> tile asset + per-cell flip / rotation / tint. Tile assets (.tile) take their sprites from cells of one
// sprite sheet texture; rule tiles pick the sprite from the 8 neighbours, animated tiles cycle frames.
// Palettes (.palette) arrange tiles for painting in the Tile Palette window.
#pragma once

#include <memory>
#include <unordered_map>

#include "prism/Physics2D.h"
#include "prism/Scene.h"

namespace prism {

enum class GridLayout { Rectangle = 0, Hexagon = 1, Isometric = 2, HexagonFlat = 3 };

// Per-cell transform flags.
enum TileFlags : uint8_t { kTileRotMask = 3, kTileFlipX = 4, kTileFlipY = 8 };

struct TileAsset {
    enum Kind { Simple = 0, Rule = 1, Animated = 2 };
    enum ColliderType { NoCollider = 0, SpriteCollider = 1, GridCollider = 2 };
    // Neighbour condition of a rule (order: up-left, up, up-right, left, right, down-left, down, down-right).
    enum Neighbor { Any = 0, This = 1, NotThis = 2 };
    enum RuleTransform { Fixed = 0, Rotated = 1, MirrorX = 2, MirrorY = 3, MirrorXY = 4 };
    enum Output { Single = 0, Random = 1, Animation = 2 };
    struct TileRule {
        int neighbors[8] = {0, 0, 0, 0, 0, 0, 0, 0};
        int transform = Fixed;
        int output = Single;
        std::vector<int> frames{0};
        float speed = 6;
        int collider = -1;              // -1: the tile's collider type
    };

    int kind = Simple;
    std::string sprite;                 // sprite sheet texture (empty: white)
    int columns = 1, rows = 1;          // sheet layout
    std::vector<int> frames{0};         // simple: [cell]; animated: the frames
    float speed = 6;                    // animated: frames per second
    float startTime = 0;                // animated: phase offset in seconds
    Color color{1, 1, 1, 1};
    int collider = SpriteCollider;
    std::vector<TileRule> rules;            // rule tile: first matching rule wins, else the default sprite (frames[0])

    static bool Parse(const Json& j, TileAsset& out);
    Json ToJson() const;
};

struct TilePaletteAsset {
    int layout = 0;                     // GridLayout
    Vec2 cellSize{1, 1};
    struct Entry { int x = 0, y = 0; std::string tile; };
    std::vector<Entry> cells;
    static bool Parse(const Json& j, TilePaletteAsset& out);
    Json ToJson() const;
};

// Loads .tile assets (cached by file stamp) and runtime tiles registered by scripts.
namespace TileLibrary {
std::shared_ptr<const TileAsset> Load(const std::string& ref);
std::string RegisterTransient(const TileAsset& t);   // returns a reference usable like a GUID
uint64_t Generation();                                // bumps whenever a tile asset changes
bool Save(const std::string& ref, const TileAsset& t);
std::shared_ptr<const TilePaletteAsset> LoadPalette(const std::string& ref);
bool SavePalette(const std::string& ref, const TilePaletteAsset& p);
void ClearTransient();
}  // namespace TileLibrary

class Grid final : public Component {
public:
    const char* TypeName() const override { return "Grid"; }
    void Describe(IArchive& ar) override;
    Vec3 cellSize{1, 1, 0};
    Vec3 cellGap{0, 0, 0};
    int cellLayout = 0;                 // GridLayout

    // Local (grid object space) centre of a cell and the inverse; cell shapes for gizmos / colliders.
    Vec3 CellCenterLocal(int x, int y) const;
    void LocalToCell(Vec3 local, int& x, int& y) const;
    std::vector<Vec2> CellShape(int x, int y) const;   // polygon around the centre (local XY)
};

class Tilemap final : public Component {
public:
    const char* TypeName() const override { return "Tilemap"; }
    void Describe(IArchive& ar) override;

    struct Cell {
        int tile = -1;                  // index into tiles
        uint8_t flags = 0;
        Color color{1, 1, 1, 1};
    };
    struct Resolved {                   // what a cell shows after rules / animation selection
        const TileAsset* asset = nullptr;
        const std::vector<int>* frames = nullptr;
        float speed = 0;
        int frameOffset = 0;            // random rules / start time
        uint8_t flags = 0;
        int collider = 0;
    };

    Color color{1, 1, 1, 1};
    Vec3 tileAnchor{0.5f, 0.5f, 0};
    float animationFrameRate = 1;

    static int64_t Key(int x, int y) { return ((int64_t)x << 32) ^ (int64_t)(uint32_t)y; }
    static int KeyX(int64_t k) { return (int)(k >> 32); }
    static int KeyY(int64_t k) { return (int)(uint32_t)(k & 0xFFFFFFFF); }

    // Editing (empty ref erases). Every change bumps Revision().
    void SetTile(int x, int y, const std::string& ref, uint8_t flags = 0);
    std::string GetTile(int x, int y) const;
    bool HasTile(int x, int y) const { return cells_.contains(Key(x, y)); }
    const Cell* GetCell(int x, int y) const;
    void SetFlags(int x, int y, uint8_t flags);
    void SetColor(int x, int y, Color c);
    void BoxFill(int x0, int y0, int x1, int y1, const std::string& ref, uint8_t flags = 0);
    // Fills the 4-connected region of cells holding the same tile as (x, y); empty regions stay inside the used
    // bounds (grown by one cell). Returns the number of cells changed.
    int FloodFill(int x, int y, const std::string& ref, uint8_t flags = 0, int maxCells = 100000);
    int SwapTile(const std::string& from, const std::string& to);
    void ClearAll();
    bool Bounds(int& minX, int& minY, int& maxX, int& maxY) const;
    size_t CellCount() const { return cells_.size(); }
    const std::unordered_map<int64_t, Cell>& Cells() const { return cells_; }
    const std::vector<std::string>& TileRefs() const { return tiles_; }
    uint64_t Revision() const { return revision_; }
    void Touch() { ++revision_; resolvedRevision_ = ~0ull; }

    Grid* GetGrid() const;
    // Resolved view of a cell (rule tiles evaluated against the neighbours); null for empty cells.
    const Resolved* Resolve(int x, int y);
    // Sprite cell shown at `time` (seconds) for a resolved cell.
    int FrameAt(const Resolved& r, float time) const;

private:
    int TileIndex(const std::string& ref);
    void RebuildResolved();
    std::vector<std::string> tiles_;
    std::unordered_map<int64_t, Cell> cells_;
    uint64_t revision_ = 1;
    // Rule / asset resolution cache.
    uint64_t resolvedRevision_ = ~0ull;
    uint64_t assetStamp_ = 0;
    std::vector<std::shared_ptr<const TileAsset>> assets_;
    std::unordered_map<int64_t, Resolved> resolved_;
    // Serialized cells (rebuilt when the revision changes).
    Json cellsJson_;
    uint64_t cellsJsonRevision_ = 0;
};

class TilemapRenderer final : public Component {
public:
    const char* TypeName() const override { return "TilemapRenderer"; }
    void Describe(IArchive& ar) override;
    std::string sortingLayer = "Default";
    int sortingOrder = 0;
    bool pointFilter = true;
};

class TilemapCollider2D final : public Collider2D {
public:
    const char* TypeName() const override { return "TilemapCollider2D"; }
    void Describe(IArchive& ar) override;
    // Collider polygons in the tilemap object's local XY plane: merged rectangles for rectangle grids, one polygon
    // per cell otherwise. `revisionKey` changes whenever the shapes would.
    void BuildPolygons(std::vector<std::vector<Vec2>>& out) const;
    std::string ShapeKey() const;
};

void RegisterTilemapComponents();

}  // namespace prism
