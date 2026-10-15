#include "prism/DirectoryWatcher.h"

#include <windows.h>

namespace prism {

namespace {
struct WatchedDir {
    fs::path root;
    HANDLE handle = INVALID_HANDLE_VALUE;
    HANDLE event = nullptr;
    OVERLAPPED ov{};
    alignas(DWORD) uint8_t buffer[64 * 1024];
};

constexpr DWORD kFilter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;

bool Issue(WatchedDir& d) {
    ResetEvent(d.event);
    d.ov = {};
    d.ov.hEvent = d.event;
    return ReadDirectoryChangesW(d.handle, d.buffer, sizeof(d.buffer), TRUE, kFilter, nullptr, &d.ov, nullptr) != 0;
}
}  // namespace

bool DirectoryWatcher::Watch(const std::vector<fs::path>& dirs) {
    Stop();
    std::vector<fs::path> opened;
    for (const fs::path& d : dirs) {
        std::error_code ec;
        if (fs::is_directory(d, ec)) opened.push_back(d);
    }
    if (opened.empty() || opened.size() > MAXIMUM_WAIT_OBJECTS - 1) return false;
    stopEvent_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!stopEvent_) return false;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        changes_.clear();
        lost_ = false;
    }
    watched_ = opened;
    active_ = true;
    thread_ = std::thread([this, opened] { Run(opened); });
    return true;
}

void DirectoryWatcher::Stop() {
    if (thread_.joinable()) {
        SetEvent((HANDLE)stopEvent_);
        thread_.join();
    }
    if (stopEvent_) { CloseHandle((HANDLE)stopEvent_); stopEvent_ = nullptr; }
    active_ = false;
    watched_.clear();
}

bool DirectoryWatcher::TakeChanges(std::vector<fs::path>& out) {
    std::lock_guard<std::mutex> lock(mutex_);
    for (auto& p : changes_) out.push_back(std::move(p));
    changes_.clear();
    bool ok = !lost_;
    lost_ = false;
    return ok;
}

void DirectoryWatcher::Run(std::vector<fs::path> roots) {
    std::vector<std::unique_ptr<WatchedDir>> dirs;
    for (const fs::path& r : roots) {
        auto d = std::make_unique<WatchedDir>();
        d->root = r;
        d->handle = CreateFileW(r.c_str(), FILE_LIST_DIRECTORY, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, nullptr);
        if (d->handle == INVALID_HANDLE_VALUE) continue;
        d->event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!d->event || !Issue(*d)) {
            if (d->event) CloseHandle(d->event);
            CloseHandle(d->handle);
            continue;
        }
        dirs.push_back(std::move(d));
    }
    auto lose = [this] {
        std::lock_guard<std::mutex> lock(mutex_);
        lost_ = true;
    };
    if (dirs.size() != roots.size()) lose();   // a folder that cannot be watched is rescanned by the caller
    if (dirs.empty()) active_ = false;

    std::vector<HANDLE> waits;
    while (active_) {
        waits.clear();
        waits.push_back((HANDLE)stopEvent_);
        for (auto& d : dirs) waits.push_back(d->event);
        DWORD r = WaitForMultipleObjects((DWORD)waits.size(), waits.data(), FALSE, INFINITE);
        if (r == WAIT_OBJECT_0 || r == WAIT_FAILED) break;
        size_t i = r - WAIT_OBJECT_0 - 1;
        if (i >= dirs.size()) continue;
        WatchedDir& d = *dirs[i];
        DWORD bytes = 0;
        if (!GetOverlappedResult(d.handle, &d.ov, &bytes, FALSE)) {
            lose();   // the folder was deleted or the volume went away
            CloseHandle(d.event);
            CloseHandle(d.handle);
            dirs.erase(dirs.begin() + (std::ptrdiff_t)i);
            if (dirs.empty()) break;
            continue;
        }
        if (bytes == 0) {
            lose();   // more changes than the buffer holds
        } else {
            std::vector<fs::path> batch;
            for (DWORD off = 0;;) {
                auto* info = (const FILE_NOTIFY_INFORMATION*)(d.buffer + off);
                batch.push_back(d.root / std::wstring(info->FileName, info->FileNameLength / sizeof(WCHAR)));
                if (!info->NextEntryOffset) break;
                off += info->NextEntryOffset;
            }
            std::lock_guard<std::mutex> lock(mutex_);
            for (auto& p : batch) changes_.push_back(std::move(p));
        }
        if (!Issue(d)) lose();
    }
    for (auto& d : dirs) {
        CancelIoEx(d->handle, &d->ov);
        DWORD bytes = 0;
        GetOverlappedResult(d->handle, &d->ov, &bytes, TRUE);   // the buffer must outlive the pending read
        CloseHandle(d->event);
        CloseHandle(d->handle);
    }
    active_ = false;
}

}  // namespace prism
