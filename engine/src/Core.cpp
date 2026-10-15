#include "prism/Core.h"

#include <cctype>
#include <condition_variable>
#include <cstdio>
#include <deque>
#include <fstream>
#include <random>
#include <sstream>
#include <thread>

#include "prism/WinCompat.h"

namespace prism {

// ------------------------------- Guid -------------------------------------
std::string Guid::ToString() const {
    char buf[33];
    std::snprintf(buf, sizeof(buf), "%016llx%016llx", (unsigned long long)hi, (unsigned long long)lo);
    return buf;
}

Guid Guid::Parse(std::string_view s) {
    Guid g;
    if (s.size() != 32) return g;
    auto hex = [](std::string_view part, uint64_t& out) {
        uint64_t v = 0;
        for (char c : part) {
            v <<= 4;
            if (c >= '0' && c <= '9') v |= uint64_t(c - '0');
            else if (c >= 'a' && c <= 'f') v |= uint64_t(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F') v |= uint64_t(c - 'A' + 10);
            else return false;
        }
        out = v;
        return true;
    };
    if (!hex(s.substr(0, 16), g.hi) || !hex(s.substr(16, 16), g.lo)) return Guid{};
    return g;
}

Guid Guid::Generate() {
    static std::mt19937_64 rng{std::random_device{}()};
    static std::mutex m;
    std::lock_guard<std::mutex> lock(m);
    Guid g;
    do { g.hi = rng(); g.lo = rng(); } while (g.IsNull());
    return g;
}

// ------------------------------- Log --------------------------------------
namespace {
// Entries for the Console live in memory; the text output (stdout, debugger, log file) is written by a background
// thread, so logging never waits for the console or the disk. Errors are written out before Write returns.
struct LogState {
    std::mutex mutex;
    std::deque<LogEntry> entries;
    uint64_t version = 0;
    uint64_t errors = 0;
    uint64_t clearedAt = 0;              // version right after the last Clear
    size_t byLevel[4] = {};              // entries per LogLevel
    std::chrono::steady_clock::time_point start = std::chrono::steady_clock::now();

    std::mutex ioMutex;                  // pending, counters, stop
    std::condition_variable wake, drained;
    std::string pending;                 // lines not written yet
    uint64_t queued = 0, written = 0;
    bool stop = false;
    std::mutex fileMutex;
    std::ofstream file;
    std::thread writer;

    LogState() { writer = std::thread([this] { Run(); }); }
    ~LogState() {
        {
            std::lock_guard<std::mutex> lock(ioMutex);
            stop = true;
        }
        wake.notify_all();
        if (writer.joinable()) writer.join();
    }
    void Run() {
        std::unique_lock<std::mutex> lock(ioMutex);
        for (;;) {
            wake.wait(lock, [&] { return stop || !pending.empty(); });
            if (pending.empty()) break;   // stopping and drained
            std::string batch;
            batch.swap(pending);
            uint64_t upTo = queued;
            lock.unlock();
            std::fwrite(batch.data(), 1, batch.size(), stdout);
            std::fflush(stdout);
#ifdef _WIN32
            OutputDebugStringA(batch.c_str());
#endif
            {
                std::lock_guard<std::mutex> f(fileMutex);
                if (file.is_open()) { file << batch; file.flush(); }
            }
            lock.lock();
            written = upTo;
            drained.notify_all();
        }
    }
    // Waits (bounded) until everything queued so far is written.
    void Flush() {
        std::unique_lock<std::mutex> lock(ioMutex);
        uint64_t target = queued;
        wake.notify_one();
        drained.wait_for(lock, std::chrono::milliseconds(500), [&] { return written >= target; });
    }
};
LogState& State() {
    static LogState s;
    return s;
}
constexpr size_t kMaxEntries = 5000;
}  // namespace

void Log::Write(LogLevel level, std::string message) {
    LogState& s = State();
    double t = std::chrono::duration<double>(std::chrono::steady_clock::now() - s.start).count();
    const char* tag = level == LogLevel::Info ? "[info] " : level == LogLevel::Warning ? "[warn] "
                    : level == LogLevel::Exception ? "[exception] " : "[error] ";
    const bool error = level == LogLevel::Error || level == LogLevel::Exception;
    {
        std::lock_guard<std::mutex> io(s.ioMutex);
        s.pending += tag;
        s.pending += message;
        s.pending += '\n';
        ++s.queued;
    }
    s.wake.notify_one();
    if (error) s.Flush();   // errors reach the file before anything else can go wrong
    {
        std::lock_guard<std::mutex> lock(s.mutex);
        if (error) ++s.errors;
        s.entries.push_back({level, std::move(message), t});
        ++s.byLevel[(int)level & 3];
        if (s.entries.size() > kMaxEntries) {
            --s.byLevel[(int)s.entries.front().level & 3];
            s.entries.pop_front();
        }
        ++s.version;
    }
}

std::vector<LogEntry> Log::Snapshot() {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    return {s.entries.begin(), s.entries.end()};
}
long long Log::Sync(std::vector<LogEntry>& mirror, uint64_t& version) {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    if (version == s.version) return 0;
    uint64_t added = s.version - version;
    if (version == ~0ull || version > s.version || version < s.clearedAt || added > s.entries.size() ||
        mirror.size() + added < s.entries.size()) {
        mirror.assign(s.entries.begin(), s.entries.end());
        version = s.version;
        return -1;
    }
    size_t drop = (size_t)(mirror.size() + added - s.entries.size());
    mirror.erase(mirror.begin(), mirror.begin() + (std::ptrdiff_t)drop);
    mirror.insert(mirror.end(), s.entries.end() - (std::ptrdiff_t)added, s.entries.end());
    version = s.version;
    return (long long)drop;
}

Log::Counts Log::CountByLevel() {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    return {s.byLevel[0], s.byLevel[1], s.byLevel[2] + s.byLevel[3]};
}

bool Log::Last(LogEntry& out) {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    if (s.entries.empty()) return false;
    out = s.entries.back();
    return true;
}

uint64_t Log::ErrorCount() {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    return s.errors;
}

uint64_t Log::Version() {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    return s.version;
}
void Log::Clear() {
    LogState& s = State();
    std::lock_guard<std::mutex> lock(s.mutex);
    s.entries.clear();
    for (size_t& n : s.byLevel) n = 0;
    s.clearedAt = ++s.version;
}
void Log::SetFile(const fs::path& path) {
    LogState& s = State();
    s.Flush();   // earlier lines belong to the previous file
    std::lock_guard<std::mutex> lock(s.fileMutex);
    if (s.file.is_open()) s.file.close();
    if (path.empty()) return;
    std::error_code ec;
    fs::create_directories(path.parent_path(), ec);
    s.file.open(path, std::ios::trunc);
}

void Log::Flush() { State().Flush(); }

// ------------------------------- UTF --------------------------------------
#ifdef _WIN32
std::wstring Widen(std::string_view s) {
    if (s.empty()) return {};
    int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), (int)s.size(), nullptr, 0);
    std::wstring w(n, L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), (int)s.size(), w.data(), n);
    return w;
}
std::string Narrow(std::wstring_view w) {
    if (w.empty()) return {};
    int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), nullptr, 0, nullptr, nullptr);
    std::string s(n, '\0');
    WideCharToMultiByte(CP_UTF8, 0, w.data(), (int)w.size(), s.data(), n, nullptr, nullptr);
    return s;
}
#else
// wchar_t is UTF-32 here; malformed UTF-8 becomes U+FFFD like MultiByteToWideChar does.
std::wstring Widen(std::string_view s) {
    std::wstring w;
    w.reserve(s.size());
    for (size_t i = 0; i < s.size();) {
        unsigned char c = (unsigned char)s[i];
        char32_t cp = 0xFFFD;
        int extra = 0;
        if (c < 0x80) { cp = c; }
        else if ((c >> 5) == 6) { cp = c & 0x1F; extra = 1; }
        else if ((c >> 4) == 14) { cp = c & 0x0F; extra = 2; }
        else if ((c >> 3) == 30) { cp = c & 0x07; extra = 3; }
        ++i;
        bool ok = true;
        for (int k = 0; k < extra; ++k, ++i) {
            if (i >= s.size() || ((unsigned char)s[i] >> 6) != 2) { ok = false; break; }
            cp = (cp << 6) | ((unsigned char)s[i] & 0x3F);
        }
        w.push_back(ok ? (wchar_t)cp : (wchar_t)0xFFFD);
    }
    return w;
}
std::string Narrow(std::wstring_view w) {
    std::string s;
    s.reserve(w.size());
    for (wchar_t wc : w) {
        char32_t cp = (char32_t)wc;
        if (cp >= 0xD800 && cp < 0xE000) cp = 0xFFFD;   // a lone surrogate (UTF-16 data in a UTF-32 string)
        if (cp < 0x80) { s.push_back((char)cp); }
        else if (cp < 0x800) { s.push_back((char)(0xC0 | (cp >> 6))); s.push_back((char)(0x80 | (cp & 0x3F))); }
        else if (cp < 0x10000) {
            s.push_back((char)(0xE0 | (cp >> 12))); s.push_back((char)(0x80 | ((cp >> 6) & 0x3F))); s.push_back((char)(0x80 | (cp & 0x3F)));
        } else {
            s.push_back((char)(0xF0 | (cp >> 18))); s.push_back((char)(0x80 | ((cp >> 12) & 0x3F)));
            s.push_back((char)(0x80 | ((cp >> 6) & 0x3F))); s.push_back((char)(0x80 | (cp & 0x3F)));
        }
    }
    return s;
}
#endif

