// Prism Engine — 3D model import (glTF 2.0 / GLB): node hierarchy, meshes, skins, materials, textures, animations.
//
// Sub-assets of a model are addressed with references of the form "<model guid>#<kind><index>":
//   #m<mesh>.<primitive>   mesh primitive        #mat<i>   material
//   #tex<i>                texture               #anim<i>  animation clip
#pragma once

#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/Scene.h"

namespace prism {

struct ModelNode {
    std::string name;
    int parent = -1;
    std::vector<int> children;
    Vec3 translation{0, 0, 0};
    Quat rotation{0, 0, 0, 1};
    Vec3 scale{1, 1, 1};
    int mesh = -1;
    int skin = -1;
};

struct ModelSkin {
    std::vector<int> joints;   // node indices; vertex joint indices address this list
};

struct ModelPrimitive {
    std::shared_ptr<Mesh> mesh;
    int material = -1;
};

struct ModelMesh {
    std::string name;
    std::vector<ModelPrimitive> primitives;
};

struct ModelData {
    std::string name;
    std::vector<ModelNode> nodes;
    std::vector<int> roots;                              // scene root nodes
    std::vector<ModelMesh> meshes;
    std::vector<ModelSkin> skins;
    std::vector<std::shared_ptr<Material>> materials;
    std::vector<std::shared_ptr<Texture>> textures;
    std::vector<std::shared_ptr<AnimationClip>> clips;   // curve paths are relative to the instantiated root object

    // Path of a node below the instantiated container ("Armature/Hips/Spine").
    std::string NodePath(int node) const;
};

// Import settings of a model, stored in its .meta under "importer" (FR-AST-05).
struct ModelImportSettings {
    float scale = 1.0f;              // applied to vertices, node positions, bind poses and position curves
    int normals = 0;                 // 0 import from the file, 1 calculate (hard edges above smoothingAngle)
    float smoothingAngle = 60.0f;
    bool weldVertices = false;       // merge identical vertices
    bool generateColliders = false;  // mesh colliders on instantiated rigid meshes
    int rig = 1;                     // 0 none (skinning removed), 1 generic (skinned meshes + bones)
    bool importAnimation = true;
    struct Clip {
        std::string name;            // clip name in the file
        std::string rename;          // empty = keep
        bool import = true;
        bool loop = true;
    };
    std::vector<Clip> clips;
    int materials = 0;               // 0 embedded materials, 1 none (default material)
    std::map<std::string, std::string> remap;   // embedded material name -> external material reference

    Json ToJson() const;
    static ModelImportSettings FromJson(const Json& j);
    bool operator==(const ModelImportSettings& o) const { return ToJson() == o.ToJson(); }
};

void ApplyModelImportSettings(ModelData& model, const ModelImportSettings& settings);

// Parses a .gltf (with external or embedded buffers) or .glb file. `modelRef` is the model's asset GUID; it is
// used to build the sub-asset references stored in materials and clips. Returns null and sets `error` on failure.
std::shared_ptr<ModelData> LoadGltf(const fs::path& file, const std::string& modelRef, std::string& error);

// Creates the object hierarchy for a model asset below `parent`. Returns the container root (null if the model
// cannot be loaded). Skinned meshes get a SkinnedMeshRenderer bound to the created bone objects; when the model
// has animations an Animator playing the first clip is added to the root.
GameObject* InstantiateModel(Scene& scene, const std::string& modelRef, Transform* parent = nullptr);

}  // namespace prism
