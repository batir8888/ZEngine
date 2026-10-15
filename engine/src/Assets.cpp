#include "prism/Assets.h"
#include "prism/Prefab.h"
#include "prism/Packages.h"
#include "prism/Shader.h"
#include "prism/ShaderGraph.h"
#include <set>

#include "prism/Audio.h"
#include "prism/ScriptTemplates.h"

#include "prism/Animation.h"
#include "prism/Model.h"

#define STB_IMAGE_IMPLEMENTATION
#define STBI_NO_STDIO
#define STBI_ONLY_PNG
#define STBI_ONLY_JPEG
#define STBI_ONLY_BMP
#define STBI_ONLY_TGA
#include <stb/stb_image.h>
#define STB_DXT_IMPLEMENTATION
#include <stb/stb_dxt.h>

#include "prism/Jobs.h"

#include <fstream>
#include <unordered_set>
#include <map>
#include <sstream>

namespace prism {

namespace {   // import cache helpers (defined with the texture import below)
uint64_t SourceStamp(const fs::path& p);
std::shared_ptr<Mesh> ReadMeshCache(const fs::path& file, uint64_t stamp, const std::string& name);
void WriteMeshCache(const fs::path& file, uint64_t stamp, const Mesh& m);
}  // namespace

// ------------------------------- Mesh --------------------------------------
void Mesh::RecalculateBounds() {
    bounds = AABB{};
    for (auto& v : vertices) bounds.Encapsulate(v.position);
}

void Mesh::RecalculateNormals() {
    for (auto& v : vertices) v.normal = {0, 0, 0};
    for (size_t i = 0; i + 2 < indices.size(); i += 3) {
        Vertex &a = vertices[indices[i]], &b = vertices[indices[i + 1]], &c = vertices[indices[i + 2]];
        Vec3 n = Cross(b.position - a.position, c.position - a.position);
        a.normal += n; b.normal += n; c.normal += n;
    }
    for (auto& v : vertices) v.normal = Normalize(v.normal);
}

// ------------------------------ Material -----------------------------------
Json Material::ToJson() const {
    Json j = Json::object();
    j["format"] = "prism.material";
    j["version"] = 1;
    j["shader"] = shader;
    j["color"] = Json::array({color.r, color.g, color.b, color.a});
    j["albedoMap"] = albedoMap;
    j["normalMap"] = normalMap;
    j["normalScale"] = normalScale;
    j["emission"] = Json::array({emission.r, emission.g, emission.b, emission.a});
    j["specular"] = specular;
    j["shininess"] = shininess;
    j["metallic"] = metallic;
    j["roughness"] = roughness;
    j["metallicRoughnessMap"] = metallicRoughnessMap;
    j["occlusionMap"] = occlusionMap;
    j["occlusionStrength"] = occlusionStrength;
    j["tiling"] = Json::array({tiling.x, tiling.y});
    j["doubleSided"] = doubleSided;
    static const char* kBlend[] = {"Opaque", "Cutout", "Transparent"};
    j["blendMode"] = kBlend[std::clamp(blendMode, 0, 2)];
    j["cutoff"] = cutoff;
    if (!shaderProperties.empty()) j["properties"] = shaderProperties;
    if (!keywords.empty()) j["keywords"] = keywords;
    return j;
}

std::shared_ptr<Material> Material::FromJson(const Json& j, const std::string& name) {
    auto m = std::make_shared<Material>();
    m->name = name;
    if (!j.is_object()) return m;
    m->shader = j.value("shader", std::string("Standard"));
    auto col = [](const Json& a, Color d) {
        if (a.is_array() && a.size() >= 3) return Color{a[0].get<float>(), a[1].get<float>(), a[2].get<float>(), a.size() > 3 ? a[3].get<float>() : 1.0f};
        return d;
    };
    if (j.contains("color")) m->color = col(j["color"], m->color);
    if (j.contains("emission")) m->emission = col(j["emission"], m->emission);
    m->albedoMap = j.value("albedoMap", std::string());
    m->normalMap = j.value("normalMap", std::string());
    m->normalScale = j.value("normalScale", 1.0f);
    m->specular = j.value("specular", m->specular);
    m->shininess = j.value("shininess", m->shininess);
    m->metallic = std::clamp(j.value("metallic", 0.0f), 0.0f, 1.0f);
    // Materials saved before physically based shading only have a Blinn-Phong exponent: alpha = sqrt(2 / (n + 2)),
    // perceptual roughness = sqrt(alpha).
    if (j.contains("roughness")) m->roughness = std::clamp(j.value("roughness", 0.5f), 0.0f, 1.0f);
    else m->roughness = std::clamp(std::sqrt(std::sqrt(2.0f / (std::max(m->shininess, 0.0f) + 2.0f))), 0.0f, 1.0f);
    m->metallicRoughnessMap = j.value("metallicRoughnessMap", std::string());
    m->occlusionMap = j.value("occlusionMap", std::string());
    m->occlusionStrength = std::clamp(j.value("occlusionStrength", 1.0f), 0.0f, 1.0f);
    if (j.contains("tiling") && j["tiling"].is_array() && j["tiling"].size() >= 2)
        m->tiling = {j["tiling"][0].get<float>(), j["tiling"][1].get<float>()};
    m->doubleSided = j.value("doubleSided", false);
    std::string blend = j.value("blendMode", std::string("Opaque"));
    m->blendMode = blend == "Cutout" ? 1 : blend == "Transparent" ? 2 : 0;
    m->cutoff = j.value("cutoff", 0.5f);
    if (j.contains("properties") && j["properties"].is_object()) m->shaderProperties = j["properties"];
    if (j.contains("keywords") && j["keywords"].is_array())
        for (auto& k : j["keywords"]) if (k.is_string()) m->keywords.push_back(k.get<std::string>());
    return m;
}

// ----------------------------- Asset types ---------------------------------
const char* AssetTypeName(AssetType t) {
    switch (t) {
        case AssetType::Folder: return "Folder";
        case AssetType::Scene: return "Scene";
        case AssetType::Prefab: return "Prefab";
        case AssetType::Mesh: return "Mesh";
        case AssetType::Texture: return "Texture";
        case AssetType::Material: return "Material";
        case AssetType::Script: return "Script";
        case AssetType::Shader: return "Shader";
        case AssetType::ComputeShader: return "Compute Shader";
        case AssetType::Timeline: return "Timeline";
        case AssetType::Tile: return "Tile";
        case AssetType::TilePalette: return "Tile Palette";
        case AssetType::VisualTreeAsset: return "UXML Document";
        case AssetType::StyleSheet: return "Style Sheet";
        case AssetType::Audio: return "Audio";
        case AssetType::Text: return "Text";
        case AssetType::Animation: return "Animation";
        case AssetType::Controller: return "Animator Controller";
        case AssetType::Font: return "Font";
        case AssetType::Model: return "Model";
        case AssetType::AssemblyDefinition: return "Assembly Definition";
        case AssetType::AudioMixer: return "Audio Mixer";
        case AssetType::InputActions: return "Input Actions";
        case AssetType::Custom: return "Custom";
        default: return "Unknown";
    }
}

AssetType AssetDatabase::TypeFromExtension(const std::string& extIn) {
    std::string e = extIn;
    std::transform(e.begin(), e.end(), e.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    if (e == ".scene") return AssetType::Scene;
    if (e == ".prefab") return AssetType::Prefab;
    if (e == ".obj") return AssetType::Mesh;
    if (e == ".png" || e == ".jpg" || e == ".jpeg" || e == ".bmp" || e == ".tga") return AssetType::Texture;
    if (e == ".mat") return AssetType::Material;
    if (e == ".anim") return AssetType::Animation;
    if (e == ".controller") return AssetType::Controller;
    if (e == ".ttf" || e == ".otf") return AssetType::Font;
    if (e == ".gltf" || e == ".glb") return AssetType::Model;
    if (e == ".cs") return AssetType::Script;
    if (e == ".hlsl" || e == ".shader") return AssetType::Shader;
    if (e == ".compute") return AssetType::ComputeShader;
    if (e == ".timeline") return AssetType::Timeline;
    if (e == ".tile") return AssetType::Tile;
    if (e == ".palette") return AssetType::TilePalette;
    if (e == ".uxml") return AssetType::VisualTreeAsset;
    if (e == ".uss") return AssetType::StyleSheet;
    if (e == ".shadergraph" || e == ".shadersubgraph") return AssetType::Shader;
    if (e == ".wav" || e == ".ogg" || e == ".mp3") return AssetType::Audio;
    if (e == ".txt" || e == ".json" || e == ".md") return AssetType::Text;
    if (e == ".asmdef" || e == ".asmref") return AssetType::AssemblyDefinition;
    if (e == ".mixer") return AssetType::AudioMixer;
    if (e == ".inputactions") return AssetType::InputActions;
    return AssetType::Unknown;
}

// --------------------------- AssetDatabase ---------------------------------
AssetDatabase& AssetDatabase::Get() {
    static AssetDatabase db;
    return db;
}

void AssetDatabase::SetProjectRoot(const fs::path& root) {
    root_ = root;
    mounts_ = root.empty() ? std::vector<std::pair<std::string, fs::path>>{} : PackageManager::ReadMounts(root);
    records_.clear();
    byGuid_.clear();
    byPath_.clear();
    InvalidateCaches();
    ++version_;
}

void AssetDatabase::InvalidateCaches() {
    ++cacheGeneration_;
    meshCache_.clear();
    textureCache_.clear();
    materialCache_.clear();
    clipCache_.clear();
    controllerCache_.clear();
    modelCache_.clear();
    prefabCache_.clear();
}

namespace {
std::string ToGeneric(const fs::path& p) { return Narrow(p.generic_wstring()); }
}  // namespace

void AssetDatabase::SetPackageMounts(std::vector<std::pair<std::string, fs::path>> mounts) {
    mounts_ = std::move(mounts);
    forceRescan_ = true;
}

std::string AssetDatabase::PackageOf(std::string_view p) const {
    if (p.rfind("Packages/", 0) != 0) return {};
    std::string_view rest = p.substr(9);
    return std::string(rest.substr(0, rest.find('/')));
}

fs::path AssetDatabase::AbsolutePath(std::string_view rel) const {
    // Packages/<name>/... lives wherever the package was resolved to.
    if (rel.rfind("Packages/", 0) == 0) {
        std::string_view rest = rel.substr(9);
        size_t slash = rest.find('/');
        std::string_view name = rest.substr(0, slash);
        for (auto& [n, dir] : mounts_)
            if (n == name) {
                if (slash == std::string_view::npos) return dir;
                std::string_view inner = rest.substr(slash + 1);
                return dir / fs::path(std::u8string(inner.begin(), inner.end()));
            }
    }
    return root_ / fs::path(std::u8string(rel.begin(), rel.end()));
}

void AssetDatabase::ScanDirectory(const fs::path& dir, std::vector<AssetRecord>& out, const std::string& rel) {
    std::error_code ec;
    std::vector<fs::directory_entry> entries;
    for (auto& e : fs::directory_iterator(dir, ec)) entries.push_back(e);
    std::sort(entries.begin(), entries.end(), [](auto& a, auto& b) { return a.path().filename() < b.path().filename(); });
    // Write times of the .meta files come with the directory listing (no extra file system calls).
    std::unordered_map<std::wstring, fs::file_time_type> metaTimes;
    for (auto& e : entries)
        if (e.path().extension() == ".meta") metaTimes[e.path().filename().wstring()] = e.last_write_time(ec);
    for (auto& e : entries) {
        fs::path p = e.path();
        std::string fname = Narrow(p.filename().wstring());
        if (fname.empty() || fname[0] == '.' || fname.back() == '~') continue;
        if (p.extension() == ".meta" || p.extension() == ".tmp") continue;
        bool isDir = e.is_directory(ec);

        AssetRecord rec;
        rec.isFolder = isDir;
        rec.path = rel + fname;
        rec.type = isDir ? AssetType::Folder : TypeFromExtension(Narrow(p.extension().wstring()));
        if (rec.type == AssetType::Unknown && !customImporters_.empty()) {
            std::string ext = Narrow(p.extension().wstring());
            std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char c) { return (char)std::tolower(c); });
            if (customImporters_.count(ext)) rec.type = AssetType::Custom;
        }

        fs::path meta = p;
        meta += ".meta";
        bool haveGuid = false;
        auto mt = metaTimes.find(p.filename().wstring() + L".meta");
        auto cached = mt != metaTimes.end() ? metaGuids_.find(meta.wstring()) : metaGuids_.end();
        if (cached != metaGuids_.end() && cached->second.time == mt->second) {
            rec.guid = cached->second.guid;
            haveGuid = true;
        } else {
            std::string text;
            if (ReadTextFile(meta, text)) {
                Json j = Json::parse(text, nullptr, false);
                if (j.is_object() && j.contains("guid") && j["guid"].is_string()) {
                    rec.guid = Guid::Parse(j["guid"].get<std::string>());
                    haveGuid = !rec.guid.IsNull();
                }
            }
            if (haveGuid && mt != metaTimes.end()) metaGuids_[meta.wstring()] = {mt->second, rec.guid};
        }
        if (!haveGuid) {
            rec.guid = Guid::Generate();
            Json j = Json::object();
            j["fileFormatVersion"] = 1;
            j["guid"] = rec.guid.ToString();
            if (isDir) j["folderAsset"] = true;
            pendingMetas_.push_back({meta, j.dump(2) + "\n"});   // written in parallel after the scan
        }
        out.push_back(rec);
        if (isDir) ScanDirectory(p, out, rec.path + "/");
    }
}

