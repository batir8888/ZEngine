// Prism Engine — built-in components.
#pragma once

#include "prism/Assets.h"
#include "prism/Scene.h"

namespace prism {

// Image effects applied to a camera's output (HDR rendering, bloom, tone mapping, colour grading).
struct PostSettings {
    bool enabled = false;
    float exposure = 1.0f;
    int tonemap = 1;               // 0 none, 1 ACES, 2 Reinhard
    bool bloom = true;
    float bloomThreshold = 1.0f;
    float bloomIntensity = 0.5f;
    float vignette = 0.0f;         // 0..1
    float saturation = 1.0f;
    float contrast = 1.0f;
    // Color grading.
    Color colorFilter{1, 1, 1, 1};
    float hueShift = 0;            // degrees
    float temperature = 0;         // -1 (cool) .. 1 (warm)
    float tint = 0;                // -1 (green) .. 1 (magenta)
    // Depth of field: sharp within focusDistance +- focusRange (world units), blurred beyond.
    bool dof = false;
    float focusDistance = 10.0f;
    float focusRange = 3.0f;
    float dofMaxBlur = 1.0f;       // 0..1
    // Camera motion blur.
    bool motionBlur = false;
    float motionBlurIntensity = 0.5f;
    // Screen-space ambient occlusion.
    bool ssao = false;
    float ssaoRadius = 0.6f;
    float ssaoIntensity = 1.0f;
    float chromaticAberration = 0;  // 0..1
    float grain = 0;                // 0..1

    // Inspector/serialization of the effect parameters; `overrides` (Volume) adds one "override" flag per group.
    void Describe(IArchive& ar, uint32_t* overrides = nullptr);
    enum Group : uint32_t { kExposure = 1, kBloom = 2, kGrading = 4, kVignette = 8, kDof = 16, kMotion = 32, kAo = 64, kLens = 128 };
};

class PostProcess final : public Component {
public:
    const char* TypeName() const override { return "PostProcess"; }
    void Describe(IArchive& ar) override;

    PostSettings settings;   // camera-level effects (volumes blend on top)

    PostSettings ToSettings() const {
        PostSettings s = settings;
        s.enabled = enabled;
        return s;
    }
};

// Post-processing volume (FR-GFX-11): global, or a local box (size, in local space) that fades in over blendDistance.
// Volumes are applied in priority order; each overrides the parameter groups that are switched on.
class Volume final : public Component {
public:
    const char* TypeName() const override { return "Volume"; }
    void Describe(IArchive& ar) override;
    bool isGlobal = true;
    float priority = 0;
    float weight = 1.0f;
    float blendDistance = 0;
    Vec3 size{10, 10, 10};
    uint32_t overrides = 0;   // PostSettings::Group bits
    PostSettings profile;
};

// Level of detail (FR-GFX-10): levels with the renderers (objects and their children) shown while the group's size
// on screen (relative to the view height) is at least `height`; below the last level the group is culled. Near a
// switch the two levels cross-fade with a dither pattern over `fadeWidth` of the level's range.
class LODGroup final : public Component {
public:
    const char* TypeName() const override { return "LODGroup"; }
    void Describe(IArchive& ar) override;
    // [{"height": 0.6, "renderers": [{"$ref": id}, ...]}, ...], heights decreasing.
    Json lods = Json::array({Json::object({{"height", 0.6f}, {"renderers", Json::array()}}),
                             Json::object({{"height", 0.3f}, {"renderers", Json::array()}}),
                             Json::object({{"height", 0.1f}, {"renderers", Json::array()}})});
    bool crossFade = true;
    float fadeWidth = 0.15f;
    float size = 0;               // world size; 0 = from the bounds of the first level
    // Runtime (last rendered view).
    float lastRelativeHeight = 0;
    int lastLevel = -1;           // -1 culled
};

// Effects for a camera: its PostProcess component, then the volumes around `cameraPos`. `enabled` is false when no
// component or volume applies.
PostSettings ResolvePostSettings(Scene& scene, const GameObject* camera, const Vec3& cameraPos);

class Camera final : public Component {
public:
    const char* TypeName() const override { return "Camera"; }
    void Describe(IArchive& ar) override;

    float fieldOfView = 60.0f;   // vertical, degrees
    float nearClip = 0.1f;
    float farClip = 1000.0f;
    bool orthographic = false;
    float orthoSize = 5.0f;      // half-height
    Color background{0.19f, 0.30f, 0.47f, 1.0f};
    bool useSkybox = true;
    int depth = 0;               // higher renders on top; also main-camera tie-break
    int cullingMask = -1;        // layers this camera renders (bit i = layer i)

    Mat4 View() const;
    Mat4 Projection(float aspect) const;
};

enum class LightType : int { Directional = 0, Point = 1, Spot = 2 };

class Light final : public Component {
public:
    const char* TypeName() const override { return "Light"; }
    void Describe(IArchive& ar) override;

