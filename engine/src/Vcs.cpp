#include "prism/Vcs.h"

#include "prism/WinCompat.h"

#ifndef _WIN32
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>
extern char** environ;
#endif

#include <algorithm>
#include <mutex>
#include <thread>

namespace prism {

const char* VcsStateName(VcsState s) {
    switch (s) {
        case VcsState::Modified: return "Modified";
        case VcsState::Added: return "Added";
        case VcsState::Deleted: return "Deleted";
        case VcsState::Renamed: return "Renamed";
        case VcsState::Untracked: return "Untracked";
        case VcsState::Conflicted: return "Conflicted";
        default: return "Unchanged";
    }
}

// ------------------------------------------------------------------ processes
#ifdef _WIN32
namespace {

// Command-line quoting understood by CommandLineToArgvW / the MSVC runtime.
std::wstring QuoteArg(const std::wstring& a) {
    if (!a.empty() && a.find_first_of(L" \t\n\v\"") == std::wstring::npos) return a;
    std::wstring q = L"\"";
    for (size_t i = 0;; ++i) {
        size_t backslashes = 0;
        while (i < a.size() && a[i] == L'\\') { ++i; ++backslashes; }
        if (i == a.size()) { q.append(backslashes * 2, L'\\'); break; }
        if (a[i] == L'"') { q.append(backslashes * 2 + 1, L'\\'); q.push_back(L'"'); }
        else { q.append(backslashes, L'\\'); q.push_back(a[i]); }
    }
    q.push_back(L'"');
    return q;
}

}  // namespace

VcsResult RunProcess(const std::string& exe, const std::vector<std::string>& args, const fs::path& cwd, int timeoutMs) {
    VcsResult res;
    SECURITY_ATTRIBUTES sa{sizeof(sa), nullptr, TRUE};
    HANDLE readPipe = nullptr, writePipe = nullptr;
    if (!CreatePipe(&readPipe, &writePipe, &sa, 0)) { res.output = "CreatePipe failed"; return res; }
    SetHandleInformation(readPipe, HANDLE_FLAG_INHERIT, 0);
    HANDLE nul = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &sa, OPEN_EXISTING, 0, nullptr);