bool AssetDatabase::Refresh() {
    NewStampEpoch();
    if (root_.empty()) return false;
    std::vector<AssetRecord> fresh;
    std::error_code ec;
    fs::create_directories(AssetsRoot(), ec);
    {
        AssetRecord rec;
        rec.isFolder = true;
        rec.path = "Assets";
        rec.type = AssetType::Folder;
        fs::path meta = AssetsRoot();
        meta += ".meta";
        std::string text;
        if (ReadTextFile(meta, text)) {
            Json j = Json::parse(text, nullptr, false);
            if (j.is_object() && j.contains("guid")) rec.guid = Guid::Parse(j["guid"].get<std::string>());
        }
        if (rec.guid.IsNull()) {
            rec.guid = Guid::Generate();
            Json j = Json::object();
            j["fileFormatVersion"] = 1;
            j["guid"] = rec.guid.ToString();
            j["folderAsset"] = true;
            WriteTextFile(meta, j.dump(2) + "\n");
        }
        fresh.push_back(rec);
    }
    ScanDirectory(AssetsRoot(), fresh, "Assets/");
    // Packages: a "Packages" root and one folder per package (fixed GUIDs derived from the names; package folders
    // have no .meta of their own).
    if (!mounts_.empty()) {
        auto folderGuid = [](const std::string& key) {
            uint64_t a = 1469598103934665603ull, b = 0x9E3779B97F4A7C15ull;
            for (unsigned char c : key) { a = (a ^ c) * 1099511628211ull; b = (b ^ c) * 0x100000001B3ull + 7; }
            char buf[40];
            std::snprintf(buf, sizeof(buf), "%016llx%016llx", (unsigned long long)a, (unsigned long long)b);
            return Guid::Parse(buf);
        };
        AssetRecord pr;
        pr.isFolder = true;
        pr.path = "Packages";
        pr.type = AssetType::Folder;
        pr.guid = folderGuid("Packages");
        fresh.push_back(pr);
        for (auto& [name, dir] : mounts_) {
            AssetRecord r;
            r.isFolder = true;
            r.path = "Packages/" + name;
            r.type = AssetType::Folder;
            r.guid = folderGuid("Packages/" + name);
            fresh.push_back(r);
            ScanDirectory(dir, fresh, r.path + "/");
        }
    }
    // New .meta files (a first import writes thousands): on the worker threads.
    if (!pendingMetas_.empty()) {
        // A new .meta is written in place (no temporary file and rename: nothing reads it before the scan ends, and a
        // partly written one is regenerated with a fresh GUID only if it holds none).
        JobSystem::Get().ParallelFor(pendingMetas_.size(), [this](size_t i) {
            std::ofstream f(pendingMetas_[i].first, std::ios::binary | std::ios::trunc);
            if (f) f.write(pendingMetas_[i].second.data(), (std::streamsize)pendingMetas_[i].second.size());
        });
        pendingMetas_.clear();
    }

    // Detect changes (paths/guids/types).
    bool changed = forceRescan_ || fresh.size() != records_.size();
    forceRescan_ = false;
    if (!changed) {
        for (size_t i = 0; i < fresh.size(); ++i)
            if (fresh[i].path != records_[i].path || !(fresh[i].guid == records_[i].guid) || fresh[i].type != records_[i].type) { changed = true; break; }
    }
    if (!changed) {
        std::vector<std::string> reimported = UpdateCustomImports();
        if (!reimported.empty() && hooks_.changed)
            for (auto& p : hooks_.changed(reimported, {}, {}, {})) if (const AssetRecord* r = FindByPath(p)) InvalidateAsset(r->guid.ToString());
        return !reimported.empty();
    }

    // Lists for the asset postprocessors: new, deleted and moved (same GUID, other path) assets.
    std::vector<std::string> imported, deleted, moved, movedFrom;
    bool initial = records_.empty();
    {
        std::unordered_map<Guid, std::string, GuidHash> before;
        for (auto& r : records_) if (!r.isFolder) before[r.guid] = r.path;
        std::unordered_set<Guid, GuidHash> now;
        for (auto& r : fresh) {
            if (r.isFolder) continue;
            now.insert(r.guid);
            auto it = before.find(r.guid);
            if (it == before.end()) imported.push_back(r.path);
            else if (it->second != r.path) { moved.push_back(r.path); movedFrom.push_back(it->second); }
        }
        for (auto& [g, p] : before) if (!now.count(g)) deleted.push_back(p);
    }

    records_ = std::move(fresh);
    byGuid_.clear();
    byPath_.clear();
    for (size_t i = 0; i < records_.size(); ++i) {
        if (byGuid_.contains(records_[i].guid)) Log::Error("Duplicate asset GUID: {} and {}", records_[byGuid_[records_[i].guid]].path, records_[i].path);
        byGuid_[records_[i].guid] = i;
        byPath_[records_[i].path] = i;
    }
    InvalidateCaches();
    ++version_;
    for (auto& p : UpdateCustomImports())
        if (std::find(imported.begin(), imported.end(), p) == imported.end()) imported.push_back(p);
    if (!initial && hooks_.changed && (!imported.empty() || !deleted.empty() || !moved.empty()))
        for (auto& p : hooks_.changed(imported, deleted, moved, movedFrom))
            if (const AssetRecord* r = FindByPath(p)) InvalidateAsset(r->guid.ToString());
    return true;
}

const AssetRecord* AssetDatabase::FindByGuid(const Guid& g) const {
    auto it = byGuid_.find(g);
    return it == byGuid_.end() ? nullptr : &records_[it->second];
}
const AssetRecord* AssetDatabase::FindByPath(std::string_view p) const {
    auto it = byPath_.find(std::string(p));
    return it == byPath_.end() ? nullptr : &records_[it->second];
}

std::string AssetDatabase::RefFromPath(std::string_view p) const {
    const AssetRecord* r = FindByPath(p);
    return r ? r->guid.ToString() : std::string();
}

std::string AssetDatabase::PathFromRef(std::string_view ref) const {
    if (ref.empty() || ref.starts_with("builtin:")) return {};
    const AssetRecord* r = FindByGuid(Guid::Parse(ref));
    return r ? r->path : std::string();
}

// ------------------------------ Loaders ------------------------------------
namespace {
struct ObjKey {
    int v, t, n;
    bool operator<(const ObjKey& o) const { return std::tie(v, t, n) < std::tie(o.v, o.t, o.n); }
};

std::shared_ptr<Mesh> ParseObj(const std::string& text, const std::string& name) {
    std::vector<Vec3> pos, nrm;
    std::vector<Vec2> uvs;
    auto mesh = std::make_shared<Mesh>();
    mesh->name = name;
    std::map<ObjKey, uint32_t> cache;
    bool hasNormals = false;
    std::istringstream in(text);
    std::string line;
    auto resolve = [](int idx, size_t n) { return idx > 0 ? idx - 1 : (int)n + idx; };
    while (std::getline(in, line)) {
        std::istringstream ls(line);
        std::string tag;
        ls >> tag;
        if (tag == "v") { Vec3 p; ls >> p.x >> p.y >> p.z; pos.push_back({-p.x, p.y, p.z}); }          // RH -> LH
        else if (tag == "vn") { Vec3 n; ls >> n.x >> n.y >> n.z; nrm.push_back({-n.x, n.y, n.z}); }
        else if (tag == "vt") { Vec2 t; ls >> t.x >> t.y; uvs.push_back({t.x, 1.0f - t.y}); }
        else if (tag == "f") {
            std::vector<uint32_t> face;
            std::string tok;
            while (ls >> tok) {
                ObjKey k{0, 0, 0};
                int part = 0;
                std::string cur;
                auto flush = [&](const std::string& s) {
                    if (s.empty()) { ++part; return; }
                    int v = std::atoi(s.c_str());
                    if (part == 0) k.v = v; else if (part == 1) k.t = v; else k.n = v;
                    ++part;
                };
                for (char c : tok) { if (c == '/') { flush(cur); cur.clear(); } else cur += c; }
                flush(cur);
                int vi = resolve(k.v, pos.size());
                int ti = k.t ? resolve(k.t, uvs.size()) : -1;
                int ni = k.n ? resolve(k.n, nrm.size()) : -1;
                if (vi < 0 || vi >= (int)pos.size()) continue;
                ObjKey key{vi, ti, ni};
                auto it = cache.find(key);
                if (it == cache.end()) {
                    Vertex vert;
                    vert.position = pos[vi];
                    if (ti >= 0 && ti < (int)uvs.size()) vert.uv = uvs[ti];
                    if (ni >= 0 && ni < (int)nrm.size()) { vert.normal = nrm[ni]; hasNormals = true; }
                    it = cache.emplace(key, (uint32_t)mesh->vertices.size()).first;
                    mesh->vertices.push_back(vert);
                }
                face.push_back(it->second);
            }
            // Fan triangulation; X was mirrored so reverse the winding.
            for (size_t i = 1; i + 1 < face.size(); ++i) {
                mesh->indices.push_back(face[0]);
                mesh->indices.push_back(face[i + 1]);
                mesh->indices.push_back(face[i]);
            }
        }
    }
    if (mesh->vertices.empty()) return nullptr;
    if (!hasNormals) mesh->RecalculateNormals();
    mesh->RecalculateBounds();
    return mesh;
}
}  // namespace