    int type = (int)LightType::Directional;
    Color color{1, 0.96f, 0.9f, 1};
    float intensity = 1.0f;
    float range = 10.0f;
    float spotAngle = 40.0f;
    bool shadows = true;
    float shadowStrength = 1.0f;   // 0 = no darkening .. 1 = fully dark
    float shadowBias = 1.0f;       // normal-offset scale of point and spot shadows (texels of the shadow map)
};

class MeshRenderer final : public Component {
public:
    const char* TypeName() const override { return "MeshRenderer"; }
    void Describe(IArchive& ar) override;

    std::string mesh = "builtin:Cube";
    std::string material = "builtin:Default";
    Color tint{1, 1, 1, 1};
    bool castShadows = true;
    bool receiveShadows = true;
    // Runtime overrides of custom-shader properties (MaterialPropertyBlock) and extra keywords; not saved.
    Json propertyBlock = Json::object();
    std::vector<std::string> keywords;

    // Runtime (renderer): the mesh and material last resolved for `mesh` / `material`, kept until a reference or
    // the asset caches change (AssetDatabase::CacheGeneration).
    struct Resolved {
        std::string meshRef, materialRef;
        uint64_t generation = ~0ull;
        std::shared_ptr<Mesh> mesh;
        std::shared_ptr<Material> material;
    };
    mutable Resolved resolved;
};

// Height-field terrain: a grid mesh whose heights can be sculpted in the editor.
class Terrain final : public Component {
public:
    const char* TypeName() const override { return "Terrain"; }
    void Describe(IArchive& ar) override;

    int resolution = 129;                  // vertices per side
    Vec3 size{100, 30, 100};               // extent in world units; heights span 0..size.y
    std::string material = "builtin:Green";
    std::string heightmap;                 // optional grayscale texture used to initialise empty terrain
    float uvRepeat = 25.0f;                // texture tiles across the terrain
    std::string heights;                   // serialized height data (base64 of uint16 samples)

    // Runtime.
    std::vector<uint16_t> data;            // resolution * resolution samples, row-major (z rows)
    std::shared_ptr<Mesh> mesh;
    bool meshDirty = true;
    uint32_t revision = 0;
    uint32_t encodedRevision = ~0u;

    void EnsureData();                     // decodes `heights` / initialises from the heightmap / flat
    std::shared_ptr<Mesh> GetMesh();       // (re)builds the render + collision mesh when needed
    float HeightAtLocal(float x, float z); // bilinear sample in local space (world units)
    // Brush in local space. mode: 0 raise (amount > 0) / lower, 1 smooth, 2 flatten to `target` (world units).
    void Brush(float x, float z, float radius, float amount, int mode, float target = 0);
};

// Plays a Timeline asset (FR-ANM-05); the timeline itself runs in the scripting layer (PrismEngine.Timeline).
class PlayableDirector final : public Component {
public:
    const char* TypeName() const override { return "PlayableDirector"; }
    void Describe(IArchive& ar) override;
    void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) override;
    std::string timeline;          // .timeline asset reference
    bool playOnAwake = true;
    int wrapMode = 0;              // 0 hold, 1 loop, 2 none
    float initialTime = 0;
    int updateMode = 0;            // 0 game time, 1 unscaled game time, 2 manual
    Json bindings = Json::object();   // track id -> {"$ref": GameObject id}
};

// Wind for particles (and anything that asks WindAt): directional (along the object's forward axis, everywhere)
// or spherical (blowing outwards inside `radius`, fading towards the edge), with turbulence and pulses.
class WindZone final : public Component {
public:
    const char* TypeName() const override { return "WindZone"; }
    void Describe(IArchive& ar) override;
    int mode = 0;                 // 0 directional, 1 spherical
    float radius = 20.0f;
    float main = 1.0f;            // strength (units / s^2)
    float turbulence = 1.0f;
    float pulseMagnitude = 0.5f;
    float pulseFrequency = 0.01f; // pulses per second
    // Wind acceleration at a world position from every active zone of the scene.
    static Vec3 WindAt(const std::vector<WindZone*>& zones, Vec3 position, float time);
    static std::vector<WindZone*> Collect(class Scene& scene);
};

// Sorts every sprite below it as one unit (its layer and order), so a character made of parts stays together.
class SortingGroup final : public Component {
public:
    const char* TypeName() const override { return "SortingGroup"; }
    void Describe(IArchive& ar) override;
    std::string sortingLayer = "Default";
    int sortingOrder = 0;
};

// Flat textured quad in the scene (2D games); a texture can be a grid of frames.
class SpriteRenderer final : public Component {
public:
    const char* TypeName() const override { return "SpriteRenderer"; }
    void Describe(IArchive& ar) override;

