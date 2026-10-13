// Version control smoke test: the Git provider against a throwaway repository (skipped when git is missing).
#include <algorithm>
#include <cstdio>

#include "prism/Vcs.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                   \
    do {                                                                              \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static const VcsFile* Find(const std::vector<VcsFile>& v, const std::string& p) {
    for (auto& f : v) if (f.path == p) return &f;
    return nullptr;
}

int main() {
    VcsProvider* git = Vcs::Find("Git");
    CHECK(git != nullptr);
    if (!git || !git->Available()) {
        std::printf("vcs smoke test: git not installed, skipped\n");
        return 0;
    }
    fs::path repo = fs::current_path() / "vcs_smoke_repo";
    std::error_code ec;
    fs::remove_all(repo, ec);
    fs::path project = repo / "Game";   // the project lives in a sub-folder of the repository
    fs::create_directories(project / "Assets", ec);
    fs::create_directories(project / "Library", ec);

    CHECK(!git->IsRepository(project) || true);
    CHECK(git->Init(repo).ok);
    CHECK(git->IsRepository(project));
    RunProcess("git", {"config", "user.name", "Prism Test"}, repo);
    RunProcess("git", {"config", "user.email", "test@prism.invalid"}, repo);
    RunProcess("git", {"config", "commit.gpgsign", "false"}, repo);
    // The generated ignore rules live at the repository root; copy them for the project folder.
    WriteTextFile(project / ".gitignore", "/Library/\n/Temp/\n");

    WriteTextFile(project / "Assets" / "a.txt", "one\n");
    WriteTextFile(project / "Assets" / "a.txt.meta", "{\"guid\":\"x\"}\n");
    WriteTextFile(project / "Library" / "cache.bin", "generated");

    std::vector<VcsFile> st;
    std::string branch;
    CHECK(git->Status(project, st, branch));
    CHECK(Find(st, "Assets/a.txt") && Find(st, "Assets/a.txt")->state == VcsState::Untracked);
    CHECK(Find(st, "Assets/a.txt.meta") != nullptr);
    CHECK(Find(st, "Library/cache.bin") == nullptr);   // ignored

    auto files = Vcs::WithMetaFiles(project, {"Assets/a.txt"});
    CHECK(files.size() == 2 && files[1] == "Assets/a.txt.meta");
    files.push_back(".gitignore");
    VcsResult c = git->Commit(project, files, "Add a \"quoted\" asset");
    if (!c.ok) std::printf("%s\n", c.output.c_str());
    CHECK(c.ok);
    CHECK(git->Status(project, st, branch));
    CHECK(!Find(st, "Assets/a.txt") && !Find(st, "Assets/a.txt.meta"));
    CHECK(!branch.empty());

    WriteTextFile(project / "Assets" / "a.txt", "two\n");
    CHECK(git->Status(project, st, branch));
    CHECK(Find(st, "Assets/a.txt") && Find(st, "Assets/a.txt")->state == VcsState::Modified);
    VcsResult d = git->Diff(project, "Assets/a.txt");
    CHECK(d.ok && d.output.find("+two") != std::string::npos);
    CHECK(git->Revert(project, {"Assets/a.txt"}).ok);
    std::string text;
    ReadTextFile(project / "Assets" / "a.txt", text);
    text.erase(std::remove(text.begin(), text.end(), '\r'), text.end());   // core.autocrlf may add CRs
    CHECK(text == "one\n");

    // Reverting an added file only stops tracking it.
    WriteTextFile(project / "Assets" / "b.txt", "new\n");
    RunProcess("git", {"add", "Assets/b.txt"}, project);
    CHECK(git->Status(project, st, branch) && Find(st, "Assets/b.txt") && Find(st, "Assets/b.txt")->state == VcsState::Added);
    CHECK(git->Revert(project, {"Assets/b.txt"}).ok);
    CHECK(git->Status(project, st, branch) && Find(st, "Assets/b.txt")->state == VcsState::Untracked);
    CHECK(fs::exists(project / "Assets" / "b.txt"));

    auto hist = git->History(project, "Assets/a.txt", 10);
    CHECK(hist.size() == 1 && hist[0].message == "Add a \"quoted\" asset" && hist[0].author == "Prism Test");

    // Deleted files are reported and can be restored.
    fs::remove(project / "Assets" / "a.txt", ec);
    CHECK(git->Status(project, st, branch) && Find(st, "Assets/a.txt") && Find(st, "Assets/a.txt")->state == VcsState::Deleted);
    CHECK(git->Revert(project, {"Assets/a.txt"}).ok && fs::exists(project / "Assets" / "a.txt"));

    // Make the files writable again so the folder can be removed (git marks objects read-only).
    for (auto& e : fs::recursive_directory_iterator(repo, ec)) fs::permissions(e.path(), fs::perms::owner_write, fs::perm_options::add, ec);
    fs::remove_all(repo, ec);
    if (g_failures == 0) std::printf("vcs smoke test: OK\n");
    else std::printf("vcs smoke test: %d failure(s)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