namespace {
// "<guid>#<sub>" -> (guid, sub); returns false for plain references.
bool SplitSubRef(const std::string& ref, std::string& guid, std::string& sub) {
    size_t h = ref.find('#');
    if (h == std::string::npos) return false;
    guid = ref.substr(0, h);
    sub = ref.substr(h + 1);
    return true;
}
}  // namespace

std::shared_ptr<ModelData> AssetDatabase::LoadModel(const std::string& guid) {
    auto it = modelCache_.find(guid);
    if (it != modelCache_.end()) return it->second;
    std::shared_ptr<ModelData> model;
    std::string path = PathFromRef(guid);
    if (!path.empty()) {
        std::string err;
        model = LoadGltf(AbsolutePath(path), guid, err);
        if (!model) Log::Error("Failed to import model '{}': {}", path, err);
        else ApplyModelImportSettings(*model, GetModelImportSettings(path));
    }
    modelCache_[guid] = model;
    return model;
}

std::shared_ptr<Mesh> AssetDatabase::LoadMesh(const std::string& ref) {
    if (ref.empty()) return nullptr;
    auto it = meshCache_.find(ref);
    if (it != meshCache_.end()) return it->second;
    std::shared_ptr<Mesh> mesh;
    std::string guidPart, subPart;
    if (SplitSubRef(ref, guidPart, subPart)) {
        if (!IsModelGuid(guidPart)) {
            mesh = LoadImportedMesh(guidPart, subPart);
        // "m<mesh>.<primitive>" inside a model.
        } else if (auto model = LoadModel(guidPart); model && subPart.size() > 1 && subPart[0] == 'm') {
            int mi = 0, pi = 0;
            if (std::sscanf(subPart.c_str() + 1, "%d.%d", &mi, &pi) == 2 && mi >= 0 && mi < (int)model->meshes.size() &&
                pi >= 0 && pi < (int)model->meshes[(size_t)mi].primitives.size())
                mesh = model->meshes[(size_t)mi].primitives[(size_t)pi].mesh;
        }
    } else if (ref.starts_with("builtin:")) {
        mesh = CreateBuiltinMesh(ref.substr(8));
    } else {
        std::string path = PathFromRef(ref);
        if (!path.empty()) {
            // OBJ text is parsed once: the mesh is kept in the import cache (Library/Imported/<guid>/mesh.pmesh).
            fs::path file = AbsolutePath(path), cache;
            if (const AssetRecord* rec = FindByPath(path)) cache = ImportedDir(rec->guid.ToString()) / "mesh.pmesh";
            uint64_t stamp = SourceStamp(file);
            if (!cache.empty() && stamp) mesh = ReadMeshCache(cache, stamp, fs::path(path).stem().string());
            if (!mesh) {
                std::string text;
                if (ReadTextFile(file, text)) {
                    mesh = ParseObj(text, fs::path(path).stem().string());
                    if (!mesh) Log::Error("Failed to import mesh '{}'", path);
                    else if (!cache.empty() && stamp) WriteMeshCache(cache, stamp, *mesh);
                }
            }
        }
    }
    meshCache_[ref] = mesh;
    return mesh;
}

namespace {
void HalveImage(std::vector<uint8_t>& px, int& w, int& h);

// ---- texture import: decode, compress, and the import cache (Library/Imported/<guid>/texture.ptex) -----------------
// Thread-safe: these touch no AssetDatabase state (jobs prepared on the main thread run on workers).
struct TextureJob {
    std::string ref, name;
    fs::path file, cache;
    TextureImportSettings settings;
    std::shared_ptr<Texture> tex;
    std::string error;
};

uint64_t SourceStamp(const fs::path& p) {
    std::error_code ec;
    auto t = fs::last_write_time(p, ec);
    uint64_t size = fs::file_size(p, ec);
    return (ec ? 0 : (uint64_t)t.time_since_epoch().count()) ^ (size * 0x9E3779B97F4A7C15ull);
}

uint64_t SettingsHash(const TextureImportSettings& s) {
    std::string text = s.ToJson().dump();
    uint64_t h = 1469598103934665603ull;
    for (unsigned char c : text) h = (h ^ c) * 1099511628211ull;
    return h;
}

// Next mip level (2x2 box filter; colour averaged in linear space for sRGB images, as the GPU does).
void NextMip(const std::vector<uint8_t>& src, int w, int h, bool srgb, std::vector<uint8_t>& dst, int& nw, int& nh) {
    static const std::array<float, 256> toLinear = [] {
        std::array<float, 256> t{};
        for (int i = 0; i < 256; ++i) t[(size_t)i] = std::pow(i / 255.0f, 2.2f);
        return t;
    }();
    nw = std::max(1, w / 2);
    nh = std::max(1, h / 2);
    dst.resize((size_t)nw * nh * 4);
    for (int y = 0; y < nh; ++y)
        for (int x = 0; x < nw; ++x) {
            int x0 = std::min(x * 2, w - 1), x1 = std::min(x * 2 + 1, w - 1), y0 = std::min(y * 2, h - 1), y1 = std::min(y * 2 + 1, h - 1);
            const uint8_t* p[4] = {&src[((size_t)y0 * w + x0) * 4], &src[((size_t)y0 * w + x1) * 4], &src[((size_t)y1 * w + x0) * 4],
                                   &src[((size_t)y1 * w + x1) * 4]};
            uint8_t* o = &dst[((size_t)y * nw + x) * 4];
            for (int c = 0; c < 4; ++c) {
                if (srgb && c < 3) {
                    float v = (toLinear[p[0][c]] + toLinear[p[1][c]] + toLinear[p[2][c]] + toLinear[p[3][c]]) * 0.25f;
                    o[c] = (uint8_t)std::clamp((int)std::lround(std::pow(v, 1.0f / 2.2f) * 255.0f), 0, 255);
                } else {
                    o[c] = (uint8_t)((p[0][c] + p[1][c] + p[2][c] + p[3][c] + 2) / 4);
                }
            }
        }
}

// BC1 (8 bytes per 4x4 block) or BC3 (16 bytes, with alpha) blocks of one level; edges are clamped.
void CompressLevel(const uint8_t* rgba, int w, int h, bool alpha, std::vector<uint8_t>& out) {
    int bx = (w + 3) / 4, by = (h + 3) / 4, bytes = alpha ? 16 : 8;
    out.resize((size_t)bx * by * bytes);
    uint8_t block[64];
    for (int y = 0; y < by; ++y)
        for (int x = 0; x < bx; ++x) {
            for (int j = 0; j < 4; ++j)
                for (int i = 0; i < 4; ++i) {
                    int sx = std::min(x * 4 + i, w - 1), sy = std::min(y * 4 + j, h - 1);
                    std::memcpy(&block[(j * 4 + i) * 4], &rgba[((size_t)sy * w + sx) * 4], 4);
                }
            stb_compress_dxt_block(&out[((size_t)y * bx + x) * bytes], block, alpha ? 1 : 0, STB_DXT_HIGHQUAL);
        }
}

// RGBA8 -> BC1/BC3 mip chain (only for sizes that are multiples of 4, which block formats need).
void CompressTexture(Texture& t) {
    if (t.width % 4 != 0 || t.height % 4 != 0) return;
    bool alpha = false;
    for (size_t i = 3; i < t.rgba.size() && !alpha; i += 4) alpha = t.rgba[i] < 255;
    std::vector<uint8_t> level = std::move(t.rgba), next;
    int w = t.width, h = t.height;
    t.mips.clear();
    for (;;) {
        t.mips.emplace_back();
        CompressLevel(level.data(), w, h, alpha, t.mips.back());
        if (!t.mipmaps || (w == 1 && h == 1)) break;
        int nw, nh;
        NextMip(level, w, h, t.srgb, next, nw, nh);
        level.swap(next);
        w = nw;
        h = nh;
    }
    t.rgba.clear();
    t.format = alpha ? Texture::BC3 : Texture::BC1;
}

bool DecodeTextureFile(TextureJob& job) {
    std::vector<uint8_t> bytes;
    if (!ReadBinaryFile(job.file, bytes)) return false;
    int w, h, c;
    stbi_uc* px = stbi_load_from_memory(bytes.data(), (int)bytes.size(), &w, &h, &c, 4);
    if (!px) {
        job.error = stbi_failure_reason() ? stbi_failure_reason() : "decode failed";
        return false;
    }
    auto tex = std::make_shared<Texture>();
    const TextureImportSettings& s = job.settings;
    tex->name = job.name;
    tex->sourceWidth = w;
    tex->sourceHeight = h;
    tex->rgba.assign(px, px + (size_t)w * h * 4);
    stbi_image_free(px);
    while (w > s.maxSize || h > s.maxSize) HalveImage(tex->rgba, w, h);
    tex->width = w;
    tex->height = h;
    tex->srgb = s.type != TextureImportSettings::NormalMap && s.srgb;
    tex->mipmaps = s.mipmaps;
    tex->wrapMode = s.wrap;
    tex->filterMode = s.filter;
    tex->anisoLevel = s.aniso;
    if (s.compression == 1) CompressTexture(*tex);
    job.tex = std::move(tex);
    return true;
}

constexpr uint32_t kTextureCacheVersion = 1;
struct TextureCacheHeader {
    char magic[4];
    uint32_t version;
    uint64_t stamp, settings;
    int32_t width, height, sourceWidth, sourceHeight, format, srgb, mipmaps, wrap, filter, aniso;
    uint32_t levels;
};

bool ReadTextureCache(TextureJob& job, uint64_t stamp, uint64_t settings) {
    std::vector<uint8_t> data;
    if (job.cache.empty() || !ReadBinaryFile(job.cache, data) || data.size() < sizeof(TextureCacheHeader)) return false;
    TextureCacheHeader hd;
    std::memcpy(&hd, data.data(), sizeof(hd));
    if (std::memcmp(hd.magic, "PTEX", 4) != 0 || hd.version != kTextureCacheVersion || hd.stamp != stamp || hd.settings != settings) return false;
    auto tex = std::make_shared<Texture>();
    tex->name = job.name;
    tex->width = hd.width;
    tex->height = hd.height;
    tex->sourceWidth = hd.sourceWidth;
    tex->sourceHeight = hd.sourceHeight;
    tex->format = hd.format;
    tex->srgb = hd.srgb != 0;
    tex->mipmaps = hd.mipmaps != 0;
    tex->wrapMode = hd.wrap;
    tex->filterMode = hd.filter;
    tex->anisoLevel = hd.aniso;
    size_t off = sizeof(hd);
    for (uint32_t l = 0; l < hd.levels; ++l) {
        uint64_t size;
        if (off + sizeof(size) > data.size()) return false;
        std::memcpy(&size, data.data() + off, sizeof(size));
        off += sizeof(size);
        if (off + size > data.size()) return false;
        std::vector<uint8_t> level(data.begin() + (std::ptrdiff_t)off, data.begin() + (std::ptrdiff_t)(off + size));
        off += size;
        if (tex->format == Texture::RGBA8) tex->rgba = std::move(level);
        else tex->mips.push_back(std::move(level));
    }
    job.tex = std::move(tex);
    return true;
}

void WriteTextureCache(const TextureJob& job, uint64_t stamp, uint64_t settings) {
    if (job.cache.empty() || !job.tex) return;
    const Texture& t = *job.tex;
    TextureCacheHeader hd{};
    std::memcpy(hd.magic, "PTEX", 4);
    hd.version = kTextureCacheVersion;
    hd.stamp = stamp;
    hd.settings = settings;
    hd.width = t.width;
    hd.height = t.height;
    hd.sourceWidth = t.sourceWidth;
    hd.sourceHeight = t.sourceHeight;
    hd.format = t.format;
    hd.srgb = t.srgb;
    hd.mipmaps = t.mipmaps;
    hd.wrap = t.wrapMode;
    hd.filter = t.filterMode;
    hd.aniso = t.anisoLevel;
    std::vector<const std::vector<uint8_t>*> levels;
    if (t.format == Texture::RGBA8) levels.push_back(&t.rgba);
    else for (const auto& m : t.mips) levels.push_back(&m);
    hd.levels = (uint32_t)levels.size();
    std::string out((const char*)&hd, sizeof(hd));
    for (const auto* l : levels) {
        uint64_t size = l->size();
        out.append((const char*)&size, sizeof(size));
        out.append((const char*)l->data(), l->size());
    }
    WriteTextFile(job.cache, out);
}

// Meshes of text formats (OBJ) in the import cache: header, then the vertex and index arrays as they are in memory.
constexpr uint32_t kMeshCacheVersion = 1;
struct MeshCacheHeader {
    char magic[4];
    uint32_t version;
    uint64_t stamp;
    uint64_t vertices, indices;
    float bounds[6];
};

std::shared_ptr<Mesh> ReadMeshCache(const fs::path& file, uint64_t stamp, const std::string& name) {
    std::vector<uint8_t> data;
    if (!ReadBinaryFile(file, data) || data.size() < sizeof(MeshCacheHeader)) return nullptr;
    MeshCacheHeader hd;
    std::memcpy(&hd, data.data(), sizeof(hd));
    if (std::memcmp(hd.magic, "PMSH", 4) != 0 || hd.version != kMeshCacheVersion || hd.stamp != stamp) return nullptr;
    size_t need = sizeof(hd) + hd.vertices * sizeof(Vertex) + hd.indices * sizeof(uint32_t);
    if (data.size() != need) return nullptr;
    auto m = std::make_shared<Mesh>();
    m->name = name;
    m->vertices.resize(hd.vertices);
    m->indices.resize(hd.indices);
    std::memcpy(m->vertices.data(), data.data() + sizeof(hd), hd.vertices * sizeof(Vertex));
    std::memcpy(m->indices.data(), data.data() + sizeof(hd) + hd.vertices * sizeof(Vertex), hd.indices * sizeof(uint32_t));
    m->bounds.min = {hd.bounds[0], hd.bounds[1], hd.bounds[2]};
    m->bounds.max = {hd.bounds[3], hd.bounds[4], hd.bounds[5]};
    return m;
}

void WriteMeshCache(const fs::path& file, uint64_t stamp, const Mesh& m) {
    if (!m.skin.empty()) return;   // skinned meshes come from models, not from this path
    MeshCacheHeader hd{};
    std::memcpy(hd.magic, "PMSH", 4);
    hd.version = kMeshCacheVersion;
    hd.stamp = stamp;
    hd.vertices = m.vertices.size();
    hd.indices = m.indices.size();
    float b[6] = {m.bounds.min.x, m.bounds.min.y, m.bounds.min.z, m.bounds.max.x, m.bounds.max.y, m.bounds.max.z};
    std::memcpy(hd.bounds, b, sizeof(b));
    std::string out((const char*)&hd, sizeof(hd));
    out.append((const char*)m.vertices.data(), m.vertices.size() * sizeof(Vertex));
    out.append((const char*)m.indices.data(), m.indices.size() * sizeof(uint32_t));
    WriteTextFile(file, out);
}

// Cache, else decode (and cache the result).
void RunTextureJob(TextureJob& job) {
    uint64_t stamp = SourceStamp(job.file), settings = SettingsHash(job.settings);
    if (stamp && ReadTextureCache(job, stamp, settings)) return;
    if (DecodeTextureFile(job) && stamp) WriteTextureCache(job, stamp, settings);
}
}  // namespace

