// Prism Engine — navigation and AI movement (FR-WLD-04).
//
// A NavMeshSurface bakes the walkable space of its geometry into a NavMeshData: the scene is rasterized into
// columns of solid spans (like Recast's heightfield), floors with enough head room and a gentle enough slope become
// walkable cells, connected to neighbours within the step height and eroded by the agent radius. Several floors per
// column are supported (bridges, multi-storey buildings). Paths are found with A* over the cells (area costs, area
// masks, off-mesh links) and straightened by line-of-sight checks. NavMeshObstacles carve cells at run time;
// NavMeshAgents follow paths with acceleration, braking and simple avoidance.
#pragma once

#include <map>
#include <memory>

#include "prism/Scene.h"

namespace prism {

struct ProjectSettings;

constexpr int kNavAreaWalkable = 0, kNavAreaNotWalkable = 1, kNavAreaJump = 2, kNavMaxAreas = 32;

struct NavBuildSettings {
    float agentRadius = 0.5f, agentHeight = 2.0f, maxSlope = 45.0f, stepHeight = 0.4f;
    float cellSize = 0.0f;      // 0: agentRadius / 3
    float cellHeight = 0.05f;   // vertical rasterization step
};

struct NavMeshData {
    struct Span {
        float y = 0, top = 0;   // floor height and the height of the obstacle above it
        uint8_t area = 0;
    };
    NavBuildSettings settings;
    Vec3 origin;                // grid corner (min x, min z) and the bottom of the rasterized volume
    int width = 0, depth = 0;
    float cell = 0.2f;
    std::vector<uint32_t> columns;   // width*depth + 1 offsets into spans
    std::vector<Span> spans;
    std::vector<int32_t> links;      // 8 per span: neighbour in E, NE, N, NW, W, SW, S, SE (-1 = none)
    std::vector<int32_t> spanX, spanZ;
    ObjectId surface = 0;            // GameObject of the NavMeshSurface that baked it

    // Rebuilds links/spanX/spanZ from columns + spans (after loading or erosion).
    void BuildLinks();
    // Span under/near a position: within `vertical` of its floor. -1 when there is none.
    int SpanAt(Vec3 p, float vertical) const;
    Vec3 SpanPosition(int s) const;
    bool InGrid(int x, int z) const { return x >= 0 && z >= 0 && x < width && z < depth; }
    int Column(int x, int z) const { return z * width + x; }
    AABB Bounds() const;
    Json ToJson() const;
    static bool FromJson(const Json& j, NavMeshData& out);
};

// ---- components ------------------------------------------------------------------------------
class NavMeshSurface final : public Component {
public:
    const char* TypeName() const override { return "NavMeshSurface"; }
    void Describe(IArchive& ar) override;
    NavBuildSettings build;
    int collectObjects = 0;      // 0 all objects, 1 inside the volume, 2 this object's children
    Vec3 center{0, 2, 0}, size{20, 10, 20};   // volume (local space) for collectObjects == 1
    int useGeometry = 0;         // 0 render meshes, 1 physics colliders
    int layerMask = -1;
    int defaultArea = kNavAreaWalkable;
    std::string navMeshData;     // asset reference of the baked data (.navmesh)
    std::shared_ptr<NavMeshData> data;   // runtime: loaded or freshly built
};

class NavMeshModifier final : public Component {
public:
    const char* TypeName() const override { return "NavMeshModifier"; }
    void Describe(IArchive& ar) override;
    bool overrideArea = false;
    int area = kNavAreaWalkable;
    bool ignoreFromBuild = false;
    bool applyToChildren = true;
};

class NavMeshModifierVolume final : public Component {
public:
    const char* TypeName() const override { return "NavMeshModifierVolume"; }
    void Describe(IArchive& ar) override;
    Vec3 center{0, 0, 0}, size{4, 4, 4};
    int area = kNavAreaNotWalkable;
};

class OffMeshLink final : public Component {
public:
    const char* TypeName() const override { return "OffMeshLink"; }
    void Describe(IArchive& ar) override;
    void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) override;
    ObjectId startTransform = 0, endTransform = 0;   // GameObjects (0 = this object for the start)
    bool biDirectional = true;
    bool activated = true;
    float costOverride = -1;    // < 0: distance x area cost
    int area = kNavAreaJump;
};