    std::wstring cmd = QuoteArg(Widen(exe));
    for (const std::string& a : args) cmd += L" " + QuoteArg(Widen(a));
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = nul;   // never wait for input (credential prompts fail instead of hanging)
    si.hStdOutput = writePipe;
    si.hStdError = writePipe;
    PROCESS_INFORMATION pi{};
    std::wstring dir = cwd.wstring();
    BOOL started = CreateProcessW(nullptr, cmd.data(), nullptr, nullptr, TRUE, CREATE_NO_WINDOW, nullptr,
                                  dir.empty() ? nullptr : dir.c_str(), &si, &pi);
    CloseHandle(writePipe);
    if (nul != INVALID_HANDLE_VALUE) CloseHandle(nul);
    if (!started) {
        CloseHandle(readPipe);
        res.output = "Could not start '" + exe + "'";
        return res;
    }
    std::string out;
    std::thread reader([&] {
        char buf[4096];
        DWORD n = 0;
        while (ReadFile(readPipe, buf, sizeof(buf), &n, nullptr) && n > 0) out.append(buf, n);
    });
    DWORD wait = WaitForSingleObject(pi.hProcess, timeoutMs < 0 ? INFINITE : (DWORD)timeoutMs);
    if (wait == WAIT_TIMEOUT) TerminateProcess(pi.hProcess, 1);
    reader.join();
    DWORD code = 1;
    GetExitCodeProcess(pi.hProcess, &code);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    CloseHandle(readPipe);
    res.ok = wait != WAIT_TIMEOUT && code == 0;
    res.output = std::move(out);
    if (wait == WAIT_TIMEOUT) res.output += "\n(timed out)";
    return res;
}
#else
// posix_spawn rather than fork: the editor is multi-threaded and a forked child may only call async-signal-safe code.
VcsResult RunProcess(const std::string& exe, const std::vector<std::string>& args, const fs::path& cwd, int timeoutMs) {
    VcsResult res;
    int fds[2];
    if (pipe2(fds, O_CLOEXEC) != 0) { res.output = "pipe failed"; return res; }

    posix_spawn_file_actions_t fa;
    posix_spawn_file_actions_init(&fa);
    posix_spawn_file_actions_addopen(&fa, 0, "/dev/null", O_RDONLY, 0);   // never wait for input
    posix_spawn_file_actions_adddup2(&fa, fds[1], 1);
    posix_spawn_file_actions_adddup2(&fa, fds[1], 2);
    std::string dir = cwd.string();
    if (!dir.empty()) posix_spawn_file_actions_addchdir_np(&fa, dir.c_str());

    std::vector<std::string> argStore;
    argStore.push_back(exe);
    for (const std::string& a : args) argStore.push_back(a);
    std::vector<char*> argv;
    for (std::string& a : argStore) argv.push_back(a.data());
    argv.push_back(nullptr);

    pid_t pid = 0;
    int rc = posix_spawnp(&pid, exe.c_str(), &fa, nullptr, argv.data(), environ);
    posix_spawn_file_actions_destroy(&fa);
    close(fds[1]);
    if (rc != 0) {
        close(fds[0]);
        res.output = "Could not start '" + exe + "'";
        return res;
    }

    std::string out;
    auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs < 0 ? 0 : timeoutMs);
    bool timedOut = false;
    for (;;) {
        int waitMs = -1;
        if (timeoutMs >= 0) {
            auto left = std::chrono::duration_cast<std::chrono::milliseconds>(deadline - std::chrono::steady_clock::now()).count();
            if (left <= 0) { timedOut = true; break; }
            waitMs = (int)std::min<long long>(left, 1000);
        }
        pollfd p{fds[0], POLLIN, 0};
        int pr = poll(&p, 1, waitMs);
        if (pr < 0) { if (errno == EINTR) continue; break; }
        if (pr == 0) continue;
        char buf[4096];
        ssize_t n = read(fds[0], buf, sizeof(buf));
        if (n > 0) out.append(buf, (size_t)n);
        else if (n == 0) break;            // every writer closed: the process ended
        else if (errno != EINTR) break;
    }
    close(fds[0]);
    if (timedOut) kill(pid, SIGKILL);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    res.ok = !timedOut && WIFEXITED(status) && WEXITSTATUS(status) == 0;
    res.output = std::move(out);
    if (timedOut) res.output += "\n(timed out)";
    return res;
}
#endif

// ------------------------------------------------------------------ git
namespace {

class GitProvider : public VcsProvider {
public:
    const char* Name() const override { return "Git"; }

    bool Available() override {
        if (available_ < 0) available_ = RunProcess("git", {"--version"}, {}, 10000).ok ? 1 : 0;
        return available_ == 1;
    }

    bool IsRepository(const fs::path& root) override {
        auto r = Git(root, {"rev-parse", "--is-inside-work-tree"});
        return r.ok && r.output.find("true") != std::string::npos;
    }

    VcsResult Init(const fs::path& root) override {
        VcsResult r = Git(root, {"init"});
        if (!r.ok) return r;
        fs::path ignore = root / ".gitignore";
        std::error_code ec;
        if (!fs::exists(ignore, ec)) {
            // Generated folders are rebuilt by the editor and never versioned (FR-PRJ-03).
            WriteTextFile(ignore, "/Library/\n/Temp/\n/Logs/\n/UserSettings/\n/Build/\n/obj/\n*.csproj\n*.sln\n*.slnx\n.vs/\n");
        }
        // Text assets keep LF line endings for clean diffs on every platform.
        fs::path attrs = root / ".gitattributes";
        if (!fs::exists(attrs, ec))
            WriteTextFile(attrs, "*.scene text eol=lf\n*.prefab text eol=lf\n*.mat text eol=lf\n*.meta text eol=lf\n*.json text eol=lf\n"
                                 "*.png binary\n*.jpg binary\n*.wav binary\n*.ogg binary\n*.glb binary\n*.fbx binary\n");
        return r;
    }