bool AssetDatabase::MakeTextureJob(const std::string& ref, void* outJob) const {
    TextureJob& job = *static_cast<TextureJob*>(outJob);
    std::string path = PathFromRef(ref);
    if (path.empty()) return false;
    job.ref = ref;
    job.name = fs::path(path).stem().string();
    job.file = AbsolutePath(path);
    job.settings = GetTextureImportSettings(path);
    if (const AssetRecord* rec = FindByPath(path)) job.cache = ImportedDir(rec->guid.ToString()) / "texture.ptex";
    return true;
}

int AssetDatabase::ImportTextures(const std::vector<std::string>& refs, bool keepLoaded) {
    std::vector<TextureJob> jobs;
    std::unordered_set<std::string> seen;
    for (const std::string& ref : refs) {
        if (ref.empty() || ref.starts_with("builtin:") || textureCache_.contains(ref) || !seen.insert(ref).second) continue;
        std::string g, sub;
        if (SplitSubRef(ref, g, sub)) continue;   // sub-assets load through their model / importer
        TextureJob job;
        if (MakeTextureJob(ref, &job)) jobs.push_back(std::move(job));
    }
    if (jobs.empty()) return 0;
    std::atomic<int> decoded{0};
    JobSystem::Get().ParallelFor(jobs.size(), [&](size_t i) {
        uint64_t stamp = SourceStamp(jobs[i].file), settings = SettingsHash(jobs[i].settings);
        if (stamp && ReadTextureCache(jobs[i], stamp, settings)) return;
        ++decoded;
        if (DecodeTextureFile(jobs[i]) && stamp) WriteTextureCache(jobs[i], stamp, settings);
        if (!keepLoaded) jobs[i].tex.reset();   // cooking: only the cache file is wanted
    });
    for (TextureJob& job : jobs) {
        if (!job.tex && !job.error.empty()) Log::Error("Failed to decode texture '{}': {}", job.file.filename().string(), job.error);
        if (keepLoaded) textureCache_[job.ref] = job.tex;
    }
    return decoded;
}

std::shared_ptr<Texture> AssetDatabase::LoadTexture(const std::string& ref) {
    if (ref.empty()) return nullptr;
    auto it = textureCache_.find(ref);
    if (it != textureCache_.end()) return it->second;
    std::string subGuid, subName;
    if (SplitSubRef(ref, subGuid, subName)) {
        std::shared_ptr<Texture> found;
        if (!IsModelGuid(subGuid)) {
            found = LoadImportedTexture(subGuid, subName);
        } else if (auto model = LoadModel(subGuid); model && subName.rfind("tex", 0) == 0) {
            int i = std::atoi(subName.c_str() + 3);
            if (i >= 0 && i < (int)model->textures.size()) found = model->textures[(size_t)i];
        }
        textureCache_[ref] = found;
        return found;
    }
    auto tex = std::make_shared<Texture>();
    bool ok = false;
    if (ref.starts_with("builtin:")) {
        std::string n = ref.substr(8);
        tex->name = n;
        tex->width = tex->height = 64;
        tex->rgba.resize(64 * 64 * 4);
        for (int y = 0; y < 64; ++y)
            for (int x = 0; x < 64; ++x) {
                uint8_t v = 255;
                uint8_t a = 255;
                if (n == "Checker") v = (((x / 8) + (y / 8)) & 1) ? 235 : 90;
                if (n == "Soft") {
                    // Radial falloff for particles and glows.
                    float dx = (x + 0.5f) / 32.0f - 1.0f, dy = (y + 0.5f) / 32.0f - 1.0f;
                    float d = std::sqrt(dx * dx + dy * dy);
                    float t = std::clamp(1.0f - d, 0.0f, 1.0f);
                    a = (uint8_t)std::lround(t * t * (3.0f - 2.0f * t) * 255.0f);
                }
                uint8_t* p = &tex->rgba[(y * 64 + x) * 4];
                p[0] = p[1] = p[2] = v;
                p[3] = a;
            }
        ok = true;
    } else {
        // Import cache (Library/Imported/<guid>/texture.ptex), else decode the file (and fill the cache).
        TextureJob job;
        if (MakeTextureJob(ref, &job)) {
            RunTextureJob(job);
            if (job.tex) { tex = job.tex; ok = true; }
            else if (!job.error.empty()) Log::Error("Failed to decode texture '{}': {}", PathFromRef(ref), job.error);
        }
    }
    if (!ok) tex = nullptr;
    textureCache_[ref] = tex;
    return tex;
}

// ------------------------------ texture import settings ---------------------------
Json TextureImportSettings::ToJson() const {
    static const char* types[] = {"Default", "NormalMap", "Sprite"};
    static const char* wraps[] = {"Repeat", "Clamp", "Mirror"};
    static const char* filters[] = {"Point", "Bilinear", "Trilinear"};
    return Json::object({{"textureType", types[std::clamp(type, 0, 2)]}, {"sRGB", srgb}, {"generateMipMaps", mipmaps},
                         {"wrapMode", wraps[std::clamp(wrap, 0, 2)]}, {"filterMode", filters[std::clamp(filter, 0, 2)]},
                         {"anisoLevel", aniso}, {"maxSize", maxSize}, {"compression", compression == 1 ? "Normal" : "None"}});
}

