#include "prism/DirectoryWatcher.h"

#ifdef _WIN32
#include <windows.h>
#else
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <sys/eventfd.h>
#include <sys/inotify.h>
#include <unistd.h>

#include <cerrno>
#include <map>
#endif

namespace prism {

#ifdef _WIN32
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

#else  // inotify

namespace {
constexpr uint32_t kMask = IN_CREATE | IN_DELETE | IN_CLOSE_WRITE | IN_MODIFY | IN_MOVED_FROM | IN_MOVED_TO | IN_DELETE_SELF | IN_MOVE_SELF;
}

bool DirectoryWatcher::Watch(const std::vector<fs::path>& dirs) {
    Stop();
    std::vector<fs::path> opened;
    for (const fs::path& d : dirs) {
        std::error_code ec;
        if (fs::is_directory(d, ec)) opened.push_back(d);
    }
    if (opened.empty()) return false;
    int ev = eventfd(0, EFD_CLOEXEC);
    if (ev < 0) return false;
    stopEvent_ = (void*)(intptr_t)(ev + 1);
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
    if (stopEvent_) {
        int ev = (int)(intptr_t)stopEvent_ - 1;
        if (thread_.joinable()) {
            uint64_t one = 1;
            ssize_t w = write(ev, &one, sizeof(one));
            (void)w;
            thread_.join();
        }
        close(ev);
        stopEvent_ = nullptr;
    } else if (thread_.joinable()) {
        thread_.join();
    }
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
    int in = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    auto lose = [this] {
        std::lock_guard<std::mutex> lock(mutex_);
        lost_ = true;
    };
    if (in < 0) { lose(); active_ = false; return; }

    // inotify is not recursive: every folder gets its own watch, new folders are added as they appear.
    std::map<int, fs::path> byWd;
    auto addTree = [&](const fs::path& root) {
        auto addOne = [&](const fs::path& d) {
            int wd = inotify_add_watch(in, d.c_str(), kMask);
            if (wd >= 0) byWd[wd] = d;
            else lose();   // out of watches (fs.inotify.max_user_watches) or the folder went away
        };
        addOne(root);
        std::error_code ec;
        for (auto it = fs::recursive_directory_iterator(root, fs::directory_options::skip_permission_denied, ec);
             it != fs::recursive_directory_iterator(); it.increment(ec)) {
            if (ec) break;
            if (it->is_directory(ec)) addOne(it->path());
        }
    };
    for (const fs::path& r : roots) addTree(r);
    if (byWd.empty()) lose();

    int stopFd = (int)(intptr_t)stopEvent_ - 1;
    alignas(inotify_event) char buf[64 * 1024];
    while (active_) {
        pollfd fds[2] = {{stopFd, POLLIN, 0}, {in, POLLIN, 0}};
        int pr = poll(fds, 2, -1);
        if (pr < 0) { if (errno == EINTR) continue; break; }
        if (fds[0].revents) break;
        if (!(fds[1].revents & POLLIN)) continue;
        std::vector<fs::path> batch;
        for (;;) {
            ssize_t n = read(in, buf, sizeof(buf));
            if (n <= 0) break;
            for (char* p = buf; p < buf + n;) {
                auto* e = reinterpret_cast<inotify_event*>(p);
                p += sizeof(inotify_event) + e->len;
                if (e->mask & IN_Q_OVERFLOW) { lose(); continue; }
                auto it = byWd.find(e->wd);
                if (it == byWd.end()) continue;
                fs::path base = it->second;
                fs::path full = e->len ? base / e->name : base;
                if (e->mask & IN_IGNORED) { byWd.erase(it); continue; }
                if ((e->mask & IN_DELETE_SELF) || (e->mask & IN_MOVE_SELF)) {
                    // A watched folder itself went away: the caller rescans.
                    lose();
                    continue;
                }
                batch.push_back(full);
                if ((e->mask & (IN_CREATE | IN_MOVED_TO)) && (e->mask & IN_ISDIR)) {
                    addTree(full);   // files may have landed in it before the watch existed: report them too
                    std::error_code ec;
                    for (auto f = fs::recursive_directory_iterator(full, fs::directory_options::skip_permission_denied, ec);
                         f != fs::recursive_directory_iterator(); f.increment(ec)) {
                        if (ec) break;
                        batch.push_back(f->path());
                    }
                }
            }
        }
        if (!batch.empty()) {
            std::lock_guard<std::mutex> lock(mutex_);
            for (auto& p : batch) changes_.push_back(std::move(p));
        }
    }
    close(in);
    active_ = false;
}
#endif  // _WIN32

}  // namespace prism
