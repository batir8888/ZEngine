#include "prism/ProjectLock.h"

#include <cstdlib>

#ifdef _WIN32
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>
#endif

namespace prism {

#ifndef _WIN32
// An flock() on Temp/EditorLock: the kernel drops it when the process dies, so a crash leaves no stale lock.
// handle_ holds fd + 1 (null means not held).
bool ProjectLock::Acquire(const fs::path& projectRoot, uint32_t* ownerPid) {
    if (ownerPid) *ownerPid = 0;
    Release();
    std::error_code ec;
    fs::path dir = projectRoot / "Temp";
    fs::create_directories(dir, ec);
    fs::path file = dir / "EditorLock";
    int fd = open(file.c_str(), O_RDWR | O_CREAT | O_CLOEXEC, 0644);
    if (fd < 0) return false;
    if (flock(fd, LOCK_EX | LOCK_NB) != 0) {
        if (ownerPid) {
            char buf[32] = {};
            ssize_t n = pread(fd, buf, sizeof(buf) - 1, 0);
            if (n > 0) *ownerPid = (uint32_t)std::strtoul(buf, nullptr, 10);
        }
        close(fd);
        return false;
    }
    std::string pid = std::to_string(getpid());
    if (ftruncate(fd, 0) == 0) { ssize_t w = pwrite(fd, pid.data(), pid.size(), 0); (void)w; }
    handle_ = (void*)(intptr_t)(fd + 1);
    return true;
}

void ProjectLock::Release() {
    if (!handle_) return;
    int fd = (int)(intptr_t)handle_ - 1;
    handle_ = nullptr;
    close(fd);   // drops the flock; the (empty-meaning) file stays and is reused by the next Acquire
}

// There is no portable way to raise another application's window on Linux (Wayland forbids it by design).
bool ProjectLock::ActivateProcessWindow(uint32_t) { return false; }
#else

bool ProjectLock::Acquire(const fs::path& projectRoot, uint32_t* ownerPid) {
    if (ownerPid) *ownerPid = 0;
    Release();
    std::error_code ec;
    fs::path dir = projectRoot / "Temp";
    fs::create_directories(dir, ec);
    fs::path file = dir / "EditorLock";

    // Readers may peek at the owner's pid; nobody else may open the file for writing.
    HANDLE h = CreateFileW(file.c_str(), GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                           FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE, nullptr);
    if (h == INVALID_HANDLE_VALUE) {
        if (ownerPid) {
            HANDLE r = CreateFileW(file.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                                   OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (r != INVALID_HANDLE_VALUE) {
                char buf[32] = {};
                DWORD read = 0;
                if (ReadFile(r, buf, sizeof(buf) - 1, &read, nullptr)) *ownerPid = (uint32_t)std::strtoul(buf, nullptr, 10);
                CloseHandle(r);
            }
        }
        return false;
    }
    std::string pid = std::to_string(GetCurrentProcessId());
    DWORD written = 0;
    SetEndOfFile(h);
    WriteFile(h, pid.data(), (DWORD)pid.size(), &written, nullptr);
    FlushFileBuffers(h);
    handle_ = h;
    return true;
}

void ProjectLock::Release() {
    if (handle_) CloseHandle((HANDLE)handle_);
    handle_ = nullptr;
}

bool ProjectLock::ActivateProcessWindow(uint32_t pid) {
    if (!pid) return false;
    struct Ctx { DWORD pid; HWND found; } ctx{pid, nullptr};
    EnumWindows(
        [](HWND w, LPARAM lp) -> BOOL {
            auto* c = reinterpret_cast<Ctx*>(lp);
            DWORD p = 0;
            GetWindowThreadProcessId(w, &p);
            if (p == c->pid && IsWindowVisible(w) && GetWindow(w, GW_OWNER) == nullptr) { c->found = w; return FALSE; }
            return TRUE;
        },
        reinterpret_cast<LPARAM>(&ctx));
    if (!ctx.found) return false;
    if (IsIconic(ctx.found)) ShowWindow(ctx.found, SW_RESTORE);
    return SetForegroundWindow(ctx.found) != 0;
}
#endif  // _WIN32

}  // namespace prism
