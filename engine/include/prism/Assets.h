// Prism Engine — assets: meshes, textures, materials and the asset database.
#pragma once

#include "prism/Core.h"
#include "prism/Math.h"

namespace prism {

class AnimationClip;
class AnimatorController;
struct AudioImportSettings;
struct AudioMixerAsset;
struct ModelData;
struct ModelImportSettings;

struct Vertex {
    Vec3 position;
    Vec3 normal;
    Vec2 uv;
};

// Per-vertex skinning data: up to four joints (indices into the skin's joint list) with weights.
struct SkinWeight {
    uint8_t joints[4] = {0, 0, 0, 0};
    float weights[4] = {0, 0, 0, 0};
};

class Mesh {
public:
    std::string name;
    std::vector<Vertex> vertices;
    std::vector<uint32_t> indices;
    AABB bounds;
    std::vector<SkinWeight> skin;     // empty for rigid meshes
    std::vector<Mat4> bindPoses;      // inverse bind matrices, one per joint of the skin
    bool IsSkinned() const { return !skin.empty(); }

    void RecalculateBounds();
    void RecalculateNormals();

    // Renderer-owned GPU data (opaque).
    std::shared_ptr<void> gpu;
    bool gpuDirty = true;
};

// Import settings of a texture file, stored in its .meta under "importer" (FR-AST-04).
struct TextureImportSettings {
    enum Type : int { Default = 0, NormalMap = 1, Sprite = 2 };
    int type = Default;
    bool srgb = true;      // color data; normal maps are always linear
    bool mipmaps = true;
    int wrap = 0;          // 0 repeat, 1 clamp, 2 mirror
    int filter = 2;        // 0 point, 1 bilinear, 2 trilinear
    int aniso = 8;         // anisotropy for trilinear filtering (1 = off)
    int maxSize = 8192;    // larger images are downscaled by halving on import
    int compression = 0;   // 0 none (RGBA8), 1 normal (BC1, or BC3 when the image has alpha; sizes multiple of 4)

    Json ToJson() const;
    static TextureImportSettings FromJson(const Json& j);
    bool operator==(const TextureImportSettings&) const = default;
};

class Texture {
public:
    std::string name;
    int width = 0, height = 0;
    int sourceWidth = 0, sourceHeight = 0;   // size of the image file before maxSize was applied
    bool srgb = true;
    bool mipmaps = true;
    int wrapMode = 0, filterMode = 2, anisoLevel = 8;   // see TextureImportSettings
    std::vector<uint8_t> rgba;  // RGBA8, row-major, top row first (empty for compressed textures)
    // Compressed textures: block format and the mip chain (level 0 first; mipmaps were made on import).
    enum Format : int { RGBA8 = 0, BC1 = 1, BC3 = 2 };
    int format = RGBA8;
    std::vector<std::vector<uint8_t>> mips;

    std::shared_ptr<void> gpu;
    bool gpuDirty = true;
};

class Material {
public:
    std::string name;
    std::string shader = "Standard";  // "Standard" (physically based, metallic/roughness) or "Unlit"
    Color color{1, 1, 1, 1};
    std::string albedoMap;            // texture asset reference, empty = none
    std::string normalMap;            // tangent-space normal map (+Y up), empty = none
    float normalScale = 1.0f;
    Color emission{0, 0, 0, 1};
    float specular = 0.25f;           // dielectric reflectance scale: F0 = 0.16 * specular (0.25 -> 4%)
    float shininess = 32.0f;          // legacy Blinn-Phong exponent; roughness is derived from it for old materials
    float metallic = 0.0f;
    float roughness = 0.5f;           // perceptual roughness (0 mirror .. 1 diffuse)
    std::string metallicRoughnessMap; // glTF layout: G = roughness, B = metallic (linear), empty = none
    std::string occlusionMap;         // R = ambient occlusion (linear), empty = none
    float occlusionStrength = 1.0f;
    Vec2 tiling{1, 1};
    bool doubleSided = false;
    int blendMode = 0;                // 0 opaque, 1 cutout (alpha test), 2 transparent (alpha blend)
    float cutoff = 0.5f;              // alpha threshold for cutout
    // Custom shaders (`shader` = GUID of a .shader asset): property values by name (number, [x,y,z,w] or a texture
    // reference) and enabled keywords.
    Json shaderProperties = Json::object();
    std::vector<std::string> keywords;
    static bool IsCustomShader(const std::string& shader) { return shader.size() == 32; }

