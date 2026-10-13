// Prism Engine — tilemaps (FR-2D-02).
#include "prism/Tilemap.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <deque>
#include <unordered_set>

#include "prism/Assets.h"

namespace prism {

// ------------------------------------------------------------------ assets
namespace {

std::vector<int> IntList(const Json& j, std::vector<int> def) {
    if (!j.is_array()) return def;
    std::vector<int> out;
    for (auto& v : j)
        if (v.is_number()) out.push_back(v.get<int>());
    return out.empty() ? def : out;
}

Color ColorOf(const Json& j, Color def) {
    if (!j.is_array() || j.size() < 3) return def;
    return {j[0].get<float>(), j[1].get<float>(), j[2].get<float>(), j.size() > 3 ? j[3].get<float>() : 1.0f};
}

}  // namespace

bool TileAsset::Parse(const Json& j, TileAsset& t) {
    if (!j.is_object()) return false;
    t = TileAsset{};
    std::string kind = j.value("kind", std::string("tile"));
    t.kind = kind == "rule" ? Rule : kind == "animated" ? Animated : Simple;
    t.sprite = j.value("sprite", std::string());
    t.columns = std::max(1, j.value("columns", 1));
    t.rows = std::max(1, j.value("rows", 1));
    t.frames = IntList(j.value("frames", Json()), {0});
    if (j.contains("frame") && j["frame"].is_number()) t.frames = {j["frame"].get<int>()};
    t.speed = j.value("speed", 6.0f);
    t.startTime = j.value("startTime", 0.0f);
    t.color = ColorOf(j.value("color", Json()), {1, 1, 1, 1});
    std::string col = j.value("collider", std::string("sprite"));
    t.collider = col == "none" ? NoCollider : col == "grid" ? GridCollider : SpriteCollider;
    if (j.contains("rules") && j["rules"].is_array())
        for (auto& rj : j["rules"]) {
            if (!rj.is_object()) continue;
            TileAsset::TileRule r;
            std::vector<int> n = IntList(rj.value("neighbors", Json()), {});
            for (size_t i = 0; i < 8 && i < n.size(); ++i) r.neighbors[i] = std::clamp(n[i], 0, 2);
            std::string tr = rj.value("transform", std::string("fixed"));
            r.transform = tr == "rotated" ? Rotated : tr == "mirrorX" ? MirrorX : tr == "mirrorY" ? MirrorY : tr == "mirrorXY" ? MirrorXY : Fixed;
            std::string out = rj.value("output", std::string("single"));
            r.output = out == "random" ? Random : out == "animation" ? Animation : Single;
            r.frames = IntList(rj.value("frames", Json()), {0});
            r.speed = rj.value("speed", 6.0f);
            std::string rc = rj.value("collider", std::string(""));
            r.collider = rc == "none" ? NoCollider : rc == "grid" ? GridCollider : rc == "sprite" ? SpriteCollider : -1;
            t.rules.push_back(std::move(r));
        }
    return true;
}

Json TileAsset::ToJson() const {
    static const char* kKinds[] = {"tile", "rule", "animated"};
    static const char* kColliders[] = {"none", "sprite", "grid"};
    static const char* kTransforms[] = {"fixed", "rotated", "mirrorX", "mirrorY", "mirrorXY"};
    static const char* kOutputs[] = {"single", "random", "animation"};
    Json j = {{"format", "prism.tile"}, {"version", 1}, {"kind", kKinds[std::clamp(kind, 0, 2)]}, {"sprite", sprite},
              {"columns", columns}, {"rows", rows}, {"frames", frames}, {"color", Json::array({color.r, color.g, color.b, color.a})},
              {"collider", kColliders[std::clamp(collider, 0, 2)]}};
    if (kind == Animated) { j["speed"] = speed; j["startTime"] = startTime; }
    if (kind == Rule) {
        Json rs = Json::array();
        for (auto& r : rules) {
            Json rj = {{"neighbors", std::vector<int>(r.neighbors, r.neighbors + 8)}, {"transform", kTransforms[std::clamp(r.transform, 0, 4)]},
                       {"output", kOutputs[std::clamp(r.output, 0, 2)]}, {"frames", r.frames}};
            if (r.output == Animation) rj["speed"] = r.speed;
            if (r.collider >= 0) rj["collider"] = kColliders[std::clamp(r.collider, 0, 2)];
            rs.push_back(rj);
        }
        j["rules"] = rs;
    }
    return j;
}

bool TilePaletteAsset::Parse(const Json& j, TilePaletteAsset& p) {
    if (!j.is_object()) return false;
    p = TilePaletteAsset{};
    std::string layout = j.value("layout", std::string("rectangle"));
    p.layout = layout == "hexagon" ? 1 : layout == "isometric" ? 2 : layout == "hexagonFlat" ? 3 : 0;
    if (j.contains("cellSize") && j["cellSize"].is_array() && j["cellSize"].size() >= 2)
        p.cellSize = {j["cellSize"][0].get<float>(), j["cellSize"][1].get<float>()};
    if (j.contains("cells") && j["cells"].is_array())
        for (auto& c : j["cells"])
            if (c.is_array() && c.size() >= 3 && c[2].is_string()) p.cells.push_back({c[0].get<int>(), c[1].get<int>(), c[2].get<std::string>()});
    return true;
}

Json TilePaletteAsset::ToJson() const {
    static const char* kLayouts[] = {"rectangle", "hexagon", "isometric", "hexagonFlat"};
    Json cs = Json::array();
    for (auto& c : cells) cs.push_back(Json::array({c.x, c.y, c.tile}));
    return {{"format", "prism.palette"}, {"version", 1}, {"layout", kLayouts[std::clamp(layout, 0, 3)]},
            {"cellSize", Json::array({cellSize.x, cellSize.y})}, {"cells", cs}};
}

namespace TileLibrary {
namespace {
struct Entry { uint64_t stamp = 0; std::shared_ptr<const TileAsset> tile; };
std::unordered_map<std::string, Entry>& Cache() { static std::unordered_map<std::string, Entry> c; return c; }
std::unordered_map<std::string, std::shared_ptr<const TileAsset>>& Transient() { static std::unordered_map<std::string, std::shared_ptr<const TileAsset>> t; return t; }
struct PEntry { uint64_t stamp = 0; std::shared_ptr<const TilePaletteAsset> palette; };
std::unordered_map<std::string, PEntry>& PCache() { static std::unordered_map<std::string, PEntry> c; return c; }
uint64_t g_generation = 1;
int g_transientCounter = 0;
}  // namespace

uint64_t Generation() { return g_generation; }

std::shared_ptr<const TileAsset> Load(const std::string& ref) {
    if (ref.empty()) return nullptr;
    if (auto it = Transient().find(ref); it != Transient().end()) return it->second;
    AssetDatabase& db = AssetDatabase::Get();
    uint64_t stamp = db.AssetFileStamp(ref);
    auto& cache = Cache();
    auto it = cache.find(ref);
    if (it != cache.end() && it->second.stamp == stamp) return it->second.tile;
    if (stamp == 0) return nullptr;
    std::string text;
    auto t = std::make_shared<TileAsset>();
    if (!ReadTextFile(db.AbsolutePath(db.PathFromRef(ref)), text) || !TileAsset::Parse(Json::parse(text, nullptr, false), *t)) t.reset();
    if (it != cache.end()) ++g_generation;   // changed on disk
    cache[ref] = {stamp, t};
    return t;
}

std::string RegisterTransient(const TileAsset& t) {
    char b[40];
    std::snprintf(b, sizeof(b), "7113000000000000000000%010d", ++g_transientCounter);
    Transient()[b] = std::make_shared<TileAsset>(t);
    ++g_generation;
    return b;
}

void ClearTransient() {
    if (!Transient().empty()) ++g_generation;
    Transient().clear();
}

bool Save(const std::string& ref, const TileAsset& t) {
    AssetDatabase& db = AssetDatabase::Get();
    std::string path = db.PathFromRef(ref);
    if (path.empty()) return false;
    if (!WriteTextFile(db.AbsolutePath(path), t.ToJson().dump(2))) return false;
    Cache()[ref] = {db.AssetFileStamp(ref), std::make_shared<TileAsset>(t)};
    ++g_generation;
    return true;
}

std::shared_ptr<const TilePaletteAsset> LoadPalette(const std::string& ref) {
    if (ref.empty()) return nullptr;
    AssetDatabase& db = AssetDatabase::Get();
    uint64_t stamp = db.AssetFileStamp(ref);
    auto it = PCache().find(ref);
    if (it != PCache().end() && it->second.stamp == stamp) return it->second.palette;
    if (stamp == 0) return nullptr;
    std::string text;
    auto p = std::make_shared<TilePaletteAsset>();
    if (!ReadTextFile(db.AbsolutePath(db.PathFromRef(ref)), text) || !TilePaletteAsset::Parse(Json::parse(text, nullptr, false), *p)) p.reset();
    PCache()[ref] = {stamp, p};
    return p;
}

bool SavePalette(const std::string& ref, const TilePaletteAsset& p) {
    AssetDatabase& db = AssetDatabase::Get();
    std::string path = db.PathFromRef(ref);
    if (path.empty()) return false;
    if (!WriteTextFile(db.AbsolutePath(path), p.ToJson().dump(2))) return false;
    PCache()[ref] = {db.AssetFileStamp(ref), std::make_shared<TilePaletteAsset>(p)};
    return true;
}
}  // namespace TileLibrary

// ------------------------------------------------------------------ grid
void Grid::Describe(IArchive& ar) {
    ar.Vector(P("cellSize"), cellSize);
    ar.Vector(P("cellGap"), cellGap);
    static const char* kLayouts[] = {"Rectangle", "Hexagon", "Isometric", "Hexagon (flat top)"};
    ar.Choice(P("cellLayout"), cellLayout, kLayouts, 4);
}

Vec3 Grid::CellCenterLocal(int x, int y) const {
    float px = cellSize.x + cellGap.x, py = cellSize.y + cellGap.y;
    switch ((GridLayout)cellLayout) {
        case GridLayout::Hexagon: return {(x + 0.5f * (float)(y & 1)) * px, y * py * 0.75f, 0};
        case GridLayout::HexagonFlat: return {x * px * 0.75f, (y + 0.5f * (float)(x & 1)) * py, 0};
        case GridLayout::Isometric: return {(x - y) * px * 0.5f, (x + y + 1) * py * 0.5f, 0};
        default: return {(x + 0.5f) * px, (y + 0.5f) * py, 0};
    }
}

void Grid::LocalToCell(Vec3 l, int& x, int& y) const {
    float px = std::max(cellSize.x + cellGap.x, 1e-4f), py = std::max(cellSize.y + cellGap.y, 1e-4f);
    switch ((GridLayout)cellLayout) {
        case GridLayout::Isometric: {
            float u = l.x / (px * 0.5f), v = l.y / (py * 0.5f) - 1.0f;
            x = (int)std::lround((u + v) * 0.5f);
            y = (int)std::lround((v - u) * 0.5f);
            return;
        }
        case GridLayout::Hexagon:
        case GridLayout::HexagonFlat: {
            // Nearest centre among the candidates around the estimate (in cell-normalized space).
            bool flat = cellLayout == (int)GridLayout::HexagonFlat;
            int ex = flat ? (int)std::lround(l.x / (px * 0.75f)) : (int)std::lround(l.x / px);
            int ey = flat ? (int)std::lround(l.y / py) : (int)std::lround(l.y / (py * 0.75f));
            float best = 1e30f;
            for (int dy = -1; dy <= 1; ++dy)
                for (int dx = -1; dx <= 1; ++dx) {
                    Vec3 c = CellCenterLocal(ex + dx, ey + dy);
                    float d = ((l.x - c.x) / px) * ((l.x - c.x) / px) + ((l.y - c.y) / py) * ((l.y - c.y) / py);
                    if (d < best) { best = d; x = ex + dx; y = ey + dy; }
                }
            return;
        }
        default:
            x = (int)std::floor(l.x / px);
            y = (int)std::floor(l.y / py);
            return;
    }
}

std::vector<Vec2> Grid::CellShape(int x, int y) const {
    Vec3 c = CellCenterLocal(x, y);
    float hx = cellSize.x * 0.5f, hy = cellSize.y * 0.5f;
    std::vector<Vec2> s;
    switch ((GridLayout)cellLayout) {
        case GridLayout::Hexagon: s = {{0, hy}, {-hx, hy * 0.5f}, {-hx, -hy * 0.5f}, {0, -hy}, {hx, -hy * 0.5f}, {hx, hy * 0.5f}}; break;
        case GridLayout::HexagonFlat: s = {{hx, 0}, {hx * 0.5f, hy}, {-hx * 0.5f, hy}, {-hx, 0}, {-hx * 0.5f, -hy}, {hx * 0.5f, -hy}}; break;
        case GridLayout::Isometric: s = {{0, hy}, {-hx, 0}, {0, -hy}, {hx, 0}}; break;
        default: s = {{-hx, -hy}, {hx, -hy}, {hx, hy}, {-hx, hy}}; break;
    }
    for (auto& p : s) { p.x += c.x; p.y += c.y; }
    return s;
}

// ------------------------------------------------------------------ tilemap
void Tilemap::Describe(IArchive& ar) {
    ar.Colour(P("color"), color);
    ar.Vector(P("tileAnchor"), tileAnchor);
    ar.Float(P("animationFrameRate"), animationFrameRate);
    PropInfo pt = P("tiles"), pc = P("cells");
    pt.hidden = pc.hidden = true;
    if (!ar.Reading()) {
        if (cellsJsonRevision_ != revision_) {
            // Cells: flat [x, y, tile, flags, ...]; tints of non-white cells: [x, y, r, g, b, a, ...].
            Json flat = Json::array(), tints = Json::array();
            std::vector<int64_t> keys;
            keys.reserve(cells_.size());
            for (auto& [k, c] : cells_) keys.push_back(k);
            std::sort(keys.begin(), keys.end());
            for (int64_t k : keys) {
                const Cell& c = cells_.at(k);
                for (int v : {KeyX(k), KeyY(k), c.tile, (int)c.flags}) flat.push_back(v);
                if (c.color.r != 1 || c.color.g != 1 || c.color.b != 1 || c.color.a != 1)
                    for (float v : {(float)KeyX(k), (float)KeyY(k), c.color.r, c.color.g, c.color.b, c.color.a}) tints.push_back(v);
            }
            cellsJson_ = {{"tiles", tiles_}, {"cells", flat}, {"tints", tints}};
            cellsJsonRevision_ = revision_;
        }
        Json t = cellsJson_["tiles"], c = cellsJson_["cells"], tn = cellsJson_["tints"];
        ar.Raw(pt, t);
        ar.Raw(pc, c);
        PropInfo ptn = P("tints");
        ptn.hidden = true;
        ar.Raw(ptn, tn);
        return;
    }
    Json t, c, tn;
    ar.Raw(pt, t);
    ar.Raw(pc, c);
    PropInfo ptn = P("tints");
    ptn.hidden = true;
    ar.Raw(ptn, tn);
    if (t.is_null() && c.is_null()) return;   // archives that do not carry raw data
    tiles_.clear();
    cells_.clear();
    if (t.is_array())
        for (auto& r : t) tiles_.push_back(r.is_string() ? r.get<std::string>() : std::string());
    if (c.is_array())
        for (size_t i = 0; i + 3 < c.size(); i += 4) {
            Cell cell;
            cell.tile = c[i + 2].get<int>();
            cell.flags = (uint8_t)c[i + 3].get<int>();
            if (cell.tile >= 0 && cell.tile < (int)tiles_.size()) cells_[Key(c[i].get<int>(), c[i + 1].get<int>())] = cell;
        }
    if (tn.is_array())
        for (size_t i = 0; i + 5 < tn.size(); i += 6) {
            auto it = cells_.find(Key((int)tn[i].get<float>(), (int)tn[i + 1].get<float>()));
            if (it != cells_.end()) it->second.color = {tn[i + 2].get<float>(), tn[i + 3].get<float>(), tn[i + 4].get<float>(), tn[i + 5].get<float>()};
        }
    Touch();
}

int Tilemap::TileIndex(const std::string& ref) {
    for (size_t i = 0; i < tiles_.size(); ++i)
        if (tiles_[i] == ref) return (int)i;
    // Reuse a slot no cell uses any more.
    std::vector<bool> used(tiles_.size(), false);
    for (auto& [k, c] : cells_) if (c.tile >= 0 && c.tile < (int)used.size()) used[c.tile] = true;
    for (size_t i = 0; i < used.size(); ++i)
        if (!used[i]) { tiles_[i] = ref; return (int)i; }
    tiles_.push_back(ref);
    return (int)tiles_.size() - 1;
}

void Tilemap::SetTile(int x, int y, const std::string& ref, uint8_t flags) {
    int64_t k = Key(x, y);
    if (ref.empty()) {
        if (cells_.erase(k)) Touch();
        return;
    }
    int idx = TileIndex(ref);
    auto it = cells_.find(k);
    if (it != cells_.end() && it->second.tile == idx && it->second.flags == flags) return;
    Cell c;
    c.tile = idx;
    c.flags = flags;
    cells_[k] = c;
    Touch();
}

std::string Tilemap::GetTile(int x, int y) const {
    auto it = cells_.find(Key(x, y));
    return it == cells_.end() ? std::string() : tiles_[it->second.tile];
}

const Tilemap::Cell* Tilemap::GetCell(int x, int y) const {
    auto it = cells_.find(Key(x, y));
    return it == cells_.end() ? nullptr : &it->second;
}

void Tilemap::SetFlags(int x, int y, uint8_t flags) {
    auto it = cells_.find(Key(x, y));
    if (it == cells_.end() || it->second.flags == flags) return;
    it->second.flags = flags;
    Touch();
}

void Tilemap::SetColor(int x, int y, Color c) {
    auto it = cells_.find(Key(x, y));
    if (it == cells_.end()) return;
    it->second.color = c;
    Touch();
}

void Tilemap::BoxFill(int x0, int y0, int x1, int y1, const std::string& ref, uint8_t flags) {
    if (x0 > x1) std::swap(x0, x1);
    if (y0 > y1) std::swap(y0, y1);
    for (int y = y0; y <= y1; ++y)
        for (int x = x0; x <= x1; ++x) SetTile(x, y, ref, flags);
}

int Tilemap::FloodFill(int x, int y, const std::string& ref, uint8_t flags, int maxCells) {
    std::string target = GetTile(x, y);
    if (target == ref) return 0;
    int bx0 = x, by0 = y, bx1 = x, by1 = y;
    if (target.empty()) {
        // An empty region is bounded by the used area (plus a one-cell margin).
        if (!Bounds(bx0, by0, bx1, by1)) { SetTile(x, y, ref, flags); return 1; }
        bx0 = std::min(bx0, x) - 1; by0 = std::min(by0, y) - 1;
        bx1 = std::max(bx1, x) + 1; by1 = std::max(by1, y) + 1;
    }
    std::deque<std::pair<int, int>> q{{x, y}};
    std::unordered_set<int64_t> seen{Key(x, y)};
    std::vector<std::pair<int, int>> region;
    while (!q.empty() && (int)region.size() < maxCells) {
        auto [cx, cy] = q.front();
        q.pop_front();
        region.push_back({cx, cy});
        const int d[4][2] = {{1, 0}, {-1, 0}, {0, 1}, {0, -1}};
        for (auto& o : d) {
            int nx = cx + o[0], ny = cy + o[1];
            if (target.empty() && (nx < bx0 || nx > bx1 || ny < by0 || ny > by1)) continue;
            if (!seen.insert(Key(nx, ny)).second) continue;
            if (GetTile(nx, ny) == target) q.push_back({nx, ny});
        }
    }
    for (auto& [cx, cy] : region) SetTile(cx, cy, ref, flags);
    return (int)region.size();
}

int Tilemap::SwapTile(const std::string& from, const std::string& to) {
    int n = 0;
    std::vector<int64_t> keys;
    for (auto& [k, c] : cells_) if (tiles_[c.tile] == from) keys.push_back(k);
    for (int64_t k : keys) {
        Cell c = cells_[k];
        SetTile(KeyX(k), KeyY(k), to, c.flags);
        if (!to.empty()) cells_[k].color = c.color;
        ++n;
    }
    return n;
}

void Tilemap::ClearAll() {
    if (cells_.empty() && tiles_.empty()) return;
    cells_.clear();
    tiles_.clear();
    Touch();
}

bool Tilemap::Bounds(int& minX, int& minY, int& maxX, int& maxY) const {
    if (cells_.empty()) return false;
    minX = minY = INT32_MAX;
    maxX = maxY = INT32_MIN;
    for (auto& [k, c] : cells_) {
        int x = KeyX(k), y = KeyY(k);
        minX = std::min(minX, x); maxX = std::max(maxX, x);
        minY = std::min(minY, y); maxY = std::max(maxY, y);
    }
    return true;
}

Grid* Tilemap::GetGrid() const {
    for (Transform* t = gameObject ? gameObject->transform : nullptr; t; t = t->Parent())
        if (auto* g = t->gameObject->GetComponent<Grid>()) return g;
    return nullptr;
}

namespace {
const int kNeighborOffsets[8][2] = {{-1, 1}, {0, 1}, {1, 1}, {-1, 0}, {1, 0}, {-1, -1}, {0, -1}, {1, -1}};
uint32_t HashCell(int x, int y) {
    uint32_t h = (uint32_t)x * 73856093u ^ (uint32_t)y * 19349663u;
    h ^= h >> 13;
    h *= 0x5bd1e995u;
    return h ^ (h >> 15);
}
}  // namespace

void Tilemap::RebuildResolved() {
    resolved_.clear();
    assets_.assign(tiles_.size(), nullptr);
    for (size_t i = 0; i < tiles_.size(); ++i) assets_[i] = TileLibrary::Load(tiles_[i]);
    for (auto& [k, cell] : cells_) {
        const TileAsset* a = cell.tile >= 0 && cell.tile < (int)assets_.size() ? assets_[cell.tile].get() : nullptr;
        if (!a) continue;
        int x = KeyX(k), y = KeyY(k);
        Resolved r;
        r.asset = a;
        r.frames = &a->frames;
        r.flags = cell.flags;
        r.collider = a->collider;
        if (a->kind == TileAsset::Animated) {
            r.speed = a->speed;
            r.frameOffset = (int)std::lround(a->startTime * a->speed);
        } else if (a->kind == TileAsset::Rule) {
            auto same = [&](int dx, int dy) {
                auto it = cells_.find(Key(x + dx, y + dy));
                return it != cells_.end() && it->second.tile == cell.tile;
            };
            for (const TileAsset::TileRule& rule : a->rules) {
                // Candidate transforms: (rotation steps, mirror x, mirror y).
                struct Tf { int rot; bool mx, my; };
                std::vector<Tf> tfs{{0, false, false}};
                if (rule.transform == TileAsset::Rotated) tfs = {{0, false, false}, {1, false, false}, {2, false, false}, {3, false, false}};
                if (rule.transform == TileAsset::MirrorX) tfs.push_back({0, true, false});
                if (rule.transform == TileAsset::MirrorY) tfs.push_back({0, false, true});
                if (rule.transform == TileAsset::MirrorXY) { tfs.push_back({0, true, false}); tfs.push_back({0, false, true}); tfs.push_back({0, true, true}); }
                bool matched = false;
                for (const Tf& tf : tfs) {
                    bool ok = true;
                    for (int i = 0; i < 8 && ok; ++i) {
                        if (rule.neighbors[i] == TileAsset::Any) continue;
                        int dx = kNeighborOffsets[i][0], dy = kNeighborOffsets[i][1];
                        if (tf.mx) dx = -dx;
                        if (tf.my) dy = -dy;
                        for (int s = 0; s < tf.rot; ++s) { int t = dx; dx = -dy; dy = t; }   // 90 degrees counter-clockwise
                        bool has = same(dx, dy);
                        ok = rule.neighbors[i] == TileAsset::This ? has : !has;
                    }
                    if (!ok) continue;
                    r.frames = &rule.frames;
                    r.flags = (uint8_t)((cell.flags & ~kTileRotMask) | ((cell.flags + tf.rot) & kTileRotMask));
                    if (tf.mx) r.flags ^= kTileFlipX;
                    if (tf.my) r.flags ^= kTileFlipY;
                    if (rule.output == TileAsset::Random) r.frameOffset = (int)(HashCell(x, y) % (uint32_t)std::max<size_t>(rule.frames.size(), 1));
                    if (rule.output == TileAsset::Animation) r.speed = rule.speed;
                    if (rule.collider >= 0) r.collider = rule.collider;
                    matched = true;
                    break;
                }
                if (matched) break;
            }
        }
        resolved_[k] = r;
    }
    resolvedRevision_ = revision_;
    assetStamp_ = TileLibrary::Generation();
}

const Tilemap::Resolved* Tilemap::Resolve(int x, int y) {
    if (resolvedRevision_ != revision_ || assetStamp_ != TileLibrary::Generation()) RebuildResolved();
    // Pick up tile files changed on disk (checked at most every half second).
    static auto lastPoll = std::chrono::steady_clock::now();
    auto now = std::chrono::steady_clock::now();
    if (now - lastPoll > std::chrono::milliseconds(500)) {
        lastPoll = now;
        for (const std::string& t : tiles_) TileLibrary::Load(t);
        if (assetStamp_ != TileLibrary::Generation()) RebuildResolved();
    }
    auto it = resolved_.find(Key(x, y));
    return it == resolved_.end() ? nullptr : &it->second;
}

int Tilemap::FrameAt(const Resolved& r, float time) const {
    const std::vector<int>& f = *r.frames;
    if (f.empty()) return 0;
    int n = (int)f.size();
    int i = r.frameOffset;
    if (r.speed > 0 && n > 1) i += (int)std::floor(time * r.speed * animationFrameRate);
    return f[((i % n) + n) % n];
}

// ------------------------------------------------------------------ renderer / collider
void TilemapRenderer::Describe(IArchive& ar) {
    PropInfo sl = P("sortingLayer");
    sl.sortingLayer = true;
    ar.Text(sl, sortingLayer);
    ar.Int(P("sortingOrder"), sortingOrder);
    ar.Bool(P("pointFilter"), pointFilter);
}

void TilemapCollider2D::Describe(IArchive& ar) { Collider2D::Describe(ar); }

std::string TilemapCollider2D::ShapeKey() const {
    auto* tm = gameObject ? gameObject->GetComponent<Tilemap>() : nullptr;
    Grid* g = tm ? tm->GetGrid() : nullptr;
    if (!tm || !g) return "none";
    char b[160];
    std::snprintf(b, sizeof(b), "%llu|%llu|%g,%g,%g,%g|%d", (unsigned long long)tm->Revision(), (unsigned long long)TileLibrary::Generation(),
                  g->cellSize.x, g->cellSize.y, g->cellGap.x, g->cellGap.y, g->cellLayout);
    return b;
}

void TilemapCollider2D::BuildPolygons(std::vector<std::vector<Vec2>>& out) const {
    auto* tm = gameObject ? gameObject->GetComponent<Tilemap>() : nullptr;
    Grid* g = tm ? tm->GetGrid() : nullptr;
    if (!tm || !g) return;
    std::unordered_set<int64_t> solid;
    for (auto& [k, c] : tm->Cells()) {
        const Tilemap::Resolved* r = tm->Resolve(Tilemap::KeyX(k), Tilemap::KeyY(k));
        if (r && r->collider != TileAsset::NoCollider) solid.insert(k);
    }
    // Cells live in the tilemap object's own space (the Grid only supplies the layout).
    auto loc = [](Vec2 p) { return p; };
    bool merge = g->cellLayout == (int)GridLayout::Rectangle && g->cellGap.x == 0 && g->cellGap.y == 0;
    if (!merge) {
        for (int64_t k : solid) {
            std::vector<Vec2> s = g->CellShape(Tilemap::KeyX(k), Tilemap::KeyY(k));
            for (auto& p : s) p = loc(p);
            out.push_back(std::move(s));
        }
        return;
    }
    // Greedy rectangles: extend right, then up while the whole row is solid and unused.
    std::vector<int64_t> keys(solid.begin(), solid.end());
    std::sort(keys.begin(), keys.end(), [](int64_t a, int64_t b) {
        return Tilemap::KeyY(a) != Tilemap::KeyY(b) ? Tilemap::KeyY(a) < Tilemap::KeyY(b) : Tilemap::KeyX(a) < Tilemap::KeyX(b);
    });
    std::unordered_set<int64_t> used;
    float px = g->cellSize.x, py = g->cellSize.y;
    for (int64_t k : keys) {
        if (used.contains(k)) continue;
        int x0 = Tilemap::KeyX(k), y0 = Tilemap::KeyY(k), x1 = x0, y1 = y0;
        auto free = [&](int x, int y) { int64_t q = Tilemap::Key(x, y); return solid.contains(q) && !used.contains(q); };
        while (free(x1 + 1, y0)) ++x1;
        for (;;) {
            bool row = true;
            for (int x = x0; x <= x1 && row; ++x) row = free(x, y1 + 1);
            if (!row) break;
            ++y1;
        }
        for (int y = y0; y <= y1; ++y)
            for (int x = x0; x <= x1; ++x) used.insert(Tilemap::Key(x, y));
        out.push_back({loc({x0 * px, y0 * py}), loc({(x1 + 1) * px, y0 * py}), loc({(x1 + 1) * px, (y1 + 1) * py}), loc({x0 * px, (y1 + 1) * py})});
    }
}

void RegisterTilemapComponents() {
    ComponentRegistry::Register<Grid>("Grid");
    ComponentRegistry::Register<Tilemap>("Tilemap");
    ComponentRegistry::Register<TilemapRenderer>("TilemapRenderer");
    ComponentRegistry::Register<TilemapCollider2D>("TilemapCollider2D");
}

}  // namespace prism