int StrICmp(const char* a, const char* b) {
    for (;; ++a, ++b) {
        int ca = std::tolower((unsigned char)*a), cb = std::tolower((unsigned char)*b);
        if (ca != cb) return ca < cb ? -1 : 1;
        if (!ca) return 0;
    }
}

std::tm LocalTime(std::time_t t) {
    std::tm tm{};
#ifdef _WIN32
    localtime_s(&tm, &t);
#else
    localtime_r(&t, &tm);
#endif
    return tm;
}

// ------------------------------- Files ------------------------------------
bool ReadTextFile(const fs::path& path, std::string& out) {
    std::ifstream f(path, std::ios::binary);
    if (!f) return false;
    std::ostringstream ss;
    ss << f.rdbuf();
    out = ss.str();
    // Strip UTF-8 BOM.
    if (out.size() >= 3 && (uint8_t)out[0] == 0xEF && (uint8_t)out[1] == 0xBB && (uint8_t)out[2] == 0xBF) out.erase(0, 3);
    return true;
}

bool WriteTextFile(const fs::path& path, std::string_view text) {
    std::error_code ec;
    if (path.has_parent_path()) fs::create_directories(path.parent_path(), ec);
    fs::path tmp = path;
    tmp += ".tmp";
    {
        std::ofstream f(tmp, std::ios::binary | std::ios::trunc);
        if (!f) return false;
        f.write(text.data(), (std::streamsize)text.size());
        if (!f) return false;
    }
    fs::rename(tmp, path, ec);
    if (ec) {  // rename over existing can fail on some setups; fall back to copy
        fs::copy_file(tmp, path, fs::copy_options::overwrite_existing, ec);
        fs::remove(tmp);
        return !ec;
    }
    return true;
}

