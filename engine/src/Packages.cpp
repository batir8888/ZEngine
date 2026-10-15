#include "prism/Packages.h"

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <urlmon.h>
#endif

#include <algorithm>
#include <fstream>
#include <functional>
#include <set>

#include "prism/Assets.h"
#include "prism/Http.h"
#include "prism/Os.h"
#include "prism/ProjectVersion.h"
#include "prism/Vcs.h"

#ifdef _WIN32
#pragma comment(lib, "urlmon.lib")
#endif

namespace prism {

// ------------------------------------------------------------------ versions
int CompareSemVer(const std::string& a, const std::string& b) {
    auto split = [](const std::string& v, std::vector<long long>& nums, std::string& pre) {
        size_t dash = v.find('-');
        std::string core = v.substr(0, dash);
        pre = dash == std::string::npos ? std::string() : v.substr(dash + 1);
        size_t s = 0;
        while (s <= core.size()) {
            size_t d = core.find('.', s);
            std::string part = core.substr(s, d == std::string::npos ? std::string::npos : d - s);
            nums.push_back(part.empty() ? 0 : std::atoll(part.c_str()));
            if (d == std::string::npos) break;
            s = d + 1;
        }
        while (nums.size() < 3) nums.push_back(0);
    };
    std::vector<long long> na, nb;
    std::string pa, pb;
    split(a, na, pa);
    split(b, nb, pb);
    for (size_t i = 0; i < std::max(na.size(), nb.size()); ++i) {
        long long x = i < na.size() ? na[i] : 0, y = i < nb.size() ? nb[i] : 0;
        if (x != y) return x < y ? -1 : 1;
    }
    if (pa == pb) return 0;
    if (pa.empty()) return 1;   // a release is newer than its pre-releases
    if (pb.empty()) return -1;
    return pa < pb ? -1 : 1;
}

const char* PackageSourceName(PackageSource s) {
    switch (s) {
        case PackageSource::Embedded: return "Embedded";
        case PackageSource::Local: return "Local";
        case PackageSource::Archive: return "Archive";
        case PackageSource::Git: return "Git";
        case PackageSource::Builtin: return "Built-in";
        default: return "Registry";
    }
}

// ------------------------------------------------------------------ package.json
PackageInfo PackageInfo::FromJson(const Json& j) {
    PackageInfo p;
    if (!j.is_object()) return p;
    p.name = j.value("name", std::string());
    p.version = j.value("version", std::string("0.0.0"));
    p.displayName = j.value("displayName", p.name);
    p.description = j.value("description", std::string());
    p.license = j.value("license", std::string());
    p.documentationUrl = j.value("documentationUrl", std::string());
    p.minEditor = j.value("prism", std::string());
    p.category = j.value("category", std::string());
    if (j.contains("author")) p.author = j["author"].is_string() ? j["author"].get<std::string>() : j["author"].value("name", std::string());
    if (j.contains("keywords") && j["keywords"].is_array())
        for (auto& k : j["keywords"]) if (k.is_string()) p.keywords.push_back(k.get<std::string>());
    if (j.contains("dependencies") && j["dependencies"].is_object())
        for (auto& [k, v] : j["dependencies"].items()) if (v.is_string()) p.dependencies[k] = v.get<std::string>();
    if (j.contains("samples") && j["samples"].is_array())
        for (auto& s : j["samples"])
            p.samples.push_back({s.value("displayName", std::string("Sample")), s.value("description", std::string()), s.value("path", std::string())});
    return p;
}

bool PackageInfo::Load(const fs::path& dir, PackageInfo& out) {
    std::string text;
    if (!ReadTextFile(dir / "package.json", text)) return false;
    Json j = Json::parse(text, nullptr, false);
    if (!j.is_object() || !j.contains("name")) return false;
    out = FromJson(j);
    return !out.name.empty();
}

// ------------------------------------------------------------------ helpers
namespace {

bool IsHttp(const std::string& s) { return s.rfind("http://", 0) == 0 || s.rfind("https://", 0) == 0; }

bool IsGitSpec(const std::string& s) {
    std::string base = s.substr(0, s.find_first_of("#?"));
    return s.rfind("git+", 0) == 0 || s.rfind("git@", 0) == 0 || s.rfind("ssh://", 0) == 0 ||
           (base.size() > 4 && base.compare(base.size() - 4, 4, ".git") == 0);
}

bool IsArchive(const fs::path& p) {
    std::string n = Narrow(p.filename().wstring());
    std::transform(n.begin(), n.end(), n.begin(), [](unsigned char c) { return (char)std::tolower(c); });
    auto ends = [&](const char* e) { size_t l = std::strlen(e); return n.size() >= l && n.compare(n.size() - l, l, e) == 0; };
    return ends(".zip") || ends(".tgz") || ends(".tar.gz") || ends(".tar");
}

uint64_t Fnv(const std::string& s) {
    uint64_t h = 1469598103934665603ull;
    for (unsigned char c : s) h = (h ^ c) * 1099511628211ull;
    return h;
}

std::string Hex(uint64_t v, int digits = 10) {
    char b[32];
    std::snprintf(b, sizeof(b), "%016llx", (unsigned long long)v);
    return std::string(b).substr(16 - digits);
}

void MakeWritable(const fs::path& dir) {
    std::error_code ec;
    for (auto it = fs::recursive_directory_iterator(dir, ec); it != fs::recursive_directory_iterator(); it.increment(ec))
        fs::permissions(it->path(), fs::perms::owner_write, fs::perm_options::add, ec);
}

void RemoveTree(const fs::path& dir) {
    std::error_code ec;
    if (!fs::exists(dir, ec)) return;
    MakeWritable(dir);   // Git objects are read-only
    fs::remove_all(dir, ec);
}

bool CopyTree(const fs::path& from, const fs::path& to) {
    std::error_code ec;
    fs::create_directories(to, ec);
    fs::copy(from, to, fs::copy_options::recursive | fs::copy_options::overwrite_existing, ec);
    return !ec;
}

// The folder holding package.json inside an extracted archive or clone (the top level or a single sub-folder).
fs::path FindPackageRoot(const fs::path& dir) {
    std::error_code ec;
    if (fs::exists(dir / "package.json", ec)) return dir;
    for (auto& e : fs::directory_iterator(dir, ec))
        if (e.is_directory(ec) && fs::exists(e.path() / "package.json", ec)) return e.path();
    return {};
}

bool Download(const std::string& url, const fs::path& to, std::string& error) {
    std::error_code ec;
    fs::create_directories(to.parent_path(), ec);
#ifdef _WIN32
    HRESULT hr = URLDownloadToFileW(nullptr, Widen(url).c_str(), to.wstring().c_str(), 0, nullptr);
    if (FAILED(hr)) { error = "Download failed: " + url; return false; }
    return true;
#else
    HttpRequestSpec spec;
    spec.url = url;
    HttpResponse r = HttpClient::Fetch(std::move(spec));
    if (r.kind != HttpResultKind::Success || r.status >= 400) { error = "Download failed: " + url; return false; }
    std::ofstream f(to, std::ios::binary | std::ios::trunc);
    if (!f) { error = "Cannot write " + Narrow(to.wstring()); return false; }
    f.write((const char*)r.body.data(), (std::streamsize)r.body.size());
    return (bool)f;
#endif
}

std::string JoinUrl(const std::string& base, const std::string& rel) {
    if (IsHttp(rel)) return rel;
    std::string b = base;
    if (!b.empty() && b.back() != '/') b += '/';
    return b + rel;
}

}  // namespace

// ------------------------------------------------------------------ manager
PackageManager& PackageManager::Get() {
    static PackageManager m;
    return m;
}

void PackageManager::SetProject(const fs::path& projectRoot, const fs::path& builtinRegistry) {
    root_ = projectRoot;
    builtin_ = builtinRegistry;
    resolved_.clear();
    availableValid_ = false;
}

Json PackageManager::Manifest() const {
    std::string text;
    Json j = ReadTextFile(root_ / "Packages" / "manifest.json", text) ? Json::parse(text, nullptr, false) : Json::object();
    if (!j.is_object()) j = Json::object();
    if (!j.contains("dependencies") || !j["dependencies"].is_object()) j["dependencies"] = Json::object();
    return j;
}

bool PackageManager::SaveManifest(const Json& manifest) {
    std::string old;
    std::error_code ec;
    fs::create_directories(CacheDir(), ec);
    if (ReadTextFile(root_ / "Packages" / "manifest.json", old)) WriteTextFile(CacheDir() / "manifest.previous.json", old);
    fs::create_directories(root_ / "Packages", ec);
    availableValid_ = false;
    return WriteTextFile(root_ / "Packages" / "manifest.json", manifest.dump(2) + "\n");
}

bool PackageManager::AddDependency(const std::string& name, const std::string& spec) {
    if (name.empty() || spec.empty()) return false;
    Json m = Manifest();
    m["dependencies"][name] = spec;
    return SaveManifest(m);
}

bool PackageManager::RemoveDependency(const std::string& name) {
    Json m = Manifest();
    if (!m["dependencies"].contains(name)) return false;
    m["dependencies"].erase(name);
    return SaveManifest(m);
}

bool PackageManager::CanUndo() const {
    std::error_code ec;
    return fs::exists(CacheDir() / "manifest.previous.json", ec);
}

bool PackageManager::UndoLastChange() {
    std::string prev;
    if (!ReadTextFile(CacheDir() / "manifest.previous.json", prev)) return false;
    std::string current;
    ReadTextFile(root_ / "Packages" / "manifest.json", current);
    if (!WriteTextFile(root_ / "Packages" / "manifest.json", prev)) return false;
    WriteTextFile(CacheDir() / "manifest.previous.json", current);   // undo the undo
    return true;
}

std::vector<PackageRegistry> PackageManager::Registries() const {
    std::vector<PackageRegistry> out;
    if (!builtin_.empty()) out.push_back({"Prism (offline cache)", Narrow(builtin_.wstring()), {}});
    Json m = Manifest();
    if (m.contains("registry") && m["registry"].is_string()) out.push_back({"Default", m["registry"].get<std::string>(), {}});
    if (m.contains("scopedRegistries") && m["scopedRegistries"].is_array())
        for (auto& r : m["scopedRegistries"]) {
            PackageRegistry pr{r.value("name", std::string("Scoped")), r.value("url", std::string()), {}};
            if (r.contains("scopes") && r["scopes"].is_array())
                for (auto& s : r["scopes"]) if (s.is_string()) pr.scopes.push_back(s.get<std::string>());
            if (!pr.url.empty()) out.push_back(pr);
        }
    return out;
}

std::vector<RegistryPackage> PackageManager::Available(bool refresh) {
    if (availableValid_ && !refresh) return available_;
    available_.clear();
    for (const PackageRegistry& reg : Registries()) {
        auto scoped = [&](const std::string& name) {
            if (reg.scopes.empty()) return true;
            for (auto& s : reg.scopes) if (name == s || name.rfind(s + ".", 0) == 0) return true;
            return false;
        };
        if (IsHttp(reg.url)) {
            fs::path idx = CacheDir() / "registries" / (Hex(Fnv(reg.url)) + ".json");
            std::string err, text;
            if (!Download(JoinUrl(reg.url, "index.json"), idx, err) && !fs::exists(idx)) { Log::Warn("{}", err); continue; }
            if (!ReadTextFile(idx, text)) continue;
            Json j = Json::parse(text, nullptr, false);
            if (!j.is_object() || !j.contains("packages")) continue;
            for (auto& p : j["packages"]) {
                RegistryPackage rp{PackageInfo::FromJson(p), reg.name, {}, JoinUrl(reg.url, p.value("archive", std::string()))};
                if (!rp.info.name.empty() && scoped(rp.info.name)) available_.push_back(rp);
            }
            continue;
        }
        // Folder registry: every folder (up to three levels deep) with a package.json is one package version.
        fs::path dir = fs::path(Widen(reg.url.rfind("file:", 0) == 0 ? reg.url.substr(5) : reg.url));
        std::error_code ec;
        if (!fs::is_directory(dir, ec)) continue;
        std::function<void(const fs::path&, int)> walk = [&](const fs::path& d, int depth) {
            PackageInfo info;
            if (PackageInfo::Load(d, info)) {
                if (scoped(info.name)) available_.push_back({info, reg.name, d, {}});
                return;
            }
            if (depth >= 3) return;
            std::vector<fs::path> subs;
            for (auto& e : fs::directory_iterator(d, ec)) if (e.is_directory(ec)) subs.push_back(e.path());
            std::sort(subs.begin(), subs.end());
            for (auto& s : subs) walk(s, depth + 1);
        };
        walk(dir, 0);
    }
    // Scoped registries own their names: drop the same names from other registries.
    auto regs = Registries();
    auto ownerOf = [&](const std::string& name) -> std::string {
        for (auto& r : regs)
            for (auto& s : r.scopes) if (name == s || name.rfind(s + ".", 0) == 0) return r.name;
        return {};
    };
    available_.erase(std::remove_if(available_.begin(), available_.end(),
                                    [&](const RegistryPackage& p) {
                                        std::string o = ownerOf(p.info.name);
                                        return !o.empty() && o != p.registry;
                                    }),
                     available_.end());
    std::stable_sort(available_.begin(), available_.end(), [](const RegistryPackage& a, const RegistryPackage& b) {
        if (a.info.name != b.info.name) return a.info.name < b.info.name;
        return CompareSemVer(a.info.version, b.info.version) > 0;
    });
    // One entry per name+version (the first registry wins).
    available_.erase(std::unique(available_.begin(), available_.end(),
                                 [](const RegistryPackage& a, const RegistryPackage& b) {
                                     return a.info.name == b.info.name && a.info.version == b.info.version;
                                 }),
                     available_.end());
    availableValid_ = true;
    return available_;
}

std::vector<std::string> PackageManager::VersionsOf(const std::string& name) {
    std::vector<std::string> v;
    for (auto& p : Available()) if (p.info.name == name) v.push_back(p.info.version);
    return v;
}

std::string PackageManager::LatestVersion(const std::string& name) {
    // Releases first: a pre-release is only "latest" when nothing else exists.
    std::string best, bestPre;
    for (auto& v : VersionsOf(name)) {
        bool pre = v.find('-') != std::string::npos;
        std::string& slot = pre ? bestPre : best;
        if (slot.empty() || CompareSemVer(v, slot) > 0) slot = v;
    }
    return best.empty() ? bestPre : best;
}

const ResolvedPackage* PackageManager::Find(const std::string& name) const {
    for (auto& p : resolved_) if (p.info.name == name) return &p;
    return nullptr;
}

std::vector<std::pair<std::string, fs::path>> PackageManager::Mounts() const {
    std::vector<std::pair<std::string, fs::path>> m;
    for (auto& p : resolved_) m.emplace_back(p.info.name, p.dir);
    return m;
}

std::vector<std::pair<std::string, fs::path>> PackageManager::ReadMounts(const fs::path& projectRoot) {
    std::vector<std::pair<std::string, fs::path>> m;
    std::string text;
    std::error_code ec;
    if (ReadTextFile(projectRoot / "Library" / "PackageCache" / "mounts.json", text)) {
        Json j = Json::parse(text, nullptr, false);
        if (j.is_object()) {
            for (auto& [k, v] : j.items())
                if (v.is_string() && fs::is_directory(fs::path(Widen(v.get<std::string>())), ec)) m.emplace_back(k, fs::path(Widen(v.get<std::string>())));
            return m;
        }
    }
    for (auto& e : fs::directory_iterator(projectRoot / "Packages", ec)) {
        PackageInfo info;
        if (e.is_directory(ec) && PackageInfo::Load(e.path(), info)) m.emplace_back(info.name, e.path());
    }
    std::sort(m.begin(), m.end());
    return m;
}

// ------------------------------------------------------------------ fetching
bool PackageManager::FetchRegistry(const RegistryPackage& rp, fs::path& outDir, std::string& error) {
    outDir = CacheDir() / (rp.info.name + "@" + rp.info.version);
    std::error_code ec;
    if (fs::exists(outDir / "package.json", ec)) return true;
    fs::path tmp = CacheDir() / ("tmp-" + Hex(Fnv(rp.info.name + rp.info.version + std::to_string(os::TickCountMs()))));
    RemoveTree(tmp);
    bool ok = false;
    if (!rp.archiveUrl.empty()) {
        fs::path file = CacheDir() / "downloads" / (rp.info.name + "-" + rp.info.version + ".pkg");
        if (Download(rp.archiveUrl, file, error)) {
            fs::create_directories(tmp, ec);
            VcsResult r = RunProcess("tar", {"-xf", Narrow(file.wstring()), "-C", Narrow(tmp.wstring())}, {});
            fs::path pr = FindPackageRoot(tmp);
            if (r.ok && !pr.empty()) { fs::rename(pr, outDir, ec); ok = !ec; }
            else error = "Could not extract " + rp.archiveUrl + ": " + r.output;
        }
    } else {
        ok = CopyTree(rp.dir, tmp);
        if (ok) { fs::rename(tmp, outDir, ec); ok = !ec; }
        if (!ok) error = "Could not copy " + Narrow(rp.dir.wstring());
    }
    RemoveTree(tmp);
    return ok;
}

bool PackageManager::FetchArchive(const fs::path& archive, const std::string& name, fs::path& outDir, std::string& error) {
    std::error_code ec;
    if (!fs::exists(archive, ec)) { error = "Archive not found: " + Narrow(archive.wstring()); return false; }
    uint64_t stamp = (uint64_t)fs::last_write_time(archive, ec).time_since_epoch().count() ^ (uint64_t)fs::file_size(archive, ec);
    outDir = CacheDir() / (name + "@" + Hex(Fnv(Narrow(archive.wstring())) ^ stamp));
    if (fs::exists(outDir / "package.json", ec)) return true;
    fs::path tmp = CacheDir() / ("tmp-" + Hex(Fnv(name + std::to_string(os::TickCountMs()))));
    RemoveTree(tmp);
    fs::create_directories(tmp, ec);
    VcsResult r = RunProcess("tar", {"-xf", Narrow(archive.wstring()), "-C", Narrow(tmp.wstring())}, {});
    fs::path pr = FindPackageRoot(tmp);
    bool ok = r.ok && !pr.empty();
    if (ok) { fs::rename(pr, outDir, ec); ok = !ec; }
    if (!ok) error = "Could not extract " + Narrow(archive.wstring()) + (r.ok ? ": no package.json inside" : ": " + r.output);
    RemoveTree(tmp);
    return ok;
}

bool PackageManager::FetchGit(const std::string& spec, const std::string& name, const std::string& lockedHash, fs::path& outDir, std::string& hash,
                              std::string& error) {
    // url[?path=sub/folder][#revision]
    std::string url = spec.rfind("git+", 0) == 0 ? spec.substr(4) : spec, rev, sub;
    if (size_t h = url.find('#'); h != std::string::npos) { rev = url.substr(h + 1); url.resize(h); }
    if (size_t q = url.find("?path="); q != std::string::npos) { sub = url.substr(q + 6); url.resize(q); }
    while (!sub.empty() && sub[0] == '/') sub.erase(0, 1);
    std::error_code ec;
    std::string key = name + "@" + Hex(Fnv(url + "|" + sub));
    if (!lockedHash.empty()) {
        outDir = CacheDir() / (key + "-" + lockedHash.substr(0, 10));
        if (fs::exists(outDir / "package.json", ec)) { hash = lockedHash; return true; }
    }
    fs::path tmp = CacheDir() / ("tmp-" + Hex(Fnv(name + std::to_string(os::TickCountMs()))));
    RemoveTree(tmp);
    std::vector<std::string> args = {"-c", "credential.interactive=never", "clone", "-q"};
    bool shallow = lockedHash.empty() && (rev.empty() || rev.size() < 40);
    if (shallow) { args.push_back("--depth"); args.push_back("1"); if (!rev.empty()) { args.push_back("--branch"); args.push_back(rev); } }
    args.push_back(url);
    args.push_back(Narrow(tmp.wstring()));
    VcsResult r = RunProcess("git", args, {}, 300000);
    if (r.ok && !shallow) {
        std::string target = !lockedHash.empty() ? lockedHash : rev;
        if (!target.empty()) r = RunProcess("git", {"-c", "advice.detachedHead=false", "checkout", "-q", target}, tmp);
    }
    if (!r.ok) { error = "git: " + r.output; RemoveTree(tmp); return false; }
    VcsResult head = RunProcess("git", {"rev-parse", "HEAD"}, tmp);
    hash = head.output.substr(0, head.output.find_first_of("\r\n"));
    fs::path pkg = sub.empty() ? tmp : tmp / Widen(sub);
    if (!fs::exists(pkg / "package.json", ec)) { error = "No package.json in " + spec; RemoveTree(tmp); return false; }
    outDir = CacheDir() / (key + "-" + hash.substr(0, 10));
    RemoveTree(outDir);
    bool ok = CopyTree(pkg, outDir);
    RemoveTree(outDir / ".git");
    RemoveTree(tmp);
    if (!ok) error = "Could not copy the cloned package";
    return ok;
}

// ------------------------------------------------------------------ resolution
bool PackageManager::Resolve(std::vector<std::string>& errors, bool applyMounts) {
    errors.clear();
    if (root_.empty()) return false;
    std::error_code ec;
    fs::create_directories(CacheDir(), ec);
    Json manifest = Manifest();
    // Git revisions pinned by the previous lock file (so a resolve does not jump to a newer commit by itself).
    std::map<std::string, std::string> lockedGit;
    {
        std::string text;
        if (ReadTextFile(root_ / "Packages" / "packages-lock.json", text)) {
            Json l = Json::parse(text, nullptr, false);
            if (l.is_object() && l.contains("dependencies"))
                for (auto& [k, v] : l["dependencies"].items())
                    if (v.value("source", std::string()) == "git") lockedGit[k + "|" + v.value("spec", std::string())] = v.value("hash", std::string());
        }
    }

    std::map<std::string, ResolvedPackage> fixed;          // non-registry packages (embedded, local, archive, git)
    std::map<std::string, std::string> directRegistry;     // name -> version asked by the manifest
    // Embedded packages are always part of the project.
    for (auto& e : fs::directory_iterator(root_ / "Packages", ec)) {
        PackageInfo info;
        if (!e.is_directory(ec) || !PackageInfo::Load(e.path(), info)) continue;
        ResolvedPackage rp;
        rp.info = info;
        rp.source = PackageSource::Embedded;
        rp.spec = "embedded";
        rp.dir = e.path();
        rp.direct = true;
        fixed[info.name] = rp;
    }
    for (auto& [name, specJ] : manifest["dependencies"].items()) {
        if (!specJ.is_string()) { errors.push_back(name + ": the version must be a string"); continue; }
        std::string spec = specJ.get<std::string>();
        if (fixed.contains(name)) { fixed[name].spec = spec + " (embedded)"; continue; }
        ResolvedPackage rp;
        rp.direct = true;
        rp.spec = spec;
        std::string error;
        if (spec.rfind("file:", 0) == 0) {
            fs::path p = fs::path(Widen(spec.substr(5)));
            if (p.is_relative()) p = root_ / "Packages" / p;
            p = fs::weakly_canonical(p, ec);
            if (fs::is_directory(p, ec)) { rp.source = PackageSource::Local; rp.dir = p; }
            else if (IsArchive(p)) { rp.source = PackageSource::Archive; if (!FetchArchive(p, name, rp.dir, error)) { errors.push_back(name + ": " + error); continue; } }
            else { errors.push_back(name + ": " + spec + " is neither a folder nor an archive"); continue; }
        } else if (IsGitSpec(spec)) {
            rp.source = PackageSource::Git;
            if (!FetchGit(spec, name, lockedGit[name + "|" + spec], rp.dir, rp.gitHash, error)) { errors.push_back(name + ": " + error); continue; }
        } else {
            directRegistry[name] = spec;
            continue;
        }
        if (!PackageInfo::Load(rp.dir, rp.info)) { errors.push_back(name + ": package.json is missing or invalid in " + Narrow(rp.dir.wstring())); continue; }
        if (rp.info.name != name) { errors.push_back(name + ": the package at " + spec + " is named '" + rp.info.name + "'"); continue; }
        fixed[name] = rp;
    }

    // Registry packages: iterate until the chosen versions stop changing.
    auto available = Available(true);
    auto findAvail = [&](const std::string& n, const std::string& v) -> const RegistryPackage* {
        for (auto& p : available) if (p.info.name == n && p.info.version == v) return &p;
        return nullptr;
    };
    std::map<std::string, std::string> chosen;   // registry name -> version
    for (int iter = 0; iter < 32; ++iter) {
        std::map<std::string, std::vector<std::pair<std::string, std::string>>> requests;   // name -> (version, requester)
        for (auto& [n, v] : directRegistry) requests[n].push_back({v, "manifest"});
        auto addDeps = [&](const PackageInfo& info) {
            for (auto& [dn, dv] : info.dependencies)
                if (!fixed.contains(dn)) requests[dn].push_back({dv, info.name});
        };
        for (auto& [n, p] : fixed) addDeps(p.info);
        for (auto& [n, v] : chosen)
            if (const RegistryPackage* rp = findAvail(n, v)) addDeps(rp->info);
        std::map<std::string, std::string> next;
        for (auto& [n, reqs] : requests) {
            if (directRegistry.contains(n)) { next[n] = directRegistry[n]; continue; }   // a direct dependency always wins
            std::string best;
            for (auto& [v, from] : reqs) if (best.empty() || CompareSemVer(v, best) > 0) best = v;
            next[n] = best;
        }
        if (next == chosen) break;
        chosen = std::move(next);
    }

    std::vector<ResolvedPackage> result;
    for (auto& [n, p] : fixed) result.push_back(p);
    for (auto& [n, v] : chosen) {
        const RegistryPackage* rp = findAvail(n, v);
        if (!rp) {
            auto versions = VersionsOf(n);
            errors.push_back(n + "@" + v + " was not found in any registry" +
                             (versions.empty() ? std::string() : " (available: " + [&] { std::string s; for (auto& x : versions) s += (s.empty() ? "" : ", ") + x; return s; }() + ")"));
            continue;
        }
        ResolvedPackage r;
        r.info = rp->info;
        r.registry = rp->registry;
        r.source = rp->registry == "Prism (offline cache)" ? PackageSource::Builtin : PackageSource::Registry;
        r.direct = directRegistry.contains(n);
        r.spec = r.direct ? directRegistry[n] : "dependency";
        std::string error;
        if (!FetchRegistry(*rp, r.dir, error)) { errors.push_back(n + ": " + error); continue; }
        result.push_back(r);
    }

    // Requirements, depth and compatibility.
    std::map<std::string, ResolvedPackage*> byName;
    for (auto& r : result) byName[r.info.name] = &r;
    for (auto& r : result) {
        for (auto& [dn, dv] : r.info.dependencies) {
            auto it = byName.find(dn);
            if (it == byName.end()) continue;
            it->second->requiredBy.push_back(r.info.name);
            ResolvedPackage& d = *it->second;
            if (d.source != PackageSource::Registry && d.source != PackageSource::Builtin) continue;
            if (CompareSemVer(d.info.version, dv) < 0)
                Log::Warn("Packages: {} needs {} {} or newer, but the project pins {}", r.info.name, dn, dv, d.info.version);
        }
        if (!r.info.minEditor.empty() && CompareSemVer(r.info.minEditor, kEditorVersion) > 0)
            errors.push_back(r.info.name + "@" + r.info.version + " requires Prism " + r.info.minEditor + " (this editor is " + kEditorVersion + ")");
    }
    for (auto& r : result) r.depth = r.direct ? 0 : -1;
    for (bool changed = true; changed;) {
        changed = false;
        for (auto& r : result)
            for (auto& by : r.requiredBy)
                if (byName[by]->depth >= 0 && (r.depth < 0 || r.depth > byName[by]->depth + 1)) { r.depth = byName[by]->depth + 1; changed = true; }
    }
    if (!errors.empty()) return false;
    std::sort(result.begin(), result.end(), [](const ResolvedPackage& a, const ResolvedPackage& b) { return a.info.name < b.info.name; });

    // Lock file and mounts.
    Json lock = Json::object();
    Json deps = Json::object();
    Json mounts = Json::object();
    for (auto& r : result) {
        Json d = Json::object();
        d["version"] = r.info.version;
        d["depth"] = r.depth;
        d["source"] = r.source == PackageSource::Git ? "git" : r.source == PackageSource::Local ? "local" : r.source == PackageSource::Embedded ? "embedded"
                    : r.source == PackageSource::Archive ? "archive" : r.source == PackageSource::Builtin ? "builtin" : "registry";
        d["spec"] = r.spec;
        if (!r.registry.empty()) d["registry"] = r.registry;
        if (!r.gitHash.empty()) d["hash"] = r.gitHash;
        Json dd = Json::object();
        for (auto& [k, v] : r.info.dependencies) dd[k] = v;
        d["dependencies"] = dd;
        deps[r.info.name] = d;
        mounts[r.info.name] = Narrow(r.dir.generic_wstring());
    }
    lock["dependencies"] = deps;
    WriteTextFile(root_ / "Packages" / "packages-lock.json", lock.dump(2) + "\n");
    WriteTextFile(CacheDir() / "mounts.json", mounts.dump(2) + "\n");
    resolved_ = std::move(result);
    ++generation_;
    if (applyMounts) AssetDatabase::Get().SetPackageMounts(Mounts());
    return true;
}

// ------------------------------------------------------------------ samples and documents
std::string PackageManager::ImportSample(const std::string& name, int index) {
    const ResolvedPackage* p = Find(name);
    if (!p || index < 0 || index >= (int)p->info.samples.size()) return {};
    const PackageSample& s = p->info.samples[index];
    fs::path src = p->dir / Widen(s.path);
    std::error_code ec;
    if (!fs::is_directory(src, ec)) return {};
    std::string rel = "Assets/Samples/" + p->info.displayName + "/" + p->info.version + "/" + s.displayName;
    fs::path dst = root_ / Widen(rel);
    fs::create_directories(dst, ec);
    for (auto it = fs::recursive_directory_iterator(src, ec); it != fs::recursive_directory_iterator(); it.increment(ec)) {
        fs::path to = dst / fs::relative(it->path(), src, ec);
        if (it->is_directory(ec)) { fs::create_directories(to, ec); continue; }
        if (it->path().extension() == ".meta") continue;   // fresh GUIDs: a sample may be imported more than once
        fs::copy_file(it->path(), to, fs::copy_options::overwrite_existing, ec);
    }
    return rel;
}

std::string PackageManager::ReadChangelog(const std::string& name) const {
    const ResolvedPackage* p = Find(name);
    std::string text;
    if (p) ReadTextFile(p->dir / "CHANGELOG.md", text);
    return text;
}

}  // namespace prism
