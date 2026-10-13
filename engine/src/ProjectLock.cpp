#include "prism/ProjectLock.h"

#include <windows.h>

#include <cstdlib>

namespace prism {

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

}  // namespace prism