TextureImportSettings TextureImportSettings::FromJson(const Json& j) {
    TextureImportSettings s;
    if (!j.is_object()) return s;
    auto pick = [&](const char* key, std::initializer_list<const char*> names, int def) {
        std::string v = j.value(key, std::string());
        int i = 0;
        for (const char* n : names) { if (v == n) return i; ++i; }
        return def;
    };
    s.type = pick("textureType", {"Default", "NormalMap", "Sprite"}, s.type);
    s.srgb = j.value("sRGB", s.srgb);
    s.mipmaps = j.value("generateMipMaps", s.mipmaps);
    s.wrap = pick("wrapMode", {"Repeat", "Clamp", "Mirror"}, s.wrap);
    s.filter = pick("filterMode", {"Point", "Bilinear", "Trilinear"}, s.filter);
    s.aniso = std::clamp(j.value("anisoLevel", s.aniso), 1, 16);
    s.maxSize = std::clamp(j.value("maxSize", s.maxSize), 32, 16384);
    s.compression = pick("compression", {"None", "Normal"}, s.compression);
    return s;
}

AudioImportSettings AssetDatabase::GetAudioImportSettings(std::string_view path) const {
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    if (!ReadTextFile(meta, text)) return {};
    Json j = Json::parse(text, nullptr, false);
    return j.is_object() && j.contains("importer") ? AudioImportSettings::FromJson(j["importer"]) : AudioImportSettings{};
}

bool AssetDatabase::SetAudioImportSettings(std::string_view path, const AudioImportSettings& s) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->type != AssetType::Audio) return false;
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    Json j = ReadTextFile(meta, text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    j["fileFormatVersion"] = 1;
    j["guid"] = rec->guid.ToString();
    j["importer"] = s.ToJson();
    ++version_;
    return WriteTextFile(meta, j.dump(2) + "\n");
}

AudioMixerAsset AssetDatabase::LoadMixer(const std::string& ref) const {
    std::string path = PathFromRef(ref);
    std::string text;
    if (path.empty() || !ReadTextFile(AbsolutePath(path), text)) return {};
    return AudioMixerAsset::FromJson(Json::parse(text, nullptr, false));
}

bool AssetDatabase::SaveMixer(const std::string& ref, const AudioMixerAsset& mixer) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return false;
    return WriteTextFile(AbsolutePath(path), mixer.ToJson().dump(2) + "\n");
}

std::string AssetDatabase::CreateMixerAsset(const std::string& folder, const std::string& name) {
    std::string rel = UniquePath(folder, name, ".mixer");
    AudioMixerAsset m;
    m.groups.push_back({"Master", "", 0, {}});
    m.groups.push_back({"Music", "Master", 0, {}});
    m.groups.push_back({"SFX", "Master", 0, {}});
    m.snapshots.push_back({"Snapshot", m.Values()});
    WriteTextFile(AbsolutePath(rel), m.ToJson().dump(2) + "\n");
    Refresh();
    return rel;
}

ModelImportSettings AssetDatabase::GetModelImportSettings(std::string_view path) const {
    if (path.empty()) return {};
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    if (!ReadTextFile(meta, text)) return {};
    Json j = Json::parse(text, nullptr, false);
    return j.is_object() && j.contains("importer") ? ModelImportSettings::FromJson(j["importer"]) : ModelImportSettings{};
}

bool AssetDatabase::SetModelImportSettings(std::string_view path, const ModelImportSettings& s) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->type != AssetType::Model) return false;
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    Json j = ReadTextFile(meta, text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    j["fileFormatVersion"] = 1;
    j["guid"] = rec->guid.ToString();
    j["importer"] = s.ToJson();
    if (!WriteTextFile(meta, j.dump(2) + "\n")) return false;
    InvalidateAsset(rec->guid.ToString());
    return true;
}

// Drops every cached import of an asset and its sub-assets ("<guid>#...").
void AssetDatabase::InvalidateAsset(const std::string& guid) {
    auto drop = [&](auto& cache) {
        for (auto it = cache.begin(); it != cache.end();) {
            if (it->first == guid || it->first.rfind(guid + "#", 0) == 0) it = cache.erase(it);
            else ++it;
        }
    };
    drop(modelCache_);
    drop(meshCache_);
    drop(textureCache_);
    drop(materialCache_);
    drop(clipCache_);
    drop(controllerCache_);
    prefabCache_.erase(guid);
    ++version_;
}

// Writes the embedded materials of a model as .mat files next to it and remaps the model to them.
int AssetDatabase::ExtractModelMaterials(std::string_view path) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->type != AssetType::Model) return 0;
    std::string guid = rec->guid.ToString();
    ModelImportSettings s = GetModelImportSettings(path);
    s.remap.clear();
    s.materials = 0;
    SetModelImportSettings(path, s);   // extract the embedded originals, not current remaps
    auto model = LoadModel(guid);
    if (!model) return 0;
    std::string modelPath(path);
    std::string folder = modelPath.substr(0, modelPath.rfind('/')) + "/" + fs::path(modelPath).stem().string() + " Materials";
    std::error_code ec;
    fs::create_directories(AbsolutePath(folder), ec);
    std::vector<std::pair<std::string, std::string>> written;   // material name -> path
    for (auto& m : model->materials) {
        if (!m) continue;
        std::string name = m->name.empty() ? "Material" : m->name;
        std::string out = UniquePath(folder, name, ".mat");
        if (!WriteTextFile(AbsolutePath(out), m->ToJson().dump(2) + "\n")) continue;
        written.push_back({m->name, out});
    }
    Refresh();
    for (auto& [name, p] : written) s.remap[name] = RefFromPath(p);
    SetModelImportSettings(path, s);
    return (int)written.size();
}

TextureImportSettings AssetDatabase::GetTextureImportSettings(std::string_view path) const {
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    if (!ReadTextFile(meta, text)) return {};
    Json j = Json::parse(text, nullptr, false);
    return j.is_object() && j.contains("importer") ? TextureImportSettings::FromJson(j["importer"]) : TextureImportSettings{};
}

bool AssetDatabase::SetTextureImportSettings(std::string_view path, const TextureImportSettings& s) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->type != AssetType::Texture) return false;
    fs::path meta = AbsolutePath(path);
    meta += ".meta";
    std::string text;
    Json j = ReadTextFile(meta, text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    j["fileFormatVersion"] = 1;
    j["guid"] = rec->guid.ToString();
    j["importer"] = s.ToJson();
    if (!WriteTextFile(meta, j.dump(2) + "\n")) return false;
    textureCache_.erase(rec->guid.ToString());   // next LoadTexture reimports with the new settings
    ++cacheGeneration_;
    ++version_;
    return true;
}

namespace {
// Halves an RGBA8 image (2x2 box filter; odd edges reuse the last row/column).
void HalveImage(std::vector<uint8_t>& px, int& w, int& h) {
    int nw = std::max(1, w / 2), nh = std::max(1, h / 2);
    std::vector<uint8_t> out((size_t)nw * nh * 4);
    for (int y = 0; y < nh; ++y)
        for (int x = 0; x < nw; ++x)
            for (int c = 0; c < 4; ++c) {
                int x0 = std::min(x * 2, w - 1), x1 = std::min(x * 2 + 1, w - 1);
                int y0 = std::min(y * 2, h - 1), y1 = std::min(y * 2 + 1, h - 1);
                int sum = px[((size_t)y0 * w + x0) * 4 + c] + px[((size_t)y0 * w + x1) * 4 + c] +
                          px[((size_t)y1 * w + x0) * 4 + c] + px[((size_t)y1 * w + x1) * 4 + c];
                out[((size_t)y * nw + x) * 4 + c] = (uint8_t)((sum + 2) / 4);
            }
    px.swap(out);
    w = nw;
    h = nh;
}
}  // namespace

std::shared_ptr<Material> AssetDatabase::LoadMaterial(const std::string& ref) {
    if (auto t = transientMaterials_.find(ref); t != transientMaterials_.end()) return t->second;
    if (ref.empty()) return nullptr;
    auto it = materialCache_.find(ref);
    if (it != materialCache_.end()) return it->second;
    std::shared_ptr<Material> mat;
    std::string subGuid, subName;
    if (SplitSubRef(ref, subGuid, subName)) {
        if (!IsModelGuid(subGuid)) {
            mat = LoadImportedMaterial(subGuid, subName);
        } else if (auto model = LoadModel(subGuid); model && subName.rfind("mat", 0) == 0) {
            int i = std::atoi(subName.c_str() + 3);
            if (i >= 0 && i < (int)model->materials.size()) mat = model->materials[(size_t)i];
            // Model import settings: no materials, or embedded materials remapped to external ones.
            ModelImportSettings ms = GetModelImportSettings(PathFromRef(subGuid));
            if (ms.materials == 1) mat = LoadMaterial("builtin:Default");
            else if (mat) {
                auto rm = ms.remap.find(mat->name);
                if (rm != ms.remap.end()) if (auto ext = LoadMaterial(rm->second)) mat = ext;
            }
        }
    } else if (ref.starts_with("builtin:")) {
        mat = std::make_shared<Material>();
        std::string n = ref.substr(8);
        mat->name = n;
        if (n == "Default") mat->color = {0.8f, 0.8f, 0.8f, 1};
        else if (n == "Checker") { mat->color = {1, 1, 1, 1}; mat->albedoMap = "builtin:Checker"; }
        else if (n == "Red") mat->color = {0.85f, 0.15f, 0.12f, 1};
        else if (n == "Green") mat->color = {0.2f, 0.7f, 0.25f, 1};
        else if (n == "Blue") mat->color = {0.15f, 0.3f, 0.85f, 1};
        else if (n == "Yellow") mat->color = {0.95f, 0.8f, 0.15f, 1};
        else if (n == "Unlit") { mat->shader = "Unlit"; mat->color = {1, 1, 1, 1}; }
    } else {
        std::string path = PathFromRef(ref);
        std::string text;
        if (!path.empty() && ReadTextFile(AbsolutePath(path), text)) {
            Json j = Json::parse(text, nullptr, false);
            if (j.is_discarded()) Log::Error("Material '{}' is not valid JSON", path);
            else mat = Material::FromJson(j, fs::path(path).stem().string());
        }
    }
    materialCache_[ref] = mat;
    return mat;
}

