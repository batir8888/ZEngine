// Prism Engine — packages and dependencies (FR-PKG-01..03).
//
// Packages/manifest.json lists the project's direct dependencies, name -> spec:
//   "1.2.0"                      a version from a registry (the editor's offline cache, folder or HTTP registries)
//   "file:../Shared/com.x"       a package folder on disk, used in place (relative paths start at Packages/)
//   "file:../com.x-1.0.0.zip"    an archive (.zip / .tgz / .tar.gz), extracted into the cache
//   "https://host/repo.git#v1"   a Git repository (optional #branch, tag or commit)
// A folder Packages/<name>/ with a package.json is an embedded package and wins over any other source.
// "scopedRegistries": [{"name", "url", "scopes": ["com.company"]}] route names with those prefixes to a registry;
// "registry": "<url or folder>" adds a default registry.
//
// Resolution follows dependencies of dependencies (the highest requested version wins; a direct dependency always
// wins), checks the "prism" minimum editor version and writes Packages/packages-lock.json. Resolved packages are
// mounted as Packages/<name>/... for the asset database and the script compiler (Library/PackageCache/mounts.json).
#pragma once

#include <map>

#include "prism/Core.h"

namespace prism {

struct PackageSample {
    std::string displayName, description, path;   // path inside the package, usually "Samples~/<name>"
};

struct PackageInfo {
    std::string name, version, displayName, description, author, license, documentationUrl, minEditor, category;
    std::vector<std::string> keywords;
    std::map<std::string, std::string> dependencies;   // name -> version
    std::vector<PackageSample> samples;
    static PackageInfo FromJson(const Json& j);
    static bool Load(const fs::path& packageDir, PackageInfo& out);
};

enum class PackageSource { Registry, Embedded, Local, Archive, Git, Builtin };
const char* PackageSourceName(PackageSource s);

struct ResolvedPackage {
    PackageInfo info;
    PackageSource source = PackageSource::Registry;
    std::string spec;                     // what the manifest asked for ("dependency" for indirect ones)
    std::string registry;                 // registry name (registry packages)
    std::string gitHash;                  // commit of a Git package
    fs::path dir;                         // package contents
    bool direct = false;
    int depth = 0;
    std::vector<std::string> requiredBy;
};

// A package version a registry offers.
struct RegistryPackage {
    PackageInfo info;
    std::string registry;
    fs::path dir;                         // folder registries: package folder
    std::string archiveUrl;               // HTTP registries: archive to download
};

struct PackageRegistry {
    std::string name, url;                // url: folder path or http(s) URL with index.json
    std::vector<std::string> scopes;      // empty: default registry
};

class PackageManager {
public:
    static PackageManager& Get();

    // Project folder and the editor's offline package cache (a folder registry shipped next to the executable).
    void SetProject(const fs::path& projectRoot, const fs::path& builtinRegistry);
    const fs::path& ProjectRoot() const { return root_; }

    Json Manifest() const;
    bool SaveManifest(const Json& manifest);   // keeps the previous manifest for UndoLastChange
    bool AddDependency(const std::string& name, const std::string& spec);
    bool RemoveDependency(const std::string& name);
    bool CanUndo() const;
    bool UndoLastChange();                      // restores the manifest before the last change

    std::vector<PackageRegistry> Registries() const;
    // Every version every registry offers (sorted by name, newest version first).
    std::vector<RegistryPackage> Available(bool refresh = false);
    std::vector<std::string> VersionsOf(const std::string& name);
    std::string LatestVersion(const std::string& name);

    // Resolves the manifest, fetches what is missing, writes the lock file and the mounts. False on errors
    // (the previous resolution stays in effect); `errors` lists them.
    // `applyMounts` = false leaves AssetDatabase::SetPackageMounts to the caller (resolving on a worker thread).
    bool Resolve(std::vector<std::string>& errors, bool applyMounts = true);
    const std::vector<ResolvedPackage>& Resolved() const { return resolved_; }
    const ResolvedPackage* Find(const std::string& name) const;
    // Package name -> folder, as used for "Packages/<name>/..." paths.
    std::vector<std::pair<std::string, fs::path>> Mounts() const;
    uint64_t Generation() const { return generation_; }

    // Copies Samples~/<sample> into Assets/Samples/<package display name>/<version>/<sample>; returns that folder.
    std::string ImportSample(const std::string& name, int sampleIndex);
    std::string ReadChangelog(const std::string& name) const;

    // Mounts of a project without resolving (player builds and tools): mounts.json, else Packages/* folders.
    static std::vector<std::pair<std::string, fs::path>> ReadMounts(const fs::path& projectRoot);

private:
    fs::path root_, builtin_;
    std::vector<ResolvedPackage> resolved_;
    std::vector<RegistryPackage> available_;
    bool availableValid_ = false;
    uint64_t generation_ = 0;

    bool FetchRegistry(const RegistryPackage& rp, fs::path& outDir, std::string& error);
    bool FetchArchive(const fs::path& archive, const std::string& name, fs::path& outDir, std::string& error);
    bool FetchGit(const std::string& url, const std::string& name, const std::string& lockedHash, fs::path& outDir, std::string& hash,
                  std::string& error);
    fs::path CacheDir() const { return root_ / "Library" / "PackageCache"; }
};

// Semantic versions: "1.2.3", "1.2.3-preview.1". Returns -1, 0 or 1.
int CompareSemVer(const std::string& a, const std::string& b);

}  // namespace prism