    std::string sprite;              // texture asset reference, empty = white square
    Color color{1, 1, 1, 1};
    bool flipX = false, flipY = false;
    std::string sortingLayer = "Default";   // Project Settings → Sorting Layers; later layers draw on top
    int sortingOrder = 0;            // higher draws on top within the layer
    float pixelsPerUnit = 100.0f;
    int columns = 1, rows = 1;       // sprite sheet layout
    int frame = 0;                   // selected cell (row-major, left to right, top to bottom)
    bool pointFilter = false;        // nearest-neighbour sampling (pixel art)
};

// CPU particle emitter drawn as camera-facing billboards.
class ParticleSystem final : public Component {
public:
    const char* TypeName() const override { return "ParticleSystem"; }
    void Describe(IArchive& ar) override;

    // --- emission
    float duration = 5.0f;
    bool looping = true;
    bool playOnAwake = true;
    float rate = 20.0f;            // particles per second
    int burst = 0;                 // particles emitted at the start of every cycle
    int maxParticles = 1000;
    // --- shape
    int shape = 0;                 // 0 cone, 1 sphere, 2 box
    float angle = 25.0f;           // cone half-angle (degrees)
    float radius = 0.1f;
    Vec3 boxSize{1, 1, 1};
    // --- initial values (random between min and max)
    float lifetimeMin = 1.0f, lifetimeMax = 2.0f;
    float speedMin = 1.0f, speedMax = 3.0f;
    float sizeMin = 0.1f, sizeMax = 0.2f;
    float rotationSpeed = 0.0f;    // degrees per second (random sign)
    bool randomRotation = true;
    // --- over lifetime
    Color startColor{1, 1, 1, 1};
    Color endColor{1, 1, 1, 0};
    float sizeEnd = 1.0f;          // size multiplier reached at the end of life
    float gravity = 0.0f;          // multiplier of the world gravity
    float externalForces = 1.0f;   // multiplier of wind zones (0 = not affected)
    bool worldSpace = true;
    // --- rendering
    std::string texture;           // empty = soft white square
    int blend = 0;                 // 0 alpha, 1 additive

    // --- runtime (not serialized)
    struct Particle {
        Vec3 position, velocity;
        float age = 0, lifetime = 1, size = 0.1f, rotation = 0, angularVelocity = 0;
        Color color0, color1;
    };
    std::vector<Particle> particles;
    bool playing = false;
    float systemTime = 0;
    float emitAccumulator = 0;
    uint32_t rngState = 0x9E3779B9u;

    void Play();
    void Stop(bool clear = false);
    void Emit(int count);
    // Advances the simulation; `worldGravity` is the scene gravity vector.
    void Simulate(float dt, const Vec3& worldGravity, const std::vector<class WindZone*>* wind = nullptr);
    float Rand();                  // [0,1)
    float Rand(float a, float b) { return a + (b - a) * Rand(); }
};

// Renders a mesh deformed by a set of bone objects (skeletal animation).
class SkinnedMeshRenderer final : public Component {
public:
    const char* TypeName() const override { return "SkinnedMeshRenderer"; }
    void Describe(IArchive& ar) override;
    void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) override;

    std::string mesh;
    std::string material = "builtin:Default";
    Color tint{1, 1, 1, 1};
    bool castShadows = true;
    bool receiveShadows = true;
    Json bones = Json::array();      // [{"$ref": object id}, ...], one entry per joint of the mesh's skin

    // Transforms of `bones` (null where the object is missing), resolved once and kept until the scene's structure
    // changes or the component is loaded / edited through Describe.
    const std::vector<Transform*>& BoneTransforms() const;

private:
    mutable std::vector<Transform*> boneTransforms_;
    mutable uint64_t boneVersion_ = ~0ull;
};

// ---- physics components ------------------------------------------------------
class Rigidbody final : public Component {
public:
    const char* TypeName() const override { return "Rigidbody"; }
    void Describe(IArchive& ar) override;

    float mass = 1.0f;
    float drag = 0.05f;
    float angularDrag = 0.05f;
    bool useGravity = true;
    bool isKinematic = false;
    bool freezeRotation = false;
    bool continuous = false;             // continuous collision detection against static geometry
    bool freezePosition[3] = {false, false, false};   // per-axis position locks (world axes)
    bool freezeRotationAxis[3] = {false, false, false};
};

class Collider : public Component {
public:
    void Describe(IArchive& ar) override;
    bool isTrigger = false;
    Vec3 center{0, 0, 0};
    float friction = 0.5f;
    float bounciness = 0.0f;
};

class BoxCollider final : public Collider {
public:
    const char* TypeName() const override { return "BoxCollider"; }
    void Describe(IArchive& ar) override;
    Vec3 size{1, 1, 1};
};