std::shared_ptr<AnimationClip> AssetDatabase::LoadAnimationClip(const std::string& ref) {
    if (ref.empty()) return nullptr;
    auto it = clipCache_.find(ref);
    if (it != clipCache_.end()) return it->second;
    std::shared_ptr<AnimationClip> clip;
    std::string subGuid, subName;
    if (SplitSubRef(ref, subGuid, subName)) {
        if (!IsModelGuid(subGuid)) {
            // custom importers produce no clips
        } else if (auto model = LoadModel(subGuid); model && subName.rfind("anim", 0) == 0) {
            int i = std::atoi(subName.c_str() + 4);
            if (i >= 0 && i < (int)model->clips.size()) clip = model->clips[(size_t)i];
        }
        clipCache_[ref] = clip;
        return clip;
    }
    std::string path = PathFromRef(ref);
    std::string text;
    if (!path.empty() && ReadTextFile(AbsolutePath(path), text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_discarded()) Log::Error("Animation '{}' is not valid JSON", path);
        else clip = AnimationClip::FromJson(j, fs::path(path).stem().string());
    }
    clipCache_[ref] = clip;
    return clip;
}

std::shared_ptr<AnimatorController> AssetDatabase::LoadAnimatorController(const std::string& ref) {
    if (ref.empty()) return nullptr;
    auto it = controllerCache_.find(ref);
    if (it != controllerCache_.end()) return it->second;
    std::shared_ptr<AnimatorController> c;
    std::string path = PathFromRef(ref);
    std::string text;
    if (!path.empty() && ReadTextFile(AbsolutePath(path), text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_discarded()) Log::Error("Animator controller '{}' is not valid JSON", path);
        else c = AnimatorController::FromJson(j, fs::path(path).stem().string());
    }
    controllerCache_[ref] = c;
    return c;
}

uint64_t AssetDatabase::AssetFileStamp(const std::string& ref) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return 0;
    std::error_code ec;
    auto t = fs::last_write_time(AbsolutePath(path), ec);
    return ec ? 0 : (uint64_t)t.time_since_epoch().count();
}

void AssetDatabase::RegisterTransientShader(const std::string& ref, std::shared_ptr<ShaderAsset> shader, uint64_t version) {
    if (shader) transientShaders_[ref] = {version, std::move(shader)};
    else transientShaders_.erase(ref);
}

void AssetDatabase::RegisterTransientMaterial(const std::string& ref, std::shared_ptr<Material> material) {
    if (material) transientMaterials_[ref] = std::move(material);
    else transientMaterials_.erase(ref);
}

uint64_t AssetDatabase::ShaderStamp(const std::string& ref) {
    if (auto t = transientShaders_.find(ref); t != transientShaders_.end()) return t->second.first;
    StampEntry& e = shaderStamps_[ref];
    if (e.epoch != stampEpoch_) {
        e.stamp = ComputeShaderStamp(ref);
        e.epoch = stampEpoch_;
    }
    return e.stamp;
}

uint64_t AssetDatabase::CachedFileStamp(const std::string& ref) {
    StampEntry& e = fileStamps_[ref];
    if (e.epoch != stampEpoch_) {
        e.stamp = AssetFileStamp(ref);
        e.epoch = stampEpoch_;
    }
    return e.stamp;
}

uint64_t AssetDatabase::ComputeShaderStamp(const std::string& ref) {
    uint64_t stamp = AssetFileStamp(ref);
    std::string path = PathFromRef(ref);
    auto endsWith = [&](const char* ext) { size_t n = std::strlen(ext); return path.size() >= n && path.compare(path.size() - n, n, ext) == 0; };
    if (stamp == 0 || (!endsWith(".shadergraph") && !endsWith(".shadersubgraph"))) return stamp;
    // Graphs: also the sub graphs they call (recursively, at most a few levels). A graph's sub graph list is parsed
    // again only when its file changed.
    std::vector<std::string> todo{ref};
    std::set<std::string> seen;
    while (!todo.empty() && seen.size() < 64) {
        std::string cur = todo.back();
        todo.pop_back();
        if (!seen.insert(cur).second) continue;
        uint64_t own = cur == ref ? stamp : AssetFileStamp(cur);
        if (cur != ref) stamp = stamp * 1099511628211ull ^ own;
        auto& deps = graphDeps_[cur];
        if (deps.first != own || own == 0) {
            deps = {own, {}};
            std::string text;
            if (ReadTextFile(AbsolutePath(PathFromRef(cur)), text)) {
                Json j = Json::parse(text, nullptr, false);
                if (j.is_object() && j.contains("nodes"))
                    for (auto& n : j["nodes"])
                        if (n.value("type", std::string()) == "SubGraph" && n.contains("params"))
                            deps.second.push_back(n["params"].value("asset", std::string()));
            }
        }
        for (const std::string& d : deps.second) todo.push_back(d);
    }
    return stamp;
}

std::shared_ptr<ShaderAsset> AssetDatabase::LoadShader(const std::string& ref) {
    if (auto t = transientShaders_.find(ref); t != transientShaders_.end()) return t->second.second;
    uint64_t stamp = ShaderStamp(ref);
    if (stamp == 0) return nullptr;
    auto it = shaderCache_.find(ref);
    if (it != shaderCache_.end() && it->second.first == stamp) return it->second.second;
    std::string path = PathFromRef(ref), text;
    if (!ReadTextFile(AbsolutePath(path), text)) return nullptr;
    auto s = std::make_shared<ShaderAsset>();
    bool graph = path.size() > 12 && path.compare(path.size() - 12, 12, ".shadergraph") == 0;
    bool subgraph = path.size() > 15 && path.compare(path.size() - 15, 15, ".shadersubgraph") == 0;
    if (graph || subgraph) {
        // Shader graphs are compiled to shader code first.
        ShaderGraph g;
        if (!ShaderGraph::FromJson(Json::parse(text, nullptr, false), g)) {
            s->path = path;
            s->errors.push_back(path + ": not a valid shader graph");
        } else {
            ShaderGraphOutput out = GenerateShader(g, "Shader Graphs/" + Narrow(fs::path(Widen(path)).stem().wstring()), path);
            ShaderAsset::Parse(out.shaderText, path, *s);
            for (auto& e : out.errors) s->errors.push_back(path + ": " + e);
        }
    } else {
        ShaderAsset::Parse(text, path, *s);
    }
    shaderCache_[ref] = {stamp, s};
    return s;
}

std::shared_ptr<ComputeShaderAsset> AssetDatabase::LoadComputeShader(const std::string& ref) {
    uint64_t stamp = AssetFileStamp(ref);
    if (stamp == 0) return nullptr;
    auto it = computeCache_.find(ref);
    if (it != computeCache_.end() && it->second.first == stamp) return it->second.second;
    std::string path = PathFromRef(ref), text;
    if (!ReadTextFile(AbsolutePath(path), text)) return nullptr;
    auto c = std::make_shared<ComputeShaderAsset>();
    ComputeShaderAsset::Parse(text, path, *c);
    computeCache_[ref] = {stamp, c};
    return c;
}

uint64_t AssetDatabase::PrefabStamp(const std::string& ref) {
    std::vector<std::string> visiting;
    return PrefabStampRec(ref, visiting);
}

uint64_t AssetDatabase::PrefabStampRec(const std::string& ref, std::vector<std::string>& visiting) {
    uint64_t s = PrefabFileStamp(ref);
    if (std::find(visiting.begin(), visiting.end(), ref) != visiting.end()) return s;   // cycle: stop
    visiting.push_back(ref);
    for (const std::string& d : PrefabDependencies(ref)) s = (s * 1099511628211ull) ^ PrefabStampRec(d, visiting);
    visiting.pop_back();
    return s;
}

std::vector<std::string> AssetDatabase::PrefabDependencies(const std::string& ref) {
    if (!LoadPrefabRawDoc(ref)) return {};
    return prefabCache_[ref].deps;
}

uint64_t AssetDatabase::PrefabFileStamp(const std::string& ref) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return 0;
    std::error_code ec;
    auto t = fs::last_write_time(AbsolutePath(path), ec);
    return ec ? 0 : (uint64_t)t.time_since_epoch().count();
}

void AssetDatabase::InvalidatePrefab(const std::string& ref) {
    prefabCache_.erase(ref);
    resolvedPrefabCache_.clear();   // prefabs nesting this one resolve differently now
}

std::shared_ptr<const Json> AssetDatabase::LoadPrefabDoc(const std::string& ref) {
    auto raw = LoadPrefabRawDoc(ref);
    if (!raw || prefabCache_[ref].deps.empty()) return raw;
    // Resolving instantiates the nested prefabs, which loads them in turn; a prefab that (indirectly) contains
    // itself is used unresolved on the second visit.
    static std::vector<std::string> resolving;
    if (std::find(resolving.begin(), resolving.end(), ref) != resolving.end()) {
        Log::Warn("Prefab '{}' contains itself", PathFromRef(ref));
        return raw;
    }
    uint64_t stamp = PrefabStamp(ref);
    auto it = resolvedPrefabCache_.find(ref);
    if (it != resolvedPrefabCache_.end() && it->second.stamp == stamp) return it->second.doc;
    resolving.push_back(ref);
    auto doc = std::make_shared<const Json>(PrefabSystem::ResolveDoc(*raw));
    resolving.pop_back();
    resolvedPrefabCache_[ref] = {doc, stamp, {}};
    return doc;
}

std::shared_ptr<const Json> AssetDatabase::LoadPrefabRawDoc(const std::string& ref) {
    if (ref.empty()) return nullptr;
    uint64_t stamp = PrefabFileStamp(ref);
    auto it = prefabCache_.find(ref);
    if (it != prefabCache_.end() && it->second.stamp == stamp) return it->second.doc;
    std::shared_ptr<const Json> doc;
    std::string path = PathFromRef(ref);
    std::string text;
    if (!path.empty() && ReadTextFile(AbsolutePath(path), text)) {
        Json j = Json::parse(text, nullptr, false);
        if (!j.is_discarded() && j.is_object() && j.contains("objects")) doc = std::make_shared<const Json>(std::move(j));
        else Log::Error("Prefab '{}' is not valid", path);
    }
    std::vector<std::string> deps;
    if (doc)
        for (const Json& o : (*doc)["objects"])
            if (o.is_object() && o.contains("prefab") && o["prefab"].is_object()) {
                std::string a = o["prefab"].value("asset", std::string());
                if (!a.empty() && a != ref && std::find(deps.begin(), deps.end(), a) == deps.end()) deps.push_back(a);
            }
    prefabCache_[ref] = {doc, stamp, std::move(deps)};
    return doc;
}

// --------------------------- Authoring helpers -----------------------------
std::string AssetDatabase::UniquePath(const std::string& folder, const std::string& base, const std::string& ext) const {
    std::string candidate = folder + "/" + base + ext;
    int i = 1;
    std::error_code ec;
    while (fs::exists(AbsolutePath(candidate), ec)) candidate = folder + "/" + base + " " + std::to_string(i++) + ext;
    return candidate;
}

std::string AssetDatabase::CreateMaterialAsset(const std::string& folder, const std::string& name) {
    std::string rel = UniquePath(folder, name, ".mat");
    Material m;
    m.name = name;
    WriteTextFile(AbsolutePath(rel), m.ToJson().dump(2) + "\n");
    Refresh();
    return rel;
}

