#include "prism/Os.h"

#include <clocale>
#include <cstdlib>
#include <locale>
#include <thread>

#include "prism/WinCompat.h"

#ifdef _WIN32
#include <shellapi.h>
#else
#include <dlfcn.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
extern char** environ;
#endif

namespace prism::os {

#ifdef _WIN32

fs::path ExecutablePath() {
    wchar_t buf[MAX_PATH * 4];
    DWORD n = GetModuleFileNameW(nullptr, buf, (DWORD)std::size(buf));
    return fs::path(std::wstring(buf, n));
}

std::string GetEnv(const char* name) {
    wchar_t buf[2048];
    DWORD n = GetEnvironmentVariableW(Widen(name).c_str(), buf, (DWORD)std::size(buf));
    if (n == 0 || n >= std::size(buf)) return {};
    return Narrow(std::wstring_view(buf, n));
}

fs::path HomeDirectory() { return fs::path(Widen(GetEnv("USERPROFILE"))); }

uint64_t TickCountMs() { return GetTickCount64(); }

uint32_t ProcessId() { return GetCurrentProcessId(); }

bool OpenWithDefaultApp(const std::string& target) {
    return (INT_PTR)ShellExecuteW(nullptr, L"open", Widen(target).c_str(), nullptr, nullptr, SW_SHOWNORMAL) > 32;
}

bool RevealInFileManager(const fs::path& path) {
    std::wstring args = L"/select,\"" + path.wstring() + L"\"";
    return (INT_PTR)ShellExecuteW(nullptr, L"open", L"explorer.exe", args.c_str(), nullptr, SW_SHOWNORMAL) > 32;
}

bool SpawnDetached(const std::string& exe, const std::vector<std::string>& args) {
    auto quote = [](const std::wstring& a) {
        if (!a.empty() && a.find_first_of(L" \t\"") == std::wstring::npos) return a;
        std::wstring q = L"\"";
        for (wchar_t c : a) { if (c == L'"') q += L'\\'; q += c; }
        return q + L"\"";
    };
    std::wstring cmd = quote(Widen(exe));
    for (const std::string& a : args) cmd += L" " + quote(Widen(a));
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(nullptr, cmd.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return true;
}

void* LoadSharedLibrary(const fs::path& path) { return (void*)LoadLibraryW(path.c_str()); }
void* Symbol(void* library, const char* name) { return library ? (void*)GetProcAddress((HMODULE)library, name) : nullptr; }

#else

fs::path ExecutablePath() {
    char buf[PATH_MAX];
    ssize_t n = readlink("/proc/self/exe", buf, sizeof(buf) - 1);
    if (n <= 0) return {};
    return fs::path(std::string(buf, (size_t)n));
}

std::string GetEnv(const char* name) {
    const char* v = std::getenv(name);
    return v ? v : "";
}

fs::path HomeDirectory() { return fs::path(GetEnv("HOME")); }

uint64_t TickCountMs() {
    timespec ts{};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
}

uint32_t ProcessId() { return (uint32_t)getpid(); }

namespace {
}  // namespace

bool SpawnDetached(const std::string& exe, const std::vector<std::string>& args) {
    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);
    posix_spawn_file_actions_addopen(&fa, 1, "/dev/null", O_WRONLY, 0);
    posix_spawn_file_actions_addopen(&fa, 2, "/dev/null", O_WRONLY, 0);
    std::vector<std::string> store;
    store.push_back(exe);
    store.insert(store.end(), args.begin(), args.end());
    std::vector<char*> argv;
    for (auto& s : store) argv.push_back(s.data());
    argv.push_back(nullptr);
    pid_t pid = 0;
    int rc = posix_spawnp(&pid, exe.c_str(), &fa, nullptr, argv.data(), environ);
    posix_spawn_file_actions_destroy(&fa);
    if (rc != 0) return false;
    // Reap it in the background so no zombie is left behind.
    std::thread([pid] { int st = 0; waitpid(pid, &st, 0); }).detach();
    return true;
}

bool OpenWithDefaultApp(const std::string& target) { return SpawnDetached("xdg-open", {target}); }

bool RevealInFileManager(const fs::path& path) {
    // xdg-open has no "select this file"; the containing folder is the portable equivalent.
    std::error_code ec;
    fs::path dir = fs::is_directory(path, ec) ? path : path.parent_path();
    return SpawnDetached("xdg-open", {dir.string()});
}

void* LoadSharedLibrary(const fs::path& path) { return dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL); }
void* Symbol(void* library, const char* name) { return library ? dlsym(library, name) : nullptr; }

#endif

void InitLocale() {
#ifndef _WIN32
    for (const char* name : {"C.UTF-8", "en_US.UTF-8", "C.utf8", ""}) {
        try {
            std::locale::global(std::locale(name));
            std::setlocale(LC_ALL, name);
            return;
        } catch (...) {
        }
    }
#endif
}

int RunWideMain(int argc, char** argv, int (*fn)(int, wchar_t**)) {
    InitLocale();
    std::vector<std::wstring> wide;
    std::vector<wchar_t*> ptrs;
    wide.reserve((size_t)argc);
    for (int i = 0; i < argc; ++i) wide.push_back(Widen(argv[i]));
    for (auto& w : wide) ptrs.push_back(w.data());
    ptrs.push_back(nullptr);
    return fn(argc, ptrs.data());
}

}  // namespace prism::os
