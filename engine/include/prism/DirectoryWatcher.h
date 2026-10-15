// Prism Engine — directory change notifications (ReadDirectoryChangesW on a background thread).
//
//   DirectoryWatcher w;
//   w.Watch({assetsDir, packageDir});
//   std::vector<fs::path> changed;
//   if (!w.TakeChanges(changed)) RescanEverything();   // events were lost
//   else for (auto& p : changed) ...                    // absolute paths, files and folders
#pragma once

#include <atomic>
#include <mutex>
#include <thread>

#include "prism/Core.h"

namespace prism {

class DirectoryWatcher {
public:
    DirectoryWatcher() = default;
    DirectoryWatcher(const DirectoryWatcher&) = delete;
    DirectoryWatcher& operator=(const DirectoryWatcher&) = delete;
    ~DirectoryWatcher() { Stop(); }

    // Watches `dirs` recursively (replacing what was watched before). False when none of them could be opened.
    bool Watch(const std::vector<fs::path>& dirs);
    void Stop();
    bool Active() const { return active_; }
    const std::vector<fs::path>& Watched() const { return watched_; }

    // Moves the paths changed since the last call into `out` (created, deleted, renamed or written; duplicates
    // possible). Returns false when changes may have been missed (buffer overflow, a watched folder went away):
    // the caller should then rescan everything.
    bool TakeChanges(std::vector<fs::path>& out);

private:
    void Run(std::vector<fs::path> dirs);

    std::thread thread_;
    void* stopEvent_ = nullptr;
    std::mutex mutex_;
    std::vector<fs::path> changes_, watched_;
    bool lost_ = false;
    std::atomic<bool> active_{false};
};

}  // namespace prism