    Json ToJson() const;
    static std::shared_ptr<Material> FromJson(const Json& j, const std::string& name);
};

enum class AssetType { Unknown, Folder, Scene, Prefab, Mesh, Texture, Material, Script, Shader, Audio, Text, Animation, Controller, Font, Model,
                       AssemblyDefinition, AudioMixer, InputActions, Custom /* imported by a C# ScriptedImporter */, ComputeShader, Timeline, Tile, TilePalette,
                       VisualTreeAsset /* .uxml */, StyleSheet /* .uss */ };
const char* AssetTypeName(AssetType t);

struct AssetRecord {
    Guid guid;
    std::string path;  // project-relative, '/' separators, e.g. "Assets/Models/ship.obj"
    AssetType type = AssetType::Unknown;
    bool isFolder = false;
};

// One entry of a memory snapshot (FR-DIA-02).
struct MemoryItem {
    std::string category, name, id;
    uint64_t bytes = 0;      // CPU (system memory)
    uint64_t gpuBytes = 0;   // GPU resources created for it
};

// One asset of a package file (FR-AST-12).
struct PackageItem {
    std::string path, guid, meta;   // path inside the package, GUID kept on import
    std::vector<uint8_t> data;
    std::string target;             // where it is written
    int status = 0;                 // 0 new, 1 replaces the asset with the same GUID, 2 path taken by another asset
    bool selected = true;
};

// Editor hooks into the managed asset pipeline (FR-AST-08).
struct ImportHooks {
    // Runs the ScriptedImporter for `path`, writing artifacts and manifest.json into `outDir`.
    std::function<bool(const std::string& path, const std::string& guid, const fs::path& outDir, std::string& error)> import;
    // AssetPostprocessors: new/changed, deleted and moved assets. Returns assets whose import settings were changed.
    std::function<std::vector<std::string>(const std::vector<std::string>& imported, const std::vector<std::string>& deleted,
                                           const std::vector<std::string>& moved, const std::vector<std::string>& movedFrom)> changed;
};

class AssetDatabase {
public:
    static AssetDatabase& Get();

    void SetProjectRoot(const fs::path& root);
    const fs::path& ProjectRoot() const { return root_; }
    fs::path AssetsRoot() const { return root_ / "Assets"; }

    // Scans Assets/ and the mounted packages (Packages/<name>/...), creating .meta files for new assets.
    // Returns true if anything changed.
    bool Refresh();
    // Package folders visible as Packages/<name>/ (set by the package manager; read from the project otherwise).
    void SetPackageMounts(std::vector<std::pair<std::string, fs::path>> mounts);
    const std::vector<std::pair<std::string, fs::path>>& PackageMounts() const { return mounts_; }
    // Package that owns a project-relative path ("Packages/<name>/..."), empty for Assets/.
    std::string PackageOf(std::string_view projectRelativePath) const;

    const AssetRecord* FindByGuid(const Guid& g) const;
    const AssetRecord* FindByPath(std::string_view projectRelativePath) const;
    const std::vector<AssetRecord>& All() const { return records_; }
    uint64_t Version() const { return version_; }
    // Bumped whenever a cached mesh, texture or material may be replaced (caches dropped, a material saved, texture
    // import settings changed): holders of resolved assets look them up again.
    uint64_t CacheGeneration() const { return cacheGeneration_; }

    // Reference strings: "builtin:<Name>" or a 32-digit GUID.
    std::string RefFromPath(std::string_view projectRelativePath) const;
    std::string PathFromRef(std::string_view ref) const;  // empty for builtin/unknown
    fs::path AbsolutePath(std::string_view projectRelativePath) const;

