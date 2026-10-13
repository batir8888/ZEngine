// Package manager smoke test: registries (offline cache, scoped), local folders, archives, Git, embedded packages,
// transitive resolution, pins, errors, mounts in the asset database, samples and undo.
#include <cstdio>

#include "prism/Assets.h"
#include "prism/Packages.h"
#include "prism/Vcs.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static void Pkg(const fs::path& dir, const std::string& json) {
    std::error_code ec;
    fs::create_directories(dir, ec);
    WriteTextFile(dir / "package.json", json);
}

static void PrintErrors(const std::vector<std::string>& errors) {
    for (auto& e : errors) std::printf("  error: %s\n", e.c_str());
}

static void RemoveAll(const fs::path& dir) {
    std::error_code ec;
    for (auto& e : fs::recursive_directory_iterator(dir, ec)) fs::permissions(e.path(), fs::perms::owner_write, fs::perm_options::add, ec);
    fs::remove_all(dir, ec);
}

int main() {
    fs::path work = fs::current_path() / "packages_smoke";
    std::error_code ec;
    RemoveAll(work);
    fs::path project = work / "Project";
    fs::create_directories(project / "Assets", ec);
    fs::create_directories(project / "Packages", ec);
    fs::path builtin = fs::current_path() / "packages";
    CHECK(fs::exists(builtin / "com.prism.motion" / "1.1.0" / "package.json"));

    CHECK(CompareSemVer("1.2.0", "1.10.0") < 0 && CompareSemVer("2.0.0", "2.0.0-preview.1") > 0 && CompareSemVer("1.0", "1.0.0") == 0);

    // A scoped registry for com.acme.*, and a default registry that also (wrongly) offers com.acme.tools.
    fs::path acme = work / "AcmeRegistry", other = work / "OtherRegistry";
    Pkg(acme / "tools-2.0.0", R"({"name":"com.acme.tools","version":"2.0.0","displayName":"Acme Tools"})");
    Pkg(other / "tools-3.0.0", R"({"name":"com.acme.tools","version":"3.0.0"})");
    Pkg(other / "future", R"({"name":"com.other.future","version":"1.0.0","prism":"99.0.0"})");
    // A local package that needs a newer com.prism.motion than debug-gizmos does.
    Pkg(work / "Local" / "com.local.thing", R"({"name":"com.local.thing","version":"0.1.0","dependencies":{"com.prism.motion":"1.1.0"}})");
    fs::create_directories(work / "Local" / "com.local.thing" / "Runtime", ec);
    WriteTextFile(work / "Local" / "com.local.thing" / "Runtime" / "Thing.cs", "public class Thing {}\n");
    // An archive.
    Pkg(work / "ArchiveSrc" / "package", R"({"name":"com.zip.pkg","version":"1.0.0"})");
    VcsResult tar = RunProcess("tar", {"-a", "-c", "-f", Narrow((work / "zip-pkg.zip").wstring()), "-C", Narrow((work / "ArchiveSrc").wstring()), "package"}, {});
    CHECK(tar.ok);
    // A Git repository with a tag.
    fs::path repo = work / "gitpkg.git";
    Pkg(repo, R"({"name":"com.git.pkg","version":"0.3.0"})");
    bool haveGit = Vcs::Find("Git") && Vcs::Find("Git")->Available();
    if (haveGit) {
        RunProcess("git", {"init", "-q"}, repo);
        RunProcess("git", {"config", "user.name", "Prism Test"}, repo);
        RunProcess("git", {"config", "user.email", "test@prism.invalid"}, repo);
        RunProcess("git", {"config", "commit.gpgsign", "false"}, repo);
        RunProcess("git", {"add", "-A"}, repo);
        CHECK(RunProcess("git", {"commit", "-q", "-m", "v0.3.0"}, repo).ok);
        RunProcess("git", {"tag", "v0.3.0"}, repo);
    }
    // An embedded package.
    Pkg(project / "Packages" / "com.embedded.kit", R"({"name":"com.embedded.kit","version":"1.0.0"})");

    Json manifest = Json::object();
    manifest["dependencies"] = Json::object({
        {"com.prism.debug-gizmos", "1.0.0"},
        {"com.acme.tools", "2.0.0"},
        {"com.local.thing", "file:../../Local/com.local.thing"},
        {"com.zip.pkg", "file:../../zip-pkg.zip"},
    });
    if (haveGit) manifest["dependencies"]["com.git.pkg"] = "git+file:///" + Narrow(repo.generic_wstring()) + "#v0.3.0";
    manifest["scopedRegistries"] = Json::array({Json::object({{"name", "Acme"}, {"url", Narrow(acme.wstring())}, {"scopes", Json::array({"com.acme"})}})});
    manifest["registry"] = Narrow(other.wstring());

    auto& pm = PackageManager::Get();
    pm.SetProject(project, builtin);
    CHECK(pm.SaveManifest(manifest));
    std::vector<std::string> errors;
    bool ok = pm.Resolve(errors);
    PrintErrors(errors);
    CHECK(ok);
    auto* motion = pm.Find("com.prism.motion");
    CHECK(motion && motion->info.version == "1.1.0" && !motion->direct && motion->depth == 1);   // highest request wins
    CHECK(motion && motion->requiredBy.size() == 2);
    CHECK(motion && motion->source == PackageSource::Builtin);
    auto* acmeTools = pm.Find("com.acme.tools");
    CHECK(acmeTools && acmeTools->registry == "Acme" && acmeTools->info.version == "2.0.0");
    CHECK(pm.VersionsOf("com.acme.tools").size() == 1);   // the other registry may not serve the scope
    CHECK(pm.Find("com.local.thing") && pm.Find("com.local.thing")->source == PackageSource::Local);
    CHECK(pm.Find("com.zip.pkg") && pm.Find("com.zip.pkg")->source == PackageSource::Archive);
    CHECK(pm.Find("com.embedded.kit") && pm.Find("com.embedded.kit")->source == PackageSource::Embedded);
    if (haveGit) {
        auto* g = pm.Find("com.git.pkg");
        CHECK(g && g->source == PackageSource::Git && g->gitHash.size() == 40 && g->info.version == "0.3.0");
    }
    CHECK(pm.LatestVersion("com.prism.motion") == "1.1.0");
    CHECK(fs::exists(project / "Packages" / "packages-lock.json"));
    CHECK(pm.ReadChangelog("com.prism.motion").find("1.1.0") != std::string::npos);

    // The asset database sees package contents under Packages/<name>/ (but not Samples~).
    auto& db = AssetDatabase::Get();
    db.SetProjectRoot(project);
    db.Refresh();
    CHECK(db.FindByPath("Packages/com.prism.motion/Runtime/LookAtTarget.cs") != nullptr);
    CHECK(db.FindByPath("Packages/com.local.thing/Runtime/Thing.cs") != nullptr);
    CHECK(db.FindByPath("Packages/com.prism.motion") != nullptr && db.FindByPath("Packages") != nullptr);
    bool anySample = false;
    for (auto& r : db.All()) if (r.path.find("Samples~") != std::string::npos) anySample = true;
    CHECK(!anySample);
    CHECK(fs::exists(db.AbsolutePath("Packages/com.prism.motion/package.json")));
    CHECK(db.PackageOf("Packages/com.prism.motion/Runtime/Orbit.cs") == "com.prism.motion");

    // Samples are copied into Assets.
    std::string sample = pm.ImportSample("com.prism.motion", 0);
    CHECK(sample == "Assets/Samples/Motion Helpers/1.1.0/Orbiting Lights");
    CHECK(fs::exists(project / "Assets" / "Samples" / "Motion Helpers" / "1.1.0" / "Orbiting Lights" / "OrbitingLightsSetup.cs"));

    // A direct pin wins over what dependencies ask for.
    CHECK(pm.AddDependency("com.prism.motion", "1.0.0"));
    CHECK(pm.Resolve(errors));
    CHECK(pm.Find("com.prism.motion") && pm.Find("com.prism.motion")->info.version == "1.0.0" && pm.Find("com.prism.motion")->direct);

    // Errors keep the previous resolution: unknown version, incompatible editor version.
    CHECK(pm.AddDependency("com.prism.motion", "5.0.0"));
    CHECK(!pm.Resolve(errors) && !errors.empty() && errors[0].find("5.0.0") != std::string::npos);
    CHECK(pm.Find("com.prism.motion") && pm.Find("com.prism.motion")->info.version == "1.0.0");
    CHECK(pm.UndoLastChange());
    CHECK(pm.Manifest()["dependencies"]["com.prism.motion"] == "1.0.0");
    CHECK(pm.AddDependency("com.other.future", "1.0.0"));
    CHECK(!pm.Resolve(errors));
    bool mentions = false;
    for (auto& e : errors) if (e.find("requires Prism 99.0.0") != std::string::npos) mentions = true;
    CHECK(mentions);
    CHECK(pm.RemoveDependency("com.other.future"));

    // Removing a dependency drops the packages only it needed.
    CHECK(pm.RemoveDependency("com.prism.debug-gizmos"));
    CHECK(pm.Resolve(errors));
    CHECK(!pm.Find("com.prism.debug-gizmos") && pm.Find("com.prism.motion"));
    db.Refresh();
    CHECK(db.FindByPath("Packages/com.prism.debug-gizmos") == nullptr);

    // Mounts are readable without the manager (player builds, the script compiler).
    auto mounts = PackageManager::ReadMounts(project);
    CHECK(mounts.size() == pm.Resolved().size());

    db.SetProjectRoot({});
    RemoveAll(work);
    if (g_failures == 0) std::printf("packages smoke test: OK\n");
    else std::printf("packages smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