class SphereCollider final : public Collider {
public:
    const char* TypeName() const override { return "SphereCollider"; }
    void Describe(IArchive& ar) override;
    float radius = 0.5f;
};

class CapsuleCollider final : public Collider {
public:
    const char* TypeName() const override { return "CapsuleCollider"; }
    void Describe(IArchive& ar) override;
    float radius = 0.5f;
    float height = 2.0f;   // Y axis, includes the caps
};

// Collision geometry taken from a mesh (convex hull for moving bodies, exact triangles for static ones).
class MeshCollider final : public Collider {
public:
    const char* TypeName() const override { return "MeshCollider"; }
    void Describe(IArchive& ar) override;
    std::string mesh;        // empty = the MeshRenderer's mesh
    bool convex = true;
};

// Capsule character moved with collide-and-slide (no physics-driven motion).
class CharacterController final : public Component {
public:
    const char* TypeName() const override { return "CharacterController"; }
    void Describe(IArchive& ar) override;

    float height = 2.0f;
    float radius = 0.5f;
    Vec3 center{0, 0, 0};
    float slopeLimit = 45.0f;
    float stepOffset = 0.3f;
    float skinWidth = 0.05f;
};

class Joint : public Component {
public:
    void Describe(IArchive& ar) override;
    void RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) override { connectedBody = map(connectedBody); }

    ObjectId connectedBody = 0;     // another object with a Rigidbody; 0 = fixed to the world
    Vec3 anchor{0, 0, 0};           // in this object's local space
    bool enableCollision = false;   // may the two bodies collide with each other
};

class FixedJoint final : public Joint {
public:
    const char* TypeName() const override { return "FixedJoint"; }
};

class HingeJoint final : public Joint {
public:
    const char* TypeName() const override { return "HingeJoint"; }
    void Describe(IArchive& ar) override;
    Vec3 axis{0, 1, 0};             // local space
    bool useLimits = false;
    float minAngle = -45.0f;
    float maxAngle = 45.0f;
};

class SpringJoint final : public Joint {
public:
    const char* TypeName() const override { return "SpringJoint"; }
    void Describe(IArchive& ar) override;
    float frequency = 2.0f;         // oscillations per second
    float damping = 0.3f;           // damping ratio
    float minDistance = 0.0f;
    float maxDistance = 0.0f;       // 0 = the distance at start
};

// ---- audio ---------------------------------------------------------------------
class AudioListener final : public Component {
public:
    const char* TypeName() const override { return "AudioListener"; }
};

class AudioSource final : public Component {
public:
    const char* TypeName() const override { return "AudioSource"; }
    void Describe(IArchive& ar) override;

    std::string clip;            // audio asset reference (wav / mp3 / flac)
    float volume = 1.0f;
    float pitch = 1.0f;
    bool loop = false;
    bool playOnAwake = true;
    std::string group;           // mixer group ("" = master only)
    float spatialBlend = 0.0f;   // 0 = 2D, 1 = fully 3D
    float minDistance = 1.0f;
    float maxDistance = 50.0f;
    bool mute = false;
    int priority = 128;          // 0 = most important; decides which voices stay audible over the voice limit
    float dopplerLevel = 1.0f;
    int rolloffMode = 0;         // 0 logarithmic, 1 linear, 2 custom
    Json customRolloff = Json::array({Json::array({0.0f, 1.0f}), Json::array({1.0f, 0.0f})});   // [normalized distance, gain]
};

// While the listener is inside the zone, everything gets reverb (full within minDistance, none beyond maxDistance).
class AudioReverbZone final : public Component {
public:
    const char* TypeName() const override { return "AudioReverbZone"; }
    void Describe(IArchive& ar) override;
    float minDistance = 10.0f;
    float maxDistance = 15.0f;
    float roomSize = 0.7f;
    float damping = 0.5f;
    float wet = 0.4f;
};

// Attaches a managed (C#) behaviour to a GameObject.
class ScriptComponent final : public Component {
public:
    const char* TypeName() const override { return "Script"; }
    void Describe(IArchive& ar) override;

    std::string scriptType;          // fully-qualified managed type name
    Json fields = Json::object();    // serialized public fields

    // Runtime (not serialized).
    intptr_t managedHandle = 0;
    bool created = false;            // managed instance exists
    bool awoken = false;             // Awake called
    bool started = false;            // Start called
    bool enabledCalled = false;      // OnEnable called
    bool failed = false;
    int messageMask = ~0;            // ScriptMessage bits the class implements (LateUpdate/FixedUpdate are skipped otherwise)
};

void RegisterBuiltinComponents();

// Adds a collider matching a builtin primitive mesh ("Cube", "Sphere", ...). No-op for other names.
void AddPrimitiveCollider(GameObject& go, const std::string& meshName);

}  // namespace prism
