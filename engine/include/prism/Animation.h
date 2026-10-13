// Prism Engine — property animation: clips, controllers (state machines) and the Animator component.
#pragma once

#include "prism/Core.h"
#include "prism/Scene.h"

namespace prism {

// ---- curves ---------------------------------------------------------------------------
enum class KeyMode : int { Smooth = 0, Linear = 1, Constant = 2 };

struct Keyframe {
    float time = 0;
    float value = 0;
    int mode = (int)KeyMode::Smooth;   // how the segment that *starts* at this key is interpolated
};

class AnimationCurve {
public:
    std::vector<Keyframe> keys;        // sorted by time

    bool Empty() const { return keys.empty(); }
    float Evaluate(float t) const;
    float EndTime() const { return keys.empty() ? 0.0f : keys.back().time; }
    // Inserts or replaces a key (keys closer than `epsilon` in time are the same key). Returns its index.
    int SetKey(float time, float value, int mode = (int)KeyMode::Smooth, float epsilon = 1e-4f);
    void RemoveKey(int index);
    void Sort();
    int FindKey(float time, float epsilon = 1e-3f) const;
};

// One animated property: object path relative to the animator root, component type and property.
// Property names: "localPosition.x", "localEulerAngles.y", "localScale.z", "intensity", "tint.r", ...
// The pseudo component "GameObject" with property "active" toggles activeSelf.
struct AnimationBinding {
    std::string path;
    std::string component = "Transform";
    std::string property;
    AnimationCurve curve;
};

// Calls `function` on the scripts of the animated object when playback passes `time` (FR-ANM-01).
struct AnimationEvent {
    float time = 0;
    std::string function;
    std::string stringParameter;
    float floatParameter = 0;
    int intParameter = 0;
};

class AnimationClip {
public:
    std::string name;
    bool loop = true;
    float length = 0;                  // seconds; max(last key time) unless overridden
    std::vector<AnimationBinding> bindings;
    std::vector<AnimationEvent> events;   // sorted by time

    void RecalculateLength();
    AnimationBinding* Find(const std::string& path, const std::string& component, const std::string& property);
    AnimationBinding& GetOrAdd(const std::string& path, const std::string& component, const std::string& property);
    void Remove(size_t index);

    Json ToJson() const;
    static std::shared_ptr<AnimationClip> FromJson(const Json& j, const std::string& name);
};

// ---- controller ----------------------------------------------------------------------
enum class ParamType : int { Float = 0, Int = 1, Bool = 2, Trigger = 3 };
enum class CondMode : int { If = 0, IfNot = 1, Greater = 2, Less = 3, Equals = 4, NotEqual = 5 };

struct AnimParam {
    std::string name;
    int type = (int)ParamType::Float;
    float defaultValue = 0;
};

struct AnimCondition {
    std::string param;
    int mode = (int)CondMode::If;
    float threshold = 0;
};

struct AnimTransition {
    std::string from;                  // empty = from any state
    std::string to;
    bool hasExitTime = true;
    float exitTime = 0.9f;             // normalized time of the source state
    float duration = 0.2f;             // cross-fade length in seconds
    std::vector<AnimCondition> conditions;
};

// Blend tree (FR-ANM-02): children are mixed by one parameter (1D) or two (2D freeform, gradient band interpolation).
enum class BlendType : int { Simple1D = 0, Freeform2D = 1 };

struct BlendChild {
    std::string clip;                  // AnimationClip asset reference
    float threshold = 0;               // 1D position
    Vec2 position{0, 0};               // 2D position
    float speed = 1.0f;
};

struct BlendTree {
    int type = (int)BlendType::Simple1D;
    std::string paramX, paramY;
    std::vector<BlendChild> children;
};

// Child weights (summing to 1) for parameter values x (and y for 2D).
std::vector<float> BlendWeights(const BlendTree& tree, float x, float y);

enum class MotionType : int { Clip = 0, BlendTree = 1 };

struct AnimState {
    std::string name;
    std::string clip;                  // AnimationClip asset reference (motion = Clip)
    float speed = 1.0f;
    Vec2 position{0, 0};               // node position in the controller editor
    int motion = (int)MotionType::Clip;
    BlendTree tree;                    // motion = BlendTree
};

enum class LayerBlending : int { Override = 0, Additive = 1 };

// An extra state machine layered over the base one: its result replaces (Override) or adds to (Additive) the
// layers below for the properties of the objects in `mask` (empty = every object), scaled by `weight`.
struct AnimLayer {
    std::string name = "Layer";
    float weight = 1.0f;
    int blending = (int)LayerBlending::Override;
    std::vector<std::string> mask;     // animation paths ("" = root); children of a path are included
    std::string defaultState;
    std::vector<AnimState> states;
    std::vector<AnimTransition> transitions;
};

class AnimatorController {
public:
    std::string name;
    std::string defaultState;          // base layer
    std::vector<AnimParam> params;
    std::vector<AnimState> states;     // base layer
    std::vector<AnimTransition> transitions;   // base layer
    std::string baseLayerName = "Base Layer";
    std::vector<AnimLayer> layers;     // layers above the base one (index 1..)