std::string Base64Encode(const uint8_t* d, size_t n) {
    static const char* t = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    out.reserve((n + 2) / 3 * 4);
    for (size_t i = 0; i < n; i += 3) {
        uint32_t v = (uint32_t)d[i] << 16;
        if (i + 1 < n) v |= (uint32_t)d[i + 1] << 8;
        if (i + 2 < n) v |= d[i + 2];
        out += t[(v >> 18) & 63];
        out += t[(v >> 12) & 63];
        out += i + 1 < n ? t[(v >> 6) & 63] : '=';
        out += i + 2 < n ? t[v & 63] : '=';
    }
    return out;
}

bool Base64Decode(std::string_view in, std::vector<uint8_t>& out) {
    static int8_t table[256];
    static bool init = false;
    if (!init) {
        std::memset(table, -1, sizeof(table));
        const char* chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for (int i = 0; i < 64; ++i) table[(unsigned char)chars[i]] = (int8_t)i;
        init = true;
    }
    out.clear();
    out.reserve(in.size() * 3 / 4);
    uint32_t buf = 0;
    int bits = 0;
    for (char c : in) {
        if (c == '=') break;
        int v = table[(unsigned char)c];
        if (v < 0) continue;
        buf = (buf << 6) | (uint32_t)v;
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out.push_back((uint8_t)((buf >> bits) & 0xFF));
        }
    }
    return true;
}

bool ReadBinaryFile(const fs::path& path, std::vector<uint8_t>& out) {
    std::ifstream f(path, std::ios::binary | std::ios::ate);
    if (!f) return false;
    std::streamsize n = f.tellg();
    f.seekg(0);
    out.resize((size_t)n);
    if (n > 0) f.read(reinterpret_cast<char*>(out.data()), n);
    return (bool)f;
}

}  // namespace prism
