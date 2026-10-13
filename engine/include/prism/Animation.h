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

class AnimationClip {
public:
    std::string name;
    bool loop = true;
    float length = 0;                  // seconds; max(last key time) unless overridden
    std::vector<AnimationBinding> bindings;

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

struct AnimState {
    std::string name;
    std::string clip;                  // AnimationClip asset reference
    float speed = 1.0f;
    Vec2 position{0, 0};               // node position in the controller editor
};

class AnimatorController {
public:
    std::string name;
    std::string defaultState;
    std::vector<AnimParam> params;
    std::vector<AnimState> states;
    std::vector<AnimTransition> transitions;

    int FindState(const std::string& n) const;
    int FindParam(const std::string& n) const;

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

    // Script API (addressed by Animator component id).
    bool Play(Scene& scene, ObjectId animator, const std::string& state, float normalizedTime = 0.0f);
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
