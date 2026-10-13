// Prism Engine — version control integration (FR-COL-02).
//
// Providers implement one VCS behind a common interface; the editor talks only to VcsProvider. Git is built in
// (it drives the `git` command line); further providers are added with Vcs::Register. Paths are relative to the
// project root with '/' separators. Operations on an asset also cover its .meta file.
#pragma once

#include <memory>
#include <string>
#include <vector>

#include "prism/Core.h"

namespace prism {

enum class VcsState : uint8_t { Unchanged, Modified, Added, Deleted, Renamed, Untracked, Conflicted };
const char* VcsStateName(VcsState s);

struct VcsFile {
    std::string path;      // project-relative
    VcsState state = VcsState::Unchanged;
    bool staged = false;
    std::string lockedBy;  // owner of a lock (empty: not locked)
};

struct VcsCommit {
    std::string hash, author, date, message;
};

struct VcsResult {
    bool ok = false;
    std::string output;    // tool output (errors included)
};

class VcsProvider {
public:
    virtual ~VcsProvider() = default;
    virtual const char* Name() const = 0;
    virtual bool Available() = 0;                       // the tool is installed
    virtual bool IsRepository(const fs::path& root) = 0;
    virtual VcsResult Init(const fs::path& root) = 0;   // new repository with ignore rules for Library/Temp/Logs/...
    virtual bool Status(const fs::path& root, std::vector<VcsFile>& out, std::string& branch) = 0;
    virtual VcsResult Commit(const fs::path& root, const std::vector<std::string>& files, const std::string& message) = 0;
    // Discards local changes (added files are only removed from version control, never deleted).
    virtual VcsResult Revert(const fs::path& root, const std::vector<std::string>& files) = 0;
    virtual VcsResult Pull(const fs::path& root) = 0;
    virtual VcsResult Push(const fs::path& root) = 0;
    virtual std::vector<VcsCommit> History(const fs::path& root, const std::string& path, int max) = 0;
    virtual VcsResult Diff(const fs::path& root, const std::string& path) = 0;
    // Exclusive locks (Git: Git LFS file locking, needs a remote that supports it).
    virtual bool SupportsLocking(const fs::path&) { return false; }
    virtual VcsResult Lock(const fs::path&, const std::vector<std::string>&, bool /*lock*/) { return {false, "Locking is not supported"}; }
    virtual bool Locks(const fs::path&, std::vector<VcsFile>&) { return false; }
};

class Vcs {
public:
    static void Register(std::unique_ptr<VcsProvider> provider);
    static std::vector<VcsProvider*> Providers();
    static VcsProvider* Find(const std::string& name);
    // Adds "<path>.meta" for every asset path that has one on disk (or in `known`), keeping the order.
    static std::vector<std::string> WithMetaFiles(const fs::path& root, const std::vector<std::string>& paths);
};

// Runs a program (searched on PATH) without a console window and collects stdout+stderr as UTF-8.
VcsResult RunProcess(const std::string& exe, const std::vector<std::string>& args, const fs::path& cwd, int timeoutMs = 120000);

}  // namespace prism
