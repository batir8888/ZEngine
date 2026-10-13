// Prism Engine — property archive. Components describe their serialized
// properties once; the same description drives scene files, the Inspector,
// cloning and play-mode snapshots.
#pragma once

#include "prism/Core.h"
#include "prism/Math.h"

namespace prism {

struct PropInfo {
    const char* name = "";
    bool hasRange = false;
    float rangeMin = 0, rangeMax = 0;
    const char* tooltip = nullptr;
    const char* assetType = nullptr;  // "Mesh", "Material", "Texture", ... for asset references
    bool readOnly = false;
    bool hidden = false;               // serialized but not drawn in the Inspector
    float speed = 0;                   // drag speed hint for numeric fields (0 = default)
    bool layerMask = false;            // Int holding a 32-bit layer mask (Inspector shows a layer picker)
    bool sortingLayer = false;         // Text holding a sorting layer name (Inspector shows the project's sorting layers)
};

inline PropInfo P(const char* name) { PropInfo i; i.name = name; return i; }
inline PropInfo PRange(const char* name, float lo, float hi) { PropInfo i; i.name = name; i.hasRange = true; i.rangeMin = lo; i.rangeMax = hi; return i; }
inline PropInfo PAsset(const char* name, const char* type) { PropInfo i; i.name = name; i.assetType = type; return i; }

class IArchive {
public:
    virtual ~IArchive() = default;
    virtual bool Reading() const = 0;

    virtual void Bool(const PropInfo&, bool&) = 0;
    virtual void Int(const PropInfo&, int&) = 0;
    virtual void Float(const PropInfo&, float&) = 0;
    virtual void Text(const PropInfo&, std::string&) = 0;
    virtual void Vector(const PropInfo&, Vec3&) = 0;
    virtual void Rotation(const PropInfo&, Quat&) = 0;
    virtual void Colour(const PropInfo&, Color&) = 0;
    virtual void Choice(const PropInfo&, int& value, const char* const* names, int count) = 0;
    virtual void AssetRef(const PropInfo&, std::string& ref) = 0;
    virtual void Raw(const PropInfo&, Json&) = 0;  // free-form JSON (script fields)

    // Reference to another scene object. Archives that do not care treat it as a plain integer id.
    virtual void ObjectRef(const PropInfo& p, ObjectId& v) {
        int t = (int)v;
        Int(p, t);
        v = (ObjectId)t;
    }

    // 2D vectors travel through Vector() with z = 0, so every archive supports them without extra code.
    virtual void Vector2(const PropInfo& p, Vec2& v) {
        Vec3 t{v.x, v.y, 0};
        Vector(p, t);
        v = {t.x, t.y};
    }
};

// Writes properties to a JSON object.
class JsonWriter final : public IArchive {
public:
    explicit JsonWriter(Json& target) : j_(target) {}
    bool Reading() const override { return false; }
    void Bool(const PropInfo& p, bool& v) override { j_[p.name] = v; }
    void Int(const PropInfo& p, int& v) override { j_[p.name] = v; }
    void Float(const PropInfo& p, float& v) override { j_[p.name] = v; }
    void Text(const PropInfo& p, std::string& v) override { j_[p.name] = v; }
    void Vector(const PropInfo& p, Vec3& v) override { j_[p.name] = Json::array({v.x, v.y, v.z}); }
    void Rotation(const PropInfo& p, Quat& v) override { j_[p.name] = Json::array({v.x, v.y, v.z, v.w}); }
    void Colour(const PropInfo& p, Color& v) override { j_[p.name] = Json::array({v.r, v.g, v.b, v.a}); }
    void Choice(const PropInfo& p, int& v, const char* const* names, int count) override {
        j_[p.name] = (v >= 0 && v < count) ? std::string(names[v]) : std::to_string(v);
    }
    void AssetRef(const PropInfo& p, std::string& v) override { j_[p.name] = v; }
    void Raw(const PropInfo& p, Json& v) override { j_[p.name] = v; }
    void ObjectRef(const PropInfo& p, ObjectId& v) override { j_[p.name] = Json::object({{"$ref", v}}); }

private:
    Json& j_;
};

// Reads properties from a JSON object; missing keys keep their current value.
class JsonReader final : public IArchive {
public:
    explicit JsonReader(const Json& source) : j_(source) {}
    bool Reading() const override { return true; }
    void Bool(const PropInfo& p, bool& v) override { if (auto* e = Find(p)) { if (e->is_boolean()) v = e->get<bool>(); } }
    void Int(const PropInfo& p, int& v) override { if (auto* e = Find(p)) { if (e->is_number()) v = e->get<int>(); } }
    void Float(const PropInfo& p, float& v) override { if (auto* e = Find(p)) { if (e->is_number()) v = e->get<float>(); } }
    void Text(const PropInfo& p, std::string& v) override { if (auto* e = Find(p)) { if (e->is_string()) v = e->get<std::string>(); } }
    void Vector(const PropInfo& p, Vec3& v) override {
        if (auto* e = Find(p)) if (e->is_array() && e->size() >= 3) v = {(*e)[0].get<float>(), (*e)[1].get<float>(), (*e)[2].get<float>()};
    }
    void Rotation(const PropInfo& p, Quat& v) override {
        if (auto* e = Find(p)) if (e->is_array() && e->size() >= 4) v = {(*e)[0].get<float>(), (*e)[1].get<float>(), (*e)[2].get<float>(), (*e)[3].get<float>()};
    }
    void Colour(const PropInfo& p, Color& v) override {
        if (auto* e = Find(p)) if (e->is_array() && e->size() >= 3)
            v = {(*e)[0].get<float>(), (*e)[1].get<float>(), (*e)[2].get<float>(), e->size() > 3 ? (*e)[3].get<float>() : 1.0f};
    }
    void Choice(const PropInfo& p, int& v, const char* const* names, int count) override {
        if (auto* e = Find(p)) {
            if (e->is_string()) {
                const std::string s = e->get<std::string>();
                for (int i = 0; i < count; ++i) if (s == names[i]) { v = i; return; }
            } else if (e->is_number()) {
                v = e->get<int>();
            }
        }
    }
    void AssetRef(const PropInfo& p, std::string& v) override { if (auto* e = Find(p)) { if (e->is_string()) v = e->get<std::string>(); } }
    void Raw(const PropInfo& p, Json& v) override { if (auto* e = Find(p)) v = *e; }
    void ObjectRef(const PropInfo& p, ObjectId& v) override {
        if (auto* e = Find(p)) {
            if (e->is_object() && e->contains("$ref") && (*e)["$ref"].is_number_integer()) v = (*e)["$ref"].get<ObjectId>();
            else if (e->is_number_integer()) v = e->get<ObjectId>();
        }
    }

private:
    const Json* Find(const PropInfo& p) const {
        if (!j_.is_object()) return nullptr;
        auto it = j_.find(p.name);
        return it == j_.end() ? nullptr : &*it;
    }
    const Json& j_;
};

}  // namespace prism
