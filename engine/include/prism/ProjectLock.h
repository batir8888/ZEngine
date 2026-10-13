// Prism Engine — exclusive lock that stops two editors from opening the same project (FR-PRJ-05).
#pragma once

#include "prism/Core.h"

namespace prism {

// Held for as long as the object lives. The lock file `Temp/EditorLock` is opened exclusively for writing and
// deleted on close, so a crashed editor never leaves a stale lock behind (the OS closes the handle).
class ProjectLock {
public:
    ProjectLock() = default;
    ProjectLock(const ProjectLock&) = delete;
    ProjectLock& operator=(const ProjectLock&) = delete;
    ~ProjectLock() { Release(); }

    // Returns false when another process (or another lock object) already holds the project.
    // `ownerPid` receives the holder's process id when it can be read (0 otherwise).
    bool Acquire(const fs::path& projectRoot, uint32_t* ownerPid = nullptr);
    void Release();
    bool Held() const { return handle_ != nullptr; }

    // Brings a top-level window of the given process to the foreground (used to point at the other editor).
    static bool ActivateProcessWindow(uint32_t pid);

private:
    void* handle_ = nullptr;
};

}  // namespace prism