std::string AssetDatabase::CreateScriptAsset(const std::string& folder, const std::string& className) {
    return CreateFromTemplate(ScriptTemplates(root_).front(), folder, className);   // MonoBehaviour template
}

bool AssetDatabase::SaveMaterial(const std::string& ref, const Material& m) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return false;
    bool ok = WriteTextFile(AbsolutePath(path), m.ToJson().dump(2) + "\n");
    materialCache_.erase(ref);
    ++cacheGeneration_;
    return ok;
}

std::string AssetDatabase::CreateAnimationAsset(const std::string& folder, const std::string& name) {
    std::string rel = UniquePath(folder, name, ".anim");
    AnimationClip c;
    c.name = name;
    WriteTextFile(AbsolutePath(rel), c.ToJson().dump(2) + "\n");
    Refresh();
    return rel;
}

std::string AssetDatabase::CreateControllerAsset(const std::string& folder, const std::string& name) {
    std::string rel = UniquePath(folder, name, ".controller");
    AnimatorController c;
    c.name = name;
    WriteTextFile(AbsolutePath(rel), c.ToJson().dump(2) + "\n");
    Refresh();
    return rel;
}

bool AssetDatabase::SaveAnimationClip(const std::string& ref, const AnimationClip& clip) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return false;
    bool ok = WriteTextFile(AbsolutePath(path), clip.ToJson().dump(2) + "\n");
    clipCache_.erase(ref);
    return ok;
}

bool AssetDatabase::SaveAnimatorController(const std::string& ref, const AnimatorController& controller) {
    std::string path = PathFromRef(ref);
    if (path.empty()) return false;
    bool ok = WriteTextFile(AbsolutePath(path), controller.ToJson().dump(2) + "\n");
    controllerCache_.erase(ref);
    return ok;
}

std::vector<std::string> AssetDatabase::BuiltinMeshes() { return {"Cube", "Sphere", "Plane", "Cylinder", "Capsule", "Quad"}; }
std::vector<std::string> AssetDatabase::BuiltinMaterials() { return {"Default", "Checker", "Red", "Green", "Blue", "Yellow", "Unlit"}; }
std::vector<std::string> AssetDatabase::BuiltinTextures() { return {"White", "Checker", "Soft"}; }

// ---- dependencies, references, duplication, packages (FR-AST-10, FR-AST-12) -----------------------
namespace {

bool IsHex(char c) { return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'); }

// 32-digit lowercase GUIDs mentioned in a text ("<guid>" or "<guid>#sub").
void CollectGuids(std::string_view text, std::vector<std::string>& out) {
    size_t run = 0;
    for (size_t i = 0; i <= text.size(); ++i) {
        if (i < text.size() && IsHex(text[i])) { ++run; continue; }
        if (run == 32 && (i - run == 0 || !std::isalnum((unsigned char)text[i - run - 1]))) out.emplace_back(text.substr(i - run, 32));
        run = 0;
    }
}

bool TextualAsset(AssetType t) {
    switch (t) {
        case AssetType::Scene: case AssetType::Prefab: case AssetType::Material: case AssetType::Animation:
        case AssetType::Controller: case AssetType::AudioMixer: case AssetType::InputActions: case AssetType::Text:
            return true;
        default: return false;
    }
}

}  // namespace

std::vector<std::string> AssetDatabase::ReferencedGuids(std::string_view path) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->isFolder) return {};
    std::error_code ec;
    fs::path file = AbsolutePath(path), meta = file;
    meta += ".meta";
    auto stamp = fs::last_write_time(file, ec).time_since_epoch().count() ^ (fs::last_write_time(meta, ec).time_since_epoch().count() * 31);
    auto it = refCache_.find(std::string(path));
    if (it != refCache_.end() && it->second.first == stamp) return it->second.second;
    std::vector<std::string> guids;
    std::string text;
    if (TextualAsset(rec->type) && ReadTextFile(file, text)) CollectGuids(text, guids);
    if (ReadTextFile(meta, text)) {   // import settings (e.g. remapped materials), not the asset's own guid
        Json j = Json::parse(text, nullptr, false);
        if (j.is_object() && j.contains("importer")) CollectGuids(j["importer"].dump(), guids);
    }
    std::string self = rec->guid.ToString();
    std::sort(guids.begin(), guids.end());
    guids.erase(std::unique(guids.begin(), guids.end()), guids.end());
    guids.erase(std::remove(guids.begin(), guids.end(), self), guids.end());
    refCache_[std::string(path)] = {stamp, guids};
    return guids;
}

std::vector<std::string> AssetDatabase::GetDependencies(std::string_view path, bool recursive) {
    std::vector<std::string> out;
    std::unordered_set<std::string> seen{std::string(path)};
    std::vector<std::string> todo{std::string(path)};
    while (!todo.empty()) {
        std::string cur = todo.back();
        todo.pop_back();
        for (auto& g : ReferencedGuids(cur)) {
            const AssetRecord* dep = FindByGuid(Guid::Parse(g));
            if (!dep || !seen.insert(dep->path).second) continue;
            out.push_back(dep->path);
            if (recursive) todo.push_back(dep->path);
        }
    }
    std::sort(out.begin(), out.end());
    return out;
}

std::vector<std::string> AssetDatabase::FindReferences(std::string_view path) {
    std::vector<std::string> out;
    const AssetRecord* target = FindByPath(path);
    if (!target) return out;
    std::string guid = target->guid.ToString();
    for (auto& r : records_) {
        if (r.isFolder || r.path == path) continue;
        auto refs = ReferencedGuids(r.path);
        if (std::binary_search(refs.begin(), refs.end(), guid)) out.push_back(r.path);
    }
    return out;
}

// Copies an asset next to itself ("Name 1.ext") with a new GUID; the copy keeps the import settings.
std::string AssetDatabase::DuplicateAsset(std::string_view path) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->isFolder) return {};
    std::string p(path);
    size_t slash = p.rfind('/');
    std::string folder = slash == std::string::npos ? std::string("Assets") : p.substr(0, slash);
    fs::path src = AbsolutePath(path);
    std::string stem = Narrow(src.stem().wstring()), ext = Narrow(src.extension().wstring());
    std::string dst = UniquePath(folder, stem, ext);
    std::error_code ec;
    if (!fs::copy_file(src, AbsolutePath(dst), fs::copy_options::none, ec)) return {};
    std::string text;
    fs::path meta = src;
    meta += ".meta";
    Json j = ReadTextFile(meta, text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    j["guid"] = Guid::Generate().ToString();
    fs::path dstMeta = AbsolutePath(dst);
    dstMeta += ".meta";
    WriteTextFile(dstMeta, j.dump(2) + "\n");
    Refresh();
    return dst;
}

// Package: one JSON file with the assets (files and .meta, GUIDs kept) as base64.
bool AssetDatabase::ExportPackage(const std::vector<std::string>& paths, const fs::path& file, std::string& error) {
    Json assets = Json::array();
    for (auto& p : paths) {
        const AssetRecord* rec = FindByPath(p);
        if (!rec || rec->isFolder) continue;
        std::vector<uint8_t> data;
        if (!ReadBinaryFile(AbsolutePath(p), data)) { error = "cannot read " + p; return false; }
        std::string meta;
        fs::path mp = AbsolutePath(p);
        mp += ".meta";
        ReadTextFile(mp, meta);
        assets.push_back(Json::object({{"path", p}, {"guid", rec->guid.ToString()}, {"meta", meta},
                                       {"data", Base64Encode(data.data(), data.size())}}));
    }
    if (assets.empty()) { error = "nothing to export"; return false; }
    Json doc = Json::object({{"format", "prism.package"}, {"version", 1}, {"assets", assets}});
    if (!WriteTextFile(file, doc.dump())) { error = "cannot write " + Narrow(file.wstring()); return false; }
    return true;
}

bool AssetDatabase::ReadPackage(const fs::path& file, std::vector<PackageItem>& items, std::string& error) {
    items.clear();
    std::string text;
    if (!ReadTextFile(file, text)) { error = "cannot read the package"; return false; }
    Json doc = Json::parse(text, nullptr, false);
    if (!doc.is_object() || doc.value("format", std::string()) != "prism.package" || !doc.contains("assets")) {
        error = "not a Prism package";
        return false;
    }
    for (auto& a : doc["assets"]) {
        PackageItem it;
        it.path = a.value("path", std::string());
        it.guid = a.value("guid", std::string());
        it.meta = a.value("meta", std::string());
        if (it.path.rfind("Assets/", 0) != 0 || it.path.find("..") != std::string::npos) continue;   // stay inside Assets/
        if (!Base64Decode(a.value("data", std::string()), it.data)) continue;
        // An asset with the same GUID is replaced where it is now.
        if (const AssetRecord* existing = FindByGuid(Guid::Parse(it.guid))) {
            it.target = existing->path;
            it.status = 1;
        } else {
            it.target = it.path;
            it.status = fs::exists(AbsolutePath(it.path)) ? 2 : 0;   // 2: a different asset already uses the path
        }
        items.push_back(std::move(it));
    }
    return true;
}

int AssetDatabase::ImportPackage(const std::vector<PackageItem>& items) {
    int n = 0;
    for (auto& it : items) {
        if (!it.selected) continue;
        std::string target = it.target;
        if (it.status == 2) {   // keep the existing file: import under a unique name
            fs::path p(Widen(target));
            target = UniquePath(target.substr(0, target.rfind('/')), Narrow(p.stem().wstring()), Narrow(p.extension().wstring()));
        }
        fs::path dst = AbsolutePath(target);
        std::error_code ec;
        fs::create_directories(dst.parent_path(), ec);
        std::ofstream f(dst, std::ios::binary);
        if (!f) continue;
        f.write((const char*)it.data.data(), (std::streamsize)it.data.size());
        f.close();
        fs::path meta = dst;
        meta += ".meta";
        Json j = Json::parse(it.meta, nullptr, false);
        if (!j.is_object()) j = Json::object();
        j["guid"] = it.guid;
        WriteTextFile(meta, j.dump(2) + "\n");
        InvalidateAsset(it.guid);
        ++n;
    }
    Refresh();
    return n;
}

// ---- custom importers (FR-AST-08) ---------------------------------------------------------------
// A ScriptedImporter (C#) turns a file with its own extension into artifacts in Library/Imported/<guid>:
// manifest.json {"version", "stamp", "deps": [{"path", "stamp"}], "main", "objects": [{"id", "kind", "file", ...}]}.
// Sub-assets are referenced as "<guid>#<id>". Artifacts are rebuilt when the file, a dependency or the importer
// version changes; players load them as they are (they are copied into builds).
namespace {
long long FileStamp(const fs::path& p) {
    std::error_code ec;
    auto t = fs::last_write_time(p, ec);
    return ec ? 0 : (long long)t.time_since_epoch().count();
}
}  // namespace