    bool Status(const fs::path& root, std::vector<VcsFile>& out, std::string& branch) override {
        out.clear();
        auto b = Git(root, {"rev-parse", "--abbrev-ref", "HEAD"});
        branch = b.ok ? Trim(b.output) : std::string("(no commits)");
        std::string prefix = Prefix(root);
        auto r = Git(root, {"status", "--porcelain=v1", "-z", "--untracked-files=all", "--", "."});
        if (!r.ok) return false;
        const std::string& s = r.output;
        size_t i = 0;
        while (i + 3 < s.size()) {
            size_t end = s.find('\0', i);
            if (end == std::string::npos) break;
            char x = s[i], y = s[i + 1];
            std::string path = s.substr(i + 3, end - i - 3);
            i = end + 1;
            if (x == 'R' || x == 'C') {   // rename: the original path follows
                size_t e2 = s.find('\0', i);
                i = e2 == std::string::npos ? s.size() : e2 + 1;
            }
            VcsFile f;
            if (path.rfind(prefix, 0) != 0) continue;
            f.path = path.substr(prefix.size());
            if (x == '?' && y == '?') f.state = VcsState::Untracked;
            else if (x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D')) f.state = VcsState::Conflicted;
            else if (x == 'R') f.state = VcsState::Renamed;
            else if (x == 'A') f.state = VcsState::Added;
            else if (x == 'D' || y == 'D') f.state = VcsState::Deleted;
            else f.state = VcsState::Modified;
            f.staged = x != ' ' && x != '?';
            out.push_back(std::move(f));
        }
        return true;
    }

    VcsResult Commit(const fs::path& root, const std::vector<std::string>& files, const std::string& message) override {
        if (files.empty()) return {false, "Nothing selected to commit"};
        if (Trim(Git(root, {"config", "user.name"}).output).empty() || Trim(Git(root, {"config", "user.email"}).output).empty())
            return {false, "Git does not know who you are: set user.name and user.email (git config --global user.name \"...\")"};
        std::vector<std::string> add = {"add", "-A", "--"};
        add.insert(add.end(), files.begin(), files.end());
        VcsResult r = Git(root, add);
        if (!r.ok) return r;
        std::vector<std::string> commit = {"commit", "-m", message, "--"};
        commit.insert(commit.end(), files.begin(), files.end());
        return Git(root, commit);
    }

    VcsResult Revert(const fs::path& root, const std::vector<std::string>& files) override {
        std::vector<VcsFile> st;
        std::string branch;
        Status(root, st, branch);
        std::vector<std::string> restore, unstage;
        for (const std::string& p : files) {
            auto it = std::find_if(st.begin(), st.end(), [&](const VcsFile& f) { return f.path == p; });
            if (it == st.end() || it->state == VcsState::Untracked) continue;   // nothing to go back to
            (it->state == VcsState::Added ? unstage : restore).push_back(p);
        }
        VcsResult total{true, ""};
        if (!restore.empty()) {
            std::vector<std::string> a = {"checkout", "HEAD", "--"};
            a.insert(a.end(), restore.begin(), restore.end());
            VcsResult r = Git(root, a);
            total.ok &= r.ok;
            total.output += r.output;
        }
        if (!unstage.empty()) {
            std::vector<std::string> a = {"rm", "--cached", "-q", "--"};
            a.insert(a.end(), unstage.begin(), unstage.end());
            VcsResult r = Git(root, a);
            total.ok &= r.ok;
            total.output += r.output;
        }
        return total;
    }

    VcsResult Pull(const fs::path& root) override { return Git(root, {"pull", "--ff-only"}, 300000); }
    VcsResult Push(const fs::path& root) override { return Git(root, {"push"}, 300000); }

    std::vector<VcsCommit> History(const fs::path& root, const std::string& path, int max) override {
        std::vector<VcsCommit> out;
        std::vector<std::string> a = {"-c", "i18n.logOutputEncoding=UTF-8", "log", "-n", std::to_string(max), "--date=short",
                                      "--format=%h%x1f%an%x1f%ad%x1f%s%x1e"};
        if (!path.empty()) { a.push_back("--"); a.push_back(path); }
        auto r = Git(root, a);
        if (!r.ok) return out;
        size_t i = 0;
        while (i < r.output.size()) {
            size_t end = r.output.find('\x1e', i);
            if (end == std::string::npos) break;
            std::string rec = r.output.substr(i, end - i);
            i = end + 1;
            while (!rec.empty() && (rec[0] == '\n' || rec[0] == '\r')) rec.erase(0, 1);
            std::vector<std::string> parts;
            size_t s = 0, f;
            while ((f = rec.find('\x1f', s)) != std::string::npos) { parts.push_back(rec.substr(s, f - s)); s = f + 1; }
            parts.push_back(rec.substr(s));
            if (parts.size() < 4) continue;
            out.push_back({parts[0], parts[1], parts[2], parts[3]});
        }
        return out;
    }

    VcsResult Diff(const fs::path& root, const std::string& path) override {
        return Git(root, {"--no-pager", "diff", "HEAD", "--", path});
    }

    bool SupportsLocking(const fs::path& root) override {
        if (lfs_ < 0) lfs_ = Git(root, {"lfs", "version"}).ok ? 1 : 0;
        return lfs_ == 1 && !Trim(Git(root, {"remote"}).output).empty();
    }

    VcsResult Lock(const fs::path& root, const std::vector<std::string>& files, bool lock) override {
        VcsResult total{true, ""};
        for (const std::string& p : files) {
            VcsResult r = Git(root, {"lfs", lock ? "lock" : "unlock", p}, 60000);
            total.ok &= r.ok;
            total.output += r.output;
        }
        return total;
    }

    bool Locks(const fs::path& root, std::vector<VcsFile>& out) override {
        auto r = Git(root, {"lfs", "locks", "--json"}, 60000);
        if (!r.ok) return false;
        Json j = Json::parse(r.output, nullptr, false);
        if (!j.is_array()) return false;
        std::string prefix = Prefix(root);
        for (auto& l : j) {
            std::string p = l.value("path", std::string());
            if (p.rfind(prefix, 0) != 0) continue;
            VcsFile f;
            f.path = p.substr(prefix.size());
            f.lockedBy = l.contains("owner") ? l["owner"].value("name", std::string("?")) : std::string("?");
            out.push_back(f);
        }
        return true;
    }

private:
    int available_ = -1, lfs_ = -1;

    static std::string Trim(std::string s) {
        while (!s.empty() && (s.back() == '\n' || s.back() == '\r' || s.back() == ' ')) s.pop_back();
        return s;
    }
    VcsResult Git(const fs::path& root, std::vector<std::string> args, int timeoutMs = 60000) {
        // Never page, never ask for credentials interactively.
        args.insert(args.begin(), {"-c", "core.quotepath=off", "-c", "credential.interactive=never", "-c", "core.safecrlf=false"});
        return RunProcess("git", args, root, timeoutMs);
    }
    // The project folder relative to the repository top (git reports paths from there).
    std::string Prefix(const fs::path& root) {
        auto r = Git(root, {"rev-parse", "--show-prefix"});
        return r.ok ? Trim(r.output) : std::string();
    }
};

std::mutex g_vcsMutex;
std::vector<std::unique_ptr<VcsProvider>>& Registry() {
    static std::vector<std::unique_ptr<VcsProvider>> r = [] {
        std::vector<std::unique_ptr<VcsProvider>> v;
        v.push_back(std::make_unique<GitProvider>());
        return v;
    }();
    return r;
}

}  // namespace

void Vcs::Register(std::unique_ptr<VcsProvider> provider) {
    std::lock_guard lock(g_vcsMutex);
    Registry().push_back(std::move(provider));
}

std::vector<VcsProvider*> Vcs::Providers() {
    std::lock_guard lock(g_vcsMutex);
    std::vector<VcsProvider*> v;
    for (auto& p : Registry()) v.push_back(p.get());
    return v;
}

VcsProvider* Vcs::Find(const std::string& name) {
    for (VcsProvider* p : Providers())
        if (name == p->Name()) return p;
    return nullptr;
}

std::vector<std::string> Vcs::WithMetaFiles(const fs::path& root, const std::vector<std::string>& paths) {
    std::vector<std::string> out;
    auto add = [&](const std::string& p) { if (std::find(out.begin(), out.end(), p) == out.end()) out.push_back(p); };
    for (const std::string& p : paths) {
        add(p);
        if (p.size() > 5 && p.compare(p.size() - 5, 5, ".meta") == 0) continue;
        std::error_code ec;
        if (fs::exists(root / Widen(p + ".meta"), ec)) add(p + ".meta");
    }
    return out;
}

}  // namespace prism