class NavMeshObstacle final : public Component {
public:
    const char* TypeName() const override { return "NavMeshObstacle"; }
    void Describe(IArchive& ar) override;
    int shape = 1;              // 0 capsule, 1 box
    Vec3 center{0, 0, 0}, size{1, 1, 1};   // capsule: size.x = radius * 2, size.y = height
    bool carve = false;
    float moveThreshold = 0.1f;
    // Runtime.
    Vec3 carvedAt;
    Quat carvedRot;
    bool carved = false;
};

enum class NavPathStatus { Complete = 0, Partial = 1, Invalid = 2 };

class NavMeshAgent final : public Component {
public:
    const char* TypeName() const override { return "NavMeshAgent"; }
    void Describe(IArchive& ar) override;
    float speed = 3.5f, angularSpeed = 120.0f, acceleration = 8.0f, stoppingDistance = 0.0f;
    bool autoBraking = true;
    float radius = 0.5f, height = 2.0f, baseOffset = 0.0f;
    int avoidancePriority = 50;
    int areaMask = -1;
    bool updatePosition = true, updateRotation = true, autoTraverseOffMeshLink = true, autoRepath = true;
    // Runtime state.
    bool hasDestination = false, isStopped = false, onLink = false;
    Vec3 destination, velocity, nextPosition;
    std::vector<Vec3> corners;
    std::vector<int> linkAt;         // per corner: index of an off-mesh link that starts there (-1 otherwise)
    int corner = 0;
    NavPathStatus pathStatus = NavPathStatus::Invalid;
    uint32_t pathVersion = 0;
    Vec3 linkStart, linkEnd;
    float linkT = 0;
    bool initialized = false;
};

struct NavPath {
    NavPathStatus status = NavPathStatus::Invalid;
    std::vector<Vec3> corners;
    std::vector<int> linkAt;
};

struct NavHit {
    bool hit = false;
    Vec3 position, normal{0, 1, 0};
    float distance = 0;
    int area = 0;
};

class NavigationSystem {
public:
    // Bakes a surface's geometry. Logs and returns null when there is nothing walkable.
    static std::shared_ptr<NavMeshData> Bake(Scene& scene, NavMeshSurface& surface, std::string* report = nullptr);
    static bool Save(const NavMeshData& data, const fs::path& file);
    static std::shared_ptr<NavMeshData> Load(const fs::path& file);

    // Loads the data of every NavMeshSurface in the scene (keeps freshly built data in memory).
    void Attach(Scene& scene);
    void Clear();
    std::vector<std::shared_ptr<NavMeshData>> Meshes() const;
    // Per frame while playing: carving, off-mesh links, agents.
    void Update(Scene& scene, float dt, const ProjectSettings& settings);

    bool CalculatePath(Vec3 from, Vec3 to, int areaMask, NavPath& out, const ProjectSettings& settings);
    bool SamplePosition(Vec3 p, float maxDistance, int areaMask, NavHit& out) const;
    bool Raycast(Vec3 from, Vec3 to, int areaMask, NavHit& out) const;   // true when something blocks the way
    bool SetDestination(Scene& scene, NavMeshAgent& agent, Vec3 target, const ProjectSettings& settings);
    void Warp(NavMeshAgent& agent, Vec3 position);
    uint32_t CarveVersion() const { return carveVersion_; }

    // Area costs: project defaults, overridable at run time (NavMesh.SetAreaCost).
    float AreaCost(int area, const ProjectSettings& settings) const;
    void SetAreaCost(int area, float cost) { costOverride_[area] = cost; }
    void ResetAreaCosts() { costOverride_.clear(); }

private:
    struct MeshState {
        std::shared_ptr<NavMeshData> data;
        std::vector<uint8_t> blocked;    // carved spans
    };
    struct Link {
        int mesh = -1, startSpan = -1, endSpan = -1;
        Vec3 start, end;
        bool bidirectional = true;
        float costOverride = -1;
        int area = kNavAreaJump;
    };
    std::vector<MeshState> meshes_;
    std::vector<Link> links_;
    std::map<int, float> costOverride_;
    uint32_t carveVersion_ = 1;

    int MeshAt(Vec3 p, float vertical, int* span) const;
    bool Walkable(const MeshState& m, int s, int areaMask) const;
    bool LineOfSight(const MeshState& m, int fromSpan, Vec3 a, Vec3 b, int areaMask, int* lastSpan = nullptr) const;
    void UpdateLinks(Scene& scene);
    void UpdateCarving(Scene& scene);
    void MoveAgent(Scene& scene, NavMeshAgent& agent, float dt, const std::vector<NavMeshAgent*>& all,
                   const std::vector<NavMeshObstacle*>& obstacles, const ProjectSettings& settings);
};

void RegisterNavigationComponents();

}  // namespace prism