void AssetDatabase::SetImportHooks(ImportHooks hooks) { hooks_ = std::move(hooks); }

void AssetDatabase::SetCustomImporters(const std::map<std::string, int>& extToVersion) {
    if (extToVersion == customImporters_) return;
    customImporters_ = extToVersion;
    forceRescan_ = true;   // asset types change
    Refresh();
}

Json AssetDatabase::ImportManifest(const std::string& guid) const {
    std::string text;
    if (!ReadTextFile(ImportedDir(guid) / "manifest.json", text)) return Json();
    Json j = Json::parse(text, nullptr, false);
    return j.is_object() ? j : Json();
}

bool AssetDatabase::NeedsCustomImport(const AssetRecord& rec) const {
    std::string ext = Narrow(fs::path(Widen(rec.path)).extension().wstring());
    std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    auto imp = customImporters_.find(ext);
    if (imp == customImporters_.end()) return false;
    Json m = ImportManifest(rec.guid.ToString());
    if (!m.is_object()) return true;
    if (m.value("version", -1) != imp->second) return true;
    if (m.value("stamp", 0ll) != FileStamp(AbsolutePath(rec.path))) return true;
    if (m.contains("deps"))
        for (auto& d : m["deps"])
            if (FileStamp(AbsolutePath(d.value("path", std::string()))) != d.value("stamp", 0ll)) return true;
    return false;
}

bool AssetDatabase::ImportCustom(const AssetRecord& rec, std::string& error) {
    if (!hooks_.import) { error = "no importer available"; return false; }
    std::string guid = rec.guid.ToString();
    fs::path dir = ImportedDir(guid);
    std::error_code ec;
    fs::remove_all(dir, ec);
    fs::create_directories(dir, ec);
    if (!hooks_.import(rec.path, guid, dir, error)) return false;
    // Stamps are recorded here so the importer cannot get them wrong.
    Json m = ImportManifest(guid);
    if (!m.is_object()) { error = "the importer wrote no manifest"; return false; }
    std::string ext = Narrow(fs::path(Widen(rec.path)).extension().wstring());
    std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    m["version"] = customImporters_.count(ext) ? customImporters_.at(ext) : 0;
    m["stamp"] = FileStamp(AbsolutePath(rec.path));
    if (m.contains("deps"))
        for (auto& d : m["deps"]) d["stamp"] = FileStamp(AbsolutePath(d.value("path", std::string())));
    WriteTextFile(dir / "manifest.json", m.dump(2));
    InvalidateAsset(guid);
    return true;
}

// Imports custom assets whose artifacts are missing or stale; returns their paths.
std::vector<std::string> AssetDatabase::UpdateCustomImports() {
    std::vector<std::string> done;
    if (customImporters_.empty()) return done;
    for (auto& r : records_) {
        if (r.type != AssetType::Custom || !NeedsCustomImport(r)) continue;
        std::string err;
        if (ImportCustom(r, err)) done.push_back(r.path);
        else Log::Error("Import of '{}' failed: {}", r.path, err);
    }
    return done;
}

bool AssetDatabase::ReimportCustom(std::string_view path) {
    const AssetRecord* rec = FindByPath(path);
    if (!rec || rec->type != AssetType::Custom) return false;
    std::string err;
    if (!ImportCustom(*rec, err)) { Log::Error("Import of '{}' failed: {}", std::string(path), err); return false; }
    return true;
}

// One artifact of a custom-imported asset, or a null JSON when unknown.
Json AssetDatabase::ImportedObject(const std::string& guid, const std::string& id) const {
    Json m = ImportManifest(guid);
    if (!m.is_object() || !m.contains("objects")) return Json();
    for (auto& o : m["objects"])
        if (o.value("id", std::string()) == id) return o;
    return Json();
}

std::shared_ptr<Mesh> AssetDatabase::LoadImportedMesh(const std::string& guid, const std::string& id) {
    Json o = ImportedObject(guid, id);
    if (!o.is_object() || o.value("kind", std::string()) != "mesh") return nullptr;
    std::string text;
    if (!ReadTextFile(ImportedDir(guid) / Widen(o.value("file", std::string())), text)) return nullptr;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object()) return nullptr;
    auto mesh = std::make_shared<Mesh>();
    mesh->name = j.value("name", id);
    const Json& pos = j["positions"];
    const Json* nrm = j.contains("normals") && j["normals"].is_array() ? &j["normals"] : nullptr;
    const Json* uv = j.contains("uvs") && j["uvs"].is_array() ? &j["uvs"] : nullptr;
    size_t n = pos.is_array() ? pos.size() / 3 : 0;
    mesh->vertices.resize(n);
    for (size_t i = 0; i < n; ++i) {
        mesh->vertices[i].position = {pos[i * 3].get<float>(), pos[i * 3 + 1].get<float>(), pos[i * 3 + 2].get<float>()};
        if (nrm && nrm->size() >= (i + 1) * 3) mesh->vertices[i].normal = {(*nrm)[i * 3].get<float>(), (*nrm)[i * 3 + 1].get<float>(), (*nrm)[i * 3 + 2].get<float>()};
        if (uv && uv->size() >= (i + 1) * 2) mesh->vertices[i].uv = {(*uv)[i * 2].get<float>(), (*uv)[i * 2 + 1].get<float>()};
    }
    if (j.contains("indices"))
        for (auto& v : j["indices"]) {
            uint32_t idx = v.get<uint32_t>();
            if (idx < n) mesh->indices.push_back(idx);
        }
    mesh->indices.resize(mesh->indices.size() / 3 * 3);
    if (!nrm) mesh->RecalculateNormals();
    mesh->RecalculateBounds();
    return mesh;
}

std::shared_ptr<Texture> AssetDatabase::LoadImportedTexture(const std::string& guid, const std::string& id) {
    Json o = ImportedObject(guid, id);
    if (!o.is_object() || o.value("kind", std::string()) != "texture") return nullptr;
    std::vector<uint8_t> px;
    if (!ReadBinaryFile(ImportedDir(guid) / Widen(o.value("file", std::string())), px)) return nullptr;
    int w = o.value("width", 0), h = o.value("height", 0);
    if (w <= 0 || h <= 0 || px.size() < (size_t)w * h * 4) return nullptr;
    auto tex = std::make_shared<Texture>();
    tex->name = id;
    tex->width = tex->sourceWidth = w;
    tex->height = tex->sourceHeight = h;
    tex->srgb = o.value("srgb", true);
    tex->mipmaps = o.value("mipmaps", true);
    tex->filterMode = o.value("filter", 2);
    tex->wrapMode = o.value("wrap", 0);
    px.resize((size_t)w * h * 4);
    tex->rgba = std::move(px);
    return tex;
}

std::shared_ptr<Material> AssetDatabase::LoadImportedMaterial(const std::string& guid, const std::string& id) {
    Json o = ImportedObject(guid, id);
    if (!o.is_object() || o.value("kind", std::string()) != "material") return nullptr;
    std::string text;
    if (!ReadTextFile(ImportedDir(guid) / Widen(o.value("file", std::string())), text)) return nullptr;
    Json j = Json::parse(text, nullptr, false);
    return j.is_object() ? Material::FromJson(j, id) : nullptr;
}

void AssetDatabase::MemoryItems(std::vector<MemoryItem>& out) const {
    std::unordered_set<const Mesh*> meshes;
    std::unordered_set<const Texture*> textures;
    auto name = [&](const std::string& ref, const std::string& fallback) {
        std::string p = PathFromRef(ref.substr(0, ref.find('#')));
        if (p.empty()) return fallback.empty() ? ref : fallback;
        size_t h = ref.find('#');
        return h == std::string::npos ? p : p + " / " + (fallback.empty() ? ref.substr(h + 1) : fallback);
    };
    auto addMesh = [&](const std::string& id, const std::shared_ptr<Mesh>& m) {
        if (!m || !meshes.insert(m.get()).second) return;
        MemoryItem it{"Mesh", name(id, m->name), id};
        it.bytes = m->vertices.size() * sizeof(Vertex) + m->indices.size() * 4 + m->skin.size() * sizeof(SkinWeight) + m->bindPoses.size() * sizeof(Mat4);
        if (m->gpu) it.gpuBytes = m->vertices.size() * sizeof(Vertex) + m->indices.size() * 4 + m->skin.size() * sizeof(SkinWeight);
        out.push_back(it);
    };
    auto addTexture = [&](const std::string& id, const std::shared_ptr<Texture>& t) {
        if (!t || !textures.insert(t.get()).second) return;
        MemoryItem it{"Texture", name(id, t->name), id};
        it.bytes = t->rgba.size();
        uint64_t compressed = 0;
        for (const auto& m : t->mips) compressed += m.size();
        it.bytes += compressed;
        if (t->gpu) it.gpuBytes = t->format != Texture::RGBA8 ? compressed : (uint64_t)t->width * t->height * 4 * (t->mipmaps ? 4 : 3) / 3;
        out.push_back(it);
    };
    for (auto& [id, m] : meshCache_) addMesh(id, m);
    for (auto& [id, t] : textureCache_) addTexture(id, t);
    for (auto& [id, model] : modelCache_) {
        if (!model) continue;
        MemoryItem it{"Model", name(id, ""), id};
        it.bytes = model->nodes.size() * sizeof(ModelNode);
        out.push_back(it);
        for (size_t i = 0; i < model->meshes.size(); ++i)
            for (size_t j = 0; j < model->meshes[i].primitives.size(); ++j)
                addMesh(id + "#m" + std::to_string(i) + "." + std::to_string(j), model->meshes[i].primitives[j].mesh);
        for (size_t i = 0; i < model->textures.size(); ++i) addTexture(id + "#tex" + std::to_string(i), model->textures[i]);
    }
    for (auto& [id, m] : materialCache_)
        if (m) out.push_back({"Material", name(id, m->name), id, sizeof(Material) + m->name.size() + m->albedoMap.size() + m->normalMap.size(), 0});
    for (auto& [id, c] : clipCache_) {
        if (!c) continue;
        uint64_t b = sizeof(AnimationClip);
        for (auto& bd : c->bindings) b += sizeof(AnimationBinding) + bd.path.size() + bd.property.size() + bd.curve.keys.size() * sizeof(Keyframe);
        out.push_back({"Animation", name(id, c->name), id, b, 0});
    }
    for (auto& [id, p] : prefabCache_)
        if (p.doc) out.push_back({"Prefab", name(id, ""), id, (uint64_t)p.doc->dump().size(), 0});
}

bool AssetDatabase::IsModelGuid(const std::string& guid) const {
    const AssetRecord* r = FindByGuid(Guid::Parse(guid));
    return r && r->type == AssetType::Model;
}

}  // namespace prism