    int FindState(const std::string& n) const;
    int FindParam(const std::string& n) const;
    int LayerCount() const { return 1 + (int)layers.size(); }
    // Swaps layer `index` (>= 1) with the base-layer fields, so code written for the base layer can edit it.
    void SwapWithBase(int index);

    Json ToJson() const;
    static std::shared_ptr<AnimatorController> FromJson(const Json& j, const std::string& name);
};

// ---- component --------------------------------------------------------------------------
class Animator final : public Component {
public:
    const char* TypeName() const override { return "Animator"; }
    void Describe(IArchive& ar) override;

    std::string controller;            // AnimatorController asset reference
    std::string clip;                  // optional: plays a single clip when there is no controller
    float speed = 1.0f;
};

// ---- helpers shared with the editor ---------------------------------------------------------
struct AnimatableProperty {
    std::string component;             // "Transform", "Light", ...
    std::string property;              // "localPosition.x"
    float value = 0;
};

// Every numeric property of `go` that can be animated (current values).
void CollectAnimatable(GameObject& go, std::vector<AnimatableProperty>& out);
// Reads / writes one animated property of `go`; returns false when it does not exist.
bool ReadAnimated(GameObject& go, const std::string& component, const std::string& property, float& value);
bool WriteAnimated(GameObject& go, const std::string& component, const std::string& property, float value);
// Finds the object addressed by `path` below `root` ("" = root itself).
GameObject* ResolveAnimationPath(Transform& root, const std::string& path);
// Path of `target` relative to `root` ("" when equal, nullopt when not a descendant).
std::optional<std::string> AnimationPathOf(const Transform& root, const Transform& target);

// ---- runtime ---------------------------------------------------------------------------------
class AnimationSystem {
public:
    AnimationSystem();
    ~AnimationSystem();
    AnimationSystem(const AnimationSystem&) = delete;
    AnimationSystem& operator=(const AnimationSystem&) = delete;

    void BeginPlay(Scene& scene);
    void EndPlay();
    void Update(Scene& scene, float dt);

    // Pose a hierarchy with a clip at `time` (used by the editor's Animation window).
    static void Sample(Transform& root, const AnimationClip& clip, float time);

    // Playables: weighted clip samples per layer, blended like Animator layers (override or additive, masks by path)
    // and written to the hierarchy under `root`. `outputWeight` < 1 blends the result over the current pose.
    struct PlayableSample { std::shared_ptr<AnimationClip> clip; float time = 0, weight = 1; };
    struct PlayableLayer {
        std::vector<PlayableSample> samples;
        float weight = 1;
        bool additive = false;
        std::vector<std::string> mask;
    };
    static void ApplyLayers(Transform& root, const std::vector<PlayableLayer>& layers, float outputWeight = 1.0f);
    // An Animator driven by a playable graph does not run its own controller.
    void Suspend(ObjectId animator, bool suspended);
    bool IsSuspended(ObjectId animator) const;

    // Script API (addressed by Animator component id).
    bool Play(Scene& scene, ObjectId animator, const std::string& state, float normalizedTime = 0.0f, int layer = 0);
    bool SetLayerWeight(ObjectId animator, int layer, float weight);
    bool GetLayerWeight(ObjectId animator, int layer, float& weight) const;
    int LayerCount(ObjectId animator) const;
    bool CurrentState(ObjectId animator, int layer, std::string& name, float& normalizedTime) const;

    // Animation events that fired during the last Update: dispatched to scripts by the engine.
    struct FiredEvent { ObjectId gameObject; AnimationEvent event; };
    std::vector<FiredEvent> TakeEvents();
    bool SetFloat(ObjectId animator, const std::string& name, float v);
    bool GetFloat(ObjectId animator, const std::string& name, float& v);
    bool SetTrigger(ObjectId animator, const std::string& name, bool on);
    bool CurrentState(ObjectId animator, std::string& name, float& normalizedTime) const;
    bool IsInTransition(ObjectId animator) const;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

}  // namespace prism