    std::shared_ptr<Mesh> LoadMesh(const std::string& ref);
    std::shared_ptr<Texture> LoadTexture(const std::string& ref);
    // Loads the textures in `refs` that are not cached yet, decoding them on worker threads (scene loading).
    void PrefetchTextures(const std::vector<std::string>& refs) { ImportTextures(refs, true); }
    // Brings the import cache of `refs` up to date on worker threads; keepLoaded also keeps them in memory.
    // Returns how many textures had to be decoded.
    int ImportTextures(const std::vector<std::string>& refs, bool keepLoaded);
    std::shared_ptr<Material> LoadMaterial(const std::string& ref);
    // Parsed .shader / .compute assets (reloaded when the file changes; errors are kept in the result).
    std::shared_ptr<struct ShaderAsset> LoadShader(const std::string& ref);
    std::shared_ptr<struct ComputeShaderAsset> LoadComputeShader(const std::string& ref);
    uint64_t AssetFileStamp(const std::string& ref);   // last write time of an asset file (0 if unknown)
    // Changes when a shader or anything it is generated from (sub graphs of a shader graph) changes. Files are checked
    // once per stamp epoch (NewStampEpoch: every rendered view, every Refresh), not on every call.
    uint64_t ShaderStamp(const std::string& ref);
    // Same caching for any asset file (compute shaders and other assets polled while running).
    uint64_t CachedFileStamp(const std::string& ref);
    void NewStampEpoch() { ++stampEpoch_; }
    // In-memory shaders and materials (editor previews): looked up before files; `ref` is a 32-character id.
    void RegisterTransientShader(const std::string& ref, std::shared_ptr<struct ShaderAsset> shader, uint64_t version);
    void RegisterTransientMaterial(const std::string& ref, std::shared_ptr<Material> material);
    std::shared_ptr<AnimationClip> LoadAnimationClip(const std::string& ref);
    // 3D model (glTF/GLB) by asset GUID; its sub-assets are reachable through "<guid>#..." references.
    std::shared_ptr<ModelData> LoadModel(const std::string& guid);
    std::shared_ptr<AnimatorController> LoadAnimatorController(const std::string& ref);
    // Parsed prefab file (reloaded when the file changes on disk); null when missing or invalid.
    // The prefab as instances see it: nested prefabs and the base of a variant are resolved (flattened).
    std::shared_ptr<const Json> LoadPrefabDoc(const std::string& ref);
    // The file as stored: objects of nested prefabs / of the variant base carry "prefab" links and overrides.
    std::shared_ptr<const Json> LoadPrefabRawDoc(const std::string& ref);
    // Prefab assets this prefab links to directly (nested prefabs and the variant base).
    std::vector<std::string> PrefabDependencies(const std::string& ref);
    uint64_t PrefabStamp(const std::string& ref);          // changes when the file or any prefab it depends on changes
    uint64_t PrefabFileStamp(const std::string& ref);      // last write time of the prefab file
    void InvalidatePrefab(const std::string& ref);
    void InvalidateCaches();

    // Audio import settings (load type, force to mono) from the clip's .meta.
    AudioImportSettings GetAudioImportSettings(std::string_view projectRelativePath) const;
    bool SetAudioImportSettings(std::string_view projectRelativePath, const AudioImportSettings& settings);
    // Mixer asset (.mixer); a default one (only Master) for empty/unknown references.
    AudioMixerAsset LoadMixer(const std::string& ref) const;
    bool SaveMixer(const std::string& ref, const AudioMixerAsset& mixer);
    std::string CreateMixerAsset(const std::string& folder, const std::string& name);

    // Model import settings (.meta "importer"); setting them reimports the model and its sub-assets.
    ModelImportSettings GetModelImportSettings(std::string_view projectRelativePath) const;
    bool SetModelImportSettings(std::string_view projectRelativePath, const ModelImportSettings& settings);
    int ExtractModelMaterials(std::string_view projectRelativePath);   // returns the number of .mat files written
    void InvalidateAsset(const std::string& guid);
    // Loaded assets with their CPU and GPU footprint (memory profiler).
    void MemoryItems(std::vector<MemoryItem>& out) const;

    // References (FR-AST-10): GUIDs mentioned by an asset (its content and import settings), its dependencies
    // (asset paths, optionally transitive) and the assets that reference it.
    std::vector<std::string> ReferencedGuids(std::string_view projectRelativePath);
    std::vector<std::string> GetDependencies(std::string_view projectRelativePath, bool recursive);
    std::vector<std::string> FindReferences(std::string_view projectRelativePath);
    std::string DuplicateAsset(std::string_view projectRelativePath);   // returns the new path ("" on failure)

    // Custom importers (FR-AST-08): extension (".ext", lowercase) -> importer version.
    void SetImportHooks(ImportHooks hooks);
    void SetCustomImporters(const std::map<std::string, int>& extToVersion);
    const std::map<std::string, int>& CustomImporters() const { return customImporters_; }
    fs::path ImportedDir(const std::string& guid) const { return root_ / "Library" / "Imported" / guid; }
    bool MakeTextureJob(const std::string& ref, void* outJob) const;   // fills a TextureJob (Assets.cpp)
    Json ImportManifest(const std::string& guid) const;
    bool ReimportCustom(std::string_view projectRelativePath);

    // Packages (FR-AST-12): assets with their .meta (GUIDs kept) in one file.
    bool ExportPackage(const std::vector<std::string>& paths, const fs::path& file, std::string& error);
    bool ReadPackage(const fs::path& file, std::vector<PackageItem>& items, std::string& error);
    int ImportPackage(const std::vector<PackageItem>& items);   // returns the number of assets written

    // Texture import settings (defaults when the .meta has none). Setting them rewrites the .meta and reimports.
    TextureImportSettings GetTextureImportSettings(std::string_view projectRelativePath) const;
    bool SetTextureImportSettings(std::string_view projectRelativePath, const TextureImportSettings& settings);

    // Authoring helpers (used by the editor).
    std::string CreateMaterialAsset(const std::string& folder, const std::string& name);
    std::string CreateScriptAsset(const std::string& folder, const std::string& className);
    std::string UniquePath(const std::string& folder, const std::string& baseName, const std::string& ext) const;
    bool SaveMaterial(const std::string& ref, const Material& m);
    std::string CreateAnimationAsset(const std::string& folder, const std::string& name);
    std::string CreateControllerAsset(const std::string& folder, const std::string& name);
    bool SaveAnimationClip(const std::string& ref, const AnimationClip& clip);
    bool SaveAnimatorController(const std::string& ref, const AnimatorController& controller);

    // Builtin asset names for pickers.
    static std::vector<std::string> BuiltinMeshes();
    static std::vector<std::string> BuiltinMaterials();
    static std::vector<std::string> BuiltinTextures();
    static AssetType TypeFromExtension(const std::string& ext);

    // Builtin primitives.
    static std::shared_ptr<Mesh> CreateBuiltinMesh(const std::string& name);

private:
    // Records for everything below `dir`, whose project path is `rel` ("Assets/", "Packages/<name>/", ...).
    void ScanDirectory(const fs::path& dir, std::vector<AssetRecord>& out, const std::string& rel);
    std::vector<std::pair<fs::path, std::string>> pendingMetas_;   // .meta files the scan creates (path, text)
    // GUIDs read from .meta files, by meta path; re-read only when the file's write time changes.
    struct MetaGuid { fs::file_time_type time; Guid guid; };
    std::unordered_map<std::wstring, MetaGuid> metaGuids_;
    std::vector<std::pair<std::string, fs::path>> mounts_;
    bool NeedsCustomImport(const AssetRecord& rec) const;
    bool ImportCustom(const AssetRecord& rec, std::string& error);
    std::vector<std::string> UpdateCustomImports();
    Json ImportedObject(const std::string& guid, const std::string& id) const;
    std::shared_ptr<Mesh> LoadImportedMesh(const std::string& guid, const std::string& id);
    std::shared_ptr<Texture> LoadImportedTexture(const std::string& guid, const std::string& id);
    std::shared_ptr<Material> LoadImportedMaterial(const std::string& guid, const std::string& id);
    bool IsModelGuid(const std::string& guid) const;
    std::map<std::string, int> customImporters_;
    ImportHooks hooks_;
    bool forceRescan_ = false;

    fs::path root_;
    std::vector<AssetRecord> records_;
    std::unordered_map<Guid, size_t, GuidHash> byGuid_;
    std::unordered_map<std::string, size_t> byPath_;
    uint64_t version_ = 0;
    uint64_t cacheGeneration_ = 0;

    std::unordered_map<std::string, std::shared_ptr<Mesh>> meshCache_;
    std::unordered_map<std::string, std::shared_ptr<Texture>> textureCache_;
    std::unordered_map<std::string, std::shared_ptr<Material>> materialCache_;
    std::unordered_map<std::string, std::shared_ptr<AnimationClip>> clipCache_;
    std::unordered_map<std::string, std::shared_ptr<ModelData>> modelCache_;
    std::unordered_map<std::string, std::shared_ptr<AnimatorController>> controllerCache_;
    struct PrefabEntry {
        std::shared_ptr<const Json> doc;
        uint64_t stamp = 0;
        std::vector<std::string> deps;
    };
    std::unordered_map<std::string, PrefabEntry> prefabCache_, resolvedPrefabCache_;
    std::unordered_map<std::string, std::pair<uint64_t, std::shared_ptr<struct ShaderAsset>>> shaderCache_;
    std::unordered_map<std::string, std::pair<uint64_t, std::shared_ptr<struct ComputeShaderAsset>>> computeCache_;
    uint64_t ComputeShaderStamp(const std::string& ref);
    struct StampEntry { uint64_t epoch = ~0ull, stamp = 0; };
    uint64_t stampEpoch_ = 0;
    std::unordered_map<std::string, StampEntry> shaderStamps_, fileStamps_;
    std::unordered_map<std::string, std::pair<uint64_t, std::vector<std::string>>> graphDeps_;   // file stamp -> sub graph refs
    std::unordered_map<std::string, std::pair<uint64_t, std::shared_ptr<struct ShaderAsset>>> transientShaders_;
    std::unordered_map<std::string, std::shared_ptr<Material>> transientMaterials_;
    uint64_t PrefabStampRec(const std::string& ref, std::vector<std::string>& visiting);
    std::unordered_map<std::string, std::pair<long long, std::vector<std::string>>> refCache_;   // path -> (stamp, guids)
};

}  // namespace prism
